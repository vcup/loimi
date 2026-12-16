use hickory_net::proto::{
    op::{Message, MessageType, Query, ResponseCode},
    rr::{DNSClass, Name, RData, RecordType},
};
use std::{io, net::SocketAddr, time::Duration};
use tokio::net::{TcpSocket, TcpStream, UdpSocket};
pub(super) fn validate(
    device: Option<&str>,
    resolver: Option<SocketAddr>,
    domain: bool,
) -> io::Result<()> {
    if device.is_some_and(|d| {
        d.is_empty()
            || d.len() >= libc::IFNAMSIZ
            || d.bytes()
                .any(|b| b.is_ascii_whitespace() || matches!(b, 0 | b'/' | b':'))
    }) || resolver.is_some_and(|a| a.port() == 0 || a.ip().is_unspecified() || device.is_none())
        || device.is_some() && domain && resolver.is_none()
    {
        return Err(io::Error::other(
            "invalid proxy interface or missing resolver",
        ));
    }
    Ok(())
}
// A device-bound route can borrow an address from another interface while
// DHCP is pending. Ask the kernel for its choice without sending a datagram.
pub(super) fn source_for(device: &str, target: SocketAddr) -> io::Result<std::net::IpAddr> {
    validate(Some(device), None, false)?;
    let probe = socket2::Socket::new(
        socket2::Domain::for_address(target),
        socket2::Type::DGRAM,
        None,
    )?;
    probe.bind_device(Some(device.as_bytes()))?;
    probe.connect(&target.into())?;
    let source = probe
        .local_addr()?
        .as_socket()
        .ok_or(io::ErrorKind::AddrNotAvailable)?
        .ip();
    check_source(device, source)?;
    Ok(source)
}

#[derive(Debug)]
struct Withdrawn;
impl std::fmt::Display for Withdrawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("source withdrawn")
    }
}
impl std::error::Error for Withdrawn {}
pub(super) fn withdrawn(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<Withdrawn>())
}

pub(super) fn withdrawal() -> io::Error {
    io::Error::new(io::ErrorKind::AddrNotAvailable, Withdrawn)
}

// Linux can keep transmitting from a deleted IPv6 address on a connected
// socket. Subscribe before selecting the source; recheck ownership only on
// changes (or notification loss). Keep the watch local to the socket netns.
pub struct SourceGuard {
    device: String,
    events: Option<socket2::Socket>,
}

impl SourceGuard {
    pub(super) fn new(device: &str) -> Self {
        Self {
            device: device.into(),
            events: Self::watch().ok(),
        }
    }

