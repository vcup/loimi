//! Transport and clock seams.
//!
//! [`LanRuntime`] owns the DHCP and DNS sockets; [`LanClock`] owns the wall
//! clock. Both are injected so the lifecycle can be tested without binding a
//! privileged port, and so time-dependent lease outcomes are reproducible.

use crate::{
    Error,
    lan::{
        dhcp::DhcpHandler,
        dns_service::{DnsHandler, DnsTransport, tcp_message},
        plan::DHCP_SERVER_PORT,
    },
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Bound handler handles plus the addresses each service listens on.
#[derive(Clone)]
pub struct LanHandlers {
    pub dhcp: Arc<dyn DhcpHandler>,
    pub dns: Arc<dyn DnsHandler>,
    pub dhcp_bind: SocketAddr,
    pub dns_bind: SocketAddr,
}

/// Addresses actually bound, reported back to the service after a start.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BindSummary {
    pub dhcp: SocketAddr,
    /// The DNS listen address only when **both** UDP and TCP were reserved.
    ///
    /// `None` means the DNS pair did not bind: the caller must not advertise a
    /// resolver (DHCP option 6) and must report the accompanying [`DnsBindFailure`].
    pub dns: Option<SocketAddr>,
    /// Why the DNS pair did not bind, when `dns` is `None`.
    ///
    /// The DHCP socket is bound and will serve. The failure is carried here so
    /// `LanStatus::dns_bind_error` can name the DNS side instead of claiming a
    /// resolver; it is `None` exactly when `dns` is `Some`.
    pub dns_error: Option<DnsBindFailure>,
}

/// A DNS socket role that could not be bound, with the OS error text.
///
/// Only a DNS role is reported this way. A DHCP bind failure is the whole start
/// failing (`Err` with kind `bind_failed`): there is no DHCP listener to serve.
/// A DNS failure happens beside an already-bound DHCP socket and must not
/// discard it; the failure travels to `LanStatus::dns_bind_error` so status and
/// observation name the failed DNS side without claiming a resolver.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DnsBindFailure {
    /// `dns_tcp` or `dns_udp`.
    pub role: &'static str,
    /// The address the pair was requested at.
    pub address: SocketAddr,
    /// The named role/address bind error, including the OS error.
    pub message: String,
}

impl DnsBindFailure {
    fn from_error(error: &Error, requested: SocketAddr) -> Self {
        let role = if error.message().starts_with("dns_tcp ") {
            "dns_tcp"
        } else if error.message().starts_with("dns_udp ") {
            "dns_udp"
        } else {
            "dns"
        };
        let address = error
            .message()
            .split_once(' ')
            .and_then(|(_, rest)| rest.split_once(": "))
            .and_then(|(address, _)| address.parse().ok())
            .unwrap_or(requested);
        Self {
            role,
            address,
            message: error.message().to_owned(),
        }
    }
}

/// Owns the LAN sockets for one start/stop cycle.
///
/// The lifecycle splits a start into two phases so that no kernel resource is
/// taken before the sockets exist: [`LanRuntime::bind`] reserves the DHCP and DNS
/// sockets, `LanService` then establishes NAT/forwarding ownership, and only then
/// [`LanRuntime::activate`] starts serving traffic on the reserved sockets. A
/// missing port therefore fails while this slice owns nothing — no `ip_forward`
/// write, no record, no lease book.
///
/// Both phases have defaults so a single-phase runtime (a test seam, a
/// forwarding-only fake) keeps working: `bind` defaults to [`LanRuntime::start`]
/// and `activate` to a no-op. [`SocketLanRuntime`] overrides both.
pub trait LanRuntime: Send + Sync {
    fn start(&self, handlers: LanHandlers) -> Result<BindSummary, Error>;
    fn stop(&self) -> Result<(), Error>;

    /// Reserves the sockets without serving on them yet.
    ///
    /// The default is [`LanRuntime::start`]: a runtime that cannot bind ahead of
    /// activation keeps its one-phase behaviour, so the lifecycle's later
    /// `activate` is a no-op for it.
    fn bind(&self, handlers: LanHandlers) -> Result<BindSummary, Error> {
        self.start(handlers)
    }

    /// Starts serving on sockets reserved by [`LanRuntime::bind`].
    ///
    /// The default is a no-op because `bind` already started the runtime. The
    /// error, when one is returned, means the runtime may still hold the sockets;
    /// the lifecycle unbinds and releases NAT before deciding whether that cleanup
    /// was complete.
    fn activate(&self) -> Result<(), Error> {
        Ok(())
    }
}

