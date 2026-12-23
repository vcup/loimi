use super::{
    policy::{Action, Group, Network, Policy, Rule, Strategy},
    subscription::Subscription,
    transport::{Node, Protocol},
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
        for cidr in &self.deny_target {
            super::policy::Prefix::parse(cidr)
                .map_err(|e| Error::new("config_proxy", format!("proxy.deny-target: {e}")))?;
        }
        for cidr in &self.deny_endpoint {
            super::policy::Prefix::parse(cidr)
                .map_err(|e| Error::new("config_proxy", format!("proxy.deny-endpoint: {e}")))?;
        }
        if let Some(range) = &self.fake_ip_range {
            // `Catalog::new` still builds the pool with `?`, so an invalid
            // range or filter pattern would fail proxy startup. Keep these
            // hard until the runtime tolerates a missing pool; only the
            // filter-without-range dependency has moved to `runtime_issues`.
            super::fake_ip::Pool::with_mode(
                range,
                &self.fake_ip_filter,
                self.fake_ip_filter_mode.unwrap_or_default(),
            )
            .map_err(|e| Error::new("config_proxy", e))?;
        }
        let mut names = Vec::new();
        for node in &self.nodes {
            node.validate().map_err(|_| {
                Error::new(
                    "config_proxy",
                    format!(
                        "proxy.nodes: node {:?}: invalid proxy node or credentials",
                        node.name
                    ),
                )
            })?;
            names.push(node.name.clone());
        }
        for chain in &self.chains {
            // The runtime cannot build a chain from an empty hop list or a
            // name that is not a local node. Those stay hard; the remaining
            // chain-shape, QUIC and UDP findings are reported by
            // `runtime_issues` instead of refusing the whole configuration.
            if chain.hops.is_empty() {
                return Err(Error::new(
                    "config_proxy",
                    format!(
                        "proxy.chains: chain {:?}: requires at least one hop",
                        chain.name
                    ),
                ));
            }
            if let Some(hop) = chain
                .hops
                .iter()
                .find(|hop| !self.nodes.iter().any(|node| &node.name == *hop))
            {
                return Err(Error::new(
                    "config_proxy",
                    format!(
                        "proxy.chains: chain {:?}: unknown local node {hop:?}",
                        chain.name
                    ),
                ));
            }
            names.push(chain.name.clone());
        }
        // Before the first successful refresh each subscription is a closed group.
        let mut groups = self.groups.clone();
        for sub in &self.subscriptions {
            sub.validate().map_err(|_| {
                Error::new(
                    "config_proxy",
                    format!(
                        "proxy.subscriptions: subscription {:?}: invalid proxy subscription",
                        sub.name
                    ),
                )
            })?;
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

    /// Non-fatal deployment-shape observations that do not stop the proxy from
    /// starting. They are surfaced verbatim in `/api/v1/proxy/status` as
    /// `runtime_issues`, so each entry names the affected field or chain and
    /// says what will not work. Credential values and subscription URLs are
    /// never included. Hard configuration errors remain in [`Self::validate`].
    pub fn runtime_issues(&self) -> Vec<String> {
        let mut issues = Vec::new();
        if self.fake_ip_range.is_none()
            && (!self.fake_ip_filter.is_empty() || self.fake_ip_filter_mode.is_some())
        {
            issues.push(
                "proxy.fake-ip-filter requires fake-ip-range; set proxy.fake-ip-range, or remove \
                 proxy.fake-ip-filter and proxy.fake-ip-filter-mode (fake IP stays off until a \
                 range is set)"
                    .into(),
            );
        }
        if let Some(issue) = probe_issue("probe-http", &self.probe_http) {
            issues.push(issue);
        }
        if let Some(issue) = probe_issue("probe-dns", &self.probe_dns) {
            issues.push(issue);
        }
        for chain in &self.chains {
            // Empty hops and unknown local nodes are hard errors: the runtime
            // cannot build the chain at all. Do not repeat them here.
            if chain.hops.is_empty()
                || chain
                    .hops
                    .iter()
                    .any(|hop| !self.nodes.iter().any(|node| &node.name == hop))
            {
                continue;
            }
            let mut shape = Vec::new();
            if !(2..=8).contains(&chain.hops.len()) {
                let count = chain.hops.len();
                shape.push(format!(
                    "{count} {}",
                    if count == 1 { "hop" } else { "hops" }
                ));
            }
            if let Some(hop) = chain
                .hops
                .iter()
                .enumerate()
                .find_map(|(i, hop)| chain.hops[..i].contains(hop).then_some(hop))
            {
                shape.push(format!("duplicate hop {hop:?}"));
            }
            if !shape.is_empty() {
                issues.push(format!(
                    "chain {:?}: requires 2 to 8 distinct local nodes ({})",
                    chain.name,
                    shape.join(", ")
                ));
            }
            let mut quic = Vec::new();
            for hop in &chain.hops {
                if let Some(node) = self.nodes.iter().find(|node| &node.name == hop)
                    && matches!(node.protocol, Protocol::Tuic | Protocol::Hysteria2)
                    && !quic.contains(&node.name)
                {
                    quic.push(node.name.clone());
                }
            }
            for node in quic {
                issues.push(format!(
                    "chain {:?}: QUIC proxy {node:?} requires a direct UDP transport",
                    chain.name
                ));
            }
            // A UDP rule or UDP default naming the chain directly always
            // reaches a chain that cannot carry UDP. A group that merely
            // contains the chain can still fall back to another member, so it
            // is not reported here.
            let udp_targeted = self
                .rules
                .iter()
                .filter(|rule| rule.network == Some(Network::Udp))
                .map(|rule| &rule.action)
                .chain(std::iter::once(&self.default))
                .any(|action| matches!(action, Action::Node(name) if name == &chain.name));
            if udp_targeted {
                let reason = chain
                    .hops
                    .iter()
                    .position(|hop| {
                        self.nodes
                            .iter()
                            .any(|node| node.name == *hop && !node.supports_udp())
                    })
                    .map_or_else(
                        || "UDP chain composition unavailable".to_owned(),
                        |i| format!("UDP unsupported at chain hop {}", i + 1),
                    );
                issues.push(format!("chain {:?}: {reason}", chain.name));
            }
        }
        issues
    }
}

fn probe_issue(field: &str, targets: &[std::net::SocketAddr]) -> Option<String> {
    let mut reasons = Vec::new();
    if targets.len() > 2 {
        reasons.push(format!(
            "at most two targets are supported: got {}",
            targets.len()
        ));
    }
    if let Some(target) = targets.iter().find(|target| {
        target.port() == 0 || target.ip().is_multicast() || target.ip().is_unspecified()
    }) {
        reasons.push(format!(
            "{target} is not a unicast target with a nonzero port"
        ));
    }
    if targets.len() == 2 && targets[0].is_ipv4() == targets[1].is_ipv4() {
        reasons.push(format!(
            "both targets are {}",
            if targets[0].is_ipv4() { "IPv4" } else { "IPv6" }
        ));
    }
    if reasons.is_empty() {
        None
    } else {
        Some(format!(
            "proxy.{field}: one unicast probe per address family required ({})",
            reasons.join("; ")
        ))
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
    fn chain_shape_is_reported_without_refusing_other_proxy_configuration() {
        let mut proxy = Config::parse(INPUT).unwrap().proxy.unwrap();
        let node = proxy.nodes[0].clone();
        for i in 1..9 {
            let mut next = node.clone();
            next.name = format!("n{i}");
            proxy.nodes.push(next);
        }
        let chain = |hops: Vec<String>| super::Chain {
            name: "path".into(),
            hops,
        };
        for (count, reported) in [(1, true), (2, false), (8, false), (9, true)] {
            proxy.chains = vec![chain(
                proxy.nodes[..count]
                    .iter()
                    .map(|n| n.name.clone())
                    .collect(),
            )];
            assert!(proxy.validate().is_ok(), "{count}");
            let issues = proxy.runtime_issues();
            assert_eq!(
                issues.iter().any(|issue| {
                    issue.contains("chain \"path\"")
                        && issue.contains("2 to 8 distinct local nodes")
                }),
                reported,
                "{count}: {issues:?}"
            );
        }
        proxy.chains = vec![chain(vec!["n".into(), "n".into()])];
        assert!(proxy.validate().is_ok());
        let issues = proxy.runtime_issues();
        assert!(
            issues.iter().any(|issue| {
                issue.contains("chain \"path\"") && issue.contains("duplicate hop \"n\"")
            }),
            "{issues:?}"
        );
        // Unknown and empty chains still fail `validate`: the runtime cannot
        // construct either node. They are not repeated as runtime issues.
        proxy.chains = vec![chain(vec!["n".into(), "missing".into()])];
        assert!(proxy.runtime_issues().is_empty());
        let error = proxy.validate().unwrap_err();
        assert_eq!(error.stage(), "config_proxy");
        assert!(
            error.message().contains("chain \"path\"")
                && error.message().contains("unknown local node \"missing\""),
            "{error}"
        );
        proxy.chains = vec![chain(vec![])];
        assert!(proxy.runtime_issues().is_empty());
        let error = proxy.validate().unwrap_err();
        assert_eq!(error.stage(), "config_proxy");
        assert!(error.message().contains("at least one hop"), "{error}");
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
        // The chain is built and only its UDP rule is unavailable; the rest of
        // the proxy configuration stays valid and the issue is reported.
        let config = Config::parse(&input).unwrap();
        let proxy = config.proxy.as_ref().unwrap();
        let issues = proxy.runtime_issues();
        assert!(
            issues
                .iter()
                .any(|issue| { issue.contains("chain \"path\"") && issue.contains("hop 2") }),
            "{issues:?}"
        );
        let config = Config::parse(&input.replace("http\"; host", "socks5\"; host")).unwrap();
        let issues = config.proxy.as_ref().unwrap().runtime_issues();
        assert!(
            issues
                .iter()
                .any(|issue| { issue.contains("chain \"path\"") && issue.contains("composition") }),
            "{issues:?}"
        );
        // A UDP default that names the chain directly is the same finding; a
        // UDP rule that does not name the chain is not.
        let default = input.replace("default \"group:feed\"", "default \"node:path\"");
        let issues = Config::parse(&default)
            .unwrap()
            .proxy
            .unwrap()
            .runtime_issues();
        assert!(
            issues.iter().any(|issue| issue.contains("hop 2")),
            "{issues:?}"
        );
        let tcp = input.replace("network \"udp\"", "network \"tcp\"");
        let issues = Config::parse(&tcp).unwrap().proxy.unwrap().runtime_issues();
        assert!(
            !issues.iter().any(|issue| issue.contains("UDP")),
            "{issues:?}"
        );
    }

    #[test]
    fn quic_chain_hop_is_reported_without_refusing_the_chain() {
        let input = INPUT
            .replace(
                "proxy {",
                r#"proxy {
 node "q" { protocol "hysteria2"; host "192.0.2.2"; port 8443; password "secret-q"; }
 chain "path" { hop "n"; hop "q"; }"#,
            )
            .replace("node:n", "node:path");
        let config = Config::parse(&input).unwrap();
        let proxy = config.proxy.as_ref().unwrap();
        let issues = proxy.runtime_issues();
        assert!(
            issues.iter().any(|issue| {
                issue.contains("chain \"path\"")
                    && issue.contains("QUIC proxy \"q\"")
                    && issue.contains("direct UDP transport")
            }),
            "{issues:?}"
        );
        // The issue names the chain and node, never the credential.
        assert!(issues.iter().all(|issue| !issue.contains("secret-")));
    }

    #[test]
    fn fake_ip_filter_without_range_is_a_runtime_issue_not_a_refusal() {
        let input = INPUT.replace(
            "proxy {",
            r#"proxy {
 fake-ip-filter "bypass.test";
 fake-ip-filter-mode "whitelist";"#,
        );
        let config = Config::parse(&input).unwrap();
        let proxy = config.proxy.as_ref().unwrap();
        assert_eq!(proxy.fake_ip_range, None);
        let issues = proxy.runtime_issues();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(
            issues[0].contains("proxy.fake-ip-filter requires fake-ip-range"),
            "{issues:?}"
        );
        // A malformed range or filter pattern is still refused: the runtime
        // pool constructor fails proxy startup until it tolerates the error.
        let bad_range = INPUT.replace("proxy {", "proxy { fake-ip-range \"10.0.0.0/8\";");
        assert_eq!(
            Config::parse(&bad_range).unwrap_err().stage(),
            "config_proxy"
        );
        let bad_filter = INPUT.replace(
            "proxy {",
            "proxy { fake-ip-range \"198.18.0.0/24\"; fake-ip-filter \"bad..test\";",
        );
        assert_eq!(
            Config::parse(&bad_filter).unwrap_err().stage(),
            "config_proxy"
        );
        // A range with valid filters produces no issue.
        let valid = INPUT.replace(
            "proxy {",
            "proxy { fake-ip-range \"198.18.0.0/24\"; fake-ip-filter \"bypass.test\";",
        );
        assert!(
            Config::parse(&valid)
                .unwrap()
                .proxy
                .unwrap()
                .runtime_issues()
                .is_empty()
        );
    }

    #[test]
    fn probe_shape_is_reported_without_refusing_the_proxy() {
        for (field, targets) in [
            ("probe-http", "192.0.2.1:80 192.0.2.2:80"),
            ("probe-http", "192.0.2.1:80 192.0.2.2:80 192.0.2.3:80"),
            ("probe-http", "192.0.2.1:0"),
            ("probe-http", "239.1.1.1:80"),
            ("probe-http", "0.0.0.0:80"),
            ("probe-dns", "192.0.2.1:53 192.0.2.2:53"),
            ("probe-dns", "[2001:db8::1]:53 [2001:db8::2]:53"),
        ] {
            let kdl = targets
                .split(' ')
                .map(|target| format!("{field} \"{target}\";"))
                .collect::<Vec<_>>()
                .join(" ");
            let input = INPUT.replace("proxy {", &format!("proxy {{ {kdl}"));
            let config = Config::parse(&input).unwrap_or_else(|e| panic!("{kdl}: {e}"));
            let issues = config.proxy.as_ref().unwrap().runtime_issues();
            assert!(
                issues.iter().any(|issue| {
                    issue.contains(&format!("proxy.{field}"))
                        && issue.contains("one unicast probe per address family required")
                }),
                "{kdl}: {issues:?}"
            );
        }
        for (field, targets) in [
            ("probe-http", "192.0.2.1:80"),
            ("probe-http", "192.0.2.1:80 [2001:db8::1]:80"),
            ("probe-dns", "[2001:db8::1]:53"),
            ("probe-dns", "192.0.2.1:53 [2001:db8::1]:53"),
        ] {
            let kdl = targets
                .split(' ')
                .map(|target| format!("{field} \"{target}\";"))
                .collect::<Vec<_>>()
                .join(" ");
            let input = INPUT.replace("proxy {", &format!("proxy {{ {kdl}"));
            let config = Config::parse(&input).unwrap_or_else(|e| panic!("{kdl}: {e}"));
            let issues = config.proxy.as_ref().unwrap().runtime_issues();
            assert!(issues.is_empty(), "{kdl}: {issues:?}");
        }
    }

    #[test]
    fn hard_proxy_errors_name_the_field_or_node_without_secrets() {
        let cases = [
            (
                r#"node "n" { protocol "socks5"; host "::1"; port 1080; interface "wan0"; username "test"; password "secret-pw"; }"#,
                r#"node "n" { protocol "socks5"; host "::1"; port 0; interface "wan0"; username "test"; password "secret-pw"; }"#,
                "proxy.nodes: node \"n\": invalid proxy node or credentials",
            ),
            (
                r#"subscription "feed" { url "https://example.com/list?key=secret-url"; interval-secs 600; interface "wan1"; resolver "192.0.2.53:53"; }"#,
                r#"subscription "feed" { url "file:///tmp/list"; interval-secs 600; interface "wan1"; resolver "192.0.2.53:53"; }"#,
                "proxy.subscriptions: subscription \"feed\": invalid proxy subscription",
            ),
        ];
        for (old, new, expected) in cases {
            let input = INPUT.replace(old, new);
            let error = Config::parse(&input).unwrap_err();
            assert_eq!(error.stage(), "config_proxy");
            assert_eq!(error.message(), expected);
            assert!(!error.message().contains("secret-"));
        }
        let error =
            Config::parse(&INPUT.replace("proxy {", "proxy { deny-target \"bad\";")).unwrap_err();
        assert_eq!(error.stage(), "config_proxy");
        assert_eq!(error.message(), "proxy.deny-target: invalid address bad");
        let error =
            Config::parse(&INPUT.replace("proxy {", "proxy { deny-endpoint \"192.0.2.1/33\";"))
                .unwrap_err();
        assert_eq!(error.stage(), "config_proxy");
        assert_eq!(
            error.message(),
            "proxy.deny-endpoint: invalid prefix 192.0.2.1/33"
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
