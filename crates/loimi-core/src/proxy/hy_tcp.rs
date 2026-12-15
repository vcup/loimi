//! Hysteria 2 TCP request and response on one bidirectional QUIC stream.
use super::transport::Tunnel;
use std::{io, net::SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Owner(quinn::Connection);
impl Drop for Owner {
    fn drop(&mut self) {
        self.0.close(0u32.into(), b"");
    }
}
struct Tcp {
    inner: tokio::io::Join<quinn::RecvStream, quinn::SendStream>,
    _owner: Owner,
}
use std::{
    pin::Pin,
    task::{Context, Poll},
};
impl tokio::io::AsyncRead for Tcp {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}
impl tokio::io::AsyncWrite for Tcp {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
pub(super) async fn connect(
    conn: quinn::Connection,
    target: SocketAddr,
) -> io::Result<Box<dyn Tunnel>> {
    let owner = Owner(conn);
    let (send, recv) = owner.0.open_bi().await?;
    let mut stream = tokio::io::join(recv, send);
    handshake(&mut stream, target).await?;
    Ok(Box::new(Tcp {
        inner: stream,
        _owner: owner,
    }))
}

async fn handshake(stream: &mut impl Tunnel, target: SocketAddr) -> io::Result<()> {
    let addr = target.to_string();
    // Numeric SocketAddr, including an IPv6 scope and port, fits a one-byte varint.
    if addr.len() >= 64 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut request = vec![0x44, 0x01, addr.len() as u8];
    request.extend_from_slice(addr.as_bytes());
    request.push(0); // No request padding.
    stream.write_all(&request).await?;
    stream.flush().await?;
    response(stream).await
}

async fn response(r: &mut (impl tokio::io::AsyncRead + Unpin)) -> io::Result<()> {
    let status = r.read_u8().await?;
    // Consume just the two length-delimited fields, leaving the first payload intact.
    let mut scratch = [0; 4096];
    for limit in [2048, 4096] {
        let first = r.read_u8().await?;
        let width = 1usize << (first >> 6);
        let mut len = u64::from(first & 0x3f);
        for _ in 1..width {
            len = (len << 8) | u64::from(r.read_u8().await?);
        }
        if len > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        r.read_exact(&mut scratch[..len as usize]).await?;
    }
    if status != 0 {
        return Err(io::ErrorKind::ConnectionRefused.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn fragmented_handshake_and_half_close() {
        let (mut client, mut peer) = tokio::io::duplex(2);
        let server = async {
            let mut req = [0; 16];
            peer.read_exact(&mut req).await.unwrap();
            assert_eq!(&req, b"D\x01\x0c192.0.2.1:53\x00");
            peer.write_all(b"\x00@\x01x\x80\x00\x00\x02yzhi")
                .await
                .unwrap();
            assert_eq!(peer.read(&mut [0]).await.unwrap(), 0);
            peer.write_all(b"bye").await.unwrap();
        };
        let local = async {
            handshake(&mut client, "192.0.2.1:53".parse().unwrap())
                .await
                .unwrap();
            client.shutdown().await.unwrap();
            let mut bytes = [0; 5];
            client.read_exact(&mut bytes).await.unwrap();
            assert_eq!(&bytes, b"hibye");
        };
        tokio::join!(local, server);
    }
    #[tokio::test]
    async fn bounded_response() {
        let mut max = vec![0, 0x48, 0];
        max.resize(3 + 2048, 0);
        max.extend([0x50, 0]);
        max.resize(max.len() + 4096, 0);
        response(&mut max.as_slice()).await.unwrap();
        for mut bad in [
            &[0, 0x48, 1][..],
            &[0, 0, 0x50, 1],
            &[0, 0xff, 255, 255, 255, 255, 255, 255, 255],
        ] {
            assert_eq!(
                response(&mut bad).await.unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        for mut short in [&[0, 0x40][..], &[0, 2, 1], &[0, 0, 1]] {
            assert_eq!(
                response(&mut short).await.unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        let mut refused = &b"\x01\x03err\x01z"[..];
        assert_eq!(
            response(&mut refused).await.unwrap_err().kind(),
            io::ErrorKind::ConnectionRefused
        );
        assert!(refused.is_empty());
    }
}
