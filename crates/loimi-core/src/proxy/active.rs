//! Measure an application response through the same dialer as a client flow.
use super::transport::{Node, connect_tcp, connect_udp};
use hickory_net::proto::{
    op::{Message, MessageType, Query, ResponseCode},
    rr::{DNSClass, Name, RecordType},
};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    time::{Instant, timeout},
};

type Sample = Result<Duration, &'static str>;

fn connect_error(error: std::io::Error) -> &'static str {
    if super::egress::withdrawn(&error) {
        return "source-withdrawn";
    }
    if super::transport::relay_port_unavailable(&error) {
        return "relay-port-unavailable";
    }
    if super::transport::endpoint_denied(&error) {
        return "endpoint-denied";
    }
    if error.kind() == std::io::ErrorKind::TimedOut {
        "timeout"
    } else {
        "connect"
    }
}

async fn measure(
    limit: Duration,
    operation: impl Future<Output = Result<(), &'static str>>,
) -> Sample {
    let start = Instant::now();
    timeout(limit, operation).await.map_err(|_| "timeout")??;
    Ok(start.elapsed())
}

pub(super) async fn http(node: &Node, target: SocketAddr, limit: Duration) -> Sample {
    measure(limit, async {
        let mut tunnel = connect_tcp(Some(node), target, limit)
            .await
            .map_err(connect_error)?;
        http_exchange(&mut tunnel, target).await
    })
    .await
}

async fn http_exchange(
    tunnel: &mut impl super::transport::Tunnel,
    target: SocketAddr,
) -> Result<(), &'static str> {
    let request = format!("GET / HTTP/1.1\r\nHost: {target}\r\nConnection: close\r\n\r\n");
    tunnel.write_all(request.as_bytes()).await.map_err(|e| {
        if super::egress::withdrawn(&e) {
            "source-withdrawn"
        } else {
            "write"
        }
    })?;
    super::transport::read_http_success(tunnel)
        .await
        .map_err(|e| {
            if super::egress::withdrawn(&e) {
                "source-withdrawn"
            } else {
                "invalid-response"
            }
        })
}

