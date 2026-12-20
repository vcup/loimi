use super::{
    policy::{Action, Group, Policy, Rule, Strategy},
    subscription::Subscription,
    transport::Node,
};
use crate::Error;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxyConfig {
    #[serde(default)]
    pub tcx_order: crate::config::TcxOrder,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<Chain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_target: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_endpoint: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fake_ip_range: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fake_ip_filter: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fake_ip_filter_mode: Option<super::fake_ip::FilterMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geoip: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geosite: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probe_http: Vec<std::net::SocketAddr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub probe_dns: Vec<std::net::SocketAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub borrow_dns_health: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_affinity_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manage_subscriptions: Option<bool>,
    /// Writable KDL fragment holding only subscription nodes. When set,
    /// subscription edits go here instead of the (possibly read-only)
    /// main configuration, and its subscriptions merge with the main file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_store: Option<std::path::PathBuf>,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub rules: Vec<Rule>,
    pub default: Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chain {
    pub name: String,
    pub hops: Vec<String>,
}
impl ProxyConfig {
    pub fn validate(&self) -> Result<(), Error> {
        if let Some(store) = &self.subscription_store {
            if store.as_os_str().is_empty() {
                return Err(Error::new(
                    "config_proxy",
                    "proxy.subscription-store must not be empty",
                ));
            }
            if !store.is_absolute() {
                return Err(Error::new(
                    "config_proxy",
                    "proxy.subscription-store must be an absolute path",
                ));
            }
            if store.is_dir() {
                return Err(Error::new(
                    "config_proxy",
                    "proxy.subscription-store must name a file, not a directory",
                ));
            }
        }
        if self
            .strict_affinity_secs
            .is_some_and(|s| !(1..=86400).contains(&s))
        {
            return Err(Error::new(
                "config_proxy",
                "strict-affinity-secs requires 1..86400",
            ));
        }
        for cidr in self.deny_target.iter().chain(&self.deny_endpoint) {
            super::policy::Prefix::parse(cidr).map_err(|e| Error::new("config_proxy", e))?;
        }
        if let Some(range) = &self.fake_ip_range {
            super::fake_ip::Pool::with_mode(
                range,
                &self.fake_ip_filter,
                self.fake_ip_filter_mode.unwrap_or_default(),
            )
            .map_err(|e| Error::new("config_proxy", e))?;
        } else if !self.fake_ip_filter.is_empty() || self.fake_ip_filter_mode.is_some() {
            return Err(Error::new(
                "config_proxy",
                "fake-ip-filter requires fake-ip-range",
            ));
        }
        for targets in [&self.probe_http, &self.probe_dns] {
            if targets.len() > 2
                || targets
                    .iter()
                    .any(|a| a.port() == 0 || a.ip().is_multicast() || a.ip().is_unspecified())
                || (targets.len() == 2 && targets[0].is_ipv4() == targets[1].is_ipv4())
            {
                return Err(Error::new(
                    "config_proxy",
                    "one unicast probe per address family required",
                ));
            }
        }
        let mut names = Vec::new();
        for node in &self.nodes {
            node.validate()
                .map_err(|_| Error::new("config_proxy", "invalid proxy node or credentials"))?;
            names.push(node.name.clone());
        }
        for chain in &self.chains {
            let mut seen = std::collections::HashSet::new();
            if self.nodes.iter().any(|n| {
                matches!(
                    n.protocol,
                    super::transport::Protocol::Tuic | super::transport::Protocol::Hysteria2
                ) && chain.hops.contains(&n.name)
            }) {
                return Err(Error::new(
                    "config_proxy",
                    "QUIC proxies require a direct UDP transport",
                ));
            }
            if !(2..=8).contains(&chain.hops.len())
                || chain
                    .hops
                    .iter()
                    .any(|h| !seen.insert(h) || !self.nodes.iter().any(|n| &n.name == h))
            {
                return Err(Error::new(
                    "config_proxy",
                    "chain requires 2 to 8 distinct local nodes",
                ));
            }
            if self.rules.iter().any(|rule| {
                rule.network == Some(super::policy::Network::Udp)
                    && rule.action == Action::Node(chain.name.clone())
            }) {
                let reason = chain
                    .hops
                    .iter()
                    .position(|hop| {
                        self.nodes
                            .iter()
                            .any(|n| n.name == *hop && !n.supports_udp())
                    })
                    .map_or_else(
                        || "UDP chain composition unavailable".to_owned(),
                        |i| format!("UDP unsupported at chain hop {}", i + 1),
                    );
                return Err(Error::new("config_proxy", reason));
            }
            names.push(chain.name.clone());
        }
        // Before the first successful refresh each subscription is a closed group.
        let mut groups = self.groups.clone();
        for sub in &self.subscriptions {
            sub.validate()
                .map_err(|_| Error::new("config_proxy", "invalid proxy subscription"))?;
            groups.push(Group {
                name: sub.name.clone(),
                members: vec![],
                strategy: Strategy::Fallback,
            });
        }
        Policy::compile(&self.rules, &self.default, &groups, &names)
            .map_err(|e| Error::new("config_proxy", e))?;
        Ok(())
    }
}

impl Serialize for Action {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Direct => s.serialize_str("direct"),
            Self::Reject => s.serialize_str("reject"),
            Self::Node(n) => s.serialize_str(&format!("node:{n}")),
            Self::Group(g) => s.serialize_str(&format!("group:{g}")),
        }
    }
}
impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = String::deserialize(d)?;
        match value.as_str() {
            "direct" => Ok(Self::Direct),
            "reject" => Ok(Self::Reject),
            other => match other.split_once(':') {
                Some(("node", n)) => Ok(Self::Node(n.into())),
                Some(("group", g)) => Ok(Self::Group(g.into())),
                _ => Err(D::Error::custom("invalid proxy action")),
            },
        }
    }
}

