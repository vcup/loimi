use loimi_core::{Config, DnsResolver, Error};
use std::net::UdpSocket;
use std::time::Duration;

fn config(upstream: String) -> Config {
    Config::parse(&format!(
        r#"
version = 1
[management]
listen = "127.0.0.1:8080"
token = "0123456789abcdef0123456789abcdef"
[dns]
upstreams = ["{upstream}"]
timeout_ms = 500
"#
    ))
    .unwrap()
}

fn spawn_answer_server() -> (String, std::thread::JoinHandle<()>) {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let address = socket.local_addr().unwrap().to_string();
    let thread = std::thread::spawn(move || {
        let mut packet = [0; 512];
        let (size, peer) = socket.recv_from(&mut packet).unwrap();
        let query = &packet[..size];
        assert_eq!(query[4..6], [0, 1]);
        let mut response = query[..12].to_vec();
        response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
        response[6..8].copy_from_slice(&1_u16.to_be_bytes());
        let mut offset = 12;
        while query[offset] != 0 {
            offset += 1 + query[offset] as usize;
        }
        offset += 5; // zero label, QTYPE, QCLASS
        response.extend_from_slice(&query[12..offset]);
        let query_type = u16::from_be_bytes([query[offset - 4], query[offset - 3]]);
        let (record_type, address): (u16, &[u8]) = if query_type == 1 {
            (1, &[93, 184, 216, 34])
        } else {
            (
                28,
                &[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
            )
        };
        response.extend_from_slice(&[0xc0, 0x0c]);
        response.extend_from_slice(&record_type.to_be_bytes());
        response.extend_from_slice(&1_u16.to_be_bytes());
        response.extend_from_slice(&60_u32.to_be_bytes());
        response.extend_from_slice(&(address.len() as u16).to_be_bytes());
        response.extend_from_slice(address);
        socket.send_to(&response, peer).unwrap();
    });
    (address, thread)
}

#[tokio::test]
async fn resolves_a_over_udp_with_upstream_ttl() {
    let (upstream, server) = spawn_answer_server();
    let resolver = DnsResolver::new(&config(upstream.clone())).unwrap();
    let result = resolver.resolve("example.test", "A").await.unwrap();
    assert_eq!(
        result.answers,
        vec![loimi_core::dns::DnsAnswer {
            address: "93.184.216.34".into(),
            ttl: 60
        }]
    );
    assert_eq!(result.upstream, upstream);
    assert_eq!(result.name, "example.test");
    assert_eq!(result.record_type, "A");
    assert_eq!(result.outcome, "noerror");
    assert!(result.error.is_none());
    assert_eq!(result.source_revision, loimi_core::SOURCE_REVISION);
    assert!(result.captured_at.ends_with('Z'));
    server.join().unwrap();
}

#[tokio::test]
async fn resolves_aaaa_over_udp_with_upstream_ttl() {
    let (upstream, server) = spawn_answer_server();
    let resolver = DnsResolver::new(&config(upstream)).unwrap();
    let result = resolver.resolve("example.test.", "AAAA").await.unwrap();
    assert_eq!(result.answers[0].address, "2001:db8::1");
    assert_eq!(result.answers[0].ttl, 60);
    server.join().unwrap();
}

#[tokio::test]
async fn falls_back_to_tcp_after_udp_truncation() {
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = udp.local_addr().unwrap().port();
    let tcp = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    tcp.set_nonblocking(true).unwrap();
    let upstream = format!("127.0.0.1:{port}");
    let udp_thread = std::thread::spawn(move || {
        udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut packet = [0; 512];
        let (size, peer) = udp.recv_from(&mut packet).unwrap();
        let mut truncated = packet[..12].to_vec();
        truncated[2..4].copy_from_slice(&0x8380_u16.to_be_bytes());
        assert!(size > 12);
        udp.send_to(&truncated, peer).unwrap();
    });
    let tcp_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let (mut stream, _) = loop {
            match tcp.accept() {
                Ok(value) => break value,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("TCP accept: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut length = [0; 2];
        stream.read_exact(&mut length).unwrap();
        let mut query = vec![0; u16::from_be_bytes(length) as usize];
        stream.read_exact(&mut query).unwrap();
        let mut response = query[..12].to_vec();
        response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
        response[6..8].copy_from_slice(&1_u16.to_be_bytes());
        let mut offset = 12;
        while query[offset] != 0 {
            offset += 1 + query[offset] as usize;
        }
        offset += 5;
        response.extend_from_slice(&query[12..offset]);
        response.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 42, 0, 4, 192, 0, 2, 1]);
        stream
            .write_all(&(response.len() as u16).to_be_bytes())
            .unwrap();
        stream.write_all(&response).unwrap();
    });
    let resolver = DnsResolver::new(&config(upstream)).unwrap();
    let result = resolver.resolve("example.test", "A").await.unwrap();
    assert_eq!(
        result.answers,
        vec![loimi_core::DnsAnswer {
            address: "192.0.2.1".into(),
            ttl: 42
        }]
    );
    udp_thread.join().unwrap();
    tcp_thread.join().unwrap();
}

