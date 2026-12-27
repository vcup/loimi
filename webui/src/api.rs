//! The single HTTP seam for the v0.8.0 management API (wasm only).
//!
//! Every browser request goes through this module. Authentication is the
//! server-side session cookie (`loimi_session`, HttpOnly) plus the CSRF cookie
//! (`loimi_csrf`) echoed as `X-loimi-CSRF` on unsafe methods. The WebUI never
//! stores or sends the management token: Bearer remains a CLI/break-glass
//! credential only.
use crate::models::{Contract, SchemaMismatch, require_schema};
use futures::FutureExt;
use futures::future::{Either, select};
use gloo_net::http::Request;
use gloo_timers::future::sleep;
use std::time::Duration;
use wasm_bindgen::JsValue;

pub const REQUEST_TIMEOUT_MS: u64 = 10_000;
pub const CSRF_COOKIE: &str = "loimi_csrf";
pub const CSRF_HEADER: &str = "X-loimi-CSRF";

/// A named failure. `kind`/`stage` come from the unified error envelope; a
/// network failure has neither. A schema mismatch is a client-side refusal, not
/// a business answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ApiFailure {
    pub status: Option<u16>,
    pub kind: Option<String>,
    pub stage: Option<String>,
    pub message: String,
    pub network: bool,
    pub retry_after: Option<u64>,
    pub details: Option<serde_json::Value>,
}

impl ApiFailure {
    pub fn network() -> ApiFailure {
        ApiFailure {
            message: "无法连接网关：无法判断是网关不可达还是本地网络断开。".into(),
            network: true,
            ..ApiFailure::default()
        }
    }

    pub fn denied(&self) -> bool {
        matches!(self.status, Some(401 | 403))
    }

    pub fn status_label(&self) -> String {
        match self.status {
            Some(status) => format!("HTTP {status}"),
            None => "网络错误".into(),
        }
    }

    /// A one-line summary for an error state: the gateway's own message when
    /// present, otherwise the status plus the stage.
    pub fn summary(&self) -> String {
        if self.network {
            return self.message.clone();
        }
        let stage = self.stage.as_deref().unwrap_or("");
        let kind = self.kind.as_deref().unwrap_or("");
        let detail = if stage.is_empty() && kind.is_empty() {
            String::new()
        } else {
            format!(
                "（{}）",
                [stage, kind]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            )
        };
        if self.message.is_empty() {
            format!("{}{detail}", self.status_label())
        } else {
            format!("{}{detail}", self.message)
        }
    }

    /// The next step an operator can take, derived from the named failure.
    pub fn next_step(&self) -> String {
        if self.network {
            return "检查网关是否在运行与网络连通后重试；本页不显示缓存数据。".into();
        }
        match self.status {
            Some(401) => "会话已失效，请重新登录。".into(),
            Some(403) => "当前会话无权执行此操作；管理接口只接受 Bearer 凭据时需使用 CLI。".into(),
            Some(409) => "状态已变化：先读取最新状态与 revision，再重新发起。".into(),
            Some(423) => "账号已锁定，登录已锁定 15 分钟后自动解除（或由管理员用 loimi admin reset-password 重置，或 POST /api/v1/admin/unlock 仅解除锁定）。".into(),
            Some(429) => match self.retry_after {
                Some(seconds) => format!("请求过快，{seconds} 秒后重试。"),
                None => "请求过快，请稍后重试。".into(),
            },
            Some(503) => {
                "网关暂时不可用（例如 WAN apply 需要 --start-lan）；按错误 kind 处理后重试。".into()
            }
            Some(404) => "对象不存在或已过期；确认 id 后重新查询。".into(),
            _ => "按错误 kind 处理后可重试；重试前先确认当前状态。".into(),
        }
    }

    pub fn retry_after_seconds(&self) -> Option<u64> {
        self.retry_after
    }
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static UNAUTHORIZED_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Register the one handler for "the server says the session is gone".
pub fn on_unauthorized(hook: impl Fn() + 'static) {
    UNAUTHORIZED_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
}

fn notify_unauthorized() {
    UNAUTHORIZED_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow().as_ref() {
            hook();
        }
    });
}

