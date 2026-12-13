//! Restart-scoped WAN settings. Mount all handlers behind the API bearer gate.
use crate::api::{ApiError, AppState};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use loimi_core::{
    Error,
    config::{Config, WanConfig, WanMode},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
};

fn path(c: &Config) -> PathBuf {
    c.network
        .state_path
        .with_added_extension(if c.uplinks.is_empty() {
            "wan.json"
        } else {
            "uplinks.json"
        })
}

pub fn load_override(c: &mut Config) -> Result<(), Error> {
    let failed = || Error::new("wan_override", "cannot read private WAN configuration");
    let file = path(c);
    let meta = match fs::symlink_metadata(&file) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(failed()),
    };
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() > 65536 {
        return Err(failed());
    }
    let mut candidate = c.clone();
    let bytes = fs::read(file).map_err(|_| failed())?;
    if c.uplinks.is_empty() {
        candidate.wan = serde_json::from_slice(&bytes).map_err(|_| failed())?;
    } else {
        candidate.uplinks = serde_json::from_slice(&bytes).map_err(|_| failed())?;
        if candidate.uplinks.is_empty() {
            return Err(failed());
        }
    }
    candidate.validate()?;
    *c = candidate;
    Ok(())
}

// A missing field must never act as an explicit null (disable WAN).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[serde(untagged)]
pub(crate) enum Update {
    Single {
        expected: Value,
        config: Value,
    },
    Multi {
        expected_uplinks: Vec<loimi_core::uplinks::Uplink>,
        uplinks: Vec<loimi_core::uplinks::Uplink>,
    },
}
type Reply = Result<Json<Value>, ApiError>;
fn invalid() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "config_wan",
        "invalid WAN configuration or expected value",
    )
}
fn storage() -> ApiError {
    ApiError::internal(
        "wan_override",
        "WAN storage error; read configuration before retrying",
    )
}

