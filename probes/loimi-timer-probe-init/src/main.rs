use std::{ffi::CString, process::Command};

use loimi_probe_init::TopologyPlan;

fn main() {
    for (path, source, kind) in [
        ("/proc", "proc", "proc"),
        ("/sys", "sysfs", "sysfs"),
        ("/dev", "devtmpfs", "devtmpfs"),
    ] {
        let _ = std::fs::create_dir_all(path);
        mount(source, path, kind);
    }
    let plan = TopologyPlan::default();
    let interface = plan.host_interface.clone();
    for command in plan.setup_commands() {
        if !Command::new(&command[0])
            .args(&command[1..])
            .status()
            .is_ok_and(|status| status.success())
        {
            finish(1, 1, 1, &format!("topology command failed: {command:?}"));
        }
    }
    let inspect = run_probe(&["inspect", "--object", "/probe/loimi-timer-probe-ebpf"]);
    let negative = run_probe(&[
        "run",
        "--interface",
        &interface,
        "--object",
        "/probe/loimi-timer-probe-ebpf",
        "--wait-ms",
        "300",
        "--freeze-ms",
        "800",
        "--fail-after-arm",
        "1",
        "--traffic-target",
        "192.0.2.1",
        "--traffic-netns",
        &plan.namespace,
    ]);
    let negative_report =
        serde_json::from_str::<serde_json::Value>(&negative.1).unwrap_or(serde_json::Value::Null);
    let negative_ok = negative.0 != 0
        && negative_report["stage"] == "injected_failure"
        && negative_report["start_checked"] == true
        && negative_report["start"]["ticks"].as_u64().unwrap_or(0) > 0
        && negative_report["failure_cleanup"]["checked"] == true
        && negative_report["failure_cleanup"]["stop_acknowledged"] == true
        && negative_report["failure_cleanup"]["control_after"].as_u64() == Some(3)
        && negative_report["failure_cleanup"]["traffic"]["generated"] == true
        && negative_report["failure_cleanup"]["observed_ms"]
            .as_u64()
            .unwrap_or(0)
            >= 800
        && negative_report["failure_cleanup"]["delta"].as_u64() == Some(0);
    let positive = run_probe(&[
        "run",
        "--interface",
        &interface,
        "--object",
        "/probe/loimi-timer-probe-ebpf",
        "--wait-ms",
        "500",
        "--freeze-ms",
        "800",
        "--traffic-target",
        "192.0.2.1",
        "--traffic-netns",
        &plan.namespace,
    ]);
    let report =
        serde_json::from_str::<serde_json::Value>(&positive.1).unwrap_or(serde_json::Value::Null);
    let value = |path: &str| {
        report
            .pointer(path)
            .and_then(|value| value.as_u64())
            .unwrap_or(0)
    };
    println!(
        "LOIMI_TIMER_UNINITIALISED_DELTA={}",
        value("/uninitialised/delta")
    );
    println!("LOIMI_TIMER_START_CONTROL={}", value("/start/control"));
    println!("LOIMI_TIMER_GROWTH_DELTA={}", value("/growth/delta"));
    println!("LOIMI_TIMER_FREEZE_DELTA={}", value("/freeze/delta"));
    println!(
        "LOIMI_TIMER_REARM_GROWTH_DELTA={}",
        value("/rearm/growth_delta")
    );
    println!(
        "LOIMI_TIMER_REARM_FREEZE_DELTA={}",
        value("/rearm/freeze_delta")
    );
    let cleanup_delta = negative_report
        .pointer("/failure_cleanup/delta")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    println!("LOIMI_TIMER_FAILURE_CLEANUP_DELTA={cleanup_delta}");
    println!(
        "LOIMI_TIMER_POST_DETACH_DELTA={}",
        value("/post_detach/delta")
    );
    let positive_ok = positive.0 == 0
        && report["status"] == "passed"
        && report["uninitialised_checked"] == true
        && report["start_checked"] == true
        && report["growth_checked"] == true
        && report["freeze_checked"] == true
        && report["rearm_checked"] == true
        && report["post_detach_checked"] == true;
    finish(
        i32::from(!negative_ok),
        i32::from(!positive_ok),
        inspect.0,
        "uninitialised/arm/periodic_growth/cancel_freeze/re-arm/cancel_freeze/detach/inspect",
    );
}

fn mount(source: &str, target: &str, kind: &str) {
    let source = CString::new(source).unwrap();
    let target = CString::new(target).unwrap();
    let kind = CString::new(kind).unwrap();
    unsafe {
        libc::mount(
            source.as_ptr(),
            target.as_ptr(),
            kind.as_ptr(),
            0,
            std::ptr::null(),
        );
    }
}

fn run_probe(arguments: &[&str]) -> (i32, String) {
    match Command::new("/probe/loimi-timer-probe")
        .args(arguments)
        .output()
    {
        Ok(output) => {
            print!("{}", String::from_utf8_lossy(&output.stdout));
            (
                output.status.code().unwrap_or(255),
                String::from_utf8_lossy(&output.stdout).into_owned(),
            )
        }
        Err(error) => (255, error.to_string()),
    }
}

fn finish(negative_control: i32, positive_run: i32, inspect: i32, detail: &str) -> ! {
    println!("LOIMI_TIMER_DETAIL={detail}");
    println!("LOIMI_STAGE_STATIC_EXIT={negative_control}");
    println!("LOIMI_STAGE_INTEGRATION_EXIT={positive_run}");
    println!("LOIMI_STAGE_BUILD_EXIT={inspect}");
    let mask = i32::from(negative_control != 0)
        | (i32::from(positive_run != 0) << 1)
        | (i32::from(inspect != 0) << 2);
    println!("LOIMI_VM_RESULT={mask}");
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
    unsafe { libc::reboot(libc::LINUX_REBOOT_CMD_POWER_OFF) };
    std::thread::sleep(std::time::Duration::from_secs(60));
    std::process::exit(1);
}
