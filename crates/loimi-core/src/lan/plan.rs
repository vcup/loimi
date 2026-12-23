//! Pure LAN configuration plan.
//!
//! `LanPlan::from_config` performs no kernel or filesystem work: it derives the
//! subnet, pool, listen addresses and lease timing from a validated [`Config`].
//! Validation lives in `config::LanConfig::validate` so every failure is named
//! at the configuration stage (`config_lan`) instead of surfacing later as a
//! partially-started service.

use crate::{
    Error,
    config::Config,
    lan::{
        netns::{NetnsIdentity, NetnsProbe, ProcNetns},
        source_validation::{AUTO, SourceValidationPolicy, UNCONFIGURED},
    },
};
use serde::Serialize;
use std::{
    fmt,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};

pub const DEFAULT_LEASE_SECONDS: u64 = 3_600;
pub const DEFAULT_OFFER_SECONDS: u64 = 120;
pub const DEFAULT_QUARANTINE_SECONDS: u64 = 300;
pub const DEFAULT_DNS_TIMEOUT_MS: u64 = 2_000;
pub const MIN_LEASE_SECONDS: u64 = 60;
pub const MAX_LEASE_SECONDS: u64 = 7 * 24 * 3_600;
pub const MIN_OFFER_SECONDS: u64 = 30;
pub const MAX_OFFER_SECONDS: u64 = 3_600;

/// DHCP server port, fixed by the protocol.
pub const DHCP_SERVER_PORT: u16 = 67;
/// DNS port, fixed by the protocol.
pub const DNS_PORT: u16 = 53;

fn network_mask(prefixlen: u8) -> u32 {
    if prefixlen == 0 {
        0
    } else {
        u32::MAX << (32 - prefixlen)
    }
}

fn mask_for(prefixlen: u8) -> Ipv4Addr {
    Ipv4Addr::from(network_mask(prefixlen))
}

/// Network and broadcast address for `address/prefixlen`.
pub fn subnet(address: Ipv4Addr, prefixlen: u8) -> (Ipv4Addr, Ipv4Addr) {
    let mask = network_mask(prefixlen);
    let network = u32::from(address) & mask;
    let broadcast = network | !mask;
    (Ipv4Addr::from(network), Ipv4Addr::from(broadcast))
}

fn lan_error(message: impl Into<String>) -> Error {
    Error::new("config_lan", message).with_kind("invalid_lan_config")
}

/// Inclusive pool of leaseable addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressPool {
    start: Ipv4Addr,
    end: Ipv4Addr,
    network: Ipv4Addr,
    broadcast: Ipv4Addr,
    prefixlen: u8,
}

impl AddressPool {
    pub fn new(
        start: Ipv4Addr,
        end: Ipv4Addr,
        network: Ipv4Addr,
        broadcast: Ipv4Addr,
        prefixlen: u8,
    ) -> Result<Self, Error> {
        if start > end {
            return Err(lan_error(
                "lan.pool-start must not be greater than lan.pool-end",
            ));
        }
        let (expected_network, expected_broadcast) = subnet(network, prefixlen);
        if expected_network != network || expected_broadcast != broadcast {
            return Err(lan_error("lan pool subnet is inconsistent"));
        }
        for (label, address) in [("pool_start", start), ("pool_end", end)] {
            if address < network || address > broadcast {
                return Err(lan_error(format!(
                    "lan.{label} {address} is outside lan.address subnet"
                )));
            }
            if address == network || address == broadcast {
                return Err(lan_error(format!(
                    "lan.{label} {address} is the network or broadcast address"
                )));
            }
        }
        Ok(Self {
            start,
            end,
            network,
            broadcast,
            prefixlen,
        })
    }

    pub fn start(&self) -> Ipv4Addr {
        self.start
    }
    pub fn end(&self) -> Ipv4Addr {
        self.end
    }
    pub fn network(&self) -> Ipv4Addr {
        self.network
    }
    pub fn broadcast(&self) -> Ipv4Addr {
        self.broadcast
    }
    pub fn prefixlen(&self) -> u8 {
        self.prefixlen
    }
    pub fn mask(&self) -> Ipv4Addr {
        mask_for(self.prefixlen)
    }

