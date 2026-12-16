//! Optional interop with apernet/hysteria 503144aae7d52c82f4ae5e765b9c9a36bfdc9523.
//! Build the following main.go in its core directory with GOWORK=off go build -o hy-server main.go.
//! Set LOIMI_HY_SERVER to its absolute path and run cargo test -p loimi-core --lib hy_interop -- --ignored.
//! package main
//! import ("crypto/tls";"log";"net";"os";"github.com/apernet/hysteria/core/v2/server")
//! type auth struct{}
//! func (auth) Authenticate(_ net.Addr, password string, _ uint64)(bool,string){return password=="fixture","local"}
//! func main(){
//! cert,e:=tls.LoadX509KeyPair(os.Args[1],os.Args[2]);if e!=nil{log.Fatal(e)}
//! sock,e:=net.ListenPacket("udp",os.Args[3]);if e!=nil{log.Fatal(e)}
//! s,e:=server.NewServer(&server.Config{Conn:sock,TLSConfig:server.TLSConfig{Certificates:[]tls.Certificate{cert}},Authenticator:auth{}});if e!=nil{log.Fatal(e)}
//! if e=os.WriteFile(os.Args[4],[]byte(sock.LocalAddr().String()),0600);e!=nil{log.Fatal(e)}
//! log.Fatal(s.Serve())
//! }
use super::{
    quic_client,
    transport::{Node, connect_tcp, connect_udp},
};
use std::{
    process::{Child, Command},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket},
    time::{sleep, timeout},
};
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
// Use a dedicated waker: the surrounding timeout must not re-poll a stuck read
// and accidentally make a missing wakeup look like a successful withdrawal.
pub(super) async fn check_tcp_withdrawal(stream: &mut dyn super::transport::Tunnel) {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        task::{Context, Wake, Waker},
    };
    struct Signal(AtomicBool);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let signal = Arc::new(Signal(AtomicBool::new(false)));
    let waker = Waker::from(signal.clone());
    let mut buf = [0];
    {
        let mut read = std::pin::pin!(stream.read(&mut buf));
        assert!(
            read.as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        signal.0.store(false, Ordering::SeqCst);
        quic_client::withdraw_test_source();
        assert!(signal.0.load(Ordering::SeqCst), "pending read not woken");
        assert!(super::egress::withdrawn(&read.await.unwrap_err()));
    }
    assert!(super::egress::withdrawn(
        &stream.write(b"stale").await.unwrap_err()
    ));
}

#[tokio::test]
#[ignore = "requires the official Hysteria Go core with test certificate inputs"]
async fn official_go_tcp_udp() {
    if std::env::var_os("LOIMI_QUIC_GUEST").is_some() {
        return super::quic_guest::exercise("hysteria2").await;
    }
    for ip in [
        std::net::Ipv4Addr::LOCALHOST.into(),
        std::net::Ipv6Addr::LOCALHOST.into(),
    ] {
        exercise_node(ip).await;
    }
}

