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
    process::{Child, Stdio},
    time::{Duration, Instant},
};

/// pppd reads `+ua` with `fgets` into `MAXNAMELEN`/`MAXSECRETLEN` (256) buffers
/// using `fgets(buf, 256 - 1, ...)`: 254 characters plus NUL at most. A username
/// line must also leave room for its newline, so the limits are 253 and 254 bytes.
pub const USERNAME_MAX: usize = 253;
pub const PASSWORD_MAX: usize = 254;

/// Managed PPPoE connection identity. The password is only ever written to the
/// private `+ua` file; it is absent from `Debug` output and from command arguments.
#[derive(Clone, PartialEq, Eq)]
pub struct PppoeCredentials {
    pub device: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for PppoeCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PppoeCredentials")
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

impl PppoeCredentials {
    pub fn new(device: &str, username: &str, password: &str) -> Result<Self, Error> {
        let credentials = Self {
            device: device.into(),
            username: username.into(),
            password: password.into(),
        };
        credentials.validate()?;
        Ok(credentials)
    }

    /// Reject values pppd cannot or must not read from the `+ua` file. Messages
    /// name the field only, never the supplied value.
    pub fn validate(&self) -> Result<(), Error> {
        for (valid, message) in [
            (valid_device(&self.device), "invalid PPPoE device"),
            (valid_username(&self.username), "invalid PPPoE username"),
            (valid_password(&self.password), "invalid PPPoE password"),
        ] {
            if !valid {
                return Err(Error::new("pppoe", message));
            }
        }
        Ok(())
    }
}

fn valid_interface_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < libc::IFNAMSIZ
        && !matches!(name, "lo" | "." | "..")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

pub fn valid_interface(name: &str) -> bool {
    valid_interface_name(name)
}

pub fn valid_device(name: &str) -> bool {
    valid_interface_name(name)
}

pub fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= USERNAME_MAX
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b))
}

pub fn valid_password(password: &str) -> bool {
    !password.is_empty()
        && password.len() <= PASSWORD_MAX
        && !password.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0))
}

fn pppd_command(interface: &str, credentials: &PppoeCredentials, ipv6: bool) -> Command {
    let mut command = Command::new("/usr/sbin/pppd");
    // pppd switches its option channel from the tty channel to the PPPoE
    // plugin's channel as soon as it reads `nic-<device>`. TTY-only options
    // (`nocrtscts`, `nolock`, `local`) are no longer recognised after that
    // switch and pppd exits with "unrecognized option"; keep them first.
    command
        .args(["nocrtscts", "nolock", "local"])
        .arg("plugin")
        .arg("pppoe.so")
        .arg(format!("nic-{}", credentials.device))
        .args(["ifname", interface])
        .args([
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
            "noresolvconf",
            "noauth",
            "noproxyarp",
            "mtu",
            "1492",
            "mru",
            "1492",
            "lcp-echo-interval",
            "20",
            "lcp-echo-failure",
            "3",
        ])
        .arg(if ipv6 { "+ipv6" } else { "noipv6" });
    if ipv6 {
        command.arg("nodefaultroute6");
    }
    command
}

/// Own only the foreground child, never a PID read from disk.
pub struct Session {
    hook: Option<weighted::State>,
    weighted: bool,
    ipv6: bool,
    child: Option<Child>,
    interface: String,
    credentials: PppoeCredentials,
    route: Option<(u64, Ipv4Addr)>,
}

impl Session {
    pub fn start(interface: &str, credentials: PppoeCredentials) -> Result<Self, Error> {
        Self::start_session(interface, credentials, false, false)
    }

    /// Run IPv6CP alongside IPCP; router discovery and PD belong to the caller.
    pub fn start_ipv6(interface: &str, credentials: PppoeCredentials) -> Result<Self, Error> {
        Self::start_session(interface, credentials, false, true)
    }

    /// The weighted route owner checks conflicts and publishes the default.
    pub fn start_weighted(
        interface: &str,
        credentials: PppoeCredentials,
        ipv6: bool,
    ) -> Result<Self, Error> {
        Self::start_session(interface, credentials, true, ipv6)
    }

