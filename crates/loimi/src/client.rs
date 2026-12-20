use loimi_core::{Error, config::Config};
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;

/// A resolved management endpoint: where to connect, how to verify the
/// server certificate, and which Host header to send.
///
/// Built by [`remote_target`] from `--server`/`--ca` or the configuration.
/// `url` is the normalized base URL (`https://host:port`) and `ca` the trust
/// anchor file when one is required. There is deliberately no "skip verify"
/// option.
#[derive(Clone, Debug)]
pub struct RemoteTarget {
    pub url: String,
    pub ca: Option<PathBuf>,
    /// TLS SNI and certificate verification name (`tls.server-name` or host).
    pub server_name: String,
    /// Host header value (host[:port]).
    pub host_header: String,
    /// `host:port` to connect to.
    pub address: String,
    pub https: bool,
}

pub fn status(address: SocketAddr, token: &str) -> Result<Value, Error> {
    request(address, token, "GET", "/api/v1/status", None)
}

/// Resolve the management endpoint for CLI commands.
///
/// * `server`: explicit `--server` URL. Plain HTTP is refused unless the host
///   is loopback; HTTPS verifies the certificate and hostname.
/// * `ca`: explicit `--ca` trust anchor; defaults to `management.tls.ca-file`,
///   then to the self-signed certificate in this host's management state dir.
/// * Without `server`, the URL is derived from `management.listen` and whether
///   `management.tls` is configured.
pub fn remote_target(
    config: &Config,
    config_path: &Path,
    server: Option<&str>,
    ca: Option<&Path>,
) -> Result<RemoteTarget, Error> {
    let tls = config.management.tls.as_ref();
    let (scheme, host_header, server_name, address) = if let Some(server) = server {
        let parsed = url::Url::parse(server.trim()).map_err(|error| {
            Error::new("client_target", format!("invalid --server URL: {error}"))
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(Error::new(
                "client_target",
                "--server must use https:// (plain http is accepted only for loopback)",
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(Error::new(
                "client_target",
                "--server must not contain credentials; use the token in the configuration",
            ));
        }
        if parsed.query().is_some()
            || parsed.fragment().is_some()
            || parsed.path() != "/" && !parsed.path().is_empty()
        {
            return Err(Error::new(
                "client_target",
                "--server must be a base URL without a path, query or fragment",
            ));
        }
        let host = parsed
            .host()
            .ok_or_else(|| Error::new("client_target", "--server must name a host"))?
            .to_owned();
        let port = parsed.port_or_known_default().ok_or_else(|| {
            Error::new(
                "client_target",
                "--server must include a port for this scheme",
            )
        })?;
        let https = parsed.scheme() == "https";
        let loopback = match &host {
            url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
            url::Host::Ipv4(ip) => ip.is_loopback(),
            url::Host::Ipv6(ip) => ip.is_loopback(),
        };
        if !https && !loopback {
            return Err(Error::new(
                "client_target",
                "refusing plaintext HTTP to a non-loopback management address; use https://",
            ));
        }
        let display = match &host {
            url::Host::Ipv6(ip) => format!("[{ip}]"),
            url::Host::Ipv4(ip) => ip.to_string(),
            url::Host::Domain(name) => name.clone(),
        };
        let host_header = if port == if https { 443 } else { 80 } {
            display.clone()
        } else {
            format!("{display}:{port}")
        };
        let address = match &host {
            url::Host::Ipv6(ip) => format!("[{ip}]:{port}"),
            url::Host::Ipv4(ip) => format!("{ip}:{port}"),
            url::Host::Domain(name) => format!("{name}:{port}"),
        };
        let server_name =
            tls.and_then(|tls| tls.server_name.clone())
                .unwrap_or_else(|| match &host {
                    url::Host::Ipv6(ip) => ip.to_string(),
                    url::Host::Ipv4(ip) => ip.to_string(),
                    url::Host::Domain(name) => name.clone(),
                });
        (
            parsed.scheme().to_owned(),
            host_header,
            server_name,
            address,
        )
    } else {
        let https = tls.is_some();
        let listen = config.management.listen;
        let ip = match listen.ip() {
            std::net::IpAddr::V4(ip) if ip.is_unspecified() => {
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            }
            std::net::IpAddr::V6(ip) if ip.is_unspecified() => {
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
            }
            ip => ip,
        };
        if !https && !ip.is_loopback() {
            return Err(Error::new(
                "client_target",
                "refusing plaintext HTTP to a non-loopback management address; configure management.tls",
            ));
        }
        let port = listen.port();
        let host: url::Host<String> = match ip {
            std::net::IpAddr::V4(ip) => url::Host::Ipv4(ip),
            std::net::IpAddr::V6(ip) => url::Host::Ipv6(ip),
        };
        let display = match &host {
            url::Host::Ipv6(ip) => format!("[{ip}]"),
            url::Host::Ipv4(ip) => ip.to_string(),
            url::Host::Domain(name) => name.clone(),
        };
        let host_header = format!("{display}:{port}");
        let address = format!("{display}:{port}");
        let server_name =
            tls.and_then(|tls| tls.server_name.clone())
                .unwrap_or_else(|| match &host {
                    url::Host::Ipv6(ip) => ip.to_string(),
                    url::Host::Ipv4(ip) => ip.to_string(),
                    url::Host::Domain(name) => name.clone(),
                });
        (
            if https { "https".into() } else { "http".into() },
            host_header,
            server_name,
            address,
        )
    };
    let ca = match ca {
        Some(path) => Some(path.to_path_buf()),
        None => match tls.and_then(|tls| tls.ca_file.clone()) {
            Some(path) => Some(path),
            None => {
                // Same-host CLI: trust the self-signed certificate generated in
                // the management state dir, if this host has one.
                if tls.is_some() && tls.and_then(|t| t.cert_file.as_ref()).is_none() {
                    crate::state::management_dir_path(config, Some(config_path))
                        .ok()
                        .and_then(|dir| crate::tls::self_signed_anchor(&dir))
                } else {
                    None
                }
            }
        },
    };
    Ok(RemoteTarget {
        url: format!("{scheme}://{host_header}"),
        ca,
        server_name,
        host_header,
        address,
        https: scheme == "https",
    })
}

/// Send one management request to a resolved [`RemoteTarget`].
pub fn request_target(
    target: &RemoteTarget,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, Error> {
    let body = body
        .map(|value| serde_json::to_vec(&value))
        .transpose()
        .map_err(|error| Error::new("client_json", error.to_string()))?
        .unwrap_or_default();
    let mut stream = connect(&target.address)?;
    // Bound the whole exchange, including the TLS handshake: a server that
    // accepts TCP and then stalls must not hang the CLI forever.
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(10))))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        target.host_header,
        body.len()
    );
    if target.https {
        let config = crate::tls::client_config(target.ca.as_deref())?;
        let name = crate::tls::server_name(&target.server_name)?;
        let mut connection = tokio_rustls::rustls::ClientConnection::new(config, name)
            .map_err(|error| Error::new("client_tls", error.to_string()))?;
        connection
            .complete_io(&mut stream)
            .map_err(|error| Error::new("client_tls", format!("TLS handshake failed: {error}")))?;
        let mut tls = tokio_rustls::rustls::StreamOwned::new(connection, stream);
        exchange(&mut tls, request.as_bytes(), &body)
    } else {
        exchange(&mut stream, request.as_bytes(), &body)
    }
}