    /// Number of addresses the pool can hand out.
    pub fn capacity(&self) -> usize {
        (u32::from(self.end) - u32::from(self.start) + 1) as usize
    }

    /// True when `address` is inside the pool and is not the network or
    /// broadcast address.
    pub fn leaseable(&self, address: Ipv4Addr) -> bool {
        address >= self.start
            && address <= self.end
            && address != self.network
            && address != self.broadcast
    }

    pub fn iter(&self) -> AddressPoolIter {
        AddressPoolIter {
            next: Some(self.start),
            end: self.end,
        }
    }
}

impl fmt::Display for AddressPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.start, self.end)
    }
}

pub struct AddressPoolIter {
    next: Option<Ipv4Addr>,
    end: Ipv4Addr,
}

impl Iterator for AddressPoolIter {
    type Item = Ipv4Addr;

    fn next(&mut self) -> Option<Ipv4Addr> {
        let current = self.next?;
        let value = u32::from(current);
        let now = if current >= self.end {
            None
        } else {
            Some(Ipv4Addr::from(value + 1))
        };
        self.next = now;
        Some(current)
    }
}

/// Everything the LAN services need from configuration, with no side effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanPlan {
    interface: String,
    gateway: Ipv4Addr,
    prefixlen: u8,
    pool: AddressPool,
    lease_seconds: u64,
    offer_seconds: u64,
    quarantine_seconds: u64,
    lease_path: PathBuf,
    /// The network namespace this plan acts in. Resolved once, here, because the
    /// record paths are derived from it and a later read could disagree across a
    /// `setns(2)` — see [`crate::lan::netns`] for why the plan is where this read
    /// belongs and what it costs.
    netns: NetnsIdentity,
    forwarding_state_path: PathBuf,
    dns_listen: SocketAddr,
    dns_upstreams: Vec<SocketAddr>,
    dns_timeout_ms: u64,
    masquerade: bool,
    pub(super) tcx_order: crate::config::TcxOrder,
    pub(super) nat_wans: Vec<(String, Option<Ipv4Addr>)>,
    /// The policy word **as configured** (`auto`, `rp_filter` or `off`). Kept apart
    /// from the resolved value because a reader must be able to tell "asked for
    /// auto, resolved to strict" from "asked for strict".
    configured_source_validation: SourceValidationPolicy,
    /// The policy this plan will **attempt**, i.e. `configured` with `auto`
    /// resolved against the usable ingress. Never `Auto`: a plan always knows what
    /// it is going to do.
    source_validation: SourceValidationPolicy,
    wan_interfaces: Vec<String>,
}

/// Serializable projection of [`LanPlan`] for status and evidence surfaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LanPlanView {
    pub interface: String,
    pub gateway: String,
    pub prefixlen: u8,
    pub lan_cidr: String,
    pub pool_start: String,
    pub pool_end: String,
    pub pool_capacity: usize,
    pub lease_seconds: u64,
    pub offer_seconds: u64,
    pub dns_listen: String,
    pub dns_upstreams: Vec<String>,
    pub masquerade: bool,
    pub tcx_order: crate::config::TcxOrder,
    pub lease_path: String,
    /// Where this network namespace keeps the forwarding ownership record. Not a
    /// per-slice path: see [`crate::lan::forwarding`] for why the record is global
    /// and the lease path is only the *identity* written into it.
    pub forwarding_state_path: String,
    /// The source-validation policy **as configured**: `auto` (default — validate
    /// whenever an ingress is named), `rp_filter`, or `off` (the P0-A gap, stated
    /// rather than hidden).
    pub source_validation: &'static str,
    /// What `source_validation` **resolves to** for this plan: `rp_filter` or
    /// `off`. This is the field a reader must branch on to know what the gateway
    /// will attempt; `source_validation` alone does not answer it, because `auto`
    /// answers differently depending on whether an ingress is named.
    pub source_validation_resolved: &'static str,
    /// The configured ingress interfaces the policy applies to. Empty with a
    /// resolved policy of `rp_filter` is the named gap
    /// [`crate::lan::source_validation::UNCONFIGURED`], never a silent no-op.
    pub wan_interfaces: Vec<String>,
}

