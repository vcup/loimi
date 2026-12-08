use serde_json::{Value, json};

const USAGE: &str = "loimi-bpf-probe plan --interface NAME\n\
loimi-bpf-probe inspect --object PATH [--expect-sha256 HEX]\n\
loimi-bpf-probe run --interface NAME --object PATH [--duration-ms N] [--min-packets N] [--traffic-target IP] [--traffic-netns NAME]";

pub fn run(
    arguments: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<Option<Value>, String> {
    let mut arguments = arguments.into_iter();
    let command = arguments.next().and_then(|value| value.into_string().ok());
    let mut interface = None;
    let mut object = None;
    let mut expect_sha256 = None;
    let mut traffic_target = None;
    let mut traffic_netns = None;
    let mut duration_ms = 1_000u64;
    let mut min_packets = 10u64;
    while let Some(flag) = arguments.next() {
        let flag = flag.into_string().map_err(|_| {
            argument_error(command.as_deref(), "arguments must be UTF-8".to_owned())
        })?;
        let value = arguments.next().ok_or_else(|| {
            argument_error(command.as_deref(), format!("missing value for {flag}"))
        })?;
        let value = value.into_string().map_err(|_| {
            argument_error(
                command.as_deref(),
                "argument values must be UTF-8".to_owned(),
            )
        })?;
        match flag.as_str() {
            "--interface" => interface = Some(value),
            "--object" => object = Some(value),
            "--expect-sha256" => expect_sha256 = Some(value),
            "--traffic-target" => traffic_target = Some(value),
            "--traffic-netns" => traffic_netns = Some(value),
            "--duration-ms" => {
                duration_ms = value.parse().map_err(|_| {
                    argument_error(command.as_deref(), "invalid --duration-ms".to_owned())
                })?
            }
            "--min-packets" => {
                min_packets = value.parse().map_err(|_| {
                    argument_error(command.as_deref(), "invalid --min-packets".to_owned())
                })?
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
            let interface = required(interface, "--interface")?;
            validate_interface(&interface)?;
            Ok(Some(plan(interface)))
        }
        Some("inspect") => {
            let object = required(object, "--object")?;
            let report = crate::inspect::inspect(&object, expect_sha256.as_deref())
                .map_err(|error| failure("inspect", error))?;
            Ok(Some(report))
        }
        Some("run") => {
            let interface = required(interface, "--interface").map_err(run_argument_failure)?;
            let object = required(object, "--object").map_err(run_argument_failure)?;
            validate_interface(&interface).map_err(run_argument_failure)?;
            if duration_ms == 0 || duration_ms > 60_000 || min_packets == 0 {
                return Err(run_argument_failure(
                    "--duration-ms must be 1..=60000 and --min-packets must be positive".to_owned(),
                ));
            }
            if traffic_netns.is_some() && traffic_target.is_none() {
                return Err(run_argument_failure(
                    "--traffic-netns requires --traffic-target".to_owned(),
                ));
            }
            let report = crate::runner::run(
                &interface,
                &object,
                duration_ms,
                min_packets,
                traffic_target.as_deref(),
                traffic_netns.as_deref(),
            )
            .map_err(|error| match serde_json::from_str::<Value>(&error) {
                Ok(report) => report.to_string(),
                Err(_) => failure("run", error),
            })?;
            if report["status"] == "failed" {
                return Err(report.to_string());
            }
            Ok(Some(report))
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
        || interface.contains('/')
        || interface == "."
        || interface == ".."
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
        "schema_version": 2,
        "command": "plan",
        "status": "planned",
        "interface": interface,
        "attach": {"direction": "ingress", "backend": "tcx", "minimum_kernel": "6.6"},
        "program": "probe_ingress",
        "maps": ["PKT_COUNT"],
        "toolchain": {
            "aya": "0.16.0", "aya_ebpf": "0.3.0", "bpf_linker": "0.13.0",
            "target": "bpfel-unknown-none", "btf": true
        },
        "defaults": {"duration_ms": 1000, "min_packets": 10, "post_detach_ms": 250},
        "lifecycle": ["load", "attach", "wait_and_count", "detach", "post_detach_check"]
    })
}

fn argument_error(command: Option<&str>, error: String) -> String {
    if command == Some("run") {
        run_argument_failure(error)
    } else {
        error
    }
}

fn failure(stage: &str, error: impl std::fmt::Display) -> String {
    json!({"schema_version": 2, "status": "failed", "stage": stage, "error": error.to_string()})
        .to_string()
}

fn run_argument_failure(error: String) -> String {
    let mut report: Value = serde_json::from_str(&error).unwrap_or_else(|_| {
        json!({
            "schema_version": 2, "status": "failed", "stage": "arguments", "error": error
        })
    });
    report["schema_version"] = json!(2);
    report["loaded"] = json!(false);
    report["attached"] = json!(false);
    report["detached"] = json!(true);
    report["program_info"] = json!(null);
    report["post_detach_checked"] = json!(false);
    report["post_detach_delta"] = json!(null);
    report["post_detach_traffic"] = json!(false);
    report["post_detach_target"] = json!(null);
    report["post_detach_exit_code"] = json!(null);
    report["post_detach_netns"] = json!(null);
    report.to_string()
}
