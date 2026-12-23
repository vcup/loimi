//! Read-only DNS policy from a subscription. Never log endpoints or query names.
use super::{geo::Geo, profile::Profile};
use serde::Serialize;
use serde_yaml_ng::Value;
use std::{collections::BTreeMap, fmt, net::IpAddr};

const INVALID: &str = "invalid subscription DNS policy";
/// Why an imported DNS policy could not select a locally authorized resolver.
///
/// Both variants are degradations, not refusals: the LAN resolver keeps the
/// query on its local path and reports the gap, and no endpoint outside the
/// local authorization list is ever contacted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PolicyGap {
    /// The policy needs geo/rule-set data that is unavailable, or the query
    /// name cannot be matched.
    Unresolved,
    /// The policy (or a declared default/fallback) named only endpoints that
    /// local configuration does not authorize.
    Unauthorized,
}
#[derive(Clone, PartialEq, Eq)]
pub enum Host {
    Addresses(Vec<IpAddr>),
    Alias(String),
}
impl fmt::Debug for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Host(redacted)")
    }
}
#[derive(Clone, Default, PartialEq, Eq)]
pub struct RemoteDns {
    hosts: BTreeMap<String, Host>,
    policies: BTreeMap<String, Vec<String>>,
    sites: Vec<(String, Vec<String>)>,
    sets: BTreeMap<String, BTreeMap<String, ()>>,
    default: Vec<String>,
    fallback: Vec<String>,
    bootstrap: Vec<String>,
    proxy: Vec<String>,
    direct: Vec<String>,
    enabled: Option<bool>,
    use_hosts: bool,
    use_system_hosts: Option<bool>,
    ipv6: Option<bool>,
    unsupported: usize,
}
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct DnsSummary {
    pub hosts: usize,
    pub policies: usize,
    pub nameservers: usize,
    pub fallback: usize,
    pub bootstrap: usize,
    pub proxy: usize,
    pub direct: usize,
    pub enabled: Option<bool>,
    pub ipv6: Option<bool>,
    pub use_hosts: bool,
    pub use_system_hosts: Option<bool>,
    pub unsupported: usize,
}
impl DnsSummary {
    /// Inspect only YAML structure. Never resolve names, load providers or read system hosts.
    pub fn declared(profile: &Profile) -> Option<Self> {
        let hosts = profile.section("hosts");
        let dns = profile.section("dns");
        if hosts.is_none() && dns.is_none() {
            return None;
        }
        let mut summary = Self {
            use_hosts: true,
            ..Default::default()
        };
        if let Some(h) = hosts {
            if let Some(map) = h.as_mapping() {
                summary.hosts = map.len();
            } else {
                summary.unsupported += 1;
            }
        }
        let Some(dns) = dns else { return Some(summary) };
        let Some(fields) = dns.as_mapping() else {
            summary.unsupported += 1;
            return Some(summary);
        };
        for (key, value) in fields {
            let count = || {
                value
                    .as_sequence()
                    .map_or_else(|| usize::from(value.is_string()), Vec::len)
            };
            match key.as_str().unwrap_or_default() {
                "enable" => summary.enabled = value.as_bool(),
                "ipv6" => summary.ipv6 = value.as_bool(),
                "use-hosts" => summary.use_hosts = value.as_bool().unwrap_or(true),
                "use-system-hosts" => summary.use_system_hosts = value.as_bool(),
                "nameserver" => summary.nameservers = count(),
                "fallback" => summary.fallback = count(),
                "default-nameserver" => summary.bootstrap = count(),
                "proxy-server-nameserver" => summary.proxy = count(),
                "direct-nameserver" => summary.direct = count(),
                "nameserver-policy" => summary.policies = value.as_mapping().map_or(0, |m| m.len()),
                "fake-ip-filter" | "fake-ip-filter-mode" => {}
                _ => summary.unsupported += 1,
            }
        }
        Some(summary)
    }
}
impl fmt::Debug for RemoteDns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.summary().fmt(f)
    }
}
fn name(value: &str) -> Result<String, String> {
    let s = value.strip_suffix('.').unwrap_or(value);
    if s.len() > 253
        || s.split('.').any(|l| {
            l.is_empty()
                || l.len() > 63
                || l.starts_with('-')
                || l.ends_with('-')
                || !l
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        return Err(INVALID.into());
    }
    Ok(s.to_ascii_lowercase())
}
fn strings(value: &Value) -> Result<Vec<String>, String> {
    let items = value
        .as_sequence()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(value));
    if items.len() > 128 {
        return Err(INVALID.into());
    }
    items
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.contains(char::is_control))
                .map(String::from)
                .ok_or_else(|| INVALID.into())
        })
        .collect()
}
fn find<'a, T>(map: &'a BTreeMap<String, T>, query: &str) -> Option<&'a T> {
    let q = name(query).ok()?;
    if let Some(v) = map.get(&q) {
        return Some(v);
    }
    let mut suffix = q.as_str();
    let mut labels = 0;
    loop {
        if labels == 1
            && let Some(v) = map.get(&format!("*.{suffix}"))
        {
            return Some(v);
        }
        if let Some(v) = map.get(&format!("+.{suffix}")) {
            return Some(v);
        }
        suffix = suffix.split_once('.')?.1;
        labels += 1;
    }
}
fn key(s: &str) -> Result<String, String> {
    for prefix in ["+.", "*."] {
        if let Some(q) = s.strip_prefix(prefix) {
            return Ok(format!("{prefix}{}", name(q)?));
        }
    }
    name(s)
}
impl RemoteDns {
    pub fn parse(profile: &Profile) -> Result<Self, String> {
        let mut result = Self {
            use_hosts: true,
            ..Default::default()
        };
        if let Some(hosts) = profile.section("hosts") {
            for (k, v) in hosts.as_mapping().ok_or(INVALID)? {
                let domain = key(k.as_str().ok_or(INVALID)?)?;
                let values = strings(v)?;
                let host = match values.as_slice() {
                    [] => return Err(INVALID.into()),
                    [single] if single.parse::<IpAddr>().is_err() => Host::Alias(name(single)?),
                    _ => Host::Addresses(
                        values
                            .iter()
                            .map(|s| s.parse())
                            .collect::<Result<_, _>>()
                            .map_err(|_| INVALID)?,
                    ),
                };
                if result.hosts.insert(domain, host).is_some() {
                    return Err(INVALID.into());
                }
            }
        }
        let Some(dns) = profile.section("dns") else {
            return Ok(result);
        };
        super::fake_ip::validate_filters(profile)?;
        for (k, v) in dns.as_mapping().ok_or(INVALID)? {
            match k.as_str().ok_or(INVALID)? {
                "enable" => result.enabled = Some(v.as_bool().ok_or(INVALID)?),
                "ipv6" => result.ipv6 = Some(v.as_bool().ok_or(INVALID)?),
                "use-system-hosts" => result.use_system_hosts = v.as_bool(),
                "use-hosts" => result.use_hosts = v.as_bool().ok_or(INVALID)?,
                "nameserver" => result.default = strings(v)?,
                "fallback" => result.fallback = strings(v)?,
                "default-nameserver" => result.bootstrap = strings(v)?,
                "proxy-server-nameserver" => result.proxy = strings(v)?,
                "direct-nameserver" => result.direct = strings(v)?,
                "nameserver-policy" => {
                    for (k, v) in v.as_mapping().ok_or(INVALID)? {
                        let pattern = k.as_str().ok_or(INVALID)?;

                        let servers = strings(v)?;
                        if let Some(tag) = pattern
                            .strip_prefix("geosite:")
                            .or_else(|| pattern.starts_with("rule-set:").then_some(pattern))
                        {
                            if tag.trim().is_empty() || servers.is_empty() {
                                return Err(INVALID.into());
                            }
                            result.sites.push((tag.to_owned(), servers));
                            continue;
                        }
                        if servers.is_empty()
                            || result.policies.insert(key(pattern)?, servers).is_some()
                        {
                            return Err(INVALID.into());
                        }
                    }
                }
                "fake-ip-filter" | "fake-ip-filter-mode" => {}
                _ => result.unsupported += 1,
            }
        }
        if result
            .sites
            .iter()
            .any(|(tag, _)| tag.starts_with("rule-set:"))
        {
            for (id, kind, patterns) in profile.1.entries(profile)? {
                if kind == "domain"
                    && result
                        .sites
                        .iter()
                        .any(|(tag, _)| tag.strip_prefix("rule-set:") == Some(&id))
                {
                    let mut keys = BTreeMap::new();
                    for p in patterns {
                        keys.insert(key(&p)?, ());
                    }
                    result.sets.insert(id, keys);
                }
            }
        }
        Ok(result)
    }
    pub fn summary(&self) -> DnsSummary {
        DnsSummary {
            hosts: self.hosts.len(),
            policies: self.policies.len() + self.sites.len(),
            nameservers: self.default.len(),
            fallback: self.fallback.len(),
            bootstrap: self.bootstrap.len(),
            proxy: self.proxy.len(),
            direct: self.direct.len(),
            enabled: self.enabled,
            ipv6: self.ipv6,
            use_hosts: self.use_hosts,
            use_system_hosts: self.use_system_hosts,
            unsupported: self.unsupported,
        }
    }
    /// A remote rule can narrow the LAN resolver pool, never create a new endpoint.
    pub(super) fn node_only(
        profile: &Profile,
        allowed: &[std::net::SocketAddr],
    ) -> Result<Vec<std::net::SocketAddr>, String> {
        if allowed.is_empty() {
            return Ok(Vec::new());
        }
        let Some(section) = profile.section("dns") else {
            return Ok(Vec::new());
        };
        let dns = section.as_mapping().ok_or(INVALID)?;
        if let Some(enable) = dns.get("enable")
            && !enable.as_bool().ok_or(INVALID)?
        {
            return Ok(Vec::new());
        }
        let Some(values) = dns.get("proxy-server-nameserver") else {
            return Ok(Vec::new());
        };
        Ok(Self::authorized_udp(strings(values)?.iter(), allowed))
    }
    pub(super) fn node_resolvers(
        &self,
        allowed: &[std::net::SocketAddr],
    ) -> Vec<std::net::SocketAddr> {
        if self.enabled == Some(false) {
            return Vec::new();
        }
        Self::authorized_udp(self.proxy.iter(), allowed)
    }
    fn authorized_udp<'a>(
        sources: impl Iterator<Item = &'a String>,
        allowed: &[std::net::SocketAddr],
    ) -> Vec<std::net::SocketAddr> {
        let mut servers = Vec::new();
        for value in sources {
            let raw = value.strip_prefix("udp://").unwrap_or(value);
            if let Ok(addr) = raw.parse().or_else(|_| {
                raw.parse::<IpAddr>()
                    .map(|ip| std::net::SocketAddr::new(ip, 53))
            }) && allowed.contains(&addr)
                && !servers.contains(&addr)
            {
                servers.push(addr);
            }
        }
        servers
    }
    /// Select locally authorized resolvers for one query.
    ///
    /// `Ok(Some(_))` is a policy selection made only of endpoints local
    /// configuration authorizes; `Ok(None)` means no policy applied. A policy
    /// that cannot be evaluated or that selects no authorized endpoint is a
    /// named gap so the caller can fall back to local upstreams instead of
    /// failing the query. An unauthorized endpoint is never returned.
    pub(crate) fn permitted(
        &self,
        query: Option<&str>,
        allowed: &[std::net::SocketAddr],
        geo: &Geo,
    ) -> Result<Option<Vec<std::net::SocketAddr>>, PolicyGap> {
        if self.enabled == Some(false) {
            return Ok(None);
        }
        let sources = match query {
            Some(q) => {
                let mut policy = find(&self.policies, q);
                if policy.is_none() && !self.sites.is_empty() {
                    let domain = name(q).map_err(|_| PolicyGap::Unresolved)?;
                    for (tag, servers) in &self.sites {
                        let matched = if let Some(id) = tag.strip_prefix("rule-set:") {
                            let set = self.sets.get(id).ok_or(PolicyGap::Unresolved)?;
                            find(set, &domain).is_some()
                        } else {
                            geo.site(tag)
                                .ok_or(PolicyGap::Unresolved)?
                                .contains(&domain)
                        };
                        if matched {
                            policy = Some(servers);
                            break;
                        }
                    }
                }
                let Some(policy) = policy else {
                    return Ok(None);
                };
                policy
            }
            None => &self.default,
        };
        let servers = Self::authorized_udp(
            sources
                .iter()
                .chain(self.fallback.iter().filter(|_| query.is_none())),
            allowed,
        );
        if servers.is_empty() {
            // A policy, or a declared default/fallback, named servers but none
            // of them is authorized locally. Report the gap; never fall through
            // to an unlisted endpoint.
            if query.is_some() || !self.default.is_empty() || !self.fallback.is_empty() {
                return Err(PolicyGap::Unauthorized);
            }
            return Ok(None);
        }
        Ok(Some(servers))
    }
    /// Return one mapping only. The caller must bound any alias traversal.
    pub fn lookup(&self, query: &str) -> Option<&Host> {
        if !self.use_hosts {
            return None;
        }
        find(&self.hosts, query)
    }
    /// Trusted inspection only. Endpoints may contain credentials or local addresses.
    pub fn nameservers(&self, query: &str) -> &[String] {
        if self.enabled == Some(false) || name(query).is_err() {
            return &[];
        }
        find(&self.policies, query).unwrap_or(&self.default)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn declaration_is_structural_and_redacted() {
        assert_eq!(DnsSummary::declared(&Profile::default()), None);
        let p=Profile::parse(b"hosts: {private.example: [bad, invalid]}\ndns: {use-system-hosts: true, enable: false, nameserver: [private, invalid], nameserver-policy: {private.example: bad}, default-nameserver: private, proxy-server-nameserver: [private], unknown: secret}").unwrap();
        let d = DnsSummary::declared(&p).unwrap();
        assert_eq!(
            (
                d.hosts,
                d.policies,
                d.nameservers,
                d.bootstrap,
                d.proxy,
                d.unsupported
            ),
            (1, 1, 2, 1, 1, 1)
        );
        assert_eq!(d.use_system_hosts, Some(true));
        assert_eq!(d.enabled, Some(false));
        assert!(RemoteDns::parse(&p).is_err());
        let text = format!("{d:?} {}", serde_json::to_string(&d).unwrap());
        for sensitive in ["private", "secret", "invalid"] {
            assert!(!text.contains(sensitive));
        }
        let p = Profile::parse(b"dns: {use-system-hosts: false}").unwrap();
        let declared = DnsSummary::declared(&p).unwrap();
        assert_eq!(declared.use_system_hosts, Some(false));
        assert_eq!(declared, RemoteDns::parse(&p).unwrap().summary());
    }
    fn parse(text: &str) -> Result<RemoteDns, String> {
        RemoteDns::parse(&Profile::parse(text.as_bytes())?)
    }
    #[test]
    fn imported_fake_filters_are_checked_before_publication() {
        for fields in [
            "fake-ip-filter-mode: typo",
            "fake-ip-filter: not-a-list",
            "fake-ip-filter: [ok.test, 42]",
            "fake-ip-filter: [bad..test]",
        ] {
            assert!(parse(&format!("dns: {{{fields}}}")).is_err(), "{fields}");
        }
        let p =
            Profile::parse(b"dns: {fake-ip-filter-mode: whitelist, fake-ip-filter: ['+.test']}")
                .unwrap();
        let declared = DnsSummary::declared(&p).unwrap();
        assert_eq!(declared.unsupported, 0);
        assert_eq!(declared, RemoteDns::parse(&p).unwrap().summary());
    }
    #[test]
    fn authorized_domain_resource_is_scoped() {
        let mut p=Profile::parse(b"rule-providers: {private: {type: http, url: https://example.org/rules, behavior: domain}}\ndns: {nameserver-policy: {'rule-set:private': [192.0.2.10]}}").unwrap();
        p.1 = serde_json::from_value(serde_json::json!({"private":"payload: ['+.example.org']"}))
            .unwrap();
        p.1.validate(&p, &["https://example.org/rules".into()])
            .unwrap();
        let d = RemoteDns::parse(&p).unwrap();
        let allowed = ["192.0.2.10:53".parse().unwrap()];
        let geo = Geo::default();
        assert_eq!(
            d.permitted(Some("a.example.org"), &allowed, &geo).unwrap(),
            Some(allowed.to_vec())
        );
        assert_eq!(
            d.permitted(Some("other.org"), &allowed, &geo).unwrap(),
            None
        );
        assert_eq!(
            d.permitted(Some("example.org"), &[], &geo),
            Err(PolicyGap::Unauthorized)
        );
    }
    #[test]
    fn scoped_rules_and_redaction() {
        let d = parse(
            r#"hosts:
  example.test: [192.0.2.1, "2001:db8::1"]
  "*.example.test": alias.test
dns:
  enable: true
  nameserver: ["https://secret.test/?token=secret"]
  nameserver-policy:
    "+.example.test": 192.0.2.3
    api.example.test: 192.0.2.4
    "geosite:cn": 192.0.2.5
"#,
        )
        .unwrap();
        assert!(matches!(d.lookup("EXAMPLE.test."),Some(Host::Addresses(a)) if a.len()==2));
        assert_eq!(
            d.lookup("a.example.test"),
            Some(&Host::Alias("alias.test".into()))
        );
        assert!(d.lookup("a.b.example.test").is_none());
        assert_eq!(d.nameservers("API.example.test."), ["192.0.2.4"]);
        assert_eq!(d.nameservers("example.test"), ["192.0.2.3"]);
        assert_eq!(d.nameservers("a.b.example.test"), ["192.0.2.3"]);
        assert!(d.nameservers("badexample.test")[0].contains("secret"));
        assert_eq!(d.summary().unsupported, 0);
        assert!(!format!("{d:?}").contains("secret"));
        assert!(
            !serde_json::to_string(&d.summary())
                .unwrap()
                .contains("secret")
        );
    }
    #[test]
    fn default_and_fallback_are_locally_bounded() {
        let dns=parse("dns: {nameserver: [192.0.2.8, udp://192.0.2.3, 192.0.2.3], fallback: [192.0.2.4], nameserver-policy: {example.test: 192.0.2.4}}").unwrap();
        let allowed = [
            "192.0.2.3:53".parse().unwrap(),
            "192.0.2.4:53".parse().unwrap(),
        ];
        assert_eq!(
            dns.permitted(None, &allowed, &Geo::default())
                .unwrap()
                .unwrap(),
            allowed
        );
        assert_eq!(
            dns.permitted(Some("example.test"), &allowed, &Geo::default())
                .unwrap()
                .unwrap(),
            allowed[1..]
        );
        assert_eq!(
            dns.permitted(None, &[], &Geo::default()),
            Err(PolicyGap::Unauthorized)
        );
    }
    #[test]
    fn geosite_attribute_selects_only_authorized_resolvers() {
        let d=parse("dns: {nameserver-policy: {'geosite:test@cn': 192.0.2.1, 'geosite:test@!cn': 192.0.2.2}}").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("site");
        let bytes=b"\x0a\x20\x0a\x04TEST\x12\x0e\x08\x02\x12\x04test\x1a\x04\x0a\x02cn\x12\x08\x08\x02\x12\x04site";
        std::fs::write(&path, bytes).unwrap();
        let geo = Geo::load(None, Some(&path)).unwrap();
        let allowed = [
            "192.0.2.1:53".parse().unwrap(),
            "192.0.2.2:53".parse().unwrap(),
        ];
        for (i, q) in ["www.test", "a.site"].into_iter().enumerate() {
            assert_eq!(
                d.permitted(Some(q), &allowed, &geo),
                Ok(Some(vec![allowed[i]]))
            );
            assert_eq!(
                d.permitted(Some(q), &[allowed[1 - i]], &geo),
                Err(PolicyGap::Unauthorized)
            );
        }
    }
    #[test]
    fn geosite_requires_local_data_and_authorized_endpoint() {
        let dns=parse("dns: {nameserver: [192.0.2.1], nameserver-policy: {'geosite:cn': [192.0.2.2], exact.test: 192.0.2.1}}").unwrap();
        let allowed = [
            "192.0.2.1:53".parse().unwrap(),
            "192.0.2.2:53".parse().unwrap(),
        ];
        let q = Some("WWW.Test.");
        assert_eq!(
            dns.permitted(q, &allowed, &Geo::default()),
            Err(PolicyGap::Unresolved)
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("site");
        std::fs::write(&path, b"\x0a\x0e\x0a\x02CN\x12\x08\x08\x02\x12\x04test").unwrap();
        let geo = Geo::load(None, Some(&path)).unwrap();
        assert_eq!(dns.permitted(q, &allowed, &geo), Ok(Some(vec![allowed[1]])));
        assert_eq!(
            dns.permitted(q, &allowed[..1], &geo),
            Err(PolicyGap::Unauthorized)
        );
        assert_eq!(dns.permitted(Some("other.net"), &allowed, &geo), Ok(None));
        assert_eq!(
            dns.permitted(Some("exact.test"), &allowed, &geo),
            Ok(Some(vec![allowed[0]]))
        );
    }
    #[test]
    fn invalid_and_disabled() {
        for s in [
            "hosts: {foo: []}",
            "hosts: {foo: secret, FOO: x}",
            "dns: {enable: secret}",
            "dns: {nameserver: [secret, 1]}",
        ] {
            assert_eq!(parse(s).unwrap_err(), INVALID)
        }
        let d=parse("hosts: {test: 192.0.2.1}\ndns: {enable: false, use-hosts: false, nameserver: [192.0.2.2]}").unwrap();
        assert!(d.lookup("test").is_none());
        assert!(d.nameservers("test").is_empty());
    }
    #[test]
    fn unauthorized_policy_reports_gap_without_ever_returning_it() {
        let d = parse(
            "dns: {nameserver: [192.0.2.10], fallback: [192.0.2.11], nameserver-policy: {private.test: [192.0.2.12]}}",
        )
        .unwrap();
        // The local allowlist authorizes none of the policy endpoints.
        assert_eq!(
            d.permitted(Some("private.test"), &[], &Geo::default()),
            Err(PolicyGap::Unauthorized)
        );
        assert_eq!(
            d.permitted(None, &[], &Geo::default()),
            Err(PolicyGap::Unauthorized)
        );
        // Only the locally authorized endpoint is selected, never the others.
        let allowed = ["192.0.2.10:53".parse().unwrap()];
        assert_eq!(
            d.permitted(Some("private.test"), &allowed, &Geo::default()),
            Err(PolicyGap::Unauthorized)
        );
        assert_eq!(
            d.permitted(None, &allowed, &Geo::default()),
            Ok(Some(allowed.to_vec()))
        );
        // A missing rule-set is an unresolved policy, distinct from an
        // unauthorized one, and still yields no server.
        let missing = parse(
            "dns: {nameserver: [192.0.2.10], nameserver-policy: {'rule-set:missing': [192.0.2.10]}}",
        )
        .unwrap();
        assert_eq!(
            missing.permitted(
                Some("host.any.test"),
                &["192.0.2.10:53".parse().unwrap()],
                &Geo::default()
            ),
            Err(PolicyGap::Unresolved)
        );
    }
}
