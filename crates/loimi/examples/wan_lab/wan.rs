//! Lab-only dual-stack policy routing for dedicated network namespaces.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const ERR: &str = "isolated WAN route unavailable";
fn execute(family: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = Command::new("/usr/bin/ip")
        .env_clear()
        .args([family, "-j", "-N"])
        .args(args)
        .output()
        .map_err(|_| ERR)?;
    if !o.status.success() {
        return Err("ip operation failed".into());
    }
    Ok(o.stdout)
}
fn store(path: &Path, value: &Value) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_added_extension("tmp");
    // Callers hold the private state directory lock. A regular temporary
    // file can survive a crash before rename; its contents were not committed.
    match fs::symlink_metadata(&tmp) {
        Ok(meta) if meta.is_file() => fs::remove_file(&tmp).map_err(|_| ERR)?,
        Ok(_) => return Err(ERR.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(ERR.into()),
    }
    let mut f = fs::File::create_new(&tmp).map_err(|_| ERR)?;
    f.write_all(value.to_string().as_bytes())
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&tmp, path))
        .and_then(|_| fs::File::open(path.parent().unwrap())?.sync_all())
        .map_err(|_| ERR.into())
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteRequest {
    op: String,
    #[serde(default)]
    instance: u8,
    interfaces: Vec<String>,
    #[serde(default)]
    gateways: Vec<Option<std::net::IpAddr>>,
    policy: Value,
    confirm: Option<Value>,
}