/// Wall clock seam. Production uses [`SystemClock`]; tests freeze time.
pub trait LanClock: Send + Sync {
    fn now_seconds(&self) -> u64;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl LanClock for SystemClock {
    fn now_seconds(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }
}

const CLIENT_PORT: u16 = 68;
const POLL: Duration = Duration::from_millis(200);
const DHCP_MAX_FRAME: usize = 1_500;
const DNS_MAX_MESSAGE: usize = 65_535;

/// How long a TCP connection may sit between complete messages.
///
/// RFC 7766 §6.2.3: "it is RECOMMENDED that the default server application-level
/// idle period be on the order of seconds" and "servers SHOULD reset the idle
/// timeout on the receipt of a full DNS message, rather than on receipt of any
/// part of a DNS message". A connection that has sent its last answer and gone
/// quiet is closed after this period, which is also what lets `stop` terminate a
/// reused connection promptly.
const TCP_IDLE_TIMEOUT: Duration = Duration::from_secs(10);

/// Answering every pipelined query needs one worker per connection (RFC 7766
/// §6.2.1.1: the server "SHOULD process TCP queries concurrently"). RFC 7766
/// §6.2.2 also allows a cap; past it a connection is accepted and closed at once
/// rather than queued behind a possibly infinite backlog.
const MAX_TCP_CONNECTIONS: usize = 64;

fn bind_error(role: &str, address: SocketAddr, error: std::io::Error) -> Error {
    Error::new("lan_bind", format!("{role} {address}: {error}")).with_kind("bind_failed")
}

/// How many times the DNS port pair is re-picked after losing the UDP side.
///
/// DNS serves UDP and TCP on **one** port (RFC 1035 §4.2), and there is no API
/// that binds both at once, so the port is chosen by binding TCP to `:0` and then
/// claiming the same number for UDP. Those are two separate allocations: the UDP
/// port space is not reserved when the TCP listener takes a number, so another
/// process — in this test binary, another test binding an ephemeral UDP socket —
/// can hold the matching UDP port in that window. Reproduced at roughly 3 losses
/// per 9 600 attempts here, which is often enough to fail a parallel `cargo test`
/// and rare enough to look like anything but a bind race.
///
/// Retrying is the correct repair, and it needs to be the *pair* that is retried:
/// holding a TCP port whose UDP twin is taken and retrying only the UDP bind would
/// always fail on that port. Each attempt re-picks a fresh ephemeral port, so the
/// only way to exhaust this budget is a genuinely exhausted port space, which the
/// caller then sees as `bind_failed`.
const DNS_PAIR_ATTEMPTS: u32 = 16;

/// Binds the DNS TCP listener and its UDP twin on one port.
///
/// Returns the bound pair and the address both are reachable at. The same-port
/// contract is checked rather than assumed: the UDP address is compared against the
/// TCP address, so a kernel that ever mapped `:0` to different families' port
/// spaces could not silently produce a pair that answers UDP and TCP on different
/// numbers.
fn bind_dns_pair(requested: SocketAddr) -> Result<(TcpListener, UdpSocket, SocketAddr), Error> {
    bind_dns_pair_with(requested, &SystemBinder)
}

/// The two allocations [`bind_dns_pair`] makes, behind a seam.
///
/// The collision this loop recovers from is a timing window between two real
/// syscalls, so a test can only pin it by controlling the second one. `SystemBinder`
/// is the production seam (`TcpListener::bind`/`UdpSocket::bind` with nothing in
/// between); the fault-injection tests below supply a binder that takes a UDP port
/// after the TCP side has already chosen it.
///
/// Keeping the pair loop under this seam is what makes the regression a *causal*
/// test: without it the test could only hold ports and hope the helper picked one.
trait DnsPairBinder {
    /// Binds the TCP listener on `requested` and returns it with the assigned address.
    fn bind_tcp(&self, requested: SocketAddr) -> std::io::Result<(TcpListener, SocketAddr)>;
    /// Binds the UDP socket on `assigned` (the same address the TCP side got).
    fn bind_udp(&self, assigned: SocketAddr) -> std::io::Result<UdpSocket>;
}

struct SystemBinder;

impl DnsPairBinder for SystemBinder {
    fn bind_tcp(&self, requested: SocketAddr) -> std::io::Result<(TcpListener, SocketAddr)> {
        let tcp = TcpListener::bind(requested)?;
        let assigned = tcp.local_addr()?;
        Ok((tcp, assigned))
    }

    fn bind_udp(&self, assigned: SocketAddr) -> std::io::Result<UdpSocket> {
        UdpSocket::bind(assigned)
    }
}

fn bind_dns_pair_with<B: DnsPairBinder>(
    requested: SocketAddr,
    binder: &B,
) -> Result<(TcpListener, UdpSocket, SocketAddr), Error> {
    let mut last: Option<std::io::Error> = None;
    for _ in 0..DNS_PAIR_ATTEMPTS {
        let (tcp, assigned) = binder
            .bind_tcp(requested)
            .map_err(|error| bind_error("dns_tcp", requested, error))?;
        match binder.bind_udp(assigned) {
            Ok(udp) => {
                let udp_address = udp
                    .local_addr()
                    .map_err(|error| bind_error("dns_udp", assigned, error))?;
                if udp_address.port() != assigned.port() {
                    return Err(Error::new(
                        "lan_bind",
                        format!(
                            "dns_udp {udp_address}: UDP and TCP bound different ports, \
                             which breaks the one-port DNS contract"
                        ),
                    )
                    .with_kind("bind_failed"));
                }
                return Ok((tcp, udp, assigned));
            }
            // Another process took this UDP port after TCP chose it. Drop the TCP
            // side and let the next attempt pick a different number; `tcp` is moved
            // out of scope at the end of the iteration.
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => last = Some(error),
            Err(error) => return Err(bind_error("dns_udp", assigned, error)),
        }
    }
    Err(bind_error(
        "dns_udp",
        requested,
        last.unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "no DNS port pair could be bound",
            )
        }),
    ))
}

/// Sockets reserved by `bind`, with the handlers their threads will serve.
struct Bound {
    dhcp: UdpSocket,
    /// The DNS pair is one failure domain: both sides are reserved or neither
    /// is. A DNS bind failure drops only these sockets; the DHCP socket stays
    /// reserved and keeps serving.
    dns: Option<DnsBound>,
    handlers: LanHandlers,
}

/// One reserved DNS port pair (UDP and TCP on the same number).
struct DnsBound {
    tcp: TcpListener,
    udp: UdpSocket,
    address: SocketAddr,
}

