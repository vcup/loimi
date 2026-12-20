use super::Contract;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WirePoint {
    #[serde(default)]
    pub t_ms: i64,
    #[serde(default)]
    pub captured_at: Option<String>,
    #[serde(default)]
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// A declared gap in the sampled window. `missing` is the number of missed
/// samples the gateway counted for the interval (a u64 on the wire); the view
/// never invents a missing count when it is absent.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WireGap {
    pub start_ms: i64,
    pub end_ms: i64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub missing: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MetricDecl {
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub unobserved: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// `GET /api/v1/observability/series`. `unobserved` has two wire shapes: an
/// array of `{field, reason}` when the sampler ran, and a single
/// `{field: "sampler", reason: "sampler_not_started"}` object when it did not.
/// Keeping it as raw JSON lets both decode; `unobserved_fields()` normalises
/// them without inventing an entry for a sampler that is simply idle.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SeriesResponse {
    pub schema_version: u32,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    #[serde(default)]
    pub window_secs: Option<u64>,
    #[serde(default)]
    pub sample_interval_ms: Option<u64>,
    #[serde(default)]
    pub retention_secs: Option<u64>,
    #[serde(default)]
    pub points: Vec<WirePoint>,
    #[serde(default)]
    pub gaps: Vec<WireGap>,
    #[serde(default)]
    pub metrics: Vec<MetricDecl>,
    #[serde(default)]
    pub evidence: Option<String>,
    #[serde(default)]
    pub errors: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub unobserved: serde_json::Value,
}

impl SeriesResponse {
    /// Normalise `unobserved` (array or single object) into `(field, reason)`.
    /// An empty value is an empty list; the sampler object becomes one entry.
    pub fn unobserved_fields(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        match &self.unobserved {
            serde_json::Value::Array(items) => {
                for item in items {
                    let field = item
                        .get("field")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    let reason = item
                        .get("reason")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unobserved");
                    if !field.is_empty() {
                        out.push((field.to_string(), reason.to_string()));
                    }
                }
            }
            serde_json::Value::Object(_) => {
                let field = self
                    .unobserved
                    .get("field")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                let reason = self
                    .unobserved
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unobserved");
                if !field.is_empty() {
                    out.push((field.to_string(), reason.to_string()));
                }
            }
            _ => {}
        }
        out
    }

    /// Whether the sampler itself has not started (so points are absent, not
    /// zero).
    pub fn sampler_not_started(&self) -> bool {
        self.unobserved_fields()
            .iter()
            .any(|(field, _)| field == "sampler")
    }
}

impl Contract for SeriesResponse {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OverviewResponse {
    pub schema_version: u32,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    #[serde(default)]
    pub blocks: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub history: Option<serde_json::Value>,
}

impl Contract for OverviewResponse {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Rule {
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default)]
    pub table_id: Option<i64>,
    #[serde(default)]
    pub table_name: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub src: Option<String>,
    #[serde(default)]
    pub dst: Option<String>,
    #[serde(default)]
    pub iif: Option<String>,
    #[serde(default)]
    pub oif: Option<String>,
    #[serde(default)]
    pub fwmark: Option<String>,
    #[serde(default)]
    pub fwmask: Option<String>,
    #[serde(default)]
    pub goto: Option<i64>,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub flags: Vec<String>,
}

/// One routing table as `/api/v1/observability/routes` emits it: `family`,
/// `table` (display name), `table_id` (numeric), `table_name` (kernel name, may
/// be absent) and `routes`. `id`/`name` are accepted as aliases for older
/// fixtures; the backend never sends them.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RouteTable {
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub table: Option<String>,
    #[serde(default)]
    pub table_id: Option<i64>,
    #[serde(default)]
    pub table_name: Option<String>,
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub routes: Vec<serde_json::Value>,
    #[serde(default)]
    pub unobserved: Option<bool>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl RouteTable {
    /// The display name: `table` (already resolved by the gateway), then
    /// `table_name`, then `name`, then the numeric id.
    pub fn display_name(&self) -> String {
        self.table
            .clone()
            .or_else(|| self.table_name.clone())
            .or_else(|| self.name.clone())
            .or_else(|| self.table_id.or(self.id).map(|id| id.to_string()))
            .unwrap_or_else(|| "未观察".into())
    }

    pub fn numeric_id(&self) -> Option<i64> {
        self.table_id.or(self.id)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct RoutesResponse {
    pub schema_version: u32,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub unobserved: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub tables: Vec<RouteTable>,
    #[serde(default)]
    pub lookup: Option<serde_json::Value>,
}

impl Contract for RoutesResponse {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Snapshot {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub sequence: Option<u64>,
    #[serde(default)]
    pub captured_at: Option<String>,
    #[serde(default)]
    pub age_ms: Option<u64>,
    #[serde(default)]
    pub stale: Option<bool>,
    #[serde(default)]
    pub values: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub unobserved: Vec<serde_json::Value>,
    #[serde(default)]
    pub dropped_events: Option<u64>,
    #[serde(default)]
    pub source_degraded: Option<serde_json::Value>,
}
