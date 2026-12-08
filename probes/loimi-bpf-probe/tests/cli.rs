use std::process::Command;

fn probe(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_loimi-bpf-probe"))
        .args(arguments)
        .output()
        .expect("probe process starts")
}

#[test]
fn plan_is_structured_json_at_the_public_cli() {
    let output = probe(&["plan", "--interface", "loimi0"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema_version"], 2);
    assert_eq!(report["status"], "planned");
    assert_eq!(report["interface"], "loimi0");
    assert_eq!(report["attach"]["backend"], "tcx");
    assert_eq!(report["toolchain"]["aya"], "0.16.0");
}

#[test]
fn invalid_run_arguments_fail_closed_before_loading() {
    let output = probe(&[
        "run",
        "--interface",
        "loimi0",
        "--object",
        "unused",
        "--duration-ms",
        "0",
    ]);
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "failed");
    assert_eq!(report["stage"], "arguments");
    assert_eq!(report["loaded"], false);
    assert_eq!(report["attached"], false);
    assert_eq!(report["detached"], true);
    assert_eq!(report["program_info"], serde_json::Value::Null);
    assert_eq!(report["post_detach_checked"], false);
}
