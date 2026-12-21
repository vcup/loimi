//! Handwritten KDL exercises the public configuration interface.
use loimi_core::config::Config;

const BASE: &str = r#"
schema 1
management {
    listen "127.0.0.1:8787"
    token "0123456789abcdef0123456789abcdef\"\\test"
}
"#;

const DNS: &str = "dns { upstream \"1.1.1.1:53\"; }\n";

const LAN: &str = r#"
lan {
    enabled #true
    interface "lan0"
    address "10.42.0.1/24"
    pool-start "10.42.0.100"
    pool-end "10.42.0.200"
    lease-path "/var/lib/loimi/leases.toml"
    forwarding-state-path "/run/loimi/forwarding.toml"
    lease-seconds 3600
    offer-seconds 30
    quarantine-seconds 600
    dns-listen "10.42.0.1:53"
    dns-upstream "9.9.9.9:53"
    dns-upstream "1.1.1.1:53"
    dns-timeout-ms 1500
    masquerade #false
    tcx-order "first"
}
"#;

fn roundtrip(parts: &[&str]) -> Config {
    let config = Config::parse(&parts.concat()).unwrap();
    let encoded = config.to_kdl().unwrap();
    let new = Config::parse(&encoded).unwrap();
    assert_eq!(new, config);
    assert_eq!(new.to_kdl().unwrap(), encoded);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.kdl");
    std::fs::write(&path, encoded).unwrap();
    assert_eq!(Config::load(path).unwrap(), config);
    config
}

#[test]
fn defaults_and_escaped_token() {
    let c = roundtrip(&[BASE, DNS]);
    assert_eq!(
        c.management.token,
        r#"0123456789abcdef0123456789abcdef"\test"#
    );
    assert!(!c.lan.enabled);
    assert!(c.wan.is_none());
}

#[test]
fn network_dns_and_authoritative_records() {
    let c = roundtrip(&[
        BASE,
        r#"
network { state-path "/var/lib/loimi/site A/network-state.toml"; }
dns {
    upstream "9.9.9.9:53"
    upstream "[2606:4700:4700::1111]:53"
    cache-entries 8192
    timeout-ms 3000
    lease-domain "home.test"
    route "lab.test" {
        upstream "192.0.2.53:5353"
        upstream "192.0.2.54:5353"
    }
    zone "office.test" {
        client "10.42.0.0/24"
        allow-transfer "192.0.2.55"
        ttl 900
        serial 12
        record "printer.office.test" { type "A"; value "10.42.0.10"; }
        record "printer.office.test" { type "AAAA"; value "2001:db8::10"; }
    }
}
"#,
    ]);
    assert_eq!(c.dns.routes[0].upstreams[1].to_string(), "192.0.2.54:5353");
    assert_eq!(c.dns.zones[0].records[1].record_type, "AAAA");
    assert_eq!(c.dns.upstreams.len(), 2);
    assert_eq!(
        c.network.state_path.to_str().unwrap(),
        "/var/lib/loimi/site A/network-state.toml"
    );
}

#[test]
fn lan_and_static_wan() {
    let c = roundtrip(&[
        BASE,
        LAN,
        DNS,
        r#"
wan {
    interface "wan0"
    mode "static"
    address "192.0.2.2/24"
    gateway "192.0.2.1"
}
"#,
    ]);
    assert_eq!(c.lan.masquerade, Some(false));
    assert_eq!(c.lan.dns_upstreams.len(), 2);
    assert_eq!(c.wan.unwrap().gateway.unwrap().to_string(), "192.0.2.1");
}

#[test]
fn ordered_uplinks_with_probe_quota_and_maintenance() {
    let c = roundtrip(&[
        BASE,
        LAN,
        r#"
uplink "primary" {
    priority 10
    maintenance-line 7
    dns-upstream "1.1.1.1:53"
    probe { tcp "192.0.2.1:443"; failures 3; }
    quota { sim 5; outlet 2; group 8; interface "counter0"; }
    wan { interface "wan0"; mode "dhcp"; ipv6 #true; }
}
uplink "backup" {
    priority 20
    wan { interface "ppp0"; mode "pppoe"; device "eth2"; username "account@isp"; password "secret\"quote\\slash"; }
}
"#,
    ]);
    assert_eq!(c.uplinks[0].id, "primary");
    assert_eq!(c.uplinks[0].quota.as_ref().unwrap().group, 8);
    assert_eq!(c.uplinks[0].probe.unwrap().failures, 3);
    assert_eq!(c.uplinks[0].maintenance_line, Some(7));
    assert_eq!(c.uplinks[1].wan.device.as_deref(), Some("eth2"));
    assert_eq!(c.uplinks[1].wan.username.as_deref(), Some("account@isp"));
    assert_eq!(
        c.uplinks[1].wan.password.as_deref(),
        Some("secret\"quote\\slash")
    );
}
