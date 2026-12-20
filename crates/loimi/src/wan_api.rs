//! WAN settings. Mount all handlers behind the API bearer gate.
use crate::api::{ApiError, AppState, wan_apply};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use loimi_core::{
    Error,
    config::{Config, WanConfig, WanMode},
};
use serde::{Deserialize, Serialize};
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

fn online_path(c: &Config) -> PathBuf {
    c.network
        .state_path
        .with_added_extension("wan-settings.json")
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    wan: Option<WanConfig>,
    uplinks: Vec<loimi_core::uplinks::Uplink>,
}

impl Settings {
    fn from_config(config: &Config) -> Self {
        Self {
            wan: config.wan.clone(),
            uplinks: config.uplinks.clone(),
        }
    }

    fn install(self, config: &mut Config) {
        config.wan = self.wan;
        config.uplinks = self.uplinks;
    }
}

pub(crate) fn read_private(file: &std::path::Path) -> Result<Option<Vec<u8>>, Error> {
    let failed = || Error::new("wan_override", "cannot read private WAN configuration");
    let mut input = match File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(failed()),
    };
    let meta = input.metadata().map_err(|_| failed())?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() > 65536 {
        return Err(failed());
    }
    use std::io::Read;
    let mut bytes = Vec::new();
    (&mut input)
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| failed())?;
    if bytes.len() > 65536 {
        return Err(failed());
    }
    Ok(Some(bytes))
}

