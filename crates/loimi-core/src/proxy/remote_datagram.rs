//! One UDP destination per connected stream. Keep partial replies across select! cancellation.
use super::transport::{Node, Protocol, Tunnel};
use sha2::{Digest, Sha224};
use std::{
    io,
    net::{IpAddr, SocketAddr},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf},
    sync::Mutex,
};
type Stream = Box<dyn Tunnel>;
pub struct Datagrams {
    writer: Mutex<WriteHalf<Stream>>,
    reader: Mutex<Reader>,
    address: Vec<u8>,
}
struct Reader {
    stream: ReadHalf<Stream>,
    pending: Vec<u8>,
    response_header: bool,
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
pub(super) async fn connect(
    mut stream: Stream,
    n: &Node,
    target: SocketAddr,
) -> io::Result<Datagrams> {
    let secret = n.password.as_deref().ok_or(io::ErrorKind::InvalidInput)?;
    let mut frame = Vec::new();
    let mut address = Vec::new();
    let vless = n.protocol == Protocol::Vless;
    match n.protocol {
        Protocol::Vless => {
            frame.push(0);
            frame.extend(super::vless::uuid(secret).ok_or(io::ErrorKind::InvalidInput)?);
            frame.extend([0, 2]);
            frame.extend(target.port().to_be_bytes());
        }
        Protocol::Trojan if !secret.is_empty() => {
            frame.extend(format!("{:x}\r\n", Sha224::digest(secret.as_bytes())).as_bytes());
            frame.push(3);
        }
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    match target.ip() {
        IpAddr::V4(ip) => {
            address.push(1);
            address.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            address.push(if vless { 3 } else { 4 });
            address.extend(ip.octets());
        }
    }
    if !vless {
        address.extend(target.port().to_be_bytes());
    }
    frame.extend(&address);
    if vless {
        address.clear();
    } else {
        frame.extend(b"\r\n");
    }
    stream.write_all(&frame).await?;
    stream.flush().await?;
    let (reader, writer) = tokio::io::split(stream);
    Ok(Datagrams {
        writer: Mutex::new(writer),
        reader: Mutex::new(Reader {
            stream: reader,
            pending: Vec::new(),
            response_header: vless,
        }),
        address,
    })
}
impl Datagrams {
    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        let size =
            u16::try_from(data.len()).map_err(|_| io::Error::from_raw_os_error(libc::EMSGSIZE))?;
        let mut packet = Vec::with_capacity(self.address.len() + 4 + data.len());
        packet.extend(&self.address);
        packet.extend(size.to_be_bytes());
        if !self.address.is_empty() {
            packet.extend(b"\r\n");
        }
        packet.extend(data);
        let mut writer = self.writer.lock().await;
        writer.write_all(&packet).await?;
        writer.flush().await?;
        Ok(data.len())
    }
    pub(super) async fn recv(&self, out: &mut [u8]) -> io::Result<usize> {
        let mut r = self.reader.lock().await;
        if r.response_header {
            r.fill(2).await?;
            if r.pending[0] != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let end = 2 + usize::from(r.pending[1]);
            r.fill(end).await?;
            r.pending.clear();
            r.response_header = false;
        }
        let offset = self.address.len();
        let header = offset + if offset == 0 { 2 } else { 4 };
        r.fill(header).await?;
        if !r.pending.starts_with(&self.address) || (offset != 0 && !r.pending.ends_with(b"\r\n")) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let size = usize::from(u16::from_be_bytes([
            r.pending[offset],
            r.pending[offset + 1],
        ]));
        r.fill(header + size).await?;
        let result = super::transport::copy_datagram(&r.pending[header..], out);
        r.pending.clear();
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        net::{TcpListener, TcpStream},
        time::{Duration, timeout},
    };
    async fn pair(kind: &str, target: &str) -> (Datagrams, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let peer = listener.accept().await.unwrap().0;
        let password = if kind == "trojan" {
            "abc"
        } else {
            "00112233-4455-6677-8899-aabbccddeeff"
        };
        let node=serde_json::from_value(serde_json::json!({"name":"fixture","protocol":kind,"host":"localhost","port":443,"password":password,"udp":true})).unwrap();
        (
            connect(Box::new(stream), &node, target.parse().unwrap())
                .await
                .unwrap(),
            peer,
        )
    }
    async fn expect(peer: &mut TcpStream, expected: &[u8]) {
        let mut actual = vec![0; expected.len()];
        peer.read_exact(&mut actual).await.unwrap();
        assert_eq!(actual, expected);
    }
    #[tokio::test]
    async fn vless_fragmented_and_coalesced() {
        timeout(Duration::from_secs(3), async {
            let (s, mut peer) = pair("vless", "[::1]:53").await;
            let mut handshake = vec![0];
            handshake.extend(0x00112233445566778899aabbccddeeffu128.to_be_bytes());
            handshake.extend([0, 2, 0, 53, 3]);
            handshake.extend(1u128.to_be_bytes());
            expect(&mut peer, &handshake).await;
            assert_eq!(
                s.send(&vec![0; 65536]).await.unwrap_err().raw_os_error(),
                Some(libc::EMSGSIZE)
            );
            assert_eq!(s.send(b"abc").await.unwrap(), 3);
            expect(&mut peer, b"\0\x03abc").await;
            let mut buf = [0; 2];
            for part in [&[0, 2, 1][..], &[2, 0, 3, 97]] {
                peer.write_all(part).await.unwrap();
                assert!(
                    timeout(Duration::from_millis(20), s.recv(&mut buf))
                        .await
                        .is_err()
                );
            }
            peer.write_all(b"bc\0\x01z").await.unwrap();
            assert_eq!(
                s.recv(&mut buf).await.unwrap_err().raw_os_error(),
                Some(libc::EMSGSIZE)
            );
            assert_eq!(buf, [0; 2]);
            assert_eq!(s.recv(&mut buf).await.unwrap(), 1);
            assert_eq!(buf[0], b'z');
            peer.write_all(&[0, 2, 1]).await.unwrap();
            peer.shutdown().await.unwrap();
            assert_eq!(
                s.recv(&mut buf).await.unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn trojan_checks_source_and_separator() {
        timeout(Duration::from_secs(3), async {
            for index in [1, 9] {
                let (s, mut peer) = pair("trojan", "192.0.2.1:53").await;
                expect(
                    &mut peer,
                    b"23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7\r\n\x03",
                )
                .await;
                let addr = [1, 192, 0, 2, 1, 0, 53];
                expect(&mut peer, &addr).await;
                expect(&mut peer, b"\r\n").await;
                let mut packet = addr.to_vec();
                packet.extend(b"\0\x02\r\nok");
                assert_eq!(
                    s.send(&vec![0; 65536]).await.unwrap_err().raw_os_error(),
                    Some(libc::EMSGSIZE)
                );
                s.send(b"ok").await.unwrap();
                expect(&mut peer, &packet).await;
                peer.write_all(&packet).await.unwrap();
                assert_eq!(
                    s.recv(&mut []).await.unwrap_err().raw_os_error(),
                    Some(libc::EMSGSIZE)
                );
                peer.write_all(&packet).await.unwrap();
                let mut buf = [0; 8];
                assert_eq!(s.recv(&mut buf).await.unwrap(), 2);
                assert_eq!(&buf[..2], b"ok");
                packet[index] ^= 1;
                peer.write_all(&packet).await.unwrap();
                assert_eq!(
                    s.recv(&mut buf).await.unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
            }
        })
        .await
        .unwrap();
    }
}
