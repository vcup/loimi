//! Static IPv4 on an already-up, dedicated interface. The caller must serialize
//! network writers: ip(8) cannot atomically compare ifindex and mutate by name.
use crate::Error;
use serde::Deserialize;
use std::{
    io,
    net::Ipv4Addr,
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::Command,
};

mod journal;
use journal::{Claim, Journal};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WanPlan {
    pub interface: String,
    pub address: Ipv4Addr,
    pub prefix_len: u8,
    pub gateway: Ipv4Addr,
}

fn error(message: impl Into<String>) -> Error {
    Error::new("wan", message)
}
#[path = "active.rs"]
pub mod active;

trait Ip {
    fn run(&mut self, args: &[&str]) -> Result<Vec<u8>, Error>;
}
trait StaticIp: Ip {
    fn read_claim(&mut self) -> Result<Option<Claim>, Error>;
    fn stage_claim(&mut self, plan: &WanPlan, index: u32) -> Result<Claim, Error>;
    fn clear_claim(&mut self) -> Result<(), Error>;
}
struct Linux;
impl Ip for Linux {
    fn run(&mut self, args: &[&str]) -> Result<Vec<u8>, Error> {
        run_ip(args, None)
    }
}
struct StaticLinux<'a>(&'a Journal);
impl Ip for StaticLinux<'_> {
    fn run(&mut self, args: &[&str]) -> Result<Vec<u8>, Error> {
        if args.starts_with(&["-j", "-4", "route", "show"]) {
            let numeric: Vec<_> = ["-N"].into_iter().chain(args.iter().copied()).collect();
            return run_ip(&numeric, Some(self.0));
        }
        run_ip(args, Some(self.0))
    }
}
fn run_ip(args: &[&str], journal: Option<&Journal>) -> Result<Vec<u8>, Error> {
    let mut command = Command::new("ip");
    command.args(args);
    if let (Some(journal), ["-4", "address" | "route", "add" | "del", ..]) = (journal, args) {
        // A SIGKILL may leave ip executing. Inherit the same flock on
        // mutation so the next loader cannot read before its completion.
        let fd = journal.lock.as_raw_fd();
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let output = command
        .output()
        .map_err(|e| error(format!("cannot execute ip: {e}")))?;
    if !output.status.success() {
        return Err(error(format!(
            "ip {} failed ({})",
            args.join(" "),
            output.status
        )));
    }
    Ok(output.stdout)
}

impl StaticIp for StaticLinux<'_> {
    fn read_claim(&mut self) -> Result<Option<Claim>, Error> {
        self.0.read()
    }

    fn stage_claim(&mut self, plan: &WanPlan, index: u32) -> Result<Claim, Error> {
        let claim = Claim::new(plan, index, journal::metric()?);
        self.0.stage(&claim)?;
        Ok(claim)
    }

    fn clear_claim(&mut self) -> Result<(), Error> {
        self.0.clear()
    }
}

#[derive(Deserialize)]
struct Link {
    ifindex: u32,
    ifname: String,
    flags: Vec<String>,
    addr_info: Vec<Address>,
}
#[derive(Deserialize)]
struct Address {
    family: String,
    local: String,
    prefixlen: u8,
    peer: Option<String>,
    dynamic: Option<bool>,
}
#[derive(Deserialize)]
struct Route {
    dst: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    nhid: Option<u32>,
    dev: Option<String>,
    gateway: Option<Ipv4Addr>,
    via: Option<serde_json::Value>,
    protocol: Option<String>,
    metric: Option<u32>,
    nexthops: Option<serde_json::Value>,
}

