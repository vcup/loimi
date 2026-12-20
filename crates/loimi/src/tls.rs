//! Management TLS: server acceptor, self-signed certificate material and
//! external certificate loading.
//!
//! The management listener stays a plain `tokio::net::TcpListener` through the
//! WAN/LAN generation handoff (the listener is duplicated with `try_clone` and
//! re-wrapped for every generation). The `TlsAcceptor` travels beside it as an
//! immutable clone and the handshake happens when `serve_management` accepts a
//! connection, so a reload can never drop the TLS configuration or downgrade a
//! listener to plaintext. Plaintext is still possible only for a loopback
//! listener without a `management.tls` block (configuration validation
//! refuses anything else).

use loimi_core::{
    Error,
    config::{Config, ManagementTls},
};
use std::sync::Mutex;
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self, RootCertStore, ServerConfig,
        pki_types::{
            CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, pem::PemObject,
        },
    },
};

/// How long before expiry a self-signed management certificate is rotated.
const ROTATE_BEFORE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Lifetime of a generated self-signed management certificate.
const LIFETIME: Duration = Duration::from_secs(365 * 24 * 60 * 60);

const SELF_SIGNED_CERT: &str = "tls-self-signed.cert.der";
const SELF_SIGNED_KEY: &str = "tls-self-signed.key.der";
const SELF_SIGNED_META: &str = "tls-self-signed.json";

/// Combined async stream trait for a TLS-wrapped connection. Rust trait objects
/// cannot list two non-auto traits, so the pair is one local trait.
pub trait AsyncReadWrite: AsyncRead + AsyncWrite {}
impl<T: AsyncRead + AsyncWrite + ?Sized> AsyncReadWrite for T {}

/// Loaded server-side TLS configuration. Cloned into every listener generation.
#[derive(Clone)]
pub struct ServerTls {
    acceptor: TlsAcceptor,
    /// Identity clients verify: `tls.server-name`, else the listen host.
    pub server_name: String,
    /// DER certificate to trust when the certificate is self-signed and no
    /// external CA file was configured. Same-host CLI reads it automatically.
    pub trust_anchor: Option<PathBuf>,
}

/// The management listener's TLS material for this process.
///
/// The management listener is bound once per process and its TLS identity is
/// fixed at startup: `serve_with_lan`, the WAN generation supervisor and the
/// quickstart server all serve the same management listener, so the acceptor
/// lives here instead of being threaded through eight internal signatures.
/// A configuration change to `management.tls` takes effect on restart, which
/// is the same rule as the listen address and token.
static INSTALLED: Mutex<Option<ServerTls>> = Mutex::new(None);

/// Install the TLS material for the management listener. Replaces any previous
/// value (used by tests and by the quickstart server).
pub fn set_installed(tls: Option<ServerTls>) {
    *INSTALLED.lock().unwrap_or_else(|e| e.into_inner()) = tls;
}

/// The TLS material currently installed for the management listener.
pub fn installed() -> Option<ServerTls> {
    INSTALLED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Load and install TLS for `config` when it is not installed yet.
///
/// Called at the start of every management-serving entry point. A configuration
/// without `management.tls` installs nothing (loopback plaintext only; the
/// validator refuses non-loopback plaintext).
pub fn ensure_installed(config: &Config) -> Result<(), Error> {
    if config.management.tls.is_none() {
        return Ok(());
    }
    if installed().is_some() {
        return Ok(());
    }
    let path = loimi_core::proxy::runtime::config_path();
    let state_dir = crate::state::management_dir(config, path.as_deref())
        .map_err(|error| invalid(format!("management state-dir: {error}")))?;
    let loaded = load(config, &state_dir)?;
    set_installed(loaded);
    Ok(())
}

impl ServerTls {
    pub fn acceptor(&self) -> TlsAcceptor {
        self.acceptor.clone()
    }
}

/// Complete the server-side TLS handshake for one accepted TCP connection.
///
/// Returns a boxed stream so the HTTP server can be generic over plaintext and
/// TLS without duplicating its connection loop. The handshake is bounded so a
/// client that never finishes it cannot pin a connection task forever.
pub async fn accept(
    tls: &ServerTls,
    socket: tokio::net::TcpStream,
) -> io::Result<Box<dyn AsyncReadWrite + Unpin + Send>> {
    let stream = tokio::time::timeout(Duration::from_secs(10), tls.acceptor().accept(socket))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "TLS handshake timed out"))??;
    Ok(Box::new(stream))
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new("config_tls", message)
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    // The workspace selects ring. rustls deprecates this provider because it
    // lacks post-quantum key exchange; certificate and hostname verification
    // remain enabled.
    #[allow(deprecated)]
    Arc::new(rustls::crypto::ring::default_provider())
}

