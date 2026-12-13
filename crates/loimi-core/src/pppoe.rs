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
        if status(interface)?["reason"] != "interface_missing"
            || (!weighted
                && !query(&["-4", "route", "show", "table", "main", "default"])?.is_empty())
        {
            return Err(Error::new(
                "pppoe",
                "PPP interface or default route already present",
            ));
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
                "PPP link changed or default route present",
            ));
        }
        self.change_route("add", expected_address)?;
        self.route = Some((expected_ifindex, expected_address));
        match status(&self.interface) {
            Ok(after)
                if after["reason"] == "configured"
                    && after["ifindex"] == expected_ifindex
                    && after["address"] == expected_address.to_string() =>
            {
                Ok(())
            }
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
                .any(|r| {
                    r["dev"] == self.interface
                        && r["protocol"] == "static"
                        && r["prefsrc"] == address.to_string()
                        && r["gateway"].is_null()
                        && r["metric"].as_u64().unwrap_or(0) == 0
                })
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
        if !matches!(
            state["reason"].as_str(),
            Some("configured" | "default_missing")
        ) {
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

fn can_publish(state: &Value, index: u64, address: Ipv4Addr) -> bool {
    state["reason"] == "default_missing"
        && state["ifindex"] == index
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
    let mut addresses = link["addr_info"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["family"] == "inet" && a["scope"] == "global");
    let addr = addresses.next().unwrap_or(&Value::Null);
    let local = addr["local"]
        .as_str()
        .and_then(|s| s.parse::<Ipv4Addr>().ok());
    let matches = matches!(defaults, [r] if r["dev"] == interface && r["dst"] == "default"
        && (r["type"].is_null() || r["type"] == "unicast")
        && r["nexthops"].is_null() && !has_flag(r,"linkdown") && !has_flag(r,"dead"));
    let reason = if link["link_type"] != "ppp" || !has_flag(link, "POINTOPOINT") {
        "not_ppp"
    } else if !up {
        "interface_down"
    } else if !carrier {
        "no_carrier"
    } else if local.is_none_or(|ip| {
        ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() || ip.is_broadcast()
    }) || addr["prefixlen"] != 32
    {
        "address_missing"
    } else if addresses.next().is_some() {
        "address_conflict"
    } else if defaults.is_empty() {
        "default_missing"
    } else if !matches {
        "default_conflict"
    } else {
        "configured"
    };
    json!({
        "schema_version":1,"mode":"pppoe", "interface":interface, "ifindex":link["ifindex"],
        "mtu":link["mtu"], "admin_up":up, "carrier":carrier, "reason":reason, "address":local,
        "prefix_len":addr["prefixlen"], "main_default_matches":matches, "reachability":null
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
    fn local_session_requires_exclusive_default() {
        let mut links = [json!({"ifname":"ppp0","ifindex":4,"link_type":"ppp",
            "flags":["UP","LOWER_UP","POINTOPOINT"],
            "addr_info":[{"family":"inet","scope":"global","local":"192.0.2.2",
                "peer":"192.0.2.1","prefixlen":32}]})];
        let routes = [
            json!({"dst":"default","dev":"ppp0"}),
            json!({"dst":"default","dev":"eth0"}),
        ];
        let check = |links: &[Value], routes: &[Value]| snapshot("ppp0", links, routes);
        let ok = check(&links, &routes[..1]);
        let waiting = check(&links, &[]);
        let address = Ipv4Addr::new(192, 0, 2, 2);
        assert!(can_publish(&waiting, 4, address));
        assert!(!can_publish(&waiting, 5, address));
        assert!(!can_publish(&waiting, 4, Ipv4Addr::new(192, 0, 2, 3)));
        assert!(!can_publish(&ok, 4, address));
        assert!(!can_publish(&check(&links, &routes), 4, address));
        assert_eq!(ok["reason"], "configured");
        assert_eq!(ok["address"], "192.0.2.2");
        assert_eq!(ok["prefix_len"], 32);
        assert_eq!(check(&links, &routes)["reason"], "default_conflict");
        assert_eq!(check(&links, &[])["reason"], "default_missing");
        assert_eq!(check(&[], &[])["reason"], "interface_missing");
        links[0]["addr_info"] = json!([]);
        assert_eq!(check(&links, &[])["reason"], "address_missing");
        links[0]["flags"] = json!(["POINTOPOINT"]);
        assert_eq!(check(&links, &[])["reason"], "interface_down");
        links[0]["link_type"] = json!("ether");
        assert_eq!(check(&links, &[])["reason"], "not_ppp");
    }
}
