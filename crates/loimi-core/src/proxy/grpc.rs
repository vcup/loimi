//! Single HTTP/2 Tun RPC. Each uncompressed message contains one bytes field.
use super::transport::Tunnel;
use bytes::{Buf, Bytes, BytesMut};
use std::{
    io::{self, ErrorKind},
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const MAX: usize = 1024 * 1024;
const CHUNK: usize = 16384;
fn failed(_: h2::Error) -> io::Error {
    ErrorKind::ConnectionAborted.into()
}

fn frame(data: &[u8]) -> Bytes {
    let mut out = vec![0; 5];
    out.push(10);
    let mut n = data.len();
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
    out.extend_from_slice(data);
    let size = (out.len() - 5) as u32;
    out[1..5].copy_from_slice(&size.to_be_bytes());
    out.into()
}

fn decode(input: &mut BytesMut) -> io::Result<Option<Bytes>> {
    if input.len() < 5 {
        return Ok(None);
    }
    let len = u32::from_be_bytes(input[1..5].try_into().unwrap()) as usize;
    if input[0] != 0 || len > MAX {
        return Err(ErrorKind::InvalidData.into());
    }
    if input.len() < 5 + len {
        return Ok(None);
    }
    input.advance(5);
    let mut msg = input.split_to(len).freeze();
    if msg.is_empty() {
        return Ok(Some(msg));
    }
    if msg.get_u8() != 10 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut size = 0usize;
    for shift in [0, 7, 14] {
        if msg.is_empty() {
            break;
        }
        let b = msg.get_u8();
        size |= usize::from(b & 127) << shift;
        if b < 128 {
            if size == msg.len() {
                return Ok(Some(msg));
            }
            break;
        }
    }
    Err(ErrorKind::InvalidData.into())
}

pub(super) async fn connect(
    socket: Box<dyn Tunnel>,
    authority: &str,
    service: &str,
    tls: bool,
) -> io::Result<Box<dyn Tunnel>> {
    if service.is_empty()
        || service.starts_with('/')
        || service.contains(['?', '#'])
        || authority.contains('@')
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let uri = http::Uri::builder()
        .scheme(if tls { "https" } else { "http" })
        .authority(authority)
        .path_and_query(format!("/{service}/Tun"))
        .build()
        .map_err(|_| ErrorKind::InvalidInput)?;
    let request = http::Request::post(uri)
        .version(http::Version::HTTP_2)
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .body(())
        .map_err(|_| ErrorKind::InvalidInput)?;
    let (sender, connection) = h2::client::Builder::new()
        .max_header_list_size(16384)
        .max_send_buffer_size(CHUNK)
        .handshake(socket)
        .await
        .map_err(failed)?;
    let (driver, closed) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        tokio::pin!(connection);
        tokio::select! {
        _=&mut connection=>{},
        _=closed=>{
        // Allow h2 to flush END_STREAM and TLS close_notify, even after cancellation.
        let _=tokio::time::timeout(std::time::Duration::from_secs(1),connection).await;
        }
        }
    });
    let mut sender = sender.ready().await.map_err(failed)?;
    let (response, send) = sender.send_request(request, false).map_err(failed)?;
    Ok(Box::new(Tun {
        _driver: driver,
        response: Some(response),
        recv: None,
        send,
        pending: Bytes::new(),
        input: BytesMut::new(),
        chunk: Bytes::new(),
        ended: false,
        eof: false,
    }))
}

struct Tun {
    _driver: tokio::sync::oneshot::Sender<()>,
    response: Option<h2::client::ResponseFuture>,
    recv: Option<h2::RecvStream>,
    send: h2::SendStream<Bytes>,
    pending: Bytes,
    input: BytesMut,
    chunk: Bytes,
    ended: bool,
    eof: bool,
}

