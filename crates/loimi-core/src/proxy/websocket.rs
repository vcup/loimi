//! A WebSocket carries a byte stream in binary messages over the selected tunnel.
use super::transport::Tunnel;
use futures::{Sink, Stream};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Bytes, Error, Message,
        client::IntoClientRequest,
        handshake::{
            client::{Response, generate_request},
            derive_accept_key,
            machine::TryParse,
        },
        http::Uri,
        protocol::{Role, WebSocketConfig},
    },
};

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid WebSocket transport")
}
fn error(err: Error) -> io::Error {
    match err {
        Error::Io(e) => e,
        _ => invalid(),
    }
}

fn uri(host: &str, path: &str) -> io::Result<Uri> {
    if host.contains('@') || !path.starts_with('/') || path.contains('#') {
        return Err(invalid());
    }
    let uri = Uri::builder()
        .scheme("ws")
        .authority(host)
        .path_and_query(path)
        .build()
        .map_err(|_| invalid())?;
    if uri.host().is_none_or(str::is_empty) {
        return Err(invalid());
    }
    Ok(uri)
}
pub(super) fn validate(host: &str, path: &str) -> io::Result<()> {
    uri(host, path).map(drop)
}

pub(super) async fn connect(
    stream: Box<dyn Tunnel>,
    host: &str,
    path: &str,
) -> io::Result<Box<dyn Tunnel>> {
    let config = WebSocketConfig::default()
        .write_buffer_size(0)
        .max_write_buffer_size(65536)
        .max_message_size(Some(4 * 1024 * 1024))
        .max_frame_size(Some(4 * 1024 * 1024));
    // tungstenite 0.28 compares Connection as a whole, but RFC 6455 §4.1
    // requires a case-insensitive token match. Retain its codec and parser.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let request = uri(host, path)?.into_client_request().map_err(error)?;
    let (request, key) = generate_request(request).map_err(error)?;
    let mut stream = stream;
    stream.write_all(&request).await?;
    stream.flush().await?;
    let mut buf = Vec::new();
    let mut budget = 16384;
    let response = loop {
        if budget == 0 {
            return Err(invalid());
        }
        budget -= 1;
        buf.push(stream.read_u8().await?);
        if !buf.ends_with(b"\r\n\r\n") {
            continue;
        }
        let (used, resp) = Response::try_parse(&buf)
            .map_err(error)?
            .ok_or_else(invalid)?;
        if used != buf.len() {
            return Err(invalid());
        }
        if resp.status() == 101 {
            break resp;
        }
        if !resp.status().is_informational() {
            return Err(invalid());
        }
        buf.clear();
    };
    let headers = response.headers();
    let mut accepts = headers.get_all("sec-websocket-accept").iter();
    let mut upgrades = headers.get_all("upgrade").iter();
    if !headers.get_all("connection").iter().any(|v| {
        v.as_bytes()
            .split(|b| *b == b',')
            .any(|t| t.trim_ascii().eq_ignore_ascii_case(b"upgrade"))
    }) || !upgrades
        .next()
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
        || upgrades.next().is_some()
        || !accepts
            .next()
            .is_some_and(|v| v.as_bytes() == derive_accept_key(key.as_bytes()).as_bytes())
        || accepts.next().is_some()
        || headers.contains_key("sec-websocket-extensions")
        || headers.contains_key("sec-websocket-protocol")
    {
        return Err(invalid());
    }
    let socket = WebSocketStream::from_raw_socket(stream, Role::Client, Some(config)).await;
    Ok(Box::new(BinaryStream {
        socket,
        remaining: Bytes::new(),
        closed: false,
        replying_close: false,
    }))
}

