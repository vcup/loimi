//! Product tests for `GET /api/v1/operations`: the bounded ledger list and the
//! preserved keyed/detail lookups (OPS-01/02/04/05), plus the maintenance
//! `complete` management-API contract (MAINT-01).
//!
//! Self-contained HTTP/1.1 helpers over loopback; drives the real `loimi` binary.
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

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
    format!(
        r#"schema 1
management {{
    listen "{address}"
    token "{TOKEN}"
}}
dns {{
    upstream "127.0.0.1:9"
    timeout-ms 500
}}
network {{
    state-path {:?}
}}
"#,
        state_path
    )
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
    fn revision(&self) -> String {
        let (status, config) = http(
            &self.address,
            "GET",
            "/api/v1/network/interfaces/if-lo/config",
            Some(TOKEN),
            None,
        );
        assert_eq!(status, 200, "{config}");
        config["config_revision"].as_str().unwrap().to_owned()
    }

    /// Creates one applied operation on `if-lo` via the real plan/apply API.
    fn apply_admin_up(&self, key: &str) -> Value {
        let revision = self.revision();
        let (status, plan) = http(
            &self.address,
            "POST",
            "/api/v1/network/interfaces/if-lo/plan",
            Some(TOKEN),
            Some(
                &json!({"interface_id":"if-lo","expected_revision":revision,
                        "change":{"action":"admin_up","admin_up":true,"ipv4":null,
                                  "replace_target":null}})
                .to_string(),
            ),
        );
        assert_eq!(status, 200, "{plan}");
        let (status, operation) = http(
            &self.address,
            "POST",
            "/api/v1/network/interfaces/if-lo/apply",
            Some(TOKEN),
            Some(&json!({"plan_id":plan["plan_id"],"idempotency_key":key}).to_string()),
        );
        assert_eq!(status, 200, "{operation}");
        operation
    }
}