impl LanPlan {
    /// `Ok(None)` when the LAN slice is disabled; errors are named `config_lan`.
    ///
    /// Reads this process's network namespace through `/proc`, because the default
    /// record paths are per namespace and a plan that did not know its namespace
    /// could not name them. That read is the one filesystem effect of an otherwise
    /// pure contract, and it fails closed with [`crate::lan::netns::UNREADABLE`]:
    /// there is no path-derived fallback, because a fallback is the shared record
    /// B7 reported. See [`Self::from_config_in`] for the seam.
    pub fn from_config(config: &Config) -> Result<Option<Self>, Error> {
        Self::from_config_in(config, &ProcNetns::system())
    }

    /// The same, with the namespace read through `probe`.
    ///
    /// A *disabled* slice never reads the namespace: it owns no record, so a host
    /// without `/proc` can still parse and validate a configuration whose LAN
    /// section is off. That ordering is what keeps the namespace read a fact about
    /// the slice rather than about the parser.
    pub fn from_config_in(config: &Config, probe: &dyn NetnsProbe) -> Result<Option<Self>, Error> {
        config.lan.validate()?;
        if !config.lan.enabled {
            return Ok(None);
        }
        let lan = &config.lan;
        let mut wan_interfaces = lan.wan_interface.clone().unwrap_or_default();
        let mut nat_wans = Vec::new();
        if let Some(wan) = &config.wan {
            nat_wans.push((wan.interface.clone(), None));
        } else if config.uplinks.iter().any(|u| u.weight.is_some()) {
            for link in &config.uplinks {
                if !wan_interfaces.contains(&link.wan.interface) {
                    wan_interfaces.push(link.wan.interface.clone());
                }
                let address = link.wan.weighted_address()?;
                nat_wans.push((link.wan.interface.clone(), Some(address)));
            }
        }
        let address = lan
            .address
            .as_deref()
            .ok_or_else(|| lan_error("lan.address is required when lan.enabled = true"))?;
        let (raw_address, raw_prefix) = address
            .split_once('/')
            .ok_or_else(|| lan_error("lan.address must include /prefix"))?;
        let gateway: Ipv4Addr = raw_address
            .parse()
            .map_err(|_| lan_error("lan.address is not a valid IPv4 address"))?;
        let prefixlen: u8 = raw_prefix
            .parse()
            .map_err(|_| lan_error("lan.address prefix length is invalid"))?;
        let (network, broadcast) = subnet(gateway, prefixlen);
        // An explicit pool wins. When both ends are omitted the pool is derived
        // from `lan.address`: the larger contiguous host range that excludes the
        // network, broadcast and gateway addresses. It never leaves the subnet,
        // and a prefix with no address left after the exclusions is refused by
        // name instead of starting a DHCP server that can hand out nothing.
        let pool = match (lan.pool_start.as_deref(), lan.pool_end.as_deref()) {
            (Some(start), Some(end)) => {
                let pool = AddressPool::new(
                    parse_required(Some(start), "lan.pool-start")?,
                    parse_required(Some(end), "lan.pool-end")?,
                    network,
                    broadcast,
                    prefixlen,
                )?;
                if gateway >= pool.start() && gateway <= pool.end() {
                    return Err(lan_error(
                        "lan.pool-start/lan.pool-end must not include the gateway address",
                    ));
                }
                pool
            }
            (None, None) => {
                let (start, end) = derived_pool_bounds(gateway, prefixlen)?;
                AddressPool::new(start, end, network, broadcast, prefixlen)?
            }
            (Some(_), None) => {
                return Err(lan_error(
                    "lan.pool-end is required when lan.pool-start is set",
                ));
            }
            (None, Some(_)) => {
                return Err(lan_error(
                    "lan.pool-start is required when lan.pool-end is set",
                ));
            }
        };
        let dns_listen = lan
            .dns_listen
            .unwrap_or_else(|| SocketAddr::from((gateway, DNS_PORT)));
        if dns_listen.port() == 0 || dns_listen.ip() != std::net::IpAddr::V4(gateway) {
            return Err(lan_error(
                "lan.dns-listen must name the LAN gateway address and a non-zero port",
            ));
        }
        let dns_upstreams = if lan.dns_upstreams.is_empty() {
            config.dns.upstreams.clone()
        } else {
            lan.dns_upstreams.clone()
        };
        // Compare effective endpoints, including IPv4-mapped IPv6 aliases.
        if dns_upstreams
            .iter()
            .chain(config.dns.routes.iter().flat_map(|route| &route.upstreams))
            .chain(config.dns.learned_devices.iter().map(|(addr, _)| addr))
            .any(|addr| {
                addr.port() == dns_listen.port() && addr.ip().to_canonical() == dns_listen.ip()
            })
        {
            return Err(lan_error(
                "DNS upstream must not point to the LAN DNS listener",
            ));
        }
        let netns = probe.identity()?;
        Ok(Some(Self {
            interface: lan
                .interface
                .clone()
                .ok_or_else(|| lan_error("lan.interface is required when lan.enabled = true"))?,
            gateway,
            prefixlen,
            pool,
            lease_seconds: lan.lease_seconds.unwrap_or(DEFAULT_LEASE_SECONDS),
            offer_seconds: lan.offer_seconds.unwrap_or(DEFAULT_OFFER_SECONDS),
            quarantine_seconds: lan.quarantine_seconds.unwrap_or(DEFAULT_QUARANTINE_SECONDS),
            lease_path: lan.lease_path.clone(),
            // The default is **this namespace's** record. A configured path is the
            // operator's deliberate choice and is kept verbatim; the record still
            // carries the namespace, so a path two namespaces can reach is a named
            // refusal rather than a silent adoption (see `forwarding.rs`).
            forwarding_state_path: lan
                .forwarding_state_path
                .clone()
                .unwrap_or_else(|| netns.forwarding_state_path()),
            netns,
            dns_listen,
            dns_upstreams,
            dns_timeout_ms: lan.dns_timeout_ms.unwrap_or(DEFAULT_DNS_TIMEOUT_MS),
            tcx_order: lan.tcx_order,
            masquerade: lan.masquerade.unwrap_or(!nat_wans.is_empty()),
            nat_wans,
            configured_source_validation: SourceValidationPolicy::parse(
                lan.source_validation.as_deref().unwrap_or(AUTO),
            )?,
            // Resolved here, not in `apply`, so the plan is the one place that
            // answers "what will this slice attempt" and a status can report both
            // words from one immutable fact.
            source_validation: SourceValidationPolicy::parse(
                lan.source_validation.as_deref().unwrap_or(AUTO),
            )?
            .resolve(usable_ingress(&wan_interfaces, lan.interface.as_deref())),
            wan_interfaces,
        }))
    }

