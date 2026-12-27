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

#[test]
fn cli_help_version_and_invalid_operation_query_have_expected_process_contract() {
    let binary = env!("CARGO_BIN_EXE_loimi");
    for args in [vec!["--help"], vec!["lan", "--help"], vec!["--version"]] {
        let output = Command::new(binary).args(&args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {:?}", output);
        assert!(output.stderr.is_empty(), "{args:?}: {:?}", output.stderr);
    }
    for args in [
        vec![],
        vec!["--id", " "],
        vec!["--id", "x", "--idempotency-key", "y"],
    ] {
        let output = Command::new(binary)
            .args(["interface", "operation"])
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {:?}", output.stdout);
        assert!(!output.stderr.is_empty(), "{args:?} omitted usage error");
    }
}

#[test]
fn cli_subscription_edits_are_local_and_revision_guarded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gateway.kdl");
    let base = config_text("127.0.0.1:8000", "192.0.2.1:53");
    std::fs::write(&path, format!(r#"{base}lan {{ enabled #true; interface "lan0"; address "192.168.1.1/24"; pool-start "192.168.1.5"; pool-end "192.168.1.50"; lease-path "/tmp/test.leases"; }}
proxy {{ default "reject"; }}
"#)).unwrap();
    std::fs::write(dir.path().join("feed.kdl"), r#"subscription "test feed" { url "https://example.invalid/private-feed"; interval-secs 60; }"#).unwrap();
    let run = |args: &[&str], code| {
        let out = Command::new(env!("CARGO_BIN_EXE_loimi"))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        for stream in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(stream);
            assert!(!text.contains(TOKEN) && !text.contains("private-feed"));
        }
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code == 0 {
            assert!(out.stderr.is_empty());
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        } else {
            assert!(out.stdout.is_empty());
            serde_json::from_slice(&out.stderr).unwrap()
        }
    };
    let initial = run(&["-c", "gateway.kdl", "proxy", "subscription", "list"], 0);
    let old = initial["revision"].as_str().unwrap();
    let put = run(
        &[
            "proxy",
            "subscription",
            "put",
            "test feed",
            "--file",
            "feed.kdl",
            "--expected-revision",
            old,
            "--config",
            "gateway.kdl",
        ],
        0,
    );
    assert_eq!(put["subscriptions"], json!(["test feed"]));
    let before = std::fs::read(&path).unwrap();
    let delete = |revision: &str, code| {
        run(
            &[
                "proxy",
                "subscription",
                "delete",
                "test feed",
                "--config",
                "gateway.kdl",
                "--expected-revision",
                revision,
            ],
            code,
        )
    };
    assert_eq!(delete(old, 1)["stage"], "subscription_config");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(
        delete(put["revision"].as_str().unwrap(), 0)["subscriptions"],
        json!([])
    );
    assert!(!dir.path().join("loimi.kdl").exists());
}

struct Server {
    child: std::process::Child,
    address: String,
    _dir: tempfile::TempDir,
    config: std::path::PathBuf,
    state: std::path::PathBuf,
    /// Whether the current management listener serves HTTPS (non-loopback).
    tls: bool,
    // Dropped only after `drop` has killed and reaped the child. The port must
    // stay reserved for this test until the child has released it, otherwise
    // the next test could be handed the same port too early.
    _lifecycle: MutexGuard<'static, ()>,
}

impl Server {
    fn cli(&self, args: &[&str]) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
            .env("LOIMI_CONFIG", &self.config)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{args:?}: {output:?}");
        assert!(!String::from_utf8_lossy(&output.stdout).contains(TOKEN));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn port(&self) -> String {
        self.address
            .rsplit_once(':')
            .expect("server address has a port")
            .1
            .to_owned()
    }

    /// Self-signed certificate generated in this server's management state dir.
    fn anchor(&self) -> std::path::PathBuf {
        self._dir
            .path()
            .join("management")
            .join("tls-self-signed.cert.der")
    }

    /// Send a request to the current listener, using TLS when it serves HTTPS.
    fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&str>,
    ) -> (u16, Value) {
        if self.tls {
            https(&self.address, &self.anchor(), method, path, token, body)
        } else {
            http(&self.address, method, path, token, body)
        }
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
    // A non-loopback management listener is TLS-only: the validator refuses
    // plaintext there, so the test config carries the self-signed TLS block.
    let tls = if address.starts_with("127.") || address.starts_with("[::1]") {
        ""
    } else {
        r#"
    tls {
        server-name "localhost"
    }"#
    };
    format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"{tls}
}}
dns {{
    upstream "{upstream}"
    timeout-ms 500
}}
"#
    )
}

#[test]
fn starter_config_is_private_and_never_overwritten_or_printed() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gateway one.kdl");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_loimi"))
            .env("LOIMI_CONFIG", &path)
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    let help = run(&[]);
    assert!(help.status.success() && help.stderr.is_empty());
    assert_eq!(help.stdout, run(&["-h"]).stdout);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    let init = run(&["config", "init"]);
    assert!(init.status.success() && init.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&init.stdout).unwrap()["status"],
        "created"
    );
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
    let original = std::fs::read(&path).unwrap();
    let token = loimi_core::Config::load(&path).unwrap().management.token;
    let again = run(&["config", "init"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(again.stdout.is_empty());
    let link = dir.path().join("alias.kdl");
    symlink(&path, &link).unwrap();
    let alias = run(&["-c", "alias.kdl", "config", "init"]);
    assert_eq!(alias.status.code(), Some(1));
    assert!(link.is_symlink());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let check = run(&["config", "check", "-o", "text"]);
    assert!(check.status.success() && check.stderr.is_empty());
    assert!(String::from_utf8_lossy(&check.stdout).contains("Config valid"));
    for out in [init, again, alias, check] {
        for stream in [out.stdout, out.stderr] {
            assert!(!String::from_utf8_lossy(&stream).contains(&token));
        }
    }
}

#[test]
fn config_check_is_offline_and_does_not_expose_token() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.kdl");
    let config = config_text(&address, "127.0.0.1:53");
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_loimi"))
            .env("LOIMI_CONFIG", dir.path().join("missing.kdl"))
            .args(["config", "check", "--config"])
            .arg(&path)
            .current_dir(dir.path())
            .output()
            .unwrap()
    };
    std::fs::write(&path, &config).unwrap();
    let good = check();
    assert!(good.status.success(), "{:?}", good);
    assert!(!String::from_utf8_lossy(&good.stdout).contains(TOKEN));
    assert!(good.stderr.is_empty());
    let report: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(report["status"], "valid");
    assert_eq!(report["listen"], address);
    assert_eq!(report["lan_enabled"], false);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    let lan = lan_config_text(dir.path(), &address, true).replace(
        "masquerade #false",
        "masquerade #true\n    wan-interface \"wan0\"",
    );
    std::fs::write(&path, &lan).unwrap();
    let valid = check();
    assert!(valid.status.success(), "{valid:?}");
    std::fs::write(
        &path,
        lan.replace("masquerade #true", "nat-backend \"none\""),
    )
    .unwrap();
    let removed = check();
    assert!(!removed.status.success());
    let error: Value = serde_json::from_slice(&removed.stderr).unwrap();
    assert_eq!(error["stage"], "config_parse");
    std::fs::write(&path, config.replace(TOKEN, "too-short")).unwrap();
    let bad = check();
    assert!(!bad.status.success());
    assert!(bad.stdout.is_empty());
    let error: Value = serde_json::from_slice(&bad.stderr).unwrap();
    assert_eq!(error["stage"], "config_token");
    assert!(!String::from_utf8_lossy(&bad.stderr).contains("too-short"));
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
    let config = dir.path().join("loimi.kdl");
    let state_path = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        format!(
            "{}\nnetwork {{\n    state-path {:?}\n}}\n",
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
        tls: false,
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
            "{}\nnetwork {{\n    state-path {:?}\n}}\n",
            config_text(&management_listen, "127.0.0.1:9"),
            server.state
        ),
    )
    .unwrap();
    server.tls = !management_listen.starts_with("127.");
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

