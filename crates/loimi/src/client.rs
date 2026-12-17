use loimi_core::Error;
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub fn status(address: SocketAddr, token: &str) -> Result<Value, Error> {
    request(address, token, "GET", "/api/v1/status", None)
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
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
        .and_then(|_| stream.write_all(&body))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    let mut bytes = Vec::new();
    stream
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(Error::new("client_http", "status response exceeds 1 MiB"));
    }
    let separator = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| Error::new("client_http", "malformed HTTP response"))?;
    let (header_bytes, body) = bytes.split_at(separator + 4);
    let headers = std::str::from_utf8(header_bytes)
        .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?;
    let body = decode_body(headers, body)?;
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

fn decode_body(headers: &str, body: &[u8]) -> Result<Vec<u8>, Error> {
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
        return decode_chunked(body);
    }
    if let Some(length) = content_length {
        if body.len() < length {
            return Err(Error::new("client_http", "short HTTP response body"));
        }
        return Ok(body[..length].to_vec());
    }
    Ok(body.to_vec())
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
}
