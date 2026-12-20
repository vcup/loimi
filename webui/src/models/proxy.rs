use super::Contract;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Traffic {
    #[serde(default)]
    pub upload_bytes: u64,
    #[serde(default)]
    pub download_bytes: u64,
    #[serde(default)]
    pub tcp_sessions_total: Option<u64>,
    #[serde(default)]
    pub udp_sessions_total: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Decision {
    pub sequence: u64,
    #[serde(default)]
    pub network: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub domain_source: String,
    #[serde(default)]
    pub attempts: u64,
    #[serde(default)]
    pub borrowed_dns_health: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct EndpointCache {
    #[serde(default)]
    pub hits: u64,
    #[serde(default)]
    pub misses: u64,
    #[serde(default)]
    pub expired: u64,
    #[serde(default)]
    pub invalidated: u64,
}

/// One subscription feed as the runtime reports it. The nested slots are the
/// gateway's own objects: `last_refresh` is a RefreshOutcome, `content_revision`
/// and `fetched_at` are numbers, `account`/`profile`/`dns_declared` are objects
/// or null. Keeping them as raw JSON preserves whatever the gateway sent and
/// lets the view label an absent slot 未观察 instead of decoding-failing.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct FeedStatus {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub refresh_attempts: Option<u64>,
    #[serde(default)]
    pub last_refresh: Option<serde_json::Value>,
    #[serde(default)]
    pub content_revision: Option<u64>,
    #[serde(default)]
    pub persisted_revision: Option<u64>,
    #[serde(default)]
    pub interval_secs: Option<u64>,
    #[serde(default)]
    pub account_blocked: Option<bool>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_http_status: Option<u64>,
    #[serde(default)]
    pub nodes: Option<u64>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub cached: Option<bool>,
    #[serde(default)]
    pub fetched_at: Option<u64>,
    #[serde(default)]
    pub account: Option<serde_json::Value>,
    #[serde(default)]
    pub profile: Option<serde_json::Value>,
    #[serde(default)]
    pub dns_authorized: Option<bool>,
    #[serde(default)]
    pub node_dns_authorized: Option<bool>,
    #[serde(default)]
    pub dns_declared: Option<serde_json::Value>,
}

/// One refresh attempt as the gateway recorded it. Each slot is optional
/// because a failed refresh may have parsed nothing; `published` is always
/// stated by the gateway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshOutcome {
    pub parsed_nodes: Option<u64>,
    pub rejected_nodes: Option<u64>,
    pub candidate_nodes: Option<u64>,
    pub published: bool,
    pub persisted: Option<bool>,
}

impl FeedStatus {
    /// The refresh outcome when the gateway reported one; `None` when no
    /// refresh was attempted.
    pub fn refresh_outcome(&self) -> Option<RefreshOutcome> {
        let value = self.last_refresh.as_ref()?;
        Some(RefreshOutcome {
            parsed_nodes: value
                .get("parsed_nodes")
                .and_then(serde_json::Value::as_u64),
            rejected_nodes: value
                .get("rejected_nodes")
                .and_then(serde_json::Value::as_u64),
            candidate_nodes: value
                .get("candidate_nodes")
                .and_then(serde_json::Value::as_u64),
            published: value
                .get("published")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            persisted: value.get("persisted").and_then(serde_json::Value::as_bool),
        })
    }

    /// A unix-seconds timestamp as an RFC3339 string for the shared time
    /// helpers, or `None` when the gateway reported no fetch time.
    pub fn fetched_at_rfc3339(&self) -> Option<String> {
        let seconds = self.fetched_at?;
        Some(unix_to_rfc3339(seconds as i64))
    }

    /// The feed's node count, or `None` when the gateway did not report one.
    pub fn node_count(&self) -> Option<u64> {
        self.nodes
    }
}

