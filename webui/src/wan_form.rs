//! Multi-WAN form conversion shared by browser builds and host tests.
use serde_json::{Value, json};

pub(crate) fn draft(mut row: Value) -> Value {
    row["wan"]["peer"] = json!(row["wan"]["peer"].as_str().unwrap_or_default());
    let probe = &mut row["probe"];
    probe["tcp"] = json!(probe["tcp"].as_str().unwrap_or_default());
    probe["failures"] = json!(
        probe["failures"]
            .as_u64()
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    row["priority"] = json!(row["priority"].to_string());
    row["weight"] = json!(
        row["weight"]
            .as_u64()
            .map(|w| w.to_string())
            .unwrap_or_default()
    );
    for key in ["dns_upstreams", "prefer_clients"] {
        row[key] = json!(
            row[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    row
}
pub(crate) fn prepare(mut rows: Vec<Value>) -> Result<Value, (usize, &'static str, &'static str)> {
    use std::{collections::HashSet, net::SocketAddr};
    let mut ids = HashSet::new();
    let mut interfaces = HashSet::new();
    let mut clients = HashSet::new();
    let weighted = rows
        .iter()
        .any(|row| !row["weight"].as_str().unwrap_or_default().trim().is_empty());
    for (index, row) in rows.iter_mut().enumerate() {
        let id = row["id"].as_str().unwrap_or_default();
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            || !ids.insert(id.to_owned())
        {
            return Err((
                index,
                "id",
                "线路标识须唯一，仅限字母、数字、下划线和连字符。",
            ));
        }
        let iface = row["wan"]["interface"].as_str().unwrap_or_default();
        if iface.is_empty()
            || iface.len() > 15
            || iface.contains(char::is_whitespace)
            || !interfaces.insert(iface.to_owned())
        {
            return Err((index, "interface", "接口不能为空或重复。"));
        }
        let priority = row["priority"]
            .as_str()
            .unwrap_or_default()
            .parse::<u32>()
            .map_err(|_| (index, "priority", "优先级须为 0 至 4294967295 的整数。"))?;
        row["priority"] = json!(priority);
        if weighted {
            let weight = row["weight"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|w| (1..=256).contains(w))
                .ok_or((
                    index,
                    "weight",
                    "请为每条线路填写 1 至 256 的整数权重，或全部留空以使用主备模式。",
                ))?;
            row["weight"] = json!(weight);
        } else {
            row.as_object_mut().unwrap().remove("weight");
        }
        let text = row["prefer_clients"].as_str().unwrap_or_default().trim();
        if text.is_empty() {
            row.as_object_mut().unwrap().remove("prefer_clients");
        } else {
            if !weighted {
                return Err((index, "clients", "指定首选客户端需要为每条线路填写权重。"));
            }
            let mut addresses = Vec::new();
            for item in text.split(',') {
                let ip = item.trim().parse::<std::net::Ipv4Addr>().map_err(|_| {
                    (
                        index,
                        "clients",
                        "客户端请填写内网 IPv4 地址，多个地址用逗号分隔。",
                    )
                })?;
                if !clients.insert(ip) {
                    return Err((
                        index,
                        "clients",
                        "客户端地址不能在同一线路或不同线路中重复。",
                    ));
                }
                addresses.push(ip);
            }
            row["prefer_clients"] = json!(addresses);
        }
        let tcp = row["probe"]["tcp"].as_str().unwrap_or_default().trim();
        let failures = row["probe"]["failures"].as_str().unwrap_or_default().trim();
        if tcp.is_empty() && failures.is_empty() {
            row.as_object_mut().unwrap().remove("probe");
        } else {
            let tcp = tcp
                .parse::<std::net::SocketAddrV4>()
                .ok()
                .filter(|addr| {
                    let ip = addr.ip();
                    addr.port() != 0 && !ip.is_loopback() && (1..224).contains(&ip.octets()[0])
                })
                .ok_or((
                    index,
                    "probe",
                    "探测目标须为非回环 IPv4 单播地址和非零端口。",
                ))?;
            let failures = failures
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=10).contains(n))
                .ok_or((index, "failures", "探测连续失败次数须为 1 至 10 的整数。"))?;
            row["probe"]["tcp"] = json!(tcp);
            row["probe"]["failures"] = json!(failures);
        }
        let dns = row
            .as_object_mut()
            .unwrap()
            .remove("dns_upstreams")
            .unwrap();
        let text = dns.as_str().unwrap().trim();
        if text.is_empty() {
            row.as_object_mut().unwrap().remove("dns_upstreams");
        } else {
            let mut servers = Vec::new();
            for item in text.split(',') {
                let addr = item
                    .trim()
                    .parse::<SocketAddr>()
                    .map_err(|_| (index, "dns", "DNS 请填写 IP:端口，多个地址用逗号分隔。"))?;
                if addr.port() == 0
                    || addr.ip().is_unspecified()
                    || addr.ip().is_multicast()
                    || servers.contains(&addr)
                {
                    return Err((index, "dns", "DNS 地址无效或重复。"));
                };
                servers.push(addr);
            }
            row["dns_upstreams"] = json!(servers);
        }
        let wan = &mut row["wan"];
        let peer = wan["peer"].as_str().unwrap_or_default().trim();
        if wan["mode"] != "pppoe" || peer.is_empty() {
            wan.as_object_mut().unwrap().remove("peer");
        } else {
            wan["peer"] = json!(peer);
        }
        if wan["mode"] != "static" {
            wan["address"] = Value::Null;
            wan["gateway"] = Value::Null;
        }
    }
    Ok(Value::Array(rows))
}

#[test]
fn peer_switch_and_clear() {
    let mut row = draft(json!({"id":"a","priority":1,"wan":{"mode":"dhcp","interface":"eth1"}}));
    row["wan"]["peer"] = json!(" private ");
    assert!(
        prepare(vec![row.clone()]).unwrap()[0]["wan"]
            .get("peer")
            .is_none()
    );
    row["wan"]["mode"] = json!("pppoe");
    assert_eq!(
        prepare(vec![row.clone()]).unwrap()[0]["wan"]["peer"],
        "private"
    );
    row["wan"]["peer"] = json!("");
    assert!(prepare(vec![row]).unwrap()[0]["wan"].get("peer").is_none());
}

#[test]
fn uplink_draft_roundtrip() {
    let original = json!({"id":"a","priority":1,"dns":"future","probe":{"tcp":"192.0.2.1:53","failures":2},"wan":{"mode":"pppoe","peer":"private","interface":"eth1","address":null,"gateway":null,"future":42}});
    let mut row = draft(original.clone());
    assert_eq!(prepare(vec![row.clone()]).unwrap(), json!([original]));
    assert!(prepare(vec![row.clone(), row.clone()]).is_err());
    for invalid in ["0", "257", "1.5"] {
        row["weight"] = json!(invalid);
        assert!(prepare(vec![row.clone()]).is_err());
    }
    row["weight"] = json!("256");
    let weighted = prepare(vec![row.clone()]).unwrap();
    assert_eq!(weighted[0]["weight"], 256);
    row = draft(weighted[0].clone());
    row["weight"] = json!("");
    assert_eq!(prepare(vec![row.clone()]).unwrap(), json!([original]));
    row["dns_upstreams"] = json!("192.0.2.1:0");
    assert!(prepare(vec![row.clone()]).is_err());
    row["dns_upstreams"] = json!("192.0.2.1:53");
    row["priority"] = json!("-1");
    assert!(prepare(vec![row]).is_err());
}

#[test]
fn preferred_clients_roundtrip_and_validation() {
    let original = json!({"id":"a","priority":1,"weight":2,"prefer_clients":["192.168.1.3","192.168.1.2"],"future":42,"wan":{"mode":"dhcp","interface":"eth1","address":null,"gateway":null}});
    let mut row = draft(original.clone());
    assert_eq!(row["prefer_clients"], "192.168.1.3, 192.168.1.2");
    assert_eq!(prepare(vec![row.clone()]).unwrap(), json!([original]));
    let mut other = row.clone();
    other["id"] = json!("b");
    other["wan"]["interface"] = json!("eth2");
    assert!(prepare(vec![row.clone(), other]).is_err());
    for invalid in [
        "::1",
        "192.168.1.256",
        "192.168.1.2,",
        "192.168.1.2, 192.168.1.2",
    ] {
        let mut bad = row.clone();
        bad["prefer_clients"] = json!(invalid);
        assert!(prepare(vec![bad]).is_err());
    }
    row["weight"] = json!("");
    assert!(prepare(vec![row.clone()]).is_err());
    row["prefer_clients"] = json!("");
    assert!(
        prepare(vec![row]).unwrap()[0]
            .get("prefer_clients")
            .is_none()
    );
}

#[test]
fn probe_edit_disable_and_validation() {
    let original = json!({"id":"a","priority":1,"future":42,"wan":{"mode":"dhcp","interface":"eth1","address":null,"gateway":null}});
    let mut row = draft(original.clone());
    assert_eq!(row["probe"], json!({"tcp":"","failures":""}));
    for tcp in [
        "",
        "[::1]:80",
        "0.1.2.3:80",
        "127.1.2.3:80",
        "224.0.0.1:80",
        "240.1.2.3:80",
        "192.0.2.1:0",
    ] {
        row["probe"] = json!({"tcp":tcp,"failures":"1"});
        assert!(prepare(vec![row.clone()]).unwrap_err().2.contains("探测"));
    }
    row["probe"]["tcp"] = json!("192.0.2.1:443");
    for n in ["", "0", "11", "1.5"] {
        row["probe"]["failures"] = json!(n);
        assert!(prepare(vec![row.clone()]).unwrap_err().2.contains("探测"));
    }
    for n in [1, 10] {
        row["probe"]["failures"] = json!(n.to_string());
        let saved = prepare(vec![row.clone()]).unwrap();
        assert_eq!(saved[0]["probe"]["failures"], n);
        assert_eq!(draft(saved[0].clone()), row);
    }
    row["probe"] = json!({"tcp":" ","failures":""});
    assert_eq!(prepare(vec![row]).unwrap(), json!([original]));
}
