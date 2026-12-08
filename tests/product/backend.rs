use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

struct Server {
    child: std::process::Child,
    address: String,
    _dir: tempfile::TempDir,
    config: std::path::PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_address() -> String {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string()
}

fn config_text(address: &str, upstream: &str) -> String {
    format!(
        r#"version = 1
[management]
listen = "{address}"
token = "{TOKEN}"
[dns]
upstreams = ["{upstream}"]
timeout_ms = 500
"#
    )
}

fn start_server(address: String, upstream: String) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.toml");
    std::fs::write(&config, config_text(&address, &upstream)).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .arg("--config")
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    Server {
        child,
        address,
        _dir: dir,
        config,
    }
}

fn http(
    address: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body = body.unwrap_or("");
    let authorization = token
        .map(|value| format!("Authorization: Bearer {value}\r\n"))
        .unwrap_or_default();
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (headers, payload) = response.split_once("\r\n\r\n").unwrap();
    let status = headers
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (
        status,
        serde_json::from_str(payload).unwrap_or_else(|_| json!({"raw": payload})),
    )
}

fn http_raw(address: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn wait_ready(server: &mut Server) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        assert!(
            server.child.try_wait().unwrap().is_none(),
            "serve exited before readiness"
        );
        if let Ok((status, _)) =
            std::panic::catch_unwind(|| http(&server.address, "GET", "/healthz", None, None))
            && status == 200
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!("server readiness timed out");
}

fn spawn_dns() -> (String, std::thread::JoinHandle<()>) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let address = socket.local_addr().unwrap().to_string();
    let thread = std::thread::spawn(move || {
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
        response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34]);
        socket.send_to(&response, peer).unwrap();
    });
    (address, thread)
}

