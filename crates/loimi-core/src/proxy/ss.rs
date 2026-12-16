//! Shadowsocks AEAD v1 and 2022. HTTP transport applies only to the TCP stream.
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
use tokio::io::{AsyncBufRead, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};
fn method(cipher: Option<&str>) -> Option<CipherKind> {
    match cipher.unwrap_or("aes-128-gcm") {
        "2022-blake3-aes-128-gcm" => Some(CipherKind::AEAD2022_BLAKE3_AES_128_GCM),
        "2022-blake3-aes-256-gcm" => Some(CipherKind::AEAD2022_BLAKE3_AES_256_GCM),
        "2022-blake3-chacha20-poly1305" => Some(CipherKind::AEAD2022_BLAKE3_CHACHA20_POLY1305),
        "aes-128-gcm" => Some(CipherKind::AES_128_GCM),
        "aes-256-gcm" => Some(CipherKind::AES_256_GCM),
        "chacha20-ietf-poly1305" => Some(CipherKind::CHACHA20_POLY1305),
        _ => None,
    }
}

pub(super) fn supported(cipher: Option<&str>) -> bool {
    method(cipher).is_some()
}

pub(super) fn valid_key(n: &Node) -> bool {
    !n.cipher.as_deref().is_some_and(|s| s.starts_with("2022-"))
        || (n.obfs_host.is_none() && config(n).is_ok())
}
fn config(n: &Node) -> io::Result<ServerConfig> {
    let addr = n
        .host
        .parse()
        .map(|ip| ServerAddr::SocketAddr(SocketAddr::new(ip, n.port)))
        .unwrap_or_else(|_| ServerAddr::DomainName(n.host.clone(), n.port));
    ServerConfig::new(
        addr,
        n.password.as_deref().unwrap_or_default(),
        method(n.cipher.as_deref()).ok_or(io::ErrorKind::InvalidInput)?,
    )
    .map_err(|_| io::ErrorKind::InvalidInput.into())
}
pub(super) async fn tcp(
    n: &Node,
    socket: Box<dyn Tunnel>,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    let cfg = config(n)?;
    if cfg.method().is_aead_2022() {
        if n.obfs_host.is_some() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        return greeting_2022(socket, &cfg, target).await;
    }
    let transport: Box<dyn Tunnel> = if let Some(host) = &n.obfs_host {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut nonce = [0u8; 16];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut nonce)?;
        let key = STANDARD.encode(nonce);
        // The first empty write emits salt, authenticated length, target and tag.
        let length = cfg.method().salt_len() + 18 + if target.is_ipv4() { 7 } else { 19 } + 16;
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
        socket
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
// shadowsocks 1.25 samples 0..=900 even for an empty first payload.
// SIP022 requires positive padding then. Stage the encrypted request before
// committing any bytes, retaining the cipher state of the accepted request.
fn greeting_lengths(cfg: &ServerConfig, target: SocketAddr) -> std::ops::Range<usize> {
    let method = cfg.method();
    // Salt, identity headers, type/timestamp/length, address, padding length and two tags.
    let base = method.salt_len()
        + 16 * cfg.identity_keys().len()
        + 11
        + Address::SocketAddress(target).serialized_len()
        + 2
        + 2 * method.tag_len();
    base + 1..base + 901
}

async fn greeting_2022(
    mut socket: Box<dyn Tunnel>,
    cfg: &ServerConfig,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    use tokio::io::BufWriter;
    let lengths = greeting_lengths(cfg, target);
    let context = Context::new_shared(ServerType::Local);
    for _ in 0..8 {
        let sink: Box<dyn Tunnel> = Box::new(tokio::io::empty());
        let stage = BufWriter::with_capacity(lengths.end, sink);
        let mut proxy = ProxyClientStream::from_stream(context.clone(), stage, cfg, target);
        let _ = proxy.write(&[]).await?;
        let request = proxy.get_ref().buffer();
        if !lengths.contains(&request.len()) {
            continue;
        }
        socket.write_all(request).await?;
        socket.flush().await?;
        // Subsequent writes must reach the tunnel immediately.
        *proxy.get_mut() = BufWriter::with_capacity(0, socket);
        return Ok(Box::new(proxy));
    }
    Err(io::Error::other(
        "unable to generate padded SS2022 greeting",
    ))
}
struct Upgrade {
    inner: BufReader<Box<dyn Tunnel>>,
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
struct Association {
    client: u64,
    sequence: std::sync::atomic::AtomicU64,
    replay: std::sync::Mutex<super::ss_replay::Replay>,
}
pub struct Datagrams {
    source: Option<super::egress::SourceGuard>,
    association: Option<Association>,
    socket: ProxySocket<shadowsocks::net::UdpSocket>,
    target: Address,
}
pub(super) async fn udp(n: &Node, target: SocketAddr) -> io::Result<Datagrams> {
    let (addresses, token) = n.dial_addresses(&n.host, n.port).await?;
    let result = udp_candidates(n, target, addresses).await;
    if result.is_err() {
        n.invalidate(token);
    }
    result
}

async fn udp_socket(
    n: &Node,
    cfg: &mut ServerConfig,
    remote: SocketAddr,
) -> io::Result<ProxySocket<shadowsocks::net::UdpSocket>> {
    cfg.set_addr(ServerAddr::SocketAddr(remote));
    let opts = shadowsocks::net::ConnectOpts {
        bind_interface: n.interface.clone(),
        bind_local_addr: n
            .interface
            .as_deref()
            .map(|device| {
                super::egress::source_for(device, remote).map(|ip| SocketAddr::new(ip, 0))
            })
            .transpose()?,
        ..Default::default()
    };

    Ok(ProxySocket::connect_with_opts(Context::new_shared(ServerType::Local), cfg, &opts).await?)
}

// Only pass filtered numeric endpoints. Once connected the association owns
// exactly one socket, so send failures cannot replay a datagram elsewhere.
pub(super) async fn udp_candidates(
    n: &Node,
    target: SocketAddr,
    addresses: Vec<SocketAddr>,
) -> io::Result<Datagrams> {
    let mut cfg = config(n)?;
    let source = n.interface.as_deref().map(super::egress::SourceGuard::new);
    let mut remaining = addresses.into_iter().peekable();
    let socket = loop {
        let remote = remaining.next().ok_or(io::ErrorKind::AddrNotAvailable)?;
        match udp_socket(n, &mut cfg, remote).await {
            Ok(socket) => break socket,
            Err(err) if remaining.peek().is_none() => return Err(err),
            Err(_) => continue,
        }
    };
    let association = if cfg.method().is_aead_2022() {
        let mut bytes = [0; 8];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
        Some(Association {
            client: u64::from_be_bytes(bytes),
            sequence: 0.into(),
            replay: Default::default(),
        })
    } else {
        None
    };
    Ok(Datagrams {
        source,
        association,
        socket,
        target: target.into(),
    })
}
impl Datagrams {
    pub(super) fn source_valid(&self) -> bool {
        self.source
            .as_ref()
            .is_none_or(|guard| guard.valid(|| self.socket.local_addr()))
    }

    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        if let Some(a) = &self.association {
            use std::sync::atomic::Ordering::Relaxed;
            let mut ctrl = shadowsocks::relay::udprelay::options::UdpSocketControlData::default();
            ctrl.client_session_id = a.client;
            ctrl.packet_id = a
                .sequence
                .try_update(Relaxed, Relaxed, |v| v.checked_add(1))
                .map_err(|_| io::ErrorKind::ConnectionAborted)?;
            self.socket
                .send_with_ctrl(&self.target, &ctrl, data)
                .await?;
        } else {
            self.socket.send(&self.target, data).await?;
        }
        Ok(data.len())
    }
    pub(super) async fn recv(&self, data: &mut [u8]) -> io::Result<usize> {
        let mut packet = vec![0; 65536];
        loop {
            let (len, addr, _, control) = self.socket.recv_with_ctrl(&mut packet).await?;
            // This association represents a single transparent destination.
            if addr != self.target {
                continue;
            }
            if let Some(a) = &self.association {
                let Some(c) = control else {
                    continue;
                };
                if c.client_session_id != a.client
                    || !a
                        .replay
                        .lock()
                        .unwrap()
                        .accept(c.server_session_id, c.packet_id)
                {
                    continue;
                }
            }
            return super::transport::copy_datagram(&packet[..len], data);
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
    const CIPHERS: [(Option<&str>, CipherKind); 3] = [
        (None, CipherKind::AES_128_GCM),
        (Some("aes-256-gcm"), CipherKind::AES_256_GCM),
        (
            Some("chacha20-ietf-poly1305"),
            CipherKind::CHACHA20_POLY1305,
        ),
    ];
    fn node(port: u16) -> Node {
        Node {
            name: "fixture".into(),
            ws_host: None,
            ws_path: None,
            http_upgrade: None,
            grpc_service: None,
            alpn: vec![],
            vmess_masking: None,
            vmess_padding: None,
            account: None,
            hops: vec![],
            alternate_resolvers: vec![],
            endpoint_cache: Default::default(),
            denied: Default::default(),
            host: "127.0.0.1".into(),
            port,
            protocol: Protocol::Shadowsocks,
            username: None,
            password: Some("synthetic".into()),
            cipher: None,
            tls: None,
            sni: None,
            udp: None,
            tfo: None,
            mptcp: None,
            obfs_host: None,
            interface: None,
            resolver: None,
        }
    }
    #[test]
    fn ss2022_padding_boundaries() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let mut n = node(443);
        n.cipher = Some("2022-blake3-aes-128-gcm".into());
        let key = STANDARD.encode([1; 16]);
        n.password = Some(format!("{key}:{key}"));
        let lengths = greeting_lengths(&config(&n).unwrap(), "127.0.0.1:80".parse().unwrap());
        let base = 16 + 16 + 11 + 7 + 2 + 32;
        assert!(!lengths.contains(&base));
        assert!(lengths.contains(&(base + 1)));
        assert!(lengths.contains(&(base + 900)));
        assert!(!lengths.contains(&(base + 901)));
    }
    #[tokio::test]
    async fn ss2022_server_first() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        timeout(LIMIT, async {
            for (cipher, len) in [
                ("2022-blake3-aes-128-gcm", 16),
                ("2022-blake3-aes-256-gcm", 32),
                ("2022-blake3-chacha20-poly1305", 32),
            ] {
                let mut n = node(443);
                n.cipher = Some(cipher.into());
                n.password = Some(STANDARD.encode(vec![42; len]));
                let cfg = config(&n).unwrap();
                for target in ["127.0.0.1:80", "[::1]:80"] {
                    let target: SocketAddr = target.parse().unwrap();
                    assert_eq!(
                        greeting_lengths(&cfg, target).start - 1,
                        len + 11 + if target.is_ipv4() { 7 } else { 19 } + 2 + 32
                    );
                    let (socket, peer) = tokio::io::duplex(2048);
                    let mut client = tcp(&n, Box::new(socket), target).await.unwrap();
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
                    let mut data = [0; 5];
                    client.read_exact(&mut data).await.unwrap();
                    assert_eq!(&data, b"hello");
                    client.write_all(b"reply").await.unwrap();
                    remote.read_exact(&mut data).await.unwrap();
                    assert_eq!(&data, b"reply");
                }
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn incomplete_transport_response_is_not_clean_eof() {
        use std::io::ErrorKind::{InvalidData, PermissionDenied, UnexpectedEof};
        let mut oversized = b"HTTP/1.1 101 Switching Protocols\r\nX: ".to_vec();
        oversized.resize(16385, b'x');
        for (response, expected) in [
            (Vec::new(), UnexpectedEof),
            (
                b"HTTP/1.1 101 Switching Protocols\r\n\r".to_vec(),
                UnexpectedEof,
            ),
            (
                b"HTTP/1.1 403 Forbidden\r\n\r\nbody".to_vec(),
                PermissionDenied,
            ),
            (oversized, InvalidData),
        ] {
            let (inner, mut peer) = tokio::io::duplex(32768);
            peer.write_all(&response).await.unwrap();
            peer.shutdown().await.unwrap();
            let mut transport = super::Upgrade {
                inner: tokio::io::BufReader::new(Box::new(inner)),
                request: None,
                sent: 0,
                prepared: false,
                header: Some(Vec::new()),
            };
            let mut data = Vec::new();
            let err = transport.read_to_end(&mut data).await.unwrap_err();
            assert_eq!(err.kind(), expected);
            assert!(data.is_empty());
        }
    }
    #[tokio::test]
    async fn tcp_greeting_and_upgrade() {
        timeout(LIMIT, async {
            for (cipher, expected) in CIPHERS {
                for obfs in [false, true] {
                    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let mut n = node(listener.local_addr().unwrap().port());
                    n.cipher = cipher.map(String::from);
                    if obfs {
                        n.obfs_host = Some("test.invalid".into());
                    }
                    let target: SocketAddr = "[::1]:80".parse().unwrap();
                    let cfg = config(&n).unwrap();
                    assert_eq!(cfg.method(), expected);
                    let mut client = connect_tcp(Some(&n), target, LIMIT).await.unwrap();
                    let (mut peer, _) = listener.accept().await.unwrap();
                    if obfs {
                        let mut header = Vec::new();
                        while !header.ends_with(b"\r\n\r\n") {
                            header.push(peer.read_u8().await.unwrap());
                        }
                        let request = String::from_utf8(header).unwrap();
                        assert!(request.contains(&format!("Host: test.invalid:{}\r\n", n.port)));
                        assert!(request.contains(if cipher.is_none() {
                            "Content-Length: 69\r\n"
                        } else {
                            "Content-Length: 85\r\n"
                        }));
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
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn udp_tries_candidates_only_until_connected() {
        timeout(LIMIT, async {
            let mut n = node(0);
            n.host = "127.0.0.1".into();
            let server = ProxySocket::bind(
                Context::new_shared(ServerType::Server),
                &config(&n).unwrap(),
            )
            .await
            .unwrap();
            let first = server.local_addr().unwrap();
            let unused = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let target = "192.0.2.1:53".parse().unwrap();
            let bad = "255.255.255.255:53".parse().unwrap();
            for interface in [None, Some("lo".into())] {
                n.interface = interface;
                assert!(udp_candidates(&n, target, vec![bad]).await.is_err());
                let session =
                    udp_candidates(&n, target, vec![bad, first, unused.local_addr().unwrap()])
                        .await
                        .unwrap();
                let mut buf = [0; 512];
                for payload in [b"one", b"two"] {
                    session.send(payload).await.unwrap();
                    let (size, _, dest, _) = server.recv_from(&mut buf).await.unwrap();
                    assert_eq!(dest, Address::SocketAddress(target));
                    assert_eq!(&buf[..size], payload);
                }
                assert_eq!(
                    unused.try_recv(&mut buf).unwrap_err().kind(),
                    io::ErrorKind::WouldBlock
                );
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn udp_binds_source_for_proxy_endpoint_family() {
        timeout(LIMIT, async {
            for (host, target) in [("127.0.0.1", "[2001:db8::1]:53"), ("::1", "192.0.2.1:53")] {
                let mut n = node(0);
                n.host = host.into();
                n.interface = Some("lo".into());
                let server = ProxySocket::bind(
                    Context::new_shared(ServerType::Server),
                    &config(&n).unwrap(),
                )
                .await
                .unwrap();
                let remote = server.local_addr().unwrap();
                n.port = remote.port();
                let dest = target.parse().unwrap();
                let session = connect_udp(Some(&n), dest, LIMIT).await.unwrap();
                session.send(b"probe").await.unwrap();
                let mut data = [0; 512];
                let (len, peer, address, _) = server.recv_from(&mut data).await.unwrap();
                assert_eq!(peer.ip(), remote.ip());
                assert_eq!(address, Address::SocketAddress(dest));
                assert_eq!(&data[..len], b"probe");
                n.interface = Some("loimi-missing".into());
                assert!(connect_udp(Some(&n), dest, LIMIT).await.is_err());
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn datagram_filters_unrelated_responses() {
        timeout(LIMIT, async {
            for (cipher, expected) in CIPHERS {
                let mut n = node(0);
                n.cipher = cipher.map(String::from);
                let cfg = config(&n).unwrap();
                assert_eq!(cfg.method(), expected);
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
                server.send_to(peer, &dest, b"long").await.unwrap();
                server.send_to(peer, &dest, b"valid").await.unwrap();
                let mut short = [7; 2];
                assert_eq!(
                    session.recv(&mut short).await.unwrap_err().raw_os_error(),
                    Some(libc::EMSGSIZE)
                );
                assert_eq!(short, [7; 2]);
                let len = session.recv(&mut data).await.unwrap();
                assert_eq!(&data[..len], b"valid");
            }
        })
        .await
        .unwrap();
    }
    #[test]
    fn reject_header_injection() {
        assert!(supported(Some("aes-128-gcm")));
        assert!(!supported(Some("invalid")));
        let mut n = node(80);
        n.obfs_host = Some("example.org\r\nX: bad".into());
        assert!(n.validate().is_err());
        n.obfs_host = None;
        n.password = None;
        assert!(n.validate().is_err());
    }
}