impl Tun {
    fn drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while !self.pending.is_empty() {
            self.send.reserve_capacity(self.pending.len());
            if self.send.capacity() == 0 {
                ready!(self.send.poll_capacity(cx))
                    .ok_or(ErrorKind::BrokenPipe)?
                    .map_err(failed)?;
            }
            let n = self.send.capacity().min(self.pending.len());
            self.send
                .send_data(self.pending.split_to(n), false)
                .map_err(failed)?;
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Tun {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.ended {
            return Poll::Ready(Err(ErrorKind::BrokenPipe.into()));
        }
        ready!(self.drain(cx))?;
        let n = buf.len().min(CHUNK);
        if n != 0 {
            self.pending = frame(&buf[..n]);
            if let Poll::Ready(out) = self.drain(cx) {
                out?;
            }
        }
        Poll::Ready(Ok(n))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.drain(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.drain(cx))?;
        if !self.ended {
            self.send.send_data(Bytes::new(), true).map_err(failed)?;
            self.ended = true;
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for Tun {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let s = self.get_mut();
        if buf.remaining() == 0 || s.eof {
            return Poll::Ready(Ok(()));
        }
        if let Poll::Ready(out) = s.drain(cx) {
            out?;
        }
        if let Some(response) = &mut s.response {
            let res = ready!(Pin::new(response).poll(cx)).map_err(failed)?;
            let mime = res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim();
            if res.status() != 200
                || !matches!(mime, "application/grpc" | "application/grpc+proto")
                || res.headers().contains_key("grpc-status")
            {
                return Poll::Ready(Err(ErrorKind::InvalidData.into()));
            }
            s.recv = Some(res.into_body());
            s.response = None;
        }
        let recv = s.recv.as_mut().ok_or(ErrorKind::ConnectionAborted)?;
        loop {
            if !s.chunk.is_empty() {
                let n = buf.remaining().min(s.chunk.len());
                buf.put_slice(&s.chunk.split_to(n));
                return Poll::Ready(Ok(()));
            }
            if let Some(chunk) = decode(&mut s.input)? {
                s.chunk = chunk;
                continue;
            }
            match ready!(recv.poll_data(cx)) {
                Some(item) => {
                    let data = item.map_err(failed)?;
                    s.input.extend_from_slice(&data);
                    recv.flow_control()
                        .release_capacity(data.len())
                        .map_err(failed)?;
                }
                None => {
                    if !s.input.is_empty() {
                        return Poll::Ready(Err(ErrorKind::UnexpectedEof.into()));
                    }
                    let trailers = ready!(recv.poll_trailers(cx)).map_err(failed)?;
                    if trailers
                        .as_ref()
                        .and_then(|t| t.get("grpc-status"))
                        .is_none_or(|v| v != "0")
                    {
                        return Poll::Ready(Err(ErrorKind::InvalidData.into()));
                    }
                    s.eof = true;
                    return Poll::Ready(Ok(()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    #[test]
    fn bounded_fragmented_messages() {
        for n in [1, 127, 128, 16383, 16384] {
            let payload = vec![42; n];
            let encoded = frame(&payload);
            let mut input = BytesMut::from(&encoded[..encoded.len() - 1]);
            assert!(decode(&mut input).unwrap().is_none());
            input.extend_from_slice(&encoded[encoded.len() - 1..]);
            assert_eq!(decode(&mut input).unwrap().unwrap(), payload);
            assert!(input.is_empty());
        }
        for malformed in [
            &[1, 0, 0, 0, 0][..],
            &[0, 0, 16, 0, 1],
            &[0, 0, 0, 0, 2, 10, 1],
            &[0, 0, 0, 0, 2, 11, 0],
            &[0, 0, 0, 0, 4, 10, 128, 128, 128],
        ] {
            assert!(decode(&mut BytesMut::from(malformed)).is_err());
        }
    }
    #[tokio::test]
    async fn client_first_and_trailer_error() {
        let (local, peer) = duplex(1024);
        let client = async {
            let mut tun = connect(Box::new(local), "test.invalid", "svc", false)
                .await
                .unwrap();
            tun.write_all(b"hello").await.unwrap();
            tun.shutdown().await.unwrap();
            assert_eq!(
                tun.read_u8().await.unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        };
        let server = async {
            let mut conn = h2::server::handshake(peer).await.unwrap();
            let (req, mut respond) = conn.accept().await.unwrap().unwrap();
            let mut incoming = req.into_body();
            let reply = async {
                let mut wire = Vec::new();
                while let Some(data) = incoming.data().await {
                    wire.extend(data.unwrap());
                }
                assert_eq!(wire, frame(b"hello"));
                let response = http::Response::builder()
                    .header("content-type", "application/grpc")
                    .body(())
                    .unwrap();
                let mut tx = respond.send_response(response, false).unwrap();
                let mut trailers = http::HeaderMap::new();
                trailers.insert("grpc-status", "7".parse().unwrap());
                tx.send_trailers(trailers).unwrap();
                std::future::pending::<()>().await;
            };
            tokio::select! {_=conn.accept()=>{},_=reply=>unreachable!()}
        };
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(client, server)
        })
        .await
        .unwrap();
    }
}