struct Running {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

#[derive(Default)]
struct RuntimeState {
    /// Reserved sockets, not yet serving.
    bound: Option<Bound>,
    /// Serving sockets owned by the worker threads.
    running: Option<Running>,
}

fn bind_dhcp(address: SocketAddr, interface: Option<&str>) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Socket, Type};

    let socket = Socket::new(Domain::for_address(address), Type::DGRAM, None)?;
    if let Some(name) = interface {
        if name.is_empty() || name.contains('\0') || name.len() >= libc::IFNAMSIZ {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        // Linux checks device overlap at bind time. Keep same-device binds exclusive.
        socket.bind_device(Some(name.as_bytes()))?;
    }
    socket.bind(&address.into())?;
    Ok(socket.into())
}

/// Production runtime: one blocking thread per socket, all stopped together.
///
/// `bind` reserves the DHCP and DNS sockets and records the addresses the OS
/// assigned; `activate` spawns the three serving threads on exactly those
/// sockets. Keeping the sockets in the struct between the two calls is what makes
/// the reservation real: the port is held from before the NAT writes until
/// `stop`, and a second `bind` while one is held is refused rather than
/// shadowing the first.
#[derive(Default)]
pub struct SocketLanRuntime {
    state: Mutex<RuntimeState>,
}

impl SocketLanRuntime {
    pub fn new() -> Self {
        Self::default()
    }
}

impl LanRuntime for SocketLanRuntime {
    fn bind(&self, handlers: LanHandlers) -> Result<BindSummary, Error> {
        let mut state = self.state.lock().map_err(|_| {
            Error::new("lan_bind", "runtime lock poisoned").with_kind("bind_failed")
        })?;
        if state.bound.is_some() || state.running.is_some() {
            return Err(Error::new("lan_bind", "LAN runtime is already started")
                .with_kind("already_started"));
        }
        let dhcp = bind_dhcp(handlers.dhcp_bind, handlers.dhcp.interface())
            .map_err(|error| bind_error("dhcp", handlers.dhcp_bind, error))?;
        dhcp.set_read_timeout(Some(POLL))
            .map_err(|error| bind_error("dhcp", handlers.dhcp_bind, error))?;
        // Replies to a client without an address are broadcast frames.
        enable_broadcast(&dhcp).map_err(|error| bind_error("dhcp", handlers.dhcp_bind, error))?;

        // The TCP listener is bound first so that a configured port of 0 can be
        // resolved once and reused: DNS serves UDP and TCP on *one* port
        // (RFC 1035 §4.2), and two independently chosen ephemeral ports would
        // report a `dns` address whose TCP side nobody is listening on.
        //
        // The pair is taken by [`bind_dns_pair`] because the two allocations are
        // not atomic: the UDP port can be claimed between them, and a bounded
        // re-pick is what keeps a concurrent test binary from turning that into a
        // spurious `bind_failed`.
        // DNS is a separate failure domain from DHCP. The DHCP socket is already
        // reserved here and must keep serving if DNS cannot bind: this runtime has
        // written no kernel state (no `ip_forward`, no record), so a DNS port
        // collision must not discard a working DHCP socket or fail the slice. A
        // failed or half-built pair is dropped before returning; only a complete
        // pair is kept and reported.
        let (dns, dns_error) = match bind_dns_pair(handlers.dns_bind) {
            Ok((dns_tcp, dns_udp, address)) => {
                let setup = (|| -> Result<(), Error> {
                    dns_udp
                        .set_read_timeout(Some(POLL))
                        .map_err(|error| bind_error("dns_udp", address, error))?;
                    dns_tcp
                        .set_nonblocking(true)
                        .map_err(|error| bind_error("dns_tcp", address, error))?;
                    Ok(())
                })();
                match setup {
                    Ok(()) => (
                        Some(DnsBound {
                            tcp: dns_tcp,
                            udp: dns_udp,
                            address,
                        }),
                        None,
                    ),
                    Err(error) => (None, Some(DnsBindFailure::from_error(&error, address))),
                }
            }
            Err(error) => (
                None,
                Some(DnsBindFailure::from_error(&error, handlers.dns_bind)),
            ),
        };

        let address = dhcp
            .local_addr()
            .map_err(|error| bind_error("dhcp", handlers.dhcp_bind, error))?;
        let summary = BindSummary {
            dhcp: address,
            // Only reported when both DNS transports were reserved; the caller
            // must not advertise a resolver for a `None` here.
            dns: dns.as_ref().map(|bound| bound.address),
            dns_error,
        };
        state.bound = Some(Bound {
            dhcp,
            dns,
            handlers,
        });
        Ok(summary)
    }

    fn activate(&self) -> Result<(), Error> {
        let mut state = self.state.lock().map_err(|_| {
            Error::new("lan_bind", "runtime lock poisoned").with_kind("activate_failed")
        })?;
        if state.running.is_some() {
            return Err(Error::new("lan_bind", "LAN runtime is already started")
                .with_kind("already_started"));
        }
        let Some(bound) = state.bound.take() else {
            return Err(Error::new(
                "lan_bind",
                "LAN runtime has no reserved sockets to activate",
            )
            .with_kind("activate_failed"));
        };
        let Bound {
            dhcp,
            dns,
            handlers,
        } = bound;
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::with_capacity(1 + 2 * usize::from(dns.is_some()));
        threads.push(spawn("dhcp", {
            let stop = stop.clone();
            let handler = handlers.dhcp.clone();
            move || serve_dhcp(dhcp, handler, stop)
        }));
        // Only a reserved DNS pair gets serving threads: a DNS bind failure
        // leaves DHCP serving and the DNS counters honest zeros.
        if let Some(DnsBound { tcp, udp, .. }) = dns {
            threads.push(spawn("dns_udp", {
                let stop = stop.clone();
                let handler = handlers.dns.clone();
                move || serve_dns_udp(udp, handler, stop)
            }));
            threads.push(spawn("dns_tcp", {
                let stop = stop.clone();
                let handler = handlers.dns.clone();
                move || serve_dns_tcp(tcp, handler, stop)
            }));
        }
        state.running = Some(Running { stop, threads });
        Ok(())
    }

