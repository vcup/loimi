use crate::Error;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::SocketAddr, path::Path};

pub const SUPPORTED_CONFIG_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub management: ManagementConfig,
    pub dns: DnsConfig,
    #[serde(default)]
    pub network: NetworkConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkConfig {
    /// Durable desired-state and operation ledger file (not a directory).
    #[serde(default = "default_state_path")]
    pub state_path: std::path::PathBuf,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            state_path: default_state_path(),
        }
    }
}

fn default_state_path() -> std::path::PathBuf {
    "loimi-state.toml".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagementConfig {
    pub listen: SocketAddr,
    pub token: String,
    #[serde(default)]
    pub allow_remote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsConfig {
    pub upstreams: Vec<SocketAddr>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_timeout_ms() -> u64 {
    2_000
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, Error> {
        let config: Self =
            toml::from_str(text).map_err(|error| Error::new("config_parse", error.message()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|error| Error::new("config_read", format!("{}: {error}", path.display())))?;
        Self::parse(&text)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.version != SUPPORTED_CONFIG_VERSION {
            return Err(Error::new(
                "config_version",
                format!(
                    "unsupported config version {}; expected {}",
                    self.version, SUPPORTED_CONFIG_VERSION
                ),
            ));
        }
        if self.network.state_path.as_os_str().is_empty() {
            return Err(Error::new(
                "config_network_state_path",
                "network.state_path must not be empty",
            ));
        }
        if self.network.state_path.is_dir() {
            return Err(Error::new(
                "config_network_state_path",
                format!(
                    "network.state_path must name a file, not a directory: {}",
                    self.network.state_path.display()
                ),
            ));
        }
        if self.management.listen.port() == 0 {
            return Err(Error::new("config_listen", "listen port must not be zero"));
        }
        if !self.management.allow_remote && !self.management.listen.ip().is_loopback() {
            return Err(Error::new(
                "config_listen",
                "non-loopback listen requires allow_remote = true",
            ));
        }
        let token = self.management.token.trim();
        if token.len() < 32
            || token.chars().any(char::is_whitespace)
            || token != self.management.token
        {
            return Err(Error::new(
                "config_token",
                "token must contain at least 32 non-whitespace ASCII characters",
            ));
        }
        if self.management.token.bytes().any(|byte| !byte.is_ascii()) {
            return Err(Error::new("config_token", "token must be ASCII"));
        }
        if self.dns.upstreams.is_empty() {
            return Err(Error::new(
                "config_dns_upstream",
                "at least one upstream is required",
            ));
        }
        let mut seen = HashSet::new();
        for upstream in &self.dns.upstreams {
            if upstream.port() == 0 {
                return Err(Error::new(
                    "config_dns_upstream",
                    "upstream port must not be zero",
                ));
            }
            if !seen.insert(upstream) {
                return Err(Error::new(
                    "config_dns_upstream",
                    "duplicate upstream address",
                ));
            }
        }
        if self.dns.timeout_ms == 0 || self.dns.timeout_ms > 60_000 {
            return Err(Error::new(
                "config_dns_timeout",
                "timeout_ms must be between 1 and 60000",
            ));
        }
        Ok(())
    }
}
