//! Read-only routing evidence: RPDB rules, all route tables and FIB lookup.
//!
//! The observation is performed with an unprivileged raw `rtnetlink` dump
//! (`RTM_GETRULE` / `RTM_GETROUTE` with `NLM_F_DUMP`), which is the same source
//! `ip rule` / `ip route show table all` read. Two deliberate limits:
//!
//! * `/proc/net/route` is **not** used as a substitute: it only shows the IPv4
//!   `main` table and has no policy-rule or IPv6 view, so treating it as the FIB
//!   would silently hide every RPDB rule and every other table.
//! * A lookup (`RTM_F_LOOKUP_TABLE`) is the kernel's FIB computation. It is
//!   `derived` evidence: no packet is sent, and it does not prove which path a
//!   live flow takes.
//!
//! Every decode is bounded: fixed header sizes, attribute lengths checked against
//! the message, name buffers bounded by `IF_NAMESIZE`, and a receive timeout so a
//! silent netlink socket becomes a named `network_routes` failure instead of a
//! hung request.

use crate::Error;
use crate::observation::captured_at;
use serde::{Deserialize, Serialize};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::Duration,
};

/// Stage used for every routing-observation failure.
pub const STAGE: &str = "network_routes";
/// How long a single netlink dump/lookup may wait for the next message.
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(2);
const RTM_GETROUTE: u16 = 26;
const RTM_NEWROUTE: u16 = 24;
const RTM_GETRULE: u16 = 34;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLM_F_REQUEST: u16 = 1;
const NLM_F_DUMP: u16 = 0x300;
const RTM_F_LOOKUP_TABLE: u32 = 0x1000;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const AF_UNSPEC: u8 = 0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingRule {
    /// `inet`, `inet6`, or `unspec` for rules that match both families.
    pub family: String,
    pub priority: u32,
    pub table: u32,
    pub table_name: Option<String>,
    /// `lookup`, `goto`, `nop`, `blackhole`, `unreachable`, `prohibit`, or `unknown_<n>`.
    pub action: String,
    pub src: Option<String>,
    pub dst: Option<String>,
    pub iif: Option<String>,
    pub oif: Option<String>,
    pub fwmark: Option<u32>,
    pub fwmask: Option<u32>,
    pub goto: Option<u32>,
    pub protocol: Option<String>,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteEntry {
    pub family: String,
    pub table: u32,
    pub table_name: Option<String>,
    /// `default` or `<address>/<prefixlen>`.
    pub dst: String,
    pub prefixlen: u8,
    pub gateway: Option<String>,
    pub dev: Option<String>,
    pub ifindex: Option<u32>,
    pub metric: Option<u32>,
    pub protocol: String,
    pub scope: String,
    pub route_type: String,
    pub prefsrc: Option<String>,
    /// Present only when the route carries `RTA_MULTIPATH`; the gateway field is
    /// then `None` because a multipath nexthop list is not one gateway.
    pub multipath_hops: Option<u32>,
    pub nexthop_id: Option<u32>,
    pub expires_secs: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingTable {
    pub family: String,
    pub table: u32,
    pub table_name: Option<String>,
    pub routes: Vec<RouteEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingObservation {
    pub captured_at: String,
    /// Where the observation came from: always `rtnetlink` for this module.
    pub source: String,
    pub rules: Vec<RoutingRule>,
    pub tables: Vec<RoutingTable>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingLookup {
    pub captured_at: String,
    pub destination: String,
    /// Source address supplied to the lookup, when one was given.
    pub source: Option<String>,
    pub family: String,
    pub table: Option<u32>,
    pub table_name: Option<String>,
    pub route_type: String,
    pub scope: String,
    pub protocol: String,
    pub gateway: Option<String>,
    pub dev: Option<String>,
    pub prefsrc: Option<String>,
    /// Length of the matched prefix as returned by the kernel (`rtm_dst_len`).
    pub matched_prefixlen: Option<u8>,
    /// The FIB route the kernel returned for the lookup, never a packet trace.
    pub note: &'static str,
}

/// The note attached to every lookup: a lookup is a computation, not a probe.
pub const LOOKUP_NOTE: &str = "FIB computation via RTM_GETROUTE + RTM_F_LOOKUP_TABLE; no packet is sent and this is not a live flow path";

/// Observe RPDB rules (all families) and every route table (IPv4 + IPv6) in the
/// caller's network namespace.
pub fn observe_routing() -> Result<RoutingObservation, Error> {
    let mut rules = Vec::new();
    for message in dump(RTM_GETRULE, &rule_request(AF_UNSPEC))? {
        if let Some(rule) = decode_rule(&message) {
            rules.push(rule);
        }
    }
    // Deduplicate: some kernels emit the same rule twice for an `AF_UNSPEC` dump.
    rules.sort_by_key(|rule| (rule.priority, rule.table, rule.family.clone()));
    rules.dedup();

    let mut tables: Vec<RoutingTable> = Vec::new();
    for family in [AF_INET, AF_INET6] {
        let family_name = family_name(family);
        let mut per_table: std::collections::BTreeMap<u32, Vec<RouteEntry>> = Default::default();
        for message in dump(RTM_GETROUTE, &route_request(family))? {
            if let Some(route) = decode_route(&message) {
                per_table.entry(route.table).or_default().push(route);
            }
        }
        for (table, mut routes) in per_table {
            routes.sort_by_key(|route| {
                (
                    route.dst.clone(),
                    route.metric.unwrap_or(u32::MAX),
                    route.gateway.clone().unwrap_or_default(),
                )
            });
            tables.push(RoutingTable {
                family: family_name.to_string(),
                table,
                table_name: table_name(table).map(str::to_string),
                routes,
            });
        }
    }
    tables.sort_by_key(|table| (table.family.clone(), table.table));
    Ok(RoutingObservation {
        captured_at: captured_at(),
        source: "rtnetlink".into(),
        rules,
        tables,
    })
}

/// Compute the kernel FIB route for one destination (and optional source hint).
///
/// This is `derived` evidence: it never sends a packet and does not show the path
/// of an existing flow.
pub fn observe_routing_lookup(
    destination: &str,
    source: Option<&str>,
) -> Result<RoutingLookup, Error> {
    let (family, destination_ip) = parse_ip(destination)?;
    let source_ip = match source {
        Some(text) => {
            let (source_family, ip) = parse_ip(text)?;
            if source_family != family {
                return Err(
                    Error::new(STAGE, "source and destination address families differ")
                        .with_kind("invalid_destination"),
                );
            }
            Some(ip)
        }
        None => None,
    };
    let request = lookup_request(family, destination_ip, source_ip);
    let messages = lookup(&request)?;
    let route = messages
        .iter()
        .find_map(|message| decode_route(message))
        .ok_or_else(|| {
            Error::new(STAGE, "kernel returned no route for the destination")
                .with_kind("route_unavailable")
        })?;
    Ok(RoutingLookup {
        captured_at: captured_at(),
        destination: destination_ip.to_string(),
        source: source_ip.map(|ip| ip.to_string()),
        family: family_name(family).to_string(),
        table: Some(route.table),
        table_name: route.table_name,
        route_type: route.route_type,
        scope: route.scope,
        protocol: route.protocol,
        gateway: route.gateway,
        dev: route.dev,
        prefsrc: route.prefsrc,
        matched_prefixlen: Some(route.prefixlen),
        note: LOOKUP_NOTE,
    })
}

fn parse_ip(text: &str) -> Result<(u8, IpAddr), Error> {
    if let Ok(ip) = text.parse::<Ipv4Addr>() {
        return Ok((AF_INET, IpAddr::V4(ip)));
    }
    if let Ok(ip) = text.parse::<Ipv6Addr>() {
        return Ok((AF_INET6, IpAddr::V6(ip)));
    }
    Err(
        Error::new(STAGE, "destination must be an IPv4 or IPv6 address")
            .with_kind("invalid_destination"),
    )
}

fn family_name(family: u8) -> &'static str {
    match family {
        AF_INET => "inet",
        AF_INET6 => "inet6",
        AF_UNSPEC => "unspec",
        _ => "other",
    }
}

fn table_name(table: u32) -> Option<&'static str> {
    match table {
        255 => Some("local"),
        254 => Some("main"),
        253 => Some("default"),
        252 => Some("compat"),
        _ => None,
    }
}

fn action_name(action: u8) -> String {
    match action {
        0 => "unspec".into(),
        1 => "lookup".into(),
        2 => "goto".into(),
        3 => "nop".into(),
        6 => "blackhole".into(),
        7 => "unreachable".into(),
        8 => "prohibit".into(),
        other => format!("unknown_{other}"),
    }
}

fn route_type_name(route_type: u8) -> String {
    match route_type {
        0 => "unspec".into(),
        1 => "unicast".into(),
        2 => "local".into(),
        3 => "broadcast".into(),
        4 => "anycast".into(),
        5 => "multicast".into(),
        6 => "blackhole".into(),
        7 => "unreachable".into(),
        8 => "prohibit".into(),
        9 => "throw".into(),
        10 => "nat".into(),
        11 => "xresolve".into(),
        other => format!("unknown_{other}"),
    }
}

fn scope_name(scope: u8) -> String {
    match scope {
        0 => "universe".into(),
        200 => "site".into(),
        253 => "link".into(),
        254 => "host".into(),
        255 => "nowhere".into(),
        other => format!("scope_{other}"),
    }
}

fn protocol_name(protocol: u8) -> String {
    match protocol {
        0 => "unspec".into(),
        1 => "redirect".into(),
        2 => "kernel".into(),
        3 => "boot".into(),
        4 => "static".into(),
        8 => "gated".into(),
        9 => "ra".into(),
        10 => "mrt".into(),
        11 => "zebra".into(),
        12 => "bird".into(),
        13 => "dnrouted".into(),
        14 => "xorp".into(),
        15 => "ntk".into(),
        16 => "dhcp".into(),
        17 => "mrtd".into(),
        18 => "keepalived".into(),
        42 => "babel".into(),
        84 => "ovn".into(),
        99 => "openr".into(),
        186 => "bgp".into(),
        187 => "isis".into(),
        188 => "ospf".into(),
        189 => "rip".into(),
        192 => "eigrp".into(),
        other => format!("proto_{other}"),
    }
}

// --- request construction -------------------------------------------------

fn rule_request(family: u8) -> Vec<u8> {
    // fib_rule_hdr: family, dst_len, src_len, tos, table, res1, res2, action, flags
    vec![family, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

fn route_request(family: u8) -> Vec<u8> {
    // rtmsg: family, dst_len, src_len, tos, table, protocol, scope, type, flags
    let mut payload = vec![family, 0, 0, 0, 0, 0, 0, 0];
    payload.extend_from_slice(&0_u32.to_ne_bytes());
    payload
}

fn lookup_request(family: u8, destination: IpAddr, source: Option<IpAddr>) -> Vec<u8> {
    let mut payload = vec![family, 0, 0, 0, 0, 0, 0, 0];
    payload.extend_from_slice(&RTM_F_LOOKUP_TABLE.to_ne_bytes());
    push_attribute(&mut payload, 1, &ip_bytes(destination)); // RTA_DST
    if let Some(source) = source {
        push_attribute(&mut payload, 2, &ip_bytes(source)); // RTA_SRC
    }
    payload
}

fn ip_bytes(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(ip) => ip.octets().to_vec(),
        IpAddr::V6(ip) => ip.octets().to_vec(),
    }
}

fn push_attribute(payload: &mut Vec<u8>, kind: u16, value: &[u8]) {
    let length = 4 + value.len();
    payload.extend_from_slice(&(length as u16).to_ne_bytes());
    payload.extend_from_slice(&kind.to_ne_bytes());
    payload.extend_from_slice(value);
    let padding = (4 - length % 4) % 4;
    payload.extend(std::iter::repeat_n(0_u8, padding));
}

// --- netlink transport -----------------------------------------------------

fn dump(message_type: u16, payload: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let socket = open_socket()?;
    send(&socket, message_type, NLM_F_REQUEST | NLM_F_DUMP, payload)?;
    let mut messages = Vec::new();
    let mut buffer = [0_u8; 65_536];
    loop {
        let size = receive(&socket, &mut buffer)?;
        let bytes = &buffer[..size];
        let mut offset = 0;
        while offset + 16 <= bytes.len() {
            let length = u32::from_ne_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
            if length < 16 || offset + length > bytes.len() {
                return Err(Error::new(STAGE, "malformed netlink message"));
            }
            let kind = u16::from_ne_bytes(bytes[offset + 4..offset + 6].try_into().unwrap());
            let body = &bytes[offset + 16..offset + length];
            match kind {
                NLMSG_DONE => return Ok(messages),
                NLMSG_ERROR => {
                    let code = i32::from_ne_bytes(body[..4].try_into().unwrap());
                    if code != 0 {
                        return Err(netlink_error(code));
                    }
                    return Ok(messages);
                }
                _ => messages.push(body.to_vec()),
            }
            offset += (length + 3) & !3;
        }
    }
}

fn lookup(request: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let socket = open_socket()?;
    send(&socket, RTM_GETROUTE, NLM_F_REQUEST, request)?;
    let messages = Vec::new();
    let mut buffer = [0_u8; 65_536];
    loop {
        let size = receive(&socket, &mut buffer)?;
        let bytes = &buffer[..size];
        let mut offset = 0;
        while offset + 16 <= bytes.len() {
            let length = u32::from_ne_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
            if length < 16 || offset + length > bytes.len() {
                return Err(Error::new(STAGE, "malformed netlink message"));
            }
            let kind = u16::from_ne_bytes(bytes[offset + 4..offset + 6].try_into().unwrap());
            let body = &bytes[offset + 16..offset + length];
            match kind {
                NLMSG_DONE => return Ok(messages),
                NLMSG_ERROR => {
                    let code = i32::from_ne_bytes(body[..4].try_into().unwrap());
                    if code != 0 {
                        return Err(netlink_error(code));
                    }
                    return Ok(messages);
                }
                RTM_NEWROUTE => return Ok(vec![body.to_vec()]),
                _ => {}
            }
            offset += (length + 3) & !3;
        }
    }
}

fn netlink_error(code: i32) -> Error {
    let errno = -code;
    let kind = match errno {
        libc::EPERM | libc::EACCES => "permission_denied",
        libc::ENOENT => "not_found",
        libc::EINVAL => "invalid_request",
        _ => "netlink_error",
    };
    Error::new(STAGE, format!("rtnetlink error {errno}")).with_kind(kind)
}

fn open_socket() -> Result<OwnedFd, Error> {
    // SAFETY: socket returns a new descriptor or -1; OwnedFd closes it on drop.
    let descriptor = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        )
    };
    if descriptor < 0 {
        return Err(Error::new(
            STAGE,
            format!("netlink socket: {}", std::io::Error::last_os_error()),
        ));
    }
    // SAFETY: descriptor is valid and exclusively owned on this path.
    let socket = unsafe { OwnedFd::from_raw_fd(descriptor) };
    let timeout = libc::timeval {
        tv_sec: RECEIVE_TIMEOUT.as_secs() as _,
        tv_usec: RECEIVE_TIMEOUT.subsec_micros() as _,
    };
    // SAFETY: socket is a live descriptor and timeout is a valid timeval.
    let set = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            &timeout as *const libc::timeval as *const libc::c_void,
            std::mem::size_of_val(&timeout) as _,
        )
    };
    if set < 0 {
        return Err(Error::new(
            STAGE,
            format!("netlink timeout: {}", std::io::Error::last_os_error()),
        ));
    }
    // SAFETY: sockaddr_nl is plain data; zero initialization is valid before field assignment.
    let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    address.nl_family = libc::AF_NETLINK as _;
    // SAFETY: address is live for the bind call and not retained.
    if unsafe {
        libc::bind(
            socket.as_raw_fd(),
            &address as *const libc::sockaddr_nl as *const libc::sockaddr,
            std::mem::size_of_val(&address) as _,
        )
    } < 0
    {
        return Err(Error::new(
            STAGE,
            format!("netlink bind: {}", std::io::Error::last_os_error()),
        ));
    }
    Ok(socket)
}

