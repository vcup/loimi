//! EG-06: observe credential isolation at an independent AnyTLS peer.
use super::super::tls;
use super::{Node, Tunnel, connect_tcp};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    server::TlsStream,
};

type Peer = TlsStream<TcpStream>;

async fn frame(peer: &mut Peer) -> (u8, u32, Vec<u8>) {
    loop {
        let cmd = peer.read_u8().await.unwrap();
        let id = peer.read_u32().await.unwrap();
        let mut data = vec![0; peer.read_u16().await.unwrap() as usize];
        peer.read_exact(&mut data).await.unwrap();
        if cmd != 0 {
            return (cmd, id, data);
        }
    }
}

async fn accept(listener: &TcpListener, tls: &TlsAcceptor, password: &str) -> Peer {
    let mut peer = tls
        .accept(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let mut hash = [0; 32];
    peer.read_exact(&mut hash).await.unwrap();
    assert_eq!(hash[..], Sha256::digest(password)[..]);
    let mut padding = vec![0; peer.read_u16().await.unwrap() as usize];
    peer.read_exact(&mut padding).await.unwrap();
    assert_eq!(frame(&mut peer).await.0, 4);
    peer.write_all(b"\x0a\0\0\0\0\0\x03v=2").await.unwrap();
    peer
}

async fn stream(peer: &mut Peer, id: u8, byte: u8) {
    assert_eq!(frame(peer).await, (1, id.into(), vec![]));
    assert_eq!(
        frame(peer).await,
        (2, id.into(), vec![1, 192, 0, 2, 1, 1, 187])
    );
    peer.write_all(&[7, 0, 0, 0, id, 0, 0]).await.unwrap();
    reply(peer, id, byte).await;
}

async fn reply(peer: &mut Peer, id: u8, byte: u8) {
    assert_eq!(frame(peer).await, (2, id.into(), vec![byte]));
    peer.write_all(&[2, 0, 0, 0, id, 0, 1, byte.to_ascii_uppercase()])
        .await
        .unwrap();
}

async fn exchange(flow: &mut dyn Tunnel, byte: u8) {
    flow.write_u8(byte).await.unwrap();
    assert_eq!(flow.read_u8().await.unwrap(), byte.to_ascii_uppercase());
}

#[tokio::test]
#[allow(deprecated)]
async fn anytls_password_rotation_preserves_existing_streams() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let cert = rcgen::generate_simple_self_signed(vec!["proxy.invalid".into()]).unwrap();
    let der = cert.cert.der().clone();
    let config = ServerConfig::builder_with_provider(
        tokio_rustls::rustls::crypto::ring::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![der.clone()],
        PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
    )
    .unwrap();
    let tls = TlsAcceptor::from(std::sync::Arc::new(config));
    let server = async {
        let mut old = accept(&listener, &tls, "old").await;
        stream(&mut old, 1, b'a').await;
        stream(&mut old, 2, b'b').await;
        let mut new = tokio::select! {
            new = accept(&listener, &tls, "new") => new,
            unexpected = frame(&mut old) => panic!("rotated dial used old connection: {unexpected:?}"),
        };
        stream(&mut new, 1, b'c').await;
        reply(&mut old, 1, b'd').await;
        reply(&mut new, 1, b'e').await;
    };
    let client = tls::with_test_root(der, async {
        let mut node: Node = serde_json::from_value(serde_json::json!({
            "name": "same", "host": "127.0.0.1", "port": port,
            "sni": "proxy.invalid", "protocol": "anytls", "password": "old"
        }))
        .unwrap();
        let target = "192.0.2.1:443".parse().unwrap();
        let limit = Duration::from_secs(3);
        let mut old = connect_tcp(Some(&node), target, limit).await.unwrap();
        exchange(&mut *old, b'a').await;
        let mut second = connect_tcp(Some(&node), target, limit).await.unwrap();
        exchange(&mut *second, b'b').await;
        node.password = Some("new".into());
        let mut new = connect_tcp(Some(&node), target, limit).await.unwrap();
        exchange(&mut *new, b'c').await;
        exchange(&mut *old, b'd').await;
        exchange(&mut *new, b'e').await;
    });
    timeout(Duration::from_secs(8), async {
        tokio::join!(server, client);
    })
    .await
    .unwrap();
}
