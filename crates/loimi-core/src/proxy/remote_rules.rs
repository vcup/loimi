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
}

/// Result of evaluating a remote rule list. `Unresolved` is not a decision to
/// reject: an earlier rule could not be evaluated, so the caller must fall back
/// to its own explicit default instead of treating the packet as denied.
/// `Matched` carries whether a DIRECT action may still be honoured; an
/// unevaluable rule earlier in the list disables direct fallthrough.
#[derive(Debug, PartialEq, Eq)]
pub enum RouteDecision<'a> {
    Matched(&'a Action, bool),
    Unmatched,
    Unresolved,
}

/// How often a decision had to fall back to the local default because a rule
/// could not be evaluated. Shared across route reloads of one proxy generation.
#[derive(Debug, Default)]
pub struct UnresolvedState {
    pub rules: usize,
    pub fallbacks: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl UnresolvedState {
    pub fn new(rules: usize) -> Self {
        Self {
            rules,
            fallbacks: Default::default(),
        }
    }
    /// New rule count sharing the cumulative fallback counter of a previous
    /// rule set in the same proxy generation.
    pub fn carrying(rules: usize, old: &Self) -> Self {
        Self {
            rules,
            fallbacks: old.fallbacks.clone(),
        }
    }
    pub fn note(&self) {
        self.fallbacks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn fallbacks(&self) -> usize {
        self.fallbacks.load(std::sync::atomic::Ordering::Relaxed)
    }
}

// Bound both recursion and compilation work, including regexes in providers.
#[derive(Default)]
struct Budget {
    regexes: usize,
}
impl Budget {
    fn expression(
        &mut self,
        text: &str,
        resolve: &impl Fn(&str, &str) -> Option<Condition>,
    ) -> Result<Condition, &'static str> {
        if text.len() > 8192 {
            return Err("rule too long");
        }
        self.term(text, 0, &mut 128, resolve)
    }
    fn term(
        &mut self,
        text: &str,
        depth: usize,
        left: &mut usize,
        resolve: &impl Fn(&str, &str) -> Option<Condition>,
    ) -> Result<Condition, &'static str> {
        if depth > 8 || *left == 0 {
            return Err("logic complexity limit");
        }
        *left -= 1;
        let (kind, value) = text.trim().split_once(',').ok_or("missing operand")?;
        let (kind, value) = (kind.trim(), value.trim());
        if matches!(kind, "DOMAIN-REGEX" | "DOMAIN-WILDCARD") {
            self.regexes += 1;
            if self.regexes > 128 || value.is_empty() || value.len() > 1024 {
                return Err("domain regex limit");
            }
            // Match the whole normalized domain. Both wildcards may span dots.
            let glob;
            let pattern = if kind == "DOMAIN-WILDCARD" {
                if !value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._*?".contains(&c))
                {
                    return Err("invalid domain wildcard");
                }
                let escaped = regex::escape(&value.to_ascii_lowercase());
                glob = format!(r"\A{}\z", escaped.replace(r"\*", ".*").replace(r"\?", "."));
                &glob
            } else {
                value
            };
            return regex::RegexBuilder::new(pattern)
                .size_limit(256 * 1024)
                .dfa_size_limit(128 * 1024)
                .build()
                .map(Condition::Regex)
                .map_err(|_| "invalid domain regex");
        }
        if !matches!(kind, "AND" | "OR" | "NOT") {
            let v = match value.split_once(',') {
                None => value,
                Some((v, m))
                    if m.trim() == "no-resolve"
                        && matches!(
                            kind,
                            "IP-CIDR"
                                | "IP-CIDR6"
                                | "SRC-IP-CIDR"
                                | "SRC-IP-CIDR6"
                                | "GEOIP"
                                | "IP-ASN"
                                | "RULE-SET"
                        ) =>
                {
                    v.trim()
                }
                _ => return Err("invalid modifier"),
            };
            return resolve(kind, v).map_or_else(|| Condition::parse(kind, v), Ok);
        }
        let mut inner = value
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .ok_or("invalid logic list")?
            .trim();
        let mut items = Vec::new();
        loop {
            inner = inner.strip_prefix('(').ok_or("missing child")?;
            let mut level = 0;
            let mut escaped = false;
            let mut class = false;
            let end = inner
                .find(|c| {
                    if escaped {
                        escaped = false;
                        return false;
                    }
                    match c {
                        '\\' => escaped = true,
                        '[' => class = true,
                        ']' => class = false,
                        '(' if !class => level += 1,
                        ')' if !class => {
                            if level == 0 {
                                return true;
                            }
                            level -= 1
                        }
                        _ => {}
                    }
                    false
                })
                .ok_or("unbalanced child")?;
            items.push(self.term(&inner[..end], depth + 1, left, resolve)?);
            inner = inner[end + 1..].trim();
            if inner.is_empty() {
                break;
            }
            inner = inner.strip_prefix(',').ok_or("missing separator")?.trim();
        }
        match kind {
            "NOT" if items.len() == 1 => Ok(Condition::Not(Box::new(items.remove(0)))),
            "AND" | "OR" if items.len() >= 2 => Ok(Condition::Logic {
                all: kind == "AND",
                items,
            }),
            _ => Err("invalid logic arity"),
        }
    }
}
// A shared rule set only compiles once, but each reference can scan every
// entry. Bound the worst-case work per routing decision before publishing.
#[derive(Default)]
struct MatchBudget {
    checks: usize,
    regexes: usize,
}
impl MatchBudget {
    fn charge(&mut self, condition: &Condition) -> Result<(), &'static str> {
        self.checks += 1;
        if self.checks > 262_144 {
            return Err("expanded rule limit");
        }
        match condition {
            Condition::Regex(_) => {
                self.regexes += 1;
                if self.regexes > 128 {
                    return Err("expanded domain regex limit");
                }
            }
            Condition::Logic { items, .. } => self.children(items)?,
            Condition::Provider(items) => self.children(items)?,
            Condition::Not(item) => self.charge(item)?,
            _ => {}
        }
        Ok(())
    }
    fn children(&mut self, children: &[Condition]) -> Result<(), &'static str> {
        children.iter().try_for_each(|item| self.charge(item))
    }
}
enum Condition {
    Regex(regex::Regex),
    Logic {
        all: bool,
        items: Vec<Condition>,
    },
    Not(Box<Condition>),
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
    fn unresolved(&self) -> bool {
        match self {
            Self::MissingData | Self::Process => true,
            Self::Logic { items, .. } => items.iter().any(Self::unresolved),
            Self::Not(c) => c.unresolved(),
            _ => false,
        }
    }
    // Unknown must survive negation. A decisive sibling can still settle AND or OR.
    fn evaluate(
        &self,
        net: Network,
        src: SocketAddr,
        dst: SocketAddr,
        domain: Option<&str>,
    ) -> Option<bool> {
        let eval = |c: &Self| c.evaluate(net, src, dst, domain);
        match self {
            Self::Not(c) => eval(c).map(|v| !v),
            Self::Logic { all, items } => Self::combine(*all, items, eval),
            Self::Provider(items) => Self::combine(false, items, eval),
            Self::MissingData | Self::Process => None,
            _ if domain.is_none() && self.needs_domain() => None,
            _ => Some(self.matches(net, src, dst, domain)),
        }
    }
    fn combine(all: bool, items: &[Self], eval: impl Fn(&Self) -> Option<bool>) -> Option<bool> {
        let mut result = Some(all);
        for item in items {
            match eval(item) {
                Some(value) if value != all => return Some(value),
                None => result = None,
                _ => {}
            }
        }
        result
    }
    fn needs_domain(&self) -> bool {
        match self {
            Self::Logic { items, .. } => items.iter().any(Self::needs_domain),
            Self::Not(c) => c.needs_domain(),
            Self::Regex(_)
            | Self::GeoSite(_)
            | Self::Domain(_)
            | Self::Suffix(_)
            | Self::Keyword(_)
            | Self::Subdomain(_) => true,
            Self::Provider(items) => items.iter().any(Self::needs_domain),
            _ => false,
        }
    }
    fn provider_item(
        budget: &mut Budget,
        behavior: &str,
        line: &str,
    ) -> Result<Self, &'static str> {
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
            "classical" => match budget.expression(line, &|_, _| None)? {
                c if c.unresolved() => Err("unsupported classical rule"),
                other => Ok(other),
            },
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
            Self::Regex(r) => domain.is_some_and(|d| r.is_match(d)),
            Self::Not(_) | Self::Logic { .. } => {
                self.evaluate(net, src, dst, domain).unwrap_or(false)
            }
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
        let mut budget = Budget::default();
        let mut sets = HashMap::new();
        for (name, behavior, items) in providers.entries(profile)? {
            let entries = items
                .iter()
                .map(|v| Condition::provider_item(&mut budget, &behavior, v.trim()))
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
        let mut work = MatchBudget::default();
        for (index, item) in rules.iter().enumerate() {
            let error = |reason: &str| format!("subscription rule {}: {reason}", index + 1);
            let text = item.as_str().ok_or_else(|| error("expected rule string"))?;
            let (body, target) = text
                .rsplit_once(',')
                .ok_or_else(|| error("missing target"))?;
            let (body, target) = if target.trim() == "no-resolve" {
                let (rule, target) = body
                    .rsplit_once(',')
                    .ok_or_else(|| error("missing target"))?;
                if !matches!(
                    rule.split(',').next().unwrap().trim(),
                    "IP-CIDR"
                        | "IP-CIDR6"
                        | "SRC-IP-CIDR"
                        | "SRC-IP-CIDR6"
                        | "GEOIP"
                        | "IP-ASN"
                        | "RULE-SET"
                ) {
                    return Err(error("invalid modifier"));
                }
                (rule, target)
            } else {
                (body, target)
            };
            let target = target.trim();
            let condition = match body.trim() {
                "MATCH" | "FINAL" => Condition::Always,
                other => budget
                    .expression(other, &|kind, v| match kind {
                        "GEOIP" => geo.ip(v).map(Condition::GeoIp),
                        "GEOSITE" => geo.site(v).map(Condition::GeoSite),
                        "RULE-SET" => sets.get(v).cloned().map(Condition::Provider),
                        _ => None,
                    })
                    .map_err(error)?,
            };
            work.charge(&condition).map_err(error)?;
            if condition.unresolved() {
                compiled.unresolved += 1;
            }
            let action = targets
                .get(target)
                .ok_or_else(|| error("unknown subscription target"))?;
            compiled.needs_domain |= condition.needs_domain();
            // Unevaluable conditions (missing geo data, process names, unknown
            // expressions) keep their original action but never match. Routing
            // skips them, reports `unresolved`, disables DIRECT fallthrough for
            // the rest of the list, and falls back to the local default when no
            // later rule decides.
            compiled.entries.push((condition, action.clone()));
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
        match self.route_with_direct(network, source, destination, domain) {
            // A DIRECT rule reached after an unevaluable condition is not a
            // trustworthy direct decision. The effective remote action stays
            // closed; callers fall back to their explicit local default.
            RouteDecision::Matched(Action::Direct, false) => Some(&Action::Reject),
            RouteDecision::Matched(action, _) => Some(action),
            RouteDecision::Unmatched | RouteDecision::Unresolved => None,
        }
    }
    /// `Matched` returns the action and whether DIRECT may still be honoured.
    /// That flag also gates DIRECT members when expanding the selected group.
    pub fn route_with_direct(
        &self,
        network: Network,
        source: SocketAddr,
        destination: SocketAddr,
        domain: Option<&str>,
    ) -> RouteDecision<'_> {
        let domain = domain.and_then(normalize);
        let mut unknown = false;
        for (c, a) in &self.entries {
            let decision = if matches!(
                c,
                Condition::Logic { .. }
                    | Condition::Not(_)
                    | Condition::Provider(_)
                    | Condition::Regex(_)
                    | Condition::MissingData
                    | Condition::Process
            ) {
                c.evaluate(network, source, destination, domain.as_deref())
            } else {
                Some(c.matches(network, source, destination, domain.as_deref()))
            };
            match decision {
                Some(true) => return RouteDecision::Matched(a, !unknown),
                Some(false) => {}
                None => unknown = true,
            }
        }
        if unknown {
            RouteDecision::Unresolved
        } else {
            RouteDecision::Unmatched
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn compile(text: &str) -> Result<RemoteRules, String> {
        let profile = Profile::parse(text.as_bytes()).unwrap();
        RemoteRules::compile(&profile, &["node".into()], &["group".into()])
    }
    fn with_provider(rules: &[&str], body: &str) -> Result<RemoteRules, String> {
        let text = format!(
            "rule-providers:\n  local: {{type: http, behavior: classical, url: https://example.org/list, format: text}}\nrules: {}",
            serde_json::to_string(rules).unwrap()
        );
        let profile = Profile::parse(text.as_bytes()).unwrap();
        let providers = serde_json::from_value(serde_json::json!({"local":body})).unwrap();
        RemoteRules::compile_with(&profile, &[], &[], &providers)
    }
    #[test]
    fn provider_unknown_survives_negation() {
        let rules = with_provider(
            &["NOT,((RULE-SET,local)),DIRECT", "MATCH,DIRECT"],
            r"AND,((NETWORK,TCP),(DOMAIN-REGEX,^foo[0-9]{1,3}.test$))",
        )
        .unwrap();
        let a = "192.0.2.1:80".parse().unwrap();
        assert!(rules.needs_domain());
        assert_eq!(
            rules.route_with_direct(Network::Tcp, a, a, None),
            RouteDecision::Matched(&Action::Direct, false)
        );
        assert_eq!(rules.route(Network::Udp, a, a, None), Some(&Action::Direct));
        assert_eq!(
            rules.route(Network::Tcp, a, a, Some("other.test")),
            Some(&Action::Direct)
        );
    }
    #[test]
    fn expanded_provider_work_is_bounded() {
        let repeated = vec!["NOT,((RULE-SET,local)),DIRECT"; 129];
        assert!(with_provider(&repeated, "DOMAIN-REGEX,example").is_err());
        let body = "DOMAIN,example.org\n".repeat(4096);
        assert!(with_provider(&repeated, &body).is_err());
    }
    #[test]
    fn regex_without_domain_cannot_fall_through_to_direct() {
        let rules = compile("rules: ['DOMAIN-REGEX,private,REJECT','MATCH,DIRECT']").unwrap();
        let a = "192.0.2.1:80".parse().unwrap();
        assert_eq!(
            rules.route_with_direct(Network::Tcp, a, a, None),
            RouteDecision::Matched(&Action::Direct, false)
        );
    }
    #[test]
    fn wildcard_matches_whole_normalized_domain() {
        let rules =
            compile("rules: ['DOMAIN-WILDCARD,Api?*.EXAMPLE.org,node','MATCH,DIRECT']").unwrap();
        assert!(rules.needs_domain());
        let addr = "192.0.2.1:443".parse().unwrap();
        let route = |domain| rules.route(Network::Tcp, addr, addr, domain);
        for name in ["api1.example.org", "API2.a.Example.org."] {
            assert_eq!(route(Some(name)), Some(&Action::Node("node".into())));
        }
        for name in [
            "api.example.org",
            "xapi1.example.org",
            "api1.example.org.net",
            "api1.examplexorg",
        ] {
            assert_eq!(route(Some(name)), Some(&Action::Direct));
        }
        assert_eq!(route(None), Some(&Action::Reject));
        let rules = with_provider(
            &["NOT,((RULE-SET,local)),DIRECT", "MATCH,REJECT"],
            "DOMAIN-WILDCARD,*.example.org",
        )
        .unwrap();
        assert_eq!(
            rules.route_with_direct(Network::Tcp, addr, addr, None),
            RouteDecision::Matched(&Action::Reject, false)
        );
    }
    #[test]
    fn wildcard_shares_regex_limits() {
        let mut rules = vec!["DOMAIN-REGEX,foo,DIRECT"; 127];
        rules.push("DOMAIN-WILDCARD,*.example.org,DIRECT");
        assert!(with_provider(&rules, "DOMAIN,example.org").is_ok());
        rules.push("DOMAIN-WILDCARD,*,DIRECT");
        assert!(with_provider(&rules, "DOMAIN,example.org").is_err());
        let refs = vec!["RULE-SET,local,DIRECT"; 129];
        assert!(with_provider(&refs, "DOMAIN-WILDCARD,*.example.org").is_err());
        for pattern in ["", "example.org,invalid", &"a".repeat(1025)] {
            assert!(compile(&format!("rules: ['DOMAIN-WILDCARD,{pattern},DIRECT']")).is_err());
        }
    }
    #[test]
    fn nested_rules() {
        let r=compile(r#"rules: ['AND,((OR,((NETWORK,TCP),(DST-PORT,53))),(NOT,((DOMAIN-REGEX,^(foo|bar)[0-9]{1,3}\.test$)))),DIRECT','MATCH,REJECT']"#).unwrap();
        let a = "192.0.2.1:80".parse().unwrap();
        assert!(r.needs_domain());
        for (domain, expect) in [
            (Some("foo22.test"), Action::Reject),
            (Some("safe.test"), Action::Direct),
            (None, Action::Reject),
        ] {
            assert_eq!(r.route(Network::Tcp, a, a, domain), Some(&expect));
        }
        for term in ["PROCESS-NAME,foo", "RULE-SET,missing", "GEOIP,missing"] {
            let r = compile(&format!("rules: ['NOT,(({term})),DIRECT','MATCH,DIRECT']")).unwrap();
            assert_eq!(r.route(Network::Tcp, a, a, None), Some(&Action::Reject));
        }
    }
    #[test]
    fn logic_limits() {
        for rule in [
            "NOT,((DOMAIN,a),(DOMAIN,b))",
            "AND,((DOMAIN,a))",
            "DOMAIN-REGEX,[",
            "OR,((NETWORK,TCP),(NETWORK,UDP)",
        ] {
            assert!(compile(&format!("rules: ['{rule},DIRECT']")).is_err())
        }
        let wide = vec!["(NETWORK,TCP)"; 128].join(",");
        assert!(compile(&format!("rules: ['OR,({wide}),DIRECT']")).is_err());
        let many = vec!["'DOMAIN-REGEX,foo,DIRECT'"; 129].join(",");
        assert!(compile(&format!("rules: [{many}]")).is_err());
        let mut expr = "NETWORK,TCP".to_owned();
        for _ in 0..9 {
            expr = format!("NOT,(({expr}))");
        }
        assert!(compile(&format!("rules: ['{expr},DIRECT']")).is_err());
    }
    #[test]
    fn missing_data_blocks_fallthrough() {
        let rules=compile("rules:\n - PROCESS-NAME,foo,REJECT\n - DOMAIN,ok.test,node\n - RULE-SET,unavailable,group\n - GEOIP,CN,DIRECT,no-resolve\n - MATCH,DIRECT").unwrap();
        assert_eq!(rules.unresolved(), 3);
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
        assert_eq!(
            decide("early.test"),
            RouteDecision::Matched(&Action::Direct, true)
        );
        assert_eq!(
            decide("group.test"),
            RouteDecision::Matched(&Action::Group("group".into()), false)
        );
        assert_eq!(
            decide("other.test"),
            RouteDecision::Matched(&Action::Direct, false)
        );
        let rules = compile("rules: ['PROCESS-NAME,secret,DIRECT']").unwrap();
        assert_eq!(rules.route(Network::Udp, addr, addr, None), None);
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
