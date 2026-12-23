//! Weighted IPv4 defaults. Like WanSession, requires serialized network writers.
use super::*;
use crate::{Config, config::WanMode};
use std::fs;

#[path = "wan/preference.rs"]
mod preference;

// Static plans are restricted to /1../31. A projected PPP /32 has no gateway.
fn weighted_plan(wan: &crate::config::WanConfig) -> Result<WanPlan, Error> {
    if wan.mode == WanMode::Static {
        return wan.plan();
    }
    let address = wan.weighted_address()?;
    if !(1..224).contains(&address.octets()[0]) || address.is_loopback() {
        return Err(error("invalid PPP local IPv4"));
    }
    Ok(WanPlan {
        interface: wan.interface.clone(),
        address,
        prefix_len: 32,
        gateway: Ipv4Addr::UNSPECIFIED,
    })
}

fn gateway(p: &WanPlan) -> Option<Ipv4Addr> {
    (p.prefix_len != 32).then_some(p.gateway)
}

fn on_link_host(plan: &WanPlan, target: std::net::IpAddr) -> Option<Ipv4Addr> {
    let std::net::IpAddr::V4(ip) = target else {
        return None;
    };
    let host = u32::MAX.checked_shr(plan.prefix_len.into()).unwrap_or(0);
    let addr = u32::from(ip);
    if ip == plan.address
        || (addr ^ u32::from(plan.address)) & !host != 0
        || (plan.prefix_len < 31 && matches!(addr & host, n if n == 0 || n == host))
    {
        return None;
    }
    Some(ip)
}

fn lease_targets<'a>(
    config: &'a Config,
    plan: &'a WanPlan,
    leased: &[String],
) -> impl Iterator<Item = Ipv4Addr> + 'a {
    let renew = config
        .uplinks
        .iter()
        .find(|u| u.wan.interface == plan.interface && leased.contains(&plan.interface))
        .and_then(|u| u.wan.dhcp_server)
        .and_then(|ip| on_link_host(plan, ip.into()));
    renew.into_iter().chain(
        config
            .dns
            .learned_devices
            .iter()
            .filter(|(_, dev)| dev == &plan.interface)
            .filter_map(|&(server, _)| on_link_host(plan, server.ip())),
    )
}

pub(crate) fn validate(config: &Config) -> Result<(), Error> {
    let mut plans: Vec<WanPlan> = Vec::new();
    if config.uplinks.is_empty() {
        return Err(Error::new(
            "config_wan",
            "weighted mode needs at least one uplink",
        ));
    }
    for u in &config.uplinks {
        if !matches!(u.weight, Some(1..=256)) {
            return Err(Error::new(
                "config_wan",
                "weighted uplinks require weight 1..256 and static, DHCP or managed PPPoE IPv4",
            ));
        }
        // Lease projection reruns validation with the assigned subnet.
        if u.wan.mode == WanMode::Dhcp
            || (u.wan.mode == WanMode::Pppoe && u.wan.ppp_address.is_none())
        {
            continue;
        }
        let p = weighted_plan(&u.wan)?;
        config.check_wan_subnet(p.address, p.prefix_len)?;
        if let Some(probe) = &u.probe
            && p.prefix_len != 32
        {
            let target = u32::from(*probe.tcp.ip());
            let local = u32::from(p.address);
            let host = u32::MAX >> p.prefix_len;
            if target == local
                || (target ^ local) & !host != 0
                || (p.prefix_len < 31 && (target & host == 0 || target & host == host))
            {
                return Err(Error::new(
                    "config_wan",
                    "weighted probe requires a remote host on the WAN subnet",
                ));
            }
        }
        for q in &plans {
            if (u32::from(p.address) ^ u32::from(q.address)).leading_zeros()
                < u32::from(p.prefix_len.min(q.prefix_len))
            {
                continue;
            }
            if p.prefix_len != q.prefix_len || p.gateway != q.gateway {
                return Err(Error::new("config_wan", "weighted WAN subnets overlap"));
            }
        }
        plans.push(p);
    }
    // A device-bound probe can reach a shared gateway, but must not test
    // an address that belongs to this router. Check all plans, in either order.
    let lan_address = config
        .lan
        .address
        .as_deref()
        .and_then(|address| address.split_once('/'))
        .and_then(|(ip, _)| ip.parse::<Ipv4Addr>().ok());
    for probe in config.uplinks.iter().filter_map(|u| u.probe) {
        let target = *probe.tcp.ip();
        let ip = std::net::IpAddr::V4(target);
        if plans.iter().any(|p| p.address == target)
            || lan_address == Some(target)
            || config.management.listen.ip().to_canonical() == ip
            || config
                .lan
                .dns_listen
                .is_some_and(|listen| listen.ip().to_canonical() == ip)
        {
            return Err(Error::new(
                "config_wan",
                "weighted probe target matches a configured local address",
            ));
        }
    }
    Ok(())
}

/// Deployment shapes this weighted configuration cannot provide, reported as
/// facts instead of refusing the whole gateway.
///
/// Neither is a routing invariant: the IPv4 weighted default and its ECMP
/// weights do not depend on ownct masquerading, and IPv6 prefix delegation is
/// the only thing an absent LAN makes impossible. Refusing the configuration
/// for either made the working part (IPv4 weighted routing, forwarding-only
/// LAN, or weighted IPv4 with IPv6 disabled) unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Degraded {
    /// `lan.masquerade #false`: the LAN is forwarding-only, so features that
    /// need NAT are unavailable. The weighted IPv4 default still installs.
    pub nat_unavailable: bool,
    /// At least one weighted uplink asks for IPv6 while the LAN is disabled,
    /// so prefix delegation cannot run. IPv4 weighted routing continues.
    pub ipv6_unavailable: bool,
}

impl Degraded {
    pub fn any(self) -> bool {
        self.nat_unavailable || self.ipv6_unavailable
    }
}

/// The deployment-shape facts behind [`Degraded`]. Pure: it reads the
/// configuration, never the host, and never installs anything.
pub fn degraded(config: &Config) -> Degraded {
    Degraded {
        nat_unavailable: config.lan.masquerade == Some(false),
        ipv6_unavailable: config
            .uplinks
            .iter()
            .any(|u| u.weight.is_some() && u.wan.ipv6)
            && !config.lan.enabled,
    }
}

const HASH: &str = "/proc/sys/net/ipv4/fib_multipath_hash_policy";
fn policy() -> Result<String, Error> {
    fs::read_to_string(HASH)
        .map(|s| s.trim().to_owned())
        .map_err(|e| error(format!("read {HASH}: {e}")))
}
fn set_policy(value: &str) -> Result<(), Error> {
    fs::write(HASH, value).map_err(|e| error(format!("write {HASH}: {e}")))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct HostRoute {
    target: String,
    devices: Vec<String>,
}
impl HostRoute {
    fn spec(&self) -> String {
        let mut spec = format!("{}/32 table main proto static metric {METRIC}", self.target);
        for dev in &self.devices {
            spec.push_str(&format!(" nexthop dev {dev}"));
        }
        spec
    }
    fn matches(&self, route: &Route) -> bool {
        route.dst == self.target
            && route.protocol.as_deref() == Some("static")
            && route.metric == Some(METRIC)
            && route.dev.is_none()
            && route.gateway.is_none()
            && matches!(route.kind.as_deref(), None | Some("unicast"))
            && route.nhid.is_none()
            && route.via.is_none()
            && route
                .nexthops
                .as_ref()
                .and_then(|v| v.as_array())
                .is_some_and(|hops| {
                    hops.len() == self.devices.len()
                        && hops.iter().zip(&self.devices).all(|(hop, dev)| {
                            hop["dev"] == *dev
                                && hop["weight"] == 1
                                && hop.get("gateway").is_none()
                                && hop.get("via").is_none()
                                && hop.get("nhid").is_none()
                        })
                })
    }
}

#[must_use]
#[derive(Debug)]
pub struct Active {
    v6: crate::ipv6::MultiWan,
    preferences: preference::Preferences,
    probe_routes: Vec<HostRoute>,
    leased_interfaces: Vec<String>,
    links: Vec<(WanSession, u16)>,
    owned: Vec<usize>,
    restore: Option<String>,
    hash_policy: HashPolicyState,
    degraded: Degraded,
    // Per-link reason when the weighted default cannot be installed without
    // replacing or shadowing an external route. Other links keep their health
    // and selection semantics.
    blocked: Vec<Option<&'static str>>,
}

/// Per-generation state of `fib_multipath_hash_policy`.
///
/// The sysctl is machine-global and shared with every other tool in the
/// namespace. Its value never decides whether the weighted default is correct,
/// so no value of this enum may fail a generation: each one is reported and
/// routed past. `Conflict` and the failure words are the states where the
/// gateway could not install the L4 policy it wanted; `External` is the
/// policy already being in place without this gateway having written it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HashPolicyState {
    /// No weighted default is installed, so the sysctl was not inspected.
    NotApplied,
    /// This gateway wrote `1` and recorded the previous value to restore.
    Applied,
    /// The sysctl already reads `1` from someone else; nothing was written
    /// and nothing is recorded to restore.
    External,
    /// This gateway had written `1` and recorded a restore value, and an
    /// external writer replaced it afterwards. The recorded pre-state no
    /// longer describes the sysctl, so restore is dropped instead of
    /// overwriting the external value.
    Conflict,
    /// The write was issued but reading back did not confirm `1`; nothing
    /// is claimed and nothing is restored.
    ReadbackMismatch,
    /// Writing `1` failed; the external value is left untouched.
    WriteFailed,
    /// The sysctl could not be read; the external value is left untouched.
    Unavailable,
}

