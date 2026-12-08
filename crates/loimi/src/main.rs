use clap::Parser;
use loimi::{
    api,
    cli::{Cli, Command},
    client,
};
use loimi_core::{Error, config::Config};
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .with_ansi(false)
        .init();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let envelope = serde_json::json!({"schema_version": 1, "status": "failed", "stage": error.stage(), "error": error.message()});
            eprintln!(
                "{}",
                serde_json::to_string(&envelope).expect("JSON error serialization")
            );
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), Error> {
    let config = Config::load(&cli.config.config)?;
    match cli.command {
        Command::Serve => {
            let listener = tokio::net::TcpListener::bind(config.management.listen)
                .await
                .map_err(|error| {
                    Error::new("listen", format!("{}: {error}", config.management.listen))
                })?;
            tracing::info!(listen = %config.management.listen, version = env!("CARGO_PKG_VERSION"), "starting Loimi management API");
            api::serve(listener, &config).await
        }
        Command::Status => {
            let status = client::status(config.management.listen, &config.management.token)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&status)
                    .map_err(|error| Error::new("response_json", error.to_string()))?
            );
            Ok(())
        }
    }
}
