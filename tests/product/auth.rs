//! Product tests for the administrator account: bootstrap token, password
//! rules, sessions, CSRF/Origin enforcement, TOTP/recovery codes, lockout and
//! the break-glass `loimi admin` commands (local and remote).
//!
//! This is its own integration test binary (`--test auth`), so the helpers
//! below are self-contained: it speaks HTTP/1.1 over loopback and drives the
//! real `loimi` binary for the CLI paths.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const PASSWORD: &str = "correct horse battery staple";
const PASSWORD2: &str = "another correct horse battery";
const PASSWORD3: &str = "third correct horse battery";

static LIFECYCLE: Mutex<()> = Mutex::new(());

fn lock_lifecycle() -> MutexGuard<'static, ()> {
    LIFECYCLE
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

fn config_text(address: &str, state_dir: &Path, network_state: &Path) -> String {
    format!(
        "schema 1\nmanagement {{\n    listen \"{address}\"\n    token \"{TOKEN}\"\n    state-dir \"{}\"\n}}\ndns {{\n    upstream \"127.0.0.1:9\"\n}}\nnetwork {{\n    state-path \"{}\"\n}}\n",
        state_dir.display(),
        network_state.display()
    )
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().mode() & 0o777
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut text = String::new();
    for byte in digest {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

struct Server {
    child: Child,
    address: String,
    dir: tempfile::TempDir,
    config: PathBuf,
    state_dir: PathBuf,
    log: Arc<Mutex<String>>,
    _lifecycle: MutexGuard<'static, ()>,
}

impl Server {
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let (child, log) = spawn_process(&self.config, self.dir.path());
        self.child = child;
        self.log = log;
    }

    fn log_text(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    fn cli(&self, args: &[&str], stdin: Option<&str>) -> std::process::Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_loimi"))
            .env("LOIMI_CONFIG", &self.config)
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = stdin {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        child.wait_with_output().unwrap()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_process(config: &Path, dir: &Path) -> (Child, Arc<Mutex<String>>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .arg("serve")
        .arg("--config")
        .arg(config)
        .current_dir(dir)
        .env("RUST_LOG", "info")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let log = Arc::new(Mutex::new(String::new()));
    let stderr = child.stderr.take().unwrap();
    let sink = log.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut text = sink.lock().unwrap();
            text.push_str(&line);
            text.push('\n');
        }
    });
    (child, log)
}

fn start_server() -> Server {
    let lifecycle = lock_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("management");
    let network_state = dir.path().join("network-state.toml");
    let config = dir.path().join("loimi.kdl");
    std::fs::write(&config, config_text(&address, &state_dir, &network_state)).unwrap();
    let (child, log) = spawn_process(&config, dir.path());
    let mut server = Server {
        child,
        address,
        dir,
        config,
        state_dir,
        log,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    server
}

fn wait_ready(server: &mut Server) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(Some(status)) = server.child.try_wait() {
            panic!(
                "serve exited before readiness ({status}); log:\n{}",
                server.log_text()
            );
        }
        if let Some((200, _, _)) = try_http(&server.address, "GET", "/healthz", &[], None) {
            return;
        }
        if Instant::now() > deadline {
            panic!("server readiness timed out; log:\n{}", server.log_text());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn h(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_owned(), value.into())
}

/// One raw HTTP response: status, headers and the decoded JSON body.
type Reply = (u16, Vec<(String, String)>, Value);

fn try_http(
    address: &str,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Option<Reply> {
    let mut stream = TcpStream::connect(address).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let body = body.unwrap_or("");
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    let (head, payload) = response.split_once("\r\n\r\n")?;
    let mut lines = head.lines();
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers = lines
        .filter_map(|line| line.split_once(":"))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let value = serde_json::from_str(payload).unwrap_or_else(|_| json!({"raw": payload}));
    Some((status, headers, value))
}

fn http(
    address: &str,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> (u16, Vec<(String, String)>, Value) {
    try_http(address, method, path, headers, body).expect("management server answered")
}

fn header(headers: &[(String, String)], name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

fn set_cookies(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .filter(|(key, _)| key == "set-cookie")
        .map(|(_, value)| value.clone())
        .collect()
}

fn cookie_value(headers: &[(String, String)], name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    set_cookies(headers).iter().find_map(|cookie| {
        cookie
            .strip_prefix(&prefix)
            .map(|rest| rest.split(";").next().unwrap().to_owned())
    })
}

#[derive(Clone)]
struct Session {
    session: String,
    csrf: String,
}

fn session_from(headers: &[(String, String)]) -> Option<Session> {
    let session = cookie_value(headers, "loimi_session")?;
    let csrf = cookie_value(headers, "loimi_csrf")?;
    if session.is_empty() {
        return None;
    }
    Some(Session { session, csrf })
}

fn cookie_header(session: &Session) -> String {
    format!(
        "loimi_session={}; loimi_csrf={}",
        session.session, session.csrf
    )
}

fn wait_log_token(server: &Server, wait: Duration) -> Option<String> {
    let deadline = Instant::now() + wait;
    loop {
        {
            let log = server.log.lock().unwrap();
            if let Some(index) = log.find("/bootstrap?t=") {
                let token: String = log[index + "/bootstrap?t=".len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if token.len() == 32 {
                    return Some(token);
                }
            }
        }
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The token printed in the startup log; the contract is that the server
/// prints the one-time link once when it creates the token.
fn startup_token(server: &Server) -> String {
    wait_log_token(server, Duration::from_secs(10)).unwrap_or_else(|| {
        panic!(
            "startup log did not print a bootstrap URL:\n{}",
            server.log_text()
        )
    })
}

/// Prefer the startup link; fall back to `loimi admin reset-bootstrap` so the
/// other tests do not all fail on one missing log line.
fn bootstrap_token(server: &Server) -> String {
    if let Some(token) = wait_log_token(server, Duration::from_millis(1500)) {
        return token;
    }
    let output = server.cli(&["admin", "reset-bootstrap"], None);
    assert!(
        output.status.success(),
        "reset-bootstrap failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    value["token"].as_str().unwrap().to_owned()
}

fn bootstrap(
    server: &Server,
    token: &str,
    username: &str,
    password: &str,
) -> (u16, Vec<(String, String)>, Value) {
    let body = json!({"token": token, "username": username, "password": password}).to_string();
    http(
        &server.address,
        "POST",
        "/api/v1/auth/bootstrap",
        &[],
        Some(&body),
    )
}

fn login(server: &Server, username: &str, password: &str) -> (u16, Vec<(String, String)>, Value) {
    let body = json!({"username": username, "password": password}).to_string();
    http(
        &server.address,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some(&body),
    )
}

fn login_factor(
    server: &Server,
    username: &str,
    password: &str,
    totp: Option<&str>,
    recovery: Option<&str>,
) -> (u16, Vec<(String, String)>, Value) {
    let mut body = json!({"username": username, "password": password});
    if let Some(code) = totp {
        body["totp"] = json!(code);
    }
    if let Some(code) = recovery {
        body["recovery_code"] = json!(code);
    }
    let body = body.to_string();
    http(
        &server.address,
        "POST",
        "/api/v1/auth/login",
        &[],
        Some(&body),
    )
}

fn csrf_headers(server: &Server, session: &Session) -> Vec<(String, String)> {
    vec![
        h("Cookie", cookie_header(session)),
        h("X-loimi-CSRF", session.csrf.clone()),
        h("Origin", format!("http://{}", server.address)),
    ]
}

fn read_state(server: &Server, name: &str) -> Value {
    let path = server.state_dir.join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn patch_login_state(server: &Server, patch: impl FnOnce(&mut Value)) {
    let path = server.state_dir.join("login-state.json");
    let mut value: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    patch(&mut value);
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn write_login_state(server: &Server, value: &Value) {
    let path = server.state_dir.join("login-state.json");
    std::fs::write(&path, serde_json::to_vec(value).unwrap()).unwrap();
}

fn totp_step() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30
}

fn base32_decode(text: &str) -> Vec<u8> {
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    let mut out = Vec::new();
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'2'..=b'7' => byte - b'2' + 26,
            _ => continue,
        };
        buffer = (buffer << 5) | u32::from(value);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    out
}

fn totp_code(secret: &str, step: u64) -> String {
    let key = ring::hmac::Key::new(
        ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        &base32_decode(secret),
    );
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let bytes = tag.as_ref();
    let offset = usize::from(bytes[bytes.len() - 1] & 0x0f);
    let binary = ((u32::from(bytes[offset]) & 0x7f) << 24)
        | (u32::from(bytes[offset + 1]) << 16)
        | (u32::from(bytes[offset + 2]) << 8)
        | u32::from(bytes[offset + 3]);
    format!("{:06}", binary % 1_000_000)
}

// ---- tests ---------------------------------------------------------------

#[test]
fn startup_log_prints_bootstrap_url_once_and_restart_does_not_recover_it() {
    let mut server = start_server();
    let token = startup_token(&server);
    assert_eq!(token.len(), 32);
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    );
    let file = server.state_dir.join("bootstrap.json");
    assert_eq!(mode(&server.state_dir), 0o700);
    assert_eq!(mode(&file), 0o600);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        !text.contains(&token),
        "bootstrap.json must not hold the plaintext token"
    );
    assert!(text.contains(&sha256_hex(token.as_bytes())), "{text}");
    // The token is valid for the first account only.
    let (status, _, body) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "created");
    assert_eq!(body["username"], "admin");
    // A restart after setup has nothing to print and does not re-create a token.
    server.restart();
    wait_ready(&mut server);
    std::thread::sleep(Duration::from_millis(300));
    let log = server.log_text();
    assert!(!log.contains("/bootstrap?t="), "{log}");
    let (status, _, body) = http(&server.address, "GET", "/api/v1/auth/status", &[], None);
    assert_eq!(status, 200);
    assert_eq!(body["configured"], true);
    assert_eq!(body["setup_required"], false);
    assert_eq!(body["bootstrap_available"], false);
}

#[test]
fn public_status_and_authentication_errors() {
    let server = start_server();
    let (status, headers, body) = http(&server.address, "GET", "/api/v1/auth/status", &[], None);
    assert_eq!(status, 200);
    assert_eq!(body["configured"], false);
    assert_eq!(body["setup_required"], true);
    assert_eq!(body["bootstrap_available"], true);
    assert_eq!(body["authenticated"], false);
    assert!(body.get("username").is_none(), "{body}");
    assert_eq!(body["tls"], false);
    assert_eq!(body["listen"], server.address);
    assert_eq!(
        header(&headers, "referrer-policy").as_deref(),
        Some("no-referrer")
    );
    assert_eq!(
        header(&headers, "cache-control").as_deref(),
        Some("no-store")
    );
    assert_eq!(
        header(&headers, "x-content-type-options").as_deref(),
        Some("nosniff")
    );
    assert_eq!(header(&headers, "x-frame-options").as_deref(), Some("DENY"));

    let (status, headers, body) = http(&server.address, "GET", "/api/v1/status", &[], None);
    assert_eq!(status, 401);
    assert_eq!(body["stage"], "authentication");
    assert_eq!(body["kind"], "unauthorized");
    assert_eq!(
        header(&headers, "www-authenticate").as_deref(),
        Some("Bearer")
    );
    assert_eq!(
        header(&headers, "referrer-policy").as_deref(),
        Some("no-referrer")
    );

    let (status, _, body) = http(&server.address, "GET", "/api/v1/auth/sessions", &[], None);
    assert_eq!(status, 401);
    assert_eq!(body["stage"], "authentication");

    // Bearer token authenticates the status probe even before setup.
    let (status, _, body) = http(
        &server.address,
        "GET",
        "/api/v1/auth/status",
        &[h("Authorization", format!("Bearer {TOKEN}"))],
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body["authenticated"], true);
    assert!(body.get("username").is_none(), "{body}");
    let (status, _, body) = http(
        &server.address,
        "GET",
        "/api/v1/auth/status",
        &[h("Authorization", "Bearer wrong-token")],
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body["authenticated"], false);
}

#[test]
fn bootstrap_token_is_one_time_and_password_rules_apply() {
    let server = start_server();
    let token = bootstrap_token(&server);
    // A foreign Origin is refused even on the public bootstrap endpoint.
    let body = json!({"token": token, "username": "Admin", "password": PASSWORD}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/bootstrap",
        &[h("Origin", "http://evil.example")],
        Some(&body),
    );
    assert_eq!(status, 403);
    assert_eq!(value["kind"], "origin_invalid");
    // Wrong token.
    let (status, _, value) = bootstrap(&server, &"x".repeat(32), "admin", PASSWORD);
    assert_eq!(status, 401);
    assert_eq!(value["kind"], "bootstrap_invalid");
    // Password and username rules are named.
    let (status, _, value) = bootstrap(&server, &token, "admin", "short");
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "password_too_short");
    let (status, _, value) = bootstrap(&server, &token, "admin", "passwordpassword");
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "password_blocklisted");
    let (status, _, value) = bootstrap(&server, &token, "admin", &"a".repeat(129));
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "password_too_long");
    let (status, _, value) = bootstrap(&server, &token, "bad name", PASSWORD);
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "username_invalid");
    let (status, _, value) = bootstrap(&server, &token, "...", PASSWORD);
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "username_invalid");
    // None of the refusals created an account or consumed the token.
    assert!(!server.state_dir.join("account.json").exists());
    let (status, headers, value) = bootstrap(&server, &token, "Admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "created");
    assert_eq!(value["username"], "admin");
    assert!(
        set_cookies(&headers).is_empty(),
        "bootstrap must not sign in"
    );
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 404);
    assert_eq!(value["kind"], "bootstrap_unavailable");
    // Status now reports a configured account and no bootstrap token.
    let (_, _, status_body) = http(&server.address, "GET", "/api/v1/auth/status", &[], None);
    assert_eq!(status_body["configured"], true);
    assert_eq!(status_body["setup_required"], false);
    assert_eq!(status_body["bootstrap_available"], false);
    // Stored records are private and hold no plaintext secret.
    let account_path = server.state_dir.join("account.json");
    assert_eq!(mode(&account_path), 0o600);
    let account = std::fs::read_to_string(&account_path).unwrap();
    assert!(!account.contains(PASSWORD), "{account}");
    assert!(account.contains("pbkdf2-hmac-sha256"), "{account}");
    assert!(account.contains("210000"), "{account}");
    assert!(!account.contains(&token));
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "authenticated");
}

