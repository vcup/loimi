mod bootstrap;
use std::path::Path;

use clap::Parser;
use loimi::{
    api,
    cli::{Cli, Command, InterfaceConfigAction, LanAction, PlanAction},
    client, maintenance, quota, state,
};
use loimi_core::{Error, config::Config, network_config::Ipv4Address};
use serde_json::{Value, json};
use std::process::ExitCode;
use tracing_subscriber::{EnvFilter, prelude::*};

// Apply this independently of RUST_LOG, including exact module directives.
fn protocol_log_allowed(meta: &tracing::Metadata<'_>) -> bool {
    *meta.level() <= tracing::Level::INFO
        || !matches!(
            meta.target().split("::").next(),
            Some(
                "tungstenite"
                    | "tokio_tungstenite"
                    | "shadowsocks"
                    | "shadowsocks_crypto"
                    | "reqwest"
                    | "hyper"
                    | "hyper_util"
                    | "quinn"
                    | "quinn_proto"
                    | "quinn_udp"
                    | "rustls"
                    | "tokio_rustls"
                    | "hyper_rustls"
                    | "hickory_net"
                    | "hickory_proto"
            )
        )
}

fn diagnostics(
    filter: EnvFilter,
) -> impl tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a> {
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::filter::filter_fn(protocol_log_allowed))
}

fn main() -> ExitCode {
    if let Some(result) = loimi_core::pppoe::weighted_hook() {
        return if result.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    run_cli()
}

#[tokio::main]
async fn run_cli() -> ExitCode {
    let cli = (std::env::args_os().len() > 1).then(Cli::parse);
    diagnostics(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false),
        )
        .init();
    let result = match cli {
        Some(cli) => run(cli).await,
        None => bootstrap::serve().await.map(|()| Outcome::Success),
    };
    match result {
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
            // A timeout leaves the outcome unknown. Socket binds and
            // the lease file are past the point of no return and the gateway may
            // still be settling the slice. Reporting `failed` would make a script
            // retry a mutation that may already have applied, so it is reported
            // as `unresolved` with the only authority that can settle it.
            let (status, exit) = unresolved_lifecycle(&error)
                .map(|exit| ("unresolved", Some(exit)))
                .unwrap_or(("failed", None));
            let mut envelope = failure_envelope(&error, status);
            if let Some(exit) = exit
                && let Some(object) = envelope.as_object_mut()
            {
                object.insert("status_path".into(), serde_json::json!(exit.status_path));
                object.insert("retry".into(), serde_json::json!("query_status_first"));
                // The CLI names the same one action the envelope does, and says
                // which word it is: an operator reading a nonzero exit needs to
                // know that nothing here will settle the call on its own, and
                // that the fix is process-scoped — a restart, not a retry of the
                // verb it just sent.
                object.insert(
                    "operator_action".into(),
                    serde_json::json!(loimi::lan_api::LAN_OPERATOR_ACTION),
                );
                object.insert("operator_action_note".into(), serde_json::json!(exit.note));
            }
            eprintln!(
                "{}",
                serde_json::to_string(&envelope).expect("JSON error serialization")
            );
            ExitCode::FAILURE
        }
    }
}

/// The CLI's failure envelope, with the one action a classified refusal leaves.
///
/// The `operator_action`/`operator_action_note` pair is the same field the HTTP
/// envelope uses, taken from `loimi_core::lan::refusal::RECORD_REFUSALS` so the CLI
/// cannot print a different word than the gateway sent. Without it a script reading
/// the nonzero exit sees a kind and no next step, while the identical refusal over
/// HTTP carries one.
///
/// The two *unresolved* lifecycle kinds add their own action below (the process
/// restart), and a refusal is never that: a restart leaves the stale record exactly
/// where it is, so the next `start` meets the same file.
fn failure_envelope(error: &Error, status: &str) -> Value {
    let mut envelope = json!({
        "schema_version": 1,
        "status": status,
        "stage": error.stage(),
        "kind": error.kind(),
        "error": error.message(),
    });
    if let Some(facts) = error.kind().and_then(loimi_core::lan::refusal_facts)
        && let Some(object) = envelope.as_object_mut()
    {
        object.insert("operator_action".into(), json!(facts.operator_action));
        object.insert(
            "operator_action_note".into(),
            json!(facts.operator_action_note),
        );
    }
    envelope
}

