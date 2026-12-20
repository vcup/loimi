//! Observe externally managed DHCPv4. Kernel state cannot prove lease ownership.
use crate::Error;
use serde_json::{Value, json};
use std::{net::Ipv4Addr, process::Command};

fn query(args: &[&str]) -> Result<Vec<Value>, Error> {
    let output = Command::new("ip")
        .args(args)
        .output()
        .map_err(|e| Error::new("wan", format!("cannot execute ip: {e}")))?;
    if !output.status.success() {
        return Err(Error::new(
            "wan",
            format!("ip {} failed ({})", args.join(" "), output.status),
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| Error::new("wan", format!("invalid ip JSON: {e}")))
}

pub fn status(interface: &str) -> Result<Value, Error> {
    if interface.is_empty()
        || interface.len() >= libc::IFNAMSIZ
        || interface.starts_with('-')
        || !interface
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err(Error::new("wan", "invalid interface"));
    }
    let links = query(&["-j", "address", "show", "dev", interface])?;
    let routes = query(&[
        "-j", "-4", "route", "show", "table", "main", "exact", "default",
    ])?;
    observe(interface, &links, &routes)
}

fn unicast(value: &Value) -> Option<Ipv4Addr> {
    value
        .as_str()?
        .parse::<Ipv4Addr>()
        .ok()
        .filter(|ip| (1..224).contains(&ip.octets()[0]) && !ip.is_loopback() && !ip.is_link_local())
}

fn observe(interface: &str, links: &[Value], routes: &[Value]) -> Result<Value, Error> {
    let invalid = || Error::new("wan", "unexpected ip address response");
    let [link] = links else { return Err(invalid()) };
    if link["ifname"] != interface || link["ifindex"].as_u64().unwrap_or_default() == 0 {
        return Err(invalid());
    }
    let flags = link["flags"].as_array().ok_or_else(invalid)?;
    let up = flags.iter().any(|f| f == "UP");
    let carrier = flags.iter().any(|f| f == "LOWER_UP");
    let addresses: Vec<_> = link["addr_info"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .filter(|a| a["family"] == "inet")
        .collect();
    let lease = |a: &Value| {
        a["dynamic"] == true
            && a["scope"] == "global"
            && a["peer"].is_null()
            && a["deprecated"] != true
            && a["valid_life_time"] != 0
            && unicast(&a["local"]).is_some()
            && matches!(a["prefixlen"].as_u64(), Some(1..=32))
    };
    let route_matches = |r: &&Value, lease: &Value| {
        r["dst"] == "default"
            && r["dev"] == interface
            && r["protocol"] == "dhcp"
            && (r["type"].is_null() || r["type"] == "unicast")
            && r["nhid"].is_null()
            && r["nexthops"].is_null()
            && !r["flags"]
                .as_array()
                .is_some_and(|flags| flags.iter().any(|f| f == "linkdown" || f == "dead"))
            && (r["prefsrc"].is_null() || r["prefsrc"] == lease["local"])
            && r["gateway"] != lease["local"]
            && unicast(&r["gateway"]).is_some()
    };
    // Pick the dynamic lease address that a DHCP default actually references.
    // Other addresses and defaults on the link are external configuration.
    let lease = addresses.iter().copied().find(|a| lease(a));
    let mut own = None;
    if let Some(a) = lease {
        for (index, r) in routes.iter().enumerate() {
            if route_matches(&r, a) {
                own = Some(index);
                break;
            }
        }
    }
    let gateway = own.and_then(|index| unicast(&routes[index]["gateway"]));
    // Only the first matching route is our DHCP default; any additional
    // default (different identity or a duplicate) belongs to someone else.
    let foreign = routes.len() - usize::from(own.is_some());
    let reason = match () {
        _ if !up => "interface_down",
        _ if !carrier => "no_carrier",
        _ if addresses.is_empty() => "address_missing",
        _ if lease.is_none() => "address_conflict",
        _ if routes.is_empty() => "default_missing",
        _ if gateway.is_none() && foreign > 0 => "default_external",
        _ if gateway.is_none() => "default_missing",
        _ if foreign > 0 => "default_shared",
        _ => "configured",
    };
    Ok(json!({
    "schema_version":1,"mode":"dhcp","interface":interface,"ifindex":link["ifindex"],
    "admin_up":up,"carrier":carrier,"reason":reason,"reachability":null,
    "address":lease.map(|a| &a["local"]),"prefix_len":lease.map(|a| &a["prefixlen"]),"gateway":gateway,
    "foreign_defaults":foreign
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Value, Value) {
        (
            json!({"ifname":"wan0","ifindex":3,"flags":["UP","LOWER_UP"],"addr_info":[{"family":"inet","dynamic":true,"scope":"global","local":"192.0.2.2","prefixlen":24},{"family":"inet6"}]}),
            json!({"dst":"default","dev":"wan0","protocol":"dhcp","gateway":"192.0.2.1","prefsrc":"192.0.2.2"}),
        )
    }
    #[test]
    fn external_lease() {
        let (l, r) = fixture();
        let result = observe("wan0", &[l], &[r]).unwrap();
        assert_eq!(result["reason"], "configured");
        assert_eq!(result["address"], "192.0.2.2");
        assert_eq!(result["prefix_len"], 24);
    }
    #[test]
    fn tolerates_other_addresses_and_reports_lease() {
        let (mut l, r) = fixture();
        let check = |l: &Value| {
            observe("wan0", std::slice::from_ref(l), std::slice::from_ref(&r)).unwrap()["reason"]
                .clone()
        };
        assert!(observe("wan0", &[l.clone(), l.clone()], &[]).is_err());
        l["flags"] = json!([]);
        assert_eq!(check(&l), "interface_down");
        l["flags"] = json!(["UP"]);
        assert_eq!(check(&l), "no_carrier");
        l["flags"] = json!(["UP", "LOWER_UP"]);
        let a = l["addr_info"][0].clone();
        let mut extra = a.clone();
        extra["dynamic"] = json!(false);
        l["addr_info"] = json!([extra, a.clone()]);
        assert_eq!(check(&l), "configured");
        l["addr_info"] = json!([a.clone(), a.clone()]);
        assert_eq!(check(&l), "configured");
        l["addr_info"] = json!([a]);
        l["addr_info"][0]["dynamic"] = json!(false);
        assert_eq!(check(&l), "address_conflict");
        l["addr_info"] = json!([]);
        assert_eq!(check(&l), "address_missing");
    }
    #[test]
    fn finds_matching_default_among_foreign_routes() {
        let (l, r) = fixture();
        let check = |routes: &[Value]| {
            observe("wan0", std::slice::from_ref(&l), routes).unwrap()["reason"].clone()
        };
        assert_eq!(check(&[]), "default_missing");
        assert_eq!(check(&[r.clone(), r.clone()]), "default_shared");
        let foreign_route = |key, value| {
            let mut other = r.clone();
            other[key] = value;
            other
        };
        for (key, value) in [
            ("dev", json!("other")),
            ("protocol", json!("static")),
            ("prefsrc", json!("192.0.2.3")),
            ("gateway", Value::Null),
            ("nexthops", json!([])),
            ("flags", json!(["linkdown"])),
        ] {
            let other = foreign_route(key, value);
            assert_eq!(check(&[other.clone()]), "default_external", "{key}");
            assert_eq!(check(&[other, r.clone()]), "default_shared", "{key}");
        }
    }
}