#[test]
fn passwords_are_nfc_normalized_before_hashing() {
    let server = start_server();
    let token = bootstrap_token(&server);
    // 15 e-acute characters: 15 NFC characters but 30 code points decomposed.
    let decomposed = "e\u{301}".repeat(15);
    let composed = "\u{e9}".repeat(15);
    assert_eq!(decomposed.chars().count(), 30);
    assert_eq!(composed.chars().count(), 15);
    let (status, _, value) = bootstrap(&server, &token, "admin", &decomposed);
    assert_eq!(status, 200, "{value}");
    let (status, _, value) = login(&server, "admin", &composed);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "authenticated");
}

#[test]
fn login_cookies_csrf_origin_and_logout_contract() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    // A foreign Origin on the public login endpoint is refused.
    let body = json!({"username": "admin", "password": PASSWORD}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/login",
        &[h("Origin", "http://evil.example")],
        Some(&body),
    );
    assert_eq!(status, 403);
    assert_eq!(value["kind"], "origin_invalid");
    // Normal login sets a session cookie and a readable CSRF cookie.
    let (status, headers, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "authenticated");
    assert_eq!(value["username"], "admin");
    assert_eq!(value["totp_enabled"], false);
    assert_eq!(value["csrf_token"].as_str().unwrap().len(), 43);
    assert!(value["expires_at"].as_str().unwrap().contains("T"));
    let session_cookie = set_cookies(&headers)
        .into_iter()
        .find(|cookie| cookie.starts_with("loimi_session="))
        .unwrap();
    for attribute in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=43200"] {
        assert!(session_cookie.contains(attribute), "{session_cookie}");
    }
    assert!(
        !session_cookie.contains("Secure"),
        "plain HTTP must not set Secure"
    );
    let csrf_cookie = set_cookies(&headers)
        .into_iter()
        .find(|cookie| cookie.starts_with("loimi_csrf="))
        .unwrap();
    assert!(!csrf_cookie.contains("HttpOnly"), "{csrf_cookie}");
    assert!(csrf_cookie.contains("SameSite=Strict"));
    let session = session_from(&headers).unwrap();
    assert_eq!(session.csrf, value["csrf_token"].as_str().unwrap());
    // The session endpoint reports the current session.
    let (status, _, body) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body["username"], "admin");
    assert_eq!(body["csrf_token"], session.csrf);
    assert_eq!(body["totp_enabled"], false);
    assert_eq!(body["sessions_count"], 1);
    // Bearer has no session-bound CSRF token or expiry.
    let (status, _, body) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Authorization", format!("Bearer {TOKEN}"))],
        None,
    );
    assert_eq!(status, 200);
    assert_eq!(body["username"], "admin");
    assert!(body["csrf_token"].is_null());
    assert!(body["expires_at"].is_null());
    assert_eq!(body["sessions_count"], 1);
    // Logout needs the CSRF header and a same-origin Origin.
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/logout",
        &[h("Cookie", cookie_header(&session))],
        Some("{}"),
    );
    assert_eq!(status, 403);
    assert_eq!(value["kind"], "csrf_failed");
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/logout",
        &[
            h("Cookie", cookie_header(&session)),
            h("X-loimi-CSRF", session.csrf.clone()),
        ],
        Some("{}"),
    );
    assert_eq!(status, 403);
    assert_eq!(value["kind"], "origin_invalid");
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/logout",
        &[
            h("Cookie", cookie_header(&session)),
            h("X-loimi-CSRF", session.csrf.clone()),
            h("Origin", "http://evil.example"),
        ],
        Some("{}"),
    );
    assert_eq!(status, 403);
    assert_eq!(value["kind"], "origin_invalid");
    let (status, headers, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/logout",
        &csrf_headers(&server, &session),
        Some("{}"),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "signed_out");
    let cleared: Vec<String> = set_cookies(&headers)
        .into_iter()
        .filter(|cookie| cookie.contains("Max-Age=0"))
        .collect();
    assert_eq!(cleared.len(), 2, "{headers:?}");
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 401);
    // A cookie session cannot call the break-glass admin endpoints.
    let (_, headers, _) = login(&server, "admin", PASSWORD);
    let session = session_from(&headers).unwrap();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/revoke-sessions",
        &csrf_headers(&server, &session),
        Some("{}"),
    );
    assert_eq!(status, 403);
    assert_eq!(value["kind"], "bearer_required");
    // The Bearer token can call it and revokes the cookie session.
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/revoke-sessions",
        &[h("Authorization", format!("Bearer {TOKEN}"))],
        Some("{}"),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "revoked");
    assert_eq!(value["revoked_sessions"], 1);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 401);
}

