use crate::{
    Error,
    config::Config,
    lan::dns_service::{routes::Routes, zone::Zones},
    observation::{SOURCE_REVISION, captured_at},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hash, Hasher},
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DnsAnswer {
    pub address: String,
    pub ttl: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsResponse {
    pub name: String,
    pub record_type: String,
    pub answers: Vec<DnsAnswer>,
    pub upstream: String,
    pub elapsed_ms: u64,
    pub captured_at: String,
    pub source_revision: String,
    pub outcome: &'static str,
    pub error: Option<String>,
    /// Where the answer came from: `local_zone` (authoritative local zone
    /// answered; no upstream was contacted) or `upstream` (a configured
    /// resolver answered). There is no cache in this resolver, so no cache-hit
    /// attribution is claimed.
    pub source: &'static str,
    /// One entry per upstream actually attempted, in order. Empty for a local
    /// zone answer. Never synthesized for an attempt that did not happen.
    pub attempts: Vec<DnsAttempt>,
}

/// One real upstream exchange performed by the management resolver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsAttempt {
    pub upstream: String,
    /// `noerror`, `servfail`, `nxdomain`, `refused`, `truncated`,
    /// `upstream_unreachable`, `timeout`, `protocol_error`, or `transport_error`.
    pub outcome: &'static str,
    pub elapsed_ms: u64,
}

/// Result of a resolve that also carries per-attempt evidence on failure.
#[derive(Debug)]
pub struct DnsResolution {
    pub result: Result<DnsResponse, Error>,
    pub attempts: Vec<DnsAttempt>,
}

pub struct DnsResolver {
    validator: Option<crate::lan::dns_service::Validator>,
    routes: Routes,
    zones: Zones,
    upstreams: Vec<SocketAddr>,
    tls: std::collections::HashMap<SocketAddr, crate::lan::dns_service::dot::Client>,
    timeout: Duration,
}

impl DnsResolver {
    pub fn new(config: &Config) -> Result<Self, Error> {
        config
            .validate()
            .map_err(|_| Error::new("config_validation", "configuration is invalid"))?;
        Ok(Self {
            validator: crate::lan::dns_service::load_validator(config)?,
            tls: config
                .dns
                .tls
                .iter()
                .map(|cfg| Ok((cfg.address, crate::lan::dns_service::dot::Client::new(cfg)?)))
                .collect::<Result<_, Error>>()?,
            routes: Routes::new(config),
            zones: Zones::with_unavailable_leases(config)?,
            upstreams: config.dns.upstreams.clone(),
            timeout: Duration::from_millis(config.dns.timeout_ms),
        })
    }

    pub async fn resolve(&self, name: &str, record_type: &str) -> Result<DnsResponse, Error> {
        self.resolve_detailed(name, record_type).await.result
    }

    /// Resolve and keep the real per-upstream attempt list even when every
    /// upstream failed. `resolve` delegates here.
    pub async fn resolve_detailed(&self, name: &str, record_type: &str) -> DnsResolution {
        let mut attempts = Vec::new();
        let result = self.resolve_inner(name, record_type, &mut attempts).await;
        DnsResolution { result, attempts }
    }

