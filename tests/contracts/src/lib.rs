#![cfg(test)]

mod config;
mod lan;
mod lifecycle;
mod net_full;
mod network;
mod ownership;
mod request;
mod signature;
mod wire;

fn same_mutant_verdict(
    mutant: &str,
    quick_mismatches: usize,
    quick: &[serde_json::Value],
    full_mismatches: usize,
    full: &[serde_json::Value],
) {
    assert_eq!(
        quick_mismatches > 0,
        full_mismatches > 0,
        "{mutant}: verdict"
    );
    assert_eq!(
        quick.first(),
        full.first(),
        "{mutant}: first counterexample"
    );
}
