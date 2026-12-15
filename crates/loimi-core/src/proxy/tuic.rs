//! TUIC v5 commands over an established, verified QUIC connection.
use super::transport::{Node, Tunnel};
use quinn::Connection;
use std::{io, net::SocketAddr};
pub(super) struct Heartbeat(tokio::task::JoinHandle<()>);
impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.0.abort();
    }
}
impl Heartbeat {
    pub(super) fn start(keep: Connection) -> Self {
        let heartbeat = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = keep.closed() => break,
                    _ = tokio::time::sleep(super::quic_client::KEEP_ALIVE) => {
                        if keep.send_datagram_wait(vec![5, 4].into()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        Self(heartbeat)
    }
}
pub(super) async fn authenticate(n: &Node, conn: &Connection) -> io::Result<()> {
    let id = n
        .username
        .as_deref()
        .and_then(super::vless::uuid)
        .ok_or(io::ErrorKind::InvalidInput)?;
    let password = n
        .password
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let mut header = [0u8; 50];
    header[0] = 5;
    header[2..18].copy_from_slice(&id);
    conn.export_keying_material(&mut header[18..], &id, password.as_bytes())
        .map_err(|_| io::Error::other("TUIC TLS exporter failed"))?;
    let mut stream = conn.open_uni().await?;
    stream.write_all(&header).await?;
    stream.finish().map_err(io::Error::other)
}
fn connect_header(target: SocketAddr) -> Vec<u8> {
    let mut header = vec![5, 1];
    match target {
        SocketAddr::V4(a) => {
            header.push(1);
            header.extend(a.ip().octets());
        }
        SocketAddr::V6(a) => {
            header.push(2);
            header.extend(a.ip().octets());
        }
    }
    header.extend(target.port().to_be_bytes());
    header
}
pub(super) async fn tcp(conn: Connection, target: SocketAddr) -> io::Result<Box<dyn Tunnel>> {
    let (mut send, recv) = conn.open_bi().await?;
    send.write_all(&connect_header(target)).await?;
    // TUIC has no Connect reply. FIN closes only the sending direction.
    Ok(Box::new(super::quic_client::Tcp {
        inner: tokio::io::join(recv, send),
        _owner: Heartbeat::start(conn),
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[test]
    fn target_vectors() {
        assert_eq!(
            connect_header("192.0.2.1:443".parse().unwrap()),
            [5, 1, 1, 192, 0, 2, 1, 1, 187]
        );
        assert_eq!(
            connect_header("[2001:db8::1]:8080".parse().unwrap()),
            [
                5, 1, 2, 32, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 31, 144
            ]
        );
    }
    #[tokio::test]
    async fn exporter_and_write_half_close() {
        tokio::time::timeout(Duration::from_secs(5), round_trip())
            .await
            .unwrap();
    }
    async fn round_trip() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let mut roots = tokio_rustls::rustls::RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let key = tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer::from(
            cert.signing_key.serialize_der(),
        );
        let config =
            quinn::ServerConfig::with_single_cert(vec![cert.cert.der().clone()], key.into())
                .unwrap();
        let local = "127.0.0.1:0".parse().unwrap();
        let server = quinn::Endpoint::server(config, local).unwrap();
        let mut client = quinn::Endpoint::client(local).unwrap();
        client.set_default_client_config(
            quinn::ClientConfig::with_root_certificates(Arc::new(roots)).unwrap(),
        );
        let dial = client
            .connect(server.local_addr().unwrap(), "localhost")
            .unwrap();
        let (conn, peer) = tokio::join!(dial, async {
            server.accept().await.unwrap().await.unwrap()
        });
        let conn = conn.unwrap();
        let node:Node=serde_json::from_value(serde_json::json!({"name":"test","protocol":"tuic","host":"localhost","port":443,"username":"00010203-0405-0607-0809-0a0b0c0d0e0f","password":"test","cipher":null})).unwrap();
        authenticate(&node, &conn).await.unwrap();
        let auth = peer
            .accept_uni()
            .await
            .unwrap()
            .read_to_end(50)
            .await
            .unwrap();
        let id: [u8; 16] = std::array::from_fn(|i| i as u8);
        let mut expected = [0; 32];
        peer.export_keying_material(&mut expected, &id, b"test")
            .unwrap();
        assert_eq!(auth, [&[5, 0][..], &id, &expected].concat());
        let mut stream = tcp(conn, "192.0.2.1:443".parse().unwrap()).await.unwrap();
        stream.write_all(b"abc").await.unwrap();
        stream.shutdown().await.unwrap();
        let (mut tx, mut rx) = peer.accept_bi().await.unwrap();
        assert_eq!(
            rx.read_to_end(12).await.unwrap(),
            [5, 1, 1, 192, 0, 2, 1, 1, 187, 97, 98, 99]
        );
        tx.write_all(b"reply").await.unwrap();
        tx.finish().unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await.unwrap();
        assert_eq!(reply, b"reply");
    }
}
