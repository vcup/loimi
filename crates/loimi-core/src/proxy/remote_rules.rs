//! Ordered, subscription-local Clash rules. Never fetch providers or resolve DNS here.
use super::{
    geo::{Geo, Ips, Sites},
    policy::{Action, Network, Prefix, normalize},
    profile::Profile,
};
use std::{collections::HashMap, net::SocketAddr, ops::RangeInclusive};

#[derive(Default)]
pub struct RemoteRules {
    entries: Vec<(Condition, Action)>,
    needs_domain: bool,
    unresolved: usize,
    direct_cutoff: Option<usize>,
}

enum Condition {
    Domain(String),
    Suffix(String),
    Keyword(String),
    Ip {
        source: bool,
        prefix: Prefix,
    },
    Ports {
        source: bool,
        ranges: Vec<RangeInclusive<u16>>,
    },
    Network(Network),
    Always,
    GeoIp(std::sync::Arc<Ips>),
    GeoSite(std::sync::Arc<Sites>),
    MissingData,
    Provider(std::sync::Arc<[Condition]>),
    Subdomain(String),
    Process,
}

impl Condition {
    fn needs_domain(&self) -> bool {
        match self {
            Self::GeoSite(_)
            | Self::Domain(_)
            | Self::Suffix(_)
            | Self::Keyword(_)
            | Self::Subdomain(_) => true,
            Self::Provider(items) => items.iter().any(Self::needs_domain),
            _ => false,
        }
    }
    fn provider_item(behavior: &str, line: &str) -> Result<Self, &'static str> {
        match behavior {
            "domain" => {
                if let Some(s) = line.strip_prefix("+.") {
                    return Self::parse("DOMAIN-SUFFIX", s);
                }
                if let Some(s) = line.strip_prefix("*.").or_else(|| line.strip_prefix('.')) {
                    return Ok(Self::Subdomain(normalize(s).ok_or("invalid domain")?));
                }
                Self::parse("DOMAIN", line)
            }
            "ipcidr" => Self::parse("IP-CIDR", line),
            "classical" => {
                let fields: Vec<_> = line.split(',').map(str::trim).collect();
                let (kind, value) = match fields.as_slice() {
                    [kind, v] | [kind, v, "no-resolve"] => (*kind, *v),
                    _ => return Err("invalid classical rule"),
                };
                match Self::parse(kind, value)? {
                    Self::Process | Self::MissingData => Err("unsupported classical rule"),
                    other => Ok(other),
                }
            }
            _ => Err("invalid provider behavior"),
        }
    }
    fn parse(kind: &str, value: &str) -> Result<Self, &'static str> {
        match kind {
            "DOMAIN" => Ok(Self::Domain(normalize(value).ok_or("invalid domain")?)),
            "DOMAIN-SUFFIX" => Ok(Self::Suffix(
                normalize(value).ok_or("invalid domain suffix")?,
            )),
            "DOMAIN-KEYWORD" if !value.is_empty() && value.is_ascii() => {
                Ok(Self::Keyword(value.to_ascii_lowercase()))
            }
            "IP-CIDR" | "IP-CIDR6" | "SRC-IP-CIDR" | "SRC-IP-CIDR6" | "SRC-IP" => {
                if kind.ends_with('6') && !value.contains(':') {
                    return Err("expected IPv6 prefix");
                }
                Ok(Self::Ip {
                    source: kind.starts_with("SRC-"),
                    prefix: Prefix::parse(value).map_err(|_| "invalid IP prefix")?,
                })
            }
            "DST-PORT" | "SRC-PORT" => {
                let mut ranges = Vec::new();
                for item in value.split('/') {
                    let (a, b) = item.split_once('-').unwrap_or((item, item));
                    let start: u16 = a.parse().map_err(|_| "invalid port")?;
                    let end: u16 = b.parse().map_err(|_| "invalid port")?;
                    if start == 0 || start > end {
                        return Err("invalid port range");
                    }
                    ranges.push(start..=end);
                }
                Ok(Self::Ports {
                    source: kind == "SRC-PORT",
                    ranges,
                })
            }
            "NETWORK" if value.eq_ignore_ascii_case("tcp") => Ok(Self::Network(Network::Tcp)),
            "NETWORK" if value.eq_ignore_ascii_case("udp") => Ok(Self::Network(Network::Udp)),
            "RULE-SET" | "GEOIP" | "GEOSITE" | "IP-ASN" if !value.is_empty() => {
                Ok(Self::MissingData)
            }
            "PROCESS-NAME" if !value.is_empty() => Ok(Self::Process),
            _ => Err("unsupported rule or invalid operand"),
        }
    }
    fn matches(
        &self,
        net: Network,
        src: SocketAddr,
        dst: SocketAddr,
        domain: Option<&str>,
    ) -> bool {
        match self {
            Self::GeoIp(set) => set.contains(dst.ip()),
            Self::GeoSite(set) => domain.is_some_and(|d| set.contains(d)),
            Self::Domain(name) => domain == Some(name.as_str()),
            Self::Suffix(s) => domain
                .is_some_and(|d| d == s || d.strip_suffix(s).is_some_and(|p| p.ends_with('.'))),
            Self::Keyword(k) => domain.is_some_and(|d| d.contains(k)),
            Self::Ip { source, prefix } => {
                prefix.contains(if *source { src.ip() } else { dst.ip() })
            }
            Self::Ports { source, ranges } => ranges
                .iter()
                .any(|range| range.contains(&if *source { src.port() } else { dst.port() })),
            Self::Network(network) => net == *network,
            Self::Always | Self::MissingData => true,
            Self::Process => false,
            Self::Provider(items) => items.iter().any(|c| c.matches(net, src, dst, domain)),
            Self::Subdomain(s) => {
                domain.is_some_and(|d| d.strip_suffix(s).is_some_and(|p| p.ends_with('.')))
            }
        }
    }
}

