//! A single writer serializes stream IDs, payloads and FIN. The independent
//! reader never cancels a partially read frame while local commands arrive.
use super::{any_frame as wire, transport::Tunnel};
use std::{
    collections::HashMap,
    io::{self, ErrorKind},
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot},
    time::{Instant, sleep_until, timeout},
};

const LIMIT: usize = 64;
const IDLE: Duration = Duration::from_secs(60);
const WRITE: Duration = Duration::from_secs(10);
const ACK: Duration = Duration::from_secs(3);
const CHUNK: usize = 16384;
type Receipt = oneshot::Receiver<()>;

#[derive(Clone)]
pub(super) struct Session {
    commands: mpsc::Sender<Command>,
    slots: Arc<Semaphore>,
}

enum Command {
    Open(SocketAddr, bool, Stream, Entry, oneshot::Sender<Stream>),
    Write(u32, Vec<u8>, oneshot::Sender<()>),
    Finish(u32, OwnedSemaphorePermit, Option<oneshot::Sender<()>>),
}

struct Entry {
    data: mpsc::Sender<io::Result<Vec<u8>>>,
    ack: Option<oneshot::Sender<io::Result<()>>>,
}

struct Stream {
    id: u32,
    commands: mpsc::Sender<Command>,
    slot: Option<OwnedSemaphorePermit>,
    data: mpsc::Receiver<io::Result<Vec<u8>>>,
    buffered: io::Cursor<Vec<u8>>,
    pending: Option<Receipt>,
    eof: bool,
}

use super::any_padding::Scheme;
pub(super) type Policy = Arc<std::sync::Mutex<Scheme>>;
impl Session {
    pub(super) async fn new(tls: Box<dyn Tunnel>, password: &str) -> io::Result<Self> {
        Self::with_policy(tls, password, Policy::default()).await
    }
    pub(super) async fn with_policy(
        mut tls: Box<dyn Tunnel>,
        password: &str,
        policy: Policy,
    ) -> io::Result<Self> {
        let scheme = policy.lock().unwrap().clone();
        write(&mut tls, &wire::auth(password, scheme.auth_len()?)).await?;
        // Each permit covers one outstanding write plus one final FIN.
        let (commands, rx) = mpsc::channel(2 * LIMIT);
        let (mut reader, writer) = tokio::io::split(tls);
        let (tx, frames) = mpsc::channel(4);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _=tx.closed()=>break,
                    frame=wire::read(&mut reader)=>match frame {
                        Ok(f)=>if tx.send(f).await.is_err(){break},
                        Err(_)=>break,
                    }
                }
            }
        });
        tokio::spawn(async move {
            let _ = run(writer, rx, frames, scheme, policy).await;
        });
        Ok(Self {
            commands,
            slots: Arc::new(Semaphore::new(LIMIT)),
        })
    }
    #[cfg(test)]
    pub(super) async fn unpadded(tls: Box<dyn Tunnel>, password: &str) -> io::Result<Self> {
        let scheme = Scheme::parse(b"stop=1\n0=30-30").unwrap();
        Self::with_policy(tls, password, Arc::new(std::sync::Mutex::new(scheme))).await
    }
    pub(super) fn closed(&self) -> bool {
        self.commands.is_closed()
    }
    pub(super) async fn open(&self, target: SocketAddr) -> io::Result<Box<dyn Tunnel>> {
        self.start(target, false).await
    }
    pub(super) async fn start(&self, target: SocketAddr, udp: bool) -> io::Result<Box<dyn Tunnel>> {
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ErrorKind::WouldBlock)?;
        let (data, rx) = mpsc::channel(17);
        let (ack, confirmed) = oneshot::channel();
        let entry = Entry {
            data,
            ack: Some(ack),
        };
        let stream = Stream {
            id: 0,
            commands: self.commands.clone(),
            slot: Some(slot),
            data: rx,
            buffered: io::Cursor::default(),
            pending: None,
            eof: false,
        };
        let (reply, opened) = oneshot::channel();
        self.commands
            .try_send(Command::Open(target, udp, stream, entry, reply))
            .map_err(|_| ErrorKind::BrokenPipe)?;
        let stream = timeout(WRITE, opened)
            .await?
            .map_err(|_| ErrorKind::BrokenPipe)?;
        timeout(ACK, confirmed)
            .await?
            .map_err(|_| ErrorKind::ConnectionAborted)??;
        Ok(Box::new(stream))
    }
}

async fn write(w: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    timeout(WRITE, async {
        w.write_all(bytes).await?;
        w.flush().await
    })
    .await?
}

