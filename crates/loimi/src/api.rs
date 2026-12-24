use crate::lan_api::{LanSurface, blocking, lifecycle};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use loimi_core::{
    DnsResolver, Error, InterfaceInventory, StatusService,
    config::Config,
    dns::validate_query,
    network_config::{NetworkService, PlanRequest, PutConfigRequest},
    observation::{SOURCE_REVISION, captured_at},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

/// How long a SIGINT/SIGTERM shutdown waits for one bounded teardown step:
/// the LAN lifecycle gate / slice transaction to clear, a generation's
/// LAN-and-WAN release, and the final `LanSurface::shutdown()`.
///
/// The lifecycle worker is **not** cancelled when this expires: it is a
/// blocking thread inside `start`/`stop`, and no in-process mechanism can stop
/// it. The bound only guarantees that the process ends, releasing the lease
/// lock, and that the unconfirmed cleanup is logged and reported (nonzero exit)
/// instead of holding SIGTERM open forever.
pub const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// How long SIGTERM waits for the management HTTP server to finish draining.
///
/// Its own drain is 2s, then forced connection aborts are awaited with another
/// `SHUTDOWN_GRACE`; this outer bound covers a connection task that still does
/// not stop after that.
const SERVING_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// How long SIGTERM waits for the whole data-plane driver. Long enough for a
/// managed pppd to be stopped (its own bound is 8s) and for the LAN supervisor
/// to report, but still bounded.
const DRIVER_GRACE: std::time::Duration = std::time::Duration::from_secs(12);

/// How long the process waits for Tokio's blocking pool to drain after the
/// runtime future has returned.
///
/// A wedged lifecycle worker never leaves that pool; the runtime is shut down
/// anyway and the OS closes its descriptors when the process exits.
pub const RUNTIME_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

#[path = "tcx.rs"]
pub(crate) mod tcx;
#[path = "wan_apply.rs"]
pub(crate) mod wan_apply;

#[derive(Clone, Debug)]
struct SupervisionComponent {
    id: &'static str,
    state: &'static str,
    reason: String,
}

#[derive(Clone, Debug, Default)]
struct SupervisionState {
    waiting: bool,
    components: Vec<SupervisionComponent>,
    weighted: Option<WeightedSupervision>,
}

/// Weighted-mode deployment facts published beside the component lifecycle.
/// `multipath_hash_policy` is `Active`'s own state word; the two `*_unavailable`
/// flags are deployment-shape gaps that do not fail the weighted IPv4 gateway.
#[derive(Clone, Debug)]
pub(crate) struct WeightedSupervision {
    pub nat_unavailable: bool,
    pub ipv6_unavailable: bool,
    pub multipath_hash_policy: &'static str,
    pub multipath_hash_policy_degraded: bool,
}

/// Component-level lifecycle supervision shared by the management owner and
/// the background data-plane driver. `waiting` is the old `read_only`/gate
/// flag: true while the data plane is not ready to arbitrate network writes.
/// Component states use the closed English machine vocabulary
/// `ready|waiting|degraded|unavailable|needs_recovery`; the L1 overview in
/// `/api/v1/status` keeps its own Chinese components unchanged.
#[derive(Clone, Default)]
pub(crate) struct Supervision {
    inner: Arc<std::sync::Mutex<SupervisionState>>,
}

impl Supervision {
    pub(crate) fn new(waiting: bool) -> Self {
        Self {
            inner: Arc::new(std::sync::Mutex::new(SupervisionState {
                waiting,
                components: Vec::new(),
                weighted: None,
            })),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SupervisionState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn waiting(&self) -> bool {
        self.lock().waiting
    }

    pub(crate) fn set_waiting(&self, waiting: bool) {
        self.lock().waiting = waiting;
    }

    pub(crate) fn set(&self, id: &'static str, lifecycle: &'static str, reason: impl Into<String>) {
        let reason = reason.into();
        let mut guard = self.lock();
        if let Some(component) = guard.components.iter_mut().find(|item| item.id == id) {
            component.state = lifecycle;
            component.reason = reason;
            return;
        }
        guard.components.push(SupervisionComponent {
            id,
            state: lifecycle,
            reason,
        });
    }

    pub(crate) fn set_weighted(&self, weighted: WeightedSupervision) {
        self.lock().weighted = Some(weighted);
    }

    #[allow(dead_code)]
    pub(crate) fn clear(&self, id: &str) {
        self.lock().components.retain(|item| item.id != id);
    }

    fn view(&self) -> Value {
        let state = self.lock();
        let mut value = json!({
            "waiting": state.waiting,
            "components": state.components.iter().map(|component| json!({
                "id": component.id,
                "state": component.state,
                "reason": component.reason,
            })).collect::<Vec<_>>(),
        });
        if let Some(weighted) = &state.weighted {
            value["weighted"] = json!({
                "nat_unavailable": weighted.nat_unavailable,
                "ipv6_unavailable": weighted.ipv6_unavailable,
                "multipath_hash_policy": weighted.multipath_hash_policy,
                "multipath_hash_policy_degraded": weighted.multipath_hash_policy_degraded,
            });
        }
        value
    }
}

/// A runtime owner that may be unavailable: construction can fail without
/// taking the management plane down, and `dns`/`status` are replaced when a
/// data-plane generation negotiates different upstreams.
struct SharedOwner<T> {
    inner: Arc<std::sync::RwLock<Result<Arc<T>, String>>>,
}

impl<T> Clone for SharedOwner<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<T> SharedOwner<T> {
    fn new(value: Result<Arc<T>, String>) -> Self {
        Self {
            inner: Arc::new(std::sync::RwLock::new(value)),
        }
    }

    fn get(&self) -> Result<Arc<T>, String> {
        self.inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, value: Result<Arc<T>, String>) {
        *self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = value;
    }
}

/// Management state must stay readable when a runtime owner cannot be built.
/// The failure keeps its component name instead of becoming a fake snapshot.
/// The `kind` stays inside the closed vocabulary the CLI already names, and
/// the component travels in the message.
pub(crate) fn unavailable(stage: &'static str, component: &str, reason: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        stage,
        format!("{component} is unavailable: {reason}"),
    );
    error.kind = Some(
        match stage {
            "dns" => "unavailable",
            "status" => "unavailable",
            _ => "unavailable",
        }
        .into(),
    );
    error.outcome = Some("unavailable".into());
    error
}

#[derive(Clone)]
pub struct AppState {
    pub(crate) weighted_enabled: Option<Arc<std::sync::RwLock<Vec<crate::wan_api::LinkState>>>>,
    pub(crate) supervision: Supervision,
    pub(crate) wan: Arc<Config>,
    /// The configuration the current data-plane generation is actually
    /// running. Weighted and primary-backup generations replace it (projected
    /// uplinks, selected WAN) without rebuilding the management plane; the
    /// static `wan` above keeps file-owned settings such as the TCX order.
    active: SharedOwner<Config>,
    pub(crate) wan_apply: Option<Arc<wan_apply::Control>>,
    token: Arc<String>,
    /// The single administrator account, bootstrap token and sessions.
    pub(crate) auth: Arc<crate::auth::AuthStore>,
    /// Whether this server serves the management API over TLS.
    pub(crate) tls: bool,
    dns: SharedOwner<DnsResolver>,
    status: SharedOwner<StatusService>,
    network: SharedOwner<NetworkService>,
    lan: SharedOwner<LanSurface>,
}

impl AppState {
    /// The route-selection flags the management API publishes for multi-uplink
    /// configurations. Weighted generations fill them from `Active`; the
    /// primary-backup generation fills the selected/standby rows itself.
    pub(crate) fn weighted_flags(
        &self,
    ) -> Option<Arc<std::sync::RwLock<Vec<crate::wan_api::LinkState>>>> {
        self.weighted_enabled.clone()
    }

    pub(crate) fn active_config(&self) -> Arc<Config> {
        self.active.get().unwrap_or_else(|_| self.wan.clone())
    }

    pub(crate) fn publish_active(&self, config: Config) {
        self.active.set(Ok(Arc::new(config)));
    }

    /// Install the owners a new data-plane generation negotiated: the active
    /// configuration, its LAN surface and the DNS/status services built from
    /// the same effective configuration. Failure of a derived owner is named
    /// on its own endpoint instead of taking the generation down.
    pub(crate) fn publish_generation(
        &self,
        active: Config,
        effective: &Config,
        lan: Arc<LanSurface>,
    ) {
        self.publish_active(active);
        crate::observability::attach_lan(lan.clone());
        self.lan.set(Ok(lan));
        self.dns.set(
            DnsResolver::new(effective)
                .map(Arc::new)
                .map_err(|error| error.to_string()),
        );
        self.status.set(
            StatusService::new(effective)
                .map(Arc::new)
                .map_err(|error| error.to_string()),
        );
    }

    pub(crate) fn network_owner(&self) -> Result<Arc<NetworkService>, ApiError> {
        self.network
            .get()
            .map_err(|reason| unavailable("network_unavailable", "network", &reason))
    }

    pub(crate) fn lan_owner(&self) -> Result<Arc<LanSurface>, ApiError> {
        self.lan
            .get()
            .map_err(|reason| unavailable("lan_start", "lan", &reason))
    }

    pub(crate) fn dns_owner(&self) -> Result<Arc<DnsResolver>, ApiError> {
        self.dns
            .get()
            .map_err(|reason| unavailable("dns", "dns", &reason))
    }

    pub(crate) fn status_owner(&self) -> Result<Arc<StatusService>, ApiError> {
        self.status
            .get()
            .map_err(|reason| unavailable("status", "status", &reason))
    }
}

fn weighted_config(config: &Config) -> bool {
    config.uplinks.iter().any(|link| link.weight.is_some())
}

/// The active-configuration shape the management API reports for a
/// multi-uplink generation: the projected generation plus the desired uplink
/// list. `active_uplinks` is the configured list; the per-link selection is
/// published separately in the shared flags owner.
fn published_active(base: &Config, effective: &Config) -> Config {
    let mut active = base.clone();
    active.wan = effective.wan.clone();
    active
}

/// Initial `uplink_status` rows for a multi-uplink configuration before its
/// first generation publishes anything. Weighted rows name the mode that has
/// to establish; primary-backup rows are waiting or unmanaged until a link is
/// selected.
fn initial_link_states(config: &Config, waiting: bool) -> Vec<crate::wan_api::LinkState> {
    config
        .uplinks
        .iter()
        .map(|link| crate::wan_api::LinkState {
            selected: false,
            reason: if weighted_config(config) {
                match link.wan.mode {
                    loimi_core::config::WanMode::Dhcp => "awaiting_lease",
                    loimi_core::config::WanMode::Pppoe => "awaiting_session",
                    loimi_core::config::WanMode::Static => "unavailable",
                }
            } else if waiting {
                "waiting"
            } else {
                "unmanaged"
            },
        })
        .collect()
}

#[derive(Serialize)]
struct ErrorEnvelope {
    schema_version: u32,
    status: &'static str,
    stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Box<Value>>,
    captured_at: String,
    source_revision: String,
    error: String,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    status: StatusCode,
    stage: String,
    message: String,
    kind: Option<String>,
    outcome: Option<String>,
    details: Option<Box<Value>>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, stage: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            stage: stage.into(),
            message: message.into(),
            kind: None,
            outcome: None,
            details: None,
        }
    }

    /// A failure raised inside the API layer rather than by a domain seam.
    pub(crate) fn internal(stage: &str, message: impl Into<String>) -> Self {
        let mut error = Self::new(StatusCode::INTERNAL_SERVER_ERROR, stage, message);
        error.kind = Some(stage.into());
        error
    }

    /// A seam that did not answer in time. `503` because the gateway may be
    /// wedged rather than the request being wrong.
    pub(crate) fn timeout(stage: &str, message: impl Into<String>) -> Self {
        let mut error = Self::new(StatusCode::SERVICE_UNAVAILABLE, stage, message);
        error.kind = Some(stage.into());
        error.outcome = Some(stage.into());
        error
    }

    /// A **mutation** whose outcome this gateway cannot state. The request timed
    /// out or a sibling call is still running, but the blocking work it started
    /// was not cancelled: it may still have taken effect. This is deliberately
    /// not `timeout` and not `internal`: an operator who reads it as "it failed"
    /// retries a call that may already have applied NAT, bound sockets or dropped
    /// a lease book, and a retry is what turns one unanswered start into two.
    ///
    /// `503` because the authoritative answer is not available from this
    /// response; `outcome = lan_outcome_unknown` names the state so a client can
    /// tell it apart from a refusal (`kind`) and route to the status read.
    ///
    /// `details` also names the one action left to an operator
    /// ([`LAN_OPERATOR_ACTION`]) and states the boundary it comes from: the
    /// worker cannot be cancelled and nothing here will restart it, so a caller
    /// that keeps waiting or retrying has no exit. Naming the action in the
    /// envelope, not only in the docs, is what keeps a script from inventing one.
    pub(crate) fn unknown_outcome(stage: &str, message: impl Into<String>) -> Self {
        let mut error = Self::new(StatusCode::SERVICE_UNAVAILABLE, stage, message);
        error.kind = Some("outcome_unknown".into());
        error.outcome = Some("unknown".into());
        error.details = Some(Box::new(serde_json::json!({
            "status_path": crate::lan_api::LAN_STATUS_PATH,
            "retry": "query_status_first",
            "operator_action": crate::lan_api::LAN_OPERATOR_ACTION,
            "operator_action_note": crate::lan_api::LAN_OPERATOR_ACTION_NOTE,
        })));
        error
    }

    /// A lifecycle call refused because another one has not answered yet. The
    /// refusal is a `409`: nothing here is unknown about *this* request — it was
    /// never started — but the slice's state is owned by the call still running.
    ///
    /// It carries the same `operator_action` as [`unknown_outcome`], with the
    /// note that says what makes the refusal a restart case: the refusal by
    /// itself only proves an earlier call owns the gate (a merely slow call
    /// produces it too), so the note is conditional on the status read still
    /// reporting that call unanswered. The action is still named here, because a
    /// caller that holds this envelope has no other way to learn that the gate
    /// cannot be waited out — it does not queue calls.
    pub(crate) fn in_flight(stage: &str, message: impl Into<String>) -> Self {
        let mut error = Self::new(StatusCode::CONFLICT, stage, message);
        error.kind = Some("lifecycle_busy".into());
        error.outcome = Some("unknown".into());
        error.details = Some(Box::new(serde_json::json!({
            "status_path": crate::lan_api::LAN_STATUS_PATH,
            "retry": "query_status_first",
            "operator_action": crate::lan_api::LAN_OPERATOR_ACTION,
            "operator_action_note": crate::lan_api::LAN_OPERATOR_ACTION_NOTE_BUSY,
        })));
        error
    }

    /// Stage the envelope will report. Read by tests that assert a *named*
    /// failure instead of a status code alone.
    pub fn stage(&self) -> &str {
        &self.stage
    }

    /// HTTP status this failure will answer with.
    pub fn status_code(&self) -> u16 {
        self.status.as_u16()
    }

    /// Named `kind`, when the failure has one.
    pub fn kind(&self) -> Option<&str> {
        self.kind.as_deref()
    }

    /// `outcome`, when the failure describes a state rather than a refusal.
    pub fn outcome(&self) -> Option<&str> {
        self.outcome.as_deref()
    }

    /// Structured facts carried in `details`.
    pub fn details(&self) -> serde_json::Map<String, Value> {
        self.details
            .as_deref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    }

    /// Operator-facing message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The envelope's `status` word.
    ///
    /// Not derivable from the HTTP code: `failed` and `unresolved` are both
    /// errors here, and the difference is whether the gateway knows what
    /// happened. Two kinds are `unresolved`, and both are lifecycle verbs that
    /// may still take effect after the request gave up:
    ///
    /// * `outcome_unknown` — the call outlived its deadline;
    /// * `lifecycle_busy` — an earlier call of the same gate is still running.
    ///
    /// Everything else is `failed`, because a known refusal must stay a known
    /// refusal. Keyed on the explicit kinds, not on `outcome == "unknown"`, so a
    /// future seam that happens to use that word cannot silently reclassify its
    /// failure as `unresolved` and let a script retry it.
    fn verdict(&self) -> &'static str {
        match self.kind.as_deref() {
            Some("outcome_unknown" | "lifecycle_busy") => "unresolved",
            _ => "failed",
        }
    }

    pub(crate) fn from_error(error: Error) -> Self {
        let status = match error.stage() {
            "authentication" => StatusCode::UNAUTHORIZED,
            "dns_query" | "request_json" | "http_route" | "http_method" => StatusCode::BAD_REQUEST,
            "dns_timeout" => StatusCode::GATEWAY_TIMEOUT,
            "dns_upstream" => StatusCode::BAD_GATEWAY,
            "network_cas" => StatusCode::CONFLICT,
            "network_apply" if error.kind() == Some("observe_unknown") => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            "network_apply" if error.kind() == Some("precondition_failed") => StatusCode::GONE,
            "network_apply" => StatusCode::CONFLICT,
            "network_reconcile" => StatusCode::CONFLICT,
            "network_plan" if error.kind() == Some("self_lock") => StatusCode::CONFLICT,
            "network_plan" => StatusCode::GONE,
            "network_precondition" => StatusCode::GONE,
            "network_observe" => StatusCode::NOT_FOUND,
            "operation_lookup" => StatusCode::NOT_FOUND,
            "network_config" => StatusCode::BAD_REQUEST,
            "config_lan" | "lan_plan" => StatusCode::BAD_REQUEST,
            // Both refusals mean "a gateway is already serving this slice": one
            // found the phase `Running` in this process, the other found the
            // lease lock held by another process. They are the same operator
            // situation, so they get the same `409`. Mapping `lan_already_running`
            // to the generic `500` would say "this gateway is broken", when the
            // truth is "this request was refused and owns nothing".
            //
            // Matched on the **kind**, not on `(stage, kind)`: `LeaseLock`
            // raises it under `lan_lock` while `LanService::start` re-stages it
            // as `lan_start`, so keying on the stage would let the same refusal
            // answer `409` or `500` depending on which layer reported it.
            "lan_start" | "lan_lock" if error.kind() == Some("lan_already_running") => {
                StatusCode::CONFLICT
            }
            // Every phase refusal on a lifecycle verb is the same class as
            // `already_started`: `LanService` found the slice `Running`,
            // `Starting` or `Stopping` in this process, refused before touching
            // the lease book, ownct or a port, and owns nothing. `Starting`
            // and `Stopping` used to fall through to the generic `500`, which
            // told an operator the gateway was broken while it was healthy and
            // merely busy — and the same `already_stopping` answered `409` on
            // `lan_stop`, so one refusal had two status codes depending on the
            // verb that met it.
            //
            // `409` here is not a claim of uncertainty: `verdict()` still reads
            // these kinds as `failed`, unlike the `409 unresolved`
            // `lifecycle_busy` that the API gate answers with.
            "lan_start"
                if matches!(
                    error.kind(),
                    Some("already_started" | "already_starting" | "already_stopping")
                ) =>
            {
                StatusCode::CONFLICT
            }
            "lan_stop" if error.kind() == Some("already_stopping") => StatusCode::CONFLICT,
            "lan_start" if error.kind() == Some("lan_disabled") => StatusCode::BAD_REQUEST,
            // The record refusals are classified by core, not here. Five named kinds
            // (the four namespace words and the pre-global baseline) used to fall
            // through to the generic `500`, which told an operator "this gateway is
            // broken" about a state that is neither broken nor unknown: the record is
            // readable, nothing was written, and the repair is a named action on a
            // named file. The table lives in `loimi_core::lan::refusal` beside the
            // constants that raise the kinds, so the API, the CLI and the docs cannot
            // drift from one another.
            _ if loimi_core::lan::refusal_facts(error.kind().unwrap_or_default()).is_some() => {
                StatusCode::from_u16(
                    loimi_core::lan::refusal_facts(error.kind().unwrap_or_default())
                        .expect("checked immediately above")
                        .http_status,
                )
                .unwrap_or(StatusCode::CONFLICT)
            }
            // A failed stop or bind leaves owned kernel state behind, and an
            // unusable lock file is this machine's configuration defect; those
            // are a gateway that needs an operator, not a client-shaped 4xx.
            "lan_stop" | "lan_start" | "lan_bind" | "lan_nat" => StatusCode::INTERNAL_SERVER_ERROR,
            "network_link" | "network_address"
                if matches!(error.kind(), Some("permission_denied")) =>
            {
                StatusCode::FORBIDDEN
            }
            "network_link" | "network_address"
                if matches!(error.kind(), Some("invalid_request")) =>
            {
                StatusCode::BAD_REQUEST
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let kind = error.kind().unwrap_or(error.stage()).to_owned();
        let mut result = Self::new(status, error.stage(), error.message());
        result.kind = Some(kind.clone());
        // A classified record refusal names the one action left to an operator, in the
        // same place the lifecycle envelopes name theirs. It is *not*
        // `restart_process`: a restart leaves the stale file exactly where it is.
        if let Some(facts) = loimi_core::lan::refusal_facts(&kind) {
            result.details = Some(Box::new(serde_json::json!({
                "operator_action": facts.operator_action,
                "operator_action_note": facts.operator_action_note,
            })));
        }
        if error.stage().starts_with("dns_")
            || error.stage().starts_with("network_")
            || error.stage().starts_with("lan_")
            || error.stage() == "operation_lookup"
        {
            result.outcome = Some(kind);
        }
        result
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (
            self.status,
            Json(ErrorEnvelope {
                schema_version: 1,
                status: self.verdict(),
                stage: self.stage,
                kind: self.kind,
                outcome: self.outcome,
                details: self.details,
                captured_at: captured_at(),
                source_revision: SOURCE_REVISION.into(),
                error: self.message,
            }),
        )
            .into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, "Bearer".parse().unwrap());
        }
        response
    }
}

