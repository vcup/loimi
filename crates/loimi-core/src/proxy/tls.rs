//! TLS to an upstream proxy. Authenticate before sending any proxy credentials.
use super::transport::{Node, Tunnel};
use std::{
    io,
    sync::{Arc, LazyLock},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};

// The workspace selects ring. rustls deprecates this provider because it lacks
// post-quantum key exchange; certificate and hostname verification remain enabled.
#[allow(deprecated)]
fn provider() -> Arc<tokio_rustls::rustls::crypto::CryptoProvider> {
    Arc::new(tokio_rustls::rustls::crypto::ring::default_provider())
}

fn connector(roots: RootCertStore) -> TlsConnector {
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("ring supports TLS 1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
}

static PUBLIC: LazyLock<TlsConnector> = LazyLock::new(|| {
    connector(RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ))
});

pub(super) async fn wrap(stream: Box<dyn Tunnel>, node: &Node) -> io::Result<Box<dyn Tunnel>> {
    #[cfg(test)]
    if let Ok(test) = TEST_CONNECTOR.try_with(Clone::clone) {
        return handshake(&test, stream, node).await;
    }
    handshake(&PUBLIC, stream, node).await
}

#[cfg(test)]
tokio::task_local! {static TEST_CONNECTOR:TlsConnector;}
#[cfg(test)]
pub(super) async fn with_test_root<T>(
    cert: tokio_rustls::rustls::pki_types::CertificateDer<'static>,
    future: impl Future<Output = T>,
) -> T {
    let mut roots = RootCertStore::empty();
    roots.add(cert).unwrap();
    TEST_CONNECTOR.scope(connector(roots), future).await
}
async fn handshake(
    connector: &TlsConnector,
    stream: Box<dyn Tunnel>,
    node: &Node,
) -> io::Result<Box<dyn Tunnel>> {
    let name = ServerName::try_from(node.sni.as_deref().unwrap_or(&node.host))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid upstream TLS identity"))?
        .to_owned();
    if node.grpc_service.is_none() && node.alpn.is_empty() {
        return Ok(Box::new(connector.connect(name, stream).await?));
    }
    let mut config = connector.config().as_ref().clone();
    config.alpn_protocols = if node.grpc_service.is_some() {
        vec![b"h2".to_vec()]
    } else {
        node.alpn.iter().map(|p| p.as_bytes().to_vec()).collect()
    };
    let config = Arc::new(config);
    let tls = TlsConnector::from(config.clone())
        .connect(name, stream)
        .await?;
    if !tls
        .get_ref()
        .1
        .alpn_protocol()
        .is_some_and(|selected| config.alpn_protocols.iter().any(|p| p == selected))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Box::new(tls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::{Duration, timeout},
    };
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    };

    #[tokio::test]
    async fn explicit_alpn_requires_agreement_and_trust() {
        let cert = rcgen::generate_simple_self_signed(vec!["proxy.example".into()]).unwrap();
        let der = cert.cert.der().clone();
        let mut roots = RootCertStore::empty();
        roots.add(der.clone()).unwrap();
        let trusted = connector(roots);
        let server = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![der],
                PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
            )
            .unwrap();
        let node:Node=serde_json::from_str(r#"{"name":"fixture","protocol":"trojan","host":"proxy.example","port":443,"alpn":["h2","http/1.1"]}"#).unwrap();
        for (protocol, trust, success) in [
            (Some("http/1.1"), true, true),
            (Some("h2"), true, true),
            (None, true, false),
            (Some("other"), true, false),
            (Some("h2"), false, false),
        ] {
            let mut cfg = server.clone();
            cfg.alpn_protocols = protocol
                .into_iter()
                .map(|s| s.as_bytes().to_vec())
                .collect();
            let acceptor = TlsAcceptor::from(Arc::new(cfg));
            let (client, peer) = tokio::io::duplex(16384);
            let (result, remote) = tokio::join!(
                handshake(
                    if trust { &trusted } else { &PUBLIC },
                    Box::new(client),
                    &node
                ),
                acceptor.accept(peer)
            );
            assert_eq!(result.is_ok(), success, "{protocol:?} trust={trust}");
            if success {
                assert_eq!(
                    remote.unwrap().get_ref().1.alpn_protocol(),
                    protocol.map(str::as_bytes)
                );
            }
        }
    }
    #[tokio::test]
    async fn https_connect_reads_response_after_write_shutdown() {
        https_close(Close::Client).await;
    }

    #[tokio::test]
    async fn https_connect_upload_after_peer_shutdown() {
        https_close(Close::Server).await;
    }

    #[tokio::test]
    async fn https_connect_reports_truncated_response() {
        https_close(Close::Truncated).await;
    }

    enum Close {
        Client,
        Server,
        Truncated,
    }

    async fn https_close(close: Close) {
        let cert = rcgen::generate_simple_self_signed(vec!["proxy.example".into()]).unwrap();
        let der = cert.cert.der().clone();
        let cfg = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![der.clone()],
                PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(cfg));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut node: Node = serde_json::from_str(r#"{"name":"fixture","protocol":"https","host":"127.0.0.1","port":443,"sni":"proxy.example"}"#).unwrap();
        node.port = listener.local_addr().unwrap().port();
        let limit = Duration::from_secs(4);
        let client = with_test_root(der, async {
            let mut stream = super::super::transport::connect_tcp(
                Some(&node),
                "[2001:db8::1]:443".parse().unwrap(),
                limit,
            )
            .await
            .unwrap();
            if matches!(close, Close::Truncated) {
                let mut reply = Vec::new();
                let error = stream.read_to_end(&mut reply).await.unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
                assert_eq!(reply, b"partial");
                return;
            }
            if matches!(close, Close::Server) {
                let mut reply = Vec::new();
                stream.read_to_end(&mut reply).await.unwrap();
                assert_eq!(reply, b"early response");
                stream.write_all(b"late upload").await.unwrap();
                stream.shutdown().await.unwrap();
                return;
            }
            stream.write_all(b"request").await.unwrap();
            stream.shutdown().await.unwrap();
            let mut result = Vec::new();
            stream.read_to_end(&mut result).await.unwrap();
            assert_eq!(result, b"late response");
        });
        let server = async {
            let mut stream = acceptor
                .accept(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            assert_eq!(stream.get_ref().1.server_name(), Some("proxy.example"));
            let expected = b"CONNECT [2001:db8::1]:443 HTTP/1.1\r\nHost: [2001:db8::1]:443\r\n\r\n";
            let mut header = vec![0; expected.len()];
            stream.read_exact(&mut header).await.unwrap();
            assert_eq!(header, expected);
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            if matches!(close, Close::Truncated) {
                stream.write_all(b"partial").await.unwrap();
                stream.flush().await.unwrap();
                stream.get_mut().0.shutdown().await.unwrap();
                return;
            }
            if matches!(close, Close::Server) {
                stream.write_all(b"early response").await.unwrap();
                stream.shutdown().await.unwrap();
                let mut upload = Vec::new();
                stream.read_to_end(&mut upload).await.unwrap();
                assert_eq!(upload, b"late upload");
                return;
            }
            let mut request = Vec::new();
            stream.read_to_end(&mut request).await.unwrap();
            assert_eq!(request, b"request");
            stream.write_all(b"late response").await.unwrap();
            stream.shutdown().await.unwrap();
        };
        timeout(limit, async {
            tokio::join!(client, server);
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn verifies_chain_and_proxy_identity() {
        let identity = "upstream.example";
        let cert = rcgen::generate_simple_self_signed(vec![identity.into()]).unwrap();
        let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        let der = cert.cert.der().clone();
        let mut roots = RootCertStore::empty();
        roots.add(der.clone()).unwrap();
        let trusted = connector(roots);
        let cfg = ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .expect("ring supports TLS 1.3")
            .with_no_client_auth()
            .with_single_cert(vec![der], key.into())
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(cfg));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut node: Node = serde_json::from_str(
            r#"{"name":"fixture","protocol":"https","host":"127.0.0.1","port":443}"#,
        )
        .unwrap();
        for (sni, public, succeeds) in [
            (None, false, false),
            (Some(identity), true, false),
            (Some(identity), false, true),
        ] {
            node.sni = sni.map(String::from);
            let socket = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let (remote, _) = listener.accept().await.unwrap();
            let client = async {
                let stream = Box::new(socket);
                if public {
                    wrap(stream, &node).await
                } else {
                    handshake(&trusted, stream, &node).await
                }
            };
            let (client, server) = timeout(Duration::from_secs(3), async {
                tokio::join!(client, acceptor.accept(remote))
            })
            .await
            .unwrap();
            if succeeds {
                let mut server = server.unwrap();
                assert_eq!(server.get_ref().1.server_name(), Some(identity));
                client.unwrap().write_all(b"ok").await.unwrap();
                let mut buf = [0; 2];
                server.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"ok");
            } else {
                assert_eq!(client.err().unwrap().kind(), io::ErrorKind::InvalidData);
                assert!(server.is_err());
            }
        }
    }
}