#[test]
fn password_change_keeps_current_session_and_revokes_the_rest() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    let (_, headers1, _) = login(&server, "admin", PASSWORD);
    let session1 = session_from(&headers1).unwrap();
    let (_, headers2, _) = login(&server, "admin", PASSWORD);
    let session2 = session_from(&headers2).unwrap();
    // Both sessions are listed and only one is current.
    let (status, _, list) = http(
        &server.address,
        "GET",
        "/api/v1/auth/sessions",
        &[h("Cookie", cookie_header(&session1))],
        None,
    );
    assert_eq!(status, 200);
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{list}");
    assert_eq!(rows.iter().filter(|row| row["current"] == true).count(), 1);
    // A wrong current password is refused without changing anything.
    let body = json!({"current_password": "wrong current password", "new_password": PASSWORD2})
        .to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/password",
        &csrf_headers(&server, &session1),
        Some(&body),
    );
    assert_eq!(status, 401);
    assert_eq!(value["kind"], "invalid_credentials");
    // A weak new password is named and refused.
    let body = json!({"current_password": PASSWORD, "new_password": "short"}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/password",
        &csrf_headers(&server, &session1),
        Some(&body),
    );
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "password_too_short");
    // The current session survives (rotated), the other one is revoked.
    let body = json!({"current_password": PASSWORD, "new_password": PASSWORD2}).to_string();
    let (status, headers, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/password",
        &csrf_headers(&server, &session1),
        Some(&body),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "updated");
    assert_eq!(value["revoked_sessions"], 1);
    let rotated = session_from(&headers).expect("password change rotates the current session");
    assert_ne!(rotated.session, session1.session);
    assert_ne!(rotated.csrf, session1.csrf);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session2))],
        None,
    );
    assert_eq!(status, 401, "the other session must be revoked");
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&rotated))],
        None,
    );
    assert_eq!(status, 200);
    let (status, _, _) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 401, "the old password must stop working");
    let (status, _, _) = login(&server, "admin", PASSWORD2);
    assert_eq!(status, 200);
    // A Bearer password change revokes every session.
    let body = json!({"current_password": PASSWORD2, "new_password": PASSWORD3}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/password",
        &[h("Authorization", format!("Bearer {TOKEN}"))],
        Some(&body),
    );
    assert_eq!(status, 200, "{value}");
    // The rotated session plus the session from the login above.
    assert_eq!(value["revoked_sessions"], 2);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&rotated))],
        None,
    );
    assert_eq!(status, 401);
    // Session revocation by id, invalid request and all.
    let (_, headers, _) = login(&server, "admin", PASSWORD3);
    let session = session_from(&headers).unwrap();
    let bearer = vec![h("Authorization", format!("Bearer {TOKEN}"))];
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/sessions/revoke",
        &bearer,
        Some("{}"),
    );
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "invalid_request");
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/sessions/revoke",
        &bearer,
        Some("{\"id\":\"missing\"}"),
    );
    assert_eq!(status, 404);
    assert_eq!(value["kind"], "session_not_found");
    let (_, _, list) = http(
        &server.address,
        "GET",
        "/api/v1/auth/sessions",
        &bearer,
        None,
    );
    let id = list["sessions"][0]["id"].as_str().unwrap().to_owned();
    let body = json!({"id": id}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/sessions/revoke",
        &bearer,
        Some(&body),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["revoked_sessions"], 1);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 401);
    // Revoking all sessions from a cookie session clears its cookies.
    let (_, headers, _) = login(&server, "admin", PASSWORD3);
    let session = session_from(&headers).unwrap();
    let (status, headers, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/sessions/revoke",
        &csrf_headers(&server, &session),
        Some("{\"all\":true}"),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["revoked_sessions"], 1);
    assert!(
        set_cookies(&headers)
            .iter()
            .any(|cookie| cookie.contains("Max-Age=0"))
    );
}