/// Read one cookie value from `document.cookie`. Only the non-secret CSRF
/// cookie is ever read here; the session cookie is HttpOnly by design.
pub fn cookie_value(name: &str) -> Option<String> {
    let document = web_sys::window()?.document()?;
    let raw = js_sys::Reflect::get(&document, &JsValue::from_str("cookie"))
        .ok()?
        .as_string()?;
    raw.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name && !value.is_empty()).then(|| value.to_string())
    })
}

fn builder(
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<Request, ApiFailure> {
    let mut request = match method {
        "GET" => Request::get(path),
        "POST" => Request::post(path),
        "PUT" => Request::put(path),
        "PATCH" => Request::patch(path),
        "DELETE" => Request::delete(path),
        _ => {
            return Err(ApiFailure {
                message: format!("不支持的 HTTP 方法：{method}"),
                ..ApiFailure::default()
            });
        }
    };
    request = request.credentials(web_sys::RequestCredentials::Include);
    if method != "GET" {
        request = request.header("Content-Type", "application/json");
        if let Some(csrf) = cookie_value(CSRF_COOKIE) {
            request = request.header(CSRF_HEADER, &csrf);
        }
    }
    match body {
        Some(value) => request.json(value).map_err(|_| ApiFailure {
            message: "请求体无法编码为 JSON。".into(),
            ..ApiFailure::default()
        }),
        None => request.build().map_err(|_| ApiFailure {
            message: "请求无法构造。".into(),
            ..ApiFailure::default()
        }),
    }
}

async fn send(request: Request) -> Result<gloo_net::http::Response, ApiFailure> {
    let timed = select(
        Box::pin(request.send()),
        Box::pin(sleep(Duration::from_millis(REQUEST_TIMEOUT_MS))).boxed_local(),
    )
    .await;
    match timed {
        Either::Left((Ok(response), _)) => Ok(response),
        Either::Left((Err(_), _)) => Err(ApiFailure::network()),
        Either::Right(_) => Err(ApiFailure {
            message: "请求超时（10 秒）；网关可能仍在处理，结果未知。".into(),
            network: true,
            ..ApiFailure::default()
        }),
    }
}

fn session_loss(status: u16, path: &str) -> bool {
    if status != 401 {
        return false;
    }
    if path == "/api/v1/auth/session" {
        return true;
    }
    !(path == "/api/v1/auth/status"
        || path == "/api/v1/auth/login"
        || path == "/api/v1/auth/bootstrap"
        || path.starts_with("/api/v1/auth/"))
}

/// Decode an error body into the unified envelope. A body that is not the
/// envelope keeps its raw text as the message but is never treated as a named
/// reason.
fn failure_from_body(status: u16, body: &str, path: &str) -> ApiFailure {
    let parsed: Option<serde_json::Value> = serde_json::from_str(body).ok();
    let mut failure = ApiFailure {
        status: Some(status),
        ..ApiFailure::default()
    };
    if let Some(value) = parsed {
        let envelope = value.get("error");
        failure.message = envelope
            .and_then(serde_json::Value::as_str)
            .or_else(|| value.get("message").and_then(serde_json::Value::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| format!("网关返回 {status}。"));
        failure.kind = value
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        failure.stage = value
            .get("stage")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        failure.retry_after = value
            .get("retry_after_seconds")
            .and_then(serde_json::Value::as_u64)
            .or_else(|| {
                value
                    .get("details")
                    .and_then(|d| d.get("retry_after_seconds"))
                    .and_then(serde_json::Value::as_u64)
            });
        failure.details = value.get("details").cloned();
        if failure.message.is_empty() {
            failure.message = format!("网关返回 {status}。");
        }
    } else {
        let trimmed = body.trim();
        failure.message = if trimmed.is_empty() {
            format!("网关返回 {status}。")
        } else {
            format!("网关返回 {status}：{}", crate::fmt::short_id(trimmed, 160))
        };
    }
    if session_loss(status, path) {
        notify_unauthorized();
    }
    failure
}

async fn decode<T: for<'de> serde::Deserialize<'de> + Contract>(
    response: gloo_net::http::Response,
    path: &str,
) -> Result<T, ApiFailure> {
    let status = response.status();
    if response.ok() {
        let text = response.text().await.map_err(|_| ApiFailure {
            message: "响应体无法读取。".into(),
            network: true,
            ..ApiFailure::default()
        })?;
        let value: T = serde_json::from_str(&text).map_err(|error| ApiFailure {
            status: Some(status),
            stage: Some("decode".into()),
            kind: Some("response_decode".into()),
            message: format!("响应 JSON 无法解码：{error}"),
            ..ApiFailure::default()
        })?;
        return match require_schema(&value) {
            Ok(()) => Ok(value),
            Err(SchemaMismatch { found, expected }) => Err(ApiFailure {
                status: Some(status),
                stage: Some("schema_version".into()),
                kind: Some("schema_mismatch".into()),
                message: format!(
                    "网关返回 schema_version {found}；本客户端只接受 {expected}。不呈现业务数据。"
                ),
                ..ApiFailure::default()
            }),
        };
    }
    let body = response.text().await.unwrap_or_default();
    Err(failure_from_body(status, &body, path))
}

/// GET a typed response through the session/CSRF seam.
pub async fn get<T: for<'de> serde::Deserialize<'de> + Contract>(
    path: &str,
) -> Result<T, ApiFailure> {
    let request = builder("GET", path, None)?;
    let response = send(request).await?;
    decode(response, path).await
}

/// Send one request with a JSON body and decode a typed response.
pub async fn send_json<T: for<'de> serde::Deserialize<'de> + Contract>(
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<T, ApiFailure> {
    let request = builder(method, path, body)?;
    let response = send(request).await?;
    decode(response, path).await
}

pub async fn post<T: for<'de> serde::Deserialize<'de> + Contract>(
    path: &str,
    body: impl serde::Serialize,
) -> Result<T, ApiFailure> {
    let value = serde_json::to_value(body).map_err(|error| ApiFailure {
        message: format!("请求体无法编码：{error}"),
        ..ApiFailure::default()
    })?;
    send_json("POST", path, Some(&value)).await
}

pub async fn put<T: for<'de> serde::Deserialize<'de> + Contract>(
    path: &str,
    body: impl serde::Serialize,
) -> Result<T, ApiFailure> {
    let value = serde_json::to_value(body).map_err(|error| ApiFailure {
        message: format!("请求体无法编码：{error}"),
        ..ApiFailure::default()
    })?;
    send_json("PUT", path, Some(&value)).await
}

pub async fn delete<T: for<'de> serde::Deserialize<'de> + Contract>(
    path: &str,
    body: impl serde::Serialize,
) -> Result<T, ApiFailure> {
    let value = serde_json::to_value(body).map_err(|error| ApiFailure {
        message: format!("请求体无法编码：{error}"),
        ..ApiFailure::default()
    })?;
    send_json("DELETE", path, Some(&value)).await
}

/// GET a raw JSON value (for endpoints whose shape the view reads as a map,
/// such as observability blocks).
pub async fn get_value(path: &str) -> Result<serde_json::Value, ApiFailure> {
    let request = builder("GET", path, None)?;
    let response = send(request).await?;
    let status = response.status();
    if response.ok() {
        let text = response.text().await.map_err(|_| ApiFailure {
            message: "响应体无法读取。".into(),
            network: true,
            ..ApiFailure::default()
        })?;
        return serde_json::from_str(&text).map_err(|error| ApiFailure {
            status: Some(status),
            stage: Some("decode".into()),
            kind: Some("response_decode".into()),
            message: format!("响应 JSON 无法解码：{error}"),
            ..ApiFailure::default()
        });
    }
    let body = response.text().await.unwrap_or_default();
    Err(failure_from_body(status, &body, path))
}

/// POST a raw JSON value and return the raw JSON reply.
pub async fn post_value(
    path: &str,
    body: &serde_json::Value,
) -> Result<serde_json::Value, ApiFailure> {
    let request = builder("POST", path, Some(body))?;
    let response = send(request).await?;
    let status = response.status();
    if response.ok() {
        let text = response.text().await.map_err(|_| ApiFailure {
            message: "响应体无法读取。".into(),
            network: true,
            ..ApiFailure::default()
        })?;
        return serde_json::from_str(&text).map_err(|error| ApiFailure {
            status: Some(status),
            stage: Some("decode".into()),
            kind: Some("response_decode".into()),
            message: format!("响应 JSON 无法解码：{error}"),
            ..ApiFailure::default()
        });
    }
    let body = response.text().await.unwrap_or_default();
    Err(failure_from_body(status, &body, path))
}

/// PUT a raw JSON value and return the raw JSON reply.
pub async fn put_value(
    path: &str,
    body: &serde_json::Value,
) -> Result<serde_json::Value, ApiFailure> {
    let request = builder("PUT", path, Some(body))?;
    let response = send(request).await?;
    let status = response.status();
    if response.ok() {
        let text = response.text().await.map_err(|_| ApiFailure {
            message: "响应体无法读取。".into(),
            network: true,
            ..ApiFailure::default()
        })?;
        return serde_json::from_str(&text).map_err(|error| ApiFailure {
            status: Some(status),
            stage: Some("decode".into()),
            kind: Some("response_decode".into()),
            message: format!("响应 JSON 无法解码：{error}"),
            ..ApiFailure::default()
        });
    }
    let body = response.text().await.unwrap_or_default();
    Err(failure_from_body(status, &body, path))
}

/// A handle to a running snapshot stream; dropping/cancelling stops it.
pub struct StreamHandle {
    pub generation: std::rc::Rc<std::cell::Cell<u32>>,
}

impl StreamHandle {
    pub fn stop(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
    }
}

/// Subscribe to `/api/v1/observability/stream` and call `on_snapshot` for every
/// `snapshot` event. Returns a handle that stops the loop when dropped or
/// cancelled. A stream failure calls `on_state` with `"reconnecting"` and
/// retries with a bounded backoff; it never fabricates a snapshot.
pub fn stream_snapshots(
    window_secs: u64,
    on_snapshot: impl Fn(crate::models::Snapshot) + 'static,
    on_state: impl Fn(&'static str, Option<String>) + 'static,
) -> StreamHandle {
    use futures::StreamExt;
    let generation = std::rc::Rc::new(std::cell::Cell::new(0u32));
    let mine = generation.clone();
    leptos::spawn_local(async move {
        let mut attempt: u32 = 0;
        loop {
            let current = mine.get();
            if current == u32::MAX {
                return;
            }
            let url = format!("/api/v1/observability/stream?window={window_secs}");
            on_state("connecting", None);
            if let Ok(mut source) = gloo_net::eventsource::futures::EventSource::new(&url)
                && let Ok(mut subscription) = source.subscribe("snapshot")
            {
                {
                    on_state("streaming", None);
                    while let Some(item) = subscription.next().await {
                        if mine.get() != current {
                            return;
                        }
                        match item {
                            Ok((_event, message)) => {
                                if let Some(data) = message.data().as_string()
                                    && let Ok(value) =
                                        serde_json::from_str::<serde_json::Value>(&data)
                                    && let Ok(snapshot) =
                                        serde_json::from_value::<crate::models::Snapshot>(value)
                                {
                                    on_snapshot(snapshot);
                                }
                                attempt = 0;
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            if mine.get() != current {
                return;
            }
            attempt = attempt.saturating_add(1);
            let wait = (1_000u64 << attempt.min(5)).min(30_000);
            on_state(
                "reconnecting",
                Some(format!("实时流断开，{wait} ms 后重连（第 {attempt} 次）")),
            );
            sleep(Duration::from_millis(wait)).await;
            if mine.get() != current {
                return;
            }
        }
    });
    StreamHandle { generation }
}

/// The current browser time in Unix milliseconds.
pub fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

/// Whether the page is currently hidden (visibility API).
pub fn page_hidden() -> bool {
    web_sys::window()
        .and_then(|window| window.document())
        .map(|document| document.hidden())
        .unwrap_or(false)
}
