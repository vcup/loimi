//! Serialized local ledger. The caller controls access and holds the directory lock.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::ErrorKind,
    num::NonZeroU32,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
const IO: &str = "maintenance storage unavailable";
const BAD: &str = "invalid maintenance request or transition";
const STORE: &str = "maintenance-v1.json";
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Request {
        line: NonZeroU32,
        cost_cents: u32,
    },
    Confirm {
        id: u64,
        authorized: bool,
    },
    Complete {
        id: u64,
        success: bool,
        #[serde(default)]
        address: Address,
    },
    Cancel {
        id: u64,
    },
    Status {},
}
#[derive(Serialize, Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum Address {
    #[default]
    Unknown,
    Shared,
    Changed,
    Unchanged,
}
#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Requested,
    Confirmed,
    Cancelled,
    Expired,
    Succeeded,
    Failed,
}
use Phase::*;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    id: u64,
    line: NonZeroU32,
    cost_cents: u32,
    requested_at: u64,
    confirmed_at: Option<u64>,
    at: u64,
    phase: Phase,
    address: Option<Address>,
    history: Vec<Transition>,
}
impl Window {
    fn active(&self) -> bool {
        matches!(self.phase, Requested | Confirmed)
    }
    fn valid_phase(&self) -> bool {
        let completed = matches!(self.phase, Succeeded | Failed);
        self.address.is_some() == completed
            && match self.phase {
                Requested => self.confirmed_at.is_none(),
                Confirmed | Succeeded | Failed => self.confirmed_at.is_some(),
                Cancelled | Expired => true,
            }
    }
    fn valid_history(&self) -> bool {
        let Some(first) = self.history.first() else {
            return false;
        };
        let Some(last) = self.history.last() else {
            return false;
        };
        self.history.len() <= 3
            && first.phase == Requested
            && first.at == self.requested_at
            && last.phase == self.phase
            && last.at == self.at
            && self
                .history
                .iter()
                .find(|t| t.phase == Confirmed)
                .map(|t| t.at)
                == self.confirmed_at
            && self.history.windows(2).all(|pair| {
                pair[0].at <= pair[1].at
                    && matches!(
                        (pair[0].phase, pair[1].phase),
                        (Requested, Confirmed | Cancelled | Expired)
                            | (Confirmed, Cancelled | Expired | Succeeded | Failed)
                    )
            })
    }
    fn record(&mut self) {
        self.history.push(Transition {
            phase: self.phase,
            at: self.at,
        });
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    phase: Phase,
    at: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    last: u64,
    clock: u64,
    windows: Vec<Window>,
}
impl Ledger {
    fn save(&self, dir: &Path) -> Result<(), String> {
        let temp = dir.join("maintenance.tmp");
        let f = crate::state::staging_file(&temp).map_err(|_| IO)?;
        serde_json::to_writer(&f, self).map_err(|_| IO)?;
        f.sync_all()
            .and_then(|_| fs::rename(temp, dir.join(STORE)))
            .and_then(|_| File::open(dir)?.sync_all())
            .map_err(|_| IO.into())
    }
    fn change(&mut self, cmd: Command, now: u64) -> Result<Option<u64>, String> {
        let id = match cmd {
            Command::Status {} => return Ok(None),
            Command::Request { line, cost_cents } => {
                if cost_cents > 1000
                    || self.windows.len() >= 4096
                    || self.windows.iter().any(|w| w.line == line && w.active())
                {
                    return Err("line busy or maintenance limit reached".into());
                }
                self.last += 1;
                self.windows.push(Window {
                    id: self.last,
                    line,
                    cost_cents,
                    requested_at: now,
                    confirmed_at: None,
                    at: now,
                    phase: Requested,
                    address: None,
                    history: vec![Transition {
                        phase: Requested,
                        at: now,
                    }],
                });
                return Ok(Some(self.last));
            }
            Command::Confirm { id, .. } | Command::Cancel { id } | Command::Complete { id, .. } => {
                id
            }
        };
        let i = self
            .windows
            .iter()
            .position(|w| w.id == id && w.active())
            .ok_or(BAD)?;
        let w = &self.windows[i];
        let phase = match cmd {
            Command::Confirm {
                authorized: true, ..
            } if w.phase == Requested => {
                let recent = self
                    .windows
                    .iter()
                    .filter(|x| x.confirmed_at.is_some_and(|t| now - t < 3600));
                if recent.clone().filter(|x| x.line == w.line).count() >= 2
                    || recent.map(|x| u64::from(x.cost_cents)).sum::<u64>()
                        + u64::from(w.cost_cents)
                        > 1000
                {
                    return Err("hourly maintenance limit reached".into());
                }
                self.windows[i].confirmed_at = Some(now);
                Confirmed
            }
            Command::Complete {
                success, address, ..
            } if w.phase == Confirmed => {
                self.windows[i].address = Some(address);
                if success { Succeeded } else { Failed }
            }
            Command::Cancel { .. } => Cancelled,
            _ => return Err(BAD.into()),
        };
        let w = &mut self.windows[i];
        w.phase = phase;
        w.at = now;
        w.record();
        Ok(Some(id))
    }
}
pub fn run(input: Value, dir: &Path) -> Result<Value, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| IO)?
        .as_secs();
    execute(input, dir, now)
}
fn execute(input: Value, dir: &Path, now: u64) -> Result<Value, String> {
    if !input.is_object() {
        return Err(BAD.into());
    }
    let cmd = serde_json::from_value(input).map_err(|_| BAD)?;
    let (mut state, _) = current(dir, now)?;
    let result = state.change(cmd, now);
    state.save(dir)?;
    let id = result?;
    let windows: Vec<_> = state
        .windows
        .iter()
        .filter(|w| id.is_none_or(|i| i == w.id))
        .collect();
    Ok(
        json!({"execution":"external_manual","impact":"sessions on this line may disconnect; address change not guaranteed","timeout_seconds":900,"per_line_hourly_limit":2,"hourly_budget_cents":1000,"windows":windows}),
    )
}

