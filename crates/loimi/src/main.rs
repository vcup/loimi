use clap::Parser;
use loimi::{
    api,
    cli::{Cli, Command, InterfaceConfigAction, PlanAction},
    client,
};
use loimi_core::{Error, config::Config, network_config::Ipv4Address};
use serde_json::{Value, json};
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
        Ok(Outcome::Success) => ExitCode::SUCCESS,
        Ok(Outcome::Unresolved(operation)) => {
            // The request reached the gateway, but the operation is not known to
            // have taken effect. Printing it as a success would let scripts treat
            // an unknown or recovering write as done, so report a named envelope
            // on stderr and exit nonzero while still emitting the operation.
            eprintln!(
                "{}",
                serde_json::to_string(&serde_json::json!({
                    "schema_version": 1,
                    "status": "unresolved",
                    "stage": "network_operation",
                    "kind": "operation_needs_recovery",
                    "phase": operation.phase,
                    "operation_id": operation.id,
                    "error": "operation is not confirmed applied; inspect the operation and reconcile",
                }))
                .expect("JSON error serialization")
            );
            ExitCode::FAILURE
        }
        Err(error) => {
            let envelope = serde_json::json!({"schema_version": 1, "status": "failed", "stage": error.stage(), "kind": error.kind(), "error": error.message()});
            eprintln!(
                "{}",
                serde_json::to_string(&envelope).expect("JSON error serialization")
            );
            ExitCode::FAILURE
        }
    }
}

/// Whether a command's printed payload represents a confirmed result.
enum Outcome {
    Success,
    /// A returned operation whose phase is not a confirmed success.
    Unresolved(OperationView),
}

struct OperationView {
    id: String,
    phase: String,
}

/// Phases that do not prove the write took effect. `failed` is unresolved too:
/// the desired state was persisted before the failed kernel write.
fn unresolved_phase(phase: &str) -> bool {
    matches!(
        phase,
        "failed" | "needs_recovery" | "unknown" | "applying" | "accepted" | "persisted"
    )
}

fn operation_view(value: &Value) -> Option<OperationView> {
    // Only operation payloads carry `steps`; other responses are not operations.
    value.get("steps")?;
    let id = value.get("id")?.as_str()?.to_owned();
    let phase = value.get("phase")?.as_str()?.to_owned();
    Some(OperationView { id, phase })
}

/// Reconcile returns `operations[]` rather than one operation: the whole report
/// is a failure signal when any reported operation did not end applied.
fn unresolved_in_report(value: &Value) -> Option<OperationView> {
    let operations = value.get("operations")?.as_array()?;
    operations
        .iter()
        .filter_map(operation_view)
        .find(|operation| unresolved_phase(&operation.phase))
}

async fn run(cli: Cli) -> Result<Outcome, Error> {
    let config = Config::load(&cli.config.config)?;
    match cli.command {
        Command::Serve => {
            let listener = tokio::net::TcpListener::bind(config.management.listen)
                .await
                .map_err(|error| {
                    Error::new("listen", format!("{}: {error}", config.management.listen))
                })?;
            tracing::info!(listen = %config.management.listen, version = env!("CARGO_PKG_VERSION"), "starting Loimi management API");
            api::serve(listener, &config)
                .await
                .map(|()| Outcome::Success)
        }
        command => {
            let address = config.management.listen;
            let token = config.management.token;
            let response = execute_command(address, &token, command)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&response)
                    .map_err(|error| Error::new("response_json", error.to_string()))?
            );
            Ok(
                match operation_view(&response).or_else(|| unresolved_in_report(&response)) {
                    Some(operation) if unresolved_phase(&operation.phase) => {
                        Outcome::Unresolved(operation)
                    }
                    _ => Outcome::Success,
                },
            )
        }
    }
}