    async fn resolve_inner(
        &self,
        name: &str,
        record_type: &str,
        attempts: &mut Vec<DnsAttempt>,
    ) -> Result<DnsResponse, Error> {
        validate_query(name, record_type)?;
        let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
        let record_number = if record_type == "A" { 1 } else { 28 };
        let started = Instant::now();
        let response = |answers, upstream, source, attempts: &[DnsAttempt]| DnsResponse {
            name: name.clone(),
            record_type: record_type.into(),
            answers,
            upstream,
            elapsed_ms: started.elapsed().as_millis() as u64,
            captured_at: captured_at(),
            source_revision: SOURCE_REVISION.into(),
            outcome: "noerror",
            error: None,
            source,
            attempts: attempts.to_vec(),
        };
        // An authoritative negative or decoding failure must never trigger forwarding.
        if let Some(packet) = self.zones.answer(&encode_query(0, &name, record_number)) {
            let answers =
                decode_response(&packet, 0, record_number, &name).map_err(network_error)?;
            return Ok(response(answers, "local".into(), "local_zone", attempts));
        }
        let mut last_error = Error::new("dns_upstream", "no upstream configured");
        for upstream in self
            .routes
            .select(name.split('.').map(str::as_bytes), &self.upstreams)
        {
            let upstream = *upstream;
            let attempt_started = Instant::now();
            let query_id = query_id(upstream);
            let query = encode_query(query_id, &name, record_number);
            let query_name = name.clone();
            let timeout = self.timeout;
            let validator = self.validator.clone();
            let tls = self.tls.get(&upstream).cloned();
            let result = tokio::task::spawn_blocking(move || {
                if validator.is_some() || tls.is_some() {
                    let packet = crate::lan::dns_service::DnsService::validated_query(
                        validator.as_ref(),
                        tls,
                        upstream,
                        &query,
                        timeout,
                    )?;
                    return decode_response(&packet, query_id, record_number, &query_name)
                        .map_err(network_error);
                }
                exchange(
                    &upstream,
                    query_id,
                    &query,
                    record_number,
                    &query_name,
                    timeout,
                )
            })
            .await
            .map_err(|_| Error::new("dns_worker", "DNS worker failed").with_kind("worker_error"))?;
            let elapsed_ms = attempt_started.elapsed().as_millis() as u64;
            match result {
                Ok(answers) => {
                    attempts.push(DnsAttempt {
                        upstream: upstream.to_string(),
                        outcome: "noerror",
                        elapsed_ms,
                    });
                    return Ok(response(
                        answers,
                        upstream.to_string(),
                        "upstream",
                        attempts,
                    ));
                }
                Err(error) => {
                    tracing::warn!(upstream = %upstream, error = %error, "DNS upstream failed");
                    attempts.push(DnsAttempt {
                        upstream: upstream.to_string(),
                        outcome: error.kind().unwrap_or("transport_error"),
                        elapsed_ms,
                    });
                    last_error = error;
                }
            }
        }
        Err(last_error)
    }
}

fn exchange(
    upstream: &SocketAddr,
    id: u16,
    query: &[u8],
    record_number: u16,
    expected_name: &str,
    timeout: Duration,
) -> Result<Vec<DnsAnswer>, Error> {
    let bind_address = if upstream.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(bind_address).map_err(network_error)?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(network_error)?;
    socket.connect(upstream).map_err(network_error)?;
    socket.send(query).map_err(network_error)?;
    let mut datagram = [0_u8; 512];
    match socket.recv(&mut datagram) {
        Ok(size) => {
            let response = &datagram[..size];
            if response.len() >= 4 && response[2] & 0x80 == 0 {
                return Err(Error::new("dns_upstream", "DNS packet is not a response")
                    .with_kind("protocol_error"));
            }
            if response.len() >= 4 && u16::from_be_bytes([response[0], response[1]]) != id {
                return Err(Error::new("dns_upstream", "DNS transaction ID mismatch")
                    .with_kind("protocol_error"));
            }
            if response.len() >= 4 && response[2] & 0x02 != 0 {
                return tcp_exchange(upstream, id, query, record_number, expected_name, timeout)
                    .map_err(|error| {
                        Error::new("dns_upstream", error.to_string()).with_kind(io_kind(&error))
                    });
            }
            return decode_response(response, id, record_number, expected_name).map_err(|error| {
                Error::new("dns_upstream", error.to_string())
                    .with_kind(protocol_kind(&error.to_string()))
            });
        }
        Err(error) => tracing::debug!(%error, "UDP DNS failed; retrying over TCP"),
    }
    // TCP fallback is mandatory for truncated responses and UDP transport failure.
    tcp_exchange(upstream, id, query, record_number, expected_name, timeout)
        .map_err(|error| Error::new("dns_upstream", error.to_string()).with_kind(io_kind(&error)))
}

fn tcp_exchange(
    upstream: &SocketAddr,
    id: u16,
    query: &[u8],
    record_number: u16,
    expected_name: &str,
    timeout: Duration,
) -> std::io::Result<Vec<DnsAnswer>> {
    let address = match upstream {
        SocketAddr::V4(value) => SocketAddr::new(IpAddr::V4(*value.ip()), value.port()),
        _ => *upstream,
    };
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&(query.len() as u16).to_be_bytes())?;
    stream.write_all(query)?;
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let mut response = vec![0; u16::from_be_bytes(length) as usize];
    stream.read_exact(&mut response)?;
    decode_response(&response, id, record_number, expected_name)
}

