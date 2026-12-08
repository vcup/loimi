use std::{
    ffi::CString,
    time::{Duration, UNIX_EPOCH},
};

use aya::{
    Ebpf, EbpfLoader, VerifierLogLevel,
    maps::PerCpuArray,
    programs::{
        ProgramError, ProgramInfo, SchedClassifier, TcAttach, TcAttachType, links::LinkOrder,
    },
    util::nr_cpus,
};
use serde_json::{Value, json};

pub fn run(
    interface: &str,
    object: &str,
    duration_ms: u64,
    min_packets: u64,
    traffic_target: Option<&str>,
    traffic_netns: Option<&str>,
) -> Result<Value, String> {
    let mut report = json!({
        "schema_version": 2,
        "status": "running",
        "interface": interface,
        "object": object,
        "loaded": false,
        "attached": false,
        "detached": true,
        "before_packets": 0,
        "after_packets": 0,
        "delta_packets": 0,
        "program_info": null,
        "post_detach_checked": false,
        "post_detach_delta": null,
        "post_detach_traffic": traffic_target.is_some(),
        "post_detach_target": traffic_target,
        "post_detach_netns": traffic_netns,
        "post_detach_exit_code": null
    });
    let bytes = std::fs::read(object).map_err(|error| {
        report["status"] = json!("failed");
        report["stage"] = json!("inspect");
        report["error"] = json!(format!("cannot read {object}: {error}"));
        report.to_string()
    })?;
    let inspection = crate::inspect::inspect_bytes(&bytes, object, None).map_err(|error| {
        report["status"] = json!("failed");
        report["stage"] = json!("inspect");
        report["error"] = json!(error);
        report.to_string()
    })?;
    report["object_sha256"] = inspection["object"]["sha256"].clone();
    require_root(&mut report)?;

    let mut bpf = EbpfLoader::new()
        .verifier_log_level(VerifierLogLevel::STATS)
        .load(&bytes)
        .map_err(|error| fail(&mut report, "load", error))?;
    report["loaded"] = json!(true);
    let before =
        counter_total(&mut bpf).map_err(|error| fail(&mut report, "counter_before", error))?;
    report["before_packets"] = json!(before);

    let link_id = {
        let program: &mut SchedClassifier = bpf
            .program_mut("probe_ingress")
            .ok_or_else(|| fail(&mut report, "program", "missing probe_ingress program"))?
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
        let interface_name =
            CString::new(interface).map_err(|error| fail(&mut report, "arguments", error))?;
        let link_id = program
            .attach(
                interface_name.as_c_str(),
                TcAttach::Tcx {
                    attach_type: TcAttachType::Ingress,
                    order: LinkOrder::default(),
                },
            )
            .map_err(|error| fail(&mut report, "attach", error))?;
        report["attached"] = json!(true);
        report["detached"] = json!(false);
        report["stage"] = json!("observing");
        link_id
    };

    std::thread::sleep(Duration::from_millis(duration_ms));
    let observation = counter_total(&mut bpf);
    let detach_result = {
        let program: &mut SchedClassifier = bpf
            .program_mut("probe_ingress")
            .ok_or_else(|| fail(&mut report, "program", "missing probe_ingress program"))?
            .try_into()
            .map_err(|error| fail(&mut report, "program", error))?;
        program.detach(link_id)
    };
    match detach_result {
        Ok(()) => {
            report["attached"] = json!(false);
            report["detached"] = json!(true);
        }
        Err(error) => return Err(fail(&mut report, "detach", error)),
    }
    let after = observation.map_err(|error| fail(&mut report, "counter_after", error))?;
    let delta = after.saturating_sub(before);
    report["after_packets"] = json!(after);
    report["delta_packets"] = json!(delta);

    // A successful ping after detach is the positive traffic control; its packets must not be counted.
    if let Some(target) = traffic_target {
        let result = if let Some(namespace) = traffic_netns {
            std::process::Command::new("/usr/bin/ip")
                .args([
                    "netns",
                    "exec",
                    namespace,
                    "/usr/bin/ping",
                    "-4",
                    "-c",
                    "1",
                    "-W",
                    "1",
                    target,
                ])
                .output()
        } else {
            std::process::Command::new("ping")
                .args(["-4", "-n", "-I", interface, "-c", "1", "-W", "1", target])
                .output()
        };
        let (exit_code, detail) = match result {
            Ok(output) => (
                output.status.code().unwrap_or(255),
                format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ),
            ),
            Err(error) => (127, error.to_string()),
        };
        report["post_detach_traffic_detail"] = json!(detail.trim());
        report["post_detach_exit_code"] = json!(exit_code);
        if exit_code != 0 {
            report["status"] = json!("failed");
            report["stage"] = json!("post_detach_traffic");
            report["error"] = json!(format!(
                "post-detach ping {target} failed with exit code {exit_code}"
            ));
            return Ok(report);
        }
    }
    std::thread::sleep(Duration::from_millis(if traffic_target.is_some() {
        100
    } else {
        250
    }));
    report["post_detach_checked"] = json!(true);
    let post_detach_after =
        counter_total(&mut bpf).map_err(|error| fail(&mut report, "post_detach_counter", error))?;
    let post_detach_delta = post_detach_after.saturating_sub(after);
    report["post_detach_delta"] = json!(post_detach_delta);
    if post_detach_delta != 0 {
        report["status"] = json!("failed");
        report["stage"] = json!("post_detach");
        report["error"] = json!(format!(
            "counter changed by {post_detach_delta} after detach"
        ));
        return Ok(report);
    }

    if delta < min_packets {
        report["status"] = json!("failed");
        report["stage"] = json!("threshold");
        report["min_packets"] = json!(min_packets);
        report["error"] = json!(format!(
            "observed {delta} packets, expected at least {min_packets}"
        ));
    } else {
        report["status"] = json!("passed");
        report["stage"] = json!("complete");
    }
    Ok(report)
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
            "run requires root (CAP_BPF and CAP_NET_ADMIN) in the target network namespace",
        ));
    }
    let capabilities = status
        .lines()
        .find_map(|line| line.strip_prefix("CapEff:"))
        .and_then(|value| u64::from_str_radix(value.trim(), 16).ok())
        .ok_or_else(|| fail(report, "privilege", "cannot read CapEff"))?;
    const CAP_NET_ADMIN: u32 = 12;
    const CAP_BPF: u32 = 39;
    if capabilities & (1 << CAP_NET_ADMIN) == 0 || capabilities & (1 << CAP_BPF) == 0 {
        return Err(fail(
            report,
            "privilege",
            "root lacks CAP_BPF or CAP_NET_ADMIN in the target network namespace",
        ));
    }
    Ok(())
}