/// HTTPS request to a management listener whose config enables `management.tls`.
///
/// The self-signed certificate generated in the management state dir is the
/// trust anchor, exactly like the CLI's same-host default; the server name is
/// the config's `tls.server-name` ("localhost").
fn https(
    address: &str,
    anchor: &std::path::Path,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    use std::sync::Arc;
    use tokio_rustls::rustls::{
        ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName,
    };
    let body = body.unwrap_or("");
    let authorization = token
        .map(|value| format!("Authorization: Bearer {value}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut roots = RootCertStore::empty();
    roots
        .add(rustls_pki_types_cert(anchor))
        .expect("self-signed anchor parses");
    #[allow(deprecated)]
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let config = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let connection =
        ClientConnection::new(Arc::new(config), ServerName::try_from("localhost").unwrap())
            .unwrap();
    let mut tls = StreamOwned::new(connection, stream);
    tls.write_all(request.as_bytes()).unwrap();
    tls.flush().unwrap();
    let mut response = String::new();
    tls.read_to_string(&mut response).unwrap();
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

fn rustls_pki_types_cert(
    path: &std::path::Path,
) -> tokio_rustls::rustls::pki_types::CertificateDer<'static> {
    let bytes = std::fs::read(path).unwrap();
    tokio_rustls::rustls::pki_types::CertificateDer::from(bytes)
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
            let mut detail = read_child_stderr(server);
            if detail.is_empty() {
                detail = std::fs::read_to_string(server._dir.path().join("serve.log"))
                    .unwrap_or_default();
            }
            return Err(format!("serve exited before readiness: {detail}"));
        }
        if let Ok((status, _)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            server.request("GET", "/healthz", None, None)
        })) && status == 200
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
fn cli_queries_live_interfaces_wan_and_dns() {
    let (upstream, dns) = spawn_dns();
    let server = start_server(upstream.clone());
    let list = server.cli(&["interface", "list"]);
    assert!(
        list["interfaces"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "if-lo" && item["kind"] == "loopback")
    );

    // A gateway with no configured WAN still reports live management state.
    let status = server.cli(&["wan", "status"]);
    assert_eq!(status.get("observation"), Some(&Value::Null));
    assert_eq!(status["restart_required"], false);
    let config = server.cli(&["wan", "config"]);
    assert!(config.get("observation").is_none());
    assert_eq!(config.get("config"), Some(&Value::Null));
    assert_eq!(config["uplinks"], json!([]));

    let resolved = server.cli(&["dns", "resolve", "example.test", "A"]);
    assert_eq!(resolved["name"], "example.test");
    assert_eq!(resolved["record_type"], "A");
    assert_eq!(resolved["upstream"], upstream);
    assert_eq!(resolved["answers"][0]["address"], "93.184.216.34");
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

    let failed = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .env("LOIMI_CONFIG", &server.config)
        .args(["dns", "resolve", "example.test"])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    let diagnostic: Value = serde_json::from_slice(&failed.stderr).unwrap();
    assert_eq!(diagnostic["stage"], error["stage"]);
    assert_eq!(diagnostic["kind"], error["kind"]);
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
    let config = dir.path().join("loimi.kdl");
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
        .args(["interface", "get", "if-lo", "--config"])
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
            "interface",
            "plan",
            "if-lo",
            "admin-up",
            "--expected-revision",
            "net-1",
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
            "interface",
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
            "interface",
            "operation",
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
            "interface",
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
            "interface",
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
        .args([
            "interface",
            "operation",
            "--idempotency-key",
            key,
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
    assert!(server.tls, "a non-loopback management listener is TLS-only");
    let before = std::fs::read(&server.state).unwrap();

    // P1-8(d): confirmation is per interface and the whole-batch 409 no
    // longer pre-empts per-interface checks. Here the only desired interface is
    // the management listener itself, so the preflight self-lock is the named
    // failure: the report is a 200 carrying a failed operation, applied/actual
    // stay not_started (zero kernel writes), and the ledger records the failure.
    let (status, report) =
        server.request("POST", "/api/v1/network/reconcile", Some(TOKEN), Some("{}"));
    assert_eq!(status, 200, "{report}");
    let failed = report["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|operation| operation["phase"] == "failed")
        .unwrap_or_else(|| panic!("no named failed operation: {report}"));
    assert_eq!(failed["error"]["kind"], "self_lock", "{report}");
    assert_eq!(
        failed["effects"]["applied"]["status"], "not_started",
        "{report}"
    );
    assert_eq!(
        failed["effects"]["actual"]["status"], "not_started",
        "{report}"
    );
    assert_eq!(report["failures"].as_array().unwrap().len(), 1, "{report}");
    // The ledger records the failed operation; the kernel was not written.
    // (The sandbox's 127.0.0.0/8 is on `lo`; the reconcile's preflight fails
    // before any address write, so the observed address set is unchanged.)
    assert_ne!(std::fs::read(&server.state).unwrap(), before);

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["interface", "reconcile", "--config"])
        .arg(&server.config)
        .output()
        .unwrap();
    // The CLI still exits nonzero because the report carries a failed
    // operation; the report is on stdout and the unresolved envelope on stderr.
    assert!(!output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        report["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|operation| operation["phase"] == "failed"
                && operation["error"]["kind"] == "self_lock"),
        "{report}"
    );
    let envelope: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(envelope["status"], "unresolved");

    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "interface",
            "reconcile",
            "--confirm-irreversible",
            "--config",
        ])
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
    let config = dir.path().join("invalid.kdl");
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
            "interface",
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
            "loimi interface operation --id {}",
            found["id"].as_str().unwrap()
        )
    );
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args([
            "interface",
            "operation",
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
fn operation_list_and_malformed_operation_query_contract() {
    let server = start_server("127.0.0.1:9".into());
    // Without idempotency_key the endpoint is the bounded recent-operations
    // list, not a malformed lookup.
    let (status, list) = http(
        &server.address,
        "GET",
        "/api/v1/operations",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["schema_version"], 1);
    assert!(list["operations"].is_array());
    assert!(list["limit"].as_u64().is_some());
    assert!(list["total"].as_u64().is_some());
    assert!(list["captured_at"].is_string());
    assert!(
        list["source_revision"]
            .as_str()
            .is_some_and(|v| v.starts_with("loimi-"))
    );
    // A bad limit and a duplicated key still use the JSON error envelope.
    for path in [
        "/api/v1/operations?limit=0",
        "/api/v1/operations?limit=201",
        "/api/v1/operations?limit=x",
        "/api/v1/operations?unknown=1",
        "/api/v1/operations?idempotency_key=a&idempotency_key=b",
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
        .args([
            "interface",
            "reconcile",
            "--confirm-irreversible",
            "--config",
        ])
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

// ---------------------------------------------------------------------------
// LAN management surface (v0.3.0)
//
// A configured LAN slice owns `net.ipv4.ip_forward`, the
// privileged ports 67/53 and the LAN gateway address. The lifecycle test
// therefore re-executes itself inside a throwaway user+network namespace
// (`unshare -rn`) and asserts there; a host without that capability reports
// `LAN_NAMESPACE_SKIP` instead of a silent pass. The wrapper establishes the
// interface/address precondition (`ip link set lo up`, gateway address) — the
// same operator-shaped work v0.2.0 exposes through the network API — so the test
// exercises the LAN slice rather than address plumbing.
// ---------------------------------------------------------------------------

const LAN_GATEWAY: &str = "10.77.0.1";
const LAN_UPSTREAM: &str = "10.77.0.53";
const LAN_NAMESPACE_ENV: &str = "LOIMI_LAN_PRODUCT_NAMESPACE";
const LAN_LEASE_PORT: u16 = 67;

/// Multi-uplink product tests need dummy WAN devices *and* a LAN interface
/// inside the same namespace: the weighted supervisor withdraws its routes
/// until the LAN slice it owns runs, and primary-backup reports an uplink as
/// eligible only while its carrier is up. The wrapper supplies a WAN-only
/// namespace; these tests add `lan0` from inside.
fn run_multi_uplink_test_in_namespace(test: &str) {
    run_wan_test_in_namespace(test);
}

/// Adds a dummy `lan0` with the LAN gateway address and brings it up. The
/// server under test is started afterwards, so the LAN slice can bind its
/// privileged ports and own forwarding like a real deployment.
fn add_lan_interface() {
    for args in [
        vec!["link", "add", "lan0", "type", "dummy"],
        vec!["link", "set", "lan0", "up"],
        vec!["addr", "add", &format!("{LAN_GATEWAY}/24"), "dev", "lan0"],
    ] {
        let status = Command::new("ip").args(&args).status().unwrap();
        assert!(status.success(), "ip {args:?} failed");
    }
}

/// Weighted configuration with two static uplinks (weights 1 and 2) and an
/// enabled LAN that the caller brings up after the server is running.
fn weighted_config_text(
    address: &str,
    state: &std::path::Path,
    dir: &std::path::Path,
    lan_enabled: bool,
) -> String {
    let lan = if lan_enabled {
        format!(
            r#"lan {{
    enabled #true
    interface "lan0"
    address "{LAN_GATEWAY}/24"
    pool-start "10.77.0.100"
    pool-end "10.77.0.120"
    lease-path {:?}
    forwarding-state-path {:?}
    lease-seconds 600
    offer-seconds 60
    dns-listen "{LAN_GATEWAY}:53"
    dns-upstream "192.0.2.1:53"
    wan-interface "wan0"
    wan-interface "wan1"
    masquerade #false
}}"#,
            dir.join("leases.toml"),
            dir.join("forwarding.toml")
        )
    } else {
        String::new()
    };
    format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{ upstream "192.0.2.1:53"; timeout-ms 500 }}
network {{ state-path {:?} }}
uplink "a" {{
    priority 1
    weight 1
    wan {{ interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1" }}
}}
uplink "b" {{
    priority 2
    weight 2
    wan {{ interface "wan1"; address "192.0.3.2/24"; gateway "192.0.3.1" }}
}}
{lan}
"#,
        state
    )
}

/// A weighted generation's management contract: the listener stays up while
/// the supervisor waits for its LAN slice, `supervision.weighted` is present
/// in the status JSON, and an operator LAN start recovers it through the API.
#[test]
fn weighted_lan_start_failure_keeps_management_reachable_and_recovers() {
    if std::env::var_os(WAN_NAMESPACE_ENV).is_none() {
        run_multi_uplink_test_in_namespace(
            "weighted_lan_start_failure_keeps_management_reachable_and_recovers",
        );
        return;
    }
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        weighted_config_text(&address, &state, dir.path(), true),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["serve", "--start-lan", "--config"])
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    // The LAN interface does not exist yet: LAN start fails, the weighted
    // supervisor withdraws its routes and waits, and the management plane
    // must stay answerable and truthful instead of exiting or blocking reads.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let supervision = &body["supervision"];
        assert_eq!(supervision["waiting"], true, "{supervision}");
        let weighted = &supervision["weighted"];
        assert_eq!(weighted["nat_unavailable"], true, "{weighted}");
        assert_eq!(weighted["ipv6_unavailable"], false, "{weighted}");
        assert_eq!(
            weighted["multipath_hash_policy"], "not_applied",
            "{weighted}"
        );
        assert_eq!(
            weighted["multipath_hash_policy_degraded"], false,
            "{weighted}"
        );
        let (wan_status, wan) = http(
            &server.address,
            "GET",
            "/api/v1/wan/status",
            Some(TOKEN),
            None,
        );
        assert_eq!(wan_status, 200, "{wan}");
        assert_eq!(wan["active_uplink_ids"], json!([]), "{wan}");
        assert_eq!(wan["offline"], true, "{wan}");
        assert_eq!(wan["read_only"], true, "{wan}");
        // `starting` is the pre-generation row; once the weighted supervisor
        // observes the failed LAN start, every row names the wait.
        let rows: Vec<_> = (0..2)
            .map(|index| wan["uplink_status"][index]["reason"].as_str().unwrap_or(""))
            .collect();
        assert!(
            rows.iter()
                .all(|reason| *reason == "waiting" || *reason == "starting"),
            "unexpected weighted rows while the LAN is down: {wan}"
        );
        let settled = rows.iter().all(|reason| *reason == "waiting");
        // No weighted default is installed while the LAN slice is down.
        let routes = Command::new("ip")
            .args(["-4", "route", "show", "default"])
            .output()
            .unwrap();
        assert!(
            String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
            "weighted routes must be withdrawn while waiting: {}",
            String::from_utf8_lossy(&routes.stdout)
        );
        if supervision["waiting"] == false {
            panic!("weighted supervisor cannot be ready without its LAN: {supervision}");
        }
        if settled || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let (_, wan) = http(
        &server.address,
        "GET",
        "/api/v1/wan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(
        wan["uplink_status"][0]["reason"], "waiting",
        "the weighted supervisor never published its waiting rows: {wan}"
    );
    assert_eq!(wan["uplink_status"][1]["reason"], "waiting", "{wan}");
    // The operator fixes the interface and starts the slice through the API:
    // the waiting gate must not answer 503 for the lifecycle it is waiting on.
    add_lan_interface();
    let (status, lan) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200, "{lan}");
    assert_eq!(lan["reason"], "lan_running", "{lan}");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let supervision = &body["supervision"];
        if supervision["waiting"] == false {
            assert_eq!(
                supervision["weighted"]["multipath_hash_policy"], "applied",
                "{supervision}"
            );
            assert_eq!(supervision["components"][0]["id"], "wan", "{supervision}");
            assert_eq!(
                supervision["components"][0]["state"], "degraded",
                "{supervision}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "weighted generation did not become ready after LAN start: {supervision}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let (status, wan) = http(
        &server.address,
        "GET",
        "/api/v1/wan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{wan}");
    assert_eq!(wan["active_uplink_ids"], json!(["a", "b"]), "{wan}");
    assert_eq!(wan["offline"], false, "{wan}");
    assert_eq!(wan["read_only"], false, "{wan}");
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    let routes = String::from_utf8_lossy(&routes.stdout);
    assert!(
        routes.contains("nexthop via 192.0.2.1 dev wan0 weight 1"),
        "{routes}"
    );
    assert!(
        routes.contains("nexthop via 192.0.3.1 dev wan1 weight 2"),
        "{routes}"
    );
    // An operator stop withdraws the weighted routes and returns to waiting,
    // without taking the management plane down.
    let (status, lan) = http(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200, "{lan}");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let supervision = &body["supervision"];
        if supervision["waiting"] == true {
            assert_eq!(
                supervision["weighted"]["multipath_hash_policy"], "not_applied",
                "{supervision}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "weighted generation did not report waiting after LAN stop: {supervision}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
        "weighted routes must be withdrawn after LAN stop: {}",
        String::from_utf8_lossy(&routes.stdout)
    );
    let hash = std::fs::read_to_string("/proc/sys/net/ipv4/fib_multipath_hash_policy").unwrap();
    assert_eq!(
        hash.trim(),
        "0",
        "the hash policy is restored on withdrawal"
    );
    // SIGTERM exits cleanly and leaves no weighted route behind.
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(server.child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(exit) = server.child.try_wait().unwrap() {
            assert!(exit.success(), "serve exited with {exit}");
            break;
        }
        assert!(Instant::now() < deadline, "SIGTERM shutdown timed out");
        std::thread::sleep(Duration::from_millis(40));
    }
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
        "weighted routes survived shutdown: {}",
        String::from_utf8_lossy(&routes.stdout)
    );
}

/// A weighted configuration with `lan.enabled #false` has no slice to wait
/// for: it installs its routes, reports `waiting=false` with
/// `supervision.weighted`, and a manual LAN start still refuses by name.
#[test]
fn weighted_with_disabled_lan_reports_weighted_state_and_installs_routes() {
    if std::env::var_os(WAN_NAMESPACE_ENV).is_none() {
        run_multi_uplink_test_in_namespace(
            "weighted_with_disabled_lan_reports_weighted_state_and_installs_routes",
        );
        return;
    }
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        weighted_config_text(&address, &state, dir.path(), false),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["serve", "--start-lan", "--config"])
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let supervision = &body["supervision"];
        // The weighted facts are present even before readiness; they are the
        // deployment-shape gaps, not a per-generation failure.
        let weighted = &supervision["weighted"];
        assert_eq!(weighted["nat_unavailable"], false, "{weighted}");
        assert_eq!(weighted["ipv6_unavailable"], false, "{weighted}");
        assert_eq!(
            weighted["multipath_hash_policy_degraded"], false,
            "{weighted}"
        );
        if supervision["waiting"] == false {
            assert_eq!(weighted["multipath_hash_policy"], "applied", "{weighted}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "weighted generation with disabled LAN stayed waiting: {supervision}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let (status, wan) = http(
        &server.address,
        "GET",
        "/api/v1/wan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{wan}");
    assert_eq!(wan["active_uplink_ids"], json!(["a", "b"]), "{wan}");
    assert_eq!(wan["offline"], false, "{wan}");
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    let routes = String::from_utf8_lossy(&routes.stdout);
    assert!(
        routes.contains("nexthop via 192.0.2.1 dev wan0 weight 1"),
        "{routes}"
    );
    assert!(
        routes.contains("nexthop via 192.0.3.1 dev wan1 weight 2"),
        "{routes}"
    );
    let hash = std::fs::read_to_string("/proc/sys/net/ipv4/fib_multipath_hash_policy").unwrap();
    assert_eq!(
        hash.trim(),
        "1",
        "weighted generation owns the L4 hash policy"
    );
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 400, "{error}");
    assert_eq!(error["kind"], "lan_disabled", "{error}");
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(server.child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(exit) = server.child.try_wait().unwrap() {
            assert!(exit.success(), "serve exited with {exit}");
            break;
        }
        assert!(Instant::now() < deadline, "SIGTERM shutdown timed out");
        std::thread::sleep(Duration::from_millis(40));
    }
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
        "weighted routes survived shutdown: {}",
        String::from_utf8_lossy(&routes.stdout)
    );
    let hash = std::fs::read_to_string("/proc/sys/net/ipv4/fib_multipath_hash_policy").unwrap();
    assert_eq!(hash.trim(), "0", "the hash policy is restored on shutdown");
}

/// Primary-backup (two non-weighted uplinks): the management API reports the
/// selected uplink while the same process fails over on carrier loss and
/// returns to the preferred link when it comes back. No per-generation
/// listener exists, so the management plane never moves.
#[test]
fn primary_backup_reports_selected_uplink_across_failover() {
    if std::env::var_os(WAN_NAMESPACE_ENV).is_none() {
        run_multi_uplink_test_in_namespace(
            "primary_backup_reports_selected_uplink_across_failover",
        );
        return;
    }
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        format!(
            r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{ upstream "192.0.2.1:53" }}
network {{ state-path {:?} }}
uplink "a" {{
    priority 1
    wan {{ interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1" }}
}}
uplink "b" {{
    priority 2
    wan {{ interface "wan1"; address "192.0.3.2/24"; gateway "192.0.3.1" }}
}}
"#,
            state
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["serve", "--start-lan", "--config"])
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    // A primary-backup generation has no weighted facts to publish.
    let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    assert_eq!(status, 200, "{body}");
    assert!(body["supervision"]["weighted"].is_null(), "{body}");
    let wait_for = |uplink: &str, deadline: Duration| {
        let until = Instant::now() + deadline;
        loop {
            let (status, wan) = http(
                &server.address,
                "GET",
                "/api/v1/wan/status",
                Some(TOKEN),
                None,
            );
            assert_eq!(status, 200, "{wan}");
            if wan["active_uplink"] == uplink {
                return wan;
            }
            assert!(
                Instant::now() < until,
                "expected active uplink {uplink}: {wan}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let wan = wait_for("a", Duration::from_secs(12));
    assert_eq!(wan["active_uplink_ids"], json!(["a"]), "{wan}");
    assert_eq!(wan["offline"], false, "{wan}");
    assert_eq!(wan["read_only"], false, "{wan}");
    assert_eq!(wan["active_uplink"], "a", "{wan}");
    assert_eq!(wan["uplink_status"][0]["selected"], true, "{wan}");
    assert_eq!(wan["uplink_status"][0]["reason"], "active", "{wan}");
    assert_eq!(wan["uplink_status"][1]["selected"], false, "{wan}");
    assert_eq!(wan["uplink_status"][1]["reason"], "standby", "{wan}");
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    let routes = String::from_utf8_lossy(&routes.stdout);
    assert!(routes.contains("via 192.0.2.1 dev wan0"), "{routes}");
    // Carrier loss on the preferred link moves the default and the reported
    // selection to the backup without restarting the management listener.
    assert!(
        Command::new("ip")
            .args(["link", "set", "wan0", "down"])
            .status()
            .unwrap()
            .success()
    );
    let wan = wait_for("b", Duration::from_secs(12));
    assert_eq!(wan["active_uplink_ids"], json!(["b"]), "{wan}");
    assert_eq!(wan["offline"], false, "{wan}");
    assert_eq!(wan["uplink_status"][0]["reason"], "standby", "{wan}");
    assert_eq!(wan["uplink_status"][1]["reason"], "active", "{wan}");
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    let routes = String::from_utf8_lossy(&routes.stdout);
    assert!(routes.contains("via 192.0.3.1 dev wan1"), "{routes}");
    // Both links down: the process stays up, reports waiting and owns no default.
    assert!(
        Command::new("ip")
            .args(["link", "set", "wan1", "down"])
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        if body["supervision"]["waiting"] == true {
            assert_eq!(
                body["supervision"]["components"][0]["state"], "waiting",
                "{body}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "primary-backup did not report waiting: {body}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let (status, wan) = http(
        &server.address,
        "GET",
        "/api/v1/wan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{wan}");
    assert_eq!(wan["active_uplink"], Value::Null, "{wan}");
    assert_eq!(wan["active_uplink_ids"], json!([]), "{wan}");
    assert_eq!(wan["offline"], true, "{wan}");
    assert_eq!(wan["read_only"], true, "{wan}");
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
        "no default may remain while no uplink is eligible: {}",
        String::from_utf8_lossy(&routes.stdout)
    );
    // The preferred link returns: the same process restores it.
    assert!(
        Command::new("ip")
            .args(["link", "set", "wan0", "up"])
            .status()
            .unwrap()
            .success()
    );
    let wan = wait_for("a", Duration::from_secs(12));
    assert_eq!(wan["active_uplink_ids"], json!(["a"]), "{wan}");
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        if body["supervision"]["waiting"] == false {
            assert_eq!(
                body["supervision"]["components"][0]["state"], "ready",
                "{body}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "primary-backup stayed waiting: {body}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // SIGTERM releases the selected uplink's default and exits cleanly.
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(server.child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(exit) = server.child.try_wait().unwrap() {
            assert!(exit.success(), "serve exited with {exit}");
            break;
        }
        assert!(Instant::now() < deadline, "SIGTERM shutdown timed out");
        std::thread::sleep(Duration::from_millis(40));
    }
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
        "primary-backup default survived shutdown: {}",
        String::from_utf8_lossy(&routes.stdout)
    );
}

/// Weighted DHCP links that have not leased yet are `awaiting_lease` and
/// `waiting`: the management plane keeps answering, the status names each
/// link's mode, and no weighted route or hash policy is claimed before a
/// lease exists.
#[test]
fn weighted_dhcp_awaiting_lease_keeps_management_reachable() {
    if std::env::var_os(WAN_NAMESPACE_ENV).is_none() {
        run_multi_uplink_test_in_namespace(
            "weighted_dhcp_awaiting_lease_keeps_management_reachable",
        );
        return;
    }
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        format!(
            r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{ upstream "192.0.2.1:53"; timeout-ms 500 }}
network {{ state-path {:?} }}
uplink "a" {{
    priority 1
    weight 1
    wan {{ interface "wan0"; mode "dhcp" }}
}}
uplink "b" {{
    priority 2
    weight 2
    wan {{ interface "wan1"; mode "dhcp" }}
}}
"#,
            state
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["serve", "--start-lan", "--config"])
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    // No DHCP server is reachable in this namespace, so the generation stays
    // in its LAN-only projection; it must not be mistaken for an offline
    // LAN gateway or a failed start.
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let supervision = &body["supervision"];
        assert_eq!(supervision["waiting"], true, "{supervision}");
        let weighted = &supervision["weighted"];
        assert_eq!(
            weighted["multipath_hash_policy"], "not_applied",
            "{weighted}"
        );
        let (wan_status, wan) = http(
            &server.address,
            "GET",
            "/api/v1/wan/status",
            Some(TOKEN),
            None,
        );
        assert_eq!(wan_status, 200, "{wan}");
        assert_eq!(wan["active_uplink_ids"], json!([]), "{wan}");
        assert_eq!(wan["offline"], true, "{wan}");
        assert_eq!(wan["read_only"], true, "{wan}");
        for index in 0..2 {
            assert_eq!(
                wan["uplink_status"][index]["reason"], "awaiting_lease",
                "{wan}"
            );
            assert_eq!(wan["uplink_status"][index]["selected"], false, "{wan}");
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let routes = Command::new("ip")
        .args(["-4", "route", "show", "default"])
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&routes.stdout).trim().is_empty(),
        "no weighted route exists before a lease: {}",
        String::from_utf8_lossy(&routes.stdout)
    );
    let hash = std::fs::read_to_string("/proc/sys/net/ipv4/fib_multipath_hash_policy").unwrap();
    assert_eq!(hash.trim(), "0", "no hash policy is claimed before a lease");
    // The management plane is still alive and its reads are not gated.
    let (status, _) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(server.child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(exit) = server.child.try_wait().unwrap() {
            assert!(exit.success(), "serve exited with {exit}");
            break;
        }
        assert!(Instant::now() < deadline, "SIGTERM shutdown timed out");
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn lan_namespace_available() -> bool {
    Command::new("unshare")
        .args(["-rn", "--", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Re-executes `test` inside a network namespace and asserts its result.
///
/// A netns has its own loopback and its own address table, so a server started
/// inside one is unreachable from a process outside it: the assertions must run
/// in the same namespace as the sockets, not just the server.
fn run_lan_test_in_namespace(test: &str) {
    assert!(
        std::env::var_os(LAN_NAMESPACE_ENV).is_none(),
        "run_lan_test_in_namespace is only for the outer wrapper"
    );
    if !lan_namespace_available() {
        eprintln!("LAN_NAMESPACE_SKIP: unshare -rn is unavailable; {test} was not executed");
        return;
    }
    let exe = std::env::current_exe().expect("test binary path");
    let script = format!(
        "ip link set lo up && ip addr add {LAN_GATEWAY}/24 dev lo && exec {} --exact {} --nocapture --test-threads=1",
        exe.display(),
        test
    );
    let output = Command::new("unshare")
        .args(["-rn", "--", "sh", "-c"])
        .arg(script)
        .env(LAN_NAMESPACE_ENV, "1")
        .env(
            "LOIMI_OUTER_NETNS",
            std::fs::read_link("/proc/self/ns/net").unwrap(),
        )
        .output()
        .expect("re-exec inside the LAN namespace");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        panic!(
            "the LAN lifecycle test failed inside the network namespace (status {:?})\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            output.status.code()
        );
    }
    assert!(
        !stdout.contains("LAN_NAMESPACE_SKIP"),
        "the namespaced run skipped instead of executing: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("test result: ok. 1 passed"),
        "the namespaced run did not execute exactly one test: {stdout}{stderr}"
    );
}

const WAN_NAMESPACE_ENV: &str = "LOIMI_WAN_PRODUCT_NAMESPACE";

fn wan_namespace_available() -> bool {
    Command::new("unshare")
        .args(["-rmn", "--", "true"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Re-executes a WAN product test inside a user+network+mount namespace with
/// a writable `/run`, an observable sysfs and dummy `wan0`/`wan1` devices.
/// Static WAN ownership writes `/run/loimi` and reads carrier from sysfs, so
/// the namespace must supply both instead of touching the host.
fn run_wan_test_in_namespace(test: &str) {
    assert!(
        std::env::var_os(WAN_NAMESPACE_ENV).is_none(),
        "run_wan_test_in_namespace is only for the outer wrapper"
    );
    if !wan_namespace_available() {
        eprintln!("WAN_NAMESPACE_SKIP: unshare -rmn is unavailable; {test} was not executed");
        return;
    }
    let exe = std::env::current_exe().expect("test binary path");
    let script = format!(
        "mount -t tmpfs -o mode=755 tmpfs /run && mount -t sysfs sysfs /sys && \
         ip link set lo up && ip link add wan0 type dummy && ip link set wan0 up && \
         ip link add wan1 type dummy && ip link set wan1 up && \
         exec {} --exact {} --nocapture --test-threads=1",
        exe.display(),
        test
    );
    let output = Command::new("unshare")
        .args(["-rmn", "--", "sh", "-c"])
        .arg(script)
        .env(WAN_NAMESPACE_ENV, "1")
        .output()
        .expect("re-exec inside the WAN namespace");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        panic!(
            "the WAN product test failed inside the network namespace (status {:?})\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
            output.status.code()
        );
    }
    assert!(
        !stdout.contains("WAN_NAMESPACE_SKIP"),
        "the namespaced run skipped instead of executing: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("test result: ok. 1 passed"),
        "the namespaced run did not execute exactly one test: {stdout}{stderr}"
    );
}

/// `lan` section for the LAN product tests.
fn lan_config_text(dir: &std::path::Path, address: &str, enabled: bool) -> String {
    let mut text = format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{
    upstream "{LAN_UPSTREAM}:53"
    timeout-ms 500
}}
network {{
    state-path {:?}
}}
"#,
        dir.join("network-state.toml")
    );
    if enabled {
        text.push_str(&format!(
            r#"lan {{
    enabled #true
    interface "lo"
    address "{LAN_GATEWAY}/24"
    pool-start "10.77.0.100"
    pool-end "10.77.0.120"
    lease-path {:?}
    forwarding-state-path {:?}
    lease-seconds 600
    offer-seconds 60
    dns-listen "{LAN_GATEWAY}:53"
    dns-upstream "{LAN_UPSTREAM}:53"
    masquerade #false
}}
"#,
            dir.join("leases.toml"),
            dir.join("forwarding.toml")
        ));
    }
    text
}

struct LanServer {
    child: std::process::Child,
    address: String,
    dir: tempfile::TempDir,
    config: std::path::PathBuf,
    lease_path: std::path::PathBuf,
    _lifecycle: MutexGuard<'static, ()>,
}

impl Drop for LanServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Spawns a management server in the caller's network namespace. The enabled
/// test calls this from inside the namespace the wrapper created; the disabled
/// tests call it on the host, where no privileged bind happens.
fn spawn_lan_server(enabled: bool) -> LanServer {
    spawn_lan_server_with_args(enabled, &[])
}
fn spawn_lan_server_with_args(enabled: bool, args: &[&str]) -> LanServer {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let lease_path = dir.path().join("leases.toml");
    std::fs::write(&config, lan_config_text(dir.path(), &address, enabled)).unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .args(args)
        .arg("--config")
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    LanServer {
        child,
        address,
        dir,
        config,
        lease_path,
        _lifecycle: lifecycle,
    }
}

/// Readiness probe that reports the server's own log instead of a bare timeout.
fn wait_lan_ready(server: &mut LanServer) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if server.child.try_wait().unwrap().is_some() {
            panic!(
                "LAN serve exited before readiness:\n{}",
                std::fs::read_to_string(server.dir.path().join("serve.log")).unwrap_or_default()
            );
        }
        if let Ok((200, _)) = http_bounded(&server.address, "GET", "/healthz", None, None) {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!(
        "LAN server readiness timed out:\n{}",
        std::fs::read_to_string(server.dir.path().join("serve.log")).unwrap_or_default()
    );
}

/// Like [`http`] but reports an unreachable or silent server instead of
/// panicking, so a missing response can be named by the caller.
fn http_bounded(
    address: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Result<(u16, Value), String> {
    let mut stream =
        TcpStream::connect(address).map_err(|error| format!("connect failed: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .map_err(|error| format!("timeout setup failed: {error}"))?;
    let body = body.unwrap_or("");
    let authorization = token
        .map(|value| format!("Authorization: Bearer {value}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .map_err(|error| format!("write failed: {error}"))?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|error| format!("no response within the 30s read timeout: {error}"))?;
    let (headers, payload) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_owned())?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .ok_or_else(|| "missing status line".to_owned())?
        .parse::<u16>()
        .map_err(|error| format!("unparsable status: {error}"))?;
    Ok((
        status,
        serde_json::from_str(payload).unwrap_or_else(|_| json!({"raw": payload})),
    ))
}

fn lan_cli(config: &std::path::Path, args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(args)
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn lan_component(status: &Value) -> Option<&Value> {
    status["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "lan")
}

/// Which honest word a configured, never-started LAN slice reports on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LanPrecondition {
    /// Nothing is owned and the slice can see that: `已停用`.
    Stopped,
    /// The resource could not be read: ownership is unknown, so the slice is
    /// `需恢复` if the forwarding sysctl is unreadable.
    NatUnreadable,
}

fn lan_precondition(value: &Value) -> LanPrecondition {
    match value["state"].as_str().unwrap_or_default() {
        "已停用" => {
            // The slice-level word is core's initial reason in both builds: a
            // never-started slice has no phase transition to report. What differs
            // is the NAT observation underneath it, which is asserted separately
            // so the two facts cannot be confused for one.
            assert_eq!(
                value["reason"], "lan_disabled",
                "a never-started slice keeps core's initial reason: {value}"
            );
            let nat = &value["nat"];
            assert_eq!(
                nat["owned"], false,
                "a never-started slice owns nothing: {value}"
            );
            let reason = nat["reason"].as_str().unwrap_or_default();
            assert!(
                reason.starts_with("nat_forwarding_") || reason.starts_with("nat_unavailable:"),
                "a default build's observation is about forwarding or its absence: {value}"
            );
            assert_eq!(
                value["book_opened"], false,
                "a stopped slice that never started owns no book: {value}"
            );
            LanPrecondition::Stopped
        }
        "需恢复" => {
            let reason = value["reason"].as_str().unwrap_or_default();
            assert!(
                reason.starts_with("nat_residual: forwarding_unreadable:"),
                "a default build's only never-started `需恢复` is an unreadable sysctl: {value}"
            );
            let nat = &value["nat"];
            assert!(
                nat["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("forwarding_unreadable:"),
                "the forwarding controller's observation names the sysctl read: {value}"
            );
            assert_eq!(
                nat["state"], "需恢复",
                "the observation and the slice word must agree: {value}"
            );
            assert_eq!(
                nat["owned"], false,
                "an unreadable sysctl is not evidence of ownership, and the projection must not \
                 invent any: {value}"
            );
            assert_eq!(
                value["book_opened"], false,
                "a slice that never started owns no book, whatever the word: {value}"
            );
            LanPrecondition::NatUnreadable
        }
        other => panic!("a configured never-started slice reported {other:?}: {value}"),
    }
}

/// Whether `value["reason"]` names `prefix`, directly or as core's `last=` suffix.
///
/// When a NAT observation decides the word, core keeps the reason this process
/// recorded as `nat_residual: <observation>; last=<stored reason>`, so a refusal
/// or a lock defect survives on a host that cannot read the sysctl. Matching only
/// the bare prefix would make the assertion depend on the host's privileges — and
/// matching the whole reason as a substring would let `forwarding_unreadable: …` pass for
/// `nat_residual: …`, which is a different fact.
fn reason_names(value: &Value, prefix: &str) -> bool {
    let Some(reason) = value["reason"].as_str() else {
        return false;
    };
    reason.starts_with(prefix)
        || reason
            .split_once("; last=")
            .map(|(_, stored)| stored.starts_with(prefix))
            .unwrap_or(false)
}

/// Asserts a refused call left the slice owning nothing.
fn assert_lan_owns_nothing(value: &Value, context: &str) {
    let state = value["state"].as_str().unwrap_or_default();
    assert!(
        state == "已停用" || state == "需恢复",
        "{context}: a refusal that touched nothing reports `已停用`, or `需恢复` when the sysctl \
         cannot be read, not {state:?}: {value}"
    );
    if state == "需恢复" {
        assert!(
            value["reason"]
                .as_str()
                .unwrap_or_default()
                .starts_with("nat_residual: forwarding_unreadable:"),
            "{context}: `需恢复` here must be the unreadable sysctl, not a failure of this call, \
             which is reported in the envelope: {value}"
        );
    }
    assert_eq!(value["book_opened"], false, "{context}: {value}");
}

/// `serve --start-lan` on a WAN-only configuration must not treat the disabled
/// LAN as a data-plane failure: nothing is waiting and no LAN component is
/// reported degraded (P0-1).
#[test]
fn disabled_lan_with_start_lan_does_not_stay_waiting() {
    let mut server = spawn_lan_server_with_args(false, &["--start-lan"]);
    wait_lan_ready(&mut server);
    // The data plane may still be publishing when healthz first answers, so
    // poll until WAN readiness settles; a disabled LAN must never become a
    // forever-waiting gate.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let last = body["supervision"].clone();
        assert!(
            !last["components"]
                .as_array()
                .unwrap()
                .iter()
                .any(|component| component["id"] == "lan"),
            "disabled LAN must not be reported as a degraded component: {last}"
        );
        if last["waiting"] == false {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "disabled LAN left the data plane waiting: {last}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // The management plane keeps serving; a manual LAN start still refuses
    // with the named `lan_disabled` error rather than becoming a 503 gate.
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 400, "{error}");
    assert_eq!(error["kind"], "lan_disabled");
}

/// A primary-backup generation (two non-weighted `uplink`s) with
/// `lan.enabled #false` under `serve --start-lan` is a WAN selector, not a LAN
/// request: WAN activation must not fail forever on `lan_disabled` (P0-1/P0-4).
#[test]
fn primary_backup_with_disabled_lan_does_not_retry_lan_start_forever() {
    if std::env::var_os(WAN_NAMESPACE_ENV).is_none() {
        run_wan_test_in_namespace(
            "primary_backup_with_disabled_lan_does_not_retry_lan_start_forever",
        );
        return;
    }
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        format!(
            r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{ upstream "192.0.2.1:53" }}
network {{ state-path {:?} }}
uplink "a" {{
    priority 1
    wan {{ interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1" }}
}}
uplink "b" {{
    priority 2
    wan {{ interface "wan1"; address "192.0.3.2/24"; gateway "192.0.3.1" }}
}}"#,
            state
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["serve", "--start-lan", "--config"])
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    // WAN activation must settle without a LAN component and without cycling
    // the disabled-LAN start; a failure here shows `waiting=true` or a
    // degraded `lan`/`wan` component from the retry loop.
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        let supervision = &body["supervision"];
        assert!(
            !supervision["components"]
                .as_array()
                .unwrap()
                .iter()
                .any(|component| component["id"] == "lan"),
            "disabled LAN must not be reported as a degraded component: {supervision}"
        );
        if supervision["waiting"] == false {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "primary-backup with disabled LAN stayed waiting: {supervision}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let log = std::fs::read_to_string(server._dir.path().join("serve.log")).unwrap_or_default();
    assert!(
        !log.contains("LAN slice is disabled in configuration"),
        "--start-lan must not retry a disabled LAN: {log}"
    );
}

/// A single WAN asking for IPv6 with no enabled LAN skips prefix delegation
/// instead of looping on `missing LAN interface`; the IPv4 WAN reaches ready
/// and the IPv6 half is reported degraded rather than waiting (P1-9).
#[test]
fn single_wan_ipv6_without_lan_reports_degraded_instead_of_waiting() {
    if std::env::var_os(WAN_NAMESPACE_ENV).is_none() {
        run_wan_test_in_namespace(
            "single_wan_ipv6_without_lan_reports_degraded_instead_of_waiting",
        );
        return;
    }
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        format!(
            "{}\nnetwork {{ state-path {:?} }}\nwan {{ interface \"wan0\"; address \"192.0.2.2/24\"; gateway \"192.0.2.1\"; ipv6 #true; }}\n",
            config_text(&address, "127.0.0.1:9"),
            state
        ),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["serve", "--start-lan", "--config"])
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut last = Value::Null;
    loop {
        let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
        assert_eq!(status, 200, "{body}");
        last.clone_from(&body["supervision"]);
        if last["waiting"] == false
            && last["components"]
                .as_array()
                .unwrap()
                .iter()
                .any(|component| component["id"] == "ipv6")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "IPv6 without a LAN must not keep the data plane waiting: {last}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let ipv6 = last["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["id"] == "ipv6")
        .unwrap();
    assert_eq!(ipv6["state"], "degraded", "{last}");
    assert!(
        ipv6["reason"].as_str().unwrap_or_default().contains("LAN"),
        "{last}"
    );
}

#[test]
fn lan_disabled_surface_is_read_only_and_named() {
    let mut server = spawn_lan_server(false);
    wait_lan_ready(&mut server);

    // Status is always readable: a disabled slice reports `已停用` with a named
    // reason instead of vanishing from the surface.
    let (status, body) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body["schema_version"], 1);
    assert_eq!(body["state"], "已停用");
    assert_eq!(body["reason"], "lan_disabled");
    assert!(body["captured_at"].is_string());
    assert_eq!(
        body["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(body["plan"], Value::Null);
    assert_eq!(body["leases"]["capacity"], 0);
    assert_eq!(body["dhcp"]["discover"], 0);

    let (status, config) = http(
        &server.address,
        "GET",
        "/api/v1/lan/config",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(config["schema_version"], 1);
    assert_eq!(config["enabled"], false);
    assert_eq!(config["plan"], Value::Null);
    assert!(config["captured_at"].is_string());

    let (status, leases) = http(
        &server.address,
        "GET",
        "/api/v1/lan/leases",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(leases["schema_version"], 1);
    assert_eq!(leases["leases"], json!([]));
    assert_eq!(leases["summary"]["capacity"], 0);
    assert_eq!(leases["opened"], false);
    assert!(!server.lease_path.exists());

    // A disabled slice must never look runnable: start fails closed and leaves
    // the state `已停用`.
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 400, "{error}");
    // A disabled slice refused the call outright: it is a known failure, so the
    // envelope must not hide it behind `unresolved`.
    assert_eq!(error["status"], "failed");
    assert_eq!(error["stage"], "lan_start");
    assert_eq!(error["kind"], "lan_disabled");
    let (_, after) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(after["state"], "已停用");

    let (status, stopped) = http(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200);
    assert_eq!(stopped["state"], "已停用");

    // An unconfigured slice stays out of `/api/v1/status` components: it must
    // not be counted as a healthy service the operator never enabled.
    let (_, overall) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    assert!(lan_component(&overall).is_none());

    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "status"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["state"], "已停用");
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "config"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["enabled"], false);
    let (code, _, stderr) = lan_cli(&server.config, &["lan", "leases"]);
    assert_eq!(code, Some(0), "{stderr}");
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "start"]);
    assert_eq!(code, Some(1), "a disabled start must exit nonzero");
    assert!(stdout.is_empty(), "{stdout}");
    let envelope: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(envelope["status"], "failed");
    assert_eq!(envelope["stage"], "lan_start");
    assert_eq!(envelope["kind"], "lan_disabled");
    assert!(envelope["error"].is_string());
}

#[test]
fn lan_is_authenticated_only_and_refuses_options_it_does_not_implement() {
    let mut server = spawn_lan_server(false);
    wait_lan_ready(&mut server);
    for path in [
        "/api/v1/lan/status",
        "/api/v1/lan/config",
        "/api/v1/lan/leases",
    ] {
        let (status, error) = http(&server.address, "GET", path, None, None);
        assert_eq!(status, 401, "{path}");
        assert_eq!(error["stage"], "authentication");
        assert!(error["captured_at"].is_string());
    }
    let (status, _) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some("wrong-token"),
        None,
    );
    assert_eq!(status, 401);
    for path in ["/api/v1/lan/start", "/api/v1/lan/stop"] {
        let (status, error) = http(&server.address, "POST", path, None, Some("{}"));
        assert_eq!(status, 401, "{path}");
        assert_eq!(error["stage"], "authentication");
    }

    // Malformed JSON keeps the unified envelope instead of Axum's plain text.
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{"),
    );
    assert_eq!(status, 400);
    assert_eq!(error["schema_version"], 1);
    assert_eq!(error["stage"], "request_json");

    // Neither lifecycle verb implements any option yet; an unknown field is
    // refused so a caller cannot believe an ignored knob took effect.
    for path in ["/api/v1/lan/start", "/api/v1/lan/stop"] {
        let (status, error) = http(
            &server.address,
            "POST",
            path,
            Some(TOKEN),
            Some(r#"{"force":true}"#),
        );
        assert_eq!(status, 400, "{path}");
        assert_eq!(error["schema_version"], 1);
        assert_eq!(error["stage"], "request_json");
        assert_eq!(error["kind"], "unknown_field");
    }

    // The lease surface is read-only; a POST is a method error with a kind.
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/lan/leases",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 405);
    assert_eq!(error["kind"], "method_not_allowed");
    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/lan/start",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 405);
    assert_eq!(error["kind"], "method_not_allowed");
}

#[test]
fn serve_start_lan_rolls_back_forwarding_on_sigterm() {
    if std::env::var_os(LAN_NAMESPACE_ENV).is_none() {
        run_lan_test_in_namespace("serve_start_lan_rolls_back_forwarding_on_sigterm");
        return;
    }

    // New network namespaces may inherit enabled forwarding. Force a real
    // transition so process exit alone cannot satisfy the rollback assertion.
    const FORWARD: &str = "/proc/sys/net/ipv4/ip_forward";
    assert_ne!(
        std::fs::read_link("/proc/self/ns/net").unwrap(),
        std::path::PathBuf::from(std::env::var_os("LOIMI_OUTER_NETNS").unwrap())
    );
    std::fs::write(FORWARD, "0\n").unwrap();
    let mut server = spawn_lan_server_with_args(true, &["--start-lan"]);
    wait_lan_ready(&mut server);
    let (status, lan) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{lan}");
    assert_eq!(lan["reason"], "lan_running", "{lan}");
    assert_eq!(std::fs::read_to_string(FORWARD).unwrap().trim(), "1");

    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(server.child.id().to_string())
            .status()
            .unwrap()
            .success()
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(exit) = server.child.try_wait().unwrap() {
            assert!(exit.success(), "serve exited with {exit}");
            break;
        }
        assert!(Instant::now() < deadline, "SIGTERM shutdown timed out");
        std::thread::sleep(Duration::from_millis(40));
    }
    assert_eq!(std::fs::read_to_string(FORWARD).unwrap().trim(), "0");
}

#[test]
fn lan_lifecycle_config_and_leases_round_trip_in_a_network_namespace() {
    if std::env::var_os(LAN_NAMESPACE_ENV).is_some() {
        lan_lifecycle_in_namespace();
        return;
    }
    run_lan_test_in_namespace("lan_lifecycle_config_and_leases_round_trip_in_a_network_namespace");
}

fn lan_lifecycle_in_namespace() {
    let mut server = spawn_lan_server(true);
    wait_lan_ready(&mut server);

    // The plan projection is read-only: reading it must not create the lease
    // file and must leave forwarding unchanged.
    let (status, config) = http(
        &server.address,
        "GET",
        "/api/v1/lan/config",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{config}");
    assert_eq!(config["enabled"], true);
    let plan = &config["plan"];
    assert_eq!(plan["interface"], "lo");
    assert_eq!(plan["gateway"], LAN_GATEWAY);
    assert_eq!(plan["prefixlen"], 24);
    assert_eq!(plan["lan_cidr"], "10.77.0.0/24");
    assert_eq!(plan["pool_start"], "10.77.0.100");
    assert_eq!(plan["pool_end"], "10.77.0.120");
    assert_eq!(plan["pool_capacity"], 21);
    assert_eq!(plan["lease_seconds"], 600);
    assert_eq!(plan["offer_seconds"], 60);
    assert_eq!(plan["dns_listen"], format!("{LAN_GATEWAY}:53"));
    assert_eq!(plan["dns_upstreams"], json!([format!("{LAN_UPSTREAM}:53")]));
    assert_eq!(plan["masquerade"], false);
    assert!(!server.lease_path.exists());

    // A configured slice appears in `/api/v1/status` with a closed L1 word.
    let (_, overall) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    let component = lan_component(&overall).expect("a configured LAN slice is listed");
    assert_eq!(component["state"], "已停用");
    assert_eq!(component["reason"], "lan_disabled");
    assert!(component["observed_at"].is_string());

    let (_, before) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(before["state"], "已停用");
    assert_eq!(before["plan"]["gateway"], LAN_GATEWAY);
    assert_eq!(before["nat"]["owned"], false);
    // The backend is a build fact reported on every NAT observation, so a reader
    // never has to infer it from an empty table name.

    // Start: leases opened, NAT owned, then sockets bound.
    let (status, started) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200, "{started}");
    assert_eq!(started["state"], "运行中");
    assert_eq!(started["reason"], "lan_running");
    assert_eq!(started["nat"]["state"], "运行中");
    assert_eq!(started["nat"]["forwarding"], "1");
    assert_eq!(started["nat"]["owned"], false);
    assert_eq!(started["nat"]["reason"], "nat_forwarding_owned");
    assert!(started["captured_at"].is_string());
    assert_eq!(
        started["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );

    let (_, overall) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    let component = lan_component(&overall).unwrap();
    assert_eq!(component["state"], "运行中");
    assert_eq!(component["reason"], "lan_running");

    // A second start is refused and does not apply NAT twice.
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 409, "{error}");
    assert_eq!(error["stage"], "lan_start");
    assert_eq!(error["kind"], "already_started");
    // A known refusal is `failed`, not `unresolved`: the gateway knows it did
    // not start a second time, so there is nothing to verify before retrying
    // (there is nothing to retry at all — the slice is already running).
    assert_eq!(error["status"], "failed", "{error}");

    // A real DHCP DISCOVER then REQUEST through the API-owned sockets makes a
    // lease observable, so `leases` is not an empty-shaped lie.
    let client = UdpSocket::bind("0.0.0.0:0").unwrap();
    client
        .send_to(
            &lan_dhcp_frame(1, [0x02, 0, 0, 0, 0, 0x01], 0x1234_5678, None),
            (std::net::Ipv4Addr::LOCALHOST, LAN_LEASE_PORT),
        )
        .expect("discover sent");
    let offered = wait_for_lease(&server.address, |summary| summary["offered"] == 1);
    let offered_address = offered["address"].as_str().unwrap().to_owned();
    client
        .send_to(
            &lan_dhcp_frame(
                3,
                [0x02, 0, 0, 0, 0, 0x01],
                0x1234_5678,
                Some(lan_parse_address(&offered_address)),
            ),
            (std::net::Ipv4Addr::LOCALHOST, LAN_LEASE_PORT),
        )
        .expect("request sent");
    let bound = wait_for_lease(&server.address, |summary| summary["bound"] == 1);
    assert_eq!(bound["address"], offered_address);

    let (status, leases) = http(
        &server.address,
        "GET",
        "/api/v1/lan/leases",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{leases}");
    assert_eq!(leases["schema_version"], 1);
    assert_eq!(
        leases["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(leases["summary"]["bound"], 1);
    assert_eq!(leases["summary"]["capacity"], 21);
    assert_eq!(leases["summary"]["free"], 20);
    // The book is open, so the counts are observations, not placeholders.
    assert_eq!(leases["opened"], true);
    let bindings = leases["leases"].as_array().unwrap();
    assert_eq!(bindings.len(), 1);
    let binding = &bindings[0];
    assert_eq!(binding["address"], offered_address);
    assert_eq!(binding["state"], "bound");
    assert_eq!(binding["client"], "hw:02:00:00:00:00:01");
    assert!(binding["seconds_remaining"].as_u64().is_some());
    assert!(binding["expires_at"].as_u64().is_some());
    // Lease privacy: the surface carries lease facts only. There is no raw MAC
    // field (a hardware address must not read as an authorization token — this
    // slice has no per-MAC authorization) and no write affordance.
    assert!(binding.get("mac").is_none(), "{binding}");
    assert!(leases.get("mac").is_none());

    // Reading leases never rewrites the lease file.
    let before_read = std::fs::read(&server.lease_path).unwrap();
    let (_, _) = http(
        &server.address,
        "GET",
        "/api/v1/lan/leases",
        Some(TOKEN),
        None,
    );
    assert_eq!(std::fs::read(&server.lease_path).unwrap(), before_read);

    // CLI reads the same three views and exits zero.
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "status"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["state"], "运行中");
    assert_eq!(cli["plan"]["gateway"], LAN_GATEWAY);
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "leases"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["summary"]["bound"], 1);
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "config"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["plan"]["pool_capacity"], 21);

    // Stop unbinds first, then releases NAT; state returns to `已停用`.
    let (status, stopped) = http(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200, "{stopped}");
    assert_eq!(stopped["state"], "已停用");
    assert_eq!(stopped["reason"], "lan_stopped");
    assert_eq!(stopped["nat"]["owned"], false);
    // A repeated stop is idempotent and answers `已停用` instead of hanging.
    let (status, again) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("the repeated `lan stop` never answered: {reason}"));
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["state"], "已停用");

    // Restarting after a stop must work, and a second start must be refused with
    // the same distinction the HTTP statuses carry.
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "start"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["state"], "运行中");
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "start"]);
    assert_eq!(code, Some(1), "a second start must exit nonzero");
    let envelope: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(envelope["kind"], "already_started");
    assert!(stdout.is_empty(), "{stdout}");

    // A CLI stop from `运行中` returns to `已停用`, and the read surfaces agree.
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "stop"]);
    assert_eq!(code, Some(0), "{stderr}");
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["state"], "已停用");
    let (_, after) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(after["state"], "已停用");
    assert_eq!(after["nat"]["owned"], false);
    let (_, overall) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    assert_eq!(lan_component(&overall).unwrap()["state"], "已停用");
}

/// Regression for the idempotent `lan stop` path.
///
/// `LanService::stop` once returned `self.status()` from inside the guard that
/// holds the phase mutex; `status()` locks that mutex again, and
/// `std::sync::Mutex` is not reentrant, so a stop on an already-stopped slice
/// never returned and left the slice permanently wedged. The management surface
/// bounds every seam call (named `lan_timeout` 503) rather than hanging a
/// request, but the real contract is that the second stop answers `已停用` and
/// the slice stays usable — which is what this test asserts end to end through
/// HTTP.
#[test]
fn a_repeated_lan_stop_is_idempotent_and_never_hangs() {
    if std::env::var_os(LAN_NAMESPACE_ENV).is_some() {
        repeated_stop_in_namespace();
        return;
    }
    run_lan_test_in_namespace("a_repeated_lan_stop_is_idempotent_and_never_hangs");
}

fn repeated_stop_in_namespace() {
    let mut server = spawn_lan_server(true);
    wait_lan_ready(&mut server);
    let (status, started) = http(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200, "{started}");
    let (status, stopped) = http(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    );
    assert_eq!(status, 200, "{stopped}");
    assert_eq!(stopped["state"], "已停用");

    let (status, and_again) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("the repeated `lan stop` never answered: {reason}"));
    assert_eq!(
        status, 200,
        "a repeated stop is documented as idempotent and must answer 200 `已停用`, not {status}: {and_again}"
    );
    assert_eq!(and_again["state"], "已停用");
    // The slice must still be usable afterwards, not wedged behind a deadlock.
    let (status, restarted) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("`lan start` after a repeated stop never answered: {reason}"));
    assert_eq!(
        status, 200,
        "the slice must remain usable after a repeated stop: {restarted}"
    );
    assert_eq!(restarted["state"], "运行中");
}

fn lan_parse_address(text: &str) -> [u8; 4] {
    let parts: Vec<u8> = text.split('.').map(|part| part.parse().unwrap()).collect();
    [parts[0], parts[1], parts[2], parts[3]]
}

/// Polls the read-only lease surface until `predicate` holds. DHCP handling runs
/// on a socket thread, so the surface is eventually consistent.
fn wait_for_lease(address: &str, predicate: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let (status, leases) = http(address, "GET", "/api/v1/lan/leases", Some(TOKEN), None);
        assert_eq!(status, 200, "{leases}");
        if predicate(&leases["summary"]) {
            return leases["leases"]
                .as_array()
                .and_then(|items| items.first())
                .cloned()
                .unwrap_or(Value::Null);
        }
        last = leases;
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!("no matching lease within 5s: {last}");
}

/// A minimal BOOTP/DHCPv4 frame: 240 byte header, magic cookie, message type and
/// an optional requested-address option.
fn lan_dhcp_frame(message_type: u8, mac: [u8; 6], xid: u32, requested: Option<[u8; 4]>) -> Vec<u8> {
    let mut frame = vec![0u8; 240];
    frame[0] = 1; // BOOTREQUEST
    frame[1] = 1; // Ethernet
    frame[2] = 6; // hardware address length
    frame[4..8].copy_from_slice(&xid.to_be_bytes());
    frame[28..34].copy_from_slice(&mac);
    frame[236..240].copy_from_slice(&[0x63, 0x82, 0x53, 0x63]);
    frame.extend_from_slice(&[53, 1, message_type]);
    if let Some(address) = requested {
        frame.extend_from_slice(&[50, 4]);
        frame.extend_from_slice(&address);
    }
    frame.push(255);
    frame
}

// ---------------------------------------------------------------------------
// LAN lifecycle: an unanswered start/stop is an unknown outcome, not a failure
// ---------------------------------------------------------------------------
//
// `start` mutates `ip_forward`, sockets and the lease file through
// seams a request timeout cannot cancel: once `tokio::time::timeout` fires, the
// blocking task keeps running and may still settle the slice. The API must say
// so — `503 lan_outcome_unknown` naming `/api/v1/lan/status` — because an
// operator who reads "failed" retries a `start` that may already have applied NAT
// and bound the DHCP socket, and a retry is what turns one unanswered start into
// two servers fighting for the same port.
//
// The wedge is real, not injected: the lease path is a FIFO with no writer, so
// `LeaseBook::load` blocks in `open(2)` exactly as a hung NFS mount or a stuck
// volume would. That point is before NAT ownership, so no privileged kernel state
// is touched and the test needs no root and no network namespace.
#[test]
fn a_wedged_lan_start_reports_an_unknown_outcome_and_never_asks_for_a_retry() {
    let mut server = spawn_wedged_lan_server();
    wait_lan_ready(&mut server);

    // 1. The slice is configured but has not started: the placeholder contract.
    let (status, before) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{before}");
    assert_eq!(before["book_opened"], false);
    let precondition = lan_precondition(&before);
    assert!(
        !before["nat"]["owned"].as_bool().unwrap_or(true),
        "a never-started slice must not already own the forwarding state: {before}"
    );
    // The placeholder contract and the recovery word are different facts, and
    // this test's later assertions depend on the surface not confusing them: a
    // slice whose sysctl cannot be read still carries the reason this process
    // recorded (`last=lan_disabled`), it does not launder it away.
    match precondition {
        LanPrecondition::Stopped => assert_eq!(before["reason"], "lan_disabled", "{before}"),
        LanPrecondition::NatUnreadable => assert!(
            reason_names(&before, "lan_disabled"),
            "the unreadable sysctl must not erase the reason this slice recorded: {before}"
        ),
    }
    let (status, leases) = http(
        &server.address,
        "GET",
        "/api/v1/lan/leases",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{leases}");
    assert_eq!(leases["opened"], false);
    // Capacity is a configuration fact, so a closed book still reports the pool.
    assert_eq!(leases["summary"]["capacity"], 11);

    // 2. `start` reaches the wedged lease book and never answers. `http_bounded`
    //    allows 30s against the surface's 10s bound, so the response is the
    //    surface's own deadline and not the client's read timeout.
    let (status, unknown) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("a wedged start must still answer: {reason}"));
    assert_eq!(status, 503, "{unknown}");
    assert_eq!(unknown["schema_version"], 1);
    assert_eq!(
        unknown["status"], "unresolved",
        "an unanswered mutation is `unresolved`, never `failed`: {unknown}"
    );
    assert_eq!(
        unknown["stage"], "lan_outcome_unknown",
        "a mutation past its deadline is not `lan_timeout` (that word is a read) and not `lan_start` (that word is a failure): {unknown}"
    );
    assert_eq!(unknown["kind"], "outcome_unknown");
    assert_eq!(
        unknown["outcome"], "unknown",
        "the envelope must not claim either success or failure: {unknown}"
    );
    assert_eq!(
        unknown["details"]["status_path"], "/api/v1/lan/status",
        "the operator must be told what to read instead of retrying: {unknown}"
    );
    assert_eq!(unknown["details"]["retry"], "query_status_first");
    // The envelope also names the one action a wedged worker leaves, and says
    // what makes it the only one: the blocking work cannot be cancelled, so a
    // client that keeps waiting or retrying has no exit. Without this field a
    // script would have to invent an action — and the inventable one is the
    // retry this whole state exists to forbid.
    assert_eq!(
        unknown["details"]["operator_action"], "restart_process",
        "the operator must be told the one action left: {unknown}"
    );
    let note = unknown["details"]["operator_action_note"]
        .as_str()
        .unwrap_or_default();
    assert!(
        note.contains("restart_process"),
        "the note must name the action it explains: {unknown}"
    );
    assert!(
        note.contains("cannot cancel"),
        "the note must state the boundary, not just the advice: {unknown}"
    );
    assert!(
        !note.contains("retry the"),
        "the note must not offer a retry: {unknown}"
    );
    assert!(
        unknown["error"]
            .as_str()
            .unwrap()
            .contains("/api/v1/lan/status"),
        "{unknown}"
    );
    assert!(unknown["captured_at"].is_string());
    assert_eq!(
        unknown["source_revision"],
        format!("loimi-{}", env!("CARGO_PKG_VERSION"))
    );

    // 3. The status read is the authority and still answers while a lifecycle
    //    call is wedged: the gate covers mutations only. A read that also blocked
    //    would leave the operator no way to learn anything.
    let (status, during) = http_bounded(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    )
    .unwrap_or_else(|reason| panic!("status must answer while start is wedged: {reason}"));
    assert_eq!(status, 200, "{during}");
    assert_eq!(
        during["state"], "需恢复",
        "a start that has not settled owns nothing, so it is not `运行中`: {during}"
    );
    assert_eq!(during["reason"], "lan_starting", "{during}");
    assert!(
        during.get("book_opened").is_some(),
        "the status must carry `book_opened` so the counts can be read as placeholders: {during}"
    );
    assert_eq!(during["book_opened"], false);
    let (status, leases) = http_bounded(
        &server.address,
        "GET",
        "/api/v1/lan/leases",
        Some(TOKEN),
        None,
    )
    .unwrap_or_else(|reason| panic!("leases must answer while start is wedged: {reason}"));
    assert_eq!(status, 200, "{leases}");
    assert_eq!(
        leases["opened"], false,
        "a start stuck before the book was published does not own one: {leases}"
    );
    assert_eq!(leases["summary"]["capacity"], 11);
    assert_eq!(leases["summary"]["bound"], 0);

    // 4. A retry is refused instead of queued behind the unanswered call: a
    //    queued retry would eventually report the *first* call's outcome as its
    //    own, hiding that the first call was still running.
    let (status, busy) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("a refused retry must answer at once: {reason}"));
    assert_eq!(status, 409, "{busy}");
    assert_eq!(busy["status"], "unresolved", "{busy}");
    assert_eq!(busy["stage"], "lan_outcome_unknown");
    assert_eq!(busy["kind"], "lifecycle_busy");
    assert_eq!(busy["outcome"], "unknown");
    assert_eq!(busy["details"]["status_path"], "/api/v1/lan/status");
    // The busy refusal names the same action, with the note that says what turns
    // it into the restart case: the refusal alone only proves an earlier call owns
    // the gate, and one that is merely slow releases it on its own.
    assert_eq!(busy["details"]["operator_action"], "restart_process");
    assert!(
        busy["details"]["operator_action_note"]
            .as_str()
            .unwrap_or_default()
            .contains("wedged"),
        "the busy note must state the condition, not claim the wedge: {busy}"
    );
    assert_ne!(
        unknown["details"]["operator_action_note"], busy["details"]["operator_action_note"],
        "the two unresolved states need their own notes: {unknown} / {busy}"
    );
    assert!(busy["error"].as_str().unwrap().contains("start"), "{busy}");

    // A different lifecycle verb is refused by the same gate: `stop` while a
    // `start` is unresolved would race the resource it is trying to release.
    let (status, busy) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("a refused stop must answer at once: {reason}"));
    assert_eq!(status, 409, "{busy}");
    assert_eq!(busy["kind"], "lifecycle_busy");

    // 5. The CLI is the same contract for a human: nonzero exit, `unresolved`
    //    status, the status path named, and no stdout pretending to be a result.
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "start"]);
    assert_eq!(
        code,
        Some(1),
        "an unknown outcome must not exit zero: {stderr}"
    );
    assert!(
        stdout.is_empty(),
        "an unresolved start has no status payload to print: {stdout}"
    );
    let envelope: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(
        envelope["status"], "unresolved",
        "a timed-out lifecycle call is `unresolved`, not `failed`: {envelope}"
    );
    assert_eq!(envelope["stage"], "lan_outcome_unknown");
    assert_eq!(envelope["status_path"], "/api/v1/lan/status");
    assert_eq!(envelope["retry"], "query_status_first");
    // The CLI prints the same one action, spelled with the gateway's constant, so
    // a human reading a nonzero exit learns that the fix is process-scoped.
    assert_eq!(envelope["operator_action"], "restart_process");
    // The note is the gateway's own text for *whichever* unresolved state this
    // invocation met: by the time the CLI runs, the first call is still wedged, so
    // it meets `lifecycle_busy` — and that state's note is conditional rather than
    // claiming the wedge. Asserting the exact sentence keeps the CLI from
    // paraphrasing a boundary only the gateway can state.
    let note = envelope["operator_action_note"]
        .as_str()
        .unwrap_or_default();
    assert!(
        note == loimi::lan_api::LAN_OPERATOR_ACTION_NOTE
            || note == loimi::lan_api::LAN_OPERATOR_ACTION_NOTE_BUSY,
        "the CLI must carry the gateway's note verbatim: {envelope}"
    );
    assert!(
        note.contains("restart_process"),
        "the CLI must carry the boundary, not only the word: {envelope}"
    );
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "status"]);
    assert_eq!(
        code,
        Some(0),
        "the CLI must still be able to read the authority: {stderr}"
    );
    let cli: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(cli["state"], "需恢复");
    assert_eq!(cli["book_opened"], false);

    drop(server);
}

