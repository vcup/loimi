use super::transport::{Node, connect_tcp};
use sha2::{Digest, Sha224};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    time::{Duration, timeout},
};
const ID: &str = "00010203-0405-0607-0809-0a0b0c0d0e0f";
const LIMIT: Duration = Duration::from_secs(5);
async fn fixture(tls: bool) -> (TcpListener, Node) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let protocol = if tls { "trojan" } else { "vless" };
    let node = serde_json::from_value(serde_json::json!({
    "protocol":protocol,"host":"127.0.0.1","port":listener.local_addr().unwrap().port(),
    "name":"fixture","password":ID,"tls":tls,"grpc_service":"test.Tunnel"
    }))
    .unwrap();
    (listener, node)
}
async fn client(n: &Node) {
    let mut stream = connect_tcp(Some(n), ([192, 0, 2, 1], 443).into(), LIMIT)
        .await
        .unwrap();
    stream.write_all(b"ping").await.unwrap();
    stream.shutdown().await.unwrap();
    let mut got = Vec::new();
    stream.read_to_end(&mut got).await.unwrap();
    assert_eq!(got, b"pong");
}
async fn peer(io: impl AsyncRead + AsyncWrite + Unpin, tls: bool) {
    let mut conn = h2::server::handshake(io).await.unwrap();
    let (req, mut respond) = conn.accept().await.unwrap().unwrap();
    assert_eq!(req.method(), http::Method::POST);
    assert_eq!(
        req.uri().path_and_query().unwrap().as_str(),
        "/test.Tunnel/Tun"
    );
    assert_eq!(
        req.uri().authority().unwrap().as_str(),
        if tls { "proxy.invalid" } else { "127.0.0.1" }
    );
    assert_eq!(
        req.uri().scheme_str(),
        Some(if tls { "https" } else { "http" })
    );
    assert_eq!(req.headers()["content-type"], "application/grpc");
    assert_eq!(req.headers()["te"], "trailers");
    let response = http::Response::builder()
        .header("content-type", "application/grpc")
        .body(())
        .unwrap();
    let mut send = respond.send_response(response, false).unwrap();
    let mut body = req.into_body();
    let exchange = async {
        // Wait for request END_STREAM before sending any tunneled bytes.
        let mut wire = Vec::new();
        while let Some(chunk) = body.data().await {
            wire.extend(chunk.unwrap());
        }
        let mut data = Vec::new();
        let mut rest = wire.as_slice();
        while !rest.is_empty() {
            assert_eq!(rest[0], 0);
            let len = u32::from_be_bytes(rest[1..5].try_into().unwrap()) as usize;
            let message = &rest[5..5 + len];
            assert_eq!(message[0], 10);
            assert_eq!(usize::from(message[1]), len - 2);
            data.extend_from_slice(&message[2..]);
            rest = &rest[5 + len..];
        }
        let mut expected = if tls {
            format!("{:x}\r\n\x01\x01", Sha224::digest(ID)).into_bytes()
        } else {
            let mut head = vec![0];
            head.extend(0..16);
            head.extend([0, 1, 1, 187, 1]);
            head
        };
        expected.extend([192, 0, 2, 1]);
        if tls {
            expected.extend([1, 187, 13, 10]);
        }
        expected.extend(b"ping");
        assert_eq!(data, expected);
        let reply: &[u8] = if tls { b"pong" } else { b"\x00\x00pong" };
        for part in reply.chunks(3) {
            let mut frame = vec![0, 0, 0, 0, part.len() as u8 + 2, 10, part.len() as u8];
            frame.extend(part);
            for byte in frame {
                send.send_data(vec![byte].into(), false).unwrap();
            }
        }
        let mut trailers = http::HeaderMap::new();
        trailers.insert("grpc-status", "0".parse().unwrap());
        send.send_trailers(trailers).unwrap();
    };
    tokio::select! {_=exchange=>{},extra=conn.accept()=>panic!("unexpected extra stream or disconnect: {extra:?}")}
    // Drive queued DATA and trailers until the client drops the single RPC.
    // TLS may end without close_notify once the client has consumed the trailers.
    if let Some(Ok(_)) = conn.accept().await {
        panic!("unexpected second RPC");
    }
}
#[tokio::test]
async fn vless_h2_half_close() {
    let (l, n) = fixture(false).await;
    let server = async { peer(l.accept().await.unwrap().0, false).await };
    timeout(LIMIT, async { tokio::join!(client(&n), server) })
        .await
        .unwrap();
}
#[tokio::test]
async fn trojan_tls_h2_half_close() {
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    };
    let (l, mut node) = fixture(true).await;
    let identity = "proxy.invalid";
    node.sni = Some(identity.into());
    let cert = rcgen::generate_simple_self_signed(vec![identity.into()]).unwrap();
    let der = cert.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    #[allow(deprecated)]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let mut cfg = ServerConfig::builder_with_provider(provider.into())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der.clone()], key.into())
        .unwrap();

    cfg.alpn_protocols = vec![b"h2".to_vec()];
    let server = async {
        let tls = TlsAcceptor::from(std::sync::Arc::new(cfg))
            .accept(l.accept().await.unwrap().0)
            .await
            .unwrap();
        assert_eq!(tls.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
        peer(tls, true).await;
    };
    let c = super::tls::with_test_root(der, client(&node));
    timeout(LIMIT, async { tokio::join!(c, server) })
        .await
        .unwrap();
}