/// Convert Unix seconds to an RFC3339 UTC string (no external time crate in the
/// webui). A negative or absurd value is returned as the epoch so the UI shows a
/// clearly wrong timestamp rather than a plausible invented one.
pub fn unix_to_rfc3339(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        (rest % 3600) / 60,
        rest % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2), m as u32, d as u32)
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ProxyStatus {
    pub schema_version: u32,
    pub running: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub nodes: u64,
    #[serde(default)]
    pub tcp_sessions: u64,
    #[serde(default)]
    pub udp_sessions: u64,
    #[serde(default)]
    pub traffic: Option<Traffic>,
    #[serde(default)]
    pub last_tcp_end: Option<serde_json::Value>,
    #[serde(default)]
    pub last_dial_failure: Option<serde_json::Value>,
    #[serde(default)]
    pub last_chain_failure: Option<serde_json::Value>,
    #[serde(default)]
    pub probe_success: Option<u64>,
    #[serde(default)]
    pub probe_failure: Option<u64>,
    #[serde(default)]
    pub no_alive: Option<u64>,
    #[serde(default)]
    pub dns_health_timeouts: Option<u64>,
    #[serde(default)]
    pub borrowed_dns_routes: Option<u64>,
    #[serde(default)]
    pub subscriptions: Vec<FeedStatus>,
    #[serde(default)]
    pub recent_decisions: Vec<Decision>,
    #[serde(default)]
    pub decisions_evicted: Option<u64>,
    #[serde(default)]
    pub endpoint_cache: Option<EndpointCache>,
    #[serde(default)]
    pub udp_message_too_large: Option<u64>,
    #[serde(default)]
    pub udp_empty_unsupported: Option<u64>,
    #[serde(default)]
    pub udp_direct_refused: Option<u64>,
    #[serde(default)]
    pub udp_relay_refused: Option<u64>,
    #[serde(default)]
    pub tcx_order: Option<String>,
    #[serde(default)]
    pub unavailable: Option<ProxyUnavailable>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ProxyUnavailable {
    pub reason: String,
    pub error: String,
}

impl Contract for ProxyStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// The group expansion summary as the runtime reports it: four counts
/// (explicit entries, expanded entries, duplicates, final member count) and the
/// kind of the first member. The names themselves are on `GroupRow.members`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct GroupExpansion {
    #[serde(default)]
    pub explicit: u64,
    #[serde(default)]
    pub expanded: u64,
    #[serde(default)]
    pub duplicates: u64,
    #[serde(default)]
    pub members: u64,
    #[serde(default)]
    pub default_kind: Option<String>,
}

/// One group row. `revision` is the runtime revision number, `override` is
/// whether a saved pick exists for the current selection and `invalid` whether
/// the saved pick no longer names a member (both booleans on the wire).
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct GroupRow {
    #[serde(default)]
    pub expansion: Option<GroupExpansion>,
    #[serde(default)]
    pub revision: Option<u64>,
    #[serde(default)]
    pub subscription: Option<String>,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub selected: Option<String>,
    #[serde(default, rename = "override")]
    pub override_selected: Option<bool>,
    #[serde(default)]
    pub invalid: Option<bool>,
}

impl GroupRow {
    /// The revision string a select request must echo. The wire revision is a
    /// number; a missing one is surfaced as `None` so the view refuses to
    /// submit instead of sending "0".
    pub fn expected_revision(&self) -> Option<String> {
        self.revision.map(|revision| revision.to_string())
    }

    /// Whether a saved override exists and whether it has gone invalid.
    pub fn override_state(&self) -> (&'static str, bool) {
        match (
            self.override_selected.unwrap_or(false),
            self.invalid.unwrap_or(false),
        ) {
            (_, true) => ("已失效", true),
            (true, false) => ("手动覆盖", false),
            (false, false) => ("自动选择", false),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ProxyGroups {
    pub schema_version: u32,
    #[serde(default)]
    pub groups: Vec<GroupRow>,
}

impl Contract for ProxyGroups {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SubscriptionList {
    pub schema_version: u32,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub subscriptions: Vec<String>,
}

impl Contract for SubscriptionList {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// `POST /api/v1/proxy/check` answers `{network, ok}` with no schema_version;
/// failures use the unified error envelope. `name` is echoed back by the view
/// from the request, not by the wire.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CheckResult {
    #[serde(default)]
    pub network: Option<String>,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    #[serde(default)]
    pub detail: Option<String>,
}

/// `POST /api/v1/proxy/groups/select`: the gateway's `ProxySelect` reads
/// `expected_revision` as a number and `deny_unknown_fields`.
#[derive(Clone, Debug, Serialize)]
pub struct GroupSelectRequest<'a> {
    pub expected_revision: u64,
    pub subscription: &'a str,
    pub group: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<&'a str>,
}

/// `POST /api/v1/proxy/subscriptions/put`: `expected_revision` is the
/// subscription list revision string (`SubscriptionList.revision`).
#[derive(Clone, Debug, Serialize)]
pub struct SubscriptionPutRequest<'a> {
    pub name: &'a str,
    pub expected_revision: &'a str,
    pub fragment: &'a str,
}

#[derive(Clone, Debug, Serialize)]
pub struct SubscriptionDeleteRequest<'a> {
    pub name: &'a str,
    pub expected_revision: &'a str,
}

#[derive(Clone, Debug, Serialize)]
pub struct CheckRequest<'a> {
    pub network: &'a str,
    pub name: &'a str,
}

