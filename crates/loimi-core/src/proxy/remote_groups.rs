//! Subscription-local proxy groups. No remote probes or provider loads.
use super::{policy::Action, profile::Profile, transport::Node};
use serde_yaml_ng::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
#[derive(PartialEq)]
enum Kind {
    Select,
    Fallback,
    UrlTest,
    Balance,
    Consistent,
}
struct Group {
    kind: Kind,
    disable_udp: bool,
    members: Vec<String>,
    explicit: usize,
    expanded: usize,
    cursor: AtomicUsize,
    tolerance: Duration,
    stable: std::sync::Mutex<[Option<String>; 6]>,
}
pub struct RemoteGroups {
    nodes: HashSet<String>,
    groups: BTreeMap<String, Group>,
}
fn special(name: &str) -> bool {
    matches!(name, "DIRECT" | "REJECT")
}
impl RemoteGroups {
    pub fn compile(profile: &Profile, nodes: &[Node]) -> Result<Self, String> {
        Self::build(profile, nodes.iter().map(|n| n.name.as_str()))
    }
    fn build<'a>(profile: &Profile, nodes: impl Iterator<Item = &'a str>) -> Result<Self, String> {
        let mut out = Self {
            nodes: HashSet::new(),
            groups: BTreeMap::new(),
        };
        let mut budget = 16usize << 20;
        let ordered = nodes.collect::<Vec<_>>();
        for &node in &ordered {
            if special(node) || node.trim().is_empty() || !out.nodes.insert(node.to_owned()) {
                return Err("ambiguous subscription node".into());
            }
        }
        let provided = profile
            .2
            .values()
            .flatten()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        if provided.iter().any(|name| !out.nodes.contains(*name)) {
            return Err("missing provider node".into());
        }
        let Some(groups) = profile.section("proxy-groups") else {
            return Ok(out);
        };
        let groups = groups.as_sequence().ok_or("invalid proxy-groups")?;
        if groups.len() > 1024 {
            return Err("too many subscription groups".into());
        }
        for (index, row) in groups.iter().enumerate() {
            let bad = || format!("invalid subscription group {}", index + 1);
            let name = row.get("name").and_then(Value::as_str).ok_or_else(bad)?;
            if name.trim().is_empty() || out.contains(name) {
                return Err(bad());
            }
            let kind = match row.get("type").and_then(Value::as_str) {
                Some("select") => Kind::Select,
                Some("fallback") => Kind::Fallback,
                Some("load-balance") => match row.get("strategy") {
                    None => Kind::Balance,
                    Some(v) => match v.as_str() {
                        Some("round-robin") => Kind::Balance,
                        Some("consistent-hashing") => Kind::Consistent,
                        _ => return Err(bad()),
                    },
                },
                Some("url-test") => Kind::UrlTest,
                _ => return Err(bad()),
            };
            let expand = match row.get("include-all-proxies") {
                None => false,
                Some(v) => v.as_bool().ok_or_else(bad)?,
            };
            let all = match row.get("include-all-providers") {
                None => false,
                Some(v) => v.as_bool().ok_or_else(bad)?,
            };
            let mut sources = Vec::new();
            let mut selected = HashSet::new();
            if let Some(names) = row.get("use") {
                for value in names.as_sequence().ok_or_else(bad)? {
                    let source = value.as_str().ok_or_else(bad)?;
                    if selected.insert(source) {
                        sources.push(profile.2.get(source).ok_or_else(bad)?);
                    }
                }
            }
            if all {
                for (source, names) in &profile.2 {
                    if selected.insert(source.as_str()) {
                        sources.push(names);
                    }
                }
            }
            let values = match row.get("proxies") {
                None if expand || !sources.is_empty() => &[][..],
                Some(v) => v.as_sequence().ok_or_else(bad)?.as_slice(),
                None => return Err(bad()),
            };
            if values.len() > 2048 {
                return Err(bad());
            }
            let mut seen = HashSet::new();
            let mut members = Vec::new();
            for v in values {
                let s = v.as_str().ok_or_else(bad)?;
                if seen.insert(s) {
                    members.push(s.to_owned());
                }
            }
            let mut expanded = 0;
            if expand || !sources.is_empty() {
                let filters = |key: &str| -> Result<_, String> {
                    let Some(value) = row.get(key) else {
                        return Ok(None);
                    };
                    let expr = value.as_str().ok_or_else(bad)?;
                    if expr.is_empty() {
                        return Ok(None);
                    }
                    if expr.len() > 4096 {
                        return Err(bad());
                    }
                    regex::RegexSetBuilder::new(expr.split('`'))
                        .size_limit(1 << 20)
                        .build()
                        .map(Some)
                        .map_err(|_| bad())
                };
                let include = filters("filter")?;
                let exclude = filters("exclude-filter")?;
                let explicit = ordered
                    .iter()
                    .copied()
                    .filter(|s| expand && !provided.contains(*s));
                for s in explicit.chain(sources.into_iter().flatten().map(String::as_str)) {
                    if include.as_ref().is_none_or(|re| re.is_match(s))
                        && !exclude.as_ref().is_some_and(|re| re.is_match(s))
                    {
                        expanded += 1;
                        if seen.insert(s) {
                            members.push(s.to_owned());
                        }
                    }
                }
            }
            if members.is_empty() || members.len() > 2048 {
                return Err(bad());
            }
            for member in &members {
                budget = budget
                    .checked_sub(member.len() + size_of::<String>())
                    .ok_or_else(bad)?;
            }
            out.groups.insert(
                name.to_owned(),
                Group {
                    tolerance: match row.get("tolerance") {
                        Some(v) if kind == Kind::UrlTest => Duration::from_millis(
                            v.as_u64()
                                .filter(|&n| n <= u16::MAX as u64)
                                .ok_or_else(bad)?,
                        ),
                        _ => Duration::ZERO,
                    },
                    stable: Default::default(),
                    kind,
                    disable_udp: match row.get("disable-udp") {
                        None => false,
                        Some(v) => v.as_bool().ok_or_else(bad)?,
                    },
                    members,
                    explicit: values.len(),
                    expanded,
                    cursor: AtomicUsize::new(0),
                },
            );
        }
        let mut depths = HashMap::new();
        for name in out.groups.keys() {
            out.depth(name, &mut depths, 0)?;
        }
        Ok(out)
    }
    // Zero marks an active DFS frame. Memoized heights also bound shared DAG tails.
    fn depth<'a>(
        &'a self,
        name: &'a str,
        depths: &mut HashMap<&'a str, usize>,
        level: usize,
    ) -> Result<usize, String> {
        let Some(group) = self.groups.get(name) else {
            return if self.contains(name) {
                Ok(0)
            } else {
                Err("missing subscription group member".into())
            };
        };
        if level >= 32 {
            return Err("subscription group nesting limit".into());
        }
        if let Some(&height) = depths.get(name) {
            return if height == 0 {
                Err("subscription group cycle".into())
            } else {
                Ok(height)
            };
        }
        depths.insert(name, 0);
        let mut height = 1;
        for member in &group.members {
            height = height.max(1 + self.depth(member, depths, level + 1)?)
        }
        if height > 32 {
            return Err("subscription group nesting limit".into());
        }
        depths.insert(name, height);
        Ok(height)
    }
    pub fn contains(&self, name: &str) -> bool {
        special(name) || self.nodes.contains(name) || self.groups.contains_key(name)
    }
    pub fn names(&self) -> Vec<String> {
        self.groups.keys().cloned().collect()
    }
    pub fn len(&self) -> usize {
        self.groups.len()
    }
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
    /// Filtered expansion candidates are counted before deduplication.
    pub(super) fn expansion(&self, name: &str) -> Option<serde_json::Value> {
        let g = self.groups.get(name)?;
        let kind = match g.members.first()?.as_str() {
            "DIRECT" => "direct",
            "REJECT" => "reject",
            s if self.groups.contains_key(s) => "group",
            _ => "node",
        };
        Some(serde_json::json!({
            "explicit":g.explicit,"expanded":g.expanded,
            "duplicates":g.explicit+g.expanded-g.members.len(),
            "members":g.members.len(),"default_kind":kind
        }))
    }
    pub(super) fn choices(&self) -> impl Iterator<Item = (&str, &[String], &str)> {
        self.groups
            .iter()
            .filter(|(_, g)| g.kind == Kind::Select)
            .map(|(k, g)| {
                (
                    k.as_str(),
                    g.members.as_slice(),
                    g.members[g.cursor.load(Ordering::Relaxed)].as_str(),
                )
            })
    }
    pub fn select(&self, name: &str, member: &str) -> Result<(), String> {
        let (g, i) = self
            .groups
            .get(name)
            .filter(|g| g.kind == Kind::Select)
            .and_then(|g| g.members.iter().position(|s| s == member).map(|i| (g, i)))
            .ok_or("invalid subscription group selection")?;
        g.cursor.store(i, Ordering::Relaxed);
        Ok(())
    }
    pub fn resolve(&self, name: &str) -> Vec<Action> {
        self.resolve_with(name, |_| None)
    }
    /// A url-test uses only latency measurements already supplied by its caller.
    pub fn resolve_with(
        &self,
        name: &str,
        latency: impl Fn(&str) -> Option<Duration>,
    ) -> Vec<Action> {
        self.resolve_for(
            name,
            super::policy::Network::Tcp,
            (([0; 4], 0).into(), ([0; 4], 0).into()),
            latency,
        )
    }
    pub(super) fn resolve_for(
        &self,
        name: &str,
        network: super::policy::Network,
        flow: (std::net::SocketAddr, std::net::SocketAddr),
        latency: impl Fn(&str) -> Option<Duration>,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        self.visit(
            name,
            network,
            flow,
            &latency,
            &mut HashSet::new(),
            &mut actions,
        );
        actions
    }
    fn visit<'a>(
        &'a self,
        name: &'a str,
        network: super::policy::Network,
        flow: (std::net::SocketAddr, std::net::SocketAddr),
        latency: &impl Fn(&str) -> Option<Duration>,
        seen: &mut HashSet<&'a str>,
        actions: &mut Vec<Action>,
    ) {
        if !seen.insert(name) {
            return;
        }
        let Some(g) = self.groups.get(name) else {
            actions.push(if name == "DIRECT" {
                Action::Direct
            } else if self.nodes.contains(name) {
                Action::Node(name.into())
            } else {
                Action::Reject
            });
            return;
        };
        if g.disable_udp && network == super::policy::Network::Udp {
            actions.push(Action::Reject);
            return;
        }
        if g.kind == Kind::Select {
            self.visit(
                &g.members[g.cursor.load(Ordering::Relaxed)],
                network,
                flow,
                latency,
                seen,
                actions,
            );
            return;
        }
        let offset = if g.kind == Kind::Consistent {
            super::stable::preferred(name, flow.0.ip(), flow.1.ip(), &g.members).unwrap_or_default()
        } else if g.kind == Kind::Balance {
            g.cursor.fetch_add(1, Ordering::Relaxed) % g.members.len()
        } else {
            0
        };
        let start = actions.len();
        for child in g.members[offset..].iter().chain(&g.members[..offset]) {
            self.visit(child, network, flow, latency, seen, actions);
            if matches!(actions.last(), Some(Action::Reject | Action::Direct)) {
                break;
            }
        }
        if g.kind == Kind::UrlTest {
            let end = actions.len()
                - usize::from(matches!(
                    actions.last(),
                    Some(Action::Reject | Action::Direct)
                ));
            let mut ranked: Vec<_> = actions
                .drain(start..end)
                .map(|a| {
                    let delay = match &a {
                        Action::Node(n) => latency(n),
                        _ => None,
                    };
                    (a, delay)
                })
                .collect();
            ranked.sort_by_key(|(_, delay)| delay.unwrap_or(Duration::MAX));
            if !g.tolerance.is_zero()
                && let Some((_, Some(best))) = ranked.first()
            {
                let bound = best.saturating_add(g.tolerance);
                let mut stable = g.stable.lock().unwrap();
                let last = &mut stable[super::policy::lane(network, flow.1)];
                if let Some(i) = ranked.iter().position(|(a, d)| {
                    matches!(a, Action::Node(n) if Some(n)==last.as_ref())
                        && d.is_some_and(|v| v <= bound)
                }) {
                    ranked[..=i].rotate_right(1);
                } else if let Action::Node(n) = &ranked[0].0 {
                    *last = Some(n.clone());
                }
            }
            actions.splice(start..start, ranked.into_iter().map(|(a, _)| a));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn compile(groups: &str) -> Result<RemoteGroups, String> {
        let profile = Profile::parse(format!("proxies: []\nproxy-groups:\n{groups}").as_bytes())?;
        RemoteGroups::build(&profile, ["a", "b"].into_iter())
    }
    #[test]
    fn expansion_preserves_nested_defaults() {
        let groups=compile("- {name: outer, type: select, proxies: [inner, inner, b], include-all-proxies: true}\n- {name: inner, type: select, proxies: [b, a]}\n- {name: filtered, type: select, include-all-proxies: true, filter: ^b}\n- {name: deny, type: select, proxies: [REJECT]}\n- {name: plain, type: select, proxies: [DIRECT]}").unwrap();
        let summary = groups.expansion("outer").unwrap();
        assert_eq!(
            summary,
            serde_json::json!({"explicit":3,"expanded":2,"duplicates":2,"members":3,"default_kind":"group"})
        );
        assert_eq!(groups.groups["outer"].members, ["inner", "b", "a"]);
        assert_eq!(groups.expansion("filtered").unwrap()["expanded"], 1);
        for (group, kind) in [("inner", "node"), ("deny", "reject"), ("plain", "direct")] {
            assert_eq!(groups.expansion(group).unwrap()["default_kind"], kind);
        }
        assert_eq!(groups.resolve("outer"), [Action::Node("b".into())]);
        groups.select("inner", "a").unwrap();
        assert_eq!(groups.resolve("outer"), [Action::Node("a".into())]);
        groups.select("outer", "b").unwrap();
        assert_eq!(groups.resolve("outer"), [Action::Node("b".into())]);
        assert_eq!(groups.expansion("outer").unwrap(), summary);
    }
    #[test]
    fn tolerance() {
        use super::super::policy::Network::{Tcp, Udp};
        let g =
            compile("- {name: x, type: url-test, tolerance: 10, proxies: [a,b,DIRECT]}").unwrap();
        let src = ([127, 0, 0, 1], 1234).into();
        let choose = |net, addr, a: u64, b: u64| {
            g.resolve_for("x", net, (src, addr), |n| {
                Some(Duration::from_millis(if n == "a" { a } else { b }))
            })
        };
        let a = Action::Node("a".into());
        let b = Action::Node("b".into());
        for (net, port) in [(Tcp, 80), (Udp, 80), (Udp, 53)] {
            for dst in [([127, 0, 0, 1], port).into(), ([0u16; 8], port).into()] {
                assert_eq!(choose(net, dst, 11, 10)[0], b);
                assert_eq!(
                    choose(net, dst, 10, 20),
                    [b.clone(), a.clone(), Action::Direct]
                );
                assert_eq!(choose(net, dst, 10, 21)[0], a);
            }
        }
        assert_eq!(
            g.resolve_with("x", |n| (n == "b").then_some(Duration::ZERO))[0],
            b
        );
        for v in ["-1", "65536", "true", "1.5"] {
            assert!(
                compile(&format!(
                    "- {{name: x, type: url-test, tolerance: {v}, proxies: [a]}}"
                ))
                .is_err()
            );
        }
    }
    #[test]
    fn nested_udp_limit() {
        use super::super::policy::Network::Udp;
        let g=compile("- {name: inner, type: select, disable-udp: true, proxies: [a,DIRECT]}\n- {name: outer, type: fallback, proxies: [inner,b]}").unwrap();
        assert_eq!(
            g.resolve("outer"),
            vec![Action::Node("a".into()), Action::Node("b".into())]
        );
        assert_eq!(
            g.resolve_for(
                "outer",
                Udp,
                (([0; 4], 0).into(), ([0; 4], 0).into()),
                |_| None
            ),
            vec![Action::Reject]
        );
        g.select("inner", "DIRECT").unwrap();
        assert_eq!(
            g.resolve_for(
                "outer",
                Udp,
                (([0; 4], 0).into(), ([0; 4], 0).into()),
                |_| None
            ),
            vec![Action::Reject]
        );
        assert_eq!(g.resolve("outer"), vec![Action::Direct]);
        assert!(compile("- {name: x, type: select, disable-udp: 1, proxies: [a]}").is_err());
    }
    #[test]
    fn nested() {
        let g=compile("- {name: choose, type: select, proxies: [pool, DIRECT, REJECT]}\n- {name: pool, type: fallback, proxies: [balance, a, REJECT, DIRECT]}\n- {name: balance, type: load-balance, proxies: [a,b]}\n- {name: speed, type: url-test, proxies: [a,b]}").unwrap();
        let a = Action::Node("a".into());
        let b = Action::Node("b".into());
        assert_eq!(g.resolve("choose"), [a.clone(), b.clone(), Action::Reject]);
        assert_eq!(g.resolve("choose"), [b.clone(), a.clone(), Action::Reject]);
        assert_eq!(
            g.resolve_with("speed", |s| (s == "b").then_some(Duration::ZERO)),
            [b, a]
        );
        assert!(g.select("choose", "a").is_err());
        g.select("choose", "DIRECT").unwrap();
        assert_eq!(g.resolve("choose"), [Action::Direct]);
        g.select("choose", "REJECT").unwrap();
        assert_eq!(g.resolve("choose"), [Action::Reject]);
        assert_eq!(g.resolve("unknown"), [Action::Reject]);
    }
    #[test]
    fn expand_and_refresh() {
        let profile = Profile::parse(b"proxies: []\nproxy-groups:\n- {name: all, type: select, proxies: [fixed,fixed], include-all-proxies: true, filter: '^hk`^jp', exclude-filter: slow}").unwrap();
        let build = |nodes: Vec<&str>| RemoteGroups::build(&profile, nodes.into_iter()).unwrap();
        let old = build(vec!["jp2", "hk1", "hk-slow", "us", "fixed"]);
        assert_eq!(old.choices().next().unwrap().1, ["fixed", "jp2", "hk1"]);
        old.select("all", "hk1").unwrap();
        let fresh = build(vec!["fixed", "hk3"]);
        assert_eq!(fresh.choices().next().unwrap().1, ["fixed", "hk3"]);
        assert!(fresh.select("all", "hk1").is_err());
        assert_eq!(old.resolve("all"), [Action::Node("hk1".into())]);
        let auto = compile("- {name: auto, type: fallback, include-all-proxies: true}").unwrap();
        assert_eq!(
            auto.resolve("auto"),
            [Action::Node("a".into()), Action::Node("b".into())]
        );
    }
    #[test]
    fn provider_members() {
        let mut profile = Profile::parse(br#"proxies: []
proxy-groups:
- {name: fixed, type: select, include-all-proxies: true}
- {name: subset, type: select, use: [z,z], exclude-filter: slow}
- {name: all, type: select, proxies: [base,hk], use: [z], include-all-providers: true, filter: 'hk|jp', exclude-filter: slow}
- {name: providers, type: select, include-all-providers: true}
"#).unwrap();
        profile.2.insert("a".into(), vec!["hk".into(), "us".into()]);
        profile
            .2
            .insert("z".into(), vec!["jp".into(), "jp-slow".into()]);
        let groups =
            RemoteGroups::build(&profile, ["base", "hk", "jp", "us", "jp-slow"].into_iter())
                .unwrap();
        assert_eq!(groups.groups["fixed"].members, ["base"]);
        assert_eq!(groups.groups["subset"].members, ["jp"]);
        assert_eq!(groups.groups["all"].members, ["base", "hk", "jp"]);
        assert_eq!(
            groups.groups["providers"].members,
            ["hk", "us", "jp", "jp-slow"]
        );
    }
    #[test]
    fn invalid() {
        for data in [
            "- {name: x, type: select, proxies: [a, secret]}",
            "- {name: a, type: select, proxies: [b]}",
            "- {name: x, type: select, proxies: [a, y]}\n- {name: y, type: fallback, proxies: [x]}",
            "- {name: x, type: select, proxies: []}",
            "- {name: x, type: select, include-all-proxies: true, filter: secret}",
            "- {name: x, type: select, include-all-proxies: true, filter: '[secret'}",
            "- {name: x, type: select, include-all-proxies: secret}",
            "- {name: x, type: select, proxies: [a], use: [secret]}",
        ] {
            assert!(!compile(data).err().unwrap().contains("secret"));
        }
    }
}
