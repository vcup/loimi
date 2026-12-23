//! Ordered, first-match policy. A missing domain never matches a domain rule.
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Network {
    Tcp,
    Udp,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Action {
    Direct,
    #[default]
    Reject,
    Node(String),
    Group(String),
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Strategy {
    #[default]
    Fallback,
    RoundRobin,
    MinLatency,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    pub members: Vec<String>,
    #[serde(default)]
    pub strategy: Strategy,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub source: Option<String>,
    #[serde(default, with = "crate::proxy::config::port_range")]
    pub source_port: Option<(u16, u16)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_source_ports: Vec<String>,
    pub destination: Option<String>,
    #[serde(default, with = "crate::proxy::config::port_range")]
    pub port: Option<(u16, u16)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_ports: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_sources: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_destinations: Vec<String>,
    pub network: Option<Network>,
    pub dscp: Option<u8>,
    pub domain: Option<String>,
    pub domain_suffix: Option<String>,
    pub action: Action,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Prefix(IpAddr, u32);
impl Prefix {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let (host, bits) = text
            .split_once('/')
            .map_or((text, None), |(h, b)| (h, Some(b)));
        let addr: IpAddr = host
            .parse()
            .map_err(|_| format!("invalid address {text}"))?;
        let width = if addr.is_ipv4() { 32 } else { 128 };
        let length = match bits {
            None => width,
            Some(b) => b
                .parse()
                .ok()
                .filter(|n| *n <= width && !b.starts_with('+'))
                .ok_or_else(|| format!("invalid prefix {text}"))?,
        };
        Ok(Self(addr, length))
    }
    pub(super) fn contains(&self, addr: IpAddr) -> bool {
        match (self.0, addr) {
            (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= self.1,
            (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros() >= self.1,
            _ => false,
        }
    }
}
pub(super) fn normalize(name: &str) -> Option<String> {
    let name = name.strip_suffix('.').unwrap_or(name);
    (name.len() <= 253
        && name.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }))
    .then(|| name.to_ascii_lowercase())
}
#[derive(Debug)]
struct PrefixSet {
    v4: Box<[(u32, u32)]>,
    v6: Box<[(u128, u128)]>,
}

impl PrefixSet {
    fn compile(values: Vec<String>) -> Result<Self, String> {
        let mut v4 = Vec::new();
        let mut v6 = Vec::new();
        for value in values {
            let Prefix(ip, length) = Prefix::parse(&value)?;
            match ip {
                IpAddr::V4(addr) => {
                    let mask = u32::MAX.checked_shr(length).unwrap_or(0);
                    v4.push((addr.to_bits() & !mask, addr.to_bits() | mask));
                }
                IpAddr::V6(addr) => {
                    let mask = u128::MAX.checked_shr(length).unwrap_or(0);
                    v6.push((addr.to_bits() & !mask, addr.to_bits() | mask));
                }
            }
        }
        Ok(Self {
            v4: merge_ranges(v4, |end| end.saturating_add(1)),
            v6: merge_ranges(v6, |end| end.saturating_add(1)),
        })
    }

    fn contains(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(addr) => in_ranges(&self.v4, addr.to_bits()),
            IpAddr::V6(addr) => in_ranges(&self.v6, addr.to_bits()),
        }
    }
}

fn merge_ranges<T: Ord + Copy>(
    mut ranges: Vec<(T, T)>,
    successor: impl Fn(T) -> T,
) -> Box<[(T, T)]> {
    ranges.sort_unstable();
    ranges.dedup_by(|next, previous| {
        if next.0 > successor(previous.1) {
            return false;
        }
        previous.1 = previous.1.max(next.1);
        true
    });
    ranges.into_boxed_slice()
}

fn in_ranges<T: Ord + Copy>(ranges: &[(T, T)], value: T) -> bool {
    ranges
        .get(ranges.partition_point(|&(_, end)| end < value))
        .is_some_and(|&(start, _)| start <= value)
}

#[derive(Debug)]
struct Matcher {
    rule: Rule,
    src: Option<Prefix>,
    dst: Option<Prefix>,
    excluded_src: PrefixSet,
    excluded_dst: PrefixSet,
    excluded_source_ports: Box<[(u16, u16)]>,
    excluded: Box<[(u16, u16)]>,
}
fn compile_ports(values: Vec<String>) -> Result<Box<[(u16, u16)]>, String> {
    let ranges = values
        .into_iter()
        .map(|value| super::config::port_range::parse(&value))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(merge_ranges(ranges, |end| end.saturating_add(1)))
}
impl Matcher {
    fn compile(mut rule: Rule) -> Result<Self, String> {
        if let Some(dscp) = rule.dscp {
            if rule.network != Some(Network::Udp) {
                return Err("dscp requires explicit network udp".into());
            }
            if dscp > 63 {
                return Err("dscp must be in 0..=63".into());
            }
        }
        for (side, range) in [("source", rule.source_port), ("destination", rule.port)] {
            if range.is_some_and(|(a, b)| a == 0 || a > b) {
                return Err(format!("invalid {side} port range"));
            }
        }
        if rule.domain.is_some() && rule.domain_suffix.is_some() {
            return Err("choose domain or domain_suffix".into());
        }
        for name in [&mut rule.domain, &mut rule.domain_suffix]
            .into_iter()
            .flatten()
        {
            *name = normalize(name).ok_or("invalid domain")?;
        }
        Ok(Self {
            excluded: compile_ports(std::mem::take(&mut rule.exclude_ports))?,
            excluded_source_ports: compile_ports(std::mem::take(&mut rule.exclude_source_ports))?,
            excluded_src: PrefixSet::compile(std::mem::take(&mut rule.exclude_sources))?,
            excluded_dst: PrefixSet::compile(std::mem::take(&mut rule.exclude_destinations))?,
            src: rule.source.as_deref().map(Prefix::parse).transpose()?,
            dst: rule.destination.as_deref().map(Prefix::parse).transpose()?,
            rule,
        })
    }
    fn matches(
        &self,
        net: Network,
        src: SocketAddr,
        dst: SocketAddr,
        domain: Option<&str>,
        dscp: Option<u8>,
    ) -> bool {
        let r = &self.rule;
        r.network.is_none_or(|n| n == net)
            && r.dscp.is_none_or(|value| dscp == Some(value))
            && r.source_port
                .is_none_or(|(a, b)| (a..=b).contains(&src.port()))
            && r.port.is_none_or(|(a, b)| (a..=b).contains(&dst.port()))
            && !in_ranges(&self.excluded_source_ports, src.port())
            && !in_ranges(&self.excluded, dst.port())
            && !self.excluded_src.contains(src.ip())
            && !self.excluded_dst.contains(dst.ip())
            && self.src.as_ref().is_none_or(|p| p.contains(src.ip()))
            && self.dst.as_ref().is_none_or(|p| p.contains(dst.ip()))
            && r.domain.as_deref().is_none_or(|d| Some(d) == domain)
            && r.domain_suffix.as_deref().is_none_or(|suffix| {
                domain.is_some_and(|d| {
                    d == suffix || d.strip_suffix(suffix).is_some_and(|s| s.ends_with('.'))
                })
            })
    }
}
#[derive(Debug)]
struct Pool {
    group: Group,
    cursor: Arc<[AtomicUsize; 6]>,
}
// Keep independent passive observations for each target family and traffic class.
pub(super) fn lane(net: Network, dst: SocketAddr) -> usize {
    usize::from(dst.is_ipv6()) * 3
        + match net {
            Network::Tcp => 0,
            Network::Udp if dst.port() == 53 => 1,
            Network::Udp => 2,
        }
}

/// Upper bound on candidates attempted when every pool member is cooling.
const COOLING_ATTEMPTS: usize = 2;

#[derive(Debug, Default)]
struct Observations {
    issued: u64,
    applied: u64,
    until: Option<Instant>,
    sample: Option<(Instant, Duration)>,
}
impl Observations {
    fn latency_at(&self, now: Instant) -> Option<Duration> {
        self.sample
            .filter(|(when, _)| now.duration_since(*when) < Duration::from_secs(120))
            .map(|(_, d)| d)
    }
}
#[derive(Clone, Debug)]
pub(super) struct Health {
    state: Arc<Mutex<Observations>>,
    seq: u64,
}
impl Health {
    // A matching SERVFAIL invalidates the probe sample but says nothing about
    // the reachability of the proxy. Keep any independent cooldown intact.
    pub(super) fn invalidate_sample(&self) {
        let mut state = self.state.lock().unwrap();
        if self.seq >= state.applied {
            state.applied = self.seq;
            state.sample = None;
        }
    }
    pub(super) fn report(&self, success: bool) {
        self.record(success, None);
    }
    pub(super) fn record(&self, success: bool, rtt: Option<Duration>) {
        let mut state = self.state.lock().unwrap();
        if self.seq < state.applied {
            return;
        }
        state.applied = self.seq;
        if !success || rtt.is_some() {
            state.sample = rtt.map(|v| (Instant::now(), v));
        }
        state.until = (!success).then(|| Instant::now() + Duration::from_secs(30));
    }
}

#[derive(Debug)]
pub struct Policy {
    pub(super) no_alive: Arc<AtomicUsize>,
    pub(super) borrow_dns_health: bool,
    pub(super) borrowed_dns_routes: Arc<AtomicUsize>,
    rules: Vec<Matcher>,
    needs_dscp: bool,
    default: Action,
    groups: HashMap<String, Pool>,
    failed: HashMap<String, [Arc<Mutex<Observations>>; 6]>,
}
impl Policy {
    pub fn compile(
        rules: &[Rule],
        default: &Action,
        groups: &[Group],
        nodes: &[String],
    ) -> Result<Self, String> {
        let mut failed = HashMap::new();
        for name in nodes {
            if name.trim().is_empty() || failed.insert(name.clone(), Default::default()).is_some() {
                return Err(format!("empty or duplicate node {name}"));
            }
        }
        let mut pools = HashMap::new();
        for group in groups {
            let name = &group.name;
            if name.trim().is_empty() || pools.contains_key(name) || failed.contains_key(name) {
                return Err(format!("invalid or duplicate group {name}"));
            }
            let mut seen = HashSet::new();
            for member in &group.members {
                if !failed.contains_key(member) || !seen.insert(member) {
                    return Err(format!("unknown or duplicate member {member} in {name}"));
                }
            }
            pools.insert(
                name.clone(),
                Pool {
                    group: group.clone(),
                    cursor: Default::default(),
                },
            );
        }
        for target in rules.iter().map(|r| &r.action).chain([default]) {
            match target {
                Action::Node(n) if !failed.contains_key(n) => {
                    return Err(format!("unknown node {n}"));
                }
                Action::Group(g) if !pools.contains_key(g) => {
                    return Err(format!("unknown group {g}"));
                }
                _ => {}
            }
        }
        Ok(Self {
            needs_dscp: rules.iter().any(|r| r.dscp.is_some()),
            rules: rules
                .iter()
                .cloned()
                .map(Matcher::compile)
                .collect::<Result<_, _>>()?,
            no_alive: Default::default(),
            borrow_dns_health: false,
            borrowed_dns_routes: Default::default(),
            default: default.clone(),
            groups: pools,
            failed,
        })
    }
    // Share live state so reports from in-flight connections survive a refresh.
    pub(super) fn inherit(&mut self, old: &Self, unchanged: impl Fn(&str) -> bool) {
        self.no_alive.clone_from(&old.no_alive);
        self.borrowed_dns_routes
            .clone_from(&old.borrowed_dns_routes);
        for (name, pool) in &mut self.groups {
            if let Some(previous) = old.groups.get(name)
                && pool.group == previous.group
            {
                pool.cursor = previous.cursor.clone();
            }
        }
        for (name, state) in &mut self.failed {
            if unchanged(name)
                && let Some(previous) = old.failed.get(name)
            {
                *state = previous.clone();
            }
        }
    }

    /// A singleton remains eligible for recovery. A fully cooled multi-node
    /// pool is probed through a bounded, ordered set of candidates instead of
    /// rejecting every packet until a cooldown expires on its own.
    pub fn route(
        &self,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
    ) -> Vec<Action> {
        let action = self.selected(network, source, destination, domain);
        self.expand(action, network, destination).0
    }
    pub(super) fn selected(
        &self,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
    ) -> &Action {
        self.selected_with_dscp(network, source, destination, domain, None)
    }
    /// The explicit local default action, used when an imported rule list
    /// cannot decide or is only partially evaluable.
    pub(super) fn default_action(&self) -> &Action {
        &self.default
    }
    pub(super) fn needs_dscp(&self) -> bool {
        self.needs_dscp
    }
    pub(super) fn selected_with_dscp(
        &self,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
        dscp: Option<u8>,
    ) -> &Action {
        if network == Network::Udp && self.needs_dscp() && !matches!(dscp, Some(0..=63)) {
            return &Action::Reject;
        }
        let domain = domain.and_then(normalize);
        self.rules
            .iter()
            .find(|m| m.matches(network, source, destination, domain.as_deref(), dscp))
            .map_or(&self.default, |m| &m.rule.action)
    }
    pub(super) fn expand(
        &self,
        action: &Action,
        network: Network,
        destination: SocketAddr,
    ) -> (Vec<Action>, bool) {
        let Action::Group(name) = action else {
            return (vec![action.clone()], false);
        };
        let pool = &self.groups[name];
        if pool.group.members.is_empty() {
            return (vec![Action::Reject], false);
        }
        let now = Instant::now();
        let (mut ready, mut deferred): (Vec<_>, Vec<_>) =
            pool.group.members.iter().partition(|n| {
                self.failed[*n][lane(network, destination)]
                    .lock()
                    .unwrap()
                    .until
                    .is_none_or(|until| until <= now)
            });
        if pool.group.strategy == Strategy::RoundRobin && !ready.is_empty() {
            let offset = pool.cursor[lane(network, destination)].fetch_add(1, Ordering::Relaxed)
                % ready.len();
            ready.rotate_left(offset);
        }
        if pool.group.strategy == Strategy::MinLatency {
            ready.sort_by_cached_key(|n| {
                self.latency(n, network, destination)
                    .unwrap_or(Duration::MAX)
            });
        }
        if ready.is_empty() && deferred.len() > 1 {
            // Every member is cooling down. An explicitly authorized DNS
            // sample may admit one retry; otherwise attempt a bounded prefix
            // of the pool, earliest cooldown to expire first, so a recovered
            // peer can be found before its cooldown expires. A single member
            // is always attempted.
            if let Some(borrowed) = self.borrow_cooling(
                deferred.iter().map(|name| name.as_str()),
                network,
                destination,
            ) {
                return borrowed;
            }
            deferred.sort_by_cached_key(|name| self.cooling_until(name, network, destination));
            deferred.truncate(COOLING_ATTEMPTS);
        }
        ready.append(&mut deferred);
        (
            ready.into_iter().cloned().map(Action::Node).collect(),
            false,
        )
    }
    /// DNS health may admit DATA UDP routes only after explicit authorization.
    /// A richer set of cooling candidates may still recover; when every data
    /// attempt fails, this retry path can borrow a DNS sample so the next dial
    /// is attempted instead of closing the pool. Returns `None` when no DNS
    /// sample is authorized or available.
    pub(super) fn borrow_cooling<'a>(
        &self,
        names: impl Iterator<Item = &'a str>,
        network: Network,
        dst: SocketAddr,
    ) -> Option<(Vec<Action>, bool)> {
        if self.borrow_dns_health && network == Network::Udp && dst.port() != 53 {
            let dns = SocketAddr::new(dst.ip(), 53);
            let borrowed: Vec<_> = names
                .filter(|name| self.latency(name, Network::Udp, dns).is_some())
                .map(|n| Action::Node(n.to_owned()))
                .collect();
            if !borrowed.is_empty() {
                self.borrowed_dns_routes.fetch_add(1, Ordering::Relaxed);
                return Some((borrowed, true));
            }
        }
        None
    }
    pub(super) fn rank_imported(
        &self,
        mut actions: Vec<Action>,
        net: Network,
        dst: SocketAddr,
    ) -> (Vec<Action>, bool) {
        let count = actions
            .iter()
            .take_while(|a| matches!(a, Action::Node(_)))
            .count();
        if count > 1 {
            let now = Instant::now();
            actions[..count].sort_by_cached_key(|a| {
                let Action::Node(name) = a else { return false };
                self.failed[name][lane(net, dst)]
                    .lock()
                    .unwrap()
                    .until
                    .is_some_and(|t| t > now)
            });
            let cooling = actions[..count]
                .iter()
                .take_while(|a| match a {
                    Action::Node(name) => self.failed[name][lane(net, dst)]
                        .lock()
                        .unwrap()
                        .until
                        .is_some_and(|t| t > now),
                    _ => false,
                })
                .count();
            if cooling == count {
                if let Some(borrowed) = self.borrow_cooling(
                    actions[..count].iter().filter_map(|a| {
                        if let Action::Node(n) = a {
                            Some(n.as_str())
                        } else {
                            None
                        }
                    }),
                    net,
                    dst,
                ) {
                    return borrowed;
                }
                actions[..count].sort_by_cached_key(|a| match a {
                    Action::Node(name) => self.cooling_until(name, net, dst),
                    _ => Instant::now(),
                });
                // Keep non-node trailing actions (local DIRECT/REJECT); only
                // bound the cooled node attempts.
                actions.drain(COOLING_ATTEMPTS..count);
            }
        }
        (actions, false)
    }
    pub(super) fn latency(&self, node: &str, net: Network, dst: SocketAddr) -> Option<Duration> {
        self.failed[node][lane(net, dst)]
            .lock()
            .unwrap()
            .latency_at(Instant::now())
    }
    pub(super) fn cooling(&self, node: &str, net: Network, dst: SocketAddr) -> bool {
        self.failed[node][lane(net, dst)]
            .lock()
            .unwrap()
            .until
            .is_some_and(|until| until > Instant::now())
    }
    fn cooling_until(&self, node: &str, net: Network, dst: SocketAddr) -> Instant {
        self.failed[node][lane(net, dst)]
            .lock()
            .unwrap()
            .until
            .unwrap_or_else(Instant::now)
    }
    // Every active UDP probe speaks DNS, including probes sent to custom ports.
    pub(super) fn probe_health(&self, node: &str, net: Network, mut dst: SocketAddr) -> Health {
        if net == Network::Udp {
            dst.set_port(53);
        }
        self.health(node, net, dst)
    }
    #[cfg(test)]
    pub(super) fn observations(&self, node: &str, net: Network, dst: SocketAddr) -> u64 {
        self.failed[node][lane(net, dst)].lock().unwrap().issued
    }
    pub(super) fn health(&self, node: &str, net: Network, dst: SocketAddr) -> Health {
        let state = self.failed[node][lane(net, dst)].clone();
        let seq = {
            let mut observations = state.lock().unwrap();
            observations.issued += 1;
            observations.issued
        };
        Health { state, seq }
    }
}
impl Policy {
    pub fn needs_domain(&self) -> bool {
        self.rules
            .iter()
            .any(|m| m.rule.domain.is_some() || m.rule.domain_suffix.is_some())
    }
}
pub use super::sniff::sniff_domain;
#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    use Network::*;
    fn addr() -> SocketAddr {
        "[2001:db8::1]:443".parse().unwrap()
    }
    #[test]
    fn exclude_port_sparse_and_redundant_sets() {
        let compile = |exclude_ports| {
            Matcher::compile(Rule {
                exclude_ports,
                ..Default::default()
            })
        };
        let repeated = compile(vec!["443".to_owned(); 10000]).unwrap();
        assert_eq!(*repeated.excluded, [(443, 443)]);
        let odds = compile((1..=u16::MAX).step_by(2).map(|p| p.to_string()).collect()).unwrap();
        assert_eq!(odds.excluded.len(), 32768);
        for port in 1..=u16::MAX {
            assert_eq!(
                odds.matches(Tcp, addr(), SocketAddr::new(addr().ip(), port), None, None),
                port % 2 == 0
            );
        }
        for bad in ["0", "65536", "200-100"] {
            assert!(compile(vec!["1-65535".into(), bad.into()]).is_err());
        }
    }
    #[test]
    fn exclude_port_compiles_disjoint_ranges() {
        let rule = Rule {
            exclude_ports: [
                "65535",
                "100-110",
                "101",
                "99",
                "109-120",
                "121-122",
                "65534-65535",
                "1",
                "1",
            ]
            .map(str::to_owned)
            .to_vec(),
            ..Default::default()
        };
        let matcher = Matcher::compile(rule).unwrap();
        assert_eq!(*matcher.excluded, [(1, 1), (99, 122), (65534, 65535)]);
        for port in 1..=u16::MAX {
            assert_eq!(
                matcher.matches(Tcp, addr(), SocketAddr::new(addr().ip(), port), None, None),
                !matches!(port,1|99..=122|65534..=65535)
            );
        }
    }
    #[test]
    fn exclude_address_ranges() {
        let max = "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff";
        for values in [
            vec!["::/0", max],
            vec!["192.0.2.1/0", "255.255.255.255"],
            vec![
                max,
                "ffff:ffff:ffff:ffff:ffff:ffff:ffff:fffe",
                max,
                "192.0.2.3/31",
                "192.0.2.1",
                "192.0.2.2",
            ],
        ] {
            let set = PrefixSet::compile(values.iter().map(|s| s.to_string()).collect()).unwrap();
            assert!(set.v4.len() <= 1 && set.v6.len() <= 1);
            for host in [
                "::",
                "::1",
                max,
                "ffff:ffff:ffff:ffff:ffff:ffff:ffff:fffd",
                "0.0.0.0",
                "192.0.2.0",
                "192.0.2.1",
                "192.0.2.3",
                "192.0.2.4",
                "255.255.255.255",
            ] {
                let ip = host.parse().unwrap();
                assert_eq!(
                    set.contains(ip),
                    values
                        .iter()
                        .any(|s| Prefix::parse(s).unwrap().contains(ip)),
                    "{host}"
                );
            }
        }
    }
    #[test]
    fn exclude_address_order_and_domain() {
        let rule = Rule {
            source: Some("192.0.2.0/24".into()),
            destination: Some("2001:db8::/32".into()),
            exclude_sources: vec!["192.0.2.1".into(), "192.0.2.128/25".into()],
            exclude_destinations: vec!["2001:db8::1".into(), "2001:db8:1::/48".into()],
            domain_suffix: Some("example.org".into()),
            action: Direct,
            ..Default::default()
        };
        let policy = Policy::compile(&[rule, Rule::default()], &Direct, &[], &[]).unwrap();
        let route = |src: &str, dst: &str, name| {
            policy.route(
                Tcp,
                SocketAddr::new(src.parse().unwrap(), 1234),
                SocketAddr::new(dst.parse().unwrap(), 443),
                name,
            )
        };
        let name = Some("www.example.org");
        assert_eq!(route("192.0.2.2", "2001:db8::2", name), [Direct]);
        assert_eq!(route("192.0.2.2", "2001:db8::2", None), [Reject]);
        for src in ["192.0.2.1", "192.0.2.128", "192.0.3.2"] {
            assert_eq!(route(src, "2001:db8::2", name), [Reject]);
        }
        for dst in ["2001:db8::1", "2001:db8:1::2", "2001:db9::2"] {
            assert_eq!(route("192.0.2.2", dst, name), [Reject]);
        }
    }
    #[test]
    fn exclude_port_union_preserves_order() {
        let rule = Rule {
            network: Some(Tcp),
            port: Some((80, 500)),
            exclude_ports: vec!["443-445".into(), "80".into(), "444".into()],
            action: Direct,
            ..Default::default()
        };
        let policy = Policy::compile(&[rule, Rule::default()], &Direct, &[], &[]).unwrap();
        let route = |net, port| policy.route(net, addr(), SocketAddr::new(addr().ip(), port), None);
        for port in [79, 80, 443, 444, 445, 501] {
            assert_eq!(route(Tcp, port), [Reject]);
        }
        for port in [81, 442, 446, 500] {
            assert_eq!(route(Tcp, port), [Direct]);
            assert_eq!(route(Udp, port), [Reject]);
        }
    }
    #[test]
    fn exclude_source_port_falls_through() {
        let rule = Rule {
            source_port: Some((100, 65535)),
            exclude_source_ports: vec!["120-124".into(), "125".into(), "65535".into()],
            exclude_ports: vec!["443".into()],
            action: Direct,
            ..Default::default()
        };
        let policy = Policy::compile(&[rule, Rule::default()], &Direct, &[], &[]).unwrap();
        for net in [Tcp, Udp] {
            let route = |s, d| {
                policy.route(
                    net,
                    SocketAddr::new(addr().ip(), s),
                    SocketAddr::new(addr().ip(), d),
                    None,
                )
            };
            for s in [99, 120, 123, 125, 65535] {
                assert_eq!(route(s, 80), [Reject]);
            }
            for s in [100, 119, 126, 443, 65534] {
                assert_eq!(route(s, 120), [Direct]);
                assert_eq!(route(s, 443), [Reject]);
            }
        }
    }
    #[test]
    fn dscp_ordered_rules() {
        let allow = Rule {
            port: Some((53, 53)),
            action: Direct,
            ..Rule::default()
        };
        let deny = Rule {
            network: Some(Udp),
            dscp: Some(0),
            source_port: Some((5000, 5000)),
            ..Rule::default()
        };
        let policy = Policy::compile(&[allow, deny], &Direct, &[], &[]).unwrap();
        assert!(policy.needs_dscp());
        let select = |net, src, dst, mark| {
            policy.selected_with_dscp(
                net,
                SocketAddr::new(addr().ip(), src),
                SocketAddr::new(addr().ip(), dst),
                None,
                mark,
            )
        };
        assert_eq!(select(Udp, 5000, 53, Some(0)), &Direct);
        assert_eq!(select(Udp, 5000, 443, Some(0)), &Reject);
        assert_eq!(select(Udp, 5001, 443, Some(0)), &Direct);
        assert_eq!(select(Udp, 5000, 443, Some(63)), &Direct);
        for mark in [None, Some(64), Some(255)] {
            assert_eq!(select(Udp, 5000, 53, mark), &Reject);
            assert_eq!(select(Tcp, 5000, 53, mark), &Direct);
        }
        assert_eq!(policy.selected(Udp, addr(), addr(), None), &Reject);
        let plain = Policy::compile(&[], &Direct, &[], &[]).unwrap();
        assert!(!plain.needs_dscp());
        assert_eq!(plain.selected(Udp, addr(), addr(), None), &Direct);
    }
    #[test]
    fn source_port_ordered_rules() {
        for network in [Tcp, Udp] {
            let rule = Rule {
                network: Some(network),
                source_port: Some((5000, 5010)),
                port: Some((443, 443)),
                action: Direct,
                ..Rule::default()
            };
            let policy = Policy::compile(&[rule, Rule::default()], &Direct, &[], &[]).unwrap();
            for host in ["192.0.2.1", "2001:db8::1"] {
                let ip: IpAddr = host.parse().unwrap();
                let route = |src, dst| {
                    policy.route(
                        network,
                        SocketAddr::new(ip, src),
                        SocketAddr::new(ip, dst),
                        None,
                    )
                };
                assert_eq!(route(5000, 443), [Direct]);
                assert_eq!(route(5010, 443), [Direct]);
                assert_eq!(route(4999, 443), [Reject]);
                assert_eq!(route(5011, 443), [Reject]);
                assert_eq!(route(5005, 80), [Reject]);
            }
        }
    }
    #[test]
    fn ordered_rules() {
        let rule = Rule {
            source: Some("10.0.0.0/8".into()),
            destination: Some("2001:db8::/32".into()),
            network: Some(Tcp),
            port: Some((80, 443)),
            domain_suffix: Some("example.org".into()),
            action: Direct,
            ..Rule::default()
        };
        let p = Policy::compile(&[rule, Rule::default()], &Direct, &[], &[]).unwrap();
        let route = |n, d| p.route(n, "10.1.2.3:32".parse().unwrap(), addr(), d);
        assert_eq!(route(Tcp, Some("a.Example.org.")), [Direct]);
        assert_eq!(route(Tcp, Some("badexample.org")), [Reject]);
        assert_eq!(route(Udp, Some("example.org")), [Reject]);
        assert_eq!(route(Tcp, None), [Reject]);
        assert!(Prefix::parse("::/129").is_err());
        assert!(!Prefix::parse("0.0.0.0/0").unwrap().contains(addr().ip()));
    }
    #[test]
    fn six_lanes_isolate_late_reports_across_refresh() {
        let names = vec!["a".to_owned(), "b".to_owned()];
        let compile = || {
            Policy::compile(
                &[],
                &Group("g".into()),
                &[super::Group {
                    name: "g".into(),
                    members: names.clone(),
                    strategy: Strategy::Fallback,
                }],
                &names,
            )
            .unwrap()
        };
        let lanes = [
            (Tcp, "192.0.2.1:53"),
            (Udp, "192.0.2.1:53"),
            (Udp, "192.0.2.1:443"),
            (Tcp, "[2001:db8::1]:53"),
            (Udp, "[2001:db8::1]:53"),
            (Udp, "[2001:db8::1]:443"),
        ]
        .map(|(n, d)| (n, d.parse::<SocketAddr>().unwrap()));
        for failed in 0..lanes.len() {
            let old = compile();
            let pending = lanes.map(|(n, d)| old.health("a", n, d));
            let mut live = compile();
            live.inherit(&old, |_| true);
            for (i, (n, d)) in lanes.into_iter().enumerate() {
                live.health("a", n, d)
                    .record(true, Some(Duration::from_millis(i as u64 + 1)));
                pending[i].report(false);
            }
            let (net, dst) = lanes[failed];
            old.health("a", net, dst).report(false);
            let mut replaced = compile();
            replaced.inherit(&live, |_| false);
            for (i, (n, d)) in lanes.into_iter().enumerate() {
                let preferred = if i == failed { "b" } else { "a" };
                assert_eq!(live.route(n, addr(), d, None)[0], Node(preferred.into()));
                assert_eq!(replaced.route(n, addr(), d, None)[0], Node("a".into()));
                assert_eq!(
                    live.latency("a", n, d),
                    (i != failed).then_some(Duration::from_millis(i as u64 + 1))
                );
                replaced
                    .health("a", n, d)
                    .record(true, Some(Duration::from_millis(20)));
                live.health("a", n, d).report(false);
                assert_eq!(replaced.latency("a", n, d), Some(Duration::from_millis(20)));
            }
        }
    }
    #[test]
    fn failed_dns_dependency_preserves_node_admission() {
        let names = vec!["a".to_owned(), "b".to_owned()];
        let p = Policy::compile(
            &[],
            &Group("g".into()),
            &[super::Group {
                name: "g".into(),
                members: names.clone(),
                strategy: Strategy::Fallback,
            }],
            &names,
        )
        .unwrap();
        let dns = "192.0.2.1:53".parse().unwrap();
        for n in &names {
            let old = p.probe_health(n, Udp, dns);
            p.probe_health(n, Udp, dns)
                .record(true, Some(Duration::from_millis(1)));
            old.invalidate_sample();
            assert!(p.latency(n, Udp, dns).is_some());
            p.probe_health(n, Udp, dns).invalidate_sample();
            assert!(p.latency(n, Udp, dns).is_none());
        }
        assert_eq!(
            p.route(Udp, addr(), dns, None),
            [Node("a".into()), Node("b".into())]
        );
        for n in &names {
            p.health(n, Udp, dns).report(false);
            p.probe_health(n, Udp, dns).invalidate_sample();
        }
        // A fully cooled pool now makes a bounded recovery attempt instead of
        // rejecting every packet until a cooldown expires on its own.
        assert_eq!(
            p.route(Udp, addr(), dns, None),
            [Node("a".into()), Node("b".into())]
        );
    }
    #[test]
    fn inherited_dns_sample_expires_without_passive_renewal() {
        let nodes = vec!["a".to_owned(), "b".to_owned()];
        let make = || {
            let mut p = Policy::compile(
                &[],
                &Group("g".into()),
                &[super::Group {
                    name: "g".into(),
                    members: nodes.clone(),
                    strategy: Strategy::Fallback,
                }],
                &nodes,
            )
            .unwrap();
            p.borrow_dns_health = true;
            p
        };
        for dst in
            ["192.0.2.1:9000", "[2001:db8::1]:9000"].map(|s| s.parse::<SocketAddr>().unwrap())
        {
            let dns = SocketAddr::new(dst.ip(), 53);
            let old = make();
            let rtt = Duration::from_millis(8);
            old.probe_health("b", Udp, dns).record(true, Some(rtt));
            let state = &old.failed["b"][lane(Udp, dns)];
            let measured = state.lock().unwrap().sample.unwrap().0;
            let mut live = make();
            live.inherit(&old, |_| true);
            live.health("b", Udp, dns).report(true);
            let limit = measured + Duration::from_secs(120);
            {
                let observed = live.failed["b"][lane(Udp, dns)].lock().unwrap();
                assert_eq!(observed.sample, Some((measured, rtt)));
                assert_eq!(
                    observed.latency_at(limit - Duration::from_nanos(1)),
                    Some(rtt)
                );
                assert_eq!(observed.latency_at(limit), None);
            }
            state.lock().unwrap().sample = Some((Instant::now() - Duration::from_secs(120), rtt));
            for name in &nodes {
                live.health(name, Udp, dst).report(false);
            }
            live.health("b", Udp, dns).report(true);
            let imported =
                || live.rank_imported(vec![Node("a".into()), Node("b".into()), Direct], Udp, dst);
            assert_eq!(
                live.expand(&Group("g".into()), Udp, dst),
                (vec![Node("a".into()), Node("b".into())], false)
            );
            assert_eq!(
                imported(),
                (vec![Node("a".into()), Node("b".into()), Direct], false)
            );
            assert_eq!(live.no_alive.load(Ordering::Relaxed), 0);
            assert_eq!(live.borrowed_dns_routes.load(Ordering::Relaxed), 0);
            live.probe_health("b", Udp, dns).record(true, Some(rtt));
            assert_eq!(imported(), (vec![Node("b".into())], true));
        }
    }
    #[test]
    fn borrowed_dns_does_not_mark_data_healthy() {
        let nodes = vec!["a".to_owned(), "b".to_owned()];
        let mut p = Policy::compile(
            &[],
            &Group("g".into()),
            &[super::Group {
                name: "g".into(),
                members: nodes.clone(),
                strategy: Strategy::Fallback,
            }],
            &nodes,
        )
        .unwrap();
        let route = |p: &Policy| p.expand(&Group("g".into()), Udp, addr());
        for n in &nodes {
            p.health(n, Udp, addr()).report(false);
        }
        let sample = Duration::from_millis(10);
        p.probe_health("a", Udp, "192.0.2.1:5353".parse().unwrap())
            .record(true, Some(sample));
        p.borrow_dns_health = true;
        // a has no DNS sample for this destination, so the fully cooled pool
        // makes its normal bounded recovery attempt.
        assert_eq!(route(&p), (vec![Node("a".into()), Node("b".into())], false));
        p.probe_health("b", Udp, "[2001:db8::2]:5353".parse().unwrap())
            .record(true, Some(sample));
        p.borrow_dns_health = false;
        assert_eq!(route(&p), (vec![Node("a".into()), Node("b".into())], false));
        p.borrow_dns_health = true;
        assert_eq!(route(&p), (vec![Node("b".into())], true));
        assert_eq!(
            p.rank_imported(
                vec![Node("a".into()), Node("b".into()), Direct],
                Udp,
                addr()
            ),
            (vec![Node("b".into())], true)
        );
        assert_eq!(p.borrowed_dns_routes.load(Ordering::Relaxed), 2);
        assert_eq!(p.latency("b", Udp, addr()), None);
        let dns = "[2001:db8::2]:53".parse().unwrap();
        p.probe_health("b", Udp, dns).report(false);
        // b's DNS sample is gone; a and b are both cooling and a has no LAN
        // DNS sample, so the pool attempts them without borrowing health.
        assert_eq!(route(&p), (vec![Node("a".into()), Node("b".into())], false));
        p.health("b", Udp, dns).report(true);
        assert_eq!(route(&p), (vec![Node("a".into()), Node("b".into())], false));
        assert_eq!(p.borrowed_dns_routes.load(Ordering::Relaxed), 2);
        p.probe_health("b", Udp, dns).record(true, Some(sample));
        assert_eq!(route(&p), (vec![Node("b".into())], true));
        p.failed["b"][4].lock().unwrap().sample =
            Some((Instant::now() - Duration::from_secs(121), sample));
        assert_eq!(route(&p), (vec![Node("a".into()), Node("b".into())], false));
        p.health("b", Udp, addr()).report(true);
        let (actions, borrowed) = route(&p);
        assert!(!borrowed);
        assert_eq!(actions[0], Node("b".into()));
    }
    #[test]
    fn cooling_pool_attempts_bounded_candidates_in_expiry_order() {
        let nodes = ["a", "b", "c", "d"].map(str::to_owned).to_vec();
        let p = Policy::compile(
            &[],
            &Group("g".into()),
            &[super::Group {
                name: "g".into(),
                members: nodes.clone(),
                strategy: Strategy::Fallback,
            }],
            &nodes,
        )
        .unwrap();
        let now = Instant::now();
        let until = [30, 5, 10, 20];
        for (name, delay) in nodes.iter().zip(until) {
            p.health(name, Tcp, addr()).report(false);
            p.failed[name][lane(Tcp, addr())].lock().unwrap().until =
                Some(now + Duration::from_secs(delay));
        }
        // Bounded and ordered by the earliest cooldown expiry, not list order.
        assert_eq!(
            p.expand(&Group("g".into()), Tcp, addr()),
            (vec![Node("b".into()), Node("c".into())], false)
        );
        assert_eq!(
            p.rank_imported(
                vec![
                    Node("a".into()),
                    Node("b".into()),
                    Node("c".into()),
                    Node("d".into()),
                    Direct
                ],
                Tcp,
                addr()
            ),
            (vec![Node("b".into()), Node("c".into()), Direct], false)
        );
        // The same bound applies to a singleton, which is always attempted.
        let single = Policy::compile(
            &[],
            &Group("s".into()),
            &[super::Group {
                name: "s".into(),
                members: vec!["a".into()],
                strategy: Strategy::Fallback,
            }],
            &nodes,
        )
        .unwrap();
        single.health("a", Tcp, addr()).report(false);
        assert_eq!(
            single.expand(&Group("s".into()), Tcp, addr()),
            (vec![Node("a".into())], false)
        );
        // Once one peer becomes healthy it is tried first; the cooled ones keep
        // their original order after it.
        p.failed["b"][lane(Tcp, addr())].lock().unwrap().until = None;
        let (actions, _) = p.expand(&Group("g".into()), Tcp, addr());
        assert_eq!(actions[0], Node("b".into()));
        assert_eq!(actions.len(), 4);
    }
    #[test]
    fn pools() {
        let nodes = vec!["a".into(), "b".into()];
        let make = |members, strategy| {
            Policy::compile(
                &[],
                &Group("g".into()),
                &[super::Group {
                    name: "g".into(),
                    members,
                    strategy,
                }],
                &nodes,
            )
            .unwrap()
        };
        let p = make(nodes.clone(), Strategy::Fallback);
        let first = |p: &Policy, n| p.route(n, addr(), addr(), None).remove(0);
        let older = p.health("a", Tcp, addr());
        let newer = p.health("a", Tcp, addr());
        newer.report(false);
        older.report(true);
        assert_eq!(first(&p, Tcp), Node("b".into()));
        assert_eq!(first(&p, Udp), Node("a".into()));
        newer.report(true);
        older.report(false);
        assert_eq!(first(&p, Tcp), Node("a".into()));
        let dns = "[2001:db8::1]:53".parse().unwrap();
        p.health("a", Udp, dns).report(false);
        for (target, expected) in [
            (dns, "b"),
            (addr(), "a"),
            ("192.0.2.1:53".parse().unwrap(), "a"),
        ] {
            assert_eq!(p.route(Udp, addr(), target, None)[0], Node(expected.into()));
        }
        let fastest = make(nodes.clone(), Strategy::MinLatency);
        fastest
            .health("a", Tcp, addr())
            .record(true, Some(Duration::from_millis(90)));
        fastest
            .health("b", Tcp, addr())
            .record(true, Some(Duration::from_millis(10)));
        assert_eq!(first(&fastest, Tcp), Node("b".into()));
        assert_eq!(first(&fastest, Udp), Node("a".into()));
        fastest.health("b", Tcp, addr()).report(false);
        assert_eq!(first(&fastest, Tcp), Node("a".into()));
        fastest.health("a", Tcp, addr()).report(false);
        assert_eq!(first(&fastest, Tcp), Node("b".into()));
        assert_eq!(
            fastest.rank_imported(
                vec![Node("a".into()), Node("b".into()), Direct],
                Tcp,
                addr()
            ),
            (vec![Node("b".into()), Node("a".into()), Direct], false)
        );
        assert_eq!(fastest.no_alive.load(Ordering::Relaxed), 0);
        let only = make(vec!["a".into()], Strategy::Fallback);
        only.health("a", Tcp, addr()).report(false);
        assert_eq!(first(&only, Tcp), Node("a".into()));
        assert_eq!(
            fastest.expand(&Node("a".into()), Tcp, addr()),
            (vec![Node("a".into())], false)
        );
        let rr = make(nodes.clone(), Strategy::RoundRobin);
        assert_ne!(first(&rr, Tcp), first(&rr, Tcp));
        assert_eq!(first(&make(vec![], Strategy::Fallback), Tcp), Reject);
        assert!(Policy::compile(&[], &Node("x".into()), &[], &nodes).is_err());
    }
    #[test]
    fn sniff() {
        assert_eq!(
            sniff_domain(b"GET / HTTP/1.1\r\nhOSt: Foo.org:80\r\n\r\n").as_deref(),
            Some("foo.org")
        );
        let mut tls = vec![22, 3, 1, 0, 59, 1, 0, 0, 55, 3, 3];
        tls.extend([0; 32]);
        tls.extend([
            0, 0, 2, 19, 1, 1, 0, 0, 12, 0, 0, 0, 8, 0, 6, 0, 0, 3, 97, 46, 98,
        ]);
        for i in 0..tls.len() {
            assert!(sniff_domain(&tls[..i]).is_none())
        }
        assert_eq!(sniff_domain(&tls).as_deref(), Some("a.b"));
    }
}