fn encode_query(id: u16, name: &str, record_number: u16) -> Vec<u8> {
    let mut query = Vec::with_capacity(name.len() + 18);
    query.extend_from_slice(&id.to_be_bytes());
    query.extend_from_slice(&0x0100_u16.to_be_bytes()); // RD
    query.extend_from_slice(&1_u16.to_be_bytes());
    query.extend_from_slice(&[0; 6]); // ANCOUNT, NSCOUNT and ARCOUNT
    for label in name.split('.') {
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0);
    query.extend_from_slice(&record_number.to_be_bytes());
    query.extend_from_slice(&1_u16.to_be_bytes()); // IN
    query
}

fn query_id(upstream: SocketAddr) -> u16 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(nanos);
    upstream.hash(&mut hasher);
    let mut value = hasher.finish();
    // Mix all output bits back into both halves of the 16-bit transaction ID.
    value ^= value >> 33;
    value = value.wrapping_mul(0xff51afd7ed558ccd);
    value ^= value >> 33;
    (value >> 32) as u16
}

fn decode_response(
    packet: &[u8],
    expected_id: u16,
    record_number: u16,
    expected_name: &str,
) -> std::io::Result<Vec<DnsAnswer>> {
    fn invalid(message: impl Into<String>) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
    }
    if packet.len() < 12 {
        return Err(invalid("short DNS header"));
    }
    if u16::from_be_bytes([packet[0], packet[1]]) != expected_id {
        return Err(invalid("DNS transaction ID mismatch"));
    }
    if packet[2] & 0x80 == 0 {
        return Err(invalid("DNS packet is not a response"));
    }
    if packet[2] & 0x02 != 0 {
        return Err(invalid("DNS response still truncated"));
    }
    if u16::from_be_bytes([packet[4], packet[5]]) != 1 {
        return Err(invalid("DNS question count mismatch"));
    }
    let mut offset = 12;
    let question_name = read_name(packet, &mut offset)?;
    let question_type = read_u16(packet, &mut offset)?;
    let question_class = read_u16(packet, &mut offset)?;
    if !question_name.eq_ignore_ascii_case(expected_name) {
        return Err(invalid("DNS question name mismatch"));
    }
    if question_type != record_number {
        return Err(invalid("DNS question type mismatch"));
    }
    if question_class != 1 {
        return Err(invalid("DNS question class mismatch"));
    }
    let rcode = packet[3] & 0x0f;
    if rcode != 0 {
        let name = match rcode {
            2 => "SERVFAIL",
            3 => "NXDOMAIN",
            5 => "REFUSED",
            _ => "DNS_ERROR",
        };
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("DNS rcode {name}"),
        ));
    }
    let answer_count = u16::from_be_bytes([packet[6], packet[7]]) as usize;
    let mut answers = Vec::new();
    for _ in 0..answer_count {
        skip_name(packet, &mut offset)?;
        let rtype = read_u16(packet, &mut offset)?;
        let class = read_u16(packet, &mut offset)?;
        let ttl = read_u32(packet, &mut offset)?;
        let length = read_u16(packet, &mut offset)? as usize;
        let end = offset
            .checked_add(length)
            .filter(|value| *value <= packet.len())
            .ok_or_else(|| invalid("short DNS RDATA"))?;
        if class == 1 && rtype == record_number {
            let address = match (rtype, length) {
                (1, 4) => Ipv4Addr::new(
                    packet[offset],
                    packet[offset + 1],
                    packet[offset + 2],
                    packet[offset + 3],
                )
                .to_string(),
                (28, 16) => {
                    let mut octets = [0; 16];
                    octets.copy_from_slice(&packet[offset..end]);
                    Ipv6Addr::from(octets).to_string()
                }
                _ => String::new(),
            };
            if !address.is_empty() {
                answers.push(DnsAnswer { address, ttl });
            }
        }
        offset = end;
    }
    answers.sort();
    Ok(answers)
}

fn read_name(packet: &[u8], offset: &mut usize) -> std::io::Result<String> {
    let mut cursor = *offset;
    let mut end = None;
    let mut visited = 0;
    let mut labels = Vec::new();
    loop {
        let length = *packet.get(cursor).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated DNS name")
        })?;
        if length & 0xc0 == 0xc0 {
            let pointer_end = cursor
                .checked_add(2)
                .filter(|value| *value <= packet.len())
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated DNS pointer")
                })?;
            end.get_or_insert(pointer_end);
            cursor = (((length & 0x3f) as usize) << 8) | packet[cursor + 1] as usize;
        } else if length & 0xc0 == 0 {
            if length == 0 {
                *offset = end.unwrap_or(cursor + 1);
                return Ok(labels.join("."));
            }
            let start = cursor + 1;
            let label_end = start
                .checked_add(length as usize)
                .filter(|value| *value <= packet.len())
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated DNS label")
                })?;
            labels.push(
                std::str::from_utf8(&packet[start..label_end])
                    .map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "DNS label is not UTF-8",
                        )
                    })?
                    .to_owned(),
            );
            cursor = label_end;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid DNS label",
            ));
        }
        visited += 1;
        if visited > 128 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DNS compression loop",
            ));
        }
    }
}

