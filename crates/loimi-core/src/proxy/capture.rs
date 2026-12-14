//! TCX ingress hands the unchanged packet to a transparent local socket.
use aya::{
    Ebpf,
    maps::Array,
    programs::{LinkOrder, SchedClassifier, TcAttach, TcAttachType},
};
use socket2::{Domain, Socket, Type};
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::AsRawFd,
    process::Command,
};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
type Datagram = (usize, SocketAddr, SocketAddr);
pub struct Capture {
    _program: Ebpf,
    _routes: Routes,
    tcp: [TcpListener; 2],
    udp: [UdpSocket; 2],
}
impl Capture {
    pub fn start(lan: &str) -> io::Result<Self> {
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, 0));
        let tcp = [listener(v4)?, listener(v6)?];
        let udp = [receiver(v4)?, receiver(v6)?];
        let mut program = Ebpf::load(aya::include_bytes_aligned!(concat!(
            env!("OUT_DIR"),
            "/proxy.bpf.o"
        )))
        .map_err(io::Error::other)?;
        local_addresses(&mut program)?;
        let mut ports = Array::<_, u16>::try_from(program.map_mut("PORTS").unwrap())
            .map_err(io::Error::other)?;
        for (i, addr) in [
            tcp[0].local_addr()?,
            udp[0].local_addr()?,
            tcp[1].local_addr()?,
            udp[1].local_addr()?,
        ]
        .iter()
        .enumerate()
        {
            ports
                .set(i as u32, &addr.port().to_be(), 0)
                .map_err(io::Error::other)?;
        }
        let classifier: &mut SchedClassifier = program
            .program_mut("intercept")
            .unwrap()
            .try_into()
            .map_err(io::Error::other)?;
        classifier.load().map_err(io::Error::other)?;
        let routes = Routes::install(lan, ip as fn(&[String]) -> io::Result<()>)?;
        classifier
            .attach(
                std::ffi::CString::new(lan)?.as_c_str(),
                TcAttach::Tcx {
                    attach_type: TcAttachType::Ingress,
                    order: LinkOrder::default(),
                },
            )
            .map_err(io::Error::other)?;
        Ok(Self {
            _program: program,
            _routes: routes,
            tcp,
            udp,
        })
    }
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr, SocketAddr)> {
        let (stream, client) =
            tokio::select! {res=self.tcp[0].accept()=>res?,res=self.tcp[1].accept()=>res?};
        let dst = stream.local_addr()?;
        Ok((stream, client, dst))
    }
    pub async fn recv(&self, buf: &mut [u8]) -> io::Result<Datagram> {
        loop {
            let s = tokio::select! {res=self.udp[0].readable()=>{res?;&self.udp[0]},res=self.udp[1].readable()=>{res?;&self.udp[1]}};
            match s.try_io(tokio::io::Interest::READABLE, || recvmsg(s, buf)) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                res => return res,
            }
        }
    }
    pub async fn reply(
        &self,
        source: SocketAddr,
        client: SocketAddr,
        data: &[u8],
    ) -> io::Result<()> {
        let s = socket(source, Type::DGRAM)?;
        UdpSocket::from_std(s.into())?.send_to(data, client).await?;
        Ok(())
    }
}
fn option(s: &Socket, level: i32, key: i32) -> io::Result<()> {
    let value = 1i32;
    if unsafe { libc::setsockopt(s.as_raw_fd(), level, key, (&value as *const i32).cast(), 4) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn socket(addr: SocketAddr, kind: Type) -> io::Result<Socket> {
    let s = Socket::new(Domain::for_address(addr), kind, None)?;
    s.set_nonblocking(true)?;
    s.set_reuse_address(true)?;
    if addr.is_ipv6() {
        s.set_only_v6(true)?;
        option(&s, libc::IPPROTO_IPV6, libc::IPV6_TRANSPARENT)?
    } else {
        option(&s, libc::IPPROTO_IP, libc::IP_TRANSPARENT)?
    }
    s.bind(&addr.into())?;
    Ok(s)
}
fn listener(addr: SocketAddr) -> io::Result<TcpListener> {
    let s = socket(addr, Type::STREAM)?;
    s.listen(512)?;
    TcpListener::from_std(s.into())
}
fn receiver(addr: SocketAddr) -> io::Result<UdpSocket> {
    let s = socket(addr, Type::DGRAM)?;
    if addr.is_ipv6() {
        option(&s, libc::IPPROTO_IPV6, libc::IPV6_ORIGDSTADDR)?
    } else {
        option(&s, libc::IPPROTO_IP, libc::IP_ORIGDSTADDR)?
    }
    UdpSocket::from_std(s.into())
}
fn recvmsg(s: &UdpSocket, buf: &mut [u8]) -> io::Result<Datagram> {
    // recvmsg writes the peer and IP_ORIGDSTADDR in one syscall, preserving datagram boundaries.
    unsafe {
        let mut peer: libc::sockaddr_storage = std::mem::zeroed();
        const {
            assert!(align_of::<usize>() >= align_of::<libc::cmsghdr>());
        }
        let mut control = [0usize; 32];
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr().cast(),
            iov_len: buf.len(),
        };
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_name = (&raw mut peer).cast();
        msg.msg_namelen = size_of_val(&peer) as _;
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = size_of_val(&control) as _;
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        let n = libc::recvmsg(s.as_raw_fd(), &mut msg, 0);
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0 {
            return Err(io::Error::other("truncated proxy datagram"));
        }
        let client = socket2::SockAddr::new(
            std::mem::transmute::<libc::sockaddr_storage, socket2::SockAddrStorage>(peer),
            msg.msg_namelen,
        )
        .as_socket()
        .ok_or_else(|| io::Error::other("invalid peer"))?;
        let mut h = libc::CMSG_FIRSTHDR(&msg);
        while !h.is_null() {
            let key = ((*h).cmsg_level, (*h).cmsg_type);
            if matches!(
                key,
                (libc::IPPROTO_IP, libc::IP_ORIGDSTADDR)
                    | (libc::IPPROTO_IPV6, libc::IPV6_ORIGDSTADDR)
            ) {
                let len = (*h).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let mut dst: libc::sockaddr_storage = std::mem::zeroed();
                if len <= size_of_val(&dst) {
                    std::ptr::copy_nonoverlapping(libc::CMSG_DATA(h), (&raw mut dst).cast(), len);
                    if let Some(addr) = socket2::SockAddr::new(
                        std::mem::transmute::<libc::sockaddr_storage, socket2::SockAddrStorage>(
                            dst,
                        ),
                        len as _,
                    )
                    .as_socket()
                    {
                        return Ok((n as _, client, addr));
                    }
                }
            }
            h = libc::CMSG_NXTHDR(&msg, h);
        }
        Err(io::Error::other("missing original destination"))
    }
}
struct Routes<F: Fn(&[String]) -> io::Result<()> = fn(&[String]) -> io::Result<()>>(
    Vec<Vec<String>>,
    F,
);
fn ip(args: &[String]) -> io::Result<()> {
    let out = Command::new("ip").args(args).output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "ip {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}
impl<F: Fn(&[String]) -> io::Result<()>> Routes<F> {
    fn install(lan: &str, run: F) -> io::Result<Self> {
        let mut routes = Self(Vec::new(), run);
        for family in ["-4", "-6"] {
            for args in [
                vec![
                    family, "route", "add", "local", "default", "dev", "lo", "table", "19536",
                ],
                vec![
                    family, "rule", "add", "priority", "100", "iif", lan, "fwmark", "0x4c50",
                    "lookup", "19536",
                ],
            ] {
                let mut cmd: Vec<_> = args.into_iter().map(String::from).collect();
                (routes.1)(&cmd)?;
                cmd[2] = "del".into();
                routes.0.push(cmd);
            }
        }
        Ok(routes)
    }
}
impl<F: Fn(&[String]) -> io::Result<()>> Drop for Routes<F> {
    fn drop(&mut self) {
        for cmd in self.0.iter().rev() {
            if let Err(e) = (self.1)(cmd) {
                tracing::warn!("proxy cleanup: {e}");
            }
        }
    }
}
fn local_addresses(program: &mut Ebpf) -> io::Result<()> {
    let mut local =
        aya::maps::HashMap::<_, [u8; 16], u8>::try_from(program.map_mut("LOCAL").unwrap())
            .map_err(io::Error::other)?;
    // Snapshot local destinations before attaching. A wildcard listener alone does not prove locality.
    unsafe {
        let mut first = std::ptr::null_mut();
        if libc::getifaddrs(&mut first) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut p = first;
        let mut result = Ok(());
        while !p.is_null() {
            let addr = (*p).ifa_addr;
            p = (*p).ifa_next;
            if addr.is_null() {
                continue;
            }
            let key = match (*addr).sa_family as i32 {
                libc::AF_INET => Ipv4Addr::from(
                    (*addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                )
                .to_ipv6_mapped()
                .octets(),
                libc::AF_INET6 => (*addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr,
                _ => continue,
            };
            if let Err(e) = local.insert(&key, &1, 0) {
                result = Err(io::Error::other(e));
                break;
            }
        }
        libc::freeifaddrs(first);
        result
    }
}
#[test]
fn rollback_only_successful_additions() {
    use std::cell::RefCell;
    for fail in 0..=4 {
        let calls = RefCell::new(Vec::new());
        let installed = Routes::install("lan0", |args| {
            let mut log = calls.borrow_mut();
            log.push(args.to_vec());
            if log.len() == fail + 1 && args[2] == "add" {
                return Err(io::Error::other("conflict"));
            }
            Ok(())
        });
        assert_eq!(installed.is_ok(), fail == 4);
        drop(installed);
        let log = calls.into_inner();
        assert_eq!(log.len(), fail * 2 + usize::from(fail < 4));
        for i in 0..fail {
            let mut undo = log[i].clone();
            undo[2] = "del".into();
            assert_eq!(log[log.len() - 1 - i], undo)
        }
    }
}
