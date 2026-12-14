use crate::api::Component as ApiComponent;
use crate::api::*;
use crate::write::Operation;
use crate::write_ui::{ConfigDrawer, ConfirmDialog, DialogSpec, OperationView};

use crate::write::tab_stop;
use leptos::ev::KeyboardEvent;
use leptos::*;
use std::sync::Arc;
use wasm_bindgen::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone)]
pub(crate) enum Evidence {
    Component(ApiComponent),
    None,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(ApiFailure),
}

#[derive(Clone, Copy)]
pub(crate) struct AppContext {
    pub(crate) token: RwSignal<Option<String>>,
    pub(crate) route: RwSignal<String>,
    pub(crate) query: RwSignal<String>,
    pub(crate) reload: RwSignal<u32>,
    pub(crate) status: RwSignal<Load<Status>>,
    pub(crate) interfaces: RwSignal<Load<Interfaces>>,
    pub(crate) evidence: RwSignal<Evidence>,
    pub(crate) theme: RwSignal<Theme>,
    pub(crate) credential_error: RwSignal<Option<String>>,
    pub(crate) shell_error: RwSignal<Option<String>>,
    /// The operation shown at /operations/<op_id>; route changes clear it.
    pub(crate) operation: RwSignal<Load<Operation>>,
    /// CSS px width of the viewport; below 1024 the write entry is not rendered.
    pub(crate) viewport: RwSignal<u32>,
    /// The modal confirmation, when a medium/high-risk action is being confirmed.
    pub(crate) dialog: RwSignal<Option<DialogSpec>>,
    /// False once the gateway has proved it has no idempotency-key re-query.
    pub(crate) key_requery: RwSignal<bool>,
    /// The idempotency key of a submit whose outcome this session cannot account
    /// for. While it is set, no write surface may plan or submit: a new plan
    /// would mint a second key. Only a re-query by this key clears it.
    pub(crate) unresolved_key: RwSignal<Option<String>>,
    /// What the last shell-level re-query by the unresolved key reported. It is
    /// never an outcome: only the operation record resolves the key.
    pub(crate) requery_note: RwSignal<Option<String>>,
    /// The last measured answer to "can this page persist the unresolved-key
    /// lock?" Every write surface reads this signal, so one measurement keeps
    /// the form and the shell notice from disagreeing, and a re-measure after a
    /// failed write is seen everywhere at once.
    pub(crate) storage_health: RwSignal<crate::write::StorageHealth>,
    /// `GET /api/v1/lan/status`: the LAN lifecycle observation.
    pub(crate) lan: RwSignal<Load<crate::lan::LanStatus>>,
    /// `GET /api/v1/lan/leases`: read-only lease evidence, fetched beside it.
    pub(crate) lan_leases: RwSignal<Load<crate::lan::LanLeases>>,
    /// What the last LAN lifecycle attempt reported. It lives in the shell, not
    /// in the LAN view: a lifecycle response replaces the whole observation, and a
    /// component-local note would be wiped by exactly the re-render that has to
    /// show it.
    pub(crate) lan_action: RwSignal<Option<String>>,
    /// `GET /api/v1/lan/config`: the read-only plan projection. Its `enabled` is
    /// the authoritative answer to "is this slice configured"; the lifecycle word
    /// alone cannot answer it, because a configured-but-stopped slice reports
    /// `已停用` + `lan_disabled`.
    pub(crate) lan_config: RwSignal<Load<crate::lan::LanConfig>>,
    /// A lifecycle call whose outcome the gateway could not state
    /// (`503 lan_outcome_unknown`, or `409 lifecycle_busy`).
    ///
    /// It lives in the shell for the same reason [`AppContext::lan_action`] does:
    /// it must outlive the re-renders it causes. While it is set, every lifecycle
    /// control on the LAN view is refused and the only exit is a status read —
    /// a retry here would be a second decision for one unanswered call.
    pub(crate) lan_unknown: RwSignal<Option<crate::lan::UnknownOutcome>>,
    /// Whether the store currently holds the lock this page is showing.
    ///
    /// A lock that is only in this page's memory dies with the document and comes
    /// back unlocked while the call it guards is still unanswered, so this flag is
    /// the difference between "a refresh is safe" and "a refresh would release the
    /// verbs". It is set from the result of the write itself, never from a probe:
    /// the store can lose its last free bytes between measuring and writing.
    pub(crate) lan_unknown_persisted: RwSignal<bool>,
    /// The named reason the store's LAN record could not be restored, once per
    /// page load. It is a separate signal rather than part of the LAN view's
    /// action note: entering the LAN route clears that note (a route entry is not
    /// an answer), and a dropped record would then go unmentioned on exactly the
    /// screen that has to explain why the verbs are still shut.
    pub(crate) lan_lock_note: RwSignal<Option<String>>,
    /// A lifecycle verb is out, and its answer is only coming back to this
    /// document. The shell owns it (not the LAN view) so a refresh from any route,
    /// and a view re-render, cannot lose the one fact that makes the refresh
    /// dangerous.
    pub(crate) lan_in_flight: RwSignal<bool>,
}

#[rustfmt::skip]
pub fn mount() {
    console_error_panic_hook::set_once();
    let route = window().location().pathname().unwrap_or_else(|_| "/".into());
    if route == "/" { let _ = window().history().ok().map(|h| h.replace_state_with_url(&JsValue::NULL, "", Some("/overview"))); }
    let token = RwSignal::new(read_token());
    // The lock is restored from the store, not from this page's memory: a refresh
    // must come back locked, and the record is the only thing that outlives the
    // document. One read (`read_lan_unknown`) carries the shape and schema rules,
    // so every entry into the app meets the same ones — and it reports a refused
    // record separately, because a lock this tab cannot use is not the same fact as
    // no lock at all.
    let restored_lan = read_lan_unknown();
    let app = AppContext {
        token, route: RwSignal::new(if route == "/" { "/overview".into() } else { route }),
        query: RwSignal::new(window().location().search().unwrap_or_default()),
        reload: RwSignal::new(0), status: RwSignal::new(Load::Idle), interfaces: RwSignal::new(Load::Idle),
        evidence: RwSignal::new(Evidence::None), theme: RwSignal::new(read_theme()),
        credential_error: RwSignal::new(None), shell_error: RwSignal::new(None),
        operation: RwSignal::new(Load::Idle), viewport: RwSignal::new(current_viewport()),
        dialog: RwSignal::new(None), key_requery: RwSignal::new(true),
        unresolved_key: RwSignal::new(read_unresolved_key()),
        requery_note: RwSignal::new(None),
        storage_health: RwSignal::new(storage_probe()),
        lan: RwSignal::new(Load::Idle),
        lan_leases: RwSignal::new(Load::Idle),
        lan_config: RwSignal::new(Load::Idle),
        lan_unknown: RwSignal::new(restored_lan.unknown.clone()),
        lan_unknown_persisted: RwSignal::new(restored_lan.unknown.is_some()),
        lan_lock_note: RwSignal::new(restored_lan.refused.map(str::to_string)),
        lan_in_flight: RwSignal::new(false),
        lan_action: RwSignal::new(None),
    };
    provide_context(app);
    on_popstate(app);
    // Two hazards share one guard slot, because a document has one `onbeforeunload`.
    // They are both "this lock dies with the document": the write path's
    // unpersisted idempotency key, and the LAN unknown-outcome lock. The guard is
    // registered only while one of them is real and dropped the moment neither is,
    // so it never becomes a routine obstacle to leaving the page, and the slot
    // keeps a repeated measurement from stacking handlers.
    let unload_guard = StoredValue::new(None::<Closure<dyn Fn(web_sys::Event) -> JsValue>>);
    create_effect(move |_| {
        // One precedence rule for all three, so the guard never names the milder
        // fact while a worse one is true: an in-flight call outranks an
        // unpersisted LAN lock, which outranks the write path's key hazard.
        let hazard = crate::lan::unload_hazard(
            app.storage_health.get().refresh_hazard(),
            app.lan_unknown.get().and_then(|unknown| {
                crate::lan::lan_lock_hazard(&unknown, app.lan_unknown_persisted.get())
            }),
            crate::lan::lan_call_hazard(app.lan_in_flight.get()),
        );
        unload_guard.update_value(|slot| {
            *slot = hazard.map(|hazard| {
                let handler = Closure::<dyn Fn(web_sys::Event) -> JsValue>::new(move |_| JsValue::from_str(hazard));
                window().set_onbeforeunload(Some(handler.as_ref().unchecked_ref::<js_sys::Function>()));
                handler
            });
            window().set_onbeforeunload(
                slot.as_ref().map(|handler| handler.as_ref().unchecked_ref::<js_sys::Function>()),
            );
        });
    });
    let viewport = app.viewport;
    let resize = Closure::<dyn Fn(web_sys::Event)>::new(move |_| viewport.set(current_viewport()));
    let _ = window().add_event_listener_with_callback("resize", resize.as_ref().unchecked_ref());
    resize.forget();
    create_effect(move |previous: Option<String>| {
        let authenticated = app.token.get().is_some();
        let route = app.route.get();
        let _ = app.reload.get();
        // A different route must never show the previous route's operation.
        if previous.as_deref() != Some(route.as_str()) { app.operation.set(Load::Idle); }
        // Signing out is not an answer to an unanswered lifecycle call: the lock
        // and its record survive, so signing in again cannot become a way to get
        // the verbs back. Only a moved status observation clears it.
        if !authenticated { app.status.set(Load::Idle); app.interfaces.set(Load::Idle); app.lan.set(Load::Idle); app.lan_leases.set(Load::Idle); app.lan_config.set(Load::Idle); app.lan_action.set(None); return route; }
        let target = route.clone();
        spawn_local(async move { load_current(app, &target).await; });
        route
    });
    mount_to_body(|| view! { <App/> });
}

/// Back/forward must drive the same route and query state as a click does;
/// without this the URL changes underneath a view that never re-renders.
fn on_popstate(app: AppContext) {
    let handler = Closure::<dyn Fn(web_sys::Event)>::new(move |_| {
        let path = window()
            .location()
            .pathname()
            .unwrap_or_else(|_| "/".into());
        app.route.set(if path == "/" {
            "/overview".into()
        } else {
            path
        });
        app.query
            .set(window().location().search().unwrap_or_default());
        app.evidence.set(Evidence::None);
        app.reload.update(|n| *n += 1);
    });
    let _ = window().add_event_listener_with_callback("popstate", handler.as_ref().unchecked_ref());
    handler.forget();
}

pub(crate) fn window() -> web_sys::Window {
    web_sys::window().expect("browser window")
}
pub(crate) fn storage() -> Option<web_sys::Storage> {
    window().session_storage().ok().flatten()
}