pub fn request(
    address: SocketAddr,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, Error> {
    let body = body
        .map(|value| serde_json::to_vec(&value))
        .transpose()
        .map_err(|error| Error::new("client_json", error.to_string()))?
        .unwrap_or_default();
    let mut stream = connect(&address.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .and_then(|()| stream.set_write_timeout(Some(Duration::from_secs(10))))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    exchange(&mut stream, request.as_bytes(), &body)
}

fn connect(address: &str) -> Result<TcpStream, Error> {
    let addrs: Vec<SocketAddr> = address
        .to_socket_addrs()
        .map_err(|error| Error::new("client_http", error.to_string()))?
        .collect();
    let mut last = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = Some(error),
        }
    }
    Err(Error::new(
        "client_http",
        last.map_or_else(
            || format!("no address for {address}"),
            |error| error.to_string(),
        ),
    ))
}

fn exchange(stream: &mut (impl Read + Write), request: &[u8], body: &[u8]) -> Result<Value, Error> {
    stream
        .write_all(request)
        .and_then(|()| stream.write_all(body))
        .and_then(|()| stream.flush())
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    let (headers, body) = read_response(stream)?;
    let text = String::from_utf8(body)
        .map_err(|_| Error::new("client_http", "status response is not UTF-8"))?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    let payload: Value = serde_json::from_str(&text)
        .map_err(|error| Error::new("client_json", error.to_string()))?;
    if status != "200" {
        let stage = client_stage(payload.get("stage").and_then(Value::as_str));
        let mut error = Error::new(
            stage,
            format!(
                "HTTP {status}: {}",
                payload
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("request failed")
            ),
        );
        if let Some(kind) = payload.get("kind").and_then(Value::as_str) {
            error = error.with_kind(client_kind(kind));
        }
        return Err(error);
    }
    Ok(payload)
}

