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
            .monitor(&self.lan, &self.route_events, self.routes.2)
            .await
    }
    /// The kernel identity this capture's guard installed. Available once
    /// `start` returned, including when an existing guard was recovered.
    pub fn guard_identity(&self) -> GuardIdentity {
        self.routes.2
    }
    /// Status view of the guard identity and whether it was adopted from an
    /// earlier verified installation.
    pub fn route_guard(&self) -> serde_json::Value {
        route_guard_view(self.routes.2, self.routes.3)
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
const GUARD_TABLE: u32 = 19536;
const GUARD_PRIORITY: u32 = 100;
const GUARD_MARK: u32 = 0x4c50;
const GUARD_PROTOCOL: u8 = 196;
/// The routing identity owned by one guard. The eBPF program marks packets
/// with `GUARD_MARK`, so only the table and rule priority are allocated; the
/// protocol and mark make the objects recognizable in the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GuardIdentity {
    pub table: u32,
    pub priority: u32,
    pub mark: u32,
    pub protocol: u8,
}
impl Default for GuardIdentity {
    fn default() -> Self {
        Self {
            table: GUARD_TABLE,
            priority: GUARD_PRIORITY,
            mark: GUARD_MARK,
            protocol: GUARD_PROTOCOL,
        }
    }
}
fn route_guard_view(identity: GuardIdentity, recovered: bool) -> serde_json::Value {
    serde_json::json!({
        "table": identity.table,
        "priority": identity.priority,
        "mark": format!("0x{:x}", identity.mark),
        "protocol": identity.protocol,
        "assigned": true,
        "recovered": recovered,
    })
}
struct Routes(
    std::process::Child,
    Option<ownership::Lease>,
    GuardIdentity,
    bool,
);
const GUARD: &str = r#"
set -eu
trap '' INT TERM HUP PIPE
table=${LOIMI_GUARD_TABLE:-19536}
priority=${LOIMI_GUARD_PRIORITY:-100}
mark=${LOIMI_GUARD_MARK:-0x4c50}
protocol=${LOIMI_GUARD_PROTOCOL:-196}
route() { ip "$1" route "$2" local default dev lo table "$table" proto "$protocol" metric 19536; }
rule() { ip "$1" rule "$2" priority "$priority" iif "$lan" fwmark "$mark" lookup "$table" protocol "$protocol"; }
lan=$1
done_count=0
evidence=${3:-}
# Deletion selectors do not cover attributes such as MTU. After setup,
# re-read each object independently so a foreign replacement survives.
snapshot() {
    if [ "$2" = route ]; then
        ip "$1" -N -o route show table "$table" exact default
    else
        ip "$1" -N -o -d rule show priority "$priority"
    fi
}
committed=false
remove() {
    if [ "$committed" = true ]; then
        current=$(snapshot "$1" "$2") || return 1
        if [ "$current" != "$3" ]; then
            # A deleted LAN device leaves its rule behind marked [detached].
            # The selectors are still exactly the committed ones; keeping it
            # would silently reattach it to a later device of the same name.
            detached="${3%% lookup*} [detached] lookup${3#* lookup}"
            [ "$2" = rule ] && [ "$current" = "$detached" ] || return 1
        fi
    fi
    "$2" "$1" del
}
cleanup() {
    status=$?
    if [ -n "$evidence" ]; then : > "$evidence"; fi
    # In recover mode nothing was added: only delete once the adopted
    # snapshot proved the objects are ours. A failed adoption leaves them.
    if [ "$owned" = true ]; then
        if [ "$done_count" -ge 4 ]; then remove -6 rule "${rule6:-}" || status=1; fi
        if [ "$done_count" -ge 3 ]; then remove -6 route "${route6:-}" || status=1; fi
        if [ "$done_count" -ge 2 ]; then remove -4 rule "${rule4:-}" || status=1; fi
        if [ "$done_count" -ge 1 ]; then remove -4 route "${route4:-}" || status=1; fi
    fi
    exit "$status"
}
trap cleanup EXIT
owned=false
if [ "$2" = true ]; then
    done_count=4