/// SIGTERM after a wedged `POST /api/v1/lan/start`.
///
/// The HTTP request already answered `503 lan_outcome_unknown` after its 10s
/// bound, but the worker still owns the lifecycle gate and the slice
/// transaction on the FIFO read. SIGTERM must not wait for that thread: the
/// process exits in bounded time, releases the lease lock by closing its fds,
/// and reports the unconfirmed cleanup as `stage=serve`/`kind=stop_incomplete`
/// rather than zero or `outcome_unknown`.
#[test]
fn a_wedged_lan_start_does_not_hold_sigterm_open_and_reports_unconfirmed_cleanup() {
    let mut server = spawn_wedged_lan_server();
    wait_lan_ready(&mut server);
    let (status, unknown) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("a wedged start must still answer: {reason}"));
    assert_eq!(status, 503, "{unknown}");
    assert_eq!(unknown["stage"], "lan_outcome_unknown", "{unknown}");
    wait_until_locked(&server);

    let lock = lock_file_path(&server.lease_path);
    sigterm(&mut server);
    let exit = wait_for_sigterm_exit(&mut server, Duration::from_secs(15));
    assert_eq!(
        exit.code(),
        Some(1),
        "unconfirmed cleanup must not exit zero: {exit}\n{}",
        serve_log(&server)
    );
    let log = serve_log(&server);
    assert!(log.contains("shutdown requested"), "{log}");
    assert!(
        log.contains("SIGTERM teardown did not confirm cleanup"),
        "{log}"
    );
    assert!(
        log.contains("LAN lifecycle worker is still in flight"),
        "{log}"
    );
    let envelope = process_failure_envelope(&log);
    assert_eq!(envelope["schema_version"], 1, "{envelope}");
    assert_eq!(envelope["status"], "failed", "{envelope}");
    assert_eq!(envelope["stage"], "serve", "{envelope}");
    assert_eq!(envelope["kind"], "stop_incomplete", "{envelope}");
    assert!(
        envelope.get("operator_action").is_none(),
        "a process exit is not an unanswered HTTP call: {envelope}"
    );
    assert!(envelope.get("status_path").is_none(), "{envelope}");
    let message = envelope["error"].as_str().unwrap_or_default();
    assert!(message.contains("unconfirmed"), "{envelope}");
    wait_until_unlocked(&lock);
}