/// Read one complete HTTP/1.1 response. Framing is taken from
/// `Content-Length`, chunked transfer encoding, or connection close, so a
/// server that keeps the socket open until close is not required.
fn read_response(stream: &mut impl Read) -> Result<(String, Vec<u8>), Error> {
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut headers_end: Option<usize> = None;
    let mut framing = Framing::Close;
    loop {
        let mut eof = false;
        match stream.read(&mut buffer) {
            Ok(0) => eof = true,
            Ok(size) => bytes.extend_from_slice(&buffer[..size]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) if !bytes.is_empty() => {
                // A peer closing TCP without TLS close_notify surfaces as
                // UnexpectedEof; if a complete response is buffered, use it.
                if error.kind() == std::io::ErrorKind::UnexpectedEof {
                    eof = true;
                } else {
                    return Err(Error::new("client_http", error.to_string()));
                }
            }
            Err(error) => return Err(Error::new("client_http", error.to_string())),
        }
        if headers_end.is_none() {
            if let Some(position) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                headers_end = Some(position + 4);
                let header_text = std::str::from_utf8(&bytes[..position + 4])
                    .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?;
                framing = framing_from(header_text)?;
            } else if bytes.len() > MAX_HEADER_BYTES {
                return Err(Error::new("client_http", "HTTP response headers too large"));
            }
        }
        if let Some(end) = headers_end {
            let body = &bytes[end..];
            match framing {
                Framing::Length(length) => {
                    if body.len() >= length {
                        let headers = std::str::from_utf8(&bytes[..end])
                            .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?
                            .to_owned();
                        return Ok((headers, body[..length].to_vec()));
                    }
                }
                Framing::Chunked => {
                    if body.ends_with(b"0\r\n\r\n") {
                        let decoded = decode_chunked(body)?;
                        let headers = std::str::from_utf8(&bytes[..end])
                            .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?
                            .to_owned();
                        return Ok((headers, decoded));
                    }
                }
                Framing::Close => {
                    if eof {
                        let headers = std::str::from_utf8(&bytes[..end])
                            .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?
                            .to_owned();
                        return Ok((headers, body.to_vec()));
                    }
                }
            }
        }
        if eof {
            if bytes.len() > MAX_RESPONSE_BYTES {
                return Err(Error::new("client_http", "status response exceeds 1 MiB"));
            }
            if headers_end.is_none() {
                return Err(Error::new("client_http", "malformed HTTP response"));
            }
            let end = headers_end.unwrap_or_default();
            let headers = std::str::from_utf8(&bytes[..end])
                .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?
                .to_owned();
            let body = &bytes[end..];
            let body = match framing {
                Framing::Chunked => decode_chunked(body)?,
                Framing::Length(length) => {
                    if body.len() < length {
                        return Err(Error::new("client_http", "short HTTP response body"));
                    }
                    body[..length].to_vec()
                }
                Framing::Close => body.to_vec(),
            };
            if body.len() > MAX_RESPONSE_BYTES {
                return Err(Error::new("client_http", "status response exceeds 1 MiB"));
            }
            return Ok((headers, body));
        }
        if bytes.len() > MAX_RESPONSE_BYTES + MAX_HEADER_BYTES {
            return Err(Error::new("client_http", "status response exceeds 1 MiB"));
        }
    }
}

#[derive(Clone, Copy)]
enum Framing {
    Length(usize),
    Chunked,
    Close,
}

fn framing_from(headers: &str) -> Result<Framing, Error> {
    let mut content_length = None;
    let mut chunked = false;
    for line in headers.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value
                .split(',')
                .any(|encoding| encoding.trim().eq_ignore_ascii_case("chunked"));
        } else if name.eq_ignore_ascii_case("content-length") {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| Error::new("client_http", "invalid Content-Length"))?,
            );
        }
    }
    if chunked {
        Ok(Framing::Chunked)
    } else if let Some(length) = content_length {
        Ok(Framing::Length(length))
    } else {
        Ok(Framing::Close)
    }
}

