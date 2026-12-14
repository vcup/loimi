use loimi_core::{Config, InterfaceAddress, NetworkInterface, StatusService};

fn config() -> Config {
    Config::parse(
        r#"
schema 1
management {
    listen "127.0.0.1:8080"
    token "0123456789abcdef0123456789abcdef"
}
dns {
    upstream "1.1.1.1:53"
}
"#,
    )
    .unwrap()
}

fn interface(index: u32, name: &str, state: &str, address: &str) -> NetworkInterface {
    NetworkInterface::new(
        name.into(),
        index,
        state.into(),
        Some(true),
        None,
        1500,
        vec![InterfaceAddress {
            family: "inet".into(),
            address: address.into(),
            prefixlen: 8,
            scope: "universe".into(),
        }],
    )
}

#[test]
fn aggregates_interface_counts_and_preserves_last_query() {
    let service = StatusService::new(&config()).unwrap();
    let inventory = loimi_core::InterfaceInventory::new(vec![
        interface(1, "lo", "up", "127.0.0.1"),
        interface(2, "eth0", "down", "10.0.0.2"),
    ]);
    let mut status = service.snapshot(&inventory).unwrap();
    assert_eq!(status.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(status.captured_at, inventory.captured_at);
    assert_eq!(status.source_revision, inventory.source_revision);
    assert!(status.captured_at.ends_with('Z') && status.captured_at.contains('T'));
    let components: Vec<_> = status.components.iter().map(|item| item.id).collect();
    assert_eq!(components, vec!["gateway", "network", "dns"]);
    assert_eq!(
        status
            .components
            .iter()
            .map(|item| (item.id, item.state))
            .collect::<Vec<_>>(),
        vec![("gateway", "运行中"), ("network", "降级"), ("dns", "未知")]
    );
    assert!(
        status
            .components
            .iter()
            .all(|item| !item.reason.is_empty() && item.observed_at == status.captured_at)
    );
    assert_eq!(status.network.interface_count, 2);
    assert_eq!(status.network.up_count, 1);
    assert_eq!(status.dns.upstreams, vec!["1.1.1.1:53"]);
    assert!(status.dns.last_query.is_none());
    service.record_success("example.test", "A", 2, 7);
    status = service.snapshot(&inventory).unwrap();
    assert!(
        status
            .components
            .iter()
            .any(|item| item.id == "dns" && item.state == "运行中")
    );
    let query = status.dns.last_query.unwrap();
    assert_eq!(query.name, "example.test");
    assert_eq!(query.answer_count, 2);
    assert_eq!(query.elapsed_ms, 7);
    assert!(query.success);
}

#[test]
fn records_failure_without_losing_previous_status() {
    let service = StatusService::new(&config()).unwrap();
    service.record_failure("example.test", "AAAA", 2, "dns_timeout");
    let status = service
        .snapshot(&loimi_core::InterfaceInventory::new(vec![]))
        .unwrap();
    let query = status.dns.last_query.unwrap();
    assert!(!query.success);
    assert_eq!(query.error_stage.as_deref(), Some("dns_timeout"));
    assert_eq!(query.elapsed_ms, 2);
    assert!(
        status
            .components
            .iter()
            .any(|item| item.id == "dns" && item.state == "降级")
    );
}

#[test]
fn network_is_running_only_when_every_link_is_up() {
    let service = StatusService::new(&config()).unwrap();
    let status = service
        .snapshot(&loimi_core::InterfaceInventory::new(vec![
            interface(1, "lo", "up", "127.0.0.1"),
            interface(2, "eth0", "up", "10.0.0.2"),
        ]))
        .unwrap();
    assert_eq!(status.network.up_count, 2);
    assert!(
        status
            .components
            .iter()
            .any(|item| item.id == "network" && item.state == "运行中")
    );
}