// Metric used by active multi-WAN routes managed outside WanSession::start.
const METRIC: u32 = 4242;
impl WanPlan {
    /// Inspect this network namespace only; no connectivity probe or writes.
    pub fn status(&self) -> Result<serde_json::Value, Error> {
        self.validate()?;
        let link = self.link(&mut Linux)?;
        let address = self.addressed(&link);
        let route = self.default_present(&mut Linux);
        let up = link.flags.iter().any(|f| f == "UP");
        let carrier = link.flags.iter().any(|f| f == "LOWER_UP");
        let reason = match (&address, &route) {
            _ if !up => "interface_down",
            _ if !carrier => "no_carrier",
            (Err(_), _) => "address_conflict",
            (_, Err(e)) if e.message() == "conflicting main IPv4 default route" => {
                "default_conflict"
            }
            (_, Err(e)) => return Err(e.clone()),
            (Ok(false), _) => "address_missing",
            (_, Ok(false)) => "default_missing",
            _ => "configured",
        };
        Ok(serde_json::json!({
            "schema_version": 1, "interface": self.interface, "ifindex": link.ifindex,
            "admin_up": up, "carrier": carrier, "reason": reason,
            "expected_address": format!("{}/{}", self.address, self.prefix_len),
            "expected_gateway": self.gateway, "address_matches": address.ok(),
            "main_default_matches": route.ok(), "reachability": null,
        }))
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.interface.is_empty()
            || self.interface.len() >= libc::IFNAMSIZ
            || self.interface.starts_with('-')
            || !self
                .interface
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || !(1..=31).contains(&self.prefix_len)
            || self.gateway == self.address
            || [self.address, self.gateway].iter().any(|a| {
                a.octets()[0] == 0
                    || a.octets()[0] >= 240
                    || a.is_loopback()
                    || a.is_multicast()
                    || a.is_broadcast()
            })
        {
            return Err(error("invalid static WAN plan"));
        }

        let mask = u32::MAX << (32 - self.prefix_len);
        let address = u32::from(self.address);
        let gateway = u32::from(self.gateway);
        if address & mask != gateway & mask
            || (self.prefix_len < 31
                && [address, gateway]
                    .iter()
                    .any(|a| a & !mask == 0 || a & !mask == !mask))
        {
            return Err(error(
                "WAN address and gateway must be usable hosts on the same subnet",
            ));
        }
        Ok(())
    }
    fn link(&self, ip: &mut impl Ip) -> Result<Link, Error> {
        let bytes = ip.run(&["-j", "address", "show", "dev", &self.interface])?;
        let [link]: [Link; 1] =
            serde_json::from_slice(&bytes).map_err(|_| error("invalid WAN interface readback"))?;
        if link.ifindex == 0
            || link.ifname != self.interface
            || link.flags.iter().any(|f| f == "LOOPBACK")
        {
            return Err(error("unexpected WAN interface"));
        }
        Ok(link)
    }
    fn addressed(&self, link: &Link) -> Result<bool, Error> {
        self.addressed_as(link, false)
    }
    fn addressed_as(&self, link: &Link, leased: bool) -> Result<bool, Error> {
        let mut present = false;
        for a in &link.addr_info {
            if a.family == "inet6" {
                continue;
            }
            if present
                || a.family != "inet"
                || a.local != self.address.to_string()
                || a.prefixlen != self.prefix_len
                || a.peer.is_some()
                || a.dynamic.unwrap_or(false) != leased
            {
                if leased {
                    return Err(error("WAN requires the current DHCP lease address"));
                }
                return Err(error("WAN requires a dedicated static IPv4 interface"));
            }
            present = true;
        }
        Ok(present)
    }
    fn routes(&self, ip: &mut impl Ip) -> Result<Vec<Route>, Error> {
        let bytes = ip.run(&[
            "-j", "-4", "route", "show", "table", "main", "exact", "default",
        ])?;
        serde_json::from_slice(&bytes).map_err(|_| error("invalid WAN route readback"))
    }
    fn matches(&self, r: &Route) -> bool {
        r.dst == "default"
            && matches!(r.kind.as_deref(), None | Some("unicast"))
            && r.nhid.is_none()
            && r.dev.as_ref() == Some(&self.interface)
            && r.gateway == Some(self.gateway)
            && r.via.is_none()
            && r.nexthops.is_none()
    }
    fn default_present(&self, ip: &mut impl Ip) -> Result<bool, Error> {
        match self.routes(ip)?.as_slice() {
            [] => Ok(false),
            [r] if self.matches(r) => Ok(true),
            _ => Err(error("conflicting main IPv4 default route")),
        }
    }
    fn address_change(&self, ip: &mut impl Ip, op: &str) -> Result<(), Error> {
        ip.run(&[
            "-4",
            "address",
            op,
            &format!("{}/{}", self.address, self.prefix_len),
            "dev",
            &self.interface,
        ])?;
        Ok(())
    }
    fn route_change(&self, ip: &mut impl Ip, op: &str, claim: &Claim) -> Result<(), Error> {
        ip.run(&[
            "-4",
            "route",
            op,
            "default",
            "via",
            &self.gateway.to_string(),
            "dev",
            &self.interface,
            "table",
            "main",
            "proto",
            journal::PROTOCOL,
            "metric",
            &claim.metric.to_string(),
        ])?;
        Ok(())
    }
}

