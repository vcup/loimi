//! Before configuration, strict reverse path checks can discard replies when another WAN owns the default.
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};
use tokio::io::unix::AsyncFd;

fn sum(bytes: &[u8]) -> u32 {
    bytes
        .chunks(2)
        .map(|w| u16::from_be_bytes([w[0], w.get(1).copied().unwrap_or(0)]) as u32)
        .sum()
}
fn checksum(mut s: u32) -> u16 {
    while s > 65535 {
        s = (s & 65535) + (s >> 16);
    }
    !(s as u16)
}
fn udp_checksum(ip: &[u8], udp: &[u8]) -> u16 {
    checksum(sum(&ip[12..20]) + 17 + udp.len() as u32 + sum(udp))
}

fn broadcast(payload: &[u8]) -> Vec<u8> {
    let mut b = vec![0; 28];
    b.extend(payload);
    let len = b.len() as u16;
    b[0] = 0x45;
    b[2..4].copy_from_slice(&len.to_be_bytes());
    b[8] = 64;
    b[9] = 17;
    // DHCP rebinding broadcasts from the address still in use (BOOTP ciaddr).
    b[12..16].copy_from_slice(&payload[12..16]);
    b[16..20].fill(255);
    let ip = checksum(sum(&b[..20]));
    b[10..12].copy_from_slice(&ip.to_be_bytes());
    b[20..24].copy_from_slice(&[0, 68, 0, 67]);
    b[24..26].copy_from_slice(&(len - 20).to_be_bytes());
    let c = udp_checksum(&b, &b[20..]);
    b[26..28].copy_from_slice(&if c == 0 { 65535 } else { c }.to_be_bytes());
    b
}

fn payload(b: &[u8], partial: bool) -> Option<&[u8]> {
    if b.len() < 28 || b[0] >> 4 != 4 || b[9] != 17 || b[6] & 0xbf != 0 || b[7] != 0 {
        return None;
    }
    let h = usize::from(b[0] & 15) * 4;
    let len = u16::from_be_bytes([b[2], b[3]]) as usize;
    if h < 20 || len < h + 8 || len > b.len() {
        return None;
    }
    let udp = &b[h..len];
    if udp[..4] != [0, 67, 0, 68]
        || u16::from_be_bytes([udp[4], udp[5]]) as usize != udp.len()
        || checksum(sum(&b[..h])) != 0
        || if partial {
            // veth can deliver CHECKSUM_PARTIAL with only the pseudo-header seed.
            u16::from_be_bytes([udp[6], udp[7]])
                != !checksum(sum(&b[12..20]) + 17 + udp.len() as u32)
        } else {
            udp[6..8] != [0, 0] && udp_checksum(b, udp) != 0
        }
    {
        return None;
    }
    Some(&udp[8..])
}

