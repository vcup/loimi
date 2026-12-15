use loimi_core::{Config, config::TcxOrder};
const BASE: &str = r#"schema 1
management { listen "127.0.0.1:8787"; token "0123456789abcdef0123456789abcdef"; }
dns { upstream "1.1.1.1:53"; upstream "8.8.8.8:53"; }
"#;
#[test]
fn proxy_order_is_independent() {
    let config = |wan: &str, proxy: &str| {
        Config::parse(&format!(
            r#"{BASE}lan {{
enabled #true
interface "lan0"
address "10.14.0.1/24"
pool-start "10.14.0.100"
pool-end "10.14.0.110"
lease-path "/tmp/leases.toml"
dns-upstream "10.13.0.200:53"
tcx-order {wan}
}}
proxy {{ default reject; tcx-order {proxy}; }}"#
        ))
    };
    for (lan, proxy) in [(TcxOrder::First, "last"), (TcxOrder::Last, "first")] {
        let wan = if lan == TcxOrder::First {
            "first"
        } else {
            "last"
        };
        let cfg = config(wan, proxy).unwrap();
        assert_eq!(cfg.lan.tcx_order, lan);
        assert_ne!(cfg.proxy.as_ref().unwrap().tcx_order, lan);
        assert_eq!(Config::parse(&cfg.to_kdl().unwrap()).unwrap(), cfg);
    }
    assert!(config("last", "middle").is_err());
}
#[test]
fn roundtrip() {
    let mut c = Config::parse(BASE).unwrap();
    assert_eq!(c.lan.tcx_order, TcxOrder::Last);
    c = Config::parse(&format!("{BASE}lan {{ tcx-order first; }}")).unwrap();
    assert_eq!(c.lan.tcx_order, TcxOrder::First);
    c.management.token.push_str("\"\\");
    let text = c.to_kdl().unwrap();
    let back = Config::parse(&text).unwrap();
    assert_eq!(c, back);
    assert_eq!(back.to_kdl().unwrap(), text);
    assert!(Config::kdl_reference().contains("management/token Secret"));
}
#[test]
fn strict() {
    for bad in [
        "schema 1",
        "lan { enabled true; }",
        "lan { enabled #true extra; }",
        "lan { enabled #true x=1; }",
        "lan { tcx-order middle; }",
        "(x)lan {}",
        "lan { unknown 1; }",
        "lan { offer-seconds -1; }",
        "lan { enabled #true; enabled #false; }",
        "lan { secret { ",
    ] {
        let e = Config::parse(&format!("{BASE}{bad}")).unwrap_err();
        assert!(e.message().contains("line"), "{e}");
        assert!(!e.message().contains("0123456789abcdef"));
    }
    assert!(Config::parse("version = 1").is_err());
}
