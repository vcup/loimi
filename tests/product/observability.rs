//! Product tests for the v0.7.0 observability surfaces: the real sampler, the
//! bounded series history, the SSE stream, the overview blocks and the routing
//! observation (VIZ-01/03/04/05/06/07/12).
//!
//! Self-contained HTTP/1.1 + SSE helpers over loopback; drives the real `loimi`
//! binary so the tests cover the wiring (`observability::start` in `serve`,
//! `routes()` merged behind management auth), not just the module.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const INTERVAL_ENV: &str = "LOIMI_OBSERVABILITY_INTERVAL_MS";
const RETENTION_ENV: &str = "LOIMI_OBSERVABILITY_RETENTION_SECS";
/// Test cadence: 100 ms sampling, 900 s retention (so the 300 s default window
/// is valid and the 3600 s window is a named rejection).
const TEST_INTERVAL_MS: u64 = 100;
const TEST_RETENTION_SECS: u64 = 900;

static SERVER_LIFECYCLE: Mutex<()> = Mutex::new(());

fn lock_server_lifecycle() -> MutexGuard<'static, ()> {
    SERVER_LIFECYCLE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn free_address() -> String {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string()
}

fn config_text(address: &str, state_path: &Path) -> String {
    config_text_with(address, state_path, "127.0.0.1:9", "")
}

fn config_text_with(address: &str, state_path: &Path, upstream: &str, extra_dns: &str) -> String {
    format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{
    upstream "{upstream}"
    timeout-ms 500
    {extra_dns}
}}
network {{
    state-path {:?}
}}
"#,
        state_path
    )
}

/// One real upstream responder: it answers the first A query with 192.0.2.55
/// and then stops. A test that never receives a query cannot pass silently
/// because the response is asserted to carry this upstream's address.
fn spawn_upstream(socket: UdpSocket) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut packet = [0u8; 512];
        let Ok((size, peer)) = socket.recv_from(&mut packet) else {
            return;
        };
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
        response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 55]);
        let _ = socket.send_to(&response, peer);
    })
}

struct Server {
    child: Child,
    address: String,
    _dir: tempfile::TempDir,
    config: PathBuf,
    state: PathBuf,
    _lifecycle: MutexGuard<'static, ()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    /// Restart on a fresh loopback port with the same configuration file and
    /// state path, so the process-local sampler history starts over.
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let address = free_address();
        std::fs::write(&self.config, config_text(&address, &self.state)).unwrap();
        let child = spawn(&self.config, &self.address_env());
        self.child = child;
        self.address = address;
        wait_ready(&self.address, &mut self.child);
    }

    fn address_env(&self) -> Vec<(String, String)> {
        vec![
            (INTERVAL_ENV.into(), TEST_INTERVAL_MS.to_string()),
            (RETENTION_ENV.into(), TEST_RETENTION_SECS.to_string()),
        ]
    }
}

