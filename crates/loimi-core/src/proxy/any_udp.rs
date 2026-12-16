//! AnyTLS UoT v2 with a source address on every reply.
use super::transport::Tunnel;
use std::{
    io,
    net::{IpAddr, SocketAddr},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf},
    sync::Mutex,
};

type Stream = Box<dyn Tunnel>;

fn address(target: SocketAddr, socks: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(19);
    match target.ip() {
        IpAddr::V4(ip) => {
            bytes.push(u8::from(socks));
            bytes.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            bytes.push(if socks { 4 } else { 1 });
            bytes.extend(ip.octets());
        }
    }
    bytes.extend(target.port().to_be_bytes());
    bytes
}

pub(super) fn destination(target: SocketAddr) -> Vec<u8> {
    // SOCKS domain, port zero, then IsConnect=false and SOCKS destination.
    let mut bytes = b"\x03\x17sp.v2.udp-over-tcp.arpa\0\0\0".to_vec();
    bytes.extend(address(target, true));
    bytes
}

pub struct Datagrams {
    address: Vec<u8>,
    reader: Mutex<Reader>,
    writer: Mutex<Writer>,
}
struct Reader {
    stream: ReadHalf<Stream>,
    pending: Vec<u8>,
}
struct Writer {
    stream: WriteHalf<Stream>,
    pending: Vec<u8>,
    sent: usize,
}

pub(super) fn new(stream: Stream, target: SocketAddr) -> Datagrams {
    let (reader, writer) = tokio::io::split(stream);
    Datagrams {
        address: address(target, false),
        reader: Mutex::new(Reader {
            stream: reader,
            pending: Vec::new(),
        }),
        writer: Mutex::new(Writer {
            stream: writer,
            pending: Vec::new(),
            sent: 0,
        }),
    }
}

impl Writer {
    // A cancelled partial write must finish before a new datagram starts.
    async fn drain(&mut self) -> io::Result<()> {
        while self.sent < self.pending.len() {
            let n = self.stream.write(&self.pending[self.sent..]).await?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            self.sent += n;
        }
        self.stream.flush().await?;
        self.pending.clear();
        self.sent = 0;
        Ok(())
    }
}

impl Reader {
    async fn fill(&mut self, end: usize) -> io::Result<()> {
        while self.pending.len() < end {
            let remaining = end - self.pending.len();
            if (&mut self.stream)
                .take(remaining as u64)
                .read_buf(&mut self.pending)
                .await?
                == 0
            {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(())
    }
}

impl Datagrams {
    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        let len =
            u16::try_from(data.len()).map_err(|_| io::Error::from_raw_os_error(libc::EMSGSIZE))?;
        let mut w = self.writer.lock().await;
        if !w.pending.is_empty() {
            w.drain().await?;
        }
        w.pending.extend(&self.address);
        w.pending.extend(len.to_be_bytes());
        w.pending.extend(data);
        w.drain().await?;
        Ok(data.len())
    }

    pub(super) async fn recv(&self, out: &mut [u8]) -> io::Result<usize> {
        let mut r = self.reader.lock().await;
        loop {
            r.fill(2).await?;
            let addr_len = match r.pending[0] {
                0 => 7,
                1 => 19,
                2 if r.pending[1] != 0 => 4 + usize::from(r.pending[1]),
                _ => return Err(io::ErrorKind::InvalidData.into()),
            };
            let header = addr_len + 2;
            r.fill(header).await?;
            let length = usize::from(u16::from_be_bytes([
                r.pending[addr_len],
                r.pending[addr_len + 1],
            ]));
            r.fill(header + length).await?;
            if r.pending[..addr_len] != self.address {
                r.pending.clear();
                continue;
            }
            let result = super::transport::copy_datagram(&r.pending[header..], out);
            r.pending.clear();
            return result;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;
    const A: &[u8] = &[0, 192, 0, 2, 1, 0, 53, 0, 3, 97, 98, 99];
    fn target() -> SocketAddr {
        "192.0.2.1:53".parse().unwrap()
    }
    #[test]
    fn request() {
        assert_eq!(
            destination(target()),
            b"\x03\x17sp.v2.udp-over-tcp.arpa\0\0\0\x01\xc0\0\x02\x01\0\x35"
        );
        assert_eq!(
            &destination("[2001:db8::1]:443".parse().unwrap())[27..],
            &[
                0, 4, 32, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 187
            ]
        );
    }
    #[tokio::test]
    async fn fragmented_and_unrelated() {
        let (io, mut peer) = duplex(256);
        let d = new(Box::new(io), target());
        let mut buf = [0; 2];
        let mut other = A.to_vec();
        other[6] = 54;
        peer.write_all(&other).await.unwrap();
        peer.write_all(b"\x02\x01x\0\x35\0\x01!").await.unwrap();
        for &b in &A[..11] {
            peer.write_u8(b).await.unwrap();
            assert!(futures::poll!(Box::pin(d.recv(&mut buf))).is_pending());
        }
        peer.write_u8(99).await.unwrap();
        peer.write_all(&A[..8]).await.unwrap();
        peer.write_u8(0).await.unwrap();
        assert_eq!(
            d.recv(&mut buf).await.unwrap_err().raw_os_error(),
            Some(libc::EMSGSIZE)
        );
        assert_eq!(buf, [0; 2]);
        assert_eq!(d.recv(&mut buf).await.unwrap(), 0);
        peer.write_all(&A[..10]).await.unwrap();
        peer.shutdown().await.unwrap();
        assert_eq!(
            d.recv(&mut buf).await.unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
    #[tokio::test]
    async fn partial_send() {
        let (io, mut peer) = duplex(3);
        let d = new(Box::new(io), target());
        assert_eq!(
            d.send(&vec![0; 65536]).await.unwrap_err().raw_os_error(),
            Some(libc::EMSGSIZE)
        );
        assert!(futures::poll!(Box::pin(d.send(b"abc"))).is_pending());
        let mut buf = [0; 24];
        let (tx, rx) = tokio::join!(d.send(b"abc"), peer.read_exact(&mut buf));
        assert_eq!(tx.unwrap(), 3);
        rx.unwrap();
        assert_eq!(buf.as_slice(), [A, A].concat());
    }
}
