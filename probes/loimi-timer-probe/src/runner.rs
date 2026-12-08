//! Owned TCX + bpf_timer lifecycle: uninitialised, arm, grow, cancel, detach.

use std::{
    ffi::CString,
    time::{Duration, Instant, UNIX_EPOCH},
};

use aya::{
    Ebpf, EbpfLoader, VerifierLogLevel,
    maps::{Array, IterableMap, Map, MapData, MapType},
    programs::{
        NetworkInterface, ProgramError, ProgramInfo, SchedClassifier, TcAttach, TcAttachType,
        links::LinkOrder,
    },
};
use serde_json::{Value, json};

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TimerValue {
    pub timer_opaque: [u64; 2],
    pub ticks: u64,
}

// SAFETY: repr(C) matches the eBPF BTF value { bpf_timer(16 bytes), u64(8 bytes) };
// all fields are plain integers with no padding or invalid bit patterns.
unsafe impl aya::Pod for TimerValue {}

pub struct RunOptions<'a> {
    pub interface: &'a str,
    pub object: &'a str,
    pub interval_ms: u64,
    pub wait_ms: u64,
    pub freeze_ms: u64,
    pub fail_after_arm: bool,
    pub traffic_target: Option<&'a str>,
    pub traffic_netns: Option<&'a str>,
    pub expect_sha256: Option<&'a str>,
}

