use loimi_core::{Error, config::Config};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const LISTEN: &str = "127.0.0.1:8787";
const STATE_DIR_NAME: &str = ".loimi-state";

/// Starter configuration written by `config init` and `quickstart`.
///
/// The management state directory is written explicitly so the one-time
/// bootstrap link, accounts, sessions and any self-signed certificate live
/// next to the configuration in a private directory rather than in the
/// process working directory. It is absolute because the configuration
/// validator requires it.
fn template(token: &str, state_dir: &Path) -> String {
    format!(
        r#"schema 1

management {{
    listen "{LISTEN}"
    token "{token}"
    state-dir "{}"
}}

dns {{
    upstream "127.0.0.1:53"
}}
"#,
        state_dir.display()
    )
}

#[test]
fn bootstrap_matches_kdl_schema() {
    let token = "ab".repeat(32);
    let state = Path::new("/tmp/loimi-quickstart-state");
    let config = Config::parse(&template(&token, state)).unwrap();
    assert!(config.management.token == token);
    assert!(config.management.listen.ip().is_loopback());
    assert_eq!(config.management.state_dir.as_deref(), Some(state));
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

/// Absolute state directory derived from the configuration file location:
/// `<config parent>/.loimi-state`. A bare file name (parent is empty) is
/// resolved against the process working directory.
fn state_dir(path: &Path, parent: &Path) -> io::Result<PathBuf> {
    let _ = path;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    Ok(std::path::absolute(parent)?.join(STATE_DIR_NAME))
}

fn create(path: &Path, parent: &Path) -> io::Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let text = template(&token, &state_dir(path, parent)?);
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

/// Serve the unmodified quickstart configuration until SIGINT/SIGTERM.
///
/// This mode deliberately does not enter `serve_with_lan`: it ignores stored
/// WAN overrides and never takes over the network. The one-time bootstrap
/// link is printed once when this process created the token; later starts say
/// how to rotate it instead of printing a token it cannot recover.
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
    let expected_state = state_dir(path, path.parent().unwrap_or(Path::new(".")))
        .map_err(|e| Error::new("bootstrap", format!("{}: {e}", path.display())))?;
    if token.len() != 64
        || !token.bytes().all(|b| b.is_ascii_hexdigit())
        || text != template(token, &expected_state)
    {
        return Err(refused());
    }
    // Open the administrator store first so a freshly created bootstrap token
    // is printed once, before the router is built with the same state dir.
    let store = loimi::auth::AuthStore::load_for(&config, Some(path))?;
    if let Some(message) = store.startup_message() {
        eprintln!("{message}");
    }
    if let Err(error) = loimi::observability::start(&config, &expected_state) {
        tracing::warn!(%error, "observability sampler did not start");
    }
    let router = loimi::api::build_router_at(&config, path)
        .map_err(|_| Error::new("bootstrap", "cannot initialize local management"))?;
    let addr = config.management.listen;
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| Error::new("bootstrap", format!("{addr}: {e}")))?;
    let shutdown = async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    };
    // Quickstart only ever serves an unmodified starter file: loopback, plain
    // HTTP. TLS and remote management are configured explicitly before `serve`.
    // SIGINT/SIGTERM drains within the bounded shutdown grace; a connection
    // task that never stops cannot hold the process open forever.
    match tokio::time::timeout(
        loimi::api::SHUTDOWN_GRACE,
        axum::serve(listener, router).with_graceful_shutdown(shutdown),
    )
    .await
    {
        Ok(result) => result.map_err(|e| Error::new("bootstrap", e.to_string())),
        Err(_) => {
            tracing::warn!(
                "quickstart HTTP server did not drain within {}s; closing connections",
                loimi::api::SHUTDOWN_GRACE.as_secs()
            );
            Ok(())
        }
    }
}
