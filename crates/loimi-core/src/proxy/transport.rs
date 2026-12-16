use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fmt, io,
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::timeout,
};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    Socks4,
    Socks4a,
    Https,
    Vless,
    Vmess,
    Tuic,
    Hysteria2,
    Trojan,
    Anytls,
    Socks5,
    Http,
    Shadowsocks,
}
// One slot per dialer. Runtime state never participates in node identity.
#[derive(Clone, Default)]
pub(super) struct EndpointCache(std::sync::Arc<CacheState>);

#[derive(Default)]
struct CacheState {
    slot: tokio::sync::Mutex<Option<Answer>>,
    hits: AtomicUsize,
    misses: AtomicUsize,
    expired: AtomicUsize,
    invalidated: AtomicUsize,
}

impl EndpointCache {
    pub(super) fn counts(&self) -> [usize; 4] {
        let state = &self.0;
        [
            state.hits.load(Relaxed),
            state.misses.load(Relaxed),
            state.expired.load(Relaxed),
            state.invalidated.load(Relaxed),
        ]
    }

    fn lookup<'a>(
        &self,
        slot: &'a mut Option<Answer>,
        node: &Node,
        now: tokio::time::Instant,
    ) -> Option<&'a Answer> {
        if slot.as_ref().is_some_and(|a| now >= a.expires) {
            *slot = None;
            self.0.expired.fetch_add(1, Relaxed);
        }
        let answer = slot.as_ref().filter(|a| a.matches(node, now));
        let counter = if answer.is_some() {
            &self.0.hits
        } else {
            &self.0.misses
        };
        counter.fetch_add(1, Relaxed);
        answer
    }
}

impl PartialEq for EndpointCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for EndpointCache {}

struct Answer {
    token: std::sync::Arc<()>,
    host: String,
    port: u16,
    interface: Option<String>,
    resolver: Option<SocketAddr>,
    alternates: Vec<SocketAddr>,
    addresses: Vec<SocketAddr>,
    expires: tokio::time::Instant,
}

