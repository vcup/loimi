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
        return Err(response_error(status, &payload));
    }
    Ok(payload)
}

/// Turn a non-200 management envelope into a CLI error, keeping the facts the
/// gateway sent instead of flattening them into prose.
///
/// `kind` is preferred; a seam that had no explicit kind still sets `outcome`, and
/// the API falls back to the stage as the kind, so all three are tried through the
/// same table. Structured `details` (the `operator_action` a script needs, a
/// `status_path`, a revision) are appended in a bounded `key=value` list, with
/// credential-shaped keys and URL values omitted: the CLI error type carries only
/// stage/kind/message, and dropping the details entirely is what made a named
/// refusal arrive with no next step. Secrets are never echoed even when a server
/// puts one in `details`.
fn response_error(status: &str, payload: &Value) -> Error {
    let stage = client_stage(payload.get("stage").and_then(Value::as_str));
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .get("outcome")
                .and_then(Value::as_str)
                .filter(|outcome| !matches!(*outcome, "noerror" | "unknown"))
        })
        .map(client_kind);
    let message = payload
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("request failed");
    let details = detail_summary(payload.get("details"));
    let mut error = Error::new(
        stage,
        match details {
            Some(details) => format!("HTTP {status}: {message} (details: {details})"),
            None => format!("HTTP {status}: {message}"),
        },
    );
    if let Some(kind) = kind {
        error = error.with_kind(kind);
    }
    error
}

/// Scalar `details` as one bounded `key=value` list. Nested values are omitted:
/// a secret inside an innocuously named nested object would bypass the key-name
/// check, and the fact an operator needs (`status_path`, `retry`, a revision)
/// is top-level. Credential-shaped keys and URL-bearing values are omitted,
/// matching the terminal projection's redaction rule.
fn detail_summary(details: Option<&Value>) -> Option<String> {
    let mut parts = Vec::new();
    let mut length = 0_usize;
    const LIMIT: usize = 400;
    for (key, value) in details?.as_object()? {
        let lower = key.to_ascii_lowercase();
        if [
            "token",
            "password",
            "secret",
            "credential",
            "authorization",
            "cookie",
            "url",
        ]
        .iter()
        .any(|word| lower.contains(word))
        {
            continue;
        }
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Bool(true) => "yes".into(),
            Value::Bool(false) => "no".into(),
            Value::Number(number) => number.to_string(),
            Value::Null => continue,
            // Nested objects/arrays are omitted rather than rendered: a secret
            // inside an innocuously named nested value would bypass the
            // key-name check, and the structured fact an operator needs is the
            // top-level `status_path`/`retry`/`revision`, not a whole object.
            _ => continue,
        };
        if text.contains("://") || text.to_ascii_lowercase().contains("bearer ") {
            continue;
        }
        let text: String = text.chars().take(120).collect();
        let piece = format!("{key}={text}");
        if length + piece.len() > LIMIT {
            parts.push("…".into());
            break;
        }
        length += piece.len() + 2;
        parts.push(piece);
    }
    (!parts.is_empty()).then(|| parts.join(", "))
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