fn send(socket: &OwnedFd, message_type: u16, flags: u16, payload: &[u8]) -> Result<(), Error> {
    let sequence = std::sync::atomic::AtomicU32::fetch_add(
        &NEXT_SEQUENCE,
        1,
        std::sync::atomic::Ordering::Relaxed,
    );
    let length = 16 + payload.len();
    let mut request = Vec::with_capacity(length);
    request.extend_from_slice(&(length as u32).to_ne_bytes());
    request.extend_from_slice(&message_type.to_ne_bytes());
    request.extend_from_slice(&flags.to_ne_bytes());
    request.extend_from_slice(&sequence.to_ne_bytes());
    request.extend_from_slice(&0_u32.to_ne_bytes());
    request.extend_from_slice(payload);
    // SAFETY: sockaddr_nl is plain data; zero initialization is valid before field assignment.
    let mut destination: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    destination.nl_family = libc::AF_NETLINK as _;
    // SAFETY: request and destination are live for sendto and not retained.
    if unsafe {
        libc::sendto(
            socket.as_raw_fd(),
            request.as_ptr().cast(),
            request.len(),
            0,
            &destination as *const libc::sockaddr_nl as *const libc::sockaddr,
            std::mem::size_of_val(&destination) as _,
        )
    } < 0
    {
        return Err(Error::new(
            STAGE,
            format!("netlink send: {}", std::io::Error::last_os_error()),
        ));
    }
    Ok(())
}

