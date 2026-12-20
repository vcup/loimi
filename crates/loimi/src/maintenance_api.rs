use crate::api::{ApiError, AppState};
use axum::{Json, Router, extract::rejection::JsonRejection, http::StatusCode, routing::post};
use serde_json::Value;
use std::path::PathBuf;

/// Merge before applying the management authentication layer.
pub(crate) fn routes(network_state: PathBuf) -> Router<AppState> {
    Router::new().route(
        "/api/v1/governance/maintenance",
        post(move |body: Result<Json<Value>, JsonRejection>| async move {
            let Json(input) =
                body.map_err(|e| ApiError::new(e.status(), "maintenance", "invalid request"))?;
            // The same command vocabulary as the local CLI; the route sits
            // behind the management authentication layer, so an authenticated
            // administrator (session or Bearer token) may record a result.
            if !matches!(
                input["op"].as_str(),
                Some("status" | "request" | "confirm" | "cancel" | "complete")
            ) {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "maintenance",
                    "unsupported operation",
                ));
            }
            tokio::task::spawn_blocking(move || {
                let (_lock, pinned) =
                    crate::state::governance(&network_state).map_err(|_| unavailable())?;
                crate::maintenance::run(input, &pinned)
                    .map(Json)
                    .map_err(|message| match message.as_str() {
                        "invalid maintenance request or transition" => {
                            ApiError::new(StatusCode::BAD_REQUEST, "maintenance", message)
                        }
                        "line busy or maintenance limit reached"
                        | "hourly maintenance limit reached" => {
                            ApiError::new(StatusCode::CONFLICT, "maintenance", message)
                        }
                        _ => unavailable(),
                    })
            })
            .await
            .map_err(|_| unavailable())?
        }),
    )
}

fn unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "maintenance",
        "maintenance storage unavailable",
    )
}