#[cfg(test)]
fn settings(active: &Config, update: Option<Update>) -> Reply {
    runtime_settings(active, update, None, false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LinkState {
    pub selected: bool,
    pub reason: &'static str,
}

fn runtime_settings(
    active: &Config,
    update: Option<Update>,
    weighted: Option<&std::sync::RwLock<Vec<LinkState>>>,
    waiting: bool,
) -> Reply {
    let multi = !active.uplinks.is_empty();
    let file = path(active);
    // Lock a stable inode across the read, compare and atomic replacement.
    let dir = if update.is_some() {
        let parent = file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let dir = File::open(parent).map_err(|_| storage())?;
        dir.lock().map_err(|_| storage())?;
        Some(dir)
    } else {
        None
    };
    let mut desired = active.clone();
    // Runtime projection includes the selected WAN alongside the full list.
    if multi {
        desired.wan = None;
    }
    load_override(&mut desired).map_err(|_| storage())?;
    if let (Some(update), Some(dir)) = (update, dir) {
        let conflict = || {
            ApiError::new(
                StatusCode::CONFLICT,
                "wan_conflict",
                "WAN configuration changed; reload before saving",
            )
        };
        match update {
            Update::Single { expected, config } if !multi => {
                let expected: Option<WanConfig> =
                    serde_json::from_value(expected).map_err(|_| invalid())?;
                if expected != desired.wan {
                    return Err(conflict());
                }
                desired.wan = serde_json::from_value(config).map_err(|_| invalid())?;
            }
            Update::Multi {
                expected_uplinks,
                uplinks,
            } if multi => {
                if expected_uplinks != desired.uplinks {
                    return Err(conflict());
                }
                if uplinks.is_empty() {
                    return Err(invalid());
                }
                desired.uplinks = uplinks;
            }
            _ => return Err(conflict()),
        }
        desired.validate().map_err(|_| invalid())?;
        let bytes = if multi {
            serde_json::to_vec(&desired.uplinks)
        } else {
            serde_json::to_vec(&desired.wan)
        }
        .map_err(|_| storage())?;
        if bytes.len() > 65536 {
            return Err(invalid());
        }
        let temp = file.with_added_extension(format!("{}.tmp", std::process::id()));
        let mut out = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|_| storage())?;
        if out
            .write_all(&bytes)
            .and_then(|_| out.sync_all())
            .and_then(|_| fs::rename(&temp, &file))
            .is_err()
        {
            let _ = fs::remove_file(&temp);
            return Err(storage());
        }
        dir.sync_all().map_err(|_| storage())?;
    }
    if multi {
        let selected = active
            .uplinks
            .iter()
            .find(|link| !waiting && Some(&link.wan) == active.wan.as_ref());
        // The persisted weights alone do not prove that the gateway owns any routes.
        let enabled = weighted
            .map(|s| {
                s.read()
                    .map_err(|_| ApiError::internal("uplink_status", "route snapshot unavailable"))
            })
            .transpose()?;
        let mut ids = Vec::new();
        let mut status = Vec::new();
        for (index, link) in active.uplinks.iter().enumerate() {
            let current = selected.is_some_and(|s| s.id == link.id);
            let state = enabled
                .as_ref()
                .and_then(|v| v.get(index))
                .copied()
                .unwrap_or(LinkState {
                    selected: current,
                    reason: if waiting {
                        "waiting"
                    } else if current {
                        "active"
                    } else if selected.is_some() {
                        "standby"
                    } else {
                        "unmanaged"
                    },
                });
            if state.selected {
                ids.push(&link.id);
            }
            status.push(json!({"id": link.id, "selected": state.selected, "reason": state.reason}));
        }
        return Ok(Json(json!({
            "uplink_status": status,
            "schema_version": 1, "config": null, "active": selected.map(|link| &link.wan),
            "restart_required": desired.uplinks != active.uplinks, "read_only": waiting,
            "uplinks": desired.uplinks, "active_uplinks": active.uplinks,
            "active_uplink": selected.map(|link| &link.id),
            "active_uplink_ids": ids,
            "offline": ids.is_empty(),
        })));
    }
    Ok(Json(
        json!({"schema_version":1,"config":desired.wan,"active":active.wan,"restart_required":desired.wan!=active.wan}),
    ))
}

async fn run(work: impl FnOnce() -> Reply + Send + 'static) -> Reply {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ApiError::internal("wan_worker", "WAN worker failed"))?
}
pub(crate) async fn config(State(state): State<AppState>) -> Reply {
    run(move || {
        runtime_settings(
            &state.wan,
            None,
            state.weighted_enabled.as_deref(),
            state.waiting,
        )
    })
    .await
}
pub(crate) async fn put_config(
    State(state): State<AppState>,
    body: Result<Json<Update>, JsonRejection>,
) -> Reply {
    let Json(update) = body.map_err(|_| invalid())?;
    run(move || {
        runtime_settings(
            &state.wan,
            Some(update),
            state.weighted_enabled.as_deref(),
            state.waiting,
        )
    })
    .await
}
pub(crate) async fn status(State(state): State<AppState>) -> Reply {
    run(move || {
        let wan = &state.wan.wan;
        let mut reply = runtime_settings(
            &state.wan,
            None,
            state.weighted_enabled.as_deref(),
            state.waiting,
        )?;
        reply.0["wan"] = json!(wan);
        reply.0["interface"] = Value::Null;
        reply.0["observation"] = Value::Null;
        if let Some(w) = wan {
            let observation = match w.mode {
                WanMode::Static => w.plan().and_then(|p| p.status()),
                WanMode::Dhcp => loimi_core::wan_dhcp::status(&w.interface),
                WanMode::Pppoe => loimi_core::pppoe::status(&w.interface),
            }
            .map_err(ApiError::from_error)?;
            let inventory =
                loimi_core::InterfaceInventory::discover().map_err(ApiError::from_error)?;
            reply.0["interface"] = json!(inventory.iter().find(|i| i.name == w.interface));
            reply.0["observation"] = observation;
        }
        Ok(reply)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multi_uplink_ignores_override_and_reports_runtime_selection() {
        let folder = tempfile::tempdir().unwrap();
        let mut c = Config::parse(
            r#"version=1
[management]
listen="127.0.0.1:8080"
token="01234567890123456789012345678901"
[dns]
upstreams=["192.0.2.1:53"]
[[uplinks]]
id="primary"
priority=10
[uplinks.wan]
interface="wan0"
mode="dhcp"
[[uplinks]]
id="backup"
priority=20
[uplinks.wan]
interface="wan1"
mode="dhcp"
"#,
        )
        .unwrap();
        c.network.state_path = folder.path().join("ledger");
        fs::write(
            c.network.state_path.with_added_extension("wan.json"),
            "stale",
        )
        .unwrap();
        load_override(&mut c).unwrap();
        let offline = settings(&c, None).unwrap().0;
        assert_eq!(offline["offline"], true);
        assert!(offline["active_uplink"].is_null());
        assert_eq!(offline["active_uplink_ids"], json!([]));
        assert_eq!(offline["uplinks"][0]["priority"], 10);
        assert_eq!(offline["uplink_status"][0]["reason"], "unmanaged");
        let up = LinkState {
            selected: true,
            reason: "active",
        };
        let down = LinkState {
            selected: false,
            reason: "probe_failed",
        };
        let routes = std::sync::RwLock::new(vec![up, down]);
        let snapshot = || runtime_settings(&c, None, Some(&routes), false).unwrap().0;
        assert_eq!(snapshot()["active_uplink_ids"], json!(["primary"]));
        assert_eq!(snapshot()["uplink_status"][1]["reason"], "probe_failed");
        *routes.write().unwrap() = vec![down, down];
        assert_eq!(snapshot()["offline"], true);
        *routes.write().unwrap() = vec![up, up];
        assert_eq!(
            snapshot()["active_uplink_ids"],
            json!(["primary", "backup"])
        );
        assert!(!offline.to_string().contains(&c.management.token));
        c.wan = Some(c.uplinks[1].wan.clone());
        let waiting = runtime_settings(&c, None, None, true).unwrap().0;
        assert_eq!(waiting["offline"], true);
        assert_eq!(waiting["read_only"], true);
        assert!(waiting["active_uplink"].is_null());
        assert!(waiting["active"].is_null());
        assert_eq!(waiting["active_uplink_ids"], json!([]));
        let selected = settings(&c, None).unwrap().0;
        assert_eq!(selected["active_uplink"], "backup");
        assert_eq!(selected["offline"], false);
        assert_eq!(selected["active_uplink_ids"], json!(["backup"]));
        assert!(
            settings(
                &c,
                Some(Update::Single {
                    expected: Value::Null,
                    config: Value::Null
                })
            )
            .is_err()
        );
        assert!(!path(&c).exists());
        let old = selected["uplinks"].clone();
        let mut new = old.clone();
        new[0]["priority"] = json!(30);
        let save = |expected: &Value, links: &Value| {
            settings(
                &c,
                Some(
                    serde_json::from_value(json!({"expected_uplinks":expected,"uplinks":links}))
                        .unwrap(),
                ),
            )
        };
        assert!(save(&old, &json!([])).is_err());
        assert!(save(&old, &json!([old[0], old[0]])).is_err());
        assert!(!path(&c).exists());
        let pending = save(&old, &new).unwrap().0;
        assert_eq!(pending["active_uplinks"], old);
        assert_eq!(pending["restart_required"], true);
        assert!(save(&old, &old).is_err());
        let mut restarted = c.clone();
        restarted.wan = None;
        load_override(&mut restarted).unwrap();
        assert_eq!(json!(restarted.uplinks), new);
        assert_eq!(save(&new, &old).unwrap().0["restart_required"], false);
        load_override(&mut restarted).unwrap();
        assert_eq!(restarted.uplinks, c.uplinks);
    }

    #[test]
    fn private_restart_and_compare_exchange() {
        let folder = tempfile::tempdir().unwrap();
        let mut c = Config::parse(
            r#"version=1
[management]
listen="127.0.0.1:8080"
token="01234567890123456789012345678901"
[dns]
upstreams=["192.0.2.1:53"]
"#,
        )
        .unwrap();
        c.network.state_path = folder.path().join("ledger");
        let change = || {
            Some(Update::Single {
                expected: Value::Null,
                config: json!({"interface":"wan0","mode":"dhcp"}),
            })
        };
        assert!(settings(&c, change()).unwrap().0["restart_required"] == true);
        assert!(settings(&c, change()).is_err());
        assert_eq!(
            fs::metadata(path(&c)).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(
            !fs::read_to_string(path(&c))
                .unwrap()
                .contains(&c.management.token)
        );
        load_override(&mut c).unwrap();
        assert_eq!(c.wan.as_ref().unwrap().interface, "wan0");
        let expected = json!(c.wan);
        for config in [
            json!({"interface":"lo","mode":"dhcp"}),
            json!({"interface":"wan0","mode":"dhcp","password":"secret"}),
        ] {
            assert!(
                settings(
                    &c,
                    Some(Update::Single {
                        expected: expected.clone(),
                        config
                    })
                )
                .is_err()
            );
        }
        assert_eq!(settings(&c, None).unwrap().0["config"], expected);
        assert!(serde_json::from_value::<Update>(json!({"expected":null})).is_err());
        let _ = settings(
            &c,
            Some(Update::Single {
                expected,
                config: Value::Null,
            }),
        )
        .unwrap();
        load_override(&mut c).unwrap();
        assert!(c.wan.is_none());
    }
}
