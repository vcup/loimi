use crate::Error;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::SocketAddr, path::Path};

pub const SUPPORTED_CONFIG_VERSION: u32 = 1;

/// A non-fatal observation about the configuration, reported by `config check`
/// beside the per-feature plans instead of refusing the file.
///
/// Warnings never carry credential values; `message` is written for an operator
/// and `code` is a stable word a script can branch on. The empty list is a
/// valid answer (the configuration has nothing worth mentioning).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigWarning {
    pub code: &'static str,
    pub message: String,
}

impl ConfigWarning {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub management: ManagementConfig,
    #[serde(default)]
    pub dns: DnsConfig,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub lan: LanConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wan: Option<WanConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uplinks: Vec<crate::uplinks::Uplink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<crate::proxy::config::ProxyConfig>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WanConfig {
    pub interface: String,
    #[serde(default)]
    pub mode: WanMode,
    #[serde(default)]
    pub ipv6: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// Negotiated local IPv4, supplied only by the managed PPP session.
    #[serde(skip)]
    pub ppp_address: Option<std::net::Ipv4Addr>,
    /// Runtime DHCP option 54, independent of the router option.
    #[serde(skip)]
    pub dhcp_server: Option<std::net::Ipv4Addr>,
    pub address: Option<String>,
    pub gateway: Option<std::net::Ipv4Addr>,
}

impl std::fmt::Debug for WanConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WanConfig")
            .field("interface", &self.interface)
            .field("mode", &self.mode)
            .field("ipv6", &self.ipv6)
            .field("device", &self.device)
            .field("username", &self.username.as_ref().map(|_| "<redacted>"))
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("ppp_address", &self.ppp_address)
            .field("dhcp_server", &self.dhcp_server)
            .field("address", &self.address)
            .field("gateway", &self.gateway)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WanMode {
    #[default]
    Static,
    Dhcp,
    Pppoe,
}

/// Insertion position relative to existing TCX links on both WAN hooks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TcxOrder {
    First,
    #[default]
    Last,
}

/// LAN slice contract. Disabled by default; an enabled section must fully
/// describe the interface, gateway address, pool and durable lease file so a
/// half-configured gateway can never start serving DHCP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct LanConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_start: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool_end: Option<String>,
    #[serde(default)]
    pub lease_path: std::path::PathBuf,
    /// The network namespace's forwarding ownership record.
    ///
    /// `net.ipv4.ip_forward` is **one** sysctl per namespace, while a lease file
    /// names one slice: two slices have two lease files and can still be the same
    /// sysctl's two writers. The ownership truth is therefore one record per
    /// namespace, and this is where it lives. The default
    /// ([`crate::lan::forwarding::DEFAULT_STATE_PATH`], `/run/loimi/forwarding.toml`)
    /// is right for a host service; a test namespace, a container with another
    /// runtime root, or a host whose `/run` is not writable by the service user
    /// overrides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarding_state_path: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quarantine_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_listen: Option<SocketAddr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dns_upstreams: Vec<SocketAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_timeout_ms: Option<u64>,
    /// Defaults to true when a WAN is configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masquerade: Option<bool>,
    #[serde(default)]
    pub tcx_order: TcxOrder,
    /// Source-address validation for **forwarded** traffic: `"rp_filter"` (strict
    /// reverse-path filtering on the ingress named by `wan_interface`) or `"off"`.
    ///
    /// The default is `"off"`, which is the gap the public-standard audit calls
    /// `P0-A` — a frame arriving with a forged LAN source is forwarded verbatim.
    /// It is the default because turning it on is a **namespace-wide** statement:
    /// strict reverse-path filtering drops legitimate traffic in any topology with
    /// an asymmetric path (a second uplink, a downstream router, a policy route),
    /// and this build cannot see those routes from the plan. An operator who knows
    /// their topology opts in; the status surface reports which state it is in, so
    /// "not chosen" never reads as "protected".
    ///
    /// See [`crate::lan::source_validation`] for the measurements behind the shape,
    /// including the `conf.all` override this build refuses rather than fights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_validation: Option<String>,
    /// The ingress interface(s) untrusted traffic arrives on — the interface(s)
    /// `source_validation = "rp_filter"` makes strict.
    ///
    /// There is deliberately no default value: a gateway that guessed "eth0" would
    /// either write a sysctl on an interface the operator did not mean, or report a
    /// protection that is not in place. An empty list with a policy of `rp_filter`
    /// is the named gap
    /// [`crate::lan::source_validation::UNCONFIGURED`], reported by every status.
    /// The LAN ingress and `lo` are never written whatever is named here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wan_interface: Option<Vec<String>>,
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
    /// Writable management state directory (accounts, sessions, TLS
    /// material, bootstrap token). Absolute when set; resolved from
    /// `network.state-path` or the configuration directory otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dir: Option<std::path::PathBuf>,
    /// Public URL used to print the bootstrap link, e.g.
    /// `https://gw.example:8787`. http(s) only, no userinfo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    /// Present exactly when management TLS is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<ManagementTls>,
}

/// Management TLS settings. The block's presence enables TLS on the
/// management listener; cert-file/key-file switch from the generated
/// self-signed certificate to external material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagementTls {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_file: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<std::path::PathBuf>,
    /// Identity clients verify and the self-signed SAN: hostname or IP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    /// Client trust anchor (PEM or DER) for the management API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsZone {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clients: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_transfer: Vec<std::net::IpAddr>,
    pub name: String,
    #[serde(default = "default_zone_ttl")]
    pub ttl: u32,
    #[serde(default = "default_serial")]
    pub serial: u32,
    #[serde(default)]
    pub records: Vec<DnsRecord>,
}

fn default_zone_ttl() -> u32 {
    300
}
fn default_serial() -> u32 {
    1
}
fn default_cache_entries() -> usize {
    1024
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsRecord {
    pub name: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsRoute {
    pub domain: String,
    pub upstreams: Vec<SocketAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsFixedTtl {
    pub domain_suffix: String,
    pub seconds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsResponseRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain_suffix: Option<String>,
    pub cidr: String,
    pub action: String,
}

/// LAN DNS transport settings keyed by endpoint; does not select an upstream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsTls {
    pub address: SocketAddr,
    pub server_name: String,
    /// Optional local DER trust anchor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DnsConfig {
    #[serde(skip)]
    pub learned_devices: Vec<(SocketAddr, String)>,
    #[serde(skip)]
    pub awaiting_lease: bool,
    /// BIND public DNSKEY file for LAN recursive validation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dnssec_trust_anchor: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_domain: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<DnsRoute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<DnsResponseRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<DnsZone>,
    #[serde(default = "default_cache_entries")]
    pub cache_entries: usize,
    /// Downstream positive answer ceiling in seconds, independent of cache expiry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_reply_ttl: Option<u32>,
    /// Per-suffix cache and reply ceilings for ordinary positive A/AAAA answers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed_ttl: Vec<DnsFixedTtl>,
    /// Seconds after expiry during which upstream timeouts permit stale answers.
    #[serde(default)]
    pub stale_if_timeout: u32,
    #[serde(default)]
    pub upstreams: Vec<SocketAddr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tls: Vec<DnsTls>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            learned_devices: Default::default(),
            awaiting_lease: false,
            upstreams: Vec::new(),
            tls: Vec::new(),
            zones: Vec::new(),
            routes: Vec::new(),
            responses: Vec::new(),
            dnssec_trust_anchor: None,
            lease_domain: None,
            cache_entries: default_cache_entries(),
            max_reply_ttl: None,
            fixed_ttl: Vec::new(),
            stale_if_timeout: 0,
            timeout_ms: default_timeout_ms(),
        }
    }
}

