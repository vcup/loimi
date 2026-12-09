use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// Serializes the whole lifetime of every test server: port reservation, the
/// child's bind, the traffic, and teardown. `free_address` reserves an
/// ephemeral port and closes the probe socket again, so as soon as a second
/// test can bind in that window both may be handed the same port: one server
/// then loses the bind race ("serve exited before readiness") or a client is
/// routed to the wrong server ("ConnectionReset"). One guard, held from
/// reservation until the `Server` drops, makes the reservation atomic for this
/// process without relying on port luck or retries.
static SERVER_LIFECYCLE: Mutex<()> = Mutex::new(());

fn lock_server_lifecycle() -> MutexGuard<'static, ()> {
    // A panicking test poisons the mutex while unwinding, but unwinding still
    // releases the guard; recovering the inner value therefore cannot deadlock
    // and one failing test does not cascade into every later test.
    SERVER_LIFECYCLE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Server {
    child: std::process::Child,
    address: String,
    _dir: tempfile::TempDir,
    config: std::path::PathBuf,
    state: std::path::PathBuf,
    // Dropped only after `drop` has killed and reaped the child. The port must
    // stay reserved for this test until the child has released it, otherwise
    // the next test could be handed the same port too early.
    _lifecycle: MutexGuard<'static, ()>,
}

impl Server {
    fn port(&self) -> String {
        self.address
            .rsplit_once(':')
            .expect("server address has a port")
            .1
            .to_owned()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Caller must hold the lifecycle guard: the port is only free of competitors
/// while no other server in this process is being allocated or torn down.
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
allow_remote = true
[dns]
upstreams = ["{upstream}"]
timeout_ms = 500
"#
    )
}

/// Starts the management server for one test.
///
/// The lifecycle guard makes the reservation atomic inside this binary, but a
/// second process (a parallel `cargo test`, a CI shard) can still take the port
/// between the reservation and the child's bind. The child reports that as
/// "Address already in use"; that is a lost port, not a defect, so the attempt
/// is retried after releasing the guard. Any other startup reason is real and
/// fails the test immediately.
fn start_server(upstream: String) -> Server {
    let mut last = String::new();
    for _ in 0..16 {
        let mut server = spawn_server(upstream.clone());
        match try_wait_ready(&mut server) {
            Ok(()) => return server,
            Err(reason) if reason.contains("Address already in use") => last = reason,
            Err(reason) => panic!("server failed to start: {reason}"),
        }
        // Dropping the failed attempt kills the child and releases the guard,
        // so the next attempt re-reserves a port without ever holding two.
    }
    panic!("no reserved port stayed free across 16 attempts: {last}");
}

/// Spawns a server on a freshly reserved port while holding the lifecycle
/// guard, which then lives inside the returned `Server`.
fn spawn_server(upstream: String) -> Server {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.toml");
    let state_path = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        format!(
            "{}\n[network]\nstate_path = {:?}\n",
            config_text(&address, &upstream),
            state_path
        ),
    )
    .unwrap();
    Server {
        child: spawn_serve(&config),
        address,
        _dir: dir,
        config,
        state: state_path,
        _lifecycle: lifecycle,
    }
}

fn spawn_serve(config: &std::path::Path) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .arg("--config")
        .arg(config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Replaces the running child with one bound to a wildcard management address.
/// The guard (and therefore the reserved port) is reused rather than
/// re-acquired: the old child is reaped before the new one binds the very same
/// port, so no other test may interleave here.
fn restart_server_with_management(server: &mut Server, management_listen: String) {
    let _ = server.child.kill();
    let _ = server.child.wait();
    std::fs::write(
        &server.config,
        format!(
            "{}\n[network]\nstate_path = {:?}\n",
            config_text(&management_listen, "127.0.0.1:9"),
            server.state
        ),
    )
    .unwrap();
    server.child = spawn_serve(&server.config);
    wait_ready(server);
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
    if let Err(reason) = try_wait_ready(server) {
        panic!("{reason}");
    }
}

/// Readiness probe that reports why the server never became reachable instead
/// of panicking, so callers can distinguish a lost port from a real defect.
fn try_wait_ready(server: &mut Server) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if server.child.try_wait().unwrap().is_some() {
            return Err(format!(
                "serve exited before readiness: {}",
                read_child_stderr(server)
            ));
        }
        if let Ok((status, _)) =
            std::panic::catch_unwind(|| http(&server.address, "GET", "/healthz", None, None))
            && status == 200
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    Err("server readiness timed out".to_string())
}

