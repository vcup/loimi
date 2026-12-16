//! Loopback interop with github.com/sagernet/sing-quic/tuic v0.5.3.
//! Set LOIMI_TUIC_SERVER to the absolute path of target/tuic-go/server.
//! The fixture accepts certificate and key PEM paths and prints its bound address.
//! Run `cargo test --offline -p loimi-core --lib tuic_interop -- --ignored`.
use super::{
    quic_client::with_test_root,
    transport::{Node, connect_tcp, connect_udp},
};
use std::{
    net::SocketAddr,
    process::{Child, Command},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket},
    time::{sleep, timeout},
};
struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[tokio::test]
#[ignore = "requires target/tuic-go/server"]
async fn sing_quic_tuic_tcp_native_udp() {
    let bin = std::env::var_os("LOIMI_TUIC_SERVER").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cp = dir.path().join("cert.pem");
    let kp = dir.path().join("key.pem");
    let pem = |label: &str, b: &[u8]| {
        format!(
            "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b)
        )
    };
    std::fs::write(&cp, pem("CERTIFICATE", cert.cert.der())).unwrap();
    std::fs::write(&kp, pem("PRIVATE KEY", &cert.signing_key.serialize_der())).unwrap();
    let ready = dir.path().join("address");
    let mut child = Guard(
        Command::new(bin)
            .arg(cp)
            .arg(kp)
            .stdout(std::fs::File::create(&ready).unwrap())
            .spawn()
            .unwrap(),
    );
    let addr: SocketAddr = timeout(Duration::from_secs(5), async {
        loop {
            assert!(child.0.try_wait().unwrap().is_none(), "fixture exited");
            let line = std::fs::read_to_string(&ready).unwrap();
            if line.ends_with('\n') {
                break line.trim().parse().unwrap();
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(addr.ip().is_loopback());
    let node:Node=serde_json::from_value(serde_json::json!({"name":"tuic","protocol":"tuic","host":"127.0.0.1","port":addr.port(),"username":"00010203-0405-0607-0809-0a0b0c0d0e0f","password":"test","sni":"localhost","alpn":["h3"]})).unwrap();
    node.validate().unwrap();
    timeout(
        Duration::from_secs(10),
        with_test_root(cert.cert.der().clone(), async {
            for target in ["127.0.0.1:0", "[::1]:0"] {
                let gate = TcpListener::bind(target).await.unwrap();
                let mut c = connect_tcp(
                    Some(&node),
                    gate.local_addr().unwrap(),
                    Duration::from_secs(3),
                )
                .await
                .unwrap();
                c.write_all(b"tuic tcp").await.unwrap();
                let (mut p, _) = gate.accept().await.unwrap();
                let mut b = [0; 8];
                p.read_exact(&mut b).await.unwrap();
                assert_eq!(&b, b"tuic tcp");
                p.write_all(b"reply").await.unwrap();
                p.shutdown().await.unwrap();
                let mut r = Vec::new();
                c.read_to_end(&mut r).await.unwrap();
                assert_eq!(r, b"reply");
                let u = UdpSocket::bind(target).await.unwrap();
                let s = connect_udp(Some(&node), u.local_addr().unwrap(), Duration::from_secs(3))
                    .await
                    .unwrap();
                for i in 0..32u8 {
                    let payload = vec![i; 1232];
                    s.send(&payload).await.unwrap();
                    let mut b = [0; 2048];
                    let (n, a) = timeout(Duration::from_secs(3), u.recv_from(&mut b))
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(&b[..n], payload);
                    u.send_to(&b[..n], a).await.unwrap();
                    let n = timeout(Duration::from_secs(3), s.recv(&mut b))
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(&b[..n], payload);
                }
            }
        }),
    )
    .await
    .unwrap();
}
