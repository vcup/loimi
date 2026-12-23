//! `GET /api/v1/operations`: bounded ledger list plus the keyed lookup.
//!
//! The list is a projection, not a bulk export. `?idempotency_key=...` keeps the
//! original single-operation contract (unknown key is a `404`); without it the
//! response is a newest-first window with `limit`/`total`.
use crate::api::{ApiError, AppState};
use axum::{
    Json, Router,
    extract::{Query, State, rejection::QueryRejection},
    http::StatusCode,
    routing::get,
};
use loimi_core::observation::{SOURCE_REVISION, captured_at};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

const MAX_LIMIT: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOperationsQuery {
    idempotency_key: Option<String>,
    #[serde(default, deserialize_with = "limit_value")]
    limit: Option<usize>,
}

struct OperationsQuery {
    idempotency_key: Option<String>,
    limit: Option<usize>,
}

/// `?idempotency_key=...` and `?limit=...` name two different reads: one
/// returns a single operation, the other a bounded window. Accepting both
/// would silently ignore one of them, so the combination is refused during
/// extraction and travels through the same `request_query`/`invalid_query`
/// envelope as every other malformed query.
impl<'de> Deserialize<'de> for OperationsQuery {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let raw = RawOperationsQuery::deserialize(deserializer)?;
        if raw.idempotency_key.is_some() && raw.limit.is_some() {
            return Err(D::Error::custom(
                "idempotency_key and limit cannot be combined",
            ));
        }
        Ok(Self {
            idempotency_key: raw.idempotency_key,
            limit: raw.limit,
        })
    }
}

/// Reject an out-of-range or non-numeric `limit` during extraction so it uses
/// the same `request_query`/`invalid_query` envelope as every other malformed
/// query instead of reaching the ledger as a valid request.
fn limit_value<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    use serde::de::Error as _;
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw {
        None => Ok(None),
        Some(text) => match text.parse::<usize>() {
            Ok(value) if (1..=MAX_LIMIT).contains(&value) => Ok(Some(value)),
            _ => Err(D::Error::custom(format!("limit must be 1..={MAX_LIMIT}"))),
        },
    }
}

/// Merge before applying the management authentication layer.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/api/v1/operations", get(operations))
}

async fn operations(
    State(state): State<AppState>,
    query: Result<Query<OperationsQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(query) = query.map_err(crate::api::query_rejection)?;
    let network = state.network_owner()?;
    if let Some(key) = query.idempotency_key {
        // The keyed lookup is the only way out of an unknown submit outcome;
        // it is a read and never re-applies.
        let operation = network
            .operation_by_key(&key)
            .map_err(ApiError::from_error)?;
        return Ok(Json(serde_json::to_value(operation).map_err(|error| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "response_json",
                error.to_string(),
            )
        })?));
    }
    let list = network
        .list_operations(query.limit)
        .map_err(ApiError::from_error)?;
    Ok(Json(json!({
        "schema_version": 1,
        "captured_at": captured_at(),
        "source_revision": SOURCE_REVISION,
        "operations": list.operations,
        "limit": list.limit,
        "total": list.total,
    })))
}
