use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MaintenanceWindow {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub cost_cents: u32,
    #[serde(default)]
    pub requested_at: u64,
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub history: Option<Vec<serde_json::Value>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MaintenanceStatus {
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub windows: Vec<MaintenanceWindow>,
    #[serde(default)]
    pub timeout_seconds: Option<u64>,
    #[serde(default)]
    pub per_line_hourly_limit: Option<u64>,
    #[serde(default)]
    pub hourly_budget_cents: Option<u64>,
}

impl MaintenanceStatus {
    pub fn version(&self) -> u32 {
        self.schema_version.unwrap_or(1)
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct MaintenanceRequest<'a> {
    pub op: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_cents: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorized: Option<bool>,
}
