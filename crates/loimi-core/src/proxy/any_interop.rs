//! Optional offline interop with anytls/anytls-go fd6167acd6d73b9fa3e607659951847fbc9e6c50.
//! In cmd/server/main.go replace util.GenerateKeyPair with tls.LoadX509KeyPair
//! using LOIMI_CERT and LOIMI_KEY paths. Set LOIMI_ANYTLS_SERVER to the absolute
//! path of that binary and run cargo test -p loimi-core --lib any_interop -- --ignored.
use super::{
    tls,
    transport::{Node, connect_tcp},
};
use std::{
    process::{Child, Command},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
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
async fn two_streams_one_tls_session() {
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
    let addr = TcpListener::bind("127.0.0.1:0")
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
    let gate = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node:Node=serde_json::from_value(serde_json::json!({"protocol":"anytls","name":"go","host":"127.0.0.1","port":gate.local_addr().unwrap().port(),"password":"synthetic","sni":"proxy.invalid"})).unwrap();
    let bridge = async {
        let (mut local, _) = gate.accept().await.unwrap();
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
    });
    timeout(Duration::from_secs(10), async {
        tokio::select! {_=bridge=>panic!("TLS connection closed early"),_=client=>{}}
    })
    .await
    .unwrap();
}