fn spawn_server() -> Server {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("loimi.kdl");
    let state = dir.path().join("network-state.toml");
    std::fs::write(&config, config_text(&address, &state)).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .arg("--config")
        .arg(&config)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut server = Server {
        child,
        address,
        _dir: dir,
        config,
        state,
        _lifecycle: lifecycle,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if server.child.try_wait().unwrap().is_some() {
            let mut stderr = String::new();
            if let Some(mut pipe) = server.child.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
            panic!("serve exited before readiness: {stderr}");
        }
        if let Ok((status, _)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            http(&server.address, "GET", "/healthz", None, None)
        })) && status == 200
        {
            return server;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!("server readiness timed out");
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

fn query_rejected(address: &str, path: &str) {
    let (status, error) = http(address, "GET", path, Some(TOKEN), None);
    assert_eq!(status, 400, "{path}: {error}");
    assert_eq!(error["schema_version"], 1, "{path}: {error}");
    assert_eq!(error["status"], "failed", "{path}: {error}");
    assert_eq!(error["stage"], "request_query", "{path}: {error}");
    assert_eq!(error["kind"], "invalid_query", "{path}: {error}");
    assert_eq!(error["outcome"], "invalid_query", "{path}: {error}");
    assert!(error["captured_at"].is_string(), "{path}: {error}");
}

#[test]
fn operations_list_requires_auth_and_starts_empty() {
    let server = spawn_server();
    let (status, error) = http(&server.address, "GET", "/api/v1/operations", None, None);
    assert_eq!(status, 401, "{error}");
    assert_eq!(error["stage"], "authentication", "{error}");
    let (status, list) = http(
        &server.address,
        "GET",
        "/api/v1/operations",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["schema_version"], 1);
    assert_eq!(list["operations"], json!([]));
    assert_eq!(list["limit"], 50);
    assert_eq!(list["total"], 0);
    assert!(list["captured_at"].is_string());
    assert!(
        list["source_revision"]
            .as_str()
            .is_some_and(|value| value.starts_with("loimi-"))
    );
}

#[test]
fn operations_list_shows_fields_newest_first_and_matches_detail() {
    let server = spawn_server();
    let first = server.apply_admin_up("list-key-1");
    let second = server.apply_admin_up("list-key-2");
    assert_eq!(first["phase"], "applied");
    assert_eq!(second["phase"], "applied");
    let (status, list) = http(
        &server.address,
        "GET",
        "/api/v1/operations",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["limit"], 50);
    assert_eq!(list["total"], 2);
    let rows = list["operations"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{list}");
    // Newest first: the second apply is the head of the list.
    assert_eq!(rows[0]["id"], second["id"]);
    assert_eq!(rows[1]["id"], first["id"]);
    for (row, full) in rows.iter().zip([&second, &first]) {
        assert_eq!(row["id"], full["id"]);
        assert_eq!(row["phase"], "applied");
        assert_eq!(row["action"], "admin_up");
        // The list projects the target as a plain id; the detail nests kind/id.
        assert_eq!(row["target"], "if-lo");
        assert_eq!(row["created_at"], full["created_at"]);
        assert_eq!(row["updated_at"], full["updated_at"]);
        assert_eq!(row["idempotency_key"], full["idempotency_key"]);
        assert!(row.get("error").is_none(), "{row}");
        assert!(row["created_at"].as_str().unwrap().contains('T'));
    }
    // The list must not become a bulk export of the ledger record.
    for secret in [
        "change",
        "steps",
        "effects",
        "plan_hash",
        "input_digest",
        "revisions",
    ] {
        assert!(
            rows[0].get(secret).is_none(),
            "list leaked {secret}: {list}"
        );
    }
    assert!(!list.to_string().contains(TOKEN));
    // The keyed lookup and the detail endpoint stay consistent with the row.
    let (status, by_key) = http(
        &server.address,
        "GET",
        "/api/v1/operations?idempotency_key=list-key-1",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{by_key}");
    assert_eq!(by_key["id"], first["id"]);
    assert_eq!(by_key["target"], json!({"kind":"interface","id":"if-lo"}));
    let (status, detail) = http(
        &server.address,
        "GET",
        &format!("/api/v1/operations/{}", first["id"].as_str().unwrap()),
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{detail}");
    assert_eq!(detail["id"], rows[1]["id"]);
    assert_eq!(detail["phase"], rows[1]["phase"]);
    assert_eq!(detail["action"], rows[1]["action"]);
    assert_eq!(detail["created_at"], rows[1]["created_at"]);
    // Unknown key/id remain named 404s, not empty lists.
    for path in [
        "/api/v1/operations?idempotency_key=missing",
        "/api/v1/operations/op-missing",
    ] {
        let (status, error) = http(&server.address, "GET", path, Some(TOKEN), None);
        assert_eq!(status, 404, "{path}: {error}");
        assert_eq!(error["stage"], "operation_lookup", "{path}: {error}");
        assert_eq!(error["kind"], "operation_not_found", "{path}: {error}");
    }
}

#[test]
fn operations_list_limit_is_bounded_and_validated() {
    let server = spawn_server();
    let first = server.apply_admin_up("limit-key-1");
    let second = server.apply_admin_up("limit-key-2");
    let (status, limited) = http(
        &server.address,
        "GET",
        "/api/v1/operations?limit=1",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{limited}");
    assert_eq!(limited["limit"], 1);
    assert_eq!(limited["total"], 2);
    let rows = limited["operations"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{limited}");
    assert_eq!(rows[0]["id"], second["id"]);
    assert_ne!(rows[0]["id"], first["id"]);
    let (status, wide) = http(
        &server.address,
        "GET",
        "/api/v1/operations?limit=200",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{wide}");
    assert_eq!(wide["limit"], 200);
    assert_eq!(wide["total"], 2);
    for path in [
        "/api/v1/operations?limit=0",
        "/api/v1/operations?limit=201",
        "/api/v1/operations?limit=abc",
        "/api/v1/operations?limit=-1",
        "/api/v1/operations?idempotency_key=a&idempotency_key=b",
        "/api/v1/operations?unknown=1",
        "/api/v1/operations?idempotency_key=limit-key-1&limit=1",
    ] {
        query_rejected(&server.address, path);
    }
}

#[test]
fn operations_list_retains_unfinished_and_recovery_rows_in_a_bounded_window() {
    // A restart during an unfinished apply leaves the row `unknown` with a
    // recovery responsibility. It must remain visible even when newer settled
    // rows fill the requested window, and it must carry a named error summary.
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("network-state.toml");
    let address = free_address();
    let config = dir.path().join("loimi.kdl");
    std::fs::write(&config, config_text(&address, &state)).unwrap();
    let _lifecycle = lock_server_lifecycle();
    // Build the state file through the public API, then stop the server and
    // rewrite one ledger row into the restart shape the loader converts.
    let mut server = Server {
        child: Command::new(env!("CARGO_BIN_EXE_loimi"))
            .arg("serve")
            .arg("--config")
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
        address,
        _dir: dir,
        config,
        state,
        _lifecycle,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if server.child.try_wait().unwrap().is_some() {
            panic!("restarted serve exited before readiness");
        }
        let ready = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            http(&server.address, "GET", "/healthz", None, None)
        }));
        if matches!(ready, Ok((200, _))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let finished = server.apply_admin_up("settled-key");
    let _ = server.child.kill();
    let _ = server.child.wait();
    // Turn the settled row into the shape an interrupted apply leaves behind:
    // `phase = "unknown"`, a `needs_recovery` obligation and a named error. The
    // rewrite is textual but targets one line and one table, so it cannot
    // duplicate a table key the way appending an inline table would.
    let mut text = std::fs::read_to_string(&server.state).unwrap();
    let id = finished["id"].as_str().unwrap();
    assert!(text.contains("phase = \"applied\""), "{text}");
    text = text.replacen("phase = \"applied\"", "phase = \"unknown\"", 1);
    let recovery = format!("[operations.{id}.recovery]\nstate = ");
    let start = text.find(&recovery).expect("recovery table") + recovery.len();
    assert!(text[start..].starts_with("\"none\""), "{text}");
    text.replace_range(start..start + 6, "\"needs_recovery\"");
    text.push_str(&format!(
        "\n[operations.{id}.error]\nstage = \"network_apply\"\nkind = \"ack_unknown\"\noutcome = \"ack_unknown\"\nmessage = \"netlink acknowledgement was never received\"\n"
    ));
    std::fs::write(&server.state, &text).unwrap();
    // Restart and create one newer settled row so the window `limit=1` would
    // otherwise be filled by it alone.
    server.child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .arg("--config")
        .arg(&server.config)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if server.child.try_wait().unwrap().is_some() {
            panic!("serve exited after the ledger rewrite");
        }
        if let Ok((status, _)) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            http(&server.address, "GET", "/healthz", None, None)
        })) && status == 200
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let newer = server.apply_admin_up("newer-key");
    let (status, list) = http(
        &server.address,
        "GET",
        "/api/v1/operations?limit=1",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{list}");
    assert_eq!(list["total"], 2, "{list}");
    let rows = list["operations"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{list}");
    // The unresolved row wins the only slot even though it is older.
    assert_eq!(rows[0]["id"], id, "{list}");
    assert_eq!(rows[0]["phase"], "unknown");
    assert_eq!(
        rows[0]["error"],
        "ack_unknown: netlink acknowledgement was never received"
    );
    assert_ne!(rows[0]["id"], newer["id"]);
    // Without a limit the window is newest-first and includes both rows.
    let (status, all) = http(
        &server.address,
        "GET",
        "/api/v1/operations",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{all}");
    let ids: Vec<_> = all["operations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ids,
        vec![newer["id"].as_str().unwrap().to_owned(), id.to_owned()]
    );
}

#[test]
fn malformed_operation_query_uses_the_json_error_envelope() {
    let server = spawn_server();
    for path in [
        "/api/v1/operations?idempotency_key=a&idempotency_key=b",
        "/api/v1/operations?limit=0",
        "/api/v1/operations?unknown=1",
    ] {
        query_rejected(&server.address, path);
    }
}

#[test]
fn maintenance_complete_records_an_omitted_address_as_unknown() {
    // `address` is a separate observation from `success`. An operator who did
    // not check the address must not have "unchanged" invented for them, and
    // the management API must accept the same `complete` shape as the CLI.
    let server = spawn_server();
    let maintenance = |body: Value| {
        http(
            &server.address,
            "POST",
            "/api/v1/governance/maintenance",
            Some(TOKEN),
            Some(&body.to_string()),
        )
    };
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/governance/maintenance",
        None,
        Some(&json!({"op":"status"}).to_string()),
    );
    assert_eq!(status, 401, "{error}");
    let (status, requested) = maintenance(json!({"op":"request","line":7,"cost_cents":0}));
    assert_eq!(status, 200, "{requested}");
    let id = requested["windows"][0]["id"].as_u64().unwrap();
    // A requested window is not complete-able yet: the operator must confirm
    // the cost and impact first.
    let (status, premature) = maintenance(json!({"op":"complete","id":id,"success":true}));
    assert_eq!(status, 400, "{premature}");
    assert_eq!(premature["stage"], "maintenance");
    let (status, confirmed) = maintenance(json!({"op":"confirm","id":id,"authorized":true}));
    assert_eq!(status, 200, "{confirmed}");
    assert_eq!(confirmed["windows"][0]["phase"], "confirmed");
    // Omitting `address` records `unknown`, never a guess.
    let (status, completed) = maintenance(json!({"op":"complete","id":id,"success":true}));
    assert_eq!(status, 200, "{completed}");
    assert_eq!(completed["windows"][0]["phase"], "succeeded");
    assert_eq!(completed["windows"][0]["address"], "unknown");
    // The completed window is terminal: a second complete is a 400 and does
    // not rewrite the recorded outcome.
    let (status, again) =
        maintenance(json!({"op":"complete","id":id,"success":false,"address":"changed"}));
    assert_eq!(status, 400, "{again}");
    assert_eq!(again["stage"], "maintenance");
    let (status, status_view) = maintenance(json!({"op":"status"}));
    assert_eq!(status, 200, "{status_view}");
    assert_eq!(status_view["windows"][0]["address"], "unknown");
    assert_eq!(status_view["windows"][0]["phase"], "succeeded");
    // An explicit observation is recorded as given, and an unknown id is a
    // named 400 rather than a silent success.
    let (status, second) = maintenance(json!({"op":"request","line":8,"cost_cents":0}));
    assert_eq!(status, 200, "{second}");
    let second_id = second["windows"][0]["id"].as_u64().unwrap();
    let (status, confirmed) = maintenance(json!({"op":"confirm","id":second_id,"authorized":true}));
    assert_eq!(status, 200, "{confirmed}");
    let (status, explicit) = maintenance(json!({
        "op":"complete","id":second_id,"success":false,"address":"changed"
    }));
    assert_eq!(status, 200, "{explicit}");
    assert_eq!(explicit["windows"][0]["phase"], "failed");
    assert_eq!(explicit["windows"][0]["address"], "changed");
    let (status, unknown) = maintenance(json!({"op":"complete","id":9999,"success":true}));
    assert_eq!(status, 400, "{unknown}");
    assert_eq!(unknown["stage"], "maintenance");
    let (status, unsupported) = maintenance(json!({"op":"retry","id":id}));
    assert_eq!(status, 400, "{unsupported}");
    assert_eq!(unsupported["stage"], "maintenance");
}
