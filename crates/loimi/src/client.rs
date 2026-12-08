use loimi_core::Error;
use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

pub fn status(address: SocketAddr, token: &str) -> Result<Value, Error> {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    write!(stream, "GET /api/v1/status HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n")
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    let mut bytes = Vec::new();
    stream
        .take(MAX_RESPONSE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::new("client_http", error.to_string()))?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(Error::new("client_http", "status response exceeds 1 MiB"));
    }
    let separator = bytes
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| Error::new("client_http", "malformed HTTP response"))?;
    let (header_bytes, body) = bytes.split_at(separator + 4);
    let headers = std::str::from_utf8(header_bytes)
        .map_err(|_| Error::new("client_http", "HTTP headers are not UTF-8"))?;
    let body = decode_body(headers, body)?;
    let text = String::from_utf8(body)
        .map_err(|_| Error::new("client_http", "status response is not UTF-8"))?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    let payload: Value = serde_json::from_str(&text)
        .map_err(|error| Error::new("client_json", error.to_string()))?;
    if status != "200" {
        return Err(Error::new(
            "client_status",
            format!(
                "HTTP {status}: {}",
                payload
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("request failed")
            ),
        ));
    }
    Ok(payload)
}

fn decode_body(headers: &str, body: &[u8]) -> Result<Vec<u8>, Error> {
    let mut content_length = None;
    let mut chunked = false;
    for line in headers.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value
                .split(',')
                .any(|encoding| encoding.trim().eq_ignore_ascii_case("chunked"));
        } else if name.eq_ignore_ascii_case("content-length") {
            content_length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| Error::new("client_http", "invalid Content-Length"))?,
            );
        }
    }
    if chunked {
        return decode_chunked(body);
    }
    if let Some(length) = content_length {
        if body.len() < length {
            return Err(Error::new("client_http", "short HTTP response body"));
        }
        return Ok(body[..length].to_vec());
    }
    Ok(body.to_vec())
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, Error> {
    let mut offset = 0_usize;
    let mut decoded = Vec::new();
    loop {
        let line_end = body
            .get(offset..)
            .and_then(|remaining| remaining.windows(2).position(|window| window == b"\r\n"))
            .map(|relative_end| offset + relative_end)
            .ok_or_else(|| Error::new("client_http", "malformed chunk header"))?;
        let line = std::str::from_utf8(&body[offset..line_end])
            .map_err(|_| Error::new("client_http", "invalid chunk size"))?;
        let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| Error::new("client_http", "invalid chunk size"))?;
        offset = line_end + 2;
        if size == 0 {
            return Ok(decoded);
        }
        let end = offset
            .checked_add(size)
            .filter(|end| {
                body.get(*end..)
                    .is_some_and(|tail| tail.starts_with(b"\r\n"))
            })
            .ok_or_else(|| Error::new("client_http", "truncated chunk body"))?;
        if decoded.len().checked_add(size) > Some(MAX_RESPONSE_BYTES) {
            return Err(Error::new("client_http", "status response exceeds 1 MiB"));
        }
        decoded.extend_from_slice(&body[offset..end]);
        offset = end + 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_multiple_chunked_body_segments() {
        let body =
            decode_chunked(b"a\r\n0123456789\r\n4;extension=value\r\ntest\r\n0\r\n\r\n").unwrap();
        assert_eq!(body, b"0123456789test");
    }

    #[test]
    fn decodes_chunked_response_headers_and_body() {
        let headers = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        let body = decode_body(headers, b"2\r\n{}\r\n0\r\n\r\n").unwrap();
        assert_eq!(body, b"{}");
    }
}