else
owned=true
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
if [ "$2" = true ]; then
    # Recovery is not ownership: wait for the parent to verify this snapshot
    # against the committed record. Without that confirmation the adopted
    # objects are left exactly as found.
    read -r adopt
    [ "$adopt" = adopt ]
fi
owned=true
read -r unused || :
"#;
impl Routes {
    fn install(lan: &str) -> io::Result<Self> {
        let lease = ownership::Lease::acquire(lan)?;
        let (identity, recover) = match lease.recover(lan)? {
            Some(identity) => (identity, true),
            None => (allocate(lan)?, false),
        };
        if !recover {
            lease.reserve(identity)?;
        }
        let mut guard = Self::spawn(lan, Command::new("/bin/sh"), Some(lease), recover, identity)?;
        if recover {
            guard.1.as_ref().unwrap().confirm(lan, identity)?;
            use std::io::Write;
            guard.0.stdin.as_mut().unwrap().write_all(b"adopt\n")?;
        } else {
            guard.1.as_ref().unwrap().commit(lan, identity)?;
        }
        Ok(guard)
    }
    fn spawn(
        lan: &str,
        mut cmd: Command,
        lease: Option<ownership::Lease>,
        recover: bool,
        identity: GuardIdentity,
    ) -> io::Result<Self> {
        use std::{io::BufRead, process::Stdio};
        cmd.env("LOIMI_GUARD_TABLE", identity.table.to_string())
            .env("LOIMI_GUARD_PRIORITY", identity.priority.to_string())
            .env("LOIMI_GUARD_MARK", format!("{:#x}", identity.mark))
            .env("LOIMI_GUARD_PROTOCOL", identity.protocol.to_string());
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
            identity,
            recover,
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
fn shadows_mark(
    line: &str,
    lan: &str,
    defaults: &std::collections::HashSet<u32>,
    priority: u32,
) -> bool {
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
        .is_some_and(|p| p < priority)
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
                matched = Some((m ^ GUARD_MARK) & bits == 0);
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
fn conflict(output: &str, table: u32, priority: u32) -> bool {
    let priority = format!("{priority}:");
    let table = table.to_string();
    output.lines().any(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        fields.first().is_some_and(|field| *field == priority)
            || fields
                .windows(2)
                .any(|w| matches!(w, ["table" | "lookup", id] if *id == table))
    })
}
fn rule_priority(line: &str) -> Option<u32> {
    line.split_whitespace()
        .next()
        .and_then(|field| field.strip_suffix(':'))
        .and_then(|value| {
            if let Some(hex) = value.strip_prefix("0x") {
                u32::from_str_radix(hex, 16).ok()
            } else {
                value.parse().ok()
            }
        })
}
fn table_references(line: &str) -> Vec<u32> {
    let fields: Vec<_> = line.split_whitespace().collect();
    fields
        .windows(2)
        .filter_map(|w| {
            matches!(w[0], "table" | "lookup")
                .then(|| w[1].parse().ok())
                .flatten()
        })
        .collect()
}
// Which tables and rule priorities are already spoken for, and the first
// earlier rule that would intercept our mark. A guard must place its rule
// before that rule; sharing its priority or table would be a collision.
#[derive(Default)]
struct Observed {
    tables: std::collections::BTreeSet<u32>,
    priorities: std::collections::BTreeSet<u32>,
    shadow: Option<u32>,
}
impl Observed {
    fn add(&mut self, routes: &str, rules: &str, lan: &str) {
        let defaults: std::collections::HashSet<u32> =
            routes.lines().filter_map(default_table).collect();
        for line in routes.lines() {
            self.tables.extend(table_references(line));
        }
        for line in rules.lines() {
            let Some(priority) = rule_priority(line) else {
                continue;
            };
            self.priorities.insert(priority);
            self.tables.extend(table_references(line));
            // Default rules at 32766/32767 can never precede a guard priority
            // (which is capped at 32765), so they are not shadows for us.
            if priority < 32766 && shadows_mark(line, lan, &defaults, priority.saturating_add(1)) {
                self.shadow = Some(self.shadow.map_or(priority, |seen| seen.min(priority)));
            }
        }
    }
    fn identity(&self) -> io::Result<GuardIdentity> {
        const RESERVED: [u32; 4] = [0, 253, 254, 255];
        let table = if !self.tables.contains(&GUARD_TABLE) {
            GUARD_TABLE
        } else {
            (19635..=40999)
                .find(|table| !RESERVED.contains(table) && !self.tables.contains(table))
                .ok_or_else(|| {
                    io::Error::other(
                        "proxy guard identity unavailable: no free routing table \
                         (preferred 19536, range 19635..=40999 occupied)",
                    )
                })?
        };
        let priority = self.priority()?;
        Ok(GuardIdentity {
            table,
            priority,
            ..GuardIdentity::default()
        })
    }
    fn priority(&self) -> io::Result<u32> {
        // Rule 100 is conventional; any earlier shadow forces the guard below
        // it. Scanning downward keeps the guard close to the conventional
        // priority while never stepping past an intercepting rule.
        let limit = match self.shadow {
            Some(0) => {
                return Err(io::Error::other(
                    "proxy guard identity unavailable: no free rule priority before shadow rule at priority 0",
                ));
            }
            Some(shadow) => shadow - 1,
            None => 32765,
        };
        let free = |priority: u32| {
            priority >= 1 && priority <= limit && !self.priorities.contains(&priority)
        };
        if free(GUARD_PRIORITY) {
            return Ok(GUARD_PRIORITY);
        }
        (1..GUARD_PRIORITY)
            .rev()
            .find(|&priority| free(priority))
            .or_else(|| (GUARD_PRIORITY + 1..=limit).rev().find(|&priority| free(priority)))
            .ok_or_else(|| {
                io::Error::other(match self.shadow {
                    Some(shadow) => format!(
                        "proxy guard identity unavailable: no free rule priority before shadow rule at priority {shadow}"
                    ),
                    None => "proxy guard identity unavailable: no free rule priority".into(),
                })
            })
    }
}
fn allocate_with(
    lan: &str,
    run: &mut dyn FnMut(&[&str]) -> io::Result<String>,
) -> io::Result<GuardIdentity> {
    let mut observed = Observed::default();
    for family in ["-4", "-6"] {
        let routes = run(&[family, "-N", "-o", "route", "show", "table", "all"])?;
        let rules = run(&[family, "-N", "-o", "-d", "rule", "show"])?;
        observed.add(&routes, &rules, lan);
    }
    observed.identity()
}
fn allocate(lan: &str) -> io::Result<GuardIdentity> {
    allocate_program(lan, std::path::Path::new("ip"))
}
fn allocate_program(lan: &str, program: &std::path::Path) -> io::Result<GuardIdentity> {
    allocate_with(lan, &mut |args| {
        let out = ownership::run_ip(program, args).map_err(|error| {
            io::Error::other(format!(
                "proxy guard identity unavailable: route inspection failed: {error}"
            ))
        })?;
        // A zero exit is authoritative: iproute2 can warn on stderr while the
        // route table is fully readable. Only a non-zero exit is a failed
        // inspection, and its stderr belongs in the error.
        if !out.status.success() {
            return Err(io::Error::other(format!(
                "proxy guard identity unavailable: route inspection failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        String::from_utf8(out.stdout).map_err(|_| {
            io::Error::other("proxy guard identity unavailable: route inspection is not UTF-8")
        })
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
fn successful_allocation_tolerates_stderr_warnings_but_nonzero_exit_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    // A successful ip that warns on stderr still yields a readable route table;
    // the warning must not be mistaken for a conflict or an unavailable identity.
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf 'Warning: nexthop device is not up\\n' >&2\ncase \"$*\" in\n    *\" route \"*) printf 'default via 192.0.2.2 dev wan0\\n';;\n    *) printf '0: from all lookup 255 proto 2\\n';;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let identity = allocate_program("lan0", &script).unwrap();
    assert_eq!(identity, GuardIdentity::default());
    // A non-zero exit fails even when its stdout looks usable.
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf 'RTNETLINK answers: Operation not permitted\\n' >&2\nexit 1\n",
    )
    .unwrap();
    let error = allocate_program("lan0", &script).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    let message = error.to_string();
    assert!(
        message.contains("proxy guard identity unavailable"),
        "{message}"
    );
    assert!(message.contains("Operation not permitted"), "{message}");
}
#[test]
fn inspection_stderr_warnings_are_bounded_and_control_free() {
    use ownership::{STDERR_SUMMARY_CHARS, stderr_warning};
    // Terminal escapes could forge log lines and arbitrary output could flood
    // the log; the summary strips them and stays bounded.
    let raw = b"\x1b[31mwarning\x1b[0m: bad\nnext\tline\r\x07\x00\n";
    assert_eq!(stderr_warning(raw).unwrap(), "warning: bad next line");
    assert_eq!(stderr_warning(b" \n\t\r\n"), None);
    assert_eq!(stderr_warning(b""), None);
    let long = vec![b'x'; 4096];
    let summary = stderr_warning(&long).unwrap();
    assert_eq!(summary.chars().count(), STDERR_SUMMARY_CHARS);
    assert!(summary.ends_with('…'));
    // Non-UTF-8 stderr is summarized lossily rather than dropping the warning.
    assert_eq!(
        stderr_warning(b"bad \xff byte").unwrap(),
        "bad \u{fffd} byte"
    );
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
        assert_eq!(
            shadows_mark(rule, "lan0", &defaults, GUARD_PRIORITY),
            expected,
            "{rule}"
        );
    }
}
#[test]
fn protect_external_tables() {
    assert!(conflict(
        "default dev lo table 19536 proto 3",
        GUARD_TABLE,
        GUARD_PRIORITY
    ));
    assert!(conflict(
        "100: from all lookup 12",
        GUARD_TABLE,
        GUARD_PRIORITY
    ));
    assert!(conflict(
        "300: from all lookup 19536",
        GUARD_TABLE,
        GUARD_PRIORITY
    ));
    assert!(!conflict(
        "1100: from all lookup 195360",
        GUARD_TABLE,
        GUARD_PRIORITY
    ));
    // An allocated identity matches only its own table and priority.
    assert!(conflict("default dev lo table 19635 proto 196", 19635, 99));
    assert!(conflict("99: from all lookup 12", 19635, 99));
    assert!(!conflict("100: from all lookup 12", 19635, 99));
    assert!(!conflict("default dev lo table 19536 proto 3", 19635, 99));
}
#[test]
fn identity_prefers_the_conventional_slot_then_allocates_around_foreign_objects() {
    let clean = |lan: &str| {
        allocate_with(lan, &mut |args| {
            Ok(match args {
                ["-4", _, _, "route", ..] => "default via 192.0.2.2 dev wan0 \n2 127.0.0.0/8 dev lo table 255 proto 2\n",
                ["-6", _, _, "route", ..] => "default via 2001:db8::2 dev wan0 metric 1024\n",
                _ => "0: from all lookup 255 proto 2\n32766: from all lookup 254 proto 2\n32767: from all lookup 253 proto 2\n",
            }
            .to_owned())
        })
        .unwrap()
    };
    assert_eq!(clean("lan0"), GuardIdentity::default());

    let with = |routes: &str, rules: &str| {
        allocate_with("lan0", &mut |args| {
            Ok(match args {
                [_, _, _, "route", ..] => routes.to_owned(),
                _ => rules.to_owned(),
            })
        })
        .unwrap()
    };
    // A foreign route in the preferred table, or any rule that references it,
    // occupies the table; the first free table above the range is chosen.
    for (routes, rules) in [
        (
            "default dev lo table 19536 proto 3\n",
            "0: from all lookup 255\n32766: from all lookup 254\n",
        ),
        (
            "",
            "0: from all lookup 255\n50: from all lookup 19536\n32766: from all lookup 254\n",
        ),
    ] {
        let identity = with(routes, rules);
        assert_eq!(identity.table, 19635, "{routes} {rules}");
        assert_eq!(identity.priority, 100);
    }
    // A taken priority moves the rule, preferring the conventional priority's
    // neighbourhood; the table can still be allocated independently.
    let identity = with(
        "default dev lo table 19536 proto 3\ndefault dev lo table 19635 proto 3\n",
        "0: from all lookup 255\n100: from all lookup 123\n32766: from all lookup 254\n",
    );
    assert_eq!((identity.table, identity.priority), (19636, 99));
    // A shadow at 70 forces the rule before it; the scan starts below it. A
    // lookup only shadows when that table actually has a default route.
    let identity = with(
        "default dev lo table 123 proto 3\n",
        "0: from all lookup 255\n70: from all iif lan0 lookup 123\n32766: from all lookup 254\n",
    );
    assert_eq!((identity.table, identity.priority), (19536, 69));
    // A shadow at the conventional priority blocks it too.
    let identity = with(
        "default dev lo table 123 proto 3\n",
        "0: from all lookup 255\n80: from all fwmark 0x4c00/0xff00 lookup 123\n32766: from all lookup 254\n",
    );
    assert_eq!(identity.priority, 79);
    // A shadow that does not match our mark, device or a default table is not
    // a shadow: 100 stays available even though it is after the rule.
    for rules in [
        "0: from all lookup 255\n70: from all fwmark 0x4d00/0xff00 lookup 123\n32766: from all lookup 254\n",
        "0: from all lookup 255\n70: from all iif lan0 lookup 124\n32766: from all lookup 254\n",
        "0: from all lookup 255\n70: from all iif wan0 lookup 123\n32766: from all lookup 254\n",
    ] {
        assert_eq!(
            with("default dev lo table 123 proto 3\n", rules).priority,
            100,
            "{rules}"
        );
    }
}
#[test]
fn identity_refuses_when_no_safe_slot_exists() {
    let rules = |text: &str| {
        allocate_with("lan0", &mut |args| {
            Ok(match args {
                [_, _, _, "route", ..] => "default dev lo table 123 proto 3\n".to_owned(),
                _ => text.to_owned(),
            })
        })
    };
    // A shadow at priority 0 leaves no earlier rule priority at all.
    let error =
        rules("0: from all fwmark 0x4c50 blackhole\n32766: from all lookup 254\n").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(
        error
            .to_string()
            .contains("proxy guard identity unavailable")
            && error.to_string().contains("priority 0"),
        "{error}"
    );
    // With every priority below a shadow taken there is nowhere to move.
    let occupied: String = (1..=69)
        .map(|p| format!("{p}: from all lookup 124\n"))
        .collect();
    let error = rules(&format!(
        "0: from all lookup 255\n{occupied}70: from all iif lan0 lookup 123\n"
    ))
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("before shadow rule at priority 70"),
        "{error}"
    );
    // Every candidate table occupied in either family.
    let mut tables = String::from("default dev lo table 19536 proto 3\n");
    for table in 19635..=40999 {
        tables.push_str(&format!("default dev lo table {table} proto 3\n"));
    }
    let error = allocate_with("lan0", &mut |args| {
        Ok(match args {
            [_, _, _, "route", ..] => tables.clone(),
            _ => "0: from all lookup 255\n32766: from all lookup 254\n".to_owned(),
        })
    })
    .unwrap_err();
    assert!(
        error.to_string().contains("no free routing table")
            && error
                .to_string()
                .contains("proxy guard identity unavailable"),
        "{error}"
    );
    // An inspection failure is reported as an unavailable identity, never as
    // a permission to install on an unread state.
    let error = allocate_with("lan0", &mut |_| {
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "inspection failed",
        ))
    })
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
}
#[test]
fn allocated_identity_is_installed_under_its_own_names() {
    // Run the real guard shell against a fake ip that records additions. The
    // identity is passed only through the environment, so the argv shape
    // (script name, LAN, mode, evidence, inherited lock) stays intact.
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    std::fs::write(
        &script,
        "#!/bin/sh\ncase \"$*\" in *\" show \"*) echo snapshot;; *) echo \"$*\" >> calls;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let identity = GuardIdentity {
        table: 19635,
        priority: 69,
        ..GuardIdentity::default()
    };
    let mut cmd = Command::new("/bin/sh");
    cmd.current_dir(dir.path()).env("PATH", dir.path());
    let guard = Routes::spawn("lan0", cmd, None, false, identity).unwrap();
    drop(guard);
    let calls = std::fs::read_to_string(dir.path().join("calls")).unwrap();
    assert!(
        calls
            .lines()
            .any(|line| line.contains("table 19635") && line.contains("proto 196")),
        "{calls}"
    );
    assert!(
        calls.lines().any(|line| line.contains("priority 69")
            && line.contains("lookup 19635")
            && line.contains("fwmark 0x4c50")),
        "{calls}"
    );
    assert!(
        !calls.contains("table 19536")
            && !calls.contains("lookup 19536")
            && !calls.contains("priority 100"),
        "{calls}"
    );
    // A clean shutdown removes only the objects it added, using the same
    // allocated names.
    assert_eq!(
        calls.lines().filter(|line| line.contains(" del ")).count(),
        4,
        "{calls}"
    );
    assert!(
        calls
            .lines()
            .filter(|line| line.contains(" del "))
            .all(|line| { line.contains("table 19635") || line.contains("priority 69") }),
        "{calls}"
    );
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
    let guard = Routes::spawn("lan0", cmd, None, false, GuardIdentity::default()).unwrap();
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
        let guard = Routes::spawn("lan0", cmd, None, false, GuardIdentity::default());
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
#[test]
fn detached_lan_rules_are_still_ours_to_remove() {
    // Deleting the LAN device marks its policy rule `[detached]`; the guard
    // must still recognize and remove it instead of leaving a rule that would
    // reattach to a later device with the same name.
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("ip");
    std::fs::write(
        &script,
        r#"#!/bin/sh
case "$*" in
    *" show "*)
        if [ -e detached ] && [ "$5" = rule ]; then
            echo "100:	from all fwmark 0x4c50 iif lan0 [detached] lookup 19536 proto 196"
        else
            echo "100:	from all fwmark 0x4c50 iif lan0 lookup 19536 proto 196"
        fi;;
    *" del "*) echo "$*" >> deleted;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = Command::new("/bin/sh");
    cmd.current_dir(dir.path()).env("PATH", dir.path());
    let guard = Routes::spawn("lan0", cmd, None, false, GuardIdentity::default()).unwrap();
    std::fs::write(dir.path().join("detached"), "").unwrap();
    drop(guard);
    let deleted = std::fs::read_to_string(dir.path().join("deleted")).unwrap();
    assert_eq!(deleted.lines().count(), 4, "{deleted}");
    assert!(
        deleted.lines().any(|line| line.contains("-4 rule del")),
        "{deleted}"
    );
    assert!(
        deleted.lines().any(|line| line.contains("-6 rule del")),
        "{deleted}"
    );
}