impl Answer {
    fn matches(&self, node: &Node, now: tokio::time::Instant) -> bool {
        now < self.expires
            && self.host == node.host
            && self.port == node.port
            && self.interface == node.interface
            && self.resolver == node.resolver
            && self.alternates == node.alternate_resolvers
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub name: String,
    #[serde(skip)]
    pub(super) hops: Vec<Node>,
    #[serde(skip)]
    pub(super) endpoint_cache: EndpointCache,
    #[serde(skip)]
    pub(super) alternate_resolvers: Vec<SocketAddr>,
    #[serde(skip)]
    pub(super) account: Option<std::sync::Arc<super::metadata::Metadata>>,
    #[serde(skip)]
    pub(super) denied: std::sync::Arc<Vec<super::policy::Prefix>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolver: Option<std::net::SocketAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tfo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mptcp: Option<bool>,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obfs_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cipher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sni: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ws_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_upgrade: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grpc_service: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alpn: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vmess_masking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vmess_padding: Option<bool>,
}
impl fmt::Debug for Node {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Node")
            .field("name", &self.name)
            .field("protocol", &self.protocol)
            .finish_non_exhaustive()
    }
}
impl Node {
    fn vm_id(&self) -> io::Result<[u8; 16]> {
        self.password
            .as_deref()
            .and_then(super::vless::uuid)
            .ok_or_else(invalid)
    }
    pub fn supports_udp(&self) -> bool {
        self.hops.is_empty()
            && matches!(
                self.protocol,
                Protocol::Socks5
                    | Protocol::Shadowsocks
                    | Protocol::Vless
                    | Protocol::Trojan
                    | Protocol::Vmess
                    | Protocol::Hysteria2
                    | Protocol::Tuic
                    | Protocol::Anytls
            )
            && self.udp != Some(false)
    }
    pub(super) fn udp_chain_failure(&self) -> Option<(usize, &'static str)> {
        if self.hops.is_empty() {
            return None;
        }
        Some(match self.hops.iter().position(|hop| !hop.supports_udp()) {
            Some(index) => (index + 1, "udp_unsupported"),
            None => (1, "udp_chain_unsupported"),
        })
    }
    pub fn validate(&self) -> io::Result<()> {
        super::egress::validate(
            self.interface.as_deref(),
            self.resolver,
            self.host.parse::<IpAddr>().is_err(),
        )?;
        let valid = |s: &str| (1..=255).contains(&s.len());
        if let Some(s) = &self.grpc_service
            && (!matches!(
                self.protocol,
                Protocol::Vless | Protocol::Vmess | Protocol::Trojan
            ) || self.ws_host.is_some()
                || self.ws_path.is_some()
                || self.http_upgrade.is_some()
                || s.is_empty()
                || s.len() > 255
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        {
            return Err(invalid());
        }
        if self.http_upgrade.is_some() || self.ws_path.is_some() || self.ws_host.is_some() {
            if !matches!(
                self.protocol,
                Protocol::Vless | Protocol::Trojan | Protocol::Vmess
            ) {
                return Err(invalid());
            }
            super::websocket::validate(
                &authority(self.ws_host.as_deref().unwrap_or(&self.host)),
                self.ws_path.as_deref().unwrap_or("/"),
            )?;
        }
        let encrypted = matches!(
            self.protocol,
            Protocol::Https
                | Protocol::Trojan
                | Protocol::Anytls
                | Protocol::Tuic
                | Protocol::Hysteria2
        ) || matches!(self.protocol, Protocol::Vless | Protocol::Vmess)
            && self.tls == Some(true);
        if (self.protocol != Protocol::Vmess
            && (self.vmess_masking.is_some() || self.vmess_padding.is_some()))
            || (self.vmess_padding == Some(true) && self.vmess_masking != Some(true))
        {
            return Err(invalid());
        }
        if self.mptcp == Some(true)
            && (self.interface.is_some()
                || self.tfo == Some(true)
                || matches!(self.protocol, Protocol::Tuic | Protocol::Hysteria2))
        {
            return Err(invalid());
        }
        if !self.alpn.is_empty() {
            let required = if matches!(self.protocol, Protocol::Tuic | Protocol::Hysteria2) {
                Some("h3")
            } else if self.grpc_service.is_some() {
                Some("h2")
            } else if self.protocol == Protocol::Https
                || self.ws_path.is_some()
                || self.ws_host.is_some()
                || self.http_upgrade == Some(true)
            {
                Some("http/1.1")
            } else {
                None
            };
            if !encrypted
                || self.alpn.len() > 16
                || self.alpn.iter().enumerate().any(|(i, p)| {
                    p.is_empty()
                        || p.len() > 255
                        || !p.bytes().all(|b| b.is_ascii_graphic() && b != b',')
                        || self.alpn[..i].contains(p)
                        || required.is_some_and(|r| p != r)
                })
            {
                return Err(invalid());
            }
        }
        if self.tls.is_some_and(|v| v != encrypted)
            || self.sni.as_ref().is_some_and(|s| {
                !encrypted
                    || tokio_rustls::rustls::pki_types::ServerName::try_from(s.as_str()).is_err()
            })
            || self.cipher.is_some()
                && !matches!(self.protocol, Protocol::Shadowsocks | Protocol::Vmess)
        {
            return Err(invalid());
        }
        let auth = if self.protocol == Protocol::Hysteria2 {
            self.username.is_none()
                && self.obfs_host.is_none()
                && self.tfo != Some(true)
                && self.password.as_ref().is_some_and(|p| {
                    !p.is_empty() && p.trim() == p && !p.chars().any(char::is_control)
                })
        } else if self.protocol == Protocol::Tuic {
            self.username
                .as_deref()
                .and_then(super::vless::uuid)
                .is_some()
                && self.password.as_ref().is_some_and(|s| !s.is_empty())
                && self.obfs_host.is_none()
                && self.tfo != Some(true)
        } else if self.protocol == Protocol::Vmess {
            self.username.is_none()
                && self.obfs_host.is_none()
                && matches!(
                    self.cipher.as_deref(),
                    Some("aes-128-gcm" | "chacha20-poly1305")
                )
                && self.vm_id().is_ok()
        } else if self.protocol == Protocol::Anytls {
            self.username.is_none()
                && self.obfs_host.is_none()
                && self.password.as_ref().is_some_and(|s| !s.is_empty())
        } else if matches!(self.protocol, Protocol::Trojan | Protocol::Vless) {
            super::vless::validate(self)
        } else if matches!(self.protocol, Protocol::Socks4 | Protocol::Socks4a) {
            self.username
                .as_ref()
                .is_none_or(|s| valid(s) && !s.contains('\0'))
                && self.password.is_none()
                && self.obfs_host.is_none()
        } else if self.protocol == Protocol::Shadowsocks {
            super::ss::supported(self.cipher.as_deref())
                && super::ss::valid_key(self)
                && self.username.is_none()
                && self.password.as_deref().is_some_and(|p| !p.is_empty())
                && self.obfs_host.as_deref().is_none_or(|h| {
                    valid(h)
                        && h.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
                })
        } else {
            self.obfs_host.is_none()
                && match (&self.username, &self.password) {
                    (None, None) => true,
                    (Some(u), Some(p)) => {
                        valid(u)
                            && valid(p)
                            && (!matches!(self.protocol, Protocol::Http | Protocol::Https)
                                || (!u.contains(':')
                                    && !u.bytes().chain(p.bytes()).any(|b| b.is_ascii_control())))
                    }
                    _ => false,
                }
        };
        if self.name.trim().is_empty()
            || self.port == 0
            || !valid(&self.host)
            || (self.host.parse::<IpAddr>().is_err()
                && !self
                    .host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b)))
            || !auth
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid proxy node or credentials",
            ));
        }
        Ok(())
    }
    async fn open(&self) -> io::Result<TcpStream> {
        self.validate()?;
        let (addresses, token) = self.dial_addresses(&self.host, self.port).await?;
        let result = self.dial(addresses).await;
        if result.is_err() {
            self.invalidate(token);
        }
        result
    }
    async fn dial(&self, addresses: Vec<SocketAddr>) -> io::Result<TcpStream> {
        // Linux may add peer-advertised subflows outside the filtered address set.
        if self.mptcp == Some(true) && !self.denied.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                EndpointDenied,
            ));
        }
        // CONNECT can carry credentials. Never send it as replayable early data.
        let fast_open = self.tfo == Some(true)
            && matches!(self.protocol, Protocol::Socks5 | Protocol::Shadowsocks);
        let mut error = invalid();
        for addr in addresses {
            match super::egress::dial(
                addr,
                self.interface.as_deref(),
                fast_open,
                self.mptcp == Some(true),
            )
            .await
            {
                Ok(s) => return Ok(s),
                Err(e) => error = e,
            }
        }
        Err(error)
    }
    fn chain_target(&self, candidates: Vec<SocketAddr>) -> io::Result<SocketAddr> {
        let v4_only = matches!(self.protocol, Protocol::Socks4 | Protocol::Socks4a);
        candidates
            .into_iter()
            .find(|addr| !v4_only || addr.is_ipv4())
            .ok_or_else(|| io::ErrorKind::Unsupported.into())
    }
    fn allowed(&self, ip: IpAddr) -> bool {
        !self
            .denied
            .iter()
            .any(|prefix| prefix.contains(ip) || prefix.contains(ip.to_canonical()))
    }
    // Resolve once and pass only checked numeric addresses to each transport.
    pub(super) async fn endpoints(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        Ok(self.dial_addresses(host, port).await?.0)
    }
    pub(super) fn invalidate(&self, token: Option<std::sync::Arc<()>>) {
        if let Some(token) = token
            && let Ok(mut slot) = self.endpoint_cache.0.slot.try_lock()
            && slot
                .as_ref()
                .is_some_and(|a| std::sync::Arc::ptr_eq(&a.token, &token))
        {
            *slot = None;
            self.endpoint_cache.0.invalidated.fetch_add(1, Relaxed);
        }
    }
    pub(super) async fn dial_addresses(
        &self,
        host: &str,
        port: u16,
    ) -> io::Result<(Vec<SocketAddr>, Option<std::sync::Arc<()>>)> {
        if self.resolver.is_none()
            || host != self.host
            || port != self.port
            || host.parse::<IpAddr>().is_ok()
        {
            return Ok((self.uncached_endpoints(host, port).await?, None));
        }
        // Serialize refreshes only among clones of this dialer.
        let mut slot = self.endpoint_cache.0.slot.lock().await;
        let now = tokio::time::Instant::now();
        if let Some(answer) = self.endpoint_cache.lookup(&mut slot, self, now) {
            return Ok((
                self.filter_candidates(answer.addresses.clone())?,
                Some(answer.token.clone()),
            ));
        }
        let (addresses, expiry) = super::egress::resolve_timed(
            host,
            port,
            self.interface.as_deref(),
            self.resolver,
            &self.alternate_resolvers,
        )
        .await?;
        *slot = None;
        let filtered = self.filter_candidates(addresses.clone())?;
        if let Some(expires) = expiry.map(|end| end.min(now + Duration::from_secs(30)))
            && expires > tokio::time::Instant::now()
            && (1..=64).contains(&addresses.len())
        {
            *slot = Some(Answer {
                token: Default::default(),
                host: host.to_owned(),
                port,
                interface: self.interface.clone(),
                resolver: self.resolver,
                alternates: self.alternate_resolvers.clone(),
                addresses: addresses.clone(),
                expires,
            });
        }
        Ok((filtered, slot.as_ref().map(|a| a.token.clone())))
    }
    async fn uncached_endpoints(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        let addresses = super::egress::resolve_ordered(
            host,
            port,
            self.interface.as_deref(),
            self.resolver,
            &self.alternate_resolvers,
        )
        .await?;
        self.filter_candidates(addresses)
    }
    fn filter_candidates(&self, mut addresses: Vec<SocketAddr>) -> io::Result<Vec<SocketAddr>> {
        if addresses.is_empty() {
            return Err(invalid());
        }
        addresses.retain(|a| self.allowed(a.ip()));
        if addresses.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                EndpointDenied,
            ));
        }
        Ok(addresses)
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid proxy reply")
}
#[derive(Debug)]
struct EndpointDenied;
impl fmt::Display for EndpointDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("endpoint denied by local policy")
    }
}
impl std::error::Error for EndpointDenied {}
pub(super) fn endpoint_denied(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| {
        e.is::<EndpointDenied>() || e.downcast_ref::<ChainFailure>().is_some_and(|f| f.denied)
    })
}

// Keep only classification: upstream error strings may contain credentials.
#[derive(Debug)]
struct ChainFailure {
    hop: usize,
    stage: &'static str,
    denied: bool,
}
impl fmt::Display for ChainFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "proxy hop {} {} failed", self.hop, self.stage)
    }
}
impl std::error::Error for ChainFailure {}
pub(super) fn chain_failure(error: &io::Error) -> Option<(usize, &'static str)> {
    let failure = error.get_ref()?.downcast_ref::<ChainFailure>()?;
    Some((failure.hop, failure.stage))
}
fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "proxy request rejected")
}