#[derive(Clone, Debug, Serialize)]
pub struct RefreshRequest<'a> {
    pub name: &'a str,
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_status_decodes_the_backend_object_shape() {
        let json = r#"{"name":"sub-a","refresh_attempts":3,"last_refresh":{"parsed_nodes":12,"rejected_nodes":1,"candidate_nodes":12,"published":true,"persisted":true},"content_revision":4,"persisted_revision":4,"interval_secs":3600,"account_blocked":false,"last_error":null,"last_http_status":null,"nodes":12,"state":"fresh","cached":false,"fetched_at":1797595200,"account":{"remaining_bytes":1250000000,"expired":false},"profile":{"sections":2,"proxy_groups":1,"rules":4,"unavailable_process_rules":0,"proxy_providers":0,"rule_providers":0,"dns":true},"dns_authorized":true,"node_dns_authorized":false,"dns_declared":{"hosts":1,"policies":2,"nameservers":1,"fallback":0,"bootstrap":0,"proxy":1,"direct":1,"enabled":true,"ipv6":false,"use_hosts":true,"use_system_hosts":null,"unsupported":0}}"#;
        let feed: FeedStatus = serde_json::from_str(json).unwrap();
        assert_eq!(feed.name, "sub-a");
        assert_eq!(feed.content_revision, Some(4));
        assert_eq!(feed.fetched_at, Some(1_797_595_200));
        assert_eq!(feed.node_count(), Some(12));
        let outcome = feed.refresh_outcome().unwrap();
        assert_eq!(
            (
                outcome.parsed_nodes,
                outcome.rejected_nodes,
                outcome.candidate_nodes,
                outcome.published,
                outcome.persisted
            ),
            (Some(12), Some(1), Some(12), true, Some(true))
        );
        assert_eq!(
            feed.fetched_at_rfc3339().as_deref(),
            Some("2026-12-18T12:00:00Z")
        );
    }

    #[test]
    fn a_feed_without_a_refresh_reports_none() {
        let feed: FeedStatus =
            serde_json::from_str(r#"{"name":"sub-b","last_refresh":null,"fetched_at":null}"#)
                .unwrap();
        assert!(feed.refresh_outcome().is_none());
        assert!(feed.fetched_at_rfc3339().is_none());
        assert!(feed.node_count().is_none());
    }

    #[test]
    fn group_rows_decode_numeric_revision_and_boolean_override() {
        let json = r#"{"expansion":{"explicit":1,"expanded":2,"duplicates":0,"members":2,"default_kind":"node"},"revision":7,"subscription":"sub","group":"auto","members":["a","b"],"selected":"a","override":true,"invalid":false}"#;
        let row: GroupRow = serde_json::from_str(json).unwrap();
        assert_eq!(row.expected_revision().as_deref(), Some("7"));
        assert_eq!(row.override_state(), ("手动覆盖", false));
        let expansion = row.expansion.unwrap();
        assert_eq!(
            (
                expansion.explicit,
                expansion.expanded,
                expansion.duplicates,
                expansion.members
            ),
            (1, 2, 0, 2)
        );
        assert_eq!(expansion.default_kind.as_deref(), Some("node"));
        let invalid: GroupRow =
            serde_json::from_str(r#"{"revision":7,"group":"auto","override":true,"invalid":true}"#)
                .unwrap();
        assert_eq!(invalid.override_state(), ("已失效", true));
        let automatic: GroupRow = serde_json::from_str(
            r#"{"revision":7,"group":"auto","override":false,"invalid":false}"#,
        )
        .unwrap();
        assert_eq!(automatic.override_state(), ("自动选择", false));
        let missing: GroupRow = serde_json::from_str(r#"{"group":"auto"}"#).unwrap();
        assert!(missing.expected_revision().is_none());
    }

    #[test]
    fn check_result_decodes_without_a_schema_version() {
        let result: CheckResult = serde_json::from_str(r#"{"network":"tcp","ok":true}"#).unwrap();
        assert_eq!(result.network.as_deref(), Some("tcp"));
        assert_eq!(result.ok, Some(true));
        assert!(result.elapsed_ms.is_none());
    }

    #[test]
    fn group_select_request_serialises_a_numeric_revision() {
        let request = GroupSelectRequest {
            expected_revision: 7,
            subscription: "sub",
            group: "auto",
            member: Some("a"),
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["expected_revision"], 7);
        assert_eq!(value["member"], "a");
        let request = GroupSelectRequest {
            expected_revision: 7,
            subscription: "sub",
            group: "auto",
            member: None,
        };
        let value = serde_json::to_value(&request).unwrap();
        assert!(value.get("member").is_none());
    }

    #[test]
    fn unix_seconds_convert_to_utc_rfc3339() {
        assert_eq!(unix_to_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(unix_to_rfc3339(1_797_595_200), "2026-12-18T12:00:00Z");
        assert_eq!(unix_to_rfc3339(-5), "1970-01-01T00:00:00Z");
    }
}