fn default_timeout_ms() -> u64 {
    2_000
}

fn validate_domain(name: &str, max: usize) -> Result<&str, Error> {
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.len() > max
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(Error::new("config_dns_domain", "invalid DNS domain"));
    }
    Ok(name)
}

pub(crate) fn validate_resolvers(addresses: &[SocketAddr]) -> Result<(), Error> {
    let mut seen = HashSet::new();
    if addresses.is_empty()
        || addresses.iter().any(|a| {
            a.port() == 0 || a.ip().is_unspecified() || a.ip().is_multicast() || !seen.insert(a)
        })
    {
        return Err(Error::new(
            "config_dns_upstream",
            "expected nonempty unique DNS upstreams with unicast addresses and nonzero ports",
        ));
    }
    Ok(())
}

impl Config {
    /// Load the configuration from disk.
    ///
    /// The main file (and any proxy includes) is decoded without validation
    /// first, then the writable `proxy.subscription-store` is merged in, and
    /// only the merged configuration is validated: a rule in the main file may
    /// name a `group:<subscription>` that only the store supplies.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref();
        let mut config = crate::kdl_config::load_path_unvalidated(path)?;
        if let Some(store) = config
            .proxy
            .as_ref()
            .and_then(|proxy| proxy.subscription_store.clone())
        {
            crate::proxy::sub_store::merge_store(&mut config, &store)?;
        }
        config.validate()?;
        Ok(config)
    }

    /// Non-fatal observations about the configuration file at `path` (owner and
    /// mode, because it carries the management token). Never fails; a missing or
    /// unreadable file is the caller's error to report, not a warning.
    pub fn file_warnings(path: impl AsRef<Path>) -> Vec<ConfigWarning> {
        crate::kdl_config::permission_warnings(path.as_ref())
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
                "network.state-path must not be empty",
            ));
        }
        if self.network.state_path.is_dir() {
            return Err(Error::new(
                "config_network_state_path",
                format!(
                    "network.state-path must name a file, not a directory: {}",
                    self.network.state_path.display()
                ),
            ));
        }
        if self.management.listen.port() == 0 {
            return Err(Error::new("config_listen", "listen port must not be zero"));
        }
        if !self.management.listen.ip().is_loopback() && self.management.tls.is_none() {
            return Err(Error::new(
                "config_listen",
                "non-loopback listen requires management.tls: remote management is TLS-only",
            ));
        }
        if let Some(state_dir) = &self.management.state_dir {
            if state_dir.as_os_str().is_empty() {
                return Err(Error::new(
                    "config_state_dir",
                    "management.state-dir must not be empty",
                ));
            }
            if !state_dir.is_absolute() {
                return Err(Error::new(
                    "config_state_dir",
                    "management.state-dir must be an absolute path",
                ));
            }
        }
        if let Some(url) = &self.management.public_url {
            let invalid = |reason: &str| {
                Error::new(
                    "config_public_url",
                    format!("management.public-url {reason}"),
                )
            };
            let parsed = url::Url::parse(url).map_err(|_| invalid("is not a valid URL"))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(invalid("must use http or https"));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(invalid("must not contain user credentials"));
            }
            if parsed.host_str().is_none() {
                return Err(invalid("must name a host"));
            }
            if parsed.query().is_some() || parsed.fragment().is_some() {
                return Err(invalid("must not contain a query or fragment"));
            }
        }
        if let Some(tls) = &self.management.tls {
            let pair = (tls.cert_file.as_ref(), tls.key_file.as_ref());
            match pair {
                (Some(_), None) | (None, Some(_)) => {
                    return Err(Error::new(
                        "config_tls",
                        "management.tls.cert-file and key-file must be given together",
                    ));
                }
                (Some(cert), Some(key)) => {
                    if cert.as_os_str().is_empty() || key.as_os_str().is_empty() {
                        return Err(Error::new(
                            "config_tls",
                            "management.tls.cert-file and key-file must not be empty",
                        ));
                    }
                    if cert.is_dir() || key.is_dir() {
                        return Err(Error::new(
                            "config_tls",
                            "management.tls.cert-file and key-file must name files",
                        ));
                    }
                }
                (None, None) => {}
            }
            if tls
                .server_name
                .as_deref()
                .is_some_and(|name| name.trim().is_empty())
            {
                return Err(Error::new(
                    "config_tls",
                    "management.tls.server-name must not be empty",
                ));
            }
            if let Some(ca) = &tls.ca_file {
                if ca.as_os_str().is_empty() {
                    return Err(Error::new(
                        "config_tls",
                        "management.tls.ca-file must not be empty",
                    ));
                }
                if ca.is_dir() {
                    return Err(Error::new(
                        "config_tls",
                        "management.tls.ca-file must name a file",
                    ));
                }
            }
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
        crate::uplinks::validate(self)?;
        if let Some(proxy) = &self.proxy {
            proxy.validate()?;
        }
        if self
            .dns
            .dnssec_trust_anchor
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            return Err(Error::new(
                "config_dns_anchor",
                "dns.dnssec-trust-anchor must be an absolute path",
            ));
        }
        let mut ttl_domains = HashSet::new();
        for rule in &self.dns.fixed_ttl {
            let domain = validate_domain(&rule.domain_suffix, 253)?;
            if !ttl_domains.insert(domain.to_ascii_lowercase()) {
                return Err(Error::new(
                    "config_dns_fixed_ttl",
                    "duplicate DNS fixed TTL domain",
                ));
            }
            if rule.seconds > 86_400 {
                return Err(Error::new(
                    "config_dns_fixed_ttl",
                    "DNS fixed TTL exceeds 86400 seconds",
                ));
            }
        }
        if self.dns.stale_if_timeout > 86_400 {
            return Err(Error::new(
                "config_dns_stale_if_timeout",
                "dns.stale-if-timeout must not exceed 86400 seconds",
            ));
        }
        if self.dns.cache_entries > 65536 {
            return Err(Error::new(
                "config_dns_cache",
                "dns.cache-entries must not exceed 65536",
            ));
        }
        crate::lan::dns_service::zone::Zones::new(&self.dns.zones)?;
        if let Some(domain) = &self.dns.lease_domain {
            // Reserve a 63-byte host label and separator.
            validate_domain(domain, 189)?;
        }
        let mut domains = HashSet::new();
        for route in &self.dns.routes {
            if !domains.insert(validate_domain(&route.domain, 253)?.to_ascii_lowercase()) {
                return Err(Error::new(
                    "config_dns_domain",
                    "duplicate DNS route domain",
                ));
            }
            validate_resolvers(&route.upstreams)?;
        }
        for rule in &self.dns.responses {
            if let Some(domain) = &rule.domain_suffix {
                validate_domain(domain, 253)?;
            }
            if !matches!(rule.action.as_str(), "accept" | "reject" | "retry") {
                return Err(Error::new(
                    "config_dns_response",
                    "dns.response.action must be accept, reject or retry",
                ));
            }
            let invalid = || Error::new("config_dns_response", "invalid dns.response.cidr network");
            let (ip, prefix) = rule.cidr.split_once('/').ok_or_else(invalid)?;
            let prefix = prefix.parse::<u32>().map_err(|_| invalid())?;
            let (width, zeros) = match ip.parse().map_err(|_| invalid())? {
                std::net::IpAddr::V4(addr) => (32, addr.to_bits().trailing_zeros()),
                std::net::IpAddr::V6(addr) => (128, addr.to_bits().trailing_zeros()),
            };
            if prefix > width || zeros < width - prefix {
                return Err(invalid());
            }
        }
        // An empty upstream list is a valid configuration. A gateway may run
        // management/network/LAN without resolving external names, and DNS
        // queries fail later with the named `dns_upstream` error only when they
        // actually need an upstream. Requiring one up front made every such
        // deployment fail `config check` for a feature it did not use.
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
        let mut tls_addresses = HashSet::new();
        for tls in &self.dns.tls {
            if tls.address.port() == 0
                || tls.address.ip().is_unspecified()
                || tls.address.ip().is_multicast()
                || !tls_addresses.insert(tls.address)
            {
                return Err(Error::new(
                    "config_dns_tls",
                    "dns.tls requires unique unicast addresses with nonzero ports",
                ));
            }
            if tokio_rustls::rustls::pki_types::ServerName::try_from(tls.server_name.as_str())
                .is_err()
            {
                return Err(Error::new("config_dns_tls", "invalid dns.tls.server-name"));
            }
            if tls.ca_file.as_ref().is_some_and(|path| !path.is_absolute()) {
                return Err(Error::new(
                    "config_dns_tls",
                    "dns.tls.ca-file must be an absolute path",
                ));
            }
        }
        if self.dns.timeout_ms == 0 || self.dns.timeout_ms > 60_000 {
            return Err(Error::new(
                "config_dns_timeout",
                "timeout-ms must be between 1 and 60000",
            ));
        }
        self.lan.validate()?;
        if let Some(wan) = &self.wan {
            if self.lan.interface.as_deref() == Some(wan.interface.as_str()) {
                return Err(Error::new(
                    "config_wan",
                    "wan.interface must differ from lan.interface",
                ));
            }
            if !crate::pppoe::valid_interface(&wan.interface) {
                return Err(Error::new("config_wan", "invalid WAN interface"));
            }
            let pppoe = [
                ("device", wan.device.as_deref()),
                ("username", wan.username.as_deref()),
                ("password", wan.password.as_deref()),
            ];
            if wan.mode == WanMode::Pppoe {
                wan.pppoe_credentials()?;
                if self.lan.interface.as_deref() == wan.device.as_deref() {
                    return Err(Error::new(
                        "config_wan",
                        "wan.device must differ from lan.interface",
                    ));
                }
            } else if let Some((field, _)) = pppoe.iter().find(|(_, value)| value.is_some()) {
                return Err(Error::new(
                    "config_wan",
                    format!("wan.{field} requires PPPoE"),
                ));
            }
            if wan.mode != WanMode::Static {
                if wan.address.is_some() || wan.gateway.is_some() {
                    return Err(Error::new(
                        "config_wan",
                        "dynamic WAN cannot specify static address or gateway",
                    ));
                }
            } else {
                let plan = wan.plan()?;
                self.check_wan_subnet(plan.address, plan.prefix_len)?;
            }
        }
        Ok(())
    }

    /// Non-fatal observations, reported by `config check` beside the plans.
    ///
    /// This is intentionally separate from [`Self::validate`]: a warning never
    /// makes the file invalid, so a gateway can start and report the degraded
    /// feature in its own status instead of exiting. Only facts about this
    /// configuration value are reported here; file permissions and external
    /// certificate availability belong to the caller, which knows the path.
    pub fn warnings(&self) -> Vec<ConfigWarning> {
        let mut warnings = Vec::new();
        if !self.lan.enabled {
            let mut configured = Vec::new();
            if self.lan.interface.is_some() {
                configured.push("lan.interface");
            }
            if self.lan.address.is_some() {
                configured.push("lan.address");
            }
            if self.lan.pool_start.is_some() {
                configured.push("lan.pool-start");
            }
            if self.lan.pool_end.is_some() {
                configured.push("lan.pool-end");
            }
            if !self.lan.lease_path.as_os_str().is_empty() {
                configured.push("lan.lease-path");
            }
            let mut fields: Vec<&'static str> = configured;
            for (field, set) in [
                (
                    "lan.forwarding-state-path",
                    self.lan.forwarding_state_path.is_some(),
                ),
                ("lan.lease-seconds", self.lan.lease_seconds.is_some()),
                ("lan.offer-seconds", self.lan.offer_seconds.is_some()),
                (
                    "lan.quarantine-seconds",
                    self.lan.quarantine_seconds.is_some(),
                ),
                ("lan.dns-listen", self.lan.dns_listen.is_some()),
                ("lan.dns-timeout-ms", self.lan.dns_timeout_ms.is_some()),
                ("lan.masquerade", self.lan.masquerade.is_some()),
                (
                    "lan.source-validation",
                    self.lan.source_validation.is_some(),
                ),
                ("lan.wan-interface", self.lan.wan_interface.is_some()),
            ] {
                if set {
                    fields.push(field);
                }
            }
            if !self.lan.dns_upstreams.is_empty() {
                fields.push("lan.dns-upstream");
            }
            if self.lan.tcx_order != crate::config::TcxOrder::Last {
                fields.push("lan.tcx-order");
            }
            if !fields.is_empty() {
                warnings.push(ConfigWarning::new(
                    "lan_fields_ignored",
                    format!(
                        "lan.enabled is #false, so these fields have no effect: {}. \
                         Set lan.enabled #true to use them, or remove them to silence this warning",
                        fields.join(", ")
                    ),
                ));
            }
        }
        if self.proxy.is_some() && !self.lan.enabled {
            warnings.push(ConfigWarning::new(
                "proxy_without_lan",
                "proxy is configured while lan.enabled is #false; the transparent proxy cannot \
                 serve without an enabled LAN and reports itself unavailable while management and \
                 routing continue",
            ));
        }
        // Per-rule proxy shapes that the proxy reports as unavailable at start
        // rather than refusing the whole file (P2-12): fake-ip filter without a
        // range, an unusable probe set, a chain whose only node is a protocol it
        // cannot transport. They are still visible before first start here.
        if let Some(proxy) = &self.proxy {
            for issue in proxy.runtime_issues() {
                warnings.push(ConfigWarning::new("proxy_runtime_issue", issue));
            }
        }
        // Weighted deployments whose full feature set cannot run are reported,
        // not refused: the router installs what the configuration does describe
        // (IPv4 ECMP, forwarding-only LAN) and reports the missing half here and
        // at start. These are the same facts `active::degraded` reports per
        // generation; `config check` shows them before the first start.
        if self.uplinks.iter().any(|uplink| uplink.weight.is_some()) {
            let degraded = crate::wan::active::degraded(self);
            if degraded.nat_unavailable {
                warnings.push(ConfigWarning::new(
                    "weighted_nat_unavailable",
                    "lan.masquerade is #false while weighted uplinks are configured: NAT is \
                     unavailable to the LAN and clients need another return path; the weighted \
                     IPv4 routing itself still installs",
                ));
            }
            if degraded.ipv6_unavailable {
                warnings.push(ConfigWarning::new(
                    "weighted_ipv6_unavailable",
                    "a weighted uplink enables ipv6 while lan.enabled is #false: prefix delegation \
                     has no downstream LAN, so the IPv6 half is unavailable and IPv4 weighted \
                     routing continues",
                ));
            }
        }
        // Single-WAN and primary-backup IPv6 prefix delegation needs an enabled
        // LAN with an interface. It is an unavailable half rather than a refused
        // configuration; the IPv4 WAN continues and `serve` reports it.
        let ipv6_wan = self.wan.as_ref().is_some_and(|wan| wan.ipv6)
            || self.uplinks.iter().any(|uplink| uplink.wan.ipv6);
        if ipv6_wan && (!self.lan.enabled || self.lan.interface.is_none()) {
            warnings.push(ConfigWarning::new(
                "ipv6_without_lan",
                "IPv6 prefix delegation needs an enabled LAN with an interface: with \
                 lan.enabled #false or no lan.interface the IPv6 half is skipped and IPv4 WAN \
                 continues",
            ));
        }
        warnings
    }

    pub fn check_wan_subnet(
        &self,
        address_v4: std::net::Ipv4Addr,
        prefix_len: u8,
    ) -> Result<(), Error> {
        if let Some(address) = &self.lan.address {
            let (ip, prefix) = address
                .split_once('/')
                .ok_or_else(|| Error::new("config_wan", "invalid LAN subnet"))?;
            let ip: std::net::Ipv4Addr = ip
                .parse()
                .map_err(|_| Error::new("config_wan", "invalid LAN address"))?;
            let prefix: u8 = prefix
                .parse()
                .map_err(|_| Error::new("config_wan", "invalid LAN prefix"))?;
            let common = prefix.min(prefix_len);
            if common == 0
                || (u32::from(ip) ^ u32::from(address_v4)).leading_zeros() >= u32::from(common)
            {
                return Err(Error::new("config_wan", "WAN and LAN subnets overlap"));
            }
        }
        Ok(())
    }
}

