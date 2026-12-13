mod lan;
mod network;
use serde_json::{Value, json};
use std::time::Instant;

fn timed(check: fn() -> Result<Value, String>) -> Result<Value, String> {
    let start = Instant::now();
    let result = check()?;
    if result["status"] != "passed" {
        return Err(result.to_string());
    }
    Ok(json!({"elapsed_us":start.elapsed().as_micros(),"evidence":result}))
}
#[test]
fn failed_evidence_is_an_error() {
    assert!(timed(|| Ok(json!({"status":"failed"}))).is_err());
    assert!(timed(|| Ok(json!({}))).is_err());
}
fn main() -> Result<(), String> {
    let start = Instant::now();
    let network = std::thread::spawn(|| timed(network::check));
    let lan = timed(lan::check);
    let network = network.join().map_err(|_| "network worker panicked")??;
    println!(
        "{}",
        json!({"version":env!("CARGO_PKG_VERSION"),"network":network,"lan":lan?,"elapsed_us":start.elapsed().as_micros()})
    );
    Ok(())
}
