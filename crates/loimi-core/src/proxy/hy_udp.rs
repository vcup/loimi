//! Hysteria 2 UDP. One session per dedicated QUIC connection.
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    sync::atomic::{AtomicU16, Ordering},
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const PREFIX: [u8; 4] = 1u32.to_be_bytes();
const MAX_PENDING: usize = 8;
const MAX_BYTES: usize = u16::MAX as usize;
const TTL: Duration = Duration::from_secs(5);

pub struct Datagrams {
    conn: quinn::Connection,
    address: Vec<u8>,
    sequence: AtomicU16,
    pending: Mutex<Assembly>,
}

pub(super) fn new(conn: quinn::Connection, target: SocketAddr) -> Datagrams {
    Datagrams {
        conn,
        address: target.to_string().into_bytes(),
        sequence: AtomicU16::new(1),
        pending: Mutex::default(),
    }
}
fn packets(
    addr: &[u8],
    data: &[u8],
    id: u16,
    mtu: usize,
) -> io::Result<impl Iterator<Item = Vec<u8>>> {
    let chunk = mtu.saturating_sub(9 + addr.len());
    if chunk == 0 || data.len() > MAX_BYTES {
        return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
    }
    let total = u8::try_from(data.len().div_ceil(chunk).max(1))
        .map_err(|_| io::Error::from_raw_os_error(libc::EMSGSIZE))?;
    Ok((0..total).map(move |index| {
        let start = usize::from(index) * chunk;
        let body = &data[start..data.len().min(start + chunk)];

        // Numeric SocketAddr text always fits the one-byte QUIC varint range.
        let mut packet = Vec::with_capacity(9 + addr.len() + body.len());
        packet.extend(PREFIX);
        packet.extend(id.to_be_bytes());
        packet.extend([index, total, addr.len() as u8]);
        packet.extend(addr);
        packet.extend(body);
        packet
    }))
}

fn payload<'a>(packet: &'a [u8], addr: &[u8]) -> Option<&'a [u8]> {
    let width = 1usize << (packet.first()? >> 6);
    let mut len = usize::from(packet[0] & 63);
    for b in packet.get(1..width)? {
        len = len.checked_mul(256)?.checked_add(usize::from(*b))?;
    }
    if len != addr.len() {
        return None;
    }
    packet[width..].strip_prefix(addr)
}
impl Drop for Datagrams {
    fn drop(&mut self) {
        // The HTTP/3 driver also holds a handle to this dedicated connection.
        self.conn.close(0u32.into(), b"");
    }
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
        if packet.len() < 9 || !packet.starts_with(&PREFIX) {
            return None;
        }
        let total = usize::from(packet[7]);
        let body = payload(&packet[8..], addr)?;
        let size = body.len();
        if size > MAX_BYTES {
            return None;
        }
        self.0.retain(|_, p| now.duration_since(p.started) < TTL);
        // Hysteria 2 UDP: Packet ID and Fragment ID are irrelevant for
        // an unfragmented packet, even if an assembly uses the same ID.
        if total == 1 {
            if let Some(dst) = out.get_mut(..size) {
                dst.copy_from_slice(body);
            }
            return Some(size);
        }
        let index = usize::from(packet[6]);
        if index >= total {
            return None;
        }
        let id = u16::from_be_bytes([packet[4], packet[5]]);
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
        if let Some(previous) = &p.parts[index] {
            if previous != body {
                self.0.remove(&id);
            }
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
    const A: &[u8] = b"192.0.2.1:53";
    #[test]
    fn single_datagrams_ignore_both_ids() {
        let mut a = Assembly::default();
        let mut out = [0; 3];
        let now = Instant::now();
        let mut single = packets(A, b"xyz", 7, 64).unwrap().next().unwrap();
        single[6] = 255;
        assert_eq!(a.push(&single, A, &mut out, now), Some(3));
        assert_eq!(&out, b"xyz");
        single[7] = 0;
        assert_eq!(a.push(&single, A, &mut out, now), None);
    }
    #[test]
    fn single_datagram_does_not_discard_pending_fragments() {
        let mut a = Assembly::default();
        let mut out = [0; 3];
        let now = Instant::now();
        let frames: Vec<_> = packets(A, b"abc", 7, 23).unwrap().collect();
        let single = packets(A, b"xyz", 7, 64).unwrap().next().unwrap();
        assert_eq!(a.push(&frames[0], A, &mut out, now), None);
        assert_eq!(a.push(&single, A, &mut out, now), Some(3));
        assert_eq!(&out, b"xyz");
        assert_eq!(a.push(&frames[1], A, &mut out, now), Some(3));
        assert_eq!(&out, b"abc");
    }
    #[test]
    fn wire_source_and_reordering() {
        let frames: Vec<_> = packets(A, b"abc", 0x1234, 23).unwrap().collect();
        assert_eq!(frames[0], b"\0\0\0\x01\x12\x34\0\x02\x0c192.0.2.1:53ab");
        let mut a = Assembly::default();
        let mut out = [0; 3];
        let now = Instant::now();
        for i in [3, 6, 8, 20] {
            let mut bad = frames[1].clone();
            bad[i] ^= 2;
            assert_eq!(a.push(&bad, A, &mut out, now), None);
        }
        for i in [1, 1] {
            assert_eq!(a.push(&frames[i], A, &mut out, now), None);
        }
        assert_eq!(a.push(&frames[0], A, &mut out, now), Some(3));
        assert_eq!(&out, b"abc");
    }
    #[test]
    fn limits_and_expiry() {
        let mut a = Assembly::default();
        let mut out = [0; 2];
        let now = Instant::now();
        for id in 0..=MAX_PENDING {
            let f = packets(A, b"ab", id as u16, 22).unwrap().next().unwrap();
            assert_eq!(a.push(&f, A, &mut out, now), None);
        }
        assert_eq!(a.0.len(), MAX_PENDING);
        let mut parts = packets(A, b"ab", 0, 22).unwrap();
        let first = parts.next().unwrap();
        let last = parts.next().unwrap();
        assert_eq!(a.push(&last, A, &mut out, now + TTL), None);
        assert_eq!(a.0.len(), 1);
        assert_eq!(a.push(&first, A, &mut out, now + TTL), Some(2));
        let mut short = [7];
        let mut fragments = packets(A, b"ab", 42, 22).unwrap();
        assert_eq!(
            a.push(&fragments.next().unwrap(), A, &mut short, now + TTL),
            None
        );
        assert_eq!(
            a.push(&fragments.next().unwrap(), A, &mut short, now + TTL),
            Some(2)
        );
        assert_eq!(short, [7]);
        assert!(!a.0.contains_key(&42));
        assert_eq!(packets(A, &[0; 255], 0, 22).unwrap().count(), 255);
        for (len, mtu) in [(1, 21), (256, 22), (65536, 1280)] {
            let error = packets(A, &vec![0; len], 0, mtu).err().unwrap();
            assert_eq!(error.raw_os_error(), Some(libc::EMSGSIZE));
        }
    }
    #[test]
    fn conflicting_fragments_and_long_varints() {
        let mut a = Assembly::default();
        let mut out = [0; 2];
        let now = Instant::now();
        for body in [b"ab", b"cb"] {
            let first = packets(A, body, 7, 22).unwrap().next().unwrap();
            assert_eq!(a.push(&first, A, &mut out, now), None);
        }
        assert!(a.0.is_empty());
        assert_eq!(
            payload(b"\x40\x08[::1]:53ok", b"[::1]:53"),
            Some(b"ok".as_slice())
        );
        assert_eq!(payload(b"\xc0", A), None);
    }
}