impl WanConfig {
    /// Connection identity for a managed PPPoE session. Missing fields are a
    /// configuration error; callers validated the config before reaching here.
    pub fn pppoe_credentials(&self) -> Result<crate::pppoe::PppoeCredentials, Error> {
        let missing = |field: &str| Error::new("config_wan", format!("PPPoE requires wan.{field}"));
        let credentials = crate::pppoe::PppoeCredentials {
            device: self.device.clone().ok_or_else(|| missing("device"))?,
            username: self.username.clone().ok_or_else(|| missing("username"))?,
            password: self.password.clone().ok_or_else(|| missing("password"))?,
        };
        if !crate::pppoe::valid_device(&credentials.device) {
            return Err(Error::new("config_wan", "invalid PPPoE device"));
        }
        if credentials.device == self.interface {
            return Err(Error::new(
                "config_wan",
                "wan.device must differ from wan.interface",
            ));
        }
        if !crate::pppoe::valid_username(&credentials.username) {
            return Err(Error::new("config_wan", "invalid PPPoE username"));
        }
        if !crate::pppoe::valid_password(&credentials.password) {
            return Err(Error::new("config_wan", "invalid PPPoE password"));
        }
        Ok(credentials)
    }
    pub(crate) fn weighted_address(&self) -> Result<std::net::Ipv4Addr, Error> {
        match self.mode {
            WanMode::Static => Ok(self.plan()?.address),
            WanMode::Pppoe => self.ppp_address.ok_or_else(|| {
                Error::new("config_wan", "weighted PPP requires address projection")
            }),
            _ => Err(Error::new(
                "config_wan",
                "weighted WAN requires lease projection",
            )),
        }
    }
    pub fn plan(&self) -> Result<crate::wan::WanPlan, Error> {
        let invalid = || {
            Error::new(
                "config_wan",
                "wan.address must be an IPv4 address with prefix length",
            )
        };
        let (address, prefix) = self
            .address
            .as_deref()
            .and_then(|v| v.split_once('/'))
            .ok_or_else(invalid)?;
        let plan = crate::wan::WanPlan {
            interface: self.interface.clone(),
            address: address.parse().map_err(|_| invalid())?,
            prefix_len: prefix.parse().map_err(|_| invalid())?,
            gateway: self
                .gateway
                .ok_or_else(|| Error::new("config_wan", "static WAN requires gateway"))?,
        };
        plan.validate()
            .map_err(|e| Error::new("config_wan", e.message()))?;
        Ok(plan)
    }
}

