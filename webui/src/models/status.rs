use super::Contract;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Component {
    pub id: String,
    pub name: String,
    pub state: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub observed_at: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LastQuery {
    pub name: String,
    pub record_type: String,
    pub answer_count: u64,
    pub elapsed_ms: u64,
    pub success: bool,
    #[serde(default)]
    pub error_stage: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DnsStatus {
    #[serde(default)]
    pub upstreams: Vec<String>,
    #[serde(default)]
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
    #[serde(default)]
    pub components: Option<Vec<Component>>,
    #[serde(default)]
    pub network: Option<NetworkStatus>,
    #[serde(default)]
    pub dns: Option<DnsStatus>,
}

impl Contract for Status {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}
