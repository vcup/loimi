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
    assert!(error.to_string().contains("management.tls"));
    // `allow-remote` is gone rather than honoured-and-ignored: the old node is
    // refused as an unknown field, while TLS alone is enough on a non-loopback
    // listener.
    let legacy = valid().replace("127.0.0.1:8080", "0.0.0.0:8080").replace(
        "management {\n",
        "management {\n    allow-remote #true\n    tls { server-name \"gw.example\"; }\n",
    );
    let error = Config::parse(&legacy).unwrap_err();
    assert_eq!(error.stage(), "config_parse");
    let tls = valid().replace(
        "management {\n",
        "management {\n    tls { server-name \"gw.example\"; }\n",
    );
    assert!(Config::parse(&tls).is_ok());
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

#[test]
fn file_warnings_report_loose_permissions_without_refusing_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.kdl");
    let config = Config::parse(valid()).unwrap();
    std::fs::write(&path, config.to_kdl().unwrap()).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    // The file still loads and validates: permissions are a warning, not a
    // refusal. It carries the management token, so group/other read is named.
    assert!(Config::load(&path).is_ok());
    let warnings = Config::file_warnings(&path);
    assert!(
        warnings.iter().any(|w| w.code == "config_permissions"),
        "{warnings:?}"
    );
    let message = &warnings[0].message;
    assert!(message.contains("0644"), "{message}");
    assert!(message.contains("0600"), "{message}");
    assert!(!message.contains(&config.management.token), "{message}");

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).unwrap();
    let warnings = Config::file_warnings(&path);
    assert!(
        warnings
            .iter()
            .any(|w| w.code == "config_permissions" && w.message.contains("write")),
        "{warnings:?}"
    );

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(Config::file_warnings(&path).is_empty());
    // A missing file is an error for the loader, not a fabricated permission
    // warning.
    assert!(Config::file_warnings(dir.path().join("absent.kdl")).is_empty());
}

#[test]
fn lan_residue_pool_default_and_off_policy_warnings_are_visible() {
    let base = valid();
    let disabled = format!("{base}lan {{ enabled #false; interface \"eth1\"; }}\n");
    let config = Config::parse(&disabled).unwrap();
    let warnings = config.warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].code, "lan_fields_ignored");
    assert!(warnings[0].message.contains("lan.interface"));
    // `LanPlan` is None for a disabled slice, whatever fields remain.
    assert!(
        loimi_core::lan::LanPlan::from_config(&config)
            .unwrap()
            .is_none()
    );
}