/// Explicit stop, not Drop: cleanup may fail and can be retried.
#[must_use]
#[derive(Debug)]
pub struct WanSession {
    plan: WanPlan,
    index: u32,
    added_address: bool,
    added_route: Option<Claim>,
    journal: Option<std::sync::Arc<Journal>>,
}
impl WanSession {
    fn unmanaged(plan: WanPlan, index: u32) -> Self {
        Self {
            plan,
            index,
            added_address: false,
            added_route: None,
            journal: None,
        }
    }
    pub fn start(plan: &WanPlan) -> Result<Self, Error> {
        plan.validate()?;
        let journal = std::sync::Arc::new(Journal::open()?);
        let mut session = Self::begin(plan, &mut StaticLinux(&journal))?;
        session.journal = Some(journal);
        Ok(session)
    }
    /// Call periodically while active. Keep successful repairs tracked for stop
    /// even if a later step fails. Never replace conflicting configuration.
    pub fn reconcile(&mut self) -> Result<(), Error> {
        let journal = self
            .journal
            .clone()
            .ok_or_else(|| error("WAN session already stopped"))?;
        self.reconcile_with(&mut StaticLinux(&journal))
    }
    fn reconcile_with(&mut self, ip: &mut impl StaticIp) -> Result<(), Error> {
        let link = self.checked_link(ip)?;
        if !link.flags.iter().any(|f| f == "UP") {
            return Err(error("WAN interface must be up"));
        }
        // Forget vanished resources before attempting any additions. A concurrent
        // owner winning an exclusive add must retain its resource on shutdown.
        if !link.addr_info.iter().any(|a| {
            a.family == "inet"
                && a.local == self.plan.address.to_string()
                && a.prefixlen == self.plan.prefix_len
        }) {
            self.added_address = false;
        }
        let addressed = self.plan.addressed(&link)?;
        let routes = self.plan.routes(ip)?;
        if let Some(claim) = &self.added_route
            && !routes
                .iter()
                .any(|r| claim.matches(&self.plan, self.index, r))
        {
            ip.clear_claim()?;
            self.added_route = None;
        }
        match routes.as_slice() {
            [r] if self.plan.matches(r) && addressed => Ok(()),
            [] => self.apply(ip, addressed),
            [r] if self.plan.matches(r) => self.apply(ip, addressed),
            _ => Err(error("conflicting main IPv4 default route")),
        }
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        if let Some(journal) = self.journal.clone() {
            self.undo(&mut StaticLinux(&journal))?;
            self.journal = None;
            return Ok(());
        }
        self.undo_address(&mut Linux)
    }
    fn begin(plan: &WanPlan, ip: &mut impl StaticIp) -> Result<Self, Error> {
        plan.validate()?;
        let link = plan.link(ip)?;
        if !link.flags.iter().any(|f| f == "UP") {
            return Err(error("WAN interface must be up"));
        }
        let addressed = plan.addressed(&link)?;
        let routes = plan.routes(ip)?;
        if !matches!(routes.as_slice(), [] | [_])
            || routes.first().is_some_and(|route| !plan.matches(route))
        {
            return Err(error("conflicting main IPv4 default route"));
        }
        let added_route = ip
            .read_claim()?
            .filter(|claim| routes.iter().any(|r| claim.matches(plan, link.ifindex, r)));
        if added_route.is_none() {
            ip.clear_claim()?;
        }
        let mut session = Self {
            plan: plan.clone(),
            index: link.ifindex,
            added_address: false,
            added_route,
            journal: None,
        };
        if let Err(e) = session.apply(ip, addressed) {
            if let Err(rollback) = session.undo(ip) {
                return Err(error(format!("{e}; rollback failed: {rollback}")));
            }
            return Err(e);
        }
        Ok(session)
    }
    fn checked_link(&self, ip: &mut impl Ip) -> Result<Link, Error> {
        let link = self.plan.link(ip)?;
        if link.ifindex != self.index {
            return Err(error("WAN interface identity changed"));
        }
        Ok(link)
    }
    fn apply(&mut self, ip: &mut impl StaticIp, addressed: bool) -> Result<(), Error> {
        let p = &self.plan;
        if !addressed {
            self.checked_link(ip)?;
            p.address_change(ip, "add")?;
            self.added_address = true;
        }
        if !p.addressed(&self.checked_link(ip)?)? {
            return Err(error("WAN address missing after setup"));
        }
        if !p.default_present(ip)? {
            self.checked_link(ip)?;
            let claim = ip.stage_claim(p, self.index)?;
            if let Err(e) = p.route_change(ip, "add", &claim) {
                ip.clear_claim()?;
                return Err(e);
            }
            self.added_route = Some(claim);
        }
        let routes = p.routes(ip)?;
        let valid = matches!(routes.as_slice(), [r] if p.matches(r) && self.added_route.as_ref().is_none_or(|claim| claim.matches(p, self.index, r)));
        if !valid || !p.addressed(&self.checked_link(ip)?)? {
            return Err(error("WAN readback mismatch"));
        }
        Ok(())
    }
    fn undo(&mut self, ip: &mut impl StaticIp) -> Result<(), Error> {
        let p = &self.plan;
        if let Some(claim) = &self.added_route {
            let routes = p.routes(ip)?;
            self.checked_link(ip)?;
            if routes.iter().any(|r| claim.matches(p, self.index, r)) {
                p.route_change(ip, "del", claim)?;
            }
            ip.clear_claim()?;
            self.added_route = None;
        }
        self.undo_address(ip)
    }
    fn undo_address(&mut self, ip: &mut impl Ip) -> Result<(), Error> {
        let p = &self.plan;
        if self.added_address {
            // Removing a primary IPv4 can also drop secondary addresses. Refuse drift.
            if p.addressed(&self.checked_link(ip)?)? {
                p.address_change(ip, "del")?;
            }
            self.added_address = false;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn plan() -> WanPlan {
        WanPlan {
            interface: "wan0".into(),
            address: Ipv4Addr::new(192, 0, 2, 2),
            prefix_len: 24,
            gateway: Ipv4Addr::new(192, 0, 2, 1),
        }
    }
    #[test]
    fn validate_subnet_hosts() {
        let mut p = plan();
        assert!(p.validate().is_ok());
        p.prefix_len = 31;
        assert!(p.validate().is_err());
        p.gateway = Ipv4Addr::new(192, 0, 2, 3);
        assert!(p.validate().is_ok());
        p.prefix_len = 30;
        assert!(p.validate().is_err());
        p.prefix_len = 33;
        assert!(p.validate().is_err());
    }
    #[derive(Default)]
    struct Fake {
        index: u32,
        address: bool,
        route: bool,
        tagged_metric: Option<u32>,
        claim: Option<Claim>,
        next_metric: u32,
        conflict: bool,
        fail: bool,
        writes: Vec<String>,
    }
    impl StaticIp for Fake {
        fn read_claim(&mut self) -> Result<Option<Claim>, Error> {
            Ok(self.claim.clone())
        }
        fn stage_claim(&mut self, plan: &WanPlan, index: u32) -> Result<Claim, Error> {
            self.next_metric += 1;
            let claim = Claim::new(plan, index, (1 << 31) | self.next_metric);
            self.claim = Some(claim.clone());
            Ok(claim)
        }
        fn clear_claim(&mut self) -> Result<(), Error> {
            self.claim = None;
            Ok(())
        }
    }
    impl Ip for Fake {
        fn run(&mut self, args: &[&str]) -> Result<Vec<u8>, Error> {
            let value = match args {
                ["-j", "address", "show", "dev", "wan0"] => {
                    json!([{"ifindex":self.index+1,"ifname":"wan0","flags":["UP"],"addr_info": if self.address {json!([{"family":"inet","local":"192.0.2.2","prefixlen":24}])}else{json!([])}}])
                }
                [
                    "-j",
                    "-4",
                    "route",
                    "show",
                    "table",
                    "main",
                    "exact",
                    "default",
                ] => {
                    if self.conflict {
                        json!([{"dst":"default","dev":"other"}])
                    } else if self.route {
                        json!([{"dst":"default","dev":"wan0","gateway":"192.0.2.1",
                            "protocol":if self.tagged_metric.is_some() { journal::PROTOCOL } else { "4" },
                            "metric":self.tagged_metric.unwrap_or(4242)}])
                    } else {
                        json!([])
                    }
                }
                ["-4", kind, op @ ("add" | "del"), ..] => {
                    self.writes.push(format!("{kind} {op}"));
                    match *kind {
                        "address" => self.address = *op == "add",
                        "route" if self.fail => return Err(error("route failed")),
                        "route" => {
                            assert_eq!(args[11], journal::PROTOCOL);
                            let metric = args[13].parse().unwrap();
                            self.route = *op == "add";
                            if self.route {
                                assert!(self.tagged_metric.replace(metric).is_none());
                            } else {
                                assert_eq!(self.tagged_metric.take(), Some(metric));
                            }
                        }
                        _ => panic!(),
                    };
                    json!(null)
                }
                _ => panic!("{args:?}"),
            };
            Ok(value.to_string().into_bytes())
        }
    }
    #[test]
    fn stop_reverses_only_successful_adds_once() {
        for address in [false, true] {
            for route in [false, true] {
                let mut ip = Fake {
                    address,
                    route,
                    ..Fake::default()
                };
                let mut session = WanSession::begin(&plan(), &mut ip).unwrap();
                assert!(ip.address && ip.route);
                session.undo(&mut ip).unwrap();
                session.undo(&mut ip).unwrap();
                assert_eq!((ip.address, ip.route), (address, route));
                assert_eq!(
                    ip.writes.len(),
                    2 * (usize::from(!address) + usize::from(!route))
                );
            }
        }
    }
    #[test]
    fn conflicting_default_prevents_all_writes() {
        let mut ip = Fake {
            conflict: true,
            ..Fake::default()
        };
        assert!(WanSession::begin(&plan(), &mut ip).is_err());
        assert!(ip.writes.is_empty());
    }
    #[test]
    fn restarted_session_cleans_its_default() {
        let mut ip = Fake::default();
        drop(WanSession::begin(&plan(), &mut ip).unwrap());
        assert!(ip.route);
        WanSession::begin(&plan(), &mut ip)
            .unwrap()
            .undo(&mut ip)
            .unwrap();
        assert!(!ip.route);
        assert!(ip.claim.is_none());
    }
    #[test]
    fn restarted_session_preserves_external_replacement() {
        for replacement in [None, Some((1 << 31) + 42)] {
            let mut ip = Fake::default();
            drop(WanSession::begin(&plan(), &mut ip).unwrap());
            ip.tagged_metric = replacement;
            let written = ip.writes.clone();
            WanSession::begin(&plan(), &mut ip)
                .unwrap()
                .undo(&mut ip)
                .unwrap();
            assert!(ip.route);
            assert_eq!(ip.tagged_metric, replacement);
            assert_eq!(ip.writes, written);
            assert!(ip.claim.is_none());
        }
    }
    #[test]
    fn reconcile_rekeys_missing_route_and_releases_after_restart() {
        let mut ip = Fake::default();
        let mut session = WanSession::begin(&plan(), &mut ip).unwrap();
        let first = ip.tagged_metric.take();
        ip.route = false;
        session.reconcile_with(&mut ip).unwrap();
        assert!(ip.route);
        assert_ne!(ip.tagged_metric, first);
        drop(session);
        WanSession::begin(&plan(), &mut ip)
            .unwrap()
            .undo(&mut ip)
            .unwrap();
        assert!(!ip.route);
    }
    #[test]
    fn route_failure_unwinds_new_address() {
        let mut ip = Fake {
            fail: true,
            ..Fake::default()
        };
        assert!(WanSession::begin(&plan(), &mut ip).is_err());
        assert_eq!(ip.writes, ["address add", "route add", "address del"]);
    }
    #[test]
    fn reused_name_blocks_cleanup() {
        let mut ip = Fake::default();
        let mut session = WanSession::begin(&plan(), &mut ip).unwrap();
        ip.index += 1;
        assert!(session.undo(&mut ip).is_err());
        assert_eq!(ip.writes.len(), 2);
    }
}
