use loimi_core::config::Config;
use std::io::Write;

fn valid() -> &'static str {
    r#"
version = 1
[management]
listen = "127.0.0.1:8080"
token = "0123456789abcdef0123456789abcdef"
[dns]
upstreams = ["1.1.1.1:53"]
timeout_ms = 2000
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
fn rejects_unsupported_version() {
    let error = Config::parse(&valid().replace("version = 1", "version = 2")).unwrap_err();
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
    assert!(error.to_string().contains("allow_remote"));
}

#[test]
fn rejects_invalid_upstreams_and_timeout() {
    let error = Config::parse(&valid().replace("1.1.1.1:53", "not-a-socket")).unwrap_err();
    assert_eq!(error.stage(), "config_parse");
    let error = Config::parse(&valid().replace("1.1.1.1:53", "127.0.0.1:0")).unwrap_err();
    assert_eq!(error.stage(), "config_dns_upstream");
    let error = Config::parse(&valid().replace("timeout_ms = 2000", "timeout_ms = 0")).unwrap_err();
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
    let error =
        Config::parse(&valid().replace("[\"1.1.1.1:53\"]", "[\"1.1.1.1:53\", \"1.1.1.1:53\"]"))
            .unwrap_err();
    assert_eq!(error.stage(), "config_dns_upstream");
}

#[test]
fn rejects_empty_or_directory_state_path_with_named_error() {
    let error = Config::parse(&valid().replace("[dns]", "[network]\nstate_path = \"\"\n[dns]"))
        .unwrap_err();
    assert_eq!(error.stage(), "config_network_state_path");
    assert!(error.message().contains("network.state_path"));
    let dir = tempfile::tempdir().unwrap();
    let error = Config::parse(&valid().replace(
        "[dns]",
        &format!("[network]\nstate_path = {:?}\n[dns]", dir.path()),
    ))
    .unwrap_err();
    assert_eq!(error.stage(), "config_network_state_path");
    assert!(error.message().contains(&dir.path().display().to_string()));
}

#[test]
fn load_reads_file_and_reports_io_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.toml");
    let mut file = std::fs::File::create(&path).unwrap();
    write!(file, "{}", valid()).unwrap();
    assert!(Config::load(&path).is_ok());
    let error = Config::load(dir.path().join("absent.toml")).unwrap_err();
    assert_eq!(error.stage(), "config_read");
}
