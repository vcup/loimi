//! Optional loopback interop with `go install github.com/v2fly/v2ray-core/v5/main@v5.57.2`.
//! Set LOIMI_VMESS_SERVER to its absolute binary path, then run
//! `cargo test -p loimi-core --lib vm_interop -- --ignored`.
use super::transport::{Node, connect_tcp, connect_udp};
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
impl Server {
    // A successful connect could be another concurrent test using the ephemeral
    // port between the initial address selection and the reference server bind.
    fn listening(&self, addr: std::net::SocketAddr) -> bool {
        let (path, bytes) = match addr.ip() {
            std::net::IpAddr::V4(ip) => ("/proc/net/tcp", ip.octets().to_vec()),
            std::net::IpAddr::V6(ip) => ("/proc/net/tcp6", ip.octets().to_vec()),
        };
        // Linux exposes each address as native-endian 32-bit words.
        let host: String = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| format!("{:08X}", u32::from_ne_bytes(*word)))
            .collect();
        let expected = format!("{host}:{:04X}", addr.port());
        let table = std::fs::read_to_string(path).unwrap();
        let Some(inode) = table.lines().find_map(|row| {
            let mut fields = row.split_whitespace();
            if fields.nth(1)? != expected || fields.nth(1)? != "0A" {
                return None;
            }
            fields.nth(5)
        }) else {
            return false;
        };
        let target = std::path::PathBuf::from(format!("socket:[{inode}]"));
        std::fs::read_dir(format!("/proc/{}/fd", self.0.id()))
            .unwrap()
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|p| p == target))
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[derive(Clone, Copy)]
enum Chunks {
    Default,
    Masked,
    Padded,
}

#[tokio::test]
#[ignore = "requires the official v2fly server"]
async fn aes_128_gcm_loopback() {
    vmess_aead_loopback("aes-128-gcm", Chunks::Default).await;
}

#[tokio::test]
#[ignore = "requires the official v2fly server"]
async fn aes_128_gcm_masked_loopback() {
    vmess_aead_loopback("aes-128-gcm", Chunks::Masked).await;
}

#[tokio::test]
#[ignore = "requires the official v2fly server"]
async fn aes_128_gcm_padded_loopback() {
    vmess_aead_loopback("aes-128-gcm", Chunks::Padded).await;
}

#[tokio::test]
#[ignore = "requires the official v2fly server"]
async fn chacha20_poly1305_loopback() {
    vmess_aead_loopback("chacha20-poly1305", Chunks::Default).await;
}

#[tokio::test]
#[ignore = "requires the official v2fly server"]
async fn chacha20_poly1305_masked_loopback() {
    vmess_aead_loopback("chacha20-poly1305", Chunks::Masked).await;
}

#[tokio::test]
#[ignore = "requires the official v2fly server"]
async fn chacha20_poly1305_padded_loopback() {
    vmess_aead_loopback("chacha20-poly1305", Chunks::Padded).await;
}

async fn vmess_aead_loopback(cipher: &str, chunks: Chunks) {
    for host in ["127.0.0.1", "::1"] {
        check_node(cipher, chunks, host).await;
    }
}

async fn check_node(cipher: &str, chunks: Chunks, host: &str) {
    let bin = std::env::var_os("LOIMI_VMESS_SERVER").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("server.json");
    let addr = TcpListener::bind((host, 0))
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let id = "c7a10c14-dc1f-4998-a3a9-bc97d8948b11";
    let settings = serde_json::json!({"inbounds":[{"listen":host,"port":addr.port(),"protocol":"vmess","settings":{"clients":[{"id":id,"alterId":0}],"disableInsecureEncryption":true}}],"outbounds":[{"protocol":"freedom"}]});
    std::fs::write(&config, settings.to_string()).unwrap();
    let mut server = Server(
        Command::new(bin)
            .args(["run", "-c"])
            .arg(config)
            .spawn()
            .unwrap(),
    );
    let mut settings = serde_json::json!({
        "name": "official", "protocol": "vmess", "host": host,
        "port": addr.port(), "password": id, "cipher": cipher
    });
    if !matches!(chunks, Chunks::Default) {
        settings["vmess_masking"] = true.into();
        settings["vmess_padding"] = matches!(chunks, Chunks::Padded).into();
    }
    let node: Node = serde_json::from_value(settings).unwrap();
    let limit = Duration::from_secs(5);
    timeout(Duration::from_secs(15), async {
        loop {
            assert!(server.0.try_wait().unwrap().is_none());
            if server.listening(addr) {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        for ip in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(ip).await.unwrap();
            let mut client = connect_tcp(Some(&node), listener.local_addr().unwrap(), limit)
                .await
                .unwrap();
            let mut data: Vec<_> = (0..65536).map(|i| (i % 251) as u8).collect();
            client.write_all(&data).await.unwrap();
            let (mut peer, source) = listener.accept().await.unwrap();
            assert!(source.ip().is_loopback());
            let mut buf = vec![0; data.len()];
            peer.read_exact(&mut buf).await.unwrap();
            assert_eq!(data, buf);
            data.reverse();
            peer.write_all(&data).await.unwrap();
            client.read_exact(&mut buf).await.unwrap();
            assert_eq!(data, buf);
            let target = UdpSocket::bind(ip).await.unwrap();
            let session = connect_udp(Some(&node), target.local_addr().unwrap(), limit)
                .await
                .unwrap();
            assert_eq!(
                session.send(&[]).await.unwrap_err().kind(),
                std::io::ErrorKind::Unsupported
            );
            let rejected = if matches!(chunks, Chunks::Padded) {
                1967
            } else {
                2031
            };
            assert_eq!(
                session
                    .send(&vec![0; rejected])
                    .await
                    .unwrap_err()
                    .raw_os_error(),
                Some(libc::EMSGSIZE)
            );
            let packets: Vec<_> = (0..32u8).map(|i| [i; 1232]).collect();
            for packet in [&b"one"[..], b"next\x00datagram"]
                .into_iter()
                .chain(packets.iter().map(|p| p.as_slice()))
            {
                assert_eq!(session.send(packet).await.unwrap(), packet.len());
                let (n, source) = target.recv_from(&mut buf).await.unwrap();
                assert!(source.ip().is_loopback());
                assert_eq!(&buf[..n], packet);
                target.send_to(&buf[..n], source).await.unwrap();
                let n = session.recv(&mut buf).await.unwrap();
                assert_eq!(&buf[..n], packet);
            }
        }
    })
    .await
    .unwrap();
}
