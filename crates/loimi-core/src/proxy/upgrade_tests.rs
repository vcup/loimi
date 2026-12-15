use super::transport::{Node, connect_tcp, connect_udp};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    time::{Duration, timeout},
};
const LIMIT: Duration = Duration::from_secs(4);
const ID: &str = "00010203-0405-0607-0809-0a0b0c0d0e0f";
async fn fixture(protocol: &str) -> (TcpListener, Node) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node=serde_json::from_value(serde_json::json!({
"name":"upgrade","protocol":protocol,"host":"127.0.0.1","port":listener.local_addr().unwrap().port(),
"password":ID,"http_upgrade":true,"ws_host":"edge.invalid","ws_path":"/relay?id=7",
"tls":protocol=="trojan","cipher":(protocol=="vmess").then_some("aes-128-gcm")
})).unwrap();
    (listener, node)
}
async fn upgrade(s: &mut (impl AsyncRead + AsyncWrite + Unpin)) {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        assert!(header.len() < 4096);
        header.push(s.read_u8().await.unwrap());
    }
    let text = String::from_utf8(header).unwrap().to_ascii_lowercase();
    assert!(text.starts_with("get /relay?id=7 http/1.1\r\n"));
    for field in [
        "host: edge.invalid",
        "upgrade: websocket",
        "connection: upgrade",
    ] {
        assert!(text.lines().any(|l| l == field), "{text}");
    }
    assert!(!text.contains("sec-websocket-"));
    assert!(
        timeout(Duration::from_millis(25), s.read_u8())
            .await
            .is_err()
    );
    s.write_all(
        b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
    )
    .await
    .unwrap();
    s.flush().await.unwrap();
}
#[tokio::test]
async fn vless_raw_half_close() {
    let (l, n) = fixture("vless").await;
    let client = async {
        let mut s = connect_tcp(Some(&n), ([192, 0, 2, 1], 443).into(), LIMIT)
            .await
            .unwrap();
        s.write_all(b"hi").await.unwrap();
        s.shutdown().await.unwrap();
        let mut reply = Vec::new();
        s.read_to_end(&mut reply).await.unwrap();
        assert_eq!(reply, b"yes");
    };
    let peer = async {
        let (mut s, _) = l.accept().await.unwrap();
        upgrade(&mut s).await;
        let mut got = Vec::new();
        s.read_to_end(&mut got).await.unwrap();
        let mut expected = vec![0];
        expected.extend(0..16);
        expected.extend([0, 1, 1, 187, 1, 192, 0, 2, 1, 104, 105]);
        assert_eq!(got, expected);
        s.write_all(b"\x00\x00yes").await.unwrap();
    };
    timeout(LIMIT, async { tokio::join!(client, peer) })
        .await
        .unwrap();
}
#[tokio::test]
async fn trojan_tls_udp() {
    use sha2::{Digest, Sha224};
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    };
    let (l, mut node) = fixture("trojan").await;
    let identity = "proxy.invalid";
    node.sni = Some(identity.into());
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

    let dest: std::net::SocketAddr = "[2001:db8::1]:53".parse().unwrap();
    let client = super::tls::with_test_root(der, async {
        let s = connect_udp(Some(&node), dest, LIMIT).await.unwrap();
        s.send(b"hi").await.unwrap();
        let mut buf = [0; 16];
        let n = s.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"hi");
    });
    let peer = async {
        let (socket, _) = l.accept().await.unwrap();
        let mut s = TlsAcceptor::from(std::sync::Arc::new(cfg))
            .accept(socket)
            .await
            .unwrap();
        upgrade(&mut s).await;
        let mut expected = format!("{:x}\r\n\x03", Sha224::digest(ID)).into_bytes();
        let mut addr = vec![4];
        addr.extend([32, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 53]);
        expected.extend(&addr);
        expected.extend(b"\r\n");
        addr.extend(b"\0\x02\r\nhi");
        expected.extend(&addr);
        let mut buf = vec![0; expected.len()];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(buf, expected);
        s.write_all(&addr).await.unwrap();
        s.flush().await.unwrap();
    };
    timeout(LIMIT, async { tokio::join!(client, peer) })
        .await
        .unwrap();
}

// Decode the fixed no-padding IPv4 fixture independently of the client encoder.
#[tokio::test]
async fn vmess_upgrade_target_and_payload() {
    use aes_gcm::{
        Aes128Gcm, KeyInit,
        aead::{Aead, Payload},
    };
    use md5::{Digest as _, Md5};
    use sha2::{Digest as _, Sha256};
    fn hash(labels: &[&[u8]], data: &[u8]) -> Vec<u8> {
        let Some((label, rest)) = labels.split_last() else {
            return Sha256::digest(data).to_vec();
        };
        let mut padded = [0u8; 64];
        padded[..label.len()].copy_from_slice(label);
        let inner = hash(rest, &[&padded.map(|x| x ^ 0x36)[..], data].concat());
        hash(rest, &[&padded.map(|x| x ^ 0x5c)[..], &inner].concat())
    }
    let (l, n) = fixture("vmess").await;
    let client = async {
        let mut s = connect_tcp(Some(&n), ([192, 0, 2, 1], 443).into(), LIMIT)
            .await
            .unwrap();
        s.write_all(b"hi").await.unwrap();
        s.flush().await.unwrap();
    };
    let peer = async {
        let (mut s, _) = l.accept().await.unwrap();
        upgrade(&mut s).await;
        let mut packet = [0u8; 107];
        s.read_exact(&mut packet).await.unwrap();
        let id: [u8; 16] = std::array::from_fn(|i| i as u8);
        let command = Md5::new()
            .chain_update(id)
            .chain_update(b"c48619fe-8f02-49e0-b9e9-edf763e17e21")
            .finalize();
        let aid = &packet[..16];
        let nonce = &packet[34..42];
        let derive = |label: &[u8]| hash(&[b"VMess AEAD KDF", label, aid, nonce], &command);
        let key = derive(b"VMess Header AEAD Key");
        let iv = derive(b"VMess Header AEAD Nonce");
        let header = Aes128Gcm::new_from_slice(&key[..16])
            .unwrap()
            .decrypt(
                iv[..12].try_into().unwrap(),
                Payload {
                    aad: aid,
                    msg: &packet[42..],
                },
            )
            .unwrap();
        assert_eq!(&header[37..45], &[1, 1, 187, 1, 192, 0, 2, 1]);
        let mut first_iv = [0u8; 12];
        first_iv[2..].copy_from_slice(&header[3..13]);
        assert_eq!(s.read_u16().await.unwrap(), 18);
        let mut chunk = [0; 18];
        s.read_exact(&mut chunk).await.unwrap();
        let message = Aes128Gcm::new_from_slice(&header[17..33])
            .unwrap()
            .decrypt(&first_iv.into(), chunk.as_slice())
            .unwrap();
        assert_eq!(message, b"hi");
    };
    timeout(LIMIT, async { tokio::join!(client, peer) })
        .await
        .unwrap();
}
