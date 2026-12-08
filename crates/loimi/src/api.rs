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
}

impl ApiError {
    fn new(status: StatusCode, stage: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            stage: stage.into(),
            message: message.into(),
            kind: None,
            outcome: None,
        }
    }

    fn from_error(error: Error) -> Self {
        let status = match error.stage() {
            "authentication" => StatusCode::UNAUTHORIZED,
            "dns_query" | "request_json" | "http_route" | "http_method" => StatusCode::BAD_REQUEST,
            "dns_timeout" => StatusCode::GATEWAY_TIMEOUT,
            "dns_upstream" => StatusCode::BAD_GATEWAY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let kind = error.kind().unwrap_or(error.stage()).to_owned();
        let mut result = Self::new(status, error.stage(), error.message());
        result.kind = Some(kind.clone());
        if error.stage().starts_with("dns_") {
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
                status: "failed",
                stage: self.stage,
                kind: self.kind,
                outcome: self.outcome,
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
    let state = AppState {
        token: Arc::new(config.management.token.clone()),
        dns: Arc::new(DnsResolver::new(config).map_err(ApiError::from_error)?),
        status: Arc::new(StatusService::new(config).map_err(ApiError::from_error)?),
    };
    let api = Router::new()
        .route("/api/v1/status", get(status))
        .route("/api/v1/network/interfaces", get(interfaces))
        .route("/api/v1/dns/resolve", post(resolve))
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
    let snapshot = state
        .status
        .snapshot(&inventory)
        .map_err(ApiError::from_error)?;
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
