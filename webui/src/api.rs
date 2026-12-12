#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
//! Wire models and HTTP seam for the v0.1.0 management contract.
#[cfg(target_arch = "wasm32")]
use futures::FutureExt;
#[cfg(target_arch = "wasm32")]
use futures::future::select;
#[cfg(target_arch = "wasm32")]
use gloo_net::http::Request;
#[cfg(target_arch = "wasm32")]
use gloo_timers::future::sleep;
use serde::Deserialize;
#[cfg(target_arch = "wasm32")]
use std::time::Duration;
use wasm_bindgen::JsValue;

pub const REQUEST_TIMEOUT_MS: u64 = 10_000;
/// The only wire schema this client renders. Every model below carries
/// `schema_version` as a required field, and `require_schema` rejects anything
/// else before the value reaches a view.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaMismatch {
    pub found: u32,
    pub expected: u32,
}

pub trait Contract {
    fn schema_version(&self) -> u32;
}

pub fn require_schema<T: Contract>(value: &T) -> Result<(), SchemaMismatch> {
    let found = value.schema_version();
    if found == SCHEMA_VERSION {
        Ok(())
    } else {
        Err(SchemaMismatch {
            found,
            expected: SCHEMA_VERSION,
        })
    }
}

/// A schema rejection is a named client-side failure, not a network failure and
/// not a business answer: no observation is invented for it.
pub fn schema_failure(status: u16, mismatch: SchemaMismatch) -> ApiFailure {
    ApiFailure {
        status: Some(status),
        envelope: Some(Box::new(ErrorEnvelope {
            schema_version: mismatch.found,
            captured_at: String::new(),
            source_revision: String::new(),
            error: format!(
                "网关返回 schema_version {}；本客户端只接受 {}。不呈现业务数据。",
                mismatch.found, mismatch.expected
            ),
            stage: "schema_version".into(),
            kind: Some("schema_mismatch".into()),
            outcome: None,
            details: None,
        })),
        network: false,
    }
}

/// The structured part of a named failure. A revision conflict carries both
/// revisions and the gateway's current configuration here; an envelope without
/// `details` is still a named failure, just without those facts.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ErrorDetails {
    #[serde(default)]
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub current_revision: Option<String>,
    #[serde(default)]
    pub current: Option<crate::write::ConfigView>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// The one action the gateway leaves an operator for an unresolved
    /// lifecycle call (`restart_process`), carried verbatim.
    ///
    /// It is read, not acted on: this page has no way to restart the gateway,
    /// so the field is evidence for what the screen says. A client that
    /// substituted its own word here would be naming an exit the gateway never
    /// offered.
    #[serde(default)]
    pub operator_action: Option<String>,
    #[serde(default)]
    pub operator_action_note: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ErrorEnvelope {
    pub schema_version: u32,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    pub error: String,
    pub stage: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub details: Option<ErrorDetails>,
}