#[test]
fn totp_setup_confirm_login_replay_recovery_and_disable() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    let (_, headers, _) = login(&server, "admin", PASSWORD);
    let session = session_from(&headers).unwrap();
    // Setup returns a base32 secret and an otpauth URI.
    let (status, _, setup) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/setup",
        &csrf_headers(&server, &session),
        Some("{}"),
    );
    assert_eq!(status, 200, "{setup}");
    let secret = setup["secret"].as_str().unwrap().to_owned();
    assert_eq!(secret.len(), 32);
    assert!(
        secret
            .bytes()
            .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b))
    );
    let uri = setup["otpauth_uri"].as_str().unwrap();
    assert!(
        uri.starts_with("otpauth://totp/loimi:admin?secret="),
        "{uri}"
    );
    assert!(uri.contains("issuer=loimi"));
    assert!(uri.contains("algorithm=SHA1"));
    assert!(uri.contains("digits=6"));
    assert!(uri.contains("period=30"));
    // A code from outside the window is refused.
    let step = totp_step();
    let wrong = totp_code(&secret, step + 5);
    let body = json!({"code": wrong}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/confirm",
        &csrf_headers(&server, &session),
        Some(&body),
    );
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "invalid_totp_code");
    // Confirm with the current code; recovery codes are shown exactly once.
    let code = totp_code(&secret, step);
    let body = json!({"code": code}).to_string();
    let (status, _, confirmed) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/confirm",
        &csrf_headers(&server, &session),
        Some(&body),
    );
    assert_eq!(status, 200, "{confirmed}");
    assert_eq!(confirmed["status"], "enabled");
    let codes: Vec<String> = confirmed["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(codes.len(), 10);
    let mut unique = codes.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 10);
    for code in &codes {
        assert_eq!(code.len(), 14, "{code}");
        assert_eq!(code.matches("-").count(), 2, "{code}");
        assert!(
            code.replace("-", "")
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        );
    }
    // Setup is refused once enabled.
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/setup",
        &csrf_headers(&server, &session),
        Some("{}"),
    );
    assert_eq!(status, 409);
    assert_eq!(value["kind"], "totp_already_enabled");
    // The last accepted step is recorded; the same code cannot be replayed.
    let account = read_state(&server, "account.json");
    let last_step = account["totp"]["last_step"].as_u64().unwrap();
    assert!(
        last_step == step || last_step + 1 == step,
        "{last_step} vs {step}"
    );
    let replay = totp_code(&secret, last_step);
    let (status, _, value) = login_factor(&server, "admin", PASSWORD, Some(&replay), None);
    assert_eq!(status, 401, "{value}");
    assert_eq!(value["kind"], "invalid_credentials");
    // Missing second factor is named and is not counted as a failure.
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["failures"], 1);
    let (status, _, value) = login_factor(&server, "admin", PASSWORD, None, None);
    assert_eq!(status, 401);
    assert_eq!(value["kind"], "totp_required");
    assert_eq!(value["details"]["totp_enabled"], true);
    let state = read_state(&server, "login-state.json");
    assert_eq!(
        state["failures"], 1,
        "totp_required must not count as a failure"
    );
    // The next step is accepted and resets the failure counter.
    let next = totp_code(&secret, last_step + 1);
    let (status, headers, value) = login_factor(&server, "admin", PASSWORD, Some(&next), None);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["totp_enabled"], true);
    let session = session_from(&headers).unwrap();
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["failures"], 0);
    // A recovery code signs in once and then is gone.
    let (status, _, value) = login_factor(&server, "admin", PASSWORD, None, Some(&codes[0]));
    assert_eq!(status, 200, "{value}");
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["failures"], 0);
    let (status, _, value) = login_factor(&server, "admin", PASSWORD, None, Some(&codes[0]));
    assert_eq!(status, 401);
    assert_eq!(value["kind"], "invalid_credentials");
    // Disable needs the password and a fresh code.
    let account = read_state(&server, "account.json");
    let last_step = account["totp"]["last_step"].as_u64().unwrap();
    let now_step = totp_step();
    let body = json!({"password": "wrong password for sure", "code": totp_code(&secret, now_step)})
        .to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/disable",
        &csrf_headers(&server, &session),
        Some(&body),
    );
    assert_eq!(status, 401);
    assert_eq!(value["kind"], "invalid_credentials");
    let body = json!({"password": PASSWORD, "code": totp_code(&secret, now_step + 5)}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/disable",
        &csrf_headers(&server, &session),
        Some(&body),
    );
    assert_eq!(status, 400);
    assert_eq!(value["kind"], "invalid_totp_code");
    let _ = last_step;
    let body = json!({"password": PASSWORD, "code": totp_code(&secret, totp_step())}).to_string();
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/disable",
        &csrf_headers(&server, &session),
        Some(&body),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "disabled");
    let account = read_state(&server, "account.json");
    assert!(account.get("totp").is_none(), "{account}");
    assert_eq!(account["recovery_codes"].as_array().unwrap().len(), 0);
    // Password-only login works again.
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["totp_enabled"], false);
    // And TOTP can be set up again.
    let (status, _, setup) = http(
        &server.address,
        "POST",
        "/api/v1/auth/totp/setup",
        &csrf_headers(&server, &session),
        Some("{}"),
    );
    assert_eq!(status, 200, "{setup}");
    assert_ne!(setup["secret"], secret);
}

