use super::{ApiError, AppState, json_rejection};
use crate::wan_api::{lock_directory, read_private, stage};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use loimi_core::{
    Error,
    config::{Config, TcxOrder},
};
use serde::Deserialize;
use serde_json::{Value, json};

fn path(config: &Config) -> std::path::PathBuf {
    config
        .network
        .state_path
        .with_added_extension("tcx-order.json")
}

pub(crate) fn desired(config: &Config) -> Result<TcxOrder, Error> {
    let invalid = || Error::new("tcx_order", "cannot read private TCX order");
    match read_private(&path(config)).map_err(|_| invalid())? {
        None => Ok(config.lan.tcx_order),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| invalid()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Update {
    expected: TcxOrder,
    tcx_order: TcxOrder,
}

type Reply = Result<Json<Value>, ApiError>;
fn settings(config: &Config, update: Option<Update>) -> Reply {
    let file = path(config);
    let failed = || ApiError::internal("tcx_order", "cannot access TCX order");
    let _lock = update
        .as_ref()
        .map(|_| lock_directory(&file))
        .transpose()
        .map_err(|_| failed())?;
    let mut order = desired(config).map_err(|_| failed())?;
    if let Some(update) = update {
        if update.expected != order {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "tcx_order",
                "TCX order changed; reload before saving",
            ));
        }
        if update.tcx_order != order {
            order = update.tcx_order;
            let bytes = serde_json::to_vec(&order).map_err(|_| failed())?;
            stage(&file, &bytes)
                .map_err(|_| failed())?
                .persist(&file)
                .map_err(|_| failed())?;
            _lock.as_ref().unwrap().sync_all().map_err(|_| failed())?;
        }
    }
    Ok(Json(json!({"schema_version":1,"tcx_order":order})))
}

async fn run(state: AppState, update: Option<Update>) -> Reply {
    tokio::task::spawn_blocking(move || settings(&state.wan, update))
        .await
        .map_err(|_| ApiError::internal("tcx_order", "TCX worker failed"))?
}
pub(super) async fn get(State(state): State<AppState>) -> Reply {
    run(state, None).await
}
pub(super) async fn put(
    State(state): State<AppState>,
    body: Result<Json<Update>, JsonRejection>,
) -> Reply {
    run(state, Some(body.map_err(json_rejection)?.0)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MoveGroup {
    interface: String,
    direction: String,
    revision: String,
    position: usize,
}

fn chain_error(error: std::io::Error) -> ApiError {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::InvalidInput => ApiError::new(
            StatusCode::BAD_REQUEST,
            "tcx_chains",
            "invalid TCX chain or position",
        ),
        ErrorKind::WouldBlock => ApiError::new(
            StatusCode::CONFLICT,
            "tcx_chains",
            "TCX chain changed; reload before moving",
        ),
        _ => ApiError::internal("tcx_chains", "cannot access live TCX chains"),
    }
}

async fn live(update: Option<MoveGroup>) -> Reply {
    tokio::task::spawn_blocking(move || {
        if let Some(group) = update {
            loimi_core::ownct::move_tcx(
                &group.interface,
                &group.direction,
                &group.revision,
                group.position,
            )
            .map_err(chain_error)?;
        }
        let chains = loimi_core::ownct::tcx_chains().map_err(|err| {
            if err.kind() == std::io::ErrorKind::WouldBlock {
                return chain_error(err);
            }
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "tcx_chains",
                "cannot read kernel TCX chains",
            )
        })?;
        Ok(Json(json!({"schema_version":1,"chains":chains})))
    })
    .await
    .map_err(|_| ApiError::internal("tcx_chains", "TCX worker failed"))?
}

pub(super) async fn chains() -> Reply {
    live(None).await
}

pub(super) async fn move_group(body: Result<Json<MoveGroup>, JsonRejection>) -> Reply {
    live(Some(body.map_err(json_rejection)?.0)).await
}

#[test]
fn tcx_chain_errors() {
    use std::io::ErrorKind;
    assert_eq!(
        chain_error(ErrorKind::WouldBlock.into()).status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        chain_error(ErrorKind::InvalidInput.into()).status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn tcx_order_is_persistent_and_compares_before_writing() {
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
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let router = super::build_router(&config).unwrap();
    let send = |uri: &str, method: &str, auth: bool, body: Value| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");
        if auth {
            req = req.header(
                "authorization",
                format!("Bearer {}", config.management.token),
            );
        }
        router
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
    };
    let chains = "/api/v1/lan/tcx-chains";
    for method in ["GET", "PUT"] {
        assert_eq!(
            send(chains, method, false, Value::Null)
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    for body in [
        json!({"interface":"wan0","direction":"ingress","position":0}),
        json!({"interface":"wan0","direction":"egress","revision":"1","position":0,"link_id":1}),
    ] {
        assert_eq!(
            send(chains, "PUT", true, body).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
    }
    let request = |method: &str, auth, body| send("/api/v1/lan/tcx-order", method, auth, body);
    let update = json!({"expected":"last","tcx_order":"first"});
    for method in ["GET", "PUT"] {
        assert_eq!(
            request(method, false, update.clone())
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(desired(&config).unwrap(), TcxOrder::Last);
    assert_eq!(
        request("PUT", true, json!({"tcx_order":"first"}))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request("PUT", true, update.clone()).await.unwrap().status(),
        StatusCode::OK
    );
    assert_eq!(
        request("PUT", true, update).await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let response = request("GET", true, Value::Null).await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"schema_version":1,"tcx_order":"first"})
    );
    assert_eq!(desired(&config).unwrap(), TcxOrder::First);
    assert_eq!(config.lan.tcx_order, TcxOrder::Last);
}