/// Observe active windows under the directory lock; only persist transitions.
pub(crate) fn active_lines(dir: &Path, now: u64) -> Result<BTreeSet<u32>, String> {
    let (state, changed) = current(dir, now)?;
    if changed {
        state.save(dir)?;
    }
    Ok(state
        .windows
        .iter()
        .filter(|w| w.active())
        .map(|w| w.line.get())
        .collect())
}

fn current(dir: &Path, now: u64) -> Result<(Ledger, bool), String> {
    let path = dir.join(STORE);
    let mut state: Ledger = match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() && meta.len() <= 4 * 1024 * 1024 => {
            serde_json::from_slice(&fs::read(path).map_err(|_| IO)?).map_err(|_| IO)?
        }
        Ok(_) => return Err(IO.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ledger::default(),
        Err(_) => return Err(IO.into()),
    };
    let mut ids = BTreeSet::new();
    let mut active_lines = BTreeSet::new();
    if state.clock > now
        || state.last >= (1 << 59) - 1
        || state.windows.len() > 4096
        || state.windows.iter().any(|w| {
            w.id == 0
                || w.cost_cents > 1000
                || w.id > state.last
                || !ids.insert(w.id)
                || (w.active() && !active_lines.insert(w.line))
                || w.requested_at > w.at
                || w.at > state.clock
                || !w.valid_phase()
                || !w.valid_history()
                || w.confirmed_at
                    .is_some_and(|t| t < w.requested_at || t > w.at)
        })
    {
        return Err(IO.into());
    }
    state.clock = now;
    let previous_len = state.windows.len();
    state.windows.retain(|w| now - w.at < 30 * 86400);
    let mut changed = state.windows.len() != previous_len;
    for w in &mut state.windows {
        if w.active() && now - w.requested_at >= 900 {
            w.phase = Expired;
            w.at = w.requested_at + 900;
            w.record();
            changed = true;
        }
    }
    Ok((state, changed))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn request(cost: u32) -> Value {
        json!({"op":"request","line":1,"cost_cents":cost})
    }
    fn confirm(id: u64) -> Value {
        json!({"op":"confirm","id":id,"authorized":true})
    }
    #[test]
    fn supervisor_sees_request_and_expires_it_without_an_admin_call() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join(STORE);
        execute(request(0), dir.path(), 100).unwrap();
        let before = fs::read(&state).unwrap();
        assert_eq!(active_lines(dir.path(), 999).unwrap(), BTreeSet::from([1]));
        assert_eq!(fs::read(&state).unwrap(), before);
        assert!(active_lines(dir.path(), 1000).unwrap().is_empty());
        let status = execute(json!({"op":"status"}), dir.path(), 1001).unwrap();
        assert_eq!(status["windows"][0]["phase"], "expired");
        assert_eq!(status["windows"][0]["at"], 1000);
    }
    #[test]
    fn restart_limits() {
        let d = tempfile::tempdir().unwrap();
        let call = |v| run(v, d.path());
        call(request(600)).unwrap();
        assert!(call(request(0)).is_err());
        assert!(call(json!({"op":"confirm","id":1,"authorized":false})).is_err());
        call(confirm(1)).unwrap();
        call(json!({"op":"cancel","id":1})).unwrap();
        call(request(401)).unwrap();
        assert!(call(confirm(2)).is_err());
        call(json!({"op":"cancel","id":2})).unwrap();
        call(request(400)).unwrap();
        call(confirm(3)).unwrap();
        call(json!({"op":"complete","id":3,"success":true,"address":"unchanged"})).unwrap();
        call(request(0)).unwrap();
        assert!(call(confirm(4)).is_err());
    }
    #[test]
    fn complete_without_address_records_unknown() {
        // `address` is a separate observation from `success`; an operator who
        // did not check the address must not have "unchanged" invented for them.
        let d = tempfile::tempdir().unwrap();
        let call = |v| run(v, d.path());
        call(request(0)).unwrap();
        call(confirm(1)).unwrap();
        let result = call(json!({"op":"complete","id":1,"success":true})).unwrap();
        assert_eq!(result["windows"][0]["phase"], "succeeded");
        assert_eq!(result["windows"][0]["address"], "unknown");
        // An explicitly supplied address still wins.
        call(request(0)).unwrap();
        call(confirm(2)).unwrap();
        let explicit =
            call(json!({"op":"complete","id":2,"success":false,"address":"changed"})).unwrap();
        assert_eq!(explicit["windows"][0]["phase"], "failed");
        assert_eq!(explicit["windows"][0]["address"], "changed");
    }
    #[test]
    fn corrupt_timestamps_are_rejected_without_rewriting_history() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 2;
        execute(request(0), dir, now).unwrap();
        execute(confirm(1), dir, now + 1).unwrap();
        let path = dir.join(STORE);
        let original = fs::read(&path).unwrap();
        for (field, timestamp) in [("requested_at", now + 2), ("confirmed_at", now - 1)] {
            let mut corrupt: Value = serde_json::from_slice(&original).unwrap();
            corrupt["windows"][0][field] = json!(timestamp);
            let bytes = serde_json::to_vec(&corrupt).unwrap();
            fs::write(&path, &bytes).unwrap();
            assert_eq!(
                execute(json!({"op":"status"}), dir, now + 1),
                Err(IO.into())
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn corrupt_completion_without_confirmation_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        run(request(0), dir).unwrap();
        let path = dir.join(STORE);
        let mut state: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        state["windows"][0]["phase"] = json!("succeeded");
        state["windows"][0]["address"] = json!("unknown");
        let bytes = serde_json::to_vec(&state).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(run(json!({"op":"status"}), dir), Err(IO.into()));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn corrupt_duplicate_windows_are_rejected_before_audit_replay() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        run(request(0), dir).unwrap();
        let path = dir.join(STORE);
        let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for (id, line) in [(0, 2), (1, 2), (2, 1)] {
            let mut state = original.clone();
            state["last"] = json!(2);
            let mut duplicate = state["windows"][0].clone();
            duplicate["id"] = json!(id);
            duplicate["line"] = json!(line);
            state["windows"].as_array_mut().unwrap().push(duplicate);
            let bytes = serde_json::to_vec(&state).unwrap();
            fs::write(&path, &bytes).unwrap();
            assert_eq!(run(json!({"op":"status"}), dir), Err(IO.into()));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn expiry_and_recovery() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        execute(request(0), dir, now - 900).unwrap();
        assert_eq!(
            execute(json!({"op":"status"}), dir, now).unwrap()["windows"][0]["phase"],
            "expired"
        );
        assert!(execute(confirm(1), dir, now).is_err());
        assert!(execute(request(0), dir, now - 1).is_err());
        let status = execute(json!({"op":"status"}), dir, now).unwrap();
        assert_eq!(
            status["windows"][0]["history"],
            json!([{"phase":"requested","at":now-900},{"phase":"expired","at":now}])
        );
        fs::write(dir.join(STORE), "{").unwrap();
        assert!(run(request(0), dir).is_err());
    }
}