fn counter_total(bpf: &mut Ebpf) -> Result<u64, String> {
    let counters: PerCpuArray<_, u64> =
        PerCpuArray::try_from(bpf.map_mut("PKT_COUNT").ok_or("missing PKT_COUNT map")?)
            .map_err(|error| format!("invalid PKT_COUNT map: {error}"))?;
    let values = counters
        .get(&0, 0)
        .map_err(|error| format!("cannot read PKT_COUNT: {error}"))?;
    let expected_cpus = nr_cpus()
        .map_err(|(_, error)| format!("cannot determine CPU count: {error}"))?
        .get() as usize;
    if values.len() != expected_cpus {
        return Err(format!(
            "PKT_COUNT has {} CPU values, expected {expected_cpus}",
            values.len()
        ));
    }
    Ok(values.iter().sum())
}

fn program_info_json(info: &ProgramInfo) -> Result<Value, String> {
    let loaded_at = info
        .loaded_at()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Ok(json!({
        "id": info.id(),
        "tag": format!("{:016x}", info.tag()),
        "verifier_log_level": "STATS",
        "verified_instruction_count": info.verified_instruction_count(),
        "size_translated": info.size_translated(),
        "size_jitted": info.size_jitted(),
        "loaded_at": loaded_at.map(|time| json!({"secs": time.as_secs(), "nanos": time.subsec_nanos()})),
        "btf_id": info.btf_id(),
        "map_ids": info.map_ids().map_err(|error| format!("cannot read program map_ids: {error}"))?,
    }))
}

fn fail_program_load(report: &mut Value, error: ProgramError) -> String {
    if let ProgramError::LoadError { verifier_log, .. } = &error {
        report["verifier_log"] = json!(verifier_log.to_string());
    }
    fail(report, "load", error)
}

fn fail(report: &mut Value, stage: &str, error: impl std::fmt::Display) -> String {
    report["status"] = json!("failed");
    report["stage"] = json!(stage);
    report["error"] = json!(error.to_string());
    report.to_string()
}
