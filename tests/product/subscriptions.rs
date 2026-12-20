//! Product tests for `proxy.subscription-store` (SUB-01..05, SUB-07): the
//! writable subscription fragment, its merge with the read-only main config,
//! CAS edits through the local CLI and the management API, and legacy edits
//! when no store is configured.
//!
//! Self-contained: drives the real `loimi` binary and speaks HTTP/1.1 over
//! loopback.
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const STORE_SUB: &str =
    r#"subscription "extra" { url "https://example.invalid/private-feed"; interval-secs 60; }"#;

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

fn config_text(address: &str, state: &Path, proxy: &str) -> String {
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
lan {{
    enabled #true
    interface "lan0"
    address "192.168.1.1/24"
    pool-start "192.168.1.5"
    pool-end "192.168.1.50"
    lease-path "/tmp/loimi-subscriptions-test.leases"
}}
network {{
    state-path {:?}
}}
proxy {{
{proxy}
    default "reject"
}}
"#,
        state
    )
}

/// A store configured with `manage-subscriptions`; `store` is an absolute path.
fn store_proxy(store: &Path) -> String {
    format!(
        "    manage-subscriptions #true\n    subscription-store {:?}\n    subscription \"main-feed\" {{ url \"https://example.invalid/main-feed\"; interval-secs 60; }}",
        store.display().to_string()
    )
}

/// Runs the CLI with `--config` in `dir` and returns (code, stdout JSON, stderr text).
fn cli(dir: &Path, config: &Path, args: &[&str]) -> (i32, Value, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .current_dir(dir)
        .args(args)
        .arg("--config")
        .arg(config)
        .output()
        .unwrap();
    assert_redacted(&output);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value = if stdout.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&stdout).unwrap_or_else(|_| json!({"raw": stdout}))
    };
    (output.status.code().unwrap_or(-1), value, stderr)
}

fn cli_ok(dir: &Path, config: &Path, args: &[&str]) -> Value {
    let (code, value, stderr) = cli(dir, config, args);
    assert_eq!(code, 0, "{args:?}: {stderr} {value}");
    assert!(stderr.is_empty(), "{args:?}: {stderr}");
    value
}

fn cli_err(dir: &Path, config: &Path, args: &[&str]) -> Value {
    let (code, value, stderr) = cli(dir, config, args);
    assert_ne!(code, 0, "{args:?} unexpectedly succeeded: {value}");
    assert!(value.is_null(), "{args:?} wrote stdout on failure: {value}");
    serde_json::from_str(&stderr).unwrap_or_else(|_| panic!("{args:?}: {stderr}"))
}

/// Every stream of a local edit must stay free of the subscription URL and the
/// management token; the revision is the only content identity exposed.
fn assert_redacted(output: &std::process::Output) {
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains("private-feed"), "{text}");
        assert!(!text.contains(TOKEN), "{text}");
    }
}

#[test]
fn cli_store_put_list_delete_operate_only_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("network-state.toml");
    let store = dir.path().join("subscriptions.kdl");
    let config = dir.path().join("loimi.kdl");
    let main = config_text("127.0.0.1:8000", &state, &store_proxy(&store));
    std::fs::write(&config, &main).unwrap();
    let input = dir.path().join("extra.kdl");
    std::fs::write(&input, STORE_SUB).unwrap();
    std::fs::set_permissions(&input, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    // A missing store is an empty store: the list is the main file alone and
    // the revision is the empty-string digest.
    let initial = cli_ok(dir.path(), &config, &["proxy", "subscription", "list"]);
    assert_eq!(initial["subscriptions"], json!(["main-feed"]));
    assert_eq!(
        initial["revision"],
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(!store.exists());
    let rev = initial["revision"].as_str().unwrap().to_owned();
    let put = cli_ok(
        dir.path(),
        &config,
        &[
            "proxy",
            "subscription",
            "put",
            "extra",
            "--file",
            input.to_str().unwrap(),
            "--expected-revision",
            &rev,
        ],
    );
    assert_eq!(put["subscriptions"], json!(["main-feed", "extra"]));
    // The store is created 0600 with only the subscription node; the main file
    // is byte-identical and the revision covers the store content.
    let saved = std::fs::read_to_string(&store).unwrap();
    assert_eq!(saved, STORE_SUB);
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&store.metadata().unwrap().permissions()) & 0o777,
        0o600
    );
    assert_eq!(std::fs::read_to_string(&config).unwrap(), main);
    assert_eq!(put["revision"], {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(saved.as_bytes()))
    });
    assert!(!put.to_string().contains("private-feed"));
    // A stale revision is refused with the named stage and leaves the store
    // untouched.
    let stale = cli_err(
        dir.path(),
        &config,
        &[
            "proxy",
            "subscription",
            "delete",
            "extra",
            "--expected-revision",
            &rev,
        ],
    );
    assert_eq!(stale["stage"], "subscription_config");
    assert_eq!(stale["error"], "configuration revision changed");
    assert_eq!(std::fs::read_to_string(&store).unwrap(), saved);
    let current = put["revision"].as_str().unwrap().to_owned();
    let deleted = cli_ok(
        dir.path(),
        &config,
        &[
            "proxy",
            "subscription",
            "delete",
            "extra",
            "--expected-revision",
            &current,
        ],
    );
    assert_eq!(deleted["subscriptions"], json!(["main-feed"]));
    assert_eq!(std::fs::read_to_string(&store).unwrap(), "");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), main);
    // `config check` sees the same merged view.
    let checked = cli_ok(dir.path(), &config, &["config", "check"]);
    assert_eq!(checked["status"], "valid");
}

