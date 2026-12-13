//! Parallel, evidence-compatible execution of the unchanged reference suites.
use std::{
    fs, io,
    process::{Command, Stdio},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
fn step(id: &str, kind: &str, args: &[&str]) -> io::Result<()> {
    let start = Instant::now();
    let status = Command::new("python3")
        .args(args)
        .env("VERIFY_RUN_ID", id)
        .stdout(Stdio::inherit())
        .status()?;
    eprintln!("{kind} {} elapsed {:?} {status}", args[0], start.elapsed());
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{kind} failed: {status}")))
    }
}
fn suite(id: &str, kind: &str) -> io::Result<()> {
    let path = format!("artifacts/verification/{id}-{kind}-formal.json");
    step(
        id,
        kind,
        &[
            &format!("tools/{kind}_operation_formal.py"),
            "--output",
            &path,
        ],
    )?;
    let output: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    if output["status"] != "passed" {
        return Err(io::Error::other(format!("{kind} rejected evidence")));
    }
    step(
        id,
        kind,
        &[
            "-m",
            "unittest",
            "discover",
            "-s",
            "tests",
            "-p",
            &format!("{kind}_operation_formal_check.py"),
            "-v",
        ],
    )
}
fn main() -> io::Result<()> {
    let start = Instant::now();
    let id = format!(
        "rust-{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        std::process::id()
    );
    eprintln!("VERIFY_RUN_ID={id}");
    fs::create_dir_all("artifacts/verification")?;
    let other = id.clone();
    let network = std::thread::spawn(move || suite(&other, "network"));
    let lan = suite(&id, "lan");
    network
        .join()
        .map_err(|_| io::Error::other("worker panic"))??;
    lan?;
    step(
        &id,
        "signature",
        &[
            "tools/formal_check.py",
            "--config",
            "config/verification.json",
        ],
    )?;
    eprintln!("formal total {:?}", start.elapsed());
    Ok(())
}