pub(super) async fn dns(node: &Node, target: SocketAddr, limit: Duration) -> Sample {
    let mut sent = false;
    let result = measure(limit, async {
        let session = connect_udp(Some(node), target, limit)
            .await
            .map_err(connect_error)?;
        let mut query = Message::query();
        query.metadata.recursion_desired = true;
        query
            .queries
            .push(Query::query(Name::root(), RecordType::NS));
        let bytes = query.to_vec().map_err(|_| "write")?;
        session.send(&bytes).await.map_err(|e| {
            if super::egress::withdrawn(&e) || !session.source_valid() {
                "source-withdrawn"
            } else {
                "write"
            }
        })?;
        sent = true;
        let mut packet = vec![0; 65536];
        let len = session.recv(&mut packet).await.map_err(|_| {
            if session.source_valid() {
                "read"
            } else {
                "source-withdrawn"
            }
        })?;
        let reply = Message::from_vec(&packet[..len]).map_err(|_| "invalid-response")?;
        let meta = &reply.metadata;
        let valid = meta.id == query.metadata.id
            && meta.message_type == MessageType::Response
            && meta.op_code == query.metadata.op_code
            && !meta.truncation
            && reply.queries == query.queries;
        if valid && meta.response_code == ResponseCode::ServFail {
            return Err("dns-servfail");
        }
        let valid = valid
            && meta.response_code == ResponseCode::NoError
            && reply.answers.iter().any(|r| {
                r.dns_class == DNSClass::IN
                    && r.name == Name::root()
                    && r.data.record_type() == RecordType::NS
            });
        valid.then_some(()).ok_or("invalid-response")
    })
    .await;
    if sent && result == Err("timeout") {
        Err("dns-silence")
    } else {
        result
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, UdpSocket};
    const LIMIT: Duration = Duration::from_secs(2);

    use std::{
        io,
        pin::Pin,
        task::{Context, Poll},
    };
    pub(in crate::proxy) struct Withdrawn(pub bool);
    impl tokio::io::AsyncRead for Withdrawn {
        fn poll_read(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if self.0 {
                Poll::Pending
            } else {
                Poll::Ready(Err(super::super::egress::withdrawal()))
            }
        }
    }
    impl tokio::io::AsyncWrite for Withdrawn {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(if self.0 {
                Err(super::super::egress::withdrawal())
            } else {
                Ok(bytes.len())
            })
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn http_source_withdrawn_after_connect() {
        let target = "192.0.2.1:80".parse().unwrap();
        for write in [false, true] {
            assert_eq!(
                http_exchange(&mut Withdrawn(write), target).await,
                Err("source-withdrawn")
            );
        }
        assert_eq!(
            http_exchange(&mut tokio::io::empty(), target).await,
            Err("invalid-response")
        );
    }
    pub(in crate::proxy) async fn dns_peer(server: &TcpListener, wrong_id: bool, servfail: bool) {
        dns_response(server, Some((wrong_id, servfail))).await;
    }
    pub(in crate::proxy) async fn dns_response(
        server: &TcpListener,
        response: Option<(bool, bool)>,
    ) {
        dns_class_response(server, response, 1).await;
    }
    async fn dns_class_response(server: &TcpListener, response: Option<(bool, bool)>, class: u8) {
        let relay = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (mut s, _) = server.accept().await.unwrap();
        let mut request = [0; 10];
        s.read_exact(&mut request[..3]).await.unwrap();
        assert_eq!(&request[..3], &[5, 1, 0]);
        s.write_all(&[5, 0]).await.unwrap();
        s.read_exact(&mut request).await.unwrap();
        assert_eq!(request[1], 3);
        s.write_all(&[5, 0, 0, 1, 127, 0, 0, 1]).await.unwrap();
        s.write_u16(relay.local_addr().unwrap().port())
            .await
            .unwrap();
        let mut data = [0; 512];
        let (len, client) = relay.recv_from(&mut data).await.unwrap();
        assert_eq!(&data[..10], &[0, 0, 0, 1, 127, 0, 0, 1, 0, 53]);
        let Some((wrong_id, servfail)) = response else {
            let _ = s.read_u8().await;
            return;
        };
        let mut packet = data[..len].to_vec();
        packet[10] ^= u8::from(wrong_id);
        packet[12] = 0x81;
        packet[13] = 0x80;
        packet[17] = 1;
        packet.extend_from_slice(&[0, 0, 2, 0, class, 0, 0, 0, 60, 0, 4, 2, 110, 115, 0]);
        if servfail {
            packet.truncate(len);
            packet[13] = 0x82;
            packet[17] = 0;
        }
        relay.send_to(&packet, client).await.unwrap();
        let _ = s.read_u8().await;
    }
    async fn proxy(protocol: &str) -> (TcpListener, Node) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let node=serde_json::from_value(serde_json::json!({"name":"test","host":"127.0.0.1","port":server.local_addr().unwrap().port(),"protocol":protocol})).unwrap();
        (server, node)
    }
    #[tokio::test]
    async fn http_requires_response_after_connect() {
        for (prefix, code) in [
            ("", 204),
            ("", 503),
            ("HTTP/1.1 103 Early Hints\r\n\r\n", 204),
            ("HTTP/1.1 103 Early Hints\r\n\r\n", 503),
        ] {
            let (server, node) = proxy("http").await;
            let target = "127.0.0.1:8080".parse().unwrap();
            let peer = async {
                let (mut s, _) = server.accept().await.unwrap();
                for (expect, response) in [
                    (
                        "CONNECT 127.0.0.1:8080 HTTP/1.1",
                        "HTTP/1.1 200 OK\r\n\r\n".to_owned(),
                    ),
                    (
                        "GET / HTTP/1.1",
                        format!("{prefix}HTTP/1.1 {code} Status\r\n\r\n"),
                    ),
                ] {
                    let mut data = Vec::new();
                    while !data.ends_with(b"\r\n\r\n") {
                        data.push(s.read_u8().await.unwrap());
                    }
                    assert!(data.starts_with(expect.as_bytes()));
                    s.write_all(response.as_bytes()).await.unwrap();
                }
            };
            let (sample, ()) = tokio::join!(http(&node, target, LIMIT), peer);
            if code == 204 {
                assert!(sample.is_ok())
            } else {
                assert_eq!(sample, Err("invalid-response"))
            }
        }
    }
    #[tokio::test]
    async fn stalled_tunnel_has_no_latency_sample() {
        let (_listener, node) = proxy("http").await;
        let sample = http(
            &node,
            "127.0.0.1:80".parse().unwrap(),
            Duration::from_millis(40),
        )
        .await;
        assert_eq!(sample, Err("timeout"));
    }
    #[tokio::test]
    async fn dns_rejects_chaos_class_ns_for_internet_query() {
        let (server, node) = proxy("socks5").await;
        let peer = dns_class_response(&server, Some((false, false)), 3);
        let (sample, ()) = tokio::join!(dns(&node, "127.0.0.1:53".parse().unwrap(), LIMIT), peer);
        assert_eq!(sample, Err("invalid-response"));
    }
    #[tokio::test]
    async fn dns_checks_identity_through_socks_udp() {
        for (wrong_id, servfail) in [(false, false), (true, false), (false, true), (true, true)] {
            let (server, node) = proxy("socks5").await;
            let peer = dns_peer(&server, wrong_id, servfail);
            let (sample, ()) = timeout(LIMIT * 2, async {
                tokio::join!(dns(&node, "127.0.0.1:53".parse().unwrap(), LIMIT), peer)
            })
            .await
            .unwrap();
            if wrong_id {
                assert_eq!(sample, Err("invalid-response"))
            } else if servfail {
                assert_eq!(sample, Err("dns-servfail"));
            } else {
                assert!(sample.is_ok(), "{sample:?}")
            }
        }
    }
}