    /// One-phase form kept for callers that bind and serve at once (the
    /// lifecycle itself uses `bind` then `activate`).
    fn start(&self, handlers: LanHandlers) -> Result<BindSummary, Error> {
        let summary = self.bind(handlers)?;
        if let Err(error) = self.activate() {
            let _ = self.stop();
            return Err(error);
        }
        Ok(summary)
    }

    fn stop(&self) -> Result<(), Error> {
        let mut state = self.state.lock().map_err(|_| {
            Error::new("lan_bind", "runtime lock poisoned").with_kind("stop_failed")
        })?;
        // Drop a reservation that was never activated: there is no thread to stop
        // and closing the sockets is the whole unbind.
        state.bound = None;
        if let Some(running) = state.running.take() {
            running.stop.store(true, Ordering::Relaxed);
            for thread in running.threads {
                if thread.join().is_err() {
                    return Err(Error::new("lan_bind", "LAN worker thread panicked")
                        .with_kind("stop_failed"));
                }
            }
        }
        Ok(())
    }
}

fn spawn(name: &'static str, body: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    std::thread::Builder::new()
        .name(format!("loimi-{name}"))
        .spawn(body)
        .expect("thread spawn for a LAN socket cannot fail before the listener exists")
}

fn enable_broadcast(socket: &UdpSocket) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let value: libc::c_int = 1;
    // SAFETY: `socket` owns a live descriptor and `value` is a valid int of the
    // documented option length, so setsockopt only reads it.
    let result = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_BROADCAST,
            (&raw const value).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Reply destination for one reply frame, per RFC 2131 §4.1.
///
/// The decision reads four fields of the *reply* frame and nothing else:
///
/// | `giaddr` (24..28) | `ciaddr` (12..16) | broadcast flag (byte 10, bit 0x80) | `yiaddr` (16..20) | destination |
/// | --- | --- | --- | --- | --- |
/// | set | ignored | ignored | ignored | `giaddr:67` (the relay's server port) |
/// | `0.0.0.0` | set | ignored | ignored | `ciaddr:68` (unicast) |
/// | `0.0.0.0` | `0.0.0.0` | clear | set | `yiaddr:68` (unicast) |
/// | `0.0.0.0` | `0.0.0.0` | set, or `yiaddr` is `0.0.0.0` | | `255.255.255.255:68` |
///
/// `giaddr` is checked **first**, and that order is the whole point. §4.1 puts the
/// relay case before every other: "If the 'giaddr' field in a DHCP message from a
/// client is non-zero, the server sends any return messages to the 'DHCP server'
/// port on the BOOTP relay agent whose address appears in 'giaddr'." The `ciaddr`
/// rule is stated conditionally on the same field — "If the 'giaddr' field is zero
/// and the 'ciaddr' field is nonzero" — so a relayed frame that also carries a
/// `ciaddr` (a RENEWING client behind a relay, or any frame a relay rewrote) must
/// reach the relay, not the client. Reading `ciaddr` first made that frame a
/// unicast to an address on a network this server does not administer; the port
/// differs too, because a relay listens on the server port rather than the client
/// port.
///
/// A binding client already owns `ciaddr`, so a unicast answer reaches it. A
/// client that is still asking for an address has no address of its own yet, so
/// a unicast answer to `yiaddr` depends on the kernel turning that datagram into
/// an ARP request the client happens to answer: this function does **not** verify
/// the off-link case and does not fall back to broadcast. A NAK carries
/// `yiaddr = 0.0.0.0` and is therefore always broadcast, which is what the
/// protocol requires. The socket's `SO_BROADCAST` option is what makes the
/// broadcast branch sendable at all.
fn reply_target(frame: &[u8]) -> SocketAddr {
    let giaddr = Ipv4Addr::new(frame[24], frame[25], frame[26], frame[27]);
    let ciaddr = Ipv4Addr::new(frame[12], frame[13], frame[14], frame[15]);
    let yiaddr = Ipv4Addr::new(frame[16], frame[17], frame[18], frame[19]);
    let broadcast_flag = frame[10] & 0x80 != 0;
    if !giaddr.is_unspecified() {
        // RFC 2131 §4.1: the relay's server port, not the client port.
        return SocketAddr::from((giaddr, DHCP_SERVER_PORT));
    }
    if !ciaddr.is_unspecified() {
        return SocketAddr::from((ciaddr, CLIENT_PORT));
    }
    if !broadcast_flag && !yiaddr.is_unspecified() {
        return SocketAddr::from((yiaddr, CLIENT_PORT));
    }
    SocketAddr::from((Ipv4Addr::BROADCAST, CLIENT_PORT))
}

/// Sends one DHCP reply and reports a transport failure without hiding it.
///
/// The reply is sent exactly once. There is no broadcast retry: a silent second
/// copy would make a duplicate-ACK regression invisible to the counters, and a
/// retry with a different destination is a different frame on the wire, not a
/// transport detail. An undeliverable unicast is therefore logged and dropped.
fn send_dhcp_reply(socket: &UdpSocket, reply: &[u8]) {
    let target = reply_target(reply);
    if let Err(error) = socket.send_to(reply, target) {
        tracing::warn!(%target, %error, "DHCP reply could not be sent");
    }
}

