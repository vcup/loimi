use serde_json::{Value, json};

const USAGE: &str = "loimi-timer-probe plan --interface NAME\n\
loimi-timer-probe inspect --object PATH [--expect-sha256 HEX]\n\
loimi-timer-probe run --interface NAME --object PATH [--interval-ms 10] [--wait-ms N] [--freeze-ms N] [--traffic-target IP] [--traffic-netns NAME] [--expect-sha256 HEX] [--fail-after-arm 1]";

pub fn run(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Value, String> {
    let mut arguments = arguments.into_iter();
    let command = arguments.next().and_then(|value| value.into_string().ok());
    let mut interface = None;
    let mut object = None;
    let mut expect_sha256 = None;
    let mut traffic_target = None;
    let mut traffic_netns = None;
    let mut interval_ms = 10u64;
    let mut wait_ms = 500u64;
    let mut freeze_ms = 800u64;
    let mut fail_after_arm = false;
    let mut non_plan_flags = Vec::new();
    let mut non_inspect_flags = Vec::new();
    while let Some(flag) = arguments.next() {
        let flag = flag.into_string().map_err(|_| {
            argument_error(command.as_deref(), "arguments must be UTF-8".to_owned())
        })?;
        let value = arguments
            .next()
            .ok_or_else(|| argument_error(command.as_deref(), format!("missing value for {flag}")))?
            .into_string()
            .map_err(|_| {
                argument_error(
                    command.as_deref(),
                    "argument values must be UTF-8".to_owned(),
                )
            })?;
        if flag != "--interface" {
            non_plan_flags.push(flag.clone());
        }
        if !matches!(flag.as_str(), "--object" | "--expect-sha256") {
            non_inspect_flags.push(flag.clone());
        }
        match flag.as_str() {
            "--interface" => interface = Some(value),
            "--object" => object = Some(value),
            "--expect-sha256" => expect_sha256 = Some(value),
            "--traffic-target" => traffic_target = Some(value),
            "--traffic-netns" => traffic_netns = Some(value),
            "--interval-ms" => {
                interval_ms = value.parse().map_err(|_| {
                    argument_error(command.as_deref(), "invalid --interval-ms".to_owned())
                })?;
            }
            "--wait-ms" => {
                wait_ms = value.parse().map_err(|_| {
                    argument_error(command.as_deref(), "invalid --wait-ms".to_owned())
                })?;
            }
            "--freeze-ms" => {
                freeze_ms = value.parse().map_err(|_| {
                    argument_error(command.as_deref(), "invalid --freeze-ms".to_owned())
                })?;
            }
            "--fail-after-arm" => {
                fail_after_arm = match value.as_str() {
                    "1" => true,
                    "0" => false,
                    _ => {
                        return Err(argument_error(
                            command.as_deref(),
                            "--fail-after-arm must be 0 or 1".to_owned(),
                        ));
                    }
                };
            }
            _ => {
                return Err(argument_error(
                    command.as_deref(),
                    format!("unknown argument {flag}\n{USAGE}"),
                ));
            }
        }
    }
    match command.as_deref() {
        Some("plan") => {
            if !non_plan_flags.is_empty() {
                return Err(failure(
                    "arguments",
                    format!(
                        "plan only accepts --interface; rejected {}",
                        non_plan_flags.join(", ")
                    ),
                ));
            }
            let interface = required(interface, "--interface")?;
            validate_interface(&interface)?;
            Ok(plan(interface))
        }
        Some("inspect") => {
            if !non_inspect_flags.is_empty() {
                return Err(failure(
                    "inspect",
                    format!(
                        "inspect only accepts --object and --expect-sha256; rejected {}",
                        non_inspect_flags.join(", ")
                    ),
                ));
            }
            let object = required(object, "--object")?;
            crate::inspect::inspect(&object, expect_sha256.as_deref())
                .map_err(|error| failure("inspect", error))
        }
        Some("run") => {
            let interface = required(interface, "--interface").map_err(run_argument_failure)?;
            let object = required(object, "--object").map_err(run_argument_failure)?;
            validate_interface(&interface).map_err(run_argument_failure)?;
            if interval_ms != 10 {
                return Err(run_argument_failure(
                    "--interval-ms is fixed at 10 by the eBPF object".to_owned(),
                ));
            }
            if !(1..=60_000).contains(&wait_ms) || !(1..=60_000).contains(&freeze_ms) {
                return Err(run_argument_failure(
                    "--wait-ms and --freeze-ms must be 1..=60000".to_owned(),
                ));
            }
            if traffic_netns.is_some() && traffic_target.is_none() {
                return Err(run_argument_failure(
                    "--traffic-netns requires --traffic-target".to_owned(),
                ));
            }
            let report = crate::runner::run(crate::runner::RunOptions {
                interface: &interface,
                object: &object,
                interval_ms,
                wait_ms,
                freeze_ms,
                fail_after_arm,
                traffic_target: traffic_target.as_deref(),
                traffic_netns: traffic_netns.as_deref(),
                expect_sha256: expect_sha256.as_deref(),
            })
            .map_err(|error| match serde_json::from_str::<Value>(&error) {
                Ok(report) => report.to_string(),
                Err(_) => {
                    let mut report = crate::runner::base_report(
                        &interface,
                        &object,
                        traffic_target.as_deref(),
                        traffic_netns.as_deref(),
                    );
                    crate::runner::fail(&mut report, "run", error)
                }
            })?;
            if report["status"] == "failed" {
                return Err(report.to_string());
            }
            Ok(report)
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn required(value: Option<String>, flag: &str) -> Result<String, String> {
    value.ok_or_else(|| format!("missing required argument {flag}"))
}

fn validate_interface(interface: &str) -> Result<(), String> {
    if interface.is_empty()
        || interface.len() > 15
        || interface.contains(['/', '\0', ' '])
        || matches!(interface, "." | "..")
    {
        return Err(failure(
            "arguments",
            "--interface must be a non-empty Linux interface name (at most 15 bytes)",
        ));
    }
    Ok(())
}

fn plan(interface: String) -> Value {
    json!({
        "schema_version": 1, "command": "plan", "status": "planned", "interface": interface,
        "program": "timer_gate", "maps": ["TIMER_VALUE", "CONTROL"],
        "timer_value": {"key_size": 4, "value_size": 24, "max_entries": 1,
            "timer_offset": 0, "timer_size": 16, "ticks_offset": 16,
            "ticks_type": "u64", "ticks_size": 8},
        "control": {"stop": 0, "arm": 1, "armed": 2, "stopped": 3},
        "attach": {"direction": "ingress", "backend": "tcx"},
        "toolchain": {"aya": "=0.16.0", "aya_ebpf": "=0.3.0",
            "bpf_linker": "0.13.0", "target": "bpfel-unknown-none", "btf": true},
        "defaults": {"interval_ms": 10, "wait_ms": 500, "freeze_ms": 800},
        "lifecycle": ["load", "attach", "uninitialised", "start", "growth", "program_info",
            "stop", "freeze", "rearm_start", "rearm_growth", "rearm_stop", "rearm_freeze",
            "failure_cleanup_on_error", "detach", "post_detach_check"]
    })
}

fn failure(stage: &str, error: impl std::fmt::Display) -> String {
    json!({"schema_version": 1, "status": "failed", "stage": stage, "error": error.to_string()})
        .to_string()
}

fn argument_error(command: Option<&str>, error: String) -> String {
    if command == Some("run") {
        run_argument_failure(error)
    } else {
        error
    }
}

fn run_argument_failure(error: String) -> String {
    let mut report = crate::runner::base_report("", "", None, None);
    crate::runner::fail(&mut report, "arguments", error)
}