/// Measure whether sessionStorage can hold the unresolved-key lock, now.
///
/// The probe writes a value of exactly the length and shape a minted idempotency
/// key has, then reads it back and removes it. Asking with a shorter placeholder
/// would answer a different question: a store with a few bytes left accepts `1`
/// and then refuses the lock that an unaccounted submit needs, so the page would
/// report Ready and lose the lock exactly when it must not. When the key-length
/// write is rejected, a one-byte write tells "no room for a key" (`Partial`)
/// from "no writes at all" (`Unwritable`), because the two need different
/// answers from the operator. That fallback writes the same slot the attempt
/// did, so only the value's length differs between the two writes.
pub(crate) fn storage_probe() -> crate::write::StorageHealth {
    use crate::write::{STORAGE_PROBE_SLOT, StorageHealth, storage_probe_value};
    let Some(storage) = storage() else {
        return StorageHealth::Unavailable;
    };
    let value = storage_probe_value();
    if storage.set_item(STORAGE_PROBE_SLOT, &value).is_err() {
        let short_fits = storage.set_item(STORAGE_PROBE_SLOT, "1").is_ok();
        let _ = storage.remove_item(STORAGE_PROBE_SLOT);
        return if short_fits {
            StorageHealth::Partial
        } else {
            StorageHealth::Unwritable
        };
    }
    // Read it back before removing it: a store that silently drops the value is
    // not one the lock can rely on.
    let round_trip = storage
        .get_item(STORAGE_PROBE_SLOT)
        .ok()
        .flatten()
        .as_deref()
        == Some(value.as_str());
    let removed = storage.remove_item(STORAGE_PROBE_SLOT).is_ok();
    if !round_trip || !removed {
        return StorageHealth::Unwritable;
    }
    StorageHealth::Ready
}

/// The store's state as this page must act on it.
///
/// The probe alone is not enough: this page may be holding a lock that never
/// reached the store. A lock in memory that the store does not hold is the
/// `LockUnpersisted` state whatever the probe says — re-measuring must confirm
/// that hazard, never talk the page out of it — because a refresh would drop the
/// lock and let the form back in while the submit it guards is still unknown.
pub(crate) fn storage_health_now(app: AppContext) -> crate::write::StorageHealth {
    use crate::write::StorageHealth;
    if let Some(key) = app.unresolved_key.get_untracked()
        && read_unresolved_key().as_deref() != Some(key.as_str())
    {
        return StorageHealth::LockUnpersisted;
    }
    storage_probe()
}

/// Re-measure the store and publish the answer, so every surface that depends on
/// it — the write area, the shell notice — re-renders from one measurement. The
/// signal is only written when the answer changed: this runs from render
/// closures, and rewriting an unchanged value would re-run the very render that
/// measured it.
pub(crate) fn refresh_storage_health(app: AppContext) -> crate::write::StorageHealth {
    let health = storage_health_now(app);
    if app.storage_health.get_untracked() != health {
        app.storage_health.set(health);
    }
    health
}

fn read_token() -> Option<String> {
    storage()?
        .get_item("loimi.credential")
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
}
fn write_token(token: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item("loimi.credential", token);
    }
}
fn clear_token() {
    if let Some(storage) = storage() {
        let _ = storage.remove_item("loimi.credential");
    }
}

/// Where the unresolved-key lock is read from and written to. The slot name and
/// the `STORAGE_PROBE_SLOT` length it is held to live in `write`, next to the
/// probe that depends on both.
const UNRESOLVED_KEY_SLOT: &str = crate::write::UNRESOLVED_KEY_SLOT;
pub(crate) fn read_unresolved_key() -> Option<String> {
    let stored = storage()?.get_item(UNRESOLVED_KEY_SLOT).ok().flatten()?;
    // Only a key this client could have minted is restored; anything else is
    // dropped rather than turned into a lock or a re-query target.
    if crate::write::is_restorable_idempotency_key(&stored) {
        Some(stored)
    } else {
        if let Some(storage) = storage() {
            let _ = storage.remove_item(UNRESOLVED_KEY_SLOT);
        }
        None
    }
}

/// Set or clear the persisted lock, and hold the page to what actually happened.
///
/// A health probe is necessary but not sufficient: the store can lose its last
/// free bytes between the probe and this write. So the write's own result decides
/// the state. The lock itself is applied either way — an unaccounted submit must
/// stop the form even when it cannot be persisted — and a failed write is named
/// as `LockUnpersisted` instead of being swallowed, because from that moment a
/// refresh would release the lock while the outcome is still unknown.
pub(crate) fn set_unresolved_key(app: AppContext, key: Option<String>) {
    use crate::write::StorageHealth;
    let key = key.filter(|key| crate::write::is_restorable_idempotency_key(key));
    let mut lock_unpersisted = false;
    match (key.as_deref(), storage()) {
        (Some(key), Some(storage)) => {
            // The write that matters decides the state, not an earlier probe: the
            // store can lose its last free bytes in between.
            lock_unpersisted = storage.set_item(UNRESOLVED_KEY_SLOT, key).is_err();
        }
        (Some(_), None) => lock_unpersisted = true,
        (_, Some(storage)) => {
            // Resolving is not a write: the store only has to drop the slot. A
            // refusal is reported, because a stale slot would come back after a
            // refresh as a lock nobody can account for.
            if storage.remove_item(UNRESOLVED_KEY_SLOT).is_err() {
                app.shell_error.set(Some(
                    "未能清除已解决的幂等 key：刷新后该锁可能重新出现。请关闭该标签页后再继续。"
                        .into(),
                ));
            }
        }
        (_, None) => {}
    }
    // Publish the lock first: the measurement below reads it back from the store
    // to decide whether this page is holding a lock it could not persist.
    app.unresolved_key.set(key);
    let health = if lock_unpersisted {
        StorageHealth::LockUnpersisted
    } else {
        storage_health_now(app)
    };
    if app.storage_health.get_untracked() != health {
        app.storage_health.set(health);
    }
}
/// The lock as the store holds it, plus what the page must say about a record it
/// could not use.
struct StoredLanLock {
    unknown: Option<crate::lan::UnknownOutcome>,
    /// The named reason a present-but-unusable record must be reported. `None` when
    /// the store held nothing, held a record this page restored, or held a record
    /// this page removed without argument.
    refused: Option<&'static str>,
}

/// Read the LAN unknown-outcome lock from sessionStorage.
///
/// This is the function that decides whether a refresh comes back locked. A record
/// is restored only when it is one this client could have written: the schema, the
/// `(stage, kind)` pair and the baseline are all checked by
/// `lan::decode_unknown_record`, and anything else is removed *and named*, because
/// a stale unusable record would otherwise sit there into the next load while the
/// screen said nothing.
///
/// The removal's own result is reported, not assumed: a record the store will not
/// let this page delete comes back on the next refresh, so "已丢弃" would be a false
/// claim about the store. That is the difference between the two sentences, and it
/// is why this returns a reason rather than a boolean.
fn read_lan_unknown() -> StoredLanLock {
    let Some(storage) = storage() else {
        return StoredLanLock {
            unknown: None,
            refused: None,
        };
    };
    let Some(stored) = storage.get_item(LAN_UNKNOWN_SLOT).ok().flatten() else {
        return StoredLanLock {
            unknown: None,
            refused: None,
        };
    };
    if let Some(unknown) = crate::lan::decode_unknown_record(&stored) {
        return StoredLanLock {
            unknown: Some(unknown),
            refused: None,
        };
    }
    let removed = storage.remove_item(LAN_UNKNOWN_SLOT).is_ok()
        && storage.get_item(LAN_UNKNOWN_SLOT).ok().flatten().is_none();
    StoredLanLock {
        unknown: None,
        refused: Some(if removed {
            crate::lan::LAN_LOCK_RECORD_REFUSED
        } else {
            crate::lan::LAN_LOCK_RECORD_STUCK
        }),
    }
}

const LAN_UNKNOWN_SLOT: &str = crate::lan::LAN_UNKNOWN_SLOT;

/// Publish the LAN lock, and hold the page to whether the store really has it.
///
/// The write's own result decides `lan_unknown_persisted`, never the probe: the
/// store can lose its last free bytes between measuring and writing, and a lock
/// the store did not take is exactly the one a refresh would release. The lock is
/// applied either way — an unanswered lifecycle call must keep every verb shut even
/// when the lock cannot outlive the document — and the hazard is named instead of
/// being swallowed.
///
/// Clearing is a removal, and a failed removal is reported: a lock the store keeps
/// would come back after a refresh as a lock nobody can account for, which is the
/// same trap the unresolved idempotency key avoids.
pub(crate) fn set_lan_unknown(app: AppContext, unknown: Option<crate::lan::UnknownOutcome>) {
    let encoded = unknown.as_ref().and_then(crate::lan::encode_unknown_record);
    let persisted = match (&encoded, storage()) {
        (Some(record), Some(storage)) => storage.set_item(LAN_UNKNOWN_SLOT, record).is_ok(),
        (None, Some(storage)) if unknown.is_some() => {
            // No record can be written for this lock — it has no baseline to
            // compare a read against — so the store must not keep an older one that
            // would restore as a different lock.
            let _ = storage.remove_item(LAN_UNKNOWN_SLOT);
            false
        }
        (None, Some(storage)) => {
            if storage.remove_item(LAN_UNKNOWN_SLOT).is_err() {
                app.shell_error.set(Some(
                    "未能清除已解除的 LAN 未知态锁：刷新后该锁可能重新出现。请关闭该标签页后再继续。".into(),
                ));
            }
            false
        }
        (_, None) => false,
    };
    // Publish before the persisted flag: the hazard notice reads both, and a page
    // that showed the lock without its hazard would claim the refresh is safe.
    app.lan_unknown.set(unknown);
    app.lan_unknown_persisted.set(persisted);
}

fn read_theme() -> Theme {
    let value = window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item("loimi.theme").ok().flatten());
    match value.as_deref() {
        Some("light") => Theme::Light,
        Some("dark") => Theme::Dark,
        _ => Theme::System,
    }
}
pub(crate) fn current_viewport() -> u32 {
    window()
        .inner_width()
        .ok()
        .and_then(|width| width.as_f64())
        .map(|width| width as u32)
        .unwrap_or(1440)
}

pub(crate) fn navigate(app: AppContext, path: &str) {
    app.route.set(path.into());
    app.evidence.set(Evidence::None);
    app.query.set(String::new());
    if path == "/" {
        let _ = window()
            .history()
            .ok()
            .map(|h| h.replace_state_with_url(&JsValue::NULL, "", Some("/overview")));
    } else {
        let _ = window()
            .history()
            .ok()
            .map(|h| h.push_state_with_url(&JsValue::NULL, "", Some(path)));
    }
    app.reload.update(|n| *n += 1);
}
pub(crate) fn update_query_panel(
    app: AppContext,
    view: &str,
    selected: Option<&str>,
    panel: Option<&str>,
) {
    let mut query = match (view, selected) {
        ("table", None) => "?view=table".to_string(),
        (_, Some(id)) => format!("?view={view}&if={id}"),
        _ => format!("?view={view}"),
    };
    // The drawer mode is part of the address: it survives reload and back.
    if let (Some(_), Some(panel)) = (selected, panel) {
        query.push_str(&format!("&panel={panel}"));
    }
    let url = format!("/network/interfaces{query}");
    let _ = window()
        .history()
        .ok()
        .map(|h| h.replace_state_with_url(&JsValue::NULL, "", Some(&url)));
    app.query.set(query);
}
pub(crate) fn update_query(app: AppContext, view: &str, selected: Option<&str>) {
    update_query_panel(app, view, selected, None)
}