/// Only meaningful once the child has exited, so the read cannot block.
fn read_child_stderr(server: &mut Server) -> String {
    let mut stderr = String::new();
    if let Some(mut pipe) = server.child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    stderr.trim().to_string()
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
    let server = start_server(upstream.clone());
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
        "/api/v1/network/interfaces/if-lo/config",
        "/api/v1/operations/op-missing",
        "/api/v1/operations?idempotency_key=missing",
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
    let server = start_server(upstream);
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
    // The responder holds a TCP port for the whole test, so it participates in
    // the same port race as a real server and needs the same guard.
    let _lifecycle = lock_server_lifecycle();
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
fn network_config_plan_apply_operation_and_cli_share_one_contract() {
    let server = start_server("127.0.0.1:9".into());

    let (status, config) = http(
        &server.address,
        "GET",
        "/api/v1/network/interfaces/if-lo/config",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(config["config_revision"], "net-0");
    assert_eq!(config["revision_scope"], "network-desired");
    assert_eq!(config["management_binding"]["carries_management"], false);
    assert_eq!(config["actual"]["admin_state"], "up");
    assert!(
        config["actual"]["addresses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["origin"] == "observed")
    );

    let put_body = json!({"expected_revision":"net-0","admin_up":true,"ipv4":{"address":"127.0.0.1","prefixlen":8}}).to_string();
    let (status, saved) = http(
        &server.address,
        "PUT",
        "/api/v1/network/interfaces/if-lo/config",
        Some(TOKEN),
        Some(&put_body),
    );
    assert_eq!(status, 200);
    assert_eq!(saved["config_revision"], "net-1");
    assert_eq!(saved["desired"]["admin_state"], "up");
    assert_eq!(saved["desired"]["addresses"][0]["origin"], "显式");
    assert!(
        saved["actual"]["addresses"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["address"] == "127.0.0.1"
                && item["origin"] == "显式"
                && item["owner"] == "network")
    );

    let (status, conflict) = http(
        &server.address,
        "PUT",
        "/api/v1/network/interfaces/if-lo/config",
        Some(TOKEN),
        Some(&put_body),
    );
    assert_eq!(status, 409);
    assert_eq!(conflict["kind"], "revision_conflict");
    assert_eq!(conflict["details"]["expected_revision"], "net-0");
    assert_eq!(conflict["details"]["current_revision"], "net-1");
    assert_eq!(conflict["details"]["current"]["config_revision"], "net-1");

    let before_plan = std::fs::read(&server.state).unwrap();
    let plan_body = json!({"interface_id":"if-lo","expected_revision":"net-1","change":{"action":"admin_up","admin_up":true,"ipv4":null,"replace_target":null}}).to_string();
    let (status, plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(&plan_body),
    );
    assert_eq!(status, 200);
    assert!(plan["plan_id"].as_str().unwrap().starts_with("plan-"));
    assert_eq!(plan["plan_hash"].as_str().unwrap().len(), 64);
    assert_eq!(plan["expected_revision"], "net-1");
    assert_eq!(plan["self_lock"]["blocked"], false);
    assert_eq!(std::fs::read(&server.state).unwrap(), before_plan);

    let apply_body = json!({"plan_id":plan["plan_id"],"expected_revision":"net-1","idempotency_key":"product-key"}).to_string();
    let (status, operation) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/apply",
        Some(TOKEN),
        Some(&apply_body),
    );
    assert_eq!(status, 200);
    assert_eq!(operation["phase"], "applied");
    assert_eq!(operation["effects"]["persisted"]["status"], "completed");
    assert_eq!(operation["effects"]["applied"]["status"], "completed");
    assert_eq!(operation["effects"]["actual"]["status"], "completed");
    assert_eq!(operation["revisions"]["persisted"], "net-1");
    assert_eq!(operation["record"]["persists_across_restart"], true);

    let (status, replay) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/apply",
        Some(TOKEN),
        Some(&apply_body),
    );
    assert_eq!(status, 200);
    assert_eq!(replay["id"], operation["id"]);
    let (status, by_key) = http(
        &server.address,
        "GET",
        "/api/v1/operations?idempotency_key=product-key",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(by_key["id"], operation["id"]);
    let (status, by_id) = http(
        &server.address,
        "GET",
        &format!("/api/v1/operations/{}", operation["id"].as_str().unwrap()),
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(by_id["phase"], "applied");

    let (status, missing) = http(
        &server.address,
        "GET",
        "/api/v1/operations/op-missing",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 404);
    assert_eq!(missing["kind"], "operation_not_found");
    assert!(
        missing["error"]
            .as_str()
            .unwrap()
            .contains("does not prove")
    );

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["interface-config", "if-lo", "get", "--config"])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_config: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli_config["config_revision"], "net-1");

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "plan",
            "if-lo",
            "admin-up",
            "--expected-revision",
            "net-1",
            "--admin-up",
            "true",
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "apply",
            "if-lo",
            "--plan-id",
            cli_plan["plan_id"].as_str().unwrap(),
            "--idempotency-key",
            "cli-key",
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_operation: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli_operation["phase"], "applied");
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "operation-status",
            "--id",
            cli_operation["id"].as_str().unwrap(),
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli_status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli_status["id"], cli_operation["id"]);

    let (status, interfaces) = http(
        &server.address,
        "GET",
        "/api/v1/network/interfaces",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    let loopback = interfaces["interfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "lo")
        .unwrap();
    assert_eq!(loopback["state"], Value::Null);
    assert_eq!(loopback["link_state"], "up");
    let (status, reconciled) = http(
        &server.address,
        "POST",
        "/api/v1/network/reconcile",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200);
    assert_eq!(reconciled["operations"], json!([]));
    assert_eq!(reconciled["failures"], json!([]));
}

#[test]
fn concurrent_network_cas_and_idempotent_apply_are_serialized() {
    let server = start_server("127.0.0.1:9".into());
    let address = server.address.clone();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
    let mut threads = Vec::new();
    for _ in 0..12 {
        let address = address.clone();
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            let body = json!({
                "expected_revision": "net-0",
                "admin_up": true,
                "ipv4": {"address": "127.0.0.1", "prefixlen": 8}
            })
            .to_string();
            barrier.wait();
            http(
                &address,
                "PUT",
                "/api/v1/network/interfaces/if-lo/config",
                Some(TOKEN),
                Some(&body),
            )
            .0
        }));
    }
    let statuses = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(statuses.iter().filter(|status| **status == 200).count(), 1);
    assert_eq!(
        statuses.iter().filter(|status| **status == 409).count(),
        11,
        "{statuses:?}"
    );

    let (status, plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(
            &json!({
                "interface_id": "if-lo",
                "expected_revision": "net-1",
                "change": {
                    "action": "admin_up",
                    "admin_up": true,
                    "ipv4": null,
                    "replace_target": null
                }
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200);
    let body = json!({
        "plan_id": plan["plan_id"],
        "expected_revision": "net-1",
        "idempotency_key": "concurrent-replay"
    })
    .to_string();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let mut threads = Vec::new();
    for _ in 0..8 {
        let address = server.address.clone();
        let body = body.clone();
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            http(
                &address,
                "POST",
                "/api/v1/network/interfaces/if-lo/apply",
                Some(TOKEN),
                Some(&body),
            )
        }));
    }
    let operations = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    for (status, operation) in &operations {
        assert_eq!(*status, 200, "{operation}");
        assert_eq!(operation["phase"], "applied");
        assert_eq!(operation["id"], operations[0].1["id"]);
    }
    let (status, other_plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(
            &json!({
                "interface_id": "if-lo",
                "expected_revision": "net-1",
                "change": {
                    "action": "ipv4_add",
                    "admin_up": null,
                    "ipv4": {"address": "127.0.0.1", "prefixlen": 8},
                    "replace_target": null
                }
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200);
    let (status, conflict) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/apply",
        Some(TOKEN),
        Some(
            &json!({
                "plan_id": other_plan["plan_id"],
                "expected_revision": "net-1",
                "idempotency_key": "concurrent-replay"
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 409);
    assert_eq!(conflict["kind"], "idempotency_conflict");
}

#[test]
fn irreversible_http_apply_requires_explicit_confirmation() {
    let server = start_server("127.0.0.1:9".into());
    let (status, plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(
            &json!({
                "interface_id": "if-lo",
                "expected_revision": "net-0",
                "change": {
                    "action": "ipv4_replace",
                    "admin_up": null,
                    "ipv4": {"address": "127.0.0.2", "prefixlen": 8},
                    "replace_target": {"address": "127.0.0.1", "prefixlen": 8}
                }
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200);
    assert_eq!(plan["irreversible_points"].as_array().unwrap().len(), 1);
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/apply",
        Some(TOKEN),
        Some(&json!({"plan_id": plan["plan_id"], "idempotency_key": "unconfirmed"}).to_string()),
    );
    assert_eq!(status, 409, "{error}");
    assert_eq!(error["kind"], "irreversible_unconfirmed");
    assert!(
        !server.state.exists(),
        "rejection must not persist an operation"
    );
    let (status, config) = http(
        &server.address,
        "GET",
        "/api/v1/network/interfaces/if-lo/config",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(config["config_revision"], "net-0");
    assert!(config["applied"].is_null());

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "apply",
            "if-lo",
            "--plan-id",
            plan["plan_id"].as_str().unwrap(),
            "--idempotency-key",
            "cli-unconfirmed",
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "irreversible_unconfirmed");
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("confirm_irreversible must be true")
    );
    assert!(!server.state.exists());

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "apply",
            "if-lo",
            "--plan-id",
            "plan-missing",
            "--idempotency-key",
            "cli-missing-plan",
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "plan_not_found");
    assert!(!server.state.exists());
}

#[test]
fn cli_operation_lookup_percent_encodes_idempotency_keys() {
    let server = start_server("127.0.0.1:9".into());
    let key = "key with &%=+#/中文";
    let (status, plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(
            &json!({
                "interface_id": "if-lo",
                "expected_revision": "net-0",
                "change": {"action": "admin_up", "admin_up": true, "ipv4": null, "replace_target": null}
            })
            .to_string(),
        ),
    );
    assert_eq!(status, 200);
    let (status, operation) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/apply",
        Some(TOKEN),
        Some(&json!({"plan_id": plan["plan_id"], "idempotency_key": key}).to_string()),
    );
    assert_eq!(status, 200);
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["operation-status", "--idempotency-key", key, "--config"])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(found["id"], operation["id"]);
}

#[test]
fn ipv4_plan_actions_reject_admin_up() {
    let server = start_server("127.0.0.1:9".into());
    for action in ["ipv4_add", "ipv4_replace"] {
        let mut change = json!({
            "action": action,
            "admin_up": true,
            "ipv4": {"address":"127.0.0.2","prefixlen":8},
            "replace_target": null
        });
        if action == "ipv4_replace" {
            change["replace_target"] = json!({"address":"127.0.0.1","prefixlen":8});
        }
        let (status, error) = http(
            &server.address,
            "POST",
            "/api/v1/network/interfaces/if-lo/plan",
            Some(TOKEN),
            Some(
                &json!({"interface_id":"if-lo","expected_revision":"net-0","change":change})
                    .to_string(),
            ),
        );
        assert_eq!(status, 400, "{error}");
        assert_eq!(error["kind"], "invalid_input");
    }
    assert!(!server.state.exists());
}

#[test]
fn reconcile_requires_explicit_irreversible_confirmation_with_zero_side_effects() {
    let mut server = start_server("127.0.0.1:9".into());
    let (status, saved) = http(
        &server.address,
        "PUT",
        "/api/v1/network/interfaces/if-lo/config",
        Some(TOKEN),
        Some(&json!({"expected_revision":"net-0","admin_up":true,"ipv4":{"address":"127.0.0.2","prefixlen":8}}).to_string()),
    );
    assert_eq!(status, 200);
    assert_eq!(saved["config_revision"], "net-1");
    let port = server.port();
    restart_server_with_management(&mut server, format!("0.0.0.0:{port}"));
    let before = std::fs::read(&server.state).unwrap();

    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/network/reconcile",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 409, "{error}");
    assert_eq!(error["kind"], "irreversible_unconfirmed");
    assert_eq!(std::fs::read(&server.state).unwrap(), before);

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["reconcile", "--config"])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "irreversible_unconfirmed");
    assert_eq!(std::fs::read(&server.state).unwrap(), before);

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["reconcile", "--confirm-irreversible", "--config"])
        .arg(&server.config)
        .output()
        .unwrap();
    // The confirmed reconcile does run, but its only operation fails closed on
    // self-lock, so the CLI reports the operation and exits nonzero: a reported
    // `failed` operation is not a confirmed result.
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["operations"].as_array().unwrap().len(), 1);
    assert_eq!(report["operations"][0]["phase"], "failed");
    assert_eq!(report["operations"][0]["error"]["kind"], "self_lock");
    assert_eq!(
        report["operations"][0]["effects"]["applied"]["status"],
        "not_started"
    );
    let envelope: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(envelope["status"], "unresolved");
    assert_eq!(envelope["kind"], "operation_needs_recovery");
    assert_eq!(envelope["phase"], "failed");
    assert_eq!(envelope["operation_id"], report["operations"][0]["id"]);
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

