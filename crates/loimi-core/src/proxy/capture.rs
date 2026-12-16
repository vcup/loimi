//! TCX ingress hands the unchanged packet to a transparent local socket.
#[cfg(test)]
#[path = "../../../../bpf/proxy/src/handoff.rs"]
mod handoff;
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
type Datagram = (usize, SocketAddr, SocketAddr, Option<u8>);
pub struct Capture {
    lan: String,
    _link: aya::programs::links::FdLink,
    identity: aya::programs::links::LinkInfo,
    state: std::sync::Mutex<(Ebpf, Addresses)>,
    local: std::sync::Arc<std::sync::RwLock<Addresses>>,
    routes: Routes,
    route_events: super::net_events::NetEvents,
    tcp: [TcpListener; 2],
    udp: [UdpSocket; 2],
}
impl Capture {
    pub fn start(lan: &str, order: crate::config::TcxOrder) -> io::Result<Self> {
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, 0));
        let tcp = [listener(v4)?, listener(v6)?];
        let udp = [receiver(v4)?, receiver(v6)?];
        let mut program = Ebpf::load(aya::include_bytes_aligned!(concat!(
            env!("OUT_DIR"),
            "/proxy.bpf.o"
        )))
        .map_err(io::Error::other)?;
        let mut addresses = Addresses::new();
        local_addresses(&mut program, &mut addresses)?;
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
        // Subscribe first so changes between installation and run are observed.
        let route_events = super::net_events::NetEvents::routes()?;
        let routes = Routes::install(lan)?;
        let id = classifier
            .attach(
                std::ffi::CString::new(lan)?.as_c_str(),
                TcAttach::Tcx {
                    attach_type: TcAttachType::Ingress,
                    order: match order {
                        crate::config::TcxOrder::First => LinkOrder::first(),
                        crate::config::TcxOrder::Last => LinkOrder::default(),
                    },
                },
            )
            .map_err(io::Error::other)?;
        let link: aya::programs::links::FdLink = classifier
            .take_link(id)
            .map_err(io::Error::other)?
            .try_into()
            .map_err(io::Error::other)?;
        let identity = link.info().map_err(io::Error::other)?;
        let local = std::sync::Arc::new(std::sync::RwLock::new(addresses.clone()));
        *LOCAL_ADDRESSES.write().unwrap() = std::sync::Arc::downgrade(&local);
        Ok(Self {
            local,
            lan: lan.into(),
            _link: link,
            identity,
            state: std::sync::Mutex::new((program, addresses)),
            routes,
            route_events,
            tcp,
            udp,
        })
    }
    pub async fn monitor_routes(&self) -> io::Result<()> {
        self.routes
            .1
            .as_ref()
            .expect("installed route lease")
            .monitor(&self.lan, &self.route_events)
            .await
    }
    pub fn refresh(&self) -> io::Result<()> {
        // Interface names and even indexes may be reused after deletion.
        if !crate::ownct::ingress_attached(
            &self.lan,
            self.identity.program_id(),
            self.identity.id(),
        )
        .map_err(|e| io::Error::other(format!("proxy LAN TCX query failed: {e}")))?
        {
            return Err(io::Error::other("proxy LAN TCX attachment lost"));
        }
        let mut state = self.state.lock().unwrap();
        let (program, addresses) = &mut *state;
        local_addresses(program, addresses)?;
        if *self.local.read().unwrap() != *addresses {
            self.local.write().unwrap().clone_from(addresses);
        }
        Ok(())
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
        option(&s, libc::IPPROTO_IPV6, libc::IPV6_ORIGDSTADDR)?;
        option(&s, libc::IPPROTO_IPV6, libc::IPV6_RECVTCLASS)?
    } else {
        option(&s, libc::IPPROTO_IP, libc::IP_ORIGDSTADDR)?;
        option(&s, libc::IPPROTO_IP, libc::IP_RECVTOS)?
    }
    UdpSocket::from_std(s.into())
}
// Linux supplies IP_TOS as one byte and IPV6_TCLASS as a native int.
fn decode_dscp(v6: bool, bytes: &[u8]) -> io::Result<u8> {
    let invalid = || io::Error::other("invalid UDP traffic class");
    let raw = match (v6, bytes) {
        (false, [tos]) => *tos,
        (true, value) => {
            let class = libc::c_int::from_ne_bytes(value.try_into().map_err(|_| invalid())?);
            u8::try_from(class).map_err(|_| invalid())?
        }
        _ => return Err(invalid()),
    };
    Ok(raw >> 2)
}