impl HashPolicyState {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotApplied => "not_applied",
            Self::Applied => "applied",
            Self::External => "external",
            Self::Conflict => "conflict",
            Self::ReadbackMismatch => "readback_mismatch",
            Self::WriteFailed => "write_failed",
            Self::Unavailable => "unavailable",
        }
    }

    /// True when the L4 hash policy this gateway wanted is not in place and not
    /// owned by another tool either. `External` reads `1`, so it is reported
    /// but is not a degradation of packet distribution.
    fn degraded(self) -> bool {
        matches!(
            self,
            Self::Conflict | Self::ReadbackMismatch | Self::WriteFailed | Self::Unavailable
        )
    }
}

/// Reconcile the multipath hash policy once, without ever failing the caller.
///
/// The read/write pair is a seam so the decisions are testable without the
/// host's `/proc` entry. The rules:
///
/// * value already `1`: nothing is written; claim it only if a restore value
///   from an earlier write is still held, otherwise report `external`;
/// * value not `1` while a restore is held: an external writer replaced what
///   this gateway wrote. Drop the restore claim (so shutdown cannot write the
///   old value over the external one) and report `conflict`;
/// * value is neither `1` nor `0` (the kernel default) and no restore is held:
///   another tool chose a policy. Leave it untouched and report `external`;
/// * value is `0` and no restore is held: write `1`, read back, and claim
///   `applied` only on a confirmed `1`. A failed write, an unreadable sysctl
///   and a mismatched readback are reported as their own words and never
///   claimed as applied.
fn reconcile_hash_policy(
    restore: &mut Option<String>,
    state: &mut HashPolicyState,
    mut read: impl FnMut() -> Result<String, Error>,
    mut write: impl FnMut(&str) -> Result<(), Error>,
) {
    let current = match read() {
        Ok(value) => value,
        Err(error) => {
            transition_hash_policy(state, HashPolicyState::Unavailable, Some(&error));
            return;
        }
    };
    if current == "1" {
        let next = if restore.is_some() {
            HashPolicyState::Applied
        } else {
            HashPolicyState::External
        };
        transition_hash_policy(state, next, None);
        return;
    }
    if restore.is_some() {
        *restore = None;
        transition_hash_policy(state, HashPolicyState::Conflict, None);
        return;
    }
    // `0` is the kernel default: applying L4 hashing and restoring `0` on
    // shutdown is the feature's documented pre-state. Any other value was
    // deliberately set by another tool in this namespace and is preserved.
    if current != "0" {
        transition_hash_policy(state, HashPolicyState::External, None);
        return;
    }
    if let Err(error) = write("1") {
        transition_hash_policy(state, HashPolicyState::WriteFailed, Some(&error));
        return;
    }
    // The write was issued, so the pre-state is recorded before the readback:
    // a sysctl that did change must still be restorable even when the readback
    // cannot confirm it. Restore only writes while the value still reads `1`.
    *restore = Some(current);
    match read() {
        Ok(value) if value == "1" => transition_hash_policy(state, HashPolicyState::Applied, None),
        Ok(_) => transition_hash_policy(state, HashPolicyState::ReadbackMismatch, None),
        Err(error) => transition_hash_policy(state, HashPolicyState::Unavailable, Some(&error)),
    }
}

/// Record a transition of the per-generation hash policy state.
///
/// Reconciliation runs on every supervisor tick, so only a change is logged;
/// a state that has not changed (degraded or not) is not repeated. Entering a
/// degraded state is a warning carrying the triggering error when there is
/// one; the other transitions (including `external`, a policy preserved from
/// another tool) are informational. `applied` is only entered after the
/// confirmed readback above.
fn transition_hash_policy(
    state: &mut HashPolicyState,
    next: HashPolicyState,
    error: Option<&Error>,
) {
    if *state == next {
        return;
    }
    let previous = *state;
    *state = next;
    if next.degraded() {
        match error {
            Some(error) => tracing::warn!(
                %error,
                previous = previous.as_str(),
                state = next.as_str(),
                "multipath hash policy degraded; continuing without L4 policy"
            ),
            None => tracing::warn!(
                previous = previous.as_str(),
                state = next.as_str(),
                "multipath hash policy degraded; continuing without L4 policy"
            ),
        }
    } else {
        tracing::info!(
            previous = previous.as_str(),
            state = next.as_str(),
            "multipath hash policy state changed"
        );
    }
}

// The main-table metric reserved by weighted IPv4 defaults. An external route
// at this metric is preserved; affected lines report the existing `unavailable`
// status word. A skipped client preference keeps the line selectable but
// reports `preference_conflict` so callers know per-client policy was skipped.
pub const PREFERENCE_CONFLICT: &str = "preference_conflict";
const UNAVAILABLE: &str = "unavailable";

impl Active {
    pub fn prepare(config: &Config) -> Result<Self, Error> {
        Self::prepare_with_leased(config, &[])
    }

    /// Projected DHCP addresses remain owned by the lease client.
    pub fn prepare_with_leased(
        config: &Config,
        leased_interfaces: &[String],
    ) -> Result<Self, Error> {
        let slots: Vec<_> = (0..config.uplinks.len()).collect();
        Self::prepare_projected(config, leased_interfaces, &slots)
    }

    /// Keep policy resources indexed by desired configuration, not lease arrival order.
    pub fn prepare_projected(
        config: &Config,
        leased_interfaces: &[String],
        slots: &[usize],
    ) -> Result<Self, Error> {
        config.validate()?;
        validate(config)?;
        let degradation = degraded(config);
        // Prefix delegation needs a downstream LAN. A weighted IPv6 uplink
        // without one must not stop IPv4 weighted routing, and `MultiWan` would
        // try to start an IPv6 service bound to an empty LAN interface, so the
        // IPv6 half is disabled in this generation and reported instead.
        let mut v6_config = config.clone();
        if degradation.ipv6_unavailable {
            for u in &mut v6_config.uplinks {
                u.wan.ipv6 = false;
            }
        }
        let mut links = Vec::new();
        for u in &config.uplinks {
            let plan = weighted_plan(&u.wan)?;
            let index = plan.link(&mut Linux)?.ifindex;
            links.push((WanSession::unmanaged(plan, index), u.weight.unwrap()));
        }
        let mut a = Self {
            v6: crate::ipv6::MultiWan::new(&v6_config),
            preferences: preference::Preferences::new(config, slots)?,
            probe_routes: Vec::new(),
            leased_interfaces: leased_interfaces.to_vec(),
            blocked: vec![None; links.len()],
            links,
            owned: Vec::new(),
            restore: None,
            hash_policy: HashPolicyState::NotApplied,
            degraded: degradation,
        };
        if let Err(e) = a.install_probe_routes(config) {
            if let Err(rollback) = a.cleanup() {
                return Err(error(format!("{e}; rollback: {rollback}")));
            }
            return Err(e);
        }
        Ok(a)
    }