/// Close whichever drawer is open and drop its selection from the address.
pub(crate) fn close_drawer(app: AppContext) {
    let view = query()
        .get("view")
        .cloned()
        .unwrap_or_else(|| "table".into());
    update_query_panel(app, &view, None, None);
    app.evidence.set(Evidence::None);
}

/// Go to an interface, in the detail or the config mode of its drawer.
pub(crate) fn open_interface(app: AppContext, id: &str, panel: &str) {
    let query = format!("?view=table&if={id}&panel={panel}");
    app.route.set("/network/interfaces".into());
    app.evidence.set(Evidence::None);
    app.query.set(query.clone());
    let _ = window().history().ok().map(|h| {
        h.push_state_with_url(
            &JsValue::NULL,
            "",
            Some(&format!("/network/interfaces{query}")),
        )
    });
    app.reload.update(|n| *n += 1);
}

async fn load_current(app: AppContext, route: &str) {
    let Some(token) = app.token.get() else {
        return;
    };
    match route {
        "/overview" | "/" => {
            app.status.set(Load::Loading);
            match crate::api::status(&token).await {
                Ok(value)
                    if has_observation(&value.captured_at, &value.source_revision, &value) =>
                {
                    app.status.set(Load::Ready(value))
                }
                Ok(_) => app.status.set(Load::Failed(missing_observation())),
                Err(error) => {
                    app.status.set(Load::Failed(error.clone()));
                    handle_failure(app, error);
                }
            }
        }
        "/network/interfaces" => {
            app.interfaces.set(Load::Loading);
            match crate::api::interfaces(&token).await {
                Ok(value)
                    if has_observation(&value.captured_at, &value.source_revision, &value) =>
                {
                    app.interfaces.set(Load::Ready(value))
                }
                Ok(_) => app.interfaces.set(Load::Failed(missing_observation())),
                Err(error) => {
                    app.interfaces.set(Load::Failed(error.clone()));
                    handle_failure(app, error);
                }
            }
        }
        "/lan" => {
            app.lan.set(Load::Loading);
            app.lan_leases.set(Load::Loading);
            app.lan_config.set(Load::Loading);
            app.lan_action.set(None);
            // `lan_unknown` is deliberately *not* cleared here: entering the route
            // is not an answer to the unanswered call. A status read resolves it.
            // The configuration projection decides whether a lifecycle control
            // may exist at all, so it is read before the lifecycle word is shown.
            match crate::lan::config(&token).await {
                Ok(value)
                    if has_observation(&value.captured_at, &value.source_revision, &value) =>
                {
                    app.lan_config.set(Load::Ready(value))
                }
                Ok(_) => app.lan_config.set(Load::Failed(missing_observation())),
                Err(error) => {
                    app.lan_config.set(Load::Failed(error.clone()));
                    handle_failure(app, error);
                }
            }
            match crate::lan::status(&token).await {
                Ok(value)
                    if has_observation(&value.captured_at, &value.source_revision, &value) =>
                {
                    // A status observation is the *only* exit from an unknown
                    // lifecycle outcome (see `AppContext::lan_unknown`) — and it
                    // resolves the lock only when it moved. The rule lives in
                    // `lan::after_status_read` so this route, the card's exit button
                    // and the toolbar refresh all apply one rule and none of them can
                    // claim an outcome the gateway did not report.
                    if let Some(unknown) = app.lan_unknown.get_untracked() {
                        let (resolved, sentence) =
                            crate::lan::after_status_read(&unknown, &value.state, &value.reason);
                        // Answer first, then release the lock, so no render shows
                        // an unlock without the sentence that explains it.
                        app.lan_action.set(Some(format!(
                            "{sentence} 网关返回：{} （{}）",
                            value.state, value.reason
                        )));
                        if resolved {
                            // The store's record goes with the lock: a slot left
                            // behind would restore as a lock nobody can account for.
                            set_lan_unknown(app, None);
                        }
                    }
                    app.lan.set(Load::Ready(value))
                }
                Ok(_) => app.lan.set(Load::Failed(missing_observation())),
                Err(error) => {
                    app.lan.set(Load::Failed(error.clone()));
                    handle_failure(app, error);
                }
            }
            // The lease surface is a separate observation: it is fetched even if
            // the status read failed, because an unopened book is itself evidence.
            match crate::lan::leases(&token).await {
                Ok(value)
                    if has_observation(&value.captured_at, &value.source_revision, &value) =>
                {
                    app.lan_leases.set(Load::Ready(value))
                }
                Ok(_) => app.lan_leases.set(Load::Failed(missing_observation())),
                Err(error) => {
                    app.lan_leases.set(Load::Failed(error.clone()));
                    handle_failure(app, error);
                }
            }
        }
        route if route.starts_with("/operations/") => {
            app.operation.set(Load::Loading);
            let id = route.trim_start_matches("/operations/").to_owned();
            match crate::write::operation(&token, &id).await {
                Ok(value)
                    if has_observation(&value.captured_at, &value.source_revision, &value) =>
                {
                    app.operation.set(Load::Ready(value))
                }
                Ok(_) => app.operation.set(Load::Failed(missing_observation())),
                Err(error) => {
                    app.operation.set(Load::Failed(error.clone()));
                    handle_failure(app, error);
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn handle_failure(app: AppContext, error: ApiFailure) {
    if error.denied() {
        clear_token();
        app.token.set(None);
        app.status.set(Load::Idle);
        app.interfaces.set(Load::Idle);
        app.lan.set(Load::Idle);
        app.lan_leases.set(Load::Idle);
        app.lan_config.set(Load::Idle);
        app.lan_action.set(None);
        app.credential_error.set(Some(
            if error.status == Some(403) {
                "已认证但无权限（403）。v0.1.0 无权限申请路径。"
            } else {
                "令牌被拒绝（401）。令牌无效或已轮换。"
            }
            .into(),
        ));
    }
}

#[component]
#[rustfmt::skip]
fn App() -> impl IntoView {
    let app = use_context::<AppContext>().unwrap();
    view! {
        <a class="skip-link" href="#main">"跳转到主内容"</a>
        <header class="appbar">
            <a class="brand" href="/overview" on:click=move |e| { e.prevent_default(); navigate(app, "/overview"); }>"Loimi"</a>
            <span class="appbar-title">{move || page_title(&app.route.get())}</span>
            <div class="appbar-actions">
                <ThemeControl app/>
                <button class="button ghost" on:click=move |_| logout(app)>"退出"</button>
            </div>
        </header>
        <div class="shell">
            <SideNav app/>
            <main id="main" tabindex="-1">
                {move || if let Some(error) = app.shell_error.get() { view! { <Notice tone="danger" title="操作未完成">{error.clone()}</Notice> }.into_view() } else { view! {}.into_view() }}
                // A submit nobody has accounted for outlives the page that sent it:
                // after a refresh this is where the lock and the only exit are found,
                // whatever route is open.
                {move || {
                    if app.token.get().is_none() { return view! {}.into_view(); }
                    let Some(key) = app.unresolved_key.get() else { return view! {}.into_view(); };
                    let click_key = key.clone();
                    view! {
                        <div id="unresolved-key-notice" class="notice warn" role="status">
                            <div>
                                <strong>"上一次提交的结果仍未确认"</strong>
                                <div>
                                    <p>"幂等 key（非秘密）：" <span class="mono">{key}</span></p>
                                    <p>"写入口已锁定：不得换 key 再提交，也不得重新生成计划。唯一出口是按原幂等 key 重查。"</p>
                                    // The lock is in memory, not in the store: a
                                    // refresh would drop it and come back Ready
                                    // with the outcome still unaccounted for.
                                    {move || app.storage_health.get().refresh_hazard().map(|hazard| view! {
                                        <p id="unresolved-key-unpersisted" class="field-error" role="alert">{hazard}</p>
                                    })}
                                    <button class="button secondary" type="button" id="shell-requery-by-key"
                                            on:click=move |_| crate::write_ui::requery_unresolved_key(app, click_key.clone())>"按原幂等 key 重查"</button>
                                    {move || app.requery_note.get().map(|note| view! { <p class="field-error">{note}</p> })}
                                </div>
                            </div>
                        </div>
                    }.into_view()
                }}
                // The answer to a LAN read is announced here, outside the lock
                // notice, so resolving the lock does not also delete the sentence
                // that says the observation moved. On /lan the card owns this
                // announcement, so the surface is decided once, by one rule.
                {move || {
                    let route = app.route.get();
                    let locked = app.lan_unknown.get().is_some();
                    if !crate::lan::shell_announces_lan_answer(&route, locked) {
                        return view! {}.into_view();
                    }
                    match app.lan_action.get() {
                        Some(note) => view! {
                            <p id="lan-unknown-shell-note" class="meta" role="status">{note}</p>
                        }.into_view(),
                        None => view! {}.into_view(),
                    }
                }}
                // A discarded LAN record is named once, on the page that discarded
                // it. It explains why the verbs are shut without a card to read,
                // and it never suggests pressing one: the hand-check is the CLI read.
                {move || app.lan_lock_note.get().map(|note| view! {
                    <div id="lan-lock-record-refused" class="notice info" role="status"><div>
                        <strong>"LAN 未知态记录无法用于判定"</strong>
                        <p>{note}</p>
                    </div></div>
                })}
                // The LAN unknown-outcome lock outlives the document that set it, so
                // it must be visible — with its one exit — on *every* route, not only
                // on /lan. The card owns the exit while it renders; this notice takes
                // it only when the card cannot (another route, or a LAN view whose
                // status or configuration projection is not an observation), so the
                // lock always has exactly one exit and never two competing ones.
                {move || {
                    if app.token.get().is_none() { return view! {}.into_view(); }
                    let Some(unknown) = app.lan_unknown.get() else { return view! {}.into_view(); };
                    let owner = crate::lan::exit_owner(
                        &app.route.get(),
                        matches!(app.lan.get(), Load::Ready(ref value) if has_observation(&value.captured_at, &value.source_revision, value)),
                        matches!(app.lan_config.get(), Load::Ready(ref value) if has_observation(&value.captured_at, &value.source_revision, value)),
                    );
                    if owner == crate::lan::LanExitOwner::Card { return view! {}.into_view(); }
                    let shell_exit = unknown.clone();
                    view! {
                        <div id="lan-unknown-shell-notice" class="notice warn" role="status"><div>
                            <strong>"LAN 生命周期调用结果未知：不提供重试入口"</strong>
                            <p>"stage（网关命名的环节）：" <span class="mono">{unknown.stage.clone()}</span></p>
                            <p>"未答复的动词（本页记录）："
                                <span class="mono">{unknown.verb_label().map(str::to_string)
                                    .unwrap_or_else(|| "—（记录未提供）".into())}</span></p>
                            <p>"生命周期动词已锁定：不得换动词再发送。「重新查询」是读取 status，不是重试；唯一出口是读一次 status。"</p>
                            <p id="lan-unknown-shell-operator-action">"运维动作（网关公布）："
                                <span class="mono">{unknown.operator_action_label().map(str::to_string)
                                    .unwrap_or_else(|| crate::lan::UNKNOWN_NO_OPERATOR_ACTION.into())}</span></p>
                            <p id="lan-unknown-shell-restart-limit"
                               class="meta">{crate::lan::UNKNOWN_RESTART_NOT_OFFERED}</p>
                            <p id="lan-unknown-shell-self-heal-limit"
                               class="meta">{crate::lan::UNKNOWN_SELF_HEAL_LIMIT}</p>
                            {move || crate::lan::lan_lock_hazard(&unknown, app.lan_unknown_persisted.get()).map(|hazard| view! {
                                <p id="lan-unknown-shell-unpersisted" class="field-error" role="alert">{hazard}</p>
                            })}
                            <button class="button secondary" type="button" id="lan-unknown-shell-exit"
                                    on:click=move |_| crate::lan_ui::exit_lan_unknown(app, shell_exit.clone(), app.lan_action)>
                                {crate::lan::UNKNOWN_EXIT_LABEL}
                            </button>
                            // While this notice holds the lock, the answer is reported
                            // here — it is the same surface that shows the hazard, and
                            // the operator asked the question from this control.
                            {move || {
                                if !crate::lan::shell_notice_announces_answer(&app.route.get(), true) {
                                    return view! {}.into_view();
                                }
                                match app.lan_action.get() {
                                    Some(note) => view! { <p id="lan-unknown-shell-notice-note" class="field-error">{note}</p> }.into_view(),
                                    None => view! {}.into_view(),
                                }
                            }}

                        </div></div>
                    }.into_view()
                }}
                {move || match app.token.get() {
                    None => view! { <CredentialGate app/> }.into_view(),
                    Some(_) => view! { <Authenticated app/> }.into_view(),
                }}
            </main>
        </div>
        <footer>"Loimi " {env!("CARGO_PKG_VERSION")} " · " {move || build_footer(app.status.get())}</footer>
        <Drawer app/>
        {ConfirmDialog(app)}
    }
}

fn page_title(route: &str) -> &'static str {
    match route {
        "/network/interfaces" => "接口与链路 / Interfaces",
        "/dns/resolve" => "查询 / DNS resolve",
        "/wan" => "WAN / 外网接入",
        "/lan" => "LAN / 网关上网切片",
        route if route.starts_with("/operations/") => "operation 详情 / Operation detail",
        _ => "总览 / Overview",
    }
}

fn build_footer(status: Load<Status>) -> String {
    match status {
        Load::Ready(s) => format!("构建 {}", s.version),
        _ => "构建号未提供".into(),
    }
}

#[component]
#[rustfmt::skip]
fn Authenticated(app: AppContext) -> impl IntoView {
    let reload: Arc<dyn Fn()> = Arc::new(move || app.reload.update(|n| *n += 1));
    view! {
        {move || match app.route.get().as_str() {
            "/overview" | "/" => view! { <Overview app reload=reload.clone()/> <crate::proxy_ui::ProxyStatus app/> }.into_view(),
            "/network/interfaces" => view! { <NetworkView app reload=reload.clone()/> }.into_view(),
            "/dns/resolve" => view! { <DnsView/> }.into_view(),
            "/wan" => view! { <crate::wan_ui::WanView app/> <crate::maintenance_ui::Maintenance/> }.into_view(),
            "/lan" => view! { <crate::lan_ui::LanView app reload=reload.clone()/> }.into_view(),
            route if route.starts_with("/operations/") => OperationView(app, route.trim_start_matches("/operations/").to_owned()).into_view(),
            _ => view! { <NotFound/> }.into_view(),
        }}
    }
}

#[component]
#[rustfmt::skip]
fn SideNav(app: AppContext) -> impl IntoView {
    let route = move || app.route.get();
    view! {
        <nav class="sidenav" aria-label="管理导航">
            <a href="/overview" aria-current=move || (route() == "/overview").then_some("page") on:click=move |e| { e.prevent_default(); navigate(app, "/overview"); }>"总览"</a>
            <span class="nav-group">"接入"</span>
            <a href="/network/interfaces" aria-current=move || (route() == "/network/interfaces").then_some("page") on:click=move |e| { e.prevent_default(); navigate(app, "/network/interfaces"); }>"接口与链路"</a>
            <span class="nav-group">"解析"</span>
            <a href="/dns/resolve" aria-current=move || (route() == "/dns/resolve").then_some("page") on:click=move |e| { e.prevent_default(); navigate(app, "/dns/resolve"); }>"查询"</a>
            <span class="nav-group">"网关"</span>
            <a href="/wan" aria-current=move || (route() == "/wan").then_some("page") on:click=move |e| { e.prevent_default(); navigate(app, "/wan"); }>"WAN"</a>
            <a href="/lan" aria-current=move || (route() == "/lan").then_some("page") on:click=move |e| { e.prevent_default(); navigate(app, "/lan"); }>"LAN"</a>
        </nav>
    }
}

#[component]
#[rustfmt::skip]
fn ThemeControl(app: AppContext) -> impl IntoView {
    let choose = move |theme| { app.theme.set(theme); apply_theme(theme); if let Ok(Some(storage)) = window().local_storage() { let _ = storage.set_item("loimi.theme", match theme { Theme::System => "system", Theme::Light => "light", Theme::Dark => "dark" }); } };
    // A radiogroup is one tab stop: arrow keys move and select, Tab leaves the group.
    let key = move |e: KeyboardEvent| {
        let order = [Theme::System, Theme::Light, Theme::Dark];
        let current = order.iter().position(|t| *t == app.theme.get()).unwrap_or(0);
        let next = match e.key().as_str() { "ArrowRight" | "ArrowDown" => Some((current + 1) % 3), "ArrowLeft" | "ArrowUp" => Some((current + 2) % 3), _ => None };
        if let Some(next) = next { e.prevent_default(); choose(order[next]); focus_tab(theme_id(order[next])); }
    };
    view! {
        <div class="theme-control" role="radiogroup" aria-label="主题" on:keydown=key>
            <button id="theme-system" role="radio" aria-checked=move || aria_flag(app.theme.get() == Theme::System) tabindex=move || radio_tab(app.theme.get() == Theme::System) on:click=move |_| choose(Theme::System)>"跟随系统"</button>
            <button id="theme-light" role="radio" aria-checked=move || aria_flag(app.theme.get() == Theme::Light) tabindex=move || radio_tab(app.theme.get() == Theme::Light) on:click=move |_| choose(Theme::Light)>"浅色"</button>
            <button id="theme-dark" role="radio" aria-checked=move || aria_flag(app.theme.get() == Theme::Dark) tabindex=move || radio_tab(app.theme.get() == Theme::Dark) on:click=move |_| choose(Theme::Dark)>"深色"</button>
        </div>
    }
}
fn radio_tab(checked: bool) -> &'static str {
    if checked { "0" } else { "-1" }
}
// ARIA flags must render "true"/"false"; a bare bool would be emitted as a
// boolean attribute whose value is the attribute name itself.
pub(crate) fn aria_flag(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}
fn theme_id(theme: Theme) -> &'static str {
    match theme {
        Theme::System => "theme-system",
        Theme::Light => "theme-light",
        Theme::Dark => "theme-dark",
    }
}
fn apply_theme(theme: Theme) {
    let dark = match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => !window()
            .match_media("(prefers-color-scheme: light)")
            .ok()
            .flatten()
            .is_some_and(|m| m.matches()),
    };
    let root = document().document_element().unwrap();
    let _ = root.set_attribute(
        "data-theme",
        match theme {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        },
    );
    let _ = root.set_attribute(
        "style",
        if dark {
            "color-scheme: dark"
        } else {
            "color-scheme: light"
        },
    );
}
pub(crate) fn document() -> web_sys::Document {
    window().document().unwrap()
}

#[component]
#[rustfmt::skip]
fn CredentialGate(app: AppContext) -> impl IntoView {
    let token = RwSignal::new(String::new());
    let visible = RwSignal::new(false);
    let validating = RwSignal::new(false);
    let field_error = RwSignal::new(None::<String>);
    let input = NodeRef::<html::Input>::new();
    let submit = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default();
        field_error.set(None); app.credential_error.set(None);
        if token.get().trim().is_empty() { field_error.set(Some("令牌为空".into())); if let Some(input) = input.get() { let _ = input.focus(); } return; }
        validating.set(true);
        let supplied = token.get();
        spawn_local(async move {
            let result = crate::api::status(&supplied).await;
            validating.set(false);
            match result {
                Ok(value) if has_observation(&value.captured_at, &value.source_revision, &value) => {
                    write_token(&supplied); app.token.set(Some(supplied)); app.reload.update(|n| *n += 1);
                }
                Ok(_) => app.credential_error.set(Some("网关响应缺少观察时点或 revision；无法呈现业务数据。".into())),
                Err(error) => app.credential_error.set(Some(credential_message(error))),
            }
        });
    };
    view! {
        <section class="credential card" aria-labelledby="credential-title">
            <h1 id="credential-title">"提供管理凭据 / Provide credential"</h1>
            <p>"v0.1.0 使用 Bearer 令牌；令牌由 loimi serve 启动时给出。凭据只保留在内存与 sessionStorage。"</p>
            <form on:submit=submit>
                <label for="credential">"管理令牌"</label>
                <div class="input-row">
                    <input id="credential" node_ref=input type=move || if visible.get() { "text" } else { "password" } autocomplete="current-password"
                        prop:value=token on:input=move |e| token.set(event_target_value(&e))
                        aria-invalid=move || aria_flag(field_error.get().is_some()) aria-describedby="credential-help credential-error"/>
                    <button class="button ghost" type="button" aria-pressed=move || aria_flag(visible.get()) on:click=move |_| visible.set(!visible.get())>
                        {move || if visible.get() { "隐藏" } else { "显示" }}
                    </button>
                </div>
                <p id="credential-help" class="meta">"令牌不会写入 URL、localStorage 或日志。"</p>
                {move || field_error.get().map(|error| view! { <p id="credential-error" class="field-error" role="alert">"错误：" {error}</p> })}
                <button class="button secondary" type="submit" aria-busy=move || aria_flag(validating.get()) disabled=move || validating.get()>
                    {move || if validating.get() { "正在验证…" } else { "使用此令牌" }}
                </button>
                {move || validating.get().then(|| view! { <p class="meta" role="status">"正在验证管理凭据…"</p> })}
            </form>
            {move || app.credential_error.get().map(|error| view! { <Notice tone="danger" title="凭据验证未完成">{error.clone()}</Notice> })}
            <details class="local-path"><summary>"本地替代路径"</summary><p>"使用 loimi status --config PATH，或："</p><code>"curl -H 'Authorization: Bearer …' http://<host>/api/v1/status"</code></details>
        </section>
    }
}