/// SIGTERM while `serve --start-lan` is wedged in its first LAN start.
///
/// Here the data-plane driver itself owns the blocked `LanSurface::start`
/// before management can answer anything about it. The driver bound must end
/// the wait, the final release must not join the wedged transaction, and the
/// process must still exit nonzero in bounded time with the lease lock free.
#[test]
fn a_wedged_start_lan_driver_does_not_hold_sigterm_open_and_reports_unconfirmed_cleanup() {
    let mut server = spawn_wedged_lan_server_with_args(&["--start-lan"]);
    wait_lan_ready(&mut server);
    wait_until_locked(&server);
    let lock = lock_file_path(&server.lease_path);

    sigterm(&mut server);
    let exit = wait_for_sigterm_exit(&mut server, Duration::from_secs(25));
    assert_eq!(
        exit.code(),
        Some(1),
        "unconfirmed cleanup must not exit zero: {exit}\n{}",
        serve_log(&server)
    );
    let log = serve_log(&server);
    assert!(log.contains("shutdown requested"), "{log}");
    assert!(
        log.contains("SIGTERM teardown did not confirm cleanup"),
        "{log}"
    );
    assert!(
        log.contains("did not finish cleanup within 12s"),
        "the driver wait must be bounded by the documented grace: {log}"
    );
    assert!(log.contains("final LAN release failed"), "{log}");
    let envelope = process_failure_envelope(&log);
    assert_eq!(envelope["schema_version"], 1, "{envelope}");
    assert_eq!(envelope["status"], "failed", "{envelope}");
    assert_eq!(envelope["stage"], "serve", "{envelope}");
    assert_eq!(envelope["kind"], "stop_incomplete", "{envelope}");
    assert!(
        envelope.get("operator_action").is_none(),
        "a process exit is not an unanswered HTTP call: {envelope}"
    );
    wait_until_unlocked(&lock);
}