#[test]
fn apply_rechecks_irreversibility_and_names_the_cli_equivalent() {
    let server = start_server("127.0.0.1:9".into());
    let revision = |server: &Server| {
        let (status, view) = http(
            &server.address,
            "GET",
            "/api/v1/network/interfaces/if-lo/config",
            Some(TOKEN),
            None,
        );
        assert_eq!(status, 200);
        view["config_revision"].as_str().unwrap().to_owned()
    };
    let (status, plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(
            &json!({"interface_id":"if-lo","expected_revision":revision(&server),
                    "change":{"action":"ipv4_add","admin_up":null,
                              "ipv4":{"address":"127.0.0.2","prefixlen":8},
                              "replace_target":null}})
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["irreversible_points"], json!([]));
    // A plan with no irreversible point may be applied without confirmation.
    let (status, operation) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/apply",
        Some(TOKEN),
        Some(&json!({"plan_id":plan["plan_id"],"idempotency_key":"reversible"}).to_string()),
    );
    assert_eq!(status, 200, "{operation}");
    // Reversibility is re-decided at apply time from the latest observation, and
    // an irreversible plan still needs consent: the CLI must exit nonzero with
    // the named kind and leave the ledger untouched.
    let (status, replace_plan) = http(
        &server.address,
        "POST",
        "/api/v1/network/interfaces/if-lo/plan",
        Some(TOKEN),
        Some(
            &json!({"interface_id":"if-lo","expected_revision":revision(&server),
                    "change":{"action":"ipv4_replace","admin_up":null,
                              "ipv4":{"address":"127.0.0.3","prefixlen":8},
                              "replace_target":{"address":"127.0.0.1","prefixlen":8}}})
            .to_string(),
        ),
    );
    assert_eq!(status, 200, "{replace_plan}");
    assert_eq!(
        replace_plan["irreversible_points"][0]["step_id"],
        "remove-replaced"
    );
    let state_before = std::fs::read(&server.state).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "apply",
            "if-lo",
            "--plan-id",
            replace_plan["plan_id"].as_str().unwrap(),
            "--idempotency-key",
            "cli-unconfirmed-replace",
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let envelope: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(envelope["kind"], "irreversible_unconfirmed");
    assert_eq!(std::fs::read(&server.state).unwrap(), state_before);

    // cli_equivalent must name the flag the CLI actually parses, not a bare id.
    let (status, found) = http(
        &server.address,
        "GET",
        "/api/v1/operations?idempotency_key=reversible",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    let equivalent = found["cli_equivalent"].as_str().unwrap();
    assert_eq!(
        equivalent,
        format!(
            "loimi operation-status --id {}",
            found["id"].as_str().unwrap()
        )
    );
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "operation-status",
            "--id",
            found["id"].as_str().unwrap(),
            "--config",
        ])
        .arg(&server.config)
        .output()
        .unwrap();
    // The named command must be replayable; a non-applied phase exits nonzero
    // but still prints the operation.
    let printed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["id"], found["id"]);
}

