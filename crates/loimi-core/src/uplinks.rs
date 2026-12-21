//! Stable identity and selection are independent of the access protocol.
use crate::{Config, Error, config::WanConfig};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Uplink {
    pub id: String,
    pub priority: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prefer_clients: Vec<std::net::Ipv4Addr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_upstreams: Option<Vec<std::net::SocketAddr>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<UplinkQuota>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_line: Option<u32>,
    pub wan: WanConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UplinkQuota {
    pub sim: u32,
    pub outlet: u32,
    pub group: u32,
    /// Dedicated counter device; defaults to the WAN for persistent links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub tcp: std::net::SocketAddrV4,
    pub failures: u8,
}

impl Uplink {
    pub fn project(&self, base: &Config) -> Config {
        let mut config = base.clone();
        config.uplinks.clear();
        config.wan = Some(self.wan.clone());
        // Managed PPP devices exist only during the selected session. Keep
        // explicit ingress protection and include the current data interface.
        if config.lan.enabled && config.lan.source_validation.as_deref() != Some("off") {
            let ingress = config.lan.wan_interface.get_or_insert_with(Vec::new);
            if !ingress.contains(&self.wan.interface) {
                ingress.push(self.wan.interface.clone());
            }
        }
        if let Some(upstreams) = &self.dns_upstreams {
            config.dns.upstreams.clone_from(upstreams);
        }
        config
    }
}

pub fn validate(config: &Config) -> Result<(), Error> {
    if config.uplinks.is_empty() {
        return Ok(());
    }
    if config.wan.is_some() {
        return Err(Error::new(
            "config_wan",
            "wan and uplinks are mutually exclusive",
        ));
    }
    if config.uplinks.iter().any(|u| u.weight.is_some()) {
        crate::active::validate(config)?;
    }
    let mut clients = HashSet::new();
    for link in config
        .uplinks
        .iter()
        .filter(|u| !u.prefer_clients.is_empty())
    {
        if link.weight.is_none() {
            return Err(Error::new(
                "config_wan",
                "prefer_clients requires weighted uplinks",
            ));
        }
        let (gateway, prefix) = config
            .lan
            .address
            .as_deref()
            .filter(|_| config.lan.enabled)
            .and_then(|s| s.split_once('/'))
            .and_then(|(ip, bits)| {
                Some((
                    ip.parse::<std::net::Ipv4Addr>().ok()?,
                    bits.parse::<u8>().ok()?,
                ))
            })
            .filter(|(_, bits)| (8..=32).contains(bits))
            .ok_or_else(|| Error::new("config_wan", "prefer_clients requires an IPv4 LAN"))?;
        let (network, broadcast) = crate::lan::plan::subnet(gateway, prefix);
        for &ip in &link.prefer_clients {
            if ip <= network || ip >= broadcast || ip == gateway || !clients.insert(ip) {
                return Err(Error::new(
                    "config_wan",
                    format!("invalid or duplicate prefer_clients address {ip}"),
                ));
            }
        }
    }
    let mut lines = HashSet::new();
    let mut sims = HashSet::new();
    let mut outlets = HashSet::new();
    let mut counters = HashSet::new();
    for link in &config.uplinks {
        if link
            .maintenance_line
            .is_some_and(|id| id == 0 || !lines.insert(id))
        {
            return Err(Error::new(
                "config_wan",
                "invalid or duplicate maintenance_line",
            ));
        }
        let Some(q) = &link.quota else { continue };
        if q.sim == 0
            || q.outlet == 0
            || q.group == 0
            || !sims.insert(q.sim)
            || !outlets.insert(q.outlet)
        {
            return Err(Error::new(
                "config_wan",
                "quota IDs must be positive and sim and outlet must be unique",
            ));
        }
        let dev = q.interface.as_deref().unwrap_or(&link.wan.interface);
        if dev.is_empty()
            || dev.len() >= libc::IFNAMSIZ
            || matches!(dev, "lo" | "." | "..")
            || dev.starts_with('-')
            || !dev
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || config.lan.interface.as_deref() == Some(dev)
            || config.uplinks.iter().any(|other| {
                other.wan.interface == dev
                    && (other.id != link.id || other.wan.mode == crate::config::WanMode::Pppoe)
            })
            || !counters.insert(dev)
        {
            return Err(Error::new(
                "config_wan",
                "quota requires a dedicated counter interface, distinct from managed PPP devices",
            ));
        }
    }
    let mut ids = HashSet::new();
    let mut interfaces = HashSet::new();
    for link in &config.uplinks {
        if !interfaces.insert(link.wan.interface.clone()) {
            return Err(Error::new("config_wan", "duplicate uplink interface"));
        }
    }
    let mut devices = HashSet::new();
    for link in &config.uplinks {
        let Some(device) = &link.wan.device else {
            continue;
        };
        if link.wan.mode != crate::config::WanMode::Pppoe {
            continue;
        }
        if interfaces.contains(device) {
            return Err(Error::new(
                "config_wan",
                "uplink device conflicts with a logical interface",
            ));
        }
        if !devices.insert(device) {
            return Err(Error::new("config_wan", "duplicate uplink device"));
        }
    }
    let mut projected = config.clone();
    projected.uplinks.clear();
    for link in &config.uplinks {
        if link.id.is_empty()
            || link.id.len() > 64
            || !link
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            || !ids.insert(&link.id)
        {
            return Err(Error::new("config_wan", "invalid or duplicate uplink id"));
        }
        if let Some(probe) = link.probe {
            let ip = probe.tcp.ip();
            if !(1..=10).contains(&probe.failures)
                || probe.tcp.port() == 0
                || ip.is_loopback()
                || ip.octets()[0] == 0
                || ip.octets()[0] >= 224
            {
                return Err(Error::new(
                    "config_wan",
                    "uplink probe requires IPv4 unicast TCP endpoint and failures 1..10",
                ));
            }
        }
        projected.wan = Some(link.wan.clone());
        if let Some(upstreams) = &link.dns_upstreams {
            crate::config::validate_resolvers(upstreams)?;
        }
        projected
            .dns
            .upstreams
            .clone_from(link.dns_upstreams.as_ref().unwrap_or(&config.dns.upstreams));
        projected.validate()?;
    }
    Ok(())
}

pub fn select(links: &[Uplink], mut eligible: impl FnMut(&Uplink) -> bool) -> Option<&Uplink> {
    links
        .iter()
        .filter(|link| eligible(link))
        .min_by_key(|link| (link.priority, &link.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferred_clients() {
        let text = r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
lan {
    enabled #true
    interface "lan0"
    address "192.168.1.1/25"
    pool-start "192.168.1.10"
    pool-end "192.168.1.20"
    lease-path "/tmp/leases"
}
uplink "a" {
    priority 1
    weight 1
    prefer-client "192.168.1.2"
    wan { interface "wan0"; mode "dhcp"; }
}
uplink "b" {
    priority 2
    weight 1
    wan { interface "wan1"; mode "dhcp"; }
}
"#;
        let config = Config::parse(text).unwrap();
        assert_eq!(
            config.uplinks[0].prefer_clients[0].to_string(),
            "192.168.1.2"
        );
        assert!(config.to_kdl().unwrap().matches("prefer-client").count() == 1);
        for bad in [
            "192.168.1.0",
            "192.168.1.1",
            "192.168.1.127",
            "192.168.1.128",
            "::1",
            r#"192.168.1.2"; prefer-client "192.168.1.2"#,
        ] {
            assert!(
                Config::parse(&text.replace(r#""192.168.1.2""#, &format!(r#""{bad}""#))).is_err(),
                "{bad}"
            );
        }
        assert!(Config::parse(&text.replace("weight 1", "")).is_err());
        assert!(
            Config::parse(&text.replace(
                "priority 2",
                r#"priority 2
prefer-client "192.168.1.2""#
            ))
            .is_err()
        );
        assert!(
            Config::parse(&text.replace(
                &text[text.find("lan {").unwrap()..text.find("uplink ").unwrap()],
                ""
            ))
            .is_err()
        );
    }

    #[test]
    fn dns_policy_projection() {
        let text = r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns {
    lease-domain "lan.test"
    upstream "192.0.2.1:53"
    route "test" { upstream "192.0.2.2:53"; }
    route "dev.test" { upstream "192.0.2.3:53"; }
}
uplink "a" {
    priority 1
    dns-upstream "192.0.2.4:53"
    wan { interface "wan0"; mode "dhcp"; }
}
uplink "b" {
    priority 2
    wan { interface "wan1"; mode "dhcp"; }
}
"#;
        let config = Config::parse(text).unwrap();
        let a = config.uplinks[0].project(&config);
        assert_eq!(a.dns.upstreams[0].to_string(), "192.0.2.4:53");
        assert_eq!(a.dns.routes, config.dns.routes);
        assert_eq!(config.uplinks[1].project(&config).dns, config.dns);
        for (from, to) in [
            ("lan.test", "bad..test"),
            ("dev.test", "TEST."),
            ("dev.test", "-bad"),
            ("192.0.2.2:53", "192.0.2.2:0"),
            ("192.0.2.4:53", "0.0.0.0:53"),
            (r#""192.0.2.4:53""#, ""),
        ] {
            assert!(Config::parse(&text.replace(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn quota_bindings() {
        let text = r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
uplink "a" {
    priority 1
    wan { interface "wan0"; mode "dhcp"; }
    quota { sim 1; outlet 1; group 3; }
    maintenance-line 1
}
uplink "b" {
    priority 2
    wan { interface "wan1"; mode "dhcp"; }
    quota { sim 2; outlet 2; group 3; interface "eth2"; }
    maintenance-line 2
}
"#;
        let cfg = Config::parse(text).unwrap();
        assert_eq!(cfg.uplinks[0].quota.as_ref().unwrap().interface, None);
        for (from, to) in [
            ("sim 2", "sim 1"),
            ("outlet 2", "outlet 1"),
            ("group 3", "group 0"),
            ("maintenance-line 2", "maintenance-line 1"),
            ("maintenance-line 2", "maintenance-line 0"),
            ("eth2", "../bad"),
            ("eth2", "wan0"),
            ("sim 2", "sim 2; typo 3"),
        ] {
            assert!(Config::parse(&text.replace(from, to)).is_err(), "{to}");
        }
        let old = text
            .lines()
            .filter(|l| {
                !l.trim_start().starts_with("quota")
                    && !l.trim_start().starts_with("maintenance-line")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let legacy = Config::parse(&old).unwrap();
        let serialized = legacy.to_kdl().unwrap();
        assert!(!serialized.contains("quota") && !serialized.contains("maintenance-line"));
    }

    #[test]
    fn probe_validation() {
        let text = r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
uplink "a" {
    priority 1
    wan { interface "wan0"; mode "dhcp"; }
    probe { tcp "192.0.2.1:80"; failures 2; }
}
"#;
        assert_eq!(
            Config::parse(text).unwrap().uplinks[0]
                .probe
                .unwrap()
                .failures,
            2
        );
        for endpoint in [
            "host:80",
            "127.0.0.1:80",
            "0.0.0.0:80",
            "224.0.0.1:80",
            "192.0.2.1:0",
        ] {
            assert!(Config::parse(&text.replace("192.0.2.1:80", endpoint)).is_err());
        }
        for bad in ["failures 0", "failures 11"] {
            assert!(Config::parse(&text.replace("failures 2", bad)).is_err());
        }
    }

    #[test]
    fn priority_failover_recovery() {
        let link = |id: &str, priority| Uplink {
            weight: None,
            prefer_clients: vec![],
            id: id.into(),
            priority,
            dns_upstreams: None,
            probe: None,
            quota: None,
            maintenance_line: None,
            wan: WanConfig {
                ppp_address: None,
                dhcp_server: None,
                interface: id.into(),
                mode: crate::config::WanMode::Dhcp,
                ipv6: false,
                device: None,
                username: None,
                password: None,
                address: None,
                gateway: None,
            },
        };
        let links = [link("c", 10), link("b", 10), link("a", 5)];
        for (up, expected) in [
            ("abc", Some("a")),
            ("bc", Some("b")),
            ("c", Some("c")),
            ("", None),
            ("ac", Some("a")),
        ] {
            assert_eq!(
                select(&links, |link| up.contains(&link.id)).map(|link| link.id.as_str()),
                expected
            );
        }
    }

    #[test]
    fn pppoe_devices_are_unique_and_do_not_shadow_interfaces() {
        let text = r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
lan {
    enabled #true
    interface "lan0"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/tmp/leases.toml"
}
uplink "a" {
    priority 1
    weight 1
    wan { interface "ppp0"; mode "pppoe"; device "eth1"; username "user"; password "secret"; }
}
uplink "b" {
    priority 2
    weight 1
    wan { interface "ppp1"; mode "pppoe"; device "eth2"; username "user"; password "secret"; }
}
"#;
        Config::parse(text).unwrap();
        // Two sessions cannot share one physical interface.
        let duplicate = text.replace(r#"device "eth2""#, r#"device "eth1""#);
        let error = Config::parse(&duplicate).unwrap_err();
        assert_eq!(error.stage(), "config_wan");
        assert!(error.message().contains("duplicate uplink device"));
        // A physical device cannot be another line's logical interface.
        let shadow = text.replace(r#"device "eth2""#, r#"device "ppp0""#);
        let error = Config::parse(&shadow).unwrap_err();
        assert_eq!(error.stage(), "config_wan");
        assert!(!error.to_string().contains("secret"));
        // The physical device may not be the LAN interface either.
        let lan = text.replace(r#"device "eth2""#, r#"device "lan0""#);
        let error = Config::parse(&lan).unwrap_err();
        assert_eq!(error.stage(), "config_wan");
        // A device used by a static line is not a PPPoE device and is ignored.
        let mixed = text.replace(
            r#"uplink "b" {
    priority 2
    weight 1
    wan { interface "ppp1"; mode "pppoe"; device "eth2"; username "user"; password "secret"; }
}"#,
            r#"uplink "b" {
    priority 2
    weight 1
    wan { interface "wan1"; mode "dhcp"; }
}"#,
        );
        Config::parse(&mixed).unwrap();
    }
}
