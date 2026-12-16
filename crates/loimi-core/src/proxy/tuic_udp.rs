//! TUIC v5 native UDP. Each connection owns a single association (ID 1).
use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    sync::atomic::{AtomicU16, Ordering},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const PREFIX: [u8; 4] = [5, 2, 0, 1];
const MAX_PENDING: usize = 8;
const MAX_BYTES: usize = u16::MAX as usize;
const TTL: Duration = Duration::from_secs(5);

pub struct Datagrams {
    conn: quinn::Connection,
    address: Vec<u8>,
    sequence: AtomicU16,
    pending: Mutex<Assembly>,
    _heartbeat: super::tuic::Heartbeat,
}

fn address(target: SocketAddr) -> Vec<u8> {
    let mut addr = Vec::with_capacity(19);
    match target.ip() {
        IpAddr::V4(ip) => {
            addr.push(1);
            addr.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            addr.push(2);
            addr.extend(ip.octets());
        }
    }
    addr.extend(target.port().to_be_bytes());
    addr
}

pub(super) fn new(conn: quinn::Connection, target: SocketAddr) -> Datagrams {
    let heartbeat = super::tuic::Heartbeat::start(conn.clone());
    Datagrams {
        conn,
        address: address(target),
        sequence: AtomicU16::new(0),
        pending: Mutex::default(),
        _heartbeat: heartbeat,
    }
}

fn packets(
    addr: &[u8],
    data: &[u8],
    id: u16,
    mtu: usize,
) -> io::Result<impl Iterator<Item = Vec<u8>>> {
    let chunk = mtu.saturating_sub(10 + addr.len());
    if chunk == 0 || data.len() > MAX_BYTES {
        return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
    }
    let total = u8::try_from(data.len().div_ceil(chunk).max(1))
        .map_err(|_| io::Error::from_raw_os_error(libc::EMSGSIZE))?;
    Ok((0..total).map(move |index| {
        let start = usize::from(index) * chunk;
        let body = &data[start..data.len().min(start + chunk)];
        let source = if index == 0 { addr } else { &[255] };
        let mut packet = Vec::with_capacity(10 + source.len() + body.len());
        packet.extend(PREFIX);
        packet.extend(id.to_be_bytes());
        packet.extend([total, index]);
        packet.extend((body.len() as u16).to_be_bytes());
        packet.extend(source);
        packet.extend(body);
        packet
    }))
}

impl Datagrams {
    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        let mtu = self
            .conn
            .max_datagram_size()
            .ok_or(io::ErrorKind::Unsupported)?;
        let id = self.sequence.fetch_add(1, Ordering::Relaxed);
        for packet in packets(&self.address, data, id, mtu)? {
            self.conn
                .send_datagram_wait(packet.into())
                .await
                .map_err(super::transport::quic_send_error)?;
        }
        Ok(data.len())
    }
    pub(super) async fn recv(&self, out: &mut [u8]) -> io::Result<usize> {
        let mut pending = self.pending.lock().await;
        loop {
            let packet = self.conn.read_datagram().await.map_err(io::Error::other)?;
            if let Some(size) = pending.push(&packet, &self.address, out, Instant::now()) {
                if size > out.len() {
                    return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
                }
                return Ok(size);
            }
        }
    }
}

#[derive(Default)]
struct Assembly(HashMap<u16, Partial>);
struct Partial {
    started: Instant,
    parts: Vec<Option<Vec<u8>>>,
    size: usize,
    count: usize,
}