fn sigterm(server: &mut LanServer) {
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(server.child.id().to_string())
            .status()
            .unwrap()
            .success(),
        "kill -TERM failed"
    );
}

fn wait_for_sigterm_exit(server: &mut LanServer, timeout: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(exit) = server.child.try_wait().unwrap() {
            return exit;
        }
        if Instant::now() >= deadline {
            panic!(
                "serve did not exit after SIGTERM within {timeout:?}:\n{}",
                serve_log(server)
            );
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn serve_log(server: &LanServer) -> String {
    std::fs::read_to_string(server.dir.path().join("serve.log")).unwrap_or_default()
}

fn wait_until_locked(server: &LanServer) {
    let lock = lock_file_path(&server.lease_path);
    let deadline = Instant::now() + Duration::from_secs(10);
    while lock_is_free(&lock) {
        assert!(
            Instant::now() < deadline,
            "the wedged worker never took the lease lock ({}):\n{}",
            lock.display(),
            serve_log(server)
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn process_failure_envelope(log: &str) -> Value {
    log.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|value| value["stage"] == "serve" && value.get("status").is_some())
        .unwrap_or_else(|| panic!("no stage=serve failure envelope in log:\n{log}"))
}

/// A configured LAN slice whose lease file is a FIFO with no writer.
///
/// `spawn_lan_server` writes the config; this variant makes the lease *path* a
/// named pipe so the very first block in `LeaseBook::load` parks in `open(2)`.
/// Nothing privileged happens before that point, so the test runs unprivileged
/// on the host.
fn spawn_wedged_lan_server() -> LanServer {
    spawn_wedged_lan_server_with_args(&[])
}

/// The same FIFO wedge in `--start-lan` mode, where the driver reaches
/// `LanSurface::start` before the management HTTP surface can answer.
fn spawn_wedged_lan_server_with_args(args: &[&str]) -> LanServer {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let lease_path = dir.path().join("wedged-leases.toml");
    let fifo = Command::new("mkfifo")
        .arg(&lease_path)
        .status()
        .expect("mkfifo must be available to model a wedged lease file");
    assert!(
        fifo.success(),
        "mkfifo {} failed: {fifo:?}",
        lease_path.display()
    );
    std::fs::write(
        &config,
        wedged_lan_config(dir.path(), &address, &lease_path),
    )
    .unwrap();
    let log = std::fs::File::create(dir.path().join("serve.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .args(args)
        .arg("--config")
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    LanServer {
        child,
        address,
        dir,
        config,
        lease_path,
        _lifecycle: lifecycle,
    }
}

/// The same shape as [`lan_config_text`], with the lease path pointed at a FIFO.
fn wedged_lan_config(dir: &std::path::Path, address: &str, lease_path: &std::path::Path) -> String {
    format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{
    upstream "{LAN_UPSTREAM}:53"
    timeout-ms 500
}}
network {{
    state-path {:?}
}}
lan {{
    enabled #true
    interface "lo"
    address "{LAN_GATEWAY}/24"
    pool-start "10.77.0.100"
    pool-end "10.77.0.110"
    lease-path {:?}
    forwarding-state-path {:?}
    lease-seconds 600
    offer-seconds 60
    dns-listen "{LAN_GATEWAY}:53"
    dns-upstream "{LAN_UPSTREAM}:53"
    masquerade #false
}}
"#,
        dir.join("network-state.toml"),
        lease_path,
        dir.join("forwarding.toml"),
    )
}

// ---------------------------------------------------------------------------
// LAN cross-process lock: a second gateway is a conflict, not a server error
// ---------------------------------------------------------------------------
//
// `loimi-core` now holds an advisory `flock(2)` on `<lease_path>.lock`, so a
// second gateway over the same slice is refused with `lan_already_running`
// before it touches the lease book, forwarding or a port. That refusal is a fact
// about *the request* — it was never started — while the gateway answering it is
// perfectly healthy. The management surface must therefore answer `409`, the
// same conflict class as the in-process `already_started`, and must keep the
// name so a script can tell "another gateway serves this slice" from
// "this gateway is broken" (`500`) or "the lock file is unusable" (`lan_lock`).
//
// The holder here is `flock(1)` in its own process, which is exactly the kernel
// state a second `loimi` would create: an external open file description on the
// lock file. Nothing privileged is reachable, because the refusal happens before
// the first forwarding change or bind.
#[test]
fn a_second_gateway_over_one_lease_file_is_a_named_conflict_not_a_server_error() {
    let mut server = spawn_lan_server(true);
    wait_lan_ready(&mut server);

    // Precondition: this gateway is healthy and not running yet. A `409` later
    // must come from the lock, not from a phase this process already holds.
    let (status, before) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{before}");
    let precondition = lan_precondition(&before);
    // Either way this slice provably owns nothing yet, which is the fact the
    // `409` assertions below depend on.
    assert_lan_owns_nothing(&before, "the lock-conflict precondition");
    if precondition == LanPrecondition::Stopped {
        assert_eq!(before["reason"], "lan_disabled", "{before}");
    }

    // Another process takes the lease lock first.
    let lock_path = lock_file_path(&server.lease_path);
    let holder = spawn_lock_holder(&lock_path);

    // 1. `start` is refused with the named conflict, not with a 5xx.
    let (status, refused) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("a refused start must answer: {reason}"));
    assert_eq!(
        status, 409,
        "another gateway serving this slice is a conflict, not a broken gateway: {refused}"
    );
    assert_eq!(refused["schema_version"], 1);
    assert_eq!(refused["stage"], "lan_start");
    assert_eq!(
        refused["kind"], "lan_already_running",
        "the kind must survive so a script can distinguish it from `lan_lock` and `already_started`: {refused}"
    );
    assert_eq!(
        refused["status"], "failed",
        "the refusal is a known outcome: this gateway did not start, and there is nothing to verify first"
    );
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("one gateway serves one lease file"),
        "the message must say what the operator has to change: {refused}"
    );

    // 2. The refusal owns nothing: the book is closed and no lease file was
    //    created by this attempt.
    //
    let (status, after) = http_bounded(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    )
    .unwrap_or_else(|reason| panic!("status must answer after a refusal: {reason}"));
    assert_eq!(status, 200, "{after}");
    assert_lan_owns_nothing(&after, "a refused start");
    assert!(
        reason_names(&after, "lan_already_running:"),
        "the reason must name the refusal so the operator sees why: {after}"
    );
    let (status, leases) = http_bounded(
        &server.address,
        "GET",
        "/api/v1/lan/leases",
        Some(TOKEN),
        None,
    )
    .unwrap_or_else(|reason| panic!("leases must answer after a refusal: {reason}"));
    assert_eq!(status, 200, "{leases}");
    assert_eq!(leases["opened"], false, "{leases}");
    assert_eq!(leases["leases"], json!([]), "{leases}");
    assert!(
        !server.lease_path.exists(),
        "a refused start must not create the lease file"
    );

    // 3. The CLI keeps the name and exits nonzero: a script retrying on
    //    `request_failed` would retry a conflict that nothing will resolve.
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "start"]);
    assert_eq!(code, Some(1), "a refused start must exit nonzero: {stderr}");
    assert!(
        stdout.is_empty(),
        "a refusal has no status payload to print: {stdout}"
    );
    let envelope: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(
        envelope["status"], "failed",
        "a refusal is `failed`, not `unresolved`: nothing may still take effect: {envelope}"
    );
    assert_eq!(envelope["stage"], "lan_start");
    assert_eq!(
        envelope["kind"], "lan_already_running",
        "the CLI must not flatten the conflict into `request_failed`: {envelope}"
    );
    assert!(
        envelope.get("status_path").is_none(),
        "a known refusal must not be given a retry hint: {envelope}"
    );
    // Nor an operator action: a `409` here is settled — another gateway owns the
    // slice — and telling its operator to restart *this* process would end a
    // healthy gateway without releasing anything the peer holds.
    assert!(
        envelope.get("operator_action").is_none(),
        "a known refusal must not be told to restart the process: {envelope}"
    );

    // Repeating the start after release can enable forwarding. Run that
    // part only in an isolated namespace, including the initial conflict.
    drop(holder);
    wait_until_unlocked(&lock_path);
    if std::env::var_os(LAN_NAMESPACE_ENV).is_none() {
        run_lan_test_in_namespace(
            "a_second_gateway_over_one_lease_file_is_a_named_conflict_not_a_server_error",
        );
        return;
    }
    assert_ne!(
        std::fs::read_link("/proc/self/ns/net").unwrap(),
        std::path::PathBuf::from(std::env::var_os("LOIMI_OUTER_NETNS").unwrap())
    );
    let (status, after_release) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("a start after release must answer: {reason}"));
    assert_eq!(status, 200, "{after_release}");
    assert_eq!(after_release["state"], "运行中", "{after_release}");
    assert_eq!(after_release["book_opened"], true);
    let (status, stopped) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/stop",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("stop must answer: {reason}"));
    assert_eq!(status, 200, "{stopped}");
    assert_eq!(stopped["state"], "已停用");
}