#[derive(Serialize)]
struct Versioned<T> {
    schema_version: u32,
    #[serde(flatten)]
    value: T,
}

#[derive(Serialize)]
struct Health {
    schema_version: u32,
    version: &'static str,
    status: &'static str,
    captured_at: String,
    source_revision: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveRequest {
    name: String,
    record_type: String,
}

pub fn build_router(config: &Config) -> Result<Router, ApiError> {
    let network = NetworkService::new(config).map(Arc::new);
    let lan = LanSurface::new(config).map(Arc::new);
    let state = build_state_inner(
        config,
        network.map_err(|error| error.to_string()),
        lan.map_err(|error| error.to_string()),
        false,
        &[],
        None,
        wan_apply::control(),
        Supervision::new(false),
    )?;
    Ok(routes_for(state))
}

/// Build the management router for a configuration at a known path. The
/// management state directory and the runtime config path are resolved from
/// that path, so quickstart and `serve` agree on the same accounts, sessions
/// and bootstrap token.
pub fn build_router_at(config: &Config, config_path: &Path) -> Result<Router, ApiError> {
    loimi_core::proxy::runtime::set_config_path(config_path.to_path_buf());
    build_router(config)
}

/// Open the administrator store for the configuration currently being served.
/// When the process has a config path (serve/quickstart) it is resolved from
/// there; tests without one derive the state directory from `network.state-path`.
fn auth_store(config: &Config) -> Result<Arc<crate::auth::AuthStore>, ApiError> {
    let path = loimi_core::proxy::runtime::config_path();
    let store = match path.as_deref() {
        Some(path) => crate::auth::AuthStore::load_for(config, Some(path)),
        None => {
            let dir = crate::state::management_dir(config, None).map_err(|error| {
                ApiError::from_error(Error::new("auth_storage", error.to_string()))
            })?;
            crate::auth::AuthStore::open(&dir, crate::auth::AuthSettings::from_config(config))
        }
    }
    .map_err(ApiError::from_error)?;
    Ok(Arc::new(store))
}

/// Same public router with an injected network owner (used by product tests).
pub fn build_router_with_network(
    config: &Config,
    network: Arc<NetworkService>,
) -> Result<Router, ApiError> {
    build_router_with_owners_result(config, Ok(network), LanSurface::new(config).map(Arc::new))
}

/// Same public router with both owners injected.
///
/// The LAN surface is a parameter so a test can hand in seams that block on
/// purpose: the "call did not answer" contract is otherwise only reachable with
/// a genuinely wedged gateway, and a contract that can only be tested by wedging
/// a gateway is a contract nobody tests.
pub fn build_router_with_owners(
    config: &Config,
    network: Arc<NetworkService>,
    lan: Arc<LanSurface>,
) -> Result<Router, ApiError> {
    build_router_with_owners_result(config, Ok(network), Ok(lan))
}

fn build_router_with_owners_result(
    config: &Config,
    network: Result<Arc<NetworkService>, Error>,
    lan: Result<Arc<LanSurface>, Error>,
) -> Result<Router, ApiError> {
    let state = build_state_inner(
        config,
        network.map_err(|error| error.to_string()),
        lan.map_err(|error| error.to_string()),
        false,
        &[],
        None,
        wan_apply::control(),
        Supervision::new(false),
    )?;
    Ok(routes_for(state))
}

/// Build the management state shared by the long-lived management server and
/// the background data-plane driver. Runtime owners that cannot be constructed
/// are recorded as unavailable instead of failing the management plane; only
/// authentication storage is fatal.
#[allow(clippy::too_many_arguments)]
fn build_state_inner(
    config: &Config,
    network: Result<Arc<NetworkService>, String>,
    lan: Result<Arc<LanSurface>, String>,
    waiting: bool,
    links: &[loimi_core::uplinks::Uplink],
    weighted_enabled: Option<Arc<std::sync::RwLock<Vec<crate::wan_api::LinkState>>>>,
    control: Option<Arc<wan_apply::Control>>,
    supervision: Supervision,
) -> Result<AppState, ApiError> {
    let mut runtime = config.clone();
    if !links.is_empty() {
        runtime.uplinks = links.to_vec();
    }
    if let Some(flags) = &weighted_enabled {
        wan_apply::weighted(flags.clone());
    }
    let _ = waiting;
    let active = SharedOwner::new(Ok(Arc::new(runtime.clone())));
    let state = AppState {
        weighted_enabled,
        supervision,
        wan: Arc::new(runtime),
        active,
        wan_apply: control,
        token: Arc::new(config.management.token.clone()),
        auth: auth_store(config)?,
        tls: config.management.tls.is_some(),
        dns: SharedOwner::new(
            DnsResolver::new(config)
                .map(Arc::new)
                .map_err(|error| error.to_string()),
        ),
        status: SharedOwner::new(
            StatusService::new(config)
                .map(Arc::new)
                .map_err(|error| error.to_string()),
        ),
        network: SharedOwner::new(network),
        lan: SharedOwner::new(lan),
    };
    if let Ok(surface) = state.lan.get() {
        crate::observability::attach_lan(surface);
    }
    Ok(state)
}

fn routes_for(state: AppState) -> Router {
    let api = Router::new()
        .route("/api/v1/status", get(status))
        .route("/api/v1/proxy/status", get(proxy_status))
        .route("/api/v1/proxy/diagnostics", get(proxy_diagnostics))
        .route(
            "/api/v1/proxy/reload",
            post(|uri, body| proxy_control("reload", uri, body)),
        )
        .route(
            "/api/v1/proxy/pause",
            post(|uri, body| proxy_control("pause", uri, body)),
        )
        .route(
            "/api/v1/proxy/resume",
            post(|uri, body| proxy_control("resume", uri, body)),
        )
        .route("/api/v1/proxy/check", post(proxy_check))
        .route("/api/v1/proxy/groups", get(proxy_groups))
        .route("/api/v1/proxy/groups/select", post(proxy_select))
        .route("/api/v1/proxy/subscriptions/refresh", post(proxy_refresh))
        .route("/api/v1/proxy/subscriptions", get(subscription_list))
        .route("/api/v1/proxy/subscriptions/put", post(subscription_put))
        .route(
            "/api/v1/proxy/subscriptions/delete",
            post(subscription_delete),
        )
        .route("/api/v1/wan/status", get(crate::wan_api::status))
        .route(
            "/api/v1/wan/apply",
            get(crate::wan_api::apply_status).post(crate::wan_api::apply),
        )
        .route(
            "/api/v1/wan/config",
            get(crate::wan_api::config).put(crate::wan_api::put_config),
        )
        .route("/api/v1/wan/recover", post(recover_wan))
        .route("/api/v1/network/interfaces", get(interfaces))
        .route(
            "/api/v1/network/interfaces/{id}/config",
            get(interface_config).put(put_interface_config),
        )
        .route("/api/v1/network/interfaces/{id}/plan", post(plan_interface))
        .route(
            "/api/v1/network/interfaces/{id}/apply",
            post(apply_interface),
        )
        .route("/api/v1/network/reconcile", post(reconcile))
        .route("/api/v1/operations/{id}", get(operation))
        .route("/api/v1/dns/resolve", post(resolve))
        .route("/api/v1/lan/status", get(lan_status))
        .route("/api/v1/lan/config", get(lan_config))
        .route("/api/v1/lan/tcx-order", get(tcx::get).put(tcx::put))
        .route(
            "/api/v1/lan/tcx-chains",
            get(tcx::chains).put(tcx::move_group),
        )
        .route("/api/v1/lan/leases", get(lan_leases))
        .route("/api/v1/lan/start", post(lan_start))
        .route("/api/v1/lan/stop", post(lan_stop))
        .merge(crate::maintenance_api::routes(
            state.wan.network.state_path.clone(),
        ))
        .merge(crate::auth::routes())
        .merge(crate::operations_api::routes())
        .merge(crate::observability::routes())
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route_layer(middleware::from_fn_with_state(state.clone(), wan_gate))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::authorize,
        ))
        .with_state(state.clone());
    Router::new()
        .route("/healthz", get(health))
        .merge(crate::embedded_ui::routes())
        .merge(api)
        .layer(middleware::from_fn(request_tracing))
        .fallback(
            |method: axum::http::Method, uri: axum::http::Uri| async move {
                let stage = if method == axum::http::Method::OPTIONS {
                    "http_method"
                } else {
                    "http_route"
                };
                ApiError::new(
                    StatusCode::NOT_FOUND,
                    stage,
                    format!("no route for {method} {uri}"),
                )
            },
        )
        .with_state(state)
}

async fn method_not_allowed() -> ApiError {
    let mut error = ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "http_method",
        "method not allowed",
    );
    error.kind = Some("method_not_allowed".into());
    error
}

async fn health() -> impl IntoResponse {
    Json(Health {
        schema_version: 1,
        version: env!("CARGO_PKG_VERSION"),
        status: "ok",
        captured_at: captured_at(),
        source_revision: SOURCE_REVISION.into(),
    })
}

/// Paths that never take the network owner and therefore stay writable while a
/// WAN generation is waiting to become ready. The waiting state is a reason to
/// diagnose and to save the desired configuration, not a reason to refuse
/// login, administration, proxy control or the recovery action.
fn independent_of_data_plane(path: &str, method: &axum::http::Method) -> bool {
    let _ = method;
    path == "/api/v1/wan/apply"
        || path == "/api/v1/wan/recover"
        || path == "/api/v1/wan/config"
        || path == "/api/v1/dns/resolve"
        || path.starts_with("/api/v1/auth/")
        || path.starts_with("/api/v1/admin/")
        || path.starts_with("/api/v1/proxy/")
        || path.starts_with("/api/v1/observability/")
        || path.starts_with("/api/v1/governance/maintenance")
        || path.starts_with("/api/v1/operations")
        || path == "/api/v1/network/interfaces"
        // LAN lifecycle is the operator's own owner decision, not a network
        // write that races WAN activation: the weighted supervisor waits for
        // this slice, and a LAN start failure must stay recoverable through
        // the API while the management plane reports `waiting`.
        || path == "/api/v1/lan/start"
        || path == "/api/v1/lan/stop"
        || path.ends_with("/plan")
}