fn serve_dhcp(socket: UdpSocket, handler: Arc<dyn DhcpHandler>, stop: Arc<AtomicBool>) {
    let mut buffer = vec![0u8; DHCP_MAX_FRAME];
    while !stop.load(Ordering::Relaxed) {
        let size = match socket.recv(&mut buffer) {
            Ok(size) => size,
            Err(_) => continue,
        };
        let now = SystemClock.now_seconds();
        match handler.handle_frame(&buffer[..size], now) {
            Ok(Some(reply)) => send_dhcp_reply(&socket, &reply),
            Ok(None) => {}
            Err(error) => tracing::warn!(error = %error, "DHCP frame handling failed"),
        }
    }
}

fn serve_dns_udp(socket: UdpSocket, handler: Arc<dyn DnsHandler>, stop: Arc<AtomicBool>) {
    // A UDP DNS message may be up to 65 535 bytes, and an EDNS(0) client that
    // advertises a large buffer will be answered with one. A 512-byte buffer
    // truncates such a query at the socket layer: `recv_from` returns 512 and the
    // handler sees a silently corrupted message, which it then rejects as
    // malformed instead of forwarding. The buffer is allocated once per thread.
    let mut buffer = vec![0u8; DNS_MAX_MESSAGE];
    while !stop.load(Ordering::Relaxed) {
        let (size, peer) = match socket.recv_from(&mut buffer) {
            Ok(value) => value,
            Err(_) => continue,
        };
        match handler.handle_query_from(peer.ip(), DnsTransport::Udp, &buffer[..size]) {
            // An empty reply means the handler had no transaction to answer —
            // there is no datagram to send and no error to report.
            Ok(reply) if reply.is_empty() => {
                tracing::debug!(%peer, "LAN DNS query had no answerable transaction");
            }
            Ok(reply) => {
                if let Err(error) = socket.send_to(&reply, peer) {
                    tracing::warn!(%peer, %error, "DNS reply could not be sent");
                }
            }
            Err(error) => {
                // Malformed client input is dropped; a value error here can only
                // be a rejected query, because upstream failures become SERVFAIL.
                tracing::debug!(%peer, error = %error, "LAN DNS query rejected");
            }
        }
    }
}

fn serve_dns_tcp(listener: TcpListener, handler: Arc<dyn DnsHandler>, stop: Arc<AtomicBool>) {
    let live = Arc::new(AtomicUsize::new(0));
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let (stream, peer) = match listener.accept() {
            Ok(value) => value,
            Err(_) => {
                std::thread::sleep(POLL);
                continue;
            }
        };
        // Reap finished connections so a long-lived listener does not accumulate
        // dead handles for the lifetime of the slice.
        workers.retain(|worker| !worker.is_finished());
        if live.load(Ordering::Relaxed) >= MAX_TCP_CONNECTIONS {
            // RFC 7766 §6.2.2 permits refusing connections under load; closing
            // is the honest signal, because the client retries elsewhere instead
            // of waiting on a queue that is not draining.
            tracing::warn!(%peer, "DNS TCP connection refused: connection limit reached");
            drop(stream);
            continue;
        }
        live.fetch_add(1, Ordering::Relaxed);
        let handler = handler.clone();
        let stop = stop.clone();
        let live = live.clone();
        workers.push(spawn("dns_tcp_conn", move || {
            if let Err(error) = serve_dns_connection(stream, &handler, &stop) {
                tracing::debug!(%peer, %error, "LAN DNS TCP exchange failed");
            }
            live.fetch_sub(1, Ordering::Relaxed);
        }));
    }
    // Every worker polls `stop` inside a short read timeout, so this join is
    // bounded by one poll interval rather than by a client's idleness.
    for worker in workers {
        let _ = worker.join();
    }
}

/// Serves one TCP connection for as long as the client keeps sending.
///
/// A DNS server "MUST expect to receive pipelined queries" (RFC 7766 §6.2.1.1),
/// so this loop does not stop after the first answer: it reads the next
/// length-prefixed message and answers that too. Answers are written whole —
/// length field and message in one write (§8) — and the idle deadline is reset
/// only when a *complete* message has been received (§6.2.3), which keeps the
/// slow-read attack from holding a worker open one byte at a time.
fn serve_dns_connection(
    mut stream: TcpStream,
    handler: &Arc<dyn DnsHandler>,
    stop: &Arc<AtomicBool>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(POLL))?;
    stream.set_write_timeout(Some(TCP_IDLE_TIMEOUT))?;
    let peer = stream.peer_addr()?.ip();
    let mut pending: Vec<u8> = Vec::new();
    let mut deadline = std::time::Instant::now() + TCP_IDLE_TIMEOUT;
    let mut chunk = [0u8; 4_096];
    loop {
        if stop.load(Ordering::Relaxed) {
            // The slice is stopping: close rather than answering into a socket
            // the runtime is about to drop.
            return Ok(());
        }
        // One complete message at a time, without ever discarding a partial read:
        // `read_exact` would lose the bytes it already consumed when its timeout
        // expires, which is exactly the case this loop must survive.
        match next_message(&mut stream, &mut pending, &mut chunk, deadline, stop) {
            Ok(Some(message)) => {
                deadline = std::time::Instant::now() + TCP_IDLE_TIMEOUT;
                if handler.transfer(peer, &message, &mut stream)? {
                    deadline = std::time::Instant::now() + TCP_IDLE_TIMEOUT;
                    continue;
                }
                match handler.handle_query_from(peer, DnsTransport::Tcp, &message) {
                    Ok(reply) if reply.is_empty() => {
                        // The handler refused a frame it could not address; there
                        // is no transaction to answer, so keep serving the stream.
                    }
                    Ok(reply) => {
                        if reply.len() > DNS_MAX_MESSAGE {
                            return Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "DNS reply exceeds the TCP framing limit",
                            ));
                        }
                        if let Err(error) = stream.write_all(&tcp_message(&reply)) {
                            // RFC 7766 §6.2.4: if the client closed the session
                            // before all pending responses were sent, the server
                            // MUST NOT attempt to send them. Failing to write is
                            // that case, so it ends this connection quietly
                            // instead of being retried or reported as an error.
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::BrokenPipe
                                    | std::io::ErrorKind::ConnectionReset
                                    | std::io::ErrorKind::ConnectionAborted
                            ) {
                                return Ok(());
                            }
                            return Err(error);
                        }
                        stream.flush()?;
                    }
                    Err(error) => {
                        tracing::debug!(%error, "LAN DNS query rejected over TCP");
                    }
                }
            }
            Ok(None) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                // A stream that ends inside a message was abandoned by the client;
                // RFC 7766 §6.2.4 says not to answer it, and there is nothing left
                // to read.
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    }
}