fn percent_encode_path_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn execute_command(
    address: std::net::SocketAddr,
    token: &str,
    command: Command,
) -> Result<Value, Error> {
    match command {
        Command::Status => client::status(address, token),
        Command::InterfaceConfig { id, action } => {
            let encoded_id = percent_encode_path_component(&id);
            let path = format!("/api/v1/network/interfaces/{encoded_id}/config");
            match action {
                InterfaceConfigAction::Get => client::request(address, token, "GET", &path, None),
                InterfaceConfigAction::Set(args) => {
                    let ipv4 = args.ipv4.as_deref().map(Ipv4Address::parse).transpose()?;
                    client::request(
                        address,
                        token,
                        "PUT",
                        &path,
                        Some(json!({
                            "expected_revision": args.expected_revision,
                            "admin_up": args.admin_up,
                            "ipv4": ipv4,
                        })),
                    )
                }
            }
        }
        Command::Plan(args) => {
            let admin_up = match args.action {
                PlanAction::AdminUp => Some(true),
                PlanAction::AdminDown => Some(false),
                _ => args.admin_up,
            };
            let ipv4 = args.ipv4.as_deref().map(Ipv4Address::parse).transpose()?;
            let replace_target = args
                .replace_target
                .as_deref()
                .map(Ipv4Address::parse)
                .transpose()?;
            client::request(
                address,
                token,
                "POST",
                &format!(
                    "/api/v1/network/interfaces/{}/plan",
                    percent_encode_path_component(&args.id)
                ),
                Some(json!({
                    "interface_id": args.id,
                    "expected_revision": args.expected_revision,
                    "change": {"action": args.action.as_str(), "admin_up": admin_up, "ipv4": ipv4, "replace_target": replace_target},
                })),
            )
        }
        Command::Apply(args) => client::request(
            address,
            token,
            "POST",
            &format!(
                "/api/v1/network/interfaces/{}/apply",
                percent_encode_path_component(&args.id)
            ),
            Some(json!({
                "plan_id": args.plan_id,
                "expected_revision": args.expected_revision,
                "idempotency_key": args.idempotency_key,
                "confirm_irreversible": args.confirm_irreversible,
            })),
        ),
        Command::OperationStatus {
            id,
            idempotency_key,
        } => match (id, idempotency_key) {
            (Some(id), _) => client::request(
                address,
                token,
                "GET",
                &format!("/api/v1/operations/{}", percent_encode_path_component(&id)),
                None,
            ),
            (_, Some(key)) => client::request(
                address,
                token,
                "GET",
                &format!(
                    "/api/v1/operations?idempotency_key={}",
                    percent_encode_path_component(&key)
                ),
                None,
            ),
            _ => Err(
                Error::new("cli_arguments", "provide --id or --idempotency_key")
                    .with_kind("invalid_input"),
            ),
        },
        Command::Reconcile(args) => client::request(
            address,
            token,
            "POST",
            "/api/v1/network/reconcile",
            Some(json!({"confirm_irreversible": args.confirm_irreversible})),
        ),
        Command::Serve => unreachable!("handled before command execution"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn cli_percent_encodes_interface_and_operation_path_ids() {
        for (command, expected_path) in [
            (
                Command::InterfaceConfig {
                    id: "if-eth 1/#%中文".into(),
                    action: InterfaceConfigAction::Get,
                },
                "/api/v1/network/interfaces/if-eth%201%2F%23%25%E4%B8%AD%E6%96%87/config",
            ),
            (
                Command::OperationStatus {
                    id: Some("op /#%中文".into()),
                    idempotency_key: None,
                },
                "/api/v1/operations/op%20%2F%23%25%E4%B8%AD%E6%96%87",
            ),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let responder = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                }
                write!(
                    stream,
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                )
                .unwrap();
                String::from_utf8(request).unwrap()
            });
            let _ = execute_command(address, "token", command);
            let request = responder.join().unwrap();
            assert!(request.starts_with(&format!("GET {expected_path} HTTP/1.1\r\n")));
        }
    }
}