pub trait Tunnel: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Tunnel for T {}
impl fmt::Debug for dyn Tunnel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Tunnel")
    }
}
struct BoundSession {
    policy: super::any_session::Policy,
    session: super::any_session::Session,
    peer: SocketAddr,
    local: IpAddr,
}
type SessionSlot = std::sync::Arc<tokio::sync::Mutex<Option<BoundSession>>>;
struct Entry {
    node: Node,
    addresses: Vec<SocketAddr>,
    slot: SessionSlot,
}
static POOL: std::sync::Mutex<Vec<Entry>> = std::sync::Mutex::new(Vec::new());
pub(super) fn clear_sessions() {
    POOL.lock().unwrap().clear();
}
// Keep sessions separate across credentials, exits and local endpoint policy.
async fn multiplex(n: &Node, target: SocketAddr, udp: bool) -> io::Result<Box<dyn Tunnel>> {
    use super::any_session::Session;
    n.validate()?;
    let addresses = n.endpoints(&n.host, n.port).await?;
    let slot = {
        let mut pool = POOL.lock().unwrap();
        if let Some(i) = pool
            .iter()
            .position(|e| e.node == *n && e.addresses == addresses)
        {
            let entry = pool.remove(i);
            pool.push(entry);
        } else {
            if pool.len() >= 64 {
                pool.remove(0);
            }
            pool.push(Entry {
                node: n.clone(),
                addresses: addresses.clone(),
                slot: SessionSlot::default(),
            });
        }
        pool.last().unwrap().slot.clone()
    };
    let mut guard = slot.lock().await;
    if guard.as_ref().is_none_or(|s| {
        s.session.closed()
            || n.interface.as_deref().is_some_and(|device| {
                super::egress::source_for(device, s.peer).ok() != Some(s.local)
            })
    }) {
        let stream = n.dial(addresses).await?;
        let peer = stream.peer_addr()?;
        let local = stream.local_addr()?.ip();
        let tls = super::tls::wrap(Box::new(stream), n).await?;
        let policy = guard.as_ref().map(|s| s.policy.clone()).unwrap_or_default();
        *guard = Some(BoundSession {
            policy: policy.clone(),
            peer,
            local,
            session: Session::with_policy(tls, n.password.as_deref().ok_or_else(invalid)?, policy)
                .await?,
        });
    }
    let session = guard.as_ref().unwrap().session.clone();
    drop(guard);
    session.start(target, udp).await
}
pub(super) fn quic_send_error(error: quinn::SendDatagramError) -> io::Error {
    // The path MTU may shrink between building fragments and sending them.
    match error {
        quinn::SendDatagramError::TooLarge => io::Error::from_raw_os_error(libc::EMSGSIZE),
        other => io::Error::other(other),
    }
}

#[test]
fn quic_size_error_is_not_a_transport_failure() {
    use quinn::SendDatagramError::{TooLarge, UnsupportedByPeer};
    assert_eq!(
        quic_send_error(TooLarge).raw_os_error(),
        Some(libc::EMSGSIZE)
    );
    assert!(matches!(
        quic_send_error(UnsupportedByPeer)
            .get_ref()
            .and_then(|e| e.downcast_ref()),
        Some(UnsupportedByPeer)
    ));
}

type QuicSource = Option<std::sync::Arc<super::quic_client::BoundSocket>>;
async fn quic_connection(n: &Node, udp: bool) -> io::Result<(quinn::Connection, QuicSource)> {
    n.validate()?;
    let mut err = invalid();
    for addr in n.endpoints(&n.host, n.port).await? {
        match super::quic_client::connect(n, addr, b"h3").await {
            Ok((c, source)) => {
                super::quic_client::while_bound(&source, async {
                    if n.protocol == Protocol::Tuic {
                        super::tuic::authenticate(n, &c).await?;
                    } else if !super::hy_auth::authenticate(n, &c).await? && udp {
                        c.close(0u32.into(), b"");
                        return Err(io::ErrorKind::Unsupported.into());
                    }
                    Ok(())
                })
                .await?;
                return Ok((c, source));
            }
            Err(e) => err = e,
        }
    }
    Err(err)
}
pub async fn connect_tcp(
    node: Option<&Node>,
    target: SocketAddr,
    limit: Duration,
) -> io::Result<Box<dyn Tunnel>> {
    let Some(n) = node else {
        return Ok(Box::new(timeout(limit, TcpStream::connect(target)).await??));
    };
    if n.hops.is_empty() {
        if matches!(n.protocol, Protocol::Hysteria2 | Protocol::Tuic) {
            return timeout(limit, async {
                let (conn, source) = quic_connection(n, false).await?;
                super::quic_client::open_tunnel(source, async {
                    if n.protocol == Protocol::Tuic {
                        super::tuic::tcp(conn, target).await
                    } else {
                        super::hy_tcp::connect(conn, target).await
                    }
                })
                .await
            })
            .await?;
        }
        if n.protocol == Protocol::Anytls {
            return timeout(limit, multiplex(n, target, false)).await?;
        }
        return timeout(limit, async {
            handshake(n, Box::new(n.open().await?), target).await
        })
        .await?;
    }
    let (mut hop, mut stage) = (1, "resolve");
    let result = timeout(limit, async {
        let first = &n.hops[0];
        first.validate()?;
        let addresses = first.endpoints(&first.host, first.port).await?;
        stage = "connect";
        let mut tunnel: Box<dyn Tunnel> = Box::new(first.dial(addresses).await?);
        for (i, node) in n.hops.iter().enumerate() {
            let dest = if let Some(next) = n.hops.get(i + 1) {
                hop = i + 2;
                stage = "resolve";
                node.chain_target(next.endpoints(&next.host, next.port).await?)?
            } else {
                target
            };
            hop = i + 1;
            stage = "handshake";
            tunnel = handshake(node, tunnel, dest).await?;
        }
        Ok(tunnel)
    })
    .await
    .map_err(io::Error::from)
    .and_then(|r| r);
    result.map_err(|error| {
        io::Error::new(
            error.kind(),
            ChainFailure {
                hop,
                stage,
                denied: endpoint_denied(&error),
            },
        )
    })
}
fn authority(host: &str) -> std::borrow::Cow<'_, str> {
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]").into()
    } else {
        host.into()
    }
}
async fn wrap_stream(n: &Node, mut tunnel: Box<dyn Tunnel>) -> io::Result<Box<dyn Tunnel>> {
    if n.protocol != Protocol::Anytls
        && (matches!(n.protocol, Protocol::Https | Protocol::Trojan) || n.tls == Some(true))
    {
        tunnel = super::tls::wrap(tunnel, n).await?;
    }
    if let Some(service) = &n.grpc_service {
        return super::grpc::connect(
            tunnel,
            &authority(n.sni.as_deref().unwrap_or(&n.host)),
            service,
            n.protocol == Protocol::Trojan || n.tls == Some(true),
        )
        .await;
    }
    if n.http_upgrade == Some(true) {
        tunnel = super::http_upgrade::connect(
            tunnel,
            &authority(n.ws_host.as_deref().unwrap_or(&n.host)),
            n.ws_path.as_deref().unwrap_or("/"),
        )
        .await?;
    } else if n.ws_path.is_some() || n.ws_host.is_some() {
        tunnel = super::websocket::connect(
            tunnel,
            &authority(n.ws_host.as_deref().unwrap_or(&n.host)),
            n.ws_path.as_deref().unwrap_or("/"),
        )
        .await?;
    }
    Ok(tunnel)
}
async fn handshake(
    n: &Node,
    mut tunnel: Box<dyn Tunnel>,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    if n.protocol == Protocol::Shadowsocks {
        return super::ss::tcp(n, tunnel, target).await;
    }
    tunnel = wrap_stream(n, tunnel).await?;
    match n.protocol {
        Protocol::Socks4 | Protocol::Socks4a => {
            return super::socks4::connect(tunnel, n, target).await;
        }
        Protocol::Trojan | Protocol::Vless => {
            return super::vless::connect(tunnel, n, target).await;
        }
        Protocol::Https | Protocol::Http => http(&mut tunnel, n, target).await?,
        Protocol::Socks5 => {
            socks(&mut tunnel, n, 1, target).await?;
        }
        Protocol::Vmess => {
            return super::vm_body::connect(
                tunnel,
                n.vm_id()?,
                target,
                n.cipher.as_deref() == Some("chacha20-poly1305"),
                n.vmess_masking == Some(true),
                n.vmess_padding == Some(true),
            )
            .await;
        }
        Protocol::Tuic | Protocol::Hysteria2 => return Err(io::ErrorKind::Unsupported.into()),
        Protocol::Anytls => {
            let tls = super::tls::wrap(tunnel, n).await?;
            return super::any_session::Session::new(
                tls,
                n.password.as_deref().ok_or_else(invalid)?,
            )
            .await?
            .open(target)
            .await;
        }
        Protocol::Shadowsocks => unreachable!(),
    }
    Ok(tunnel)
}