/// Reads until one length-prefixed message is complete.
///
/// `Ok(None)` is a clean close between messages. A read that times out returns to
/// the caller's loop with the bytes it already has still in `pending`, so an
/// answer that arrives in several segments is assembled, never truncated
/// (RFC 7766 §8 explicitly forbids closing because the first read was partial).
fn next_message(
    stream: &mut TcpStream,
    pending: &mut Vec<u8>,
    chunk: &mut [u8],
    deadline: std::time::Instant,
    stop: &Arc<AtomicBool>,
) -> std::io::Result<Option<Vec<u8>>> {
    loop {
        if pending.len() >= 2 {
            let length = u16::from_be_bytes([pending[0], pending[1]]) as usize;
            if pending.len() >= 2 + length {
                let message = pending[2..2 + length].to_vec();
                pending.drain(..2 + length);
                return Ok(Some(message));
            }
        }
        let size = match stream.read(chunk) {
            Ok(0) => {
                return if pending.is_empty() {
                    Ok(None)
                } else {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "DNS TCP stream ended inside a message",
                    ))
                };
            }
            Ok(size) => size,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if stop.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                if std::time::Instant::now() >= deadline {
                    // Idle past the deadline without a complete message: closing
                    // is the documented behaviour of §6.2.3, and a half-delivered
                    // message is not answered (§6.2.4).
                    return Ok(None);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        pending.extend_from_slice(&chunk[..size]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dhcp_port_is_exclusive_per_device() {
        let first = bind_dhcp(SocketAddr::from(([0; 4], 0)), Some("lo")).unwrap();
        let address = first.local_addr().unwrap();
        for interface in [Some("lo"), None] {
            assert_eq!(
                bind_dhcp(address, interface).unwrap_err().kind(),
                std::io::ErrorKind::AddrInUse
            );
        }
        // A loopback-only namespace cannot exercise the cross-device case.
        if let Some(other) = std::fs::read_dir("/sys/class/net")
            .unwrap()
            .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
            .find(|name| name != "lo")
        {
            let second = bind_dhcp(address, Some(&other)).unwrap();
            assert_eq!(second.local_addr().unwrap(), address);
        }
    }

    /// One BOOTP/DHCP reply frame carrying the fields `reply_target` reads.
    fn frame(ciaddr: [u8; 4], yiaddr: [u8; 4], broadcast: bool) -> Vec<u8> {
        let mut frame = vec![0u8; 240];
        frame[0] = 2; // BOOTREPLY
        frame[12..16].copy_from_slice(&ciaddr);
        frame[16..20].copy_from_slice(&yiaddr);
        if broadcast {
            frame[10] = 0x80;
        }
        frame
    }

    fn relayed(giaddr: [u8; 4], ciaddr: [u8; 4], yiaddr: [u8; 4], broadcast: bool) -> Vec<u8> {
        let mut frame = frame(ciaddr, yiaddr, broadcast);
        frame[24..28].copy_from_slice(&giaddr);
        frame
    }

    fn client(address: Ipv4Addr) -> SocketAddr {
        SocketAddr::from((address, CLIENT_PORT))
    }

    fn relay(address: Ipv4Addr) -> SocketAddr {
        SocketAddr::from((address, DHCP_SERVER_PORT))
    }

    /// DHCP-b: RFC 2131 §4.1 puts the relay case first and words the `ciaddr` rule
    /// as its *else*. A relayed frame that also carries a `ciaddr` — a renewal
    /// behind a relay — therefore goes to the relay's server port, and never to the
    /// client's own address.
    #[test]
    fn a_relayed_frame_is_answered_at_the_relay_and_never_at_ciaddr() {
        let relay_address = Ipv4Addr::new(192, 0, 2, 1);
        let held = [10, 14, 0, 100];
        for broadcast in [false, true] {
            assert_eq!(
                reply_target(&relayed([192, 0, 2, 1], held, held, broadcast)),
                relay(relay_address),
                "broadcast flag {broadcast}: giaddr decides, not ciaddr"
            );
        }
        // With no ciaddr the relay still wins over the yiaddr unicast branch.
        assert_eq!(
            reply_target(&relayed(
                [192, 0, 2, 1],
                [0, 0, 0, 0],
                [10, 14, 0, 101],
                false
            )),
            relay(relay_address),
            "an OFFER for a relayed client belongs to the relay"
        );
        // And over the broadcast branch: a NAK for a relayed client is sent to the
        // relay, which §4.3.2 says must then broadcast it with the flag set.
        assert_eq!(
            reply_target(&relayed([192, 0, 2, 1], [0, 0, 0, 0], [0, 0, 0, 0], false)),
            relay(relay_address),
            "a relayed NAK goes to the relay, not to 255.255.255.255"
        );
    }

    /// The relay branch is a *lookup*, not a rewrite: an all-zero `giaddr` falls
    /// through to exactly the rules that were there before, so no unrelayed frame
    /// changed destination.
    #[test]
    fn an_unrelayed_frame_keeps_every_previous_destination() {
        assert_eq!(
            reply_target(&relayed(
                [0, 0, 0, 0],
                [10, 14, 0, 100],
                [10, 14, 0, 100],
                true
            )),
            client(Ipv4Addr::new(10, 14, 0, 100)),
            "giaddr zero: ciaddr still wins, even against the broadcast flag"
        );
        assert_eq!(
            reply_target(&relayed(
                [0, 0, 0, 0],
                [0, 0, 0, 0],
                [10, 14, 0, 101],
                false
            )),
            client(Ipv4Addr::new(10, 14, 0, 101)),
            "giaddr zero: the yiaddr unicast branch is unchanged"
        );
        assert_eq!(
            reply_target(&relayed([0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0], false)),
            client(Ipv4Addr::BROADCAST),
            "giaddr zero: the broadcast fallback is unchanged"
        );
    }

    #[test]
    fn a_bound_client_is_answered_at_its_client_address() {
        // RFC 2131 §4.1: ciaddr wins. The flag and yiaddr are not consulted, so a
        // renewal is never broadcast even when the client asked for broadcast.
        for broadcast in [false, true] {
            assert_eq!(
                reply_target(&frame([10, 14, 0, 100], [10, 14, 0, 100], broadcast)),
                client(Ipv4Addr::new(10, 14, 0, 100)),
                "broadcast flag {broadcast} must not override ciaddr"
            );
        }
    }

    #[test]
    fn a_client_asking_for_an_address_is_answered_at_the_offered_address() {
        assert_eq!(
            reply_target(&frame([0, 0, 0, 0], [10, 14, 0, 101], false)),
            client(Ipv4Addr::new(10, 14, 0, 101))
        );
    }

    #[test]
    fn a_broadcast_flag_forces_a_broadcast_even_with_an_offered_address() {
        assert_eq!(
            reply_target(&frame([0, 0, 0, 0], [10, 14, 0, 101], true)),
            client(Ipv4Addr::BROADCAST)
        );
    }

    #[test]
    fn a_frame_with_no_address_at_all_is_broadcast_like_a_nak() {
        // A NAK carries yiaddr = 0.0.0.0 and no ciaddr: there is no unicast
        // destination to choose, so the reply is broadcast.
        assert_eq!(
            reply_target(&frame([0, 0, 0, 0], [0, 0, 0, 0], false)),
            client(Ipv4Addr::BROADCAST)
        );
        assert_eq!(
            reply_target(&frame([0, 0, 0, 0], [0, 0, 0, 0], true)),
            client(Ipv4Addr::BROADCAST)
        );
    }

    /// The DNS pair really does land on one port, and the reported address is that
    /// port — the contract RFC 1035 §4.2 needs and the one a reader dials.
    #[test]
    fn the_dns_pair_binds_udp_and_tcp_on_one_reported_port() {
        let (tcp, udp, reported) = bind_dns_pair(SocketAddr::from(([127, 0, 0, 1], 0))).unwrap();
        assert_eq!(
            tcp.local_addr().unwrap(),
            reported,
            "TCP is on the reported port"
        );
        assert_eq!(
            udp.local_addr().unwrap(),
            reported,
            "UDP is on the same address, not merely the same port number"
        );
        assert_ne!(
            reported.port(),
            0,
            "an ephemeral port was actually assigned"
        );
    }

    /// Fault injection: the UDP port is taken *after* TCP picked it, and the pair
    /// still succeeds — on a different port.
    ///
    /// This is the real failure mode made deterministic through [`DnsPairBinder`].
    /// The binder reports the UDP side as `AddrInUse` for the first two attempts and
    /// then behaves normally, which is exactly what a concurrent ephemeral bind does
    /// to this loop. The assertions separate the three things the retry has to get
    /// right:
    ///
    /// * it re-picks the **TCP** side too, so the retried pair is not doomed to the
    ///   same number (retrying only the UDP bind would stay stuck on attempt one);
    /// * it returns a pair whose UDP and TCP sides agree on the reported port;
    /// * it gives up after the bounded budget rather than looping.
    #[test]
    fn a_lost_udp_port_is_recovered_by_repicking_the_whole_pair() {
        /// Reports `AddrInUse` for the UDP side of the first `losses` attempts, and
        /// records every port it was asked to bind UDP on, so the test can prove the
        /// retry moved instead of retrying the same number.
        struct CollidingBinder {
            losses: usize,
            attempts: Mutex<Vec<u16>>,
        }

        impl DnsPairBinder for CollidingBinder {
            fn bind_tcp(
                &self,
                requested: SocketAddr,
            ) -> std::io::Result<(TcpListener, SocketAddr)> {
                SystemBinder.bind_tcp(requested)
            }

            fn bind_udp(&self, assigned: SocketAddr) -> std::io::Result<UdpSocket> {
                let mut attempts = self.attempts.lock().unwrap();
                attempts.push(assigned.port());
                if attempts.len() <= self.losses {
                    // What the kernel reports when somebody else holds the port.
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::AddrInUse,
                        "injected: another process took this UDP port",
                    ));
                }
                drop(attempts);
                SystemBinder.bind_udp(assigned)
            }
        }

        let binder = CollidingBinder {
            losses: 2,
            attempts: Mutex::new(Vec::new()),
        };
        let (tcp, udp, reported) =
            bind_dns_pair_with(SocketAddr::from(([127, 0, 0, 1], 0)), &binder)
                .expect("two collisions are well inside the retry budget");
        let attempts = binder.attempts.lock().unwrap().clone();
        assert_eq!(
            attempts.len(),
            3,
            "two losses then one success: {attempts:?}"
        );
        assert_ne!(
            attempts[0], attempts[2],
            "the retry must re-pick the port pair, not retry the same doomed number: {attempts:?}"
        );
        assert_eq!(reported.port(), attempts[2]);
        assert_eq!(tcp.local_addr().unwrap(), reported, "TCP side agrees");
        assert_eq!(udp.local_addr().unwrap(), reported, "UDP side agrees");
    }

    /// Fault injection, the exhausted case: more collisions than the budget is a
    /// named `bind_failed` on the UDP role, not a hang and not a silent fallback.
    #[test]
    fn an_exhausted_retry_budget_fails_by_name() {
        struct AlwaysCollidingBinder {
            attempts: Mutex<usize>,
        }

        impl DnsPairBinder for AlwaysCollidingBinder {
            fn bind_tcp(
                &self,
                requested: SocketAddr,
            ) -> std::io::Result<(TcpListener, SocketAddr)> {
                SystemBinder.bind_tcp(requested)
            }

            fn bind_udp(&self, _assigned: SocketAddr) -> std::io::Result<UdpSocket> {
                *self.attempts.lock().unwrap() += 1;
                Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "injected: every UDP port is taken",
                ))
            }
        }

        let binder = AlwaysCollidingBinder {
            attempts: Mutex::new(0),
        };
        let error = bind_dns_pair_with(SocketAddr::from(([127, 0, 0, 1], 0)), &binder)
            .expect_err("an exhausted port space cannot yield a pair");
        assert_eq!(error.kind(), Some("bind_failed"));
        assert!(
            error.message().contains("dns_udp"),
            "the failure names the UDP role: {}",
            error.message()
        );
        assert_eq!(
            *binder.attempts.lock().unwrap(),
            DNS_PAIR_ATTEMPTS as usize,
            "the loop stops at the budget instead of retrying forever"
        );
    }

    /// Fault injection: a *fixed* requested port whose UDP twin is already held is
    /// still a named `bind_failed`, not an infinite retry.
    ///
    /// This is the half the bounded retry must not break. When the port is explicit
    /// there is nothing to re-pick: re-trying the same number would either spin or
    /// silently fall back to another port and break the operator's configuration. The
    /// error stays `bind_failed` and it names the UDP role.
    #[test]
    fn a_fixed_port_with_a_taken_udp_twin_fails_by_name_instead_of_retrying_forever() {
        // Find a port whose UDP side we hold. Finding one that is *also* free on the
        // TCP side is the part a naive version of this test gets wrong: holding an
        // ephemeral UDP port does not reserve the matching TCP port, so another test
        // binding TCP :0 can take it and the helper would then fail on `dns_tcp`
        // instead — a different (and equally correct) error, against a different
        // assertion. Retry until a port with both halves free is found, then hold the
        // UDP half so the only possible failure is the UDP one this test is about.
        //
        // Loop rather than assume, and stay under the file's usual attempt budget;
        // a free ephemeral port whose TCP twin is also free is the common case.
        let wind_down = |listener: TcpListener| drop(listener);
        let mut found = None;
        for _ in 0..256 {
            let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
            let candidate = udp.local_addr().unwrap();
            match TcpListener::bind(candidate) {
                Ok(tcp) => {
                    // Both halves were free for an instant. Give the TCP half back
                    // (the helper will take it again) and keep the UDP half held.
                    wind_down(tcp);
                    found = Some((candidate, udp));
                    break;
                }
                Err(_) => continue,
            }
        }
        let (taken, _guard) =
            found.expect("a port with both halves free is reachable within 256 tries");
        let error = bind_dns_pair(taken).expect_err("the UDP side of this port is held");
        assert_eq!(error.kind(), Some("bind_failed"));
        assert!(
            error.message().contains("dns_udp"),
            "the failure names the UDP role: {}",
            error.message()
        );
        assert!(
            error.message().contains(&taken.to_string()),
            "the failure names the port it could not claim: {}",
            error.message()
        );
    }

    /// The retry budget is bounded, so a genuinely exhausted port space terminates
    /// in a named error rather than hanging the start.
    #[test]
    fn the_pair_retry_budget_is_finite_and_small() {
        assert!(
            (1..=64).contains(&DNS_PAIR_ATTEMPTS),
            "a retry budget far above the collision rate is still bounded: {DNS_PAIR_ATTEMPTS}"
        );
    }

    #[test]
    fn the_dns_udp_buffer_admits_a_full_length_datagram() {
        // m6 regression: the receive buffer was 512 bytes, so an EDNS(0) query
        // larger than that was truncated by the socket and then rejected as
        // malformed. The buffer must admit the protocol maximum.
        assert_eq!(DNS_MAX_MESSAGE, 65_535);
        let listener = UdpSocket::bind("127.0.0.1:0").unwrap();
        listener
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let address = listener.local_addr().unwrap();
        let payload = vec![0x5au8; 4_096];
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(&payload, address).unwrap();
        let mut buffer = vec![0u8; DNS_MAX_MESSAGE];
        let (size, _) = listener.recv_from(&mut buffer).unwrap();
        assert_eq!(
            size,
            payload.len(),
            "a 4 KiB datagram must arrive whole, not truncated to 512"
        );
    }
}
