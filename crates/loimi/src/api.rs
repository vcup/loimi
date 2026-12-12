use crate::lan_api::{LanSurface, blocking, lifecycle};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode, header},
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
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    token: Arc<String>,
    dns: Arc<DnsResolver>,
    status: Arc<StatusService>,
    network: Arc<NetworkService>,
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
            // the lease book, nftables or a port, and owns nothing. `Starting`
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
    let state = AppState {
        token: Arc::new(config.management.token.clone()),
        dns: Arc::new(DnsResolver::new(config).map_err(ApiError::from_error)?),
        status: Arc::new(StatusService::new(config).map_err(ApiError::from_error)?),
        network,
        lan,
    };
    let api = Router::new()
        .route("/api/v1/status", get(status))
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
        .route("/api/v1/operations", get(operation_by_key))
        .route("/api/v1/dns/resolve", post(resolve))
        .route("/api/v1/lan/status", get(lan_status))
        .route("/api/v1/lan/config", get(lan_config))
        .route("/api/v1/lan/leases", get(lan_leases))
        .route("/api/v1/lan/start", post(lan_start))
        .route("/api/v1/lan/stop", post(lan_stop))
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(64 * 1024))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .with_state(state.clone());
    Ok(Router::new()
        .route("/healthz", get(health))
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

async fn authenticate(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let valid = supplied
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|token| constant_time_equal(token.as_bytes(), state.token.as_bytes()));
    if !valid {
        return ApiError::new(
            StatusCode::UNAUTHORIZED,
            "authentication",
            "valid Bearer token required",
        )
        .into_response();
    }
    next.run(request).await
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

async fn request_tracing(request: axum::extract::Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    tracing::info!(method = %method, path = %path, status = response.status().as_u16(), "management request");
    response
}

async fn status(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let inventory = InterfaceInventory::discover().map_err(ApiError::from_error)?;
    let mut snapshot = state
        .status
        .snapshot(&inventory)
        .map_err(ApiError::from_error)?;
    // The LAN slice joins the service inventory only when `[lan]` is configured:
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

/// None of the LAN reads may run on a reactor thread: they exec `nft`, stat the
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
    let lan = state.lan.clone();
    let gate = lan.gate();
    let status = lifecycle(lan, gate, "start", |surface| surface.start()).await?;
    Ok(Json(json!(status)))
}

async fn lan_stop(
    State(state): State<AppState>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, ApiError> {
    empty_body(&body)?;
    let lan = state.lan.clone();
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
    let response = state.dns.resolve(&request.name, &request.record_type).await;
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
                "outcome": response.outcome, "error": response.error}),
            ))
        }
        Err(error) => {
            state.status.record_failure(
                &request.name,
                &request.record_type,
                elapsed_ms,
                error.stage(),
            );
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

#[derive(Deserialize)]
struct OperationQuery {
    idempotency_key: String,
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
fn query_rejection(error: axum::extract::rejection::QueryRejection) -> ApiError {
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

async fn operation_by_key(
    State(state): State<AppState>,
    query: Result<axum::extract::Query<OperationQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let axum::extract::Query(query) = query.map_err(query_rejection)?;
    let operation = state
        .network
        .operation_by_key(&query.idempotency_key)
        .map_err(network_error)?;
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
    let app = build_router(config).map_err(|error| Error::new("api_router", error.message))?;
    let shutdown = async {
        let mut terminate =
            match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
                Ok(signal) => signal,
                Err(error) => {
                    tracing::error!(%error, "cannot install SIGTERM handler");
                    return;
                }
            };
        tokio::select! {
            result = tokio::signal::ctrl_c() => { if let Err(error) = result { tracing::error!(%error, "SIGINT handler failed"); } }
            _ = terminate.recv() => {}
        }
        tracing::info!("shutdown requested");
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(|error| Error::new("serve", error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    /// the lease book, nftables or a port is touched and this attempt owns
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
