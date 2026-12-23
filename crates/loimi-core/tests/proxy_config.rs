//! Proxy configuration validation layering: deployment shapes that only make
//! one feature unavailable are reported by `ProxyConfig::runtime_issues`
//! instead of refusing the whole file in `Config::parse` / `Config::load`.
//! Hard structural errors (unknown or empty chains, bad credentials, bad
//! CIDRs) still fail configuration loading.

use loimi_core::Config;
use loimi_core::proxy::config::ProxyConfig;

const BASE: &str = r#"schema 1
management { listen "127.0.0.1:8787"; token "0123456789abcdef0123456789abcdef"; }
dns { upstream "192.0.2.1:53"; }
"#;

/// Build a proxy block whose body lines are written on separate lines so
/// nested node/chain/subscription blocks stay valid KDL.
fn proxy(body: &str) -> String {
    let indented = body
        .lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{BASE}proxy {{\n{indented}\n}}\n")
}

fn parse(body: &str) -> Config {
    Config::parse(&proxy(body)).unwrap_or_else(|error| panic!("{error}"))
}

fn reported(body: &str) -> Vec<String> {
    parse(body)
        .proxy
        .as_ref()
        .expect("proxy block")
        .runtime_issues()
}

fn node(name: &str, protocol: &str, extra: &str) -> String {
    format!("node \"{name}\" {{ protocol \"{protocol}\"; host \"192.0.2.1\"; port 1080; {extra} }}")
}

fn chain(hops: &[&str]) -> String {
    let hops = hops
        .iter()
        .map(|hop| format!("    hop \"{hop}\"\n"))
        .collect::<String>();
    format!("chain \"path\" {{\n{hops}}}")
}

#[test]
fn moved_shapes_load_and_are_reported_as_runtime_issues() {
    // fake-ip-filter without a range: fake IP stays off, everything else runs.
    let configured = parse("default \"reject\"\nfake-ip-filter \"bypass.test\"");
    let configured = configured.proxy.as_ref().unwrap();
    assert!(configured.fake_ip_range.is_none());
    assert!(
        configured
            .runtime_issues()
            .iter()
            .any(|issue| issue.contains("proxy.fake-ip-filter requires fake-ip-range")),
        "{:?}",
        configured.runtime_issues()
    );

    // Two probe targets of the same family: probes still run, but only one
    // address family is covered.
    let issues =
        reported("default \"reject\"\nprobe-http \"192.0.2.1:80\"\nprobe-http \"192.0.2.2:80\"");
    assert!(
        issues.iter().any(|issue| issue.contains("proxy.probe-http")
            && issue.contains("one unicast probe per address family required")),
        "{issues:?}"
    );

    // A single-hop chain and a nine-hop chain are built by the runtime; only
    // the chain shape is reported.
    let single = format!(
        "default \"node:path\"\n{}\n{}",
        node("n0", "socks5", ""),
        chain(&["n0"])
    );
    let issues = reported(&single);
    assert!(
        issues.iter().any(|issue| issue.contains("chain \"path\"")
            && issue.contains("2 to 8 distinct local nodes")),
        "{issues:?}"
    );
    let mut nodes = String::new();
    for i in 0..9 {
        nodes.push_str(&node(&format!("n{i}"), "socks5", ""));
        nodes.push('\n');
    }
    let nine_hops: Vec<String> = (0..9).map(|i| format!("n{i}")).collect();
    let nine_hops: Vec<&str> = nine_hops.iter().map(String::as_str).collect();
    let nine = format!("default \"node:path\"\n{nodes}{}", chain(&nine_hops));
    let issues = reported(&nine);
    assert!(
        issues.iter().any(|issue| issue.contains("chain \"path\"")
            && issue.contains("9 hops")
            && issue.contains("2 to 8 distinct local nodes")),
        "{issues:?}"
    );

    // Duplicate hops keep the runtime path but are reported.
    let duplicate = format!(
        "default \"node:path\"\n{}\n{}",
        node("n0", "socks5", ""),
        chain(&["n0", "n0"])
    );
    let issues = reported(&duplicate);
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("duplicate hop \"n0\"")),
        "{issues:?}"
    );

    // QUIC hop in a chain: only that chain's use fails, not the process.
    let quic = format!(
        "default \"node:path\"\n{}\n{}\n{}",
        node("n0", "socks5", ""),
        node("q", "hysteria2", "password \"secret-q\";"),
        chain(&["n0", "q"])
    );
    let issues = reported(&quic);
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("QUIC proxy \"q\"")
                && issue.contains("direct UDP transport")),
        "{issues:?}"
    );
    assert!(issues.iter().all(|issue| !issue.contains("secret-")));

    // UDP rule naming a chain whose hop cannot carry UDP.
    let udp = format!(
        "rule {{ network \"udp\"; port \"53\"; action \"node:path\"; }}\ndefault \"reject\"\n{}\n{}\n{}",
        node("n0", "socks5", ""),
        node("last", "http", ""),
        chain(&["n0", "last"])
    );
    let issues = reported(&udp);
    assert!(
        issues
            .iter()
            .any(|issue| issue.contains("chain \"path\"") && issue.contains("hop 2")),
        "{issues:?}"
    );
}