    fn start_session(
        interface: &str,
        credentials: PppoeCredentials,
        weighted: bool,
        ipv6: bool,
    ) -> Result<Self, Error> {
        if !valid_interface(interface) {
            return Err(Error::new("pppoe", "invalid PPP interface"));
        }
        credentials.validate()?;
        if credentials.device == interface {
            return Err(Error::new(
                "pppoe",
                "PPPoE device must differ from interface",
            ));
        }
        // An existing default route is external configuration and may coexist.
        // Only a same-name PPP interface makes starting pppd ambiguous.
        if status(interface)?["reason"] != "interface_missing" {
            return Err(Error::new("pppoe", "PPP interface already present"));
        }
        let mut command = pppd_command(interface, &credentials, ipv6);
        let hook = Some(
            weighted::State::configure(&mut command, &credentials, ipv6)
                .map_err(|_| Error::new("pppoe", "cannot prepare private PPP runtime state"))?,
        );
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
            credentials,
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
        self.credentials.validate()?;
        let weighted = self.weighted;
        let credentials = self.credentials.clone();
        self.stop()?;
        *self = Self::start_session(&self.interface, credentials, weighted, self.ipv6)?;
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

/// Read current namespace state without opening credentials or private state.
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
    fn credential_validation_and_redaction() {
        assert!(valid_device("eth1"));
        for name in [
            "",
            "lo",
            ".",
            "..",
            "-eth1",
            "a b",
            "a/b",
            "abcdefghijklmnop",
        ] {
            assert!(!valid_device(name), "{name}");
        }
        for name in ["demo@isp", "user+tag", "a.b-c_d"] {
            assert!(valid_username(name), "{name}");
        }
        let long_user = "u".repeat(USERNAME_MAX);
        let long_password = "p".repeat(PASSWORD_MAX);
        assert!(valid_username(&long_user));
        for name in ["", "a b", "a/b", "a\nb"] {
            assert!(!valid_username(name), "{name}");
        }
        assert!(!valid_username(&"u".repeat(USERNAME_MAX + 1)));
        for password in ["secret", "p@ss \"word\" $HOME", long_password.as_str()] {
            assert!(valid_password(password), "{password}");
        }
        for password in ["", "line\nbreak", "cr\rhere", "nul\0byte"] {
            assert!(!valid_password(password), "{password:?}");
        }
        assert!(!valid_password(&"p".repeat(PASSWORD_MAX + 1)));

        let credentials = PppoeCredentials::new("eth1", "demo@isp", "PRIVATE-SECRET").unwrap();
        let debug = format!("{credentials:?}");
        assert!(
            debug.contains("eth1")
                && !debug.contains("PRIVATE-SECRET")
                && !debug.contains("demo@isp")
        );
        let error = PppoeCredentials::new("eth1", "bad user", "PRIVATE-SECRET").unwrap_err();
        assert!(!error.to_string().contains("PRIVATE-SECRET"));
        assert!(!error.to_string().contains("bad user"));

        let command = pppd_command("ppp0", &credentials, true);
        let args: Vec<_> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args[..10],
            [
                "nocrtscts",
                "nolock",
                "local",
                "plugin",
                "pppoe.so",
                "nic-eth1",
                "ifname",
                "ppp0",
                "nodetach",
                "persist"
            ]
        );
        // pppd 2.5.5 switches to the PPPoE plugin option table at `nic-<dev>`;
        // tty options after that point are rejected as unrecognized.
        let plugin = args.iter().position(|a| a == "plugin").unwrap();
        let nic = args.iter().position(|a| a == "nic-eth1").unwrap();
        for tty in ["nocrtscts", "nolock", "local"] {
            let at = args.iter().position(|a| a == tty).unwrap();
            assert!(
                at < plugin && plugin < nic,
                "{tty} must precede plugin/nic: {args:?}"
            );
        }
        assert!(
            args.iter()
                .all(|a| !a.contains("PRIVATE-SECRET") && !a.contains("demo@isp"))
        );
        for option in [
            "noipdefault",
            "nodefaultroute",
            "usepeerdns",
            "hide-password",
            "noresolvconf",
            "noauth",
            "noproxyarp",
            "nocrtscts",
            "nolock",
            "local",
            "+ipv6",
            "nodefaultroute6",
        ] {
            assert!(args.iter().any(|a| a == option), "{option}");
        }
        let value = |option: &str| {
            let i = args.iter().position(|a| a == option).unwrap();
            args[i + 1].clone()
        };
        assert_eq!(value("mtu"), "1492");
        assert_eq!(value("mru"), "1492");
        assert_eq!(value("lcp-echo-interval"), "20");
        assert_eq!(value("lcp-echo-failure"), "3");
        let without = pppd_command("ppp0", &credentials, false);
        let args: Vec<_> = without
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"noipv6".into()) && !args.contains(&"+ipv6".into()));
        assert!(!args.contains(&"nodefaultroute6".into()));

        // Session::start validates before touching the network or spawning pppd.
        let error = match Session::start(
            "ppp0",
            PppoeCredentials {
                device: "ppp0".into(),
                username: "user".into(),
                password: "secret".into(),
            },
        ) {
            Ok(_) => panic!("same device and interface must be refused"),
            Err(error) => error,
        };
        assert_eq!(error.stage(), "pppoe");
        assert!(!error.to_string().contains("secret"));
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
            credentials: PppoeCredentials {
                device: "eth0".into(),
                username: "user".into(),
                password: "secret".into(),
            },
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
