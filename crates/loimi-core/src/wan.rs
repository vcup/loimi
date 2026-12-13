//! Static IPv4 on an already-up, dedicated interface. The caller must serialize
//! network writers: ip(8) cannot atomically compare ifindex and mutate by name.
use crate::Error;
use serde::Deserialize;
use std::{net::Ipv4Addr, process::Command};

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
struct Linux;
impl Ip for Linux {
    fn run(&mut self, args: &[&str]) -> Result<Vec<u8>, Error> {
        let output = Command::new("ip")
            .args(args)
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

// Use a nonzero metric so delete has an explicit priority selector.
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
    fn route_change(&self, ip: &mut impl Ip, op: &str) -> Result<(), Error> {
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
            "static",
            "metric",
            &METRIC.to_string(),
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
    added_route: bool,
}
impl WanSession {
    pub fn start(plan: &WanPlan) -> Result<Self, Error> {
        Self::begin(plan, &mut Linux)
    }
    /// Call periodically while active. Keep successful repairs tracked for stop
    /// even if a later step fails. Never replace conflicting configuration.
    pub fn reconcile(&mut self) -> Result<(), Error> {
        let ip = &mut Linux;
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
        self.added_route &= routes.iter().any(|r| {
            self.plan.matches(r)
                && r.protocol.as_deref() == Some("static")
                && r.metric == Some(METRIC)
        });
        match routes.as_slice() {
            [r] if self.plan.matches(r) && addressed => Ok(()),
            [] => self.apply(ip, addressed),
            [r] if self.plan.matches(r) => self.apply(ip, addressed),
            _ => Err(error("conflicting main IPv4 default route")),
        }
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        self.undo(&mut Linux)
    }
    fn begin(plan: &WanPlan, ip: &mut impl Ip) -> Result<Self, Error> {
        plan.validate()?;
        let link = plan.link(ip)?;
        if !link.flags.iter().any(|f| f == "UP") {
            return Err(error("WAN interface must be up"));
        }
        let addressed = plan.addressed(&link)?;
        plan.default_present(ip)?;
        let mut session = Self {
            plan: plan.clone(),
            index: link.ifindex,
            added_address: false,
            added_route: false,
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
    fn apply(&mut self, ip: &mut impl Ip, addressed: bool) -> Result<(), Error> {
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
            p.route_change(ip, "add")?;
            self.added_route = true;
        }
        let routes = p.routes(ip)?;
        let valid = matches!(routes.as_slice(), [r] if p.matches(r) && (!self.added_route || (r.protocol.as_deref()==Some("static") && r.metric==Some(METRIC))));
        if !valid || !p.addressed(&self.checked_link(ip)?)? {
            return Err(error("WAN readback mismatch"));
        }
        Ok(())
    }
    fn undo(&mut self, ip: &mut impl Ip) -> Result<(), Error> {
        let p = &self.plan;
        if self.added_route {
            let routes = p.routes(ip)?;
            self.checked_link(ip)?;
            if routes.iter().any(|r| {
                p.matches(r) && r.protocol.as_deref() == Some("static") && r.metric == Some(METRIC)
            }) {
                p.route_change(ip, "del")?;
            }
            self.added_route = false;
        }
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
        conflict: bool,
        fail: bool,
        writes: Vec<String>,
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
                        json!([{"dst":"default","dev":"wan0","gateway":"192.0.2.1","protocol":"static","metric":4242}])
                    } else {
                        json!([])
                    }
                }
                ["-4", kind, op @ ("add" | "del"), ..] => {
                    self.writes.push(format!("{kind} {op}"));
                    match *kind {
                        "address" => self.address = *op == "add",
                        "route" if self.fail => return Err(error("route failed")),
                        "route" => self.route = *op == "add",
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