async fn http(s: &mut impl Tunnel, n: &Node, target: SocketAddr) -> io::Result<()> {
    let mut req = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let (Some(u), Some(p)) = (&n.username, &n.password) {
        let token = STANDARD.encode(format!("{u}:{p}"));
        req.push_str(&format!("Proxy-Authorization: Basic {token}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await?;
    read_http_success(s).await
}

pub(super) async fn read_http_success(s: &mut impl Tunnel) -> io::Result<()> {
    // Never consume bytes belonging to the tunnel.
    let mut headers = Vec::new();
    // RFC 9112 §9.2: interim responses precede the final response. Keep
    // a single header budget across the sequence, not one per response.
    for _ in 0..16384 {
        headers.push(s.read_u8().await?);
        if !headers.ends_with(b"\r\n\r\n") {
            continue;
        }
        let end = headers
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(invalid)?;
        let status = &headers[..end];
        if status.iter().any(|&b| b.is_ascii_control() && b != b'\t') {
            return Err(invalid());
        }
        let Some(line) = status
            .strip_prefix(b"HTTP/1.1 ")
            .or_else(|| status.strip_prefix(b"HTTP/1.0 "))
        else {
            return Err(denied());
        };
        let [class, b'0'..=b'9', b'0'..=b'9', rest @ ..] = line else {
            return Err(denied());
        };
        if !rest.is_empty() && !rest.starts_with(b" ") {
            return Err(denied());
        }
        match class {
            b'2' => return Ok(()),
            b'1' if !line.starts_with(b"101") => headers.clear(),
            _ => return Err(denied()),
        }
    }
    Err(invalid())
}

fn address(buf: &mut Vec<u8>, target: SocketAddr) {
    match target.ip() {
        IpAddr::V4(ip) => {
            buf.push(1);
            buf.extend(ip.octets())
        }
        IpAddr::V6(ip) => {
            buf.push(4);
            buf.extend(ip.octets())
        }
    }
    buf.extend(target.port().to_be_bytes());
}
async fn socks(
    s: &mut impl Tunnel,
    n: &Node,
    cmd: u8,
    target: SocketAddr,
) -> io::Result<SocketAddr> {
    let method = if n.username.is_some() { 2 } else { 0 };
    s.write_all(&[5, 1, method]).await?;
    let mut reply = [0; 2];
    s.read_exact(&mut reply).await?;
    if reply != [5, method] {
        return Err(denied());
    }
    if let (Some(u), Some(p)) = (&n.username, &n.password) {
        let mut auth = vec![1, u.len() as u8];
        auth.extend(u.as_bytes());
        auth.push(p.len() as u8);
        auth.extend(p.as_bytes());
        s.write_all(&auth).await?;
        s.read_exact(&mut reply).await?;
        if reply != [1, 0] {
            return Err(denied());
        }
    }
    let mut req = vec![5, cmd, 0];
    address(&mut req, target);
    s.write_all(&req).await?;
    let mut head = [0; 4];
    s.read_exact(&mut head).await?;
    if head[0] != 5 || head[2] != 0 {
        return Err(invalid());
    }
    if head[1] != 0 {
        return Err(denied());
    }
    let ip = match head[3] {
        1 => IpAddr::V4(s.read_u32().await?.into()),
        4 => IpAddr::V6(s.read_u128().await?.into()),
        3 => {
            let mut domain = vec![0; s.read_u8().await? as usize];
            s.read_exact(&mut domain).await?;
            let port = s.read_u16().await?;
            if cmd == 1 {
                // CONNECT ignores the bound address and must not resolve it.
                return Ok(target);
            }
            let host = std::str::from_utf8(&domain).map_err(|_| invalid())?;
            return n
                .uncached_endpoints(host, port)
                .await?
                .into_iter()
                .next()
                .ok_or_else(invalid);
        }
        _ => return Err(invalid()),
    };
    Ok(SocketAddr::new(ip, s.read_u16().await?))
}

#[derive(Debug)]
struct RelayPortUnavailable;
impl fmt::Display for RelayPortUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no safe local UDP relay port")
    }
}
impl std::error::Error for RelayPortUnavailable {}
pub(super) fn relay_port_unavailable(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|e| e.is::<RelayPortUnavailable>())
}

// SOCKS UDP replies carry no association ID. Avoid immediate reuse of a
// recently closed port even if the relay and client tuple stay identical.
type RelayPair = (SocketAddr, SocketAddr);
#[derive(Default)]
struct Retired {
    expiry: std::collections::VecDeque<(std::time::Instant, RelayPair)>,
    pairs: std::collections::HashSet<RelayPair>,
    overflow: std::collections::HashMap<u16, std::time::Instant>,
}
impl Retired {
    fn prune(&mut self, now: std::time::Instant) {
        while let Some(&(until, pair)) = self.expiry.front()
            && until <= now
        {
            self.expiry.pop_front();
            self.pairs.remove(&pair);
        }
    }
    fn retire(&mut self, pair: RelayPair, now: std::time::Instant) {
        self.prune(now);
        let until = now + Duration::from_secs(60);
        if self.pairs.len() >= 65536 {
            // At capacity, protect only this port across relays. The fallback
            // has at most one deadline per u16 port.
            self.overflow.insert(pair.0.port(), until);
        } else if self.pairs.insert(pair) {
            self.expiry.push_back((until, pair));
        }
    }
    fn blocked(&mut self, pair: RelayPair, now: std::time::Instant) -> bool {
        self.prune(now);
        self.overflow.get(&pair.0.port()).is_some_and(|t| now < *t) || self.pairs.contains(&pair)
    }
}
static RETIRED_PORTS: std::sync::LazyLock<std::sync::Mutex<Retired>> =
    std::sync::LazyLock::new(Default::default);
impl Drop for UdpSession {
    fn drop(&mut self) {
        if let Self::Plain {
            socket,
            control: Some(_),
            ..
        } = self
            && let Ok(addr) = socket.local_addr()
            && let Ok(peer) = socket.peer_addr()
        {
            RETIRED_PORTS
                .lock()
                .unwrap()
                .retire((addr, peer), std::time::Instant::now());
        }
    }
}