#[test]
fn hard_structural_errors_still_refuse_the_file() {
    // The runtime cannot construct these chains at all.
    let unknown = proxy(&format!(
        "default \"node:path\"\n{}\n{}",
        node("n0", "socks5", ""),
        chain(&["n0", "missing"])
    ));
    let error = Config::parse(&unknown).unwrap_err();
    assert_eq!(error.stage(), "config_proxy");
    assert!(
        error.message().contains("unknown local node \"missing\""),
        "{error}"
    );

    // KDL requires at least one `hop` in a chain block, so an empty hop list
    // only reaches `validate` through programmatic construction. It must not
    // become a runtime issue either.
    let empty = Config::parse(&proxy(&format!(
        "default \"node:path\"\n{}\n{}",
        node("n0", "socks5", ""),
        chain(&["n0"])
    )))
    .unwrap();
    let mut empty = empty;
    empty.proxy.as_mut().unwrap().chains[0].hops.clear();
    assert!(empty.proxy.as_ref().unwrap().runtime_issues().is_empty());
    let error = empty.validate().unwrap_err();
    assert_eq!(error.stage(), "config_proxy");
    assert!(error.message().contains("at least one hop"), "{error}");

    // An invalid fake-ip range still fails: the runtime pool constructor
    // currently propagates that error at proxy startup.
    let range = proxy("default \"reject\"\nfake-ip-range \"10.0.0.0/8\"");
    let error = Config::parse(&range).unwrap_err();
    assert_eq!(error.stage(), "config_proxy");
    assert!(error.message().contains("fake IP pool"), "{error}");

    // Credential and subscription validity stay hard.
    let bad_node = proxy(&format!(
        "default \"reject\"\n{}",
        node("bad", "socks5", "username \"test\";")
    ));
    let error = Config::parse(&bad_node).unwrap_err();
    assert_eq!(error.stage(), "config_proxy");
    assert!(
        error.message().contains("proxy.nodes: node \"bad\""),
        "{error}"
    );

    let bad_sub = proxy(
        "default \"reject\"\nsubscription \"feed\" {\n    url \"file:///tmp/list\"\n    interval-secs 60\n}",
    );
    let error = Config::parse(&bad_sub).unwrap_err();
    assert_eq!(error.stage(), "config_proxy");
    assert!(
        error
            .message()
            .contains("proxy.subscriptions: subscription \"feed\""),
        "{error}"
    );

    let bad_cidr = proxy("default \"reject\"\ndeny-target \"bad\"");
    let error = Config::parse(&bad_cidr).unwrap_err();
    assert_eq!(error.stage(), "config_proxy");
    assert_eq!(error.message(), "proxy.deny-target: invalid address bad");
}

#[test]
fn config_load_accepts_moved_shapes_and_round_trips_them() {
    let body = format!(
        "default \"node:path\"\nprobe-http \"192.0.2.1:80\"\nprobe-http \"192.0.2.2:80\"\n\
         fake-ip-filter \"bypass.test\"\n{}\n{}\n{}",
        node("n0", "socks5", ""),
        node("q", "hysteria2", "password \"secret-q\";"),
        chain(&["n0", "q"])
    );
    let document = proxy(&body);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loimi.kdl");
    std::fs::write(&path, &document).unwrap();
    let config = Config::load(&path).unwrap();
    let proxy = config.proxy.as_ref().unwrap();
    let reported = proxy.runtime_issues();
    assert!(
        reported
            .iter()
            .any(|issue| issue.contains("proxy.probe-http"))
    );
    assert!(
        reported
            .iter()
            .any(|issue| issue.contains("proxy.fake-ip-filter"))
    );
    assert!(
        reported
            .iter()
            .any(|issue| issue.contains("QUIC proxy \"q\""))
    );
    // Serializing and re-parsing keeps the same non-fatal shape.
    let text = config.to_kdl().unwrap();
    let round_trip = Config::parse(&text).unwrap();
    assert_eq!(round_trip, config);
    assert_eq!(
        round_trip.proxy.as_ref().unwrap().runtime_issues(),
        reported
    );
}

#[test]
fn runtime_issues_is_inherent_and_needs_no_trait_import() {
    // Callable with only the concrete type in scope, deterministic order and
    // no duplicate entries.
    let config = parse(
        "default \"reject\"\nprobe-http \"192.0.2.1:80\"\nprobe-http \"192.0.2.2:80\"\n\
         probe-dns \"192.0.2.1:53\"\nprobe-dns \"192.0.2.2:53\"\nfake-ip-filter \"bypass.test\"",
    );
    let proxy: &ProxyConfig = config.proxy.as_ref().unwrap();
    let first: Vec<String> = proxy.runtime_issues();
    let second: Vec<String> = proxy.runtime_issues();
    assert_eq!(first, second);
    assert_eq!(first.len(), 3, "{first:?}");
    assert_eq!(
        first
            .iter()
            .filter(|issue| issue.contains("probe-http"))
            .count(),
        1
    );
    assert_eq!(
        first
            .iter()
            .filter(|issue| issue.contains("probe-dns"))
            .count(),
        1
    );
}