#[test]
fn public_http_and_cli_contract_work_end_to_end() {
    let (upstream, dns) = spawn_dns();
    let mut server = start_server(free_address(), upstream.clone());
    wait_ready(&mut server);
    let (status, health) = http(&server.address, "GET", "/healthz", None, None);
    assert_eq!(status, 200);
    assert_eq!(health["status"], "ok");
    assert_eq!(
        health["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );
    assert!(health["captured_at"].is_string());

    for path in [
        "/api/v1/status",
        "/api/v1/network/interfaces",
        "/api/v1/dns/resolve",
    ] {
        let (status, error) = http(&server.address, "GET", path, None, None);
        assert_eq!(status, 401, "{path}");
        assert_eq!(error["stage"], "authentication");
        assert_eq!(error["status"], "failed");
        assert!(error["captured_at"].is_string());
        assert_eq!(
            error["source_revision"],
            format!("loimi-{}", env!("CARGO_PKG_VERSION"))
        );
    }
    let (status, _) = http(
        &server.address,
        "GET",
        "/api/v1/status",
        Some("wrong-token"),
        None,
    );
    assert_eq!(status, 401);

    let raw_status = http_raw(
        &server.address,
        &format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(raw_status.matches("\"schema_version\"").count(), 1);

    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 405);
    assert_eq!(error["schema_version"], 1);
    assert_eq!(error["status"], "failed");
    assert_eq!(error["stage"], "http_method");
    assert_eq!(error["kind"], "method_not_allowed");
    assert_eq!(error["error"], "method not allowed");
    assert!(error["captured_at"].is_string());
    assert_eq!(
        error["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );

    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(&"x".repeat(65 * 1024)),
    );
    assert_eq!(status, 413);
    assert_eq!(error["schema_version"], 1);
    assert_eq!(error["status"], "failed");
    assert_eq!(error["stage"], "request_json");
    assert_eq!(error["kind"], "payload_too_large");
    assert_eq!(error["error"], "request body too large");
    assert!(error["captured_at"].is_string());
    assert_eq!(
        error["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );

    let (status, status_body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    assert_eq!(status, 200);
    assert_eq!(status_body["schema_version"], 1);
    assert_eq!(status_body["version"], env!("CARGO_PKG_VERSION"));
    assert!(status_body["captured_at"].is_string());
    assert_eq!(
        status_body["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );
    let components = status_body["components"].as_array().unwrap();
    assert_eq!(
        components
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["gateway", "network", "dns"]
    );
    assert_eq!(components[0]["state"], "运行中");
    assert!(matches!(
        components[1]["state"].as_str(),
        Some("运行中" | "降级")
    ));
    assert_eq!(components[2]["state"], "未知");
    assert!(
        components
            .iter()
            .all(|item| item["reason"].is_string() && item["observed_at"].is_string())
    );
    assert!(status_body["started_at"].is_string());
    assert!(status_body["uptime_seconds"].is_u64());
    assert!(status_body["network"]["interface_count"].as_u64().unwrap() > 0);
    assert_eq!(status_body["dns"]["upstreams"], json!([upstream]));

    let (status, interfaces) = http(
        &server.address,
        "GET",
        "/api/v1/network/interfaces",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert!(interfaces["captured_at"].is_string());
    assert_eq!(
        interfaces["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );
    let loopback = interfaces["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lo")
        .unwrap();
    assert_eq!(loopback["id"], "if-lo");
    assert_eq!(loopback["kind"], "loopback");
    assert_eq!(loopback["link_state"], "up");
    assert_eq!(loopback["state"], Value::Null);
    assert!(loopback["mtu"].is_u64());
    assert!(loopback["observed_at"].is_string());
    assert!(
        loopback["addresses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|address| address["address"] == "127.0.0.1")
    );

    let (status, resolved) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(r#"{"name":"example.test","record_type":"A"}"#),
    );
    assert_eq!(status, 200);
    assert_eq!(
        resolved["answers"],
        json!([{"address":"93.184.216.34","ttl":60}])
    );
    assert_eq!(resolved["upstream"], upstream);
    assert_eq!(resolved["outcome"], "noerror");
    assert!(resolved["error"].is_null());
    assert!(resolved["captured_at"].is_string());
    assert_eq!(
        resolved["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );
    assert!(resolved["elapsed_ms"].is_u64());
    let (_, status_after) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    assert_eq!(status_after["dns"]["last_query"]["success"], true);
    assert_eq!(status_after["dns"]["last_query"]["answer_count"], 1);
    assert!(
        status_after["components"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "dns" && item["state"] == "运行中")
    );

    let (status, invalid) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(r#"{"name":"bad name","record_type":"A"}"#),
    );
    assert_eq!(status, 400);
    assert_eq!(invalid["stage"], "dns_query");
    assert_eq!(invalid["kind"], "invalid_query");
    assert_eq!(invalid["outcome"], "invalid_query");
    let (status, malformed) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some("{"),
    );
    assert_eq!(status, 400);
    assert_eq!(malformed["stage"], "request_json");

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("status")
        .arg("--config")
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli_status["schema_version"], 1);
    assert_eq!(cli_status["version"], env!("CARGO_PKG_VERSION"));
    dns.join().unwrap();
}

#[test]
fn dns_failure_has_named_outcome_and_error_kind() {
    let silent_upstream = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream = silent_upstream.local_addr().unwrap().to_string();
    let mut server = start_server(free_address(), upstream);
    wait_ready(&mut server);
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(r#"{"name":"example.test","record_type":"A"}"#),
    );
    assert_eq!(status, 502);
    assert_eq!(error["stage"], "dns_upstream");
    assert_eq!(error["kind"], "upstream_unreachable");
    assert_eq!(error["outcome"], "upstream_unreachable");
    assert!(error["error"].is_string());
    let (_, status_after) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    let last_query = &status_after["dns"]["last_query"];
    assert_eq!(last_query["success"], false);
    assert_eq!(last_query["answer_count"], 0);
    assert_eq!(last_query["error_stage"], "dns_upstream");
    assert!(last_query["elapsed_ms"].as_u64().unwrap() >= 100);
}

#[test]
fn cli_decodes_chunked_status_response() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let responder = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            let size = stream.read(&mut buffer).unwrap();
            assert!(size > 0, "CLI closed before sending request headers");
            request.extend_from_slice(&buffer[..size]);
        }
        let body = r#"{"schema_version":1,"version":"chunked"}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        for chunk in [&body[..10], &body[10..]] {
            write!(stream, "{:x}\r\n{chunk}\r\n", chunk.len()).unwrap();
        }
        write!(stream, "0\r\n\r\n").unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.toml");
    std::fs::write(&config, config_text(&address, "127.0.0.1:9")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("status")
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["version"], "chunked");
    responder.join().unwrap();
}

#[test]
fn cli_validation_failure_is_structured_and_nonzero() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("invalid.toml");
    std::fs::write(
        &config,
        config_text("127.0.0.1:8080", "1.1.1.1:53").replace(TOKEN, "short"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("status")
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["status"], "failed");
    assert_eq!(error["stage"], "config_token");
}
