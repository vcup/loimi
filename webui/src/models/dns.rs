use super::Contract;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Answer {
    pub address: String,
    pub ttl: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DnsAttempt {
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct DnsAnswer {
    pub schema_version: u32,
    pub name: String,
    pub record_type: String,
    #[serde(default)]
    pub answers: Vec<Answer>,
    #[serde(default)]
    pub upstream: Option<String>,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub attempts: Vec<DnsAttempt>,
}

impl Contract for DnsAnswer {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ResolveRequest<'a> {
    pub name: &'a str,
    pub record_type: &'a str,
}
