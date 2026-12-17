use loimi_core::{Error, config::Config};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const LISTEN: &str = "127.0.0.1:8787";

fn template(token: &str) -> String {
    format!(
        r#"schema 1

management {{
    listen "{LISTEN}"
    token "{token}"
}}

dns {{
    upstream "127.0.0.1:53"
}}
"#
    )
}

#[test]
fn bootstrap_matches_kdl_schema() {
    let token = "ab".repeat(32);
    let config = Config::parse(&template(&token)).unwrap();
    assert!(config.management.token == token);
    assert!(config.management.listen.ip().is_loopback());
    assert!(!config.lan.enabled);
}

fn private_directory(path: &Path) -> io::Result<&Path> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = fs::metadata(parent)?;
    if directory.uid() != fs::metadata("/proc/self")?.uid() || directory.mode() & 0o022 != 0 {
        return Err(io::Error::other(
            "choose a directory you own that is not writable by group or others",
        ));
    }
    Ok(parent)
}

fn create(path: &Path, parent: &Path) -> io::Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let text = template(&token);
    // Publish a complete private file, even if two commands race to initialize it.
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(text)
}

pub fn init(path: &Path) -> Result<serde_json::Value, Error> {
    private_directory(path)
        .and_then(|parent| create(path, parent))
        .map_err(|e| Error::new("config_init", format!("{}: {e}", path.display())))?;
    Ok(
        serde_json::json!({"schema_version":1,"status":"created","path":path.to_string_lossy(),"listen":LISTEN}),
    )
}

fn local_config(path: &Path) -> io::Result<String> {
    let parent = private_directory(path)?;
    match create(path, parent) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            let meta = file.metadata()?;
            if !meta.is_file()
                || meta.mode() & 0o7777 != 0o600
                || meta.len() > 1024
                || meta.uid() != fs::metadata(parent)?.uid()
            {
                return Err(io::Error::other(
                    "expected a private 0600 local configuration",
                ));
            }
            let mut text = String::new();
            file.take(1025).read_to_string(&mut text)?;
            Ok(text)
        }
        result => result,
    }
}

pub async fn serve(path: &Path) -> Result<(), Error> {
    let text = local_config(path)
        .map_err(|e| Error::new("bootstrap", format!("{}: {e}", path.display())))?;
    let refused = || {
        Error::new(
            "bootstrap",
            "quickstart requires an unmodified starter file. Review the configuration before running loimi serve",
        )
    };
    let config = Config::parse(&text).map_err(|_| refused())?;
    let token = &config.management.token;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) || text != template(token)
    {
        return Err(refused());
    }
    // Skip gateway lifecycle and persisted WAN overrides on quickstart.
    let router = loimi::api::build_router(&config)
        .map_err(|_| Error::new("bootstrap", "cannot initialize local management"))?;
    let addr = config.management.listen;
    // Install handlers before accepting the first connection. This mode must
    // not enter serve_with_lan: it deliberately ignores stored WAN overrides.
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| Error::new("bootstrap", format!("{addr}: {e}")))?;
    eprintln!("Open http://{addr}/ — management token in {:?}", path);
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        })
        .await
        .map_err(|e| Error::new("bootstrap", e.to_string()))
}
