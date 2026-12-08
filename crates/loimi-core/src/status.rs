use crate::{Error, InterfaceInventory, config::Config, observation::SOURCE_REVISION};
use serde::Serialize;
use std::{sync::Mutex, time::Instant};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Debug, Clone, Serialize)]
pub struct NetworkStatus {
    pub interface_count: usize,
    pub up_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastQuery {
    pub name: String,
    pub record_type: String,
    pub answer_count: usize,
    pub elapsed_ms: u64,
    pub success: bool,
    pub error_stage: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsStatus {
    pub upstreams: Vec<String>,
    pub last_query: Option<LastQuery>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ComponentStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub state: &'static str,
    pub reason: String,
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceStatus {
    pub version: &'static str,
    pub captured_at: String,
    pub source_revision: String,
    pub started_at: String,
    pub uptime_seconds: u64,
    pub network: NetworkStatus,
    pub dns: DnsStatus,
    pub components: Vec<ComponentStatus>,
}

pub struct StatusService {
    started_at: OffsetDateTime,
    started: Instant,
    upstreams: Vec<String>,
    last_query: Mutex<Option<LastQuery>>,
}

impl StatusService {
    pub fn new(config: &Config) -> Result<Self, Error> {
        config
            .validate()
            .map_err(|_| Error::new("config_validation", "configuration is invalid"))?;
        Ok(Self {
            started_at: OffsetDateTime::now_utc(),
            started: Instant::now(),
            upstreams: config
                .dns
                .upstreams
                .iter()
                .map(ToString::to_string)
                .collect(),
            last_query: Mutex::new(None),
        })
    }

    pub fn snapshot(&self, inventory: &InterfaceInventory) -> Result<ServiceStatus, Error> {
        let last_query = self
            .last_query
            .lock()
            .map_err(|_| Error::new("status_lock", "status lock poisoned"))?
            .clone();
        let (dns_state, dns_reason) = match &last_query {
            None => ("未知", "no_query_observed".to_owned()),
            Some(query) if query.success => ("运行中", "last_query_noerror".to_owned()),
            Some(query) => (
                "降级",
                format!(
                    "last_query_{}",
                    query.error_stage.as_deref().unwrap_or("unknown")
                ),
            ),
        };
        let up_count = inventory
            .interfaces
            .iter()
            .filter(|item| item.link_state == "up")
            .count();
        let network_state =
            if !inventory.interfaces.is_empty() && up_count == inventory.interfaces.len() {
                "运行中"
            } else {
                "降级"
            };
        let network_reason = if inventory.interfaces.is_empty() {
            "interface_inventory_empty"
        } else {
            "interface_inventory_observed"
        }
        .to_owned();
        Ok(ServiceStatus {
            version: env!("CARGO_PKG_VERSION"),
            captured_at: inventory.captured_at.clone(),
            source_revision: SOURCE_REVISION.into(),
            started_at: self
                .started_at
                .format(&Rfc3339)
                .map_err(|error| Error::new("status_time", error.to_string()))?,
            uptime_seconds: self.started.elapsed().as_secs(),
            network: NetworkStatus {
                interface_count: inventory.interfaces.len(),
                up_count,
            },
            dns: DnsStatus {
                upstreams: self.upstreams.clone(),
                last_query,
            },
            components: vec![
                ComponentStatus {
                    id: "gateway",
                    name: "Gateway",
                    state: "运行中",
                    reason: "management_api_serving".into(),
                    observed_at: inventory.captured_at.clone(),
                },
                ComponentStatus {
                    id: "network",
                    name: "Network",
                    state: network_state,
                    reason: network_reason,
                    observed_at: inventory.captured_at.clone(),
                },
                ComponentStatus {
                    id: "dns",
                    name: "DNS",
                    state: dns_state,
                    reason: dns_reason,
                    observed_at: inventory.captured_at.clone(),
                },
            ],
        })
    }

    pub fn record_success(
        &self,
        name: &str,
        record_type: &str,
        answer_count: usize,
        elapsed_ms: u64,
    ) {
        self.record(LastQuery {
            name: name.into(),
            record_type: record_type.into(),
            answer_count,
            elapsed_ms,
            success: true,
            error_stage: None,
        });
    }

    pub fn record_failure(&self, name: &str, record_type: &str, elapsed_ms: u64, stage: &str) {
        self.record(LastQuery {
            name: name.into(),
            record_type: record_type.into(),
            answer_count: 0,
            elapsed_ms,
            success: false,
            error_stage: Some(stage.into()),
        });
    }

    fn record(&self, query: LastQuery) {
        if let Ok(mut last_query) = self.last_query.lock() {
            *last_query = Some(query);
        }
    }
}