fn credential_message(error: ApiFailure) -> String {
    if error.denied() {
        return if error.status == Some(403) {
            "已认证但无权限（403）。v0.1.0 无权限申请路径。"
        } else {
            "令牌被拒绝（401）。令牌无效或已轮换。"
        }
        .into();
    }
    if error.network {
        "无法连接网关：无法判断是网关不可达还是本地网络断开。可重新查询，或使用本地 CLI。".into()
    } else {
        match &error.envelope {
            Some(envelope) => format!(
                "网关返回 {}：{}（stage={}）。",
                error
                    .status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "未知状态".into()),
                envelope.error,
                envelope.stage
            ),
            None => error
                .status
                .map(|s| format!("网关返回 {s}；不是网络不可达。"))
                .unwrap_or_else(|| "网关响应无法解析；无法判断业务结果。".into()),
        }
    }
}

fn logout(app: AppContext) {
    let result = storage().map(|s| s.remove_item("loimi.credential"));
    if matches!(result, Some(Err(_)) | None) {
        app.shell_error.set(Some(
            "凭据清除失败；不能声明已退出。请关闭页面后重试。".into(),
        ));
        return;
    }
    app.token.set(None);
    app.status.set(Load::Idle);
    app.interfaces.set(Load::Idle);
    app.evidence.set(Evidence::None);
    app.lan.set(Load::Idle);
    app.lan_leases.set(Load::Idle);
    app.lan_config.set(Load::Idle);
    app.lan_action.set(None);
    // The unresolved idempotency key deliberately survives a logout: it is not a
    // credential and not business data, it is the only handle on a submit nobody
    // has accounted for. Signing in again must not become a way to mint a second
    // key for it — the re-query by that key stays the only exit.
    // The gate renders on whatever route is open, so the URL is kept: signing in
    // again returns to the same view instead of a route the app does not implement.
    app.shell_error.set(None);
    app.credential_error.set(None);
}