fn client_stage(value: Option<&str>) -> &'static str {
    match value {
        Some("proxy_check") => "proxy_check",
        Some("dns_query") => "dns_query",
        Some("dns_timeout") => "dns_timeout",
        Some("dns_upstream") => "dns_upstream",
        Some("dns_worker") => "dns_worker",
        Some("wan_waiting") => "wan_waiting",
        Some("wan_config") => "wan_config",
        Some("wan_status") => "wan_status",
        Some("proxy_refresh") => "proxy_refresh",
        Some("proxy_select") => "proxy_select",
        Some("proxy_control") => "proxy_control",
        Some("network_cas") => "network_cas",
        Some("network_apply") => "network_apply",
        Some("network_reconcile") => "network_reconcile",
        Some("network_plan") => "network_plan",
        Some("network_precondition") => "network_precondition",
        Some("network_observe") => "network_observe",
        Some("operation_lookup") => "operation_lookup",
        Some("network_config") => "network_config",
        Some("network_link") => "network_link",
        Some("network_address") => "network_address",
        Some("request_json") => "request_json",
        Some("request_query") => "request_query",
        Some("lan_start") => "lan_start",
        Some("lan_stop") => "lan_stop",
        Some("lan_bind") => "lan_bind",
        Some("lan_nat") => "lan_nat",
        Some("lan_outcome_unknown") => "lan_outcome_unknown",
        Some("config_lan") => "config_lan",
        Some("authentication") => "authentication",
        Some("auth_login") => "auth_login",
        Some("auth_bootstrap") => "auth_bootstrap",
        Some("auth_password") => "auth_password",
        Some("auth_totp") => "auth_totp",
        Some("auth_sessions") => "auth_sessions",
        Some("auth_admin") => "auth_admin",
        Some("auth_storage") => "auth_storage",
        Some("auth_csrf") => "auth_csrf",
        _ => "client_status",
    }
}

fn client_kind(value: &str) -> &'static str {
    match value {
        "check_busy" => "check_busy",
        "check_failed" => "check_failed",
        "check_unavailable" => "check_unavailable",
        "upstream_unreachable" => "upstream_unreachable",
        "timeout" => "timeout",
        "transport_error" => "transport_error",
        "servfail" => "servfail",
        "nxdomain" => "nxdomain",
        "refused" => "refused",
        "truncated" => "truncated",
        "proxy_busy" => "proxy_busy",
        "proxy_offline" => "proxy_offline",
        "proxy_storage" => "proxy_storage",
        "proxy_rejected" => "proxy_rejected",
        "revision_conflict" => "revision_conflict",
        "idempotency_conflict" => "idempotency_conflict",
        "plan_expired" => "plan_expired",
        "precondition_failed" => "precondition_failed",
        "operation_not_found" => "operation_not_found",
        "invalid_input" => "invalid_input",
        "permission_denied" => "permission_denied",
        "interface_not_found" => "interface_not_found",
        "already_exists" => "already_exists",
        "unsupported" => "unsupported",
        "address_not_found" => "address_not_found",
        "readback_mismatch" => "readback_mismatch",
        "irreversible_unconfirmed" => "irreversible_unconfirmed",
        "observe_unknown" => "observe_unknown",
        "self_lock" => "self_lock",
        "plan_not_found" => "plan_not_found",
        "ack_unknown" => "ack_unknown",
        "invalid_request" => "invalid_request",
        "worker_error" => "worker_error",
        "protocol_error" => "protocol_error",
        "invalid_query" => "invalid_query",
        "lan_disabled" => "lan_disabled",
        "already_started" => "already_started",
        // The other two phase refusals of a lifecycle verb. They are the same
        // known answer as `already_started` — the slice is `Starting` or
        // `Stopping` in this process, so the call was refused and owns nothing —
        // and the management surface answers all three with `409`. Flattening
        // them into `request_failed` would say "the gateway refused" without
        // saying *why*, and lose the difference from a bind or NAT failure that
        // may have left state behind.
        "already_starting" => "already_starting",
        "already_stopping" => "already_stopping",
        // A second gateway over the same lease file. Named like its in-process
        // sibling `already_started` so a script can tell "another gateway is
        // serving this slice" from a generic request failure, and so it is not
        // mistaken for `lan_lock` (which means the lock *file* is unusable).
        "lan_already_running" => "lan_already_running",
        // The lock file itself cannot be created or opened: a defect of *this*
        // machine's configuration, distinct from a peer holding the lock. Its
        // operator action is different (fix the path or its permissions, not
        // stop another gateway), so the name must survive the catch-all too.
        "lease_lock" => "lease_lock",
        "stop_incomplete" => "stop_incomplete",
        "lan_lock" => "lan_lock",
        "bind_failed" => "bind_failed",
        "nat_foreign_table" => "nat_foreign_table",
        "nat_readback" => "nat_readback",
        "lease_corrupt" => "lease_corrupt",
        "lease_persist" => "lease_persist",
        "pool_exhausted" => "pool_exhausted",
        "invalid_lan_config" => "invalid_lan_config",
        // `outcome_unknown` and `lifecycle_busy` are not failures of the call: a
        // `lan start`/`stop` that timed out may still take effect. They are
        // preserved verbatim so the CLI can report them as unresolved instead of
        // flattening them into `request_failed` and inviting a retry.
        "outcome_unknown" => "outcome_unknown",
        "lifecycle_busy" => "lifecycle_busy",
        // Authentication and administrator-account refusals. The remote
        // `loimi admin` commands and WebUI copy depend on the exact word:
        // flattening `locked` or `totp_required` into `request_failed` hides
        // the one action the operator has.
        "invalid_credentials" => "invalid_credentials",
        "totp_required" => "totp_required",
        "rate_limited" => "rate_limited",
        "locked" => "locked",
        "bootstrap_invalid" => "bootstrap_invalid",
        "bootstrap_unavailable" => "bootstrap_unavailable",
        "username_invalid" => "username_invalid",
        "password_too_short" => "password_too_short",
        "password_too_long" => "password_too_long",
        "password_blocklisted" => "password_blocklisted",
        "totp_already_enabled" => "totp_already_enabled",
        "totp_not_pending" => "totp_not_pending",
        "totp_not_enabled" => "totp_not_enabled",
        "invalid_totp_code" => "invalid_totp_code",
        "session_not_found" => "session_not_found",
        "csrf_failed" => "csrf_failed",
        "origin_invalid" => "origin_invalid",
        "bearer_required" => "bearer_required",
        "tls_required" => "tls_required",
        "not_configured" => "not_configured",
        "already_configured" => "already_configured",
        "username_mismatch" => "username_mismatch",
        "unauthorized" => "unauthorized",
        // The five record refusals (B8/B9). Without these rows a `409` the gateway
        // classified -- a readable record another namespace incarnation wrote, an
        // earlier build's default record this build never opens, a pre-global baseline
        // file -- arrived at the CLI as `request_failed`, which is the same flattening
        // the envelope was fixed to stop doing: the operator was told "the request
        // failed" about a state with a named repair. The words are read from core's
        // table, so this whitelist cannot drift from `RECORD_REFUSALS`.
        _ if loimi_core::lan::refusal_facts(value).is_some() => {
            loimi_core::lan::refusal_facts(value)
                .expect("checked immediately above")
                .kind
        }
        _ => "request_failed",
    }
}

