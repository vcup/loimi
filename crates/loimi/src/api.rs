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

#[path = "tcx.rs"]
pub(crate) mod tcx;
#[path = "wan_apply.rs"]
pub(crate) mod wan_apply;

#[derive(Clone)]
pub struct AppState {
    pub(crate) weighted_enabled: Option<Arc<std::sync::RwLock<Vec<crate::wan_api::LinkState>>>>,
    managed_ppp: bool,
    pub(crate) waiting: bool,
    pub(crate) wan: Arc<Config>,
    pub(crate) wan_apply: Option<Arc<wan_apply::Control>>,
    token: Arc<String>,
    /// The single administrator account, bootstrap token and sessions.
    pub(crate) auth: Arc<crate::auth::AuthStore>,
    /// Whether this server serves the management API over TLS.
    pub(crate) tls: bool,
    dns: Arc<DnsResolver>,
    status: Arc<StatusService>,
    pub(crate) network: Arc<NetworkService>,
    lan: Arc<LanSurface>,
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

#[derive(Debug)]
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
    let network = Arc::new(NetworkService::new(config).map_err(ApiError::from_error)?);
    build_router_with_network(config, network)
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
    let lan = Arc::new(LanSurface::new(config).map_err(ApiError::from_error)?);
    build_router_with_owners(config, network, lan)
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
    management_router(config, network, lan, false, false, &[], None)
}

fn management_router(
    config: &Config,
    network: Arc<NetworkService>,
    lan: Arc<LanSurface>,
    waiting: bool,
    managed_ppp: bool,
    links: &[loimi_core::uplinks::Uplink],
    weighted_enabled: Option<Arc<std::sync::RwLock<Vec<crate::wan_api::LinkState>>>>,
) -> Result<Router, ApiError> {
    let mut runtime = config.clone();
    if !links.is_empty() {
        runtime.uplinks = links.to_vec();
    }
    if let Some(flags) = &weighted_enabled {
        wan_apply::weighted(flags.clone());
    }
    let state = AppState {
        weighted_enabled,
        managed_ppp,
        waiting,
        wan: Arc::new(runtime),
        wan_apply: wan_apply::control(),
        token: Arc::new(config.management.token.clone()),
        auth: auth_store(config)?,
        tls: config.management.tls.is_some(),
        dns: Arc::new(DnsResolver::new(config).map_err(ApiError::from_error)?),
        status: Arc::new(StatusService::new(config).map_err(ApiError::from_error)?),
        network,
        lan,
    };
    crate::observability::attach_lan(state.lan.clone());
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
            config.network.state_path.clone(),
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
    Ok(Router::new()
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
        .with_state(state))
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

/// WAN lifecycle gate: while a generation is starting or a reload is in
/// flight, writes that would race the network owner are refused with the same
/// named envelopes as before. It runs inside the authentication layer, so an
/// unauthenticated caller still sees 401 rather than a lifecycle hint.
async fn wan_gate(
    State(state): State<AppState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    if state.waiting
        && !(request.uri().path() == "/api/v1/wan/apply" && state.wan_apply.is_some())
        && request.method() != axum::http::Method::GET
        && request.method() != axum::http::Method::HEAD
    {
        return ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "wan_waiting",
            "waiting for WAN readiness",
        )
        .into_response();
    }
    if !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) && request.uri().path() != "/api/v1/wan/apply"
        && state
            .wan_apply
            .as_ref()
            .is_some_and(|control| control.mutation_blocked())
    {
        return wan_apply::busy().into_response();
    }
    next.run(request).await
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
    let inventory = InterfaceInventory::discover().map_err(ApiError::from_error)?;
    let mut snapshot = state
        .status
        .snapshot(&inventory)
        .map_err(ApiError::from_error)?;
    // The LAN slice joins the service inventory only when `lan` is configured:
    // an unconfigured service must not be counted as a healthy component, and a
    // configured one must not be invisible to the overview.
    let lan = state.lan.clone();
    if let Some(component) = blocking(lan, |surface| surface.component()).await? {
        snapshot.components.push(component);
    }
    Ok(Json(
        serde_json::to_value(Versioned {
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
    ))
}

/// None of the LAN reads may run on a reactor thread: they inspect ownct, stat the
/// lease file or join socket threads. Writes run through the same seam.
async fn lan_status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let lan = state.lan.clone();
    let status = blocking(lan, |surface| surface.status()).await?;
    Ok(Json(json!(status)))
}