#[test]
fn cli_store_refuses_duplicates_bad_fragments_and_unsafe_files() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("network-state.toml");
    let store = dir.path().join("subscriptions.kdl");
    let config = dir.path().join("loimi.kdl");
    let main = config_text("127.0.0.1:8000", &state, &store_proxy(&store));
    std::fs::write(&config, &main).unwrap();
    // A store that repeats a main subscription name is a configuration error.
    std::fs::write(&store, STORE_SUB.replace("extra", "main-feed")).unwrap();
    std::fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let duplicate = cli_err(dir.path(), &config, &["proxy", "subscription", "list"]);
    assert_eq!(duplicate["stage"], "subscription_config");
    assert_eq!(duplicate["error"], "duplicate subscription name");
    let check = cli_err(dir.path(), &config, &["config", "check"]);
    assert_eq!(check["stage"], "config_proxy");
    assert_eq!(check["error"], "duplicate subscription name");
    // Non-subscription nodes, non-KDL content and invalid subscriptions are
    // refused as fragments and never replace a valid store.
    std::fs::write(&store, STORE_SUB).unwrap();
    let initial = cli_ok(dir.path(), &config, &["proxy", "subscription", "list"]);
    let rev = initial["revision"].as_str().unwrap().to_owned();
    for bad in [
        "schema 1",
        "proxy { default \"reject\"; }",
        "private {",
        r#"subscription "extra" { url "ftp://bad"; interval-secs 60; }"#,
    ] {
        let file = dir.path().join("bad.kdl");
        std::fs::write(&file, bad).unwrap();
        std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
        let error = cli_err(
            dir.path(),
            &config,
            &[
                "proxy",
                "subscription",
                "put",
                "extra",
                "--file",
                file.to_str().unwrap(),
                "--expected-revision",
                &rev,
            ],
        );
        assert_eq!(error["stage"], "subscription_config", "{bad}");
        assert_eq!(std::fs::read_to_string(&store).unwrap(), STORE_SUB, "{bad}");
    }
    // The store must stay an owner-only regular file in a private directory.
    let real = dir.path().join("real.kdl");
    std::fs::write(&real, STORE_SUB).unwrap();
    std::fs::remove_file(&store).unwrap();
    std::os::unix::fs::symlink(&real, &store).unwrap();
    let error = cli_err(dir.path(), &config, &["proxy", "subscription", "list"]);
    assert_eq!(error["error"], "invalid subscription store");
    std::fs::remove_file(&store).unwrap();
    std::fs::write(&store, STORE_SUB).unwrap();
    std::fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    assert!(cli(dir.path(), &config, &["proxy", "subscription", "list"]).0 == 0);
    std::fs::set_permissions(&store, std::os::unix::fs::PermissionsExt::from_mode(0o666)).unwrap();
    let error = cli_err(dir.path(), &config, &["proxy", "subscription", "list"]);
    assert_eq!(error["error"], "invalid subscription store");
}