fn spawn_tcp_fallback_server(
    respond: impl Fn(&[u8]) -> Vec<u8> + Send + 'static,
) -> (
    String,
    std::thread::JoinHandle<()>,
    std::thread::JoinHandle<()>,
) {
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = udp.local_addr().unwrap().port();
    let tcp = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    tcp.set_nonblocking(true).unwrap();
    let upstream = format!("127.0.0.1:{port}");
    let udp_thread = std::thread::spawn(move || {
        udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut packet = [0; 512];
        let (size, peer) = udp.recv_from(&mut packet).unwrap();
        let mut truncated = packet[..12].to_vec();
        truncated[2..4].copy_from_slice(&0x8380_u16.to_be_bytes());
        assert!(size > 12);
        udp.send_to(&truncated, peer).unwrap();
    });
    let tcp_thread = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let (mut stream, _) = loop {
            match tcp.accept() {
                Ok(value) => break value,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("TCP accept: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut length = [0; 2];
        stream.read_exact(&mut length).unwrap();
        let mut query = vec![0; u16::from_be_bytes(length) as usize];
        stream.read_exact(&mut query).unwrap();
        let response = respond(&query);
        stream
            .write_all(&(response.len() as u16).to_be_bytes())
            .unwrap();
        stream.write_all(&response).unwrap();
    });
    (upstream, udp_thread, tcp_thread)
}

#[tokio::test]
async fn tcp_fallback_still_truncated_is_truncated() {
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(|query| {
        let mut response = query[..12].to_vec();
        response[2..4].copy_from_slice(&0x8380_u16.to_be_bytes());
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("truncated"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

fn tcp_question_response(query: &[u8]) -> Vec<u8> {
    let mut response = query.to_vec();
    response[2..4].copy_from_slice(&0x8180_u16.to_be_bytes());
    response
}

#[tokio::test]
async fn tcp_fallback_question_count_mismatch_is_protocol_error() {
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(|query| {
        let mut response = tcp_question_response(query);
        response[4..6].copy_from_slice(&0_u16.to_be_bytes());
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("protocol_error"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

#[tokio::test]
async fn tcp_fallback_missing_qr_bit_is_protocol_error() {
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(|query| {
        let mut response = tcp_question_response(query);
        response[2] &= 0x7f;
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("protocol_error"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

#[tokio::test]
async fn tcp_fallback_transaction_id_mismatch_is_protocol_error() {
    let (upstream, udp_server, tcp_server) = spawn_tcp_fallback_server(|query| {
        let mut response = tcp_question_response(query);
        response[0] ^= 0xff;
        response
    });
    let error = DnsResolver::new(&config(upstream))
        .unwrap()
        .resolve("example.test", "A")
        .await
        .unwrap_err();
    assert_eq!(error.kind(), Some("protocol_error"));
    udp_server.join().unwrap();
    tcp_server.join().unwrap();
}

#[tokio::test]
async fn rejects_invalid_queries_without_network_io() {
    let resolver = DnsResolver::new(&config("127.0.0.1:9".into())).unwrap();
    for (name, kind) in [("", "A"), ("bad name", "A"), ("example.test", "TXT")] {
        let error = resolver.resolve(name, kind).await.unwrap_err();
        assert_eq!(error.stage(), "dns_query");
        assert_eq!(error.kind(), Some("invalid_query"));
    }
}

#[tokio::test]
async fn maps_upstream_failure_to_structured_error() {
    let resolver = DnsResolver::new(&config("127.0.0.1:9".into())).unwrap();
    let error = resolver.resolve("example.test", "A").await.unwrap_err();
    assert!(matches!(error, Error { .. }));
    assert!(matches!(error.stage(), "dns_timeout" | "dns_upstream"));
    assert_eq!(error.kind(), Some("upstream_unreachable"));
}