/// Server stages the CLI keeps as their own word.
///
/// A stage not listed here falls back to `client_status`, which is the client's
/// own failure word: a local transport or JSON error must not look like a server
/// refusal. The list is data, not a match arm, so a stage added to the API is
/// visible in one place instead of being silently flattened into `client_status`.
const STAGES: &[&str] = &[
    "api_router",
    "auth_admin",
    "auth_bootstrap",
    "auth_csrf",
    "auth_login",
    "auth_password",
    "auth_sessions",
    "auth_storage",
    "auth_totp",
    "authentication",
    "bootstrap",
    "completion",
    "config_dns_anchor",
    "config_dns_domain",
    "config_dns_response",
    "config_dns_tls",
    "config_encode",
    "config_init",
    "config_lan",
    "config_listen",
    "config_parse",
    "config_proxy",
    "config_read",
    "config_tls",
    "config_token",
    "config_validation",
    "config_wan",
    "dhcp_client",
    "dns",
    "dns_query",
    "dns_timeout",
    "dns_upstream",
    "dns_worker",
    "dns_zone",
    "governance_state",
    "http_method",
    "http_route",
    "ipv6",
    "lan_apply",
    "lan_bind",
    "lan_dhcp",
    "lan_dns",
    "lan_forwarding",
    "lan_forwarding_state",
    "lan_lease",
    "lan_lease_encode",
    "lan_lease_load",
    "lan_lease_write",
    "lan_lock",
    "lan_nat",
    "lan_netns",
    "lan_outcome_unknown",
    "lan_plan",
    "lan_source_validation",
    "lan_start",
    "lan_stop",
    "lan_worker",
    "listen",
    "maintenance",
    "nat_apply",
    "netlink_timeout",
    "network_address",
    "network_addresses",
    "network_apply",
    "network_cas",
    "network_config",
    "network_link",
    "network_links",
    "network_observe",
    "network_plan",
    "network_plan_lock",
    "network_precondition",
    "network_readback",
    "network_reconcile",
    "network_routes",
    "network_state_dir",
    "network_state_sync",
    "operation_lookup",
    "password_input",
    "plan_json",
    "pppoe",
    "proxy_check",
    "proxy_control",
    "proxy_refresh",
    "proxy_select",
    "quota",
    "request_json",
    "request_query",
    "serve",
    "signal",
    "status_lock",
    "status_time",
    "subscription_config",
    "tcx_order",
    "wan",
    "wan_cleanup",
    "wan_config",
    "wan_dhcp",
    "wan_override",
    "wan_policy",
    "wan_probe",
    "wan_status",
    "wan_waiting",
    "wan_worker",
    "weighted_worker",
];

fn client_stage(value: Option<&str>) -> &'static str {
    let Some(value) = value else {
        return "client_status";
    };
    STAGES
        .iter()
        .copied()
        .find(|stage| *stage == value)
        .unwrap_or("client_status")
}

/// Every `kind` the CLI keeps as its own word instead of `request_failed`.
///
/// A `kind` is the operator's next step: flattening `nat_unavailable` or
/// `source_validation_unconfigured` into `request_failed` turns a named state with
/// a specific repair into "the gateway refused". One table, so a new kind is one
/// line here; the record refusals are added below from core's own table so that
/// list cannot drift either.
const KINDS: &[&str] = &[
    "ack_unknown",
    "activate_failed",
    "address_not_found",
    "address_unavailable",
    "already_configured",
    "already_exists",
    "already_started",
    "already_starting",
    "already_stopping",
    "apply_failed",
    "bearer_required",
    "bind_failed",
    "bootstrap_invalid",
    "bootstrap_unavailable",
    "check_busy",
    "check_failed",
    "check_unavailable",
    "client_quarantined",
    "csrf_failed",
    "dns_applied_cleanup",
    "dns_query",
    "dns_tls",
    "dnssec",
    "forwarding_foreign",
    "forwarding_readback",
    "forwarding_state",
    "forwarding_unavailable",
    "forwarding_write",
    "idempotency_conflict",
    "interface_not_found",
    "invalid_credentials",
    "invalid_destination",
    "invalid_input",
    "invalid_lan_config",
    "invalid_query",
    "invalid_request",
    "invalid_totp_code",
    "irreversible_unconfirmed",
    "lan_already_running",
    "lan_disabled",
    "lan_dns_restart_required",
    "lan_lock",
    "lan_not_running",
    "lan_outcome_unknown",
    "lease_corrupt",
    "lease_invalid",
    "lease_lock",
    "lease_persist",
    "lifecycle_busy",
    "locked",
    "method_not_allowed",
    "nat_ebpf",
    "nat_foreign_table",
    "nat_readback",
    "nat_unavailable",
    "netlink_timeout",
    "not_configured",
    "nxdomain",
    "observe_unknown",
    "operation_needs_recovery",
    "operation_not_found",
    "origin_invalid",
    "outcome_unknown",
    "password_blocklisted",
    "password_input",
    "password_too_long",
    "password_too_short",
    "payload_too_large",
    "permission_denied",
    "plan_expired",
    "plan_mismatch",
    "plan_not_found",
    "pool_exhausted",
    "pppoe_auth_failed",
    "pppoe_check_failed",
    "pppoe_credentials_invalid",
    "pppoe_device_conflict",
    "pppoe_device_missing",
    "pppoe_device_type",
    "pppoe_device_unavailable",
    "pppoe_exited",
    "pppoe_fatal",
    "pppoe_interface_exists",
    "pppoe_interface_invalid",
    "pppoe_kernel_unavailable",
    "pppoe_negotiation_failed",
    "pppoe_observe_failed",
    "pppoe_options_rejected",
    "pppoe_privilege_required",
    "pppoe_signaled",
    "pppoe_spawn_failed",
    "pppoe_state_failed",
    "pppoe_terminated",
    "precondition_failed",
    "preference_conflict",
    "protocol_error",
    "proxy_busy",
    "proxy_offline",
    "proxy_rejected",
    "proxy_storage",
    "rate_limited",
    "readback_mismatch",
    "refused",
    "revision_conflict",
    "route_unavailable",
    "self_lock",
    "servfail",
    "session_not_found",
    "source_validation_foreign",
    "source_validation_foreign_namespace",
    "source_validation_override",
    "source_validation_readback",
    "source_validation_state",
    "source_validation_state_no_namespace",
    "source_validation_unconfigured",
    "source_validation_unknown_interface",
    "source_validation_unreadable",
    "source_validation_write",
    "stop_failed",
    "stop_incomplete",
    "timeout",
    "tls_required",
    "totp_already_enabled",
    "totp_not_enabled",
    "totp_not_pending",
    "totp_required",
    "transport_error",
    "truncated",
    "unauthorized",
    "unavailable",
    "unknown_field",
    "unsupported",
    "upstream_unreachable",
    "username_invalid",
    "username_mismatch",
    "worker_error",
];