#[test]
fn failed_logins_back_off_lock_and_local_reset_unlocks() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    // One live session so the reset has something to invalidate.
    let (status, headers, _) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200);
    let session = session_from(&headers).unwrap();
    // Four failures are plain invalid_credentials.
    for attempt in 1..=4 {
        let (status, _, value) = login(&server, "admin", "wrong password for sure");
        assert_eq!(status, 401, "attempt {attempt}: {value}");
        assert_eq!(value["kind"], "invalid_credentials");
    }
    // The fifth starts exponential backoff (30 seconds) and reports it.
    let (status, headers, value) = login(&server, "admin", "wrong password for sure");
    assert_eq!(status, 429, "{value}");
    assert_eq!(value["kind"], "rate_limited");
    assert_eq!(value["retry_after_seconds"], 30);
    assert_eq!(value["details"]["retry_after_seconds"], 30);
    assert_eq!(header(&headers, "retry-after").as_deref(), Some("30"));
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["failures"], 5);
    assert!(state["backoff_until"].as_i64().unwrap() > 0);
    assert_eq!(state["locked"], false);
    assert_eq!(state["locked_until"], 0);
    // During the window even the correct password is refused.
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 429);
    assert_eq!(value["kind"], "rate_limited");
    assert_eq!(state["failures"], 5);
    // Nineteen failures already recorded: the twentieth locks the account.
    patch_login_state(&server, |state| {
        state["failures"] = json!(19);
        state["backoff_until"] = json!(0);
        state["locked"] = json!(false);
    });
    let (status, headers, value) = login(&server, "admin", "wrong password for sure");
    assert_eq!(status, 429, "{value}");
    assert_eq!(value["kind"], "locked");
    assert_eq!(value["details"]["operator_action"], "reset-password");
    // The lockout is a 15-minute window, not a permanent flag: the remaining
    // time is reported in the body and as Retry-After.
    assert_eq!(value["retry_after_seconds"], 900);
    assert_eq!(value["details"]["retry_after_seconds"], 900);
    assert_eq!(header(&headers, "retry-after").as_deref(), Some("900"));
    let message = value["error"].as_str().unwrap();
    assert!(message.contains("15 minutes"), "{message}");
    assert!(message.contains("loimi admin reset-password"), "{message}");
    assert!(message.contains("--remote"), "{message}");
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["locked"], true);
    assert!(state["locked_until"].as_i64().unwrap() > 0, "{state}");
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 429);
    assert_eq!(value["kind"], "locked");
    // The local break-glass command works without the management API and
    // prints how many sessions will be invalidated before applying.
    let output = server.cli(
        &["admin", "reset-password", "--password-stdin"],
        Some(&format!("{PASSWORD2}\n")),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("1 active session(s)"), "{stderr}");
    assert!(
        !stdout.contains(PASSWORD2) && !stderr.contains(PASSWORD2),
        "{stdout}\n{stderr}"
    );
    let reset: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(reset["status"], "reset");
    assert_eq!(reset["username"], "admin");
    assert_eq!(reset["revoked_sessions"], 1);
    // The old session is gone, the lockout is cleared, the new password works.
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 401);
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["failures"], 0);
    assert_eq!(state["locked"], false);
    let (status, _, value) = login(&server, "admin", PASSWORD2);
    assert_eq!(status, 200, "{value}");
    // The old password is gone.
    let (status, _, _) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 401);
    // A mismatched --username is refused before anything changes.
    let output = server.cli(
        &[
            "admin",
            "reset-password",
            "--password-stdin",
            "--username",
            "other",
        ],
        Some(&format!("{PASSWORD3}\n")),
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "username_mismatch");
    let (status, _, _) = login(&server, "admin", PASSWORD2);
    assert_eq!(status, 200, "a refused reset must not change the password");
    // Without a terminal or --password-stdin the command refuses cleanly.
    let output = server.cli(&["admin", "reset-password"], None);
    assert_eq!(output.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "password_input");
    assert!(!String::from_utf8_lossy(&output.stdout).contains(PASSWORD3));
}

