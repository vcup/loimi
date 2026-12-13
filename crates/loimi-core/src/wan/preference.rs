//! As with weighted defaults, callers serialize network writers.
use super::{Config, Error, Ip, Linux, error, gateway, weighted_plan};
use std::net::Ipv4Addr;

#[derive(Debug)]
pub(super) struct Preferences(Vec<Policy>);

#[derive(Debug)]
struct Policy {
    index: usize,
    table: String,
    priority: String,
    guard: String,
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    kind: &'static str,
    spec: String,
    display: String,
    owned: bool,
}

impl Entry {
    fn change(&mut self, ip: &mut impl Ip, add: bool) -> Result<(), Error> {
        if self.owned != add {
            let mut args = vec!["-4", self.kind, if add { "add" } else { "del" }];
            args.extend(self.spec.split_ascii_whitespace());
            ip.run(&args)?;
            self.owned = add;
        }
        Ok(())
    }
}

impl Preferences {
    pub(super) fn new(config: &Config, slots: &[usize]) -> Result<Self, Error> {
        if slots.len() != config.uplinks.len() || slots.windows(2).any(|p| p[0] >= p[1]) {
            return Err(error("invalid WAN preference slot mapping"));
        }
        let mut policies = Vec::new();
        for (index, link) in config.uplinks.iter().enumerate() {
            if link.prefer_clients.is_empty() {
                continue;
            }
            let invalid = || error("client preference requires LAN interface and IPv4 prefix");
            let lan = config.lan.interface.as_deref().ok_or_else(invalid)?;
            let (addr, len) = config
                .lan
                .address
                .as_deref()
                .and_then(|s| s.split_once('/'))
                .ok_or_else(invalid)?;
            let addr = addr.parse::<Ipv4Addr>().map_err(|_| invalid())?;
            let len = len.parse::<u8>().map_err(|_| invalid())?;
            if !(1..=31).contains(&len) {
                return Err(invalid());
            }
            let network = Ipv4Addr::from(u32::from(addr) & (u32::MAX << (32 - len)));
            let plan = weighted_plan(&link.wan)?;
            let slot = slots[index];
            if slot >= 32766 - 21000 {
                return Err(error("WAN preference priority must precede the main table"));
            }
            let table = (41000 + slot).to_string();
            let priority = (21000 + slot).to_string();
            let dev = &plan.interface;
            let default = match gateway(&plan) {
                Some(gw) => format!("default via {gw} dev {dev} table {table} proto 196 onlink"),
                None => format!("default dev {dev} table {table} proto 196 scope 253"),
            };
            let mut entries = vec![
                Entry {
                    kind: "route",
                    spec: format!("throw {network}/{len} table {table} proto 196"),
                    display: format!("9 {network}/{len} table {table} proto 196"),
                    owned: false,
                },
                Entry {
                    kind: "route",
                    spec: default.clone(),
                    display: default,
                    owned: false,
                },
            ];
            // Consult main for internal and VPN prefixes before using the
            // preferred default. Withdraw the preference before its guard.
            let guard = 20999 - slot;
            for client in &link.prefer_clients {
                entries.push(Entry {
                    kind: "rule",
                    spec: format!("priority {guard} from {client}/32 iif {lan} lookup 254 suppress_prefixlength 0"),
                    display: format!("{guard}: from {client} iif {lan} lookup 254 suppress_prefixlength 0"),
                    owned: false,
                });
                entries.push(Entry {
                    kind: "rule",
                    spec: format!("priority {priority} from {client}/32 iif {lan} lookup {table}"),
                    display: format!("{priority}: from {client} iif {lan} lookup {table}"),
                    owned: false,
                });
            }
            policies.push(Policy {
                index,
                table,
                priority,
                guard: guard.to_string(),
                entries,
            });
        }
        let mut prefs = Self(policies);
        prefs.check(&mut Linux, false)?;
        Ok(prefs)
    }

