use loimi_core::config::Config;

fn document(rules: &str) -> String {
    format!(
        r#"schema 1
management {{ listen "127.0.0.1:8080"; token "synthetic-token-0123456789abcdef0123456789"; }}
dns {{
    upstream "192.0.2.53:53"
    {rules}
}}"#
    )
}

#[test]
fn fixed_ttl_round_trip() {
    assert!(
        Config::parse_kdl(&document(""))
            .unwrap()
            .dns
            .fixed_ttl
            .is_empty()
    );
    let config = Config::parse_kdl(&document(
        r#"fixed-ttl { domain-suffix "Example.test."; seconds 0; }
fixed-ttl { domain-suffix "sub.example.test"; seconds 86400; }"#,
    ))
    .unwrap();
    let rules = &config.dns.fixed_ttl;
    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].domain_suffix, "Example.test.");
    assert_eq!(rules[0].seconds, 0);
    assert_eq!(rules[1].seconds, 86400);
    assert_eq!(
        Config::parse_kdl(&config.to_kdl().unwrap()).unwrap(),
        config
    );
}

#[test]
fn rejects_invalid_fixed_ttl() {
    for fields in [
        r#"domain-suffix "bad..test"; seconds 7;"#,
        r#"domain-suffix "example.test"; seconds 86401;"#,
        r#"domain-suffix "example.test"; seconds -1;"#,
        r#"domain-suffix "example.test";"#,
        "seconds 7;",
    ] {
        assert!(
            Config::parse_kdl(&document(&format!("fixed-ttl {{ {fields} }}"))).is_err(),
            "{fields}"
        );
    }
    assert!(
        Config::parse_kdl(&document(
            r#"fixed-ttl { domain-suffix "Example.test."; seconds 7; }
fixed-ttl { domain-suffix "example.test"; seconds 8; }"#
        ))
        .is_err()
    );
}
