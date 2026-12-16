//! Invoked only by the isolated guest runner; no network mutation in this test.
use super::{
    meter::Meter,
    policy::{Action, Network, Policy},
    runtime::send_datagram,
};
use super::{
    quic_client::with_test_root,
    transport::{Node, connect_tcp, connect_udp},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{net::SocketAddr, path::Path, time::Duration};
use tokio::time::{sleep, timeout};

pub(super) async fn exercise(protocol: &str) {
    let host = match std::env::var("LOIMI_QUIC_GUEST").as_deref() {
        Ok("v4") => "192.0.2.1",
        Ok("v6") => "2001:db8:3::1",
        _ => panic!("guest family required"),
    };
    let dir = Path::new("/tmp/loimi-quic-guest");
    std::fs::create_dir(dir).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["proxy.invalid".into()]).unwrap();
    for (file, label, der) in [
        ("cert", "CERTIFICATE", cert.cert.der().as_ref()),
        ("key", "PRIVATE KEY", &cert.signing_key.serialize_der()),
    ] {
        std::fs::write(
            dir.join(file),
            format!(
                "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
                STANDARD.encode(der)
            ),
        )
        .unwrap();
    }
    let mut config = serde_json::json!({"name":"guest","protocol":protocol,"host":host,"port":8443,"interface":"wan0","sni":"proxy.invalid","password":"fixture"});
    if protocol == "tuic" {
        config["username"] = "00010203-0405-0607-0809-0a0b0c0d0e0f".into();
        config["password"] = "test".into();
    }
    let node: Node = serde_json::from_value(config).unwrap();
    let target: SocketAddr = "127.0.0.1:9091".parse().unwrap();
    let limit = Duration::from_secs(5);
    timeout(
        Duration::from_secs(20),
        with_test_root(cert.cert.der().clone(), async {
            let meter = Meter::default();
            let policy =
                Policy::compile(&[], &Action::Node("guest".into()), &[], &["guest".into()])
                    .unwrap();
            let sample = Some(Duration::from_millis(5));
            policy
                .health("guest", Network::Udp, target)
                .record(true, sample);
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = None;
            let mut old = None;
            for (signal, ready, payload) in
                [("start", "ready", "before"), ("change", "changed", "after")]
            {
                std::fs::write(dir.join(signal), []).unwrap();
                while !dir.join(ready).exists() {
                    sleep(Duration::from_millis(10)).await;
                }
                if let Some(ref previous) = old {
                    let health = policy.health("guest", Network::Udp, target);
                    assert!(!send_datagram(previous, b"stale", &meter, Some(&health)).await);
                    assert_eq!(policy.latency("guest", Network::Udp, target), sample);
                }
                let session = connect_udp(Some(&node), target, limit).await.unwrap();
                assert!(send_datagram(&session, payload.as_bytes(), &meter, None).await);
                let mut buf = [0; 64];
                let n = session.recv(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], payload.to_ascii_uppercase().as_bytes());
                old = Some(session);
                let mut next = connect_tcp(Some(&node), target, limit).await.unwrap();
                next.write_all(payload.as_bytes()).await.unwrap();
                next.read_exact(&mut buf[..payload.len()]).await.unwrap();
                assert_eq!(
                    &buf[..payload.len()],
                    payload.to_ascii_uppercase().as_bytes()
                );
                if let Some(mut previous) = stream.replace(next) {
                    let err = previous.write_all(b"stale").await.unwrap_err();
                    assert!(super::egress::withdrawn(&err));
                }
            }
            // No client write: the QUIC driver must wake the pending receive.
            let idle = old.unwrap();
            std::fs::write(dir.join("idle"), []).unwrap();
            let mut stream = stream.unwrap();
            for _ in 0..2 {
                let (mut tcp, mut udp) = ([0; 64], [0; 64]);
                let (read, recv) = timeout(Duration::from_secs(4), async {
                    tokio::join!(stream.read(&mut tcp), idle.recv(&mut udp))
                })
                .await
                .expect("idle TCP and UDP reads did not terminate");
                assert!(super::egress::withdrawn(&read.unwrap_err()));
                assert!(super::egress::withdrawn(&recv.unwrap_err()));
            }
            assert!(super::egress::withdrawn(
                &stream.write_all(b"late").await.unwrap_err()
            ));
            assert!(dir.join("withdrawn").exists());
            assert!(!idle.source_valid());
            assert_eq!(meter.snapshot()["udp_upload_packets"], 2);
            assert_eq!(meter.snapshot()["upload_bytes"], 11);
        }),
    )
    .await
    .unwrap();
}