    // Strict reverse-path validation needs every shared link represented
    // even while its default is withdrawn. Never replace a foreign host route.
    fn desired_hosts(&self, config: &Config) -> Result<Vec<HostRoute>, Error> {
        let mut pending = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (u, (session, _)) in config.uplinks.iter().zip(&self.links) {
            let plan = &session.plan;
            if plan.prefix_len == 32 {
                continue;
            }
            let peers: Vec<_> = self
                .links
                .iter()
                .filter(|(s, _)| s.plan.gateway == plan.gateway)
                .collect();
            if peers.len() < 2 {
                continue;
            }
            let dns = u
                .dns_upstreams
                .iter()
                .flatten()
                .filter(|_| config.lan.dns_upstreams.is_empty())
                .filter_map(|&server| on_link_host(plan, server.ip()));
            let leased = lease_targets(config, plan, &self.leased_interfaces);
            for target in u
                .probe
                .map(|probe| *probe.tcp.ip())
                .into_iter()
                .chain(dns)
                .chain(leased)
                // Equal local addresses cannot disambiguate the connected route.
                // Keep every gateway reachable via device-bound sockets during failover.
                .chain(
                    (peers
                        .iter()
                        .filter(|(s, _)| s.plan.address == plan.address)
                        .count()
                        > 1)
                    .then_some(plan.gateway),
                )
            {
                if !seen.insert(target) {
                    continue;
                }
                if peers.iter().any(|(s, _)| s.plan.address == target) {
                    return Err(error("shared WAN resolver matches local address"));
                }

                let mut devices = Vec::new();
                for (s, _) in &peers {
                    s.checked_link(&mut Linux)?;
                    devices.push(s.plan.interface.clone());
                }
                pending.push(HostRoute {
                    target: target.to_string(),
                    devices,
                });
            }
        }
        Ok(pending)
    }

    fn install_probe_routes(&mut self, config: &Config) -> Result<(), Error> {
        let pending = self.desired_hosts(config)?;
        let missing = Self::missing_host_routes(&pending, |host| {
            Ok(!Linux
                .run(&["-4", "route", "show", "table", "main", "exact", host])?
                .is_empty())
        })?;
        // Removing the last IPv4 address can flush unrelated device routes.
        // Finish conflict checks before installing even the first address.
        self.addresses()?;
        for spec in missing {
            Self::change_probe("add", &spec.spec())?;
            self.probe_routes.push(spec);
        }
        Ok(())
    }

    // Only targets with no existing route (any metric/protocol) are installed.
    // An external route is preserved and its target skipped instead of replaced.
    fn missing_host_routes(
        pending: &[HostRoute],
        mut exists: impl FnMut(&str) -> Result<bool, Error>,
    ) -> Result<Vec<HostRoute>, Error> {
        let mut missing = Vec::new();
        for route in pending {
            let host = format!("{}/32", route.target);
            if !exists(&host)? {
                missing.push(route.clone());
            }
        }
        Ok(missing)
    }

    /// DNS-only. `dns_applied_cleanup` means committed; keep serving and retry
    /// stale route removal on the next reload or shutdown. Other errors reject.
    pub fn reload_dns(
        &mut self,
        next: &Config,
        apply: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let desired = self.desired_hosts(next)?;
        if desired.is_empty() && self.probe_routes.is_empty() {
            return apply();
        }
        Self::switch_hosts(
            &mut self.probe_routes,
            &desired,
            Self::read_hosts,
            Self::change_probe,
            apply,
        )
    }

    fn switch_hosts(
        owned: &mut Vec<HostRoute>,
        desired: &[HostRoute],
        mut read: impl FnMut() -> Result<Vec<Route>, Error>,
        mut change: impl FnMut(&str, &str) -> Result<(), Error>,
        apply: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let routes = read()?;
        let mut missing = Vec::new();
        for host in desired {
            let mut present = false;
            for route in routes.iter().filter(|r| r.dst == host.target) {
                if owned.contains(host) && host.matches(route) && !present {
                    present = true;
                }
            }
            // A route already exists for this target. Only an exact owned
            // identity counts as present; any foreign or ambiguous route is
            // preserved and this target is skipped instead of replaced.
            if !present {
                if routes.iter().any(|r| r.dst == host.target) {
                    // A foreign route replaced ours: drop the claim.
                    owned.retain(|h| h != host);
                } else {
                    missing.push(host);
                }
            }
        }
        let mut added = Vec::new();
        let result = missing
            .into_iter()
            .try_for_each(|host| {
                change("add", &host.spec())?;
                added.push(host.clone());
                Ok(())
            })
            .and_then(|()| apply());
        if let Err(e) = result {
            // Re-read before rollback: even a failed callback may have changed routes.
            if let Err(rollback) = Self::prune(&mut added, &[], read, change) {
                for host in added {
                    if !owned.contains(&host) {
                        owned.push(host);
                    }
                }
                return Err(error(format!("{e}; rollback: {rollback}")));
            }
            return Err(e);
        }
        for host in added {
            if !owned.contains(&host) {
                owned.push(host);
            }
        }
        Self::prune(owned, desired, read, change).map_err(|e| e.with_kind("dns_applied_cleanup"))
    }

    fn prune(
        owned: &mut Vec<HostRoute>,
        desired: &[HostRoute],
        read: impl FnOnce() -> Result<Vec<Route>, Error>,
        mut change: impl FnMut(&str, &str) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if owned.iter().all(|h| desired.contains(h)) {
            return Ok(());
        }
        let routes = read()?;
        let mut result = Ok(());
        owned.retain(|host| {
            if desired.contains(host) {
                return true;
            }
            if routes.iter().any(|r| host.matches(r))
                && let Err(e) = change("del", &host.spec())
            {
                result = Err(e);
                return true;
            }
            false
        });
        result
    }

    fn read_hosts() -> Result<Vec<Route>, Error> {
        let bytes = Linux.run(&["-j", "-4", "route", "show", "table", "main"])?;
        let routes: Vec<Route> =
            serde_json::from_slice(&bytes).map_err(|_| error("invalid WAN host route readback"))?;
        Ok(routes)
    }

    fn maintain_hosts(&self) -> Result<(), Error> {
        if self.probe_routes.is_empty() {
            return Ok(());
        }
        let routes = Self::read_hosts()?;
        for host in &self.probe_routes {
            // Never replace a foreign route, even with a different metric.
            if !routes.iter().any(|r| r.dst == host.target) {
                Self::change_probe("add", &host.spec())?;
            }
        }
        Ok(())
    }

    fn change_probe(op: &str, spec: &str) -> Result<(), Error> {
        let mut args = vec!["-4", "route", op];
        args.extend(spec.split_ascii_whitespace());
        Linux.run(&args)?;
        Ok(())
    }