impl LanConfig {
    /// Validates the `lan` section. Every failure is named at the config
    /// stage so `lan::LanPlan::from_config` never has to guess intent.
    pub fn validate(&self) -> Result<(), Error> {
        let names = [
            ("lan.interface", self.interface.as_deref()),
            ("lan.address", self.address.as_deref()),
        ];
        if !self.enabled {
            // A disabled section is inert. Residue is reported by
            // [`Config::warnings`] (so `config check` shows it) instead of
            // refusing the whole file: `enabled #false` is a deployment choice a
            // gateway can start with while the operator finishes a migration.
            // The slice owns nothing and `LanPlan::from_config` returns `None`.
            return Ok(());
        }
        for (label, value) in names {
            match value {
                None => {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} is required when lan.enabled #true"),
                    ));
                }
                Some(value) if value.trim().is_empty() => {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} must not be empty"),
                    ));
                }
                Some(_) => {}
            }
        }
        if self.lease_path.as_os_str().is_empty() {
            return Err(Error::new(
                "config_lan",
                "lan.lease-path is required when lan.enabled #true",
            ));
        }
        // A relative lease path is refused at the configuration boundary, not
        // resolved. The lease file is this slice's *identity*: the cross-process
        // lock is `<lease_path>.lock` and the forwarding record carries a
        // digest of the path as configured (no canonicalisation, see
        // `lan::lease_digest`). A relative spelling therefore names one identity
        // while `open(2)` resolves it against the working directory, so two
        // gateways started from different directories — a systemd unit with
        // `WorkingDirectory`, an operator's shell, a supervisor's chdir — would
        // hold the *same* identity over two *different* lease files: the lock
        // would not order them against each other and the table owner digest
        // would make two live gateways look like one slice. Refusing the
        // spelling keeps identity and file in a one-to-one relation; the operator
        // fixes it by writing the path they mean, which is also what the
        // evidence surfaces (`LanPlanView::lease_path`, receipts) then show.
        if !self.lease_path.is_absolute() {
            return Err(Error::new(
                "config_lan",
                format!(
                    "lan.lease-path must be absolute when lan.enabled #true: \
                     a relative path names a different lease file per working \
                     directory while the lease lock and the table owner identity \
                     are keyed by the spelling itself: {}",
                    self.lease_path.display()
                ),
            ));
        }
        if self.lease_path.is_dir() {
            return Err(Error::new(
                "config_lan",
                format!(
                    "lan.lease-path must name a file, not a directory: {}",
                    self.lease_path.display()
                ),
            ));
        }
        // The forwarding record is namespace-global rather than per slice, and it is
        // an *owner identity* file: `apply` reads it to decide whether this slice
        // may write `net.ipv4.ip_forward` at all. The same two properties that make
        // a relative lease path unprovable make a relative record path unprovable —
        // two processes would read two files as "the namespace record" — so the
        // spelling is refused here rather than resolved against a working directory.
        if let Some(state_path) = self.forwarding_state_path.as_deref() {
            if state_path.as_os_str().is_empty() {
                return Err(Error::new(
                    "config_lan",
                    "lan.forwarding-state-path must not be empty",
                ));
            }
            if !state_path.is_absolute() {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.forwarding-state-path must be absolute when configured: \
                         it names the one record this network namespace decides \
                         forwarding ownership by, not a path relative to a \
                         process's working directory: {}",
                        state_path.display()
                    ),
                ));
            }
            if state_path.is_dir() {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.forwarding-state-path must name a file, not a directory: {}",
                        state_path.display()
                    ),
                ));
            }
        }
        let Some((address, prefix)) = self
            .address
            .as_deref()
            .and_then(|value| value.split_once('/'))
        else {
            return Err(Error::new("config_lan", "lan.address must include /prefix"));
        };
        let gateway: std::net::Ipv4Addr = address
            .parse()
            .map_err(|_| Error::new("config_lan", "lan.address is not a valid IPv4 address"))?;
        let prefixlen: u8 = prefix
            .parse()
            .map_err(|_| Error::new("config_lan", "lan.address prefix length is invalid"))?;
        if !(8..=32).contains(&prefixlen) {
            return Err(Error::new(
                "config_lan",
                "lan.address prefix length must be between 8 and 32",
            ));
        }
        let (network, broadcast) = crate::lan::plan::subnet(gateway, prefixlen);
        if gateway == network || gateway == broadcast {
            return Err(Error::new(
                "config_lan",
                format!("lan.address {gateway} is the network or broadcast address"),
            ));
        }
        // The pool is optional: when both ends are omitted `LanPlan` derives a
        // pool from `lan.address` that excludes the network, broadcast and
        // gateway addresses. A single explicit end is still a half-written pool
        // and is refused rather than silently completing the pair.
        let pool = match (self.pool_start.as_deref(), self.pool_end.as_deref()) {
            (None, None) => None,
            (Some(start), Some(end)) => Some((
                start.parse::<std::net::Ipv4Addr>().map_err(|_| {
                    Error::new("config_lan", "lan.pool-start is not a valid IPv4 address")
                })?,
                end.parse::<std::net::Ipv4Addr>().map_err(|_| {
                    Error::new("config_lan", "lan.pool-end is not a valid IPv4 address")
                })?,
            )),
            (Some(_), None) => {
                return Err(Error::new(
                    "config_lan",
                    "lan.pool-end is required when lan.pool-start is set",
                ));
            }
            (None, Some(_)) => {
                return Err(Error::new(
                    "config_lan",
                    "lan.pool-start is required when lan.pool-end is set",
                ));
            }
        };
        if let Some((pool_start, pool_end)) = pool {
            if pool_start > pool_end {
                return Err(Error::new(
                    "config_lan",
                    "lan.pool-start must not be greater than lan.pool-end",
                ));
            }
            if gateway >= pool_start && gateway <= pool_end {
                return Err(Error::new(
                    "config_lan",
                    "lan.pool-start/lan.pool-end must not include the gateway address",
                ));
            }
            for (label, value) in [("lan.pool-start", pool_start), ("lan.pool-end", pool_end)] {
                if value < network || value > broadcast {
                    return Err(Error::new(
                        "config_lan",
                        format!(
                            "{label} {value} is outside the lan.address subnet {network}/{prefixlen}"
                        ),
                    ));
                }
                if value == network || value == broadcast {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} {value} is the network or broadcast address"),
                    ));
                }
                if value == gateway {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} {value} must not be the gateway address"),
                    ));
                }
            }
        } else {
            // The plan derives the pool when neither end is written. Validate
            // that derivation here too so a /31 or /32 prefix with no pool is a
            // configuration error at `config check` time, not a start failure.
            crate::lan::plan::derived_pool_bounds(gateway, prefixlen)?;
        }
        for (label, value, min, max) in [
            (
                "lan.lease-seconds",
                self.lease_seconds,
                crate::lan::plan::MIN_LEASE_SECONDS,
                crate::lan::plan::MAX_LEASE_SECONDS,
            ),
            (
                "lan.offer-seconds",
                self.offer_seconds,
                crate::lan::plan::MIN_OFFER_SECONDS,
                crate::lan::plan::MAX_OFFER_SECONDS,
            ),
        ] {
            if let Some(value) = value
                && (value < min || value > max)
            {
                return Err(Error::new(
                    "config_lan",
                    format!("{label} must be between {min} and {max}"),
                ));
            }
        }
        if self
            .quarantine_seconds
            .is_some_and(|value| value == 0 || value > 86_400)
        {
            return Err(Error::new(
                "config_lan",
                "lan.quarantine-seconds must be between 1 and 86400",
            ));
        }
        if let Some(listen) = self.dns_listen {
            if listen.port() == 0 {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns-listen port must not be zero",
                ));
            }
            if listen.ip() != std::net::IpAddr::V4(gateway) {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns-listen must name the LAN gateway address",
                ));
            }
        }
        let mut seen = HashSet::new();
        for upstream in &self.dns_upstreams {
            if upstream.port() == 0 {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns-upstream port must not be zero",
                ));
            }
            if !seen.insert(*upstream) {
                return Err(Error::new(
                    "config_lan",
                    "duplicate address in lan.dns-upstream",
                ));
            }
        }
        if self
            .dns_timeout_ms
            .is_some_and(|value| value == 0 || value > 60_000)
        {
            return Err(Error::new(
                "config_lan",
                "lan.dns-timeout-ms must be between 1 and 60000",
            ));
        }
        self.validate_source_validation()?;
        Ok(())
    }

    /// Validates `lan.source-validation` and `lan.wan-interface`.
    ///
    /// Three refusals, all at the configuration stage:
    ///
    /// * an unknown policy word — `"rp_filter"` and `"off"` are the whole set;
    /// * a `wan_interface` element that is empty or carries whitespace, because an
    ///   interface name is a path component under `conf/` and a half-written name
    ///   would address a different sysctl;
    /// * the **LAN ingress** named as a WAN interface, which would make the gateway
    ///   strictly filter its own DHCP/DNS and every asymmetric LAN client — the
    ///   measurement in [`crate::lan::source_validation`] shows a routed LAN client
    ///   being dropped by exactly that write.
    ///
    /// `"off"` combined with `wan_interface` is **not** refused here: the list is
    /// reported as the configured ingress and the plan resolves the policy to
    /// `off` with `strict=false`. `"rp_filter"` with no `wan_interface` is also a
    /// starting plan: it reports the named gap
    /// ([`crate::lan::source_validation::UNCONFIGURED`]), because a LAN-only
    /// namespace is a real deployment and a start refusal would make the gap
    /// impossible to observe from a running gateway.
    fn validate_source_validation(&self) -> Result<(), Error> {
        crate::lan::source_validation::SourceValidationPolicy::parse(
            self.source_validation
                .as_deref()
                .unwrap_or(crate::lan::source_validation::AUTO),
        )?;
        let Some(interfaces) = self.wan_interface.as_deref() else {
            return Ok(());
        };
        // An **explicitly empty** list is a half-configuration, not a decision: it
        // names the untrusted ingress as "none", which under `auto` resolves to
        // `off` — an operator who wrote the key has said they care about this, so
        // the gateway refuses rather than silently doing nothing. Omitting the key
        // entirely is the way to say "no ingress" (that is the bare default).
        if interfaces.is_empty() {
            return Err(Error::new(
                "config_lan",
                "lan.wan-interface is empty: either name the ingress untrusted traffic arrives on, \
                 or omit the field entirely — an empty list under \"auto\" would resolve to no \
                 source validation while looking configured",
            )
            .with_kind("invalid_lan_config"));
        }
        let mut seen = HashSet::new();
        for interface in interfaces {
            if interface.trim().is_empty() || interface.chars().any(char::is_whitespace) {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.wan-interface contains {interface:?}, which is not an interface name: \
                         an empty or whitespace-bearing entry would address no sysctl (or another \
                         one) while looking configured"
                    ),
                )
                .with_kind("invalid_lan_config"));
            }
            if interface == crate::lan::source_validation::LOOPBACK {
                return Err(Error::new(
                    "config_lan",
                    "lan.wan-interface must not name \"lo\": forwarded traffic never arrives \
                     through the loopback, so a strict setting there protects nothing and would \
                     only look configured",
                )
                .with_kind("invalid_lan_config"));
            }
            if self.interface.as_deref() == Some(interface.as_str()) {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.wan-interface names {interface:?}, which is also lan.interface: the \
                         LAN ingress is never made strict because a routed LAN client reaches this \
                         gateway through a reverse path that leaves elsewhere, and strict \
                         filtering drops it. Name the untrusted uplink instead"
                    ),
                )
                .with_kind("invalid_lan_config"));
            }
            if !seen.insert(interface.clone()) {
                return Err(
                    Error::new("config_lan", "duplicate interface in lan.wan-interface")
                        .with_kind("invalid_lan_config"),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod management_tls_tests {
    use super::*;

    const BASE: &str = r#"schema 1
management {
    listen "127.0.0.1:8787"
    token "0123456789abcdef0123456789abcdef"
}
dns { upstream "192.0.2.1:53"; }
"#;

    fn with_management(fields: &str) -> Result<Config, Error> {
        Config::parse(&BASE.replacen("management {\n", &format!("management {{\n{fields}\n"), 1))
    }

    #[test]
    fn remote_listen_requires_tls_and_no_longer_an_allow_remote_flag() {
        let remote = BASE.replace("127.0.0.1:8787", "0.0.0.0:8787");
        let error = Config::parse(&remote).unwrap_err();
        assert_eq!(error.stage(), "config_listen");
        assert!(
            error.message().contains("management.tls"),
            "{}",
            error.message()
        );

        // `allow-remote` is gone as a schema node: a file that still writes it
        // is refused as an unknown node rather than silently accepted as a flag
        // with no effect.
        let legacy = remote.replacen(
            "management {\n",
            "management {\n    allow-remote #true\n",
            1,
        );
        let error = Config::parse(&legacy).unwrap_err();
        assert_eq!(error.stage(), "config_parse");
        assert!(error.message().contains("unknown node"), "{error}");

        let tls_only = remote.replacen(
            "management {\n",
            "management {\n    tls { server-name \"gw.example\"; }\n",
            1,
        );
        let config = Config::parse(&tls_only).unwrap();
        assert_eq!(
            config
                .management
                .tls
                .as_ref()
                .unwrap()
                .server_name
                .as_deref(),
            Some("gw.example")
        );
        assert_eq!(Config::parse(&config.to_kdl().unwrap()).unwrap(), config);
    }

    #[test]
    fn disabled_lan_residue_is_reported_as_a_warning_not_a_refusal() {
        let text = format!(
            "{BASE}lan {{\n    enabled #false\n    interface \"eth1\"\n    address \"10.14.0.1/24\"\n    pool-start \"10.14.0.100\"\n    pool-end \"10.14.0.110\"\n    lease-path \"/run/loimi/leases.toml\"\n    masquerade #false\n    source-validation \"rp_filter\"\n    tcx-order \"first\"\n}}\n"
        );
        let config = Config::parse(&text).unwrap();
        assert!(!config.lan.enabled);
        assert!(crate::lan::LanPlan::from_config(&config).unwrap().is_none());
        let warnings = config.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].code, "lan_fields_ignored");
        for field in [
            "lan.interface",
            "lan.address",
            "lan.pool-start",
            "lan.pool-end",
            "lan.lease-path",
            "lan.masquerade",
            "lan.source-validation",
            "lan.tcx-order",
        ] {
            assert!(
                warnings[0].message.contains(field),
                "{field}: {}",
                warnings[0].message
            );
        }
        // An empty disabled section has nothing to warn about.
        let empty = Config::parse(&format!("{BASE}lan {{ enabled #false; }}\n")).unwrap();
        assert!(empty.warnings().is_empty());
    }

    #[test]
    fn pool_is_optional_and_derived_from_the_gateway_address() {
        let bare = Config::parse(&format!(
            "{BASE}lan {{\n    enabled #true\n    interface \"eth1\"\n    address \"10.14.0.1/24\"\n    lease-path \"/run/loimi/leases.toml\"\n}}\n"
        ))
        .unwrap();
        let plan = crate::lan::LanPlan::from_config(&bare).unwrap().unwrap();
        assert_eq!(
            plan.pool().start(),
            "10.14.0.2".parse::<std::net::Ipv4Addr>().unwrap()
        );
        assert_eq!(
            plan.pool().end(),
            "10.14.0.254".parse::<std::net::Ipv4Addr>().unwrap()
        );
        assert!(
            !plan
                .pool()
                .leaseable("10.14.0.1".parse::<std::net::Ipv4Addr>().unwrap())
        );

        // A gateway in the middle leaves two sides; the larger one is chosen.
        let middle =
            crate::lan::plan::derived_pool_bounds("10.14.0.100".parse().unwrap(), 24).unwrap();
        assert_eq!(middle.0.to_string(), "10.14.0.101");
        assert_eq!(middle.1.to_string(), "10.14.0.254");

        // Only one end: half a pool, refused by name rather than completed.
        for (from, to) in [
            ("pool-start", "pool-start \"10.14.0.10\""),
            ("pool-end", "pool-end \"10.14.0.20\""),
        ] {
            let text = format!(
                "{BASE}lan {{\n    enabled #true\n    interface \"eth1\"\n    address \"10.14.0.1/24\"\n    {from}\n    lease-path \"/run/loimi/leases.toml\"\n}}\n"
            );
            let text = text.replace(from, to);
            let error = Config::parse(&text).unwrap_err();
            assert_eq!(error.stage(), "config_lan", "{from}");
        }

        // /31 and /32 have no address that is neither network nor broadcast, so
        // the gateway-address invariant refuses them before the pool can even
        // be derived; the prefix still fails at config check, by name.
        for prefix in [31, 32] {
            let text = format!(
                "{BASE}lan {{\n    enabled #true\n    interface \"eth1\"\n    address \"10.14.0.1/{prefix}\"\n    lease-path \"/run/loimi/leases.toml\"\n}}\n"
            );
            let error = Config::parse(&text).unwrap_err();
            assert_eq!(error.stage(), "config_lan", "{prefix}");
            assert!(
                error.message().contains("network or broadcast")
                    || error.message().contains("no address for a DHCP pool"),
                "{error}"
            );
        }

        // A /30 with a gateway at .1 derives the one remaining host, and the
        // derivation helper itself refuses a subnet with no room for a pool.
        let narrow =
            crate::lan::plan::derived_pool_bounds("10.14.0.1".parse().unwrap(), 30).unwrap();
        assert_eq!(narrow.0.to_string(), "10.14.0.2");
        assert_eq!(narrow.1.to_string(), "10.14.0.2");
        assert!(crate::lan::plan::derived_pool_bounds("10.14.0.1".parse().unwrap(), 31).is_err());
    }

    #[test]
    fn off_policy_may_name_an_ingress_and_reports_off() {
        let text = format!(
            "{BASE}lan {{\n    enabled #true\n    interface \"eth1\"\n    address \"10.14.0.1/24\"\n    lease-path \"/run/loimi/leases.toml\"\n    source-validation \"off\"\n    wan-interface \"eth0\"\n}}\n"
        );
        let config = Config::parse(&text).unwrap();
        let plan = crate::lan::LanPlan::from_config(&config).unwrap().unwrap();
        assert_eq!(plan.configured_source_validation().as_str(), "off");
        assert_eq!(plan.source_validation().as_str(), "off");
        assert_eq!(plan.wan_interfaces(), ["eth0"]);
        assert_eq!(plan.view().source_validation_resolved, "off");

        // Unknown policy words and an explicitly empty list are still refused.
        for (from, to) in [
            (
                "source-validation \"off\"",
                "source-validation \"rpfilter\"",
            ),
            ("wan-interface \"eth0\"", "wan-interface \"\""),
        ] {
            assert!(Config::parse(&text.replace(from, to)).is_err(), "{to}");
        }
        let empty = text.replace("wan-interface \"eth0\"", "");
        let error = Config::parse(&empty.replacen(
            "source-validation \"off\"",
            "source-validation \"off\"\n    wan-interface \"\"",
            1,
        ))
        .unwrap_err();
        assert_eq!(error.stage(), "config_lan");
    }

    #[test]
    fn proxy_without_lan_is_a_warning_not_a_refusal() {
        let text = format!("{BASE}proxy {{ default \"reject\"; }}\n");
        let config = Config::parse(&text).unwrap();
        let codes: Vec<_> = config.warnings().into_iter().map(|w| w.code).collect();
        assert_eq!(codes, ["proxy_without_lan"]);
    }

    #[test]
    fn weighted_degradation_is_a_warning_not_a_refusal() {
        let weighted = r#"
uplink "a" {
    priority 1
    weight 1
    wan { interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1"; ipv6 #true; }
}
"#;
        let forwarding_only = format!(
            "{BASE}{weighted}lan {{ enabled #true; interface \"eth1\"; address \"10.14.0.1/24\"; \
             lease-path \"/run/loimi/leases.toml\"; masquerade #false; }}\n"
        );
        let config = Config::parse(&forwarding_only).unwrap();
        let codes: Vec<_> = config.warnings().into_iter().map(|w| w.code).collect();
        assert_eq!(codes, ["weighted_nat_unavailable"], "{codes:?}");
        // Weighted IPv6 without an enabled LAN is the other gap, and the IPv4
        // configuration above remains valid.
        let no_lan = Config::parse(&format!("{BASE}{weighted}")).unwrap();
        let codes: Vec<_> = no_lan.warnings().into_iter().map(|w| w.code).collect();
        assert_eq!(
            codes,
            ["weighted_ipv6_unavailable", "ipv6_without_lan"],
            "{codes:?}"
        );
        // A single static WAN asking for IPv6 with no enabled LAN reports the
        // same unavailable half instead of failing the whole file.
        let single = Config::parse(&format!(
            "{BASE}wan {{ interface \"wan0\"; address \"192.0.2.2/24\"; gateway \"192.0.2.1\"; ipv6 #true; }}\n"
        ))
        .unwrap();
        let codes: Vec<_> = single.warnings().into_iter().map(|w| w.code).collect();
        assert_eq!(codes, ["ipv6_without_lan"], "{codes:?}");
        let with_lan = Config::parse(&format!(
            "{BASE}wan {{ interface \"wan0\"; address \"192.0.2.2/24\"; gateway \"192.0.2.1\"; ipv6 #true; }}\nlan {{ enabled #true; interface \"eth1\"; address \"10.14.0.1/24\"; lease-path \"/run/loimi/leases.toml\"; }}\n"
        ))
        .unwrap();
        assert!(with_lan.warnings().is_empty(), "{:?}", with_lan.warnings());
        // A plain weighted deployment with an enabled LAN and IPv4 only has none.
        let clean = Config::parse(&format!(
            "{BASE}uplink \"a\" {{ priority 1; weight 1; wan {{ interface \"wan0\"; address \"192.0.2.2/24\"; gateway \"192.0.2.1\"; }} }}\nlan {{ enabled #true; interface \"eth1\"; address \"10.14.0.1/24\"; lease-path \"/run/loimi/leases.toml\"; }}\n"
        ))
        .unwrap();
        assert!(clean.warnings().is_empty(), "{:?}", clean.warnings());
    }

    #[test]
    fn proxy_runtime_issues_are_warnings_not_refusals() {
        // A fake-ip filter without a range is a per-rule shape the proxy reports
        // as unavailable at start (P2-12); it must not make the whole config
        // invalid. The hard structural checks (unknown node, empty chain) stay.
        let text =
            format!("{BASE}proxy {{ default \"reject\"; fake-ip-filter \"bypass.example\"; }}\n");
        let config = Config::parse(&text).unwrap_or_else(|error| panic!("{error}"));
        let warnings = config.warnings();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "proxy_without_lan"),
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.code == "proxy_runtime_issue"
                    && warning.message.contains("fake-ip-range")),
            "{warnings:?}"
        );
    }

    #[test]
    fn loopback_may_stay_plaintext_or_enable_tls() {
        let plain = Config::parse(BASE).unwrap();
        assert!(plain.management.tls.is_none());
        let tls = with_management("    tls {}").unwrap();
        assert!(tls.management.tls.is_some());
        // The empty block round-trips: TLS is on, nothing else is claimed.
        let text = tls.to_kdl().unwrap();
        assert!(text.contains("tls {\n    }"), "{text}");
        assert_eq!(Config::parse(&text).unwrap(), tls);
    }

    #[test]
    fn management_tls_fields_are_validated() {
        for (fields, stage) in [
            ("    tls { cert-file \"/tmp/c.pem\"; }", "config_tls"),
            ("    tls { key-file \"/tmp/k.pem\"; }", "config_tls"),
            (
                "    tls { cert-file \"\"; key-file \"/tmp/k.pem\"; }",
                "config_tls",
            ),
            ("    tls { server-name \"  \"; }", "config_tls"),
            ("    tls { ca-file \"\"; }", "config_tls"),
        ] {
            let error = with_management(fields).unwrap_err();
            assert_eq!(error.stage(), stage, "{fields}");
        }
        let external = with_management(
            "    tls { cert-file \"/tmp/c.pem\"; key-file \"/tmp/k.pem\"; server-name \"gw.example\"; ca-file \"/tmp/ca.pem\"; }",
        )
        .unwrap();
        let tls = external.management.tls.as_ref().unwrap();
        assert_eq!(
            tls.cert_file.as_deref(),
            Some(std::path::Path::new("/tmp/c.pem"))
        );
        assert_eq!(
            tls.ca_file.as_deref(),
            Some(std::path::Path::new("/tmp/ca.pem"))
        );
    }

    #[test]
    fn state_dir_and_public_url_are_validated() {
        let state = with_management("    state-dir \"/var/lib/loomi/management\"").unwrap();
        assert_eq!(
            state.management.state_dir.as_deref(),
            Some(std::path::Path::new("/var/lib/loomi/management"))
        );
        for (fields, stage) in [
            ("    state-dir \"relative/state\"", "config_state_dir"),
            ("    state-dir \"\"", "config_state_dir"),
            ("    public-url \"ftp://gw.example\"", "config_public_url"),
            (
                "    public-url \"https://user:pw@gw.example\"",
                "config_public_url",
            ),
            (
                "    public-url \"https://gw.example/?x=1\"",
                "config_public_url",
            ),
            ("    public-url \"not a url\"", "config_public_url"),
        ] {
            let error = with_management(fields).unwrap_err();
            assert_eq!(error.stage(), stage, "{fields}");
        }
        let public = with_management("    public-url \"https://gw.example:8787\"").unwrap();
        assert_eq!(
            public.management.public_url.as_deref(),
            Some("https://gw.example:8787")
        );
    }

    #[test]
    fn subscription_store_requires_absolute_path_inside_proxy() {
        let lan = r#"lan {
    enabled #true
    interface "lan0"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/tmp/leases.toml"
}
"#;
        let good = format!(
            "{BASE}{lan}proxy {{ default \"reject\"; subscription-store \"/var/lib/loomi/subscriptions.kdl\"; }}"
        );
        let config = Config::parse(&good).unwrap();
        assert_eq!(
            config.proxy.as_ref().unwrap().subscription_store.as_deref(),
            Some(std::path::Path::new("/var/lib/loomi/subscriptions.kdl"))
        );
        assert_eq!(Config::parse(&config.to_kdl().unwrap()).unwrap(), config);
        for bad in [
            "subscription-store \"relative.kdl\"",
            "subscription-store \"\"",
        ] {
            let text = format!("{BASE}{lan}proxy {{ default \"reject\"; {bad}; }}");
            let error = Config::parse(&text).unwrap_err();
            assert_eq!(error.stage(), "config_proxy", "{bad}");
        }
    }

    fn with_wan(body: &str) -> Result<Config, Error> {
        Config::parse(&format!("{BASE}wan {{ {body} }}"))
    }

    #[test]
    fn pppoe_requires_private_device_and_credentials() {
        let good = with_wan(
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "account@isp"; password "p\"w \\ secret";"#,
        )
        .unwrap();
        let wan = good.wan.as_ref().unwrap();
        assert_eq!(wan.device.as_deref(), Some("eth1"));
        assert_eq!(wan.username.as_deref(), Some("account@isp"));
        assert_eq!(wan.password.as_deref(), Some("p\"w \\ secret"));
        let text = good.to_kdl().unwrap();
        assert!(text.contains("password \"p\\\"w \\\\ secret\""), "{text}");
        assert_eq!(Config::parse(&text).unwrap(), good);
        // Secret values never reach Debug output.
        let debug = format!("{wan:?}");
        assert!(
            !debug.contains("account@isp")
                && !debug.contains("secret")
                && debug.contains("<redacted>")
        );
        assert!(!format!("{good:?}").contains("secret"));

        for body in [
            r#"interface "ppp0"; mode "pppoe"; username "u"; password "p";"#,
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; password "p";"#,
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "u";"#,
            r#"interface "ppp0"; mode "pppoe"; device "ppp0"; username "u"; password "p";"#,
            r#"interface "ppp0"; mode "pppoe"; device "lo"; username "u"; password "p";"#,
            r#"interface "ppp0"; mode "pppoe"; device "eth 1"; username "u"; password "p";"#,
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "bad user"; password "p";"#,
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "u"; password "";"#,
            "interface \"ppp0\"; mode \"pppoe\"; device \"eth1\"; username \"u\"; password \"bad\\npassword\";",
            r#"interface "wan0"; mode "dhcp"; device "eth1";"#,
            r#"interface "wan0"; mode "dhcp"; username "u";"#,
            r#"interface "wan0"; mode "dhcp"; password "p";"#,
            r#"interface "wan0"; mode "static"; address "192.0.2.2/24"; gateway "192.0.2.1"; device "eth1";"#,
        ] {
            let error = with_wan(body).unwrap_err();
            assert_eq!(error.stage(), "config_wan", "{body}: {error}");
            assert!(!error.to_string().contains("secret"), "{body}");
        }
        assert!(with_wan(r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "bad user"; password "secret""#)
            .unwrap_err()
            .to_string()
            .find("bad user")
            .is_none());
        // Length limits mirror pppd's +ua reader.
        let long_user = "u".repeat(crate::pppoe::USERNAME_MAX);
        assert!(with_wan(&format!(
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "{long_user}"; password "p";"#
        ))
        .is_ok());
        let long_password = "p".repeat(crate::pppoe::PASSWORD_MAX);
        assert!(with_wan(&format!(
            r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "u"; password "{long_password}";"#
        ))
        .is_ok());
        for (user, password) in [
            ("u".repeat(crate::pppoe::USERNAME_MAX + 1), "p".into()),
            ("u".into(), "p".repeat(crate::pppoe::PASSWORD_MAX + 1)),
        ] {
            assert!(
                with_wan(&format!(
                    r#"interface "ppp0"; mode "pppoe"; device "eth1"; username "{user}"; password "{password}";"#
                ))
                .is_err()
            );
        }
        // The removed peers-file reference is an unknown node, not an alias.
        let error = with_wan(r#"interface "ppp0"; mode "pppoe"; peer "provider";"#).unwrap_err();
        assert_eq!(error.stage(), "config_parse");
        // The physical device may not be the LAN interface either.
        let lan = format!(
            "{BASE}lan {{
    enabled #true
    interface \"lan0\"
    address \"10.14.0.1/24\"
    pool-start \"10.14.0.100\"
    pool-end \"10.14.0.110\"
    lease-path \"/tmp/leases.toml\"
}}
wan {{ interface \"ppp0\"; mode \"pppoe\"; device \"lan0\"; username \"u\"; password \"secret\"; }}"
        );
        let error = Config::parse(&lan).unwrap_err();
        assert_eq!(error.stage(), "config_wan");
        assert!(error.message().contains("lan.interface"));
        assert!(!error.to_string().contains("secret"));
    }
}
