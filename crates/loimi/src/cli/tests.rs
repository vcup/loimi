use super::*;
use clap::{CommandFactory, error::ErrorKind};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

#[test]
fn root_help_fits_a_standard_terminal() {
    for flag in ["-h", "--help"] {
        let help = Cli::try_parse_from(["loimi", flag])
            .unwrap_err()
            .to_string();
        assert!(help.lines().all(|line| line.len() <= 80), "{help}");
        if flag == "-h" {
            assert!(help.lines().count() <= 24, "{help}");
        }
    }
}

#[test]
fn every_help_page_shows_the_command_in_context() {
    fn check(command: &clap::Command, path: &str) {
        let help = Cli::try_parse_from(path.split_whitespace().chain(["--help"])).unwrap_err();
        assert_eq!(help.kind(), ErrorKind::DisplayHelp, "{help}");
        let help = help.to_string();
        assert!(help.lines().all(|line| line.len() <= 80), "{help}");
        let (_, examples) = help
            .split_once("Example")
            .unwrap_or_else(|| panic!("{path} lacks examples"));
        assert!(examples.contains(path), "{help}");
        assert!(
            help.contains("--config <FILE>") && help.contains("--output"),
            "{help}"
        );
        for child in command.get_subcommands() {
            check(child, &format!("{path} {}", child.get_name()));
        }
    }
    Cli::command().debug_assert();
    check(&Cli::command(), "loimi");
}

#[test]
fn completion_without_a_shell_lists_the_choices() {
    let error = Cli::try_parse_from(["loimi", "completion"]).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    );
    let help = error.to_string();
    for shell in Shell::value_variants() {
        let value = shell.to_possible_value().unwrap();
        assert!(help.contains(value.get_name()), "{help}");
    }
}

#[test]
fn globals_work_at_any_depth() {
    let cli = Cli::try_parse_from([
        "loimi",
        "-o",
        "text",
        "proxy",
        "subscription",
        "list",
        "-c",
        "a b.kdl",
    ])
    .unwrap();
    assert_eq!(cli.output, Output::Text);
    assert_eq!(cli.config.config, PathBuf::from("a b.kdl"));
    let cli = Cli::try_parse_from([
        "loimi", "proxy", "--config", "p.kdl", "group", "list", "--output", "json",
    ])
    .unwrap();
    assert_eq!(cli.output, Output::Json);
    assert_eq!(cli.config.config, PathBuf::from("p.kdl"));
    assert_eq!(
        Cli::try_parse_from(["loimi", "status"]).unwrap().output,
        Output::Auto
    );
    assert!(Cli::try_parse_from(["loimi", "status", "-o", "yaml"]).is_err());
}

#[test]
fn old_flat_commands_and_swapped_interface_order_are_rejected() {
    for args in [
        "check-config",
        "wan-status",
        "proxy-status",
        "proxy-groups",
        "proxy-subscriptions",
        "proxy-refresh remote",
        "local quota --state-dir /tmp/test",
        "watch-route --state-dir /tmp/test --seconds 10",
        "interface-config if-lo get",
        "interface if-lo get",
        "reconcile",
        "plan if-lo admin-up --expected-revision net-1",
        "operation-status --id op-1",
    ] {
        assert!(
            Cli::try_parse_from(["loimi"].into_iter().chain(args.split_whitespace())).is_err(),
            "{args}"
        );
    }
}

#[test]
fn dns_record_type_defaults_to_a_and_normalizes_case() {
    for (args, expected) in [("example.org", "A"), ("example.org. aaaa", "AAAA")] {
        let cli = Cli::try_parse_from(
            ["loimi", "dns", "resolve"]
                .into_iter()
                .chain(args.split_whitespace()),
        )
        .unwrap();
        assert!(
            matches!(cli.command, Command::Dns(DnsAction::Resolve {record_type, ..}) if record_type == expected)
        );
    }
    for (name, kind) in [("bad..name", "A"), ("example.org", "MX")] {
        assert!(Cli::try_parse_from(["loimi", "dns", "resolve", name, kind]).is_err());
    }
}

