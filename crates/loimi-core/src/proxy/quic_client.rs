//! One QUIC endpoint per upstream connection. Never rebind or share it across exits.
use super::{egress, transport::Node};
use quinn::{
    Connection, Endpoint,
    crypto::rustls::{HandshakeData, QuicClientConfig},
};
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, LazyLock},
};
use tokio_rustls::rustls::{self, RootCertStore};

use std::time::Duration;
pub(super) const KEEP_ALIVE: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(10)
};
pub(super) struct Tcp<G> {
    pub(super) inner: tokio::io::Join<quinn::RecvStream, quinn::SendStream>,
    pub(super) _owner: G,
}
use std::{
    pin::Pin,
    task::{Context, Poll},
};
impl<G: Unpin> tokio::io::AsyncRead for Tcp<G> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl<G: Unpin> tokio::io::AsyncWrite for Tcp<G> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

static PUBLIC: LazyLock<Arc<RootCertStore>> = LazyLock::new(|| {
    Arc::new(RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ))
});
#[cfg(test)]
tokio::task_local! {static TEST_ROOT:Arc<RootCertStore>;}
#[cfg(test)]
pub(super) async fn with_test_root<T>(
    cert: rustls::pki_types::CertificateDer<'static>,
    future: impl Future<Output = T>,
) -> T {
    let mut roots = RootCertStore::empty();
    roots.add(cert).unwrap();
    TEST_BOUND
        .scope(Default::default(), TEST_ROOT.scope(Arc::new(roots), future))
        .await
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

// QUIC retransmits independently of application writes. Check the actual
// socket send, including handshake packets, keepalives and retries.
#[cfg(test)]
tokio::task_local! {static TEST_BOUND:std::sync::Mutex<Vec<std::sync::Weak<BoundSocket>>>;}
#[cfg(test)]
pub(super) fn withdraw_test_source() {
    TEST_BOUND.with(|list| {
        for socket in list.lock().unwrap().drain(..).filter_map(|s| s.upgrade()) {
            *socket.source.lock().unwrap() = None;
            socket.withdrawn.notify_waiters();
        }
    });
}

pub struct BoundSocket {
    inner: Arc<dyn quinn::AsyncUdpSocket>,
    source: std::sync::Mutex<Option<egress::SourceGuard>>,
    withdrawn: Arc<tokio::sync::Notify>,
}

impl BoundSocket {
    pub(super) fn valid(&self) -> bool {
        let mut source = self.source.lock().unwrap();
        if source
            .as_ref()
            .is_some_and(|guard| guard.valid(|| self.inner.local_addr()))
        {
            return true;
        }
        if source.take().is_some() {
            self.withdrawn.notify_waiters();
        }
        false
    }
}

// A driver I/O failure can end QUIC transmission without waking a pending
// read_datagram. Register before checking sticky state to cover both orders.
pub(super) async fn while_bound<T>(
    source: &Option<Arc<BoundSocket>>,
    operation: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    let Some(socket) = source else {
        return operation.await;
    };
    let withdrawn = socket.withdrawn.notified();
    if socket.source.lock().unwrap().is_none() {
        return Err(egress::withdrawal());
    }
    tokio::select! {
        biased;
        _ = withdrawn => Err(egress::withdrawal()),
        result = operation => result,
    }
}

// split() can poll each half with a different waker. Keep one registration
// per direction for the lifetime of the stream, not one allocation per poll.
struct BoundTunnel {
    inner: Box<dyn super::transport::Tunnel>,
    socket: Arc<BoundSocket>,
    read: Pin<Box<tokio::sync::futures::OwnedNotified>>,
    write: Pin<Box<tokio::sync::futures::OwnedNotified>>,
}

pub(super) async fn open_tunnel(
    source: Option<Arc<BoundSocket>>,
    open: impl Future<Output = io::Result<Box<dyn super::transport::Tunnel>>>,
) -> io::Result<Box<dyn super::transport::Tunnel>> {
    let inner = while_bound(&source, open).await?;
    let Some(socket) = source else {
        return Ok(inner);
    };
    if !socket.valid() {
        return Err(egress::withdrawal());
    }
    Ok(Box::new(BoundTunnel {
        inner,
        read: Box::pin(socket.withdrawn.clone().notified_owned()),
        write: Box::pin(socket.withdrawn.clone().notified_owned()),
        socket,
    }))
}

impl BoundTunnel {
    fn check(&mut self, cx: &mut Context<'_>, read: bool) -> io::Result<()> {
        let signal = if read {
            &mut self.read
        } else {
            &mut self.write
        };
        if !self.socket.valid() || signal.as_mut().poll(cx).is_ready() {
            return Err(egress::withdrawal());
        }
        Ok(())
    }
}

impl tokio::io::AsyncRead for BoundTunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.check(cx, true)?;
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for BoundTunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.check(cx, false)?;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx, false)?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx, false)?;
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl std::fmt::Debug for BoundSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoundSocket")
    }
}

impl quinn::AsyncUdpSocket for BoundSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn quinn::UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &quinn::udp::Transmit<'_>) -> io::Result<()> {
        if !self.valid() {
            return Err(io::ErrorKind::AddrNotAvailable.into());
        }
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [io::IoSliceMut<'_>],
        meta: &mut [quinn::udp::RecvMeta],
    ) -> Poll<io::Result<usize>> {
        self.inner.poll_recv(cx, bufs, meta)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }
    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }
    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }
    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

