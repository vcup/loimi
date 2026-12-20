use loimi_core::config::Config;
use std::io::Write;

fn valid() -> &'static str {
    r#"
schema 1
management {
    listen "127.0.0.1:8080"
    token "0123456789abcdef0123456789abcdef"
}
dns {
    upstream "1.1.1.1:53"
    timeout-ms 2000
}
"#
}

#[test]
fn accepts_valid_config() {
    let config = Config::parse(valid()).unwrap();
    assert_eq!(config.version, 1);
    assert_eq!(config.dns.upstreams, vec!["1.1.1.1:53".parse().unwrap()]);
    assert_eq!(config.management.listen.port(), 8080);
}

#[test]
fn accepts_config_without_any_dns_upstream() {
    // A management or LAN gateway may intentionally run without outgoing DNS.
    // Config validity must not require a resolver the deployment does not use.
    for document in [
        valid().replace(
            "dns {\n    upstream \"1.1.1.1:53\"\n    timeout-ms 2000\n}",
            "dns {}",
        ),
        valid().replace(
            "dns {\n    upstream \"1.1.1.1:53\"\n    timeout-ms 2000\n}",
            "",
        ),
    ] {
        let config = Config::parse(&document).unwrap();
        assert!(config.dns.upstreams.is_empty());
        assert_eq!(config.management.listen.port(), 8080);
    }
    // A malformed value is still refused; only the empty list is relaxed.
    let error =
        Config::parse(&valid().replace("upstream \"1.1.1.1:53\"", "upstream \"127.0.0.1:0\""))
            .unwrap_err();
    assert_eq!(error.stage(), "config_dns_upstream");
}

#[test]
fn rejects_unsupported_version() {
    let error = Config::parse(&valid().replace("schema 1", "schema 2")).unwrap_err();
    assert_eq!(error.stage(), "config_version");
    assert!(error.to_string().contains("unsupported config version"));
}

#[test]
fn rejects_short_or_whitespace_token() {
    for token in ["short", "                                "] {
        let error =
            Config::parse(&valid().replace("0123456789abcdef0123456789abcdef", token)).unwrap_err();
        assert_eq!(error.stage(), "config_token");
    }
}

#[test]
fn rejects_non_loopback_bind_without_explicit_opt_in() {
    let error = Config::parse(&valid().replace("127.0.0.1:8080", "0.0.0.0:8080")).unwrap_err();
    assert_eq!(error.stage(), "config_listen");
    assert!(error.to_string().contains("allow-remote"));
}

#[test]
fn rejects_invalid_upstreams_and_timeout() {
    let error = Config::parse(&valid().replace("1.1.1.1:53", "not-a-socket")).unwrap_err();
    assert_eq!(error.stage(), "config_parse");
    let error = Config::parse(&valid().replace("1.1.1.1:53", "127.0.0.1:0")).unwrap_err();
    assert_eq!(error.stage(), "config_dns_upstream");
    let error = Config::parse(&valid().replace("timeout-ms 2000", "timeout-ms 0")).unwrap_err();
    assert_eq!(error.stage(), "config_dns_timeout");
}

#[test]
fn parse_diagnostics_do_not_quote_input_values() {
    let secret = "private-value-in-invalid-token-field";
    let text = valid().replace(
        r#""0123456789abcdef0123456789abcdef""#,
        &format!(r#"["{secret}"]"#),
    );
    let error = Config::parse(&text).unwrap_err();
    assert_eq!(error.stage(), "config_parse");
    assert!(error.to_string().contains("line 5"));
    assert!(!error.to_string().contains(secret));
}

#[test]
fn rejects_duplicate_upstreams() {
    let error = Config::parse(&valid().replace("upstream ", r#"upstream "1.1.1.1:53"; upstream "#))
        .unwrap_err();
    assert_eq!(error.stage(), "config_dns_upstream");
}

#[test]
fn rejects_empty_or_directory_state_path_with_named_error() {
    let error = Config::parse(&valid().replace("dns {", r#"network { state-path ""; }; dns {"#))
        .unwrap_err();
    assert_eq!(error.stage(), "config_network_state_path");
    assert!(error.message().contains("network.state-path"));
    let dir = tempfile::tempdir().unwrap();
    let error = Config::parse(&valid().replace(
        "dns {",
        &format!("network {{ state-path {:?}; }}\ndns {{", dir.path()),
    ))
    .unwrap_err();
    assert_eq!(error.stage(), "config_network_state_path");
    assert!(error.message().contains(&dir.path().display().to_string()));
}

#[test]
fn load_reads_file_and_reports_io_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.kdl");
    let mut file = std::fs::File::create(&path).unwrap();
    write!(file, "version = 1").unwrap();
    assert!(Config::load(&path).is_err(), "must not sniff legacy TOML");
    let config = Config::parse(valid()).unwrap();
    std::fs::write(&path, config.to_kdl().unwrap()).unwrap();
    assert_eq!(Config::load(&path).unwrap(), config);
    let error = Config::load(dir.path().join("absent.kdl")).unwrap_err();
    assert_eq!(error.stage(), "config_read");
}