#[component]
#[rustfmt::skip]
fn Notice(#[prop(into)] title: String, #[prop(default = "danger")] tone: &'static str, children: ChildrenFn) -> impl IntoView {
    view! { <div class="notice" class:warn=move || tone == "warn" class:info=move || tone == "info" role=if tone == "danger" { "alert" } else { "status" }><div><strong>{title}</strong><div>{children()}</div></div></div> }
}

#[component]
#[rustfmt::skip]
fn PageMeta(captured_at: String, revision: String) -> impl IntoView {
    view! { <p class="meta observation">"观察于 " <Timestamp value=captured_at/> " · revision " <span class="mono">{revision}</span> " · L0 · I-（CSR 子集）"</p> }
}

#[component]
#[rustfmt::skip]
fn Timestamp(#[prop(into)] value: String) -> impl IntoView {
    let formatted = crate::api::format_time(&value);
    view! { <time class="timestamp mono" datetime=value title=formatted.clone()>{formatted}</time> }
}

fn observation_failed(error: ApiFailure) -> (String, String) {
    if error.network {
        ("无法连接网关".into(), "无法判断是网关不可达还是本地网络断开。本视图无离线快照，因为 v0.1.0 未实现本地快照存储（快照可序列化性 = 否）。".into())
    } else if error.denied() {
        ("访问被拒绝".into(), "需要重新提供凭据。".into())
    } else {
        (
            "无法完成观察".into(),
            error
                .envelope
                .as_ref()
                .map(|e| format!("{}：{}", e.stage, e.error))
                .unwrap_or_else(|| "响应缺少可核验的观察元数据或无法解析。".into()),
        )
    }
}

#[component]
#[rustfmt::skip]
fn FailureView(error: ApiFailure, reload: Arc<dyn Fn()>) -> impl IntoView {
    let (title, message) = observation_failed(error);
    view! { <div class="notice" role="alert"><div><strong>{title}</strong><p>{message}</p><button class="button secondary" on:click=move |_| reload()>"重新查询"</button></div></div> }
}

#[component]
#[rustfmt::skip]
fn Overview(app: AppContext, reload: Arc<dyn Fn()>) -> impl IntoView {
    view! {
        <PageHeader title="总览 / Overview" description="v0.1.0 交付：状态摘要、待处置、接口与链路、DNS 查询。能力目录、变更账本、事件流在 v0.1.0 未实现。"/>
        {move || match app.status.get() {
            Load::Loading => view! { <Placeholder text="正在取组件状态…"/> }.into_view(),
            Load::Failed(error) => view! { <FailureView error reload=reload.clone()/> }.into_view(),
            Load::Ready(value) => {
                if !has_observation(&value.captured_at, &value.source_revision, &value) { return view! { <Notice tone="danger" title="无法呈现">"缺少观察时点或 revision。"</Notice> }.into_view(); }
                let meta = value.captured_at.clone(); let revision = value.source_revision.clone(); let refresh = reload.clone();
                view! { <div><PageMeta captured_at=meta revision=revision/><button class="button secondary" on:click=move |_| refresh()>"重新查询"</button>
                    <AttentionQueue app value=value.clone()/><StatusSummary app value=value/></div> }.into_view()
            }
            Load::Idle => view! { <Placeholder text="正在取组件状态…"/> }.into_view(),
        }}
    }
}

#[component]
#[rustfmt::skip]
fn PageHeader(#[prop(into)] title: String, #[prop(into)] description: String) -> impl IntoView {
    view! { <header class="page-header"><h1>{title}</h1><p class="secondary">{description}</p></header> }
}

#[component]
#[rustfmt::skip]
fn AttentionQueue(app: AppContext, value: Status) -> impl IntoView {
    let components = value.components.clone().unwrap_or_default();
    let count = components.iter().filter(|c| needs_attention(&c.state)).count();
    let total = components.len();
    let visible: Vec<_> = components.into_iter().filter(|c| needs_attention(&c.state)).take(3).collect();
    let observed = value.captured_at.clone();
    view! {
        <section class="card" aria-labelledby="attention-title">
            <h2 id="attention-title">"要处理什么"</h2>
            {if value.components.is_none() { view! { <p>"后端未提供组件状态。"</p> }.into_view() }
            else if visible.is_empty() { view! { <p>"当前没有需要处置的组件（观察于 " <Timestamp value=observed.clone()/> "）。依据：" {total} " 个组件的 L1 词。"</p> }.into_view() }
            else { view! { <ul class="attention-list">{visible.into_iter().map(|component| {
                let name = component.name.clone(); let id = component.id.clone(); let state = component.state.clone(); let reason = component.reason.clone(); let time = component.observed_at.clone();
                view! { <li><div><strong>{name}</strong> <span class="mono secondary">{id}</span> <StatusWord value=state.clone()/> <span>{reason}</span> <Timestamp value=time/></div>
                    {if state == "未知" || !valid_l1(&state) { None } else { Some(view! { <button class="button secondary" on:click=move |_| { app.evidence.set(Evidence::Component(component.clone())); }>"查看证据"</button> }) }}
                </li> }
            }).collect::<Vec<_>>()}</ul>
                {if count > 3 { view! { <p class="meta">"另有 " {count-3} " 项需处置；v0.1.0 无独立落点。"</p> }.into_view() } else { view! {}.into_view() }} }.into_view() }}
        </section>
    }
}

#[component]
#[rustfmt::skip]
fn StatusSummary(app: AppContext, value: Status) -> impl IntoView {
    view! {
        <section class="card" aria-labelledby="summary-title">
            <h2 id="summary-title">"组件状态摘要"</h2>
            {move || match &value.components {
                None => view! { <p>"后端未提供组件状态。"</p> }.into_view(),
                Some(components) if components.is_empty() => view! { <p>"后端返回了空的组件状态集合。"</p> }.into_view(),
                Some(components) => view! { <div class="table-scroll"><table aria-labelledby="summary-title"><thead><tr><th>"组件"</th><th>"状态"</th><th>"具名原因"</th><th>"观察"</th></tr></thead><tbody>
                    {components.iter().cloned().map(|component| {
                        let id = component.id.clone(); let name = component.name.clone(); let state = component.state.clone(); let reason = component.reason.clone(); let time = component.observed_at.clone();
                        view! { <tr><td><button class="link mono" on:click=move |_| app.evidence.set(Evidence::Component(component.clone()))>{id}</button><div>{name}</div></td><td><StatusWord value=state/></td><td>{reason}</td><td><Timestamp value=time/></td></tr> }
                    }).collect::<Vec<_>>()}
                </tbody></table></div> }.into_view(),
            }}
        </section>
    }
}

#[component]
#[rustfmt::skip]
fn StatusWord(#[prop(into)] value: String) -> impl IntoView {
    let valid = valid_l1(&value);
    let word = if valid { value.clone() } else { "未知".into() };
    let unknown = !valid || value == "未知";
    let attention = needs_attention(&value);
    view! { <span class="status-word" class:unknown=move || unknown title=if valid { String::new() } else { format!("后端返回词表外的值 {value}") }>
        <span class="status-mark" class:solid=move || attention && !unknown aria-hidden="true"></span>{word}
        {if !valid { Some("（后端返回词表外的值）") } else { None }}
    </span> }
}