#[test]
fn expired_lockout_and_legacy_state_let_the_admin_back_in() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    // A record whose lockout window has already passed reads as unlocked: the
    // missing/expired window must not keep the sole administrator out forever.
    patch_login_state(&server, |state| {
        state["schema_version"] = json!(1);
        state["failures"] = json!(20);
        state["locked"] = json!(true);
        state["locked_until"] = json!(0);
        state["backoff_until"] = json!(0);
    });
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["status"], "authenticated");
    // A successful sign-in clears the counter and normalises the record.
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["schema_version"], 2);
    assert_eq!(state["failures"], 0);
    assert_eq!(state["locked"], false);
    assert_eq!(state["locked_until"], 0);
    // A state file written by the older permanent-lockout code has no
    // `locked_until` field at all; it must still parse and read as expired.
    let legacy = json!({
        "schema_version": 1,
        "failures": 20,
        "locked": true,
        "backoff_until": 0,
        "last_failure_at": 0,
    });
    write_login_state(&server, &legacy);
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
}

#[test]
fn corrupt_login_state_fails_closed_but_break_glass_reset_recovers() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    std::fs::write(server.state_dir.join("login-state.json"), b"{not json").unwrap();
    // An unreadable counter must never silently reset: ordinary login fails
    // closed with the storage stage instead of admitting a wrong password or
    // granting a fresh budget of attempts.
    for _ in 0..2 {
        let (status, _, value) = login(&server, "admin", PASSWORD);
        assert_eq!(status, 500, "{value}");
        assert_eq!(value["stage"], "auth_storage");
        assert!(
            value["error"].as_str().unwrap().contains("unreadable"),
            "{value}"
        );
    }
    // The break-glass command replaces the record, so the operator can still
    // recover without editing files by hand; the new password then signs in.
    let output = server.cli(
        &["admin", "reset-password", "--password-stdin"],
        Some(&format!("{PASSWORD2}\n")),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let (status, _, value) = login(&server, "admin", PASSWORD2);
    assert_eq!(status, 200, "{value}");
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["schema_version"], 2);
    assert_eq!(state["failures"], 0);
    assert_eq!(state["locked"], false);
}