pub fn run(options: RunOptions<'_>) -> Result<Value, String> {
    let RunOptions {
        interface,
        object,
        interval_ms,
        wait_ms,
        freeze_ms,
        fail_after_arm,
        traffic_target,
        traffic_netns,
        expect_sha256,
    } = options;
    let mut report = base_report(interface, object, traffic_target, traffic_netns);
    let bytes = std::fs::read(object).map_err(|error| {
        fail(
            &mut report,
            "inspect",
            format!("cannot read {object}: {error}"),
        )
    })?;
    let inspection = crate::inspect::inspect_bytes(&bytes, object, expect_sha256)
        .map_err(|error| fail(&mut report, "inspect", error))?;
    report["object_sha256"] = inspection["object"]["sha256"].clone();
    report["object_bytes"] = inspection["object"]["bytes"].clone();
    let ticks_offset = inspection["maps"][0]["ticks_offset"]
        .as_u64()
        .ok_or_else(|| fail(&mut report, "inspect", "inspection omitted ticks_offset"))?;
    require_root(&mut report)?;

    let mut bpf = EbpfLoader::new()
        .verifier_log_level(VerifierLogLevel::STATS)
        .load(&bytes)
        .map_err(|error| fail(&mut report, "load", error))?;
    report["loaded"] = json!(true);
    let timer_id =
        map_id(&mut bpf, "TIMER_VALUE").map_err(|error| fail(&mut report, "maps", error))?;
    let control_id =
        map_id(&mut bpf, "CONTROL").map_err(|error| fail(&mut report, "maps", error))?;
    let mut timer = Array::<_, TimerValue>::try_from(
        bpf.take_map("TIMER_VALUE")
            .ok_or_else(|| fail(&mut report, "maps", "missing TIMER_VALUE"))?,
    )
    .map_err(|error| fail(&mut report, "maps", format!("invalid TIMER_VALUE: {error}")))?;
    let mut control = Array::<_, u32>::try_from(
        bpf.take_map("CONTROL")
            .ok_or_else(|| fail(&mut report, "maps", "missing CONTROL"))?,
    )
    .map_err(|error| fail(&mut report, "maps", format!("invalid CONTROL: {error}")))?;
    let timer_info = timer
        .map()
        .info()
        .map_err(|error| fail(&mut report, "maps", error))?;
    let control_info = control
        .map()
        .info()
        .map_err(|error| fail(&mut report, "maps", error))?;
    let timer_type = timer_info
        .map_type()
        .map_err(|error| fail(&mut report, "maps", error))?;
    let control_type = control_info
        .map_type()
        .map_err(|error| fail(&mut report, "maps", error))?;
    if timer_id == control_id
        || timer_type != MapType::Array
        || control_type != MapType::Array
        || timer_info.key_size() != 4
        || timer_info.value_size() != 24
        || timer_info.max_entries() != 1
        || control_info.key_size() != 4
        || control_info.value_size() != 4
        || control_info.max_entries() != 1
    {
        return Err(fail(
            &mut report,
            "maps",
            "kernel map geometry does not match inspected BTF",
        ));
    }
    control
        .set(0, &3u32, 0)
        .map_err(|error| fail(&mut report, "control", error))?;
    report["maps"] = json!({"timer_id": timer_id, "control_id": control_id,
        "timer_value_size": timer_info.value_size(), "ticks_offset": ticks_offset,
        "timer_type": format!("{timer_type:?}"), "control_type": format!("{control_type:?}")});

    let link_id = {
        let program: &mut SchedClassifier = bpf
            .program_mut("timer_gate")
            .ok_or_else(|| fail(&mut report, "program", "missing timer_gate"))?
            .try_into()
            .map_err(|error| fail(&mut report, "program", error))?;
        program
            .load()
            .map_err(|error| fail_program_load(&mut report, error))?;
        let info = program
            .info()
            .map_err(|error| fail(&mut report, "program_info", error))?;
        report["program_info"] =
            program_info_json(&info).map_err(|error| fail(&mut report, "program_info", error))?;
        let name = CString::new(interface).map_err(|error| fail(&mut report, "attach", error))?;
        let link_id = program
            .attach(
                NetworkInterface::Name(name.as_c_str()),
                TcAttach::Tcx {
                    attach_type: TcAttachType::Ingress,
                    order: LinkOrder::default(),
                },
            )
            .map_err(|error| fail(&mut report, "attach", error))?;
        report["link_id"] = json!(format!("{link_id:?}"));
        link_id
    };
    report["attached"] = json!(true);
    report["detached"] = json!(false);
    report["stage"] = json!("uninitialised");
    let link = {
        let program: &mut SchedClassifier = bpf
            .program_mut("timer_gate")
            .ok_or_else(|| fail(&mut report, "program", "missing timer_gate"))?
            .try_into()
            .map_err(|error| fail(&mut report, "program", error))?;
        match program.take_link(link_id) {
            Ok(link) => link,
            Err(error) => return Err(fail(&mut report, "attach", error)),
        }
    };

    let lifecycle_options = LifecycleOptions {
        interface,
        traffic_target,
        traffic_netns,
        interval_ms,
        wait_ms,
        freeze_ms,
        fail_after_arm,
    };
    let observation = observe_lifecycle(&mut report, &mut timer, &mut control, lifecycle_options);
    if observation.is_err()
        && !failure_cleanup(&mut report, &timer, &mut control, lifecycle_options)
    {
        return Err(fail(
            &mut report,
            "failure_cleanup",
            "timer cancellation could not be acknowledged; detach refused",
        ));
    }
    use aya::programs::links::Link as _;
    let detach = link.detach();
    match detach {
        Ok(()) => mark_detached(&mut report),
        Err(error) => {
            if let Err(original) = observation {
                report["observation_error"] = json!(original.message);
            }
            return Err(fail(&mut report, "detach", error));
        }
    }
    if let Err(error) = observation {
        return Err(fail(&mut report, error.stage, error.message));
    }

    report["stage"] = json!("post_detach_check");
    let post_traffic = traffic_pulse(interface, traffic_target, traffic_netns, 100)
        .map_err(|error| fail(&mut report, "post_detach_traffic", error))?;
    let after =
        read_ticks(&timer).map_err(|error| fail(&mut report, "post_detach_counter", error))?;
    let before = report["rearm"]["freeze_after"].as_u64().unwrap_or(0);
    let delta = after.saturating_sub(before);
    report["post_detach"] = json!({"before": before, "after": after, "delta": delta,
        "traffic": post_traffic});
    report["post_detach_checked"] = json!(true);
    if delta != 0 {
        return Err(fail(
            &mut report,
            "post_detach",
            format!("timer grew after detach by {delta}"),
        ));
    }
    report["status"] = json!("passed");
    report["stage"] = json!("complete");
    Ok(report)
}

struct ObserveError {
    stage: &'static str,
    message: String,
}

impl ObserveError {
    fn new(stage: &'static str, error: impl std::fmt::Display) -> Self {
        Self {
            stage,
            message: error.to_string(),
        }
    }
}

#[derive(Clone, Copy)]
struct LifecycleOptions<'a> {
    interface: &'a str,
    traffic_target: Option<&'a str>,
    traffic_netns: Option<&'a str>,
    interval_ms: u64,
    wait_ms: u64,
    freeze_ms: u64,
    fail_after_arm: bool,
}

