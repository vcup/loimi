//! Synthetic SOCKS-addressed UDP echo fixture for the isolated WAN guest only.
use base64::{Engine, engine::general_purpose::STANDARD};
use shadowsocks::{
    ProxySocket, ServerConfig, config::ServerType, context::Context, relay::socks5::Address,
};
use std::net::{IpAddr, SocketAddr};
use tokio::time::{Duration, timeout};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let method = std::env::args().nth(1).unwrap();
    let size = if method.ends_with("aes-128-gcm") {
        16
    } else {
        32
    };
    let prefix = match std::env::args().nth(2).as_deref() {
        Some("v4") => "198.51.100.",
        Some("v6") => "2001:db8:3::",
        _ => panic!("expected v4 or v6"),
    };
    let ip = |n| format!("{prefix}{n}").parse::<IpAddr>().unwrap();
    let cfg = ServerConfig::new(
        SocketAddr::new(ip(1), 1080),
        STANDARD.encode(vec![42; size]),
        method.parse().unwrap(),
    )
    .unwrap();
    let server = ProxySocket::bind(Context::new_shared(ServerType::Server), &cfg)
        .await
        .unwrap();
    let dest = Address::SocketAddress("10.13.0.200:9091".parse().unwrap());
    let mut buf = [0; 4096];
    let mut old = None;
    let mut live = None;
    println!("READY");
    for (i, body) in ["before", "retry", "again"].into_iter().enumerate() {
        let (len, peer, target, _, control) = timeout(
            Duration::from_secs(12),
            server.recv_from_with_ctrl(&mut buf),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(target, dest);
        assert_eq!(&buf[..len], body.as_bytes());
        assert_eq!(peer.ip(), ip(if i == 0 { 2 } else { 3 }));
        let mut ctrl = control.unwrap();
        assert_eq!(ctrl.packet_id, u64::from(i == 2));
        let id = ctrl.client_session_id;
        ctrl.server_session_id = 17;
        if i == 0 {
            old = Some(id);
        } else if i == 1 {
            assert_ne!(old, Some(id));
            live = Some((peer, id));
            // Wrong client ID must not advance the new replay window.
            ctrl.client_session_id = old.unwrap();
            ctrl.packet_id = 1000;
            server
                .send_to_with_ctrl(peer, &dest, &ctrl, b"late")
                .await
                .unwrap();
            ctrl.client_session_id = id;
        } else {
            assert_eq!(live, Some((peer, id)));
            ctrl.packet_id = 1;
            server
                .send_to_with_ctrl(peer, &dest, &ctrl, b"duplicate")
                .await
                .unwrap();
        }
        ctrl.packet_id = i as u64;
        server
            .send_to_with_ctrl(peer, &dest, &ctrl, body.to_ascii_uppercase().as_bytes())
            .await
            .unwrap();
    }
    println!("SESSION_OK");
}