#[test]
fn dscp_wire_formats_and_ecn() {
    for class in 0..=255_i32 {
        let expected = (class / 4) as u8;
        assert_eq!(decode_dscp(false, &[class as u8]).unwrap(), expected);
        assert_eq!(decode_dscp(true, &class.to_ne_bytes()).unwrap(), expected);
    }
    for invalid in [-1_i32, 256] {
        assert!(decode_dscp(true, &invalid.to_ne_bytes()).is_err());
    }
    assert!(decode_dscp(true, &[0]).is_err());
    assert!(decode_dscp(false, &[0, 0]).is_err());
    assert!(decode_dscp(false, &[]).is_err());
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
        let mut dst_addr = None;
        let mut traffic_class = None;
        while !h.is_null() {
            let header = &*h;
            let base = libc::CMSG_LEN(0) as usize;
            let remaining = msg
                .msg_controllen
                .saturating_sub((h as usize).saturating_sub(msg.msg_control as usize));
            if header.cmsg_len < base || header.cmsg_len > remaining {
                return Err(io::Error::other("malformed proxy control message"));
            }
            let key = ((*h).cmsg_level, (*h).cmsg_type);
            if matches!(
                key,
                (libc::IPPROTO_IP, libc::IP_ORIGDSTADDR)
                    | (libc::IPPROTO_IPV6, libc::IPV6_ORIGDSTADDR)
            ) {
                let len = (*h).cmsg_len as usize - base;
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
                        dst_addr = Some(addr);
                    }
                }
            } else if matches!(
                key,
                (libc::IPPROTO_IP, libc::IP_TOS) | (libc::IPPROTO_IPV6, libc::IPV6_TCLASS)
            ) {
                let len = header.cmsg_len as usize - base;
                let bytes = std::slice::from_raw_parts(libc::CMSG_DATA(h), len);
                traffic_class = Some(decode_dscp(key.0 == libc::IPPROTO_IPV6, bytes)?);
            }
            h = libc::CMSG_NXTHDR(&msg, h);
        }
        dst_addr
            .map(|addr| (n as _, client, addr, traffic_class))
            .ok_or_else(|| io::Error::other("missing original destination"))
    }
}

// The pipe closes on normal shutdown and SIGKILL alike. The child owns
// installation too, so a crash between two additions still rolls back.
mod ownership;
struct Routes(std::process::Child, Option<ownership::Lease>);
const GUARD: &str = r#"
set -eu
trap '' INT TERM HUP PIPE
route() { ip "$1" route "$2" local default dev lo table 19536 proto 196 metric 19536; }
rule() { ip "$1" rule "$2" priority 100 iif "$lan" fwmark 0x4c50 lookup 19536 protocol 196; }
lan=$1
done_count=0
evidence=${3:-}
# Deletion selectors do not cover attributes such as MTU. After setup,
# re-read each object independently so a foreign replacement survives.
snapshot() {
    if [ "$2" = route ]; then
        ip "$1" -N -o route show table 19536 exact default
    else
        ip "$1" -N -o -d rule show priority 100
    fi
}
committed=false
remove() {
    if [ "$committed" = true ]; then
        current=$(snapshot "$1" "$2") || return 1
        [ "$current" = "$3" ] || return 1
    fi
    "$2" "$1" del
}
cleanup() {
    status=$?
    if [ -n "$evidence" ]; then : > "$evidence"; fi
    if [ "$done_count" -ge 4 ]; then remove -6 rule "${rule6:-}" || status=1; fi
    if [ "$done_count" -ge 3 ]; then remove -6 route "${route6:-}" || status=1; fi
    if [ "$done_count" -ge 2 ]; then remove -4 rule "${rule4:-}" || status=1; fi
    if [ "$done_count" -ge 1 ]; then remove -4 route "${route4:-}" || status=1; fi
    exit "$status"
}
trap cleanup EXIT
if [ "$2" = true ]; then
    done_count=4
else
for family in -4 -6; do
    route "$family" add
    done_count=$((done_count+1))
    rule "$family" add
    done_count=$((done_count+1))