fn receive(socket: &OwnedFd, buffer: &mut [u8]) -> Result<usize, Error> {
    loop {
        // SAFETY: buffer is valid for its length and the descriptor is live.
        let size = unsafe {
            libc::recv(
                socket.as_raw_fd(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                0,
            )
        };
        if size >= 0 {
            return Ok(size as usize);
        }
        let error = std::io::Error::last_os_error();
        match error.kind() {
            std::io::ErrorKind::Interrupted => continue,
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                return Err(
                    Error::new(STAGE, "netlink receive timed out").with_kind("netlink_timeout")
                );
            }
            _ => {
                return Err(Error::new(STAGE, format!("netlink receive: {error}")));
            }
        }
    }
}

static NEXT_SEQUENCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

// --- decoding --------------------------------------------------------------

/// Decode one `RTM_NEWRULE` payload. Unknown attribute kinds are ignored rather
/// than guessed; every length is checked before indexing.
fn decode_rule(payload: &[u8]) -> Option<RoutingRule> {
    let header = payload.get(..12)?;
    let family = header[0];
    let dst_len = header[1];
    let src_len = header[2];
    let table = header[4] as u32;
    let action = header[7];
    let flags = u32::from_ne_bytes(header[8..12].try_into().ok()?);
    let mut priority = 0_u32;
    let mut table = table;
    let mut fwmark = None;
    let mut fwmask = None;
    let mut goto = None;
    let mut iif = None;
    let mut oif = None;
    let mut protocol = None;
    let mut src = None;
    let mut dst = None;
    let mut bytes = payload.get(12..)?;
    while bytes.len() >= 4 {
        let length = u16::from_ne_bytes(bytes[..2].try_into().ok()?) as usize;
        if length < 4 || length > bytes.len() {
            return None;
        }
        let kind = u16::from_ne_bytes(bytes[2..4].try_into().ok()?);
        let value = &bytes[4..length];
        match kind {
            1 => dst = Some((decode_address(family, value)?, dst_len)),
            2 => src = Some((decode_address(family, value)?, src_len)),
            3 => iif = Some(decode_name(value)?),
            4 => goto = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            6 => priority = u32::from_ne_bytes(value.get(..4)?.try_into().ok()?),
            10 => fwmark = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            15 => table = u32::from_ne_bytes(value.get(..4)?.try_into().ok()?),
            16 => fwmask = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            17 => oif = Some(decode_name(value)?),
            21 => protocol = value.first().map(|value| protocol_name(*value)),
            _ => {}
        }
        bytes = bytes.get((length + 3) & !3..)?;
    }
    Some(RoutingRule {
        family: family_name(family).to_string(),
        priority,
        table,
        table_name: table_name(table).map(str::to_string),
        action: action_name(action),
        src: src.map(|(address, len)| prefix(&address, len)),
        dst: dst.map(|(address, len)| prefix(&address, len)),
        iif,
        oif,
        fwmark,
        fwmask,
        goto,
        protocol,
        flags,
    })
}