#[test]
fn interface_plan_enforces_action_specific_fields() {
    let plan = |args: &str| {
        Cli::try_parse_from(
            [
                "loimi",
                "interface",
                "plan",
                "if-wan0",
                "--expected-revision",
                "net-1",
            ]
            .into_iter()
            .chain(args.split_whitespace()),
        )
    };
    for args in [
        "admin-up --admin-up false",
        "admin-up --ipv4 192.0.2.1/24",
        "admin-down --replace-target 192.0.2.1/24",
        "ipv4-add",
        "ipv4-add --ipv4 192.0.2.1/33",
        "ipv4-add --ipv4 192.0.2.1/24 --replace-target 192.0.2.2/24",
        "ipv4-replace --ipv4 192.0.2.1/24",
        "ipv4-replace --replace-target 192.0.2.1",
    ] {
        assert!(plan(args).is_err(), "{args}");
    }
    let conflict = plan("admin-down --ipv4 192.0.2.1/24").unwrap_err();
    assert!(
        conflict.to_string().contains("Usage: loimi interface plan"),
        "{conflict}"
    );
    for (args, action, up, address, target) in [
        ("admin-up", "admin_up", Some(true), None, None),
        ("admin-down", "admin_down", Some(false), None, None),
        (
            "ipv4-add --ipv4 192.0.2.1/24",
            "ipv4_add",
            None,
            Some("192.0.2.1/24"),
            None,
        ),
        (
            "ipv4-replace --replace-target 192.0.2.1/24",
            "ipv4_replace",
            None,
            None,
            Some("192.0.2.1/24"),
        ),
        (
            "ipv4-replace --replace-target 192.0.2.1/24 --ipv4 192.0.2.2/24",
            "ipv4_replace",
            None,
            Some("192.0.2.2/24"),
            Some("192.0.2.1/24"),
        ),
    ] {
        let Command::Interface(InterfaceAction::Plan(args)) = plan(args).unwrap().command else {
            panic!()
        };
        let change = args.change;
        assert_eq!(change.action, action);
        assert_eq!(change.admin_up, up);
        assert_eq!(change.ipv4.map(|v| v.canonical()).as_deref(), address);
        assert_eq!(
            change.replace_target.map(|v| v.canonical()).as_deref(),
            target
        );
    }
}

#[test]
fn interface_set_requires_an_explicit_admin_state() {
    let base = [
        "loimi",
        "interface",
        "set",
        "if-lo",
        "--expected-revision",
        "net-1",
    ];
    assert!(Cli::try_parse_from(base).is_err());
    let cli = Cli::try_parse_from(base.into_iter().chain(["--admin-up", "false"])).unwrap();
    assert!(
        matches!(cli.command, Command::Interface(InterfaceAction::Set(args)) if !args.admin_up)
    );
}

#[test]
fn proxy_names_preserve_spaces_and_reject_blanks() {
    let refresh = ["loimi", "proxy", "subscription", "refresh"];
    let cli = Cli::try_parse_from(refresh.into_iter().chain([" name with spaces "])).unwrap();
    assert!(
        matches!(cli.command, Command::Proxy(ProxyAction::Subscription(SubscriptionAction::Refresh {name})) if name == " name with spaces ")
    );
    assert!(Cli::try_parse_from(refresh.into_iter().chain(["  "])).is_err());
    let select = ["loimi", "proxy", "group", "select", "s", "g"];
    assert!(Cli::try_parse_from(select.into_iter().chain(["  "])).is_err());
    assert!(
        Cli::try_parse_from(select.into_iter().chain(["m", "--expected-revision", "-1"])).is_err()
    );
    let subscription = ["loimi", "proxy", "subscription"];
    assert!(
        Cli::try_parse_from(subscription.into_iter().chain([
            "put",
            "x",
            "--file",
            "",
            "--expected-revision",
            "r1"
        ]))
        .is_err()
    );
    assert!(
        Cli::try_parse_from(subscription.into_iter().chain([
            "delete",
            "x",
            "--expected-revision",
            "  "
        ]))
        .is_err()
    );
}

#[test]
fn paths_preserve_non_utf8_bytes() {
    let path = OsStr::from_bytes(b"feed-\xff.kdl");
    let cli = Cli::try_parse_from(
        [
            "loimi",
            "proxy",
            "subscription",
            "put",
            "feed",
            "--expected-revision",
            "r1",
            "--file",
        ]
        .map(OsStr::new)
        .into_iter()
        .chain([path, OsStr::new("-c"), path]),
    )
    .unwrap();
    assert_eq!(cli.config.config, path);
    assert!(
        matches!(cli.command, Command::Proxy(ProxyAction::Subscription(SubscriptionAction::Put {file,..})) if file == path)
    );
}
