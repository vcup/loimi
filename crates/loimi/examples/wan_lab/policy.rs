//! Pure offline evaluation. Link indices refer to stable caller-owned slots.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::IpAddr, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    source: IpAddr,
    target: IpAddr,
    class: String,
    flow: Flow,
    rules: Vec<Rule>,
    links: Vec<Link>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Flow {
    New { ticket: u64 },
    Existing { slot: usize, generation: u64 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    source: String,
    target: String,
    class: String,
    primary: Vec<usize>,
    fallback: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    weight: u16,
    generation: u64,
    ipv4: bool,
    ipv6: bool,
    allowed: bool,
    roaming: bool,
    allow_roaming: bool,
    remaining_bytes: u64,
}

const INVALID: &str = "invalid policy snapshot";

fn valid_class(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

// Require a canonical network address; never silently widen a host prefix.
fn network(cidr: &str, addr: IpAddr) -> Result<(bool, bool), String> {
    let (base, prefix) = cidr.split_once('/').ok_or(INVALID)?;
    let base = base.parse::<IpAddr>().map_err(|_| INVALID)?;
    let prefix = prefix.parse::<u32>().map_err(|_| INVALID)?;
    let bits = |ip| match ip {
        IpAddr::V4(v) => u128::from(u32::from(v)),
        IpAddr::V6(v) => u128::from(v),
    };
    let width: u32 = if base.is_ipv4() { 32 } else { 128 };
    let shift = width.checked_sub(prefix).ok_or(INVALID)?;
    let mask = u128::MAX.checked_shl(shift).unwrap_or(0);
    if bits(base) & !mask != 0 {
        return Err(INVALID.into());
    }
    Ok((
        base.is_ipv4(),
        base.is_ipv4() == addr.is_ipv4() && bits(addr) & mask == bits(base),
    ))
}

fn select(
    group: &[usize],
    links: &[Link],
    eligible: impl Fn(usize) -> bool,
    ticket: u64,
) -> Option<usize> {
    let candidates = group.iter().copied().filter(|&i| eligible(i));
    let total: u64 = candidates.clone().map(|i| u64::from(links[i].weight)).sum();
    let mut draw = ticket.checked_rem(total)?;
    for i in candidates {
        let weight = u64::from(links[i].weight);
        if draw < weight {
            return Some(i);
        }
        draw -= weight;
    }
    None
}

pub fn run(mut input: Value, dir: &Path) -> Result<Value, String> {
    // serde also accepts positional arrays for structs; insist on named fields.
    if !input.is_object()
        || ["rules", "links"].iter().any(|&key| {
            input[key]
                .as_array()
                .is_none_or(|a| a.iter().any(|v| !v.is_object()))
        })
        || input["flow"]
            .as_object()
            .is_none_or(|o| o.len() != 1 || o.values().any(|v| !v.is_object()))
    {
        return Err(INVALID.into());
    }
    if let Some(time) = input.as_object_mut().unwrap().remove("quota_at") {
        let at = time.as_i64().ok_or(INVALID)?;
        let links = input["links"].as_array_mut().unwrap();
        if links.len() > 4096 {
            return Err(INVALID.into());
        }
        let mut bindings = Vec::new();
        for link in links.iter_mut() {
            let fields = link.as_object_mut().unwrap();
            let binding = fields
                .remove("quota")
                .filter(Value::is_object)
                .ok_or(INVALID)?;
            if fields.contains_key("remaining_bytes") {
                return Err(INVALID.into());
            }
            bindings.push((
                serde_json::from_value(binding).map_err(|_| INVALID)?,
                link["generation"].as_u64().ok_or(INVALID)?,
            ));
        }
        let balances = loimi::quota::balances(dir, at, bindings.into_iter())?;
        for (link, balance) in links.iter_mut().zip(balances) {
            link["remaining_bytes"] = json!(balance)
        }
    }
    let Input {
        source,
        target,
        class,
        flow,
        rules,
        links,
    } = serde_json::from_value(input).map_err(|_| INVALID)?;
    if source.is_ipv4() != target.is_ipv4()
        || !valid_class(&class)
        || links.len() > 4096
        || links.iter().any(|l| l.weight == 0 || l.generation == 0)
    {
        return Err(INVALID.into());
    }
    let mut matched = None;
    for rule in rules {
        let (v4, src) = network(&rule.source, source)?;
        let (target_v4, dst) = network(&rule.target, target)?;
        let mut seen = std::collections::HashSet::new();
        if v4 != target_v4
            || !valid_class(&rule.class)
            || rule.primary.is_empty()
            || rule
                .primary
                .iter()
                .chain(&rule.fallback)
                .any(|&i| i >= links.len() || !seen.insert(i))
        {
            return Err(INVALID.into());
        }
        if matched.is_none() && src && dst && rule.class == class {
            matched = Some(rule)
        }
    }
    let Some(rule) = matched else {
        return Ok(json!({"decision":"deny","reason":"no_match"}));
    };
    let eligible = |i: usize| {
        let l = &links[i];
        l.allowed
            && (!l.roaming || l.allow_roaming)
            && l.remaining_bytes > 0
            && if source.is_ipv4() { l.ipv4 } else { l.ipv6 }
    };
    let selected = match flow {
        Flow::New { ticket } => select(&rule.primary, &links, eligible, ticket)
            .or_else(|| select(&rule.fallback, &links, eligible, ticket)),
        Flow::Existing { slot, generation } => {
            if !(rule.primary.contains(&slot) || rule.fallback.contains(&slot))
                || !eligible(slot)
                || links[slot].generation != generation
            {
                return Ok(json!({"decision":"deny","reason":"binding_invalid"}));
            }
            Some(slot)
        }
    };
    Ok(match selected {
        Some(slot) => {
            json!({"decision":"select","slot":slot,"fallback":rule.fallback.contains(&slot)})
        }
        None => json!({"decision":"deny","reason":"unavailable"}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Value {
        json!({"source":"192.168.1.9","target":"203.0.113.7","class":"backup","flow":{"new":{"ticket":1}},"rules":[{"source":"192.168.1.0/24","target":"0.0.0.0/0","class":"backup","primary":[0,1],"fallback":[2]}],"links":[{"weight":1,"generation":1,"ipv4":true,"ipv6":false,"allowed":true,"roaming":false,"allow_roaming":false,"remaining_bytes":1000},{"weight":3,"generation":1,"ipv4":true,"ipv6":false,"allowed":true,"roaming":false,"allow_roaming":false,"remaining_bytes":1000},{"weight":1,"generation":1,"ipv4":true,"ipv6":false,"allowed":true,"roaming":false,"allow_roaming":false,"remaining_bytes":1000}]})
    }
    fn eval(v: Value) -> Value {
        run(v, Path::new(".")).unwrap()
    }
    #[test]
    fn ledger_three_links() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let mut v = sample();
        let at = 1704067200i64;
        v["quota_at"] = json!(at);
        for (i, l) in v["links"].as_array_mut().unwrap().iter_mut().enumerate() {
            let id = i + 1;
            let group = if id < 3 { 1 } else { 2 };
            l.as_object_mut().unwrap().remove("remaining_bytes");
            l["quota"] = json!({"sim":id,"outlet":id,"group":group});
            for (scope, key) in [("sim", id), ("outlet", id), ("group", group)] {
                loimi::quota::run(json!({"op":"configure","scope":scope,"id":key,"day":1,"offset_minutes":0,"soft":50,"hard":100}),path).unwrap();
            }
            loimi::quota::run(json!({"op":"sample","sim":id,"outlet":id,"group":group,"at":at,"up":40,"down":10,"generation":1,"bits":32}),path).unwrap();
        }
        assert_eq!(run(v.clone(), path).unwrap()["slot"], 2);
        for t in [at - 1, at + 31 * 86400] {
            let mut bad = v.clone();
            bad["quota_at"] = json!(t);
            assert!(run(bad, path).is_err());
        }
        for field in ["sim", "group", "outlet"] {
            let mut bad = v.clone();
            bad["links"][0]["quota"][field] = json!(3);
            assert!(run(bad, path).is_err());
        }
        v["rules"][0]["fallback"] = json!([]);
        assert_eq!(run(v.clone(), path).unwrap()["decision"], "deny");
        v["links"][0]["remaining_bytes"] = json!(1);
        assert!(run(v, path).is_err());
    }
    #[test]
    fn weighted_and_filtered() {
        let mut v = sample();
        for (ticket, slot) in [0, 1, 1, 1, 0].into_iter().enumerate() {
            v["flow"]["new"]["ticket"] = json!(ticket);
            assert_eq!(eval(v.clone())["slot"], slot)
        }
        v["links"][0]["remaining_bytes"] = json!(0);
        v["links"][1]["roaming"] = json!(true);
        assert_eq!(
            eval(v.clone()),
            json!({"decision":"select","slot":2,"fallback":true})
        );
        v["links"][2]["allowed"] = json!(false);
        assert_eq!(eval(v)["reason"], "unavailable");
    }
    #[test]
    fn first_match_never_spills() {
        let mut v = sample();
        let mut first = v["rules"][0].clone();
        first["primary"] = json!([0]);
        first["fallback"] = json!([]);
        v["rules"][0]["primary"] = json!([1]);
        v["rules"].as_array_mut().unwrap().insert(0, first);
        v["links"][0]["ipv4"] = json!(false);
        assert_eq!(eval(v)["reason"], "unavailable");
    }
    #[test]
    fn pinned_or_denied() {
        let mut v = sample();
        v["flow"] = json!({"existing":{"slot":0,"generation":1}});
        assert_eq!(eval(v.clone())["slot"], 0);
        v["links"][0]["generation"] = json!(2);
        assert_eq!(eval(v)["reason"], "binding_invalid");
    }
    #[test]
    fn match_all_dimensions() {
        for (k, val) in [
            ("source", "192.168.2.1"),
            ("class", "other"),
            ("target", "198.51.100.1"),
        ] {
            let mut v = sample();
            v["rules"][0]["target"] = json!("203.0.113.0/24");
            v[k] = json!(val);
            assert_eq!(eval(v)["reason"], "no_match")
        }
        let mut v = sample();
        v["source"] = json!("2001:db8::1");
        v["target"] = json!("::1");
        v["rules"][0]["source"] = json!("2001:db8::/64");
        v["rules"][0]["target"] = json!("::/0");
        assert_eq!(eval(v.clone())["reason"], "unavailable");
        v["links"][1]["ipv6"] = json!(true);
        assert_eq!(eval(v)["slot"], 1);
    }
    #[test]
    fn invalid_snapshot_is_redacted() {
        for (key, val) in [
            ("private", json!("secret")),
            ("primary", json!([0, 0])),
            ("fallback", json!([4])),
            ("target", json!("192.0.2.1/24")),
        ] {
            let mut v = sample();
            v["rules"][0][key] = val;
            assert_eq!(run(v, Path::new(".")).unwrap_err(), INVALID)
        }
    }
}