pub(crate) mod port_range {
    use super::*;
    pub fn serialize<S: Serializer>(port: &Option<(u16, u16)>, s: S) -> Result<S::Ok, S::Error> {
        match port {
            None => s.serialize_none(),
            Some((a, b)) if a == b => s.serialize_str(&a.to_string()),
            Some((a, b)) => s.serialize_str(&format!("{a}-{b}")),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<(u16, u16)>, D::Error> {
        let Some(value) = Option::<String>::deserialize(d)? else {
            return Ok(None);
        };
        parse(&value).map(Some).map_err(D::Error::custom)
    }
    pub(crate) fn parse(value: &str) -> Result<(u16, u16), &'static str> {
        let (a, b) = value.split_once('-').unwrap_or((value, value));
        let a = a.parse().map_err(|_| "invalid port")?;
        let b = b.parse().map_err(|_| "invalid port")?;
        if a == 0 || a > b {
            return Err("invalid port range");
        }
        Ok((a, b))
    }
}

#[cfg(test)]
mod tests {
    use crate::Config;
    const INPUT: &str = r#"schema 1
management { listen "127.0.0.1:8000"; token "01234567890123456789012345678901"; }
dns { upstream "192.0.2.1:53"; }
lan { enabled #true; interface "lan0"; address "192.168.1.1/24"; pool-start "192.168.1.5"; pool-end "192.168.1.50"; lease-path "/tmp/test.leases"; }
proxy {
    node "n" { protocol "socks5"; host "::1"; port 1080; interface "wan0"; username "test"; password "secret-pw"; }
    group "static" { strategy "round-robin"; member "n"; }
    subscription "feed" { url "https://example.com/list?key=secret-url"; interval-secs 600; interface "wan1"; resolver "192.0.2.53:53"; }
    rule { network "tcp"; port "80-443"; domain-suffix "example.com"; action "group:static"; }
    rule { network "udp"; port "53"; action "node:n"; }
    default "group:feed"
}
"#;
    #[test]
    fn proxy_defaults_round_trip() {
        for explicit in [false, true] {
            let mut input = INPUT.to_owned();
            if explicit {
                input = input.replace(
                    "proxy {",
                    r#"proxy { tcx-order "last"; borrow-dns-health #false; manage-subscriptions #false;"#,
                );
            }
            let config = Config::parse(&input).unwrap();
            let proxy = config.proxy.as_ref().unwrap();
            assert_eq!(proxy.tcx_order, crate::config::TcxOrder::Last);
            assert_eq!(proxy.borrow_dns_health, explicit.then_some(false));
            assert_eq!(proxy.manage_subscriptions, explicit.then_some(false));
            assert_eq!(proxy.strict_affinity_secs, None);
            assert_eq!(Config::parse(&config.to_kdl().unwrap()).unwrap(), config);
        }
    }

    #[test]
    fn strict_affinity_bounds() {
        for secs in [0, 1, 86400, 86401] {
            let input = INPUT.replace("proxy {", &format!("proxy {{ strict-affinity-secs {secs};"));
            let result = Config::parse(&input);
            if matches!(secs, 1 | 86400) {
                assert_eq!(
                    result.unwrap().proxy.unwrap().strict_affinity_secs,
                    Some(secs)
                );
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .message()
                        .contains("strict-affinity-secs")
                );
            }
        }
    }

