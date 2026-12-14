use super::transport::{Node, Protocol, Tunnel};
use std::{io, net::SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(super) async fn connect(
    mut stream: Box<dyn Tunnel>,
    n: &Node,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    let SocketAddr::V4(addr) = target else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    let user = n.username.as_deref().unwrap_or_default();
    if user.len() > 255 || user.contains('\0') || n.password.is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut request = vec![4, 1];
    request.extend(addr.port().to_be_bytes());
    match n.protocol {
        Protocol::Socks4 => request.extend(addr.ip().octets()),
        Protocol::Socks4a => request.extend([0, 0, 0, 1]),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    }
    request.extend(user.as_bytes());
    request.push(0);
    if n.protocol == Protocol::Socks4a {
        // Keep the original destination even when a Host or SNI was sniffed.
        request.extend(addr.ip().to_string().as_bytes());
        request.push(0);
    }
    stream.write_all(&request).await?;
    stream.flush().await?;
    let mut response = [0; 8];
    stream.read_exact(&mut response).await?;
    match response[..2] {
        [0, 90] => Ok(stream),
        [0, 91..=93] => Err(io::ErrorKind::PermissionDenied.into()),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        net::TcpListener,
        time::{Duration, timeout},
    };

    fn node(protocol: &str) -> Node {
        serde_json::from_value(serde_json::json!({
            "name":"fixture", "protocol":protocol, "host":"127.0.0.1", "port":1080,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn handshake_preserves_early_bytes() {
        for (protocol, user, expected) in [
            ("socks4", None, &b"\x04\x01\x01\xbb\xc0\x00\x02\x09\0"[..]),
            (
                "socks4a",
                Some("test"),
                &b"\x04\x01\x01\xbb\0\0\0\x01test\x00192.0.2.9\0"[..],
            ),
        ] {
            let mut n = node(protocol);
            n.username = user.map(str::to_owned);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            n.port = listener.local_addr().unwrap().port();
            assert!(!n.supports_udp());
            let server = async {
                let (mut peer, _) = listener.accept().await.unwrap();
                let mut request = vec![0; expected.len()];
                peer.read_exact(&mut request).await.unwrap();
                assert_eq!(request, expected);
                peer.write_all(&[0, 90]).await.unwrap();
                peer.write_all(b"\0\0\0\0\0\0hello").await.unwrap();
                let mut buf = [0; 5];
                peer.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"world");
            };
            let client = async {
                let mut tunnel = super::super::transport::connect_tcp(
                    Some(&n),
                    "192.0.2.9:443".parse().unwrap(),
                    Duration::from_secs(2),
                )
                .await
                .unwrap();
                let mut buf = [0; 5];
                tunnel.read_exact(&mut buf).await.unwrap();
                assert_eq!(&buf, b"hello");
                tunnel.write_all(b"world").await.unwrap();
            };
            timeout(Duration::from_secs(3), async {
                tokio::join!(client, server);
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn rejects_bad_replies_and_unsupported_targets() {
        let mut n = node("socks4");
        let target = "192.0.2.9:443".parse().unwrap();
        for (reply, kind) in [
            (
                &[0, 91, 0, 0, 0, 0, 0, 0][..],
                io::ErrorKind::PermissionDenied,
            ),
            (&[4, 90, 0, 0, 0, 0, 0, 0], io::ErrorKind::InvalidData),
            (&[0, 90], io::ErrorKind::UnexpectedEof),
        ] {
            let (stream, mut peer) = tokio::io::duplex(64);
            peer.write_all(reply).await.unwrap();
            peer.shutdown().await.unwrap();
            assert_eq!(
                connect(Box::new(stream), &n, target)
                    .await
                    .err()
                    .unwrap()
                    .kind(),
                kind
            );
        }
        let (stream, _peer) = tokio::io::duplex(64);
        assert_eq!(
            connect(Box::new(stream), &n, "[::1]:443".parse().unwrap())
                .await
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::Unsupported
        );
        n.username = Some("bad\0id".into());
        let (stream, _peer) = tokio::io::duplex(64);
        assert_eq!(
            connect(Box::new(stream), &n, target)
                .await
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