async fn send(
    w: &mut (impl AsyncWrite + Unpin),
    scheme: &Scheme,
    packet: &mut u32,
    data: &[u8],
) -> io::Result<()> {
    *packet = packet.saturating_add(1);
    timeout(WRITE, async {
        for record in scheme.records(*packet, data)? {
            w.write_all(&record).await?;
        }
        w.flush().await
    })
    .await?
}
async fn run(
    mut w: impl AsyncWrite + Unpin,
    mut commands: mpsc::Receiver<Command>,
    mut frames: mpsc::Receiver<(u8, u32, Vec<u8>)>,
    scheme: Scheme,
    policy: Policy,
) -> io::Result<()> {
    let mut active = HashMap::<u32, Entry>::new();
    let mut last = 0u32;
    let mut v2 = false;
    let mut packet = 0u32;
    let mut expires = Instant::now() + IDLE;
    loop {
        let busy = !active.is_empty();
        enum Event {
            Local(Command),
            Remote((u8, u32, Vec<u8>)),
        }
        let event = tokio::select! {
            _ = sleep_until(expires), if !busy => break,
            cmd = commands.recv() => cmd.map(Event::Local),
            frame = frames.recv() => frame.map(Event::Remote),
        };
        match event {
            None => break,
            Some(Event::Local(command)) => match command {
                Command::Open(target, udp, mut stream, mut entry, reply) => {
                    if reply.is_closed() {
                        continue;
                    }
                    last = last.checked_add(1).ok_or(ErrorKind::ConnectionAborted)?;
                    let mut bytes = if last == 1 {
                        wire::settings(scheme.md5())
                    } else {
                        Vec::new()
                    };
                    bytes.extend(if udp {
                        wire::open_request(last, &super::any_udp::destination(target))
                    } else {
                        wire::open(last, target)
                    });
                    send(&mut w, &scheme, &mut packet, &bytes).await?;
                    if last == 1 || !v2 {
                        entry.confirm(Ok(()));
                    }
                    stream.id = last;
                    active.insert(last, entry);
                    let _ = reply.send(stream);
                }
                Command::Write(id, data, done) => {
                    if active.contains_key(&id) {
                        send(&mut w, &scheme, &mut packet, &wire::frame(2, id, &data)?).await?;
                        let _ = done.send(());
                    }
                }
                Command::Finish(id, _slot, done) => {
                    if let Some(entry) = active.remove(&id) {
                        send(&mut w, &scheme, &mut packet, &wire::frame(3, id, &[])?).await?;
                        entry.eof();
                    }
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
            },
            Some(Event::Remote((cmd, id, body))) => {
                match cmd {
                    0 | 9 => {}
                    6 if id == 0 => {
                        if let Some(next) = Scheme::parse(&body) {
                            *policy.lock().unwrap() = next;
                        }
                    }
                    10 if id == 0 => v2 = body.split(|b| *b == b'\n').any(|line| line == b"v=2"),
                    8 => send(&mut w, &scheme, &mut packet, &wire::frame(9, id, &[])?).await?,
                    5 => break,
                    3 => {
                        if let Some(entry) = active.remove(&id) {
                            entry.eof();
                        }
                    }
                    7 if body.is_empty() => {
                        if let Some(entry) = active.get_mut(&id) {
                            entry.confirm(Ok(()));
                        }
                    }
                    7 => {
                        if let Some(mut entry) = active.remove(&id) {
                            entry.confirm(Err(ErrorKind::ConnectionRefused.into()));
                            let _ = entry
                                .data
                                .try_send(Err(ErrorKind::ConnectionRefused.into()));
                        }
                    }
                    2 if !body.is_empty() => {
                        if let Some(entry) = active.get(&id) {
                            // Reserve one slot for a terminal indication. A slow
                            // consumer cannot stall unrelated streams.
                            if entry.data.capacity() <= 1 || entry.data.try_send(Ok(body)).is_err()
                            {
                                active.remove(&id);
                                send(&mut w, &scheme, &mut packet, &wire::frame(3, id, &[])?)
                                    .await?;
                            }
                        }
                    }
                    2 => {}
                    _ => return Err(ErrorKind::InvalidData.into()),
                }
            }
        }
        if busy && active.is_empty() {
            expires = Instant::now() + IDLE;
        }
    }
    Ok(())
}

impl Entry {
    fn confirm(&mut self, result: io::Result<()>) {
        if let Some(tx) = self.ack.take() {
            let _ = tx.send(result);
        }
    }
    fn eof(self) {
        let _ = self.data.try_send(Ok(Vec::new()));
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let s = self.get_mut();
        if s.eof || buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        if s.buffered.position() as usize == s.buffered.get_ref().len() {
            let bytes = ready!(s.data.poll_recv(cx)).ok_or(ErrorKind::ConnectionAborted)??;
            if bytes.is_empty() {
                s.eof = true;
                return Poll::Ready(Ok(()));
            }
            s.buffered = io::Cursor::new(bytes);
        }
        Pin::new(&mut s.buffered).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        ready!(self.as_mut().poll_flush(cx))?;
        if self.slot.is_none() || self.data.is_closed() {
            return Poll::Ready(Err(ErrorKind::BrokenPipe.into()));
        }
        let n = data.len().min(CHUNK);
        if n > 0 {
            let (done, pending) = oneshot::channel();
            self.commands
                .try_send(Command::Write(self.id, data[..n].to_vec(), done))
                .map_err(|_| ErrorKind::BrokenPipe)?;
            self.pending = Some(pending);
        }
        Poll::Ready(Ok(n))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(p) = &mut self.pending {
            let result = ready!(Pin::new(p).poll(cx));
            self.pending = None;
            result.map_err(|_| ErrorKind::BrokenPipe)?;
        }
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.as_mut().poll_flush(cx))?;
        if let Some(slot) = self.slot.take() {
            let (done, pending) = oneshot::channel();
            self.commands
                .try_send(Command::Finish(self.id, slot, Some(done)))
                .map_err(|_| ErrorKind::BrokenPipe)?;
            self.pending = Some(pending);
        }
        self.poll_flush(cx)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if self.id != 0
            && let Some(slot) = self.slot.take()
        {
            let _ = self.commands.try_send(Command::Finish(self.id, slot, None));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, duplex};

    #[tokio::test(start_paused = true)]
    async fn ack_timeout_releases_only_pending_stream() {
        let (tls, mut peer) = duplex(4096);
        let session = Session::unpadded(Box::new(tls), "abc").await.unwrap();
        let dst = "192.0.2.1:443".parse().unwrap();
        let mut first = session.open(dst).await.unwrap();
        let mut auth = [0; 64];
        peer.read_exact(&mut auth).await.unwrap();
        for cmd in [4, 1, 2] {
            assert_eq!(wire::read(&mut peer).await.unwrap().0, cmd);
        }
        peer.write_all(&wire::frame(10, 0, b"v=2").unwrap())
            .await
            .unwrap();
        peer.write_all(&wire::frame(2, 1, b"a").unwrap())
            .await
            .unwrap();
        assert_eq!(first.read_u8().await.unwrap(), b'a');
        assert_eq!(
            session.open(dst).await.unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        for cmd in [1, 2, 3] {
            let (op, id, _) = timeout(ACK, wire::read(&mut peer)).await.unwrap().unwrap();
            assert_eq!((op, id), (cmd, 2));
        }
        drop(session);
        first.write_all(b"alive").await.unwrap();
        first.flush().await.unwrap();
        assert_eq!(
            wire::read(&mut peer).await.unwrap(),
            (2, 1, b"alive".to_vec())
        );
    }
    #[tokio::test(start_paused = true)]
    async fn policy_update_only_changes_next_session() {
        let (tls, mut peer) = duplex(4096);
        let policy = Policy::default();
        let session = Session::with_policy(Box::new(tls), "abc", policy.clone())
            .await
            .unwrap();
        peer.read_exact(&mut [0; 64]).await.unwrap();
        let update = b"stop=1\n0=17-17";
        peer.write_all(&wire::frame(6, 0, update).unwrap())
            .await
            .unwrap();
        peer.write_all(&wire::frame(6, 0, b"invalid").unwrap())
            .await
            .unwrap();
        peer.write_all(&wire::frame(8, 7, &[]).unwrap())
            .await
            .unwrap();
        assert_eq!(wire::read(&mut peer).await.unwrap().0, 9);
        assert_eq!(policy.lock().unwrap().auth_len().unwrap(), 17);
        assert_eq!(Policy::default().lock().unwrap().auth_len().unwrap(), 30);
        drop(session);
        let (tls, mut peer) = duplex(1024);
        let _session = Session::with_policy(Box::new(tls), "abc", policy)
            .await
            .unwrap();
        let mut auth = [0; 51];
        peer.read_exact(&mut auth).await.unwrap();
        assert_eq!(&auth[32..34], &[0, 17]);
    }
    #[tokio::test(start_paused = true)]
    async fn idle_session_expires() {
        let (tls, _peer) = duplex(1024);
        let session = Session::unpadded(Box::new(tls), "abc").await.unwrap();
        timeout(IDLE + ACK, session.commands.closed())
            .await
            .unwrap();
        assert!(session.closed());
    }
}