/// An unusable lock file is its own named failure, not a peer and not a 4xx.
///
/// `LanService::start` reaches three different refusals before it owns anything,
/// and the operator action differs for each: `already_started`/`already_starting`
/// (this process is busy), `lan_already_running` (another process serves this
/// lease file) and `lease_lock` (the lock file cannot be created or opened — a
/// defect of *this* machine's configuration). The last one is a server-side
/// failure (`500`), but it must keep its name on the wire and in the CLI: a CLI
/// that flattened it into `request_failed` would leave the operator with no way
/// to tell "fix the path or its permissions" from "stop the other gateway".
///
/// The condition is modelled without privileges: the lock path is a directory,
/// so `open(2)` fails with `EISDIR` exactly where a permission or path error
/// would.
#[test]
fn an_unusable_lock_file_is_a_named_server_failure_not_a_peer_conflict() {
    let mut server = spawn_lan_server(true);
    wait_lan_ready(&mut server);

    let (status, before) = http(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{before}");
    lan_precondition(&before);
    assert_lan_owns_nothing(&before, "the unusable-lock precondition");

    // Make the lock file unopenable, then ask for a start.
    let lock_path = lock_file_path(&server.lease_path);
    std::fs::create_dir_all(&lock_path).unwrap();

    let (status, error) = http_bounded(
        &server.address,
        "POST",
        "/api/v1/lan/start",
        Some(TOKEN),
        Some("{}"),
    )
    .unwrap_or_else(|reason| panic!("an unusable lock file must still answer: {reason}"));
    assert_eq!(
        status, 500,
        "an unusable lock file is this machine's defect, not a refusal of the request: {error}"
    );
    assert_eq!(error["schema_version"], 1);
    assert_eq!(error["stage"], "lan_start");
    assert_eq!(
        error["kind"], "lease_lock",
        "the name must survive so it is not read as `lan_already_running`: {error}"
    );
    assert_eq!(
        error["status"], "failed",
        "nothing is in flight, so the outcome is known: {error}"
    );
    assert!(
        error
            .get("details")
            .is_none_or(|details| details.get("status_path").is_none()),
        "a known failure must not be given an unknown-outcome retry hint: {error}"
    );

    // The slice owns nothing: book still closed, and the reason names the lock
    // file rather than a peer gateway.
    //
    // The reason is what this assertion is about, and an unreadable forwarding state
    // does not discard it: core reports `nat_residual: forwarding_unreadable: …;
    // last=lease_lock: …`. Following the `last=` suffix keeps the contract —
    // the lock-file defect is still named — without demanding that the word be
    // `已停用`, which on this host it cannot be.
    let (status, after) = http_bounded(
        &server.address,
        "GET",
        "/api/v1/lan/status",
        Some(TOKEN),
        None,
    )
    .unwrap_or_else(|reason| panic!("status must answer after the failure: {reason}"));
    assert_eq!(status, 200, "{after}");
    assert_lan_owns_nothing(&after, "an unusable lock file");
    assert!(
        reason_names(&after, "lease_lock:"),
        "the reason must name the lock file, not a peer: {after}"
    );

    // The CLI keeps the name. Before this contract was pinned, `client_kind` had
    // no `lease_lock` row and the failure arrived as `request_failed`.
    let (code, stdout, stderr) = lan_cli(&server.config, &["lan", "start"]);
    assert_eq!(code, Some(1), "a failed start must exit nonzero: {stderr}");
    assert!(
        stdout.is_empty(),
        "a failure has no status payload to print: {stdout}"
    );
    let envelope: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(envelope["status"], "failed", "{envelope}");
    assert_eq!(envelope["stage"], "lan_start", "{envelope}");
    assert_eq!(
        envelope["kind"], "lease_lock",
        "the CLI must not flatten it into `request_failed`: {envelope}"
    );
    assert!(
        envelope.get("status_path").is_none(),
        "a known failure must not be given a retry hint: {envelope}"
    );
    // A lock file that cannot be created is this machine's defect, fixed by
    // correcting the path — not by restarting the gateway: the very next start
    // would fail the same way. So no operator action is attached.
    assert!(
        envelope.get("operator_action").is_none(),
        "a lock-file defect must not be answered with a process restart: {envelope}"
    );
}

/// `<lease_path>.lock`, the file core's `LeaseLock` takes.
///
/// Built here rather than imported: the product test drives the *wire*
/// contract, so it must agree with core's naming by observation, not by sharing
/// the expression that produces it.
fn lock_file_path(lease_path: &std::path::Path) -> std::path::PathBuf {
    let mut name = lease_path.as_os_str().to_owned();
    name.push(".lock");
    std::path::PathBuf::from(name)
}

/// An external process holding the lease lock, like a second gateway would.
struct LockHolder {
    child: std::process::Child,
}

impl Drop for LockHolder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Takes the lock from another process and does not let go until dropped.
///
/// The holder must hold the descriptor **in its own process**. `flock -x FILE
/// CMD` does not: it forks, so the lock outlives killing the `flock` pid and the
/// release assertion below would fail on a stale grandchild. A `python3` one-shot
/// keeps the lock in the process that is killed, which is the kernel state a
/// second gateway actually creates.
fn spawn_lock_holder(lock_path: &std::path::Path) -> LockHolder {
    std::fs::File::create(lock_path).unwrap();
    let script = format!(
        "import fcntl, time\n\
         f = open({path:?}, 'a+')\n\
         fcntl.flock(f.fileno(), fcntl.LOCK_EX)\n\
         time.sleep(600)\n",
        path = lock_path.display().to_string()
    );
    let child = Command::new("python3")
        .arg("-c")
        .arg(script)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("python3 is required to model a second gateway holding the lease lock");
    // Wait for the holder to really hold it: probing must fail, or the next
    // assertion would race the `flock` call instead of testing the refusal.
    let deadline = Instant::now() + Duration::from_secs(5);
    while lock_is_free(lock_path) {
        assert!(
            Instant::now() < deadline,
            "the external holder never took the lock"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    LockHolder { child }
}

/// Whether the lock is currently acquirable from this process.
fn lock_is_free(lock_path: &std::path::Path) -> bool {
    Command::new("flock")
        .arg("-x")
        .arg("-n")
        .arg(lock_path)
        .arg("true")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Waits for the lock to become acquirable, so the restart assertion is about
/// the release and not about scheduling.
fn wait_until_unlocked(lock_path: &std::path::Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !lock_is_free(lock_path) {
        assert!(
            Instant::now() < deadline,
            "the lease lock was never released after the holder exited"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ---------------------------------------------------------------------------
// Management TLS and remote CLI
// ---------------------------------------------------------------------------

#[test]
fn remote_management_is_tls_only_and_cli_verifies_the_self_signed_anchor() {
    let mut server = start_server("127.0.0.1:9".into());
    let port = server.port();
    restart_server_with_management(&mut server, format!("0.0.0.0:{port}"));
    assert!(server.tls, "a non-loopback listener must serve HTTPS");

    // The self-signed certificate was generated in the management state dir
    // with 0600 permissions next to the private key.
    let anchor = server.anchor();
    assert!(
        anchor.is_file(),
        "missing self-signed anchor {}",
        anchor.display()
    );
    let key = anchor.with_file_name("tls-self-signed.key.der");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&anchor).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(anchor.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );

    // HTTPS works with the generated anchor; the same request over plaintext
    // must not be answered as HTTP.
    let (status, body) = server.request("GET", "/api/v1/status", Some(TOKEN), None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["schema_version"], 1);
    let mut plain = TcpStream::connect(&server.address).unwrap();
    plain
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    plain
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut reply = Vec::new();
    let _ = plain.read_to_end(&mut reply);
    assert!(
        !reply.starts_with(b"HTTP/1.1 200"),
        "plaintext was answered on a TLS listener: {reply:?}"
    );

    let cli = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_loimi"))
            .env("LOIMI_CONFIG", &server.config)
            .args(args)
            .output()
            .unwrap()
    };

    // Same-host CLI derives https from the configuration and trusts the state
    // dir anchor without --ca.
    let output = cli(&["status"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let derived: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(derived["schema_version"], 1);

    // Remote CLI: --server https://host:port, SNI/verify name from
    // management.tls.server-name ("localhost"), Host from the URL.
    let output = cli(&["--server", &format!("https://127.0.0.1:{port}"), "status"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = cli(&[
        "--server",
        &format!("https://127.0.0.1:{port}"),
        "--ca",
        anchor.to_str().unwrap(),
        "status",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Plain HTTP to a non-loopback host is refused before any connection.
    let output = cli(&["--server", "http://192.0.2.1:8787", "status"]);
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["stage"], "client_target");
    assert!(error["error"].as_str().unwrap().contains("https"));

    // A different trust anchor fails certificate verification; there is no
    // skip-verification switch.
    let other = tempfile::tempdir().unwrap();
    let other_anchor = other.path().join("other.der");
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    std::fs::write(&other_anchor, generated.cert.der().as_ref()).unwrap();
    let output = cli(&[
        "--server",
        &format!("https://127.0.0.1:{port}"),
        "--ca",
        other_anchor.to_str().unwrap(),
        "status",
    ]);
    assert!(!output.status.success());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["stage"], "client_tls", "{error}");

    // A TLS listener cannot be reached with a plaintext http:// loopback URL.
    let output = cli(&["--server", &format!("http://127.0.0.1:{port}"), "status"]);
    assert!(!output.status.success());
}

#[test]
fn config_check_refuses_remote_listen_without_tls_and_reports_tls_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.kdl");
    let check = |text: &str| {
        std::fs::write(&path, text).unwrap();
        Command::new(env!("CARGO_BIN_EXE_loimi"))
            .args(["config", "check", "--config"])
            .arg(&path)
            .output()
            .unwrap()
    };
    let plain = format!(
        "schema 1\nmanagement {{\n    listen \"0.0.0.0:8787\"\n    token \"{TOKEN}\"\n}}\ndns {{ upstream \"127.0.0.1:9\"; }}\n"
    );
    let refused = check(&plain);
    assert!(!refused.status.success());
    let error: Value = serde_json::from_slice(&refused.stderr).unwrap();
    assert_eq!(error["stage"], "config_listen");
    assert!(error["error"].as_str().unwrap().contains("management.tls"));
    assert!(!String::from_utf8_lossy(&refused.stderr).contains(TOKEN));

    let tls = format!(
        "schema 1\nmanagement {{\n    listen \"0.0.0.0:8787\"\n    token \"{TOKEN}\"\n    state-dir \"/var/lib/loimi/management\"\n    public-url \"https://gw.example:8787\"\n    tls {{\n        server-name \"gw.example\"\n    }}\n}}\ndns {{ upstream \"127.0.0.1:9\"; }}\n"
    );
    let accepted = check(&tls);
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert!(!String::from_utf8_lossy(&accepted.stdout).contains(TOKEN));
    let report: Value = serde_json::from_slice(&accepted.stdout).unwrap();
    assert_eq!(report["status"], "valid");
    assert_eq!(report["listen"], "0.0.0.0:8787");
}

#[test]
fn config_check_and_serve_accept_no_dns_upstream() {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state_path = dir.path().join("network-state.toml");
    let text = format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
network {{
    state-path {:?}
}}
"#,
        state_path
    );
    std::fs::write(&config, &text).unwrap();
    let checked = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .args(["config", "check", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(report["status"], "valid");

    let mut server = Server {
        child: spawn_serve(&config),
        address,
        _dir: dir,
        config,
        state: state_path,
        tls: false,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(r#"{"name":"example.test","record_type":"A"}"#),
    );
    assert_eq!(status, 502, "{error}");
    assert_eq!(error["stage"], "dns_upstream");
    assert_eq!(error["kind"], "dns_upstream");
    assert_eq!(error["outcome"], "dns_upstream");
    assert_eq!(error["error"], "no upstream configured");
    let (status, body) = http(&server.address, "GET", "/api/v1/status", Some(TOKEN), None);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["dns"]["upstreams"], json!([]));
    let (status, _) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(r#"{"name":"example.test","record_type":"A"}"#),
    );
    assert_eq!(
        status, 502,
        "the named failure is stable, not a startup state"
    );
}