impl RemoteRules {
    pub fn compile(profile: &Profile, nodes: &[String], groups: &[String]) -> Result<Self, String> {
        Self::compile_with(
            profile,
            nodes,
            groups,
            &super::providers::Providers::default(),
        )
    }
    pub fn compile_with(
        profile: &Profile,
        nodes: &[String],
        groups: &[String],
        providers: &super::providers::Providers,
    ) -> Result<Self, String> {
        Self::compile_with_geo(profile, nodes, groups, providers, &Geo::default())
    }
    pub fn compile_with_geo(
        profile: &Profile,
        nodes: &[String],
        groups: &[String],
        providers: &super::providers::Providers,
        geo: &Geo,
    ) -> Result<Self, String> {
        let mut sets = HashMap::new();
        for (name, behavior, items) in providers.entries(profile)? {
            let entries = items
                .iter()
                .map(|v| Condition::provider_item(&behavior, v.trim()))
                .collect::<Result<Vec<_>, _>>()?;
            sets.insert(name, std::sync::Arc::<[Condition]>::from(entries));
        }
        let Some(section) = profile.section("rules") else {
            return Ok(Self::default());
        };
        let rules = section
            .as_sequence()
            .ok_or("expected subscription rule list")?;
        let mut targets = HashMap::from([
            ("DIRECT", Action::Direct),
            ("REJECT", Action::Reject),
            ("REJECT-DROP", Action::Reject),
        ]);
        for (names, build) in [
            (nodes, Action::Node as fn(String) -> Action),
            (groups, Action::Group),
        ] {
            for name in names {
                if name.trim().is_empty()
                    || targets.insert(name.as_str(), build(name.clone())).is_some()
                {
                    return Err("ambiguous subscription target".into());
                }
            }
        }
        let mut compiled = Self::default();
        let mut unknown_process = false;
        for (index, item) in rules.iter().enumerate() {
            let error = |reason: &str| format!("subscription rule {}: {reason}", index + 1);
            let text = item.as_str().ok_or_else(|| error("expected rule string"))?;
            let fields: Vec<_> = text.split(',').map(str::trim).collect();
            let (condition, target) = match fields.as_slice() {
                ["MATCH" | "FINAL", target] => (Condition::Always, *target),
                [kind, value, target, rest @ ..]
                    if rest.is_empty()
                        || (rest == ["no-resolve"]
                            && matches!(
                                *kind,
                                "IP-CIDR"
                                    | "IP-CIDR6"
                                    | "SRC-IP-CIDR"
                                    | "SRC-IP-CIDR6"
                                    | "GEOIP"
                                    | "IP-ASN"
                                    | "RULE-SET"
                            )) =>
                {
                    let condition = if *kind == "GEOIP" && !value.is_empty() {
                        geo.ip(value)
                            .map_or(Condition::MissingData, Condition::GeoIp)
                    } else if *kind == "GEOSITE" && !value.is_empty() {
                        geo.site(value)
                            .map_or(Condition::MissingData, Condition::GeoSite)
                    } else if *kind == "RULE-SET" && !value.is_empty() {
                        sets.get(*value).map_or(Condition::MissingData, |items| {
                            Condition::Provider(items.clone())
                        })
                    } else {
                        Condition::parse(kind, value).map_err(error)?
                    };
                    (condition, *target)
                }
                _ => return Err(error("invalid fields or unsupported modifiers")),
            };
            let action = targets
                .get(target)
                .ok_or_else(|| error("unknown subscription target"))?;
            compiled.needs_domain |= condition.needs_domain();
            // Never fall through to a less restrictive rule on missing data.
            if matches!(condition, Condition::MissingData) {
                compiled.unresolved += 1;
                compiled.entries.push((condition, Action::Reject));
            } else if matches!(condition, Condition::Process) {
                // LAN packets carry no reliable client process identity.
                unknown_process = true;
                compiled.direct_cutoff.get_or_insert(compiled.entries.len());
            } else if unknown_process && matches!(action, Action::Direct) {
                compiled.entries.push((condition, Action::Reject));
            } else {
                compiled.entries.push((condition, action.clone()));
            }
        }
        if unknown_process {
            compiled.entries.push((Condition::Always, Action::Reject));
        }
        Ok(compiled)
    }
    pub fn unresolved(&self) -> usize {
        self.unresolved
    }
    pub fn needs_domain(&self) -> bool {
        self.needs_domain
    }
    #[cfg(test)]
    pub fn route(
        &self,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
    ) -> Option<&Action> {
        self.route_with_direct(network, source, destination, domain)
            .map(|(action, _)| action)
    }
    /// The flag also gates DIRECT members when expanding the selected group.
    pub fn route_with_direct(
        &self,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
    ) -> Option<(&Action, bool)> {
        let domain = domain.and_then(normalize);
        self.entries
            .iter()
            .enumerate()
            .find(|(_, (c, _))| c.matches(network, source, destination, domain.as_deref()))
            .map(|(i, (_, a))| (a, self.direct_cutoff.is_none_or(|limit| i < limit)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(text: &str) -> Result<RemoteRules, String> {
        let profile = Profile::parse(text.as_bytes()).unwrap();
        RemoteRules::compile(&profile, &["node".into()], &["group".into()])
    }
    #[test]
    fn missing_data_blocks_fallthrough() {
        let rules=compile("rules:\n - PROCESS-NAME,foo,REJECT\n - DOMAIN,ok.test,node\n - RULE-SET,unavailable,group\n - GEOIP,CN,DIRECT,no-resolve\n - MATCH,DIRECT").unwrap();
        assert_eq!(rules.unresolved(), 2);
        let addr = "192.0.2.1:80".parse().unwrap();
        assert_eq!(
            rules.route(Network::Tcp, addr, addr, Some("ok.test")),
            Some(&Action::Node("node".into()))
        );
        assert_eq!(
            rules.route(Network::Tcp, addr, addr, None),
            Some(&Action::Reject)
        );
    }
    #[test]
    fn process_rules_block_direct_only_after_their_position() {
        let input = "rules:\n - DOMAIN,early.test,DIRECT\n - PROCESS-NAME,secret,node\n - DOMAIN,group.test,group\n - MATCH,DIRECT";
        let profile = Profile::parse(input.as_bytes()).unwrap();
        assert_eq!(profile.summary().unavailable_process_rules, 1);
        assert!(!format!("{profile:?}").contains("secret"));
        let rules = compile(input).unwrap();
        let addr = "192.0.2.1:443".parse().unwrap();
        let decide = |d| rules.route_with_direct(Network::Tcp, addr, addr, Some(d));
        assert_eq!(decide("early.test"), Some((&Action::Direct, true)));
        assert_eq!(
            decide("group.test"),
            Some((&Action::Group("group".into()), false))
        );
        assert_eq!(decide("other.test"), Some((&Action::Reject, false)));
        let rules = compile("rules: ['PROCESS-NAME,secret,DIRECT']").unwrap();
        assert_eq!(
            rules.route(Network::Udp, addr, addr, None),
            Some(&Action::Reject)
        );
    }
    #[test]
    fn ordered_domains() {
        let rules = compile(
            "rules:
 - DOMAIN,blocked.example.org,REJECT
 - DOMAIN-SUFFIX,example.org,group
 - DOMAIN-KEYWORD,search,node
 - MATCH,DIRECT",
        )
        .unwrap();
        assert!(rules.needs_domain());
        let addr = "192.0.2.1:80".parse().unwrap();
        let route = |d: Option<&str>| rules.route(Network::Tcp, addr, addr, d);
        assert_eq!(route(Some("Blocked.Example.org.")), Some(&Action::Reject));
        assert_eq!(
            route(Some("x.example.org")),
            Some(&Action::Group("group".into()))
        );
        assert_eq!(
            route(Some("mysearch.org")),
            Some(&Action::Node("node".into()))
        );
        assert_eq!(route(Some("badexample.org")), Some(&Action::Direct));
        assert_eq!(route(None), Some(&Action::Direct));
    }
    #[test]
    fn network_and_ports() {
        let rules = compile(
            "rules:
 - SRC-IP-CIDR,192.0.2.0/24,DIRECT
 - IP-CIDR6,2001:db8::/32,node,no-resolve
 - DST-PORT,53/80-90,REJECT
 - SRC-PORT,123,group
 - NETWORK,UDP,REJECT",
        )
        .unwrap();
        assert!(!rules.needs_domain());
        let route =
            |n, a: &str, b: &str| rules.route(n, a.parse().unwrap(), b.parse().unwrap(), None);
        assert_eq!(
            route(Network::Tcp, "192.0.2.9:123", "127.0.0.1:53"),
            Some(&Action::Direct)
        );
        assert_eq!(
            route(Network::Udp, "[::1]:123", "[2001:db8::1]:53"),
            Some(&Action::Node("node".into()))
        );
        assert_eq!(
            route(Network::Tcp, "127.0.0.1:123", "127.0.0.1:81"),
            Some(&Action::Reject)
        );
        assert_eq!(
            route(Network::Tcp, "127.0.0.1:123", "127.0.0.1:443"),
            Some(&Action::Group("group".into()))
        );
        assert_eq!(route(Network::Tcp, "127.0.0.1:100", "127.0.0.1:443"), None);
        assert_eq!(
            route(Network::Udp, "127.0.0.1:100", "127.0.0.1:443"),
            Some(&Action::Reject)
        );
    }
    #[test]
    fn reject_invalid_without_disclosing_content() {
        for rule in [
            "MATCH,secret",
            "RULE-SET,secret,secret",
            "GEOIP,secret,secret",
            "IP-CIDR,secret,DIRECT",
            "SRC-PORT,89-0,group",
            "NETWORK,tcp,node,secret",
        ] {
            let error = compile(&format!("rules:\n - MATCH,DIRECT\n - {rule}"))
                .err()
                .unwrap();
            assert!(error.contains("rule 2") && !error.contains("secret"));
        }
        assert!(
            RemoteRules::compile(
                &Profile::parse(b"rules: []").unwrap(),
                &["group".into()],
                &["group".into()]
            )
            .is_err()
        );
    }
}