#[test]
fn cli_store_stays_writable_while_an_included_main_is_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("network-state.toml");
    let store = dir.path().join("subscriptions.kdl");
    let config = dir.path().join("loimi.kdl");
    let part = dir.path().join("part.kdl");
    std::fs::write(
        &part,
        r#"subscription "included" { url "https://example.invalid/included-feed"; interval-secs 60; }"#,
    )
    .unwrap();
    let proxy = format!(
        "    manage-subscriptions #true\n    subscription-store {:?}\n    include \"part.kdl\"",
        store.display().to_string()
    );
    let main = config_text("127.0.0.1:8000", &state, &proxy);
    std::fs::write(&config, &main).unwrap();
    let initial = cli_ok(dir.path(), &config, &["proxy", "subscription", "list"]);
    assert_eq!(initial["subscriptions"], json!(["included"]));
    let input = dir.path().join("extra.kdl");
    std::fs::write(&input, STORE_SUB).unwrap();
    std::fs::set_permissions(&input, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let put = cli_ok(
        dir.path(),
        &config,
        &[
            "proxy",
            "subscription",
            "put",
            "extra",
            "--file",
            input.to_str().unwrap(),
            "--expected-revision",
            initial["revision"].as_str().unwrap(),
        ],
    );
    assert_eq!(put["subscriptions"], json!(["included", "extra"]));
    // Both the main file and the include fragment stay byte-identical.
    assert_eq!(std::fs::read_to_string(&config).unwrap(), main);
    assert_eq!(
        std::fs::read_to_string(&part).unwrap(),
        r#"subscription "included" { url "https://example.invalid/included-feed"; interval-secs 60; }"#
    );
    assert_eq!(std::fs::read_to_string(&store).unwrap(), STORE_SUB);
    let checked = cli_ok(dir.path(), &config, &["config", "check"]);
    assert_eq!(checked["status"], "valid");
}

#[test]
fn cli_without_store_keeps_editing_the_main_file() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("network-state.toml");
    let config = dir.path().join("loimi.kdl");
    let main = config_text("127.0.0.1:8000", &state, "    manage-subscriptions #true");
    std::fs::write(&config, &main).unwrap();
    let initial = cli_ok(dir.path(), &config, &["proxy", "subscription", "list"]);
    assert_eq!(initial["subscriptions"], json!([]));
    let input = dir.path().join("extra.kdl");
    std::fs::write(&input, STORE_SUB).unwrap();
    let put = cli_ok(
        dir.path(),
        &config,
        &[
            "proxy",
            "subscription",
            "put",
            "extra",
            "--file",
            input.to_str().unwrap(),
            "--expected-revision",
            initial["revision"].as_str().unwrap(),
        ],
    );
    assert_eq!(put["subscriptions"], json!(["extra"]));
    // Legacy behaviour: the subscription lands in the main file and the
    // revision is the SHA-256 of that file.
    let saved = std::fs::read_to_string(&config).unwrap();
    assert!(
        saved.contains("extra") && saved.contains("interval-secs 60"),
        "{saved}"
    );
    assert_eq!(put["revision"], {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(saved.as_bytes()))
    });
    assert!(!dir.path().join("subscriptions.kdl").exists());
}

