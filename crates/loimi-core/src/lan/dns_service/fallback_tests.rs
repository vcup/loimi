use super::*;
use crate::proxy::{profile::Profile, remote_dns::RemoteDns};
fn fixture() -> Config {
    let text = r#"
schema 1
management { listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }
dns {
    cache-entries 0
    zone "home.arpa" {
        record "host" { type "A"; value "192.0.2.1" }
    }
}
lan {
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/run/loimi/leases.toml"
}
"#;
    Config::parse(text).unwrap()
}
fn socket() -> UdpSocket {
    UdpSocket::bind("127.0.0.1:0").unwrap()
}
fn query(yaml: &str, upstreams: Vec<SocketAddr>, attempts: u64) -> (DnsOutcome, DnsCounters) {
    let config = fixture();
    let plan = LanPlan::from_config(&config).unwrap().unwrap();
    let mut service = DnsService::new(&config, &plan).unwrap();
    service.projection = Some(Default::default());
    service.upstreams = upstreams;
    service.timeout = Duration::from_millis(500);
    let profile = RemoteDns::parse(&Profile::parse(yaml.as_bytes()).unwrap()).unwrap();
    let packet =
        b"\x00\x01\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x03api\x04test\x00\x00\x01\x00\x01";
    let result = service
        .forward_with_profiles(None, DnsTransport::Udp, packet, || {
            (vec![Arc::new(profile)], Default::default())
        })
        .unwrap();
    let counters = service.counters();
    assert_eq!(counters.upstream_attempts, attempts);
    (result, counters)
}
fn silent(s: &UdpSocket) {
    s.set_nonblocking(true).unwrap();
    assert_eq!(
        s.recv(&mut [0; 512]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
#[test]
fn unauthorized_default_and_fallback() {
    let primary = socket();
    let fallback = socket();
    let yaml = format!(
        "dns: {{nameserver: ['{}'], fallback: ['{}']}}",
        primary.local_addr().unwrap(),
        fallback.local_addr().unwrap()
    );
    // The policy nameservers are unauthorized locally. The query must fall back
    // to the local upstreams: a silent local upstream still produces SERVFAIL,
    // and an authorized local upstream answers — but the unauthorized policy
    // servers are never contacted.
    let silent_local = socket();
    let (result, counters) = query(&yaml, vec![silent_local.local_addr().unwrap()], 1);
    assert_eq!(result.reply[3] & 15, 2);
    assert_eq!(counters.remote_policy_unauthorized, 1);
    assert_eq!(counters.remote_policy_unresolved, 0);
    silent_local.set_nonblocking(true).unwrap();
    let mut buf = [0; 512];
    let (n, _) = silent_local.recv_from(&mut buf).unwrap();
    let expected =
        b"\x00\x01\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x03api\x04test\x00\x00\x01\x00\x01";
    assert_eq!(&buf[..n], &expected[..]);
    for s in [&primary, &fallback] {
        silent(s);
    }

    let local = socket();
    let (result, counters) = std::thread::scope(|scope| {
        scope.spawn(|| respond(&local, 0));
        query(&yaml, vec![local.local_addr().unwrap()], 1)
    });
    assert_eq!(result.reply[3] & 15, 0);
    assert_eq!(result.upstream, Some(local.local_addr().unwrap()));
    assert_eq!(counters.remote_policy_unauthorized, 1);
    for s in [&primary, &fallback] {
        silent(s);
    }
}
#[test]
fn missing_rule_set_falls_back_to_local_upstream() {
    let s = socket();
    let addr = s.local_addr().unwrap();
    let yaml = format!(
        "dns: {{nameserver: ['{addr}'], nameserver-policy: {{'rule-set:missing': ['{addr}']}}}}"
    );
    let (result, counters) = std::thread::scope(|scope| {
        scope.spawn(|| respond(&s, 0));
        query(&yaml, vec![addr], 1)
    });
    assert_eq!(result.reply[3] & 15, 0);
    assert_eq!(result.upstream, Some(addr));
    assert_eq!(counters.remote_policy_unresolved, 1);
    assert_eq!(counters.remote_policy_unauthorized, 0);
}
fn respond(s: &UdpSocket, rcode: u8) {
    s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut buf = [0; 4096];
    let (n, client) = s.recv_from(&mut buf).unwrap();
    buf[2] = 0x81;
    buf[3] = 0x80 | rcode;
    s.send_to(&buf[..n], client).unwrap();
}
fn check_retry(rcode: u8, retry: bool) {
    let primary = socket();
    let fallback = socket();
    let a = primary.local_addr().unwrap();
    let b = fallback.local_addr().unwrap();
    let yaml = format!("dns: {{nameserver: ['{a}'], fallback: ['{b}']}}");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            respond(&primary, rcode);
            if retry {
                respond(&fallback, 0);
            }
        });
        // Local ordering is reversed to distinguish policy order from default routing.
        let (result, _) = query(&yaml, vec![b, a], if retry { 2 } else { 1 });
        assert_eq!(result.reply[3] & 15, if retry { 0 } else { rcode });
        assert_eq!(result.upstream, Some(if retry { b } else { a }));
    });
    silent(&primary);
    silent(&fallback);
}
#[test]
fn servfail_uses_fallback() {
    check_retry(2, true)
}
#[test]
fn nxdomain_is_final() {
    check_retry(3, false)
}