    #[test]
    fn chain_requires_distinct_local_nodes_within_hop_limits() {
        let mut proxy = Config::parse(INPUT).unwrap().proxy.unwrap();
        let node = proxy.nodes[0].clone();
        for i in 1..9 {
            let mut next = node.clone();
            next.name = format!("n{i}");
            proxy.nodes.push(next);
        }
        for count in [1, 2, 8, 9] {
            proxy.chains = vec![super::Chain {
                name: "path".into(),
                hops: proxy.nodes[..count]
                    .iter()
                    .map(|n| n.name.clone())
                    .collect(),
            }];
            assert_eq!(proxy.validate().is_ok(), matches!(count, 2 | 8), "{count}");
        }
        for invalid in ["n", "missing", "static"] {
            proxy.chains[0].hops = vec!["n".into(), invalid.into()];
            assert!(proxy.validate().is_err(), "{invalid}");
        }
    }

    #[test]
    fn exclude_address_kdl() {
        let text = INPUT.replace(r#"port "80-443""#,r#"port "80-443"; exclude-source "192.0.2.1"; exclude-source "::/0"; exclude-destination "2001:db8::1"; exclude-destination "198.51.100.0/24""#);
        let config = Config::parse(&text).unwrap();
        let saved = config.to_kdl().unwrap();
        for side in ["exclude-source", "exclude-destination"] {
            assert_eq!(saved.matches(side).count(), 2);
        }
        assert_eq!(Config::parse(&saved).unwrap(), config);
        for invalid in ["::/129", "192.0.2.1/33", "::/+1", "bad", ""] {
            for valid in ["::/0", "198.51.100.0/24"] {
                assert!(Config::parse(&text.replace(valid, invalid)).is_err());
            }
        }
    }
    #[test]
    fn exclude_port_kdl() {
        let text = INPUT.replace(
            r#"port "80-443""#,
            r#"port "80-443"; exclude-port "80"; exclude-port "440-443""#,
        );
        let config = Config::parse(&text).unwrap();
        let saved = config.to_kdl().unwrap();
        assert_eq!(saved.matches("exclude-port").count(), 2);
        assert_eq!(Config::parse(&saved).unwrap(), config);
        for bad in ["0", "65536", "443-440", "1-2-3", ""] {
            assert!(Config::parse(&text.replace("440-443", bad)).is_err());
        }
    }
    #[test]
    fn exclude_source_port_kdl() {
        let text=INPUT.replace(r#"port "80-443""#,r#"source-port "100-65535"; exclude-source-port "65535"; exclude-source-port "120-125"; port "80-443""#);
        let cfg = Config::parse(&text).unwrap();
        let saved = cfg.to_kdl().unwrap();
        assert_eq!(saved.matches("exclude-source-port").count(), 2);
        assert_eq!(Config::parse(&saved).unwrap(), cfg);
        for invalid in ["0", "65536", "125-120", "1-2-3", ""] {
            assert!(Config::parse(&text.replace("120-125", invalid)).is_err());
        }
    }
    #[test]
    fn dscp_kdl() {
        let parse = |fields: &str| Config::parse(&INPUT.replace(r#"network "udp""#, fields));
        for value in [0, 46, 63] {
            let config = parse(&format!(r#"network "udp"; dscp {value}"#)).unwrap();
            let saved = config.to_kdl().unwrap();
            assert!(saved.contains(&format!("dscp {value}")));
            assert_eq!(Config::parse(&saved).unwrap(), config);
        }
        for invalid in ["-1", "64", "256", "1.5", r#""1""#, "1 2", "1; dscp 2"] {
            assert!(parse(&format!(r#"network "udp"; dscp {invalid}"#)).is_err());
        }
        assert!(parse("dscp 1").is_err());
        assert!(parse(r#"network "tcp"; dscp 1"#).is_err());
    }
    #[test]
    fn source_port_kdl() {
        let text = INPUT
            .replace(
                r#"port "80-443""#,
                r#"source-port "5000-5010"; port "80-443""#,
            )
            .replace(r#"port "53""#, r#"source-port "65535"; port "53""#);
        let config = Config::parse(&text).unwrap();
        let output = config.to_kdl().unwrap();
        assert!(output.contains(r#"source-port "5000-5010""#));
        assert!(output.contains(r#"source-port "65535""#));
        assert_eq!(Config::parse(&output).unwrap(), config);
        for invalid in ["0", "5010-5000", "65536", "1-2-3"] {
            assert!(Config::parse(&text.replace("5000-5010", invalid)).is_err());
        }
    }
    #[test]
    fn local_quic_alpn_is_fixed_to_h3() {
        for protocol in ["tuic", "hysteria2"] {
            let auth = if protocol == "tuic" {
                r#"username "00112233-4455-6677-8899-aabbccddeeff";"#
            } else {
                ""
            };
            let input = INPUT
                .replace("socks5", protocol)
                .replace(r#"username "test";"#, auth);
            Config::parse(&input).unwrap();
            for (alpn, valid) in [
                (r#"alpn "h3";"#, true),
                (r#"alpn "h2";"#, false),
                (r#"alpn "h3"; alpn "h3";"#, false),
            ] {
                assert_eq!(
                    Config::parse(&input.replace("password", &format!("{alpn} password"))).is_ok(),
                    valid,
                    "{protocol}: {alpn}"
                );
            }
        }
    }
    #[test]
    fn vmess_requires_uuid_and_aead() {
        let text = INPUT
            .replace("socks5", "vmess")
            .replace(r#"username "test""#, r#"cipher "aes-128-gcm""#)
            .replace("secret-pw", "00112233-4455-6677-8899-aabbccddeeff");
        assert!(crate::Config::parse_kdl(&text).is_ok());
        for invalid in [
            text.replace("00112233", "bad"),
            text.replace("aes-128-gcm", "none"),
        ] {
            assert!(crate::Config::parse_kdl(&invalid).is_err());
        }
    }
    #[test]
    fn udp_chain_reports_failed_hop() {
        let input = INPUT
            .replace(
                "proxy {",
                r#"proxy {
 node "last" { protocol "http"; host "127.0.0.2"; port 3128; }
 chain "path" { hop "n"; hop "last"; }"#,
            )
            .replace("node:n", "node:path");
        assert!(
            Config::parse(&input)
                .unwrap_err()
                .message()
                .contains("hop 2")
        );
        assert!(
            Config::parse(&input.replace("http\"; host", "socks5\"; host"))
                .unwrap_err()
                .message()
                .contains("composition")
        );
    }
    #[test]
    fn proxy_round_trip() {
        let config = Config::parse(INPUT).unwrap();
        let proxy = config.proxy.as_ref().unwrap();
        assert_eq!(proxy.nodes[0].interface.as_deref(), Some("wan0"));
        assert_eq!(proxy.subscriptions[0].interface.as_deref(), Some("wan1"));
        assert_eq!(
            proxy.subscriptions[0].resolver,
            Some("192.0.2.53:53".parse().unwrap())
        );
        assert_eq!(proxy.rules[0].port, Some((80, 443)));
        assert_eq!(proxy.rules[1].port, Some((53, 53)));
        assert!(!format!("{proxy:?}").contains("secret-"));
        assert_eq!(Config::parse(&config.to_kdl().unwrap()).unwrap(), config);
    }
    #[test]
    fn rejects_invalid_proxy_without_exposing_secrets() {
        for (old, new) in [
            ("group:feed", "group:missing"),
            ("group:static", "typo"),
            ("group:static", "group:n"),
            ("node:n", "node:static"),
            ("node:n", "node:missing"),
            (r#"member "n""#, r#"member "missing""#),
            ("80-443", "443-80"),
            ("username", "unknown"),
            ("https:", "file:"),
            ("port 1080", "port 0"),
            ("600", "0"),
            ("wan0", "bad/name"),
            (r#"resolver "192.0.2.53:53";"#, ""),
            ("member ", "strategy "),
        ] {
            let error = Config::parse(&INPUT.replace(old, new)).unwrap_err();
            assert!(!error.message().contains("secret-"));
        }
    }
}
