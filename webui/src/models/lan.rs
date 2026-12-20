use super::Contract;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LeaseSummary {
    pub capacity: u64,
    pub offered: u64,
    pub bound: u64,
    pub quarantined: u64,
    pub free: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct DhcpCounters {
    pub discover: u64,
    pub request: u64,
    pub decline: u64,
    pub release: u64,
    pub offers: u64,
    pub acks: u64,
    pub naks: u64,
    pub other_server: u64,
    pub malformed: u64,
    pub lease_errors: u64,
    pub quarantined: u64,
    pub silent: u64,
}

/// DNS forwarder counters. The first five are the v0.7.0 surface; the backend
/// also emits cache and upstream-attempt counters, kept optional so a fixture
/// that omits them still decodes and the view can label them 未观察 instead of
/// inventing zeros.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct DnsCounters {
    pub forwarded: u64,
    pub servfail: u64,
    pub rejected: u64,
    pub tcp_fallback: u64,
    pub timeout: u64,
    #[serde(default)]
    pub authoritative: Option<u64>,
    #[serde(default)]
    pub cache_hits: Option<u64>,
    #[serde(default)]
    pub cache_misses: Option<u64>,
    #[serde(default)]
    pub cache_entries: Option<u64>,
    #[serde(default)]
    pub cache_capacity: Option<u64>,
    #[serde(default)]
    pub upstream_attempts: Option<u64>,
    #[serde(default)]
    pub upstream_failures: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NatStatus {
    pub state: String,
    #[serde(default)]
    pub forwarding: Option<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub owned: bool,
    #[serde(default)]
    pub forwarding_owner: Option<String>,
    #[serde(default)]
    pub source_validation: String,
    #[serde(default)]
    pub source_validation_interfaces: Vec<String>,
    #[serde(default)]
    pub source_validation_strict: bool,
    #[serde(default)]
    pub source_validation_reason: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct LanPlanView {
    pub interface: String,
    #[serde(default)]
    pub gateway: String,
    #[serde(default)]
    pub prefixlen: u8,
    #[serde(default)]
    pub lan_cidr: String,
    #[serde(default)]
    pub pool_start: String,
    #[serde(default)]
    pub pool_end: String,
    #[serde(default)]
    pub pool_capacity: u64,
    #[serde(default)]
    pub lease_seconds: u64,
    #[serde(default)]
    pub offer_seconds: u64,
    #[serde(default)]
    pub dns_listen: String,
    #[serde(default)]
    pub dns_upstreams: Vec<String>,
    #[serde(default)]
    pub masquerade: bool,
    #[serde(default)]
    pub tcx_order: String,
    #[serde(default)]
    pub lease_path: String,
    #[serde(default)]
    pub forwarding_state_path: String,
    #[serde(default)]
    pub source_validation: String,
    #[serde(default)]
    pub source_validation_resolved: String,
    #[serde(default)]
    pub wan_interfaces: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LanStatus {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub state: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub plan: Option<LanPlanView>,
    #[serde(default)]
    pub nat: Option<NatStatus>,
    #[serde(default)]
    pub dhcp: Option<DhcpCounters>,
    #[serde(default)]
    pub dns: Option<DnsCounters>,
    #[serde(default)]
    pub leases: Option<LeaseSummary>,
    #[serde(default)]
    pub restored: Option<u64>,
    #[serde(default)]
    pub book_opened: Option<bool>,
}

impl Contract for LanStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LanConfig {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub enabled: bool,
    pub state: String,
    #[serde(default)]
    pub plan: Option<LanPlanView>,
}

impl Contract for LanConfig {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Lease {
    pub client: String,
    pub address: String,
    pub state: String,
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub seconds_remaining: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LanLeases {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub enabled: bool,
    pub opened: bool,
    pub summary: LeaseSummary,
    #[serde(default)]
    pub leases: Vec<Lease>,
}

impl Contract for LanLeases {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TcxOrder {
    pub schema_version: u32,
    pub tcx_order: String,
}

impl Contract for TcxOrder {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TcxChainEntry {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub position: Option<u32>,
    #[serde(default)]
    pub priority: Option<i64>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// One live TCX chain as `/api/v1/lan/tcx-chains` reports it: the interface,
/// hook direction, chain revision and the entries in kernel order.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TcxChain {
    #[serde(default)]
    pub interface: String,
    #[serde(default)]
    pub direction: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub entries: Vec<TcxEntry>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TcxEntry {
    #[serde(default)]
    pub program_id: u64,
    #[serde(default)]
    pub link_id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub owned: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TcxChains {
    pub schema_version: u32,
    #[serde(default)]
    pub chains: Vec<TcxChain>,
    #[serde(default)]
    pub unobserved: Option<bool>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl Contract for TcxChains {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// L1 words the LAN service can produce; anything else is shown as 未知.
pub const LAN_STATES: [&str; 3] = ["运行中", "已停用", "需恢复"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcx_chains_decode_the_backend_group_shape() {
        let json = r#"{"schema_version":1,"chains":[{"interface":"wan0","direction":"ingress","revision":"17","entries":[{"program_id":1,"link_id":101,"name":"ownct","owned":true},{"program_id":2,"link_id":102,"name":"external","owned":false}]}]}"#;
        let chains: TcxChains = serde_json::from_str(json).unwrap();
        assert_eq!(chains.chains.len(), 1);
        let chain = &chains.chains[0];
        assert_eq!(
            (
                chain.interface.as_str(),
                chain.direction.as_str(),
                chain.revision.as_str()
            ),
            ("wan0", "ingress", "17")
        );
        assert!(chain.entries[0].owned);
        assert_eq!(chain.entries[1].program_id, 2);
    }

    #[test]
    fn empty_tcx_chains_decode() {
        let chains: TcxChains =
            serde_json::from_str(r#"{"schema_version":1,"chains":[]}"#).unwrap();
        assert!(chains.chains.is_empty());
    }
}
