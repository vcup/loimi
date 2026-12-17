//! Administrator workflows through the installed command surface, without a running gateway.
use serde_json::Value;
use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Output},
};

fn run(dir: &Path, args: &[&str]) -> Output {
    // A script may have more input queued, even when the next line looks like consent.
    let (input, mut writer) = io::pipe().unwrap();
    writer.write_all(b"yes\n").unwrap();
    drop(writer);
    let out = Command::new(env!("CARGO_BIN_EXE_loimi"))
        .env_clear()
        .current_dir(dir)
        .args(args)
        .stdin(input.try_clone().unwrap())
        .output()
        .unwrap();
    assert_eq!(
        io::read_to_string(input).unwrap(),
        "yes\n",
        "{args:?} read stdin"
    );
    out
}

fn ok(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "{args:?}: {out:?}"
    );
    String::from_utf8(out.stdout).unwrap()
}

fn json(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&ok(dir, args)).unwrap()
}

fn error(dir: &Path, args: &[&str], code: i32) -> String {
    let out = run(dir, args);
    assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
    assert!(out.stdout.is_empty(), "{args:?}: {out:?}");
    String::from_utf8(out.stderr).unwrap()
}

fn gateway() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("state")).unwrap();
    fs::write(
        dir.path().join("loimi.kdl"),
        r#"schema 1
management {
    listen "127.0.0.1:8443"
    token "0123456789abcdef0123456789abcdef"
}
dns { upstream "192.0.2.1:53"; }
network { state-path "state/network.toml"; }
"#,
    )
    .unwrap();
    dir
}

#[test]
fn quota_add_is_idempotent_and_never_overwrites_an_existing_policy() {
    let temp = gateway();
    let dir = temp.path();
    let add = ["quota", "add", "sim", "42", "--soft", "80", "--hard", "100"];
    assert_eq!(json(dir, &add)["changed"], true);
    assert_eq!(json(dir, &add)["changed"], false);

    let conflict = ["quota", "add", "sim", "42", "--soft", "80", "--hard", "500"];
    let failure: Value = serde_json::from_str(&error(dir, &conflict, 1)).unwrap();
    assert_eq!(failure["stage"], "quota");

    let state = dir.join("state/governance");
    let list = json(
        dir,
        &[
            "-c",
            "missing.kdl",
            "quota",
            "list",
            "--state-dir",
            state.to_str().unwrap(),
        ],
    );
    let row = &list["rows"][0];
    assert_eq!(row["scope"], "sim");
    assert_eq!(row["id"], 42);
    assert_eq!(row["hard"], 100);
    assert_eq!(row["action"], "unobserved");
    let text = ok(dir, &["quota", "list", "-o", "text"]);
    assert!(text.contains("42") && text.contains("unobserved"), "{text}");
}

#[test]
fn maintenance_requires_explicit_consent_before_recording_a_result() {
    let temp = gateway();
    let dir = temp.path();
    let state = dir.join("state/governance");
    let request = json(
        dir,
        &["maintenance", "request", "101", "--cost-cents", "200"],
    );
    let window = &request["windows"][0];
    assert_eq!(window["line"], 101);
    assert_eq!(window["cost_cents"], 200);
    assert_eq!(request["execution"], "external_manual");
    let id = window["id"].as_u64().unwrap().to_string();

    let usage = error(dir, &["maintenance", "confirm", &id], 2);
    assert!(usage.contains("--yes"), "{usage}");
    let complete = [
        "maintenance",
        "complete",
        &id,
        "success",
        "--address",
        "unchanged",
    ];
    let refused: Value = serde_json::from_str(&error(dir, &complete, 1)).unwrap();
    assert_eq!(refused["stage"], "maintenance");
    let status = ok(
        dir,
        &[
            "-c",
            "missing.kdl",
            "maintenance",
            "--state-dir",
            state.to_str().unwrap(),
            "status",
            "-o",
            "text",
        ],
    );
    assert!(
        status.contains("101") && status.contains("requested"),
        "{status}"
    );

    let confirmed = json(dir, &["maintenance", "confirm", &id, "--yes"]);
    assert_eq!(confirmed["windows"][0]["phase"], "confirmed");
    let result = json(dir, &complete);
    assert_eq!(result["windows"][0]["phase"], "succeeded");
    assert_eq!(result["windows"][0]["address"], "unchanged");
    let status = json(dir, &["maintenance", "status"]);
    assert_eq!(status["windows"][0], result["windows"][0]);
}

#[test]
fn cancelling_a_request_releases_the_line_without_confirmation() {
    let temp = gateway();
    let dir = temp.path();
    let request = ["maintenance", "request", "101", "--cost-cents", "0"];
    let window = &json(dir, &request)["windows"][0];
    let id = window["id"].as_u64().unwrap().to_string();
    let busy: Value = serde_json::from_str(&error(dir, &request, 1)).unwrap();
    assert_eq!(busy["stage"], "maintenance");
    let cancelled = json(dir, &["maintenance", "cancel", &id]);
    assert_eq!(cancelled["windows"][0]["phase"], "cancelled");
    let next = json(dir, &request);
    assert_ne!(next["windows"][0]["id"], window["id"]);
}

#[test]
fn collect_establishes_a_baseline_visible_to_show_exposure_and_reconcile() {
    let temp = gateway();
    let dir = temp.path();
    for scope in ["sim", "outlet", "group"] {
        json(
            dir,
            &["quota", "add", scope, "1", "--soft", "80", "--hard", "100"],
        );
    }

    // Only read loopback counters. A baseline charges no prior traffic.
    let sample = json(
        dir,
        &[
            "quota",
            "collect",
            "lo",
            "--sim",
            "1",
            "--outlet",
            "1",
            "--group",
            "1",
            "--expected-generation",
            "1",
        ],
    );
    assert_eq!(sample["effective_bytes"], 100);
    let at = sample["at"].as_i64().unwrap().to_string();
    let report = json(dir, &["quota", "show", "sim", "1", "--at", &at]);
    assert_eq!(report["coverage_gap"], true);
    assert_eq!(report["up"], 0);
    assert_eq!(report["down"], 0);
    let start = report["period_start"].as_i64().unwrap().to_string();
    let bill = json(
        dir,
        &[
            "quota",
            "reconcile",
            "1",
            "--period-start",
            &start,
            "--at",
            &at,
            "--billed-bytes",
            "120",
        ],
    );
    assert_eq!(bill["difference_bytes"], 120);
    assert_eq!(bill["carrier_at_limit"], true);
    assert_eq!(bill["local_at_limit"], false);
    let risk = json(
        dir,
        &[
            "quota",
            "exposure",
            "group",
            "1",
            "--rate-bps",
            "8000000",
            "--reaction-seconds",
            "2",
        ],
    );
    assert_eq!(risk.get("overshoot_bound"), Some(&Value::Null));
    assert_eq!(risk["hard"], 100);
}

#[test]
fn private_directory_failures_never_fall_back_to_a_different_ledger() {
    use std::os::unix::fs::PermissionsExt;

    let temp = gateway();
    let dir = temp.path();
    let unsafe_dir = dir.join("shared");
    fs::create_dir(&unsafe_dir).unwrap();
    fs::set_permissions(&unsafe_dir, fs::Permissions::from_mode(0o755)).unwrap();
    let args = ["quota", "list", "--state-dir", unsafe_dir.to_str().unwrap()];
    let failure: Value = serde_json::from_str(&error(dir, &args, 1)).unwrap();
    assert_eq!(failure["stage"], "governance_state");
}
