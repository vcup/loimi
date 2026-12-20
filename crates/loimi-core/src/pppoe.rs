//! Local IPv4 evidence for a PPP session and optional pppd ownership.
use crate::Error;
mod weighted;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    process::Command,
};
pub use weighted::weighted_hook;

use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    process::{Child, Stdio},
    time::{Duration, Instant},
};

fn invalid() -> Error {
    Error::new("pppoe", "invalid or insecure PPP peer configuration")
}

pub fn validate_peer(peer: &str) -> Result<(), Error> {
    if peer.is_empty()
        || peer.len() > 64
        || !peer.as_bytes()[0].is_ascii_alphanumeric()
        || !peer
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(invalid());
    }
    Ok(())
}

fn protected(path: &str) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.uid() == 0 && m.mode() & 0o7777 == 0o600 => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        _ => Err(invalid()),
    }
}

fn valid_account(account: &str) -> bool {
    let value = account
        .strip_prefix('"')
        .and_then(|a| a.strip_suffix('"'))
        .unwrap_or(account);
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

fn profile(text: &str, interface: &str) -> Result<(), Error> {
    let mut required = [false; 4];
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        let slot = match fields.as_slice() {
            ["plugin", "pppoe.so" | "rp-pppoe.so"] => 0,
            [nic]
                if nic
                    .strip_prefix("nic-")
                    .is_some_and(|s| valid_interface(s) && s != interface) =>
            {
                1
            }
            ["ifname", name] if *name == interface => 2,
            ["user", account] if valid_account(account) => 3,
            [
                "noauth" | "noipdefault" | "defaultroute" | "usepeerdns" | "hide-password"
                | "refuse-eap" | "refuse-pap" | "refuse-chap" | "refuse-mschap"
                | "refuse-mschap-v2",
            ] => continue,
            ["mtu" | "mru", n] if n.parse::<u16>().is_ok_and(|v| (576..=1492).contains(&v)) => {
                continue;
            }
            ["lcp-echo-interval" | "lcp-echo-failure", n]
                if n.parse::<u16>().is_ok_and(|v| v > 0) =>
            {
                continue;
            }
            _ => return Err(invalid()),
        };
        if std::mem::replace(&mut required[slot], true) {
            return Err(invalid());
        }
    }
    if required.contains(&false) {
        return Err(invalid());
    }
    Ok(())
}