fn observe_lifecycle(
    report: &mut Value,
    timer: &mut Array<MapData, TimerValue>,
    control: &mut Array<MapData, u32>,
    options: LifecycleOptions<'_>,
) -> Result<(), ObserveError> {
    let LifecycleOptions {
        interface,
        traffic_target: target,
        traffic_netns: netns,
        interval_ms,
        wait_ms,
        freeze_ms,
        fail_after_arm,
    } = options;
    let initial = read_ticks(timer).map_err(|error| ObserveError::new("uninitialised", error))?;
    std::thread::sleep(Duration::from_millis(wait_ms));
    let uninitialised =
        read_ticks(timer).map_err(|error| ObserveError::new("uninitialised", error))?;
    report["uninitialised"] = json!({"before": initial, "after": uninitialised,
        "delta": uninitialised.saturating_sub(initial)});
    report["uninitialised_checked"] = json!(true);
    if initial != 0 || uninitialised != 0 {
        return Err(ObserveError::new(
            "uninitialised",
            "timer ticked before arm",
        ));
    }

    report["stage"] = json!("start");
    control
        .set(0, &1u32, 0)
        .map_err(|error| ObserveError::new("start_control", error))?;
    let start_traffic = traffic_pulse(interface, target, netns, 100)
        .map_err(|error| ObserveError::new("start_traffic", error))?;
    let edge = wait_for_control(control, 2, wait_ms)
        .map_err(|error| ObserveError::new("start_edge", error))?;
    let edge_ticks = wait_for_ticks(timer, 1, wait_ms)
        .map_err(|error| ObserveError::new("start_ticks", error))?;
    report["start"] = json!({"control": edge, "ticks": edge_ticks,
        "traffic": start_traffic, "interval_ms": interval_ms});
    report["start_checked"] = json!(true);
    if fail_after_arm {
        return Err(ObserveError::new(
            "injected_failure",
            "injected failure after arm",
        ));
    }

    report["stage"] = json!("growth");
    let growth_before =
        read_ticks(timer).map_err(|error| ObserveError::new("growth_counter", error))?;
    let growth_started = Instant::now();
    std::thread::sleep(Duration::from_millis(wait_ms));
    let growth_after =
        read_ticks(timer).map_err(|error| ObserveError::new("growth_counter", error))?;
    let elapsed_ms = growth_started.elapsed().as_millis();
    let growth = growth_after.saturating_sub(growth_before);
    let (expected, lower, upper) = growth_bounds(elapsed_ms, interval_ms);
    report["growth"] = json!({"before": growth_before, "after": growth_after,
        "delta": growth, "elapsed_ms": elapsed_ms,
        "expected_ticks": expected, "lower_bound": lower, "upper_bound": upper,
        "traffic_generated": false});
    report["growth_checked"] = json!(true);
    if !growth_within_bounds(growth, elapsed_ms, interval_ms) {
        return Err(ObserveError::new(
            "growth_threshold",
            format!("timer grew by {growth}; expected [{lower}, {upper}] from {elapsed_ms}ms"),
        ));
    }
    report["timer_semantics"] = json!({
        "start": "oneshot; callback self-rearms", "cancel": "not pause; arm reinstalls callback",
        "detach": "detach itself does not stop the timer; this probe explicitly cancels first",
        "init": "one-shot; later EBUSY expected"
    });

    report["stage"] = json!("stop");
    control
        .set(0, &0u32, 0)
        .map_err(|error| ObserveError::new("stop_control", error))?;
    let stop_traffic = traffic_pulse(interface, target, netns, 100)
        .map_err(|error| ObserveError::new("stop_traffic", error))?;
    wait_for_control(control, 3, wait_ms).map_err(|error| ObserveError::new("stop_ack", error))?;
    let stopped = read_ticks(timer).map_err(|error| ObserveError::new("freeze_counter", error))?;
    let freeze_wait_ms = freeze_ms.max(800);
    std::thread::sleep(Duration::from_millis(freeze_wait_ms));
    let frozen = read_ticks(timer).map_err(|error| ObserveError::new("freeze_counter", error))?;
    let freeze_delta = frozen.saturating_sub(stopped);
    report["stop"] = json!({"control": 0, "ticks": stopped, "traffic": stop_traffic});
    report["freeze"] = json!({"before": stopped, "after": frozen, "delta": freeze_delta,
        "observed_ms": freeze_wait_ms});
    report["freeze_checked"] = json!(true);
    if freeze_delta != 0 {
        return Err(ObserveError::new(
            "freeze_threshold",
            format!("timer grew by {freeze_delta} after cancel"),
        ));
    }

    report["stage"] = json!("rearm_start");
    control
        .set(0, &1u32, 0)
        .map_err(|error| ObserveError::new("rearm_control", error))?;
    let rearm_traffic = traffic_pulse(interface, target, netns, 100)
        .map_err(|error| ObserveError::new("rearm_traffic", error))?;
    wait_for_control(control, 2, wait_ms)
        .map_err(|error| ObserveError::new("rearm_edge", error))?;
    wait_for_ticks(timer, frozen.saturating_add(1), wait_ms)
        .map_err(|error| ObserveError::new("rearm_ticks", error))?;
    let rearm_before =
        read_ticks(timer).map_err(|error| ObserveError::new("rearm_counter", error))?;
    let rearm_started = Instant::now();
    std::thread::sleep(Duration::from_millis(wait_ms));
    let rearm_after =
        read_ticks(timer).map_err(|error| ObserveError::new("rearm_counter", error))?;
    let rearm_elapsed_ms = rearm_started.elapsed().as_millis();
    let rearm_growth = rearm_after.saturating_sub(rearm_before);
    let (rearm_expected, rearm_lower, rearm_upper) = growth_bounds(rearm_elapsed_ms, interval_ms);
    if !growth_within_bounds(rearm_growth, rearm_elapsed_ms, interval_ms) {
        return Err(ObserveError::new(
            "rearm_growth_threshold",
            format!(
                "re-armed timer grew by {rearm_growth}; expected [{rearm_lower}, {rearm_upper}]"
            ),
        ));
    }

    report["stage"] = json!("rearm_stop");
    control
        .set(0, &0u32, 0)
        .map_err(|error| ObserveError::new("rearm_stop_control", error))?;
    let rearm_stop_traffic = traffic_pulse(interface, target, netns, 100)
        .map_err(|error| ObserveError::new("rearm_stop_traffic", error))?;
    wait_for_control(control, 3, wait_ms)
        .map_err(|error| ObserveError::new("rearm_stop_ack", error))?;
    let rearm_stopped =
        read_ticks(timer).map_err(|error| ObserveError::new("rearm_freeze_counter", error))?;
    std::thread::sleep(Duration::from_millis(freeze_wait_ms));
    let rearm_frozen =
        read_ticks(timer).map_err(|error| ObserveError::new("rearm_freeze_counter", error))?;
    let rearm_freeze_delta = rearm_frozen.saturating_sub(rearm_stopped);
    report["rearm"] = json!({"before": rearm_before, "after": rearm_after,
        "growth_delta": rearm_growth, "elapsed_ms": rearm_elapsed_ms,
        "expected_ticks": rearm_expected, "lower_bound": rearm_lower, "upper_bound": rearm_upper,
        "freeze_before": rearm_stopped, "freeze_after": rearm_frozen,
        "freeze_delta": rearm_freeze_delta, "freeze_ms": freeze_wait_ms,
        "traffic": rearm_traffic, "stop_traffic": rearm_stop_traffic});
    report["rearm_checked"] = json!(true);
    if rearm_freeze_delta != 0 {
        return Err(ObserveError::new(
            "rearm_freeze_threshold",
            format!("re-armed timer grew by {rearm_freeze_delta} after second cancel"),
        ));
    }
    Ok(())
}

