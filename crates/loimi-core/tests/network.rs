use loimi_core::InterfaceInventory;

#[test]
fn discovers_sorted_linux_interfaces_including_loopback() {
    let interfaces = InterfaceInventory::discover().unwrap();
    let indexes: Vec<_> = interfaces.iter().map(|item| item.index).collect();
    let mut sorted = indexes.clone();
    sorted.sort_unstable();
    assert_eq!(indexes, sorted);
    let loopback = interfaces
        .iter()
        .find(|item| item.name == "lo")
        .expect("Linux loopback");
    assert_eq!(loopback.state, None);
    assert_eq!(loopback.link_state, "up");
    assert_eq!(loopback.id, "if-lo");
    assert_eq!(loopback.kind, "loopback");
    assert!(loopback.mtu >= 65536);
    assert_eq!(loopback.observed_at, interfaces.captured_at);
    assert_eq!(interfaces.source_revision, loimi_core::SOURCE_REVISION);
    assert!(interfaces.captured_at.ends_with('Z') && interfaces.captured_at.contains('T'));
    assert_eq!(loopback.carrier, Some(true));
    assert!(loopback.index > 0);
    assert!(
        loopback
            .addresses
            .iter()
            .any(|address| address.address == "127.0.0.1")
    );
}
