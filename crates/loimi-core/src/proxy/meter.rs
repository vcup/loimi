//! Plaintext payload at the outbound tunnel boundary, after protocol negotiation.
use serde_json::{Value, json};
use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    task::{Context, Poll, ready},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

#[derive(Default)]
pub(super) struct Meter {
    upload: AtomicU64,
    download: AtomicU64,
    udp_up: AtomicU64,
    udp_down: AtomicU64,
    pub(super) udp_capacity_rejections: AtomicU64,
    pub(super) udp_queue_full_drops: AtomicU64,
    pub(super) udp_message_too_large: AtomicU64,
    pub(super) udp_empty_unsupported: AtomicU64,
    pub(super) udp_direct_refused: AtomicU64,
    pub(super) udp_relay_refused: AtomicU64,
    pub(super) dns_health_timeouts: AtomicU64,
    last: std::sync::Mutex<Option<TcpEnd>>,
    dial: std::sync::Mutex<Option<(&'static str, &'static str)>>,
}
#[derive(Clone, Copy, serde::Serialize)]
struct TcpEnd {
    upload_bytes: u64,
    flushed_upload_bytes: u64,
    download_bytes: u64,
    reason: &'static str,
}
impl Meter {
    pub(super) fn dial_result<T>(
        &self,
        network: &'static str,
        result: Result<Result<T, &'static str>, tokio::time::error::Elapsed>,
    ) -> Option<T> {
        match result.unwrap_or(Err("deadline")) {
            Ok(value) => Some(value),
            Err(reason) => {
                *self.dial.lock().unwrap() = Some((network, reason));
                None
            }
        }
    }
    pub(super) fn last_dial_failure(&self) -> Option<Value> {
        self.dial
            .lock()
            .unwrap()
            .map(|(network, reason)| json!({"network":network,"reason":reason}))
    }
    pub(super) fn last_tcp(&self) -> Option<Value> {
        self.last.lock().unwrap().map(|e| json!(e))
    }
    pub(super) fn wrap<T>(self: &Arc<Self>, inner: T) -> Metered<T> {
        Metered {
            inner,
            meter: self.clone(),
            end: TcpEnd {
                upload_bytes: 0,
                flushed_upload_bytes: 0,
                download_bytes: 0,
                reason: "cancelled",
            },
        }
    }
    pub(super) fn udp_upload(&self, n: usize) {
        self.upload.fetch_add(n as u64, Relaxed);
        self.udp_up.fetch_add(1, Relaxed);
    }
    pub(super) fn udp_download(&self, n: usize) {
        self.download.fetch_add(n as u64, Relaxed);
        self.udp_down.fetch_add(1, Relaxed);
    }
    pub(super) fn snapshot(&self) -> Value {
        json!({
        "upload_bytes":self.upload.load(Relaxed),"download_bytes":self.download.load(Relaxed),
        "udp_upload_packets":self.udp_up.load(Relaxed),"udp_download_packets":self.udp_down.load(Relaxed),
        "udp_capacity_rejections":self.udp_capacity_rejections.load(Relaxed),
        "udp_queue_full_drops":self.udp_queue_full_drops.load(Relaxed)
        })
    }
}