#[component]
#[rustfmt::skip]
fn NetworkView(app: AppContext, reload: Arc<dyn Fn()>) -> impl IntoView {
    let params = query();
    let view_mode = RwSignal::new(if params.get("view").map(String::as_str) == Some("topology") { "topology" } else { "table" });
    let selected = RwSignal::new(params.get("if").cloned());
    let query_text = RwSignal::new(String::new());
    // Back/forward inside this route changes ?view / ?if without remounting.
    let url_query = app.query;
    create_effect(move |_| {
        let _ = url_query.get();
        let params = query();
        view_mode.set(if params.get("view").map(String::as_str) == Some("topology") { "topology" } else { "table" });
        selected.set(params.get("if").cloned());
    });
    let select = move |id: String| {
        selected.set(Some(id.clone())); update_query(app, if view_mode.get() == "topology" { "topology" } else { "table" }, Some(&id));
    };
    view! {
        <PageHeader title="接口与链路 / Interfaces" description="v0.2.0 新增接口配置抽屉（写入口的唯一位置）；无区域、桥接配置与 WiFi 管理。表格与拓扑共享同一响应，切换不重新取数。"/>
        {move || match app.interfaces.get() {
            Load::Loading => view! { <Placeholder text="正在取接口清单…"/> }.into_view(),
            Load::Failed(error) => view! { <FailureView error reload=reload.clone()/> }.into_view(),
            Load::Ready(value) => {
                let meta = value.captured_at.clone(); let revision = value.source_revision.clone(); let refresh = reload.clone(); let total = value.interfaces.len();
                view! { <div>
                    <div class="toolbar"><PageMeta captured_at=meta revision=revision/><button class="button secondary" on:click=move |_| refresh()>"重新查询"</button></div>
                    // Both tabs answer every arrow key, Home and End. Moving the
                    // focus also selects the tab, so the tabpanel follows the tab
                    // the user is on; the selected tab is the only tab stop.
                    <div class="tabbar" role="tablist" aria-label="接口呈现方式"
                         on:keydown=move |e| {
                             let index = if view_mode.get() == "table" { 0 } else { 1 };
                             if let Some(mode) = tablist_target_key(&e, &VIEW_ORDER, index) {
                                 view_mode.set(mode);
                                 update_query(app, mode, selected.get().as_deref());
                                 focus_tab(if mode == "table" { "table-tab" } else { "topology-tab" });
                             }
                         }>
                        <button id="table-tab" role="tab" aria-selected=move || aria_flag(view_mode.get() == "table") aria-controls="interface-panel"
                                tabindex=move || tab_stop(0, if view_mode.get() == "table" { 0 } else { 1 })
                            on:click=move |_| { view_mode.set("table"); update_query(app, "table", selected.get().as_deref()); }>"表格"</button>
                        <button id="topology-tab" role="tab" aria-selected=move || aria_flag(view_mode.get() == "topology") aria-controls="interface-panel"
                                tabindex=move || tab_stop(1, if view_mode.get() == "table" { 0 } else { 1 })
                            on:click=move |_| { view_mode.set("topology"); update_query(app, "topology", selected.get().as_deref()); }>"拓扑"</button>
                    </div>
                    <div id="interface-panel" role="tabpanel" aria-labelledby=move || if view_mode.get() == "table" { "table-tab" } else { "topology-tab" }>
                    {{
                        let value = value.clone();
                        if view_mode.get() == "table" {
                        view! { <InterfaceTable app value=value.clone() selected query_text select/> }.into_view()
                    } else if value.interfaces.is_empty() {
                        view! { <div class="empty"><p>"本机没有可列出的接口；拓扑不绘制虚构节点。"</p></div> }.into_view()
                    } else if value.interfaces.len() > 64 {
                        view! { <Notice tone="warn" title="拓扑已退化为表格">"共 " {total} " 个接口，超过 64；请使用表格。"</Notice><InterfaceTable app value=value.clone() selected query_text select/> }.into_view()
                    } else { view! { <Topology value=value.clone() selected select/> }.into_view() }}}
                    </div>
                </div> }.into_view()
            }
            Load::Idle => view! { <Placeholder text="正在取接口清单…"/> }.into_view(),
        }}
    }
}

/// A tablist is symmetric: every tab answers all four arrow keys, plus Home and
/// End, and the ring wraps. `order` is the visible tab order and `index` the tab
/// that received the key, so no tab can be a dead end and the selected tab stays
/// the tablist's only tab stop.
pub(crate) fn tablist_target_key(
    event: &KeyboardEvent,
    order: &[&'static str],
    index: usize,
) -> Option<&'static str> {
    let target = crate::write::tablist_target(index, order.len(), event.key().as_str())?;
    event.prevent_default();
    Some(order[target])
}

/// The tablist order of the interface view: index 0 is the table, 1 the topology.
pub(crate) const VIEW_ORDER: [&str; 2] = ["table", "topology"];
/// The tablist order of the interface drawer: index 0 is the detail panel.
pub(crate) const DRAWER_ORDER: [&str; 2] = ["detail", "config"];

pub(crate) fn focus_tab(id: &str) {
    if let Some(element) = document().get_element_by_id(id) {
        let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
    }
}

#[component]
#[rustfmt::skip]
fn InterfaceTable(app: AppContext, value: Interfaces, selected: RwSignal<Option<String>>, query_text: RwSignal<String>, select: impl Fn(String) + Clone + 'static) -> impl IntoView {
    let sort = RwSignal::new(("name".to_string(), false));
    let empty = value.interfaces.is_empty();
    let visible_rows = RwSignal::new(Vec::<Interface>::new());
    create_effect(move |_| {
        let needle = query_text.get().to_lowercase();
        let (key, desc) = sort.get();
        let mut rows: Vec<_> = value.interfaces.iter().filter(|i| needle.is_empty() || i.name.to_lowercase().contains(&needle) || i.kind.to_lowercase().contains(&needle) || i.link_state.to_lowercase().contains(&needle)).cloned().collect();
        rows.sort_by(|a, b| {
            let order = match key.as_str() {
                "name" => a.name.cmp(&b.name), "kind" => a.kind.cmp(&b.kind), "link" => a.link_state.cmp(&b.link_state),
                "address" => a.addresses.cmp(&b.addresses), "mtu" => a.mtu.cmp(&b.mtu), "mac" => a.mac.cmp(&b.mac), _ => a.id.cmp(&b.id),
            };
            if desc { order.reverse() } else { order }
        });
        visible_rows.set(rows);
    });
    let captured = value.captured_at.clone();
    let order = move |key: &'static str| { let current = sort.get(); sort.set((key.into(), if current.0 == key { !current.1 } else { false })); };
    view! {
        <div class="toolbar"><label for="interface-filter">"筛选"</label><input id="interface-filter" type="search" placeholder="名称 / 类型 / 链路状态" prop:value=query_text on:input=move |e| query_text.set(event_target_value(&e))/>
            {move || { let count = visible_rows.get().len(); if !empty { view! { <span class="meta">"共 " {count} " 个接口"</span> }.into_view() } else { view! {}.into_view() } }}</div>
        {move || {
            if empty { return view! { <div class="empty"><p>"本机没有可列出的接口（观察于 " <Timestamp value=captured.clone()/> "）。"</p></div> }.into_view(); }
            let rows = visible_rows.get(); let count = rows.len();
            if count == 0 { return view! { <div class="empty"><p>"无匹配"</p><button class="button secondary" on:click=move |_| query_text.set(String::new())>"清除筛选"</button></div> }.into_view(); }
            let shown: Vec<_> = rows.into_iter().take(64).collect();
            view! { <div class="table-scroll"><table aria-label="网络接口" data-sort=move || sort.get().0>
                <thead><tr>
                    <th scope="col" aria-sort=move || aria_sort(&sort.get(), "name")><button class="sort" on:click=move |_| order("name")>"接口"</button></th>
                    <th scope="col" aria-sort=move || aria_sort(&sort.get(), "kind")><button class="sort" on:click=move |_| order("kind")>"类型"</button></th>
                    <th scope="col" aria-sort=move || aria_sort(&sort.get(), "link")><button class="sort" on:click=move |_| order("link")>"链路"</button></th>
                    <th scope="col" aria-sort=move || aria_sort(&sort.get(), "address")><button class="sort" on:click=move |_| order("address")>"地址"</button></th>
                    <th scope="col" aria-sort=move || aria_sort(&sort.get(), "mtu")><button class="sort" on:click=move |_| order("mtu")>"MTU"</button></th>
                    <th scope="col" aria-sort=move || aria_sort(&sort.get(), "mac")><button class="sort" on:click=move |_| order("mac")>"MAC"</button></th>
                    <th scope="col">"观察"</th>
                </tr></thead><tbody>
                {shown.into_iter().map(|interface| {
                    let id = interface.id.clone(); let name = interface.name.clone(); let kind = interface.kind.clone(); let link = interface.link_state.clone();
                    let active = interface.active_operation.clone();
                    let addresses = interface.addresses.clone().unwrap_or_default(); let mtu = interface.mtu; let mac = interface.mac.clone().unwrap_or_else(|| "—".into()); let observed = interface.observed_at.clone(); let chosen = id.clone(); let click_id = id.clone(); let select_row = select.clone();
                    view! { <tr class:selected=move || selected.get().as_deref() == Some(chosen.as_str())>
                        <td class="sticky"><button class="link mono" on:click=move |_| select_row(click_id.clone()) aria-label=format!("查看接口 {name} 详情")>{id.clone()}</button><div>{name}</div>
                            {active.map(|operation| {
                                // A conclusion and one exit, straight from the gateway's field.
                                let operation_id = operation.id.clone();
                                let href = format!("/operations/{operation_id}");
                                let click_href = href.clone();
                                view! { <div class="meta">"有进行中的变更 " <a class="mono" href=href on:click=move |e| { e.prevent_default(); navigate(app, &click_href); }>{operation_id}</a> "（观察于 " <Timestamp value=operation.observed_at/> "）"</div> }
                            })}</td>
                        <td class="mono">{kind}</td><td><LinkMarker value=link.clone()/> <span class="mono">{link}</span></td>
                        <td>{if addresses.is_empty() { Some(view! { <span class="secondary">"无地址记录"</span> }.into_view()) } else { None }}<ul class="addresses">{addresses.into_iter().map(|a| view! { <li class="mono">{a.family} " " {a.address} "/" {a.prefixlen}</li> }).collect::<Vec<_>>()}</ul></td>
                        <td class="number mono">{mtu}</td><td class="mono">{mac}</td><td><Timestamp value=observed/></td>
                    </tr> }
                }).collect::<Vec<_>>()}
                </tbody></table></div> }.into_view()
        }}
        {move || { let count = visible_rows.get().len(); if count > 64 { view! { <p class="meta">"共 " {count} " 个接口，当前显示前 64 个；v0.1.0 未实现分页/虚拟化。请使用筛选。"</p> }.into_view() } else { view! {}.into_view() } }}
    }
}

fn aria_sort(current: &(String, bool), key: &str) -> &'static str {
    if current.0 == key {
        if current.1 { "descending" } else { "ascending" }
    } else {
        "none"
    }
}

#[component]
#[rustfmt::skip]
fn LinkMarker(#[prop(into)] value: String) -> impl IntoView {
    let (up, down, unknown) = (value == "up", value == "down", value == "unknown");
    view! { <span class="link-marker" class:up=move || up class:down=move || down class:unknown=move || unknown aria-hidden="true"></span> }
}