/// WAN lifecycle gate: while a generation is waiting for WAN readiness, only
/// writes that would race the network owner are refused with the old named
/// envelope; reads, authentication, administration, configuration saves, the
/// proxy and recovery stay available. When a generation is applying or its
/// rollback failed, activation and owner writes are refused as busy while the
/// same independent surface and the recovery action stay reachable. The gate
/// runs inside the authentication layer, so an unauthenticated caller still
/// sees 401 rather than a lifecycle hint.
async fn wan_gate(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let method = request.method();
    let path = request.uri().path();
    let read_only = matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD);
    if state.supervision.waiting() && !read_only && !independent_of_data_plane(path, method) {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "wan_waiting",
            "waiting for WAN readiness",
        )
        .into_response();
    }
    if !read_only
        && !independent_of_data_plane(path, method)
        && state
            .wan_apply
            .as_ref()
            .is_some_and(|control| control.activation_blocked())
    {
        return wan_apply::busy().into_response();
    }
    next.run(request).await
}

/// `POST /api/v1/wan/recover`: re-arm the current saved WAN generation after a
/// rollback failure. It is the only write that changes a `rollback_failed`
/// status; success is reported only after readiness is observed.
async fn recover_wan(State(state): State<AppState>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(control) = state.wan_apply else {
        return Err(crate::wan_api::unavailable());
    };
    let operation = tokio::task::spawn_blocking(move || control.recover())
        .await
        .map_err(|_| ApiError::internal("wan_worker", "WAN worker failed"))??;
    Ok((StatusCode::ACCEPTED, Json(json!(operation))))
}

async fn request_tracing(request: axum::extract::Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    tracing::info!(method = %method, path = %path, status = response.status().as_u16(), "management request");
    response
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyRefresh {
    name: String,
}

#[derive(Deserialize)]
#[serde(tag = "network", rename_all = "lowercase", deny_unknown_fields)]
enum ProxyCheck {
    Tcp { name: String },
    Udp { name: String },
}

fn check_conflict(message: String) -> ApiError {
    let kind = match message.as_str() {
        "check_busy" => "check_busy",
        "check_unavailable" => "check_unavailable",
        _ => "check_failed",
    };
    let mut error = ApiError::new(StatusCode::CONFLICT, "proxy_check", kind);
    error.kind = Some(kind.into());
    error
}

async fn proxy_check(
    uri: axum::http::Uri,
    body: Result<Json<ProxyCheck>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "proxy_check",
            "invalid check request",
        )
    })?;
    let (name, network) = match request {
        ProxyCheck::Tcp { name } => (name, "tcp"),
        ProxyCheck::Udp { name } => (name, "udp"),
    };
    if uri.query().is_some() || name.trim().is_empty() || name.contains(char::is_control) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "proxy_check",
            "invalid check request",
        ));
    }
    loimi_core::proxy::runtime::check_node(&name, network)
        .await
        .map(Json)
        .map_err(check_conflict)
}

fn proxy_conflict(stage: &str, message: String) -> ApiError {
    let kind = match message.as_str() {
        "group revision changed" => "revision_conflict",
        "proxy busy" => "proxy_busy",
        "proxy offline" => "proxy_offline",
        "cannot persist group selection" | "subscription storage unavailable" => "proxy_storage",
        _ => "proxy_rejected",
    };
    let mut error = ApiError::new(StatusCode::CONFLICT, stage, message);
    error.kind = Some(kind.into());
    error
}

async fn proxy_refresh(
    body: Result<Json<ProxyRefresh>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(json_rejection)?;
    if request.name.trim().is_empty() || request.name.contains(char::is_control) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "proxy_refresh",
            "invalid subscription name",
        ));
    }
    loimi_core::proxy::runtime::request_refresh(&request.name)
        .map_err(|message| proxy_conflict("proxy_refresh", message))?;
    Ok(Json(json!({"schema_version":1,"status":"queued"})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubscriptionPut {
    name: String,
    expected_revision: String,
    fragment: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubscriptionDelete {
    name: String,
    expected_revision: String,
}
fn invalid_edit(error: JsonRejection) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return json_rejection(error);
    }
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "subscription_config",
        "invalid subscription request",
    )
}
async fn subscription_list(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    subscription_document(state, None).await
}
async fn subscription_put(
    State(state): State<AppState>,
    body: Result<Json<SubscriptionPut>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(r) = body.map_err(invalid_edit)?;
    subscription_document(state, Some((r.name, r.expected_revision, Some(r.fragment)))).await
}
async fn subscription_delete(
    State(state): State<AppState>,
    body: Result<Json<SubscriptionDelete>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(r) = body.map_err(invalid_edit)?;
    subscription_document(state, Some((r.name, r.expected_revision, None))).await
}
async fn subscription_document(
    state: AppState,
    change: Option<(String, String, Option<String>)>,
) -> Result<Json<Value>, ApiError> {
    let failure = |status, msg| ApiError::new(status, "subscription_config", msg);
    if !state
        .wan
        .proxy
        .as_ref()
        .is_some_and(|cfg| cfg.manage_subscriptions == Some(true))
    {
        return Err(failure(
            StatusCode::FORBIDDEN,
            "subscription management disabled",
        ));
    }
    let path = loimi_core::proxy::runtime::config_path()
        .ok_or_else(|| failure(StatusCode::FORBIDDEN, "configuration unavailable"))?;
    let result = tokio::task::spawn_blocking(move || {
        loimi_core::proxy::sub_store::managed(
            &path,
            &state.token,
            change
                .as_ref()
                .map(|(name, rev, body)| (name.as_str(), rev.as_str(), body.as_deref())),
        )
    })
    .await
    .map_err(|_| {
        failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "configuration operation failed",
        )
    })?;
    result.map(Json).map_err(|e| match e {
        "forbidden" => failure(StatusCode::FORBIDDEN, "subscription management disabled"),
        "configuration with proxy includes is read-only" => failure(
            StatusCode::FORBIDDEN,
            "configuration with proxy includes is read-only",
        ),
        "configuration revision changed" => {
            failure(StatusCode::CONFLICT, "configuration revision changed")
        }
        "invalid subscription change" => {
            failure(StatusCode::BAD_REQUEST, "invalid subscription change")
        }
        _ => failure(
            StatusCode::SERVICE_UNAVAILABLE,
            "configuration unavailable or read-only",
        ),
    })
}
async fn proxy_groups() -> Json<Value> {
    Json(loimi_core::proxy::runtime::group_choices())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxySelect {
    expected_revision: usize,
    subscription: String,
    group: String,
    member: Option<String>,
}

async fn proxy_select(
    body: Result<Json<ProxySelect>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(json_rejection)?;
    if [&request.subscription, &request.group]
        .into_iter()
        .chain(request.member.iter())
        .any(|s| s.trim().is_empty() || s.contains(char::is_control))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "proxy_select",
            "invalid subscription, group or member",
        ));
    }
    loimi_core::proxy::runtime::select_member(
        request.subscription,
        request.group,
        request.member,
        request.expected_revision,
    )
    .await
    .map_err(|message| proxy_conflict("proxy_select", message))?;
    Ok(proxy_groups().await)
}

async fn proxy_control(
    action: &str,
    uri: axum::http::Uri,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    if uri.query().is_some()
        || !(body.is_empty()
            || matches!(serde_json::from_slice::<Value>(&body), Ok(Value::Object(fields)) if fields.is_empty()))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "proxy_control",
            "proxy control takes no parameters",
        ));
    }
    loimi_core::proxy::runtime::control(action)
        .await
        .map_err(|message| proxy_conflict("proxy_control", message))?;
    Ok(proxy_status().await)
}

async fn proxy_diagnostics() -> Json<Value> {
    Json(redacted_diagnostics(&loimi_core::proxy::runtime::snapshot()))
}

fn redacted_diagnostics(snapshot: &Value) -> Value {
    // Rebuild even nested objects: status may gain private fields or free-form errors.
    fn decision(row: &Value) -> Option<Value> {
        let network = row["network"].as_str()?;
        let action = row["action"].as_str()?;
        let result = row["result"].as_str()?;
        let domain_source = row["domain_source"].as_str()?;
        if !matches!(network, "tcp" | "udp")
            || !matches!(action, "direct" | "proxy" | "reject")
            || !matches!(result, "connected" | "failed" | "rejected")
            || !matches!(
                domain_source,
                "none" | "dns" | "sniff" | "fake_ip" | "ambiguous"
            )
        {
            return None;
        }
        let reason = match &row["reason"] {
            Value::Null => None,
            value => match value.as_str()? {
                code @ ("interrupted"
                | "invalid_mapping"
                | "target_denied"
                | "no_eligible_node"
                | "direct_failed"
                | "policy_denied"
                | "unknown_node"
                | "account_blocked"
                | "udp_unsupported"
                | "endpoint_denied"
                | "source_withdrawn"
                | "relay_port_unavailable"
                | "transport_failed") => Some(code),
                _ => return None,
            },
        };
        Some(json!({
            "sequence": row["sequence"].as_u64()?, "attempts": row["attempts"].as_u64()?,
            "network": network, "action": action, "result": result,
            "domain_source": domain_source, "reason": reason,
            "borrowed_dns_health": row["borrowed_dns_health"].as_bool()?,
        }))
    }
    let decisions: Vec<_> = snapshot["recent_decisions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(decision)
        .collect();
    let cache = &snapshot["endpoint_cache"];
    json!({
        "schema_version": 1, "redacted": true,
        "generation": snapshot["generation"].as_u64(), "running": snapshot["running"].as_bool(),
        "decisions_evicted": snapshot["decisions_evicted"].as_u64(),
        "recent_decisions": decisions,
        "endpoint_cache": {
            "hits": cache["hits"].as_u64().unwrap_or_default(),
            "misses": cache["misses"].as_u64().unwrap_or_default(),
            "expired": cache["expired"].as_u64().unwrap_or_default(),
            "invalidated": cache["invalidated"].as_u64().unwrap_or_default(),
        },
    })
}

async fn proxy_status() -> Json<Value> {
    let mut snapshot = loimi_core::proxy::runtime::snapshot();
    snapshot["schema_version"] = json!(1);
    Json(snapshot)
}

async fn status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let inventory = match InterfaceInventory::discover() {
        Ok(inventory) => inventory,
        Err(error) => {
            tracing::warn!(%error, "interface inventory unavailable; reporting named degradation");
            let mut value = json!({
                "schema_version": 1,
                "captured_at": captured_at(),
                "source_revision": SOURCE_REVISION,
                "started_at": captured_at(),
                "uptime_seconds": 0,
                "version": env!("CARGO_PKG_VERSION"),
                "network": {"interface_count": 0, "up_count": 0},
                "dns": {"upstreams": [], "last_query": null},
                "components": [],
            });
            value["inventory_error"] = json!(error.to_string());
            value["supervision"] = state.supervision.view();
            return Ok(Json(value));
        }
    };
    // The status owner and the inventory are independent facts. When the
    // status service itself could not be constructed, the same overview still
    // answers with the inventory and the supervision components rather than
    // becoming a 500 for the whole management plane.
    let mut snapshot = match state.status_owner() {
        Ok(status) => match status.snapshot(&inventory) {
            Ok(snapshot) => serde_json::to_value(Versioned {
                schema_version: 1,
                value: snapshot,
            })
            .map_err(|error| {
                ApiError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "response_json",
                    error.to_string(),
                )
            })?,
            Err(error) => {
                tracing::warn!(%error, "status snapshot unavailable; reporting named degradation");
                json!({
                    "schema_version": 1,
                    "captured_at": inventory.captured_at,
                    "source_revision": inventory.source_revision,
                    "version": env!("CARGO_PKG_VERSION"),
                    "started_at": captured_at(),
                    "uptime_seconds": 0,
                    "network": {"interface_count": inventory.interfaces.len(), "up_count": 0},
                    "dns": {"upstreams": [], "last_query": null},
                    "components": [],
                    "status_error": error.to_string(),
                })
            }
        },
        Err(error) => {
            tracing::warn!(error = %error.message(), "status service unavailable; reporting named degradation");
            json!({
                "schema_version": 1,
                "captured_at": inventory.captured_at,
                "source_revision": inventory.source_revision,
                "version": env!("CARGO_PKG_VERSION"),
                "started_at": captured_at(),
                "uptime_seconds": 0,
                "network": {"interface_count": inventory.interfaces.len(), "up_count": 0},
                "dns": {"upstreams": [], "last_query": null},
                "components": [],
                "status_error": error.message(),
            })
        }
    };
    // The LAN slice joins the service inventory only when `lan` is configured:
    // an unconfigured service must not be counted as a healthy component, and a
    // configured one must not be invisible to the overview. A LAN surface that
    // could not be constructed still reports itself under its own component
    // name instead of turning the overview into a 500.
    match state.lan_owner() {
        Ok(lan) => {
            if let Ok(Some(component)) = blocking(lan, |surface| surface.component()).await
                && let Some(components) = snapshot["components"].as_array_mut()
            {
                components.push(serde_json::to_value(component).unwrap_or(Value::Null));
            }
        }
        Err(error) => {
            if let Some(components) = snapshot["components"].as_array_mut() {
                components.push(json!({
                    "id": "lan",
                    "name": "LAN",
                    "state": "未知",
                    "reason": error.message(),
                    "observed_at": captured_at(),
                }));
            }
        }
    }
    snapshot["supervision"] = state.supervision.view();
    Ok(Json(snapshot))
}

/// None of the LAN reads may run on a reactor thread: they inspect ownct, stat the
/// lease file or join socket threads. Writes run through the same seam.
async fn lan_status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let lan = state.lan_owner()?;
    let status = blocking(lan, |surface| surface.status()).await?;
    Ok(Json(json!(status)))
}

async fn lan_config(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let lan = state.lan_owner()?;
    let config = blocking(lan, |surface| surface.config()).await?;
    Ok(Json(config))
}

async fn lan_leases(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let lan = state.lan_owner()?;
    let leases = blocking(lan, |surface| surface.leases()).await?;
    Ok(Json(leases))
}

/// `POST /api/v1/lan/start` and `/stop` carry no knobs today. The body is
/// accepted when absent or an empty JSON object and refused otherwise, so a
/// caller cannot believe an ignored option took effect.
///
/// Both verbs go through [`lifecycle`](crate::lan_api::lifecycle), not the
/// read-only seam: a request that times out leaves the mutation running, so it
/// answers `503 lan_outcome_unknown` with `/api/v1/lan/status` as the only
/// authority. Reporting `failed` here would be a lie that invites a retry of a
/// call which may already have applied.
async fn lan_start(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    empty_body(&body)?;
    let lan = state.lan_owner()?;
    let gate = lan.gate();
    let status = lifecycle(lan, gate, "start", |surface| surface.start()).await?;
    Ok(Json(json!(status)))
}

async fn lan_stop(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    empty_body(&body)?;
    let lan = state.lan_owner()?;
    let gate = lan.gate();
    let status = lifecycle(lan, gate, "stop", |surface| surface.stop()).await?;
    Ok(Json(json!(status)))
}

/// Accepts an absent body or `{}`; refuses anything else with the unified JSON
/// envelope so an ignored option can never look applied.
fn empty_body(body: &[u8]) -> Result<(), ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(());
    }
    let value: Value = serde_json::from_slice(body).map_err(|error| {
        ApiError::new(StatusCode::BAD_REQUEST, "request_json", error.to_string())
    })?;
    match value.as_object() {
        Some(object) if object.is_empty() => Ok(()),
        _ => Err({
            let mut error = ApiError::new(
                StatusCode::BAD_REQUEST,
                "request_json",
                "this endpoint accepts no fields; send an empty object",
            );
            error.kind = Some("unknown_field".into());
            error
        }),
    }
}

