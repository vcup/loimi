use loimi_core::config::Config;

fn config(tls: &str) -> String {
    format!(
        r#"schema 1
management {{ listen "127.0.0.1:8080"; token "synthetic-token-0123456789abcdef0123456789"; }}
dns {{
    upstream "192.0.2.1:853"
    {tls}
}}"#
    )
}

#[test]
fn tls_round_trips_without_adding_upstreams() {
    let text = config(
        r#"tls { address "192.0.2.1:853"; server-name "dns.test"; ca-file "/ca.der"; }
    tls { address "[2001:db8::1]:853"; server-name "other.test"; }"#,
    );
    let parsed = Config::parse_kdl(&text).unwrap();
    assert_eq!(parsed.dns.upstreams, ["192.0.2.1:853".parse().unwrap()]);
    assert_eq!(parsed.dns.tls.len(), 2);
    assert_eq!(parsed.dns.tls[0].address, parsed.dns.upstreams[0]);
    assert_eq!(parsed.dns.tls[0].server_name, "dns.test");
    assert_eq!(parsed.dns.tls[0].ca_file, Some("/ca.der".into()));
    assert_eq!(parsed.dns.tls[1].ca_file, None);
    assert_eq!(
        Config::parse_kdl(&parsed.to_kdl().unwrap()).unwrap(),
        parsed
    );
}

#[test]
fn rejects_invalid_tls_settings() {
    for tls in [
        r#"tls { address "[2001:db8::1]:853"; server-name "dns.test"; }
           tls { address "[2001:db8:0::1]:853"; server-name "other.test"; }"#,
        r#"tls { address "192.0.2.1:0"; server-name "dns.test"; }"#,
        r#"tls { address "192.0.2.1:853"; server-name "bad..test"; }"#,
        r#"tls { address "192.0.2.1:853"; server-name "*.test"; }"#,
        r#"tls { address "192.0.2.1:853"; server-name "dns.test"; ca-file "relative.der"; }"#,
        r#"tls { address "192.0.2.1:853"; }"#,
        r#"tls { server-name "dns.test"; }"#,
    ] {
        assert!(Config::parse_kdl(&config(tls)).is_err(), "accepted {tls}");
    }
}
