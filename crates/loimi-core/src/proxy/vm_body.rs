//! VMess ChunkStream with optional length masking and one AEAD tag per chunk.
use super::{transport::Tunnel, vm_header};
use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use futures::{
    StreamExt,
    stream::{self, BoxStream},
};
use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll, ready},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, WriteHalf},
    sync::Mutex,
};

type Stream = Box<dyn Tunnel>;
type Chunks = BoxStream<'static, io::Result<Vec<u8>>>;
const TAG: usize = 16;
const MAX: usize = 2048 - 2 - TAG;

use chacha20poly1305::ChaCha20Poly1305;
use md5::{Digest, Md5};

enum Method {
    Aes(Box<Aes128Gcm>),
    ChaCha(ChaCha20Poly1305),
}
use sha3::{
    Shake128,
    digest::{ExtendableOutput, XofReader},
};
struct Cipher {
    mask: Option<Box<<Shake128 as ExtendableOutput>::Reader>>,
    padding: bool,
    method: Method,
    iv: [u8; 16],
    counter: Option<u16>,
}
impl Cipher {
    fn new(key: [u8; 16], iv: [u8; 16], chacha: bool, masking: bool, padding: bool) -> Self {
        Self {
            mask: masking.then(|| {
                let mut x = Shake128::default();
                sha3::digest::Update::update(&mut x, &iv);
                Box::new(x.finalize_xof())
            }),
            padding,
            method: if chacha {
                // VMess expands each direction independently as MD5(K) || MD5(MD5(K)).
                let first = Md5::digest(key);
                let mut expanded = [0; 32];
                expanded[..16].copy_from_slice(&first);
                expanded[16..].copy_from_slice(&Md5::digest(first));
                Method::ChaCha(ChaCha20Poly1305::new(&expanded.into()))
            } else {
                Method::Aes(Box::new(Aes128Gcm::new(&key.into())))
            },
            iv,
            counter: Some(0),
        }
    }
    fn limit(&self) -> usize {
        if self.padding { MAX - 64 } else { MAX }
    }
    fn framing(&mut self) -> (usize, u16) {
        let Some(reader) = &mut self.mask else {
            return (0, 0);
        };
        let mut next = || {
            let mut bytes = [0; 2];
            reader.read(&mut bytes);
            u16::from_be_bytes(bytes)
        };
        // Padding and length share one directional SHAKE stream, in that order.
        let padding = if self.padding {
            usize::from(next() % 64)
        } else {
            0
        };
        (padding, next())
    }
    fn nonce(&mut self) -> io::Result<[u8; 12]> {
        let n = self
            .counter
            .ok_or_else(|| io::Error::other("VMess chunk counter exhausted"))?;
        self.counter = n.checked_add(1);
        let mut bytes = [0; 12];
        bytes.copy_from_slice(&self.iv[..12]);
        bytes[..2].copy_from_slice(&n.to_be_bytes());
        Ok(bytes)
    }
    fn seal(&mut self, data: &[u8]) -> io::Result<Vec<u8>> {
        let nonce = self.nonce()?;
        let body = match &self.method {
            Method::Aes(a) => a.encrypt(&nonce.into(), data),
            Method::ChaCha(a) => a.encrypt(&nonce.into(), data),
        }
        .map_err(|_| ErrorKind::InvalidInput)?;
        let (padding, mask) = self.framing();
        let len = body.len() + padding;
        let mut frame = Vec::with_capacity(2 + len);
        frame.extend((len as u16 ^ mask).to_be_bytes());
        frame.extend(body);
        if padding > 0 {
            frame.resize(2 + len, 0);
            std::io::Read::read_exact(
                &mut std::fs::File::open("/dev/urandom")?,
                &mut frame[2 + len - padding..],
            )?;
        }
        Ok(frame)
    }
    async fn read(&mut self, r: &mut (impl AsyncRead + Unpin)) -> io::Result<Vec<u8>> {
        let nonce = self.nonce()?;
        let (padding, mask) = self.framing();
        let size = usize::from(r.read_u16().await? ^ mask);
        if size < TAG + padding {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; size];
        r.read_exact(&mut body).await?;
        body.truncate(size - padding);
        match &self.method {
            Method::Aes(a) => a.decrypt(&nonce.into(), body.as_slice()),
            Method::ChaCha(a) => a.decrypt(&nonce.into(), body.as_slice()),
        }
        .map_err(|_| ErrorKind::InvalidData.into())
    }
}

