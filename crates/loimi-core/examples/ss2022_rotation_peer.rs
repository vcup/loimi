//! Guest-only SS2022 endpoint pair for a simultaneous TCP/UDP key rotation.
use base64::{Engine, engine::general_purpose::STANDARD};
use shadowsocks::{
    ProxySocket, ServerConfig,
    config::ServerType,
    context::Context,
    relay::{socks5::Address, tcprelay::proxy_stream::ProxyServerStream},
};
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{Duration, timeout},
};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let method = std::env::args().nth(1).unwrap();
    let size = if method.ends_with("aes-128-gcm") {
        16
    } else {
        32
    };
    let target = Address::SocketAddress(match std::env::args().nth(2).as_deref() {
        Some("v4") => "10.13.0.200:9090".parse().unwrap(),
        Some("v6") => "[2001:db8:2::1]:9090".parse().unwrap(),
        _ => panic!("expected v4 or v6"),
    });
    let listener = TcpListener::bind("127.0.0.1:3100").await.unwrap();
    let mut keys = Vec::new();
    let mut sockets = Vec::new();
    for i in [0u8, 1] {
        let config = ServerConfig::new(
            SocketAddr::from(([127, 0, 0, 1], 3101 + u16::from(i))),
            STANDARD.encode(vec![42 + i; size]),
            method.parse().unwrap(),
        )
        .unwrap();
        sockets.push(
            ProxySocket::bind(Context::new_shared(ServerType::Server), &config)
                .await
                .unwrap(),
        );
        keys.push(config);
    }
    println!("READY");
    let tcp = async {
        let mut streams = Vec::new();
        for (i, body) in b"abcd".iter().enumerate() {
            if let Some(key) = keys.get(i) {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = ProxyServerStream::from_stream(
                    Context::new_shared(ServerType::Server),
                    stream,
                    key.method(),
                    key.key(),
                );
                assert_eq!(stream.handshake().await.unwrap(), target);
                streams.push(stream);
            }
            let stream = &mut streams[i % 2];
            assert_eq!(stream.read_u8().await.unwrap(), *body);
            stream.write_u8(body.to_ascii_uppercase()).await.unwrap();
        }
    };
    let udp = async {
        let mut buf = [0; 4096];
        let mut ids = Vec::new();
        let mut delayed = None;
        for (i, body) in ["old", "new", "again", "last"].into_iter().enumerate() {
            let socket = &sockets[i % 2];
            let (len, peer, dest, _, ctrl) = socket.recv_from_with_ctrl(&mut buf).await.unwrap();
            assert_eq!(dest, target);
            assert_eq!(&buf[..len], body.as_bytes());
            let mut ctrl = ctrl.unwrap();
            assert_eq!(ctrl.packet_id, (i / 2) as u64);
            if i < 2 {
                assert!(!ids.contains(&ctrl.client_session_id));
                ids.push(ctrl.client_session_id);
            } else {
                assert_eq!(ids[i % 2], ctrl.client_session_id);
            }
            // Reuse the reply sequence across keys to exercise per-session replay isolation.
            ctrl.server_session_id = 17;
            if i == 0 {
                delayed = Some((peer, ctrl));
                continue;
            }
            socket
                .send_to_with_ctrl(peer, &target, &ctrl, body.to_ascii_uppercase().as_bytes())
                .await
                .unwrap();
            if i == 1 {
                let (old_peer, old_ctrl) = delayed.take().unwrap();
                sockets[0]
                    .send_to_with_ctrl(old_peer, &target, &old_ctrl, b"OLD")
                    .await
                    .unwrap();
            }
        }
    };
    timeout(Duration::from_secs(30), async {
        tokio::join!(tcp, udp);
    })
    .await
    .unwrap();
    println!("ROTATION_PEER_OK");
}