done
fi
route4=$(snapshot -4 route)
rule4=$(snapshot -4 rule)
route6=$(snapshot -6 route)
rule6=$(snapshot -6 rule)
[ -n "$route4" ] && [ -n "$rule4" ] && [ -n "$route6" ] && [ -n "$rule6" ] || exit 1
committed=true
echo ready
read -r unused || :
"#;
impl Routes {
    fn install(lan: &str) -> io::Result<Self> {
        let lease = ownership::Lease::acquire(lan)?;
        let recover = lease.recover(lan)?;
        let guard = Self::spawn(lan, Command::new("/bin/sh"), Some(lease), recover)?;
        if !recover {
            guard.1.as_ref().unwrap().commit(lan)?;
        }
        Ok(guard)
    }
    fn spawn(
        lan: &str,
        mut cmd: Command,
        lease: Option<ownership::Lease>,
        recover: bool,
    ) -> io::Result<Self> {
        use std::{io::BufRead, process::Stdio};
        cmd.args([
            "-c",
            GUARD,
            "proxy-routes",
            lan,
            if recover { "true" } else { "false" },
        ]);
        if let Some(l) = &lease {
            l.inherit(&mut cmd);
        }
        let mut child = Self(
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?,
            lease,
        );
        let mut ready = String::new();
        io::BufReader::new(child.0.stdout.take().unwrap()).read_line(&mut ready)?;
        if ready != "ready\n" {
            return Err(io::Error::other("proxy route installation failed"));
        }
        Ok(child)
    }
}
fn default_table(line: &str) -> Option<u32> {
    let fields: Vec<_> = line.split_whitespace().collect();
    // Numeric route type 9 (throw) continues rule evaluation.
    match fields.as_slice() {
        ["default", ..] | ["1" | "2" | "6" | "7" | "8", "default", ..] => {}
        _ => return None,
    }
    fields
        .windows(2)
        .find(|w| w[0] == "table")
        .map_or(Some(254), |w| w[1].parse().ok())
}
fn shadows_mark(line: &str, lan: &str, defaults: &std::collections::HashSet<u32>) -> bool {
    fn number(s: &str) -> Option<u32> {
        if let Some(hex) = s.strip_prefix("0x") {
            u32::from_str_radix(hex, 16).ok()
        } else {
            s.parse().ok()
        }
    }
    let mut fields = line.split_whitespace();
    if !fields
        .next()
        .and_then(|s| s.strip_suffix(':'))
        .and_then(number)
        .is_some_and(|p| p < 100)
    {
        return false;
    }
    let mut terminal = false;
    let mut excluded = false;
    let mut inverted = false;
    let mut other_device = false;
    let mut extra_selector = false;
    let mut matched = None;
    while let Some(field) = fields.next() {
        match field {
            "not" => inverted = true,
            "from" | "to" => extra_selector |= fields.next() != Some("all"),
            "lookup" | "table" => {
                terminal = fields
                    .next()
                    .and_then(number)
                    .is_some_and(|id| defaults.contains(&id));
            }
            "oif" => {
                fields.next();
                excluded = true;
                extra_selector = true;
            }
            "protocol" | "proto" => {
                fields.next();
            }
            "6" | "7" | "8" | "blackhole" | "unreachable" | "prohibit" => terminal = true,
            "ipproto" => {
                extra_selector = true;
                if let Some(proto) = fields.next() {
                    excluded |= number(proto.strip_prefix("ipproto-").unwrap_or(proto))
                        .is_some_and(|p| !matches!(p, 0 | 6 | 17));
                }
            }
            "uidrange" | "sport" | "dport" | "tos" | "dsfield" | "tun_id" => {
                fields.next();
                extra_selector = true;
            }
            "l3mdev" => extra_selector = true,
            "iif" => other_device = fields.next() != Some(lan),
            "fwmark" => {
                let value = fields.next().unwrap_or_default();
                let (mark, mask) = value.split_once('/').unwrap_or((value, "0xffffffff"));
                let Some((m, bits)) = number(mark).zip(number(mask)) else {
                    return true;
                };
                matched = Some((m ^ 0x4c50) & bits == 0);
            }
            _ => {}
        }
    }
    // Inversion applies to the entire selector. Extra selectors can make an inverted rule match.
    if terminal {
        matched.get_or_insert(true);
    }
    matched.is_some_and(|hit| {
        if inverted {
            !hit || other_device || extra_selector
        } else {
            hit && !other_device && !excluded
        }
    })
}
fn conflict(output: &str) -> bool {
    output.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields.first() == Some(&"100:")
            || fields
                .windows(2)
                .any(|w| matches!(w, ["table" | "lookup", "19536"]))
    })
}
impl Drop for Routes {
    fn drop(&mut self) {
        if !matches!(self.0.wait(),Ok(s) if s.success()) {
            tracing::warn!("proxy route guard failed");
        }
    }
}
type Addresses = std::collections::HashSet<[u8; 16]>;
type LocalView = std::sync::Weak<std::sync::RwLock<Addresses>>;
static LOCAL_ADDRESSES: std::sync::RwLock<LocalView> = std::sync::RwLock::new(LocalView::new());
pub(crate) fn local_source(ip: std::net::IpAddr) -> bool {
    let key = match ip {
        std::net::IpAddr::V4(ip) => ip.to_ipv6_mapped(),
        std::net::IpAddr::V6(ip) => ip,
    };
    LOCAL_ADDRESSES
        .read()
        .unwrap()
        .upgrade()
        .is_some_and(|local| local.read().unwrap().contains(&key.octets()))
}
fn local_addresses(program: &mut Ebpf, known: &mut Addresses) -> io::Result<()> {
    let mut local =
        aya::maps::HashMap::<_, [u8; 16], u8>::try_from(program.map_mut("LOCAL").unwrap())
            .map_err(io::Error::other)?;
    // Reconcile local destinations at startup and while serving. A wildcard listener alone does not prove locality.
    unsafe {
        let mut first = std::ptr::null_mut();
        if libc::getifaddrs(&mut first) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut p = first;
        let mut next = Addresses::new();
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
            next.insert(key);
        }
        libc::freeifaddrs(first);
        for key in known.difference(&next) {
            local.remove(key).map_err(io::Error::other)?;
        }
        for key in next.difference(known) {
            local.insert(key, &1, 0).map_err(io::Error::other)?;
        }
        *known = next;
        Ok(())
    }
}

