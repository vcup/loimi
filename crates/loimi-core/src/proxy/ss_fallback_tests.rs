//! Exercise DNS selection through the public UDP dial path on loopback.
use super::{
    policy::Prefix,
    transport::{Node, connect_udp, endpoint_denied},
};
use shadowsocks::{
    ProxySocket, ServerAddr, ServerConfig, config::ServerType, context::Context,
    crypto::CipherKind, relay::socks5::Address,
};
use std::net::SocketAddr;
use tokio::{
    net::UdpSocket,
    time::{Duration, timeout},
};
const LIMIT: Duration = Duration::from_secs(4);

async fn resolve(dns: &UdpSocket, ips: &[[u8; 4]]) {
    let mut kinds = Vec::new();
    for _ in 0..2 {
        let mut query = [0; 512];
        let (n, peer) = dns.recv_from(&mut query).await.unwrap();
        assert_eq!(&query[12..n - 4], b"\x05relay\x04test\x00");
        let kind = u16::from_be_bytes(query[n - 4..n - 2].try_into().unwrap());
        kinds.push(kind);
        let mut reply = query[..n].to_vec();
        reply[2..4].copy_from_slice(&[0x81, 0x80]);
        if kind == 1 {
            reply[7] = ips.len() as u8;
            for ip in ips {
                reply.extend([192, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
                reply.extend(ip);
            }
        }
        dns.send_to(&reply, peer).await.unwrap();
    }
    kinds.sort_unstable();
    assert_eq!(kinds, [1, 28]);
}

#[tokio::test]
async fn bound_dns_filters_then_retries_ss_udp() {
    timeout(LIMIT, exercise()).await.unwrap();
}

async fn exercise() {
    let dns = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cfg = ServerConfig::new(
        ServerAddr::SocketAddr("127.0.0.1:0".parse().unwrap()),
        "test",
        CipherKind::AES_128_GCM,
    )
    .unwrap();
    let server = ProxySocket::bind(Context::new_shared(ServerType::Server), &cfg)
        .await
        .unwrap();
    let port = server.local_addr().unwrap().port();
    let forbidden = UdpSocket::bind(SocketAddr::from(([127, 0, 0, 2], port)))
        .await
        .unwrap();
    let mut node: Node = serde_json::from_value(serde_json::json!({
    "name":"fixture","protocol":"shadowsocks","host":"relay.test","port":port,
    "interface":"lo","resolver":dns.local_addr().unwrap(),"password":"test","cipher":"aes-128-gcm"
    }))
    .unwrap();
    node.denied = vec![Prefix::parse("127.0.0.2").unwrap()].into();
    let dest: SocketAddr = "[2001:db8::1]:53".parse().unwrap();
    let dial = || connect_udp(Some(&node), dest, LIMIT);
    let deny = [127, 0, 0, 2];
    let bad = [255; 4];
    let good = [127, 0, 0, 1];
    let only_denied = [deny];
    let (result, ()) = tokio::join!(dial(), resolve(&dns, &only_denied));
    assert!(endpoint_denied(&result.err().unwrap()));
    // A device-bound UDP connect to broadcast fails without SO_BROADCAST.
    let only_bad = [bad];
    let (result, ()) = tokio::join!(dial(), resolve(&dns, &only_bad));
    assert!(!endpoint_denied(&result.err().unwrap()));
    let mixed = [deny, bad, good];
    let (result, ()) = tokio::join!(dial(), resolve(&dns, &mixed));
    let session = result.unwrap();
    session.send(b"ping").await.unwrap();
    let mut data = [0; 512];
    let (n, peer, target, _) = server.recv_from(&mut data).await.unwrap();
    assert!(peer.ip().is_loopback());
    assert_eq!(target, Address::SocketAddress(dest));
    assert_eq!(&data[..n], b"ping");
    server.send_to(peer, &target, b"pong").await.unwrap();
    let n = session.recv(&mut data).await.unwrap();
    assert_eq!(&data[..n], b"pong");
    assert_eq!(
        forbidden.try_recv(&mut data).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
