//! Loopback interop with github.com/sagernet/sing-quic/tuic v0.5.3.
//! From the repository root with the pinned Go modules cached:
//! `mkdir -p target/tuic-go`
//! `GOWORK=off GOPROXY=off go -C harness/product/tuic-loopback build -mod=readonly -o ../../../target/tuic-go/dual-server .`
//! `export LOIMI_TUIC_SERVER="$PWD/target/tuic-go/dual-server"`
//! The fixture accepts certificate and key PEM paths, then the loopback endpoint.
//! Use net.ListenPacket("udp", os.Args[3]) and print the bound address.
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
#[ignore = "requires the dual-stack sing-quic fixture"]
async fn sing_quic_tuic_tcp_native_udp() {
    if std::env::var_os("LOIMI_QUIC_GUEST").is_some() {
        return super::quic_guest::exercise("tuic").await;
    }
    for ip in [
        std::net::Ipv4Addr::LOCALHOST.into(),
        std::net::Ipv6Addr::LOCALHOST.into(),
    ] {
        exercise_node(ip).await;
    }
}

async fn exercise_node(ip: std::net::IpAddr) {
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
            .arg(SocketAddr::new(ip, 0).to_string())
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
    assert_eq!(addr.ip(), ip);
    let node:Node=serde_json::from_value(serde_json::json!({"name":"tuic","protocol":"tuic","interface":"lo","host":ip,"port":addr.port(),"username":"00010203-0405-0607-0809-0a0b0c0d0e0f","password":"test","sni":"localhost","alpn":["h3"]})).unwrap();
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
                // Keep the original EOF check above; use a live peer for the blocked read.
                let mut live = connect_tcp(
                    Some(&node),
                    gate.local_addr().unwrap(),
                    Duration::from_secs(3),
                )
                .await
                .unwrap();
                live.write_all(b"ping").await.unwrap();
                let (mut peer, _) = gate.accept().await.unwrap();
                peer.read_exact(&mut b[..4]).await.unwrap();
                assert_eq!(&b[..4], b"ping");
                peer.write_all(b"pong").await.unwrap();
                live.read_exact(&mut b[..4]).await.unwrap();
                assert_eq!(&b[..4], b"pong");
                super::hy_interop::check_tcp_withdrawal(&mut *live).await;
                let u = UdpSocket::bind(target).await.unwrap();
                let s = connect_udp(Some(&node), u.local_addr().unwrap(), Duration::from_secs(3))
                    .await
                    .unwrap();
                for i in 0..=32u8 {
                    let payload = vec![i; 1232];
                    s.send(&payload).await.unwrap();
                    let mut b = [0; 2048];
                    let (n, a) = timeout(Duration::from_secs(3), u.recv_from(&mut b))
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(&b[..n], payload);
                    if i == 0 {
                        u.send_to(&b[..n], a).await.unwrap();
                        let mut short = [7; 16];
                        let error = timeout(Duration::from_secs(3), s.recv(&mut short))
                            .await
                            .unwrap()
                            .unwrap_err();
                        assert_eq!(error.raw_os_error(), Some(libc::EMSGSIZE));
                        assert_eq!(short, [7; 16]);
                        // The loopback peer reads one reply per request.
                        continue;
                    }
                    u.send_to(&b[..n], a).await.unwrap();
                    let n = timeout(Duration::from_secs(3), s.recv(&mut b))
                        .await
                        .unwrap()
                        .unwrap();
                    assert_eq!(&b[..n], payload);
                }
                assert!(s.source_valid());
                super::quic_client::withdraw_test_source();
                assert_eq!(
                    s.send(b"stale").await.unwrap_err().kind(),
                    std::io::ErrorKind::AddrNotAvailable
                );
                assert!(!s.source_valid());

                let fresh =
                    connect_udp(Some(&node), u.local_addr().unwrap(), Duration::from_secs(3))
                        .await
                        .unwrap();
                assert!(fresh.source_valid());
                fresh.send(b"renewed").await.unwrap();
                let mut buf = [0; 64];
                let (n, peer) = u.recv_from(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], b"renewed");
                u.send_to(b"new reply", peer).await.unwrap();
                let n = fresh.recv(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], b"new reply");
                assert!(!s.source_valid());
            }
        }),
    )
    .await
    .unwrap();
}