    pub fn interface(&self) -> &str {
        &self.interface
    }
    pub fn gateway(&self) -> Ipv4Addr {
        self.gateway
    }
    pub fn prefixlen(&self) -> u8 {
        self.prefixlen
    }
    pub fn pool(&self) -> &AddressPool {
        &self.pool
    }
    pub fn lease_seconds(&self) -> u64 {
        self.lease_seconds
    }
    pub fn offer_seconds(&self) -> u64 {
        self.offer_seconds
    }
    pub fn quarantine_seconds(&self) -> u64 {
        self.quarantine_seconds
    }
    pub fn lease_path(&self) -> &Path {
        &self.lease_path
    }
    /// The namespace's forwarding ownership record (one per network namespace).
    pub fn forwarding_state_path(&self) -> &Path {
        &self.forwarding_state_path
    }

    /// The network namespace this plan acts in.
    ///
    /// Carried by the plan rather than read at each use so that every record this
    /// plan's components touch names one namespace: a `setns(2)` between `apply` and
    /// `release` cannot make them disagree.
    pub fn netns(&self) -> &NetnsIdentity {
        &self.netns
    }
    pub fn dns_listen(&self) -> SocketAddr {
        self.dns_listen
    }
    pub fn dns_upstreams(&self) -> &[SocketAddr] {
        &self.dns_upstreams
    }
    pub fn dns_timeout(&self) -> Duration {
        Duration::from_millis(self.dns_timeout_ms)
    }
    pub fn masquerade(&self) -> bool {
        self.masquerade
    }