fn failure_cleanup(
    report: &mut Value,
    timer: &Array<MapData, TimerValue>,
    control: &mut Array<MapData, u32>,
    options: LifecycleOptions<'_>,
) -> bool {
    let mut errors = Vec::new();
    let mut traffic = Value::Null;
    let mut stop_acknowledged = false;
    let mut control_after = Value::Null;
    let mut delta = None;
    let mut observed_ms = 0u64;

    if let Err(error) = control.set(0, &0u32, 0) {
        errors.push(format!("CONTROL=0 failed: {error}"));
    } else {
        match traffic_pulse(
            options.interface,
            options.traffic_target,
            options.traffic_netns,
            100,
        ) {
            Ok(value) => {
                traffic = value;
                match wait_for_control(control, 3, options.wait_ms) {
                    Ok(value) => {
                        stop_acknowledged = true;
                        control_after = json!(value);
                    }
                    Err(error) => errors.push(format!("stop acknowledgement failed: {error}")),
                }
            }
            Err(error) => errors.push(format!("cleanup control traffic failed: {error}")),
        }
    }

    // A freeze interval is meaningful only after a real packet consumed the
    // stop request and the classifier acknowledged cancel with CONTROL=3.
    if stop_acknowledged {
        let before = read_ticks(timer);
        observed_ms = options.freeze_ms.max(800);
        std::thread::sleep(Duration::from_millis(observed_ms));
        let after = read_ticks(timer);
        match (before, after) {
            (Ok(before), Ok(after)) => {
                let observed = after.saturating_sub(before);
                delta = Some(observed);
                if observed != 0 {
                    errors.push(format!("timer grew by {observed} during failure cleanup"));
                }
            }
            (before, after) => {
                if let Err(error) = before {
                    errors.push(format!("cleanup counter before failed: {error}"));
                }
                if let Err(error) = after {
                    errors.push(format!("cleanup counter after failed: {error}"));
                }
            }
        }
    }

    let checked = stop_acknowledged && delta == Some(0) && errors.is_empty();
    report["failure_cleanup"] = json!({"control": 0, "control_after": control_after,
        "stop_acknowledged": stop_acknowledged, "traffic": traffic,
        "observed_ms": observed_ms, "delta": delta, "checked": checked,
        "errors": errors});
    checked
}

