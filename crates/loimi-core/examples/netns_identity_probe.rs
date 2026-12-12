//! Live probe: this process's network namespace **incarnation**, as the gateway reads it.
//!
//! `cargo run -p loimi-core --example netns_identity_probe` prints the three facts a
//! forwarding/source-validation record is keyed by, plus the two default record paths
//! derived from them. Running it under `unshare -rn` shows a different identity and two
//! different paths; running it twice in one namespace shows the same identity. That is
//! the whole B7/B8 contract, observable without a privileged test harness -- and it is
//! why the Rust contract tests inject the identity instead of unsharing (see
//! `crates/loimi-core/src/lan/netns.rs`).
//!
//! The B8 half is worth looking at specifically: run it twice inside **two** fresh
//! `unshare -Urn` invocations and compare. The inode number is handed back by the
//! kernel when a namespace dies, so it repeats; the cookie does not. That repeat is
//! what made a `(inode, boot)` identity insufficient.
//!
//! This example performs no writes: it reads `/proc` and one socket option, and prints.

use loimi_core::lan::netns::{NetnsProbe, ProcNetns};

fn main() {
    let probe = ProcNetns::system();
    match probe.identity() {
        Ok(identity) => {
            println!("netns_id     = {}", identity.netns_id());
            println!("boot_id      = {}", identity.boot_id());
            println!("netns_cookie = {}", identity.cookie());
            println!(
                "forwarding        = {}",
                identity.forwarding_state_path().display()
            );
            println!(
                "source_validation = {}",
                identity.source_validation_state_path().display()
            );
        }
        Err(error) => {
            // Fail closed: no identity means no record path, never a shared fallback
            // and never a two-dimension identity that a reused inode defeats.
            eprintln!(
                "{}: {}",
                error.kind().unwrap_or("netns_unreadable"),
                error.message()
            );
            std::process::exit(1);
        }
    }
}
