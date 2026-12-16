//! Optional offline interop with anytls/anytls-go fd6167acd6d73b9fa3e607659951847fbc9e6c50.
//! In cmd/server/main.go replace util.GenerateKeyPair with tls.LoadX509KeyPair
//! using LOIMI_CERT and LOIMI_KEY paths. Set LOIMI_ANYTLS_SERVER to the absolute
//! path of that binary and run cargo test -p loimi-core --lib any_interop -- --ignored.
use super::{
    tls,
    transport::{Node, connect_tcp, connect_udp},
};
use std::{
    process::{Child, Command},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    time::{sleep, timeout},
};
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[tokio::test]
#[ignore = "requires the official Go server with test certificate inputs"]
async fn tcp_and_udp_share_one_tls_session() {
    for ip in [
        std::net::Ipv4Addr::LOCALHOST.into(),
        std::net::Ipv6Addr::LOCALHOST.into(),
    ] {
        exercise_node(ip).await;
    }
}

async fn exercise_node(ip: std::net::IpAddr) {
    let bin = std::path::PathBuf::from(std::env::var_os("LOIMI_ANYTLS_SERVER").unwrap());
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
    let addr = TcpListener::bind((ip, 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let mut server = Server(
        Command::new(bin)
            .args(["-l", &addr.to_string(), "-p", "synthetic"])
            .env("LOIMI_CERT", pem)
            .env("LOIMI_KEY", key)
            .spawn()
            .unwrap(),
    );
    let gate = TcpListener::bind((ip, 0)).await.unwrap();
    let node:Node=serde_json::from_value(serde_json::json!({"protocol":"anytls","name":"go","host":ip,"port":gate.local_addr().unwrap().port(),"password":"synthetic","sni":"proxy.invalid"})).unwrap();
    let bridge = async {
        let (mut local, source) = gate.accept().await.unwrap();
        assert_eq!(source.ip(), ip);
        assert_eq!(local.local_addr().unwrap().ip(), ip);
        // Only one TLS connection can reach the Go server.
        drop(gate);
        let mut remote = loop {
            assert!(server.0.try_wait().unwrap().is_none());
            match TcpStream::connect(addr).await {
                Ok(s) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    sleep(Duration::from_millis(10)).await
                }
                Err(e) => panic!("{e}"),
            }
        };
        assert_eq!(remote.peer_addr().unwrap(), addr);
        assert_eq!(remote.local_addr().unwrap().ip(), ip);
        tokio::io::copy_bidirectional(&mut local, &mut remote)
            .await
            .unwrap();
    };
    let client = tls::with_test_root(cert.cert.der().clone(), async {
        for ip in ["127.0.0.1:0", "[::1]:0"] {
            let target = TcpListener::bind(ip).await.unwrap();
            let mut stream = connect_tcp(
                Some(&node),
                target.local_addr().unwrap(),
                Duration::from_secs(4),
            )
            .await
            .unwrap();
            stream.write_all(b"hello").await.unwrap();
            let (mut peer, source) = target.accept().await.unwrap();
            assert!(source.ip().is_loopback());
            let mut data = [0; 5];
            peer.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"hello");
            peer.write_all(b"world").await.unwrap();
            stream.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"world");
            stream.shutdown().await.unwrap();
        }
        // Keep both UDP streams live and reply in reverse destination order.
        let mut flows = Vec::new();
        for (ip, tag) in [("127.0.0.1:0", 4u8), ("[::1]:0", 6u8)] {
            let target = UdpSocket::bind(ip).await.unwrap();
            let dest = target.local_addr().unwrap();
            let session = connect_udp(Some(&node), dest, Duration::from_secs(4))
                .await
                .unwrap();
            flows.push((target, session, tag));
        }
        // The address-family tag adds one byte to each datagram.
        let packets: Vec<_> = (0..32u8).map(|i| [i; 1231]).collect();
        for payload in [&b"one"[..], b"another\x00packet"]
            .into_iter()
            .chain(packets.iter().map(|p| p.as_slice()))
        {
            for (_, session, tag) in &flows {
                let request = [&[*tag][..], payload].concat();
                assert_eq!(session.send(&request).await.unwrap(), request.len());
            }
            let mut buf = [0u8; 2048];
            for (target, _, tag) in flows.iter().rev() {
                let (n, peer) = target.recv_from(&mut buf).await.unwrap();
                assert!(peer.ip().is_loopback());
                assert_eq!(peer.is_ipv4(), *tag == 4);
                assert_eq!(&buf[..n], [&[*tag][..], payload].concat());
                buf[0] |= 0x80;
                target.send_to(&buf[..n], peer).await.unwrap();
            }
            for (_, session, tag) in &flows {
                let n = session.recv(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], [&[*tag | 0x80][..], payload].concat());
            }
        }
    });
    timeout(Duration::from_secs(10), async {
        tokio::select! {_=bridge=>panic!("TLS connection closed early"),_=client=>{}}
    })
    .await
    .unwrap();
}
