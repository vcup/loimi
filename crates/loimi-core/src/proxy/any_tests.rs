//! Independent plaintext AnyTLS peer. Exercise the session over fragmented I/O.
use super::any_session::Session;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
use tokio::time::timeout;

async fn receive(peer: &mut DuplexStream) -> (u8, u32, Vec<u8>) {
    loop {
        let command = peer.read_u8().await.unwrap();
        let id = peer.read_u32().await.unwrap();
        let mut data = vec![0; peer.read_u16().await.unwrap() as usize];
        peer.read_exact(&mut data).await.unwrap();
        if command != 0 {
            return (command, id, data);
        }
    }
}

async fn send(peer: &mut DuplexStream, cmd: u8, id: u32, body: &[u8]) {
    peer.write_u8(cmd).await.unwrap();
    peer.write_u32(id).await.unwrap();
    peer.write_u16(body.len() as u16).await.unwrap();
    peer.write_all(body).await.unwrap();
}

async fn handshake(peer: &mut DuplexStream) {
    use sha2::{Digest, Sha256};
    let mut auth = [0; 64];
    peer.read_exact(&mut auth).await.unwrap();
    assert_eq!(auth[..32], Sha256::digest(b"abc")[..]);
    assert_eq!(auth[32..34], [0, 30]);
    assert_eq!(auth[34..], [0; 30]);
    let (command, id, data) = receive(peer).await;
    assert_eq!((command, id), (4, 0));
    let settings = std::str::from_utf8(&data).unwrap();
    assert!(settings.lines().any(|s| s == "v=2"));
    assert!(
        settings
            .lines()
            .any(|s| s.starts_with("client=") && s.contains(env!("CARGO_PKG_VERSION")))
    );
    assert_eq!(receive(peer).await, (1, 1, vec![]));
    assert_eq!(receive(peer).await, (2, 1, vec![1, 192, 0, 2, 1, 1, 187]));
}

#[tokio::test]
async fn fragmented_interleaved_streams_heartbeat_and_fin() {
    timeout(Duration::from_secs(5), async {
        // A three-byte pipe forces splits inside the seven-byte frame header.
        let (io, mut peer) = duplex(3);
        let server = async {
            handshake(&mut peer).await;
            send(&mut peer, 10, 0, b"v=2").await;
            send(&mut peer, 7, 1, b"").await;
            assert_eq!(receive(&mut peer).await, (1, 2, vec![]));
            assert_eq!(
                receive(&mut peer).await,
                (
                    2,
                    2,
                    vec![4, 32, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 80]
                )
            );
            send(&mut peer, 7, 2, b"").await;
            let mut requests = [receive(&mut peer).await, receive(&mut peer).await];
            requests.sort_by_key(|frame| frame.1);
            assert_eq!(requests, [(2, 1, vec![11]), (2, 2, vec![22])]);
            send(&mut peer, 2, 2, b"tw").await;
            send(&mut peer, 0, 0, b"ignored").await;
            send(&mut peer, 8, 0x12345678, b"").await;
            assert_eq!(receive(&mut peer).await, (9, 0x12345678, vec![]));
            send(&mut peer, 2, 1, b"one").await;
            send(&mut peer, 3, 1, b"").await;
            send(&mut peer, 2, 2, b"o").await;
            assert_eq!(receive(&mut peer).await, (3, 2, vec![]));
            send(&mut peer, 5, 0, b"closed").await;
            let _ = peer.read_u8().await;
        };
        let client = async {
            let session = Session::unpadded(Box::new(io), "abc").await.unwrap();
            let mut one = session
                .open("192.0.2.1:443".parse().unwrap())
                .await
                .unwrap();
            let mut two = session
                .clone()
                .open("[2001:db8::1]:80".parse().unwrap())
                .await
                .unwrap();
            one.write_u8(11).await.unwrap();
            two.write_u8(22).await.unwrap();
            let mut first = vec![];
            one.read_to_end(&mut first).await.unwrap();
            assert_eq!(first, b"one");
            let mut second = [0; 3];
            two.read_exact(&mut second).await.unwrap();
            assert_eq!(&second, b"two");
            assert!(!session.closed());
            two.shutdown().await.unwrap();
            while !session.closed() {
                tokio::task::yield_now().await;
            }
            assert!(
                session
                    .open("192.0.2.1:443".parse().unwrap())
                    .await
                    .is_err()
            );
        };
        tokio::join!(client, server);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn v1_without_ack_and_truncated_frame() {
    timeout(Duration::from_secs(5), async {
        let (io, mut peer) = duplex(64);
        let server = async {
            handshake(&mut peer).await;
            assert_eq!(receive(&mut peer).await, (2, 1, vec![1]));
            send(&mut peer, 2, 1, b"x").await;
            // A partial PSH must never reach the application.
            peer.write_all(&[2, 0, 0, 0, 1, 0, 3, 42]).await.unwrap();
            peer.shutdown().await.unwrap();
        };
        let client = async {
            let session = Session::unpadded(Box::new(io), "abc").await.unwrap();
            let mut stream = session
                .open("192.0.2.1:443".parse().unwrap())
                .await
                .unwrap();
            stream.write_u8(1).await.unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), b'x');
            assert!(stream.read_u8().await.is_err());
            while !session.closed() {
                tokio::task::yield_now().await;
            }
        };
        tokio::join!(client, server);
    })
    .await
    .unwrap();
}