/// Decode one `RTM_NEWROUTE` payload.
fn decode_route(payload: &[u8]) -> Option<RouteEntry> {
    let header = payload.get(..12)?;
    let family = header[0];
    // Unknown address families have no address encoding; a route for one cannot
    // be decoded truthfully, so it is rejected rather than reported as "other".
    if !matches!(family, AF_INET | AF_INET6 | AF_UNSPEC) {
        return None;
    }
    let prefixlen = header[1];
    let table = header[4] as u32;
    let protocol = header[5];
    let scope = header[6];
    let route_type = header[7];
    let mut table = table;
    let mut dst = None;
    let mut gateway = None;
    let mut ifindex = None;
    let mut metric = None;
    let mut prefsrc = None;
    let mut multipath_hops = None;
    let mut nexthop_id = None;
    let mut expires_secs = None;
    let mut bytes = payload.get(12..)?;
    while bytes.len() >= 4 {
        let length = u16::from_ne_bytes(bytes[..2].try_into().ok()?) as usize;
        if length < 4 || length > bytes.len() {
            return None;
        }
        let kind = u16::from_ne_bytes(bytes[2..4].try_into().ok()?);
        let value = &bytes[4..length];
        match kind {
            1 => dst = decode_address(family, value),
            4 => ifindex = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            5 => gateway = decode_address(family, value),
            6 => metric = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            7 => prefsrc = decode_address(family, value).map(|ip| ip.to_string()),
            9 => multipath_hops = Some(count_multipath(value)?),
            15 => table = u32::from_ne_bytes(value.get(..4)?.try_into().ok()?),
            23 => expires_secs = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            30 => nexthop_id = Some(u32::from_ne_bytes(value.get(..4)?.try_into().ok()?)),
            _ => {}
        }
        bytes = bytes.get((length + 3) & !3..)?;
    }
    let (dst, prefixlen) = match dst {
        Some(address) => (prefix(&address, prefixlen), prefixlen),
        None if prefixlen == 0 => ("default".to_string(), 0),
        None => ("default".to_string(), prefixlen),
    };
    let dev = ifindex.and_then(interface_name);
    Some(RouteEntry {
        family: family_name(family).to_string(),
        table,
        table_name: table_name(table).map(str::to_string),
        dst,
        prefixlen,
        // A multipath route has no single gateway: leave it unobserved instead of
        // presenting the first hop as "the" gateway.
        gateway: multipath_hops
            .is_none()
            .then_some(gateway)
            .flatten()
            .map(|ip| ip.to_string()),
        dev,
        ifindex,
        metric,
        protocol: protocol_name(protocol),
        scope: scope_name(scope),
        route_type: route_type_name(route_type),
        prefsrc,
        multipath_hops,
        nexthop_id,
        expires_secs,
    })
}