/// Decode a complete response body from its headers. Kept as the pure
/// counterpart of the streaming [`read_response`]: framing rules live in
/// [`framing_from`], so the two cannot disagree about chunked vs length.
#[cfg(test)]
fn decode_body(headers: &str, body: &[u8]) -> Result<Vec<u8>, Error> {
    match framing_from(headers)? {
        Framing::Chunked => decode_chunked(body),
        Framing::Length(length) => {
            if body.len() < length {
                return Err(Error::new("client_http", "short HTTP response body"));
            }
            Ok(body[..length].to_vec())
        }
        Framing::Close => Ok(body.to_vec()),
    }
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, Error> {
    let mut offset = 0_usize;
    let mut decoded = Vec::new();
    loop {
        let line_end = body
            .get(offset..)
            .and_then(|remaining| remaining.windows(2).position(|window| window == b"\r\n"))
            .map(|relative_end| offset + relative_end)
            .ok_or_else(|| Error::new("client_http", "malformed chunk header"))?;
        let line = std::str::from_utf8(&body[offset..line_end])
            .map_err(|_| Error::new("client_http", "invalid chunk size"))?;
        let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| Error::new("client_http", "invalid chunk size"))?;
        offset = line_end + 2;
        if size == 0 {
            return Ok(decoded);
        }
        let end = offset
            .checked_add(size)
            .filter(|end| {
                body.get(*end..)
                    .is_some_and(|tail| tail.starts_with(b"\r\n"))
            })
            .ok_or_else(|| Error::new("client_http", "truncated chunk body"))?;
        if decoded.len().checked_add(size) > Some(MAX_RESPONSE_BYTES) {
            return Err(Error::new("client_http", "status response exceeds 1 MiB"));
        }
        decoded.extend_from_slice(&body[offset..end]);
        offset = end + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_conflicts_are_distinct() {
        for stage in ["proxy_refresh", "proxy_select", "proxy_control"] {
            assert_eq!(client_stage(Some(stage)), stage);
        }
        for kind in [
            "proxy_busy",
            "proxy_offline",
            "proxy_storage",
            "proxy_rejected",
            "revision_conflict",
        ] {
            assert_eq!(client_kind(kind), kind);
        }
    }
    #[test]
    fn preserves_named_network_error_kinds_from_http() {
        for (http_status, kind) in [
            ("409 Conflict", "irreversible_unconfirmed"),
            ("409 Conflict", "self_lock"),
            ("404 Not Found", "plan_not_found"),
            ("503 Service Unavailable", "ack_unknown"),
            ("400 Bad Request", "invalid_request"),
            ("404 Not Found", "operation_not_found"),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let body =
                format!(r#"{{"stage":"network_apply","kind":"{kind}","error":"named failure"}}"#);
            let responder = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                }
                // Drain the declared body before answering: the client writes
                // headers then body as separate writes, so replying early closes
                // the socket under its `write_all` and the failure under test
                // becomes a broken pipe instead of the envelope.
                let declared = String::from_utf8_lossy(&request)
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("Content-Length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let head = request
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .expect("headers parsed above")
                    + 4;
                while request.len() < head + declared {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0, "client closed before writing the body");
                    request.extend_from_slice(&buffer[..size]);
                }
                eprintln!(
                    "DBG declared={declared} head={head} len={} req={:?}",
                    request.len(),
                    String::from_utf8_lossy(&request)
                );
                write!(
                    stream,
                    "HTTP/1.1 {http_status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                // Half-close and drain to EOF before dropping the socket. A plain
                // `drop` here can emit RST while the client still has bytes in
                // flight, and the client then reports "connection reset" instead
                // of decoding the envelope this test is about.
                stream.shutdown(std::net::Shutdown::Write).unwrap();
                let mut rest = Vec::new();
                let _ = stream.read_to_end(&mut rest);
            });
            let error = request(address, "token", "GET", "/api/v1/status", None).unwrap_err();
            assert_eq!(error.kind(), Some(kind));
            assert!(error.message().contains("named failure"));
            responder.join().unwrap();
        }
    }

    /// M5 at the client seam: the CLI must not flatten an unknown lifecycle
    /// outcome into a generic request failure.
    ///
    /// Both tables have a catch-all (`client_status` / `request_failed`), so a
    /// kind they forget silently loses the distinction an operator needs:
    /// `request_failed` reads as "the gateway refused", which invites the retry
    /// that `outcome_unknown` exists to prevent. Asserted on the tables
    /// themselves — the wire path is covered by
    /// `preserves_named_network_error_kinds_from_http`.
    #[test]
    fn keeps_lifecycle_unknown_outcome_and_busy_kinds_distinct() {
        assert_eq!(
            client_stage(Some("lan_outcome_unknown")),
            "lan_outcome_unknown"
        );
        for kind in ["outcome_unknown", "lifecycle_busy"] {
            assert_eq!(
                client_kind(kind),
                kind,
                "{kind} must survive the catch-all so the CLI can report it as unresolved"
            );
        }
        // A second gateway over the same lease file is a *named conflict*, not a
        // generic request failure: `request_failed` reads as "the gateway
        // refused", and a script that retries it will retry a conflict nothing
        // resolves. It is also distinct from `lan_lock`, which means the lock
        // file itself is unusable — a defect of this gateway, not a peer.
        assert_eq!(client_kind("lan_already_running"), "lan_already_running");
        assert_ne!(client_kind("lan_already_running"), "lan_lock");
        assert_ne!(client_kind("lan_already_running"), "already_started");
        assert_eq!(client_stage(Some("lan_start")), "lan_start");

        // The lock file being unusable is its own named failure. It is *not*
        // unresolved — the lock was never taken, so nothing is in flight — but it
        // is also not `request_failed`: its operator action (fix the path or its
        // permissions) differs from "another gateway is serving this slice"
        // (`lan_already_running`) and from a bind or NAT failure that may have
        // left state behind (`bind_failed`).
        assert_eq!(client_kind("lease_lock"), "lease_lock");
        assert_ne!(client_kind("lease_lock"), "request_failed");
        assert_ne!(client_kind("lease_lock"), "lan_already_running");
        assert_ne!(client_kind("lease_lock"), "lan_lock");

        // The distinction the retry contract rests on: an unknown outcome must
        // not be reachable by any word meaning "the gateway said no".
        for known in [
            "already_started",
            "already_starting",
            "already_stopping",
            "lan_disabled",
            "lan_already_running",
            "lease_lock",
            "stop_incomplete",
        ] {
            assert_eq!(
                client_kind(known),
                known,
                "{known} must survive the catch-all under its own name"
            );
            assert_ne!(
                client_kind(known),
                "outcome_unknown",
                "{known} is a known refusal and must stay a plain failure"
            );
        }
    }

    /// The record refusals survive the client's catch-all, by core's own table.
    ///
    /// Without these rows a `409` the gateway classified -- a readable record another
    /// namespace incarnation wrote, an earlier build's default record this build never
    /// opens, a pre-global baseline file -- arrived at the CLI as `request_failed`:
    /// the same flattening the HTTP envelope was fixed to stop doing, one layer down.
    /// Asserted on the tables *and* derived from `RECORD_REFUSALS`, so a sixth row
    /// added to core cannot be silently dropped here.
    #[test]
    fn keeps_every_classified_record_refusal_distinct() {
        for facts in loimi_core::lan::RECORD_REFUSALS {
            assert_eq!(
                client_kind(facts.kind),
                facts.kind,
                "{} must survive the catch-all: its operator action is {}",
                facts.kind,
                facts.operator_action
            );
            assert_ne!(client_kind(facts.kind), "request_failed");
            assert_ne!(
                client_kind(facts.kind),
                "outcome_unknown",
                "{} is a known refusal, not an unknown outcome",
                facts.kind
            );
        }
        // ... and the boundary is unchanged: the record failures beside the classified
        // five keep their existing shape, so this is a classification and not a
        // relaxation.
        for kind in [
            "forwarding_state",
            "forwarding_write",
            "forwarding_readback",
            "forwarding_foreign",
            "source_validation_state",
            "source_validation_foreign",
            "source_validation_override",
        ] {
            assert_eq!(client_kind(kind), "request_failed", "{kind}");
        }
    }

    #[test]
    fn decodes_multiple_chunked_body_segments() {
        let body =
            decode_chunked(b"a\r\n0123456789\r\n4;extension=value\r\ntest\r\n0\r\n\r\n").unwrap();
        assert_eq!(body, b"0123456789test");
    }

    #[test]
    fn decodes_chunked_response_headers_and_body() {
        let headers = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        let body = decode_body(headers, b"2\r\n{}\r\n0\r\n\r\n").unwrap();
        assert_eq!(body, b"{}");
    }

    fn target_config(tls: &str) -> Config {
        Config::parse(&format!(
            r#"schema 1
management {{
    listen "0.0.0.0:8787"
    token "0123456789abcdef0123456789abcdef"
    allow-remote #true
    state-dir "/tmp/loimi-client-test"
    tls {{ {tls} }}
}}
dns {{ upstream "192.0.2.1:53"; }}
"#
        ))
        .unwrap()
    }

    /// Remote CLI endpoint resolution: HTTPS/SNI/CA/Host and the loopback-only
    /// plaintext rule. There is no skip-verification option.
    #[test]
    fn remote_target_resolves_https_sni_ca_and_refuses_plaintext_remote() {
        let config = target_config(r#"server-name "gw.example""#);
        let config_path = Path::new("/etc/loimi/loomi.kdl");

        // Explicit remote URL: https, Host from URL, SNI from tls.server-name.
        let target = remote_target(
            &config,
            config_path,
            Some("https://203.0.113.5:8787"),
            Some(Path::new("/etc/ssl/ca.pem")),
        )
        .unwrap();
        assert_eq!(target.url, "https://203.0.113.5:8787");
        assert_eq!(target.host_header, "203.0.113.5:8787");
        assert_eq!(target.server_name, "gw.example");
        assert_eq!(target.address, "203.0.113.5:8787");
        assert!(target.https);
        assert_eq!(target.ca.as_deref(), Some(Path::new("/etc/ssl/ca.pem")));

        // A DNS name in --server is connected to by name; default port 443 is
        // omitted from Host, a non-default port is kept.
        let target = remote_target(&config, config_path, Some("https://gw.example"), None).unwrap();
        assert_eq!(target.host_header, "gw.example");
        assert_eq!(target.address, "gw.example:443");
        assert_eq!(target.url, "https://gw.example");

        // Plain HTTP is allowed only for loopback; a remote host is refused
        // before connecting.
        for server in ["http://203.0.113.5:8787", "http://gw.example:8787"] {
            let error = match remote_target(&config, config_path, Some(server), None) {
                Ok(_) => panic!("plaintext remote target accepted: {server}"),
                Err(error) => error,
            };
            assert_eq!(error.stage(), "client_target");
            assert!(error.message().contains("https"), "{}", error.message());
        }
        assert!(remote_target(&config, config_path, Some("http://127.0.0.1:8787"), None).is_ok());
        assert!(remote_target(&config, config_path, Some("http://[::1]:8787"), None).is_ok());

        // URLs carrying credentials, paths, queries or fragments are refused.
        for server in [
            "https://user:pw@gw.example:8787",
            "https://gw.example:8787/api",
            "https://gw.example:8787?x=1",
            "ftp://gw.example:8787",
        ] {
            assert!(
                remote_target(&config, config_path, Some(server), None).is_err(),
                "{server}"
            );
        }

        // Without --server the endpoint is derived from listen + tls; the
        // wildcard listen resolves to loopback. No --ca means the self-signed
        // anchor in the state dir is used when it exists.
        let target = remote_target(&config, config_path, None, None).unwrap();
        assert_eq!(target.url, "https://127.0.0.1:8787");
        assert_eq!(target.server_name, "gw.example");
        assert_eq!(target.ca, None, "no anchor exists in the test state dir");

        // A plaintext loopback config derives http://.
        let plain = Config::parse(
            r#"schema 1
management { listen "127.0.0.1:8787"; token "0123456789abcdef0123456789abcdef"; }
dns { upstream "192.0.2.1:53"; }
"#,
        )
        .unwrap();
        let target = remote_target(&plain, config_path, None, None).unwrap();
        assert_eq!(target.url, "http://127.0.0.1:8787");
        assert!(!target.https);
    }

    #[test]
    fn remote_target_uses_configured_ca_file_and_trusts_state_dir_self_signed() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let config_path = dir.path().join("loomi.kdl");
        let mut config = target_config(r#"server-name "gw.example""#);
        // Derive the state dir from the config location instead of the test
        // template's /tmp path.
        config.management.state_dir = None;
        let target = remote_target(&config, &config_path, None, None).unwrap();
        assert_eq!(target.ca, None, "no generated anchor yet");

        // Once the self-signed anchor exists in the derived state dir, same-host
        // CLI trusts it without --ca.
        crate::state::ensure_private_dir(&state).unwrap();
        std::fs::write(state.join("tls-self-signed.cert.der"), b"placeholder").unwrap();
        let target = remote_target(&config, &config_path, None, None).unwrap();
        assert_eq!(target.ca, Some(state.join("tls-self-signed.cert.der")));

        // An explicit management.tls.ca-file is the default anchor for every
        // command, and an explicit --ca overrides it.
        let mut with_ca = config.clone();
        with_ca.management.tls.as_mut().unwrap().ca_file = Some("/etc/ssl/loomi-ca.pem".into());
        let target = remote_target(&with_ca, &config_path, None, None).unwrap();
        assert_eq!(
            target.ca.as_deref(),
            Some(Path::new("/etc/ssl/loomi-ca.pem"))
        );
        let target = remote_target(
            &with_ca,
            &config_path,
            Some("https://gw.example:8787"),
            Some(Path::new("/tmp/override.pem")),
        )
        .unwrap();
        assert_eq!(target.ca.as_deref(), Some(Path::new("/tmp/override.pem")));
    }

    /// Auth refusals keep their names through the CLI error mapping.
    #[test]
    fn auth_stages_and_kinds_survive_the_client_tables() {
        for stage in [
            "authentication",
            "auth_login",
            "auth_bootstrap",
            "auth_password",
            "auth_totp",
            "auth_sessions",
            "auth_admin",
            "auth_storage",
            "auth_csrf",
        ] {
            assert_eq!(client_stage(Some(stage)), stage);
        }
        for kind in [
            "invalid_credentials",
            "totp_required",
            "rate_limited",
            "locked",
            "bootstrap_invalid",
            "bootstrap_unavailable",
            "username_invalid",
            "password_too_short",
            "password_too_long",
            "password_blocklisted",
            "totp_already_enabled",
            "totp_not_pending",
            "totp_not_enabled",
            "invalid_totp_code",
            "session_not_found",
            "csrf_failed",
            "origin_invalid",
            "bearer_required",
            "tls_required",
            "not_configured",
            "already_configured",
            "username_mismatch",
            "unauthorized",
        ] {
            assert_eq!(client_kind(kind), kind, "{kind}");
            assert_ne!(client_kind(kind), "request_failed", "{kind}");
        }
    }
}