    pub(super) fn forwarding_only(&self) -> Self {
        Self {
            masquerade: false,
            ..self.clone()
        }
    }
    /// The source-validation policy this plan will **attempt** (`auto` already
    /// resolved). This is the value every backend acts on.
    pub fn source_validation(&self) -> SourceValidationPolicy {
        self.source_validation
    }

    /// The policy word **as configured**, including `auto`. Reported beside the
    /// resolved value so "auto resolved to strict" is distinguishable from
    /// "strict was written".
    pub fn configured_source_validation(&self) -> SourceValidationPolicy {
        self.configured_source_validation
    }
    /// The configured ingress interfaces for source validation.
    pub fn wan_interfaces(&self) -> &[String] {
        &self.wan_interfaces
    }
    /// Where this namespace keeps the source-validation ownership record.
    ///
    /// One record per namespace, beside the forwarding record and for the same
    /// reason: `rp_filter` is per-interface but the interfaces belong to one
    /// namespace, and two slices in it both forward (see
    /// [`crate::lan::source_validation`]).
    ///
    /// Two shapes, and the difference matters:
    ///
    /// * **default** — the forwarding record's directory is
    ///   [`crate::lan::netns::RECORD_DIRECTORY`], so the reverse-path record is that
    ///   directory's [`crate::lan::netns::SOURCE_VALIDATION_PREFIX`] name for this
    ///   namespace's inode. Both records are per namespace, so both names carry the
    ///   namespace.
    /// * **configured** — `lan.forwarding-state-path` is the operator's choice, and
    ///   the reverse-path record sits beside it as `source-validation.toml`. That
    ///   name carries no inode because the operator named the path; the record's own
    ///   `netns_id` field is what makes two namespaces on one such path a refusal
    ///   rather than a shared pre-state.
    pub fn source_validation_state_path(&self) -> PathBuf {
        let parent = self
            .forwarding_state_path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(crate::lan::netns::RECORD_DIRECTORY))
            .to_path_buf();
        if parent == Path::new(crate::lan::netns::RECORD_DIRECTORY) {
            return self.netns.source_validation_state_path();
        }
        parent.join("source-validation.toml")
    }
    /// True when the plan will attempt the reverse-path check but names no
    /// interface it can write: the named gap, never a silent pass.
    ///
    /// Only a **resolved** `rp_filter` can be in this state: `auto` resolves to
    /// `off` when nothing is usable, so a bare section is a decision rather than a
    /// half-configured one.
    pub fn source_validation_unconfigured(&self) -> bool {
        self.source_validation.applies()
            && usable_ingress(&self.wan_interfaces, Some(&self.interface)) == 0
    }
    pub fn source_validation_gap_reason(&self) -> Option<String> {
        self.source_validation_unconfigured().then(|| {
            format!(
                "{UNCONFIGURED}: lan.source-validation resolves to \"{}\" but lan.wan-interface \
                 names no interface this gateway can make strict (LAN ingress {:?} and loopback \
                 are never written), so the reverse-path check (P0-A) is not in place",
                self.source_validation.as_str(),
                self.interface
            )
        })
    }
    pub fn dhcp_bind(&self) -> SocketAddr {
        SocketAddr::from(([0, 0, 0, 0], DHCP_SERVER_PORT))
    }
    pub fn lan_cidr(&self) -> String {
        format!("{}/{}", self.pool.network(), self.prefixlen)
    }
    pub fn view(&self) -> LanPlanView {
        LanPlanView {
            interface: self.interface.clone(),
            gateway: self.gateway.to_string(),
            prefixlen: self.prefixlen,
            lan_cidr: self.lan_cidr(),
            pool_start: self.pool.start().to_string(),
            pool_end: self.pool.end().to_string(),
            pool_capacity: self.pool.capacity(),
            lease_seconds: self.lease_seconds,
            offer_seconds: self.offer_seconds,
            dns_listen: self.dns_listen.to_string(),
            dns_upstreams: self.dns_upstreams.iter().map(ToString::to_string).collect(),
            tcx_order: self.tcx_order,
            masquerade: self.masquerade,
            lease_path: self.lease_path.display().to_string(),
            forwarding_state_path: self.forwarding_state_path.display().to_string(),
            source_validation: self.configured_source_validation.as_str(),
            source_validation_resolved: self.source_validation.as_str(),
            wan_interfaces: self.wan_interfaces.clone(),
        }
    }
}

