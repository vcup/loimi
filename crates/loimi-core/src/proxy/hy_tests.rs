//! A Quinn peer that decodes Hysteria 2 commands without the client codec.
use super::{
    quic_client::with_test_root,
    transport::{Node, connect_tcp, connect_udp},
};
use quinn::{
    Connection, Endpoint,
    crypto::rustls::{HandshakeData, QuicServerConfig},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
use tokio_rustls::rustls::{
    self,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
const LIMIT: Duration = Duration::from_secs(5);
#[allow(deprecated)]
fn server() -> (Endpoint, Node, CertificateDer<'static>) {
    let cert = rcgen::generate_simple_self_signed(vec!["proxy.invalid".into()]).unwrap();
    let root = cert.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![root.clone()], key.into())
    .unwrap();
    tls.alpn_protocols = vec![b"h3".to_vec()];
    let mut config =
        quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
    Arc::get_mut(&mut config.transport)
        .unwrap()
        .max_idle_timeout(Some(quinn::VarInt::from_u32(1000).into()));
    let endpoint = Endpoint::server(config, "127.0.0.1:0".parse().unwrap()).unwrap();
    let node=serde_json::from_value(serde_json::json!({"name":"fixture","protocol":"hysteria2","host":"127.0.0.1","port":endpoint.local_addr().unwrap().port(),"sni":"proxy.invalid","password":"test"})).unwrap();
    (endpoint, node, root)
}
async fn accept(
    endpoint: &Endpoint,
    status: u16,
    udp: bool,
) -> (
    Connection,
    h3::server::Connection<h3_quinn::Connection, bytes::Bytes>,
) {
    let conn = endpoint.accept().await.unwrap().await.unwrap();
    let handshake = conn
        .handshake_data()
        .unwrap()
        .downcast::<HandshakeData>()
        .unwrap();
    assert_eq!(handshake.protocol.as_deref(), Some(&b"h3"[..]));
    assert_eq!(handshake.server_name.as_deref(), Some("proxy.invalid"));
    let mut h3 = h3::server::Connection::new(h3_quinn::Connection::new(conn.clone()))
        .await
        .unwrap();
    let resolver = h3.accept().await.unwrap().unwrap();
    let (req, mut stream) = resolver.resolve_request().await.unwrap();
    assert_eq!(req.method(), http::Method::POST);
    assert_eq!(req.uri().authority().unwrap().as_str(), "hysteria");
    assert_eq!(req.uri().path(), "/auth");
    assert!(req.headers()["hysteria-auth"] == "test");
    assert_eq!(req.headers()["hysteria-cc-rx"], "0");
    let response = http::Response::builder()
        .status(status)
        .header("hysteria-udp", if udp { "true" } else { "false" })
        .header("hysteria-cc-rx", "auto")
        .body(())
        .unwrap();
    stream.send_response(response).await.unwrap();
    stream.finish().await.unwrap();
    (conn, h3)
}

#[tokio::test]
async fn only_233_with_udp_enables_datagrams() {
    for (status, udp) in [(200, true), (233, false)] {
        let (endpoint, node, root) = server();
        timeout(
            LIMIT,
            with_test_root(root, async {
                let (result, (_conn, _h3)) = tokio::join!(
                    connect_udp(Some(&node), "192.0.2.1:53".parse().unwrap(), LIMIT),
                    accept(&endpoint, status, udp)
                );
                assert!(result.is_err());
            }),
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn tcp_response_and_half_close() {
    let (endpoint, node, root) = server();
    timeout(
        LIMIT,
        with_test_root(root, async {
            let peer = async {
                let (conn, _h3) = accept(&endpoint, 233, false).await;
                let (mut tx, mut rx) = conn.accept_bi().await.unwrap();
                let mut header = [0; 3];
                rx.read_exact(&mut header).await.unwrap();
                assert_eq!(&header[..2], &[0x44, 1]);
                let mut addr = vec![0; header[2] as usize];
                rx.read_exact(&mut addr).await.unwrap();
                assert_eq!(addr, b"[2001:db8::1]:443");
                let first = rx.read_u8().await.unwrap();
                let n = match first >> 6 {
                    0 => first as usize,
                    1 => ((first as usize & 63) << 8) | rx.read_u8().await.unwrap() as usize,
                    _ => panic!("invalid padding length"),
                };
                assert!(n <= 4096);
                rx.read_exact(&mut vec![0; n]).await.unwrap();
                tx.write_all(b"\0\x02ok\x03pad").await.unwrap();
                assert_eq!(rx.read_to_end(32).await.unwrap(), b"query");
                assert!(conn.stats().frame_rx.ping > 0);
                tx.write_all(b"reply").await.unwrap();
                tx.finish().unwrap();
                (conn, _h3)
            };
            let client = async {
                let mut s = connect_tcp(Some(&node), "[2001:db8::1]:443".parse().unwrap(), LIMIT)
                    .await
                    .unwrap();
                tokio::time::sleep(Duration::from_millis(1400)).await;
                s.write_all(b"query").await.unwrap();
                s.shutdown().await.unwrap();
                let mut buf = Vec::new();
                s.read_to_end(&mut buf).await.unwrap();
                assert_eq!(buf, b"reply");
            };
            tokio::join!(peer, client);
        }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn udp_native_reordered_response() {
    let (endpoint, node, root) = server();
    timeout(
        LIMIT,
        with_test_root(root, async {
            let (result, (conn, _h3)) = tokio::join!(
                connect_udp(Some(&node), "192.0.2.1:53".parse().unwrap(), LIMIT),
                accept(&endpoint, 233, true)
            );
            let session = result.unwrap();
            tokio::time::sleep(Duration::from_millis(1400)).await;
            session.send(b"abc").await.unwrap();
            let pkt = conn.read_datagram().await.unwrap();
            assert!(conn.stats().frame_rx.ping > 0);
            assert_eq!(&pkt[6..], b"\0\x01\x0c192.0.2.1:53abc");
            for (id, body) in [(1, "ply"), (0, "re")] {
                let mut frag = pkt[..21].to_vec();
                frag[6] = id;
                frag[7] = 2;
                frag.extend_from_slice(body.as_bytes());
                conn.send_datagram(frag.into()).unwrap();
            }
            let mut buf = [0; 32];
            let n = session.recv(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"reply");
        }),
    )
    .await
    .unwrap();
}