pub(super) async fn exchange(
    index: u32,
    request: &[u8],
    mac: [u8; 6],
    id: [u8; 4],
    req: super::Request,
    expected: Option<std::net::Ipv4Addr>,
) -> io::Result<super::Reply> {
    // Protocol zero prevents receiving from other devices before bind.
    // SAFETY: fd ownership transfers once, and all syscall buffers are live.
    let fd = unsafe {
        let raw = libc::socket(
            libc::AF_PACKET,
            libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        );
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(raw);
        let mut addr: libc::sockaddr_ll = std::mem::zeroed();
        addr.sll_family = libc::AF_PACKET as _;
        addr.sll_ifindex = index as _;
        addr.sll_protocol = (libc::ETH_P_IP as u16).to_be();
        let size = size_of_val(&addr) as _;
        // Classic socket filter: UDP, X = IPv4 header length, ports 67 -> 68, matching transaction.
        let op = |code, k, jf| libc::sock_filter { code, k, jt: 0, jf };
        let mut code = [
            op(0x30, 9, 0),
            op(0x15, 17, 6),
            op(0xb1, 0, 0),
            op(0x40, 0, 0),
            op(0x15, 67 << 16 | 68, 3),
            op(0x40, 12, 0),
            op(0x15, u32::from_be_bytes(id), 1),
            op(6, 4164, 0),
            op(6, 0, 0),
        ];
        let prog = libc::sock_fprog {
            len: code.len() as _,
            filter: code.as_mut_ptr(),
        };
        let on = 1i32;
        if libc::setsockopt(
            raw,
            libc::SOL_PACKET,
            libc::PACKET_AUXDATA,
            (&raw const on).cast(),
            4,
        ) != 0
            || libc::setsockopt(
                raw,
                libc::SOL_SOCKET,
                libc::SO_ATTACH_FILTER,
                (&raw const prog).cast(),
                size_of_val(&prog) as _,
            ) != 0
            || libc::bind(raw, (&raw const addr).cast(), size) != 0
        {
            return Err(io::Error::last_os_error());
        }
        addr.sll_halen = 6;
        addr.sll_addr[..6].fill(255);
        let b = broadcast(request);
        if libc::sendto(
            raw,
            b.as_ptr().cast(),
            b.len(),
            0,
            (&raw const addr).cast(),
            size,
        ) < 0
        {
            return Err(io::Error::last_os_error());
        }
        fd
    };
    // SAFETY: exclusively owned nonblocking socket remains open until deregistration.
    let socket = unsafe { AsyncFd::register(fd)? };
    let mut buf = [0; 4164];
    loop {
        let (n, partial) = socket
            .async_io(tokio::io::Interest::READABLE, |fd| {
                // SAFETY: msg references live writable buffers. Only read a full, aligned kernel control record.
                unsafe {
                    let mut iov = libc::iovec {
                        iov_base: buf.as_mut_ptr().cast(),
                        iov_len: buf.len(),
                    };
                    let mut control = [0usize; 16];
                    let mut msg: libc::msghdr = std::mem::zeroed();
                    msg.msg_iov = &mut iov;
                    msg.msg_iovlen = 1;
                    msg.msg_control = control.as_mut_ptr().cast();
                    msg.msg_controllen = size_of_val(&control) as _;
                    let n = libc::recvmsg(fd.as_raw_fd(), &mut msg, 0);
                    if n < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let c = libc::CMSG_FIRSTHDR(&msg);
                    let partial = !c.is_null()
                        && (*c).cmsg_level == libc::SOL_PACKET
                        && (*c).cmsg_type == libc::PACKET_AUXDATA
                        && (*c).cmsg_len as usize
                            >= libc::CMSG_LEN(size_of::<libc::tpacket_auxdata>() as _) as usize
                        && (*libc::CMSG_DATA(c).cast::<libc::tpacket_auxdata>()).tp_status
                            & libc::TP_STATUS_CSUMNOTREADY
                            != 0;
                    Ok((n as usize, partial))
                }
            })
            .await?;
        if let Some(data) = payload(&buf[..n], partial)
            && let Some(reply) = super::wire::parse(data, mac, id, req, expected)
        {
            return Ok(reply);
        }
        tokio::task::yield_now().await;
    }
}
#[test]
fn broadcast_and_reply_validation() {
    let mut request = [0; 17];
    request[16] = 1;
    let mut b = broadcast(&request);
    assert_eq!(b[12..20], [0, 0, 0, 0, 255, 255, 255, 255]);
    assert_eq!(b[20..24], [0, 68, 0, 67]);
    b.swap(21, 23); // Swapping ports preserves the checksum.
    assert_eq!(payload(&b, false), Some(request.as_slice()));
    let mut rebind = request;
    rebind[12..16].copy_from_slice(&[192, 0, 2, 2]);
    assert_eq!(
        broadcast(&rebind)[12..20],
        [192, 0, 2, 2, 255, 255, 255, 255]
    );
    for n in 0..b.len() {
        assert!(payload(&b[..n], false).is_none());
    }
    for i in [10, 20, 23, 25, 26, 30] {
        let mut bad = b.clone();
        bad[i] ^= 1;
        assert!(payload(&bad, false).is_none());
    }
    b[26..28].fill(0);
    assert!(payload(&b, false).is_some());
    for (i, v) in [
        (0, 0x65),
        (0, 0x44),
        (3, 27),
        (6, 32),
        (7, 1),
        (9, 6),
        (21, 68),
        (23, 67),
        (25, 8),
    ] {
        let mut bad = b.clone();
        bad[i] = v;
        bad[10..12].fill(0);
        let c = checksum(sum(&bad[..20]));
        bad[10..12].copy_from_slice(&c.to_be_bytes());
        assert!(payload(&bad, false).is_none());
    }
}
