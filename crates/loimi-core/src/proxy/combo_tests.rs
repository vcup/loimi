use super::transport::{Node, connect_tcp, connect_udp};
use futures::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::{Duration, timeout},
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
    },
};
const LIMIT: Duration = Duration::from_secs(4);
async fn fixture() -> (TcpListener, Node) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node=serde_json::from_value(serde_json::json!({"name":"fixture","host":"127.0.0.1","port":listener.local_addr().unwrap().port(),"protocol":"vless","password":"00010203-0405-0607-0809-0a0b0c0d0e0f","tls":false,"ws_host":"edge.invalid","ws_path":"/relay?id=7"})).unwrap();
    (listener, node)
}
async fn peer(listener: TcpListener, suffix: &[u8], replies: &[&[u8]]) {
    let (socket, _) = listener.accept().await.unwrap();
    let mut ws = accept_hdr_async(socket, |req: &Request, res: Response| {
        assert_eq!(req.headers()["host"], "edge.invalid");
        assert_eq!(req.uri().path_and_query().unwrap().as_str(), "/relay?id=7");
        Ok(res)
    })
    .await
    .unwrap();
    let mut expected = vec![0];
    expected.extend(0..16);
    expected.push(0);
    expected.extend(suffix);
    let mut got = Vec::new();
    while got.len() < expected.len() {
        let Message::Binary(chunk) = ws.next().await.unwrap().unwrap() else {
            panic!("binary message expected")
        };
        got.extend_from_slice(&chunk);
    }
    assert_eq!(got, expected);
    for reply in replies {
        ws.send(Message::binary(reply.to_vec())).await.unwrap();
    }
}
#[tokio::test]
async fn vless_ws_tcp() {
    let (listener, node) = fixture().await;
    let client = async {
        let mut s = connect_tcp(Some(&node), "192.0.2.1:443".parse().unwrap(), LIMIT)
            .await
            .unwrap();
        s.write_all(b"hi").await.unwrap();
        s.flush().await.unwrap();
        let mut reply = [0; 3];
        s.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"yes");
    };
    let server = peer(
        listener,
        &[1, 1, 187, 1, 192, 0, 2, 1, 104, 105],
        &[b"\x00", b"\x02abyes"],
    );
    timeout(LIMIT, async { tokio::join!(client, server) })
        .await
        .unwrap();
}
#[tokio::test]
async fn vless_ws_udp() {
    let (listener, node) = fixture().await;
    let client = async {
        let s = connect_udp(Some(&node), "[2001:db8::1]:53".parse().unwrap(), LIMIT)
            .await
            .unwrap();
        s.send(b"hi").await.unwrap();
        s.send(b"!").await.unwrap();
        let mut buf = [0; 16];
        for expected in [&b"one"[..], b"two"] {
            let n = s.recv(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], expected);
        }
    };
    let server = peer(
        listener,
        &[
            2, 0, 53, 3, 0x20, 1, 13, 184, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 104, 105, 0,
            1, 33,
        ],
        &[b"\x00\x00\x00", b"\x03one\x00\x03two"],
    );
    timeout(LIMIT, async { tokio::join!(client, server) })
        .await
        .unwrap();
}
