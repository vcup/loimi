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
    #[serde(default)]
    pub lan: LanConfig,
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
    /// Whether this slice asks for address rewriting. Defaults to `false`, which
    /// is the only default that can start on the default backend: `nat_backend`
    /// defaults to `none`, and a slice that rewrites nothing is a supported
    /// configuration rather than a degraded one. Rewriting must therefore be
    /// asked for explicitly, and a rewriting backend named without
    /// `masquerade = true` is refused at this stage (see
    /// [`LanConfig::validate_nat_backend`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub masquerade: Option<bool>,
    /// Which backend rewrites addresses: `"none"` (default) or `"netfilter"`.
    ///
    /// `"netfilter"` is an **escape hatch and a test reference**, not the
    /// production path, and it must be compiled in (`--features nat-netfilter`).
    /// `"ebpf"` is the v0.3.1 datapath and is refused by name here rather than
    /// silently substituted. No value is ever silently swapped for another
    /// backend: the whole point of the field is that the operator's choice is
    /// what runs, or a named refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nat_backend: Option<String>,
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
        self.lan.validate()?;
        Ok(())
    }
}

impl LanConfig {
    /// Validates the `[lan]` section. Every failure is named at the config
    /// stage so `lan::LanPlan::from_config` never has to guess intent.
    pub fn validate(&self) -> Result<(), Error> {
        let names = [
            ("lan.interface", self.interface.as_deref()),
            ("lan.address", self.address.as_deref()),
            ("lan.pool_start", self.pool_start.as_deref()),
            ("lan.pool_end", self.pool_end.as_deref()),
        ];
        if !self.enabled {
            // A disabled section is inert: every field is rejected, not only the
            // four required ones. A stray `dns_listen` or `masquerade` next to
            // `enabled = false` reads as configuration the operator expects to be
            // honoured, and honoring nothing while accepting the field is how a
            // half-configured gateway gets past review.
            let stray = [
                ("lan.interface", self.interface.as_deref()),
                ("lan.address", self.address.as_deref()),
                ("lan.pool_start", self.pool_start.as_deref()),
                ("lan.pool_end", self.pool_end.as_deref()),
                (
                    "lan.lease_path",
                    self.lease_path.to_str().filter(|text| !text.is_empty()),
                ),
                (
                    "lan.forwarding_state_path",
                    self.forwarding_state_path
                        .as_deref()
                        .and_then(|path| path.to_str())
                        .filter(|text| !text.is_empty()),
                ),
            ];
            for (label, value) in stray {
                if value.is_some() {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} is set while lan.enabled = false"),
                    ));
                }
            }
            let numeric = [
                ("lan.lease_seconds", self.lease_seconds),
                ("lan.offer_seconds", self.offer_seconds),
                ("lan.quarantine_seconds", self.quarantine_seconds),
                ("lan.dns_timeout_ms", self.dns_timeout_ms),
            ];
            for (label, value) in numeric {
                if value.is_some() {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} is set while lan.enabled = false"),
                    ));
                }
            }
            if self.dns_listen.is_some() {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns_listen is set while lan.enabled = false",
                ));
            }
            if !self.dns_upstreams.is_empty() {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns_upstreams is set while lan.enabled = false",
                ));
            }
            if self.masquerade.is_some() {
                return Err(Error::new(
                    "config_lan",
                    "lan.masquerade is set while lan.enabled = false",
                ));
            }
            if self.nat_backend.is_some() {
                return Err(Error::new(
                    "config_lan",
                    "lan.nat_backend is set while lan.enabled = false",
                ));
            }
            if self.source_validation.is_some() {
                return Err(Error::new(
                    "config_lan",
                    "lan.source_validation is set while lan.enabled = false",
                ));
            }
            if self.wan_interface.is_some() {
                return Err(Error::new(
                    "config_lan",
                    "lan.wan_interface is set while lan.enabled = false",
                ));
            }
            return Ok(());
        }
        for (label, value) in names {
            match value {
                None => {
                    return Err(Error::new(
                        "config_lan",
                        format!("{label} is required when lan.enabled = true"),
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
                "lan.lease_path is required when lan.enabled = true",
            ));
        }
        // A relative lease path is refused at the configuration boundary, not
        // resolved. The lease file is this slice's *identity*: the cross-process
        // lock is `<lease_path>.lock` and the netfilter owner comment carries a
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
                    "lan.lease_path must be absolute when lan.enabled = true: \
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
                    "lan.lease_path must name a file, not a directory: {}",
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
                    "lan.forwarding_state_path must not be empty",
                ));
            }
            if !state_path.is_absolute() {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.forwarding_state_path must be absolute when configured: \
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
                        "lan.forwarding_state_path must name a file, not a directory: {}",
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
        let pool_start: std::net::Ipv4Addr = self
            .pool_start
            .as_deref()
            .unwrap_or_default()
            .parse()
            .map_err(|_| Error::new("config_lan", "lan.pool_start is not a valid IPv4 address"))?;
        let pool_end: std::net::Ipv4Addr = self
            .pool_end
            .as_deref()
            .unwrap_or_default()
            .parse()
            .map_err(|_| Error::new("config_lan", "lan.pool_end is not a valid IPv4 address"))?;
        if pool_start > pool_end {
            return Err(Error::new(
                "config_lan",
                "lan.pool_start must not be greater than lan.pool_end",
            ));
        }
        for (label, value) in [("lan.pool_start", pool_start), ("lan.pool_end", pool_end)] {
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
        let capacity = u32::from(pool_end) - u32::from(pool_start) + 1;
        if capacity < 2 {
            return Err(Error::new(
                "config_lan",
                "lan pool must hold at least two addresses",
            ));
        }
        for (label, value, min, max) in [
            (
                "lan.lease_seconds",
                self.lease_seconds,
                crate::lan::plan::MIN_LEASE_SECONDS,
                crate::lan::plan::MAX_LEASE_SECONDS,
            ),
            (
                "lan.offer_seconds",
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
        if let Some(lease) = self.lease_seconds
            && let Some(offer) = self.offer_seconds
            && offer >= lease
        {
            return Err(Error::new(
                "config_lan",
                "lan.offer_seconds must be smaller than lan.lease_seconds",
            ));
        }
        if self
            .quarantine_seconds
            .is_some_and(|value| value == 0 || value > 86_400)
        {
            return Err(Error::new(
                "config_lan",
                "lan.quarantine_seconds must be between 1 and 86400",
            ));
        }
        if let Some(listen) = self.dns_listen {
            if listen.port() == 0 {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns_listen port must not be zero",
                ));
            }
            if listen.ip() != std::net::IpAddr::V4(gateway) {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns_listen must name the LAN gateway address",
                ));
            }
        }
        let mut seen = HashSet::new();
        for upstream in &self.dns_upstreams {
            if upstream.port() == 0 {
                return Err(Error::new(
                    "config_lan",
                    "lan.dns_upstreams port must not be zero",
                ));
            }
            if !seen.insert(*upstream) {
                return Err(Error::new(
                    "config_lan",
                    "duplicate address in lan.dns_upstreams",
                ));
            }
        }
        if self
            .dns_timeout_ms
            .is_some_and(|value| value == 0 || value > 60_000)
        {
            return Err(Error::new(
                "config_lan",
                "lan.dns_timeout_ms must be between 1 and 60000",
            ));
        }
        self.validate_nat_backend()?;
        self.validate_source_validation()?;
        Ok(())
    }

    /// Validates `[lan].source_validation` and `[lan].wan_interface`.
    ///
    /// Four refusals, all at the configuration stage:
    ///
    /// * an unknown policy word — `"rp_filter"` and `"off"` are the whole set;
    /// * a `wan_interface` element that is empty or carries whitespace, because an
    ///   interface name is a path component under `conf/` and a half-written name
    ///   would address a different sysctl;
    /// * the **LAN ingress** named as a WAN interface, which would make the gateway
    ///   strictly filter its own DHCP/DNS and every asymmetric LAN client — the
    ///   measurement in [`crate::lan::source_validation`] shows a routed LAN client
    ///   being dropped by exactly that write;
    /// * `"off"` **combined** with `wan_interface`, which reads as an intention to
    ///   protect that a later reader would believe.
    ///
    /// `"rp_filter"` with no `wan_interface` is not refused here: it is a plan that
    /// starts and reports the named gap ([`crate::lan::source_validation::UNCONFIGURED`]),
    /// because a LAN-only namespace is a real deployment and a start refusal would
    /// make the gap impossible to observe from a running gateway.
    fn validate_source_validation(&self) -> Result<(), Error> {
        let policy = crate::lan::source_validation::SourceValidationPolicy::parse(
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
                "lan.wan_interface is empty: either name the ingress untrusted traffic arrives on, \
                 or omit the field entirely — an empty list under \"auto\" would resolve to no \
                 source validation while looking configured",
            )
            .with_kind("invalid_lan_config"));
        }
        if !policy.asks_for_check() {
            return Err(Error::new(
                "config_lan",
                format!(
                    "lan.wan_interface is set while lan.source_validation = {:?}: naming the \
                     ingress implies the reverse-path check, and \"off\" says it is not done. \
                     Set lan.source_validation = \"rp_filter\" or remove the interface list",
                    policy.as_str()
                ),
            )
            .with_kind("invalid_lan_config"));
        }
        let mut seen = HashSet::new();
        for interface in interfaces {
            if interface.trim().is_empty() || interface.chars().any(char::is_whitespace) {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.wan_interface contains {interface:?}, which is not an interface name: \
                         an empty or whitespace-bearing entry would address no sysctl (or another \
                         one) while looking configured"
                    ),
                )
                .with_kind("invalid_lan_config"));
            }
            if interface == crate::lan::source_validation::LOOPBACK {
                return Err(Error::new(
                    "config_lan",
                    "lan.wan_interface must not name \"lo\": forwarded traffic never arrives \
                     through the loopback, so a strict setting there protects nothing and would \
                     only look configured",
                )
                .with_kind("invalid_lan_config"));
            }
            if self.interface.as_deref() == Some(interface.as_str()) {
                return Err(Error::new(
                    "config_lan",
                    format!(
                        "lan.wan_interface names {interface:?}, which is also lan.interface: the \
                         LAN ingress is never made strict because a routed LAN client reaches this \
                         gateway through a reverse path that leaves elsewhere, and strict \
                         filtering drops it. Name the untrusted uplink instead"
                    ),
                )
                .with_kind("invalid_lan_config"));
            }
            if !seen.insert(interface.clone()) {
                return Err(
                    Error::new("config_lan", "duplicate interface in lan.wan_interface")
                        .with_kind("invalid_lan_config"),
                );
            }
        }
        Ok(())
    }

    /// Validates `[lan].nat_backend`.
    ///
    /// Three refusals, all named at the configuration stage:
    ///
    /// * an unknown word — including `"ebpf"`, which is named specifically
    ///   because it is planned for v0.3.1 and a generic "unknown backend" would
    ///   read as a typo;
    /// * a backend this build does not contain (`nat_backend_not_compiled`). The
    ///   build decision is reported as a build decision, not as a host
    ///   capability the operator might chase by installing a kernel module;
    /// * a rewriting backend without an explicit `masquerade = true`: the backend
    ///   exists to rewrite addresses, so naming one while `masquerade` is `false`
    ///   *or absent* would let an operator believe a backend they disabled is
    ///   loading. Both spellings are refused, and they are refused apart because
    ///   the fix differs — `false` must be changed, an omitted field must be
    ///   written. (The backend field itself is optional and defaults to `none`,
    ///   which is *not* a refusal: the default is a fact about this build, not a
    ///   claim about a disabled feature. `masquerade` likewise defaults to
    ///   `false`, so the two defaults agree and a bare slice forwards.)
    fn validate_nat_backend(&self) -> Result<(), Error> {
        let Some(configured) = self.nat_backend.as_deref() else {
            return Ok(());
        };
        let kind = crate::lan::backend::NatBackendKind::parse(configured)?;
        if !crate::lan::backend::is_compiled(kind) {
            return Err(Error::new(
                "config_lan",
                format!(
                    "lan.nat_backend = {configured:?} is not compiled into this build; \
                     rebuild with --features nat-netfilter, or use \
                     lan.nat_backend = \"none\" (forward only)"
                ),
            )
            .with_kind("nat_backend_not_compiled"));
        }
        if matches!(kind, crate::lan::backend::NatBackendKind::None) {
            return Ok(());
        }
        // A rewriting backend must be asked for *explicitly*: `masquerade` defaults
        // to `false`, so an omitted field means "no rewriting", and loading a
        // rewriting backend under that declaration is the same contradiction as
        // writing `false` by hand.
        match self.masquerade {
            Some(true) => Ok(()),
            Some(false) => Err(Error::new(
                "config_lan",
                format!(
                    "lan.nat_backend = {configured:?} is set while lan.masquerade = false: a NAT \
                     backend that is not allowed to rewrite addresses must not be configured"
                ),
            )
            .with_kind("invalid_lan_config")),
            None => Err(Error::new(
                "config_lan",
                format!(
                    "lan.nat_backend = {configured:?} requires an explicit lan.masquerade = true: \
                     masquerade defaults to false (forward without rewriting), and a rewriting \
                     backend that is not asked to rewrite is a contradiction rather than a \
                     configuration"
                ),
            )
            .with_kind("invalid_lan_config")),
        }
    }
}