struct BinaryStream {
    socket: WebSocketStream<Box<dyn Tunnel>>,
    remaining: Bytes,
    closed: bool,
    replying_close: bool,
}
impl AsyncRead for BinaryStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if buf.remaining() == 0 || this.closed {
            return Poll::Ready(Ok(()));
        }
        // Drive a queued final frame when a caller switches from write_all
        // to reading without an explicit flush. Keep reading under backpressure.
        if let Poll::Ready(Err(e)) = Pin::new(&mut this.socket).poll_flush(cx) {
            return Poll::Ready(Err(error(e)));
        }
        while this.remaining.is_empty() {
            // Tungstenite queues the RFC 6455 §5.5.1 reply on read. A
            // read-only tunnel may be dropped immediately after EOF.
            if this.replying_close {
                ready!(Pin::new(&mut this.socket).poll_flush(cx)).map_err(error)?;
                this.closed = true;
                return Poll::Ready(Ok(()));
            }
            match ready!(Pin::new(&mut this.socket).poll_next(cx)) {
                Some(Ok(Message::Binary(bytes))) => this.remaining = bytes,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) => this.replying_close = true,
                None => {
                    this.closed = true;
                    return Poll::Ready(Ok(()));
                }
                Some(Err(e)) => return Poll::Ready(Err(error(e))),
                _ => return Poll::Ready(Err(invalid())),
            }
        }
        buf.put_slice(
            &this
                .remaining
                .split_to(buf.remaining().min(this.remaining.len())),
        );
        Poll::Ready(Ok(()))
    }
}
impl AsyncWrite for BinaryStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut socket = Pin::new(&mut self.socket);
        ready!(socket.as_mut().poll_ready(cx)).map_err(error)?;
        let count = data.len().min(16384);
        socket
            .start_send(Message::Binary(Bytes::copy_from_slice(&data[..count])))
            .map_err(error)?;
        Poll::Ready(Ok(count))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx).map_err(error)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_close(cx).map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{SinkExt, StreamExt};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    #[tokio::test]
    async fn rfc6455_fragment_ping_and_masking() {
        // §§5.1–5.5: deliberately bypass the server frame codec after upgrade.
        let (a, b) = duplex(1024);
        let server = async {
            let mut raw = tokio_tungstenite::accept_async(b)
                .await
                .unwrap()
                .into_inner();
            for (opcode, expected) in [(0x82, b"abc"), (0x8a, b"xyz")] {
                let mut frame = [0; 9];
                raw.read_exact(&mut frame).await.unwrap();
                assert_eq!(&frame[..2], &[opcode, 0x83]);
                for i in 0..3 {
                    assert_eq!(frame[6 + i] ^ frame[2 + i], expected[i]);
                }
                if opcode == 0x82 {
                    raw.write_all(b"\x02\x02he\x89\x03xyz").await.unwrap();
                }
            }
            raw.write_all(b"\x80\x03llo").await.unwrap();
        };
        let client = async {
            let mut stream = connect(Box::new(a), "example.test", "/ws").await.unwrap();
            stream.write_all(b"abc").await.unwrap();
            let mut data = [0; 5];
            stream.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"hello");
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(server, client);
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn peer_close_is_answered_before_eof() {
        let (a, b) = duplex(1024);
        let server = async {
            let mut raw = tokio_tungstenite::accept_async(b)
                .await
                .unwrap()
                .into_inner();
            raw.write_all(b"\x88\x02\x03\xe8").await.unwrap();
            let mut reply = [0; 8];
            raw.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply[..2], [0x88, 0x82]);
            assert_eq!(
                [reply[6] ^ reply[2], reply[7] ^ reply[3]],
                1000u16.to_be_bytes()
            );
        };
        let client = async {
            let mut stream = connect(Box::new(a), "example.test", "/ws").await.unwrap();
            assert_eq!(stream.read(&mut [0; 8]).await.unwrap(), 0);
        };
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(server, client);
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn connection_token_list() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        let (a, b) = duplex(1024);
        let server =
            tokio_tungstenite::accept_hdr_async(b, |_: &Request, mut response: Response| {
                response
                    .headers_mut()
                    .insert("connection", "keep-alive, Upgrade".parse().unwrap());
                Ok(response)
            });
        let (client, server) = tokio::join!(connect(Box::new(a), "example.test", "/ws"), server);
        server.unwrap();
        client.unwrap();
    }
    #[tokio::test]
    async fn reject_unnegotiated_or_ambiguous_handshake() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        for (name, value) in [
            ("connection", "NotUpgrade"),
            ("upgrade", "other"),
            ("sec-websocket-extensions", "permessage-deflate"),
            ("sec-websocket-protocol", "unknown"),
            ("sec-websocket-accept", "duplicate"),
        ] {
            let (a, b) = duplex(1024);
            let server = tokio_tungstenite::accept_hdr_async(
                b,
                move |_: &Request, mut response: Response| {
                    let headers = response.headers_mut();
                    if name == "sec-websocket-accept" {
                        headers.append(name, value.parse().unwrap());
                    } else {
                        headers.insert(name, value.parse().unwrap());
                    }
                    Ok(response)
                },
            );
            let (client, server) =
                tokio::join!(connect(Box::new(a), "example.test", "/ws"), server);
            server.unwrap();
            assert!(client.is_err(), "{name}");
        }
    }
    #[tokio::test]
    async fn binary_stream() {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let (client, server) = duplex(1024);
            let input = (0..65537).map(|n| n as u8).collect::<Vec<_>>();
            let peer = async {
                let mut s = tokio_tungstenite::accept_async(server).await.unwrap();
                let mut got = Vec::new();
                while got.len() < input.len() {
                    let Message::Binary(b) = s.next().await.unwrap().unwrap() else {
                        panic!()
                    };
                    got.extend_from_slice(&b)
                }
                assert_eq!(got, input);
                s.send(Message::Ping(Bytes::new())).await.unwrap();
                assert!(matches!(s.next().await.unwrap().unwrap(), Message::Pong(_)));
                s.send(Message::Binary(Bytes::new())).await.unwrap();
                s.send(Message::Binary(Bytes::from_static(b"hello")))
                    .await
                    .unwrap();
                s.send(Message::Binary(Bytes::from_static(b"world")))
                    .await
                    .unwrap();
                s.send(Message::Text("invalid".into())).await.unwrap();
            };
            let local = async {
                let mut c = connect(Box::new(client), "example.test:8080", "/ws?x=1")
                    .await
                    .unwrap();
                c.write_all(&input).await.unwrap();
                // The protocol sends a request, then reads without an explicit flush.
                let mut output = [0; 10];
                c.read_exact(&mut output[..2]).await.unwrap();
                c.read_exact(&mut output[2..]).await.unwrap();
                assert_eq!(&output, b"helloworld");
                assert!(c.read_u8().await.is_err());
            };
            tokio::join!(peer, local);
        })
        .await
        .unwrap();
    }
    #[tokio::test]
    async fn reject_bad_handshake() {
        for (host, path) in [
            ("user@example.test", "/"),
            ("a", "/bad#x"),
            ("a", "relative"),
            ("a\r\nHost: b", "/"),
        ] {
            assert!(validate(host, path).is_err())
        }
        let (a, mut b) = duplex(1024);
        let peer = async {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(b.read_u8().await.unwrap());
            }
            assert!(request.starts_with(b"GET /tunnel?x=1 HTTP/1.1\r\nHost: example.test:80\r\n"));
            b.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: fake\r\n\r\n").await.unwrap()
        };
        let (result, _) =
            tokio::join!(connect(Box::new(a), "example.test:80", "/tunnel?x=1"), peer);
        assert!(result.is_err());
    }
}
