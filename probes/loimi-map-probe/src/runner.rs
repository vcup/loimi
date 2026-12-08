use std::{
    ffi::CString,
    time::{Duration, UNIX_EPOCH},
};

use aya::{
    Ebpf, EbpfLoader, VerifierLogLevel,
    maps::{
        Array, ArrayOfMaps, IterableMap, Map, MapData, MapInfo, MapType, PerCpuArray, PerCpuValues,
    },
    programs::{
        NetworkInterface, ProgramError, ProgramInfo, SchedClassifier, TcAttach, TcAttachType,
        links::LinkOrder,
    },
    util::nr_cpus,
};
use serde_json::{Value, json};

type Outer = ArrayOfMaps<MapData, PerCpuArray<MapData, u64>>;
type Inner = PerCpuArray<MapData, u64>;

pub fn run(
    interface: &str,
    object: &str,
    duration_ms: u64,
    min_packets: u64,
    traffic_target: Option<&str>,
    traffic_netns: Option<&str>,
    expect_sha256: Option<&str>,
) -> Result<Value, String> {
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
    require_root(&mut report)?;

    let mut bpf = EbpfLoader::new()
        .verifier_log_level(VerifierLogLevel::STATS)
        .load(&bytes)
        .map_err(|error| fail(&mut report, "load", error))?;
    report["loaded"] = json!(true);
    let outer_id =
        map_id(&mut bpf, "SLOT_COUNTER").map_err(|error| fail(&mut report, "maps", error))?;
    let active_id =
        map_id(&mut bpf, "ACTIVE_SLOT").map_err(|error| fail(&mut report, "maps", error))?;
    let mut outer = Outer::try_from(
        bpf.take_map("SLOT_COUNTER")
            .ok_or_else(|| fail(&mut report, "maps", "missing SLOT_COUNTER map"))?,
    )
    .map_err(|error| {
        fail(
            &mut report,
            "maps",
            format!("invalid SLOT_COUNTER: {error}"),
        )
    })?;
    let mut active = Array::<_, u32>::try_from(
        bpf.take_map("ACTIVE_SLOT")
            .ok_or_else(|| fail(&mut report, "maps", "missing ACTIVE_SLOT map"))?,
    )
    .map_err(|error| fail(&mut report, "maps", format!("invalid ACTIVE_SLOT: {error}")))?;
    active
        .set(0, &0u32, 0)
        .map_err(|error| fail(&mut report, "active_slot", error))?;

    let cpu_count = nr_cpus()
        .map_err(|(_, error)| fail(&mut report, "inner_maps", error))?
        .get() as usize;
    let (inner0, slot0_info) =
        create_inner(cpu_count, "slot0").map_err(|error| fail(&mut report, "inner_maps", error))?;
    let (inner1, slot1_info) =
        create_inner(cpu_count, "slot1").map_err(|error| fail(&mut report, "inner_maps", error))?;
    let slot0_id = slot0_info.id();
    let slot1_id = slot1_info.id();
    if slot0_id == slot1_id
        || slot0_id == outer_id
        || slot1_id == outer_id
        || slot0_id == active_id
        || slot1_id == active_id
    {
        return Err(fail(
            &mut report,
            "inner_maps",
            "inner maps must have distinct kernel IDs",
        ));
    }
    outer
        .set(0, &inner0, 0)
        .map_err(|error| fail(&mut report, "install_slots", format!("slot0: {error}")))?;
    outer
        .set(1, &inner1, 0)
        .map_err(|error| fail(&mut report, "install_slots", format!("slot1: {error}")))?;
    let installed0 = outer
        .get(&0, 0)
        .map_err(|error| fail(&mut report, "install_slots", format!("get slot0: {error}")))?;
    let installed1 = outer
        .get(&1, 0)
        .map_err(|error| fail(&mut report, "install_slots", format!("get slot1: {error}")))?;
    let installed0_info = IterableMap::map(&installed0).info().map_err(|error| {
        fail(
            &mut report,
            "install_slots",
            format!("slot0 installed info: {error}"),
        )
    })?;
    let installed1_info = IterableMap::map(&installed1).info().map_err(|error| {
        fail(
            &mut report,
            "install_slots",
            format!("slot1 installed info: {error}"),
        )
    })?;
    if installed0_info.id() != slot0_id || installed1_info.id() != slot1_id {
        return Err(fail(
            &mut report,
            "install_slots",
            "outer slots do not reference the created inner maps",
        ));
    }
    let installed0_total = installed0
        .get(&0, 0)
        .map_err(|error| {
            fail(
                &mut report,
                "install_slots",
                format!("slot0 initial value: {error}"),
            )
        })?
        .iter()
        .sum::<u64>();
    let installed1_total = installed1
        .get(&0, 0)
        .map_err(|error| {
            fail(
                &mut report,
                "install_slots",
                format!("slot1 initial value: {error}"),
            )
        })?
        .iter()
        .sum::<u64>();
    drop(installed0);
    drop(installed1);
    if installed0_total != 0 || installed1_total != 0 {
        return Err(fail(
            &mut report,
            "install_slots",
            "new inner maps must start at zero",
        ));
    }
    report["maps"] = json!({"outer_id": outer_id, "active_id": active_id,
        "slot0_id": slot0_id, "slot1_id": slot1_id, "cpu_count": cpu_count,
        "distinct_inner_ids": slot0_id != slot1_id, "installed_slots_checked": true,
        "slot0_type": format!("{:?}", slot0_info.map_type().map_err(|error| fail(&mut report, "inner_maps", error))?),
        "slot1_type": format!("{:?}", slot1_info.map_type().map_err(|error| fail(&mut report, "inner_maps", error))?),
        "inner_template_checked": true});
    report["counting_notes"] = json!({
        "first_phase_extra_packet": "The first cross-veth ping can add one ARP packet, so observed ingress packets may exceed requested ping packets by one.",
        "program_map_ids_third": "The third ProgramInfo map ID is the .rodata.cst4 constant-data map, not a generation counter."
    });

    let link_id = {
        let program: &mut SchedClassifier = bpf
            .program_mut("map_probe_ingress")
            .ok_or_else(|| fail(&mut report, "program", "missing map_probe_ingress"))?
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
    report["stage"] = json!("slot0_observe");
    let link = {
        let program: &mut SchedClassifier = bpf
            .program_mut("map_probe_ingress")
            .ok_or_else(|| fail(&mut report, "program", "missing map_probe_ingress"))?
            .try_into()
            .map_err(|error| fail(&mut report, "program", error))?;
        program
            .take_link(link_id)
            .map_err(|error| fail(&mut report, "attach", error))?
    };

    let traffic = traffic_target.map(|target| (target, traffic_netns));
    let observation = observe_generations(
        &mut report,
        &mut outer,
        &mut active,
        interface,
        duration_ms,
        min_packets,
        traffic,
    );
    use aya::programs::links::Link as _;
    match link.detach() {
        Ok(()) => mark_detached(&mut report, Ok::<(), ProgramError>(())),
        Err(error) => return Err(fail(&mut report, "detach", error)),
    }
    apply_observation_result(&mut report, observation)?;

    report["stage"] = json!("post_detach_check");
    let post_traffic = traffic_pulse(interface, traffic_target, traffic_netns, duration_ms)
        .map_err(|error| fail(&mut report, "post_detach_traffic", error))?;
    report["post_detach_traffic"] = json!(post_traffic);
    let (post0, post1) =
        read_slots(&mut outer).map_err(|error| fail(&mut report, "post_detach_counter", error))?;
    let detach0 = report["slot1_observe"]["slot0"].as_u64().unwrap_or(0);
    let detach1 = report["slot1_observe"]["slot1"].as_u64().unwrap_or(0);
    let delta0 = post0.saturating_sub(detach0);
    let delta1 = post1.saturating_sub(detach1);
    report["post_detach_checked"] = json!(true);
    report["post_detach"] =
        json!({"slot0": post0, "slot1": post1, "slot0_delta": delta0, "slot1_delta": delta1});
    if delta0 != 0 || delta1 != 0 {
        return Err(fail(
            &mut report,
            "post_detach",
            format!("counters changed after detach: slot0={delta0}, slot1={delta1}"),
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

fn apply_observation_result(
    report: &mut Value,
    result: Result<(), ObserveError>,
) -> Result<(), String> {
    match result {
        Ok(()) => Ok(()),
        Err(error) => Err(fail(report, error.stage, error.message)),
    }
}

fn observe_generations(
    report: &mut Value,
    outer: &mut Outer,
    active: &mut Array<MapData, u32>,
    interface: &str,
    duration_ms: u64,
    min_packets: u64,
    traffic: Option<(&str, Option<&str>)>,
) -> Result<(), ObserveError> {
    let (traffic_target, traffic_netns) = match traffic {
        Some((target, netns)) => (Some(target), netns),
        None => (None, None),
    };
    let (before0, before1) =
        read_slots(outer).map_err(|error| ObserveError::new("counter_before", error))?;
    let traffic0 = traffic_pulse(interface, traffic_target, traffic_netns, duration_ms)
        .map_err(|error| ObserveError::new("slot0_traffic", error))?;
    let (after0, after1) =
        read_slots(outer).map_err(|error| ObserveError::new("slot0_counter", error))?;
    let delta0 = after0.saturating_sub(before0);
    let delta1 = after1.saturating_sub(before1);
    report["slot0_observe"] = json!({"before": before0, "after": after0, "delta": delta0,
        "slot1_before": before1, "slot1_after": after1, "slot1_delta": delta1, "traffic": traffic0});
    report["slot0_checked"] = json!(true);
    if delta0 < min_packets || delta1 != 0 {
        return Err(ObserveError::new(
            "slot0_threshold",
            format!(
                "slot0 grew by {delta0} (expected >= {min_packets}); inactive slot1 grew by {delta1}"
            ),
        ));
    }
    active
        .set(0, &1u32, 0)
        .map_err(|error| ObserveError::new("switch_slot1", error))?;
    report["stage"] = json!("slot1_observe");
    let traffic1 = traffic_pulse(interface, traffic_target, traffic_netns, duration_ms)
        .map_err(|error| ObserveError::new("slot1_traffic", error))?;
    let (switched0, switched1) =
        read_slots(outer).map_err(|error| ObserveError::new("slot1_counter", error))?;
    let frozen0 = switched0.saturating_sub(after0);
    let growth1 = switched1.saturating_sub(after1);
    report["slot1_observe"] = json!({"slot0": switched0, "slot1": switched1,
        "slot0_delta": frozen0, "slot1_delta": growth1, "traffic": traffic1});
    report["slot1_checked"] = json!(true);
    if frozen0 != 0 || growth1 < min_packets {
        return Err(ObserveError::new(
            "slot1_threshold",
            format!(
                "old slot0 changed by {frozen0}; new slot1 grew by {growth1} (expected >= {min_packets})"
            ),
        ));
    }
    Ok(())
}

fn create_inner(cpu_count: usize, label: &str) -> Result<(Inner, MapInfo), String> {
    let mut inner = Inner::create(1, 0).map_err(|error| format!("create {label}: {error}"))?;
    let zeros = PerCpuValues::try_from(vec![0u64; cpu_count])
        .map_err(|error| format!("{label} CPU values: {error}"))?;
    inner
        .set(0, zeros, 0)
        .map_err(|error| format!("initialize {label}: {error}"))?;
    let info = IterableMap::map(&inner)
        .info()
        .map_err(|error| format!("{label} info: {error}"))?;
    let map_type = info
        .map_type()
        .map_err(|error| format!("{label} type: {error}"))?;
    if map_type != MapType::PerCpuArray
        || info.key_size() != 4
        || info.value_size() != 8
        || info.max_entries() != 1
    {
        return Err(format!(
            "{label} does not match the BTF PerCpuArray<u64,1> template: type={map_type:?}, key={}, value={}, entries={}",
            info.key_size(),
            info.value_size(),
            info.max_entries()
        ));
    }
    Ok((inner, info))
}

fn read_slots(outer: &mut Outer) -> Result<(u64, u64), String> {
    let total = |slot| -> Result<u64, String> {
        let inner = outer
            .get(&slot, 0)
            .map_err(|error| format!("read slot{slot}: {error}"))?;
        let values = inner
            .get(&0, 0)
            .map_err(|error| format!("read slot{slot} value: {error}"))?;
        let cpus = nr_cpus()
            .map_err(|(_, error)| format!("CPU count: {error}"))?
            .get() as usize;
        if values.len() != cpus {
            return Err(format!(
                "slot{slot} has {} CPUs, expected {cpus}",
                values.len()
            ));
        }
        Ok(values.iter().sum())
    };
    Ok((total(0)?, total(1)?))
}

fn traffic_pulse(
    interface: &str,
    target: Option<&str>,
    netns: Option<&str>,
    duration_ms: u64,
) -> Result<Value, String> {
    let Some(target) = target else {
        std::thread::sleep(Duration::from_millis(duration_ms));
        return Ok(json!({"generated": false, "external_traffic_required": true}));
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
    match bpf
        .map_mut(name)
        .ok_or_else(|| format!("missing {name} map"))?
    {
        Map::ArrayOfMaps(data) | Map::Array(data) => data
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
        "slot0_checked": false, "slot1_checked": false, "post_detach_checked": false,
        "traffic_target": target, "traffic_netns": netns,
        "maps": null, "program_info": null, "link_id": null, "counting_notes": null})
}

fn mark_detached(report: &mut Value, result: Result<(), impl std::fmt::Display>) {
    if result.is_ok() {
        report["attached"] = json!(false);
        report["detached"] = json!(true);
    }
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
    fn failure_keeps_lifecycle_schema_until_detach_succeeds() {
        let mut report = base_report("loimi0", "probe.o", None, None);
        report["loaded"] = json!(true);
        report["attached"] = json!(true);
        report["detached"] = json!(false);
        let error = fail(&mut report, "slot0_threshold", "no packets");
        let failed: Value = serde_json::from_str(&error).unwrap();
        for key in [
            "schema_version",
            "status",
            "stage",
            "error",
            "interface",
            "object",
            "loaded",
            "attached",
            "detached",
            "slot0_checked",
            "slot1_checked",
            "post_detach_checked",
            "traffic_target",
            "traffic_netns",
        ] {
            assert!(failed.get(key).is_some(), "missing {key}");
        }
        assert_eq!(failed["attached"], true);
        assert_eq!(failed["detached"], false);
        mark_detached(&mut report, Ok::<(), &str>(()));
        assert_eq!(report["attached"], false);
        assert_eq!(report["detached"], true);
        assert_eq!(report["status"], "failed");
    }

    #[test]
    fn observation_failure_is_serialized_after_successful_detach() {
        let mut report = base_report("loimi0", "probe.o", None, None);
        report["loaded"] = json!(true);
        report["attached"] = json!(true);
        report["detached"] = json!(false);
        mark_detached(&mut report, Ok::<(), &str>(()));
        let error = apply_observation_result(
            &mut report,
            Err(ObserveError::new("slot0_threshold", "no packets")),
        )
        .unwrap_err();
        let failed: Value = serde_json::from_str(&error).unwrap();
        assert_eq!(failed["attached"], false);
        assert_eq!(failed["detached"], true);
        assert_eq!(failed["stage"], "slot0_threshold");
    }

    #[test]
    fn detach_failure_never_claims_detached() {
        let mut report = base_report("loimi0", "probe.o", None, None);
        report["attached"] = json!(true);
        report["detached"] = json!(false);
        mark_detached(&mut report, Err::<(), _>("detach failed"));
        assert_eq!(report["attached"], true);
        assert_eq!(report["detached"], false);
    }
}
