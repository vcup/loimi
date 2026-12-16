//! DNS over TLS on an already connected, policy-routed TCP socket.
use super::{DnsAuthorization, read_tcp_message, tcp_message};
use crate::{Error, config::DnsTls};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio_rustls::rustls::{
    ClientConfig, ClientConnection, RootCertStore, Stream,
    pki_types::{CertificateDer, ServerName},
};

#[derive(Clone)]
pub(crate) struct Client {
    config: Arc<ClientConfig>,
    name: ServerName<'static>,
}

fn read_ca(path: &std::path::Path) -> io::Result<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    const LIMIT: u64 = 1024 * 1024;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(bytes)
}

#[test]
fn ca_source_is_bounded_and_regular() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ca.der");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(1024 * 1024 + 1).unwrap();
    assert!(read_ca(&path).is_err());
    let pipe = dir.path().join("pipe");
    let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(read_ca(&pipe).is_err());
}

impl Client {
    pub(crate) fn new(cfg: &DnsTls) -> Result<Self, Error> {
        let name = ServerName::try_from(cfg.server_name.clone())
            .map_err(|_| invalid("invalid DNS TLS server name"))?;
        let roots = if let Some(path) = &cfg.ca_file {
            let der = read_ca(path).map_err(|_| invalid("cannot read DNS TLS CA"))?;
            let mut roots = RootCertStore::empty();
            roots
                .add(CertificateDer::from(der))
                .map_err(|_| invalid("invalid DNS TLS CA"))?;
            roots
        } else {
            RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned())
        };
        #[allow(deprecated)]
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|_| invalid("unsupported DNS TLS versions"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            config: Arc::new(config),
            name,
        })
    }

    pub(super) fn exchange(
        &self,
        stream: TcpStream,
        query: &[u8],
        deadline: Instant,
        authorization: DnsAuthorization,
    ) -> Result<Vec<u8>, Error> {
        if query.len() > u16::MAX as usize {
            return Err(super::refused("dns_query", "DNS TLS query too large"));
        }
        authorization.check()?;
        let mut socket = Socket {
            stream,
            deadline,
            authorization,
        };
        let mut conn = ClientConnection::new(self.config.clone(), self.name.clone())
            .map_err(|_| invalid("cannot initialize DNS TLS"))?;
        while conn.is_handshaking() {
            conn.complete_io(&mut socket).map_err(failure)?;
        }
        authorization.check()?;
        let mut tls = Stream::new(&mut conn, &mut socket);
        tls.write_all(&tcp_message(query)).map_err(failure)?;
        tls.flush().map_err(failure)?;
        let response = read_tcp_message(&mut tls)
            .map_err(failure)?
            .ok_or_else(|| failure(io::ErrorKind::UnexpectedEof.into()))?;
        authorization.check()?;
        socket.remaining().map_err(failure)?;
        Ok(response)
    }
}

fn invalid(message: &'static str) -> Error {
    Error::new("lan_dns", message).with_kind("dns_tls")
}

fn failure(err: io::Error) -> Error {
    match err.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
            Error::new("lan_dns", "DNS TLS exchange timed out").with_kind("timeout")
        }
        _ => Error::new("lan_dns", "DNS TLS exchange failed").with_kind("transport_error"),
    }
}

// A single rustls operation can perform many socket reads and writes.
struct Socket {
    stream: TcpStream,
    deadline: Instant,
    authorization: DnsAuthorization,
}

impl Socket {
    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(buf)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.authorization
            .check()
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