#[test]
fn admin_unlock_clears_a_lockout_without_touching_password_or_sessions() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    let (_, headers, _) = login(&server, "admin", PASSWORD);
    let session = session_from(&headers).unwrap();
    let future = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 900;
    patch_login_state(&server, |state| {
        state["failures"] = json!(20);
        state["locked"] = json!(true);
        state["locked_until"] = json!(future);
        state["backoff_until"] = json!(0);
    });
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 429);
    assert_eq!(value["kind"], "locked");
    // The unlock endpoint is Bearer-only: a session cookie is refused and an
    // unauthenticated request is a plain 401.
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/unlock",
        &csrf_headers(&server, &session),
        Some("{}"),
    );
    assert_eq!(status, 403, "{value}");
    assert_eq!(value["kind"], "bearer_required");
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/unlock",
        &[],
        Some("{}"),
    );
    assert_eq!(status, 401, "{value}");
    // A mismatched username changes nothing and is a named 404.
    let bearer = vec![h("Authorization", format!("Bearer {TOKEN}"))];
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/unlock",
        &bearer,
        Some("{\"username\":\"other\"}"),
    );
    assert_eq!(status, 404, "{value}");
    assert_eq!(value["kind"], "username_mismatch");
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["locked"], true);
    // The unlock clears the counter and the window; password and live sessions
    // are untouched.
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/unlock",
        &bearer,
        Some("{}"),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["status"], "unlocked");
    assert_eq!(value["username"], "admin");
    assert_eq!(value["cleared"], true);
    let state = read_state(&server, "login-state.json");
    assert_eq!(state["failures"], 0);
    assert_eq!(state["locked"], false);
    assert_eq!(state["locked_until"], 0);
    assert_eq!(state["backoff_until"], 0);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 200, "unlock must not revoke existing sessions");
    let (status, _, value) = login(&server, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    // A second unlock on a clean record succeeds and reports nothing was cleared.
    let (status, _, value) = http(
        &server.address,
        "POST",
        "/api/v1/admin/unlock",
        &bearer,
        Some("{}"),
    );
    assert_eq!(status, 200, "{value}");
    assert_eq!(value["cleared"], false);
}

