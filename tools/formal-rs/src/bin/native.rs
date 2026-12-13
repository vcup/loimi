#[path = "../config.rs"]
mod config;
#[path = "../lan.rs"]
mod lan;
#[path = "../lifecycle.rs"]
mod lifecycle;
#[path = "../net_full.rs"]
mod net_full;
#[path = "../ownership.rs"]
mod ownership;
#[path = "../request.rs"]
mod request;
#[path = "../signature.rs"]
mod signature;
#[path = "../wire.rs"]
mod wire;
use serde_json::{Value, json};
use std::{collections::BTreeMap, thread, time::Instant};
type Check = fn() -> Result<Value, String>;
fn validated(name: &str, report: Value) -> Result<Value, String> {
    if report["status"] != "passed"
        || report["counterexamples"] != json!([])
        || !report["coverage"]
            .as_object()
            .is_some_and(|c| !c.is_empty())
        || !report["invariants"]
            .as_object()
            .is_some_and(|c| !c.is_empty() && c.values().all(|v| v == true))
    {
        return Err(format!(
            "{name}: missing evidence or failed check: {report}"
        ));
    }
    Ok(report)
}
fn compare(reports: &BTreeMap<&str, Value>, network: &Value, lan: &Value) -> Result<(), String> {
    if lan["status"] != "passed" || lan["models"].as_object().map(|m| m.len()) != Some(6) {
        return Err("invalid LAN reference".into());
    }
    for (name, actual) in reports {
        if *name == "signature" {
            continue;
        }
        let expected = if *name == "network" {
            network
        } else {
            &lan["models"][*name]
        };
        for key in ["status", "coverage", "invariants", "counterexamples"] {
            if actual[key] != expected[key] {
                return Err(format!("reference mismatch: {name}.{key}"));
            }
        }
    }
    if reports["dhcp_request"]["classification"] != lan["classification"] {
        return Err("classification mismatch".into());
    }
    Ok(())
}
fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() && args.len() != 2 {
        return Err("expected network and LAN reference paths".into());
    }
    let started = Instant::now();
    let checks: [(&str, Check); 7] = [
        ("network", net_full::check),
        ("lease_book", lan::check),
        ("lifecycle", lifecycle::check),
        ("dhcp_wire", wire::check),
        ("dhcp_request", request::check),
        ("forwarding_owner", ownership::check),
        ("config_gate", config::check),
    ];
    let workers = checks.map(|(name, check)| {
        (
            name,
            thread::spawn(move || {
                let start = Instant::now();
                let result = check();
                eprintln!("{name}: {:?}", start.elapsed());
                result
            }),
        )
    });
    let mut reports = BTreeMap::new();
    let mut failures = Vec::new();
    for (name, worker) in workers {
        match worker
            .join()
            .map_err(|_| format!("{name} panicked"))
            .and_then(|r| r)
            .and_then(|r| validated(name, r))
        {
            Ok(report) => {
                reports.insert(name, report);
            }
            Err(error) => failures.push(error),
        }
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    reports.insert("signature", validated("signature", signature::check()?)?);
    if let [network, lan] = args.as_slice() {
        let read = |path: &str| -> Result<Value, String> {
            serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())
        };
        compare(&reports, &read(network)?, &read(lan)?)?;
    }
    println!(
        "{}",
        json!({"schema_version":1,"status":"passed","models":reports,"elapsed_us":started.elapsed().as_micros()})
    );
    Ok(())
}
#[test]
fn missing_evidence_fails() {
    assert!(validated("test", json!({"status":"passed"})).is_err());
}
