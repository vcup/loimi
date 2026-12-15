use hickory_net::proto::{
    op::{Message, MessageType, Query, ResponseCode},
    rr::{Name, RData, RecordType},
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
    if let Ok(ip) = host.parse() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let Some(d) = device else {
        return Ok(tokio::net::lookup_host((host, port)).await?.collect());
    };
    let ns = resolver.ok_or(io::ErrorKind::InvalidInput)?;
    let query = |kind| tokio::time::timeout(Duration::from_secs(2), lookup(host, kind, d, ns));
    let (a, aaaa) = tokio::join!(query(RecordType::A), query(RecordType::AAAA));
    let ips: Vec<_> = [a, aaaa]
        .into_iter()
        .flatten()
        .flatten()
        .flatten()
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    if ips.is_empty() {
        Err(io::Error::other("bound DNS resolution failed"))
    } else {
        Ok(ips)
    }
}
async fn lookup(
    host: &str,
    kind: RecordType,
    device: &str,
    ns: SocketAddr,
) -> io::Result<Vec<std::net::IpAddr>> {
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
            || meta.response_code != ResponseCode::NoError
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
    for _ in 0..16 {
        let Some(alias) = msg.answers.iter().find_map(|r| match &r.data {
            RData::CNAME(alias) if r.name == name => Some(alias.0.clone()),
            _ => None,
        }) else {
            break;
        };
        name = alias;
    }
    Ok(msg
        .answers
        .iter()
        .filter(|r| r.name == name && r.data.record_type() == kind)
        .filter_map(|r| r.data.ip_addr())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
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
                vec!["192.0.2.2".parse::<std::net::IpAddr>().unwrap()]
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
