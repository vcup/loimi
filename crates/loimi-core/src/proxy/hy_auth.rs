//! Hysteria 2 authenticates the existing QUIC connection over HTTP/3.
use super::transport::Node;
use http::{HeaderValue, Request, Response};
use std::io;

fn request(password: Option<&str>) -> io::Result<Request<()>> {
    let password = password
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut auth = HeaderValue::from_str(password).map_err(|_| io::ErrorKind::InvalidInput)?;
    auth.set_sensitive(true);
    Request::post("https://hysteria/auth")
        .header("hysteria-auth", auth)
        .header("hysteria-cc-rx", "0")
        .body(())
        .map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn accepted(response: &Response<()>) -> io::Result<bool> {
    if response.status().as_u16() != 233 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut flags = response.headers().get_all("hysteria-udp").iter();
    match (flags.next().map(|v| v.as_bytes()), flags.next()) {
        (Some(b"true"), None) => Ok(true),
        (None | Some(b"false"), None) => Ok(false),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

pub(super) async fn authenticate(n: &Node, conn: &quinn::Connection) -> io::Result<bool> {
    let req = request(n.password.as_deref())?;
    let (mut driver, mut sender) = h3::client::new(h3_quinn::Connection::new(conn.clone()))
        .await
        .map_err(io::Error::other)?;
    let auth = async {
        let mut stream = sender.send_request(req).await.map_err(io::Error::other)?;
        stream.finish().await.map_err(io::Error::other)?;
        let response = stream.recv_response().await.map_err(io::Error::other)?;
        accepted(&response)
    };
    let udp = tokio::select! {
    res=auth=>res?,
    _ =driver.wait_idle()=>return Err(io::ErrorKind::ConnectionAborted.into()),
    };
    // Dropping the last SendRequest closes the connection, including raw proxy streams.
    tokio::spawn(async move {
        let _ = driver.wait_idle().await;
        drop(sender);
    });
    Ok(udp)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_fields_and_redaction() {
        let req = request(Some("test-secret")).unwrap();
        assert_eq!(req.method(), "POST");
        assert_eq!(req.uri(), "https://hysteria/auth");
        assert_eq!(req.headers()["hysteria-auth"], "test-secret");
        assert_eq!(req.headers()["hysteria-cc-rx"], "0");
        assert!(!format!("{req:?}").contains("test-secret"));
        for password in [None, Some(""), Some("a\r\nb"), Some(" a")] {
            assert!(request(password).is_err())
        }
    }
    #[test]
    fn only_233_and_explicit_udp() {
        for status in [200, 204, 302, 403, 500] {
            assert_eq!(
                accepted(&Response::builder().status(status).body(()).unwrap())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
        }
        let mut response = Response::builder().status(233).body(()).unwrap();
        assert!(!accepted(&response).unwrap());
        response
            .headers_mut()
            .insert("hysteria-udp", HeaderValue::from_static("true"));
        assert!(accepted(&response).unwrap());
        response
            .headers_mut()
            .append("hysteria-udp", HeaderValue::from_static("false"));
        assert!(accepted(&response).is_err());
    }
}
