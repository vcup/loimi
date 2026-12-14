//! TCP framing above a connected stream. TLS is established by transport.
use super::transport::{Node, Protocol, Tunnel};
use sha2::{Digest, Sha224};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};

fn uuid(input: &str) -> Option<[u8; 16]> {
    if !matches!(input.len(), 32 | 36) {
        return None;
    }
    let mut value = 0u128;
    for (i, b) in input.bytes().enumerate() {
        if input.len() == 36 && matches!(i, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return None;
            }
            continue;
        }
        value = (value << 4) | u128::from(char::from(b).to_digit(16)?);
    }
    Some(value.to_be_bytes())
}

pub(super) fn validate(n: &Node) -> bool {
    let Some(secret) = n.password.as_deref() else {
        return false;
    };
    n.username.is_none()
        && n.obfs_host.is_none()
        && n.cipher.is_none()
        && n.udp != Some(true)
        && match n.protocol {
            Protocol::Trojan => n.tls != Some(false) && !secret.is_empty(),
            Protocol::Vless => uuid(secret).is_some(),
            _ => false,
        }
}

pub(super) async fn connect(
    mut stream: Box<dyn Tunnel>,
    n: &Node,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    if !validate(n) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let secret = n.password.as_deref().ok_or(io::ErrorKind::InvalidInput)?;
    let mut frame = Vec::with_capacity(80);
    let trojan = n.protocol == Protocol::Trojan;
    if trojan {
        frame.extend_from_slice(format!("{:x}\r\n", Sha224::digest(secret.as_bytes())).as_bytes());
        frame.push(1);
    } else {
        frame.push(0);
        frame.extend(uuid(secret).ok_or(io::ErrorKind::InvalidInput)?);
        frame.extend([0, 1]); // No addons, TCP CONNECT
        frame.extend(target.port().to_be_bytes());
    }
    match target.ip() {
        IpAddr::V4(ip) => {
            frame.push(1);
            frame.extend(ip.octets());
        }
        IpAddr::V6(ip) => {
            frame.push(if trojan { 4 } else { 3 });
            frame.extend(ip.octets());
        }
    }
    if trojan {
        frame.extend(target.port().to_be_bytes());
        frame.extend(*b"\r\n");
    }
    stream.write_all(&frame).await?;
    if trojan {
        Ok(stream)
    } else {
        Ok(Box::new(Response {
            stream,
            header: [0; 257],
            used: 0,
        }))
    }
}

// Servers may wait for application data before sending their VLESS header.
// Defer parsing until read and request exactly the missing bytes.
struct Response {
    stream: Box<dyn Tunnel>,
    header: [u8; 257],
    used: usize,
}
impl AsyncRead for Response {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if out.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let s = self.get_mut();
        loop {
            let need = 2 + usize::from(s.header[1]);
            if s.used == need {
                return Pin::new(&mut s.stream).poll_read(cx, out);
            }
            let mut chunk = ReadBuf::new(&mut s.header[s.used..need]);
            ready!(Pin::new(&mut s.stream).poll_read(cx, &mut chunk))?;
            if chunk.filled().is_empty() {
                return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
            }
            s.used += chunk.filled().len();
            if s.header[0] != 0 {
                return Poll::Ready(Err(io::ErrorKind::InvalidData.into()));
            }
        }
    }
}
impl AsyncWrite for Response {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, data)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::AsyncReadExt,
        net::{TcpListener, TcpStream},
        time::{Duration, timeout},
    };
    fn node(protocol: &str, password: &str) -> Node {
        serde_json::from_value(serde_json::json!({"name":"test","host":"localhost","port":443,"protocol":protocol,"password":password})).unwrap()
    }
    const ID: &str = "00112233-4455-6677-8899-aabbccddeeff";
    #[test]
    fn credentials() {
        assert_eq!(
            uuid(ID),
            Some(0x00112233445566778899aabbccddeeffu128.to_be_bytes())
        );
        assert_eq!(uuid(ID), uuid("00112233445566778899AABBCCDDEEFF"));
        for bad in [
            "",
            "00112233445566778899aabbccddeefg",
            "0011223-34455-6677-8899-aabbccddeeff",
        ] {
            assert!(!validate(&node("vless", bad)));
        }
        let mut n = node("trojan", "abc");
        n.tls = Some(false);
        assert!(!validate(&n));
    }
    #[tokio::test]
    async fn loopback() {
        timeout(Duration::from_secs(4), async {
            for trojan in [false, true] {
                let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let stream = TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
                let (mut peer, _) = l.accept().await.unwrap();
                let (n, target, mut request) = if trojan {
                    let mut frame =
                        b"23097d223405d8228642a477bda255b32aadbce4bda0b3f7e36c9da7\r\n".to_vec();
                    frame.extend([1, 4]);
                    frame.extend(1u128.to_be_bytes());
                    frame.extend([1, 187, 13, 10]);
                    (node("trojan", "abc"), "[::1]:443", frame)
                } else {
                    let mut frame = vec![0];
                    frame.extend(uuid(ID).unwrap());
                    frame.extend([0, 1, 1, 187, 1, 192, 0, 2, 1]);
                    (node("vless", ID), "192.0.2.1:443", frame)
                };
                let mut client = connect(Box::new(stream), &n, target.parse().unwrap())
                    .await
                    .unwrap();
                client.write_all(b"ping").await.unwrap();
                client.shutdown().await.unwrap();
                let mut wire = Vec::new();
                peer.read_to_end(&mut wire).await.unwrap();
                request.extend(b"ping");
                assert_eq!(wire, request);
                if !trojan {
                    peer.write_all(&[0, 2, 7]).await.unwrap();
                    assert!(
                        timeout(Duration::from_millis(20), client.read_u8())
                            .await
                            .is_err()
                    );
                    peer.write_all(&[8]).await.unwrap();
                }
                peer.write_all(b"pong").await.unwrap();
                peer.shutdown().await.unwrap();
                let mut body = Vec::new();
                client.read_to_end(&mut body).await.unwrap();
                assert_eq!(body, b"pong");
            }
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn bad_response() {
        for (header, expected) in [
            ([1, 0], io::ErrorKind::InvalidData),
            ([0, 1], io::ErrorKind::UnexpectedEof),
        ] {
            let (stream, mut peer) = tokio::io::duplex(128);
            let mut s = connect(
                Box::new(stream),
                &node("vless", ID),
                "[::1]:80".parse().unwrap(),
            )
            .await
            .unwrap();
            peer.write_all(&header).await.unwrap();
            peer.shutdown().await.unwrap();
            assert_eq!(s.read_u8().await.unwrap_err().kind(), expected);
        }
    }
}
