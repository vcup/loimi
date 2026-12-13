use std::{ffi::CString, process::Command};

use loimi_probe_init::TopologyPlan;

fn main() {
    for (path, source, kind) in [
        ("/proc", "proc", "proc"),
        ("/sys", "sysfs", "sysfs"),
        ("/dev", "devtmpfs", "devtmpfs"),
    ] {
        let _ = std::fs::create_dir_all(path);
        let source = CString::new(source).unwrap();
        let target = CString::new(path).unwrap();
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

    let inspect = run_probe(&["inspect", "--object", "/probe/loimi-probe-ebpf"]);
    // No traffic: a correct probe must fail its threshold, not report a causal success.
    let negative = run_probe(&[
        "run",
        "--interface",
        &interface,
        "--object",
        "/probe/loimi-probe-ebpf",
        "--duration-ms",
        "300",
        "--min-packets",
        "10",
    ]);
    let negative_ok = negative.0 != 0
        && serde_json::from_str::<serde_json::Value>(&negative.1)
            .is_ok_and(|report| report["stage"] == "threshold");
    let mut traffic = match Command::new(&plan.traffic_command()[0])
        .args(&plan.traffic_command()[1..])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => finish(
            i32::from(!negative_ok),
            1,
            inspect.0,
            &format!("start traffic: {error}"),
        ),
    };
    let positive = run_probe(&[
        "run",
        "--interface",
        &interface,
        "--object",
        "/probe/loimi-probe-ebpf",
        "--duration-ms",
        "1000",
        "--min-packets",
        "10",
        "--traffic-target",
        "192.0.2.1",
        "--traffic-netns",
        &plan.namespace,
    ]);
    let _ = traffic.kill();
    let _ = traffic.wait();
    finish(
        i32::from(!negative_ok),
        positive.0,
        inspect.0,
        "negative_control/positive_run/inspect",
    )
}

fn run_probe(arguments: &[&str]) -> (i32, String) {
    let output = Command::new("/probe/loimi-bpf-probe")
        .args(arguments)
        .output();
    match output {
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
    println!("LOIMI_PROBE_DETAIL={detail}");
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