pub fn route(input: Value, dir: &Path) -> Result<Value, String> {
    let args: RouteRequest = serde_json::from_value(input).map_err(|_| ERR)?;
    let priority = 24100 + 2 * u64::from(args.instance);
    let table = priority.to_string();
    let ns = fs::read_link("/proc/self/ns/net").map_err(|_| ERR)?;
    if ns == fs::read_link("/proc/1/ns/net").map_err(|_| ERR)? {
        return Err("initial namespace refused".into());
    }
    let clear =
        args.policy == json!({"op":"clear"}) || args.policy == json!({"op":"clear","family":6});
    if !args.policy.is_object()
        || (!clear && args.policy["links"].as_array().map(Vec::len) != Some(args.interfaces.len()))
        || clear && !args.interfaces.is_empty()
    {
        return Err(ERR.into());
    }
    let links: Vec<Value> =
        serde_json::from_slice(&execute("-4", &["-d", "link", "show"])?).map_err(|_| ERR)?;
    let mut identities = Vec::new();
    let mut used = std::collections::HashSet::new();
    for name in &args.interfaces {
        if !used.insert(name)
            || name == "lo"
            || name.len() > 15
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(ERR.into());
        }
        let link = links
            .iter()
            .find(|l| l["ifname"] == *name)
            .ok_or("interface missing")?;
        identities.push(
            json!({"name":name,"index":link["ifindex"].as_u64().ok_or(ERR)?,"flags":link["flags"]}),
        );
    }
    let decision = if clear {
        json!({"clear":true})
    } else {
        crate::policy::run(args.policy.clone(), dir)?
    };
    if !args.gateways.is_empty() && args.gateways.len() != args.interfaces.len() {
        return Err(ERR.into());
    }
    let gateway = decision["slot"]
        .as_u64()
        .and_then(|slot| args.gateways.get(slot as usize))
        .copied()
        .flatten();
    if let Some(gw) = gateway {
        let target = args.policy["target"]
            .as_str()
            .ok_or(ERR)?
            .parse::<std::net::IpAddr>()
            .map_err(|_| ERR)?;
        if gw.is_ipv4() != target.is_ipv4()
            || gw.is_multicast()
            || gw.is_loopback()
            || gw.is_unspecified()
        {
            return Err("invalid gateway".into());
        }
    }
    let family = if args.policy["family"] == 6
        || args.policy["target"]
            .as_str()
            .is_some_and(|s| s.contains(':'))
    {
        "-6"
    } else {
        "-4"
    };
    let current_rules: Vec<Value> =
        serde_json::from_slice(&execute(family, &["rule", "show"])?).map_err(|_| ERR)?;
    if !clear {
        let addr = |v: &Value| v.as_str().and_then(|s| s.parse::<std::net::IpAddr>().ok());
        let src = addr(&args.policy["source"]).ok_or(ERR)?;
        let dst = addr(&args.policy["target"]).ok_or(ERR)?;
        if current_rules.iter().any(|rule| {
            rule["priority"]
                .as_u64()
                .is_some_and(|p| p != priority && p != priority + 1)
                && addr(&rule["src"]) == Some(src)
                && addr(&rule["dst"]) == Some(dst)
        }) {
            return Err("source and destination already bound".into());
        }
    }
    let current_routes: Vec<Value> =
        serde_json::from_slice(&execute(family, &["route", "show", "table", "all"])?)
            .map_err(|_| ERR)?;
    let current_rules: Vec<_> = current_rules
        .into_iter()
        .filter(|v| {
            v["priority"]
                .as_u64()
                .is_some_and(|p| p == priority || p == priority + 1)
                || v["table"] == table
                || v["table"] == priority
        })
        .collect();
    let current_routes: Vec<_> = current_routes
        .into_iter()
        .filter(|v| v["table"] == table || v["table"] == priority)
        .collect();
    let preview = json!({"namespace":ns,"current_rules":current_rules,"current_routes":current_routes,"interfaces":identities,"gateways":args.gateways,"policy":args.policy,"decision":decision,"priority":priority,"guard":priority+1});
    match args.op.as_str() {
        "preview" if args.confirm.is_none() => Ok(preview),
        "apply" if args.confirm.as_ref() == Some(&preview) => apply(
            args.policy,
            dir,
            Some(&args.interfaces),
            gateway,
            args.instance,
            Some(decision),
        ),
        _ => Err("preview required or observation changed".into()),
    }
}
pub fn run(input: Value, dir: &Path) -> Result<Value, String> {
    apply(input, dir, None, None, 0, None)
}
fn apply(
    input: Value,
    dir: &Path,
    interfaces: Option<&[String]>,
    gateway: Option<std::net::IpAddr>,
    instance: u8,
    confirmed: Option<Value>,
) -> Result<Value, String> {
    let priority = 24100 + 2 * u64::from(instance);
    let table = priority.to_string();
    let interface = |slot: u64| {
        interfaces.map_or_else(
            || format!("wan{slot}"),
            |names| names[slot as usize].clone(),
        )
    };
    let ipv6 = input == json!({"op":"clear","family":6})
        || input["target"]
            .as_str()
            .is_some_and(|s| s.parse::<std::net::Ipv6Addr>().is_ok());
    let ip = |args: &[&str]| execute(if ipv6 { "-6" } else { "-4" }, args);
    let list = |args: &[&str]| -> Result<Vec<Value>, String> {
        serde_json::from_slice(&ip(args)?).map_err(|_| ERR.into())
    };
    let ns = fs::read_link("/proc/self/ns/net").map_err(|_| ERR)?;
    if ns == fs::read_link("/proc/1/ns/net").map_err(|_| "namespace reference unavailable")? {
        return Err("initial namespace refused".into());
    }
    if interfaces.is_none() {
        let fd = std::env::var("LOIMI_WAN_ROUTER_FD")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .ok_or("lab launcher required")?;
        let init = fs::read("/proc/1/cmdline").map_err(|_| ERR)?;
        if !init.ends_with(b"/wan_isolation.py\0--init\0")
            || fs::read_link(format!("/proc/2/fd/{fd}")).map_err(|_| ERR)? != ns
        {
            return Err("lab namespace mismatch".into());
        }
    }
    let links = list(&["-d", "link", "show"])?;
    if interfaces.is_none()
        && links
            .iter()
            .any(|d| d["ifname"] != "lo" && d["linkinfo"]["info_kind"] != "veth")
    {
        return Err("non-virtual interface".into());
    }
    let mut rules = list(&["rule", "show"])?;
    rules.retain(|r| {
        r["priority"]
            .as_u64()
            .is_some_and(|p| p == priority || p == priority + 1)
            || r["table"] == table
            || r["table"] == priority
    });
    let mut routes = list(&["route", "show", "table", "all"])?;
    routes.retain(|r| r["table"] == table || r["table"] == priority);
    let state = if instance > 0 {
        dir.join(format!(
            "wan{}-route-{instance}.json",
            if ipv6 { 6 } else { 4 }
        ))
    } else {
        dir.join(if ipv6 {
            "wan6-route.json"
        } else {
            "wan-route.json"
        })
    };
    let mut current = json!({"namespace":ns,"rules":rules,"routes":routes});
    let rule = |op: &str, src: &str, dst: &str| {
        ip(&[
            "rule", op, "priority", &table, "from", src, "to", dst, "table", &table,
        ])
    };
    let guard = |op: &str, src: &str, dst: &str| {
        ip(&[
            "rule",
            op,
            "priority",
            &(priority + 1).to_string(),
            "from",
            src,
            "to",
            dst,
            "unreachable",
        ])
    };
    let pending = state.with_extension("pending");
    if pending.try_exists().map_err(|_| ERR)? {
        let intent: Value =
            serde_json::from_slice(&fs::read(&pending).map_err(|_| ERR)?).map_err(|_| ERR)?;
        if intent["before"] != current {
            let verified = &intent["verified"];
            if verified["namespace"] == current["namespace"]
                && verified["routes"] == current["routes"]
                && verified["rules"] == current["rules"]
            {
                store(&state, verified)?;
            } else if intent["before"]["namespace"] == current["namespace"]
                && verified["namespace"] == current["namespace"]
                && intent["before"]["rules"] == json!([])
                && intent["before"]["routes"] == json!([])
                && rules == [verified["rules"][1].clone()]
                && (routes.is_empty() || verified["routes"] == current["routes"])
            {
                // An interrupted first install can leave the guard and route,
                // but no lookup rule. Undo only this exact journaled prefix.
                let dst = verified["target"].as_str().ok_or(ERR)?;
                let src = verified["source"].as_str().ok_or(ERR)?;
                if !routes.is_empty() {
                    ip(&["route", "del", dst, "table", &table])?;
                    routes.clear();
                }
                guard("del", src, dst)?;
                rules.clear();
                current = intent["before"].clone();
            } else {
                return Err("interrupted operation requires review".into());
            }
        }
        fs::remove_file(&pending).map_err(|_| ERR)?;
    }
    let clear = input == json!({"op":"clear"}) || input == json!({"op":"clear","family":6});
    let managed = match fs::read(&state) {
        Ok(bytes) => {
            let saved: Value = serde_json::from_slice(&bytes).map_err(|_| ERR)?;
            let clearing = saved["clearing"] == true;
            let partial = clearing
                && clear
                && (rules == [saved["rules"][1].clone()]
                    || (rules.is_empty() && routes.is_empty()));
            if clearing && !clear {
                return Err("resume clear first".into());
            }
            if saved["namespace"] != current["namespace"]
                || (!partial && saved["rules"] != current["rules"])
                || (!routes.is_empty() && saved["routes"] != current["routes"])
            {
                return Err("route ownership changed".into());
            }
            Some(saved)
        }
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                && routes.is_empty()
                && rules.is_empty() =>
        {
            None
        }
        _ => return Err("route table busy".into()),
    };
    if clear {
        if let Some(mut s) = managed {
            s["clearing"] = json!(true);
            store(&state, &s)?;
            let src = s["source"].as_str().ok_or(ERR)?;
            let dst = s["target"].as_str().ok_or(ERR)?;
            if rules.len() == 2 {
                rule("del", src, dst)?;
            }
            if !routes.is_empty() {
                ip(&["route", "del", dst, "table", &table])?;
            }
            if !rules.is_empty() {
                guard("del", src, dst)?;
            }
            fs::remove_file(&state)
                .and_then(|_| fs::File::open(dir)?.sync_all())
                .map_err(|_| ERR)?;
        }
        return Ok(json!({"cleared":true}));
    }
    let src = input["source"]
        .as_str()
        .ok_or(ERR)?
        .parse::<std::net::IpAddr>()
        .map_err(|_| ERR)?
        .to_string();
    let dst = input["target"]
        .as_str()
        .ok_or(ERR)?
        .parse::<std::net::IpAddr>()
        .map_err(|_| ERR)?
        .to_string();
    if managed
        .as_ref()
        .is_some_and(|s| s["source"] != src || s["target"] != dst)
    {
        return Err("clear previous policy first".into());
    }
    let decision = match confirmed {
        Some(decision) => decision,
        None => crate::policy::run(input, dir)?,
    };
    let expected_rules = [
        json!({"priority":priority,"src":src,"dst":dst,"table":&table}),
        json!({"priority":priority+1,"src":src,"dst":dst,"action":"7"}),
    ];
    let mut route = json!({"dst":dst,"table":&table,"flags":[]});
    if ipv6 {
        route["metric"] = json!(1024);
        route["pref"] = json!("medium");
    }
    if let Some(slot) = decision["slot"].as_u64() {
        route["dev"] = json!(interface(slot));
        if let Some(gw) = gateway {
            route["gateway"] = json!(gw);
        } else if !ipv6 {
            route["scope"] = json!("253");
        }
    } else {
        route["type"] = json!("7");
        if ipv6 {
            route["dev"] = json!("lo");
        }
    }
    let unchanged = managed.is_some()
        && rules == expected_rules
        && routes.as_slice() == std::slice::from_ref(&route);
    let saved =
        json!({"source":src,"target":dst,"namespace":ns,"rules":expected_rules,"routes":[route]});
    // Persist the intended kernel snapshot before issuing the first command.
    let intent = json!({"before":current,"verified":saved});
    if let Some(slot) = decision["slot"].as_u64() {
        let dev = interface(slot);
        if !links.iter().any(|l| {
            l["ifname"] == dev
                && l["flags"].as_array().is_some_and(|flags| {
                    ["UP", "LOWER_UP"]
                        .iter()
                        .all(|f| flags.iter().any(|v| v == *f))
                })
        }) {
            return Err("selected link down".into());
        }
        if unchanged {
            return Ok(decision);
        }
        store(&pending, &intent)?;
        if managed.is_none() {
            guard("add", &src, &dst)?;
        }
        if let Some(gw) = gateway {
            ip(&[
                "route",
                "replace",
                &dst,
                "via",
                &gw.to_string(),
                "dev",
                &dev,
                "table",
                &table,
            ])?;
        } else {
            ip(&["route", "replace", &dst, "dev", &dev, "table", &table])?;
        }
    } else {
        if unchanged {
            return Ok(decision);
        }
        store(&pending, &intent)?;
        if managed.is_none() {
            guard("add", &src, &dst)?;
        }
        ip(&["route", "replace", "unreachable", &dst, "table", &table])?;
    }
    if managed.is_none() {
        rule("add", &src, &dst)?;
    }
    let rules: Vec<_> = list(&["rule", "show"])?
        .into_iter()
        .filter(|r| {
            r["priority"]
                .as_u64()
                .is_some_and(|p| p == priority || p == priority + 1)
                || r["table"] == table
                || r["table"] == priority
        })
        .collect();
    let routes: Vec<_> = list(&["route", "show", "table", "all"])?
        .into_iter()
        .filter(|r| r["table"] == table || r["table"] == priority)
        .collect();
    if rules != expected_rules || routes != [route] {
        return Err("route verification failed".into());
    }
    store(&state, &saved)?;
    fs::remove_file(pending).map_err(|_| ERR)?;
    Ok(decision)
}

#[test]
fn atomic_state_write_recovers_abandoned_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wan-route.pending");
    let tmp = path.with_added_extension("tmp");
    fs::write(&tmp, b"interrupted").unwrap();
    let value = json!({"new": true});
    store(&path, &value).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
        value
    );
    assert!(!tmp.exists());
    fs::create_dir(&tmp).unwrap();
    assert!(store(&path, &json!(null)).is_err());
    assert!(tmp.is_dir());
}