#[test]
fn local_admin_commands_work_offline_and_rotate_the_token() {
    let lifecycle = lock_lifecycle();
    let address = free_address();
    let dir = tempfile::tempdir().unwrap();
    let state_dir = dir.path().join("management");
    let config = dir.path().join("loimi.kdl");
    std::fs::write(
        &config,
        config_text(&address, &state_dir, &dir.path().join("network-state.toml")),
    )
    .unwrap();
    // No server is running: reset-bootstrap edits local state only.
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .env("LOIMI_CONFIG", &config)
        .args(["admin", "reset-bootstrap"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let created: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(created["status"], "created");
    let url = created["bootstrap_url"].as_str().unwrap();
    assert!(
        url.starts_with(&format!("http://{address}/bootstrap?t=")),
        "{url}"
    );
    let token = created["token"].as_str().unwrap().to_owned();
    assert_eq!(token.len(), 32);
    assert!(url.ends_with(&token));
    assert_eq!(mode(&state_dir), 0o700);
    let bootstrap_file = state_dir.join("bootstrap.json");
    assert_eq!(mode(&bootstrap_file), 0o600);
    let stored = std::fs::read_to_string(&bootstrap_file).unwrap();
    assert!(!stored.contains(&token));
    assert!(stored.contains(&sha256_hex(token.as_bytes())));
    // Starting the server reuses that token and does not rotate it.
    let (child, log) = spawn_process(&config, dir.path());
    let mut server = Server {
        child,
        address,
        dir,
        config,
        state_dir,
        log,
        _lifecycle: lifecycle,
    };
    wait_ready(&mut server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    assert_eq!(std::fs::read_to_string(&bootstrap_file).unwrap(), stored);
    // With an account present, reset-bootstrap is refused and points at reset-password.
    let output = server.cli(&["admin", "reset-bootstrap"], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "already_configured");
    assert!(
        error["error"].as_str().unwrap().contains("reset-password"),
        "{error}"
    );
    // Local revoke-sessions invalidates every live session.
    let (_, headers1, _) = login(&server, "admin", PASSWORD);
    let session1 = session_from(&headers1).unwrap();
    let (_, headers2, _) = login(&server, "admin", PASSWORD);
    let session2 = session_from(&headers2).unwrap();
    let output = server.cli(&["admin", "revoke-sessions"], None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let revoked: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(revoked["status"], "revoked");
    assert_eq!(revoked["revoked_sessions"], 2);
    for session in [&session1, &session2] {
        let (status, _, _) = http(
            &server.address,
            "GET",
            "/api/v1/auth/session",
            &[h("Cookie", cookie_header(session))],
            None,
        );
        assert_eq!(status, 401);
    }
}

#[test]
fn remote_admin_commands_use_bearer_and_report_named_errors() {
    let server = start_server();
    let token = bootstrap_token(&server);
    let (status, _, value) = bootstrap(&server, &token, "admin", PASSWORD);
    assert_eq!(status, 200, "{value}");
    let (_, headers, _) = login(&server, "admin", PASSWORD);
    let session = session_from(&headers).unwrap();
    // --remote without --server derives the URL from the configuration.
    let output = server.cli(&["admin", "revoke-sessions", "--remote"], None);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let revoked: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(revoked["status"], "revoked");
    assert_eq!(revoked["revoked_sessions"], 1);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 401);
    // Remote reset-password reads the password from stdin, never argv.
    let (_, headers, _) = login(&server, "admin", PASSWORD);
    let session = session_from(&headers).unwrap();
    let output = server.cli(
        &["admin", "reset-password", "--remote", "--password-stdin"],
        Some(&format!("{PASSWORD2}\n")),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        !stdout.contains(PASSWORD2) && !stderr.contains(PASSWORD2),
        "{stdout}\n{stderr}"
    );
    let reset: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(reset["status"], "reset");
    assert_eq!(reset["revoked_sessions"], 1);
    let (status, _, _) = http(
        &server.address,
        "GET",
        "/api/v1/auth/session",
        &[h("Cookie", cookie_header(&session))],
        None,
    );
    assert_eq!(status, 401);
    let (status, _, value) = login(&server, "admin", PASSWORD2);
    assert_eq!(status, 200, "{value}");
    // Remote reset-bootstrap with an account present is a named 409.
    let output = server.cli(&["admin", "reset-bootstrap", "--remote"], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["kind"], "already_configured");
    assert_eq!(error["stage"], "auth_admin");
    // A wrong management token is reported as an authentication failure.
    let wrong_config = server.dir.path().join("wrong.kdl");
    std::fs::write(
        &wrong_config,
        config_text(
            &server.address,
            &server.state_dir,
            &server.dir.path().join("network-state.toml"),
        )
        .replace(TOKEN, "ffffffffffffffffffffffffffffffff"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .env("LOIMI_CONFIG", &wrong_config)
        .args([
            "admin",
            "revoke-sessions",
            "--remote",
            "--server",
            &format!("http://{}", server.address),
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["stage"], "authentication");
    assert_eq!(error["kind"], "unauthorized");
    // Plaintext HTTP to a non-loopback host is refused before any connection.
    let output = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .env("LOIMI_CONFIG", &server.config)
        .args([
            "admin",
            "revoke-sessions",
            "--remote",
            "--server",
            "http://192.0.2.1:8787",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["stage"], "client_target");
}