async fn interfaces() -> Result<Json<Value>, ApiError> {
    let inventory = InterfaceInventory::discover().map_err(ApiError::from_error)?;
    Ok(Json(
        json!({"schema_version": 1, "captured_at": inventory.captured_at, "source_revision": inventory.source_revision, "interfaces": inventory.interfaces}),
    ))
}

async fn resolve(
    State(state): State<AppState>,
    body: Result<Json<ResolveRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            let mut error = ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request_json",
                "request body too large",
            );
            error.kind = Some("payload_too_large".into());
            error
        } else {
            ApiError::new(StatusCode::BAD_REQUEST, "request_json", error.body_text())
        }
    })?;
    validate_query(&request.name, &request.record_type).map_err(ApiError::from_error)?;
    let started = std::time::Instant::now();
    // Keep the real per-upstream attempt list even when every upstream failed:
    // the DNS path view is built from attempts that happened, not from a guess.
    let dns = state.dns_owner()?;
    let detailed = dns
        .resolve_detailed(&request.name, &request.record_type)
        .await;
    let attempts = detailed.attempts;
    let response = detailed.result;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let status = state.status.get().ok();
    match response {
        Ok(response) => {
            if let Some(status) = &status {
                status.record_success(
                    &response.name,
                    &response.record_type,
                    response.answers.len(),
                    response.elapsed_ms,
                );
            }
            Ok(Json(
                json!({"schema_version": 1, "name": response.name, "record_type": response.record_type,
                "answers": response.answers, "upstream": response.upstream, "elapsed_ms": response.elapsed_ms,
                "captured_at": response.captured_at, "source_revision": response.source_revision,
                "outcome": response.outcome, "error": response.error,
                "source": response.source, "attempts": response.attempts}),
            ))
        }
        Err(error) => {
            if let Some(status) = &status {
                status.record_failure(
                    &request.name,
                    &request.record_type,
                    elapsed_ms,
                    error.stage(),
                );
            }
            // The failure envelope cannot carry the attempt list without
            // changing its shape, but the real attempts are recorded on the
            // status service so the path view can still show what was tried.
            let _ = &attempts;
            Err(ApiError::from_error(error))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyRequest {
    plan_id: String,
    expected_revision: Option<String>,
    idempotency_key: String,
    #[serde(default)]
    confirm_irreversible: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconcileRequest {
    #[serde(default)]
    confirm_irreversible: bool,
    /// Per-interface confirmation; `confirm_irreversible` stays the explicit
    /// "confirm every interface" shorthand.
    #[serde(default)]
    confirm_interfaces: Vec<String>,
}

fn json_rejection(error: axum::extract::rejection::JsonRejection) -> ApiError {
    if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        let mut error = ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_json",
            "request body too large",
        );
        error.kind = Some("payload_too_large".into());
        error
    } else {
        ApiError::new(StatusCode::BAD_REQUEST, "request_json", error.body_text())
    }
}

/// A malformed or missing query string must use the same JSON envelope as every
/// other rejection instead of Axum's plain-text `400`, so clients can classify
/// it by `stage`/`kind` exactly like a request-body failure.
pub(crate) fn query_rejection(error: axum::extract::rejection::QueryRejection) -> ApiError {
    let mut result = ApiError::new(StatusCode::BAD_REQUEST, "request_query", error.body_text());
    result.kind = Some("invalid_query".into());
    result.outcome = Some("invalid_query".into());
    result
}

fn network_error(error: Error) -> ApiError {
    ApiError::from_error(error)
}

fn network_error_for(state: &AppState, id: &str, expected: Option<&str>, error: Error) -> ApiError {
    let mut result = network_error(error);
    if result.kind.as_deref() == Some("revision_conflict") {
        let network = state.network.get().ok();
        let current_revision = network
            .as_ref()
            .and_then(|owner| owner.config_revision().ok());
        let current = network
            .as_ref()
            .and_then(|owner| owner.get_config(id).ok())
            .and_then(|view| serde_json::to_value(view).ok());
        result.details = Some(Box::new(
            json!({"expected_revision": expected, "current_revision": current_revision, "current": current}),
        ));
    } else if result.kind.as_deref() == Some("idempotency_conflict") {
        result.details = Some(Box::new(json!({"idempotency_key": null})));
    }
    result
}

async fn interface_config(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let network = state.network_owner()?;
    let view = network.get_config(&id).map_err(network_error)?;
    Ok(Json(serde_json::to_value(view).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_json",
            error.to_string(),
        )
    })?))
}

async fn put_interface_config(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Result<Json<PutConfigRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(json_rejection)?;
    let expected = request.expected_revision.clone();
    let network = state.network_owner()?;
    let view = network
        .put_config(&id, &request)
        .map_err(|error| network_error_for(&state, &id, Some(&expected), error))?;
    Ok(Json(serde_json::to_value(view).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_json",
            error.to_string(),
        )
    })?))
}

async fn plan_interface(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Result<Json<PlanRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(mut request) = body.map_err(json_rejection)?;
    if request.interface_id != id {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "network_plan",
            "interface_id does not match path",
        ));
    }
    let expected = request.expected_revision.clone();
    let network = state.network_owner()?;
    let plan = network
        .plan(&request)
        .map_err(|error| network_error_for(&state, &id, Some(&expected), error))?;
    request.expected_revision = plan.expected_revision.clone();
    Ok(Json(serde_json::to_value(plan).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_json",
            error.to_string(),
        )
    })?))
}

async fn apply_interface(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Result<Json<ApplyRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(json_rejection)?;
    let network = state.network_owner()?;
    let operation = network
        .apply_for_interface_confirmed(
            &request.plan_id,
            &id,
            request.expected_revision.as_deref(),
            &request.idempotency_key,
            request.confirm_irreversible,
        )
        .map_err(|error| {
            network_error_for(&state, &id, request.expected_revision.as_deref(), error)
        })?;
    Ok(Json(serde_json::to_value(operation).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_json",
            error.to_string(),
        )
    })?))
}

async fn operation(
    State(state): State<AppState>,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<Value>, ApiError> {
    let network = state.network_owner()?;
    let operation = network.operation(&id).map_err(network_error)?;
    Ok(Json(serde_json::to_value(operation).map_err(|error| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "response_json",
            error.to_string(),
        )
    })?))
}

async fn reconcile(
    State(state): State<AppState>,
    body: Result<Json<ReconcileRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(request) = body.map_err(json_rejection)?;
    let network = state.network_owner()?;
    let report = network
        .reconcile_selected(request.confirm_irreversible, &request.confirm_interfaces)
        .map_err(network_error)?;
    Ok(Json(
        json!({"schema_version": 1, "captured_at": captured_at(), "source_revision": SOURCE_REVISION, "operations": report.operations, "failures": report.failures}),
    ))
}

/// Serve until SIGINT/SIGTERM. The listener is already bound before this call.
pub async fn serve(listener: tokio::net::TcpListener, config: &Config) -> Result<(), Error> {
    serve_with_lan(listener, config, false).await
}

fn supervised_ppp(wan: Option<&loimi_core::config::WanConfig>, start_lan: bool) -> Option<&str> {
    wan.filter(|w| start_lan && w.mode == loimi_core::config::WanMode::Pppoe)
        .map(|w| w.interface.as_str())
}

fn ready_ppp(
    interface: &str,
    session: Option<&mut loimi_core::pppoe::Session>,
) -> Result<Option<Value>, Error> {
    if let Some(session) = session {
        session.check()?;
        return Ok(observe_ppp(interface)
            .filter(|state| ppp_ready(state, true) && session.owns_link(state)));
    }
    Ok(observe_ppp(interface).filter(|state| ppp_ready(state, false)))
}

fn ppp_ready(state: &Value, managed: bool) -> bool {
    let reason = state["reason"].as_str();
    if managed {
        matches!(reason, Some("default_missing" | "default_external"))
    } else {
        matches!(reason, Some("configured" | "default_shared"))
    }
}

fn observe_ppp(interface: &str) -> Option<Value> {
    loimi_core::pppoe::status(interface)
        .map_err(|error| {
            tracing::warn!(%error, "PPP observation failed; waiting for WAN");
        })
        .ok()
}

fn same_ppp_link(previous: &Value, current: &Value) -> bool {
    matches!(
        current["reason"].as_str(),
        Some("configured" | "default_shared")
    ) && current["address"] == previous["address"]
        && current["ifindex"] == previous["ifindex"]
}

fn reconcile_ppp_ipv6(
    config: &Config,
    interface: &str,
    lan: &str,
    state: &Value,
    session: Option<&loimi_core::pppoe::Session>,
    service: &mut Option<(Value, loimi_core::ipv6::Ipv6Service)>,
) {
    let identity = &state["ipv6"];
    let ready =
        identity["reason"] == "negotiated" && session.is_none_or(|s| s.owns_ipv6_link(state));
    if service
        .as_ref()
        .is_some_and(|(old, _)| !ready || old != identity)
        && let Some((_, mut old)) = service.take()
        && let Err(error) = old.stop()
    {
        tracing::warn!(%error, "PPP IPv6 cleanup reported an error");
    }
    if ready && service.is_none() {
        let order = match tcx::desired(config) {
            Ok(order) => order,
            Err(error) => {
                tracing::warn!(%error, "cannot read TCX order");
                return;
            }
        };
        match loimi_core::ipv6::Ipv6Service::start(interface, lan, order) {
            Ok(active) => {
                tracing::info!(%interface, "PPP IPv6 service started");
                *service = Some((identity.clone(), active));
            }
            Err(error) => tracing::warn!(%error, %interface, "PPP IPv6 service start failed"),
        }
    }
}

// Own the connection tasks so a stalled HTTP body cannot hold a WAN generation
// open indefinitely. Let normal requests finish before forcing outstanding ones
// closed; only the HTTP tasks may be aborted, not the network owner.
async fn serve_management(
    listener: tokio::net::TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    use hyper_util::service::TowerToHyperService;
    use std::time::Duration;
    use tokio::{sync::watch, task::JoinSet, time};

    const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
    async fn serve_stream<S>(
        socket: S,
        service: hyper_util::service::TowerToHyperService<Router>,
        mut draining: watch::Receiver<()>,
    ) where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        use hyper::service::service_fn;
        use hyper_util::rt::{TokioIo, TokioTimer};
        use tokio::{sync::Notify, time};
        const FIRST_REQUEST_GRACE: Duration = Duration::from_millis(500);
        let first_request = Notify::new();
        let service = service_fn(|request| {
            first_request.notify_one();
            hyper::service::Service::call(&service, request)
        });
        let connection = hyper::server::conn::http1::Builder::new()
            .timer(TokioTimer::new())
            .serve_connection(TokioIo::new(socket), service);
        tokio::pin!(connection);
        let outcome = tokio::select! {
            outcome = &mut connection => outcome,
            _ = draining.changed() => {
                // Hyper would close an accepted socket that has not started
                // its first request. Give it a bounded chance to enter HTTP
                // before disabling keep-alive on this generation.
                tokio::select! {
                    biased;
                    _ = time::timeout(FIRST_REQUEST_GRACE, first_request.notified()) => {
                        connection.as_mut().graceful_shutdown();
                        connection.await
                    }
                    outcome = &mut connection => outcome,
                }
            }
        };
        if let Err(error) = outcome {
            tracing::trace!(%error, "management connection closed");
        }
    }
    let (drain, draining) = watch::channel(());
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    loop {
        let socket = tokio::select! {
            biased;
            _ = &mut shutdown => break,
            _ = connections.join_next(), if !connections.is_empty() => continue,
            incoming = listener.accept() => match incoming {
                Ok((socket, _)) => socket,
                Err(err) => {
                    tracing::warn!(%err, "management listener accept failed");
                    tokio::select! {
                        _ = &mut shutdown => break,
                        _ = time::sleep(Duration::from_secs(1)) => continue,
                    }
                }
            },
        };
        let draining = draining.clone();
        let service = TowerToHyperService::new(app.clone());
        connections.spawn(async move {
            match crate::tls::installed() {
                Some(tls) => match crate::tls::accept(&tls, socket).await {
                    Ok(stream) => serve_stream(stream, service, draining).await,
                    Err(error) => {
                        tracing::debug!(%error, "management TLS handshake failed");
                    }
                },
                None => serve_stream(socket, service, draining).await,
            }
        });
    }
    drop(listener);
    drop(drain);
    let drained = async { while connections.join_next().await.is_some() {} };
    if time::timeout(DRAIN_TIMEOUT, drained).await.is_err() {
        tracing::warn!(
            connections = connections.len(),
            "management HTTP drain deadline exceeded; closing old connections"
        );
        if time::timeout(SHUTDOWN_GRACE, connections.shutdown())
            .await
            .is_err()
        {
            tracing::warn!(
                "management HTTP connection tasks did not stop after abort; dropping them"
            );
        }
    }
    Ok(())
}

/// Resolve once shutdown was requested on the shared stop channel.
async fn stopped(mut stop: tokio::sync::watch::Receiver<bool>) {
    let _ = stop.wait_for(|flag| *flag).await;
}

fn component_backoff(failures: u32) -> std::time::Duration {
    std::time::Duration::from_secs((1u64 << failures.min(4)).min(8))
}

/// Record that a shutdown step did not finish inside its bound.
///
/// The process still exits; the caller turns the list into a
/// `stage=serve`/`kind=stop_incomplete` failure so an unconfirmed teardown is
/// never reported as success.
fn unconfirmed_cleanup(unconfirmed: &mut Vec<String>, reason: impl Into<String>) {
    let reason = reason.into();
    tracing::warn!(%reason, "SIGTERM teardown did not confirm cleanup");
    unconfirmed.push(reason);
}

/// Wait at most `SHUTDOWN_GRACE` for an in-flight LAN lifecycle call to clear.
///
/// The HTTP handler that launched a wedged worker may have answered
/// `outcome_unknown` long before the blocking thread left `start`/`stop`. That
/// thread cannot be cancelled, and calling `LanSurface::shutdown()` while it
/// still owns the transaction would block this cleanup on the same mutex. The
/// bound therefore reports the unconfirmed state instead of joining it.
async fn wait_for_lan_gate(lan: &LanSurface, context: &'static str) -> Result<(), Error> {
    let gate = lan.gate();
    if gate.in_flight().is_none() {
        return Ok(());
    }
    let cleared = tokio::time::timeout(SHUTDOWN_GRACE, async {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            if gate.in_flight().is_none() {
                return;
            }
        }
    })
    .await
    .is_ok();
    if !cleared {
        return Err(Error::new(
            "wan_cleanup",
            format!(
                "{context}: LAN lifecycle worker is still in flight; its cleanup is unconfirmed and the worker cannot be cancelled (the lease lock is released when the process exits)"
            ),
        )
        .with_kind("stop_incomplete"));
    }
    Ok(())
}

/// Release this process's LAN slice and WAN session on the shutdown path.
///
/// The blocking call that releases the LAN slice and WAN is itself bounded: if
/// it does not finish within `SHUTDOWN_GRACE`, dropping its `JoinHandle` returns
/// the shutdown path to the runtime, which then waits only `RUNTIME_GRACE` in
/// `shutdown_timeout`.
async fn release_lan_and_wan(
    lan: Arc<LanSurface>,
    wan: Option<loimi_core::wan::WanSession>,
    context: &'static str,
) -> Result<(), Error> {
    wait_for_lan_gate(&lan, context).await?;
    let mut work = tokio::task::spawn_blocking(move || {
        let lan_result = lan.shutdown();
        let mut wan = wan;
        let wan_result = wan.as_mut().map(|wan| wan.stop()).transpose();
        match (lan_result, wan_result) {
            (Err(lan), Err(wan)) => Err(Error::new("wan_cleanup", format!("{lan}; {wan}"))),
            (Err(error), _) | (_, Err(error)) => Err(error),
            _ => Ok(()),
        }
    });
    match tokio::time::timeout(SHUTDOWN_GRACE, &mut work).await {
        Ok(Ok(Ok(()))) => Ok(()),
        Ok(Ok(Err(error))) => Err(Error::new(
            "wan_cleanup",
            format!("{context}: {error}"),
        )
        .with_kind("stop_incomplete")),
        Ok(Err(error)) => Err(Error::new(
            "wan_cleanup",
            format!("{context}: cleanup worker failed: {error}"),
        )
        .with_kind("stop_incomplete")),
        Err(_) => Err(Error::new(
            "wan_cleanup",
            format!(
                "{context}: releasing the LAN slice and WAN did not finish within {}s (the lease lock is released when the process exits)",
                SHUTDOWN_GRACE.as_secs(),
            ),
        )
        .with_kind("stop_incomplete")),
    }
}