#[component]
#[rustfmt::skip]
fn Topology(value: Interfaces, selected: RwSignal<Option<String>>, select: impl Fn(String) + Clone + 'static) -> impl IntoView {
    let interfaces = value.interfaces.clone();
    let count = interfaces.len();
    let height = if count <= 8 { 220.0 } else { count as f64 * 56.0 + 80.0 };
    // The 960 viewBox is the floor, not a cage: with up to eight nodes each box
    // needs room for its longest text line, so the viewBox grows with the row.
    let view_width = if count <= 8 { (200.0 + count as f64 * 165.0 + 16.0).max(960.0) } else { 960.0 };
    let focused = RwSignal::new(None::<usize>);
    view! {
        <section class="topology-section" aria-labelledby="topology-title">
            <h2 id="topology-title">"接口拓扑（本机视角）"</h2>
            <p id="topology-desc" class="secondary">"不含对端设备：v0.1.0 未观察邻居与链路对端。节点按后端顺序排列；使用方向键移动，Enter 或空格选择。"</p>
            <div class="narrow-only"><Notice tone="warn" title="窄屏拓扑已退化">"此宽度下节点目标不足 24×24 CSS px；请使用等价表格。" <a href="?view=table" on:click=move |e| { e.prevent_default(); focus_tab("table-tab"); if let Some(tab) = document().get_element_by_id("table-tab") { let _ = tab.dyn_into::<web_sys::HtmlElement>().map(|e| e.dispatch_event(&web_sys::MouseEvent::new("click").unwrap())).unwrap(); } }>"显示表格"</a></Notice></div>
            <a href="?view=table" on:click=move |e| { e.prevent_default(); focus_tab("table-tab"); if let Some(tab) = document().get_element_by_id("table-tab") { let _ = tab.dyn_into::<web_sys::HtmlElement>().map(|e| e.dispatch_event(&web_sys::MouseEvent::new("click").unwrap())).unwrap(); } }>"跳到表格（等价文本呈现）"</a>
            <svg class="topology" viewBox=format!("0 0 {view_width} {height}") preserveAspectRatio="xMidYMin meet" role="group" aria-labelledby="topology-title topology-desc">
                <title>"接口拓扑（本机视角）"</title><desc>"固定本机节点与接口端口；实线 up、虚线 down、点线 unknown；没有远端节点。"</desc>
                <rect x="16" y="116" width="128" height="48" rx="10" class="svg-host"/><text x="80" y="146" text-anchor="middle" class="svg-label">"本机"</text>
                {interfaces.iter().enumerate().map(|(index, interface)| {
                    let (x, y, width, node_height) = if count <= 8 { (200.0 + index as f64 * 165.0, 100.0, 150.0, 84.0) } else { (216.0, 80.0 + index as f64 * 56.0, 260.0, 48.0) };
                    let id = interface.id.clone(); let name = interface.name.clone(); let link = interface.link_state.clone(); let addresses = interface.addresses.as_ref().map_or(0, Vec::len);
                    let (up, down, unknown) = (link == "up", link == "down", link == "unknown");
                    let id_attr = id.clone(); let tab_id = id_attr.clone(); let pressed_id = id_attr.clone(); let click_id = id.clone(); let click_select = select.clone(); let key_select: Arc<dyn Fn(String)> = Arc::new(select.clone()); let key_interfaces = interfaces.clone();
                    view! { <g class="svg-node" role="button" tabindex=move || if selected.get().as_deref() == Some(tab_id.as_str()) || (selected.get().is_none() && index == 0) { "0" } else { "-1" }
                        aria-pressed=move || aria_flag(selected.get().as_deref() == Some(pressed_id.as_str())) aria-label=format!("接口 {name}，链路 {link}，地址 {addresses} 条")
                        data-node-index=index
                        on:click=move |_| { click_select(click_id.clone()); }
                        on:focus=move |_| focused.set(Some(index))
                        on:blur=move |_| focused.set(None)
                        on:keydown={ let key_select = key_select.clone(); let key_interfaces = key_interfaces.clone(); move |e: KeyboardEvent| { let select = key_select.clone(); topology_key(e, index, count, selected, move |id| select(id), key_interfaces.clone()) } }>
                        <line x1="144" y1="140" x2={x} y2={y+node_height/2.0} class="svg-edge" class:up=move || up class:down=move || down class:unknown=move || unknown/>
                        <rect x={x} y={y} width={width} height={node_height} rx="10" class="svg-node-box"/>
                        {move || if focused.get() == Some(index) { Some(view! { <rect x={x-4.0} y={y-4.0} width={width+8.0} height={node_height+8.0} rx="12" class="svg-focus"/> }) } else { None }}
                        <text x={x+16.0} y={y+20.0} class="svg-label">{name.clone()}</text>
                        <text x={x+16.0} y={y+38.0} class="svg-meta">{id.clone()}</text>
                        {{
                            let content: View = if count <= 8 {
                                view! { <><text x={x+16.0} y={y+54.0} class="svg-meta">{format!("{link} · {addresses} 条")}</text><text x={x+16.0} y={y+72.0} class="svg-peer">"对端未观察"</text></> }.into_view()
                            } else {
                                view! { <><text x={x+width+16.0} y={y+20.0} class="svg-meta">{format!("链路 {link} · 地址 {addresses} 条")}</text><text x={x+width+16.0} y={y+38.0} class="svg-peer">"对端未观察"</text></> }.into_view()
                            };
                            content
                        }}
                    </g> }
                }).collect::<Vec<_>>()}
            </svg>
        </section>
    }
}

fn topology_key(
    event: KeyboardEvent,
    index: usize,
    count: usize,
    _selected: RwSignal<Option<String>>,
    select: impl Fn(String) + Clone + 'static,
    interfaces: Vec<Interface>,
) {
    let next = match event.key().as_str() {
        "ArrowRight" | "ArrowDown" => Some((index + 1).min(count - 1)),
        "ArrowLeft" | "ArrowUp" => Some(index.saturating_sub(1)),
        "Home" => Some(0),
        "End" => count.checked_sub(1),
        _ => None,
    };
    if let Some(next) = next {
        event.prevent_default();
        if let Some(element) = document()
            .query_selector(&format!("[data-node-index=\"{next}\"]"))
            .ok()
            .flatten()
        {
            let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
        }
        select(interfaces[next].id.clone());
    } else if event.key() == "Enter" || event.key() == " " {
        event.prevent_default();
        select(interfaces[index].id.clone());
    }
}

#[component]
#[rustfmt::skip]
fn DnsView() -> impl IntoView {
    let app = use_context::<AppContext>().unwrap();
    let params = query();
    let name = RwSignal::new(params.get("name").cloned().unwrap_or_default());
    let record_type = RwSignal::new(params.get("type").cloned().unwrap_or_else(|| "A".into()));
    let url_query = app.query;
    create_effect(move |_| {
        let _ = url_query.get();
        let params = query();
        name.set(params.get("name").cloned().unwrap_or_default());
        record_type.set(params.get("type").cloned().unwrap_or_else(|| "A".into()));
    });
    let result = RwSignal::new(Load::<DnsAnswer>::Idle);
    let error = RwSignal::new(None::<String>);
    let live = RwSignal::new(String::new());
    let submit = move |ev: web_sys::SubmitEvent| {
        ev.prevent_default(); error.set(None);
        if name.get().trim().is_empty() { error.set(Some("名称为空。请填写要查询的名称；不在客户端补写语法。".into())); return; }
        let supplied = name.get(); let kind = record_type.get();
        let Some(token) = app.token.get() else { return; };
        result.set(Load::Loading); live.set("正在查询…".into());
        spawn_local(async move {
            match crate::api::resolve(&token, &supplied, &kind).await {
                Ok(value) if has_observation(&value.captured_at, &value.source_revision, &value) => {
                    live.set(format!("查询完成：{}，{} 条答案", value.outcome, value.answers.len()));
                    result.set(Load::Ready(value));
                }
                Ok(_) => {
                    live.set("查询未完成：网关响应缺少观察时点或 revision".into());
                    result.set(Load::Failed(missing_observation()));
                }
                Err(failure) => {
                    let outcome = failure.outcome().unwrap_or("unknown").to_owned();
                    live.set(format!("查询未完成：{outcome}"));
                    if failure.denied() { handle_failure(app, failure); } else { result.set(Load::Failed(failure)); }
                }
            }
        });
    };
    view! {
        <PageHeader title="查询 / DNS resolve" description="v0.1.0 提供单次递归查询；解析视图、规则链、缓存投影未实现。查询是证据收集，不产生变更。"/>
        <section class="card" aria-labelledby="dns-form-title">
            <h2 id="dns-form-title">"单次查询"</h2>
            <form on:submit=submit novalidate>
                <label for="dns-name">"名称"</label>
                <input id="dns-name" prop:value=name on:input=move |e| name.set(event_target_value(&e)) aria-invalid=move || aria_flag(error.get().is_some()) aria-describedby="dns-name-error"/>
                {move || error.get().map(|message| view! { <p id="dns-name-error" class="field-error" role="alert">"错误：" {message}</p> })}
                <label for="dns-type">"类型"</label>
                <select id="dns-type" prop:value=record_type on:change=move |e| record_type.set(event_target_value(&e))>
                    <option value="A">"A"</option><option value="AAAA">"AAAA"</option>
                </select>
                <p class="meta">"选项来自后端声明：A / AAAA；结果头显示实际回显类型。上游选择未提供，故不渲染。"</p>
                <button class="button secondary" type="submit" aria-busy=move || aria_flag(matches!(result.get(), Load::Loading)) disabled=move || matches!(result.get(), Load::Loading)>
                    {move || if matches!(result.get(), Load::Loading) { "正在查询…" } else { "查询" }}
                </button>
            </form>
            <p class="sr-only" aria-live="polite">{move || live.get()}</p>
            {move || match result.get() {
                Load::Idle => view! { <div class="empty"><p>"尚未发起查询"</p></div> }.into_view(),
                Load::Loading => view! { <Placeholder text="正在查询…"/> }.into_view(),
                Load::Ready(value) => view! { <DnsResult value/> }.into_view(),
                Load::Failed(failure) => view! { <DnsFailure failure/> }.into_view(),
            }}
        </section>
    }
}

fn outcome_description(outcome: &str) -> &'static str {
    match outcome {
        "noerror" => "查询成功",
        "nxdomain" => "名称不存在",
        "servfail" => "解析器失败",
        "refused" => "查询被拒绝",
        "timeout" => "上游未在上限内回答",
        "upstream_unreachable" => "无法连接上游",
        "transport_error" => "传输错误",
        "truncated" => "响应被截断",
        "invalid_query" => "查询无效",
        _ => "结果分类未提供",
    }
}

#[component]
#[rustfmt::skip]
fn DnsResult(value: DnsAnswer) -> impl IntoView {
    let outcome = value.outcome.clone(); let name = value.name.clone(); let kind = value.record_type.clone(); let captured = value.captured_at.clone(); let revision = value.source_revision.clone(); let elapsed = value.elapsed_ms; let source = value.answer_source.clone().unwrap_or_else(|| "—（后端未提供）".into()); let upstream = value.upstream.clone().unwrap_or_else(|| "—（后端未提供）".into()); let truncated = value.truncated;
    let answers = value.answers.clone(); let count = answers.len(); let error = value.error.clone();
    view! {
        <section class="result" aria-labelledby="dns-result-title">
            <h2 id="dns-result-title"><span class="mono">{outcome.clone()}</span> " · " {outcome_description(&outcome)}</h2>
            <PageMeta captured_at=captured revision=revision/>
            <p>"实际查询：" <span class="mono">{name}</span> " / " <span class="mono">{kind}</span> " · 耗时 " {elapsed} " ms · 答案来源 " {source} " · 上游 " {upstream}</p>
            {truncated.and_then(|t| if t { Some(view! { <Notice tone="info" title="响应被截断（TC=1）">"以下答案可能不完整；可重新查询。"</Notice> }.into_view()) } else { None })}
            {if outcome == "nxdomain" { Some(view! { <p>"NXDOMAIN 是名称不存在的具名结果，不是网络错误。"</p> }.into_view()) } else { None }}
            {error.map(|message| view! { <Notice tone="warn" title="具名原因">{message.clone()}</Notice> }.into_view())}
            {if answers.is_empty() { view! { <div class="empty"><p>"查询成功，无答案记录"</p></div> }.into_view() }
            else { view! { <div class="table-scroll"><table aria-label="DNS 答案"><thead><tr><th>"地址"</th><th>"TTL"</th></tr></thead><tbody>
                {answers.into_iter().map(|answer| view! { <tr><td class="mono">{answer.address}</td><td class="number mono">{answer.ttl}</td></tr> }).collect::<Vec<_>>()}
            </tbody></table></div> }.into_view() }}
            <p class="meta">"答案条数 " {count} " · 判断词未提供，UI 不推导 L1。"</p>
        </section>
    }
}