fn read_u16(packet: &[u8], offset: &mut usize) -> std::io::Result<u16> {
    let end = offset
        .checked_add(2)
        .filter(|value| *value <= packet.len())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "short DNS field"))?;
    let value = u16::from_be_bytes(packet[*offset..end].try_into().unwrap());
    *offset = end;
    Ok(value)
}

fn read_u32(packet: &[u8], offset: &mut usize) -> std::io::Result<u32> {
    let end = offset
        .checked_add(4)
        .filter(|value| *value <= packet.len())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "short DNS field"))?;
    let value = u32::from_be_bytes(packet[*offset..end].try_into().unwrap());
    *offset = end;
    Ok(value)
}

/// Skip a DNS name with bounded compression-pointer traversal. No allocation is
/// needed for questions, owner names, CNAMEs, or unsupported RR types.
fn skip_name(packet: &[u8], offset: &mut usize) -> std::io::Result<()> {
    let mut cursor = *offset;
    let mut end = None;
    let mut visited = 0;
    loop {
        let length = *packet.get(cursor).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated DNS name")
        })?;
        if length & 0xc0 == 0xc0 {
            let pointer_end = cursor
                .checked_add(2)
                .filter(|value| *value <= packet.len())
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated DNS pointer")
                })?;
            end.get_or_insert(pointer_end);
            cursor = (((length & 0x3f) as usize) << 8) | packet[cursor + 1] as usize;
        } else if length & 0xc0 == 0 {
            if length == 0 {
                *offset = end.unwrap_or(cursor + 1);
                return Ok(());
            }
            cursor = cursor
                .checked_add(1 + length as usize)
                .filter(|value| *value <= packet.len())
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated DNS label")
                })?;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid DNS label",
            ));
        }
        visited += 1;
        if visited > 128 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DNS compression loop",
            ));
        }
    }
}

fn network_error(error: std::io::Error) -> Error {
    Error::new("dns_upstream", error.to_string()).with_kind(io_kind(&error))
}

fn io_kind(error: &std::io::Error) -> &'static str {
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::AddrNotAvailable
        | std::io::ErrorKind::NetworkUnreachable => "upstream_unreachable",
        std::io::ErrorKind::TimedOut => "timeout",
        std::io::ErrorKind::InvalidData => protocol_kind(&error.to_string()),
        _ => "transport_error",
    }
}

fn protocol_kind(message: &str) -> &'static str {
    if message.contains("SERVFAIL") {
        "servfail"
    } else if message.contains("NXDOMAIN") {
        "nxdomain"
    } else if message.contains("REFUSED") {
        "refused"
    } else if message.contains("truncated") {
        "truncated"
    } else if message.contains("DNS question")
        || message.contains("not a response")
        || message.contains("transaction ID mismatch")
    {
        "protocol_error"
    } else {
        "transport_error"
    }
}

pub fn validate_query(name: &str, record_type: &str) -> Result<(), Error> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.len() > 253 || !record_type_is_supported(record_type) {
        return Err(Error::new(
            "dns_query",
            "name must be non-empty and record_type must be A or AAAA",
        )
        .with_kind("invalid_query"));
    }
    if name.trim().is_empty()
        || name.trim() != name
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
    {
        return Err(Error::new("dns_query", "invalid DNS name").with_kind("invalid_query"));
    }
    Ok(())
}