/// Serve the management plane until SIGINT/SIGTERM.
///
/// The management listener, authentication and read-only diagnostics are served
/// before any data-plane component is driven. The router is long-lived for
/// every configuration: a background driver owns WAN/LAN/PPP/IPv6/proxy
/// lifecycle (single-WAN, weighted and primary-backup alike) and reports
/// readiness and uplink selection through `Supervision` and the shared
/// owners in `AppState`; only listener, TLS and authentication failures end
/// the process.
pub async fn serve_with_lan(
    listener: tokio::net::TcpListener,
    config: &Config,
    start_lan: bool,
) -> Result<(), Error> {
    use tokio::signal::unix::{SignalKind, signal};

    // Load the management TLS identity once for this process. A non-loopback
    // listener cannot be served without it; loopback without `management.tls`
    // stays plaintext (and says so in the UI).
    crate::tls::ensure_installed(config)?;

    // Register both signals before taking ownership, including during startup.
    let install = |kind| signal(kind).map_err(|error| Error::new("signal", error.to_string()));
    let mut interrupt = install(SignalKind::interrupt())?;
    let mut terminate = install(SignalKind::terminate())?;

    // A startup failure in a component is a supervision fact, not a reason to
    // deny the operator the management plane. Keep the reason to report on the
    // running state once it exists.
    let mut effective = config.clone();
    let mut degraded: Vec<(&'static str, String)> = Vec::new();
    if let Err(error) = crate::wan_api::load_override(&mut effective) {
        tracing::warn!(%error, "saved WAN override unavailable; using the configured WAN");
        degraded.push(("wan", error.to_string()));
    }
    if start_lan {
        // Keep the same authoritative snapshot across uplink changes.
        if let Err(error) = loimi_core::zone_serial::advance(&mut effective) {
            tracing::warn!(%error, "zone serial advance failed; DNS keeps the previous serials");
            degraded.push(("dns", error.to_string()));
        }
        if let Err(error) = loimi_core::proxy::runtime::reconcile_cache(
            &effective.network.state_path,
            effective.proxy.as_ref(),
        ) {
            tracing::warn!(%error, "proxy subscription cache reconcile failed");
            degraded.push(("proxy", error.to_string()));
        }
    }

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let mut signal = {
        let stop = stop_tx.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
            tracing::info!("shutdown requested");
            stop.send_replace(true);
        })
    };

    // When the data plane is driven from the start, writes that race it are
    // refused until it reports readiness. A LAN that waits for `POST /lan/start`
    // keeps the old read-only gateway open for network configuration.
    let waiting = start_lan;
    let control = start_lan.then(|| Arc::new(wan_apply::Control::new(effective.clone())));
    // Weighted uplinks publish per-link route-selection flags through one
    // shared owner for the whole process lifetime. The management plane reads
    // them while the background driver replaces generations, so a LAN start
    // failure or an uplink rollover never takes the listener down.
    // Allocate the shared selection owner for every shape: an online apply
    // may switch a single-WAN gateway to multi-uplink while the management
    // plane stays up, and that generation needs the same owner the startup
    // weighted configuration would have received. A single-WAN row stays
    // empty and unused until the multi planner fills it.
    let weighted_enabled = Some(Arc::new(std::sync::RwLock::new(initial_link_states(
        &effective, waiting,
    ))));
    // Even without `--start-lan` the management API can start the LAN slice
    // (`POST /api/v1/lan/start`). SIGTERM must release that slice's forwarding
    // and lease lock before the process exits, or the next process finds an
    // owned baseline it cannot confirm and reports recovery debt.
    let network = NetworkService::new(&effective).map(Arc::new);
    let lan = LanSurface::new(&effective).map(Arc::new);
    let api_state = build_state_inner(
        &effective,
        network.map_err(|error| error.to_string()),
        lan.map_err(|error| error.to_string()),
        waiting,
        &[],
        weighted_enabled,
        control.clone(),
        Supervision::new(waiting),
    )
    .map_err(|error| Error::new("api_router", error.message))?;
    for (id, reason) in degraded {
        api_state.supervision.set(id, "degraded", reason);
    }
    if weighted_config(&effective) {
        let facts = loimi_core::active::degraded(&effective);
        api_state.supervision.set_weighted(WeightedSupervision {
            nat_unavailable: facts.nat_unavailable,
            ipv6_unavailable: facts.ipv6_unavailable,
            multipath_hash_policy: "not_applied",
            multipath_hash_policy_degraded: false,
        });
    }
    if start_lan {
        api_state
            .supervision
            .set("wan", "waiting", "waiting for WAN readiness");
    }
    let app = routes_for(api_state.clone());
    let serving = serve_management(listener, app, stopped(stop_rx.clone()));
    tokio::pin!(serving);

    let driver = async {
        if !start_lan {
            stopped(stop_rx.clone()).await;
            return Ok::<(), Error>(());
        }
        let plane = async {
            if let Some(control) = control {
                supervise_data_plane(
                    control,
                    api_state.clone(),
                    effective.clone(),
                    stop_rx.clone(),
                )
                .await
            } else {
                stopped(stop_rx.clone()).await;
                Ok::<(), Error>(())
            }
        };
        tokio::pin!(plane);
        if effective.proxy.is_some() {
            let proxy = supervise_proxy(effective.clone(), api_state.clone(), stop_rx.clone());
            tokio::pin!(proxy);
            tokio::select! {
                outcome = &mut plane => outcome,
                _ = &mut proxy => {
                    // The proxy task only ends when it cannot run or during
                    // shutdown; the data plane must keep being supervised.
                    (&mut plane).await
                }
            }
        } else {
            plane.await
        }
    };
    tokio::pin!(driver);

    let mut unconfirmed: Vec<String> = Vec::new();
    let mut terminal_error: Option<Error> = None;
    tokio::select! {
        _ = &mut signal => {
            // SIGINT/SIGTERM: the signal task already marked shutdown; wind the
            // serving loop and the data-plane driver down with independent
            // bounds so a component that cannot finish cleanup cannot hold the
            // process open forever. `release_lan_and_wan` below reports
            // anything unconfirmed instead of waiting out the lifecycle worker.
            let served = tokio::time::timeout(SERVING_GRACE, &mut serving);
            let driven = tokio::time::timeout(DRIVER_GRACE, &mut driver);
            let (served, driven) = tokio::join!(served, driven);
            match driven {
                Ok(Ok(())) => {}
                Ok(Err(error)) => unconfirmed_cleanup(
                    &mut unconfirmed,
                    format!("data-plane driver cleanup failed: {error}"),
                ),
                Err(_) => unconfirmed_cleanup(
                    &mut unconfirmed,
                    format!(
                        "data-plane driver did not finish cleanup within {}s",
                        DRIVER_GRACE.as_secs(),
                    ),
                ),
            }
            match served {
                Ok(outcome) => {
                    if let Err(error) = outcome {
                        terminal_error = Some(Error::new("serve", error.to_string()));
                    }
                }
                Err(_) => {
                    unconfirmed_cleanup(
                        &mut unconfirmed,
                        format!(
                            "management HTTP server did not stop within {}s",
                            SERVING_GRACE.as_secs(),
                        ),
                    );
                }
            }
        }
        outcome = &mut serving => {
            stop_tx.send_replace(true);
            match tokio::time::timeout(DRIVER_GRACE, &mut driver).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => unconfirmed_cleanup(
                    &mut unconfirmed,
                    format!("data-plane driver cleanup failed: {error}"),
                ),
                Err(_) => unconfirmed_cleanup(
                    &mut unconfirmed,
                    format!(
                        "data-plane driver did not finish cleanup within {}s",
                        DRIVER_GRACE.as_secs(),
                    ),
                ),
            }
            if let Err(error) = outcome {
                terminal_error = Some(Error::new("serve", error.to_string()));
            }
        }
        outcome = &mut driver => {
            // The driver owns component lifecycles and returns only after
            // shutdown or an unrecoverable supervisor failure; management stays
            // serving until an explicit stop.
            if let Err(error) = &outcome {
                unconfirmed_cleanup(
                    &mut unconfirmed,
                    format!("data-plane driver cleanup failed: {error}"),
                );
            }
            tracing::warn!("data-plane driver finished; management plane continues");
            stop_tx.send_replace(true);
            match tokio::time::timeout(SERVING_GRACE, &mut serving).await {
                Ok(outcome) => {
                    if let Err(error) = outcome {
                        terminal_error = Some(Error::new("serve", error.to_string()));
                    }
                }
                Err(_) => {
                    unconfirmed_cleanup(
                        &mut unconfirmed,
                        format!(
                            "management HTTP server did not stop within {}s",
                            SERVING_GRACE.as_secs(),
                        ),
                    );
                }
            }
        }
    };
    signal.abort();
    // Release a slice the operator started through the API before the
    // process exits. This is a final teardown, not a lifecycle decision: a
    // slice that was never started (or already stopped) is a no-op, and a
    // running one must not leave its forwarding baseline and lease lock for
    // the next process to report as unconfirmed recovery debt. The driver
    // already stopped its own slice on the shutdown path; `shutdown` is
    // idempotent and keeps only a lease acquired by this instance.
    if let Ok(surface) = api_state.lan_owner()
        && let Err(error) = release_lan_and_wan(surface, None, "final LAN release").await
    {
        unconfirmed_cleanup(
            &mut unconfirmed,
            format!("final LAN release failed: {error}"),
        );
    }
    if let Some(error) = terminal_error {
        if unconfirmed.is_empty() {
            Err(error)
        } else {
            Err(Error::new(
                "serve",
                format!(
                    "shutdown cleanup is unconfirmed: {}; serve error: {error} (the process is exiting; a wedged LAN worker cannot be cancelled)",
                    unconfirmed.join("; "),
                ),
            )
            .with_kind("stop_incomplete"))
        }
    } else if unconfirmed.is_empty() {
        Ok(())
    } else {
        let message = format!(
            "shutdown cleanup is unconfirmed: {} (the process is exiting; a wedged LAN worker cannot be cancelled)",
            unconfirmed.join("; "),
        );
        Err(Error::new("serve", message).with_kind("stop_incomplete"))
    }
}

/// Drive the single-WAN data plane behind a long-lived management plane.
///
/// The supervisor owns activation, rollback and recovery; a supervisor failure
/// is recorded in `Supervision` and restarted with a bounded delay instead of
/// ending the process.
async fn supervise_data_plane(
    control: Arc<wan_apply::Control>,
    state: AppState,
    effective: Config,
    stop: tokio::sync::watch::Receiver<bool>,
) -> Result<(), Error> {
    let mut backoff = 0u32;
    loop {
        let outcome = wan_apply::supervise_shared(
            control.clone(),
            state.clone(),
            effective.clone(),
            stopped(stop.clone()),
        )
        .await;
        match outcome {
            Ok(()) => return Ok(()),
            Err(error) => {
                if error.kind() == Some("stop_incomplete") {
                    // A bounded teardown that could not confirm cleanup ends the
                    // driver: restarting a generation during shutdown would hide
                    // the unconfirmed state and this is not a retryable failure.
                    tracing::warn!(stage = error.stage(), %error, "WAN supervisor shutdown cleanup is unconfirmed");
                    return Err(error);
                }
                tracing::error!(stage = error.stage(), %error, "WAN supervisor exited; restarting");
                state.supervision.set("wan", "degraded", error.to_string());
                state.supervision.set_waiting(true);
                backoff = backoff.saturating_add(1);
                let mut stop = stop.clone();
                tokio::select! {
                    _ = stop.wait_for(|flag| *flag) => return Ok(()),
                    _ = tokio::time::sleep(component_backoff(backoff)) => {}
                }
            }
        }
    }
}

/// Keep the transparent proxy alive in-process: a runtime failure is recorded
/// and restarted with bounded backoff while the gateway continues serving.
async fn supervise_proxy(
    config: Config,
    state: AppState,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let Some(cfg) = config.proxy.clone() else {
        return;
    };
    let Some(lan) = config.lan.interface.clone() else {
        tracing::warn!("config_proxy: transparent proxy requires LAN interface");
        state.supervision.set(
            "proxy",
            "unavailable",
            "config_proxy: transparent proxy requires LAN interface",
        );
        return;
    };
    let mut failures = 0u32;
    loop {
        if *stop.borrow() {
            return;
        }
        match loimi_core::proxy::runtime::Runtime::start(&lan, &cfg, &config.network.state_path) {
            Ok(mut runtime) => {
                failures = 0;
                state.supervision.set("proxy", "ready", "proxy_running");
                let outcome = tokio::select! {
                    biased;
                    _ = stop.wait_for(|flag| *flag) => {
                        drop(runtime);
                        return;
                    }
                    outcome = runtime.run() => outcome,
                };
                let error = match outcome {
                    Ok(()) => "proxy runtime ended".to_owned(),
                    Err(error) => error.to_string(),
                };
                tracing::warn!(%error, "transparent proxy stopped; retrying");
                loimi_core::proxy::runtime::record_unavailable(
                    loimi_core::proxy::runtime::UnavailableReason::RuntimeFailed,
                    error.clone(),
                );
                state.supervision.set("proxy", "degraded", error);
                drop(runtime);
                failures = failures.saturating_add(1);
            }
            Err(error) => {
                failures = failures.saturating_add(1);
                tracing::warn!(%error, "transparent proxy unavailable; gateway continues");
                loimi_core::proxy::runtime::record_unavailable(
                    loimi_core::proxy::runtime::UnavailableReason::StartFailed,
                    error.to_string(),
                );
                state
                    .supervision
                    .set("proxy", "unavailable", error.to_string());
            }
        }
        tokio::select! {
            _ = stop.wait_for(|flag| *flag) => return,
            _ = tokio::time::sleep(component_backoff(failures)) => {}
        }
    }
}

/// Serve an already-built management router over TLS until `shutdown`.
///
/// Used by the quickstart server, which does not enter `serve_with_lan`.
pub async fn serve_tls(
    listener: tokio::net::TcpListener,
    app: Router,
    tls: crate::tls::ServerTls,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    crate::tls::set_installed(Some(tls));
    serve_management(listener, app, shutdown)
        .await
        .map_err(|error| Error::new("serve", error.to_string()))
}

#[path = "active.rs"]
mod active;
#[path = "uplinks.rs"]
mod uplinks;

fn negotiated_dns(
    upstreams: &mut Vec<std::net::SocketAddr>,
    explicit: bool,
    servers: &[std::net::Ipv4Addr],
) {
    if !explicit && !servers.is_empty() {
        *upstreams = servers.iter().map(|ip| (*ip, 53).into()).collect();
    }
}

#[test]
fn negotiated_dns_precedence() {
    let configured = "192.0.2.1:5353".parse().unwrap();
    let learned = [std::net::Ipv4Addr::LOCALHOST];
    let mut upstreams = vec![configured];
    negotiated_dns(&mut upstreams, true, &learned);
    assert_eq!(upstreams, [configured]);
    negotiated_dns(&mut upstreams, false, &[]);
    assert_eq!(upstreams, [configured]);
    negotiated_dns(&mut upstreams, false, &learned);
    assert_eq!(upstreams, [std::net::SocketAddr::from((learned[0], 53))]);
}

