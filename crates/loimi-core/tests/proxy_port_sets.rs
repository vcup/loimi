use loimi_core::Config;
use loimi_core::proxy::policy::{Action, Network, Policy};
use std::fs;

fn check_ports(config: &Config, suffix: &str) {
    let proxy = config.proxy.as_ref().unwrap();
    assert_eq!(proxy.rules[0].domain_suffix.as_deref(), Some(suffix));
    let policy = Policy::compile(&proxy.rules, &proxy.default, &[], &[]).unwrap();
    for port in 79..=91 {
        let expected = match port {
            80..=81 | 83..=85 | 89..=90 => Action::Direct,
            _ => Action::Reject,
        };
        let actions = policy.route(
            Network::Tcp,
            "192.0.2.2:5000".parse().unwrap(),
            ([192, 0, 2, 3], port).into(),
            Some(suffix),
        );
        assert_eq!(actions, [expected], "port {port}");
        for (src, dst) in [
            ("192.0.2.9:5000", "192.0.2.3"),
            ("192.0.2.2:5000", "192.0.2.128"),
            ("[2001:db8::1]:5000", "2001:db8::2"),
            ("[2001:db8::2]:5000", "2001:db8:1::3"),
        ] {
            let target = std::net::SocketAddr::new(dst.parse().unwrap(), port);
            assert_eq!(
                policy.route(Network::Tcp, src.parse().unwrap(), target, Some(suffix)),
                [Action::Reject]
            );
        }
    }
}

#[test]
fn included_port_exclusions_survive_domain_edit_and_kdl_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.kdl");
    fs::write(&path, r#"schema 1
management { listen "127.0.0.1:8000"; token "01234567890123456789012345678901"; }
dns { upstream "192.0.2.1:53"; }
lan { enabled #true; interface "lan0"; address "192.168.1.1/24"; pool-start "192.168.1.5"; pool-end "192.168.1.50"; lease-path "/tmp/test.leases"; }
proxy { include "rules.kdl"; default "reject"; }
"#).unwrap();
    fs::write(
        dir.path().join("rules.kdl"),
        r#"rule {
    network "tcp"
    port "80-90"
    exclude-port "82"
    exclude-port "86-88"
    exclude-source "192.0.2.9"
    exclude-source "2001:db8::1"
    exclude-destination "192.0.2.128/25"
    exclude-destination "2001:db8:1::/48"
    domain-suffix "old.example"
    action "direct"
}
"#,
    )
    .unwrap();

    let mut config = Config::load(path).unwrap();
    check_ports(&config, "old.example");
    config.proxy.as_mut().unwrap().rules[0].domain_suffix = Some("new.example".into());
    check_ports(&config, "new.example");
    let saved = config.to_kdl().unwrap();
    let restored = Config::parse(&saved).unwrap();
    check_ports(&restored, "new.example");
    assert_eq!(restored, config);
}