    fn addresses(&mut self) -> Result<Vec<bool>, Error> {
        let mut available = vec![true; self.links.len()];
        for ((s, _), present) in self.links.iter_mut().zip(&mut available) {
            let link = match s.checked_link(&mut Linux) {
                Ok(link) => link,
                Err(_) if s.plan.prefix_len == 32 => {
                    // A PPP device can disappear ahead of the session monitor.
                    *present = false;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if !link.flags.iter().any(|f| f == "UP") && s.plan.prefix_len != 32 {
                return Err(error("weighted WAN interface down"));
            }
            if s.plan.prefix_len == 32 {
                let mut ips = link.addr_info.iter().filter(|a| a.family != "inet6");
                *present = link.flags.iter().any(|f| f == "UP")
                    && link.flags.iter().any(|f| f == "POINTOPOINT")
                    && ips.next().is_some_and(|a| {
                        a.family == "inet"
                            && a.local == s.plan.address.to_string()
                            && a.prefixlen == 32
                    })
                    && ips.next().is_none();
                continue;
            }
            let leased = self.leased_interfaces.contains(&s.plan.interface);
            if leased {
                // Lease withdrawal or replacement can race generation teardown.
                *present = matches!(s.plan.addressed_as(&link, true), Ok(true));
                continue;
            }
            if !s.plan.addressed(&link)? {
                s.added_address = false;
                s.plan.address_change(&mut Linux, "add")?;
                s.added_address = true;
                if !s.plan.addressed(&s.checked_link(&mut Linux)?)? {
                    return Err(error("weighted WAN address missing"));
                }
            }
        }
        Ok(available)
    }

    pub fn selected(&self) -> &[usize] {
        &self.owned
    }

    /// Why an otherwise enabled line is not in `selected`, when the weighted
    /// default could not be installed without replacing an external route.
    pub fn unavailable(&self, index: usize) -> Option<&'static str> {
        self.blocked.get(index).copied().flatten()
    }

    /// Whether this line's client preference was skipped because an external
    /// rule or route occupies its priority/guard/table.
    pub fn preference_conflict(&self, index: usize) -> bool {
        self.preferences.unavailable(index)
    }

    /// Deployment-shape gaps reported instead of refusing the configuration:
    /// forwarding-only LAN (no NAT) and weighted IPv6 without a LAN.
    pub fn degraded(&self) -> Degraded {
        self.degraded
    }

    /// Current `fib_multipath_hash_policy` state word for this generation:
    /// `not_applied`, `applied`, `external`, `conflict`,
    /// `readback_mismatch`, `write_failed` or `unavailable`. Callers must
    /// not read `external` as this gateway having applied the policy.
    pub fn multipath_hash_policy(&self) -> &'static str {
        self.hash_policy.as_str()
    }

    /// True when the L4 policy was wanted and is neither in place nor held by
    /// another tool (`conflict`, readback/write failure, unreadable).
    pub fn multipath_hash_policy_degraded(&self) -> bool {
        self.hash_policy.degraded()
    }

    fn routes(&self) -> Result<Vec<Route>, Error> {
        self.links[0].0.plan.routes(&mut Linux)
    }
    fn matches(&self, r: &Route) -> bool {
        r.dst == "default"
            && matches!(r.kind.as_deref(), None | Some("unicast"))
            && r.nhid.is_none()
            && r.via.is_none()
            && !self.owned.is_empty()
            && r.protocol.as_deref() == Some("static")
            && r.metric == Some(METRIC)
            && self.matches_hops(r)
    }
    // A default at the reserved metric that does not match our exact identity
    // is external and must never be replaced or deleted.
    fn reserved_metric_conflict(&self, routes: &[Route]) -> bool {
        routes
            .iter()
            .any(|r| r.metric == Some(METRIC) && !self.matches(r))
    }
    fn matches_hops(&self, r: &Route) -> bool {
        if let [i] = self.owned.as_slice()
            && r.nexthops.is_none()
        {
            let p = &self.links[*i].0.plan;
            return r.dev.as_ref() == Some(&p.interface) && r.gateway == gateway(p);
        }
        r.gateway.is_none()
            && r.dev.is_none()
            && r.nexthops
                .as_ref()
                .and_then(|v| v.as_array())
                .is_some_and(|hops| {
                    hops.len() == self.owned.len()
                        && hops.iter().zip(&self.owned).all(|(h, &i)| {
                            let (s, w) = &self.links[i];
                            h["dev"] == s.plan.interface
                                && match gateway(&s.plan) {
                                    Some(ip) => h["gateway"] == ip.to_string(),
                                    None => h.get("gateway").is_none(),
                                }
                                && h.get("via").is_none()
                                && h.get("nhid").is_none()
                                && h["weight"] == *w
                        })
                })
    }

    fn change(&self, op: &str, selected: &[usize]) -> Result<(), Error> {
        let mut args = format!("-4 route {op} default table main proto static metric {METRIC}");
        for &i in selected {
            let (s, w) = &self.links[i];
            s.checked_link(&mut Linux)?;
            if selected.len() > 1 {
                args.push_str(" nexthop");
            }
            if let Some(ip) = gateway(&s.plan) {
                args.push_str(&format!(" via {ip}"));
            }
            args.push_str(&format!(" dev {}", s.plan.interface));
            if selected.len() > 1 {
                args.push_str(&format!(" weight {w}"));
            }
        }
        Linux.run(&args.split_ascii_whitespace().collect::<Vec<_>>())?;
        Ok(())
    }

    pub fn reconcile(&mut self) -> Result<(), Error> {
        self.reconcile_enabled(&vec![true; self.links.len()])
    }
    pub fn reconcile_enabled(&mut self, enabled: &[bool]) -> Result<(), Error> {
        if enabled.len() != self.links.len() {
            return Err(error("weighted uplink count mismatch"));
        }
        self.blocked.fill(None);
        let routes = self.routes()?;
        if !routes.iter().any(|r| self.matches(r)) {
            self.owned.clear();
        }
        // A non-owned default in the reserved metric cannot be replaced without
        // deleting an external route. Preserve it and report the affected
        // lines unavailable rather than refusing the whole gateway.
        let foreign_metric = self.reserved_metric_conflict(&routes);
        let available = self.addresses()?;
        self.maintain_hosts()?;
        let selected: Vec<_> = enabled
            .iter()
            .enumerate()
            .filter_map(|(i, &on)| (on && available[i]).then_some(i))
            .collect();
        if foreign_metric {
            // A foreign route occupies the reserved metric. Withdraw only our
            // exact own route if it is still present, preserve the external
            // route, and report the affected lines blocked.
            if !self.owned.is_empty() && routes.iter().any(|r| self.matches(r)) {
                self.change("del", &self.owned)?;
            }
            self.owned.clear();
            self.v6
                .reconcile(&[])
                .map_err(|e| error(format!("weighted IPv6: {e}")))?;
            self.preferences.reconcile(&[])?;
            for &i in &selected {
                self.blocked[i] = Some(UNAVAILABLE);
            }
            return Ok(());
        }
        self.v6
            .reconcile(&selected)
            .map_err(|e| error(format!("weighted IPv6: {e}")))?;
        if selected.is_empty() {
            self.preferences.reconcile(&selected)?;
            if !self.owned.is_empty() {
                self.change("del", &self.owned)?;
            }
            // External defaults may remain; only our own identity must be gone.
            if self.routes()?.iter().any(|r| self.matches(r)) {
                return Err(error("weighted default withdrawal mismatch"));
            }
            self.owned.clear();
            return Ok(());
        }
        // The hash policy affects ECMP distribution, not route-table
        // correctness. An external value, a failed write or a mismatched
        // readback is reported on the generation and never fails it.
        reconcile_hash_policy(&mut self.restore, &mut self.hash_policy, policy, set_policy);
        if self.owned != selected {
            self.change(
                if self.owned.is_empty() {
                    "add"
                } else {
                    "replace"
                },
                &selected,
            )?;
            self.owned = selected;
        }
        if !self.routes()?.iter().any(|r| self.matches(r)) {
            return Err(error("weighted default readback mismatch"));
        }
        self.preferences.reconcile(&self.owned)
    }

    pub fn remove_route(&mut self) -> Result<(), Error> {
        let preference_cleanup = self
            .v6
            .reconcile(&[])
            .map_err(|e| error(format!("weighted IPv6 cleanup: {e}")))
            .and(self.preferences.cleanup());
        if !self.owned.is_empty() {
            if self.routes()?.iter().any(|r| self.matches(r)) {
                self.change("del", &self.owned)?;
            }
            self.owned.clear();
        }
        self.restore_hash_policy()?;
        preference_cleanup
    }

