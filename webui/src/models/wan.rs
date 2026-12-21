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
    /// Physical Ethernet device used by the managed PPPoE session. The API
    /// returns it on readback; it is `None` outside PPPoE.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// ISP account for the managed PPPoE session, also returned on readback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Write-only PPPoE secret. The API never returns it; a blank value on
    /// write means "keep the saved password".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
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
    pub priority: i64,
    #[serde(default)]
    pub weight: i64,
    #[serde(default)]
    pub prefer_clients: Vec<String>,
    #[serde(default)]
    pub dns_upstreams: Vec<String>,
    /// Probe settings are opaque here; the WAN view reads the raw JSON.
    #[serde(default)]
    pub probe: Option<serde_json::Value>,
    /// The real wire shape nests the WAN block under `wan`; reusing
    /// [`WanConfig`] keeps its credential and skip-serialising rules in one
    /// place.
    #[serde(default)]
    pub wan: WanConfig,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pppoe_readback_keeps_device_and_username_but_never_a_password() {
        let json = r#"{"schema_version":1,"captured_at":"2026-12-18T18:00:00Z","source_revision":"loimi-0.8.0","config":{"interface":"ppp0","mode":"pppoe","ipv6":false,"device":"eth1","username":"account@isp","address":null,"gateway":null},"active":null,"uplinks":[],"active_uplinks":[]}"#;
        let status: WanStatus = serde_json::from_str(json).unwrap();
        let wan = status.config.unwrap();
        assert_eq!(wan.device.as_deref(), Some("eth1"));
        assert_eq!(wan.username.as_deref(), Some("account@isp"));
        assert!(wan.password.is_none());
        // Serialising the decoded readback keeps the write-only slot absent so
        // it can be posted back as `expected`/`config` without inventing one.
        let value = serde_json::to_value(&wan).unwrap();
        assert_eq!(value["device"], "eth1");
        assert_eq!(value["username"], "account@isp");
        assert!(value.get("password").is_none(), "{value}");
    }

    #[test]
    fn pppoe_request_serialises_a_typed_password_only_when_given() {
        let mut wan = WanConfig {
            interface: "ppp0".into(),
            mode: "pppoe".into(),
            device: Some("eth1".into()),
            username: Some("account@isp".into()),
            ..WanConfig::default()
        };
        let value = serde_json::to_value(&wan).unwrap();
        assert!(value.get("password").is_none(), "{value}");
        wan.password = Some("typed-secret".into());
        let value = serde_json::to_value(&wan).unwrap();
        assert_eq!(value["password"], "typed-secret");
    }

    #[test]
    fn uplink_readback_carries_credentials_without_the_password() {
        // The wire nests the WAN block under `wan` (core `Uplink`). Readback
        // carries device and username; the password is never returned.
        let json = r#"{"id":"backup","priority":20,"wan":{"interface":"wan1","mode":"pppoe","ipv6":false,"device":"eth2","username":"line@isp","address":null,"gateway":null}}"#;
        let uplink: Uplink = serde_json::from_str(json).unwrap();
        assert_eq!(uplink.wan.device.as_deref(), Some("eth2"));
        assert_eq!(uplink.wan.username.as_deref(), Some("line@isp"));
        assert!(uplink.wan.password.is_none());
        let value = serde_json::to_value(&uplink).unwrap();
        assert!(value["wan"].get("password").is_none(), "{value}");
    }
}