#[test]
fn masked_rule_precedence() {
    let defaults = [default_table("default dev lo table 123 metric 1024 pref medium").unwrap()]
        .into_iter()
        .collect();
    assert_eq!(default_table("9 default table 123"), None);
    for (rule, expected) in [
        ("70: from all iif lan0 lookup 123", true),
        ("70: from all iif lan0 lookup 124", false),
        ("70: from all fwmark 0x4c50 oif lo lookup 123", false),
        ("70: from all iif lan0 6", true),
        ("70: from all fwmark 0x4c50 ipproto ipproto-1 6", false),
        ("70: from all fwmark 0x4c50 ipproto ipproto-6 6", true),
        ("0: from all lookup 255", false),
        ("80: from all fwmark 0x4c00/0xff00 lookup 123", true),
        ("90: not from all fwmark 0x4c00/0xff00 lookup 124", false),
        ("80: from all iif wan0 fwmark 19536 lookup 123", false),
        ("80: from all fwmark 0x1200/0xff00 lookup 123", false),
        ("110: from all fwmark 19536 lookup 123", false),
        ("80: not from all fwmark 19536 lookup 123 proto 5", false),
        ("80: not from 10.0.0.0/8 fwmark 19536 lookup 123", true),
    ] {
        assert_eq!(shadows_mark(rule, "lan0", &defaults), expected, "{rule}");
    }
}
#[test]
fn protect_external_tables() {
    assert!(conflict("default dev lo table 19536 proto 3"));
    assert!(conflict("100: from all lookup 12"));
    assert!(conflict("300: from all lookup 19536"));
    assert!(!conflict("1100: from all lookup 195360"));
}
#[test]
fn failed_cleanup_inspection_preserves_only_the_unverified_entry() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    std::fs::write(
        &script,
        r#"#!/bin/sh
case "$*" in
    *" show "*)
        if [ -e failed ] && [ "$1" = -6 ] && [ "$4" = route ]; then exit 1; fi
        echo snapshot;;
    *" del "*) echo "$*" >> deleted;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = Command::new("/bin/sh");
    cmd.current_dir(dir.path()).env("PATH", dir.path());
    let guard = Routes::spawn("lan0", cmd, None, false).unwrap();
    std::fs::write(dir.path().join("failed"), "").unwrap();
    drop(guard);
    let deleted = std::fs::read_to_string(dir.path().join("deleted")).unwrap();
    assert_eq!(deleted.lines().count(), 3);
    assert!(!deleted.contains("-6 route del"));
}
#[test]
fn rollback_only_successful_additions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    std::fs::write(
        &script,
        "#!/bin/sh\ncase \"$*\" in *\" show \"*) echo snapshot; exit 0;; esac\necho \"$*\" >> calls\n[ \"$*\" != \"$FAIL\" ]\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let run = |fail: &str| {
        let mut cmd = Command::new("/bin/sh");
        cmd.current_dir(dir.path())
            .env("PATH", dir.path())
            .env("FAIL", fail);
        let guard = Routes::spawn("lan0", cmd, None, false);
        assert_eq!(guard.is_ok(), fail.is_empty());
        drop(guard);
        let calls = dir.path().join("calls");
        let log = std::fs::read_to_string(&calls).unwrap();
        std::fs::write(calls, "").unwrap();
        log.lines().map(String::from).collect::<Vec<_>>()
    };
    let all = run("");
    assert_eq!(all.len(), 8);
    for i in 0..4 {
        let log = run(&all[i]);
        assert_eq!(log.len(), 2 * i + 1);
        for j in 0..i {
            assert_eq!(log[2 * i - j], all[j].replace(" add ", " del "));
        }
    }
}