async fn exercise_node(ip: std::net::IpAddr) {
    let bin = std::path::PathBuf::from(std::env::var_os("LOIMI_HY_SERVER").unwrap());
    let dir = tempfile::tempdir_in(bin.parent().unwrap()).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["proxy.invalid".into()]).unwrap();
    let pem = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    let encode = |name: &str, der: &[u8]| {
        use base64::{Engine, engine::general_purpose::STANDARD};
        format!(
            "-----BEGIN {name}-----\n{}\n-----END {name}-----\n",
            STANDARD.encode(der)
        )
    };
    std::fs::write(&pem, encode("CERTIFICATE", cert.cert.der())).unwrap();
    std::fs::write(
        &key,
        encode("PRIVATE KEY", &cert.signing_key.serialize_der()),
    )
    .unwrap();
    let ready = dir.path().join("addr");
    let mut server = Server(
        Command::new(bin)
            .arg(pem)
            .arg(key)
            .arg(std::net::SocketAddr::new(ip, 0).to_string())
            .arg(&ready)
            .spawn()
            .unwrap(),
    );
    let limit = Duration::from_secs(4);
    timeout(
        Duration::from_secs(15),
        quic_client::with_test_root(cert.cert.der().clone(), async {
            let addr = loop {
                assert!(server.0.try_wait().unwrap().is_none());
                if let Some(addr) = std::fs::read_to_string(&ready)
                    .ok()
                    .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
                {
                    break addr;
                }
                sleep(Duration::from_millis(10)).await;
            };
            assert_eq!(addr.ip(), ip);
            let mut node: Node = serde_json::from_value(serde_json::json!({
"protocol":"hysteria2","name":"fixture","host":ip,"port":addr.port(),
"password":"fixture","sni":"proxy.invalid","alpn":["h3"]}))
            .unwrap();
            node.validate().unwrap();
            for ip in ["127.0.0.1:0", "[::1]:0"] {
                let mut bound = node.clone();
                bound.interface = Some("lo".into());
                let listener = TcpListener::bind(ip).await.unwrap();
                let mut stream = connect_tcp(Some(&bound), listener.local_addr().unwrap(), limit)
                    .await
                    .unwrap();
                stream.write_all(b"hello").await.unwrap();
                let (mut peer, source) = listener.accept().await.unwrap();
                assert!(source.ip().is_loopback());
                let mut data = [0; 4096];
                peer.read_exact(&mut data[..5]).await.unwrap();
                assert_eq!(&data[..5], b"hello");
                peer.write_all(b"world").await.unwrap();
                stream.read_exact(&mut data[..5]).await.unwrap();
                assert_eq!(&data[..5], b"world");
                check_tcp_withdrawal(&mut *stream).await;
                let socket = UdpSocket::bind(ip).await.unwrap();
                let target = socket.local_addr().unwrap();
                let session = connect_udp(Some(&bound), target, limit).await.unwrap();
                // The pinned Go parser requires a nonempty payload. Verify
                // that the next valid datagram still reaches this same session.
                assert_eq!(session.send(&[]).await.unwrap(), 0);
                assert!(
                    timeout(Duration::from_millis(250), socket.recv_from(&mut data))
                        .await
                        .is_err()
                );
                for payload in [&b"packet"[..], &[42; 2000]] {
                    session.send(payload).await.unwrap();
                    let (n, source) = socket.recv_from(&mut data).await.unwrap();
                    assert!(source.ip().is_loopback());
                    assert_eq!(&data[..n], payload);
                    data[0] ^= 1;
                    if n == 2000 {
                        socket.send_to(&data[..n], source).await.unwrap();
                        let mut short = [7; 16];
                        let error = timeout(Duration::from_secs(3), session.recv(&mut short))
                            .await
                            .unwrap()
                            .unwrap_err();
                        assert_eq!(error.raw_os_error(), Some(libc::EMSGSIZE));
                        assert_eq!(short, [7; 16]);
                    }
                    socket.send_to(&data[..n], source).await.unwrap();
                    let mut reply = [0; 4096];
                    let len = session.recv(&mut reply).await.unwrap();
                    assert_eq!(&reply[..len], &data[..n]);
                }
                assert!(session.source_valid());
                quic_client::withdraw_test_source();
                assert_eq!(
                    session.send(b"stale").await.unwrap_err().kind(),
                    std::io::ErrorKind::AddrNotAvailable
                );
                assert!(!session.source_valid());
                let fresh = connect_udp(Some(&bound), target, limit).await.unwrap();
                assert!(fresh.source_valid());
                fresh.send(b"retry").await.unwrap();
                let (n, source) = socket.recv_from(&mut data).await.unwrap();
                assert!(source.ip().is_loopback());
                assert_eq!(&data[..n], b"retry");
                socket.send_to(b"restored", source).await.unwrap();
                let n = fresh.recv(&mut data).await.unwrap();
                assert_eq!(&data[..n], b"restored");
                assert!(!session.source_valid());
            }
            node.password = Some("wrong".into());
            let denied = connect_udp(Some(&node), "127.0.0.1:53".parse().unwrap(), limit).await;
            assert!(matches!(denied,Err(e) if e.kind()==std::io::ErrorKind::PermissionDenied));
        }),
    )
    .await
    .unwrap();
}