#[component]
#[rustfmt::skip]
fn DnsFailure(failure: ApiFailure) -> impl IntoView {
    let outcome = failure.outcome().unwrap_or("unknown").to_owned();
    // A 200 that carries no observation boundary is not a query result and must
    // not be dressed up as an unnamed gateway failure.
    let missing = !failure.network && failure.envelope.is_none() && failure.status == Some(200);
    let title = if failure.network { "无法连接网关".into() } else if missing { "无法完成观察".into() } else { format!("{} · {}", outcome, outcome_description(&outcome)) };
    let message = if failure.network { "无法判断是网关不可达还是本地网络断开。本视图无离线快照，因为 v0.1.0 未实现本地快照存储（快照可序列化性 = 否）。".into() } else if missing { "网关响应缺少观察时点或 revision；不呈现业务数据。".into() } else { failure.envelope.as_ref().map(|e| format!("{}：{}", e.stage, e.error)).unwrap_or_else(|| "网关未返回具名原因。".into()) };
    view! { <Notice tone="danger" title=title>{message.clone()}<button class="button secondary" on:click=move |_| { if let Some(form) = document().query_selector("form").ok().flatten() { let _ = form.dyn_into::<web_sys::HtmlFormElement>().map(|e| e.request_submit()).unwrap(); } }>"重新查询"</button></Notice> }
}

#[component]
#[rustfmt::skip]
fn Drawer(app: AppContext) -> impl IntoView {
    // The drawer is a function of the address: `?if=` selects the interface and
    // `panel=config` its mode, so a deep link and Back open the same state.
    // `app.query` is the reactive mirror of the address; reading it here is what
    // makes the drawer re-render when a row is selected or Back is pressed.
    let interface_id = move || { let _ = app.query.get(); if app.route.get() == "/network/interfaces" { query().get("if").cloned() } else { None } };
    let panel = move || { let _ = app.query.get(); query().get("panel").cloned().unwrap_or_else(|| "detail".into()) };
    view! {
        {move || if let Evidence::Component(c) = app.evidence.get() {
            view! { <ComponentDrawer app component=c/> }.into_view()
        } else if let Some(id) = interface_id() {
            if panel() == "config" { ConfigDrawer(app, id).into_view() } else { view! { <InterfaceDrawer app id=id/> }.into_view() }
        } else { view! {}.into_view() }}
    }
}

#[component]
#[rustfmt::skip]
fn ComponentDrawer(app: AppContext, component: ApiComponent) -> impl IntoView {
    let heading = NodeRef::<html::H2>::new();
    let previous_focus = RwSignal::new(None::<web_sys::Element>);
    create_effect(move |_| {
        previous_focus.set(document().active_element());
        if let Some(node) = heading.get() { let _ = node.focus(); }
    });
    let close = move || { app.evidence.set(Evidence::None); if let Some(element) = previous_focus.get_untracked() { let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus(); } };
    let key = move |e: KeyboardEvent| { if e.key() == "Escape" { close(); } };
    view! {
        <aside class="drawer" role="dialog" aria-modal="false" aria-labelledby="drawer-title" on:keydown=key>
            <button class="button ghost close" aria-label="关闭详情" on:click=move |_| close()>"关闭"</button>
            <h2 id="drawer-title" tabindex="-1" node_ref=heading>{component.name.clone()}</h2>
            <dl class="evidence-list">
                <EvidenceField label="id" value=component.id.clone()/><EvidenceField label="name" value=component.name.clone()/><EvidenceField label="state" value=component.state.clone()/><EvidenceField label="reason" value=component.reason.clone()/><EvidenceField label="observed_at" value=component.observed_at.clone()/>
            </dl>
            <p class="meta">"来源：GET /api/v1/status 的 components[] 字段。归因与 scope 未提供。"</p>
        </aside>
    }
}

#[component]
#[rustfmt::skip]
fn InterfaceDrawer(app: AppContext, id: String) -> impl IntoView {
    let heading = NodeRef::<html::H2>::new();
    let previous_focus = RwSignal::new(None::<web_sys::Element>);
    create_effect(move |_| {
        previous_focus.set(document().active_element());
        if let Some(node) = heading.get() { let _ = node.focus(); }
    });
    let close = move || { close_drawer(app); if let Some(element) = previous_focus.get_untracked() { let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus(); } };
    let key = move |e: KeyboardEvent| { if e.key() == "Escape" { close(); } };
    let to_config = id.clone();
    view! {
        <aside class="drawer" role="dialog" aria-modal="false" aria-labelledby="drawer-title" on:keydown=key>
            <button class="button ghost close" aria-label="关闭详情" on:click=move |_| close()>"关闭"</button>
            {move || match app.interfaces.get() {
                Load::Ready(value) => match value.interfaces.iter().find(|item| item.id == id).cloned() {
                    Some(i) => {
                        let missing = i.addresses.as_ref().is_none_or(Vec::is_empty);
                        let config_id = to_config.clone();
                        let open_config_id = config_id.clone();
                        let key_config_id = config_id.clone();
                        view! {
                            <h2 id="drawer-title" tabindex="-1" node_ref=heading>{i.name.clone()}</h2>
                            // Both tabs of this tablist answer every arrow key, Home and
                            // End. The detail tab is the selected one here, so it is the
                            // tablist's only tab stop; choosing the config tab re-routes
                            // `panel=config` and focus follows to the same tab.
                            <div class="tabbar" role="tablist" aria-label="抽屉模式"
                                 on:keydown=move |e: KeyboardEvent| {
                                     match tablist_target_key(&e, &DRAWER_ORDER, 0) {
                                         Some("config") => {
                                             update_query_panel(app, "table", Some(&key_config_id), Some("config"));
                                             gloo_timers::callback::Timeout::new(0, move || focus_tab("drawer-config-tab")).forget();
                                         }
                                         Some(_) => focus_tab("drawer-detail-tab"),
                                         None => {}
                                     }
                                 }>
                                <button id="drawer-detail-tab" role="tab" aria-selected="true" tabindex="0" aria-controls="drawer-detail-panel">"详情"</button>
                                <button id="drawer-config-tab" role="tab" aria-selected="false" tabindex="-1"
                                    on:click=move |_| update_query_panel(app, "table", Some(&config_id), Some("config"))>"配置"</button>
                            </div>
                            <div id="drawer-detail-panel" role="tabpanel" aria-labelledby="drawer-detail-tab">
                                <dl class="evidence-list">
                                <EvidenceField label="id" value=i.id.clone()/><EvidenceField label="kind" value=i.kind.clone()/><EvidenceField label="link_state (L2)" value=i.link_state.clone()/>
                                <EvidenceField label="state (L1)" value=i.state.clone().unwrap_or_else(|| "—（后端未提供判断词）".into())/>
                                <EvidenceField label="mac" value=i.mac.clone().unwrap_or_else(|| "—".into())/><EvidenceField label="mtu" value=i.mtu.to_string()/><EvidenceField label="carrier" value=i.carrier.map(|b| b.to_string()).unwrap_or_else(|| "—".into())/><EvidenceField label="observed_at" value=i.observed_at.clone()/>
                                </dl>
                                <h3>"地址与 scope"</h3>{if missing { Some(view! { <p>"无地址记录（取到了空）。"</p> }.into_view()) } else { None }}
                                <ul>{i.addresses.unwrap_or_default().into_iter().map(|a| view! { <li class="mono">{a.family} " " {a.address} "/" {a.prefixlen} " scope=" {a.scope.unwrap_or_else(|| "—".into())}</li> }).collect::<Vec<_>>()}</ul>
                                <p class="meta">"来源：GET /api/v1/network/interfaces 的 interfaces[] 字段；revision 见页头。接口不进入总览待处置队列。"</p>
                                <button class="button secondary" type="button" id="open-config" on:click=move |_| update_query_panel(app, "table", Some(&open_config_id), Some("config"))>"配置接口…"</button>
                            </div>
                        }.into_view()
                    }
                    None => view! { <h2 id="drawer-title" tabindex="-1" node_ref=heading>{id.clone()}</h2><p>"接口清单中没有该接口。"</p> }.into_view(),
                },
                Load::Loading | Load::Idle => view! { <h2 id="drawer-title" tabindex="-1" node_ref=heading>{id.clone()}</h2><Placeholder text="正在取接口清单…"/> }.into_view(),
                Load::Failed(_) => view! { <h2 id="drawer-title" tabindex="-1" node_ref=heading>{id.clone()}</h2><p>"接口清单不可用；无法显示详情。"</p> }.into_view(),
            }}
        </aside>
    }
}

#[component]
#[rustfmt::skip]
fn EvidenceField(#[prop(into)] label: &'static str, #[prop(into)] value: String) -> impl IntoView {
    view! { <div class="evidence-field"><dt>{label}</dt><dd class="mono">{value}</dd></div> }
}

#[component]
#[rustfmt::skip]
fn Placeholder(#[prop(into)] text: String) -> impl IntoView {
    // Progress is unknowable, so the placeholder states elapsed time against the
    // request ceiling instead of drawing a bar or a skeleton.
    let limit = (REQUEST_TIMEOUT_MS / 1000) as u32;
    let waited = RwSignal::new(0u32);
    let ticker = gloo_timers::callback::Interval::new(1000, move || waited.update(|n| *n = (*n + 1).min(limit)));
    on_cleanup(move || { ticker.cancel(); });
    view! { <div class="placeholder" aria-busy="true" role="status">{text} "（已等待 " {move || waited.get()} " 秒 / 上限 " {limit} " 秒）"</div> }
}

#[component]
#[rustfmt::skip]
fn NotFound() -> impl IntoView {
    view! { <><PageHeader title="视图未实现" description="该视图在 v0.3.0 未实现。可用入口：总览、接口与链路、查询、LAN、operation 详情（/operations/<op_id>）。"/><nav aria-label="可用入口"><a href="/overview">"总览"</a> <a href="/network/interfaces">"接口与链路"</a> <a href="/dns/resolve">"查询"</a> <a href="/lan">"LAN"</a></nav></> }
}

pub(crate) fn query() -> std::collections::HashMap<String, String> {
    window()
        .location()
        .search()
        .ok()
        .and_then(|s| web_sys::UrlSearchParams::new_with_str(&s).ok())
        .map(|params| {
            let mut result = std::collections::HashMap::new();
            for key in ["view", "if", "panel", "name", "type"] {
                if let Some(value) = params.get(key) {
                    result.insert(key.into(), value);
                }
            }
            result
        })
        .unwrap_or_default()
}