async fn serve_access(
    state: &AppState,
    base: &Config,
    mut effective: Config,
    start_lan: bool,
    shutdown: impl Future<Output = ()>,
    progress: Option<&uplinks::Progress>,
    links: &[loimi_core::uplinks::Uplink],
) -> Result<(), Error> {
    let ppp_interface = supervised_ppp(effective.wan.as_ref(), start_lan).map(str::to_owned);
    // A disabled LAN is a deployment choice, not a failure of a primary-backup
    // WAN activation: `LanSurface::start` answers `lan_disabled`, so the
    // per-link generation skips it exactly like the shared data-plane driver.
    let lan_enabled = effective.lan.enabled;
    let mut ppp = None;
    if let Some(w) = effective.wan.as_ref().filter(|_| start_lan)
        && w.mode == loimi_core::config::WanMode::Pppoe
    {
        let credentials = w.pppoe_credentials()?;
        ppp = Some(if w.ipv6 {
            loimi_core::pppoe::Session::start_ipv6(&w.interface, credentials)?
        } else {
            loimi_core::pppoe::Session::start(&w.interface, credentials)?
        });
    }
    let mut ipv6 = None;
    if let Some(w) = effective
        .wan
        .as_ref()
        .filter(|w| start_lan && w.ipv6 && ppp_interface.is_none())
    {
        match (effective.lan.enabled, effective.lan.interface.as_deref()) {
            (true, Some(lan)) => match tcx::desired(&effective) {
                Ok(order) => match loimi_core::ipv6::Ipv6Service::start(&w.interface, lan, order) {
                    Ok(service) => ipv6 = Some(service),
                    Err(error) => tracing::warn!(
                        %error,
                        "IPv6 service unavailable; continuing without prefix delegation"
                    ),
                },
                Err(error) => tracing::warn!(
                    %error,
                    "cannot read TCX order for IPv6; continuing without prefix delegation"
                ),
            },
            _ => tracing::warn!(
                "IPv6 prefix delegation requires an enabled LAN; continuing without IPv6"
            ),
        }
    }
    let ppp_ipv6_lan = effective
        .wan
        .as_ref()
        .filter(|w| w.ipv6 && ppp_interface.is_some())
        .and_then(|_| {
            effective
                .lan
                .enabled
                .then(|| effective.lan.interface.clone())
                .flatten()
        });
    let config = &effective;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let (lease_tx, mut lease_rx) = tokio::sync::watch::channel(None);
    let mut worker = None;
    let mut shutdown = Box::pin(shutdown);
    if let Some(w) = config
        .wan
        .as_ref()
        .filter(|w| start_lan && w.mode == loimi_core::config::WanMode::Dhcp)
    {
        let interface = w.interface.clone();
        worker = Some(tokio::spawn(async move {
            loimi_core::dhcp_client::run(&interface, stop_rx, lease_tx).await
        }));
    }
    let baseline_dns = effective.dns.clone();
    let explicit_dns = links.iter().any(|link| {
        link.dns_upstreams.is_some()
            && effective
                .wan
                .as_ref()
                .is_some_and(|wan| wan.interface == link.wan.interface)
    });
    let result = async {
        loop {
            effective.dns = baseline_dns.clone();
            let ppp_state = match &ppp_interface {
                Some(interface) => ready_ppp(interface, ppp.as_mut())?,
                None => None,
            };
            if let Some(session) = &ppp && ppp_state.is_some() {
                let dns = session.dns()?;
                negotiated_dns(&mut effective.dns.upstreams, explicit_dns, &dns);
            }
            if worker.is_some() && lease_rx.has_changed().is_err() {
                return Err(Error::new("wan_dhcp", "client exited"));
            }
            let active = lease_rx.borrow_and_update().clone();
            if (worker.is_some() && active.is_none()) || (ppp_interface.is_some() && ppp_state.is_none()) {
                if let Some(progress)=progress {progress.waiting();}
                // The management plane is already serving and stays up. While
                // this generation waits for a lease or PPP session it reports
                // `waiting` through the shared supervision state.
                state.supervision.set_waiting(true);
                state
                    .supervision
                    .set("wan", "waiting", "waiting for WAN readiness");
                let ready = async {
                    if let Some(interface) = &ppp_interface {
                        loop {
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                            if ready_ppp(interface, ppp.as_mut())?.is_some() {
                                return Ok(());
                            }
                        }
                    }
                    lease_rx
                        .wait_for(Option::is_some)
                        .await
                        .map(|_| ())
                        .map_err(|_| Error::new("wan_dhcp", "client exited before lease"))
                };
                let ready = async {
                    tokio::pin!(ready);
                    tokio::select! {
                        _ = &mut shutdown => Err(Error::new("shutdown", "shutdown requested")),
                        outcome = &mut ready => outcome,
                    }
                };
                match ready.await {
                    Ok(()) => {}
                    Err(error) if error.stage() == "shutdown" => return Ok(()),
                    Err(error) => return Err(error),
                }

                // Re-read readiness after HTTP drains. A lease can disappear during the transition.
                continue;
            }
            if let Some(lease) = &active {
                effective.check_wan_subnet(lease.address, lease.prefix)?;
                if lease.gateway.is_none() {
                    return Err(Error::new("wan_dhcp", "missing router option"));
                }
                negotiated_dns(&mut effective.dns.upstreams, explicit_dns, &lease.dns);
            }
            let config = &effective;
            let lan = Arc::new(LanSurface::new(config)?);
            // Install the LAN surface this generation drives (and the active
            // configuration it negotiated) into the long-lived management
            // state. `POST /api/v1/lan/start|stop` then act on the same owner
            // whose forwarding the generation tears down.
            state.publish_generation(published_active(base, config), config, lan.clone());
            let mut wan = None;
            let mut ppp_identity = None;
            let mut ppp_ipv6 = None;
            if start_lan {
                // Core owns rollback. A second stop on a refused start could remove
                // pre-existing state that this attempt never acquired.
                let owner = lan.clone();
                let plan = match &config.wan {
                    Some(wan) if wan.mode == loimi_core::config::WanMode::Dhcp => None,
                    Some(wan) if wan.mode == loimi_core::config::WanMode::Pppoe => {
                        let invalid = || Error::new("pppoe", "invalid observed PPP state");
                        let state = ppp_state.as_ref().ok_or_else(invalid)?;
                        let address = state["address"]
                            .as_str()
                            .ok_or_else(invalid)?
                            .parse()
                            .map_err(|_| invalid())?;
                        let prefix = state["prefix_len"].as_u64().ok_or_else(invalid)?;
                        config.check_wan_subnet(address, prefix as u8)?;
                        ppp_identity = Some((state["ifindex"].as_u64().ok_or_else(invalid)?, address));
                        None
                    }
                    Some(wan) => Some(wan.plan()?),
                    None => None,
                };
                wan = tokio::task::spawn_blocking(move || {
                    let mut wan = plan
                        .as_ref()
                        .map(loimi_core::wan::WanSession::start)
                        .transpose()?;
                    if lan_enabled
                        && let Err(start) = owner.start()
                    {
                        if let Some(wan) = &mut wan
                            && let Err(cleanup) = wan.stop()
                        {
                            return Err(Error::new("wan_cleanup", format!("{start}; {cleanup}")));
                        }
                        return Err(start);
                    }
                    Ok::<_, Error>(wan)
                })
                .await
                .map_err(|error| Error::new("lan_worker", error.to_string()))??;
            }
            let mut reload = false;
            // Make the managed default visible only after LAN forwarding and ownct are ready.
            // A failed publish must follow the same rollback path as a serving failure.
            let publish = match (&mut ppp, ppp_identity) {
                (Some(session), Some((index, address))) => session.publish_route(index, address),
                _ => Ok(()),
            };
            let retry_publish = publish.is_err();
            if retry_publish {
                wan_apply::waiting();
                state.supervision.set_waiting(true);
                state
                    .supervision
                    .set("wan", "degraded", "PPP route publication failed");
            } else {
                loimi_core::proxy::runtime::gateway_ready();
                wan_apply::ready();
                state.supervision.set_waiting(false);
                state.supervision.set("wan", "ready", "wan_running");
                if config.lan.enabled {
                    state.supervision.set("lan", "ready", "lan_running");
                }
            }
            if let Some(progress)=progress {if retry_publish {progress.waiting()} else {progress.ready()}}
            let result: Result<(), Error> = if let Err(error) = publish {
                tracing::warn!(%error, "PPP route publication failed; rechecking link");
                reload = true;
                Ok(())
            } else {
                loop {
                    tokio::select! {
                        _ = &mut shutdown => break Ok(()),
                        changed = lease_rx.changed(), if active.is_some() => {
                            let next = lease_rx.borrow_and_update().clone();
                            if changed.is_ok() && active.as_ref().zip(next.as_ref()).is_some_and(|(a,b)| {
                                (a.address,a.prefix,a.gateway,&a.dns) == (b.address,b.prefix,b.gateway,&b.dns)
                            }) { continue; }
                            reload = true;
                            break Ok(());
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_millis(250)), if ppp_state.is_some() => {
                            if let (Some(interface), Some(previous)) = (&ppp_interface, &ppp_state) {
                                let Some(state) = observe_ppp(interface).filter(|s| same_ppp_link(previous, s)) else {
                                    reload = true; break Ok(());
                                };
                                if let Some(lan) = &ppp_ipv6_lan {
                                    reconcile_ppp_ipv6(&effective, interface, lan, &state, ppp.as_ref(), &mut ppp_ipv6);
                                }
                            }
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_secs(1)), if wan.is_some() => {
                            if let Some(s) = &mut wan && let Err(e) = s.reconcile() { tracing::warn!(%e,"WAN recovery failed");
                            }
                        }
                    }
                }
            };
            if let Some((_, mut service)) = ppp_ipv6.take()
                && let Err(error) = service.stop()
            {
                tracing::warn!(%error, "PPP IPv6 cleanup reported an error");
            }
            wan_apply::waiting();
            state.supervision.set_waiting(true);
            let withdrawal = ppp.as_mut().map(|session| {
                if let Err(error) = session.withdraw_route() {
                    // Stop the owned link before removing NAT if route withdrawal failed.
                    session.stop().map_err(|stop| Error::new("wan_cleanup", format!("{error}; {stop}")))?;
                    return Err(error);
                }
                Ok(())
            }).transpose();
            {
                // POST /lan/start also establishes a live generation. SIGTERM
                // must release its hooks even without --start-lan.
                // HTTP has drained, but a timed-out lifecycle worker can outlive its
                // request. Wait for it (bounded) before issuing the final stop.
                let cleanup = release_lan_and_wan(lan, wan.take(), "generation cleanup").await;
                match (withdrawal, cleanup) {
                    (Err(first), Err(last)) => {
                        return Err(Error::new("wan_cleanup", format!("{first}; {last}")))
                    }
                    (first, last) => {
                        first?;
                        last?;
                    }
                }
            }
            result?;
            if !reload {
                return Ok(());
            }
            if retry_publish {
                tokio::select! {
                    _ = &mut shutdown => return Ok(()),
                    _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
                }
            }
        }
    }.await;
    let mut result = result;
    if let Some(service) = ipv6.as_mut()
        && let Err(error) = service.stop()
    {
        result = Err(Error::new(
            "wan_cleanup",
            match result {
                Err(first) => format!("{first}; IPv6: {error}"),
                Ok(()) => format!("IPv6: {error}"),
            },
        ));
    }
    if let Some(worker) = worker {
        stop_tx.send_replace(true);
        let stopped = match tokio::time::timeout(SHUTDOWN_GRACE, worker).await {
            Ok(joined) => joined
                .map_err(|e| Error::new("wan_dhcp", e.to_string()))
                .and_then(|result| result),
            Err(_) => Err(Error::new(
                "wan_dhcp",
                format!(
                    "DHCP worker did not stop within {}s",
                    SHUTDOWN_GRACE.as_secs()
                ),
            )),
        };
        if let Err(error) = stopped {
            return match result {
                Err(first) => Err(Error::new("wan_cleanup", format!("{first}; {error}"))),
                Ok(()) => Err(error),
            };
        }
    }
    result
}

enum DataPlaneExit {
    Shutdown,
}