async fn start(
    mut stream: Stream,
    uuid: [u8; 16],
    target: SocketAddr,
    udp: bool,
    chacha: bool,
    masking: bool,
    padding: bool,
) -> io::Result<(Chunks, Writer)> {
    let (request, keys) = vm_header::request(uuid, target, udp, chacha, masking, padding)?;
    stream.write_all(&request).await?;
    stream.flush().await?;
    let (reader, writer) = tokio::io::split(stream);
    let tx = Cipher::new(keys.tx_key, keys.tx_iv, chacha, masking, padding);
    let rx = Cipher::new(keys.rx_key, keys.rx_iv, chacha, masking, padding);
    // Keep the in-progress header or chunk read alive across cancelled reads.
    // Waiting for the response here would deadlock client-first protocols.
    let chunks = stream::try_unfold(
        (reader, rx, Some(keys)),
        |(mut r, mut rx, keys)| async move {
            if let Some(keys) = keys {
                vm_header::response(&mut r, &keys).await?;
            }
            let data = rx.read(&mut r).await?;
            Ok((!data.is_empty()).then_some((data, (r, rx, None))))
        },
    )
    .fuse()
    .boxed();
    Ok((
        chunks,
        Writer {
            stream: writer,
            tx,
            pending: Vec::new(),
            offset: 0,
            ended: false,
        },
    ))
}

struct Writer {
    stream: WriteHalf<Stream>,
    tx: Cipher,
    pending: Vec<u8>,
    offset: usize,
    ended: bool,
}
impl Writer {
    fn drain(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.offset < self.pending.len() {
            let n =
                ready!(Pin::new(&mut self.stream).poll_write(cx, &self.pending[self.offset..]))?;
            if n == 0 {
                return Poll::Ready(Err(ErrorKind::WriteZero.into()));
            }
            self.offset += n;
        }
        self.pending.clear();
        self.offset = 0;
        Poll::Ready(Ok(()))
    }
}

struct Tcp {
    chunks: Chunks,
    buffer: io::Cursor<Vec<u8>>,
    writer: Writer,
}
pub(super) async fn connect(
    stream: Stream,
    uuid: [u8; 16],
    target: SocketAddr,
    chacha: bool,
    masking: bool,
    padding: bool,
) -> io::Result<Stream> {
    let (chunks, writer) = start(stream, uuid, target, false, chacha, masking, padding).await?;
    Ok(Box::new(Tcp {
        chunks,
        writer,
        buffer: io::Cursor::default(),
    }))
}
impl AsyncRead for Tcp {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        if !self.writer.pending.is_empty()
            && let Poll::Ready(result) = self.writer.drain(cx)
        {
            result?;
        }
        if self.buffer.position() as usize == self.buffer.get_ref().len() {
            let Some(data) = ready!(self.chunks.poll_next_unpin(cx)) else {
                return Poll::Ready(Ok(()));
            };
            self.buffer = io::Cursor::new(data?);
        }
        Pin::new(&mut self.buffer).poll_read(cx, buf)
    }
}
impl AsyncWrite for Tcp {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let w = &mut self.writer;
        if w.ended {
            return Poll::Ready(Err(ErrorKind::BrokenPipe.into()));
        }
        ready!(w.drain(cx))?;
        let n = data.len().min(w.tx.limit());
        if n != 0 {
            w.pending = w.tx.seal(&data[..n])?;
            if let Poll::Ready(result) = w.drain(cx) {
                result?;
            }
        }
        Poll::Ready(Ok(n))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.writer.drain(cx))?;
        Pin::new(&mut self.writer.stream).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let w = &mut self.writer;
        ready!(w.drain(cx))?;
        if !w.ended {
            w.pending = w.tx.seal(&[])?;
            w.ended = true;
        }
        ready!(w.drain(cx))?;
        Pin::new(&mut w.stream).poll_flush(cx)
    }
}