fn server_config(
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> Result<ServerConfig, Error> {
    let mut config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|error| invalid(format!("TLS configuration: {error}")))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|error| invalid(format!("TLS certificate and key do not match: {error}")))?;
    // The management server speaks HTTP/1.1 only; advertise exactly that so a
    // client offering h2 negotiates down instead of assuming HTTP/2.
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(config)
}

fn read(path: &Path, label: &str) -> Result<Vec<u8>, Error> {
    fs::read(path).map_err(|error| invalid(format!("{label} {}: {error}", path.display())))
}

fn parse_certificates(bytes: &[u8], label: &str) -> Result<Vec<CertificateDer<'static>>, Error> {
    let is_pem = bytes.windows(11).any(|window| window == b"-----BEGIN ");
    let certs: Vec<CertificateDer<'static>> = if is_pem {
        CertificateDer::pem_slice_iter(bytes)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| invalid(format!("{label}: invalid PEM certificate: {error}")))?
    } else {
        vec![CertificateDer::from(bytes.to_vec())]
    };
    if certs.is_empty() {
        return Err(invalid(format!("{label}: no certificate found")));
    }
    Ok(certs)
}

fn parse_private_key(bytes: &[u8], label: &str) -> Result<PrivateKeyDer<'static>, Error> {
    let is_pem = bytes.windows(11).any(|window| window == b"-----BEGIN ");
    if is_pem {
        PrivateKeyDer::from_pem_slice(bytes)
            .map_err(|error| invalid(format!("{label}: invalid PEM private key: {error}")))
    } else {
        // DER keys are accepted in PKCS#8 form; that is what rcgen writes and
        // what most tooling exports.
        Ok(PrivatePkcs8KeyDer::from(bytes.to_vec()).into())
    }
}

/// Load external certificate and key files from `management.tls`.
pub fn load_external(tls: &ManagementTls) -> Result<ServerConfig, Error> {
    let cert_file = tls
        .cert_file
        .as_deref()
        .ok_or_else(|| invalid("management.tls.cert-file is required with key-file"))?;
    let key_file = tls
        .key_file
        .as_deref()
        .ok_or_else(|| invalid("management.tls.key-file is required with cert-file"))?;
    let certs = parse_certificates(
        &read(cert_file, "management.tls.cert-file")?,
        "management.tls.cert-file",
    )?;
    let key = parse_private_key(
        &read(key_file, "management.tls.key-file")?,
        "management.tls.key-file",
    )?;
    server_config(certs, key)
}

/// The names a self-signed certificate must cover.
fn self_signed_names(config: &Config, tls: &ManagementTls) -> Vec<String> {
    let mut names: Vec<String> = vec!["localhost".into(), "127.0.0.1".into(), "::1".into()];
    let listen = config.management.listen.ip();
    if !listen.is_unspecified() && !listen.is_multicast() {
        names.push(listen.to_string());
    }
    if let Some(name) = &tls.server_name {
        names.push(name.clone());
    }
    if let Some(url) = &config.management.public_url
        && let Ok(parsed) = url::Url::parse(url)
        && let Some(host) = parsed.host_str()
    {
        names.push(host.trim_matches(['[', ']']).to_owned());
    }
    if let Ok(hostname) = fs::read_to_string("/proc/sys/kernel/hostname") {
        let hostname = hostname.trim();
        if !hostname.is_empty() {
            names.push(hostname.to_owned());
        }
    }
    let mut unique = Vec::new();
    for name in names {
        let name = name.trim().to_owned();
        if name.is_empty() || unique.contains(&name) {
            continue;
        }
        // rcgen rejects names that are neither an IP nor a valid DNS name; a
        // hostname with an underscore must not make the whole certificate fail.
        if name.parse::<std::net::IpAddr>().is_ok()
            || rcgen::CertificateParams::new(vec![name.clone()]).is_ok()
        {
            unique.push(name);
        }
    }
    unique
}