    fn watch() -> io::Result<socket2::Socket> {
        use std::os::fd::AsRawFd;
        let events = socket2::Socket::new(
            libc::AF_NETLINK.into(),
            socket2::Type::DGRAM,
            Some(libc::NETLINK_ROUTE.into()),
        )?;
        events.set_nonblocking(true)?;
        // SAFETY: zero is valid for sockaddr_nl, including the kernel-assigned pid.
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as _;
        addr.nl_groups = (libc::RTMGRP_IPV4_IFADDR | libc::RTMGRP_IPV6_IFADDR) as _;
        // SAFETY: bind reads a live sockaddr_nl of the supplied size.
        if unsafe {
            libc::bind(
                events.as_raw_fd(),
                std::ptr::from_ref(&addr).cast(),
                std::mem::size_of_val(&addr) as _,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(events)
    }

    pub(super) fn valid(&self, local: impl FnOnce() -> io::Result<SocketAddr>) -> bool {
        // One notification suffices. Leave any further events for subsequent
        // sends rather than draining an unbounded stream on a busy interface.
        if let Some(events) = &self.events
            && let Err(e) = events.recv(&mut [std::mem::MaybeUninit::uninit(); 1])
            && e.kind() == io::ErrorKind::WouldBlock
        {
            return true;
        }
        local()
            .and_then(|a| check_source(&self.device, a.ip()))
            .is_ok()
    }
}

fn check_source(device: &str, source: std::net::IpAddr) -> io::Result<()> {
    let mut head = std::ptr::null_mut();
    // SAFETY: getifaddrs owns all entries until freeifaddrs below. Addresses
    // are checked for null and cast only according to their address family.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut cursor = head;
        let mut found = false;
        while let Some(entry) = cursor.as_ref() {
            cursor = entry.ifa_next;
            let addr = entry.ifa_addr;
            if addr.is_null()
                || entry.ifa_name.is_null()
                || std::ffi::CStr::from_ptr(entry.ifa_name).to_bytes() != device.as_bytes()
            {
                continue;
            }
            let ip = match (*addr).sa_family as i32 {
                libc::AF_INET => std::net::IpAddr::from(
                    (*addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                ),
                libc::AF_INET6 => {
                    std::net::IpAddr::from((*addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr)
                }
                _ => continue,
            };
            if ip == source.to_canonical() && !ip.is_unspecified() {
                found = true;
                break;
            }
        }
        libc::freeifaddrs(head);
        if found {
            Ok(())
        } else {
            Err(io::ErrorKind::AddrNotAvailable.into())
        }
    }
}

pub(super) async fn tcp(addr: SocketAddr, device: &str) -> io::Result<TcpStream> {
    dial(addr, Some(device), false, false).await
}
pub(super) async fn dial(
    addr: SocketAddr,
    device: Option<&str>,
    fast_open: bool,
    mptcp: bool,
) -> io::Result<TcpStream> {
    if fast_open && mptcp {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let socket = if mptcp {
        let raw = socket2::Socket::new(
            socket2::Domain::for_address(addr),
            socket2::Type::STREAM,
            Some(socket2::Protocol::from(262)),
        )?;
        raw.set_nonblocking(true)?;
        TcpSocket::from_std_stream(raw.into())
    } else if addr.is_ipv4() {
        TcpSocket::new_v4()?
    } else {
        TcpSocket::new_v6()?
    };
    if let Some(device) = device {
        socket2::SockRef::from(&socket).bind_device(Some(device.as_bytes()))?;
        socket.bind(SocketAddr::new(source_for(device, addr)?, 0))?;
    }
    if fast_open {
        use std::os::fd::AsRawFd;
        let enabled: libc::c_int = 1;
        // SAFETY: socket and the integer option remain live for this call.
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::IPPROTO_TCP,
                libc::TCP_FASTOPEN_CONNECT,
                (&enabled as *const libc::c_int).cast(),
                std::mem::size_of_val(&enabled) as _,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    socket.connect(addr).await
}
pub(super) async fn udp(addr: SocketAddr, device: Option<&str>) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(if let Some(device) = device {
        SocketAddr::new(source_for(device, addr)?, 0)
    } else if addr.is_ipv4() {
        SocketAddr::from(([0; 4], 0))
    } else {
        SocketAddr::from(([0; 16], 0))
    })
    .await?;
    if let Some(d) = device {
        socket2::SockRef::from(&socket).bind_device(Some(d.as_bytes()))?;
    }
    socket.connect(addr).await?;
    Ok(socket)
}
pub(super) async fn resolve(
    host: &str,
    port: u16,
    device: Option<&str>,
    resolver: Option<SocketAddr>,
) -> io::Result<Vec<SocketAddr>> {
    resolve_ordered(host, port, device, resolver, &[]).await
}
pub(super) async fn resolve_ordered(
    host: &str,
    port: u16,
    device: Option<&str>,
    resolver: Option<SocketAddr>,
    alternates: &[SocketAddr],
) -> io::Result<Vec<SocketAddr>> {
    Ok(resolve_timed(host, port, device, resolver, alternates)
        .await?
        .0)
}

pub(super) async fn resolve_timed(
    host: &str,
    port: u16,
    device: Option<&str>,
    resolver: Option<SocketAddr>,
    alternates: &[SocketAddr],
) -> io::Result<(Vec<SocketAddr>, Option<tokio::time::Instant>)> {
    if let Ok(ip) = host.parse() {
        return Ok((vec![SocketAddr::new(ip, port)], None));
    }
    let Some(d) = device else {
        return Ok((tokio::net::lookup_host((host, port)).await?.collect(), None));
    };
    let ns = resolver.ok_or(io::ErrorKind::InvalidInput)?;

    let end = tokio::time::Instant::now() + Duration::from_secs(4);
    for server in std::iter::once(ns).chain(alternates.iter().copied()) {
        let now = tokio::time::Instant::now();
        if now >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let until = end.min(now + Duration::from_secs(2));
        let query = |kind| tokio::time::timeout_at(until, lookup(host, kind, d, server));
        let (a, aaaa) = tokio::join!(query(RecordType::A), query(RecordType::AAAA));
        let mut addresses = Vec::new();
        let mut ttl = u32::MAX;
        let mut negatives = 0;
        let mut nx = false;
        for answer in [a, aaaa].into_iter().flatten().flatten() {
            match answer {
                Answer::Addresses(ips, seconds) => {
                    ttl = ttl.min(seconds);
                    addresses.extend(ips.into_iter().map(|ip| SocketAddr::new(ip, port)))
                }
                Answer::Absent => negatives += 1,
                Answer::NxDomain => nx = true,
            }
        }
        if !addresses.is_empty() {
            let expires = now + Duration::from_secs(ttl.into());
            return Ok((
                addresses,
                (expires > tokio::time::Instant::now()).then_some(expires),
            ));
        }
        if nx || negatives == 2 {
            return Err(io::ErrorKind::NotFound.into());
        }
    }
    Err(io::Error::other("bound DNS resolution failed"))
}

#[derive(Debug, PartialEq)]
enum Answer {
    Addresses(Vec<std::net::IpAddr>, u32),
    Absent,
    NxDomain,
}
async fn lookup(host: &str, kind: RecordType, device: &str, ns: SocketAddr) -> io::Result<Answer> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut name = Name::from_ascii(host).map_err(io::Error::other)?;
    name.set_fqdn(true);
    let mut query = Message::query();
    query.metadata.recursion_desired = true;
    query.queries.push(Query::query(name.clone(), kind));
    let wire = query.to_vec().map_err(io::Error::other)?;
    let socket = udp(ns, Some(device)).await?;
    socket.send(&wire).await?;
    let mut buf = vec![0; 65535];
    let n = socket.recv(&mut buf).await?;
    let parse = |bytes: &[u8]| -> io::Result<Message> {
        let answer = Message::from_vec(bytes).map_err(io::Error::other)?;
        let meta = &answer.metadata;
        if meta.id != query.metadata.id
            || meta.message_type != MessageType::Response
            || meta.op_code != query.metadata.op_code
            || !matches!(
                meta.response_code,
                ResponseCode::NoError | ResponseCode::NXDomain
            )
            || answer.queries != query.queries
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(answer)
    };
    let mut msg = parse(&buf[..n])?;
    if msg.metadata.truncation {
        let mut stream = tcp(ns, device).await?;
        stream.write_u16(wire.len() as u16).await?;
        stream.write_all(&wire).await?;
        let n = stream.read_u16().await? as usize;
        stream.read_exact(&mut buf[..n]).await?;
        msg = parse(&buf[..n])?;
        if msg.metadata.truncation {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let (name, mut ttl) =
        super::dns_alias::terminal(&msg, name).ok_or(io::ErrorKind::InvalidData)?;
    let ips: Vec<_> = msg
        .answers
        .iter()
        .filter(|r| r.dns_class == DNSClass::IN && r.name == name && r.data.record_type() == kind)
        .filter_map(|r| {
            let ip = r.data.ip_addr()?;
            ttl = ttl.min(super::dns_alias::ttl(r.ttl));
            Some(ip)
        })
        .collect();
    if msg.metadata.response_code == ResponseCode::NoError && !ips.is_empty() {
        return Ok(Answer::Addresses(ips, ttl));
    }
    // A referral or an unexplained empty response is not proof of absence.
    let soa = msg.authorities.iter().any(|r| {
        r.dns_class == DNSClass::IN && matches!(r.data, RData::SOA(_)) && r.name.zone_of(&name)
    });
    if !ips.is_empty() || !(soa || msg.metadata.authoritative) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(if msg.metadata.response_code == ResponseCode::NXDomain {
        Answer::NxDomain
    } else {
        Answer::Absent
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    #[tokio::test]
    async fn timed_dns_minimum() {
        use hickory_net::proto::rr::{
            Record,
            rdata::{A, AAAA, CNAME},
        };
        use tokio::time::Instant;
        let dns = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let ns = Some(dns.local_addr().unwrap());
        for (alias, v6, min) in [
            (8, 10, 8),
            (30, 5, 5),
            (30, 0, 0),
            (u32::MAX, 10, 0),
            (30, 1 << 31, 0),
        ] {
            let reply = async {
                let mut buf = [0; 512];
                let mut received = None;
                for _ in 0..2 {
                    let (n, peer) = dns.recv_from(&mut buf).await.unwrap();
                    received.get_or_insert_with(Instant::now);
                    let mut msg = Message::from_vec(&buf[..n]).unwrap();
                    msg.metadata.message_type = MessageType::Response;
                    let q = &msg.queries[0];
                    let target = Name::from_ascii("target.test.").unwrap();
                    msg.answers.push(Record::from_rdata(
                        q.name().clone(),
                        alias,
                        RData::CNAME(CNAME(target.clone())),
                    ));
                    let (ttl, data) = if q.query_type() == RecordType::A {
                        (20, RData::A(A::new(192, 0, 2, 1)))
                    } else {
                        (v6, RData::AAAA(AAAA("2001:db8::1".parse().unwrap())))
                    };
                    msg.answers.push(Record::from_rdata(target, ttl, data));
                    dns.send_to(&msg.to_vec().unwrap(), peer).await.unwrap();
                }
                received.unwrap()
            };
            let start = Instant::now();
            let (answer, received) =
                tokio::join!(resolve_timed("node.test", 443, Some("lo"), ns, &[]), reply);
            let (addresses, expires) = answer.unwrap();
            assert_eq!(addresses.len(), 2);
            if min == 0 {
                assert_eq!(expires, None);
            } else {
                let queried = expires.unwrap() - Duration::from_secs(min);
                assert!((start..=received).contains(&queried));
            }
        }
        assert_eq!(
            resolve_timed("192.0.2.1", 443, Some("lo"), ns, &[])
                .await
                .unwrap()
                .1,
            None
        );
    }
    #[tokio::test(start_paused = true)]
    async fn ordered_dns_budget() {
        let mut sockets = Vec::new();
        for _ in 0..3 {
            sockets.push(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        }
        let servers: Vec<_> = sockets.iter().map(|s| s.local_addr().unwrap()).collect();
        let start = tokio::time::Instant::now();
        assert!(
            resolve_ordered("node.test", 80, Some("lo"), Some(servers[0]), &servers[1..])
                .await
                .is_err()
        );
        assert_eq!(start.elapsed(), Duration::from_secs(4));
        assert_eq!(
            sockets[2].try_recv_from(&mut [0; 512]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
    #[tokio::test]
    async fn ordered_bound_dns() {
        use hickory_net::proto::rr::{Record, rdata::A};
        async fn reply(dns: &UdpSocket, code: ResponseCode, positive: bool) {
            let mut buf = [0; 512];
            for _ in 0..2 {
                let (n, peer) = dns.recv_from(&mut buf).await.unwrap();
                let mut msg = Message::from_vec(&buf[..n]).unwrap();
                msg.metadata.message_type = MessageType::Response;
                msg.metadata.response_code = code;
                msg.metadata.authoritative = true;
                if positive && msg.queries[0].query_type() == RecordType::A {
                    msg.answers.push(Record::from_rdata(
                        msg.queries[0].name().clone(),
                        30,
                        RData::A(A::new(192, 0, 2, 10)),
                    ));
                }
                dns.send_to(&msg.to_vec().unwrap(), peer).await.unwrap();
            }
        }
        let first = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let second = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let spare = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let servers = [second.local_addr().unwrap(), spare.local_addr().unwrap()];
        let query = || {
            resolve_ordered(
                "node.test",
                443,
                Some("lo"),
                Some(first.local_addr().unwrap()),
                &servers,
            )
        };
        let (result, ()) = tokio::join!(query(), async {
            reply(&first, ResponseCode::ServFail, false).await;
            reply(&second, ResponseCode::NoError, true).await;
        });
        assert_eq!(
            result.unwrap(),
            ["192.0.2.10:443".parse::<SocketAddr>().unwrap()]
        );
        for code in [ResponseCode::NXDomain, ResponseCode::NoError] {
            let (result, ()) = tokio::join!(query(), reply(&first, code, false));
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
        }
        for dns in [&second, &spare] {
            assert_eq!(
                dns.try_recv(&mut [0; 512]).unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }
    #[tokio::test]
    async fn mptcp_loopback_or_kernel_rejection() {
        for addr in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(addr).await.unwrap();
            let addr = listener.local_addr().unwrap();
            assert_eq!(
                dial(addr, None, true, true).await.unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            if let Err(error) = socket2::Socket::new(
                socket2::Domain::for_address(addr),
                socket2::Type::STREAM,
                Some(socket2::Protocol::from(262)),
            ) {
                assert_eq!(
                    dial(addr, None, false, true)
                        .await
                        .unwrap_err()
                        .raw_os_error(),
                    error.raw_os_error()
                );
                continue;
            }
            assert!(
                dial(addr, Some("loimi-missing"), false, true)
                    .await
                    .is_err()
            );
            let mut client = dial(addr, Some("lo"), false, true).await.unwrap();
            let socket = socket2::SockRef::from(&client);
            assert_eq!(
                socket.protocol().unwrap(),
                Some(socket2::Protocol::from(262))
            );
            assert_eq!(socket.device().unwrap().as_deref(), Some(&b"lo"[..]));
            let (mut peer, source) = listener.accept().await.unwrap();
            assert_eq!(source.ip(), addr.ip());
            client.write_all(b"a").await.unwrap();
            assert_eq!(peer.read_u8().await.unwrap(), b'a');
        }
    }
    #[tokio::test]
    async fn device_owns_selected_source() {
        assert_eq!(
            check_source("lo", "192.0.2.123".parse().unwrap())
                .unwrap_err()
                .kind(),
            io::ErrorKind::AddrNotAvailable
        );
        for addr in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(addr).await.unwrap();
            let target = listener.local_addr().unwrap();
            assert_eq!(source_for("lo", target).unwrap(), target.ip());
            let stream = tcp(target, "lo").await.unwrap();
            assert_eq!(stream.local_addr().unwrap().ip(), target.ip());
            let socket = udp(target, Some("lo")).await.unwrap();
            assert_eq!(socket.local_addr().unwrap().ip(), target.ip());
        }
    }
    #[tokio::test]
    async fn missing_interface_never_uses_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert!(tcp(addr, "loimi-no-526").await.is_err());
        assert!(udp(addr, Some("loimi-no-526")).await.is_err());
        assert!(resolve("localhost", 80, Some("lo"), None).await.is_err());
        assert!(validate(Some(""), None, false).is_err());
        assert!(validate(None, Some(addr), false).is_err());
    }
    #[tokio::test]
    async fn truncated_dns_retries_bound_tcp_and_checks_reply() {
        use hickory_net::proto::rr::{Record, rdata::A};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ns = listener.local_addr().unwrap();
        let dns = UdpSocket::bind(ns).await.unwrap();
        let server = async {
            for bad in [false, true] {
                let mut buf = [0; 512];
                let (n, peer) = dns.recv_from(&mut buf).await.unwrap();
                let mut msg = Message::from_vec(&buf[..n]).unwrap();
                msg.metadata.message_type = MessageType::Response;
                msg.metadata.truncation = !bad;
                if bad {
                    msg.metadata.id ^= 1;
                }
                dns.send_to(&msg.to_vec().unwrap(), peer).await.unwrap();
                if bad {
                    continue;
                }
                let (mut stream, _) = listener.accept().await.unwrap();
                let len = stream.read_u16().await.unwrap() as usize;
                let mut query = vec![0; len];
                stream.read_exact(&mut query).await.unwrap();
                assert_eq!(query, &buf[..n]);
                msg.metadata.truncation = false;
                for (host, last) in [("other.test.", 1), ("node.test.", 2)] {
                    msg.answers.push(Record::from_rdata(
                        Name::from_ascii(host).unwrap(),
                        60,
                        RData::A(A::new(192, 0, 2, last)),
                    ));
                }
                let reply = msg.to_vec().unwrap();
                stream.write_u16(reply.len() as u16).await.unwrap();
                stream.write_all(&reply).await.unwrap();
            }
        };
        let client = async {
            let query = || lookup("node.test", RecordType::A, "lo", ns);
            assert_eq!(
                query().await.unwrap(),
                Answer::Addresses(vec!["192.0.2.2".parse::<std::net::IpAddr>().unwrap()], 60)
            );
            assert!(query().await.is_err());
        };
        tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(server, client)
        })
        .await
        .unwrap();
    }
}