fn valid_interface(name: &str) -> bool {
    !name.is_empty()
        && name.len() < libc::IFNAMSIZ
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub fn preflight(interface: &str, peer: &str) -> Result<(), Error> {
    validate_peer(peer)?;
    for dir in ["/etc/ppp", "/etc/ppp/peers"] {
        let m = fs::symlink_metadata(dir).map_err(|_| invalid())?;
        if !m.is_dir() || m.uid() != 0 || m.mode() & 0o022 != 0 {
            return Err(invalid());
        }
    }
    let path = format!("/etc/ppp/peers/{peer}");
    let pap = protected("/etc/ppp/pap-secrets")?;
    let chap = protected("/etc/ppp/chap-secrets")?;
    if !valid_interface(interface) || !protected(&path)? || !(pap || chap) {
        return Err(invalid());
    }
    profile(&fs::read_to_string(path).map_err(|_| invalid())?, interface)
}

/// Own only the foreground child, never a PID read from disk.
pub struct Session {
    hook: Option<weighted::State>,
    weighted: bool,
    ipv6: bool,
    child: Option<Child>,
    interface: String,
    peer: String,
    route: Option<(u64, Ipv4Addr)>,
}

impl Session {
    pub fn start(interface: &str, peer: &str) -> Result<Self, Error> {
        Self::start_session(interface, peer, false, false)
    }

    /// Run IPv6CP alongside IPCP; router discovery and PD belong to the caller.
    pub fn start_ipv6(interface: &str, peer: &str) -> Result<Self, Error> {
        Self::start_session(interface, peer, false, true)
    }

    /// The weighted route owner checks conflicts and publishes the default.
    pub fn start_weighted(interface: &str, peer: &str, ipv6: bool) -> Result<Self, Error> {
        Self::start_session(interface, peer, true, ipv6)
    }

    fn start_session(
        interface: &str,
        peer: &str,
        weighted: bool,
        ipv6: bool,
    ) -> Result<Self, Error> {
        preflight(interface, peer)?;
        // An existing default route is external configuration and may coexist.
        // Only a same-name PPP interface makes starting pppd ambiguous.
        if status(interface)?["reason"] != "interface_missing" {
            return Err(Error::new("pppoe", "PPP interface already present"));
        }
        let mut command = Command::new("/usr/sbin/pppd");
        command.args([
            "call",
            peer,
            "nodetach",
            "persist",
            "maxfail",
            "0",
            "holdoff",
            "10",
            "noipdefault",
            "nodefaultroute",
            "usepeerdns",
            "hide-password",
        ]);
        command.arg(if ipv6 { "+ipv6" } else { "noipv6" });
        let hook = Some(weighted::State::configure(&mut command, ipv6)?);
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::new("pppoe", "cannot start pppd"))?;
        Ok(Self {
            weighted,
            ipv6,
            child: Some(child),
            interface: interface.into(),
            peer: peer.into(),
            hook,
            route: None,
        })
    }
    pub fn check(&mut self) -> Result<(), Error> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| Error::new("pppoe", "session stopped"))?;
        if let Some(exit) = child.try_wait()? {
            return Err(Error::new(
                "pppoe",
                match exit.code() {
                    Some(19) => "PPP authentication failed",
                    Some(2) => "pppd options rejected",
                    Some(4) => "kernel PPP unavailable",
                    _ => "pppd exited",
                },
            ));
        }
        Ok(())
    }
    /// Publish only after the caller has prepared LAN and NAT for this link.
    /// External default routes are preserved: our identity is added beside
    /// them, and the kernel refuses (never replaces) a conflicting route.
    pub fn publish_route(
        &mut self,
        expected_ifindex: u64,
        expected_address: Ipv4Addr,
    ) -> Result<(), Error> {
        self.check()?;
        let state = status(&self.interface)?;
        if !can_publish(&state, expected_ifindex, expected_address) || !self.owns_link(&state) {
            return Err(Error::new(
                "pppoe",
                "PPP link changed or default route already published",
            ));
        }
        self.change_route("add", expected_address)?;
        self.route = Some((expected_ifindex, expected_address));
        match status(&self.interface) {
            Ok(after) if published(&after, expected_ifindex, expected_address) => Ok(()),
            _ => {
                self.withdraw_route()?;
                Err(Error::new("pppoe", "PPP route verification failed"))
            }
        }
    }

    fn change_route(&self, action: &str, address: Ipv4Addr) -> Result<(), Error> {
        let output = Command::new("ip")
            .args([
                "-4",
                "route",
                action,
                "default",
                "dev",
                &self.interface,
                "src",
                &address.to_string(),
                "proto",
                "static",
                "table",
                "main",
            ])
            .output()?;
        if !output.status.success() {
            return Err(Error::new("pppoe", "PPP default route update failed"));
        }
        Ok(())
    }

    pub fn withdraw_route(&mut self) -> Result<(), Error> {
        let Some((index, address)) = self.route else {
            return Ok(());
        };
        // Kernel removes device routes when pppd destroys the interface.
        let state = status(&self.interface)?;
        if state["ifindex"] == index
            && query(&["-4", "route", "show", "table", "main", "default"])?
                .iter()
                .any(|r| default_matches(r, &self.interface, address))
        {
            self.change_route("del", address)?;
        }
        self.route = None;
        Ok(())
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        let _state = self.hook.take();
        let cleanup = self.withdraw_route();
        if let Some(child) = self.child.as_mut()
            && child.try_wait()?.is_none()
        {
            // SAFETY: the exclusively owned child cannot have its PID reused before wait.
            if unsafe { libc::kill(child.id() as _, libc::SIGTERM) } != 0
                && child.try_wait()?.is_none()
            {
                return Err(Error::new("pppoe", "cannot terminate pppd"));
            }
            let deadline = Instant::now() + Duration::from_secs(8);
            while child.try_wait()?.is_none() {
                if Instant::now() >= deadline {
                    child.kill()?;
                    child.wait()?;
                    self.child = None;
                    return Err(Error::new(
                        "pppoe",
                        "forced pppd shutdown; verify route cleanup",
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        self.child = None;
        cleanup
    }
    pub fn redial(&mut self) -> Result<(), Error> {
        preflight(&self.interface, &self.peer)?;
        let weighted = self.weighted;
        self.stop()?;
        *self = Self::start_session(&self.interface, &self.peer, weighted, self.ipv6)?;
        Ok(())
    }
    pub fn dns(&self) -> Result<Vec<Ipv4Addr>, Error> {
        let state = status(&self.interface)?;
        if !link_ready(state["reason"].as_str().unwrap_or("")) {
            return Ok(vec![]);
        }
        Ok(self.link_dns(&state).unwrap_or_default())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn nameservers(text: &str) -> Vec<Ipv4Addr> {
    let mut out = vec![];
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        if words.next() == Some("nameserver")
            && let Some(ip) = words.next().and_then(|v| v.parse::<Ipv4Addr>().ok())
            && !ip.is_unspecified()
            && !ip.is_loopback()
            && !ip.is_multicast()
            && !ip.is_broadcast()
            && !out.contains(&ip)
        {
            out.push(ip)
        }
    }
    out
}

fn query(args: &[&str]) -> Result<Vec<Value>, Error> {
    let output = Command::new("ip").arg("-j").args(args).output()?;
    if !output.status.success() {
        return Err(Error::new("pppoe", "ip inspection failed"));
    }
    serde_json::from_slice(&output.stdout).map_err(|_| Error::new("pppoe", "invalid ip JSON"))
}

/// Read current namespace state without opening provider profiles or credentials.
pub fn status(interface: &str) -> Result<Value, Error> {
    // Include links without IPv4 while IPCP is negotiating.
    let links = query(&["address", "show"])?;
    let defaults = query(&["-4", "route", "show", "table", "main", "default"])?;
    let mut state = snapshot(interface, &links, &defaults);
    if let Some(link) = links.iter().find(|l| l["ifname"] == interface)
        && link["link_type"] == "ppp"
        && ["UP", "LOWER_UP", "POINTOPOINT"]
            .into_iter()
            .all(|flag| has_flag(link, flag))
    {
        let routes = query(&["-6", "route", "show", "table", "main"])?;
        state["ipv6"] = ipv6_status(interface, link, &routes);
    }
    Ok(state)
}

fn link_local(value: &Value) -> Option<Ipv6Addr> {
    value
        .as_str()?
        .parse::<Ipv6Addr>()
        .ok()
        .filter(Ipv6Addr::is_unicast_link_local)
}

fn ipv6_status(interface: &str, link: &Value, routes: &[Value]) -> Value {
    let addresses = link["addr_info"].as_array().into_iter().flatten();
    let mut local = addresses
        .filter(|a| {
            a["family"] == "inet6"
                && a["scope"] == "link"
                && !["tentative", "dadfailed", "deprecated"]
                    .into_iter()
                    .any(|f| a[f] == true || has_flag(a, f))
        })
        .filter_map(|a| link_local(&a["local"]));
    let (Some(local), None) = (local.next(), local.next()) else {
        return json!({"reason":"link_local_missing_or_ambiguous"});
    };
    // Linux pppd installs a direct /128 host route to the IPv6CP peer.
    let mut peers = routes
        .iter()
        .filter(|r| {
            r["dev"] == interface
                && r["gateway"].is_null()
                && r["nexthops"].is_null()
                && !has_flag(r, "linkdown")
                && (r["type"].is_null() || r["type"] == "unicast")
        })
        .filter_map(|r| {
            let dst = r["dst"].as_str()?;
            dst.strip_suffix("/128")
                .unwrap_or(dst)
                .parse::<Ipv6Addr>()
                .ok()
        })
        .filter(|peer| peer.is_unicast_link_local() && *peer != local);
    match (peers.next(), peers.next()) {
        (Some(peer), None) => json!({"reason":"negotiated", "local":local, "peer":peer}),
        _ => json!({"reason":"peer_missing_or_ambiguous", "local":local}),
    }
}

/// Owned PPP default route identity: the PPP device, static protocol, our
/// local address as source, no gateway, and metric 0. Other default routes
/// are external and are neither adopted nor removed.
fn default_matches(route: &Value, interface: &str, address: Ipv4Addr) -> bool {
    route["dst"] == "default"
        && (route["type"].is_null() || route["type"] == "unicast")
        && route["nexthops"].is_null()
        && route["nhid"].is_null()
        && route["dev"] == interface
        && route["protocol"] == "static"
        && route["prefsrc"] == address.to_string()
        && route["gateway"].is_null()
        && route
            .get("metric")
            .is_none_or(|metric| metric.is_null() || metric.as_u64() == Some(0))
}

/// States after a valid IPv4 address exists. Both "own missing" and "own
/// present" states are usable for DNS and publication decisions.
fn link_ready(reason: &str) -> bool {
    matches!(
        reason,
        "configured" | "default_missing" | "default_external" | "default_shared"
    )
}

fn can_publish(state: &Value, index: u64, address: Ipv4Addr) -> bool {
    matches!(
        state["reason"].as_str(),
        Some("default_missing" | "default_external")
    ) && state["ifindex"] == index
        && state["address"] == address.to_string()
}

fn published(state: &Value, index: u64, address: Ipv4Addr) -> bool {
    matches!(
        state["reason"].as_str(),
        Some("configured" | "default_shared")
    ) && state["ifindex"] == index
        && state["address"] == address.to_string()
}

fn has_flag(item: &Value, flag: &str) -> bool {
    item["flags"]
        .as_array()
        .is_some_and(|flags| flags.iter().any(|f| f == flag))
}

fn snapshot(interface: &str, links: &[Value], defaults: &[Value]) -> Value {
    let Some(link) = links.iter().find(|l| l["ifname"] == interface) else {
        return json!({"schema_version":1,"mode":"pppoe","interface":interface,"reason":"interface_missing","reachability":null});
    };
    let up = has_flag(link, "UP");
    let carrier = has_flag(link, "LOWER_UP");
    // A PPP session owns one IPv4 address. Extra IPv4 addresses on the link
    // are external configuration and do not hide the PPP /32 address.
    let mut candidates = Vec::new();
    for address in link["addr_info"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["family"] == "inet")
    {
        if address["scope"] != "global" || address["prefixlen"] != 32 {
            continue;
        }
        let Some(ip) = address["local"]
            .as_str()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
        else {
            continue;
        };
        if ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() || ip.is_broadcast() {
            continue;
        }
        // Under iproute2 JSON a point-to-point address carries its negotiated
        // peer as "address" (older fixtures may spell the same field "peer").
        let peer = ["address", "peer"].into_iter().any(|key| {
            address[key]
                .as_str()
                .and_then(|peer| peer.parse::<Ipv4Addr>().ok())
                .is_some_and(|peer| peer != ip)
        });
        candidates.push((ip, peer));
    }
    let local = if let [(only, _)] = candidates.as_slice() {
        Some(*only)
    } else {
        // Several /32s: a matching own default route's prefsrc identifies the
        // PPP local; otherwise a unique peer-bearing address does.
        let routed: Vec<_> = candidates
            .iter()
            .filter(|(ip, _)| {
                defaults
                    .iter()
                    .any(|route| default_matches(route, interface, *ip))
            })
            .map(|(ip, _)| *ip)
            .collect();
        let peer_bearing: Vec<_> = candidates
            .iter()
            .filter(|(_, peer)| *peer)
            .map(|(ip, _)| *ip)
            .collect();
        match (routed.as_slice(), peer_bearing.as_slice()) {
            ([only], _) => Some(*only),
            ([], [only]) => Some(*only),
            _ => None,
        }
    };
    let ambiguous = local.is_none() && !candidates.is_empty();
    let own = local.map_or(0, |address| {
        defaults
            .iter()
            .filter(|route| default_matches(route, interface, address))
            .count()
    });
    let matches = own > 0;
    let foreign = defaults.len().saturating_sub(own);
    let reason = if link["link_type"] != "ppp" || !has_flag(link, "POINTOPOINT") {
        "not_ppp"
    } else if !up {
        "interface_down"
    } else if !carrier {
        "no_carrier"
    } else if ambiguous {
        "address_conflict"
    } else if local.is_none() {
        "address_missing"
    } else if defaults.is_empty() {
        "default_missing"
    } else if matches && foreign == 0 {
        "configured"
    } else if matches {
        "default_shared"
    } else {
        "default_external"
    };
    json!({
        "schema_version":1,"mode":"pppoe", "interface":interface, "ifindex":link["ifindex"],
        "mtu":link["mtu"], "admin_up":up, "carrier":carrier, "reason":reason, "address":local,
        "prefix_len":local.map(|_| 32), "main_default_matches":matches,
        "foreign_defaults":foreign, "reachability":null
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_profile_and_redaction() {
        assert!(validate_peer("loimi-wan").is_ok());
        for name in ["", "../local", "--help", "a b", "a/b"] {
            assert!(validate_peer(name).is_err())
        }
        let ok = "plugin pppoe.so
nic-eth1
ifname ppp0
user demo@isp
mtu 1492
";
        assert!(profile(ok, "ppp0").is_ok());
        assert!(profile(ok, "ppp1").is_err());
        for bad in [
            "password PRIVATE",
            "file /tmp/options",
            "debug",
            "plugin extra.so",
            "ifname ppp0",
            "mru 1500",
        ] {
            let err = profile(&format!("{ok}{bad}"), "ppp0").unwrap_err();
            assert!(!err.to_string().contains("PRIVATE"));
        }
    }
    #[test]
    fn dns_and_owned_child_cleanup() {
        assert_eq!(
            nameservers(
                "nameserver 127.0.0.1
nameserver 192.0.2.1
nameserver 192.0.2.1
nameserver junk"
            ),
            [Ipv4Addr::new(192, 0, 2, 1)]
        );
        let mut session = Session {
            weighted: false,
            ipv6: false,
            hook: None,
            child: Some(Command::new("sleep").arg("30").spawn().unwrap()),
            interface: String::new(),
            peer: String::new(),
            route: None,
        };
        session.check().unwrap();
        session.stop().unwrap();
        session.stop().unwrap();
        assert!(session.check().is_err());
    }

    #[test]
    fn observable_own_and_foreign_defaults() {
        let mut links = [json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.2",
                "peer":"192.0.2.1","prefixlen":32}]})];
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let foreign = json!({"dst":"default","dev":"eth0","protocol":"dhcp",
            "gateway":"10.0.0.1","prefsrc":"10.0.0.2","metric":100});
        let routes = [own.clone(), foreign.clone()];
        let check = |links: &[Value], routes: &[Value]| snapshot("ppp0", links, routes);
        let ok = check(&links, &[own.clone()]);
        let waiting = check(&links, &[]);
        let external = check(&links, &[foreign.clone()]);
        let shared = check(&links, &routes);
        let address = Ipv4Addr::new(192, 0, 2, 2);
        assert!(can_publish(&waiting, 4, address));
        assert!(can_publish(&external, 4, address));
        assert!(!can_publish(&shared, 4, address));
        assert!(!can_publish(&ok, 4, address));
        assert!(published(&ok, 4, address));
        assert!(published(&shared, 4, address));
        assert!(!published(&waiting, 4, address));
        assert!(!published(&external, 4, address));
        assert!(!can_publish(&waiting, 5, address));
        assert!(!can_publish(&waiting, 4, Ipv4Addr::new(192, 0, 2, 3)));
        assert_eq!(ok["reason"], "configured");
        assert_eq!(ok["address"], "192.0.2.2");
        assert_eq!(ok["prefix_len"], 32);
        assert_eq!(ok["main_default_matches"], true);
        assert_eq!(ok["foreign_defaults"], 0);
        assert_eq!(external["reason"], "default_external");
        assert_eq!(external["main_default_matches"], false);
        assert_eq!(external["foreign_defaults"], 1);
        assert_eq!(shared["reason"], "default_shared");
        assert_eq!(shared["main_default_matches"], true);
        assert_eq!(shared["foreign_defaults"], 1);
        assert_eq!(waiting["reason"], "default_missing");
        assert_eq!(waiting["main_default_matches"], false);
        assert_eq!(waiting["foreign_defaults"], 0);
        assert_eq!(check(&[], &[])["reason"], "interface_missing");
        links[0]["addr_info"] = json!([]);
        assert_eq!(check(&links, &[])["reason"], "address_missing");
        links[0]["flags"] = json!(["POINTOPOINT"]);
        assert_eq!(check(&links, &[])["reason"], "interface_down");
        links[0]["link_type"] = json!("ether");
        assert_eq!(check(&links, &[])["reason"], "not_ppp");
    }

    #[test]
    fn extra_addresses_are_tolerated_but_wrong_own_address_is_a_conflict() {
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let mut link = json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.9",
                "prefixlen":24},
                {"family":"inet","scope":"global","local":"192.0.2.2",
                    "peer":"192.0.2.1","prefixlen":32}]});
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "configured");
        assert_eq!(state["address"], "192.0.2.2");
        assert_eq!(state["prefix_len"], 32);
        assert_eq!(state["foreign_defaults"], 0);
        // An extra local address and a foreign default are both preserved.
        let foreign = json!({"dst":"default","dev":"eth0","protocol":"static",
            "gateway":"10.0.0.1","prefsrc":"10.0.0.2","metric":100});
        let state = snapshot("ppp0", &[link.clone()], &[own.clone(), foreign]);
        assert_eq!(state["reason"], "default_shared");
        assert_eq!(state["foreign_defaults"], 1);
        // Without a usable /32 global address IPCP has not completed: missing.
        link["addr_info"] = json!([{"family":"inet","scope":"global",
            "local":"192.0.2.9","prefixlen":24}]);
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "address_missing");
        assert_eq!(state["foreign_defaults"], 1);
        assert!(state["address"].is_null());
        // Two indistinguishable /32s are a conflict for the PPP address itself.
        link["addr_info"] = json!([
            {"family":"inet","scope":"global","local":"192.0.2.9","prefixlen":32},
            {"family":"inet","scope":"global","local":"192.0.2.10","prefixlen":32}
        ]);
        let state = snapshot("ppp0", &[link], &[own]);
        assert_eq!(state["reason"], "address_conflict");
        assert_eq!(state["address"], Value::Null);
    }

    #[test]
    fn identical_shape_foreign_default_is_not_adopted_or_removed() {
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let other = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.9","metric":0});
        let mut foreign_dev = own.clone();
        foreign_dev["prefsrc"] = json!("192.0.2.9");
        let mut foreign_metric = own.clone();
        foreign_metric["metric"] = json!(100);
        let mut foreign_proto = own.clone();
        foreign_proto["protocol"] = json!("boot");
        let mut foreign_gateway = own.clone();
        foreign_gateway["gateway"] = json!("192.0.2.1");
        let mut foreign_device = own.clone();
        foreign_device["dev"] = json!("eth0");
        let address = Ipv4Addr::new(192, 0, 2, 2);
        for route in [
            other,
            foreign_dev,
            foreign_metric,
            foreign_proto.clone(),
            foreign_gateway,
            foreign_device,
        ] {
            assert!(!default_matches(&route, "ppp0", address), "{route}");
        }
        assert!(default_matches(&own, "ppp0", address));
        let mut link = json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.2",
                "peer":"192.0.2.1","prefixlen":32}]});
        let state = snapshot(
            "ppp0",
            &[link.clone()],
            &[foreign_proto.clone(), own.clone()],
        );
        assert_eq!(state["reason"], "default_shared");
        assert_eq!(state["foreign_defaults"], 1);
        // A foreign route with our shape but another address is external.
        let state = snapshot("ppp0", &[link.clone()], &[foreign_proto]);
        assert_eq!(state["reason"], "default_external");
        link["addr_info"][0]["local"] = json!("192.0.2.3");
        let state = snapshot("ppp0", &[link], &[own]);
        assert_eq!(state["reason"], "default_external");
        assert_eq!(state["foreign_defaults"], 1);
    }

    #[test]
    fn multiple_32s_pick_routed_or_peer_bearing_address() {
        let address = Ipv4Addr::new(192, 0, 2, 2);
        let own = json!({"dst":"default","dev":"ppp0","protocol":"static",
            "prefsrc":"192.0.2.2","metric":0});
        let link_with = |addresses: Value| {
            json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
                "flags":["UP","LOWER_UP","POINTOPOINT"], "addr_info":addresses})
        };
        let extra = json!({"family":"inet","scope":"global","local":"192.0.2.9",
            "prefixlen":32});
        // A peer-bearing /32 is the PPP address; the plain extra /32 is external.
        let link = link_with(json!([
            extra,
            {"family":"inet","scope":"global","local":"192.0.2.2",
                "address":"192.0.2.1","prefixlen":32}
        ]));
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "configured");
        assert_eq!(state["address"], "192.0.2.2");
        assert_eq!(state["foreign_defaults"], 0);
        // Two plain /32s are resolved only by the own route's prefsrc.
        let link = link_with(json!([
            {"family":"inet","scope":"global","local":"192.0.2.9","prefixlen":32},
            {"family":"inet","scope":"global","local":"192.0.2.2","prefixlen":32}
        ]));
        let state = snapshot("ppp0", &[link.clone()], &[own.clone()]);
        assert_eq!(state["reason"], "configured");
        assert_eq!(state["address"], "192.0.2.2");
        // Without a route or peer to distinguish them the link is ambiguous.
        let state = snapshot("ppp0", &[link], &[]);
        assert_eq!(state["reason"], "address_conflict");
        assert!(state["address"].is_null());
        assert!(default_matches(&own, "ppp0", address));
    }
}