pub enum UdpSession {
    Hy(Box<super::hy_udp::Datagrams>, QuicSource),
    Tuic(Box<super::tuic_udp::Datagrams>, QuicSource),
    Vmess(Box<super::vm_body::Datagrams>),
    Any(Box<super::any_udp::Datagrams>),
    Remote(Box<super::remote_datagram::Datagrams>),
    Shadowsocks(Box<super::ss::Datagrams>),
    Plain {
        socket: UdpSocket,
        source: Option<super::egress::SourceGuard>,
        control: Option<TcpStream>,
        header: Vec<u8>,
    },
}
pub async fn connect_udp(
    node: Option<&Node>,
    target: SocketAddr,
    limit: Duration,
) -> io::Result<UdpSession> {
    timeout(limit, async {
        let mut header = Vec::new();
        let (remote, control) = if let Some(n) = node {
            if !n.supports_udp() {
                return Err(io::ErrorKind::Unsupported.into());
            }
            if n.protocol == Protocol::Hysteria2 {
                let (conn, source) = quic_connection(n, true).await?;
                return Ok(UdpSession::Hy(
                    Box::new(super::hy_udp::new(conn, target)),
                    source,
                ));
            }
            if n.protocol == Protocol::Tuic {
                let (conn, source) = quic_connection(n, true).await?;
                return Ok(UdpSession::Tuic(
                    Box::new(super::tuic_udp::new(conn, target)),
                    source,
                ));
            }
            if n.protocol == Protocol::Anytls {
                let stream = multiplex(n, target, true).await?;
                return Ok(UdpSession::Any(Box::new(super::any_udp::new(
                    stream, target,
                ))));
            }
            if n.protocol == Protocol::Shadowsocks {
                n.validate()?;
                return Ok(UdpSession::Shadowsocks(Box::new(
                    super::ss::udp(n, target).await?,
                )));
            }
            let mut s = n.open().await?;
            if n.protocol == Protocol::Vmess {
                let stream = wrap_stream(n, Box::new(s)).await?;
                return Ok(UdpSession::Vmess(Box::new(
                    super::vm_body::udp(
                        stream,
                        n.vm_id()?,
                        target,
                        n.cipher.as_deref() == Some("chacha20-poly1305"),
                        n.vmess_masking == Some(true),
                        n.vmess_padding == Some(true),
                    )
                    .await?,
                )));
            }
            if matches!(n.protocol, Protocol::Vless | Protocol::Trojan) {
                let stream = wrap_stream(n, Box::new(s)).await?;
                return Ok(UdpSession::Remote(Box::new(
                    super::remote_datagram::connect(stream, n, target).await?,
                )));
            }
            let peer = s.peer_addr()?;
            let wildcard = if peer.is_ipv4() {
                SocketAddr::from(([0; 4], 0))
            } else {
                SocketAddr::from(([0; 16], 0))
            };
            let mut relay = socks(&mut s, n, 3, wildcard).await?;
            if relay.ip().is_unspecified() {
                relay.set_ip(peer.ip())
            }
            if !n.allowed(relay.ip()) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    EndpointDenied,
                ));
            }
            if relay.port() == 0 {
                return Err(invalid());
            }
            header.extend([0, 0, 0]);
            address(&mut header, target);
            (relay, Some(s))
        } else {
            (target, None)
        };
        let source = node
            .and_then(|n| n.interface.as_deref())
            .map(super::egress::SourceGuard::new);
        let mut skipped = Vec::new();
        let socket = loop {
            let socket = super::egress::udp(remote, node.and_then(|n| n.interface.as_deref()))
                .await
                .map_err(|error| {
                    // Held candidates can exhaust the bind range before the eighth try.
                    if control.is_some() && error.kind() == io::ErrorKind::AddrInUse {
                        io::Error::new(error.kind(), RelayPortUnavailable)
                    } else {
                        error
                    }
                })?;
            if control.is_none()
                || !RETIRED_PORTS.lock().unwrap().blocked(
                    (socket.local_addr()?, socket.peer_addr()?),
                    std::time::Instant::now(),
                )
            {
                break socket;
            }
            if skipped.len() >= 7 {
                return Err(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    RelayPortUnavailable,
                ));
            }
            skipped.push(socket);
        };
        Ok(UdpSession::Plain {
            socket,
            source,
            control,
            header,
        })
    })
    .await?
}
impl UdpSession {
    pub(super) fn source_valid(&self) -> bool {
        match self {
            Self::Plain {
                socket,
                source: Some(guard),
                ..
            } => guard.valid(|| socket.local_addr()),
            Self::Hy(_, Some(socket)) | Self::Tuic(_, Some(socket)) => socket.valid(),
            Self::Shadowsocks(s) => s.source_valid(),
            _ => true,
        }
    }
    pub async fn send(&self, data: &[u8]) -> io::Result<usize> {
        if !self.source_valid() {
            return Err(super::egress::withdrawal());
        }
        let (socket, control, header) = match self {
            Self::Vmess(s) => return s.send(data).await,
            Self::Hy(s, _) => return s.send(data).await,
            Self::Tuic(s, _) => return s.send(data).await,
            Self::Any(s) => return s.send(data).await,
            Self::Remote(s) => return s.send(data).await,
            Self::Shadowsocks(s) => return s.send(data).await,
            Self::Plain {
                socket,
                control,
                header,
                ..
            } => (socket, control, header),
        };
        if control.is_none() {
            return socket.send(data).await;
        }
        let mut pkt = header.clone();
        pkt.extend(data);
        socket.send(&pkt).await?;
        Ok(data.len())
    }
    /// Consume one datagram. A short destination returns EMSGSIZE without copying a prefix.
    pub async fn recv(&self, data: &mut [u8]) -> io::Result<usize> {
        let (socket, control, header) = match self {
            Self::Vmess(s) => return s.recv(data).await,
            Self::Hy(s, bound) => {
                return super::quic_client::while_bound(bound, s.recv(data)).await;
            }
            Self::Tuic(s, bound) => {
                return super::quic_client::while_bound(bound, s.recv(data)).await;
            }
            Self::Any(s) => return s.recv(data).await,
            Self::Remote(s) => return s.recv(data).await,
            Self::Shadowsocks(s) => return s.recv(data).await,
            Self::Plain {
                socket,
                control,
                header,
                ..
            } => (socket, control, header),
        };
        // One extra byte distinguishes a full buffer from a truncated packet.
        if control.is_none() && data.len() >= 65535 {
            return socket.recv(data).await;
        }
        let mut packet = vec![0; (header.len() + data.len().min(65535) + 1).min(65536)];
        let Some(control) = control else {
            let n = socket.recv(&mut packet).await?;
            return copy_datagram(&packet[..n], data);
        };
        loop {
            tokio::select! {
            closed=control.readable()=>{closed?;match control.try_read(&mut [0]){Err(e) if e.kind()==io::ErrorKind::WouldBlock=>continue,Err(e)=>return Err(e),Ok(_)=>return Err(io::ErrorKind::ConnectionAborted.into())}},
            n=socket.recv(&mut packet)=>{if let Some(payload)=packet[..n?].strip_prefix(header.as_slice()){return copy_datagram(payload, data)}}
            }
        }
    }
}

pub(super) fn copy_datagram(payload: &[u8], out: &mut [u8]) -> io::Result<usize> {
    out.get_mut(..payload.len())
        .ok_or_else(|| io::Error::from_raw_os_error(libc::EMSGSIZE))?
        .copy_from_slice(payload);
    Ok(payload.len())
}