    fn check(&mut self, ip: &mut impl Ip, withdrawing: bool) -> Result<(), Error> {
        if self.0.is_empty() {
            return Ok(());
        }
        let rules = ip.run(&["-4", "-N", "rule", "show"])?;
        let routes = ip.run(&["-4", "-N", "route", "show", "table", "all"])?;
        for policy in &mut self.0 {
            let mut seen = vec![false; policy.entries.len()];
            for line in String::from_utf8_lossy(&rules)
                .lines()
                .chain(String::from_utf8_lossy(&routes).lines())
            {
                let words: Vec<_> = line
                    .split_ascii_whitespace()
                    .filter(|s| !matches!(*s, "linkdown" | "[detached]"))
                    .collect();
                if !words.first().is_some_and(|s| {
                    s.strip_suffix(':')
                        .is_some_and(|n| n == policy.priority || n == policy.guard)
                }) && !words
                    .windows(2)
                    .any(|w| matches!(w[0], "table" | "lookup") && w[1] == policy.table)
                {
                    continue;
                }
                let display = words.join(" ");
                let Some(i) = policy
                    .entries
                    .iter()
                    .position(|e| e.owned && e.display == display)
                else {
                    // A foreign entry blocks publication, not cleanup of exact matches.
                    if withdrawing {
                        continue;
                    }
                    return Err(error(format!("WAN preference conflict: {line}")));
                };
                if seen[i] {
                    if withdrawing {
                        continue;
                    }
                    return Err(error("duplicate WAN preference entry"));
                }
                seen[i] = true;
            }
            for (entry, present) in policy.entries.iter_mut().zip(seen) {
                entry.owned = present;
            }
        }
        Ok(())
    }

    pub(super) fn reconcile(&mut self, selected: &[usize]) -> Result<(), Error> {
        self.apply(&mut Linux, selected)
    }

    fn apply(&mut self, ip: &mut impl Ip, selected: &[usize]) -> Result<(), Error> {
        self.check(ip, selected.is_empty())?;
        for policy in &mut self.0 {
            if !selected.contains(&policy.index) {
                for entry in policy.entries.iter_mut().rev() {
                    entry.change(ip, false)?;
                }
            }
        }
        for policy in &mut self.0 {
            if selected.contains(&policy.index) {
                for entry in &mut policy.entries {
                    entry.change(ip, true)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn cleanup(&mut self) -> Result<(), Error> {
        self.reconcile(&[])
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        rules: String,
        writes: Vec<String>,
    }
    impl Ip for Fake {
        fn run(&mut self, args: &[&str]) -> Result<Vec<u8>, Error> {
            if args[1] == "-N" {
                return Ok(if args[2] == "rule" {
                    self.rules.as_bytes().to_vec()
                } else {
                    vec![]
                });
            }
            self.writes.push(args.join(" "));
            Ok(vec![])
        }
    }
    #[test]
    fn preference_checks_ownership_and_withdraws_only_once() {
        let rule = "21000: from 10.0.0.2 iif lan lookup 41000";
        let mut prefs = Preferences(vec![Policy {
            index: 0,
            priority: "21000".into(),
            guard: "20999".into(),
            table: "41000".into(),
            entries: vec![Entry {
                kind: "rule",
                spec: "priority 21000 from 10.0.0.2/32 iif lan lookup 41000".into(),
                display: rule.into(),
                owned: false,
            }],
        }]);
        let mut ip = Fake {
            rules: rule.into(),
            ..Default::default()
        };
        assert!(prefs.apply(&mut ip, &[0]).is_err());
        assert!(ip.writes.is_empty());
        ip.rules = "20999: from all lookup 254".into();
        assert!(prefs.apply(&mut ip, &[0]).is_err());
        assert!(ip.writes.is_empty());
        ip.rules.clear();
        prefs.apply(&mut ip, &[0]).unwrap();
        ip.rules = rule.into();
        prefs.apply(&mut ip, &[0]).unwrap();
        assert_eq!(ip.writes.len(), 1);
        ip.rules = rule.replace("21000", "21001");
        assert!(prefs.apply(&mut ip, &[0]).is_err());
        ip.rules.push_str(&format!("\n{rule}"));
        prefs.apply(&mut ip, &[]).unwrap();
        ip.rules.clear();
        prefs.apply(&mut ip, &[]).unwrap();
        assert_eq!(ip.writes.len(), 2);
        assert_eq!(ip.writes[1], ip.writes[0].replace("add", "del"));
    }
}