    /// Undo this gateway's hash-policy write. Restore is attempted only when
    /// the value still reads `1`; an external writer replaced it otherwise, and
    /// writing the recorded pre-state over that value would be the silent
    /// overwrite this feature exists to avoid. A read or write failure on the
    /// way out stays an error: the sysctl may still hold what this gateway set.
    fn restore_hash_policy(&mut self) -> Result<(), Error> {
        restore_hash_policy(&mut self.restore, &mut self.hash_policy, policy, set_policy)
    }

    pub fn cleanup(&mut self) -> Result<(), Error> {
        self.remove_route()?;
        let mut result = Self::prune(
            &mut self.probe_routes,
            &[],
            Self::read_hosts,
            Self::change_probe,
        );
        for (s, _) in self.links.iter_mut().rev() {
            result = result.and(s.stop());
        }
        result
    }
}

/// Undo this gateway's hash-policy write, without ever overwriting a value
/// another tool put there afterwards.
///
/// Restore runs only when a write of this gateway is still claimed (`restore`
/// is held) and the sysctl still reads `1`. A different value means someone
/// else replaced it, so the recorded pre-state no longer describes this
/// namespace: the claim is dropped and the conflict reported. A read or write
/// failure propagates: the sysctl may still hold what this gateway set, and
/// saying nothing would leave that write behind. With no claim nothing is read
/// or written at all.
fn restore_hash_policy(
    restore: &mut Option<String>,
    state: &mut HashPolicyState,
    mut read: impl FnMut() -> Result<String, Error>,
    mut write: impl FnMut(&str) -> Result<(), Error>,
) -> Result<(), Error> {
    let Some(old) = restore.take() else {
        return Ok(());
    };
    if read()? != "1" {
        transition_hash_policy(state, HashPolicyState::Conflict, None);
        return Ok(());
    }
    write(&old)?;
    transition_hash_policy(state, HashPolicyState::NotApplied, None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(n: u8) -> HostRoute {
        HostRoute {
            target: format!("192.0.2.{n}"),
            devices: vec!["wan0".into(), "wan1".into()],
        }
    }
    fn snapshot() -> Result<Vec<Route>, Error> {
        Ok([1,53].map(|n|serde_json::from_value(serde_json::json!({"dst":host(n).target,"protocol":"static","metric":METRIC,"nexthops":[{"dev":"wan0","weight":1},{"dev":"wan1","weight":1}]})).unwrap()).into())
    }
    #[test]
    fn dns_switch_preserves_shared_target() {
        let mut owned = vec![host(1), host(53), host(55)];
        let events = std::cell::RefCell::new(Vec::new());
        Active::switch_hosts(
            &mut owned,
            &[host(1), host(54)],
            snapshot,
            |op, spec| {
                events.borrow_mut().push(format!("{op} {spec}"));
                Ok(())
            },
            || {
                events.borrow_mut().push("apply".into());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(owned, [host(1), host(54)]);
        assert_eq!(
            events.into_inner(),
            [
                format!("add {}", host(54).spec()),
                "apply".into(),
                format!("del {}", host(53).spec())
            ]
        );
    }
    #[test]
    fn dns_switch_preserves_foreign_target_and_tracks_errors() {
        let mut owned = vec![host(1)];
        // A foreign route to the desired target is preserved, not replaced;
        // the DNS change itself still applies and stale own routes are pruned.
        let mut ops = Vec::new();
        Active::switch_hosts(
            &mut owned,
            &[host(53)],
            snapshot,
            |op, spec| {
                ops.push(format!("{op} {spec}"));
                Ok(())
            },
            || Ok(()),
        )
        .unwrap();
        assert_eq!(ops, [format!("del {}", host(1).spec())]);
        // The foreign target was never adopted; the stale own target was pruned.
        assert!(owned.is_empty());
        assert!(
            Active::switch_hosts(
                &mut owned,
                &[host(54)],
                snapshot,
                |op, _| {
                    assert_eq!(op, "add");
                    Ok(())
                },
                || Err(error("apply"))
            )
            .is_err()
        );
        // The failed addition was rolled back; nothing foreign was claimed.
        assert!(owned.is_empty());
    }
    #[test]
    fn dns_partial_add_rollback_and_post_commit_failure() {
        let mut owned = vec![host(1)];
        let mut first = true;
        let mut ops = Vec::new();
        let err = Active::switch_hosts(
            &mut owned,
            &[host(53), host(54)],
            || {
                let mut routes = snapshot()?;
                if first {
                    // Drop the route to the first desired target so it is
                    // re-added; host(54) is not owned yet either.
                    routes.retain(|r| r.dst != host(53).target);
                    first = false;
                }
                Ok(routes)
            },
            |op, spec| {
                ops.push(op.to_owned());
                if spec == host(54).spec() {
                    return Err(error("add"));
                }
                Ok(())
            },
            || panic!(),
        )
        .unwrap_err();
        assert_eq!(err.kind(), None);
        assert_eq!(ops, ["add", "add", "del"]);
        assert_eq!(owned, [host(1)]);
        let err = Active::switch_hosts(
            &mut owned,
            &[],
            snapshot,
            |op, _| {
                assert_eq!(op, "del");
                Err(error("delete"))
            },
            || Ok(()),
        )
        .unwrap_err();
        assert_eq!(err.kind(), Some("dns_applied_cleanup"));
        assert_eq!(owned, [host(1)]);
    }
    #[test]
    fn host_cleanup_requires_exact_multipath_identity() {
        let host = HostRoute {
            target: "192.0.2.53".into(),
            devices: vec!["wan0".into(), "wan1".into()],
        };
        let route = serde_json::json!({"dst":"192.0.2.53","protocol":"static","metric":METRIC,
            "nexthops":[{"dev":"wan0","weight":1},{"dev":"wan1","weight":1}]});
        let matches = |v| host.matches(&serde_json::from_value(v).unwrap());
        assert!(matches(route.clone()));
        for (path, value) in [
            ("/metric", serde_json::json!(55)),
            ("/nexthops/0/dev", serde_json::json!("other")),
            ("/nexthops/1/weight", serde_json::json!(2)),
            ("/protocol", serde_json::json!("boot")),
        ] {
            let mut foreign = route.clone();
            *foreign.pointer_mut(path).unwrap() = value;
            assert!(!matches(foreign));
        }
    }

    const CONFIG: &str = r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns {
    upstream "192.0.2.1:53"
}
uplink "a" {
    priority 1
    weight 1
    wan { interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1"; }
}
uplink "b" {
    priority 2
    weight 256
    wan { interface "wan1"; address "198.51.100.2/24"; gateway "198.51.100.1"; }
}
"#;
    #[test]
    fn resolver_route_only_for_remote_on_link_hosts() {
        let config = Config::parse(CONFIG).unwrap();
        let plan = weighted_plan(&config.uplinks[0].wan).unwrap();
        let resolve =
            |s: &str| on_link_host(&plan, s.parse::<std::net::SocketAddr>().unwrap().ip());
        assert_eq!(
            resolve("192.0.2.53:5353"),
            Some(Ipv4Addr::new(192, 0, 2, 53))
        );
        for server in [
            "192.0.2.2:53",
            "192.0.2.0:53",
            "192.0.2.255:53",
            "198.51.100.53:53",
            "[::1]:53",
        ] {
            assert_eq!(resolve(server), None, "{server}");
        }
    }

    #[test]
    fn weighted_shared_subnet() {
        let shared = CONFIG
            .replace("198.51.100.2", "192.0.2.3")
            .replace("198.51.100.1", "192.0.2.1");
        Config::parse(&shared).unwrap();
        let same = shared.replace(".3/24", ".2/24");
        Config::parse(&same).unwrap();
        let dual = same.replace("interface ", "ipv6 #true; interface ");
        Config::parse(&format!("{dual}\nlan {{ enabled #true; interface \"lan0\"; address \"192.168.1.1/25\"; pool-start \"192.168.1.10\"; pool-end \"192.168.1.20\"; lease-path \"/tmp/leases\"; }}" )).unwrap();
        for text in [
            shared.replace(".3/24", ".3/25"),
            shared.replace(".2/24", ".2/25"),
            shared.replacen(r#"gateway "192.0.2.1""#, r#"gateway "192.0.2.4""#, 1),
        ] {
            assert!(Config::parse(&text).is_err(), "{text}");
        }
    }

    #[test]
    #[ignore = "requires unshare -Urn and iproute2"]
    fn isolated_same_address() {
        if !crate::ipv6::isolated("isolated_same_address") {
            return;
        }
        for dev in ["wan0", "wan1"] {
            Linux.run(&["link", "add", dev, "type", "dummy"]).unwrap();
            Linux.run(&["link", "set", dev, "up"]).unwrap();
        }
        let config = Config::parse(&CONFIG.replace("198.51.100", "192.0.2")).unwrap();
        let mut active = Active::prepare(&config).unwrap();
        active.reconcile().unwrap();
        for dev in ["wan0", "wan1"] {
            let route = Linux
                .run(&["-4", "route", "get", "192.0.2.1", "oif", dev])
                .unwrap();
            assert!(
                String::from_utf8(route)
                    .unwrap()
                    .contains(&format!("dev {dev} src 192.0.2.2"))
            );
        }
        active.reconcile_enabled(&[false, true]).unwrap();
        assert_eq!(active.selected(), &[1]);
        active.cleanup().unwrap();
        assert!(Linux.run(&["-4", "route"]).unwrap().is_empty());
    }

    #[test]
    fn weighted_shared_subnet_probes() {
        let shared = CONFIG
            .replace("198.51.100.2", "192.0.2.3")
            .replace("198.51.100.1", "192.0.2.1");
        let first = shared.replace(
            "priority 1",
            "priority 1\nprobe { tcp \"192.0.2.1:80\"; failures 1; }",
        );
        let second = |text: &str| {
            text.replace(
                "priority 2",
                "priority 2\nprobe { tcp \"192.0.2.1:80\"; failures 1; }",
            )
        };
        for text in [&first, &second(&shared), &second(&first)] {
            Config::parse(text).unwrap();
        }
        for (text, sibling) in [(&first, "192.0.2.3"), (&second(&shared), "192.0.2.2")] {
            let text = text.replace("192.0.2.1:80", &format!("{sibling}:80"));
            assert_eq!(
                Config::parse(&text).unwrap_err().message(),
                "weighted probe target matches a configured local address",
            );
        }
    }

    #[test]
    fn weighted_probes_reject_configured_listener_addresses() {
        let config = CONFIG.replace(
            "priority 1",
            "priority 1\nprobe { tcp \"192.0.2.1:80\"; failures 1; }",
        );
        for listen in ["192.0.2.1:8080", "[::ffff:192.0.2.1]:8080"] {
            let text = config.replace(
                "listen \"127.0.0.1:8080\"",
                &format!("listen \"{listen}\"\ntls {{ server-name \"gw.example\" }}"),
            );
            assert_eq!(
                Config::parse(&text).unwrap_err().message(),
                "weighted probe target matches a configured local address",
            );
        }
    }

    #[test]
    fn weighted_shared_lease_targets() {
        let mut config = Config::parse(
            &CONFIG
                .replace("198.51.100.2", "192.0.2.3")
                .replace("198.51.100.1", "192.0.2.1"),
        )
        .unwrap();
        config.dns.learned_devices = vec![
            ("192.0.2.53:53".parse().unwrap(), "wan0".into()),
            ("192.0.2.54:53".parse().unwrap(), "wan1".into()),
            ("203.0.113.1:53".parse().unwrap(), "wan0".into()),
        ];
        let plan = weighted_plan(&config.uplinks[0].wan).unwrap();
        let server = Ipv4Addr::new(192, 0, 2, 67);
        config.uplinks[0].wan.dhcp_server = Some(server);
        assert_eq!(
            lease_targets(&config, &plan, &["wan0".into(), "wan1".into()]).collect::<Vec<_>>(),
            [server, Ipv4Addr::new(192, 0, 2, 53)]
        );
        assert_eq!(
            lease_targets(&config, &plan, &[]).collect::<Vec<_>>(),
            [Ipv4Addr::new(192, 0, 2, 53)]
        );
        config.uplinks[0].wan.dhcp_server = Some(Ipv4Addr::new(203, 0, 113, 67));
        assert_eq!(
            lease_targets(&config, &plan, &["wan0".into()]).collect::<Vec<_>>(),
            [Ipv4Addr::new(192, 0, 2, 53)]
        );
    }

    #[test]
    fn weighted_validation() {
        for (servers, valid) in [
            (r#""192.0.2.3:5353""#, true),
            ("", false),
            (r#""192.0.2.3:0""#, false),
        ] {
            let text = CONFIG.replace("weight 256", &format!("weight 256\ndns-upstream {servers}"));
            assert_eq!(Config::parse(&text).is_ok(), valid, "{servers}");
        }
        for (target, valid) in [
            ("198.51.100.1", true),
            ("192.0.2.1", false),
            ("198.51.100.2", false),
            ("198.51.100.0", false),
            ("198.51.100.255", false),
        ] {
            let text = CONFIG.replace(
                "weight 256",
                &format!("weight 256\nprobe {{ tcp \"{target}:80\"; failures 1; }}"),
            );
            assert_eq!(Config::parse(&text).is_ok(), valid, "{target}");
        }
        for (from, to) in [
            ("weight 256", ""),
            ("weight 256", "weight 257"),
            ("weight 1", "weight 0"),
            (
                "weight 256",
                "weight 1
probe { tcp \"192.0.2.1:80\"; failures 1; }",
            ),
        ] {
            assert!(Config::parse(&CONFIG.replace(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn weighted_deployment_gaps_are_reported_not_refused() {
        // Forwarding-only LAN: no NAT is installed, but the weighted IPv4
        // routes still install, so the configuration is accepted.
        let lan = r#"lan { enabled #true; interface "lan0"; address "192.168.1.1/25";
            pool-start "192.168.1.10"; pool-end "192.168.1.20"; lease-path "/tmp/leases";
            masquerade #false; }"#;
        let config = Config::parse(&format!("{CONFIG}{lan}")).unwrap();
        validate(&config).unwrap();
        assert_eq!(
            degraded(&config),
            Degraded {
                nat_unavailable: true,
                ipv6_unavailable: false,
            }
        );
        // IPv6 on a weighted uplink needs an enabled LAN for prefix
        // delegation; without one only the IPv6 half is unavailable.
        let config =
            Config::parse(&CONFIG.replace("interface ", "ipv6 #true; interface ")).unwrap();
        validate(&config).unwrap();
        assert_eq!(
            degraded(&config),
            Degraded {
                nat_unavailable: false,
                ipv6_unavailable: true,
            }
        );
        // Both gaps together are still accepted and both are reported.
        let lan = r#"lan { enabled #true; interface "lan0"; address "192.168.1.1/25";
            pool-start "192.168.1.10"; pool-end "192.168.1.20"; lease-path "/tmp/leases";
            masquerade #false; }"#;
        let both = CONFIG.replace("interface ", "ipv6 #true; interface ");
        let config = Config::parse(&format!("{both}{lan}")).unwrap();
        assert!(degraded(&config).any());
        // Real routing invariants remain refusals.
        let shared = CONFIG
            .replace("198.51.100.2", "192.0.2.3")
            .replace("198.51.100.1", "192.0.2.1");
        assert!(Config::parse(&shared.replace(".3/24", ".3/25")).is_err());
    }

    #[test]
    fn hash_policy_degrades_without_failing_the_generation() {
        let read = |value: &str| value.to_owned();
        // Kernel default: write `1`, record `0`, restore on exit.
        let mut restore = None;
        let mut state = HashPolicyState::NotApplied;
        let value = std::cell::RefCell::new(read("0"));
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || Ok(value.borrow().clone()),
            |next| {
                *value.borrow_mut() = next.to_owned();
                Ok(())
            },
        );
        assert_eq!(state, HashPolicyState::Applied);
        assert_eq!(restore.as_deref(), Some("0"));
        assert_eq!(*value.borrow(), "1");
        restore_hash_policy(
            &mut restore,
            &mut state,
            || Ok(value.borrow().clone()),
            |next| {
                *value.borrow_mut() = next.to_owned();
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(*value.borrow(), "0");
        assert_eq!(restore, None);
        assert_eq!(state, HashPolicyState::NotApplied);

        // A policy another tool chose is preserved, never overwritten.
        let mut restore = None;
        let mut state = HashPolicyState::NotApplied;
        let mut writes = Vec::new();
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || Ok("2".into()),
            |next| {
                writes.push(next.to_owned());
                Ok(())
            },
        );
        assert_eq!(state, HashPolicyState::External);
        assert!(restore.is_none());
        assert!(writes.is_empty());
        assert!(!state.degraded(), "an external L4 policy is not a failure");

        // Already `1` from another tool: nothing is written or claimed.
        let mut restore = None;
        let mut state = HashPolicyState::NotApplied;
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || Ok("1".into()),
            |_| panic!("an external 1 must not be written"),
        );
        assert_eq!(state, HashPolicyState::External);
        assert!(restore.is_none());

        // This gateway wrote `1` after `0`; another tool then set `2`. The
        // conflict is reported, the restore claim is dropped, and shutdown
        // does not write `0` over the external value.
        let mut restore = Some("0".into());
        let mut state = HashPolicyState::Applied;
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || Ok("2".into()),
            |_| panic!("a conflict must not be rewritten"),
        );
        assert_eq!(state, HashPolicyState::Conflict);
        assert!(state.degraded());
        assert!(restore.is_none());
        let mut writes = Vec::new();
        restore_hash_policy(
            &mut restore,
            &mut state,
            || Ok("2".into()),
            |next| {
                writes.push(next.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert!(writes.is_empty());
        assert_eq!(state, HashPolicyState::Conflict);

        // Write issued but readback did not confirm `1`: not claimed as
        // applied, and the recorded pre-state is not written over a changed
        // value at shutdown.
        let mut restore = None;
        let mut state = HashPolicyState::NotApplied;
        let reads = std::cell::Cell::new(0);
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || {
                let n = reads.get();
                reads.set(n + 1);
                Ok(if n == 0 { "0".into() } else { "2".into() })
            },
            |_| Ok(()),
        );
        assert_eq!(state, HashPolicyState::ReadbackMismatch);
        assert_eq!(restore.as_deref(), Some("0"));
        let mut writes = Vec::new();
        restore_hash_policy(
            &mut restore,
            &mut state,
            || Ok("2".into()),
            |next| {
                writes.push(next.to_owned());
                Ok(())
            },
        )
        .unwrap();
        assert!(writes.is_empty());
        assert!(restore.is_none());

        // A failed write leaves the external value untouched and claims nothing.
        let mut restore = None;
        let mut state = HashPolicyState::NotApplied;
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || Ok("0".into()),
            |_| Err(error("denied")),
        );
        assert_eq!(state, HashPolicyState::WriteFailed);
        assert!(restore.is_none());
        assert!(state.degraded());

        // An unreadable sysctl is reported, not fatal, and writes nothing.
        let mut restore = None;
        let mut state = HashPolicyState::NotApplied;
        reconcile_hash_policy(
            &mut restore,
            &mut state,
            || Err(error("unreadable")),
            |_| panic!("an unreadable policy must not be written"),
        );
        assert_eq!(state, HashPolicyState::Unavailable);
        assert!(state.degraded());
    }

    #[test]
    fn hash_policy_restore_failure_is_not_swallowed() {
        let mut restore = Some("0".into());
        let mut state = HashPolicyState::Applied;
        // A read failure on the way out means the sysctl may still hold `1`.
        assert!(
            restore_hash_policy(
                &mut restore,
                &mut state,
                || Err(error("unreadable")),
                |_| panic!("must not write when the value is unknown"),
            )
            .is_err()
        );
        assert_eq!(restore, None);
        // A write failure is surfaced rather than reported as restored.
        assert!(
            restore_hash_policy(
                &mut Some("0".into()),
                &mut HashPolicyState::Applied,
                || Ok("1".into()),
                |_| Err(error("denied")),
            )
            .is_err()
        );
        // With no claim the sysctl is not read at all.
        let mut restore = None;
        let mut state = HashPolicyState::Conflict;
        restore_hash_policy(
            &mut restore,
            &mut state,
            || panic!("no claim means no read"),
            |_| panic!("no claim means no write"),
        )
        .unwrap();
    }
    /// Fields captured from one `tracing` event, keyed by field name.
    type CapturedFields = std::collections::BTreeMap<String, String>;

    struct EventRecorder;

    thread_local! {
        static EVENTS: std::cell::RefCell<Option<Vec<CapturedFields>>> =
            const { std::cell::RefCell::new(None) };
    }

    impl EventRecorder {
        fn messages(&self) -> Vec<CapturedFields> {
            EVENTS.with_borrow(|events| events.clone().unwrap())
        }
    }

    /// Collects every field of one event as its `Debug` rendering.
    #[derive(Default)]
    struct FieldCollector {
        fields: CapturedFields,
    }

    impl tracing::field::Visit for FieldCollector {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            self.fields
                .insert(field.name().to_owned(), format!("{value:?}"));
        }
    }

    fn field(event: &CapturedFields, name: &str) -> String {
        event
            .get(name)
            .map(|value| value.trim_matches('"').to_owned())
            .unwrap_or_default()
    }

    impl tracing::Subscriber for EventRecorder {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            EVENTS.with_borrow_mut(|events| {
                let Some(events) = events else { return };
                let mut collector = FieldCollector::default();
                event.record(&mut collector);
                collector
                    .fields
                    .insert("level".into(), event.metadata().level().to_string());
                events.push(collector.fields);
            });
        }

        fn enter(&self, _span: &tracing::span::Id) {}
        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// One recorder per test binary, like the LAN test binary uses for its
    /// silence events. The thread-local buffer keeps concurrent tests apart.
    fn capture_events(body: impl FnOnce(&EventRecorder)) {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            tracing::subscriber::set_global_default(EventRecorder)
                .expect("the weighted active tests install exactly one global tracing recorder");
            tracing::callsite::rebuild_interest_cache();
        });
        EVENTS.set(Some(Vec::new()));
        body(&EventRecorder);
        EVENTS.set(None);
    }

    #[test]
    fn hash_policy_state_changes_are_logged_once() {
        capture_events(|recorder| {
            let value = std::cell::RefCell::new("0".to_owned());
            let mut restore = None;
            let mut state = HashPolicyState::NotApplied;
            reconcile_hash_policy(
                &mut restore,
                &mut state,
                || Ok(value.borrow().clone()),
                |next| {
                    *value.borrow_mut() = next.to_owned();
                    Ok(())
                },
            );
            assert_eq!(state, HashPolicyState::Applied);
            // A tick that observes the same state writes nothing new.
            reconcile_hash_policy(
                &mut restore,
                &mut state,
                || Ok(value.borrow().clone()),
                |_| panic!("an unchanged applied state must not be rewritten"),
            );
            assert_eq!(state, HashPolicyState::Applied);
            assert_eq!(recorder.messages().len(), 1, "one transition, one event");

            // Another tool replaces what this gateway wrote: dropping the
            // restore claim is a warning transition, not a silent one.
            *value.borrow_mut() = "2".to_owned();
            reconcile_hash_policy(
                &mut restore,
                &mut state,
                || Ok(value.borrow().clone()),
                |_| panic!("a policy changed by another tool must not be rewritten"),
            );
            assert_eq!(state, HashPolicyState::Conflict);
            // The next tick reports the external policy, then stays quiet while
            // the value and the state do not change.
            reconcile_hash_policy(
                &mut restore,
                &mut state,
                || Ok(value.borrow().clone()),
                |_| panic!("an external policy must not be rewritten"),
            );
            reconcile_hash_policy(
                &mut restore,
                &mut state,
                || Ok(value.borrow().clone()),
                |_| panic!("an external policy must not be rewritten"),
            );
            assert_eq!(state, HashPolicyState::External);

            let events = recorder.messages();
            let summary: Vec<_> = events
                .iter()
                .map(|event| {
                    (
                        field(event, "level"),
                        field(event, "previous"),
                        field(event, "state"),
                    )
                })
                .collect();
            assert_eq!(
                summary,
                [
                    (
                        "INFO".to_owned(),
                        "not_applied".to_owned(),
                        "applied".to_owned()
                    ),
                    (
                        "WARN".to_owned(),
                        "applied".to_owned(),
                        "conflict".to_owned()
                    ),
                    (
                        "INFO".to_owned(),
                        "conflict".to_owned(),
                        "external".to_owned()
                    ),
                ],
                "{events:?}"
            );
        });
    }

    #[test]
    fn hash_policy_degraded_changes_carry_the_error() {
        capture_events(|recorder| {
            let mut restore = None;
            let mut state = HashPolicyState::NotApplied;
            let fail = |_: &str| Err(error("write denied"));
            reconcile_hash_policy(&mut restore, &mut state, || Ok("0".into()), fail);
            assert_eq!(state, HashPolicyState::WriteFailed);
            // Repeating the same failing observation with the same state is
            // not logged every tick.
            reconcile_hash_policy(&mut restore, &mut state, || Ok("0".into()), fail);
            let events = recorder.messages();
            assert_eq!(
                events.len(),
                1,
                "the repeated failure must not spam: {events:?}"
            );
            assert_eq!(field(&events[0], "level"), "WARN");
            assert_eq!(field(&events[0], "previous"), "not_applied");
            assert_eq!(field(&events[0], "state"), "write_failed");
            assert!(
                field(&events[0], "error").contains("write denied"),
                "the warning carries the triggering error: {events:?}"
            );

            // Recovery is a transition too: the next successful reconcile reports
            // `applied` and a restore returns to `not_applied`, each once.
            let value = std::cell::RefCell::new("0".to_owned());
            reconcile_hash_policy(
                &mut restore,
                &mut state,
                || Ok(value.borrow().clone()),
                |next| {
                    *value.borrow_mut() = next.to_owned();
                    Ok(())
                },
            );
            assert_eq!(state, HashPolicyState::Applied);
            restore_hash_policy(&mut restore, &mut state, || Ok("1".into()), |_| Ok(())).unwrap();
            assert_eq!(state, HashPolicyState::NotApplied);
            let summary: Vec<_> = recorder
                .messages()
                .into_iter()
                .map(|event| (field(&event, "previous"), field(&event, "state")))
                .collect();
            assert_eq!(
                summary,
                [
                    ("not_applied".to_owned(), "write_failed".to_owned()),
                    ("write_failed".to_owned(), "applied".to_owned()),
                    ("applied".to_owned(), "not_applied".to_owned()),
                ]
            );
        });
    }

    #[test]
    fn hash_policy_restore_conflict_is_a_logged_transition() {
        capture_events(|recorder| {
            let mut restore = Some("0".to_owned());
            let mut state = HashPolicyState::Applied;
            restore_hash_policy(
                &mut restore,
                &mut state,
                || Ok("2".into()),
                |_| panic!("a conflict must not overwrite the external value"),
            )
            .unwrap();
            assert_eq!(state, HashPolicyState::Conflict);
            // Dropping the claim already left nothing to restore: a second call
            // neither reads nor logs.
            restore_hash_policy(
                &mut restore,
                &mut state,
                || panic!("no claim means no read"),
                |_| panic!("no claim means no write"),
            )
            .unwrap();
            let events = recorder.messages();
            assert_eq!(events.len(), 1, "{events:?}");
            assert_eq!(field(&events[0], "level"), "WARN");
            assert_eq!(field(&events[0], "previous"), "applied");
            assert_eq!(field(&events[0], "state"), "conflict");
        });
    }
    #[test]
    fn route_identity_includes_weights_and_metric() {
        let config = Config::parse(CONFIG).unwrap();
        let links = config
            .uplinks
            .iter()
            .map(|u| {
                (
                    WanSession::unmanaged(u.wan.plan().unwrap(), 1),
                    u.weight.unwrap(),
                )
            })
            .collect();
        let mut a = Active {
            v6: crate::ipv6::MultiWan::new(&config),
            preferences: preference::Preferences::new(&config, &[0, 1]).unwrap(),
            probe_routes: Vec::new(),
            leased_interfaces: Vec::new(),
            blocked: vec![None, None],
            links,
            owned: vec![0, 1],
            restore: None,
            hash_policy: HashPolicyState::NotApplied,
            degraded: Degraded {
                nat_unavailable: false,
                ipv6_unavailable: false,
            },
        };
        let mut r:Route=serde_json::from_value(serde_json::json!({"dst":"default","protocol":"static","metric":4242,"nexthops":[{"gateway":"192.0.2.1","dev":"wan0","weight":1},{"gateway":"198.51.100.1","dev":"wan1","weight":256}]})).unwrap();
        assert!(a.matches(&r));
        assert!(a.reconcile_enabled(&[true]).is_err());
        let flat:Route=serde_json::from_value(serde_json::json!({"dst":"default","protocol":"static","metric":4242,"dev":"wan1","gateway":"198.51.100.1"})).unwrap();
        let mut flat = flat;
        assert!(!a.matches(&flat));
        a.owned = vec![1];
        assert!(a.matches(&flat));
        assert!(!a.matches(&r));
        a.owned.clear();
        assert!(!a.matches(&flat));
        a.owned = vec![0, 1];
        r.metric = None;
        assert!(!a.matches(&r));
        r.metric = Some(METRIC);
        r.nexthops.as_mut().unwrap()[0]["weight"] = 2.into();
        assert!(!a.matches(&r));
        a.links[1].0.plan.prefix_len = 32;
        let hops = r.nexthops.as_mut().unwrap();
        hops[0]["weight"] = 1.into();
        assert!(!a.matches(&r));
        r.nexthops.as_mut().unwrap()[1]
            .as_object_mut()
            .unwrap()
            .remove("gateway");
        assert!(a.matches(&r));
        a.owned = vec![1];
        assert!(!a.matches(&flat));
        flat.gateway = None;
        assert!(a.matches(&flat));
    }

    #[test]
    fn default_identity_is_separate_from_foreign_defaults() {
        let config = Config::parse(CONFIG).unwrap();
        let links = config
            .uplinks
            .iter()
            .map(|u| {
                (
                    WanSession::unmanaged(u.wan.plan().unwrap(), 1),
                    u.weight.unwrap(),
                )
            })
            .collect();
        let mut a = Active {
            v6: crate::ipv6::MultiWan::new(&config),
            preferences: preference::Preferences::new(&config, &[0, 1]).unwrap(),
            probe_routes: Vec::new(),
            leased_interfaces: Vec::new(),
            blocked: vec![None, None],
            links,
            owned: vec![0, 1],
            restore: None,
            hash_policy: HashPolicyState::NotApplied,
            degraded: Degraded {
                nat_unavailable: false,
                ipv6_unavailable: false,
            },
        };
        let foreign = |metric: u32| -> Route {
            serde_json::from_value(serde_json::json!({
                "dst": "default", "dev": "eth9", "gateway": "203.0.113.1",
                "protocol": "static", "metric": metric
            }))
            .unwrap()
        };
        // An external default at another metric coexists with our identity.
        assert!(!a.matches(&foreign(100)));
        // A route in the reserved metric without our exact nexthop identity is
        // foreign: it must not be claimed, replaced, or deleted by cleanup.
        assert!(!a.matches(&foreign(METRIC)));
        a.owned.clear();
        assert!(!a.matches(&foreign(METRIC)));
    }
}