/// Count the `rtnexthop` entries in an `RTA_MULTIPATH` attribute. Each entry is a
/// 4-byte header (len, flags, hops) followed by nested rtattrs.
fn count_multipath(mut bytes: &[u8]) -> Option<u32> {
    let mut count = 0;
    while bytes.len() >= 4 {
        let length = u16::from_ne_bytes(bytes[..2].try_into().ok()?) as usize;
        if length < 4 || length > bytes.len() {
            return None;
        }
        count += 1;
        bytes = bytes.get((length + 3) & !3..)?;
    }
    Some(count)
}

fn decode_address(family: u8, value: &[u8]) -> Option<IpAddr> {
    match family {
        AF_INET => {
            let octets: [u8; 4] = value.try_into().ok()?;
            Some(IpAddr::V4(octets.into()))
        }
        AF_INET6 => {
            let octets: [u8; 16] = value.try_into().ok()?;
            Some(IpAddr::V6(octets.into()))
        }
        _ => None,
    }
}

fn prefix(address: &IpAddr, prefixlen: u8) -> String {
    format!("{address}/{prefixlen}")
}

fn decode_name(value: &[u8]) -> Option<String> {
    let end = value
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(value.len());
    let name = std::str::from_utf8(&value[..end]).ok()?;
    (!name.is_empty()).then(|| name.to_owned())
}