#[tokio::test]
async fn short_udp_buffer_consumes_only_one_packet() {
    for socks in [false, true] {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.connect(peer.local_addr().unwrap()).await.unwrap();
        let dest = socket.local_addr().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let control = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (_server, _) = listener.accept().await.unwrap();
        let header = if socks {
            vec![0, 0, 0, 1, 127, 0, 0, 1, 0, 53]
        } else {
            vec![]
        };
        for body in [&b"abc"[..], b"", b"ok"] {
            peer.send_to(&[header.as_slice(), body].concat(), dest)
                .await
                .unwrap();
        }
        let session = UdpSession::Plain {
            socket,
            source: None,
            control: socks.then_some(control),
            header,
        };
        let mut out = [7; 2];
        assert_eq!(
            session.recv(&mut out).await.unwrap_err().raw_os_error(),
            Some(libc::EMSGSIZE)
        );
        assert_eq!(out, [7; 2]);
        assert_eq!(session.recv(&mut []).await.unwrap(), 0);
        assert_eq!(session.recv(&mut out).await.unwrap(), 2);
        assert_eq!(&out, b"ok");
    }
}

#[cfg(test)]
#[path = "mux_revision.rs"]
mod mux_revision;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    const LIMIT: Duration = Duration::from_secs(2);
    #[tokio::test]
    async fn malformed_http_status_is_not_success() {
        for status in ["200\rbroken", "200 OK\nextra", "200 OK\0"] {
            let (mut client, mut peer) = tokio::io::duplex(256);
            peer.write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
                .await
                .unwrap();
            peer.shutdown().await.unwrap();
            assert!(read_http_success(&mut client).await.is_err());
        }
    }
    #[tokio::test]
    async fn connect_interim_responses_preserve_tunnel_boundary() {
        let (node, _) = proxy(Protocol::Http).await;
        let target = "[2001:db8::1]:443".parse().unwrap();
        for (code, success) in [(204, true), (299, true), (407, false), (101, false)] {
            let (mut client, mut peer) = tokio::io::duplex(1024);
            let reply = format!(
                "HTTP/1.1 103 Early Hints\r\nX-A: a\r\n\r\nHTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 {code} Result\r\n\r\ntunnel"
            );
            peer.write_all(reply.as_bytes()).await.unwrap();
            peer.shutdown().await.unwrap();
            assert_eq!(http(&mut client, &node, target).await.is_ok(), success);
            if success {
                let mut data = Vec::new();
                client.read_to_end(&mut data).await.unwrap();
                assert_eq!(data, b"tunnel");
            }
        }
    }
    #[tokio::test]
    async fn connect_header_limit_is_shared_by_interim_responses() {
        let (node, _) = proxy(Protocol::Http).await;
        let (mut client, mut peer) = tokio::io::duplex(32768);
        let reply = "HTTP/1.1 103 Early Hints\r\n\r\n".repeat(650) + "HTTP/1.1 200 OK\r\n\r\n";
        peer.write_all(reply.as_bytes()).await.unwrap();
        peer.shutdown().await.unwrap();
        let result = http(&mut client, &node, "127.0.0.1:443".parse().unwrap()).await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    async fn proxy(protocol: Protocol) -> (Node, TcpListener) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        (
            Node {
                name: "test".into(),
                ws_host: None,
                ws_path: None,
                http_upgrade: None,
                grpc_service: None,
                alpn: vec![],
                vmess_masking: None,
                vmess_padding: None,
                account: None,
                hops: vec![],
                endpoint_cache: Default::default(),
                alternate_resolvers: vec![],
                denied: Default::default(),
                protocol,
                host: "127.0.0.1".into(),
                port: server.local_addr().unwrap().port(),
                username: Some("u".into()),
                password: Some("p".into()),
                udp: None,
                tfo: None,
                mptcp: None,
                obfs_host: None,
                cipher: None,
                sni: None,
                tls: None,
                interface: None,
                resolver: None,
            },
            server,
        )
    }
    #[tokio::test]
    async fn endpoint_cache_is_local_and_rechecks_policy() {
        let (mut node, _) = proxy(Protocol::Socks5).await;
        node.host = "proxy.test".into();
        node.resolver = Some("127.0.0.1:53".parse().unwrap());
        let clone = node.clone();
        let serialized = serde_json::to_string(&node).unwrap();
        let now = tokio::time::Instant::now();
        let addr = SocketAddr::new("192.0.2.1".parse().unwrap(), node.port);
        let answer = || Answer {
            token: Default::default(),
            host: node.host.clone(),
            port: node.port,
            interface: None,
            resolver: node.resolver,
            alternates: vec![],
            addresses: vec![addr],
            expires: now + Duration::from_secs(30),
        };
        let expires = answer().expires;
        let mut slot = Some(answer());
        assert!(
            node.endpoint_cache
                .lookup(&mut slot, &node, expires)
                .is_none()
        );
        assert!(
            node.endpoint_cache
                .lookup(&mut slot, &node, expires)
                .is_none()
        );
        assert_eq!(clone.endpoint_cache.counts(), [0, 2, 1, 0]);
        let answer = answer();
        let current = answer.token.clone();
        *node.endpoint_cache.0.slot.lock().await = Some(answer);
        clone.invalidate(Some(Default::default()));
        assert_eq!(
            clone.endpoints(&clone.host, clone.port).await.unwrap(),
            vec![addr]
        );
        let fresh: Node = serde_json::from_str(&serialized).unwrap();
        assert_eq!(fresh, node);
        assert!(fresh.endpoint_cache.0.slot.lock().await.is_none());
        assert_eq!(serialized, serde_json::to_string(&node).unwrap());
        node.denied = vec![super::super::policy::Prefix::parse("192.0.2.0/24").unwrap()].into();
        assert_eq!(
            node.endpoints(&node.host, node.port)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fresh.endpoint_cache.counts(), [0; 4]);
        assert_eq!(node.endpoint_cache.counts(), [2, 2, 1, 0]);
        clone.invalidate(Some(current));
        assert_eq!(node.endpoint_cache.counts(), [2, 2, 1, 1]);
        assert!(node.endpoint_cache.0.slot.lock().await.is_none());
    }
    #[tokio::test]
    async fn ipv6_upgrade_authority() {
        let (mut node, _) = proxy(Protocol::Vless).await;
        node.host = "2001:db8::1".into();
        node.username = None;
        node.password = Some("00112233-4455-6677-8899-aabbccddeeff".into());
        node.ws_path = Some("/test".into());
        node.validate().unwrap();
        node.http_upgrade = Some(true);
        node.validate().unwrap();
        let (client, mut peer) = tokio::io::duplex(512);
        peer.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n").await.unwrap();
        let tunnel = wrap_stream(&node, Box::new(client)).await.unwrap();
        drop(tunnel);
        let mut request = String::new();
        peer.read_to_string(&mut request).await.unwrap();
        assert!(request.contains("\r\nHost: [2001:db8::1]\r\n"));
    }
    #[tokio::test]
    async fn mptcp_rejects_bound_egress() {
        let (mut node, _) = proxy(Protocol::Http).await;
        node.mptcp = Some(true);
        node.validate().unwrap();
        node.denied = vec![super::super::policy::Prefix::parse("198.51.100.0/24").unwrap()].into();
        assert!(endpoint_denied(&node.open().await.unwrap_err()));
        node.interface = Some("wan0".into());
        assert!(node.validate().is_err());
        node.mptcp = None;
        node.validate().unwrap();
    }
    #[tokio::test]
    async fn vmess_padding_requires_masking() {
        let (mut n, _) = proxy(Protocol::Trojan).await;
        n.username = None;
        n.validate().unwrap();
        n.vmess_padding = Some(true);
        n.vmess_masking = Some(true);
        assert!(n.validate().is_err());
        n.protocol = Protocol::Vmess;
        n.password = Some("c4ea0111-336e-4441-8cf0-314a45ac7b91".into());
        n.cipher = Some("aes-128-gcm".into());
        n.validate().unwrap();
        for flag in [None, Some(false)] {
            n.vmess_masking = flag;
            assert!(n.validate().is_err());
        }
    }
    #[tokio::test]
    async fn alpn_respects_transport() {
        let (mut n, _server) = proxy(Protocol::Https).await;
        n.alpn = vec!["http/1.1".into()];
        n.validate().unwrap();
        n.alpn.push("h2".into());
        assert!(n.validate().is_err());
        n.protocol = Protocol::Trojan;
        n.username = None;
        n.validate().unwrap();
        n.grpc_service = Some("edge".into());
        assert!(n.validate().is_err());
        n.alpn = vec!["h2".into()];
        n.validate().unwrap();
        n.grpc_service = None;
        n.ws_path = Some("/".into());
        assert!(n.validate().is_err());
        n.ws_path = None;
        n.alpn.push("h2".into());
        assert!(n.validate().is_err());
        n.protocol = Protocol::Http;
        n.alpn = vec!["http/1.1".into()];
        assert!(n.validate().is_err());
    }
    #[tokio::test]
    async fn udp_chain_distinguishes_composition_from_hop_failure() {
        let (mut chain, _server) = proxy(Protocol::Socks5).await;
        assert_eq!(chain.udp_chain_failure(), None);
        chain.hops = vec![chain.clone(), chain.clone()];
        assert_eq!(
            chain.udp_chain_failure(),
            Some((1, "udp_chain_unsupported"))
        );
        chain.hops[1].udp = Some(false);
        assert_eq!(chain.udp_chain_failure(), Some((2, "udp_unsupported")));
    }
    #[tokio::test]
    async fn chain_respects_family_after_endpoint_filter() {
        let (mut node, _server) = proxy(Protocol::Socks5).await;
        let v4 = "192.0.2.1:443".parse().unwrap();
        let v6 = "[2001:db8::1]:443".parse().unwrap();
        assert_eq!(node.chain_target(vec![v6, v4]).unwrap(), v6);
        node.denied = vec![super::super::policy::Prefix::parse("192.0.2.0/24").unwrap()].into();
        for protocol in [Protocol::Socks4, Protocol::Socks4a] {
            node.protocol = protocol;
            assert_eq!(node.chain_target(vec![v6, v4]).unwrap(), v4);
            let allowed = node.filter_candidates(vec![v6, v4]).unwrap();
            assert_eq!(
                node.chain_target(allowed).unwrap_err().kind(),
                io::ErrorKind::Unsupported
            );
        }
    }
    #[tokio::test]
    async fn denied_endpoints_are_not_dialed() {
        let (mut node, _server) = proxy(Protocol::Socks5).await;
        let target = "192.0.2.1:53".parse().unwrap();
        node.denied = ["127.0.0.0/8", "::1"]
            .map(|cidr| super::super::policy::Prefix::parse(cidr).unwrap())
            .to_vec()
            .into();
        let public = "192.0.2.1:443".parse().unwrap();
        let mixed = vec![
            "[::ffff:127.0.0.1]:443".parse().unwrap(),
            public,
            "[::1]:443".parse().unwrap(),
        ];
        assert_eq!(node.filter_candidates(mixed).unwrap(), vec![public]);
        for host in ["127.0.0.1", "::ffff:127.0.0.1", "localhost"] {
            node.host = host.into();
            assert_eq!(
                node.open().await.unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        node.protocol = Protocol::Shadowsocks;
        node.username = None;
        assert!(
            matches!(connect_udp(Some(&node),target,LIMIT).await,Err(e) if e.kind()==io::ErrorKind::PermissionDenied)
        );
    }
    #[tokio::test]
    async fn denied_udp_relay_is_not_used() {
        for mut response in [
            vec![5, 0, 0, 1, 127, 0, 0, 2],
            vec![5, 0, 0, 3, 9, 49, 50, 55, 46, 48, 46, 48, 46, 50],
        ] {
            let (mut node, server) = proxy(Protocol::Socks5).await;
            node.denied = vec![super::super::policy::Prefix::parse("127.0.0.2").unwrap()].into();
            response.extend([0, 53]);
            let task = tokio::spawn(async move {
                let mut peer = authenticate(server).await;
                expect(&mut peer, &[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                peer.write_all(&response).await.unwrap();
            });
            let result = connect_udp(Some(&node), "192.0.2.1:53".parse().unwrap(), LIMIT).await;
            assert!(matches!(result,Err(e) if e.kind()==io::ErrorKind::PermissionDenied));
            task.await.unwrap();
        }
    }
    async fn expect(s: &mut (impl tokio::io::AsyncRead + Unpin), bytes: &[u8]) {
        let mut got = vec![0; bytes.len()];
        s.read_exact(&mut got).await.unwrap();
        assert_eq!(got, bytes)
    }
    async fn authenticate(server: TcpListener) -> TcpStream {
        let (mut s, _) = server.accept().await.unwrap();
        expect(&mut s, &[5, 1, 2]).await;
        s.write_all(&[5, 2]).await.unwrap();
        expect(&mut s, &[1, 1, 117, 1, 112]).await;
        s.write_all(&[1, 0]).await.unwrap();
        s
    }
    #[tokio::test]
    async fn basic_rejects_ascii_controls() {
        for protocol in [Protocol::Http, Protocol::Https] {
            let (mut node, _) = proxy(protocol).await;
            assert!(node.validate().is_ok());
            for ctl in [0u8, 9, 10, 13, 31, 127] {
                node.username = Some(format!("u{}", char::from(ctl)));
                assert!(node.validate().is_err());
                node.username = Some("u".into());
                node.password = Some(format!("p{}", char::from(ctl)));
                assert!(node.validate().is_err());
                node.password = Some("p:ok".into());
                assert!(node.validate().is_ok());
            }
        }
    }
    #[tokio::test]
    async fn connect_ipv6_authority_ignores_success_framing() {
        let (mut n, _) = proxy(Protocol::Http).await;
        n.username = None;
        n.password = None;
        let (mut stream, mut peer) = tokio::io::duplex(512);
        peer.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n*",
        )
        .await
        .unwrap();
        http(&mut stream, &n, "[2001:db8::1]:443".parse().unwrap())
            .await
            .unwrap();
        stream.shutdown().await.unwrap();
        let mut request = Vec::new();
        peer.read_to_end(&mut request).await.unwrap();
        assert_eq!(
            request,
            b"CONNECT [2001:db8::1]:443 HTTP/1.1\r\nHost: [2001:db8::1]:443\r\n\r\n"
        );
        assert_eq!(stream.read_u8().await.unwrap(), b'*');
    }
    #[tokio::test]
    async fn tcp_tunnels_preserve_early_data() {
        for protocol in [Protocol::Socks5, Protocol::Http] {
            let (node, server) = proxy(protocol).await;
            let task = tokio::spawn(async move {
                match protocol {
                    Protocol::Socks5 => {
                        let mut s = authenticate(server).await;
                        expect(&mut s, &[5, 1, 0, 1, 127, 0, 0, 1, 1, 187]).await;
                        s.write_all(&[5, 0, 0, 3, 1, 120, 0, 0, 42]).await.unwrap()
                    }
                    Protocol::Shadowsocks
                    | Protocol::Socks4
                    | Protocol::Socks4a
                    | Protocol::Https
                    | Protocol::Vmess
                    | Protocol::Hysteria2
                    | Protocol::Tuic
                    | Protocol::Anytls
                    | Protocol::Trojan
                    | Protocol::Vless => unreachable!(),
                    Protocol::Http => {
                        let (mut s, _) = server.accept().await.unwrap();
                        expect(&mut s,b"CONNECT 127.0.0.1:443 HTTP/1.1\r\nHost: 127.0.0.1:443\r\nProxy-Authorization: Basic dTpw\r\n\r\n").await;
                        s.write_all(b"HTTP/1.1 200 OK\r\n\r\n*").await.unwrap()
                    }
                }
            });
            let mut stream = connect_tcp(Some(&node), "127.0.0.1:443".parse().unwrap(), LIMIT)
                .await
                .unwrap();
            expect(&mut stream, b"*").await;
            task.await.unwrap();
        }
    }
    #[tokio::test]
    async fn retirement_overflow_does_not_block_other_ports() {
        let mut retired = Retired::default();
        let now = std::time::Instant::now();
        let local: SocketAddr = "192.0.2.1:45000".parse().unwrap();
        for i in 0..65536u32 {
            retired.retire(
                (local, SocketAddr::from((std::net::Ipv4Addr::from(i), 1080))),
                now,
            );
        }
        let peer = "192.0.2.2:1080".parse().unwrap();
        retired.retire((local, peer), now);
        assert!(retired.blocked((local, peer), now));
        assert!(!retired.blocked((SocketAddr::new(local.ip(), 45001), peer), now));
        assert!(!retired.blocked((local, peer), now + Duration::from_secs(60)));
    }
    #[tokio::test]
    async fn retired_ports_are_scoped_and_expire() {
        let mut retired = Retired::default();
        let now = std::time::Instant::now();
        let pair = (
            "192.0.2.1:45000".parse().unwrap(),
            "192.0.2.2:1080".parse().unwrap(),
        );
        retired.retire(pair, now);
        assert!(retired.blocked(pair, now));
        assert!(!retired.blocked((pair.0, "192.0.2.3:1080".parse().unwrap()), now));
        assert!(!retired.blocked(pair, now + Duration::from_secs(60)));
        assert!(retired.pairs.is_empty());
    }
    #[tokio::test]
    async fn socks_udp_ipv6_filters_unrelated_datagrams() {
        let (node, server) = proxy(Protocol::Socks5).await;
        let relay = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = relay.local_addr().unwrap().port().to_be_bytes();
        let task = tokio::spawn(async move {
            let mut s = authenticate(server).await;
            expect(&mut s, &[5, 3, 0, 1, 0, 0, 0, 0, 0, 0]).await;
            s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, port[0], port[1]])
                .await
                .unwrap();
            s
        });
        let session = connect_udp(Some(&node), "[::1]:53".parse().unwrap(), LIMIT)
            .await
            .unwrap();
        let control = task.await.unwrap();
        session.send(b"a").await.unwrap();
        let mut buf = [0; 64];
        let (n, addr) = timeout(LIMIT, relay.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(n, 23);
        assert_eq!(&buf[..4], &[0, 0, 0, 4]);
        assert_eq!(&buf[19..23], &[1, 0, 53, 97]);
        buf[21] = 54;
        relay.send_to(&buf[..n], addr).await.unwrap();
        buf[21] = 53;
        buf[2] = 1; // RFC 1928 §7: drop unsupported fragments.
        relay.send_to(&buf[..n], addr).await.unwrap();
        buf[2] = 0;
        buf[22] = 98;
        relay.send_to(&buf[..n], addr).await.unwrap();
        assert_eq!(
            timeout(LIMIT, session.recv(&mut buf))
                .await
                .unwrap()
                .unwrap(),
            1
        );
        assert_eq!(buf[0], 98);
        drop(control);
        assert!(
            timeout(LIMIT, session.recv(&mut buf))
                .await
                .unwrap()
                .is_err()
        );
    }
    #[tokio::test]
    async fn chain_errors_preserve_classification_without_secrets() {
        let (mut first, listener) = proxy(Protocol::Socks5).await;
        first.password = Some("secret-password".into());
        first.name = "secret-name".into();
        let mut second = first.clone();
        second.denied = vec![super::super::policy::Prefix::parse("127.0.0.0/8").unwrap()].into();
        let mut chain = first.clone();
        chain.hops = vec![first.clone(), second];
        let target = "192.0.2.1:443".parse().unwrap();
        let err = connect_tcp(Some(&chain), target, LIMIT).await.unwrap_err();
        assert_eq!(chain_failure(&err), Some((2, "resolve")));
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(endpoint_denied(&err));
        let log = format!("{err:?} {err}");
        for sensitive in ["secret-password", "secret-name", "127.0.0.1", "192.0.2.1"] {
            assert!(!log.contains(sensitive));
        }
        chain.hops[1] = first;
        let err = connect_tcp(Some(&chain), target, Duration::from_millis(100))
            .await
            .unwrap_err();
        assert_eq!(chain_failure(&err), Some((1, "handshake")));
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(!endpoint_denied(&err));
        drop(listener);
        let err = connect_tcp(Some(&chain), target, LIMIT).await.unwrap_err();
        assert_eq!(chain_failure(&err), Some((1, "connect")));
        assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused);
        assert_eq!(chain_failure(&denied()), None);
    }
    #[tokio::test]
    async fn fails_closed() {
        let (node, server) = proxy(Protocol::Socks5).await;
        let addr = server.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut s, _) = server.accept().await.unwrap();
            expect(&mut s, &[5, 1, 2]).await;
            s.write_all(&[5, 0]).await.unwrap();
            server
        });
        assert_eq!(
            connect_tcp(Some(&node), addr, LIMIT)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        let _server = task.await.unwrap();
        assert_eq!(
            connect_tcp(Some(&node), addr, Duration::from_millis(50))
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
    }
    #[tokio::test]
    async fn node_flags_gate_transport() {
        use std::os::fd::AsRawFd;
        for protocol in [Protocol::Http, Protocol::Socks5, Protocol::Shadowsocks] {
            let (mut n, server) = proxy(protocol).await;
            if protocol == Protocol::Shadowsocks {
                n.username = None;
            }
            n.udp = Some(false);
            n.tfo = Some(true);
            assert!(
                matches!(connect_udp(Some(&n),server.local_addr().unwrap(),LIMIT).await,Err(e) if e.kind()==io::ErrorKind::Unsupported)
            );
            let socket = timeout(LIMIT, n.open()).await.unwrap().unwrap();
            let mut enabled: libc::c_int = -1;
            let mut size = std::mem::size_of_val(&enabled) as libc::socklen_t;
            // SAFETY: output buffer and size are live and correctly sized.
            assert_eq!(
                unsafe {
                    libc::getsockopt(
                        socket.as_raw_fd(),
                        libc::IPPROTO_TCP,
                        libc::TCP_FASTOPEN_CONNECT,
                        (&mut enabled as *mut libc::c_int).cast(),
                        &mut size,
                    )
                },
                0
            );
            assert_eq!(enabled, i32::from(protocol != Protocol::Http));
        }
    }
    #[tokio::test]
    async fn direct() {
        let (_, server) = proxy(Protocol::Http).await;
        let mut tcp = connect_tcp(None, server.local_addr().unwrap(), LIMIT)
            .await
            .unwrap();
        tcp.write_all(b"ok").await.unwrap();
        expect(&mut server.accept().await.unwrap().0, b"ok").await;
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let session = connect_udp(None, socket.local_addr().unwrap(), LIMIT)
            .await
            .unwrap();
        session.send(b"d").await.unwrap();
        let mut buf = [0];
        let (_, addr) = socket.recv_from(&mut buf).await.unwrap();
        socket.send_to(&buf, addr).await.unwrap();
        assert_eq!(
            timeout(LIMIT, session.recv(&mut buf))
                .await
                .unwrap()
                .unwrap(),
            1
        );
        assert_eq!(buf, [100]);
    }
}