fn spawn(config: &Path, envs: &[(String, String)]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_loimi"));
    command
        .arg("serve")
        .arg("--config")
        .arg(config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    command.spawn().unwrap()
}

fn wait_ready(address: &str, child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if child.try_wait().unwrap().is_some() {
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
            panic!("serve exited before readiness: {stderr}");
        }
        if health_ok(address) {
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!("server readiness timed out");
}

/// Non-panicking readiness probe: a refused connection while the listener is
/// still binding is expected and must not print a panic through the hook.
fn health_ok(address: &str) -> bool {
    let Ok(mut stream) = TcpStream::connect(address) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if write!(
        stream,
        "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .is_err()
    {
        return false;
    }
    let mut response = String::new();
    stream.read_to_string(&mut response).is_ok()
        && response
            .lines()
            .next()
            .is_some_and(|line| line.split_whitespace().nth(1) == Some("200"))
}

fn spawn_server() -> Server {
    spawn_server_with_env(&[
        (INTERVAL_ENV.into(), TEST_INTERVAL_MS.to_string()),
        (RETENTION_ENV.into(), TEST_RETENTION_SECS.to_string()),
    ])
}

fn spawn_server_with_env(envs: &[(String, String)]) -> Server {
    spawn_server_with(envs, "127.0.0.1:9", "")
}

fn spawn_server_with(envs: &[(String, String)], upstream: &str, extra_dns: &str) -> Server {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(
        &config,
        config_text_with(&address, &state, upstream, extra_dns),
    )
    .unwrap();
    let mut child = spawn(&config, envs);
    wait_ready(&address, &mut child);
    Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        _lifecycle: lifecycle,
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
        .set_read_timeout(Some(Duration::from_secs(10)))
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

/// Read the first SSE event from a live stream. The response is chunked and
/// never ends on its own, so the chunk framing is decoded until one event
/// (`\n\n`-terminated) has arrived.
fn sse_first_event(
    address: &str,
    path: &str,
    token: &str,
    last_event_id: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let last = last_event_id
        .map(|id| format!("Last-Event-ID: {id}\r\n"))
        .unwrap_or_default();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nAccept: text/event-stream\r\n{last}Connection: close\r\n\r\n").unwrap();
    let mut reader = BufReader::new(stream);
    let mut status = 0u16;
    let mut chunked = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            break;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if status == 0 {
            status = trimmed
                .split_whitespace()
                .nth(1)
                .and_then(|code| code.parse().ok())
                .unwrap_or(0);
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
    }
    if !chunked {
        let mut rest = String::new();
        let _ = reader.read_to_string(&mut rest);
        return (status, rest);
    }
    let mut body = String::new();
    while !body.contains("\n\n") {
        let mut size_line = String::new();
        if reader.read_line(&mut size_line).unwrap() == 0 {
            break;
        }
        let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or(""), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        let mut chunk = vec![0u8; size];
        reader.read_exact(&mut chunk).unwrap();
        body.push_str(&String::from_utf8_lossy(&chunk));
        let mut crlf = [0u8; 2];
        let _ = reader.read_exact(&mut crlf);
    }
    (status, body)
}

fn sse_field(event: &str, name: &str) -> Option<String> {
    event.lines().find_map(|line| {
        line.strip_prefix(&format!("{name}: "))
            .map(|value| value.trim().to_string())
    })
}

/// Wait until the series has at least `count` real samples.
fn wait_for_points(address: &str, count: usize) -> Value {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let (status, series) = http(
            address,
            "GET",
            "/api/v1/observability/series?window=300",
            Some(TOKEN),
            None,
        );
        assert_eq!(status, 200, "{series}");
        if series["points"]
            .as_array()
            .is_some_and(|points| points.len() >= count)
        {
            return series;
        }
        assert!(
            Instant::now() < deadline,
            "sampler produced too few samples: {series}"
        );
        std::thread::sleep(Duration::from_millis(60));
    }
}

fn check_series_shape(series: &Value) {
    assert_eq!(series["schema_version"], 1, "{series}");
    assert!(series["captured_at"].is_string(), "{series}");
    assert!(
        series["source_revision"]
            .as_str()
            .is_some_and(|value| value.starts_with("loimi-")),
        "{series}"
    );
    assert_eq!(series["source"], "sampler", "{series}");
    assert_eq!(series["evidence"], "observed", "{series}");
    assert!(series["sample_interval_ms"].is_u64(), "{series}");
    assert!(series["retention_secs"].is_u64(), "{series}");
    assert!(series["window_secs"].is_u64(), "{series}");
    assert!(series["history_started_at"].is_string(), "{series}");
    let points = series["points"].as_array().unwrap();
    let first = &points[0];
    assert!(first["captured_at"].is_string(), "{first}");
    assert!(first["t_ms"].is_i64(), "{first}");
    assert!(first["sequence"].is_u64(), "{first}");
    assert!(first["values"].is_object(), "{first}");
    let metrics = series["metrics"].as_array().unwrap();
    assert!(
        metrics.len() >= 40,
        "metric declarations: {}",
        metrics.len()
    );
    for key in [
        "proxy.traffic_up_bytes",
        "proxy.traffic_down_bytes",
        "proxy.tcp_sessions",
        "proxy.udp_sessions",
        "proxy.probe_success",
        "proxy.probe_failure",
        "proxy.no_alive",
        "iface.rx_bytes",
        "iface.tx_bytes",
        "lan.dhcp.discover",
        "lan.dns.forwarded",
    ] {
        let declaration = metrics
            .iter()
            .find(|metric| metric["key"] == key)
            .unwrap_or_else(|| panic!("missing metric declaration {key}: {series}"));
        assert!(declaration["label"].is_string(), "{declaration}");
        assert!(declaration["unit"].is_string(), "{declaration}");
        assert_eq!(declaration["evidence"], "observed", "{declaration}");
    }
    for key in [
        "proxy.traffic_up_rate_bytes_per_sec",
        "proxy.traffic_down_rate_bytes_per_sec",
        "lan.dns.forwarded_rate_per_sec",
        "iface.rx_rate_bytes_per_sec",
    ] {
        let declaration = metrics
            .iter()
            .find(|metric| metric["key"] == key)
            .unwrap_or_else(|| panic!("missing derived metric declaration {key}: {series}"));
        assert_eq!(declaration["evidence"], "derived", "{declaration}");
    }
    let nat = metrics
        .iter()
        .find(|metric| metric["key"] == "nat.sessions")
        .expect("nat.sessions declaration");
    assert_eq!(nat["unobserved"], true, "{nat}");
    assert!(
        nat["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("ownct")),
        "{nat}"
    );
}

#[test]
fn series_is_real_bounded_history_with_declarations_and_no_zero_fill() {
    let server = spawn_server();
    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/observability/series",
        None,
        None,
    );
    assert_eq!(status, 401, "{error}");
    assert_eq!(error["stage"], "authentication", "{error}");

    let series = wait_for_points(&server.address, 3);
    check_series_shape(&series);
    assert_eq!(series["window_secs"], 300, "default window: {series}");
    assert_eq!(series["sample_interval_ms"], TEST_INTERVAL_MS, "{series}");
    assert_eq!(series["retention_secs"], TEST_RETENTION_SECS, "{series}");

    let points = series["points"].as_array().unwrap();
    assert_eq!(points[0]["sequence"], 1, "{series}");
    assert!(points[0]["since_previous_ms"].is_null(), "{}", points[0]);
    let gaps = series["gaps"].as_array().unwrap();
    for pair in points.windows(2) {
        let previous = &pair[0];
        let current = &pair[1];
        assert_eq!(
            current["sequence"].as_u64().unwrap(),
            previous["sequence"].as_u64().unwrap() + 1,
            "sequences are contiguous in a healthy run: {series}"
        );
        let since = current["since_previous_ms"].as_u64().unwrap();
        assert_eq!(
            current["t_ms"].as_i64().unwrap() - previous["t_ms"].as_i64().unwrap(),
            since as i64,
            "{current}"
        );
        assert!(since > 0, "samples are strictly ordered: {current}");
        // A slow host can stretch the spacing; the contract is that a spacing
        // past 1.5x the interval is reported as a gap instead of being drawn as
        // an on-time sample.
        let threshold = TEST_INTERVAL_MS * 3 / 2;
        if since > threshold {
            let covered = gaps.iter().any(|gap| {
                gap["start_ms"].as_i64().unwrap() == previous["t_ms"].as_i64().unwrap()
                    && gap["end_ms"].as_i64().unwrap() == current["t_ms"].as_i64().unwrap()
            });
            assert!(covered, "spacing {since} ms has no reported gap: {series}");
        }
    }
    let latest = points.last().unwrap();
    let values = latest["values"].as_object().unwrap();
    // Proxy is not running: counters are null with a named reason, never 0.
    for key in [
        "proxy.traffic_up_bytes",
        "proxy.tcp_sessions",
        "proxy.no_alive",
    ] {
        assert!(
            values[key].is_null(),
            "{key} must not be zero-filled: {latest}"
        );
        assert_eq!(
            latest["errors"][key], "proxy_not_running",
            "missing reason for {key}: {latest}"
        );
    }
    // LAN is disabled in this configuration: same honesty.
    for key in ["lan.dhcp.discover", "lan.dns.forwarded"] {
        assert!(
            values[key].is_null(),
            "{key} must not be zero-filled: {latest}"
        );
        assert_eq!(
            latest["errors"][key]
                .as_str()
                .map(|reason| reason.starts_with("lan_not_running:")),
            Some(true),
            "missing LAN reason for {key}: {latest}"
        );
    }
    // NAT is not observable at all.
    assert!(values["nat.sessions"].is_null(), "{latest}");
    assert!(
        latest["errors"]["nat.sessions"]
            .as_str()
            .is_some_and(|reason| reason.contains("ownct")),
        "{latest}"
    );
    // Interface byte counters come from /sys/class/net on this host: a real
    // number, or null with a named reason when sysfs is unreadable.
    for key in ["iface.rx_bytes", "iface.tx_bytes"] {
        let value = &values[key];
        if value.is_null() {
            assert_eq!(
                latest["errors"][key], "interface_counters_unreadable",
                "{latest}"
            );
        } else {
            assert!(value.as_u64().is_some(), "{key}: {value}");
        }
    }
    // A derived rate is null on the first sample (no previous point), never 0.
    let first_values = points[0]["values"].as_object().unwrap();
    assert!(
        first_values["iface.rx_rate_bytes_per_sec"].is_null(),
        "{}",
        points[0]
    );
    assert_eq!(
        points[0]["errors"]["iface.rx_rate_bytes_per_sec"], "no_previous_sample",
        "{}",
        points[0]
    );
    // No gaps in a healthy run; the array is still present and typed.
    for gap in gaps {
        assert!(gap["start_ms"].is_i64(), "{gap}");
        assert!(gap["end_ms"].is_i64(), "{gap}");
        assert_eq!(gap["reason"], "sampler_missed", "{gap}");
        assert!(gap["missing"].is_u64(), "{gap}");
    }
}

#[test]
fn series_window_is_validated_and_never_filled() {
    let server = spawn_server();
    wait_for_points(&server.address, 2);
    for (query, expected) in [
        ("300", 300),
        ("900", 900),
        ("5m", 300),
        ("300s", 300),
        ("15m", 900),
    ] {
        let (status, series) = http(
            &server.address,
            "GET",
            &format!("/api/v1/observability/series?window={query}"),
            Some(TOKEN),
            None,
        );
        assert_eq!(status, 200, "window={query}: {series}");
        assert_eq!(series["window_secs"], expected, "window={query}: {series}");
    }
    for query in [
        "0",
        "abc",
        "-5",
        "3600",
        "1h",
        "901",
        "1.5",
        "999999999999999999999",
    ] {
        let (status, error) = http(
            &server.address,
            "GET",
            &format!("/api/v1/observability/series?window={query}"),
            Some(TOKEN),
            None,
        );
        assert_eq!(status, 400, "window={query}: {error}");
        assert_eq!(error["schema_version"], 1, "{error}");
        assert_eq!(error["stage"], "observability_window", "{error}");
        assert_eq!(error["status"], "failed", "{error}");
        assert!(
            error["error"]
                .as_str()
                .is_some_and(|text| text.contains("window")),
            "{error}"
        );
    }
}

#[test]
fn overview_blocks_all_carry_evidence_and_captured_at() {
    let server = spawn_server();
    wait_for_points(&server.address, 2);
    let (status, overview) = http(
        &server.address,
        "GET",
        "/api/v1/observability/overview",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{overview}");
    assert_eq!(overview["schema_version"], 1, "{overview}");
    assert!(overview["captured_at"].is_string(), "{overview}");
    assert_eq!(overview["evidence"], "observed", "{overview}");
    let history = &overview["history"];
    assert_eq!(history["persisted"], false, "{overview}");
    assert!(history["started_at"].is_string(), "{overview}");
    assert!(history["samples"].as_u64().unwrap() >= 2, "{overview}");
    assert_eq!(history["retention_secs"], TEST_RETENTION_SECS, "{overview}");
    assert_eq!(
        history["sample_interval_ms"], TEST_INTERVAL_MS,
        "{overview}"
    );

    let blocks = overview["blocks"].as_object().unwrap();
    let mut keys: Vec<&str> = blocks.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "dns",
            "interfaces",
            "lan",
            "nat",
            "proxy",
            "routing",
            "sampler",
            "wan"
        ],
        "{overview}"
    );
    for (name, block) in blocks {
        assert!(
            block["evidence"].is_string(),
            "block {name} lacks evidence: {block}"
        );
        assert!(
            block["captured_at"].is_string(),
            "block {name} lacks captured_at: {block}"
        );
        if block["evidence"] == "unobserved" {
            assert_eq!(block["unobserved"], true, "block {name}: {block}");
            assert!(
                block["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty()),
                "block {name} lacks a reason: {block}"
            );
        }
    }
    // Proxy not configured -> not running, never fabricated counters.
    assert_eq!(blocks["proxy"]["evidence"], "unobserved", "{overview}");
    assert_eq!(blocks["proxy"]["reason"], "proxy_not_running", "{overview}");
    // LAN disabled -> named state; DNS shares the LAN counters and says so.
    assert_eq!(blocks["lan"]["evidence"], "unobserved", "{overview}");
    assert_eq!(blocks["lan"]["reason"], "lan_disabled", "{overview}");
    assert_eq!(blocks["lan"]["state"], "已停用", "{overview}");
    assert_eq!(blocks["dns"]["evidence"], "unobserved", "{overview}");
    assert_eq!(blocks["dns"]["reason"], "lan_disabled", "{overview}");
    // No WAN in the configuration.
    assert_eq!(blocks["wan"]["evidence"], "unobserved", "{overview}");
    assert_eq!(blocks["wan"]["reason"], "no_wan_configured", "{overview}");
    // NAT is unobservable by construction; ownct attachments are still listed.
    assert_eq!(blocks["nat"]["evidence"], "unobserved", "{overview}");
    assert_eq!(blocks["nat"]["unobserved"], true, "{overview}");
    assert!(
        blocks["nat"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("ownct") && reason.contains("session table")),
        "{overview}"
    );
    assert!(blocks["nat"]["attachments"].is_array(), "{overview}");
    assert!(blocks["nat"]["attach_count"].is_u64(), "{overview}");
    // Interfaces: real inventory from this namespace.
    assert_eq!(blocks["interfaces"]["evidence"], "observed", "{overview}");
    assert!(
        blocks["interfaces"]["count"].as_u64().unwrap() >= 1,
        "{overview}"
    );
    assert!(
        blocks["interfaces"]["names"]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name == "lo")),
        "{overview}"
    );
    // Routing: rtnetlink observation, or a named unobserved reason if the
    // kernel refuses the dump in this environment.
    match blocks["routing"]["evidence"].as_str().unwrap() {
        "observed" => {
            assert_eq!(blocks["routing"]["source"], "rtnetlink", "{overview}");
            assert!(blocks["routing"]["rule_count"].is_u64(), "{overview}");
            assert!(blocks["routing"]["table_count"].is_u64(), "{overview}");
            assert!(blocks["routing"]["tables"].is_array(), "{overview}");
            assert!(blocks["routing"]["families"].is_array(), "{overview}");
        }
        "unobserved" => assert_eq!(blocks["routing"]["unobserved"], true, "{overview}"),
        other => panic!("unexpected routing evidence {other}: {overview}"),
    }
    // Sampler: the test overrides are visible, and nothing was persisted.
    assert_eq!(blocks["sampler"]["evidence"], "observed", "{overview}");
    assert_eq!(
        blocks["sampler"]["sample_interval_ms"], TEST_INTERVAL_MS,
        "{overview}"
    );
    assert_eq!(
        blocks["sampler"]["retention_secs"], TEST_RETENTION_SECS,
        "{overview}"
    );
    assert_eq!(blocks["sampler"]["persisted"], false, "{overview}");
    assert_eq!(blocks["sampler"]["env_ignored"], json!([]), "{overview}");
    assert!(
        blocks["sampler"]["samples"].as_u64().unwrap() >= 2,
        "{overview}"
    );
}

#[test]
fn stream_sends_snapshot_events_and_replays_after_last_event_id() {
    let server = spawn_server();
    wait_for_points(&server.address, 3);
    let (status, body) = sse_first_event(
        &server.address,
        "/api/v1/observability/stream?window=300",
        TOKEN,
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        sse_field(&body, "event").as_deref(),
        Some("snapshot"),
        "{body:?}"
    );
    assert_eq!(
        sse_field(&body, "retry").as_deref(),
        Some("5000"),
        "{body:?}"
    );
    let first_id = sse_field(&body, "id").expect("snapshot id");
    let first_id: u64 = first_id.parse().unwrap();
    let data = sse_field(&body, "data").expect("snapshot data");
    let snapshot: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(snapshot["schema_version"], 1, "{snapshot}");
    assert_eq!(snapshot["id"], first_id.to_string(), "{snapshot}");
    assert_eq!(snapshot["sequence"], first_id, "{snapshot}");
    assert!(snapshot["captured_at"].is_string(), "{snapshot}");
    assert!(snapshot["age_ms"].is_u64(), "{snapshot}");
    assert!(snapshot["stale"].is_boolean(), "{snapshot}");
    assert!(snapshot["values"].is_object(), "{snapshot}");
    assert!(snapshot["values"]["nat.sessions"].is_null(), "{snapshot}");
    assert!(
        snapshot["values"]["proxy.tcp_sessions"].is_null(),
        "{snapshot}"
    );
    let unobserved = snapshot["unobserved"].as_array().unwrap();
    assert!(!unobserved.is_empty(), "{snapshot}");
    for entry in unobserved {
        assert!(entry["field"].is_string(), "{entry}");
        assert!(entry["reason"].is_string(), "{entry}");
    }
    assert!(
        snapshot.get("dropped_events").is_none(),
        "healthy stream: {snapshot}"
    );
    assert!(
        snapshot.get("source_degraded").is_none(),
        "healthy stream: {snapshot}"
    );

    // Reconnect with Last-Event-ID: the replay starts strictly after it.
    let (status, replay) = sse_first_event(
        &server.address,
        "/api/v1/observability/stream?window=300",
        TOKEN,
        Some(&first_id.to_string()),
    );
    assert_eq!(status, 200, "{replay}");
    let replay_id: u64 = sse_field(&replay, "id")
        .expect("replayed id")
        .parse()
        .unwrap();
    assert!(
        replay_id > first_id,
        "replay id {replay_id} after {first_id}"
    );
    let replay_data: Value = serde_json::from_str(&sse_field(&replay, "data").unwrap()).unwrap();
    assert_eq!(replay_data["sequence"], replay_id, "{replay_data}");
    assert_eq!(replay_data["schema_version"], 1, "{replay_data}");

    // The stream endpoint validates its window before opening SSE.
    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/observability/stream?window=0",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 400, "{error}");
    assert_eq!(error["stage"], "observability_window", "{error}");
}

#[test]
fn routes_returns_rules_tables_and_a_derived_lookup() {
    let server = spawn_server();
    let (status, routes) = http(
        &server.address,
        "GET",
        "/api/v1/observability/routes",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{routes}");
    assert_eq!(routes["schema_version"], 1, "{routes}");
    assert!(routes["captured_at"].is_string(), "{routes}");
    assert!(routes["rules"].is_array(), "{routes}");
    assert!(routes["tables"].is_array(), "{routes}");
    assert_eq!(routes["lookup"]["unobserved"], true, "{routes}");
    assert_eq!(
        routes["lookup"]["reason"], "destination_not_requested",
        "{routes}"
    );
    match routes["evidence"].as_str().unwrap() {
        "observed" => {
            assert_eq!(routes["source"], "rtnetlink", "{routes}");
            assert!(!routes["rules"].as_array().unwrap().is_empty(), "{routes}");
            assert!(!routes["tables"].as_array().unwrap().is_empty(), "{routes}");
            for rule in routes["rules"].as_array().unwrap() {
                assert!(rule["family"].is_string(), "{rule}");
                assert!(rule["priority"].is_u64(), "{rule}");
                assert!(rule["action"].is_string(), "{rule}");
                assert!(
                    rule["table"].is_string(),
                    "table is a name or id string: {rule}"
                );
                assert!(rule["table_id"].is_u64(), "{rule}");
                assert!(rule["flags"].is_array(), "{rule}");
                assert!(
                    rule["fwmark"].is_null() || rule["fwmark"].is_string(),
                    "{rule}"
                );
            }
            for table in routes["tables"].as_array().unwrap() {
                assert!(table["family"].is_string(), "{table}");
                assert!(table["table"].is_string(), "{table}");
                assert!(table["table_id"].is_u64(), "{table}");
                for route in table["routes"].as_array().unwrap() {
                    let dst = route["dst"].as_str().unwrap();
                    assert!(
                        !dst.contains('/'),
                        "dst is the address only, prefixlen is separate: {route}"
                    );
                    assert!(route["prefixlen"].is_u64(), "{route}");
                    assert!(route["protocol"].is_string(), "{route}");
                    assert!(route["type"].is_string(), "{route}");
                    assert!(route["scope"].is_string(), "{route}");
                }
            }
        }
        "unobserved" => {
            assert_eq!(routes["unobserved"], true, "{routes}");
            assert!(routes["reason"].is_string(), "{routes}");
        }
        other => panic!("unexpected routes evidence {other}: {routes}"),
    }

    // A destination lookup is a FIB computation, labelled derived.
    let (status, lookup) = http(
        &server.address,
        "GET",
        "/api/v1/observability/routes?destination=127.0.0.1",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{lookup}");
    if lookup["evidence"] == "observed" {
        let found = &lookup["lookup"];
        assert_eq!(found["evidence"], "derived", "{lookup}");
        assert_eq!(found["destination"], "127.0.0.1", "{lookup}");
        assert_eq!(found["family"], "inet", "{lookup}");
        assert!(found["table"].is_string(), "{lookup}");
        assert!(found["route_type"].is_string(), "{lookup}");
        assert!(found["dev"].is_string(), "{lookup}");
        assert!(found["matched_prefixlen"].is_u64(), "{lookup}");
        assert!(
            found["note"]
                .as_str()
                .is_some_and(|note| note.contains("FIB computation") && note.contains("no packet")),
            "{lookup}"
        );
    } else {
        assert_eq!(lookup["lookup"]["evidence"], "unobserved", "{lookup}");
        assert!(lookup["lookup"]["reason"].is_string(), "{lookup}");
    }

    for (path, needle) in [
        (
            "/api/v1/observability/routes?destination=not-an-ip",
            "destination",
        ),
        (
            "/api/v1/observability/routes?destination=127.0.0.1&source=::1",
            "families",
        ),
        (
            "/api/v1/observability/routes?source=127.0.0.1",
            "destination",
        ),
        (
            "/api/v1/observability/routes?source=nope&destination=127.0.0.1",
            "source",
        ),
    ] {
        let (status, error) = http(&server.address, "GET", path, Some(TOKEN), None);
        assert_eq!(status, 400, "{path}: {error}");
        assert_eq!(error["stage"], "observability_routes", "{path}: {error}");
        assert!(
            error["error"]
                .as_str()
                .is_some_and(|text| text.contains(needle)),
            "{path}: {error}"
        );
    }
}

#[test]
fn dns_resolve_reports_the_real_source_and_attempts() {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let upstream: SocketAddr = socket.local_addr().unwrap();
    let responder = spawn_upstream(socket);
    let server = spawn_server_with(
        &[
            (INTERVAL_ENV.into(), TEST_INTERVAL_MS.to_string()),
            (RETENTION_ENV.into(), TEST_RETENTION_SECS.to_string()),
        ],
        &upstream.to_string(),
        r#"zone "example.test" {
        ttl 300
        record "www" {
            type "A"
            value "192.0.2.7"
        }
    }"#,
    );
    // A local zone answer contacted no upstream: source local_zone, attempts [].
    let (status, local) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(&json!({"name": "www.example.test", "record_type": "A"}).to_string()),
    );
    assert_eq!(status, 200, "{local}");
    assert_eq!(local["source"], "local_zone", "{local}");
    assert_eq!(local["attempts"], json!([]), "{local}");
    assert_eq!(local["upstream"], "local", "{local}");
    assert_eq!(local["outcome"], "noerror", "{local}");
    assert_eq!(local["answers"][0]["address"], "192.0.2.7", "{local}");
    assert!(local["captured_at"].is_string(), "{local}");
    assert_eq!(local["schema_version"], 1, "{local}");

    // A forwarded answer carries the real upstream attempt and nothing invented.
    let (status, remote) = http(
        &server.address,
        "POST",
        "/api/v1/dns/resolve",
        Some(TOKEN),
        Some(&json!({"name": "host.remote.test", "record_type": "A"}).to_string()),
    );
    assert_eq!(status, 200, "{remote}");
    assert_eq!(remote["source"], "upstream", "{remote}");
    assert_eq!(remote["upstream"], upstream.to_string(), "{remote}");
    assert_eq!(remote["answers"][0]["address"], "192.0.2.55", "{remote}");
    let attempts = remote["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 1, "{remote}");
    assert_eq!(attempts[0]["upstream"], upstream.to_string(), "{remote}");
    assert_eq!(attempts[0]["outcome"], "noerror", "{remote}");
    assert!(attempts[0]["elapsed_ms"].is_u64(), "{remote}");
    assert!(remote["elapsed_ms"].is_u64(), "{remote}");
    assert!(remote["captured_at"].is_string(), "{remote}");
    responder.join().unwrap();

    // The overview DNS block shares the LAN DNS counters and names what the
    // backend does not provide instead of guessing it.
    let (status, overview) = http(
        &server.address,
        "GET",
        "/api/v1/observability/overview",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{overview}");
    let dns = &overview["blocks"]["dns"];
    assert!(dns["evidence"].is_string(), "{overview}");
    assert!(dns["captured_at"].is_string(), "{overview}");
    if dns["evidence"] == "observed" {
        assert!(dns["forwarded"].is_u64(), "{overview}");
        assert!(dns["upstreams"].is_array(), "{overview}");
        assert_eq!(dns["cache_hit_attribution"], "unobserved", "{overview}");
        assert!(
            dns["cache_hit_attribution_reason"].is_string(),
            "{overview}"
        );
        assert_eq!(dns["cache_classification"], "unobserved", "{overview}");
        assert_eq!(dns["upstream_health"], "unobserved", "{overview}");
    } else {
        assert_eq!(dns["unobserved"], true, "{overview}");
        assert!(dns["reason"].is_string(), "{overview}");
    }
}
#[test]
fn restart_empties_history_and_keeps_the_named_sampler_contract() {
    let mut server = spawn_server();
    let before = wait_for_points(&server.address, 3);
    let old_started = before["history_started_at"].as_str().unwrap().to_string();
    let old_last = before["points"].as_array().unwrap().last().unwrap()["sequence"]
        .as_u64()
        .unwrap();
    assert!(old_last >= 3, "{before}");
    server.restart();
    let after = wait_for_points(&server.address, 1);
    assert_eq!(
        after["points"][0]["sequence"], 1,
        "history after restart must begin at sequence 1: {after}"
    );
    assert_ne!(
        after["history_started_at"].as_str().unwrap(),
        old_started,
        "history_started_at must move on restart: {after}"
    );
    let last = after["points"].as_array().unwrap().last().unwrap()["sequence"]
        .as_u64()
        .unwrap();
    assert!(
        last < old_last,
        "old samples must not survive a restart: {after}"
    );
    assert_eq!(after["sample_interval_ms"], TEST_INTERVAL_MS, "{after}");
    assert_eq!(after["retention_secs"], TEST_RETENTION_SECS, "{after}");
    // The overview agrees: persisted=false and the new history start.
    let (status, overview) = http(
        &server.address,
        "GET",
        "/api/v1/observability/overview",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{overview}");
    assert_eq!(overview["history"]["persisted"], false, "{overview}");
    assert_eq!(
        overview["history"]["started_at"], after["history_started_at"],
        "{overview}"
    );
}

#[test]
fn invalid_sampler_env_falls_back_to_named_defaults_and_is_reported() {
    let server = spawn_server_with_env(&[
        (INTERVAL_ENV.into(), "abc".into()),
        (RETENTION_ENV.into(), "5".into()),
    ]);
    let (status, overview) = http(
        &server.address,
        "GET",
        "/api/v1/observability/overview",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{overview}");
    let sampler = &overview["blocks"]["sampler"];
    assert_eq!(sampler["evidence"], "observed", "{overview}");
    assert_eq!(sampler["sample_interval_ms"], 5000, "{overview}");
    assert_eq!(sampler["retention_secs"], 43200, "{overview}");
    let ignored = sampler["env_ignored"].as_array().unwrap();
    assert_eq!(ignored.len(), 2, "{overview}");
    assert!(
        ignored.iter().any(|note| note
            .as_str()
            .is_some_and(|text| text.contains(INTERVAL_ENV) && text.contains("abc"))),
        "{overview}"
    );
    assert!(
        ignored.iter().any(|note| note
            .as_str()
            .is_some_and(|text| text.contains(RETENTION_ENV) && text.contains("5"))),
        "{overview}"
    );
    // Defaults: 300 s window is valid against 43200 s retention.
    let (status, series) = http(
        &server.address,
        "GET",
        "/api/v1/observability/series",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{series}");
    assert_eq!(series["window_secs"], 300, "{series}");
    assert_eq!(series["sample_interval_ms"], 5000, "{series}");
    assert_eq!(series["retention_secs"], 43200, "{series}");
    // The sampler took its first real sample at startup; it is a point, not a
    // zero-filled placeholder.
    let points = series["points"].as_array().unwrap();
    assert!(!points.is_empty(), "{series}");
    assert_eq!(points[0]["sequence"], 1, "{series}");
    assert!(
        points[0]["values"]["nat.sessions"].is_null(),
        "{}",
        points[0]
    );
}
