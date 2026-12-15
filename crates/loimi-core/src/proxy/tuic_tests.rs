//! A Quinn peer that decodes TUIC v5 commands without the client codec.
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
const ID: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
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
    let node=serde_json::from_value(serde_json::json!({"name":"fixture","protocol":"tuic","host":"127.0.0.1","port":endpoint.local_addr().unwrap().port(),"sni":"proxy.invalid","username":"00010203-0405-0607-0809-0a0b0c0d0e0f","password":"test"})).unwrap();
    (endpoint, node, root)
}
async fn accept(endpoint: &Endpoint) -> Connection {
    let conn = endpoint.accept().await.unwrap().await.unwrap();
    let handshake = conn
        .handshake_data()
        .unwrap()
        .downcast::<HandshakeData>()
        .unwrap();
    assert_eq!(handshake.protocol.as_deref(), Some(&b"h3"[..]));
    assert_eq!(handshake.server_name.as_deref(), Some("proxy.invalid"));
    let auth = conn
        .accept_uni()
        .await
        .unwrap()
        .read_to_end(50)
        .await
        .unwrap();
    let mut token = [0; 32];
    conn.export_keying_material(&mut token, &ID, b"test")
        .unwrap();
    assert_eq!(&auth[..2], &[5, 0]);
    assert_eq!(&auth[2..18], &ID);
    assert_eq!(&auth[18..], &token);
    conn
}
#[tokio::test]
async fn tcp_authenticated_half_close() {
    let (endpoint, node, root) = server();
    timeout(
        LIMIT,
        with_test_root(root, async {
            for target in ["192.0.2.1:443", "[2001:db8::1]:443"] {
                let target: std::net::SocketAddr = target.parse().unwrap();
                let (stream, conn) =
                    tokio::join!(connect_tcp(Some(&node), target, LIMIT), accept(&endpoint));
                let mut stream = stream.unwrap();
                tokio::time::sleep(Duration::from_millis(1400)).await;
                assert_eq!(&conn.read_datagram().await.unwrap()[..], &[5, 4]);
                stream.write_all(b"query").await.unwrap();
                stream.shutdown().await.unwrap();

                let (mut tx, mut rx) = conn.accept_bi().await.unwrap();
                let mut expected = vec![5, 1];
                match target.ip() {
                    std::net::IpAddr::V4(ip) => {
                        expected.push(1);
                        expected.extend(ip.octets())
                    }
                    std::net::IpAddr::V6(ip) => {
                        expected.push(2);
                        expected.extend(ip.octets())
                    }
                };
                expected.extend(443u16.to_be_bytes());
                expected.extend(b"query");
                assert_eq!(rx.read_to_end(64).await.unwrap(), expected);
                tx.write_all(b"reply").await.unwrap();
                tx.finish().unwrap();
                let mut buf = Vec::new();
                stream.read_to_end(&mut buf).await.unwrap();
                assert_eq!(buf, b"reply");
                drop(stream);
                assert!(matches!(
                    conn.closed().await,
                    quinn::ConnectionError::ApplicationClosed(_)
                ));
            }
        }),
    )
    .await
    .unwrap();
}
#[tokio::test]
async fn native_datagrams_filter_foreign_associations_and_sources() {
    let (endpoint, node, root) = server();
    timeout(
        LIMIT,
        with_test_root(root, async {
            let (session, conn) = tokio::join!(
                connect_udp(Some(&node), "192.0.2.1:53".parse().unwrap(), LIMIT),
                accept(&endpoint)
            );
            let session = session.unwrap();
            session.send(b"abc").await.unwrap();

            let packet = conn.read_datagram().await.unwrap();
            assert_eq!(&packet[..2], &[5, 2]);
            assert_eq!(
                &packet[6..],
                b"\x01\x00\x00\x03\x01\xc0\x00\x02\x01\x00\x35abc"
            );
            for (i, data) in [b"bad", b"err", b"yes"].into_iter().enumerate() {
                let mut response = packet.to_vec();
                response[5] = i as u8;
                response[17..].copy_from_slice(data);
                if i == 0 {
                    response[2] ^= 1;
                }
                if i == 1 {
                    response[14] ^= 1;
                }
                conn.send_datagram(response.into()).unwrap();
            }
            let mut buf = [0; 64];
            let n = session.recv(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], b"yes");
        }),
    )
    .await
    .unwrap();
}