pub(super) async fn connect(
    n: &Node,
    addr: SocketAddr,
    alpn: &[u8],
) -> io::Result<(Connection, Option<Arc<BoundSocket>>)> {
    if n.tls == Some(false) || !(1..=255).contains(&alpn.len()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let roots = PUBLIC.clone();
    #[cfg(test)]
    let roots = TEST_ROOT.try_with(Clone::clone).unwrap_or(roots);
    let mut tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![alpn.to_vec()];
    let mut config = quinn::ClientConfig::new(Arc::new(
        QuicClientConfig::try_from(tls).map_err(io::Error::other)?,
    ));
    if n.protocol == super::transport::Protocol::Hysteria2 {
        let mut transport = quinn::TransportConfig::default();
        transport.keep_alive_interval(Some(KEEP_ALIVE));
        config.transport_config(Arc::new(transport));
    }
    use quinn::Runtime;
    let guard = n.interface.as_deref().map(egress::SourceGuard::new);
    let socket = egress::udp(addr, n.interface.as_deref())
        .await?
        .into_std()?;
    let runtime = Arc::new(quinn::TokioRuntime);
    let inner = runtime.wrap_udp_socket(socket)?;
    let bound = guard.map(|guard| {
        Arc::new(BoundSocket {
            inner: inner.clone(),
            source: std::sync::Mutex::new(Some(guard)),
            withdrawn: Arc::new(tokio::sync::Notify::new()),
        })
    });
    let udp: Arc<dyn quinn::AsyncUdpSocket> = match &bound {
        Some(s) => s.clone(),
        None => inner,
    };
    let endpoint = Endpoint::new_with_abstract_socket(Default::default(), None, udp, runtime)?;
    let name = n.sni.as_deref().unwrap_or(&n.host);
    let conn = endpoint
        .connect_with(config, addr, name)
        .map_err(io::Error::other)?
        .await
        .map_err(|e| {
            if bound
                .as_ref()
                .is_some_and(|s| s.source.lock().unwrap().is_none())
            {
                egress::withdrawal()
            } else {
                io::Error::other(e)
            }
        })?;
    let handshake = conn
        .handshake_data()
        .and_then(|h| h.downcast::<HandshakeData>().ok());
    if handshake.as_ref().and_then(|h| h.protocol.as_deref()) != Some(alpn)
        || conn.remote_address() != addr
    {
        conn.close(0u32.into(), b"unexpected QUIC peer or ALPN");
        return Err(io::ErrorKind::InvalidData.into());
    }
    #[cfg(test)]
    if let Some(s) = &bound {
        let _ = TEST_BOUND.try_with(|list| list.lock().unwrap().push(Arc::downgrade(s)));
    }
    Ok((conn, bound))
}

#[cfg(test)]
mod tests {
    use super::*;
    use quinn::crypto::rustls::QuicServerConfig;
    use std::time::Duration;
    #[tokio::test]
    async fn pinned_peer_identity_and_alpn() {
        let cert = rcgen::generate_simple_self_signed(vec!["edge.invalid".into()]).unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
        let der = cert.cert.der().clone();
        let mut tls = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key.into())
            .unwrap();
        tls.alpn_protocols = vec![b"h3".to_vec()];
        let config =
            quinn::ServerConfig::with_crypto(Arc::new(QuicServerConfig::try_from(tls).unwrap()));
        for ip in ["127.0.0.1:0", "[::1]:0"] {
            let server = Endpoint::server(config.clone(), ip.parse().unwrap()).unwrap();
            let addr = server.local_addr().unwrap();
            let mut node:Node=serde_json::from_value(serde_json::json!({"name":"fixture","host":addr.ip().to_string(),"port":addr.port(),"protocol":"tuic","sni":"edge.invalid","interface":"lo"})).unwrap();
            for (trusted, name, proto, ok) in [
                (false, "edge.invalid", &b"h3"[..], false),
                (true, "wrong.invalid", b"h3", false),
                (true, "edge.invalid", b"other", false),
                (true, "edge.invalid", b"h3", true),
            ] {
                node.sni = Some(name.into());
                let client = async {
                    let c = connect(&node, addr, proto);
                    if trusted {
                        with_test_root(der.clone(), c).await
                    } else {
                        c.await
                    }
                };
                let accept = async { server.accept().await.unwrap().await };
                let (client, peer) = tokio::time::timeout(Duration::from_secs(4), async {
                    tokio::join!(client, accept)
                })
                .await
                .unwrap();
                assert_eq!(client.is_ok(), ok, "{client:?}");
                if ok {
                    let peer = peer.unwrap();
                    assert_eq!(peer.remote_address().ip(), addr.ip());
                    let (client, _bound) = client.unwrap();
                    client
                        .send_datagram(b"test".as_slice().to_vec().into())
                        .unwrap();
                    assert_eq!(
                        tokio::time::timeout(Duration::from_secs(2), peer.read_datagram())
                            .await
                            .unwrap()
                            .unwrap()
                            .as_ref(),
                        b"test"
                    );
                }
            }
            node.interface = Some("loimi-missing".into());
            assert!(connect(&node, addr, b"h3").await.is_err());
        }
    }
}
