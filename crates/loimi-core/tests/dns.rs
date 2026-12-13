use loimi_core::{Config, DnsResolver, Error};
use std::net::{TcpListener, UdpSocket};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn config(upstream: String) -> Config {
    Config::parse(&format!(
        r#"
version = 1
[management]
listen = "127.0.0.1:8080"
token = "0123456789abcdef0123456789abcdef"
[dns]
upstreams = ["{upstream}"]
timeout_ms = 500
"#
    ))
    .unwrap()
}

#[tokio::test]
async fn local_zone_never_reaches_upstream() {
    let upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    upstream.set_nonblocking(true).unwrap();
    let mut cfg = config(upstream.local_addr().unwrap().to_string());
    cfg.dns.zones.push(loimi_core::config::DnsZone {
        clients: None,
        allow_transfer: vec![],
        name: "home.arpa".into(),
        ttl: 60,
        serial: 1,
        records: vec![loimi_core::config::DnsRecord {
            name: "host".into(),
            record_type: "A".into(),
            value: "192.0.2.1".into(),
        }],
    });
    let resolver = DnsResolver::new(&cfg).unwrap();
    let hit = resolver.resolve("HOST.home.arpa.", "A").await;
    let nodata = resolver.resolve("host.home.arpa", "AAAA").await;
    let missing = resolver.resolve("missing.home.arpa", "A").await;
    assert_eq!(
        upstream.recv(&mut [0; 512]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    let hit = hit.unwrap();
    assert_eq!(hit.upstream, "local");
    assert_eq!(hit.answers[0].address, "192.0.2.1");
    assert_eq!(hit.answers[0].ttl, 60);
    assert!(nodata.unwrap().answers.is_empty());
    assert_eq!(missing.unwrap_err().kind(), Some("nxdomain"));
}

fn spawn_answer_server() -> (String, std::thread::JoinHandle<()>) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let address = socket.local_addr().unwrap().to_string();
    let thread = std::thread::spawn(move || {
        let mut packet = [0; 512];
        let (size, peer) = socket.recv_from(&mut packet).unwrap();
        let query = &packet[..size];
        assert_eq!(query[4..6], [0, 1]);
        let mut response = query[..12].to_vec();
        response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
        response[6..8].copy_from_slice(&1_u16.to_be_bytes());
        let mut offset = 12;
        while query[offset] != 0 {
            offset += 1 + query[offset] as usize;
        }
        offset += 5; // zero label, QTYPE, QCLASS
        response.extend_from_slice(&query[12..offset]);
        let query_type = u16::from_be_bytes([query[offset - 4], query[offset - 3]]);
        let (record_type, address): (u16, &[u8]) = if query_type == 1 {
            (1, &[93, 184, 216, 34])
        } else {
            (
                28,
                &[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
            )
        };
        response.extend_from_slice(&[0xc0, 0x0c]);
        response.extend_from_slice(&record_type.to_be_bytes());
        response.extend_from_slice(&1_u16.to_be_bytes());
        response.extend_from_slice(&60_u32.to_be_bytes());
        response.extend_from_slice(&(address.len() as u16).to_be_bytes());
        response.extend_from_slice(address);
        socket.send_to(&response, peer).unwrap();
    });
    (address, thread)
}

/// Serializes selection of the shared UDP/TCP port across fixtures.
///
/// A UDP socket bound to port 0 gets a port from the kernel's ephemeral range, and
/// the resolver's own outbound connects draw local ports from that same range. A
/// connect that lands on the fixture's port makes the matching `TcpListener` bind
/// fail with `AddrInUse`. Two guards cover that: this mutex keeps fixtures from
/// competing for the port, and `TcpUdpFixture::bind` retries because connects issued
/// by another already-running test can still take the port between the two binds.
///
/// The guard is held only while a fixture binds and hands its sockets to server
/// threads: it is never held across an `await`, and the bind path never waits on a
/// thread, so no test can deadlock against it.
static UDP_TCP_FIXTURE_LOCK: Mutex<()> = Mutex::new(());

fn fixture_guard() -> MutexGuard<'static, ()> {
    UDP_TCP_FIXTURE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A UDP socket and a TCP listener sharing one loopback port, which the resolver
/// needs to exercise its truncation fallback: it resolves over UDP and retries the
/// same upstream address over TCP.
struct TcpUdpFixture {
    address: String,
    udp: UdpSocket,
    tcp: TcpListener,
}

impl TcpUdpFixture {
    /// Binds a fresh port, retrying until `wait` expires, and returns the guard that
    /// keeps other fixtures away. The caller drops the guard once the sockets belong
    /// to their server threads.
    fn bind(wait: Duration) -> (Self, MutexGuard<'static, ()>) {
        let guard = fixture_guard();
        let deadline = Instant::now() + wait;
        let (udp, tcp, address) = loop {
            match Self::try_bind() {
                Ok(bound) => break bound,
                Err(error) => {
                    if Instant::now() >= deadline {
                        panic!("UDP/TCP fixture could not bind within {wait:?}: {error}");
                    }
                    // The rejected UDP socket was dropped by `try_bind`, so the port
                    // it held is already released when the kernel is asked again.
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        };
        (Self { address, udp, tcp }, guard)
    }

    fn try_bind() -> std::io::Result<(UdpSocket, TcpListener, String)> {
        let udp = UdpSocket::bind(("127.0.0.1", 0))?;
        let port = udp.local_addr()?.port();
        let tcp = TcpListener::bind(("127.0.0.1", port))?;
        tcp.set_nonblocking(true)?;
        Ok((udp, tcp, format!("127.0.0.1:{port}")))
    }

    fn into_halves(self) -> (String, UdpSocket, TcpListener) {
        (self.address, self.udp, self.tcp)
    }
}

#[tokio::test]
async fn resolves_a_over_udp_with_upstream_ttl() {
    let (upstream, server) = spawn_answer_server();
    let resolver = DnsResolver::new(&config(upstream.clone())).unwrap();
    let result = resolver.resolve("example.test", "A").await.unwrap();
    assert_eq!(
        result.answers,
        vec![loimi_core::dns::DnsAnswer {
            address: "93.184.216.34".into(),
            ttl: 60
        }]
    );
    assert_eq!(result.upstream, upstream);
    assert_eq!(result.name, "example.test");
    assert_eq!(result.record_type, "A");
    assert_eq!(result.outcome, "noerror");
    assert!(result.error.is_none());
    assert_eq!(result.source_revision, loimi_core::SOURCE_REVISION);
    assert!(result.captured_at.ends_with('Z'));
    server.join().unwrap();
}

#[tokio::test]
async fn resolves_aaaa_over_udp_with_upstream_ttl() {
    let (upstream, server) = spawn_answer_server();
    let resolver = DnsResolver::new(&config(upstream)).unwrap();
    let result = resolver.resolve("example.test.", "AAAA").await.unwrap();
    assert_eq!(result.answers[0].address, "2001:db8::1");
    assert_eq!(result.answers[0].ttl, 60);
    server.join().unwrap();
}

fn spawn_tcp_fallback_server(
    (fixture, guard): (TcpUdpFixture, MutexGuard<'static, ()>),
    respond: impl Fn(&[u8]) -> Vec<u8> + Send + 'static,
) -> (
    String,
    std::thread::JoinHandle<()>,
    std::thread::JoinHandle<()>,
) {
    let (upstream, udp, tcp) = fixture.into_halves();
    let udp_thread = std::thread::spawn(move || {
        udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut packet = [0; 512];
        let (size, peer) = udp.recv_from(&mut packet).unwrap();
        let mut truncated = packet[..12].to_vec();
        truncated[2..4].copy_from_slice(&0x8380_u16.to_be_bytes());
        assert!(size > 12);
        udp.send_to(&truncated, peer).unwrap();
    });
    let tcp_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let deadline = Instant::now() + Duration::from_secs(2);
        let (mut stream, _) = loop {
            match tcp.accept() {
                Ok(value) => break value,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("TCP accept: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut length = [0; 2];
        stream.read_exact(&mut length).unwrap();
        let mut query = vec![0; u16::from_be_bytes(length) as usize];
        stream.read_exact(&mut query).unwrap();
        let response = respond(&query);
        stream
            .write_all(&(response.len() as u16).to_be_bytes())
            .unwrap();
        stream.write_all(&response).unwrap();
    });
    drop(guard);
    (upstream, udp_thread, tcp_thread)
}

/// Header, question and a single A record, copied from the query so the resolver
/// sees a matching transaction ID and question.
fn answer_a_response(query: &[u8]) -> Vec<u8> {
    let mut response = query[..12].to_vec();
    response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
    response[6..8].copy_from_slice(&1_u16.to_be_bytes());
    let mut offset = 12;
    while query[offset] != 0 {
        offset += 1 + query[offset] as usize;
    }
    offset += 5; // zero label, QTYPE, QCLASS
    response.extend_from_slice(&query[12..offset]);
    response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 42, 0, 4, 192, 0, 2, 1]);
    response
}

#[tokio::test]
async fn falls_back_to_tcp_after_udp_truncation() {
    let fixture = TcpUdpFixture::bind(Duration::from_secs(2));
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(fixture, answer_a_response);
    let resolver = DnsResolver::new(&config(upstream)).unwrap();
    let result = resolver.resolve("example.test", "A").await.unwrap();
    assert_eq!(
        result.answers,
        vec![loimi_core::DnsAnswer {
            address: "192.0.2.1".into(),
            ttl: 42
        }]
    );
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

#[tokio::test]
async fn tcp_fallback_still_truncated_is_truncated() {
    let fixture = TcpUdpFixture::bind(Duration::from_secs(2));
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(fixture, |query| {
        let mut response = query[..12].to_vec();
        response[2..4].copy_from_slice(&0x8380_u16.to_be_bytes());
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("truncated"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

fn tcp_question_response(query: &[u8]) -> Vec<u8> {
    let mut response = query.to_vec();
    response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
    response
}

#[tokio::test]
async fn tcp_fallback_question_count_mismatch_is_protocol_error() {
    let fixture = TcpUdpFixture::bind(Duration::from_secs(2));
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(fixture, |query| {
        let mut response = tcp_question_response(query);
        response[4..6].copy_from_slice(&0_u16.to_be_bytes());
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("protocol_error"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

#[tokio::test]
async fn tcp_fallback_missing_qr_bit_is_protocol_error() {
    let fixture = TcpUdpFixture::bind(Duration::from_secs(2));
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(fixture, |query| {
        let mut response = tcp_question_response(query);
        response[2] &= 0x7f;
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("protocol_error"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

#[tokio::test]
async fn tcp_fallback_transaction_id_mismatch_is_protocol_error() {
    let fixture = TcpUdpFixture::bind(Duration::from_secs(2));
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(fixture, |query| {
        let mut response = tcp_question_response(query);
        response[0] ^= 0xff;
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("protocol_error"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

/// Regression for the port race: repeated fixture lifecycles must select a shared
/// UDP/TCP port without `AddrInUse`, and a released fixture must free that port.
#[tokio::test]
async fn tcp_udp_fixture_rebinds_after_release() {
    for _ in 0..25 {
        let (fixture, guard) = TcpUdpFixture::bind(Duration::from_secs(2));
        let port = fixture.tcp.local_addr().unwrap().port();
        assert_eq!(fixture.udp.local_addr().unwrap().port(), port);
        drop(fixture);
        drop(guard);
        TcpListener::bind(("127.0.0.1", port)).expect("released TCP port must be reusable");
    }
}

#[tokio::test]
async fn rejects_invalid_queries_without_network_io() {
    let resolver = DnsResolver::new(&config("127.0.0.1:9".into())).unwrap();
    for (name, kind) in [("", "A"), ("bad name", "A"), ("example.test", "TXT")] {
        let error = resolver.resolve(name, kind).await.unwrap_err();
        assert_eq!(error.stage(), "dns_query");
        assert_eq!(error.kind(), Some("invalid_query"));
    }
}

#[tokio::test]
async fn maps_upstream_failure_to_structured_error() {
    let resolver = DnsResolver::new(&config("127.0.0.1:9".into())).unwrap();
    let error = resolver.resolve("example.test", "A").await.unwrap_err();
    assert!(matches!(error, Error { .. }));
    assert!(matches!(error.stage(), "dns_timeout" | "dns_upstream"));
    assert_eq!(error.kind(), Some("upstream_unreachable"));
}