struct Server {
    child: Child,
    address: String,
    _dir: tempfile::TempDir,
    config: PathBuf,
    store: PathBuf,
    _lifecycle: MutexGuard<'static, ()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_server(manage: bool) -> Server {
    let lifecycle = lock_server_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("network-state.toml");
    let store = dir.path().join("subscriptions.kdl");
    let config = dir.path().join("loimi.kdl");
    let mut proxy = format!(
        "    subscription-store {:?}\n    subscription \"main-feed\" {{ url \"https://example.invalid/main-feed\"; interval-secs 60; }}",
        store.display().to_string()
    );
    if manage {
        proxy = format!("    manage-subscriptions #true\n{proxy}");
    }
    std::fs::write(&config, config_text(&address, &state, &proxy)).unwrap();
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
        store,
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

#[test]
fn api_subscription_edits_operate_the_store_with_cas_and_authorization() {
    let server = spawn_server(true);
    // Unauthenticated reads are refused.
    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/proxy/subscriptions",
        None,
        None,
    );
    assert_eq!(status, 401, "{error}");
    let (status, initial) = http(
        &server.address,
        "GET",
        "/api/v1/proxy/subscriptions",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 200, "{initial}");
    assert_eq!(initial["subscriptions"], json!(["main-feed"]));
    assert!(!initial.to_string().contains("private-feed"));
    let rev = initial["revision"].as_str().unwrap().to_owned();
    let body =
        json!({"name": "extra", "expected_revision": rev, "fragment": STORE_SUB}).to_string();
    let (status, put) = http(
        &server.address,
        "POST",
        "/api/v1/proxy/subscriptions/put",
        Some(TOKEN),
        Some(&body),
    );
    assert_eq!(status, 200, "{put}");
    assert_eq!(put["subscriptions"], json!(["main-feed", "extra"]));
    assert!(!put.to_string().contains("private-feed"));
    assert_eq!(std::fs::read_to_string(&server.store).unwrap(), STORE_SUB);
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&server.store.metadata().unwrap().permissions())
            & 0o777,
        0o600
    );
    // The same body again is a stale revision: 409 and the store is unchanged.
    let (status, conflict) = http(
        &server.address,
        "POST",
        "/api/v1/proxy/subscriptions/put",
        Some(TOKEN),
        Some(&body),
    );
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(conflict["stage"], "subscription_config");
    assert_eq!(conflict["error"], "configuration revision changed");
    assert_eq!(std::fs::read_to_string(&server.store).unwrap(), STORE_SUB);
    // A malformed fragment is a 400 and changes nothing.
    let current = put["revision"].as_str().unwrap().to_owned();
    let bad =
        json!({"name": "extra", "expected_revision": current, "fragment": "private {"}).to_string();
    let (status, invalid) = http(
        &server.address,
        "POST",
        "/api/v1/proxy/subscriptions/put",
        Some(TOKEN),
        Some(&bad),
    );
    assert_eq!(status, 400, "{invalid}");
    assert_eq!(invalid["stage"], "subscription_config");
    assert_eq!(invalid["error"], "invalid subscription change");
    assert_eq!(std::fs::read_to_string(&server.store).unwrap(), STORE_SUB);
    // Deleting the main subscription through the store is refused: the store
    // never edits the read-only main file.
    let delete = json!({"name": "main-feed", "expected_revision": current}).to_string();
    let (status, refused) = http(
        &server.address,
        "POST",
        "/api/v1/proxy/subscriptions/delete",
        Some(TOKEN),
        Some(&delete),
    );
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["error"], "invalid subscription change");
    // Delete the store subscription with the current revision.
    let delete = json!({"name": "extra", "expected_revision": current}).to_string();
    let (status, deleted) = http(
        &server.address,
        "POST",
        "/api/v1/proxy/subscriptions/delete",
        Some(TOKEN),
        Some(&delete),
    );
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(deleted["subscriptions"], json!(["main-feed"]));
    assert_eq!(std::fs::read_to_string(&server.store).unwrap(), "");
    assert_eq!(
        std::fs::read_to_string(&server.config)
            .unwrap()
            .matches("subscription \"main-feed\"")
            .count(),
        1
    );
}

#[test]
fn api_store_edits_require_manage_subscriptions() {
    let server = spawn_server(false);
    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/proxy/subscriptions",
        Some(TOKEN),
        None,
    );
    assert_eq!(status, 403, "{error}");
    assert_eq!(error["stage"], "subscription_config");
    let body = json!({"name": "extra", "expected_revision": "", "fragment": STORE_SUB}).to_string();
    let (status, error) = http(
        &server.address,
        "POST",
        "/api/v1/proxy/subscriptions/put",
        Some(TOKEN),
        Some(&body),
    );
    assert_eq!(status, 403, "{error}");
    assert!(!server.store.exists());
}

#[test]
fn api_duplicate_store_name_is_a_named_refusal() {
    let server = spawn_server(true);
    std::fs::write(&server.store, STORE_SUB.replace("extra", "main-feed")).unwrap();
    std::fs::set_permissions(
        &server.store,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let (status, error) = http(
        &server.address,
        "GET",
        "/api/v1/proxy/subscriptions",
        Some(TOKEN),
        None,
    );
    // The configured store now conflicts with the main file, so the read is
    // refused instead of returning an ambiguous merged list. The named reason
    // is only surfaced on the local CLI; HTTP maps unknown store failures to
    // the generic 503.
    assert_eq!(status, 503, "{error}");
    assert_eq!(error["stage"], "subscription_config");
    assert!(!error.to_string().contains("main-feed"));
}
