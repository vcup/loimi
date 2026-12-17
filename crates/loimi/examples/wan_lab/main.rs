//! Internal driver for isolated WAN experiments. Requests and results stay off the product CLI.
mod policy;
mod wan;
mod watch;

use clap::{Parser, Subcommand};
use loimi::{quota, state::private_dir};
use loimi_core::Error;
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

/// Read one JSON object from stdin for a disposable WAN lab.
#[derive(Parser)]
struct Args {
    /// Absolute path to a private lab directory (0700).
    #[arg(long, value_name = "DIR")]
    state_dir: PathBuf,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Evaluate an offline snapshot.
    Policy,
    /// Record a synthetic sample or collect a batch of lab counters.
    Quota,
    /// Exercise routes bound to the wan_isolation.py launcher.
    IsolatedRoute,
    /// Preview or apply a route in a dedicated network namespace.
    Route,
    /// Sample counters and reapply a confirmed route until stopped.
    WatchRoute {
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=3600))]
        seconds: u64,
    },
}

fn input() -> Result<Value, Error> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let invalid = || Error::new("wan_lab", "expected one JSON object up to 16 MiB");
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    let input: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if !input.is_object() {
        return Err(invalid());
    }
    Ok(input)
}

fn emit(value: &Value) -> Result<(), Error> {
    writeln!(io::stdout().lock(), "{value}")?;
    Ok(())
}

fn run() -> Result<(), Error> {
    let Args { state_dir, action } = Args::parse();
    let request = input()?;
    let execute = match action {
        Action::Policy => policy::run,
        Action::Quota => {
            if !matches!(request["op"].as_str(), Some("sample" | "collect_batch")) {
                return Err(Error::new("wan_lab", "expected sample or collect_batch"));
            }
            quota::run
        }
        Action::IsolatedRoute => wan::run,
        Action::Route => wan::route,
        Action::WatchRoute { seconds } => return watch::run(&state_dir, seconds, request),
    };
    let (_guard, dir) = private_dir(&state_dir).map_err(|_| {
        Error::new(
            "wan_lab",
            "use an absolute, private, unlocked state directory (0700)",
        )
    })?;
    let result = execute(request, &dir).map_err(|e| Error::new("wan_lab", e))?;
    emit(&result)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[test]
fn only_the_watcher_accepts_a_bounded_interval() {
    for (action, seconds, valid) in [
        ("watch-route", "1", true),
        ("watch-route", "3600", true),
        ("watch-route", "0", false),
        ("watch-route", "3601", false),
        ("route", "5", false),
    ] {
        let parsed = Args::try_parse_from([
            "wan_lab",
            "--state-dir",
            "/tmp/test",
            action,
            "--seconds",
            seconds,
        ]);
        assert_eq!(parsed.is_ok(), valid, "{action} {seconds}");
    }
}
