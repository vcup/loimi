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
fn stale_window_defaults_to_disabled_and_round_trips() {
    assert_eq!(
        Config::parse_kdl(&document(""))
            .unwrap()
            .dns
            .stale_if_timeout,
        0
    );
    for seconds in [0, 60, 86_400] {
        let config = Config::parse_kdl(&document(&format!("stale-if-timeout {seconds}"))).unwrap();
        assert_eq!(config.dns.stale_if_timeout, seconds);
        assert_eq!(
            Config::parse_kdl(&config.to_kdl().unwrap()).unwrap(),
            config
        );
    }
}

#[test]
fn rejects_invalid_stale_windows() {
    for value in ["-1", "86401", "4294967296"] {
        assert!(Config::parse_kdl(&document(&format!("stale-if-timeout {value}"))).is_err());
    }
}