struct SelfSignedMeta {
    not_after: u64,
    names: Vec<String>,
}

fn read_meta(path: &Path) -> Option<SelfSignedMeta> {
    let value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    Some(SelfSignedMeta {
        not_after: value["not_after"].as_u64()?,
        names: value["names"]
            .as_array()?
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect(),
    })
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Generate a fresh self-signed certificate in the management state directory.
fn generate_self_signed(
    state_dir: &Path,
    names: &[String],
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), Error> {
    let now = time::OffsetDateTime::now_utc();
    let mut params = rcgen::CertificateParams::new(names.to_vec()).map_err(|error| {
        invalid(format!(
            "cannot build self-signed certificate names: {error}"
        ))
    })?;
    params.not_before = now - time::Duration::minutes(5);
    params.not_after = now + time::Duration::seconds(LIFETIME.as_secs() as i64);
    params.distinguished_name.push(
        rcgen::DnType::CommonName,
        names.first().cloned().unwrap_or_else(|| "loimi".into()),
    );
    params.is_ca = rcgen::IsCa::NoCa;
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::DigitalSignature,
        rcgen::KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let key = rcgen::KeyPair::generate()
        .map_err(|error| invalid(format!("cannot generate TLS key: {error}")))?;
    let cert = params
        .self_signed(&key)
        .map_err(|error| invalid(format!("cannot sign self-signed certificate: {error}")))?;
    let cert_der = cert.der().clone();
    let key_der = key.serialize_der();
    write_private(&state_dir.join(SELF_SIGNED_KEY), &key_der)
        .map_err(|error| invalid(format!("cannot write self-signed key: {error}")))?;
    write_private(&state_dir.join(SELF_SIGNED_CERT), cert_der.as_ref())
        .map_err(|error| invalid(format!("cannot write self-signed certificate: {error}")))?;
    let meta = serde_json::json!({
        "not_after": now_secs() + LIFETIME.as_secs(),
        "names": names,
    });
    write_private(
        &state_dir.join(SELF_SIGNED_META),
        meta.to_string().as_bytes(),
    )
    .map_err(|error| {
        invalid(format!(
            "cannot write self-signed certificate metadata: {error}"
        ))
    })?;
    Ok((vec![cert_der], PrivatePkcs8KeyDer::from(key_der).into()))
}

fn self_signed_usable(state_dir: &Path, names: &[String]) -> bool {
    let now = now_secs();
    let Some(meta) = read_meta(&state_dir.join(SELF_SIGNED_META)) else {
        return false;
    };
    let mut expected = names.to_vec();
    expected.sort();
    let mut stored = meta.names.clone();
    stored.sort();
    stored == expected
        && meta.not_after > now + ROTATE_BEFORE.as_secs()
        && state_dir.join(SELF_SIGNED_CERT).is_file()
        && state_dir.join(SELF_SIGNED_KEY).is_file()
}

/// Reuse the generated certificate or rotate it. Returns whether a new
/// certificate was generated (rotation or first use).
fn load_self_signed(
    state_dir: &Path,
    names: &[String],
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>, bool), Error> {
    if self_signed_usable(state_dir, names) {
        let certs = parse_certificates(
            &read(&state_dir.join(SELF_SIGNED_CERT), "self-signed certificate")?,
            "self-signed certificate",
        )?;
        let key = parse_private_key(
            &read(&state_dir.join(SELF_SIGNED_KEY), "self-signed key")?,
            "self-signed key",
        )?;
        return Ok((certs, key, false));
    }
    let (certs, key) = generate_self_signed(state_dir, names)?;
    Ok((certs, key, true))
}

fn load_state_dir(_config: &Config, state_dir: &Path) -> Result<PathBuf, Error> {
    crate::state::ensure_private_dir(state_dir).map_err(|error| {
        invalid(format!(
            "management state-dir {}: {error}",
            state_dir.display()
        ))
    })?;
    Ok(state_dir.to_path_buf())
}

/// Load the server TLS configuration for `config`, if `management.tls` is set.
///
/// Self-signed material is created or rotated in `state_dir` (0700 directory,
/// 0600 files). External certificates are read from the configured paths.
pub fn load(config: &Config, state_dir: &Path) -> Result<Option<ServerTls>, Error> {
    let Some(tls) = &config.management.tls else {
        return Ok(None);
    };
    let server_name =
        tls.server_name
            .clone()
            .unwrap_or_else(|| match config.management.listen.ip() {
                ip if ip.is_unspecified() => "localhost".into(),
                ip => ip.to_string(),
            });
    if tls.cert_file.is_some() {
        let server = load_external(tls)?;
        return Ok(Some(ServerTls {
            acceptor: TlsAcceptor::from(Arc::new(server)),
            server_name,
            trust_anchor: None,
        }));
    }
    let dir = load_state_dir(config, state_dir)?;
    let names = self_signed_names(config, tls);
    let (certs, key, generated) = load_self_signed(&dir, &names)?;
    if generated {
        tracing::info!(
            state_dir = %dir.display(),
            names = ?names,
            "management TLS self-signed certificate generated or rotated"
        );
    } else {
        tracing::info!(
            state_dir = %dir.display(),
            "management TLS self-signed certificate reused"
        );
    }
    let server = server_config(certs, key)?;
    Ok(Some(ServerTls {
        acceptor: TlsAcceptor::from(Arc::new(server)),
        server_name,
        trust_anchor: Some(dir.join(SELF_SIGNED_CERT)),
    }))
}

/// Offline validation used by `config check`: external material must parse; a
/// self-signed configuration only needs the state directory path to resolve.
/// Nothing is written.
pub fn validate(config: &Config, state_dir: &Path) -> Result<(), Error> {
    let Some(tls) = &config.management.tls else {
        return Ok(());
    };
    if tls.cert_file.is_some() {
        load_external(tls)?;
    } else if state_dir.as_os_str().is_empty() {
        return Err(invalid("management state-dir must not be empty"));
    }
    Ok(())
}

/// Trust anchors for a management client.
///
/// With no explicit anchor the public webpki roots are used (a certificate
/// issued by a public CA). An explicit CA file (PEM or DER, from `--ca`,
/// `management.tls.ca-file`, or the same-host self-signed anchor) *replaces*
/// the public roots: a self-signed or private-CA deployment says exactly which
/// certificate it trusts, and nothing else is accepted.
pub fn client_roots(ca: Option<&Path>) -> Result<RootCertStore, Error> {
    let Some(path) = ca else {
        return Ok(RootCertStore::from_iter(
            webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
        ));
    };
    let mut roots = RootCertStore::empty();
    let bytes = read(path, "CA file")?;
    let certs = parse_certificates(&bytes, "CA file")?;
    for cert in certs {
        roots
            .add(cert)
            .map_err(|error| invalid(format!("CA file {}: {error}", path.display())))?;
    }
    Ok(roots)
}

/// Parse a server identity (DNS name or IP) for client verification/SNI.
pub fn server_name(name: &str) -> Result<ServerName<'static>, Error> {
    ServerName::try_from(name.to_owned())
        .map_err(|_| Error::new("client_tls", format!("invalid TLS server name {name:?}")))
}