async fn lan_config(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let lan = state.lan.clone();
    let config = blocking(lan, |surface| surface.config()).await?;
    Ok(Json(config))
}

async fn lan_leases(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let lan = state.lan.clone();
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
    active::allow_manual_lan(&state.wan)?;
    let lan = state.lan.clone();
    let gate = lan.gate();
    let status = lifecycle(lan, gate, "start", |surface| surface.start()).await?;
    Ok(Json(json!(status)))
}

fn allow_lan_stop(managed_ppp: bool) -> Result<(), ApiError> {
    if managed_ppp {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "pppoe",
            "managed PPP requires LAN forwarding; stop the gateway with SIGTERM",
        ));
    }
    Ok(())
}

async fn lan_stop(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    empty_body(&body)?;
    let lan = state.lan.clone();
    let gate = lan.gate();
    active::allow_manual_lan(&state.wan)?;
    allow_lan_stop(state.managed_ppp)?;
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
    let detailed = state
        .dns
        .resolve_detailed(&request.name, &request.record_type)
        .await;
    let attempts = detailed.attempts;
    let response = detailed.result;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match response {
        Ok(response) => {
            state.status.record_success(
                &response.name,
                &response.record_type,
                response.answers.len(),
                response.elapsed_ms,
            );
            Ok(Json(
                json!({"schema_version": 1, "name": response.name, "record_type": response.record_type,
                "answers": response.answers, "upstream": response.upstream, "elapsed_ms": response.elapsed_ms,
                "captured_at": response.captured_at, "source_revision": response.source_revision,
                "outcome": response.outcome, "error": response.error,
                "source": response.source, "attempts": response.attempts}),
            ))
        }
        Err(error) => {
            state.status.record_failure(
                &request.name,
                &request.record_type,
                elapsed_ms,
                error.stage(),
            );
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
        let current_revision = state.network.config_revision().ok();
        let current = state
            .network
            .get_config(id)
            .ok()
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
    let view = state.network.get_config(&id).map_err(network_error)?;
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
    let view = state
        .network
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
    let plan = state
        .network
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
    let operation = state
        .network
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
    let operation = state.network.operation(&id).map_err(network_error)?;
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
    let report = state
        .network
        .reconcile_confirmed(request.confirm_irreversible)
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
        connections.shutdown().await;
    }
    Ok(())
}

async fn serve_waiting(
    listener: tokio::net::TcpListener,
    config: &Config,
    links: &[loimi_core::uplinks::Uplink],
    ready: impl Future<Output = Result<(), Error>>,
    shutdown: impl Future<Output = ()>,
) -> Result<bool, Error> {
    wan_apply::waiting();
    let app = management_router(
        config,
        Arc::new(NetworkService::new(config)?),
        Arc::new(LanSurface::new(config)?),
        true,
        false,
        links,
        None,
    )
    .map_err(|e| Error::new("api_router", e.message))?;
    let (drain, drained) = tokio::sync::oneshot::channel::<()>();
    let serving = async move {
        serve_management(listener, app, async {
            let _ = drained.await;
        })
        .await
        .map_err(|e| Error::new("serve", e.to_string()))
    };
    tokio::pin!(serving);
    let outcome = tokio::select! {
    result = &mut serving => return result.map(|_|false),
    _ = shutdown => Ok(false),
    result = ready => result.map(|_|true),
    };
    let _ = drain.send(());
    serving.await?;
    outcome
}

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
    let shutdown = async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
        tracing::info!("shutdown requested");
    };

    let mut effective = config.clone();
    crate::wan_api::load_override(&mut effective)?;
    if start_lan {
        // Keep the same authoritative snapshot across uplink changes.
        loimi_core::zone_serial::advance(&mut effective)?;
    }
    if start_lan {
        loimi_core::proxy::runtime::reconcile_cache(
            &effective.network.state_path,
            effective.proxy.as_ref(),
        )?;
        if let Some(cfg) = &effective.proxy {
            let lan = effective.lan.interface.as_deref().ok_or_else(|| {
                Error::new("config_proxy", "transparent proxy requires LAN interface")
            })?;
            // Capture before enabling forwarding and retain ownership until WAN teardown.
            // A guard/table/rule conflict disables only the transparent proxy.
            // The gateway (LAN, WAN and management) keeps running; external
            // rules and routes are preserved by the proxy's snapshot cleanup.
            let started =
                loimi_core::proxy::runtime::Runtime::start(lan, cfg, &effective.network.state_path);
            let proxy = match started {
                Ok(proxy) => proxy,
                Err(error) => {
                    tracing::warn!(%error, "transparent proxy unavailable; gateway continues");
                    loimi_core::proxy::runtime::record_unavailable(
                        loimi_core::proxy::runtime::UnavailableReason::StartFailed,
                        error.to_string(),
                    );
                    return wan_apply::supervise(listener, effective, shutdown).await;
                }
            };
            let gateway = wan_apply::supervise(listener, effective, shutdown);
            tokio::pin!(gateway);
            let mut running_proxy = Some(proxy);
            loop {
                let mut running = running_proxy.take();
                let outcome = tokio::select! {
                    result = &mut gateway => return result,
                    result = async { running.as_mut().unwrap().run().await }, if running.is_some() => result,
                };
                if let Err(error) = outcome {
                    tracing::warn!(%error, "transparent proxy stopped; gateway continues");
                    loimi_core::proxy::runtime::record_unavailable(
                        loimi_core::proxy::runtime::UnavailableReason::RuntimeFailed,
                        error.to_string(),
                    );
                }
                // Dropping the runtime releases capture/TCX state and the
                // proxy's own routes; external rules and routes are preserved.
                drop(running);
                // Continue supervising the gateway without a proxy. The
                // select above ends only when the gateway itself finishes.
                running_proxy = None;
            }
        }
        return wan_apply::supervise(listener, effective, shutdown).await;
    }
    serve_access(listener, effective, start_lan, shutdown, None, &[]).await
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
    listener: tokio::net::TcpListener,
    mut effective: Config,
    start_lan: bool,
    shutdown: impl Future<Output = ()>,
    progress: Option<&uplinks::Progress>,
    links: &[loimi_core::uplinks::Uplink],
) -> Result<(), Error> {
    let ppp_interface = supervised_ppp(effective.wan.as_ref(), start_lan).map(str::to_owned);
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
    let mut ipv6 = if let Some(w) = effective
        .wan
        .as_ref()
        .filter(|w| start_lan && w.ipv6 && ppp_interface.is_none())
    {
        let lan = effective
            .lan
            .interface
            .as_deref()
            .ok_or_else(|| Error::new("ipv6", "missing LAN interface"))?;
        Some(
            loimi_core::ipv6::Ipv6Service::start(&w.interface, lan, tcx::desired(&effective)?)
                .map_err(|err| Error::new("ipv6", err.to_string()))?,
        )
    } else {
        None
    };
    let ppp_ipv6_lan = effective
        .wan
        .as_ref()
        .filter(|w| w.ipv6 && ppp_interface.is_some())
        .map(|_| {
            effective
                .lan
                .interface
                .clone()
                .ok_or_else(|| Error::new("ipv6", "missing LAN interface"))
        })
        .transpose()?;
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
    let supervisor_listener = listener
        .into_std()
        .map_err(|e| Error::new("listen", e.to_string()))?;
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
            let listener = tokio::net::TcpListener::from_std(
                supervisor_listener
                    .try_clone()
                    .map_err(|e| Error::new("listen", e.to_string()))?,
            )
            .map_err(|e| Error::new("listen", e.to_string()))?;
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
                if !serve_waiting(listener, &effective, links,ready, &mut shutdown).await? {
                    return Ok(());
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
            let network = Arc::new(NetworkService::new(config)?);
            let lan = Arc::new(LanSurface::new(config)?);
            let app = management_router(config, network, lan.clone(), false, ppp.is_some(),links,None)
                .map_err(|error| Error::new("api_router", error.message))?;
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
                    if let Err(start) = owner.start() {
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
            let (drain, drained) = tokio::sync::oneshot::channel::<()>();
            let serving = serve_management(listener, app, async {
                let _ = drained.await;
            });
            tokio::pin!(serving);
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
            } else {
                loimi_core::proxy::runtime::gateway_ready();
                wan_apply::ready();
            }
            if let Some(progress)=progress {if retry_publish {progress.waiting()} else {progress.ready()}}
            let result = if let Err(error) = publish {
                tracing::warn!(%error, "PPP route publication failed; rechecking link");
                reload = true;
                Ok(())
            } else {
                loop {
                    tokio::select! {
                        result = &mut serving => break result,
                        _ = &mut shutdown => { let _ = drain.send(()); break serving.await; },
                        changed = lease_rx.changed(), if active.is_some() => {
                            let next = lease_rx.borrow_and_update().clone();
                            if changed.is_ok() && active.as_ref().zip(next.as_ref()).is_some_and(|(a,b)| {
                                (a.address,a.prefix,a.gateway,&a.dns) == (b.address,b.prefix,b.gateway,&b.dns)
                            }) { continue; }
                            reload = true;
                            let _ = drain.send(()); break serving.await;
                        }
                        _ = tokio::time::sleep(std::time::Duration::from_millis(250)), if ppp_state.is_some() => {
                            if let (Some(interface), Some(previous)) = (&ppp_interface, &ppp_state) {
                                let Some(state) = observe_ppp(interface).filter(|s| same_ppp_link(previous, s)) else {
                                    reload = true; let _ = drain.send(()); break serving.await;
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
                }.map_err(|e|Error::new("serve",e.to_string()))
            };
            if let Some((_, mut service)) = ppp_ipv6.take()
                && let Err(error) = service.stop()
            {
                tracing::warn!(%error, "PPP IPv6 cleanup reported an error");
            }
            wan_apply::waiting();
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
                // request. Wait for it before issuing the final stop.
                let gate = lan.gate();
                while gate.in_flight().is_some() {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                let supervised = !links.is_empty();
                tokio::task::spawn_blocking(move || {
                    let lan_result = lan.shutdown();
                    let wan_result = wan.as_mut().map(|wan| wan.stop()).transpose();
                    match (lan_result, wan_result) {
                        (Err(lan), Err(wan)) => Err(Error::new("wan_cleanup", format!("{lan}; {wan}"))),
                        (Err(error), _) | (_, Err(error)) if supervised => Err(Error::new("wan_cleanup",error.to_string())),
                        (Err(error), _) | (_, Err(error)) => Err(error),
                        _ => Ok(()),
                    }
                })
                .await
                .map_err(|error| Error::new("lan_worker", error.to_string()))??;
            }
            withdrawal?;
            result?;
            if !reload {
                return Ok(());
            }
            if retry_publish {
                let retry = async {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    Ok(())
                };
                let retry_listener = tokio::net::TcpListener::from_std(
                    supervisor_listener.try_clone().map_err(|e| Error::new("listen", e.to_string()))?,
                ).map_err(|e| Error::new("listen", e.to_string()))?;
                if !serve_waiting(retry_listener, config, links,retry, &mut shutdown).await? {
                    return Ok(());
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
        let stopped = worker
            .await
            .map_err(|e| Error::new("wan_dhcp", e.to_string()))
            .and_then(|result| result);
        if let Err(error) = stopped {
            return match result {
                Err(first) => Err(Error::new("wan_cleanup", format!("{first}; {error}"))),
                Ok(()) => Err(error),
            };
        }
    }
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
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({
                "schema_version": 1, "running": false, "nodes": 0,
                "recent_decisions": [], "decisions_evicted": 0,
                "udp_message_too_large": 0, "udp_empty_unsupported": 0,
                "udp_direct_refused": 0, "udp_relay_refused": 0,
                "paused": false, "generation": 0,"last_chain_failure":null,"last_dial_failure":null,"dns_health_timeouts":0,"last_tcp_end":null,
                "traffic":{"upload_bytes":0,"download_bytes":0,"udp_upload_packets":0,"udp_download_packets":0,
                    "udp_capacity_rejections":0,"udp_queue_full_drops":0},
                "tcp_sessions": 0, "udp_sessions": 0, "subscriptions": [],
                "probe_success": 0, "probe_failure": 0, "no_alive": 0,"borrowed_dns_routes":0
                ,"unavailable": null
            })
        );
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
    fn ppp_managed_stop_requires_gateway_shutdown() {
        assert!(allow_lan_stop(false).is_ok());
        let error = allow_lan_stop(true).unwrap_err();
        assert_eq!(error.status, StatusCode::CONFLICT);
        assert!(error.message.contains("SIGTERM"));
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
