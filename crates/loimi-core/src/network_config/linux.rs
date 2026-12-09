use super::{InterfaceObservation, Ipv4Address};
use crate::{Error, InterfaceInventory};
use std::{
    io,
    net::Ipv4Addr,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    sync::atomic::{AtomicU32, Ordering},
};

const RTM_NEWADDR: u16 = 20;
const RTM_DELADDR: u16 = 21;
const RTM_SETLINK: u16 = 19;
const NLM_F_REQUEST: u16 = 1;
const NLM_F_ACK: u16 = 4;
const NLM_F_CREATE: u16 = 0x400;
const NLM_F_REPLACE: u16 = 0x100;
const NLMSG_ERROR: u16 = 2;
static SEQUENCE: AtomicU32 = AtomicU32::new(1);

pub(super) fn observe(id: &str) -> Result<InterfaceObservation, Error> {
    let name = id.strip_prefix("if-").unwrap_or(id);
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(
            Error::new("network_observe", "invalid interface id").with_kind("interface_not_found")
        );
    }
    let inventory = InterfaceInventory::discover()?;
    let interface = inventory
        .iter()
        .find(|item| item.id == id || item.name == name)
        .ok_or_else(|| {
            Error::new("network_observe", format!("interface {id} not found"))
                .with_kind("interface_not_found")
        })?;
    let flags = std::fs::read_to_string(Path::new("/sys/class/net").join(name).join("flags"))
        .map_err(|error| Error::new("network_observe", format!("interface flags: {error}")))?;
    let flags = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).map_err(|_| {
        Error::new("network_observe", "invalid interface flags").with_kind("invalid_request")
    })?;
    let addresses = interface
        .addresses
        .iter()
        .filter(|item| item.family == "inet")
        .filter_map(|item| Ipv4Address::parse(&format!("{}/{}", item.address, item.prefixlen)).ok())
        .collect();
    Ok(InterfaceObservation {
        id: interface.id.clone(),
        name: interface.name.clone(),
        index: interface.index,
        admin_up: flags & 1 != 0,
        addresses,
    })
}

pub(super) fn set_admin(ifindex: u32, up: bool) -> Result<(), Error> {
    if ifindex == 0 {
        return Err(invalid("ifindex must not be zero"));
    }
    let mut payload = Vec::with_capacity(16);
    payload.extend_from_slice(&[0, 0]);
    payload.extend_from_slice(&0_u16.to_ne_bytes());
    payload.extend_from_slice(&(ifindex as i32).to_ne_bytes());
    payload.extend_from_slice(&(if up { 1_u32 } else { 0 }).to_ne_bytes());
    payload.extend_from_slice(&1_u32.to_ne_bytes()); // ifi_change = IFF_UP only
    exchange(
        RTM_SETLINK,
        NLM_F_REQUEST | NLM_F_ACK,
        payload,
        "network_link",
    )
}

pub(super) fn ensure_address(ifindex: u32, address: &Ipv4Address) -> Result<(), Error> {
    address.validate()?;
    let octets = address
        .address
        .parse::<Ipv4Addr>()
        .map_err(|_| invalid("invalid IPv4 address"))?
        .octets();
    let payload = address_payload(ifindex, address.prefixlen, &octets);
    exchange(
        RTM_NEWADDR,
        NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE,
        payload,
        "network_address",
    )
}

pub(super) fn remove_address(ifindex: u32, address: &Ipv4Address) -> Result<(), Error> {
    address.validate()?;
    let octets = address
        .address
        .parse::<Ipv4Addr>()
        .map_err(|_| invalid("invalid IPv4 address"))?
        .octets();
    let payload = address_payload(ifindex, address.prefixlen, &octets);
    match exchange(
        RTM_DELADDR,
        NLM_F_REQUEST | NLM_F_ACK,
        payload,
        "network_address",
    ) {
        Err(error) if error.kind() == Some("address_not_found") => Ok(()),
        result => result,
    }
}

fn address_payload(ifindex: u32, prefixlen: u8, octets: &[u8; 4]) -> Vec<u8> {
    let mut payload = vec![2, prefixlen, 0, 0];
    payload.extend_from_slice(&ifindex.to_ne_bytes());
    for (kind, value) in [(1_u16, octets.as_slice()), (2_u16, octets.as_slice())] {
        payload.extend_from_slice(&8_u16.to_ne_bytes());
        payload.extend_from_slice(&kind.to_ne_bytes());
        payload.extend_from_slice(value);
    }
    payload
}

fn invalid(message: &str) -> Error {
    Error::new("network_config", message).with_kind("invalid_input")
}

struct Netlink {
    socket: OwnedFd,
    destination: libc::sockaddr_nl,
}

