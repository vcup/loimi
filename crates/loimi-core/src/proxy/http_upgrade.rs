//! HTTP/1.1 Upgrade switches directly to a raw byte stream after the 101.
use super::{transport::Tunnel, websocket};
use std::io::{self, ErrorKind};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const LIMIT: usize = 8192;

pub(super) async fn connect(
    mut socket: Box<dyn Tunnel>,
    host: &str,
    path: &str,
) -> io::Result<Box<dyn Tunnel>> {
    if host.len().saturating_add(path.len()) > LIMIT - 128
        || !host
            .bytes()
            .chain(path.bytes())
            .all(|b| b.is_ascii_graphic())
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    websocket::validate(host, path)?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n"
    );
    socket.write_all(request.as_bytes()).await?;
    socket.flush().await?;
    // Retain any bytes read beyond the final CRLF for the protocol handshake.
    let mut stream = BufReader::new(socket);
    let mut header = Vec::new();
    loop {
        let bytes = stream.fill_buf().await?;
        if bytes.is_empty() {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        let count = bytes
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| i + 1);
        if header.len() + count > LIMIT {
            return Err(ErrorKind::InvalidData.into());
        }
        header.extend_from_slice(&bytes[..count]);
        stream.consume(count);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    validate_response(&header)?;
    Ok(Box::new(stream))
}

fn validate_response(bytes: &[u8]) -> io::Result<()> {
    let invalid = ErrorKind::InvalidData;
    let mut lines = std::str::from_utf8(bytes)
        .map_err(|_| invalid)?
        .split("\r\n");
    let status = lines.next().ok_or(invalid)?;
    if !status.starts_with("HTTP/1.1 101 ") || status.bytes().any(|b| b.is_ascii_control()) {
        return Err(invalid.into());
    }
    let mut connection = false;
    let mut upgrade = false;
    for line in lines {
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(invalid)?;
        let name = http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid)?;
        http::HeaderValue::from_bytes(value.as_bytes()).map_err(|_| invalid)?;
        let value = value.trim_matches([' ', '\t']);
        match name {
            http::header::CONNECTION => {
                for token in value.split(',') {
                    let token = token.trim_matches([' ', '\t']);
                    if token.eq_ignore_ascii_case("upgrade") && !connection {
                        connection = true;
                    } else if !token.eq_ignore_ascii_case("keep-alive") {
                        return Err(invalid.into());
                    }
                }
            }
            http::header::UPGRADE if !upgrade && value.eq_ignore_ascii_case("websocket") => {
                upgrade = true
            }
            http::header::UPGRADE
            | http::header::CONTENT_LENGTH
            | http::header::TRANSFER_ENCODING => return Err(invalid.into()),
            _ => {}
        }
    }
    if !upgrade || !connection {
        return Err(invalid.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, duplex};
    #[tokio::test]
    async fn preserves_raw_stream() {
        let (client, mut server) = duplex(1024);
        let peer = async {
            let expected=b"GET /x?q=1 HTTP/1.1\r\nHost: test.invalid\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n";
            let mut got = [0; 1024];
            let n = server.read(&mut got).await.unwrap();
            assert_eq!(&got[..n], expected);
            server.write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: keep-alive, UpGrade\r\nUpgrade: WebSocket\r").await.unwrap();
            tokio::task::yield_now().await;
            server.write_all(b"\n\r\nhello").await.unwrap();
            assert_eq!(server.read_u8().await.unwrap(), 42);
        };
        let dial = async {
            let mut stream = connect(Box::new(client), "test.invalid", "/x?q=1")
                .await
                .unwrap();
            let mut bytes = [0; 5];
            stream.read_exact(&mut bytes).await.unwrap();
            assert_eq!(&bytes, b"hello");
            stream.write_all(&[42]).await.unwrap();
        };
        tokio::join!(peer, dial);
    }
    #[tokio::test]
    async fn rejects_bad_requests_and_headers() {
        for (host, path) in [
            ("a\r\nx:1", "/"),
            ("a", "/x\nX:1"),
            ("a", "/a b"),
            ("u@host", "/"),
        ] {
            let (client, mut server) = duplex(512);
            assert!(connect(Box::new(client), host, path).await.is_err());
            assert_eq!(server.read(&mut [0]).await.unwrap(), 0);
        }
        for response in [
            "HTTP/1.1 1010 OK\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
            "HTTP/1.1 101 OK\r\nUpgrade: websocket\r\n\r\n",
            "HTTP/1.1 101 OK\r\nConnection: Upgrade\r\nUpgrade: other\r\n\r\n",
            "HTTP/1.1 101 OK\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nTransfer-Encoding: chunked\r\n\r\n",
            "truncated",
            &"x".repeat(LIMIT + 1),
        ] {
            let (client, mut server) = duplex(LIMIT + 8);
            server.write_all(response.as_bytes()).await.unwrap();
            server.shutdown().await.unwrap();
            assert!(
                connect(Box::new(client), "test.invalid", "/")
                    .await
                    .is_err()
            );
        }
    }
}