/// What the CLI prints for a lifecycle call whose outcome this process cannot
/// state: the status read to consult, and the one operator action left.
struct UnresolvedLifecycle {
    status_path: &'static str,
    note: &'static str,
}

/// The exit a caller must take instead of retrying, when `error` is a lifecycle
/// call whose outcome this process cannot know.
///
/// Only `lan_outcome_unknown` and `lifecycle_busy` qualify: an ordinary refusal
/// (`already_started`, `lan_disabled`) *is* a known outcome and must stay
/// `failed`.
///
/// Both unresolved kinds also carry the process-scoped operator action. The CLI
/// names it next to the status path because the two are one exit, not two: the
/// read is how the operator learns what happened, and the restart is what ends a
/// worker that cannot be cancelled. Printing only the read would leave an
/// operator refreshing a status that keeps reporting the same unanswered call.
fn unresolved_lifecycle(error: &Error) -> Option<UnresolvedLifecycle> {
    match error.kind() {
        Some("outcome_unknown") => Some(UnresolvedLifecycle {
            status_path: loimi::lan_api::LAN_STATUS_PATH,
            note: loimi::lan_api::LAN_OPERATOR_ACTION_NOTE,
        }),
        Some("lifecycle_busy") => Some(UnresolvedLifecycle {
            status_path: loimi::lan_api::LAN_STATUS_PATH,
            note: loimi::lan_api::LAN_OPERATOR_ACTION_NOTE_BUSY,
        }),
        _ => None,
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

fn observe_wan(wan: &loimi_core::config::WanConfig) -> Result<Value, Error> {
    use loimi_core::config::WanMode;
    match wan.mode {
        WanMode::Static => wan.plan()?.status(),
        WanMode::Dhcp => loimi_core::wan_dhcp::status(&wan.interface),
        WanMode::Pppoe => loimi_core::pppoe::status(&wan.interface),
    }
}

fn ledger(
    config: &Path,
    state_dir: Option<&Path>,
) -> Result<(std::fs::File, std::path::PathBuf), Error> {
    match state_dir {
        Some(dir) => state::private_dir(dir),
        None => state::governance(&Config::load(config)?.network.state_path),
    }
    .map_err(|e| {
        Error::new(
            "governance_state",
            format!("cannot lock private state directory: {e}"),
        )
    })
}

async fn run(cli: Cli) -> Result<Outcome, Error> {
    let path = &cli.config.config;
    let result = match &cli.command {
        Command::Quota(args) => Some({
            let (_guard, dir) = ledger(path, args.state_dir.as_deref())?;
            quota::run(args.action.request(), &dir).map_err(|e| Error::new("quota", e))?
        }),
        Command::Maintenance(args) => Some({
            let (_guard, dir) = ledger(path, args.state_dir.as_deref())?;
            maintenance::run(args.action.request(), &dir)
                .map_err(|e| Error::new("maintenance", e))?
        }),
        _ => None,
    };
    if let Some(value) = result {
        println!("{value}");
        return Ok(Outcome::Success);
    }
    use loimi_core::proxy::sub_store;
    let path = &cli.config.config;
    let local = match &cli.command {
        Command::ProxySubscriptions => Some(sub_store::list(path)),
        Command::ProxySubscriptionPut {
            name,
            file,
            expected_revision,
        } => Some(sub_store::update(path, name, expected_revision, Some(file))),
        Command::ProxySubscriptionDelete {
            name,
            expected_revision,
        } => Some(sub_store::update(path, name, expected_revision, None)),
        _ => None,
    };
    if let Some(result) = local {
        let value = result.map_err(|e| Error::new("subscription_config", e))?;
        println!("{value}");
        return Ok(Outcome::Success);
    }
    let mut config = Config::load(&cli.config.config)?;
    if matches!(cli.command, Command::WanStatus | Command::CheckConfig) {
        loimi::wan_api::load_override(&mut config)?;
    }
    match cli.command {
        Command::WanStatus if !config.uplinks.is_empty() => {
            let uplinks: Vec<_> = config
                .uplinks
                .iter()
                .map(|link| {
                    let (observation, error) = match observe_wan(&link.wan) {
                        Ok(value) => (value, Value::Null),
                        Err(e) => (Value::Null, json!(e.stage())),
                    };
                    json!({
                        "id": link.id, "priority": link.priority,
                        "interface": link.wan.interface, "mode": link.wan.mode,
                        "dns_upstreams": link.dns_upstreams,
                        "observation": observation, "error": error,
                    })
                })
                .collect();
            // Local observations cannot identify the daemon’s applied config or selection.
            println!(
                "{}",
                json!({
                    "schema_version": 1, "source": "desired", "uplinks": uplinks,
                    "running": null, "active": null,
                })
            );
            Ok(Outcome::Success)
        }
        Command::WanStatus => {
            let wan = config
                .wan
                .as_ref()
                .ok_or_else(|| Error::new("config_wan", "no wan node configured"))?;
            let status = observe_wan(wan)?;
            println!("{status}");
            Ok(Outcome::Success)
        }
        Command::CheckConfig => {
            loimi_core::DnsResolver::new(&config)?;
            println!(
                "{}",
                json!({
                    "schema_version": 1,
                    "status": "valid",
                    "listen": config.management.listen,
                    "lan_enabled": config.lan.enabled,
                })
            );
            Ok(Outcome::Success)
        }
        Command::Serve { start_lan } => {
            loimi_core::proxy::runtime::set_config_path(cli.config.config);
            let listener = tokio::net::TcpListener::bind(config.management.listen)
                .await
                .map_err(|error| {
                    Error::new("listen", format!("{}: {error}", config.management.listen))
                })?;
            tracing::info!(listen = %config.management.listen, version = env!("CARGO_PKG_VERSION"), "starting Loimi management API");
            api::serve_with_lan(listener, &config, start_lan)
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
        Command::ProxyStatus => {
            client::request(address, token, "GET", "/api/v1/proxy/status", None)
        }
        Command::ProxyDiagnostics => {
            client::request(address, token, "GET", "/api/v1/proxy/diagnostics", None)
        }
        Command::ProxyReload => client::request(
            address,
            token,
            "POST",
            "/api/v1/proxy/reload",
            Some(json!({})),
        ),
        Command::ProxyPause => client::request(
            address,
            token,
            "POST",
            "/api/v1/proxy/pause",
            Some(json!({})),
        ),
        Command::ProxyResume => client::request(
            address,
            token,
            "POST",
            "/api/v1/proxy/resume",
            Some(json!({})),
        ),
        Command::ProxyGroups => {
            client::request(address, token, "GET", "/api/v1/proxy/groups", None)
        }
        Command::ProxySelect {
            subscription,
            group,
            member,
            expected_revision,
            ..
        } => client::request(
            address,
            token,
            "POST",
            "/api/v1/proxy/groups/select",
            Some({
                let revision = match expected_revision {
                    Some(r) => r,
                    None => {
                        let list =
                            client::request(address, token, "GET", "/api/v1/proxy/groups", None)?;
                        list["groups"]
                            .as_array()
                            .and_then(|rows| {
                                rows.iter().find(|row| {
                                    row["subscription"] == subscription && row["group"] == group
                                })
                            })
                            .and_then(|row| row["revision"].as_u64())
                            .and_then(|r| usize::try_from(r).ok())
                            .ok_or_else(|| {
                                Error::new("proxy_select", "group revision unavailable")
                            })?
                    }
                };
                json!({"subscription":subscription,"group":group,"member":member,"expected_revision":revision})
            }),
        ),
        Command::ProxyCheck { name, network } => client::request(
            address,
            token,
            "POST",
            "/api/v1/proxy/check",
            Some(serde_json::json!({"name":name,"network":network})),
        ),
        Command::ProxyRefresh { name } => client::request(
            address,
            token,
            "POST",
            "/api/v1/proxy/subscriptions/refresh",
            Some(serde_json::json!({"name":name})),
        ),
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
        Command::Lan { action } => match action {
            LanAction::Status => client::request(address, token, "GET", "/api/v1/lan/status", None),
            LanAction::Config => client::request(address, token, "GET", "/api/v1/lan/config", None),
            LanAction::Leases => client::request(address, token, "GET", "/api/v1/lan/leases", None),
            LanAction::Start => {
                client::request(address, token, "POST", "/api/v1/lan/start", Some(json!({})))
            }
            LanAction::Stop => {
                client::request(address, token, "POST", "/api/v1/lan/stop", Some(json!({})))
            }
        },
        Command::Quota(_)
        | Command::Maintenance(_)
        | Command::Serve { .. }
        | Command::ProxySubscriptions
        | Command::ProxySubscriptionPut { .. }
        | Command::ProxySubscriptionDelete { .. }
        | Command::CheckConfig
        | Command::WanStatus => {
            unreachable!("handled before command execution")
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn protocol_log_cap_survives_precise_directives() {
        for directives in [
            "trace",
            "trace,tungstenite::handshake::client=trace,shadowsocks::relay=trace,hyper_util::client::legacy::pool=trace,reqwest::connect=debug",
        ] {
            let sub = diagnostics(EnvFilter::new(directives));
            tracing::subscriber::with_default(sub, || {
                assert!(
                    !tracing::enabled!(target:"tungstenite::handshake::client", tracing::Level::TRACE)
                );
                assert!(!tracing::enabled!(target:"tokio_tungstenite",tracing::Level::DEBUG));
                assert!(
                    !tracing::enabled!(target:"shadowsocks::relay::tcprelay", tracing::Level::TRACE)
                );
                assert!(!tracing::enabled!(target:"shadowsocks_crypto",tracing::Level::DEBUG));
                assert!(tracing::enabled!(target:"shadowsocks::relay",tracing::Level::WARN));
                assert!(
                    !tracing::enabled!(target:"hyper_util::client::legacy::pool",tracing::Level::TRACE)
                );
                assert!(!tracing::enabled!(target:"reqwest::connect",tracing::Level::DEBUG));
                assert!(
                    !tracing::enabled!(target:"quinn_proto::token_memory_cache",tracing::Level::TRACE)
                );
                assert!(!tracing::enabled!(target:"hickory_net::xfer",tracing::Level::DEBUG));
                assert!(tracing::enabled!(target:"loimi_core::proxy",tracing::Level::TRACE));
                assert!(tracing::enabled!(target:"shadowsocks_extra",tracing::Level::DEBUG));
            });
        }
    }
    use super::*;
    use std::io::{Read, Write};

    /// A second gateway is a known refusal, so the CLI keeps it `failed` with
    /// its name. Only the two unresolved kinds get a `status_path` hint and the
    /// `restart_process` operator action: giving them to
    /// `lan_already_running` would imply the outcome is in doubt, when it is
    /// settled — the request was refused and owns nothing.
    #[test]
    fn a_second_gateway_is_reported_as_a_named_failure_not_an_unknown_outcome() {
        let refused = Error::new("lan_start", "one gateway serves one lease file")
            .with_kind("lan_already_running");
        assert!(unresolved_lifecycle(&refused).is_none());
        // The unresolved kinds keep their exit, so the arm did not swallow them,
        // and each carries the note for *its own* cause: an unanswered call names
        // the uncancellable worker, a held gate names the condition that turns it
        // into the same wedge.
        for (kind, note) in [
            ("outcome_unknown", loimi::lan_api::LAN_OPERATOR_ACTION_NOTE),
            (
                "lifecycle_busy",
                loimi::lan_api::LAN_OPERATOR_ACTION_NOTE_BUSY,
            ),
        ] {
            let error = Error::new("lan_outcome_unknown", "not answered").with_kind(kind);
            let exit = unresolved_lifecycle(&error).unwrap_or_else(|| panic!("{kind}"));
            assert_eq!(exit.status_path, loimi::lan_api::LAN_STATUS_PATH, "{kind}");
            assert_eq!(exit.note, note, "{kind}");
        }
    }

    /// A classified record refusal reaches the CLI with its action, and the two
    /// unresolved kinds keep the *other* action.
    ///
    /// The two families must not be confused: a record refusal's repair is a named
    /// action on a named file, while an unresolved lifecycle call's only exit is a
    /// process restart. Before this, the record refusals arrived as `request_failed`
    /// with no action at all -- the HTTP envelope had been fixed to classify them and
    /// the CLI silently dropped it, one layer down.
    #[test]
    fn a_classified_record_refusal_names_its_action_and_never_the_restart() {
        for facts in loimi_core::lan::RECORD_REFUSALS {
            let error =
                Error::new("lan_start", "a record this build cannot place").with_kind(facts.kind);
            let envelope = failure_envelope(&error, "failed");
            assert_eq!(envelope["status"], "failed", "{}", facts.kind);
            assert_eq!(envelope["kind"], facts.kind, "{}", facts.kind);
            assert_eq!(
                envelope["operator_action"], facts.operator_action,
                "{}",
                facts.kind
            );
            assert_eq!(
                envelope["operator_action_note"], facts.operator_action_note,
                "{}",
                facts.kind
            );
            assert_ne!(
                envelope["operator_action"],
                loimi::lan_api::LAN_OPERATOR_ACTION,
                "{}: a restart leaves the stale record where it is",
                facts.kind
            );
            // A refusal is a known outcome: no retry hint, and no `unresolved`.
            assert!(envelope.get("status_path").is_none(), "{}", facts.kind);
            assert!(unresolved_lifecycle(&error).is_none(), "{}", facts.kind);
        }
        // ... and the unresolved kinds still carry the restart, unchanged.
        let unknown =
            Error::new("lan_outcome_unknown", "not answered").with_kind("outcome_unknown");
        assert_eq!(
            unresolved_lifecycle(&unknown).map(|exit| exit.note),
            Some(loimi::lan_api::LAN_OPERATOR_ACTION_NOTE)
        );
        // The unclassified record failures keep their existing shape: kind, no action.
        for kind in [
            "forwarding_state",
            "forwarding_foreign",
            "source_validation_state",
        ] {
            let envelope = failure_envelope(
                &Error::new("lan_forwarding", "unreadable").with_kind(kind),
                "failed",
            );
            assert!(envelope.get("operator_action").is_none(), "{kind}");
        }
    }

    /// The one action the CLI prints for an unresolved lifecycle call is the
    /// process restart, and it never reads as a lifecycle verb.
    ///
    /// The word is the gateway's own constant rather than a literal here, so the
    /// envelope, the CLI and the WebUI cannot drift into naming different exits;
    /// and a note that mentioned `start`/`stop` as the answer would hand the
    /// operator exactly the retry the state forbids.
    #[test]
    fn the_only_operator_action_for_an_unresolved_lifecycle_call_is_a_process_restart() {
        assert_eq!(loimi::lan_api::LAN_OPERATOR_ACTION, "restart_process");
        for kind in ["outcome_unknown", "lifecycle_busy"] {
            let error = Error::new("lan_outcome_unknown", "not answered").with_kind(kind);
            let exit = unresolved_lifecycle(&error).unwrap_or_else(|| panic!("{kind}"));
            assert!(exit.note.contains("restart_process"), "{kind}");
            assert!(exit.note.contains("cannot"), "{kind}");
            assert!(
                !exit.note.contains("retry the") && !exit.note.contains("try again"),
                "{kind}: the note must not offer a retry: {}",
                exit.note
            );
        }
    }

    #[test]
    fn cli_parses_every_lan_subcommand() {
        for (args, expected) in [
            (vec!["lan", "status"], "status"),
            (vec!["lan", "config"], "config"),
            (vec!["lan", "leases"], "leases"),
            (vec!["lan", "start"], "start"),
            (vec!["lan", "stop"], "stop"),
        ] {
            let cli = Cli::try_parse_from(
                std::iter::once("loimi")
                    .chain(args.iter().copied())
                    .chain(std::iter::once("--config"))
                    .chain(std::iter::once("loimi.kdl")),
            )
            .unwrap_or_else(|error| panic!("{args:?}: {error}"));
            match cli.command {
                Command::Lan { action } => {
                    let actual = match action {
                        LanAction::Status => "status",
                        LanAction::Config => "config",
                        LanAction::Leases => "leases",
                        LanAction::Start => "start",
                        LanAction::Stop => "stop",
                    };
                    assert_eq!(actual, expected);
                }
                other => panic!("{args:?} parsed as {other:?}"),
            }
        }
        // `lan` without an action is a usage error, not a defaulted verb.
        assert!(Cli::try_parse_from(["loimi", "lan"]).is_err());
    }

    #[test]
    fn proxy_check_requires_name_and_transport() {
        assert!(Cli::try_parse_from(["loimi", "proxy-check", "node"]).is_err());
        assert!(Cli::try_parse_from(["loimi", "proxy-check", "--network", "tcp"]).is_err());
        assert!(
            Cli::try_parse_from(["loimi", "proxy-check", "node", "--network", "icmp"]).is_err()
        );
    }

    #[test]
    fn proxy_refresh_requires_a_subscription_name() {
        assert!(Cli::try_parse_from(["loimi", "proxy-refresh"]).is_err());
        let cli = Cli::try_parse_from(["loimi", "proxy-refresh", "远程 / A"]).unwrap();
        assert!(matches!(cli.command, Command::ProxyRefresh {name} if name == "远程 / A"));
    }

    #[test]
    fn proxy_select_requires_exactly_one_action() {
        assert!(Cli::try_parse_from(["loimi", "proxy-select", "s", "g"]).is_err());
        assert!(Cli::try_parse_from(["loimi", "proxy-select", "s", "g", "n", "--reset"]).is_err());
    }

    #[test]
    fn operation_status_requires_one_non_blank_query_key() {
        assert!(Cli::try_parse_from(["loimi", "operation-status"]).is_err());
        assert!(
            Cli::try_parse_from([
                "loimi",
                "operation-status",
                "--id",
                "x",
                "--idempotency-key",
                "y"
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["loimi", "operation-status", "--id", " "]).is_err());
        assert!(
            Cli::try_parse_from(["loimi", "operation-status", "--idempotency-key", "\t"]).is_err()
        );
        assert!(Cli::try_parse_from(["loimi", "operation-status", "--id", "op-1"]).is_ok());
        assert!(
            Cli::try_parse_from(["loimi", "operation-status", "--idempotency-key", "key-1"])
                .is_ok()
        );
    }

    #[test]
    fn proxy_status_reads_the_daemon() {
        let cli = Cli::try_parse_from(["loimi", "proxy-status", "--config", "loimi.kdl"]).unwrap();
        assert!(matches!(cli.command, Command::ProxyStatus));
    }

    #[test]
    fn lan_and_proxy_commands_map_to_management_endpoints() {
        let lan = [
            (LanAction::Status, "GET", "/api/v1/lan/status", None),
            (LanAction::Config, "GET", "/api/v1/lan/config", None),
            (LanAction::Leases, "GET", "/api/v1/lan/leases", None),
            (
                LanAction::Start,
                "POST",
                "/api/v1/lan/start",
                Some(json!({})),
            ),
            (LanAction::Stop, "POST", "/api/v1/lan/stop", Some(json!({}))),
        ]
        .into_iter()
        .map(|(action, method, path, body)| (Command::Lan { action }, method, path, body));
        for (command, method, path, body) in lan.chain([
            (Cli::try_parse_from(["loimi", "proxy-check", "node", "--network", "udp"]).unwrap().command,"POST","/api/v1/proxy/check",Some(json!({"name":"node","network":"udp"}))),
            (Command::ProxyStatus, "GET", "/api/v1/proxy/status", None),
            (
                Cli::try_parse_from(["loimi", "proxy-diagnostics"])
                    .unwrap()
                    .command,
                "GET",
                "/api/v1/proxy/diagnostics",
                None,
            ),
            (
                Cli::try_parse_from(["loimi", "proxy-reload"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/reload",
                Some(json!({})),
            ),
            (
                Cli::try_parse_from(["loimi", "proxy-pause"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/pause",
                Some(json!({})),
            ),
            (
                Cli::try_parse_from(["loimi", "proxy-resume"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/resume",
                Some(json!({})),
            ),
            (Command::ProxyGroups, "GET", "/api/v1/proxy/groups", None),
(Cli::try_parse_from(["loimi","proxy-select","remote","g","--reset","--expected-revision","42"]).unwrap().command,"POST","/api/v1/proxy/groups/select",Some(json!({"subscription":"remote","group":"g","member":null,"expected_revision":42}))),
(Cli::try_parse_from(["loimi","proxy-select","remote","g","edge","--expected-revision","42"]).unwrap().command,"POST","/api/v1/proxy/groups/select",Some(json!({"subscription":"remote","group":"g","member":"edge","expected_revision":42}))),
            (
                Cli::try_parse_from(["loimi", "proxy-select", "remote", "组 A", "节点 / B"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/groups/select",
                Some(json!({"subscription":"remote","group":"组 A","expected_revision":73,"member":"节点 / B"})),
            ),
            (
                Cli::try_parse_from(["loimi", "proxy-select", "remote", "组 A", "--reset"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/groups/select",
                Some(json!({"subscription":"remote","group":"组 A","expected_revision":73,"member":null})),
            ),
            (
                Command::ProxyRefresh {
                    name: "远程 / A".into(),
                },
                "POST",
                "/api/v1/proxy/subscriptions/refresh",
                Some(json!({"name":"远程 / A"})),
            ),
        ]) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let fetch = matches!(command,Command::ProxySelect{expected_revision:None,..});
            let responder = std::thread::spawn(move || {
                if fetch {
                    let (mut lookup,_) = listener.accept().unwrap();
                    let mut bytes=Vec::new();
                    while !bytes.ends_with(b"\r\n\r\n") {let mut byte=[0];lookup.read_exact(&mut byte).unwrap();bytes.push(byte[0]);}
                    assert!(bytes.starts_with(b"GET /api/v1/proxy/groups HTTP/1.1"));
                    let response=r#"{"groups":[{"subscription":"other","group":"组 A","revision":2},{"subscription":"remote","group":"组 A","revision":73}]}"#;
                    write!(lookup,"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
                }
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                }
                // The client writes headers then the body as a second write, so
                // the request is only complete once Content-Length is satisfied.
                let declared = String::from_utf8_lossy(&request)
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("Content-Length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let head = request
                    .windows(4)
                    .position(|window| window == b"\r\n\r\n")
                    .expect("headers parsed above")
                    + 4;
                while request.len() < head + declared {
                    let size = stream.read(&mut buffer).unwrap();
                    assert!(size > 0, "client closed before writing the body");
                    request.extend_from_slice(&buffer[..size]);
                }
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                )
                .unwrap();
                String::from_utf8(request).unwrap()
            });
            assert_eq!(execute_command(address, "token", command).unwrap(), json!({}));
            let request = responder.join().unwrap();
            assert!(request.starts_with(&format!("{method} {path} HTTP/1.1\r\n")));
            assert!(request.lines().any(|line| line == "Authorization: Bearer token"));
            if let Some(body) = body {
                assert!(
                    request.ends_with(&serde_json::to_string(&body).unwrap()),
                    "{request}"
                );
            }
        }
    }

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