pub struct Datagrams {
    reader: Mutex<Chunks>,
    writer: Mutex<Writer>,
}
pub(super) async fn udp(
    stream: Stream,
    uuid: [u8; 16],
    target: SocketAddr,
    chacha: bool,
    masking: bool,
    padding: bool,
) -> io::Result<Datagrams> {
    let (reader, writer) = start(stream, uuid, target, true, chacha, masking, padding).await?;
    Ok(Datagrams {
        reader: Mutex::new(reader),
        writer: Mutex::new(writer),
    })
}
impl Datagrams {
    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        // A zero-length VMess chunk signals EOF, not an empty UDP payload.
        if data.is_empty() {
            return Err(ErrorKind::Unsupported.into());
        }
        let mut w = self.writer.lock().await;
        if data.len() > w.tx.limit() {
            return Err(io::Error::from_raw_os_error(libc::EMSGSIZE));
        }
        std::future::poll_fn(|cx| w.drain(cx)).await?;
        w.pending = w.tx.seal(data)?;
        std::future::poll_fn(|cx| w.drain(cx)).await?;
        w.stream.flush().await?;
        Ok(data.len())
    }
    pub(super) async fn recv(&self, out: &mut [u8]) -> io::Result<usize> {
        let data = self
            .reader
            .lock()
            .await
            .next()
            .await
            .ok_or(ErrorKind::UnexpectedEof)??;
        super::transport::copy_datagram(&data, out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;
    #[tokio::test]
    async fn masked_frames() {
        let bytes = std::array::from_fn(|i| i as u8);
        for chacha in [false, true] {
            for padding in [false, true] {
                let mut tx = Cipher::new(bytes, bytes, chacha, true, padding);
                let mut rx = Cipher::new(bytes, bytes, chacha, true, padding);
                let a = tx.seal(b"abc").unwrap();
                let b = tx.seal(&[]).unwrap();
                // SHAKE128(00..0f) starts 9848 1946 de85 c670.
                let (first, last) = if padding {
                    (27u16 ^ 0x1946, 21u16 ^ 0xc670)
                } else {
                    (19u16 ^ 0x9848, 16u16 ^ 0x1946)
                };
                assert_eq!(&a[..2], &first.to_be_bytes());
                assert_eq!(&b[..2], &last.to_be_bytes());
                let wire = [a, b].concat();
                let mut r = wire.as_slice();
                assert_eq!(rx.read(&mut r).await.unwrap(), b"abc");
                assert!(rx.read(&mut r).await.unwrap().is_empty());
                assert!(r.is_empty());
            }
        }
        let mut rx = Cipher::new(bytes, bytes, false, true, true);
        assert!(rx.read(&mut &0x1946u16.to_be_bytes()[..]).await.is_err());
    }
    fn cipher() -> Cipher {
        let bytes = std::array::from_fn(|i| i as u8);
        Cipher::new(bytes, bytes, false, false, false)
    }
    fn local_datagrams() -> (Datagrams, tokio::io::DuplexStream) {
        let (local, peer) = duplex(3);
        let (_, writer) = tokio::io::split(Box::new(local) as Stream);
        let socket = Datagrams {
            reader: Mutex::new(stream::iter([Ok(vec![1, 2]), Ok(vec![3])]).boxed()),
            writer: Mutex::new(Writer {
                stream: writer,
                tx: cipher(),
                pending: vec![],
                offset: 0,
                ended: false,
            }),
        };
        (socket, peer)
    }

    #[tokio::test]
    async fn local_datagram_limits_do_not_cool_down_a_node() {
        use crate::proxy::{
            meter::Meter,
            policy::{Action, Group, Network::Udp, Policy, Strategy},
            runtime::send_datagram,
            transport::UdpSession,
        };
        use std::sync::atomic::Ordering::Relaxed;
        let nodes = vec!["primary".to_owned(), "backup".to_owned()];
        let group = Group {
            name: "pool".into(),
            members: nodes.clone(),
            strategy: Strategy::Fallback,
        };
        let policy = Policy::compile(&[], &Action::Group("pool".into()), &[group], &nodes).unwrap();
        let dst = "127.0.0.1:9090".parse().unwrap();
        let preferred = || policy.route(Udp, dst, dst, None).remove(0);
        let meter = Meter::default();
        for packet in [&[][..], &[0; MAX + 1]] {
            let (socket, _peer) = local_datagrams();
            let session = UdpSession::Vmess(Box::new(socket));
            let health = policy.health("primary", Udp, dst);
            assert!(!send_datagram(&session, packet, &meter, Some(&health)).await);
            assert_eq!(preferred(), Action::Node(nodes[0].clone()));
        }
        assert_eq!(meter.udp_empty_unsupported.load(Relaxed), 1);
        assert_eq!(meter.udp_message_too_large.load(Relaxed), 1);
        let (socket, peer) = local_datagrams();
        drop(peer);
        let session = UdpSession::Vmess(Box::new(socket));
        let health = policy.health("primary", Udp, dst);
        assert!(!send_datagram(&session, b"real failure", &meter, Some(&health)).await);
        assert_eq!(preferred(), Action::Node(nodes[1].clone()));
        assert_eq!(meter.snapshot()["udp_upload_packets"], 0);
        assert_eq!(meter.snapshot()["upload_bytes"], 0);
    }

    #[tokio::test]
    async fn datagrams_survive_cancelled_partial_send() {
        let (socket, mut peer) = local_datagrams();
        assert_eq!(
            socket.send(&[]).await.unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        assert_eq!(
            socket.send(&[0; MAX + 1]).await.unwrap_err().raw_os_error(),
            Some(libc::EMSGSIZE)
        );
        assert!(futures::poll!(Box::pin(socket.send(b"first"))).is_pending());
        let receive = async {
            let mut rx = cipher();
            assert_eq!(rx.read(&mut peer).await.unwrap(), b"first");
            assert_eq!(rx.read(&mut peer).await.unwrap(), b"second");
        };
        let (sent, ()) = tokio::join!(socket.send(b"second"), receive);
        assert_eq!(sent.unwrap(), 6);
        let mut out = [0];
        assert_eq!(
            socket.recv(&mut out).await.unwrap_err().raw_os_error(),
            Some(libc::EMSGSIZE)
        );
        assert_eq!(out, [0; 1]);
        assert_eq!(socket.recv(&mut out).await.unwrap(), 1);
        assert_eq!(out, [3]);
    }
    #[tokio::test]
    async fn chacha_vector_and_authenticated_eof() {
        let bytes = std::array::from_fn(|i| i as u8);
        let mut tx = Cipher::new(bytes, bytes, true, false, false);
        let mut rx = Cipher::new(bytes, bytes, true, false, false);
        let frame = tx.seal(b"abc").unwrap();
        assert_eq!(
            frame,
            [
                0, 19, 0xe1, 0x7c, 0x73, 0x44, 0x1e, 0x8b, 0x6e, 0xe8, 0xec, 0x9d, 0xe1, 0xff,
                0x4a, 0xfc, 0xd9, 0xd8, 0xee, 0x1e, 0xdd
            ]
        );
        assert_eq!(rx.read(&mut frame.as_slice()).await.unwrap(), b"abc");
        assert!(cipher().read(&mut frame.as_slice()).await.is_err());
        let end = tx.seal(&[]).unwrap();
        assert!(rx.read(&mut end.as_slice()).await.unwrap().is_empty());
    }
    #[tokio::test]
    async fn independent_vector_and_eof_integrity() {
        let mut tx = cipher();
        let mut rx = cipher();
        let frame = tx.seal(b"abc").unwrap();
        assert_eq!(
            frame,
            [
                0, 19, 0xad, 0xf3, 0x6e, 0x35, 0x44, 0x5f, 0xd9, 0x60, 0xa8, 0xe5, 0xb6, 0xf4,
                0xfd, 0x4d, 0xbf, 0xcc, 0xa3, 0x47, 0x56
            ]
        );
        assert_eq!(rx.read(&mut frame.as_slice()).await.unwrap(), b"abc");
        let mut end = tx.seal(&[]).unwrap();
        end[2] ^= 1;
        assert!(rx.read(&mut end.as_slice()).await.is_err());
        tx.counter = Some(u16::MAX);
        assert!(tx.seal(b"last").is_ok());
        assert!(tx.seal(b"wrap").is_err());
    }
    #[tokio::test]
    async fn client_first_rejects_bad_response() {
        let (local, mut peer) = duplex(512);
        let mut client = connect(
            Box::new(local),
            [42; 16],
            "192.0.2.1:80".parse().unwrap(),
            false,
            false,
            false,
        )
        .await
        .unwrap();
        client.write_all(b"abc").await.unwrap();
        peer.write_all(&[0; 18]).await.unwrap();
        peer.shutdown().await.unwrap();
        assert!(client.read_u8().await.is_err());
    }
    #[tokio::test]
    async fn half_close_once_with_fragmented_output() {
        let (local, mut peer) = duplex(5);
        let (_, writer) = tokio::io::split(Box::new(local) as Stream);
        let mut client = Tcp {
            chunks: stream::once(async { Ok(b"reply".to_vec()) }).boxed(),
            buffer: io::Cursor::default(),
            writer: Writer {
                stream: writer,
                tx: cipher(),
                pending: vec![],
                offset: 0,
                ended: false,
            },
        };
        let send = async {
            client.write_all(&[3; MAX + 1]).await.unwrap();
            client.shutdown().await.unwrap();
            client.shutdown().await.unwrap();
            assert!(client.write_u8(0).await.is_err());
            let mut response = Vec::new();
            client.read_to_end(&mut response).await.unwrap();
            assert_eq!(response, b"reply");
            drop(client);
        };
        let receive = async {
            let mut rx = cipher();
            assert_eq!(rx.read(&mut peer).await.unwrap(), vec![3; MAX]);
            assert_eq!(rx.read(&mut peer).await.unwrap(), [3]);
            assert!(rx.read(&mut peer).await.unwrap().is_empty());
            assert!(peer.read_u8().await.is_err());
        };
        tokio::join!(send, receive);
    }
}