impl Netlink {
    fn new(stage: &'static str) -> Result<Self, Error> {
        // SAFETY: socket returns a new descriptor or -1.
        let descriptor = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_ROUTE,
            )
        };
        if descriptor < 0 {
            return Err(Error::new(
                stage,
                format!("netlink socket: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: descriptor is valid and exclusively owned.
        let socket = unsafe { OwnedFd::from_raw_fd(descriptor) };
        // SAFETY: sockaddr_nl is plain data and zero initialization is valid.
        let mut local: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        local.nl_family = libc::AF_NETLINK as _;
        // SAFETY: local remains live for the call.
        if unsafe {
            libc::bind(
                socket.as_raw_fd(),
                &local as *const _ as *const _,
                std::mem::size_of_val(&local) as _,
            )
        } < 0
        {
            return Err(Error::new(
                stage,
                format!("netlink bind: {}", io::Error::last_os_error()),
            ));
        }
        let timeout = libc::timeval {
            tv_sec: 5,
            tv_usec: 0,
        };
        // SAFETY: timeout is valid for SO_RCVTIMEO and the fd is live.
        if unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                &timeout as *const _ as *const _,
                std::mem::size_of_val(&timeout) as _,
            )
        } < 0
        {
            return Err(Error::new(
                stage,
                format!("netlink timeout: {}", io::Error::last_os_error()),
            ));
        }
        // SAFETY: sockaddr_nl is plain data and zero initialization is valid.
        let mut destination: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        destination.nl_family = libc::AF_NETLINK as _;
        Ok(Self {
            socket,
            destination,
        })
    }

    fn exchange(
        &self,
        message_type: u16,
        flags: u16,
        payload: Vec<u8>,
        stage: &'static str,
    ) -> Result<(), Error> {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let length = 16 + payload.len();
        let mut request = Vec::with_capacity((length + 3) & !3);
        request.extend_from_slice(&(length as u32).to_ne_bytes());
        request.extend_from_slice(&((message_type as u32) | ((flags as u32) << 16)).to_ne_bytes());
        request.extend_from_slice(&sequence.to_ne_bytes());
        request.extend_from_slice(&0_u32.to_ne_bytes());
        request.extend_from_slice(&payload);
        request.resize((length + 3) & !3, 0);
        // SAFETY: request/destination are live and not retained.
        if unsafe {
            libc::sendto(
                self.socket.as_raw_fd(),
                request.as_ptr().cast(),
                request.len(),
                0,
                &self.destination as *const _ as *const _,
                std::mem::size_of_val(&self.destination) as _,
            )
        } < 0
        {
            return Err(Error::new(
                stage,
                format!("netlink send: {}", io::Error::last_os_error()),
            ));
        }
        let mut buffer = [0_u8; 65_536];
        loop {
            // SAFETY: buffer has `size` writable bytes and the fd is live.
            let size = unsafe {
                libc::recv(
                    self.socket.as_raw_fd(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    0,
                )
            };
            if size < 0 {
                return Err(receive_error(stage, io::Error::last_os_error()));
            }
            let bytes = &buffer[..size as usize];
            let mut offset = 0;
            while offset + 16 <= bytes.len() {
                let length =
                    u32::from_ne_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
                if length < 16 || offset + length > bytes.len() {
                    return Err(Error::new(stage, "malformed netlink message"));
                }
                let seq = u32::from_ne_bytes(bytes[offset + 8..offset + 12].try_into().unwrap());
                if seq == sequence {
                    let kind =
                        u16::from_ne_bytes(bytes[offset + 4..offset + 6].try_into().unwrap());
                    if kind == NLMSG_ERROR {
                        let code =
                            i32::from_ne_bytes(bytes[offset + 16..offset + 20].try_into().unwrap());
                        if code == 0 {
                            return Ok(());
                        }
                        return Err(classify(stage, -code));
                    }
                }
                offset += (length + 3) & !3;
            }
        }
    }
}

fn exchange(
    message_type: u16,
    flags: u16,
    payload: Vec<u8>,
    stage: &'static str,
) -> Result<(), Error> {
    Netlink::new(stage)?.exchange(message_type, flags, payload, stage)
}

fn receive_error(stage: &'static str, error: io::Error) -> Error {
    Error::new(
        stage,
        format!("netlink ACK receive failed; mutation outcome is unknown: {error}"),
    )
    .with_kind("ack_unknown")
}

fn classify(stage: &'static str, errno: i32) -> Error {
    let (kind, message) = match errno {
        1 | 13 => ("permission_denied", "CAP_NET_ADMIN is required"),
        19 => ("interface_not_found", "interface no longer exists"),
        22 => ("invalid_request", "kernel rejected the network request"),
        17 => ("already_exists", "network object already exists"),
        95 => (
            "unsupported",
            "kernel does not support this netlink operation",
        ),
        99 => ("address_not_found", "address does not exist"),
        _ => ("kernel_error", "kernel network operation failed"),
    };
    Error::new(stage, format!("{message} (errno {errno})")).with_kind(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ack_receive_timeout_and_io_errors_are_unknown() {
        for error in [
            io::Error::from_raw_os_error(libc::EAGAIN),
            io::Error::from_raw_os_error(libc::ECONNRESET),
        ] {
            let mapped = receive_error("network_address", error);
            assert_eq!(mapped.kind(), Some("ack_unknown"));
            assert!(mapped.message().contains("outcome is unknown"));
        }
    }
}