pub(super) struct Metered<T> {
    inner: T,
    meter: Arc<Meter>,
    end: TcpEnd,
}
impl<T> Metered<T> {
    pub(super) fn finish(&mut self, result: io::Result<()>) {
        self.end.reason = match result {
            Ok(()) => "completed",
            Err(e) if super::egress::withdrawn(&e) => "source_withdrawn",
            Err(e) => match e.kind() {
                io::ErrorKind::UnexpectedEof => "unexpected_eof",
                io::ErrorKind::BrokenPipe => "broken_pipe",
                io::ErrorKind::ConnectionReset => "reset",
                io::ErrorKind::TimedOut => "timeout",
                _ => "io_error",
            },
        }
    }
}
impl<T> Drop for Metered<T> {
    fn drop(&mut self) {
        *self.meter.last.lock().unwrap() = Some(self.end);
    }
}
impl<T: AsyncRead + Unpin> AsyncRead for Metered<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.inner).poll_read(cx, buf))?;
        self.end.download_bytes += (buf.filled().len() - before) as u64;
        self.meter
            .download
            .fetch_add((buf.filled().len() - before) as u64, Relaxed);
        Poll::Ready(Ok(()))
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for Metered<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let n = ready!(Pin::new(&mut self.inner).poll_write(cx, buf))?;
        self.end.upload_bytes += n as u64;
        self.meter.upload.fetch_add(n as u64, Relaxed);
        Poll::Ready(Ok(n))
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(Pin::new(&mut self.inner).poll_flush(cx))?;
        self.end.flushed_upload_bytes = self.end.upload_bytes;
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(Pin::new(&mut self.inner).poll_shutdown(cx))?;
        self.end.flushed_upload_bytes = self.end.upload_bytes;
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::transport::Tunnel;
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    #[tokio::test]
    async fn cancelled_write_preserves_last_flush() {
        let meter = Arc::new(Meter::default());
        let (stream, _peer) = duplex(32);
        let mut s = meter.wrap(stream);
        s.write_all(b"done").await.unwrap();
        s.flush().await.unwrap();
        s.write_all(b"buffered").await.unwrap();
        drop(s);
        let end = meter.last_tcp().unwrap();
        assert_eq!(end["upload_bytes"], 12);
        assert_eq!(end["flushed_upload_bytes"], 4);
    }
    #[tokio::test]
    async fn segmented_half_close() {
        let meter = Arc::new(Meter::default());
        let (stream, mut peer) = duplex(2);
        let mut stream = meter.wrap(Box::new(stream) as Box<dyn Tunnel>);
        let send = async {
            stream.write_all(b"prefix").await.unwrap();
            stream.write_all(b"body").await.unwrap();
            stream.shutdown().await.unwrap();
            let mut reply = vec![];
            stream.read_to_end(&mut reply).await.unwrap();
            assert_eq!(reply, b"response");
        };
        let respond = async {
            let mut request = vec![];
            peer.read_to_end(&mut request).await.unwrap();
            assert_eq!(request, b"prefixbody");
            peer.write_all(b"response").await.unwrap();
            peer.shutdown().await.unwrap();
        };
        tokio::join!(send, respond);
        let error = stream.write_all(b"failed").await.unwrap_err();
        stream.finish(Err(error));
        drop(stream);
        assert_eq!(
            meter.last_tcp(),
            Some(
                json!({"upload_bytes":10,"flushed_upload_bytes":10,"download_bytes":8,"reason":"broken_pipe"})
            )
        );
        assert_eq!(
            meter.snapshot(),
            json!({"upload_bytes":10,"download_bytes":8,"udp_upload_packets":0,"udp_download_packets":0,"udp_capacity_rejections":0,"udp_queue_full_drops":0})
        );
    }
    #[tokio::test]
    async fn prefilled_read_and_empty_datagram() {
        let meter = Arc::new(Meter::default());
        let (stream, mut peer) = duplex(4);
        let mut stream = meter.wrap(stream);
        peer.write_all(b"ok").await.unwrap();
        let mut bytes = [0; 4];
        let mut buf = ReadBuf::new(&mut bytes);
        buf.put_slice(b"x");
        std::future::poll_fn(|cx| Pin::new(&mut stream).poll_read(cx, &mut buf))
            .await
            .unwrap();
        assert_eq!(buf.filled(), b"xok");
        drop(stream);
        assert_eq!(
            meter.last_tcp(),
            Some(
                json!({"upload_bytes":0,"flushed_upload_bytes":0,"download_bytes":2,"reason":"cancelled"})
            )
        );
        meter.udp_upload(0);
        meter.udp_upload(7);
        meter.udp_download(3);
        assert_eq!(
            meter.snapshot(),
            json!({"upload_bytes":7,"download_bytes":5,"udp_upload_packets":2,"udp_download_packets":1,"udp_capacity_rejections":0,"udp_queue_full_drops":0})
        );
    }
}