impl Contract for ErrorEnvelope {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiFailure {
    pub status: Option<u16>,
    /// Boxed: a failure is the rare path, and an envelope that carries the
    /// gateway's current configuration must not weigh down every `Result` that
    /// crosses the HTTP seam.
    pub envelope: Option<Box<ErrorEnvelope>>,
    pub network: bool,
}

impl ApiFailure {
    pub fn denied(&self) -> bool {
        matches!(self.status, Some(401 | 403))
    }
    pub fn outcome(&self) -> Option<&str> {
        self.envelope
            .as_ref()
            .and_then(|e| e.outcome.as_deref())
            .or_else(|| self.envelope.as_ref().and_then(|e| e.kind.as_deref()))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Component {
    pub id: String,
    pub name: String,
    pub state: String,
    pub reason: String,
    pub observed_at: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LastQuery {
    pub name: String,
    pub record_type: String,
    pub answer_count: u64,
    pub elapsed_ms: u64,
    pub success: bool,
    pub error_stage: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DnsStatus {
    pub upstreams: Vec<String>,
    pub last_query: Option<LastQuery>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NetworkStatus {
    pub interface_count: u64,
    pub up_count: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Status {
    pub schema_version: u32,
    pub version: String,
    pub captured_at: String,
    pub source_revision: String,
    pub components: Option<Vec<Component>>,
    pub network: Option<NetworkStatus>,
    pub dns: Option<DnsStatus>,
}

impl Contract for Status {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub family: String,
    pub address: String,
    pub prefixlen: u8,
    pub scope: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Interface {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub state: Option<String>,
    pub link_state: String,
    #[serde(default)]
    pub carrier: Option<bool>,
    pub mac: Option<String>,
    pub mtu: u32,
    pub addresses: Option<Vec<Address>>,
    pub observed_at: String,
    /// Conclusion-level projection of a running change. The UI renders it only
    /// when the gateway reports it; it is never inferred from `last_operation`.
    #[serde(default)]
    pub active_operation: Option<crate::write::OperationSummary>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Interfaces {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub interfaces: Vec<Interface>,
}

impl Contract for Interfaces {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Answer {
    pub address: String,
    pub ttl: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DnsAnswer {
    pub schema_version: u32,
    pub name: String,
    pub record_type: String,
    pub answers: Vec<Answer>,
    pub upstream: Option<String>,
    pub elapsed_ms: u64,
    pub captured_at: String,
    pub source_revision: String,
    pub outcome: String,
    pub error: Option<String>,
    #[serde(default)]
    pub answer_source: Option<String>,
    #[serde(default)]
    pub truncated: Option<bool>,
}

impl Contract for DnsAnswer {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Deserialize, serde::Serialize)]
struct ResolveRequest<'a> {
    name: &'a str,
    record_type: &'a str,
}

#[cfg(target_arch = "wasm32")]
pub(crate) async fn send(request: Request) -> Result<gloo_net::http::Response, ApiFailure> {
    let timed = select(
        Box::pin(request.send()),
        Box::pin(sleep(Duration::from_millis(REQUEST_TIMEOUT_MS))).boxed_local(),
    )
    .await;
    match timed {
        Either::Left((Ok(response), _)) => Ok(response),
        Either::Left((Err(_), _)) | Either::Right(_) => Err(ApiFailure {
            status: None,
            envelope: None,
            network: true,
        }),
    }
}

#[cfg(target_arch = "wasm32")]
use futures::future::Either;

#[cfg(target_arch = "wasm32")]
pub(crate) async fn json<T: for<'de> Deserialize<'de> + Contract>(
    request: Request,
) -> Result<T, ApiFailure> {
    let response = send(request).await?;
    let status = response.status();
    if response.ok() {
        let value: T = response.json().await.map_err(|_| ApiFailure {
            status: Some(status),
            envelope: None,
            network: false,
        })?;
        return match require_schema(&value) {
            Ok(()) => Ok(value),
            Err(mismatch) => Err(schema_failure(status, mismatch)),
        };
    }
    // A failure envelope of an unknown schema is not evidence of a named reason.
    let envelope = response
        .json::<ErrorEnvelope>()
        .await
        .ok()
        .filter(|envelope| require_schema(envelope).is_ok())
        .map(Box::new);
    Err(ApiFailure {
        status: Some(status),
        envelope,
        network: false,
    })
}

#[cfg(target_arch = "wasm32")]
pub async fn status(token: &str) -> Result<Status, ApiFailure> {
    json(
        Request::get("/api/v1/status")
            .header("Authorization", &format!("Bearer {token}"))
            .build()
            .unwrap(),
    )
    .await
}

#[cfg(target_arch = "wasm32")]
pub async fn interfaces(token: &str) -> Result<Interfaces, ApiFailure> {
    json(
        Request::get("/api/v1/network/interfaces")
            .header("Authorization", &format!("Bearer {token}"))
            .build()
            .unwrap(),
    )
    .await
}

#[cfg(target_arch = "wasm32")]
pub async fn resolve(token: &str, name: &str, record_type: &str) -> Result<DnsAnswer, ApiFailure> {
    json(
        Request::post("/api/v1/dns/resolve")
            .header("Authorization", &format!("Bearer {token}"))
            .json(&ResolveRequest { name, record_type })
            .unwrap(),
    )
    .await
}

pub fn format_time(value: &str) -> String {
    // Parse RFC3339 in the browser, then display its actual offset (never relative time).
    let date = js_sys::Date::new(&JsValue::from_str(value));
    if !date.get_time().is_finite() {
        return value.to_owned();
    }
    let pad = |n: u32| format!("{n:02}");
    let offset = -date.get_timezone_offset() as i32;
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.abs();
    format!(
        "{:04}-{}-{} {}:{}:{} {}{:02}:{:02}",
        date.get_full_year(),
        pad(date.get_month() + 1),
        pad(date.get_date()),
        pad(date.get_hours()),
        pad(date.get_minutes()),
        pad(date.get_seconds()),
        sign,
        offset / 60,
        offset % 60
    )
}

pub const L1_WORDS: [&str; 12] = [
    "运行中",
    "已停用",
    "降级",
    "需恢复",
    "未知",
    "未安装",
    "不支持",
    "暂不可用",
    "设计未实现",
    "尚未核查",
    "交接中",
    "等待批准",
];

pub fn valid_l1(state: &str) -> bool {
    L1_WORDS.contains(&state)
}
pub fn needs_attention(state: &str) -> bool {
    matches!(state, "降级" | "需恢复" | "暂不可用" | "未知") || !valid_l1(state)
}
pub fn has_observation<T>(captured_at: &str, revision: &str, _: &T) -> bool {
    !captured_at.is_empty() && !revision.is_empty()
}

/// A 200 response that carries no observation boundary is a failure, never data:
/// every view (status, interfaces, DNS) fails through this one named path.
pub fn missing_observation() -> ApiFailure {
    ApiFailure {
        status: Some(200),
        envelope: None,
        network: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_fixture_decodes_optional_components() {
        let value: Status = serde_json::from_str(r#"{"schema_version":1,"version":"0.1.0","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","components":null}"#).unwrap();
        assert_eq!(value.components, None);
        let missing: Status = serde_json::from_str(r#"{"schema_version":1,"version":"0.1.0","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0"}"#).unwrap();
        assert_eq!(missing.components, None);
    }

    #[test]
    fn interface_fixture_preserves_null_carrier_and_missing_l1() {
        let value: Interfaces = serde_json::from_str(r#"{"schema_version":1,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","interfaces":[{"id":"if-lo","name":"lo","kind":"loopback","link_state":"unknown","carrier":null,"mac":null,"mtu":65536,"addresses":[],"observed_at":"2026-12-08T12:00:00Z"}]}"#).unwrap();
        assert_eq!(value.interfaces[0].state, None);
        assert_eq!(value.interfaces[0].carrier, None);
        assert_eq!(value.interfaces[0].addresses, Some(vec![]));
        assert_eq!(value.interfaces[0].active_operation, None);
    }

    #[test]
    fn dns_fixture_decodes_success_and_absence_of_unprovided_slots() {
        let value: DnsAnswer = serde_json::from_str(r#"{"schema_version":1,"name":"test.invalid","record_type":"A","answers":[{"address":"192.0.2.1","ttl":0}],"upstream":null,"elapsed_ms":0,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","outcome":"noerror","error":null}"#).unwrap();
        assert_eq!(value.answers[0].ttl, 0);
        assert_eq!(value.answer_source, None);
        assert_eq!(value.truncated, None);
    }

    #[test]
    fn error_fixture_preserves_named_failure_and_metadata() {
        let value: ErrorEnvelope = serde_json::from_str(r#"{"schema_version":1,"status":"failed","stage":"dns_timeout","kind":"timeout","outcome":"timeout","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","error":"upstream timeout"}"#).unwrap();
        assert_eq!(value.outcome.as_deref(), Some("timeout"));
        assert_eq!(value.captured_at, "2026-12-08T12:00:00Z");
    }

    #[test]
    fn l1_vocabulary_is_closed_and_unknown_is_attention() {
        let mut actual = L1_WORDS;
        actual.sort_unstable();
        let mut expected = [
            "运行中",
            "已停用",
            "降级",
            "需恢复",
            "未知",
            "未安装",
            "不支持",
            "暂不可用",
            "设计未实现",
            "尚未核查",
            "交接中",
            "等待批准",
        ];
        expected.sort_unstable();
        assert_eq!(actual, expected);
        for word in L1_WORDS {
            assert!(valid_l1(word), "{word}");
        }
        for word in ["up", "正常", "已恢复需确认", "不适用", "未观察"] {
            assert!(!valid_l1(word), "{word}");
            assert!(needs_attention(word), "{word}");
        }
        assert!(needs_attention("未知"));
        assert!(!needs_attention("运行中"));
    }

    #[test]
    fn every_model_rejects_a_missing_schema_version() {
        assert!(serde_json::from_str::<Status>(r#"{"version":"0.1.0","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0"}"#).is_err());
        assert!(serde_json::from_str::<Interfaces>(r#"{"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","interfaces":[]}"#).is_err());
        assert!(serde_json::from_str::<DnsAnswer>(r#"{"name":"test.invalid","record_type":"A","answers":[],"upstream":null,"elapsed_ms":0,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","outcome":"noerror","error":null}"#).is_err());
        assert!(serde_json::from_str::<ErrorEnvelope>(r#"{"status":"failed","stage":"authentication","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","error":"denied"}"#).is_err());
    }

    #[test]
    fn every_model_rejects_a_foreign_schema_version() {
        let status: Status = serde_json::from_str(r#"{"schema_version":2,"version":"0.1.0","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0"}"#).unwrap();
        let interfaces: Interfaces = serde_json::from_str(r#"{"schema_version":0,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","interfaces":[]}"#).unwrap();
        let dns: DnsAnswer = serde_json::from_str(r#"{"schema_version":2,"name":"test.invalid","record_type":"A","answers":[],"upstream":null,"elapsed_ms":0,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","outcome":"noerror","error":null}"#).unwrap();
        let envelope: ErrorEnvelope = serde_json::from_str(r#"{"schema_version":2,"status":"failed","stage":"authentication","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","error":"denied"}"#).unwrap();
        for mismatch in [
            require_schema(&status),
            require_schema(&interfaces),
            require_schema(&dns),
            require_schema(&envelope),
        ] {
            assert_eq!(
                mismatch,
                Err(SchemaMismatch {
                    found: mismatch.clone().unwrap_err().found,
                    expected: SCHEMA_VERSION
                })
            );
            assert_ne!(mismatch.unwrap_err().found, SCHEMA_VERSION);
        }
    }

    #[test]
    fn current_schema_version_is_accepted_for_every_model() {
        let status: Status = serde_json::from_str(r#"{"schema_version":1,"version":"0.1.0","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0"}"#).unwrap();
        let interfaces: Interfaces = serde_json::from_str(r#"{"schema_version":1,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","interfaces":[]}"#).unwrap();
        let dns: DnsAnswer = serde_json::from_str(r#"{"schema_version":1,"name":"test.invalid","record_type":"A","answers":[],"upstream":null,"elapsed_ms":0,"captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","outcome":"noerror","error":null}"#).unwrap();
        let envelope: ErrorEnvelope = serde_json::from_str(r#"{"schema_version":1,"status":"failed","stage":"authentication","captured_at":"2026-12-08T12:00:00Z","source_revision":"loimi-0.1.0","error":"denied"}"#).unwrap();
        assert_eq!(require_schema(&status), Ok(()));
        assert_eq!(require_schema(&interfaces), Ok(()));
        assert_eq!(require_schema(&dns), Ok(()));
        assert_eq!(require_schema(&envelope), Ok(()));
    }

    #[test]
    fn backend_error_envelope_without_observation_still_validates_schema() {
        // `loimi serve` emits the CLI-shaped failure envelope: schema_version, status,
        // stage and error only. It must still reach the schema gate instead of
        // silently degrading to "no named reason".
        let envelope: ErrorEnvelope = serde_json::from_str(r#"{"schema_version":1,"status":"failed","stage":"authentication","error":"valid Bearer token required"}"#).unwrap();
        assert_eq!(require_schema(&envelope), Ok(()));
        assert_eq!(envelope.stage, "authentication");
        assert_eq!(envelope.error, "valid Bearer token required");
        let foreign: ErrorEnvelope = serde_json::from_str(r#"{"schema_version":2,"status":"failed","stage":"authentication","error":"valid Bearer token required"}"#).unwrap();
        assert_eq!(
            require_schema(&foreign),
            Err(SchemaMismatch {
                found: 2,
                expected: SCHEMA_VERSION
            })
        );
    }

    #[test]
    fn schema_failure_names_both_versions_without_inventing_an_observation() {
        let failure = schema_failure(
            200,
            SchemaMismatch {
                found: 2,
                expected: SCHEMA_VERSION,
            },
        );
        assert_eq!(failure.status, Some(200));
        assert!(!failure.network);
        let envelope = failure.envelope.expect("named envelope");
        assert_eq!(envelope.stage, "schema_version");
        assert_eq!(envelope.kind.as_deref(), Some("schema_mismatch"));
        assert_eq!(envelope.schema_version, 2);
        assert!(envelope.error.contains('2') && envelope.error.contains('1'));
        assert!(envelope.captured_at.is_empty() && envelope.source_revision.is_empty());
    }

    #[test]
    fn dns_answer_without_observation_cannot_be_presented() {
        let value: DnsAnswer = serde_json::from_str(r#"{"schema_version":1,"name":"test.invalid","record_type":"A","answers":[{"address":"192.0.2.1","ttl":0}],"upstream":null,"elapsed_ms":0,"captured_at":"","source_revision":"","outcome":"noerror","error":null}"#).unwrap();
        assert!(!has_observation(
            &value.captured_at,
            &value.source_revision,
            &value
        ));
        let failure = missing_observation();
        assert_eq!(failure.status, Some(200));
        assert!(!failure.network);
        assert!(failure.envelope.is_none());
    }

    #[test]
    fn missing_observation_blocks_business_data() {
        assert!(!has_observation("", "loimi-0.1.0", &()));
        assert!(!has_observation("2026-12-08T12:00:00Z", "", &()));
        assert!(has_observation("2026-12-08T12:00:00Z", "loimi-0.1.0", &()));
    }
}
