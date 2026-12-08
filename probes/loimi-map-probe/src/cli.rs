use serde_json::{Value, json};

const USAGE: &str = "loimi-map-probe plan --interface NAME\n\
loimi-map-probe inspect --object PATH [--expect-sha256 HEX]\n\
loimi-map-probe run --interface NAME --object PATH [--expect-sha256 HEX] [--duration-ms N] [--min-packets N] [--traffic-target IP] [--traffic-netns NAME]";

pub fn run(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Value, String> {
    let mut arguments = arguments.into_iter();
    let command = arguments.next().and_then(|value| value.into_string().ok());
    let mut interface = None;
    let mut object = None;
    let mut expect_sha256 = None;
    let mut traffic_target = None;
    let mut traffic_netns = None;
    let mut duration_ms = 500u64;
    let mut min_packets = 2u64;
    let mut non_plan_flags = Vec::new();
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
        if flag != "--interface" {
            non_plan_flags.push(flag.clone());
        }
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
            let object = required(object, "--object")?;
            crate::inspect::inspect(&object, expect_sha256.as_deref())
                .map_err(|error| failure("inspect", error))
        }
        Some("run") => {
            let interface = required(interface, "--interface").map_err(run_argument_failure)?;
            let object = required(object, "--object").map_err(run_argument_failure)?;
            validate_interface(&interface).map_err(run_argument_failure)?;
            if !(1..=60_000).contains(&duration_ms) || min_packets == 0 {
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
                expect_sha256.as_deref(),
            )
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
        "schema_version": 1, "command": "plan", "status": "planned", "interface": interface,
        "program": "map_probe_ingress", "maps": ["SLOT_COUNTER", "ACTIVE_SLOT"],
        "map_in_map": {"outer": "SLOT_COUNTER", "slots": 2,
            "inner_type": "percpu_array_u64_1", "active": "ACTIVE_SLOT"},
        "attach": {"direction": "ingress", "backend": "tcx"},
        "toolchain": {"aya": "=0.16.0", "aya_ebpf": "=0.3.0",
            "bpf_linker": "0.13.0", "target": "bpfel-unknown-none", "btf": true},
        "defaults": {"duration_ms": 500, "min_packets": 2},
        "lifecycle": ["load", "create_inner_maps", "install_slots", "attach", "slot0_observe",
            "switch_slot1", "slot1_observe", "detach", "post_detach_check"]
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