fn interface_name(index: u32) -> Option<String> {
    let mut buffer = [0_i8; libc::IF_NAMESIZE];
    // SAFETY: buffer is valid for IF_NAMESIZE bytes; if_indextoname writes at most that.
    let found = unsafe { libc::if_indextoname(index, buffer.as_mut_ptr()) };
    if found.is_null() {
        return None;
    }
    // SAFETY: found points into buffer, which is NUL-terminated by if_indextoname.
    let text = unsafe { std::ffi::CStr::from_ptr(found) }.to_str().ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nlattr(kind: u16, value: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        push_attribute(&mut out, kind, value);
        out
    }

    fn route_message(family: u8, prefixlen: u8, table: u8, attrs: &[u8]) -> Vec<u8> {
        let mut message = vec![family, prefixlen, 0, 0, table, 16, 0, 1, 0, 0, 0, 0];
        message.extend_from_slice(attrs);
        message
    }

    #[test]
    fn decodes_route_with_extended_table_and_gateway() {
        let mut attrs = nlattr(15, &2004_u32.to_ne_bytes()); // RTA_TABLE wins over rtm_table
        attrs.extend(nlattr(1, &[192, 0, 2, 0])); // RTA_DST
        attrs.extend(nlattr(5, &[192, 0, 2, 1])); // RTA_GATEWAY
        attrs.extend(nlattr(4, &7_u32.to_ne_bytes())); // RTA_OIF
        attrs.extend(nlattr(6, &100_u32.to_ne_bytes())); // RTA_PRIORITY
        attrs.extend(nlattr(7, &[192, 0, 2, 2])); // RTA_PREFSRC
        let route = decode_route(&route_message(2, 24, 252, &attrs)).unwrap();
        assert_eq!(route.table, 2004);
        assert_eq!(route.table_name, None);
        assert_eq!(route.dst, "192.0.2.0/24");
        assert_eq!(route.gateway.as_deref(), Some("192.0.2.1"));
        assert_eq!(route.ifindex, Some(7));
        assert_eq!(route.metric, Some(100));
        assert_eq!(route.prefsrc.as_deref(), Some("192.0.2.2"));
        assert_eq!(route.protocol, "dhcp");
        assert_eq!(route.route_type, "unicast");
    }

    #[test]
    fn decodes_default_and_ipv6_routes() {
        let attrs = nlattr(5, &[0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        let route = decode_route(&route_message(10, 0, 254, &attrs)).unwrap();
        assert_eq!(route.family, "inet6");
        assert_eq!(route.dst, "default");
        assert_eq!(route.prefixlen, 0);
        assert_eq!(route.table, 254);
        assert_eq!(route.table_name.as_deref(), Some("main"));
        assert_eq!(route.gateway.as_deref(), Some("fe80::1"));
    }

    #[test]
    fn multipath_route_does_not_pretend_one_gateway() {
        // Two rtnexthop records: each has a 4-byte header and nested attrs.
        let mut hops = Vec::new();
        for gateway in [[192, 0, 2, 1], [192, 0, 2, 2]] {
            let mut record = vec![0, 0, 0, 0];
            let mut nested = nlattr(5, &gateway);
            nested.extend(nlattr(4, &2_u32.to_ne_bytes()));
            record[..2].copy_from_slice(&((4 + nested.len()) as u16).to_ne_bytes());
            record.extend(nested);
            hops.extend(record);
        }
        let mut attrs = nlattr(15, &254_u32.to_ne_bytes());
        attrs.extend(nlattr(1, &[203, 0, 113, 0]));
        attrs.extend(nlattr(9, &hops));
        let route = decode_route(&route_message(2, 24, 254, &attrs)).unwrap();
        assert_eq!(route.multipath_hops, Some(2));
        assert_eq!(route.gateway, None);
        assert_eq!(route.dst, "203.0.113.0/24");
    }

    #[test]
    fn decodes_rule_with_fwmark_and_table_attribute() {
        let mut attrs = nlattr(15, &2004_u32.to_ne_bytes());
        attrs.extend(nlattr(14, &u32::MAX.to_ne_bytes())); // suppress_prefixlen: ignored
        attrs.extend(nlattr(21, &[2_u8])); // protocol kernel
        attrs.extend(nlattr(6, &9_u32.to_ne_bytes())); // priority
        attrs.extend(nlattr(10, &512_u32.to_ne_bytes())); // fwmark
        attrs.extend(nlattr(16, &3840_u32.to_ne_bytes())); // fwmask
        let mut message = vec![2, 0, 0, 0, 252, 0, 0, 1, 0, 0, 0, 0];
        message.extend(attrs);
        let rule = decode_rule(&message).unwrap();
        assert_eq!(rule.family, "inet");
        assert_eq!(rule.priority, 9);
        assert_eq!(rule.table, 2004);
        assert_eq!(rule.action, "lookup");
        assert_eq!(rule.fwmark, Some(512));
        assert_eq!(rule.fwmask, Some(3840));
        assert_eq!(rule.protocol.as_deref(), Some("kernel"));
    }

    #[test]
    fn rejects_truncated_or_malformed_attributes() {
        // Declared attribute length larger than the message.
        let attrs = [16, 0, 15, 0, 1, 2];
        assert!(decode_route(&route_message(2, 24, 254, &attrs)).is_none());
        // Header shorter than rtmsg.
        assert!(decode_route(&[2, 0, 0]).is_none());
        // Unknown family with address attribute cannot be decoded.
        let attrs = nlattr(1, &[1, 2, 3, 4]);
        assert!(decode_route(&route_message(99, 24, 254, &attrs)).is_none());
    }

    #[test]
    fn lookup_request_carries_destination_and_flag() {
        let request = lookup_request(AF_INET, IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)), None);
        assert_eq!(request[0], AF_INET);
        let flags = u32::from_ne_bytes(request[8..12].try_into().unwrap());
        assert_eq!(flags, RTM_F_LOOKUP_TABLE);
        // RTA_DST is 4-byte aligned: 12-byte rtmsg + 4-byte header + 4 bytes.
        assert_eq!(request.len(), 20);
        assert_eq!(&request[12..16], &[8, 0, 1, 0]);
        assert_eq!(&request[16..20], &[203, 0, 113, 9]);
        let with_source = lookup_request(
            AF_INET,
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)),
            Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2))),
        );
        assert_eq!(with_source.len(), 28);
        assert_eq!(&with_source[20..24], &[8, 0, 2, 0]);
    }

    #[test]
    fn invalid_destination_is_a_named_refusal() {
        let error = observe_routing_lookup("not-an-ip", None).unwrap_err();
        assert_eq!(error.stage(), STAGE);
        assert_eq!(error.kind(), Some("invalid_destination"));
        let error = observe_routing_lookup("192.0.2.1", Some("2001:db8::1")).unwrap_err();
        assert_eq!(error.kind(), Some("invalid_destination"));
    }

    #[test]
    fn live_observation_reports_rules_and_tables_or_a_named_error() {
        match observe_routing() {
            Ok(observation) => {
                // Every Linux namespace has at least the local/main/default rules.
                assert!(
                    !observation.rules.is_empty(),
                    "rules: {:?}",
                    observation.rules
                );
                assert!(observation.rules.iter().any(|rule| rule.table == 254));
                assert!(
                    observation
                        .tables
                        .iter()
                        .any(|table| table.table == 254 && !table.routes.is_empty()),
                    "tables: {:?}",
                    observation.tables
                );
                // The /proc/net/route shortcut would show only IPv4 main; make sure
                // the observation is not silently that subset: rules exist and at
                // least one non-main table (local) is present for IPv4.
                assert!(
                    observation
                        .tables
                        .iter()
                        .any(|table| table.family == "inet" && table.table == 255)
                );
            }
            Err(error) => {
                assert_eq!(error.stage(), STAGE);
                assert!(error.kind().is_some(), "unclassified: {error}");
            }
        }
    }
}