pub fn load_override(c: &mut Config) -> Result<(), Error> {
    let failed = || Error::new("wan_override", "cannot read private WAN configuration");
    let mut candidate = c.clone();
    if let Some(bytes) = read_private(&online_path(c))? {
        serde_json::from_slice::<Settings>(&bytes)
            .map_err(|_| failed())?
            .install(&mut candidate);
    } else if let Some(bytes) = read_private(&path(c))? {
        if c.uplinks.is_empty() {
            candidate.wan = serde_json::from_slice(&bytes).map_err(|_| failed())?;
        } else {
            candidate.uplinks = serde_json::from_slice(&bytes).map_err(|_| failed())?;
            if candidate.uplinks.is_empty() {
                return Err(failed());
            }
        }
    } else {
        return Ok(());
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
    ToMulti {
        expected: Value,
        uplinks: Vec<loimi_core::uplinks::Uplink>,
    },
    ToSingle {
        expected_uplinks: Vec<loimi_core::uplinks::Uplink>,
        config: Value,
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

fn update_settings(desired: &mut Config, update: Update, online: bool) -> Result<(), ApiError> {
    let conflict = || {
        ApiError::new(
            StatusCode::CONFLICT,
            "wan_conflict",
            "WAN configuration changed; reload before saving",
        )
    };
    let multi = !desired.uplinks.is_empty();
    let parse = |value| serde_json::from_value::<Option<WanConfig>>(value).map_err(|_| invalid());
    match update {
        Update::Single { expected, config } if !multi => {
            if parse(expected)? != desired.wan {
                return Err(conflict());
            }
            desired.wan = parse(config)?;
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
        Update::ToMulti { expected, uplinks } if online && !multi => {
            if parse(expected)? != desired.wan {
                return Err(conflict());
            }
            if uplinks.is_empty() {
                return Err(invalid());
            }
            desired.wan = None;
            desired.uplinks = uplinks;
        }
        Update::ToSingle {
            expected_uplinks,
            config,
        } if online && multi => {
            if expected_uplinks != desired.uplinks {
                return Err(conflict());
            }
            desired.uplinks.clear();
            desired.wan = parse(config)?;
        }
        _ => return Err(conflict()),
    }
    desired.validate().map_err(|_| invalid())
}

pub(crate) fn lock_directory(file: &std::path::Path) -> Result<File, ApiError> {
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let dir = File::open(parent).map_err(|_| storage())?;
    dir.lock().map_err(|_| storage())?;
    Ok(dir)
}

// Open a unique sibling (no stale PID file after a crash) and publish by rename.
pub(crate) fn stage(
    file: &std::path::Path,
    bytes: &[u8],
) -> Result<tempfile::NamedTempFile, ApiError> {
    if bytes.len() > 65536 {
        return Err(invalid());
    }
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(parent).map_err(|_| storage())?;
    out.write_all(bytes)
        .and_then(|_| out.as_file().sync_all())
        .map_err(|_| storage())?;
    Ok(out)
}

pub(super) struct Pending {
    pub(super) candidate: Config,
    file: PathBuf,
    dir: File,
    next: tempfile::NamedTempFile,
    previous: Option<tempfile::NamedTempFile>,
}

impl Pending {
    pub(super) fn commit(self) -> Result<(), bool> {
        self.next.persist(&self.file).map_err(|_| true)?;
        if self.dir.sync_all().is_ok() {
            return Ok(());
        }
        // A failed directory sync follows rename, so restore the previous name
        // before reporting that the configuration was rolled back.
        let restored = match self.previous {
            Some(old) => old.persist(&self.file).is_ok(),
            None => fs::remove_file(&self.file).is_ok(),
        };
        Err(restored && self.dir.sync_all().is_ok())
    }
}

pub(super) fn prepare(active: &Config, update: Update) -> Result<Pending, ApiError> {
    let file = online_path(active);
    let dir = lock_directory(&file)?;
    let mut candidate = active.clone();
    load_override(&mut candidate).map_err(|_| storage())?;
    update_settings(&mut candidate, update, true)?;
    let bytes = serde_json::to_vec(&Settings::from_config(&candidate)).map_err(|_| storage())?;
    let next = stage(&file, &bytes)?;
    let previous = read_private(&file)
        .map_err(|_| storage())?
        .map(|old| stage(&file, &old))
        .transpose()?;
    Ok(Pending {
        candidate,
        file,
        dir,
        next,
        previous,
    })
}

#[cfg(test)]
fn settings(active: &Config, update: Option<Update>) -> Reply {
    runtime_settings(active, update, None, false, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LinkState {
    pub selected: bool,
    pub reason: &'static str,
}

// Number of main-table defaults that are not this link's own/expected route.
// `0` also covers an unobservable link; callers must not read it as proof of
// absence. The same field is emitted on each `uplink_status` row.
fn foreign_defaults(observation: &Value) -> u32 {
    observation["foreign_defaults"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0)
}

fn runtime_settings(
    active: &Config,
    update: Option<Update>,
    weighted: Option<&std::sync::RwLock<Vec<LinkState>>>,
    waiting: bool,
    baseline: Option<&Config>,
) -> Reply {
    let multi = !active.uplinks.is_empty();
    let file = online_path(active);
    // Lock a stable inode across the read, compare and atomic replacement.
    let dir = if update.is_some() {
        Some(lock_directory(&file)?)
    } else {
        None
    };
    let mut desired = baseline.unwrap_or(active).clone();
    // Runtime projection includes the selected WAN alongside the full list.
    if baseline.is_none() && multi {
        desired.wan = None;
    }
    load_override(&mut desired).map_err(|_| storage())?;
    if let (Some(update), Some(dir)) = (update, dir) {
        update_settings(&mut desired, update, false)?;
        let (target, bytes) = if read_private(&file).map_err(|_| storage())?.is_some() {
            (file, serde_json::to_vec(&Settings::from_config(&desired)))
        } else if !desired.uplinks.is_empty() {
            (path(&desired), serde_json::to_vec(&desired.uplinks))
        } else {
            (path(&desired), serde_json::to_vec(&desired.wan))
        };
        stage(&target, &bytes.map_err(|_| storage())?)?
            .persist(&target)
            .map_err(|_| storage())?;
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
            let observation = match link.wan.mode {
                WanMode::Static => link.wan.plan().and_then(|plan| plan.status()),
                WanMode::Dhcp => loimi_core::wan_dhcp::status(&link.wan.interface),
                WanMode::Pppoe => loimi_core::pppoe::status(&link.wan.interface),
            };
            let foreign = observation.as_ref().map(foreign_defaults).unwrap_or(0);
            status.push(json!({
                "id": link.id, "selected": state.selected, "reason": state.reason,
                "foreign_defaults": foreign,
            }));
        }
        return Ok(Json(json!({
            "uplink_status": status,
            "schema_version": 1, "config": desired.wan, "active": selected.map(|link| &link.wan),
            "restart_required": desired.uplinks != active.uplinks || desired.wan.is_some(), "read_only": waiting,
            "uplinks": desired.uplinks, "active_uplinks": active.uplinks,
            "active_uplink": selected.map(|link| &link.id),
            "active_uplink_ids": ids,
            "offline": ids.is_empty(),
        })));
    }
    Ok(Json(
        json!({"schema_version":1,"config":desired.wan,"active":active.wan,"uplinks":desired.uplinks,"active_uplinks":[],"read_only":waiting,"restart_required":desired.wan!=active.wan || !desired.uplinks.is_empty()}),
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
            state.wan_apply.as_deref().map(wan_apply::Control::baseline),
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
        let save = || {
            runtime_settings(
                &state.wan,
                Some(update),
                state.weighted_enabled.as_deref(),
                state.waiting,
                state.wan_apply.as_deref().map(wan_apply::Control::baseline),
            )
        };
        match &state.wan_apply {
            Some(control) => control.save(save),
            None => save(),
        }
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
            state.wan_apply.as_deref().map(wan_apply::Control::baseline),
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

pub(crate) async fn apply_status(State(state): State<AppState>) -> Reply {
    let Some(control) = state.wan_apply else {
        return Err(unavailable());
    };
    run(move || Ok(Json(json!(control.operation())))).await
}

pub(crate) async fn apply(
    State(state): State<AppState>,
    body: Result<Json<Update>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Json(update) = body.map_err(|_| invalid())?;
    let Some(control) = state.wan_apply else {
        return Err(unavailable());
    };
    let response = run(move || Ok(Json(json!(control.submit(update)?)))).await?;
    Ok((StatusCode::ACCEPTED, response))
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "wan_apply",
        "online WAN changes require serve --start-lan",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn online_apply_needs_a_managed_gateway_and_bearer() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        let router = crate::api::build_router(&config).unwrap();
        for (token, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (
                Some(config.management.token.as_str()),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ] {
            let mut req =
                Request::post("/api/v1/wan/apply").header("content-type", "application/json");
            if let Some(token) = token {
                req = req.header("authorization", format!("Bearer {token}"));
            }
            let response = router
                .clone()
                .oneshot(
                    req.body(Body::from(r#"{"expected":null,"config":null}"#))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
        }
        assert!(!online_path(&config).exists());
    }

    #[test]
    fn discard_and_commit_cross_mode_wan_settings() {
        let dir = tempfile::tempdir().unwrap();
        let base = test_config(dir.path());
        let links =
            json!([{ "id": "first", "priority": 10, "wan": {"interface":"wan0", "mode":"dhcp"}}]);
        let to_multi = || serde_json::from_value(json!({"expected":null,"uplinks":links})).unwrap();
        let apply = prepare(&base, to_multi()).unwrap();
        let mut readback = base.clone();
        load_override(&mut readback).unwrap();
        assert!(readback.uplinks.is_empty());
        drop(apply);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        prepare(&base, to_multi()).unwrap().commit().unwrap();
        load_override(&mut readback).unwrap();
        assert_eq!(readback.uplinks[0].id, "first");
        assert_eq!(
            fs::metadata(online_path(&base))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(prepare(&base, to_multi()).err().unwrap().status_code(), 409);
        let to_single = serde_json::from_value(json!({"expected_uplinks":readback.uplinks,"config":{"interface":"wan1","mode":"dhcp"}})).unwrap();
        prepare(&base, to_single).unwrap().commit().unwrap();
        load_override(&mut readback).unwrap();
        assert!(readback.uplinks.is_empty());
        assert_eq!(readback.wan.unwrap().interface, "wan1");
    }

    fn test_config(dir: &std::path::Path) -> Config {
        let mut config = Config::parse(
            r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns { upstream "192.0.2.1:53"; }
"#,
        )
        .unwrap();
        config.network.state_path = dir.join("ledger");
        config
    }
    #[test]
    fn multi_uplink_ignores_override_and_reports_runtime_selection() {
        let folder = tempfile::tempdir().unwrap();
        let mut c = Config::parse(
            r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns { upstream "192.0.2.1:53"; }
uplink "primary" {
    priority 10
    wan { interface "wan0"; mode "dhcp"; }
}
uplink "backup" {
    priority 20
    wan { interface "wan1"; mode "dhcp"; }
}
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
        let snapshot = || {
            runtime_settings(&c, None, Some(&routes), false, None)
                .unwrap()
                .0
        };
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
        let waiting = runtime_settings(&c, None, None, true, None).unwrap().0;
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
            r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns { upstream "192.0.2.1:53"; }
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
