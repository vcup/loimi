//! Local, owner-only management. Never dispatch these operations over HTTP.
use loimi::cli::LocalAction;
use loimi::state::private_dir;
use loimi_core::Error;
use serde_json::Value;
use std::{
    io::{self, Read},
    path::Path,
};

pub fn input() -> Result<Value, Error> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let invalid = || {
        Error::new("local_input", "expected one JSON object up to 16 MiB")
            .with_kind("invalid_request")
    };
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
pub fn execute(action: LocalAction, path: &Path) -> Result<Value, Error> {
    let input = input()?;
    let (_guard, dir) = private_dir(path).map_err(|_| {
        Error::new(
            "local_state",
            "use an absolute, private, unlocked state directory (0700)",
        )
        .with_kind("state_unavailable")
    })?;
    match action {
        LocalAction::Quota => crate::quota::run(input, &dir),
        LocalAction::Policy => crate::policy::run(input, &dir),
        LocalAction::WanLab => crate::wan::run(input, &dir),
        LocalAction::WanRoute => crate::wan::route(input, &dir),
        LocalAction::Maintenance => loimi::maintenance::run(input, &dir),
    }
    .map_err(|reason| Error::new("local_operation", reason).with_kind("operation_failed"))
}
