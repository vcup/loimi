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
fn response_order_survives_kdl_round_trip() {
    let config = Config::parse_kdl(&document(
        r#"
        response { domain-suffix "example.test"; cidr "192.0.2.0/24"; action "retry"; }
        response { cidr "2001:db8::/32"; action "reject"; }
        response { cidr "0.0.0.0/0"; action "accept"; }
    "#,
    ))
    .unwrap();
    let rules = &config.dns.responses;
    assert_eq!(
        rules.iter().map(|r| r.action.as_str()).collect::<Vec<_>>(),
        ["retry", "reject", "accept"]
    );
    assert_eq!(rules[0].domain_suffix.as_deref(), Some("example.test"));
    assert_eq!(rules[1].domain_suffix, None);
    assert_eq!(rules[1].cidr, "2001:db8::/32");
    let encoded = config.to_kdl().unwrap();
    assert_eq!(Config::parse_kdl(&encoded).unwrap(), config);
}

#[test]
fn invalid_response_rules_are_rejected() {
    for fields in [
        r#"cidr "192.0.2.0/24"; action "drop";"#,
        r#"action "retry";"#,
        r#"cidr "::/0";"#,
        r#"cidr "192.0.2.1/24"; action "accept";"#,
        r#"cidr "::/129"; action "retry";"#,
        r#"cidr "192.0.2.0"; action "reject";"#,
        r#"domain-suffix "bad..test"; cidr "::/0"; action "reject";"#,
    ] {
        let text = document(&format!("response {{ {fields} }}"));
        assert!(Config::parse_kdl(&text).is_err(), "{fields}");
    }
}
