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
    let inspect = run_probe(&["inspect", "--object", "/probe/loimi-map-probe-ebpf"]);
    let negative = run_probe(&[
        "run",
        "--interface",
        &interface,
        "--object",
        "/probe/loimi-map-probe-ebpf",
        "--duration-ms",
        "300",
        "--min-packets",
        "2",
    ]);
    let negative_ok = negative.0 != 0
        && serde_json::from_str::<serde_json::Value>(&negative.1)
            .is_ok_and(|report| report["stage"] == "slot0_threshold");
    let positive = run_probe(&[
        "run",
        "--interface",
        &interface,
        "--object",
        "/probe/loimi-map-probe-ebpf",
        "--duration-ms",
        "500",
        "--min-packets",
        "2",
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
    println!("LOIMI_MAP_SLOT0_DELTA={}", value("/slot0_observe/delta"));
    println!(
        "LOIMI_MAP_SLOT0_SWITCH_DELTA={}",
        value("/slot1_observe/slot0_delta")
    );
    println!(
        "LOIMI_MAP_SLOT1_DELTA={}",
        value("/slot1_observe/slot1_delta")
    );
    println!(
        "LOIMI_MAP_POST_DETACH_SLOT0_DELTA={}",
        value("/post_detach/slot0_delta")
    );
    println!(
        "LOIMI_MAP_POST_DETACH_SLOT1_DELTA={}",
        value("/post_detach/slot1_delta")
    );
    let positive_ok = positive.0 == 0
        && report["status"] == "passed"
        && report["slot0_checked"] == true
        && report["slot1_checked"] == true
        && report["post_detach_checked"] == true;
    finish(
        i32::from(!negative_ok),
        i32::from(!positive_ok),
        inspect.0,
        "negative_control/dual_generation_handoff/inspect",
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
    match Command::new("/probe/loimi-map-probe")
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
    println!("LOIMI_MAP_PROBE_DETAIL={detail}");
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
