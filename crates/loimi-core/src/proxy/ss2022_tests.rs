use super::transport::{Node, connect_tcp, connect_udp};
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

const METHODS: [(&str, usize); 3] = [
    ("2022-blake3-aes-128-gcm", 16),
    ("2022-blake3-aes-256-gcm", 32),
    ("2022-blake3-chacha20-poly1305", 32),
];
const LIMIT: Duration = Duration::from_secs(4);
fn fixture(method: &str, size: usize, addr: SocketAddr) -> (ServerConfig, Node) {
    let key = STANDARD.encode(vec![42u8; size]);
    let cfg = ServerConfig::new(addr, key.clone(), method.parse().unwrap()).unwrap();
    let node=serde_json::from_value(serde_json::json!({"name":"loopback","protocol":"shadowsocks","host":addr.ip().to_string(),"port":addr.port(),"cipher":method,"password":key})).unwrap();
    (cfg, node)
}

#[tokio::test]
async fn tcp_round_trip() {
    for (method, size) in METHODS {
        timeout(LIMIT, async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (cfg, node) = fixture(method, size, listener.local_addr().unwrap());
            let target = "[2001:db8::2]:443".parse().unwrap();
            let mut client = connect_tcp(Some(&node), target, LIMIT).await.unwrap();
            client.write_all(b"query").await.unwrap();
            let mut server = ProxyServerStream::from_stream(
                Context::new_shared(ServerType::Server),
                listener.accept().await.unwrap().0,
                cfg.method(),
                cfg.key(),
            );
            assert_eq!(
                server.handshake().await.unwrap(),
                Address::SocketAddress(target)
            );
            let mut buf = [0; 5];
            server.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"query");
            server.write_all(b"reply").await.unwrap();
            client.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"reply");
        })
        .await
        .expect(method);
    }
}

#[tokio::test]
async fn udp_filters_replay_and_wrong_session() {
    for (method, size) in METHODS {
        timeout(LIMIT, async {
            let (cfg, mut node) = fixture(method, size, "127.0.0.1:0".parse().unwrap());
            let server = ProxySocket::bind(Context::new_shared(ServerType::Server), &cfg)
                .await
                .unwrap();
            node.port = server.local_addr().unwrap().port();
            let target = "192.0.2.1:53".parse().unwrap();
            let client = connect_udp(Some(&node), target, LIMIT).await.unwrap();
            let mut buf = [0; 4096];
            client.send(b"one").await.unwrap();
            let (len, peer, dest, _, ctrl) = server.recv_from_with_ctrl(&mut buf).await.unwrap();
            assert_eq!(&buf[..len], b"one");
            assert_eq!(dest, Address::SocketAddress(target));
            let mut ctrl = ctrl.unwrap();
            let id = ctrl.client_session_id;
            let first = ctrl.packet_id;
            assert_eq!(first, 0);
            client.send(b"two").await.unwrap();
            let (len, _, _, _, next) = server.recv_from_with_ctrl(&mut buf).await.unwrap();
            assert_eq!(&buf[..len], b"two");
            let next = next.unwrap();
            assert_eq!(next.client_session_id, id);
            assert_eq!(next.packet_id, first + 1);
            ctrl.server_session_id = 17;
            ctrl.packet_id = 1000;
            let unrelated = Address::SocketAddress("192.0.2.2:53".parse().unwrap());
            server
                .send_to_with_ctrl(peer, &unrelated, &ctrl, b"unrelated")
                .await
                .unwrap();
            for (client_id, packet_id, payload) in [
                (id, 1, "first"),
                (id, 1, "first"),
                (id ^ 1, 2, "foreign"),
                (id, 3, "last"),
            ] {
                ctrl.client_session_id = client_id;
                ctrl.packet_id = packet_id;
                server
                    .send_to_with_ctrl(peer, &dest, &ctrl, payload.as_bytes())
                    .await
                    .unwrap();
            }
            for expected in ["first", "last"] {
                let n = client.recv(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], expected.as_bytes(), "{method}");
            }
        })
        .await
        .expect(method);
    }
}
