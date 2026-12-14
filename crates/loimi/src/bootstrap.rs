use loimi_core::{Error, config::Config};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};

const PATH: &str = "loimi.kdl";

fn template(token: &str) -> String {
    format!(
        r#"schema 1

management {{
    listen "127.0.0.1:8787"
    token "{token}"
}}

dns {{
    upstream "127.0.0.1:53"
}}
"#
    )
}

#[test]
fn bootstrap_matches_default_cli_and_kdl_schema() {
    use clap::Parser;
    let cli = loimi::cli::Cli::parse_from(["loimi", "check-config"]);
    assert_eq!(cli.config.config, std::path::Path::new(PATH));
    let token = "ab".repeat(32);
    let config = Config::parse(&template(&token)).unwrap();
    assert!(config.management.token == token);
    assert!(config.management.listen.ip().is_loopback());
    assert!(!config.lan.enabled);
}

fn local_config() -> io::Result<String> {
    let directory = fs::metadata(".")?;
    if directory.uid() != fs::metadata("/proc/self")?.uid() || directory.mode() & 0o022 != 0 {
        return Err(io::Error::other(
            "run in a directory writable only by its owner",
        ));
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(PATH)
    {
        Ok(mut file) => {
            let mut bytes = [0u8; 32];
            File::open("/dev/urandom")?.read_exact(&mut bytes)?;
            let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let text = template(&token);
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            Ok(text)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(PATH)?;
            if !meta.is_file()
                || meta.mode() & 0o7777 != 0o600
                || meta.len() > 1024
                || meta.uid() != directory.uid()
            {
                return Err(io::Error::other(
                    "expected a private 0600 local configuration",
                ));
            }
            fs::read_to_string(PATH)
        }
        Err(e) => Err(e),
    }
}

pub async fn serve() -> Result<(), Error> {
    let text = local_config().map_err(|e| Error::new("bootstrap", format!("{PATH}: {e}")))?;
    let refused = || {
        Error::new(
            "bootstrap",
            "existing loimi.kdl is not a local bootstrap configuration; review it and run loimi serve explicitly",
        )
    };
    let config = Config::parse(&text).map_err(|_| refused())?;
    let token = &config.management.token;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) || text != template(token)
    {
        return Err(refused());
    }
    // Skip gateway lifecycle and persisted WAN overrides on implicit startup.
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
    eprintln!("Open http://{addr}/ — management token in ./{PATH}");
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