#[test]
fn malformed_operation_query_uses_the_json_error_envelope() {
    let server = start_server("127.0.0.1:9".into());
    for path in [
        "/api/v1/operations",                                     // missing key
        "/api/v1/operations?idempotency_key=a&idempotency_key=b", // duplicate key
    ] {
        let (status, error) = http(&server.address, "GET", path, Some(TOKEN), None);
        assert_eq!(status, 400, "{path}: {error}");
        assert_eq!(error["schema_version"], 1, "{path}: {error}");
        assert_eq!(error["status"], "failed", "{path}: {error}");
        assert_eq!(error["stage"], "request_query", "{path}: {error}");
        assert_eq!(error["kind"], "invalid_query", "{path}: {error}");
        assert_eq!(error["outcome"], "invalid_query", "{path}: {error}");
        assert!(error["captured_at"].is_string(), "{path}: {error}");
        assert!(
            error["source_revision"]
                .as_str()
                .is_some_and(|value| value.starts_with("loimi-")),
            "{path}: {error}"
        );
    }
}

#[test]
fn reconcile_report_with_a_failed_operation_exits_nonzero() {
    let mut server = start_server("127.0.0.1:9".into());
    let (status, _) = http(
        &server.address,
        "PUT",
        "/api/v1/network/interfaces/if-lo/config",
        Some(TOKEN),
        Some(
            &json!({"expected_revision":"net-0","admin_up":true,
                    "ipv4":{"address":"127.0.0.2","prefixlen":8}})
            .to_string(),
        ),
    );
    assert_eq!(status, 200);
    // Wildcard management listener makes if-lo carry management, so the
    // reconcile that would replace 127.0.0.1 is self-locked.
    let port = server.port();
    restart_server_with_management(&mut server, format!("0.0.0.0:{port}"));
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["reconcile", "--confirm-irreversible", "--config"])
        .arg(&server.config)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let failed = report["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|operation| operation["phase"] == "failed")
        .expect("a named failed operation");
    let envelope: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(envelope["status"], "unresolved");
    assert_eq!(envelope["operation_id"], failed["id"]);
    assert_eq!(envelope["phase"], "failed");
}

#[test]
fn server_lifecycle_lock_is_never_held_after_drop_and_does_not_poison() {
    let quiet_upstream = "127.0.0.1:9".to_owned();
    // Two consecutive servers: the second acquisition only succeeds because the
    // first Server's guard was released with it. A leaked guard would hang here
    // instead of failing, so the timeout below turns a deadlock into a failure.
    let (released, released_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let first = start_server(quiet_upstream.clone());
        drop(first);
        let second = start_server(quiet_upstream);
        drop(second);
        released.send(()).unwrap();
    });
    released_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("server lifecycle guard leaked: the next server deadlocked");
    worker.join().unwrap();

    // A panicking holder must release the lock for its successor rather than
    // poisoning it, so a single failing test cannot take the suite hostage.
    let poisoned = std::thread::spawn(|| {
        let _guard = lock_server_lifecycle();
        panic!("intentional panic inside the lifecycle guard");
    });
    assert!(poisoned.join().is_err());
    let recovered = std::thread::spawn(|| {
        let _guard = lock_server_lifecycle();
    });
    recovered
        .join()
        .expect("poisoned lifecycle mutex must still be acquirable");
}