/// Build a client TLS connector for the management API.
pub fn client_config(ca: Option<&Path>) -> Result<Arc<rustls::ClientConfig>, Error> {
    let roots = client_roots(ca)?;
    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|error| Error::new("client_tls", error.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The DER path of the self-signed certificate in `state_dir`, if one exists.
pub fn self_signed_anchor(state_dir: &Path) -> Option<PathBuf> {
    let path = state_dir.join(SELF_SIGNED_CERT);
    path.is_file().then_some(path)
}

/// Resolve the management state directory without creating it.
pub fn state_dir(config: &Config, config_path: Option<&Path>) -> Result<PathBuf, Error> {
    crate::state::management_dir_path(config, config_path)
        .map_err(|error| invalid(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn config(tls: &str) -> Config {
        Config::parse(&format!(
            r#"schema 1
management {{
    listen "127.0.0.1:8787"
    token "0123456789abcdef0123456789abcdef"
    state-dir "/tmp/loimi-tls-test"
    tls {{ {tls} }}
}}
dns {{ upstream "192.0.2.1:53"; }}
"#
        ))
        .unwrap()
    }

    fn pem(label: &str, der: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = format!("-----BEGIN {label}-----\n");
        for chunk in der.chunks(48) {
            let mut line = String::new();
            for group in chunk.chunks(3) {
                let b0 = group[0] as u32;
                let b1 = group.get(1).copied().unwrap_or(0) as u32;
                let b2 = group.get(2).copied().unwrap_or(0) as u32;
                let value = (b0 << 16) | (b1 << 8) | b2;
                line.push(TABLE[((value >> 18) & 63) as usize] as char);
                line.push(TABLE[((value >> 12) & 63) as usize] as char);
                line.push(if group.len() > 1 {
                    TABLE[((value >> 6) & 63) as usize] as char
                } else {
                    '='
                });
                line.push(if group.len() > 2 {
                    TABLE[(value & 63) as usize] as char
                } else {
                    '='
                });
            }
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str(&format!("-----END {label}-----\n"));
        out
    }

    #[test]
    fn self_signed_material_is_private_rotated_and_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let parsed = config(r#"server-name "gw.example""#);
        let loaded = load(&parsed, &state).unwrap().unwrap();
        assert_eq!(loaded.server_name, "gw.example");
        let anchor = loaded.trust_anchor.clone().unwrap();
        assert_eq!(
            fs::metadata(&anchor).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let key = state.join(SELF_SIGNED_KEY);
        assert_eq!(
            fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A second load reuses the same certificate material.
        let before = fs::read(&anchor).unwrap();
        let again = load(&parsed, &state).unwrap().unwrap();
        assert_eq!(again.trust_anchor.unwrap(), anchor);
        assert_eq!(fs::read(&anchor).unwrap(), before);
        // The generated certificate parses as a trust anchor.
        let roots = client_roots(Some(&anchor)).unwrap();
        assert_eq!(roots.roots.len(), 1);
        // Changing the configured names rotates the certificate.
        let changed = config(r#"server-name "other.example""#);
        let rotated = load(&changed, &state).unwrap().unwrap();
        assert_ne!(fs::read(rotated.trust_anchor.unwrap()).unwrap(), before);
        // A certificate inside the rotation window (< 30 days to expiry) is
        // replaced even though the names still match; accounts and sessions in
        // the same directory are untouched by rotation.
        let meta_path = state.join(SELF_SIGNED_META);
        let mut meta: serde_json::Value =
            serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        meta["not_after"] = serde_json::json!(now_secs() + 29 * 24 * 60 * 60);
        fs::write(&meta_path, meta.to_string()).unwrap();
        let expiring = fs::read(state.join(SELF_SIGNED_CERT)).unwrap();
        let renewed = load(&changed, &state).unwrap().unwrap();
        assert_ne!(fs::read(renewed.trust_anchor.unwrap()).unwrap(), expiring);
        // The private key is regenerated together with the certificate.
        assert_eq!(
            fs::metadata(&key).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A metadata file whose names no longer match also forces rotation.
        let mut stale: serde_json::Value =
            serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
        stale["names"] = serde_json::json!(["elsewhere.invalid"]);
        fs::write(&meta_path, stale.to_string()).unwrap();
        let before_stale = fs::read(state.join(SELF_SIGNED_CERT)).unwrap();
        let rotated_again = load(&changed, &state).unwrap().unwrap();
        assert_ne!(
            fs::read(rotated_again.trust_anchor.unwrap()).unwrap(),
            before_stale
        );
    }

    #[test]
    fn external_certificate_and_key_must_pair() {
        let dir = tempfile::tempdir().unwrap();
        let generated = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let cert_der = generated.cert.der().as_ref().to_vec();
        let key_der = generated.signing_key.serialize_der();
        for (cert_bytes, key_bytes, label) in [
            (cert_der.clone(), key_der.clone(), "der"),
            (
                pem("CERTIFICATE", &cert_der).into_bytes(),
                pem("PRIVATE KEY", &key_der).into_bytes(),
                "pem",
            ),
        ] {
            let cert = dir.path().join(format!("cert.{label}"));
            let key = dir.path().join(format!("key.{label}"));
            fs::write(&cert, &cert_bytes).unwrap();
            fs::write(&key, &key_bytes).unwrap();
            let parsed = config(&format!(
                r#"cert-file "{}"; key-file "{}";"#,
                cert.display(),
                key.display()
            ));
            let loaded = load(&parsed, &dir.path().join("state")).unwrap().unwrap();
            assert!(loaded.trust_anchor.is_none(), "{label}");
        }
    }

    #[test]
    fn broken_external_material_is_a_named_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let cert = dir.path().join("cert.der");
        let key = dir.path().join("key.der");
        fs::write(&cert, b"not a certificate").unwrap();
        fs::write(&key, b"not a key").unwrap();
        let parsed = config(&format!(
            r#"cert-file "{}"; key-file "{}";"#,
            cert.display(),
            key.display()
        ));
        let error = match load(&parsed, &dir.path().join("state")) {
            Ok(_) => panic!("broken certificate unexpectedly loaded"),
            Err(error) => error,
        };
        assert_eq!(error.stage(), "config_tls");
        assert!(!error.message().contains("not a key"));
    }

    #[test]
    fn self_signed_names_cover_loopback_server_name_and_public_url() {
        let mut parsed = config(r#"server-name "gw.example""#);
        parsed.management.public_url = Some("https://public.example:8787".into());
        let tls = parsed.management.tls.as_ref().unwrap();
        let names = self_signed_names(&parsed, tls);
        for expected in [
            "localhost",
            "127.0.0.1",
            "::1",
            "gw.example",
            "public.example",
        ] {
            assert!(
                names.contains(&expected.to_owned()),
                "{expected} missing from {names:?}"
            );
        }
    }

    /// The real handshake: a self-signed management server accepts with
    /// [`accept`] and a client built by [`client_config`] verifies it against
    /// the generated anchor with SNI `localhost`, then carries bytes both ways.
    #[tokio::test]
    async fn self_signed_server_and_client_handshake_with_generated_anchor() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("management");
        let parsed = config(r#"server-name "localhost""#);
        let server = load(&parsed, &state).unwrap().unwrap();
        let anchor = server.trust_anchor.clone().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let accept_task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = accept(&server, socket).await.unwrap();
            let mut buf = [0u8; 5];
            stream.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"hello");
            stream.write_all(b"world").await.unwrap();
            stream.flush().await.unwrap();
        });
        let client = client_config(Some(&anchor)).unwrap();
        let connector = tokio_rustls::TlsConnector::from(client);
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        let mut stream = connector
            .connect(server_name("localhost").unwrap(), tcp)
            .await
            .expect("self-signed anchor must verify the generated certificate");
        stream.write_all(b"hello").await.unwrap();
        stream.flush().await.unwrap();
        let mut buf = [0u8; 5];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"world");
        accept_task.await.unwrap();
        // A client that does not trust the anchor must refuse the handshake.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let parsed = config(r#"server-name "localhost""#);
        let server = load(&parsed, &state).unwrap().unwrap();
        let untrusted_task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let _ = accept(&server, socket).await;
        });
        let untrusted = tokio_rustls::TlsConnector::from(client_config(None).unwrap());
        let tcp = tokio::net::TcpStream::connect(address).await.unwrap();
        assert!(
            untrusted
                .connect(server_name("localhost").unwrap(), tcp)
                .await
                .is_err(),
            "a client without the anchor must not verify the self-signed certificate"
        );
        untrusted_task.abort();
        assert!(server_name("wrong name").is_err());
    }
}