pub fn record_type_is_supported(record_type: &str) -> bool {
    matches!(record_type, "A" | "AAAA")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preflight_dnssec_anchor() {
        let mut config = Config::parse(
            r#"schema 1
management { listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }
dns { upstream "192.0.2.1:53" }"#,
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("anchor.key");
        config.dns.dnssec_trust_anchor = Some(path.clone());
        assert!(DnsResolver::new(&config).is_err());
        for text in ["", "; DNSKEY", ". IN DNSKEY 257 3 13 secret!value"] {
            std::fs::write(&path, text).unwrap();
            let err = DnsResolver::new(&config).err().unwrap();
            assert!(!format!("{err:?}").contains("secret"));
        }
        std::fs::write(
            &path,
            "example. IN DNSKEY 257 3 15 11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=\n",
        )
        .unwrap();
        assert!(DnsResolver::new(&config).unwrap().validator.is_some());
    }

    fn response_packet(id: u16, name: &[u8], record_number: u16) -> Vec<u8> {
        let mut packet = vec![0, 0, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
        packet[..2].copy_from_slice(&id.to_be_bytes());
        packet.extend_from_slice(name);
        packet.extend_from_slice(&record_number.to_be_bytes());
        packet.extend_from_slice(&1_u16.to_be_bytes());
        packet
    }

    #[test]
    fn rejects_response_without_qr_bit() {
        let mut packet = response_packet(42, b"\x07example\x04test\0", 1);
        packet[2] = 0x01;
        assert!(
            decode_response(&packet, 42, 1, "example.test")
                .unwrap_err()
                .to_string()
                .contains("not a response")
        );
    }

    #[test]
    fn rejects_question_name_or_type_mismatch() {
        let packet = response_packet(42, b"\x07example\x04test\0", 1);
        assert!(
            decode_response(&packet, 42, 1, "other.test")
                .unwrap_err()
                .to_string()
                .contains("question name mismatch")
        );
        assert!(
            decode_response(&packet, 42, 28, "example.test")
                .unwrap_err()
                .to_string()
                .contains("question type mismatch")
        );
        assert!(decode_response(&packet, 42, 1, "example.test").is_ok());
    }

    #[test]
    fn transaction_ids_have_varied_entropy() {
        let upstream = "127.0.0.1:53".parse().unwrap();
        let ids = (0..256)
            .map(|_| query_id(upstream))
            .collect::<std::collections::HashSet<_>>();
        assert!(
            ids.len() > 200,
            "only {} distinct transaction IDs",
            ids.len()
        );
    }

    #[test]
    fn accepts_one_trailing_root_dot_but_not_empty_labels() {
        assert!(validate_query("example.test.", "A").is_ok());
        assert!(validate_query("example.test..", "A").is_err());
        assert!(validate_query("example..test", "A").is_err());
    }

    #[test]
    fn only_transport_io_failures_use_transport_error() {
        assert_eq!(
            io_kind(&std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed"
            )),
            "transport_error"
        );
        assert_eq!(
            io_kind(&std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "DNS question count mismatch"
            )),
            "protocol_error"
        );
    }

    #[test]
    fn rejects_compression_pointer_loops() {
        let mut packet = vec![0; 14];
        packet[12..14].copy_from_slice(&[0xc0, 0x0c]);
        let mut offset = 12;
        assert_eq!(
            skip_name(&packet, &mut offset).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[tokio::test]
    async fn resolves_through_ipv6_upstream() {
        let socket = UdpSocket::bind("[::1]:0").unwrap();
        let upstream = socket.local_addr().unwrap();
        let config = Config::parse(&format!(
            r#"schema 1
management {{ listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }}
dns {{ upstream "{upstream}" }}"#
        ))
        .unwrap();
        let responder = std::thread::spawn(move || {
            let mut packet = [0; 512];
            let (size, peer) = socket.recv_from(&mut packet).unwrap();
            let query = &packet[..size];
            let mut response = query[..12].to_vec();
            response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
            response[6..8].copy_from_slice(&1_u16.to_be_bytes());
            let mut offset = 12;
            while query[offset] != 0 {
                offset += 1 + query[offset] as usize;
            }
            offset += 5;
            response.extend_from_slice(&query[12..offset]);
            response.extend_from_slice(&[
                0xc0, 0x0c, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16, 0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 1,
            ]);
            socket.send_to(&response, peer).unwrap();
        });
        let response = DnsResolver::new(&config)
            .unwrap()
            .resolve("example.test.", "AAAA")
            .await
            .unwrap();
        assert_eq!(response.name, "example.test");
        assert_eq!(response.upstream, upstream.to_string());
        assert_eq!(response.answers[0].address, "2001:db8::1");
        responder.join().unwrap();
    }

    #[test]
    fn rejects_short_rdlength_without_panicking() {
        let mut packet = vec![0, 0, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        packet.extend_from_slice(&[0, 0, 1, 0, 1]); // root question A IN
        packet.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        assert_eq!(
            decode_response(&packet, 0, 1, "").unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }
}
