//! Shadowsocks AEAD v1. HTTP transport applies only to the TCP stream.
use super::transport::{Node, Tunnel};
use shadowsocks::{
    ProxyClientStream, ProxySocket, ServerAddr, ServerConfig, config::ServerType, context::Context,
    crypto::CipherKind, relay::socks5::Address,
};
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context as Task, Poll, ready},
};
use tokio::{
    io::{AsyncBufRead, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf},
    net::TcpStream,
};
fn config(n: &Node) -> io::Result<ServerConfig> {
    let addr = n
        .host
        .parse()
        .map(|ip| ServerAddr::SocketAddr(SocketAddr::new(ip, n.port)))
        .unwrap_or_else(|_| ServerAddr::DomainName(n.host.clone(), n.port));
    ServerConfig::new(
        addr,
        n.password.as_deref().unwrap_or_default(),
        CipherKind::AES_128_GCM,
    )
    .map_err(|_| io::ErrorKind::InvalidInput.into())
}
pub(super) async fn tcp(
    n: &Node,
    socket: TcpStream,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    let cfg = config(n)?;
    let transport: Box<dyn Tunnel> = if let Some(host) = &n.obfs_host {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut nonce = [0u8; 16];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut nonce)?;
        let key = STANDARD.encode(nonce);
        // The first empty write emits salt, authenticated length, target and tag.
        let length = 16 + 18 + if target.is_ipv4() { 7 } else { 19 } + 16;
        let authority = if n.port == 80 {
            host.clone()
        } else {
            format!("{host}:{}", n.port)
        };
        let request = format!(
            "GET / HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: curl/7.74.0\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nContent-Length: {length}\r\n\r\n"
        );

        Box::new(Upgrade {
            inner: BufReader::new(socket),
            request: Some(request.into_bytes()),
            sent: 0,
            prepared: false,
            header: Some(Vec::new()),
        })
    } else {
        Box::new(socket)
    };
    let mut proxy = ProxyClientStream::from_stream(
        Context::new_shared(ServerType::Local),
        transport,
        &cfg,
        target,
    );
    // Some applications wait for a server greeting before sending data.
    let _ = proxy.write(&[]).await?;
    Ok(Box::new(proxy))
}
struct Upgrade {
    inner: BufReader<TcpStream>,
    request: Option<Vec<u8>>,
    sent: usize,
    prepared: bool,
    header: Option<Vec<u8>>,
}
impl AsyncRead for Upgrade {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Task<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        while let Some(header) = &mut this.header {
            let bytes = ready!(Pin::new(&mut this.inner).poll_fill_buf(cx))?;
            if bytes.is_empty() {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete HTTP transport response",
                )));
            }
            let mut consumed = 0;
            for &byte in bytes {
                header.push(byte);
                consumed += 1;
                if header.len() > 16384 {
                    return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
                }
                if header.ends_with(b"\r\n\r\n") {
                    if !header.starts_with(b"HTTP/1.1 101 ") {
                        return Poll::Ready(Err(io::ErrorKind::PermissionDenied.into()));
                    }
                    this.header = None;
                    break;
                }
            }
            Pin::new(&mut this.inner).consume(consumed);
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}
impl AsyncWrite for Upgrade {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Task<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.as_mut().get_mut();
        if let Some(request) = &mut this.request {
            // Submit the HTTP header and encrypted target in one write.
            // On Pending the caller retries with the same encrypted bytes.
            if !this.prepared {
                request.extend_from_slice(buf);
                this.prepared = true;
            }
            while this.sent < request.len() {
                let n = ready!(Pin::new(&mut this.inner).poll_write(cx, &request[this.sent..]))?;
                if n == 0 {
                    return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
                }
                this.sent += n;
            }
            this.request = None;
            return Poll::Ready(Ok(buf.len()));
        }
        Pin::new(&mut this.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Task<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
pub struct Datagrams {
    socket: ProxySocket<shadowsocks::net::UdpSocket>,
    target: Address,
}
pub(super) async fn udp(n: &Node, target: SocketAddr) -> io::Result<Datagrams> {
    let mut cfg = config(n)?;
    if let Some(d) = n.interface.as_deref() {
        let ip = super::egress::resolve(&n.host, n.port, Some(d), n.resolver)
            .await?
            .into_iter()
            .next()
            .ok_or(io::ErrorKind::InvalidInput)?;
        cfg.set_addr(ServerAddr::SocketAddr(ip));
    }
    let opts = shadowsocks::net::ConnectOpts {
        bind_interface: n.interface.clone(),
        ..Default::default()
    };
    let socket =
        ProxySocket::connect_with_opts(Context::new_shared(ServerType::Local), &cfg, &opts).await?;
    Ok(Datagrams {
        socket,
        target: target.into(),
    })
}
impl Datagrams {
    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        self.socket.send(&self.target, data).await?;
        Ok(data.len())
    }
    pub(super) async fn recv(&self, data: &mut [u8]) -> io::Result<usize> {
        let mut packet = vec![0; 65536];
        loop {
            let (len, addr, _) = self.socket.recv(&mut packet).await?;
            if addr == self.target {
                let size = len.min(data.len());
                data[..size].copy_from_slice(&packet[..size]);
                return Ok(size);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::super::transport::{Protocol, connect_tcp, connect_udp};
    use super::*;
    use shadowsocks::relay::tcprelay::proxy_stream::ProxyServerStream;
    use tokio::{
        io::AsyncReadExt,
        net::TcpListener,
        time::{Duration, timeout},
    };
    const LIMIT: Duration = Duration::from_secs(3);
    fn node(port: u16) -> Node {
        Node {
            name: "fixture".into(),
            host: "127.0.0.1".into(),
            port,
            protocol: Protocol::Shadowsocks,
            username: None,
            password: Some("synthetic".into()),
            udp: None,
            tfo: None,
            obfs_host: None,
            interface: None,
            resolver: None,
        }
    }
    #[tokio::test]
    async fn tcp_greeting_and_upgrade() {
        timeout(LIMIT, async {
            for obfs in [false, true] {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let mut n = node(listener.local_addr().unwrap().port());
                if obfs {
                    n.obfs_host = Some("test.invalid".into());
                }
                let target: SocketAddr = "[::1]:80".parse().unwrap();
                let cfg = config(&n).unwrap();
                let mut client = connect_tcp(Some(&n), target, LIMIT).await.unwrap();
                let (mut peer, _) = listener.accept().await.unwrap();
                if obfs {
                    let mut header = Vec::new();
                    while !header.ends_with(b"\r\n\r\n") {
                        header.push(peer.read_u8().await.unwrap());
                    }
                    let request = String::from_utf8(header).unwrap();
                    assert!(request.contains(&format!("Host: test.invalid:{}\r\n", n.port)));
                    assert!(request.contains("Content-Length: 69\r\n"));
                    peer.write_all(b"HTTP/1.1 101 Switching Protocols\r\n\r")
                        .await
                        .unwrap();
                    // Force a read before the delimiter is complete. Two writes
                    // alone may coalesce into a single TCP read.
                    assert!(
                        timeout(Duration::from_millis(25), client.read_u8())
                            .await
                            .is_err()
                    );
                    peer.write_all(b"\n").await.unwrap();
                }
                let mut remote = ProxyServerStream::from_stream(
                    Context::new_shared(ServerType::Server),
                    peer,
                    cfg.method(),
                    cfg.key(),
                );
                assert_eq!(
                    remote.handshake().await.unwrap(),
                    Address::SocketAddress(target)
                );
                remote.write_all(b"hello").await.unwrap();
                let mut buf = [0; 5];
                client.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"hello");
                client.write_all(b"reply").await.unwrap();
                remote.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"reply");
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn datagram_filters_unrelated_responses() {
        timeout(LIMIT, async {
            let mut n = node(0);
            let cfg = config(&n).unwrap();
            let server = ProxySocket::bind(Context::new_shared(ServerType::Server), &cfg)
                .await
                .unwrap();
            n.port = server.local_addr().unwrap().port();
            let target: SocketAddr = "127.0.0.1:53".parse().unwrap();
            let session = connect_udp(Some(&n), target, LIMIT).await.unwrap();
            session.send(b"hello").await.unwrap();
            let mut data = [0; 512];
            let (len, peer, dest, _) = server.recv_from(&mut data).await.unwrap();
            assert_eq!(&data[..len], b"hello");
            assert_eq!(dest, Address::SocketAddress(target));
            server
                .send_to(peer, &Address::SocketAddress(peer), b"other")
                .await
                .unwrap();
            server.send_to(peer, &dest, b"valid").await.unwrap();
            let len = session.recv(&mut data).await.unwrap();
            assert_eq!(&data[..len], b"valid");
        })
        .await
        .unwrap();
    }
    #[test]
    fn reject_header_injection() {
        let mut n = node(80);
        n.obfs_host = Some("example.org\r\nX: bad".into());
        assert!(n.validate().is_err());
        n.obfs_host = None;
        n.password = None;
        assert!(n.validate().is_err());
    }
}