fn client_kind(value: &str) -> &'static str {
    if let Some(kind) = KINDS.iter().copied().find(|kind| *kind == value) {
        return kind;
    }
    // The record refusals are read from core's table, so this whitelist cannot
    // drift from `RECORD_REFUSALS`: a readable record another namespace
    // incarnation wrote, an earlier build's default record this build never
    // opens, or a pre-global baseline file keep their own names and action.
    if let Some(facts) = loimi_core::lan::refusal_facts(value) {
        return facts.kind;
    }
    "request_failed"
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
    /// P2-11: every named kind the gateway can send keeps its own word instead
    /// of falling through to `request_failed`.
    ///
    /// These are the words the old hand-written match forgot: each one names a
    /// different operator action (a missing NAT capability, an unconfigured
    /// source-validation ingress, a weighted preference conflict), and
    /// `request_failed` told the operator to retry a state only a fix can clear.
    #[test]
    fn every_named_kind_survives_the_catch_all() {
        for kind in [
            "nat_ebpf",
            "nat_unavailable",
            "nat_foreign_table",
            "nat_readback",
            "source_validation_unconfigured",
            "source_validation_unknown_interface",
            "source_validation_override",
            "source_validation_foreign",
            "source_validation_foreign_namespace",
            "source_validation_state_no_namespace",
            "source_validation_readback",
            "source_validation_unreadable",
            "source_validation_write",
            "preference_conflict",
            "unavailable",
            "forwarding_foreign",
            "forwarding_foreign_namespace",
            "forwarding_legacy_baseline",
            "forwarding_state_no_namespace",
            "forwarding_readback",
            "forwarding_state",
            "forwarding_write",
            "forwarding_unavailable",
            "forwarding_foreign",
            "route_unavailable",
            "address_unavailable",
            "lan_not_running",
            "lan_dns_restart_required",
            "apply_failed",
            "client_quarantined",
            "dns_applied_cleanup",
            "dns_tls",
            "dnssec",
            "invalid_destination",
            "lease_invalid",
            "netlink_timeout",
            "password_input",
            "plan_mismatch",
            "stop_failed",
            "bind_failed",
            "pool_exhausted",
            "transport_error",
        ] {
            assert_eq!(client_kind(kind), kind, "{kind}");
            assert_ne!(client_kind(kind), "request_failed", "{kind}");
        }
        // The catch-all still exists for genuinely unnamed failures.
        assert_eq!(client_kind("something_new"), "request_failed");
    }

    /// A stage the client has no word for is a *client* status failure, never a
    /// fabricated server stage.
    #[test]
    fn unknown_stage_falls_back_to_client_status() {
        assert_eq!(client_stage(Some("not_a_stage")), "client_status");
        assert_eq!(client_stage(None), "client_status");
        for stage in [
            "lan_outcome_unknown",
            "lan_start",
            "config_lan",
            "auth_login",
        ] {
            assert_eq!(client_stage(Some(stage)), stage);
        }
    }

    /// Both tables are sorted and duplicate-free so a new word is visible in one
    /// place and cannot silently shadow another.
    #[test]
    fn classification_tables_are_sorted_and_unique() {
        for (name, table) in [("STAGES", STAGES), ("KINDS", KINDS)] {
            let mut sorted = table.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), table.len(), "{name} has a duplicate");
            assert_eq!(sorted, table, "{name} is not sorted");
        }
    }

    /// A refusal envelope's `details` reach the CLI error message without
    /// credentials or URLs, and `outcome` is tried when `kind` is absent.
    #[test]
    fn refusal_details_and_outcome_reach_the_cli_error() {
        let payload = serde_json::json!({
            "stage": "lan_start",
            "kind": "lan_already_running",
            "error": "one gateway serves one lease file",
            "details": {
                "status_path": "/api/v1/lan/status",
                "operator_action": "fix_lock",
                "retry": "query_status_first",
                "token": "SECRET-TOKEN",
                "url": "https://example.invalid/private",
                "note": "contains bearer abc"
            }
        });
        let error = response_error("409 Conflict", &payload);
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("lan_already_running"));
        let message = error.message();
        for expected in ["status_path=/api/v1/lan/status", "operator_action=fix_lock"] {
            assert!(message.contains(expected), "{message}");
        }
        for secret in ["SECRET-TOKEN", "example.invalid", "bearer"] {
            assert!(!message.contains(secret), "{secret} leaked: {message}");
        }
        assert_eq!(error.kind(), Some("lan_already_running"));

        // An envelope with no `kind` but a named `outcome` keeps that word.
        let outcome_only = serde_json::json!({
            "stage": "lan_start",
            "outcome": "invalid_query",
            "error": "named failure"
        });
        assert_eq!(
            response_error("400 Bad Request", &outcome_only).kind(),
            Some("invalid_query")
        );
        // `noerror` / `unknown` are not failure kinds.
        for outcome in ["noerror", "unknown"] {
            let payload = serde_json::json!({
                "stage": "dns_query",
                "outcome": outcome,
                "error": "named failure"
            });
            assert_eq!(response_error("502 Bad Gateway", &payload).kind(), None);
        }

        // A nested value is omitted, not flattened: an object named `extra`
        // could carry a credential past the key-name check.
        let nested = serde_json::json!({
            "stage": "lan_start",
            "kind": "lan_already_running",
            "error": "named failure",
            "details": {"current": {"path": "/run/loimi/leases.toml"}, "retry": "no"}
        });
        let message = response_error("409 Conflict", &nested).message().to_owned();
        assert!(message.contains("retry=no"), "{message}");
        assert!(!message.contains("leases.toml"), "{message}");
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
        // P2-11: the record failures beside the classified five now keep their
        // own names too. They are distinct from the refusal actions above (a state
        // write/read failure has no "delete the record" action) but they are still
        // named states an operator fixes, not a generic request failure.
        for kind in [
            "forwarding_state",
            "forwarding_write",
            "forwarding_readback",
            "forwarding_foreign",
            "source_validation_state",
            "source_validation_foreign",
            "source_validation_override",
        ] {
            assert_eq!(client_kind(kind), kind, "{kind}");
            assert_ne!(client_kind(kind), "request_failed");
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