/// Background data-plane driver for the single-WAN / offline gateway.
///
/// The management plane is served before this runs and stays up regardless of
/// LAN, PPP, DHCP, IPv6, WAN or proxy failures: every such failure is recorded
/// in `Supervision` (and `wan_apply::waiting`) and retried with bounded
/// backoff. Only an explicit shutdown ends the driver. Readiness is reported
/// through the same task-local context the WAN supervisor uses, so
/// activation, verification and rollback keep their existing order: LAN
/// forwarding and owned hooks first, then route publication, then readiness.
pub(crate) async fn serve_data_plane(
    mut effective: Config,
    state: AppState,
    candidate: bool,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let mut shutdown = Box::pin(shutdown);
    let baseline_dns = effective.dns.clone();
    let mut failures = 0u32;
    loop {
        match data_plane_generation(
            &mut effective,
            &state,
            &mut shutdown,
            &baseline_dns,
            candidate,
        )
        .await
        {
            Ok(DataPlaneExit::Shutdown) => return Ok(()),
            Err(error) => {
                if error.kind() == Some("stop_incomplete") {
                    // A bounded shutdown cleanup that could not confirm what it
                    // released is the shutdown outcome, not a generation to
                    // retry: reach the caller unchanged so the process reports
                    // it and exits nonzero.
                    return Err(error);
                }
                failures = failures.saturating_add(1);
                tracing::warn!(stage = error.stage(), %error, "data-plane generation failed; retrying");
                state.supervision.set_waiting(true);
                wan_apply::waiting();
                let component = match error.stage() {
                    "lan_start" | "lan_bind" | "lan_nat" | "lan_lock" | "lan_worker" => "lan",
                    "ipv6" => "ipv6",
                    _ => "wan",
                };
                state
                    .supervision
                    .set(component, "degraded", error.to_string());
                tokio::select! {
                    _ = &mut shutdown => return Ok(()),
                    _ = tokio::time::sleep(component_backoff(failures)) => {}
                }
            }
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn data_plane_generation(
    effective: &mut Config,
    state: &AppState,
    shutdown: &mut (impl Future<Output = ()> + Unpin),
    baseline_dns: &loimi_core::config::DnsConfig,
    candidate: bool,
) -> Result<DataPlaneExit, Error> {
    effective.dns = baseline_dns.clone();
    let ppp_interface = supervised_ppp(effective.wan.as_ref(), true).map(str::to_owned);
    let mut ppp = None;
    if let Some(w) = effective.wan.as_ref()
        && w.mode == loimi_core::config::WanMode::Pppoe
    {
        let credentials = w.pppoe_credentials()?;
        ppp = Some(if w.ipv6 {
            loimi_core::pppoe::Session::start_ipv6(&w.interface, credentials)?
        } else {
            loimi_core::pppoe::Session::start(&w.interface, credentials)?
        });
    }
    let order = match tcx::desired(effective) {
        Ok(order) => order,
        Err(error) => {
            tracing::warn!(%error, "cannot read private TCX order; using configured order");
            effective.lan.tcx_order
        }
    };
    // IPv6 prefix delegation needs an enabled LAN with an interface, and an
    // unavailable IPv6 half must not hold the whole data plane (and the
    // management readiness gate) hostage: IPv4 WAN keeps running and the
    // failed half is reported instead of endlessly retrying readiness.
    let mut ipv6 = None;
    let mut ipv6_skipped: Option<&'static str> = None;
    if let Some(w) = effective
        .wan
        .as_ref()
        .filter(|w| w.ipv6 && ppp_interface.is_none())
    {
        match (effective.lan.enabled, effective.lan.interface.as_deref()) {
            (true, Some(lan)) => {
                match loimi_core::ipv6::Ipv6Service::start(&w.interface, lan, order) {
                    Ok(service) => ipv6 = Some(service),
                    Err(error) => {
                        tracing::warn!(
                            %error,
                            "IPv6 service unavailable; continuing without prefix delegation"
                        );
                        ipv6_skipped = Some("IPv6 service unavailable on this host");
                    }
                }
            }
            _ => {
                tracing::warn!(
                    "IPv6 prefix delegation requires an enabled LAN; continuing without IPv6"
                );
                ipv6_skipped =
                    Some("IPv6 prefix delegation requires an enabled LAN with an interface");
            }
        }
    }
    let ppp_ipv6_lan = effective
        .wan
        .as_ref()
        .filter(|w| w.ipv6 && ppp_interface.is_some())
        .and_then(|_| {
            effective
                .lan
                .enabled
                .then(|| effective.lan.interface.clone())
                .flatten()
        });
    let explicit_dns = false;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let (lease_tx, mut lease_rx) = tokio::sync::watch::channel(None);
    let mut worker = None;
    if let Some(w) = effective
        .wan
        .as_ref()
        .filter(|w| w.mode == loimi_core::config::WanMode::Dhcp)
    {
        let interface = w.interface.clone();
        worker = Some(tokio::spawn(async move {
            loimi_core::dhcp_client::run(&interface, stop_rx, lease_tx).await
        }));
    }
    let mut retry_publish = false;
    let result: Result<DataPlaneExit, Error> = async {
        let mut retry_delay = false;
        loop {
            effective.dns = baseline_dns.clone();
            if retry_delay {
                retry_delay = false;
                tokio::select! {
                    biased;
                    _ = &mut *shutdown => return Ok(DataPlaneExit::Shutdown),
                    _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
                }
            }
            let ppp_state = match &ppp_interface {
                Some(interface) => ready_ppp(interface, ppp.as_mut())?,
                None => None,
            };
            if let Some(session) = &ppp && ppp_state.is_some() {
                let dns = session.dns()?;
                negotiated_dns(&mut effective.dns.upstreams, explicit_dns, &dns);
            }
            if worker.is_some() && lease_rx.has_changed().is_err() {
                return Err(Error::new("wan_dhcp", "client exited"));
            }
            let active = lease_rx.borrow_and_update().clone();
            if (worker.is_some() && active.is_none())
                || (ppp_interface.is_some() && ppp_state.is_none())
            {
                state.supervision.set_waiting(true);
                wan_apply::waiting();
                state.supervision.set("wan", "waiting", "waiting for WAN readiness");
                let ready = async {
                    if let Some(interface) = &ppp_interface {
                        loop {
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                            if ready_ppp(interface, ppp.as_mut())?.is_some() {
                                return Ok(());
                            }
                        }
                    }
                    lease_rx
                        .wait_for(Option::is_some)
                        .await
                        .map(|_| ())
                        .map_err(|_| Error::new("wan_dhcp", "client exited before lease"))
                };
                tokio::pin!(ready);
                tokio::select! {
                    biased;
                    _ = &mut *shutdown => return Ok(DataPlaneExit::Shutdown),
                    outcome = &mut ready => outcome?,
                }
                // Re-read readiness after waking: a lease can disappear again.
                continue;
            }
            if let Some(lease) = &active {
                effective.check_wan_subnet(lease.address, lease.prefix)?;
                if lease.gateway.is_none() {
                    return Err(Error::new("wan_dhcp", "missing router option"));
                }
                negotiated_dns(&mut effective.dns.upstreams, explicit_dns, &lease.dns);
            }
            let config = &*effective;
            let lan: Arc<LanSurface> = state
                .lan
                .get()
                .map_err(|reason| Error::new("lan_start", reason))?;
            // A disabled LAN slice is not a data-plane failure: a WAN-only
            // gateway can run `serve --start-lan` and must still bring up WAN
            // without being reported as waiting/degraded for a feature that is
            // deliberately off (P0-1). `LanSurface::start` answers
            // `lan_disabled`; skipping the call keeps WAN readiness independent.
            let lan_enabled = config.lan.enabled;
            let mut wan;
            let mut ppp_identity = None;
            let mut ppp_ipv6 = None;
            {
                // Core owns rollback. A second stop on a refused start could remove
                // pre-existing state that this attempt never acquired.
                let owner = lan.clone();
                let plan = match &config.wan {
                    Some(wan) if wan.mode == loimi_core::config::WanMode::Dhcp => None,
                    Some(wan) if wan.mode == loimi_core::config::WanMode::Pppoe => {
                        let invalid = || Error::new("pppoe", "invalid observed PPP state");
                        let state = ppp_state.as_ref().ok_or_else(invalid)?;
                        let address = state["address"]
                            .as_str()
                            .ok_or_else(invalid)?
                            .parse()
                            .map_err(|_| invalid())?;
                        let prefix = state["prefix_len"].as_u64().ok_or_else(invalid)?;
                        config.check_wan_subnet(address, prefix as u8)?;
                        ppp_identity = Some((state["ifindex"].as_u64().ok_or_else(invalid)?, address));
                        None
                    }
                    Some(wan) => Some(wan.plan()?),
                    None => None,
                };
                wan = tokio::task::spawn_blocking(move || {
                    let mut wan = plan
                        .as_ref()
                        .map(loimi_core::wan::WanSession::start)
                        .transpose()?;
                    if lan_enabled
                        && let Err(start) = owner.start()
                    {
                        if let Some(wan) = &mut wan
                            && let Err(cleanup) = wan.stop()
                        {
                            return Err(Error::new("wan_cleanup", format!("{start}; {cleanup}")));
                        }
                        return Err(start);
                    }
                    Ok::<_, Error>(wan)
                })
                .await
                .map_err(|error| Error::new("lan_worker", error.to_string()))??;
            }
            let mut reload = false;
            // Make the managed default visible only after LAN forwarding and ownct are ready.
            // A failed publish must follow the same rollback path as a serving failure.
            let publish = match (&mut ppp, ppp_identity) {
                (Some(session), Some((index, address))) => session.publish_route(index, address),
                _ => Ok(()),
            };
            retry_publish = publish.is_err();
            if retry_publish {
                wan_apply::waiting();
                state.supervision.set_waiting(true);
                state.supervision.set("wan", "degraded", "PPP route publication failed");
                reload = true;
                tracing::warn!("PPP route publication failed; rechecking link");
            } else {
                loimi_core::proxy::runtime::gateway_ready();
                wan_apply::ready();
                // This generation now owns the running WAN. Publish it as the
                // active configuration so `/api/v1/wan/status` observes the
                // newly applied WAN instead of the startup baseline: the
                // management plane is long-lived across generations.
                state.publish_active(effective.clone());
                state.supervision.set_waiting(false);
                if effective.lan.enabled {
                    state.supervision.set("lan", "ready", "lan_running");
                }
                if let Some(wan) = effective.wan.as_ref() {
                    state.supervision.set("wan", "ready", "wan_running");
                    if wan.ipv6 {
                        match ipv6_skipped {
                            Some(reason) => state.supervision.set("ipv6", "degraded", reason),
                            None if ipv6.is_some() || ppp_ipv6_lan.is_some() => {
                                state.supervision.set("ipv6", "ready", "ipv6_ready");
                            }
                            None => state.supervision.set(
                                "ipv6",
                                "degraded",
                                "IPv6 prefix delegation is unavailable",
                            ),
                        }
                    }
                }
            }
            let mut stopping = false;
            if !reload {
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut *shutdown => {
                            stopping = true;
                            break;
                        }
                        changed = lease_rx.changed(), if active.is_some() => {
                            let next = lease_rx.borrow_and_update().clone();
                            if changed.is_ok() && active.as_ref().zip(next.as_ref()).is_some_and(|(a,b)| {
                                (a.address,a.prefix,a.gateway,&a.dns) == (b.address,b.prefix,b.gateway,&b.dns)
                            }) { continue; }
                            reload = true; break;
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_millis(250)), if ppp_state.is_some() => {
                            if let (Some(interface), Some(previous)) = (&ppp_interface, &ppp_state) {
                                let Some(state) = observe_ppp(interface).filter(|s| same_ppp_link(previous, s)) else {
                                    reload = true; break;
                                };
                                if let Some(lan) = &ppp_ipv6_lan {
                                    reconcile_ppp_ipv6(effective, interface, lan, &state, ppp.as_ref(), &mut ppp_ipv6);
                                }
                            }
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_secs(1)), if wan.is_some() => {
                            if let Some(s) = &mut wan && let Err(e) = s.reconcile() { tracing::warn!(%e,"WAN recovery failed"); }
                        }
                    }
                }
            }
            if let Some((_, mut service)) = ppp_ipv6.take()
                && let Err(error) = service.stop()
            {
                tracing::warn!(%error, "PPP IPv6 cleanup reported an error");
            }
            wan_apply::waiting();
            state.supervision.set_waiting(true);
            let withdrawal = ppp.as_mut().map(|session| {
                if let Err(error) = session.withdraw_route() {
                    // Stop the owned link before removing NAT if route withdrawal failed.
                    session.stop().map_err(|stop| Error::new("wan_cleanup", format!("{error}; {stop}")))?;
                    return Err(error);
                }
                Ok(())
            }).transpose();
            {
                // A timed-out lifecycle worker can outlive its request. Wait for
                // it before issuing the final stop, but never forever: the
                // worker cannot be cancelled and the HTTP handler already
                // answered. Any unconfirmed step is returned as a failure so
                // the shutdown path reports it instead of exiting zero.
                let cleanup = release_lan_and_wan(lan, wan.take(), "generation cleanup").await;
                match (withdrawal, cleanup) {
                    (Err(first), Err(last)) => {
                        return Err(Error::new("wan_cleanup", format!("{first}; {last}")))
                    }
                    (first, last) => {
                        first?;
                        last?;
                    }
                }
            }
            if stopping {
                return Ok(DataPlaneExit::Shutdown);
            }
            if reload {
                retry_delay = retry_publish;
                continue;
            }
            return Ok(DataPlaneExit::Shutdown);
        }
    }
    .await;
    let mut result = result;
    if let Some(service) = ipv6.as_mut()
        && let Err(error) = service.stop()
    {
        result = Err(Error::new(
            "wan_cleanup",
            match result {
                Err(first) => format!("{first}; IPv6: {error}"),
                Ok(_) => format!("IPv6: {error}"),
            },
        ));
    }
    if let Some(worker) = worker {
        stop_tx.send_replace(true);
        let stopped = match tokio::time::timeout(SHUTDOWN_GRACE, worker).await {
            Ok(joined) => joined
                .map_err(|e| Error::new("wan_dhcp", e.to_string()))
                .and_then(|result| result),
            Err(_) => Err(Error::new(
                "wan_dhcp",
                format!(
                    "DHCP worker did not stop within {}s",
                    SHUTDOWN_GRACE.as_secs()
                ),
            )),
        };
        if let Err(error) = stopped {
            return match result {
                Err(first) => Err(Error::new("wan_cleanup", format!("{first}; {error}"))),
                Ok(_) => Err(error),
            };
        }
    }
    let _ = candidate;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_only_export_known_fields_and_codes() {
        let safe = json!({"network":"udp","action":"reject","result":"rejected",
            "reason":"policy_denied","domain_source":"dns","sequence":2,"attempts":0,
            "borrowed_dns_health":false});
        let mut row = safe.clone();
        row["client"] = json!("192.0.2.1");
        let mut malformed = row.clone();
        malformed["borrowed_dns_health"] = json!("private");
        let mut invalid = row.clone();
        invalid["reason"] = json!("failed at https://example.invalid");
        let report = redacted_diagnostics(&json!({
            "generation":3,"running":true,"decisions_evicted":1,
            "recent_decisions":[row,invalid,malformed],"subscriptions":["private"],
            "endpoint_cache":{"hits":4,"misses":2,"expired":1,"invalidated":0,"host":"private"}
        }));
        assert_eq!(
            report,
            json!({
                "schema_version":1,"redacted":true,"generation":3,"running":true,
                "decisions_evicted":1,"recent_decisions":[safe],
                "endpoint_cache":{"hits":4,"misses":2,"expired":1,"invalidated":0}
            })
        );
    }

    #[test]
    fn proxy_check_errors_are_fixed_codes() {
        for (message, expected) in [
            ("check_busy", "check_busy"),
            ("check_unavailable", "check_unavailable"),
            ("private detail", "check_failed"),
        ] {
            let error = check_conflict(message.into());
            assert_eq!(error.status, StatusCode::CONFLICT);
            assert_eq!(error.kind.as_deref(), Some(expected));
            assert_eq!(error.message, expected);
        }
    }

    #[tokio::test]
    async fn proxy_status_requires_auth_and_reports_disabled_runtime() {
        use tower::ServiceExt;
        let dir = tempfile::tempdir().unwrap();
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
        config.network.state_path = dir.path().join("ledger");
        let router = build_router(&config).unwrap();
        for (authorized, payload, expected) in [
            (false, "invalid", StatusCode::UNAUTHORIZED),
            (true, r#"["n","tcp"]"#, StatusCode::BAD_REQUEST),
            (
                true,
                r#"{"name":"n","network":"icmp"}"#,
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                r#"{"name":" ","network":"udp"}"#,
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                r#"{"name":"n","network":"tcp","url":"x"}"#,
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                r#"{"name":"n","network":"tcp"}"#,
                StatusCode::CONFLICT,
            ),
            (
                true,
                r#"{"name":"n","network":"udp"}"#,
                StatusCode::CONFLICT,
            ),
        ] {
            let mut req = axum::http::Request::post("/api/v1/proxy/check")
                .header(header::CONTENT_TYPE, "application/json");
            if authorized {
                req = req.header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", config.management.token),
                );
            }
            let response = router
                .clone()
                .oneshot(req.body(axum::body::Body::from(payload)).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
        }
        for (authorized, payload, expected) in [
            (false, "invalid", StatusCode::UNAUTHORIZED),
            (true, r#"{"name":"  "}"#, StatusCode::BAD_REQUEST),
            (
                true,
                r#"{"name":"feed","url":"ignored"}"#,
                StatusCode::BAD_REQUEST,
            ),
            (true, r#"{"name":"feed"}"#, StatusCode::CONFLICT),
        ] {
            let mut refresh = axum::http::Request::post("/api/v1/proxy/subscriptions/refresh")
                .header(header::CONTENT_TYPE, "application/json");
            if authorized {
                refresh = refresh.header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", config.management.token),
                );
            }
            let response = router
                .clone()
                .oneshot(refresh.body(axum::body::Body::from(payload)).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
        }
        for (authorized, payload, expected) in [
            (false, None, StatusCode::UNAUTHORIZED),
            (true, None, StatusCode::OK),
            (false, Some(json!({})), StatusCode::UNAUTHORIZED),
            (
                true,
                Some(json!({"subscription":"s","group":"g","member":" "})),
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                Some(json!({"subscription":"s","group":"g","members":[]})),
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                Some(json!({"subscription":"s","group":"g","member":null})),
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                Some(json!({"subscription":"s","group":"g","member":null,"expected_revision":1})),
                StatusCode::CONFLICT,
            ),
            (
                true,
                Some(json!({"subscription":"s","group":"g","member":"n"})),
                StatusCode::BAD_REQUEST,
            ),
            (
                true,
                Some(json!({"subscription":"s","group":"g","member":"n","expected_revision":1})),
                StatusCode::CONFLICT,
            ),
        ] {
            let (mut req, body) = if let Some(payload) = payload {
                (
                    axum::http::Request::post("/api/v1/proxy/groups/select")
                        .header(header::CONTENT_TYPE, "application/json"),
                    axum::body::Body::from(payload.to_string()),
                )
            } else {
                (
                    axum::http::Request::get("/api/v1/proxy/groups"),
                    axum::body::Body::empty(),
                )
            };
            if authorized {
                req = req.header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", config.management.token),
                );
            }
            let response = router
                .clone()
                .oneshot(req.body(body).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), expected);
            if expected == StatusCode::OK {
                let bytes = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&bytes).unwrap(),
                    json!({"schema_version":1,"groups":[]})
                );
            }
        }
        for action in ["reload", "pause", "resume"] {
            for (auth, query, body, expected) in [
                (false, "", "", StatusCode::UNAUTHORIZED),
                (true, "?path=other", "", StatusCode::BAD_REQUEST),
                (true, "", r#"{"path":"other"}"#, StatusCode::BAD_REQUEST),
                (true, "", "{}", StatusCode::CONFLICT),
                (true, "", "", StatusCode::CONFLICT),
            ] {
                let mut request =
                    axum::http::Request::post(format!("/api/v1/proxy/{action}{query}"));
                if auth {
                    request = request.header(
                        header::AUTHORIZATION,
                        format!("Bearer {}", config.management.token),
                    );
                }
                let response = router
                    .clone()
                    .oneshot(request.body(axum::body::Body::from(body)).unwrap())
                    .await
                    .unwrap();
                assert_eq!(response.status(), expected);
            }
        }
        for authorized in [false, true] {
            let mut request = axum::http::Request::get("/api/v1/proxy/diagnostics");
            if authorized {
                request = request.header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", config.management.token),
                );
            }
            let response = router
                .clone()
                .oneshot(request.body(axum::body::Body::empty()).unwrap())
                .await
                .unwrap();
            if !authorized {
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                continue;
            }
            assert_eq!(response.status(), StatusCode::OK);
            let body = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "schema_version":1,"redacted":true,"generation":0,"running":false,
                    "decisions_evicted":0,"recent_decisions":[],
                    "endpoint_cache":{"hits":0,"misses":0,"expired":0,"invalidated":0}
                })
            );
        }
        let request = || axum::http::Request::get("/api/v1/proxy/status");
        let empty = axum::body::Body::empty;
        let unauthorized = router
            .clone()
            .oneshot(request().body(empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let authorized = request()
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", config.management.token),
            )
            .body(empty())
            .unwrap();
        let response = router.oneshot(authorized).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let status: Value = serde_json::from_slice(&body).unwrap();
        // The proxy runtime owns the full snapshot; the management surface only
        // stamps the schema. Assert the disabled-runtime core without pinning
        // unrelated runtime diagnostics that the proxy owner extends.
        for (key, expected) in [
            ("schema_version", json!(1)),
            ("running", json!(false)),
            ("nodes", json!(0)),
            ("recent_decisions", json!([])),
            ("decisions_evicted", json!(0)),
            ("paused", json!(false)),
            ("generation", json!(0)),
            ("tcp_sessions", json!(0)),
            ("udp_sessions", json!(0)),
            ("subscriptions", json!([])),
            ("unavailable", Value::Null),
        ] {
            assert_eq!(status[key], expected, "{key}");
        }
        assert!(status["geo"].is_object(), "{status}");
        assert!(status["route_guard"].is_null() || status["route_guard"].is_object());
        assert!(status["runtime_issues"].is_array(), "{status}");
        assert_eq!(status["runtime_retryable_errors"], json!(0));
        assert_eq!(status["last_runtime_error"], Value::Null);
        assert_eq!(status["unresolved_rules"], json!(0));
        assert_eq!(status["unresolved_fallbacks"], json!(0));
    }

    #[test]
    fn ppp_supervision_includes_external_links_only_when_starting_lan() {
        let wan: loimi_core::config::WanConfig = serde_json::from_value(json!({
            "interface":"ppp0",
            "mode":"pppoe",
            "device":"eth1",
            "username":"user",
            "password":"secret"
        }))
        .unwrap();
        assert_eq!(supervised_ppp(Some(&wan), true), Some("ppp0"));
        assert_eq!(supervised_ppp(Some(&wan), false), None);
        assert!(!format!("{wan:?}").contains("secret"));
    }

    #[test]
    fn ppp_only_managed_links_can_start_before_default_route() {
        for (reason, managed, external) in [
            ("default_missing", true, false),
            ("configured", false, true),
            ("interface_missing", false, false),
        ] {
            let state = json!({"reason":reason});
            assert_eq!(ppp_ready(&state, true), managed);
            assert_eq!(ppp_ready(&state, false), external);
        }
    }

    #[test]
    fn ppp_replacement_with_same_address_requires_reload() {
        let first = json!({"reason":"configured","address":"192.0.2.1","ifindex":4});
        assert!(same_ppp_link(&first, &first));
        let mut next = first.clone();
        next["ifindex"] = json!(5);
        assert!(!same_ppp_link(&first, &next));
        assert!(!same_ppp_link(
            &first,
            &json!({"reason":"interface_missing"})
        ));
    }

    fn lan_error(stage: &'static str, kind: &'static str) -> ApiError {
        ApiError::from_error(Error::new(stage, "injected").with_kind(kind))
    }

    /// `lan_already_running` is the cross-process half of "a gateway is already
    /// serving this slice"; the in-process phase refusals are the other half,
    /// covered by [`every_lifecycle_phase_refusal_is_a_conflict`].
    ///
    /// The lock kind arrives with stage `lan_lock` from `LeaseLock` but is
    /// re-staged as `lan_start` by `LanService::start`, so the mapping must not
    /// depend on which stage the guard produced. Asserting both stages pins that
    /// the arms are about the kind, and that neither falls into the
    /// `"lan_start" => INTERNAL_SERVER_ERROR` catch-all: a `500` would tell an
    /// operator the gateway is broken when it is healthy and merely refuses.
    #[test]
    fn a_second_gateway_is_a_conflict_not_a_broken_gateway() {
        for stage in ["lan_start", "lan_lock"] {
            let error = lan_error(stage, "lan_already_running");
            assert_eq!(
                error.status_code(),
                409,
                "{stage}/lan_already_running must be a conflict"
            );
            // A refusal is a known outcome: nothing may still take effect, so the
            // envelope must not offer an `unresolved` retry hint.
            assert_eq!(error.verdict(), "failed", "{stage}");
            assert_eq!(error.kind(), Some("lan_already_running"), "{stage}");
        }
    }

    /// The five record refusals are a class of their own, and core owns the table.
    ///
    /// Before this, each of them fell through to the generic `500`: an operator
    /// reading "this gateway is broken" over a readable record that was simply written
    /// by another namespace incarnation, or that names no incarnation at all, had no
    /// way to tell a conflicting state from a fault. The classification, the action and
    /// the note all come from `loimi_core::lan::refusal`, so this test asserts the
    /// *wiring* and the boundary, not a second copy of the words.
    #[test]
    fn the_record_refusals_are_conflicts_with_a_named_action() {
        for kind in loimi_core::lan::NAMESPACE_KINDS {
            let error = lan_error("lan_apply", kind);
            let facts = loimi_core::lan::refusal_facts(kind)
                .unwrap_or_else(|| panic!("{kind} must be classified"));
            assert_eq!(
                error.status_code(),
                facts.http_status,
                "{kind}: the envelope must answer the classified status"
            );
            assert!(
                (400..500).contains(&error.status_code()),
                "{kind} is a conflicting state, not a broken gateway"
            );
            // A refusal is a *known* outcome: nothing may still take effect.
            assert_eq!(error.verdict(), "failed", "{kind}");
            assert_eq!(error.outcome(), Some(kind), "{kind}");
            // The action is named in the envelope, in the same field the lifecycle
            // envelopes use -- and it is not the lifecycle's action.
            assert_eq!(
                error.details()["operator_action"],
                facts.operator_action,
                "{kind}"
            );
            assert_ne!(
                error.details()["operator_action"],
                crate::lan_api::LAN_OPERATOR_ACTION,
                "{kind}: a restart leaves the stale record where it is"
            );
            assert_eq!(
                error.details()["operator_action_note"],
                facts.operator_action_note,
                "{kind}"
            );
            // Both families are reachable through their own stage, so the arm is keyed
            // on the kind rather than on whichever stage reported it.
            let restaged =
                ApiError::from_error(Error::new("lan_forwarding", "injected").with_kind(kind));
            assert_eq!(restaged.status_code(), facts.http_status, "{kind}");
        }
        // The pre-global baseline file is the fifth row, and it has its own action:
        // its remedy is the old file, not the record path.
        let legacy = lan_error("lan_forwarding", "forwarding_legacy_baseline");
        assert_eq!(legacy.status_code(), 409, "{:?}", legacy.details());
        assert_eq!(
            legacy.details()["operator_action"],
            "delete_legacy_baseline",
            "{:?}",
            legacy.details()
        );
        // Everything else keeps the statuses it had: this arm is a *classification*
        // for five kinds, not a relaxation of the record failures beside them.
        for (stage, kind, expected) in [
            ("lan_forwarding", "forwarding_state", 500),
            ("lan_forwarding", "forwarding_write", 500),
            ("lan_forwarding", "forwarding_readback", 500),
            ("lan_forwarding", "forwarding_foreign", 500),
            ("lan_source_validation", "source_validation_state", 500),
            ("lan_source_validation", "source_validation_foreign", 500),
            ("lan_source_validation", "source_validation_override", 500),
        ] {
            let error = lan_error(stage, kind);
            assert_eq!(error.status_code(), expected, "{stage}/{kind}");
            assert!(
                error.details().get("operator_action").is_none(),
                "{stage}/{kind}: only the classified five name an action"
            );
        }
    }

    /// M-a: the same refusal answers the same status whichever verb met it.
    ///
    /// `LanService::stop` used to fold every release failure into
    /// `lan_stop`/`stop_incomplete`, so a record refusal reached the envelope as a
    /// generic `500` -- the same record that `start` answers as a classified `409`.
    /// One refusal, two statuses, decided by the verb: an operator who tried `stop`
    /// first was told the gateway was broken. The fix is that the service preserves the
    /// classified kind, and this test pins both halves of it: the kind survives the
    /// stop path, and the envelope classifies it identically from `lan_start`,
    /// `lan_stop` and the record's own stage.
    #[test]
    fn a_record_refusal_is_the_same_conflict_from_start_and_stop() {
        for kind in loimi_core::lan::NAMESPACE_KINDS {
            let facts = loimi_core::lan::refusal_facts(kind)
                .unwrap_or_else(|| panic!("{kind} must be classified"));
            let from_start = lan_error("lan_start", kind);
            let from_stop = lan_error("lan_stop", kind);
            let from_record = lan_error("lan_forwarding_state", kind);
            for error in [&from_start, &from_stop, &from_record] {
                assert_eq!(error.status_code(), facts.http_status, "{kind}");
                assert_eq!(error.status_code(), 409, "{kind}");
                assert_eq!(error.verdict(), "failed", "{kind}");
                assert_eq!(error.details()["operator_action"], facts.operator_action);
                assert_eq!(
                    error.details()["operator_action_note"],
                    facts.operator_action_note
                );
            }
            // The stages stay distinguishable -- which layer refused is a different
            // question from which repair ends it -- so the *status* is what must match.
            assert_eq!(
                (from_start.status_code(), from_stop.status_code()),
                (from_record.status_code(), from_record.status_code()),
                "{kind}: the verb that met the refusal may not change its class"
            );
        }
    }

    /// Every phase refusal on `lan_start` is one class: the slice is `Running`,
    /// `Starting` or `Stopping` in this process, so the call is refused before
    /// the lease book, ownct or a port is touched and this attempt owns
    /// nothing.
    ///
    /// `Starting`/`Stopping` used to answer `500`, which told an operator the
    /// gateway was broken while it was healthy and merely busy. They also split
    /// from `already_stopping` on `lan_stop`, which was already a `409`: one
    /// refusal, two status codes, decided by the verb that met it.
    #[test]
    fn every_lifecycle_phase_refusal_is_a_conflict() {
        for kind in ["already_started", "already_starting", "already_stopping"] {
            let error = lan_error("lan_start", kind);
            assert_eq!(
                error.status_code(),
                409,
                "lan_start/{kind} is a refusal, not a broken gateway"
            );
            // A refusal is a known outcome: nothing may still take effect, so the
            // envelope must not offer an `unresolved` retry hint. The `409` is
            // about the class of the answer, not about uncertainty.
            assert_eq!(error.verdict(), "failed", "lan_start/{kind}");
            assert_eq!(error.kind(), Some(kind), "lan_start/{kind}");
        }
        // The `lan_stop` side keeps the same word and status; the arm must not
        // have narrowed it away.
        let stopping = lan_error("lan_stop", "already_stopping");
        assert_eq!(stopping.status_code(), 409);
        assert_eq!(stopping.kind(), Some("already_stopping"));
        assert_eq!(stopping.verdict(), "failed");
    }

    /// The neighbouring lifecycle kinds must not drift into the phase-refusal
    /// arm: a lock-file problem is the gateway's own defect, a bind or NAT
    /// failure may have left owned state behind, and a disabled slice is a
    /// client-shaped `400`.
    #[test]
    fn neighbouring_lifecycle_kinds_keep_their_own_statuses() {
        for (stage, kind, expected) in [
            ("lan_start", "lease_lock", 500),
            ("lan_start", "lan_lock", 500),
            ("lan_start", "lan_disabled", 400),
            ("lan_stop", "stop_incomplete", 500),
            ("lan_start", "bind_failed", 500),
            ("lan_start", "nat_readback", 500),
            ("lan_start", "nat_foreign_table", 500),
            ("lan_start", "lease_persist", 500),
        ] {
            let error = lan_error(stage, kind);
            assert_eq!(
                error.status_code(),
                expected,
                "{stage}/{kind} must not borrow the refusal class"
            );
            assert_eq!(error.verdict(), "failed", "{stage}/{kind}");
        }
    }

    /// Both unresolved envelopes name the one action left to an operator, and
    /// neither names a retry of the verb.
    ///
    /// The word is a single constant shared with the CLI and the WebUI, so a
    /// drift between the three is a compile-visible break rather than three
    /// different spellings of "restart the process". A known failure must not
    /// carry it: `already_started` is settled, and telling its operator to
    /// restart the gateway would be advice to end a healthy process.
    #[test]
    fn only_the_unresolved_lifecycle_envelopes_name_the_process_restart() {
        let unresolved = ApiError::unknown_outcome("lan_outcome_unknown", "not answered");
        let busy = ApiError::in_flight("lan_outcome_unknown", "still held");
        for (label, error) in [("outcome_unknown", &unresolved), ("lifecycle_busy", &busy)] {
            assert_eq!(error.verdict(), "unresolved", "{label}");
            assert_eq!(
                error.details()["operator_action"],
                "restart_process",
                "{label}"
            );
            assert_eq!(
                error.details()["operator_action"],
                crate::lan_api::LAN_OPERATOR_ACTION,
                "{label}"
            );
            let note = error.details()["operator_action_note"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            assert!(note.contains("restart_process"), "{label}: {note}");
            // It is an action, not a retry: the note explains why waiting or
            // resending a verb cannot settle the call.
            assert!(
                note.contains("cannot") || note.contains("is not"),
                "{label}: {note}"
            );
        }
        // The two notes are different because the two states are: one is a call
        // past its deadline, the other is a gate whose owner is still running.
        assert_ne!(
            unresolved.details()["operator_action_note"],
            busy.details()["operator_action_note"]
        );
        for (stage, kind) in [
            ("lan_start", "already_started"),
            ("lan_start", "already_starting"),
            ("lan_start", "already_stopping"),
            ("lan_start", "lan_already_running"),
            ("lan_start", "lease_lock"),
            ("lan_start", "lan_disabled"),
        ] {
            let known = lan_error(stage, kind);
            assert_eq!(known.verdict(), "failed", "{stage}/{kind}");
            assert!(
                known.details().get("operator_action").is_none(),
                "{stage}/{kind} is settled and must not be told to restart the process"
            );
        }
    }
}
