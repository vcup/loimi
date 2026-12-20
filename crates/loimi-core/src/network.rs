use crate::{
    Error,
    observation::{SOURCE_REVISION, captured_at},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[path = "observability_routing.rs"]
mod routing;
pub use routing::{
    RouteEntry, RoutingLookup, RoutingObservation, RoutingRule, RoutingTable, observe_routing,
    observe_routing_lookup,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceAddress {
    pub family: String,
    pub address: String,
    pub prefixlen: u8,
    pub scope: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInterface {
    pub id: String,
    pub name: String,
    pub index: u32,
    pub kind: String,
    #[serde(default)]
    pub state: Option<String>,
    pub link_state: String,
    pub carrier: Option<bool>,
    pub mac: Option<String>,
    pub mtu: u32,
    pub addresses: Vec<InterfaceAddress>,
    pub observed_at: String,
    /// Peer ifindex reported by sysfs `iflink`; `None` when sysfs does not expose it.
    /// For physical links it equals `index`; for veth pairs it is the peer's ifindex.
    #[serde(default)]
    pub iflink: Option<u32>,
    /// Name of the bridge/bond master this interface is enslaved to (sysfs `master`
    /// symlink target). `None` means no master is observed (or sysfs is unreadable).
    #[serde(default)]
    pub master: Option<String>,
    /// For a bridge device: the names of its ports read from sysfs `brif`. An empty
    /// array is an observed bridge with no ports; `None` is not a bridge (or
    /// unreadable), never "no members".
    #[serde(default)]
    pub bridge_members: Option<Vec<String>>,
    /// Network-namespace identity of the observer: the nsfs inode from
    /// `/proc/self/ns/net` (for example `"4026531833"`). Every interface in this
    /// inventory is in that namespace; `None` when the link cannot be read.
    #[serde(default)]
    pub netns: Option<String>,
}

impl NetworkInterface {
    pub fn new(
        name: String,
        index: u32,
        link_state: String,
        carrier: Option<bool>,
        mac: Option<String>,
        mtu: u32,
        addresses: Vec<InterfaceAddress>,
    ) -> Self {
        let kind = kind_from_name(&name);
        Self {
            id: format!("if-{name}"),
            name,
            index,
            kind,
            state: None,
            link_state,
            carrier,
            mac,
            mtu,
            addresses,
            observed_at: captured_at(),
            iflink: None,
            master: None,
            bridge_members: None,
            netns: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceInventory {
    pub captured_at: String,
    pub source_revision: String,
    pub interfaces: Vec<NetworkInterface>,
}

impl InterfaceInventory {
    pub fn new(interfaces: Vec<NetworkInterface>) -> Self {
        let captured_at = interfaces
            .first()
            .map(|item| item.observed_at.clone())
            .unwrap_or_else(captured_at);
        Self {
            captured_at,
            source_revision: SOURCE_REVISION.into(),
            interfaces,
        }
    }
    pub fn iter(&self) -> std::slice::Iter<'_, NetworkInterface> {
        self.interfaces.iter()
    }

    /// Read links from sysfs and addresses with an unprivileged RTM_GETADDR dump.
    /// This is a read-only rtnetlink adapter; no shell command parses networking state.
    pub fn discover() -> Result<Self, Error> {
        #[cfg(target_os = "linux")]
        {
            self::linux::discover()
        }
        #[cfg(not(target_os = "linux"))]
        {
            Err(Error::new(
                "network_unavailable",
                "interface discovery requires Linux",
            ))
        }
    }
}

fn link_state(admin_up: bool, operstate: &str, carrier: Option<bool>, loopback: bool) -> String {
    if !admin_up || carrier == Some(false) {
        return "down".into();
    }
    // Linux reports loopback operstate as "unknown" even while IFF_UP is set.
    if operstate == "up" || loopback {
        return "up".into();
    }
    operstate.into()
}

fn kind_from_name(name: &str) -> String {
    if name == "lo" {
        "loopback".into()
    } else if ["tun", "tap", "wg", "vxlan", "geneve", "gre", "ipip", "sit"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        "tunnel".into()
    } else {
        "other".into()
    }
}

#[cfg(test)]
mod link_state_tests {
    use super::*;

    #[test]
    fn carrier_down_never_reports_up() {
        assert_eq!(link_state(true, "up", Some(false), false), "down");
        assert_eq!(link_state(true, "unknown", Some(false), true), "down");
    }

    #[test]
    fn admin_operstate_and_carrier_are_combined() {
        assert_eq!(link_state(false, "up", Some(true), false), "down");
        assert_eq!(link_state(true, "down", Some(true), false), "down");
        assert_eq!(link_state(true, "up", Some(true), false), "up");
        assert_eq!(link_state(true, "dormant", Some(true), false), "dormant");
        assert_eq!(link_state(true, "up", None, false), "up");
        assert_eq!(link_state(true, "unknown", None, false), "unknown");
        assert_eq!(link_state(true, "unknown", None, true), "up");
        assert_eq!(link_state(true, "unknown", Some(true), true), "up");
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::io;
    use std::net::IpAddr;
    use std::{
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        sync::atomic::{AtomicU32, Ordering},
    };

    static SEQUENCE: AtomicU32 = AtomicU32::new(1);
    const RTM_GETADDR: u16 = 22;
    const RTM_NEWADDR: u16 = 20;
    const NLM_F_REQUEST: u16 = 1;
    const NLM_F_DUMP: u16 = 0x300;
    const NLMSG_DONE: u16 = 3;
    const NLMSG_ERROR: u16 = 2;

    pub(super) fn discover() -> Result<InterfaceInventory, Error> {
        let addresses = address_dump()?;
        let observed_at = captured_at();
        let netns = read_netns_inode();
        let mut interfaces = BTreeMap::new();
        for entry in std::fs::read_dir("/sys/class/net")
            .map_err(|error| Error::new("network_links", error.to_string()))?
        {
            let entry = entry.map_err(|error| Error::new("network_links", error.to_string()))?;
            let path = entry.path();
            if !path.join("ifindex").is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let index = read_number::<u32>(&path.join("ifindex"))?;
            let operstate =
                read_trimmed(&path.join("operstate")).unwrap_or_else(|_| "unknown".into());
            let admin_up = read_trimmed(&path.join("flags"))
                .ok()
                .and_then(|value| u32::from_str_radix(value.trim_start_matches("0x"), 16).ok())
                .is_some_and(|flags| flags & 1 != 0);
            let carrier =
                read_trimmed(&path.join("carrier"))
                    .ok()
                    .and_then(|value| match value.as_str() {
                        "1" => Some(true),
                        "0" => Some(false),
                        _ => None,
                    });
            let state = link_state(admin_up, &operstate, carrier, name == "lo");
            let mac = read_trimmed(&path.join("address"))
                .ok()
                .filter(|value| value != "00:00:00:00:00:00");
            let addresses = addresses.get(&index).cloned().unwrap_or_default();
            let mtu = read_number::<u32>(&path.join("mtu"))?;
            let mut interface =
                NetworkInterface::new(name, index, state, carrier, mac, mtu, addresses);
            interface.kind = detect_kind(&interface.name, &path);
            interface.observed_at = observed_at.clone();
            // Topology evidence is read only from sysfs/procfs; a missing file is
            // unobserved (`None`), never a synthesized value.
            interface.iflink = read_number::<u32>(&path.join("iflink")).ok();
            interface.master = std::fs::read_link(path.join("master"))
                .ok()
                .and_then(|target| {
                    target
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                });
            interface.bridge_members = bridge_members(&path);
            interface.netns = netns.clone();
            interfaces.insert(index, interface);
        }
        Ok(InterfaceInventory::new(interfaces.into_values().collect()))
    }

    /// Bridge ports from sysfs `brif`, sorted by name. Only a bridge device has the
    /// `bridge` directory: a non-bridge returns `None` (not applicable/unobserved),
    /// while a bridge with no ports returns `Some(vec![])` (observed empty).
    fn bridge_members(path: &Path) -> Option<Vec<String>> {
        if !path.join("bridge").is_dir() {
            return None;
        }
        let entries = std::fs::read_dir(path.join("brif")).ok()?;
        let mut members: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        members.sort();
        Some(members)
    }

    /// The nsfs inode of the observer's network namespace: `net:[4026531833]` -> `4026531833`.
    fn read_netns_inode() -> Option<String> {
        let target = std::fs::read_link("/proc/self/ns/net").ok()?;
        let text = target.to_str()?;
        let inode = text.strip_prefix("net:[")?.strip_suffix(']')?;
        (!inode.is_empty() && inode.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| inode.to_owned())
    }

    fn detect_kind(name: &str, path: &Path) -> String {
        if path.join("bridge").is_dir() {
            return "bridge".into();
        }
        let hardware_type = read_trimmed(&path.join("type"))
            .ok()
            .and_then(|value| u32::from_str_radix(value.trim_start_matches("0x"), 16).ok());
        if name == "lo" || hardware_type == Some(772) {
            return "loopback".into();
        }
        if [
            "tun",
            "tap",
            "wg",
            "vxlan",
            "geneve",
            "gre",
            "gretap",
            "ipip",
            "sit",
            "erspan",
            "tailscale",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        {
            return "tunnel".into();
        }
        if path.join("iflink").is_file()
            && read_number::<u32>(&path.join("iflink")).ok()
                != read_number::<u32>(&path.join("ifindex")).ok()
        {
            return "veth".into();
        }
        if hardware_type == Some(1) {
            "ethernet".into()
        } else {
            "other".into()
        }
    }

    fn read_trimmed(path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path).map(|value| value.trim().to_owned())
    }

    fn read_number<T: std::str::FromStr>(path: &Path) -> Result<T, Error> {
        read_trimmed(path)
            .map_err(|error| Error::new("network_links", error.to_string()))?
            .parse()
            .map_err(|_| {
                Error::new(
                    "network_links",
                    format!("invalid integer in {}", path.display()),
                )
            })
    }

    fn address_dump() -> Result<BTreeMap<u32, Vec<InterfaceAddress>>, Error> {
        // SAFETY: socket returns a new descriptor or -1; OwnedFd exclusively closes it.
        let descriptor = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_ROUTE,
            )
        };
        if descriptor < 0 {
            return Err(Error::new(
                "network_addresses",
                format!("netlink socket: {}", std::io::Error::last_os_error()),
            ));
        }
        // SAFETY: descriptor is valid and exclusively owned on this path.
        let socket = unsafe { OwnedFd::from_raw_fd(descriptor) };
        // SAFETY: sockaddr_nl is plain data; zero initialization is valid before field assignment.
        let mut address: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        address.nl_family = libc::AF_NETLINK as _;
        // SAFETY: address points to a live sockaddr_nl for exactly the supplied size.
        if unsafe {
            libc::bind(
                socket.as_raw_fd(),
                &address as *const libc::sockaddr_nl as *const libc::sockaddr,
                std::mem::size_of_val(&address) as _,
            )
        } < 0
        {
            return Err(Error::new(
                "network_addresses",
                format!("netlink bind: {}", std::io::Error::last_os_error()),
            ));
        }
        // SAFETY: sockaddr_nl is plain data; zero initialization is valid before field assignment.
        let mut destination: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        destination.nl_family = libc::AF_NETLINK as _;
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut request = Vec::with_capacity(24);
        request.extend_from_slice(&(24_u32).to_ne_bytes());
        request.extend_from_slice(
            &((RTM_GETADDR as u32) | (((NLM_F_REQUEST | NLM_F_DUMP) as u32) << 16)).to_ne_bytes(),
        );
        request.extend_from_slice(&sequence.to_ne_bytes());
        request.extend_from_slice(&0_u32.to_ne_bytes());
        request.extend_from_slice(&[0; 8]); // ifaddrmsg: AF_UNSPEC and zeroed fields
        // SAFETY: request and destination are live for the sendto call; neither is retained.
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
                "network_addresses",
                format!("netlink send: {}", std::io::Error::last_os_error()),
            ));
        }

        let mut result = BTreeMap::<u32, Vec<InterfaceAddress>>::new();
        let mut buffer = [0_u8; 65_536];
        loop {
            // SAFETY: buffer points to size bytes and the fd is a live netlink socket.
            let size = unsafe {
                libc::recv(
                    socket.as_raw_fd(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    0,
                )
            };
            if size < 0 {
                return Err(Error::new(
                    "network_addresses",
                    format!("netlink receive: {}", std::io::Error::last_os_error()),
                ));
            }
            let size = size as usize;
            let bytes = buffer
                .get(..size)
                .ok_or_else(|| Error::new("network_addresses", "short netlink datagram"))?;
            let mut offset = 0;
            while offset + 16 <= bytes.len() {
                let length =
                    u32::from_ne_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
                if length < 16 || offset + length > bytes.len() {
                    return Err(Error::new("network_addresses", "malformed netlink message"));
                }
                let message_type =
                    u16::from_ne_bytes(bytes[offset + 4..offset + 6].try_into().unwrap());
                if message_type == NLMSG_DONE {
                    return Ok(result);
                }
                if message_type == NLMSG_ERROR {
                    let code =
                        i32::from_ne_bytes(bytes[offset + 16..offset + 20].try_into().unwrap());
                    if code != 0 {
                        return Err(Error::new(
                            "network_addresses",
                            format!("RTM_GETADDR failed: {code}"),
                        ));
                    }
                } else if message_type == RTM_NEWADDR
                    && let Some(address) = decode_address(&bytes[offset..offset + length])
                {
                    result.entry(address.2).or_default().push(address.0);
                }
                offset += (length + 3) & !3;
            }
        }
    }

    /// Decode the public kernel RTM_NEWADDR wire format. `Option` permits foreign
    /// address families and point-to-point records without an IFA_ADDRESS.
    fn decode_address(message: &[u8]) -> Option<(InterfaceAddress, u8, u32)> {
        let payload = message.get(16..)?;
        let header = payload.get(..8)?;
        let family = *header.first()?;
        let prefixlen = *header.get(1)?;
        let scope = *header.get(3)?;
        let index = u32::from_ne_bytes(header[4..8].try_into().ok()?);
        let bytes = decode_attributes(family, payload.get(8..)?)?;
        let address = match family {
            0x02 => {
                let octets: [u8; 4] = bytes.try_into().ok()?;
                IpAddr::V4(octets.into()).to_string()
            }
            0x0a => {
                let octets: [u8; 16] = bytes.try_into().ok()?;
                IpAddr::V6(octets.into()).to_string()
            }
            _ => return None,
        };
        Some((
            InterfaceAddress {
                family: if family == 0x02 {
                    "inet".into()
                } else {
                    "inet6".into()
                },
                address,
                prefixlen,
                scope: scope_name(scope).into(),
            },
            scope,
            index,
        ))
    }

    fn decode_attributes(family: u8, mut bytes: &[u8]) -> Option<&[u8]> {
        let mut address = None;
        let mut local = None;
        while bytes.len() >= 4 {
            let length = u16::from_ne_bytes(bytes[..2].try_into().ok()?) as usize;
            if length < 4 {
                return None;
            }
            let value = bytes.get(4..length)?;
            match u16::from_ne_bytes(bytes[2..4].try_into().ok()?) {
                1 => address = Some(value), // IFA_ADDRESS
                2 => local = Some(value),   // IFA_LOCAL
                _ => {}
            }
            bytes = bytes.get((length + 3) & !3..)?;
        }
        // On IPv4 point-to-point links IFA_ADDRESS can identify the peer.
        if family == libc::AF_INET as u8 {
            local.or(address)
        } else {
            address.or(local)
        }
    }

    fn scope_name(scope: u8) -> &'static str {
        match scope {
            0x00 => "universe",
            0xfd => "link",
            0xfe => "host",
            _ => "unknown",
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn decodes_ipv4_rtm_newaddr() {
            let mut payload = vec![2, 24, 0, 0xfe];
            payload.extend_from_slice(&7_u32.to_ne_bytes());
            payload.extend_from_slice(&8_u16.to_ne_bytes());
            payload.extend_from_slice(&1_u16.to_ne_bytes());
            payload.extend_from_slice(&[127, 0, 0, 1]);
            let mut message = vec![0; 16];
            message.extend(payload);
            let (address, scope, index) = decode_address(&message).unwrap();
            assert_eq!(address.address, "127.0.0.1");
            assert_eq!(address.prefixlen, 24);
            assert_eq!(scope, 0xfe);
            assert_eq!(index, 7);
        }

        #[test]
        fn prefers_ppp_local_ipv4_and_preserves_ipv6_address_in_either_order() {
            for (family, size, expected) in [(2, 4, "192.0.2.2"), (10, 16, "::1")] {
                for order in [[1_u16, 2], [2, 1]] {
                    let mut message = vec![0; 16];
                    message.extend([family, size * 8, 0, 0]);
                    message.extend(7_u32.to_ne_bytes());
                    for kind in order {
                        message.extend(u16::from(size + 4).to_ne_bytes());
                        message.extend(kind.to_ne_bytes());
                        if size == 4 {
                            message.extend([192, 0, 2, kind as u8]);
                        } else {
                            message.extend(u128::from(kind).to_be_bytes());
                        }
                    }
                    assert_eq!(decode_address(&message).unwrap().0.address, expected);
                }
            }
        }

        #[test]
        fn rejects_truncated_netlink_attributes() {
            assert!(decode_attributes(2, &[8, 0, 1, 0, 127]).is_none());
        }

        #[test]
        fn topology_helpers_never_invent_values() {
            // A missing sysfs path is unobserved, not an empty bridge.
            assert_eq!(bridge_members(Path::new("/nonexistent/loimi-net")), None);
            let dir = tempfile::tempdir().unwrap();
            // No `bridge` directory: not a bridge -> None (not "no members").
            assert_eq!(bridge_members(dir.path()), None);
            // A bridge with a `brif` directory and no entries is observed empty.
            std::fs::create_dir(dir.path().join("bridge")).unwrap();
            std::fs::create_dir(dir.path().join("brif")).unwrap();
            assert_eq!(bridge_members(dir.path()), Some(vec![]));
            // A bridge with members lists them sorted.
            std::fs::write(dir.path().join("brif/eth1"), "").unwrap();
            std::fs::write(dir.path().join("brif/eth0"), "").unwrap();
            assert_eq!(
                bridge_members(dir.path()),
                Some(vec!["eth0".to_string(), "eth1".to_string()])
            );
        }
    }
}