impl Assembly {
    fn push(&mut self, packet: &[u8], addr: &[u8], out: &mut [u8], now: Instant) -> Option<usize> {
        if packet.len() < 11 || !packet.starts_with(&PREFIX) {
            return None;
        }
        let id = u16::from_be_bytes([packet[4], packet[5]]);
        let total = usize::from(packet[6]);
        let index = usize::from(packet[7]);
        let size = usize::from(u16::from_be_bytes([packet[8], packet[9]]));
        let source = if index == 0 { addr } else { &[255] };
        let body = packet[10..].strip_prefix(source)?;
        if index >= total || size != body.len() {
            return None;
        }
        self.0.retain(|_, p| now.duration_since(p.started) < TTL);
        if total == 1 {
            self.0.remove(&id);
            if let Some(dst) = out.get_mut(..size) {
                dst.copy_from_slice(body);
            }
            return Some(size);
        }
        if self.0.len() >= MAX_PENDING && !self.0.contains_key(&id) {
            return None;
        }
        let p = self.0.entry(id).or_insert_with(|| Partial {
            started: now,
            parts: vec![None; total],
            size: 0,
            count: 0,
        });
        if p.parts.len() != total || p.size + size > MAX_BYTES {
            self.0.remove(&id);
            return None;
        }
        if p.parts[index].is_some() {
            return None;
        }
        p.parts[index] = Some(body.to_vec());
        p.count += 1;
        p.size += size;
        if p.count < total {
            return None;
        }
        let completed = self.0.remove(&id)?;
        if completed.size <= out.len() {
            let mut n = 0;
            for part in completed.parts.into_iter().flatten() {
                out[n..n + part.len()].copy_from_slice(&part);
                n += part.len();
            }
        }
        Some(completed.size)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_and_reordering() {
        let addr = address("192.0.2.1:443".parse().unwrap());
        let parts: Vec<_> = packets(&addr, b"abcdefg", 0x1234, 20).unwrap().collect();
        assert_eq!(
            parts[0],
            b"\x05\x02\0\x01\x12\x34\x03\0\0\x03\x01\xc0\0\x02\x01\x01\xbbabc"
        );
        assert_eq!(parts[2], b"\x05\x02\0\x01\x12\x34\x03\x02\0\x01\xffg");
        let mut a = Assembly::default();
        let mut out = [0; 7];
        let now = Instant::now();
        for i in [2, 2, 0] {
            assert_eq!(a.push(&parts[i], &addr, &mut out, now), None);
        }
        assert_eq!(a.push(&parts[1], &addr, &mut out, now), Some(7));
        assert_eq!(&out, b"abcdefg");
    }
    #[test]
    fn invalid_source_association_and_size() {
        let addr = address("[2001:db8::1]:443".parse().unwrap());
        let frame = packets(&addr, b"abc", 1, 1280).unwrap().next().unwrap();
        let mut a = Assembly::default();
        let mut out = [0; 2];
        let now = Instant::now();
        for i in [0, 1, 3, 7, 9, 10, 11, 28] {
            let mut bad = frame.clone();
            bad[i] ^= 1;
            assert_eq!(a.push(&bad, &addr, &mut out, now), None);
        }
        assert_eq!(a.push(&frame, &addr, &mut out, now), Some(3));
        assert_eq!(out, [0; 2]);
    }
    #[test]
    fn pending_limit_and_expiry() {
        let addr = address("192.0.2.1:443".parse().unwrap());
        let mut a = Assembly::default();
        let mut out = [0; 2];
        let now = Instant::now();
        for id in 0..=MAX_PENDING {
            let f = packets(&addr, b"ab", id as u16, 18)
                .unwrap()
                .next()
                .unwrap();
            assert_eq!(a.push(&f, &addr, &mut out, now), None);
        }
        assert_eq!(a.0.len(), MAX_PENDING);
        let mut parts = packets(&addr, b"ab", 0, 18).unwrap();
        let first = parts.next().unwrap();
        let last = parts.next().unwrap();
        assert_eq!(a.push(&last, &addr, &mut out, now + TTL), None);
        assert_eq!(a.0.len(), 1);
        assert_eq!(a.push(&first, &addr, &mut out, now + TTL), Some(2));
        let mut short = [7];
        let mut fragments = packets(&addr, b"ab", 42, 18).unwrap();
        assert_eq!(
            a.push(&fragments.next().unwrap(), &addr, &mut short, now + TTL),
            None
        );
        assert_eq!(
            a.push(&fragments.next().unwrap(), &addr, &mut short, now + TTL),
            Some(2)
        );
        assert_eq!(short, [7]);
        assert!(!a.0.contains_key(&42));
        assert_eq!(packets(&addr, &[0; 255], 0, 18).unwrap().count(), 255);
        for (len, mtu) in [(1, 17), (256, 18), (65536, 1280)] {
            let error = packets(&addr, &vec![0; len], 0, mtu).err().unwrap();
            assert_eq!(error.raw_os_error(), Some(libc::EMSGSIZE));
        }
    }
}
