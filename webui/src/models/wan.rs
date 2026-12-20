use super::Contract;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct WanConfig {
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub ipv6: Option<bool>,
    #[serde(default)]
    pub peer: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub gateway: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Uplink {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub priority: i64,
    #[serde(default)]
    pub weight: i64,
    #[serde(default)]
    pub prefer_clients: Vec<String>,
    #[serde(default)]
    pub dns_upstreams: Vec<String>,
    #[serde(default)]
    pub probe: Option<String>,
    #[serde(default)]
    pub failures: Option<u64>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub peer: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct UplinkStatus {
    pub id: String,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WanInterfaceObservation {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub link_state: Option<String>,
    #[serde(default)]
    pub carrier: Option<bool>,
    #[serde(default)]
    pub addresses: Vec<String>,
    #[serde(default)]
    pub gateway: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WanObservation {
    #[serde(default)]
    pub address_match: Option<bool>,
    #[serde(default)]
    pub gateway_match: Option<bool>,
    #[serde(default)]
    pub foreign_defaults: Option<u64>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub captured_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WanApplyState {
    #[serde(default)]
    pub status: Option<String>,
    /// The online-apply control numbers its operation (u64 on the wire); a
    /// string form is accepted so an older fixture still decodes. Never
    /// synthesised when absent.
    #[serde(default, deserialize_with = "number_or_string")]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

fn number_or_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::Number(number)) => Some(number.to_string()),
        Some(serde_json::Value::String(text)) => Some(text),
        _ => None,
    })
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WanStatus {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    #[serde(default)]
    pub config: Option<WanConfig>,
    #[serde(default)]
    pub active: Option<WanConfig>,
    #[serde(default)]
    pub uplinks: Vec<Uplink>,
    #[serde(default)]
    pub active_uplinks: Vec<Uplink>,
    #[serde(default)]
    pub uplink_status: Vec<UplinkStatus>,
    #[serde(default)]
    pub active_uplink: Option<String>,
    #[serde(default)]
    pub active_uplink_ids: Vec<String>,
    #[serde(default)]
    pub restart_required: bool,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub offline: Option<bool>,
    #[serde(default)]
    pub interface: Option<WanInterfaceObservation>,
    #[serde(default)]
    pub observation: Option<WanObservation>,
    #[serde(default)]
    pub wan_apply: Option<WanApplyState>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Contract for WanStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct WanApplyRequest<'a> {
    pub expected: &'a str,
    pub config: &'a WanConfig,
}

#[derive(Clone, Debug, Serialize)]
pub struct WanUplinksRequest<'a> {
    pub expected_uplinks: &'a str,
    pub uplinks: &'a [Uplink],
}