/// How many of `named` this gateway could actually make strict.
///
/// The same three exclusions the writer applies, kept in one function so the
/// resolution of `auto` and the writer can never disagree: an empty name, `lo`
/// (forwarded traffic never arrives through it), and the LAN ingress itself (a
/// routed LAN client's reverse path legitimately leaves elsewhere, so strict
/// there drops traffic that must be forwarded).
fn usable_ingress(named: &[String], lan: Option<&str>) -> usize {
    named
        .iter()
        .filter(|name| !name.is_empty())
        .filter(|name| name.as_str() != crate::lan::source_validation::LOOPBACK)
        .filter(|name| Some(name.as_str()) != lan)
        .count()
}

fn parse_required(value: Option<&str>, field: &str) -> Result<Ipv4Addr, Error> {
    let text =
        value.ok_or_else(|| lan_error(format!("{field} is required when lan.enabled = true")))?;
    text.parse()
        .map_err(|_| lan_error(format!("{field} is not a valid IPv4 address")))
}

/// The pool a bare `lan.address` implies.
///
/// The derived range is as large as the subnet allows without ever handing out
/// the network address, the broadcast address or the gateway itself: the range
/// `network+1 ..= broadcast-1` minus the gateway. When the gateway sits inside
/// the usable host range, the **larger** of the two remaining sides is chosen so
/// a standard `/24` with gateway `.1` yields `.2 .. .254`; the other side is
/// reported by count, not silently split.
///
/// `network+1 ..= broadcast-1` is empty for `/31` and `/32`, so those prefixes
/// have no address to lease besides the gateway and are refused by name rather
/// than started with an empty pool. A `/30` leaves the one usable host beside the
/// gateway and therefore derives a single-address pool; any other prefix yields
/// at least one address on one side of the gateway.
pub fn derived_pool_bounds(
    gateway: Ipv4Addr,
    prefixlen: u8,
) -> Result<(Ipv4Addr, Ipv4Addr), Error> {
    let (network, broadcast) = subnet(gateway, prefixlen);
    // `network + 1` and `broadcast - 1` do not exist at the top of the IPv4
    // space, so the bounds are checked: a subnet with no usable host range
    // yields the same named refusal as an empty one instead of wrapping into a
    // pool that spans the address space.
    let first = u32::from(network).checked_add(1);
    let last = u32::from(broadcast).checked_sub(1);
    let gateway = u32::from(gateway);
    let usable = |start: Option<u32>, end: Option<u32>| -> Option<(u32, u32)> {
        let (start, end, first, last) = (start?, end?, first?, last?);
        (start >= first && end <= last && start <= end).then_some((start, end))
    };
    let candidates = [
        usable(first, gateway.checked_sub(1)),
        usable(gateway.checked_add(1), last),
    ];
    let (start, end) = candidates
        .into_iter()
        .flatten()
        .max_by_key(|(start, end)| end - start)
        .ok_or_else(|| {
            lan_error(format!(
                "lan.address subnet {network}/{prefixlen} has no address for a DHCP pool after \
                 excluding the network, broadcast and gateway addresses; use a /30 or larger \
                 prefix or set lan.pool-start and lan.pool-end explicitly"
            ))
        })?;
    Ok((Ipv4Addr::from(start), Ipv4Addr::from(end)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weighted_config() -> Config {
        Config::parse(
            r#"
schema 1
management { listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }
dns { upstream "192.0.2.53:53" }
lan {
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/run/loimi/leases.toml"
}
uplink "wan1" {
    priority 1
    weight 1
    wan {
        interface "wan1"
        address "192.0.1.2/24"
        gateway "192.0.1.1"
    }
}
uplink "wan2" {
    priority 2
    weight 2
    wan {
        interface "wan2"
        address "192.0.2.2/24"
        gateway "192.0.2.1"
    }
}
"#,
        )
        .unwrap()
    }

    #[test]
    fn dns_rejects_listener_upstreams() {
        let mut cfg = weighted_config();
        let listen = LanPlan::from_config(&cfg).unwrap().unwrap().dns_listen();
        let mut other = listen;
        other.set_port(if listen.port() == 5353 { 5354 } else { 5353 });
        cfg.dns.upstreams = vec![listen];
        assert!(LanPlan::from_config(&cfg).is_err());
        cfg.lan.dns_upstreams = vec![other];
        assert!(LanPlan::from_config(&cfg).is_ok());
        cfg.dns.upstreams = vec![other];
        cfg.lan.dns_upstreams = vec![listen];
        assert!(LanPlan::from_config(&cfg).is_err());
        cfg.lan.dns_upstreams.clear();
        cfg.dns.routes.push(crate::config::DnsRoute {
            domain: "example.test".into(),
            upstreams: vec![other, listen],
        });
        assert!(LanPlan::from_config(&cfg).is_err());
        cfg.dns.routes[0].upstreams = vec![other];
        assert!(LanPlan::from_config(&cfg).is_ok());
        let mapped = SocketAddr::new(
            format!("::ffff:{}", listen.ip()).parse().unwrap(),
            listen.port(),
        );
        cfg.dns.routes[0].upstreams = vec![mapped];
        assert!(LanPlan::from_config(&cfg).is_err());
        cfg.dns.routes.clear();
        cfg.dns.learned_devices.push((listen, "wan1".into()));
        assert!(LanPlan::from_config(&cfg).is_err());
        cfg.dns.learned_devices[0].0 = other;
        assert!(LanPlan::from_config(&cfg).is_ok());
    }

    #[test]
    fn weighted_ppp_requires_projection_before_lan() {
        let mut c = weighted_config();
        let w = &mut c.uplinks[1].wan;
        w.mode = crate::config::WanMode::Pppoe;
        w.address = None;
        w.gateway = None;
        assert!(c.validate().is_err());
        c.uplinks[1].wan.device = Some("eth2".into());
        c.uplinks[1].wan.username = Some("isp".into());
        c.uplinks[1].wan.password = Some("secret".into());
        c.validate().unwrap();
        assert!(LanPlan::from_config(&c).is_err());
        let ip = Ipv4Addr::new(203, 0, 113, 1);
        c.uplinks[1].wan.ppp_address = Some(ip);
        c.validate().unwrap();
        assert_eq!(
            LanPlan::from_config(&c).unwrap().unwrap().nat_wans[1].1,
            Some(ip)
        );
        c.uplinks[1].wan.ppp_address = Some(Ipv4Addr::new(192, 0, 1, 1));
        assert!(c.validate().is_err());
    }
    #[test]
    fn weighted_dhcp_requires_projection_before_lan() {
        let mut config = weighted_config();
        for i in [1, 0] {
            let wan = &mut config.uplinks[i].wan;
            wan.mode = crate::config::WanMode::Dhcp;
            wan.address = None;
            wan.gateway = None;
            config.validate().unwrap();
            assert!(LanPlan::from_config(&config).is_err());
        }
        config.uplinks[0].dns_upstreams = Some(config.dns.upstreams.clone());
        config.validate().unwrap();
        assert!(LanPlan::from_config(&config).is_err());
        config.uplinks[0].dns_upstreams = Some(Vec::new());
        assert!(config.validate().is_err());
    }

    #[test]
    fn weighted_ingress_preserves_extra_interfaces_and_honors_off() {
        let mut config = weighted_config();
        config.lan.wan_interface = Some(vec!["extra".into(), "wan2".into()]);
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        assert_eq!(plan.wan_interfaces(), ["extra", "wan2", "wan1"]);
        assert_eq!(plan.source_validation(), SourceValidationPolicy::RpFilter);

        config.lan.wan_interface = None;
        config.lan.source_validation = Some("off".into());
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        assert_eq!(plan.source_validation(), SourceValidationPolicy::Off);
    }

    #[test]
    fn same_gateway_keeps_nat_addresses_per_device() {
        let mut config = weighted_config();
        config.uplinks[1].wan.gateway = config.uplinks[0].wan.gateway;
        config.uplinks[1].wan.address = Some("192.0.1.3/24".into());
        config.validate().unwrap();
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        assert_eq!(
            plan.nat_wans,
            vec![
                ("wan1".into(), Some(Ipv4Addr::new(192, 0, 1, 2))),
                ("wan2".into(), Some(Ipv4Addr::new(192, 0, 1, 3)))
            ]
        );
    }

    #[test]
    fn weighted_uplinks_bind_distinct_nat_addresses() {
        let config = weighted_config();
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        assert_eq!(plan.wan_interfaces(), ["wan1", "wan2"]);
        assert_eq!(plan.source_validation(), SourceValidationPolicy::RpFilter);
        assert!(plan.masquerade());
        assert_eq!(
            plan.nat_wans,
            vec![
                ("wan1".into(), Some(Ipv4Addr::new(192, 0, 1, 2))),
                ("wan2".into(), Some(Ipv4Addr::new(192, 0, 2, 2)))
            ]
        );
    }
    fn plan() -> LanPlan {
        let config = Config::parse(
            r#"
schema 1
management { listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }
dns { upstream "192.0.2.53:53" }
lan {
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/run/loimi/leases.toml"
}
"#,
        )
        .unwrap();
        LanPlan::from_config(&config).unwrap().unwrap()
    }

    #[test]
    fn pool_iteration_covers_every_address_once() {
        let pool = plan();
        let addresses: Vec<_> = pool.pool().iter().collect();
        assert_eq!(addresses.len(), pool.pool().capacity());
        assert_eq!(addresses.first(), Some(&Ipv4Addr::new(10, 14, 0, 100)));
        assert_eq!(addresses.last(), Some(&Ipv4Addr::new(10, 14, 0, 110)));
    }

    #[test]
    fn dns_listen_defaults_to_the_gateway_address() {
        let plan = plan();
        assert_eq!(plan.dns_listen(), SocketAddr::from((plan.gateway(), 53)));
        assert_eq!(plan.dns_upstreams(), &["192.0.2.53:53".parse().unwrap()]);
        assert_eq!(plan.lan_cidr(), "10.14.0.0/24");
    }

    /// The derivation never wraps at the edges of the IPv4 space and still
    /// excludes the network, broadcast and gateway addresses it promises to.
    #[test]
    fn derived_pool_stays_inside_the_subnet_at_the_address_space_edges() {
        let (start, end) = derived_pool_bounds("255.255.255.1".parse().unwrap(), 24).unwrap();
        assert_eq!(start.to_string(), "255.255.255.2");
        assert_eq!(end.to_string(), "255.255.255.254");
        let (start, end) = derived_pool_bounds("0.0.0.1".parse().unwrap(), 24).unwrap();
        assert_eq!(start.to_string(), "0.0.0.2");
        assert_eq!(end.to_string(), "0.0.0.254");
        assert!(derived_pool_bounds("255.255.255.255".parse().unwrap(), 31).is_err());
        assert!(derived_pool_bounds("255.255.255.254".parse().unwrap(), 31).is_err());
    }

    #[test]
    fn subnet_helpers_round_trip() {
        assert_eq!(
            subnet(Ipv4Addr::new(10, 14, 0, 1), 24),
            (Ipv4Addr::new(10, 14, 0, 0), Ipv4Addr::new(10, 14, 0, 255))
        );
        assert_eq!(
            subnet(Ipv4Addr::new(192, 168, 3, 9), 0),
            (Ipv4Addr::new(0, 0, 0, 0), Ipv4Addr::new(255, 255, 255, 255))
        );
    }
}
