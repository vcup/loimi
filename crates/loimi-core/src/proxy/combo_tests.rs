use super::transport::{Node, connect_tcp, connect_udp};
use futures::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{Duration, timeout},
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};
const LIMIT: Duration = Duration::from_secs(4);
async fn fixture() -> (TcpListener, Node) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node=serde_json::from_value(serde_json::json!({"name":"fixture","host":"127.0.0.1","port":listener.local_addr().unwrap().port(),"protocol":"vless","password":"00010203-0405-0607-0809-0a0b0c0d0e0f","tls":false,"ws_host":"edge.invalid","ws_path":"/relay?id=7"})).unwrap();
    (listener, node)
}
async fn peer(listener: TcpListener, suffix: &[u8], replies: &[&[u8]]) {
    let (socket, _) = listener.accept().await.unwrap();
    let mut expected = vec![0];
    expected.extend(0..16);
    expected.push(0);
    expected.extend(suffix);
    exchange(socket, &expected, replies).await;
}
async fn exchange(
    socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    expected: &[u8],
    replies: &[&[u8]],
) {
    let mut ws = accept_hdr_async(socket, |req: &Request, res: Response| {
        assert_eq!(req.headers()["host"], "edge.invalid");
        assert_eq!(req.uri().path_and_query().unwrap().as_str(), "/relay?id=7");
        Ok(res)
    })
    .await
    .unwrap();
    let mut got = Vec::new();
    while got.len() < expected.len() {
        let Message::Binary(chunk) = ws.next().await.unwrap().unwrap() else {
            panic!("binary message expected")
        };
        got.extend_from_slice(&chunk);
    }
    assert_eq!(got, expected);
    for reply in replies {
        ws.send(Message::binary(reply.to_vec())).await.unwrap();
    }
}
#[tokio::test]
async fn vless_ws_tcp() {
    let (listener, node) = fixture().await;
    let client = tcp_client(node);
    let server = peer(
        listener,
        &[1, 1, 187, 1, 192, 0, 2, 1, 104, 105],
        &[b"\x00", b"\x02abyes"],
    );
    timeout(LIMIT, async { tokio::join!(client, server) })
        .await
        .unwrap();
}
#[tokio::test]
async fn vless_ws_udp() {
    let (listener, node) = fixture().await;
    let client = udp_client(node);
    let server = peer(
        listener,
        &[
            2, 0, 53, 3, 0x20, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 104, 105, 0,
            1, 33,
        ],
        &[b"\x00\x00\x00", b"\x03one\x00\x03two"],
    );
    timeout(LIMIT, async { tokio::join!(client, server) })
        .await
        .unwrap();
}
async fn tcp_client(node: Node) {
    let mut s = connect_tcp(Some(&node), "192.0.2.1:443".parse().unwrap(), LIMIT)
        .await
        .unwrap();
    s.write_all(b"hi").await.unwrap();
    s.flush().await.unwrap();
    let mut reply = [0; 3];
    s.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"yes");
}
async fn udp_client(node: Node) {
    let s = connect_udp(Some(&node), "[2001:db8::1]:53".parse().unwrap(), LIMIT)
        .await
        .unwrap();
    s.send(b"hi").await.unwrap();
    s.send(b"!").await.unwrap();
    let mut buf = [0; 16];
    for expected in [&b"one"[..], b"two"] {
        let n = s.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], expected);
    }
}
#[tokio::test]
async fn anytls_reuses_one_authenticated_connection() {
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    };
    let (listener, mut node) = fixture().await;
    node.protocol = super::transport::Protocol::Anytls;
    node.tls = Some(true);
    let identity = "proxy.invalid";
    node.sni = Some(identity.to_owned());
    let cert = rcgen::generate_simple_self_signed(vec![identity.into()]).unwrap();
    let der = cert.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    #[allow(deprecated)]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let cfg = ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der.clone()], key.into())
        .unwrap();
    node.ws_host = None;
    node.ws_path = None;
    let client = super::tls::with_test_root(der, async {
        let mut streams = vec![];
        for port in [80, 443] {
            let mut stream = connect_tcp(Some(&node), ([192, 0, 2, 1], port).into(), LIMIT)
                .await
                .unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), port as u8);
            streams.push(stream);
        }
    });
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut s = TlsAcceptor::from(std::sync::Arc::new(cfg))
            .accept(socket)
            .await
            .unwrap();
        s.read_exact(&mut [0; 64]).await.unwrap();
        use super::any_frame::{frame, read};
        assert_eq!(read(&mut s).await.unwrap().0, 4);
        for (id, port) in [(1, 80u16), (2, 443)] {
            loop {
                let f = read(&mut s).await.unwrap();
                if f.0 != 0 {
                    assert_eq!(f, (1, id, vec![]));
                    break;
                }
            }
            let (_, stream, address) = read(&mut s).await.unwrap();
            assert_eq!(stream, id);
            assert_eq!(&address[5..], &port.to_be_bytes());
            s.write_all(&frame(2, id, &[port as u8]).unwrap())
                .await
                .unwrap();
        }
    };
    timeout(LIMIT, async { tokio::join!(client, server) })
        .await
        .unwrap();
}
async fn trojan(udp: bool) {
    use sha2::{Digest, Sha224};
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    };
    let (listener, mut node) = fixture().await;
    node.protocol = super::transport::Protocol::Trojan;
    node.tls = Some(true);
    let identity = "proxy.invalid";
    node.sni = Some(identity.to_owned());
    let cert = rcgen::generate_simple_self_signed(vec![identity.into()]).unwrap();
    let der = cert.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    #[allow(deprecated)]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let cfg = ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der.clone()], key.into())
        .unwrap();
    let auth = Sha224::digest(node.password.as_ref().unwrap().as_bytes());
    let client = super::tls::with_test_root(der, async {
        if udp {
            udp_client(node).await
        } else {
            tcp_client(node).await
        }
    });
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let stream = TlsAcceptor::from(std::sync::Arc::new(cfg))
            .accept(socket)
            .await
            .unwrap();
        assert_eq!(stream.get_ref().1.server_name(), Some(identity));
        let mut expected = format!("{auth:x}\r\n").into_bytes();
        if udp {
            let addr = [
                4, 0x20, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 53,
            ];
            expected.push(3);
            expected.extend(addr);
            expected.extend(b"\r\n");
            for payload in [&b"hi"[..], b"!"] {
                expected.extend(addr);
                expected.extend((payload.len() as u16).to_be_bytes());
                expected.extend(b"\r\n");
                expected.extend(payload);
            }
            let replies = [&addr[..], b"\x00\x03\r\none", &addr, b"\x00\x03\r\ntwo"].concat();
            exchange(stream, &expected, &[&replies[..20], &replies[20..]]).await;
        } else {
            expected.extend([1, 1, 192, 0, 2, 1, 1, 187]);
            expected.extend(b"\r\nhi");
            exchange(stream, &expected, &[b"y", b"es"]).await;
        }
    };
    timeout(LIMIT, async { tokio::join!(client, server) })
        .await
        .unwrap();
}
#[tokio::test]
async fn trojan_ws_tcp() {
    trojan(false).await;
}
#[tokio::test]
async fn trojan_ws_udp() {
    trojan(true).await;
}