fn growth_bounds(elapsed_ms: u128, interval_ms: u64) -> (f64, f64, f64) {
    let expected = elapsed_ms as f64 / interval_ms as f64;
    (expected, expected * 0.5, expected * 1.5 + 2.0)
}

fn growth_within_bounds(growth: u64, elapsed_ms: u128, interval_ms: u64) -> bool {
    let (_, lower, upper) = growth_bounds(elapsed_ms, interval_ms);
    let growth = growth as f64;
    growth >= lower && growth <= upper
}

fn read_ticks(timer: &Array<MapData, TimerValue>) -> Result<u64, String> {
    Ok(timer.get(&0, 0).map_err(|error| error.to_string())?.ticks)
}

fn wait_for_control(
    control: &Array<MapData, u32>,
    expected: u32,
    timeout_ms: u64,
) -> Result<u32, String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let value = control.get(&0, 0).map_err(|error| error.to_string())?;
        if value == expected {
            return Ok(value);
        }
        if Instant::now() >= deadline {
            return Err(format!("CONTROL remained {value}, expected {expected}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_ticks(
    timer: &Array<MapData, TimerValue>,
    expected: u64,
    timeout_ms: u64,
) -> Result<u64, String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let ticks = read_ticks(timer)?;
        if ticks >= expected {
            return Ok(ticks);
        }
        if Instant::now() >= deadline {
            return Err(format!("ticks remained {ticks}, expected >= {expected}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn traffic_pulse(
    interface: &str,
    target: Option<&str>,
    netns: Option<&str>,
    duration_ms: u64,
) -> Result<Value, String> {
    let Some(target) = target else {
        return Err("--traffic-target is required to generate real TC control packets".to_owned());
    };
    let count = (duration_ms / 20 + 2).to_string();
    let mut command = if let Some(namespace) = netns {
        let mut command = std::process::Command::new("/usr/bin/ip");
        command.args(["netns", "exec", namespace, "/usr/bin/ping"]);
        command
    } else {
        let mut command = std::process::Command::new("ping");
        command.args(["-4", "-n", "-I", interface]);
        command
    };
    let output = command
        .args(["-c", &count, "-i", "0.02", "-W", "1", target])
        .output()
        .map_err(|error| format!("start ping {target}: {error}"))?;
    let detail = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let exit_code = output.status.code().unwrap_or(255);
    if exit_code != 0 {
        return Err(format!(
            "ping {target} failed ({exit_code}): {}",
            detail.trim()
        ));
    }
    Ok(json!({"generated": true, "target": target, "netns": netns,
        "exit_code": exit_code, "requested_packets": count.parse::<u64>().unwrap_or(0)}))
}

fn map_id(bpf: &mut Ebpf, name: &str) -> Result<u32, String> {
    match bpf.map_mut(name).ok_or_else(|| format!("missing {name}"))? {
        Map::Array(data) => data
            .info()
            .map(|info| info.id())
            .map_err(|error| error.to_string()),
        other => Err(format!("{name} has unexpected map type: {other:?}")),
    }
}

fn program_info_json(info: &ProgramInfo) -> Result<Value, String> {
    let loaded_at = info
        .loaded_at()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Ok(
        json!({"id": info.id(), "tag": format!("{:016x}", info.tag()),
        "verified_instruction_count": info.verified_instruction_count(),
        "size_translated": info.size_translated(), "size_jitted": info.size_jitted(),
        "loaded_at": loaded_at.map(|time| json!({"secs": time.as_secs(), "nanos": time.subsec_nanos()})),
        "btf_id": info.btf_id(),
        "map_ids": info.map_ids().map_err(|error| format!("program map_ids: {error}"))?}),
    )
}

pub(crate) fn base_report(
    interface: &str,
    object: &str,
    target: Option<&str>,
    netns: Option<&str>,
) -> Value {
    json!({"schema_version": 1, "status": "running", "interface": interface, "object": object,
        "object_sha256": null, "object_bytes": null,
        "loaded": false, "attached": false, "detached": true,
        "start_checked": false, "uninitialised_checked": false, "growth_checked": false,
        "freeze_checked": false, "rearm_checked": false, "post_detach_checked": false,
        "failure_cleanup": null, "traffic_target": target, "traffic_netns": netns,
        "maps": null, "program_info": null, "link_id": null})
}

fn mark_detached(report: &mut Value) {
    report["attached"] = json!(false);
    report["detached"] = json!(true);
}

fn require_root(report: &mut Value) -> Result<(), String> {
    let status = std::fs::read_to_string("/proc/self/status")
        .map_err(|error| fail(report, "privilege", error))?;
    let uid = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|line| line.split_whitespace().next());
    if uid != Some("0") {
        return Err(fail(
            report,
            "privilege",
            "run requires root (CAP_BPF and CAP_NET_ADMIN)",
        ));
    }
    let capabilities = status
        .lines()
        .find_map(|line| line.strip_prefix("CapEff:"))
        .and_then(|value| u64::from_str_radix(value.trim(), 16).ok())
        .ok_or_else(|| fail(report, "privilege", "cannot read CapEff"))?;
    if capabilities & (1 << 12) == 0 || capabilities & (1 << 39) == 0 {
        return Err(fail(
            report,
            "privilege",
            "root lacks CAP_BPF or CAP_NET_ADMIN",
        ));
    }
    Ok(())
}

fn fail_program_load(report: &mut Value, error: ProgramError) -> String {
    if let ProgramError::LoadError { verifier_log, .. } = &error {
        report["verifier_log"] = json!(verifier_log.to_string());
    }
    fail(report, "load", error)
}

pub(crate) fn fail(report: &mut Value, stage: &str, error: impl std::fmt::Display) -> String {
    report["status"] = json!("failed");
    report["stage"] = json!(stage);
    report["error"] = json!(error.to_string());
    report.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_value_abi_is_24_bytes_with_ticks_at_16() {
        let value = TimerValue {
            timer_opaque: [0; 2],
            ticks: 7,
        };
        assert_eq!(size_of::<TimerValue>(), 24);
        assert_eq!(value.ticks, 7);
        let bytes =
            unsafe { core::slice::from_raw_parts((&value as *const TimerValue).cast::<u8>(), 24) };
        assert_eq!(&bytes[16..24], &7u64.to_ne_bytes());
    }

    #[test]
    fn growth_bounds_use_actual_elapsed_time() {
        let (expected, lower, upper) = growth_bounds(503, 10);
        assert!((expected - 50.3).abs() < f64::EPSILON);
        assert!((lower - 25.15).abs() < 1e-9);
        assert!((upper - 77.45).abs() < 1e-9);
        assert!(growth_within_bounds(50, 503, 10));
        assert!(!growth_within_bounds(5, 503, 10));
        assert!(!growth_within_bounds(100, 503, 10));
    }

    #[test]
    fn failure_keeps_lifecycle_schema_until_detach_succeeds() {
        let mut report = base_report("loimi0", "timer.o", None, None);
        report["loaded"] = json!(true);
        report["attached"] = json!(true);
        report["detached"] = json!(false);
        let failed: Value =
            serde_json::from_str(&fail(&mut report, "freeze_threshold", "grew")).unwrap();
        for key in [
            "schema_version",
            "interface",
            "object",
            "loaded",
            "attached",
            "detached",
            "start_checked",
            "uninitialised_checked",
            "growth_checked",
            "freeze_checked",
            "post_detach_checked",
            "maps",
            "program_info",
            "link_id",
        ] {
            assert!(failed.get(key).is_some(), "missing {key}");
        }
        assert_eq!(failed["detached"], false);
        mark_detached(&mut report);
        assert_eq!(report["attached"], false);
        assert_eq!(report["detached"], true);
        assert_eq!(report["status"], "failed");
    }
}
