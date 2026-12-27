mod bootstrap;
mod completion;
mod output;

use clap::{CommandFactory, Parser};
use loimi::{
    admin, api,
    cli::{
        Cli, Command, ConfigAction, DnsAction, GroupAction, InterfaceAction, LanAction, Output,
        ProxyAction, SubscriptionAction, WanAction,
    },
    client, maintenance, quota, state,
};
use loimi_core::{Error, config::Config};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Write},
    path::Path,
    process::ExitCode,
};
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
    if std::env::args_os().len() == 1 {
        return match Cli::command().print_help() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    let cli = Cli::parse();
    let text = match cli.output {
        Output::Auto => io::stdout().is_terminal(),
        Output::Json => false,
        Output::Text => true,
    };
    // Help and shell integration need neither a runtime nor gateway configuration.
    let result = match cli.command {
        Command::Completion { shell, install } => {
            completion::run(shell, install).map(|()| Outcome::Success)
        }
        _ => run(&cli, text),
    };
    finish(result, text)
}

fn finish(result: Result<Outcome, Error>, text: bool) -> ExitCode {
    let report = |envelope: Value| {
        if text {
            eprintln!("{}", output::error(&envelope));
        } else {
            eprintln!("{envelope}");
        }
        ExitCode::FAILURE
    };
    match result {
        Ok(Outcome::Success) => ExitCode::SUCCESS,
        Ok(Outcome::Unresolved(operation)) => {
            // The request reached the gateway, but the operation is not known to
            // have taken effect. Printing it as a success would let scripts treat
            // an unknown or recovering write as done, so report a named envelope
            // on stderr and exit nonzero while still emitting the operation.
            report(json!({
                "schema_version": 1,
                "status": "unresolved",
                "stage": "network_operation",
                "kind": "operation_needs_recovery",
                "phase": operation.phase,
                "operation_id": operation.id,
                "error": "operation is not confirmed applied; inspect the operation and reconcile",
            }))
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
            report(envelope)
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

fn inspect_wan(config: &Config) -> Result<Value, Error> {
    if config.uplinks.is_empty() {
        let wan = config
            .wan
            .as_ref()
            .ok_or_else(|| Error::new("config_wan", "no wan node configured"))?;
        return observe_wan(wan);
    }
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
    Ok(
        json!({"schema_version":1, "source":"desired", "uplinks":uplinks,"running":null,"active":null}),
    )
}

fn emit(command: &Command, value: &Value, text: bool) -> Result<(), Error> {
    let mut out = io::stdout().lock();
    if text {
        writeln!(out, "{}", output::text(command, value))?;
    } else {
        writeln!(out, "{value}")?;
    }
    Ok(())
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

fn run(cli: &Cli, text: bool) -> Result<Outcome, Error> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            Error::new(
                "runtime",
                format!("cannot build the Tokio runtime: {error}"),
            )
        })?;
    let result = runtime.block_on(run_async(cli, text));
    // A wedged lifecycle worker never leaves Tokio's blocking pool, and
    // `Runtime::drop` would wait for it forever. Wait only the bounded grace
    // (already granted at the driver/HTTP layer) and let the process exit with
    // its unconfirmed cleanup reported rather than hold SIGTERM open.
    runtime.shutdown_timeout(api::RUNTIME_GRACE);
    result
}

async fn run_async(cli: &Cli, text: bool) -> Result<Outcome, Error> {
    diagnostics(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_writer(io::stderr),
        )
        .init();
    use loimi_core::proxy::sub_store;
    let path = &cli.config.config;
    let print = |value: &Value| emit(&cli.command, value, text);
    let value = match &cli.command {
        Command::Quickstart => return bootstrap::serve(path).await.map(|()| Outcome::Success),
        Command::Serve { start_lan } => {
            let config = Config::load(path)?;
            for warning in Config::file_warnings(path)
                .into_iter()
                .chain(config.warnings())
            {
                tracing::warn!(code = warning.code, "{}", warning.message);
            }
            loimi_core::proxy::runtime::set_config_path(path.clone());
            // The sampler is in-process and bounded; a failure to start it is
            // reported as unobserved by the observability endpoints instead of
            // taking down management. Start it before the router so the first
            // request already has a sampler (or a named reason it has none).
            match loimi::tls::state_dir(&config, Some(path)) {
                Ok(state_dir) => {
                    if let Err(error) = loimi::observability::start(&config, &state_dir) {
                        tracing::warn!(%error, "observability sampler did not start");
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "cannot resolve the state directory for the observability sampler");
                }
            }
            // Open the administrator store before binding: it creates the
            // one-time bootstrap token when setup is still pending, and the
            // same state directory must be used by the router.
            let store = loimi::auth::AuthStore::load_for(&config, Some(path))?;
            if let Some(message) = store.startup_message() {
                eprintln!("{message}");
            }
            let listener = tokio::net::TcpListener::bind(config.management.listen)
                .await
                .map_err(|error| {
                    Error::new("listen", format!("{}: {error}", config.management.listen))
                })?;
            tracing::info!(listen = %config.management.listen, version = env!("CARGO_PKG_VERSION"), "starting loimi management API");
            api::serve_with_lan(listener, &config, *start_lan).await?;
            return Ok(Outcome::Success);
        }
        Command::Config(ConfigAction::Init) => bootstrap::init(path)?,
        Command::Config(ConfigAction::Check) => config_check_report(path)?,
        Command::Wan(WanAction::Inspect) => {
            let mut config = Config::load(path)?;
            loimi::wan_api::load_override(&mut config)?;
            inspect_wan(&config)?
        }
        Command::Quota(args) => {
            let (_guard, dir) = ledger(path, args.state_dir.as_deref())?;
            quota::run(args.action.request(), &dir).map_err(|e| Error::new("quota", e))?
        }
        Command::Maintenance(args) => {
            let (_guard, dir) = ledger(path, args.state_dir.as_deref())?;
            maintenance::run(args.action.request(), &dir)
                .map_err(|e| Error::new("maintenance", e))?
        }
        Command::Admin(args) => admin::run(
            args,
            path,
            cli.config.server.as_deref(),
            cli.config.ca.as_deref(),
        )?,
        Command::Proxy(ProxyAction::Subscription(SubscriptionAction::List)) => {
            sub_store::list(path).map_err(subscription_error)?
        }
        Command::Proxy(ProxyAction::Subscription(SubscriptionAction::Put {
            name,
            file,
            expected_revision,
        })) => sub_store::update(path, name, expected_revision, Some(file))
            .map_err(subscription_error)?,
        Command::Proxy(ProxyAction::Subscription(SubscriptionAction::Delete {
            name,
            expected_revision,
        })) => {
            sub_store::update(path, name, expected_revision, None).map_err(subscription_error)?
        }
        command => {
            let config = Config::load(path)?;
            let target = client::remote_target(
                &config,
                path,
                cli.config.server.as_deref(),
                cli.config.ca.as_deref(),
            )?;
            execute_command(&target, &config.management.token, command)?
        }
    };
    print(&value)?;
    if matches!(cli.command, Command::Interface(_)) {
        if let Some(operation) = operation_view(&value).or_else(|| unresolved_in_report(&value))
            && unresolved_phase(&operation.phase)
        {
            return Ok(Outcome::Unresolved(operation));
        }
        if value["failures"]
            .as_array()
            .is_some_and(|failures| !failures.is_empty())
        {
            return Err(Error::new(
                "network_reconcile",
                "one or more interfaces failed to reconcile. Inspect the report for details",
            ));
        }
    }
    Ok(Outcome::Success)
}

fn subscription_error(reason: &'static str) -> Error {
    Error::new("subscription_config", reason)
}

/// The offline `config check` report: validation, external material, warnings.
///
/// Split out so the command and its tests read the same path: a warning the
/// command emits cannot drift from the one the test asserts.
fn config_check_report(path: &Path) -> Result<Value, Error> {
    let mut config = Config::load(path)?;
    loimi::wan_api::load_override(&mut config)?;
    // DNS initialization reads external material (the DNSSEC trust anchor and
    // any DoT CA). Those files are requested protections: a file that is
    // missing, unreadable or malformed is an error here, not a warning, because
    // starting without it would silently drop the verification the operator
    // asked for.
    loimi_core::DnsResolver::new(&config)?;
    // External certificate material is requested protection too, but a
    // certificate that is simply not deployed yet is a deployment state, not a
    // configuration error: report it as a warning and let the service start
    // (serving will fail closed if the material is still absent then). A file
    // that exists and is malformed, or a cert/key pair that does not match, is
    // still a `config_tls` error. TLS is never weakened: a non-loopback listener
    // without TLS is refused by `Config::validate` before this point.
    let state_dir = loimi::tls::state_dir(&config, Some(path))?;
    let mut warnings = Config::file_warnings(path);
    warnings.extend(config.warnings());
    let pending = unreadable_tls_material(&config);
    if pending.is_empty() {
        loimi::tls::validate(&config, &state_dir)?;
    } else {
        warnings.extend(pending);
    }
    let warnings: Vec<Value> = warnings
        .iter()
        .map(|warning| json!({"code": warning.code, "message": &warning.message}))
        .collect();
    Ok(json!({
        "schema_version": 1,
        "status": "valid",
        "listen": config.management.listen,
        "lan_enabled": config.lan.enabled,
        "warnings": warnings,
    }))
}

/// External management TLS files that are not deployed or readable yet.
///
/// `config check` reports these as warnings instead of failing: the file can be
/// valid while a certificate is still to be issued and installed. Material that
/// *is* readable goes on to `tls::validate`, which still refuses malformed,
/// mismatched or unparsable key material as `config_tls`.
fn unreadable_tls_material(config: &Config) -> Vec<loimi_core::config::ConfigWarning> {
    let Some(tls) = &config.management.tls else {
        return Vec::new();
    };
    let mut warnings = Vec::new();
    for (label, path) in [
        ("management.tls.cert-file", tls.cert_file.as_deref()),
        ("management.tls.key-file", tls.key_file.as_deref()),
        ("management.tls.ca-file", tls.ca_file.as_deref()),
    ] {
        if let Some(path) = path
            && let Err(error) = std::fs::File::open(path)
        {
            warnings.push(loimi_core::config::ConfigWarning::new(
                "tls_material_unreadable",
                format!(
                    "{label} {} is not readable yet ({error}); management TLS stays unavailable \
                     until the file is deployed",
                    path.display()
                ),
            ));
        }
    }
    warnings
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
    target: &client::RemoteTarget,
    token: &str,
    command: &Command,
) -> Result<Value, Error> {
    let get = |path: &str| client::request_target(target, token, "GET", path, None);
    let post =
        |path: &str, body: Value| client::request_target(target, token, "POST", path, Some(body));
    let interface = |id: &str, action: &str| {
        format!(
            "/api/v1/network/interfaces/{}/{action}",
            percent_encode_path_component(id)
        )
    };
    match command {
        Command::Status => client::request_target(target, token, "GET", "/api/v1/status", None),
        Command::Wan(WanAction::Status) => get("/api/v1/wan/status"),
        Command::Wan(WanAction::Config) => get("/api/v1/wan/config"),
        Command::Dns(DnsAction::Resolve { name, record_type }) => post(
            "/api/v1/dns/resolve",
            json!({"name":name,"record_type":record_type}),
        ),
        Command::Lan(action) => match action {
            LanAction::Status => get("/api/v1/lan/status"),
            LanAction::Config => get("/api/v1/lan/config"),
            LanAction::Leases => get("/api/v1/lan/leases"),
            LanAction::Start => post("/api/v1/lan/start", json!({})),
            LanAction::Stop => post("/api/v1/lan/stop", json!({})),
        },
        Command::Proxy(action) => match action {
            ProxyAction::Status => get("/api/v1/proxy/status"),
            ProxyAction::Diagnostics => get("/api/v1/proxy/diagnostics"),
            ProxyAction::Reload => post("/api/v1/proxy/reload", json!({})),
            ProxyAction::Pause => post("/api/v1/proxy/pause", json!({})),
            ProxyAction::Resume => post("/api/v1/proxy/resume", json!({})),
            ProxyAction::Check { name, network } => post(
                "/api/v1/proxy/check",
                json!({"name":name,"network":network}),
            ),
            ProxyAction::Subscription(SubscriptionAction::Refresh { name }) => {
                post("/api/v1/proxy/subscriptions/refresh", json!({"name":name}))
            }
            ProxyAction::Subscription(_) => unreachable!("subscription edits are local"),
            ProxyAction::Group(GroupAction::List) => get("/api/v1/proxy/groups"),
            ProxyAction::Group(GroupAction::Select {
                subscription,
                group,
                member,
                expected_revision,
                ..
            }) => {
                let revision = match expected_revision {
                    Some(r) => *r,
                    None => get("/api/v1/proxy/groups")?["groups"]
                        .as_array()
                        .and_then(|rows| {
                            rows.iter().find(|row| {
                                row["subscription"] == subscription.as_str()
                                    && row["group"] == group.as_str()
                            })
                        })
                        .and_then(|row| row["revision"].as_u64())
                        .and_then(|r| usize::try_from(r).ok())
                        .ok_or_else(|| Error::new("proxy_select", "group revision unavailable"))?,
                };
                post(
                    "/api/v1/proxy/groups/select",
                    json!({"subscription":subscription,"group":group,"member":member,"expected_revision":revision}),
                )
            }
        },
        Command::Interface(action) => match action {
            InterfaceAction::List => get("/api/v1/network/interfaces"),
            InterfaceAction::Get { id } => get(&interface(id, "config")),
            InterfaceAction::Set(args) => client::request_target(
                target,
                token,
                "PUT",
                &interface(&args.id, "config"),
                Some(json!({
                    "expected_revision":args.expected_revision,"admin_up":args.admin_up,"ipv4":args.ipv4,
                })),
            ),
            InterfaceAction::Plan(args) => post(
                &interface(&args.id, "plan"),
                json!({
                    "interface_id":args.id,"expected_revision":args.expected_revision,"change":args.change,
                }),
            ),
            InterfaceAction::Apply(args) => post(
                &interface(&args.id, "apply"),
                json!({
                    "plan_id":args.plan_id,"expected_revision":args.expected_revision,"idempotency_key":args.idempotency_key,"confirm_irreversible":args.confirm_irreversible,
                }),
            ),
            InterfaceAction::Operation { id: Some(id), .. } => get(&format!(
                "/api/v1/operations/{}",
                percent_encode_path_component(id)
            )),
            InterfaceAction::Operation {
                idempotency_key: Some(key),
                ..
            } => get(&format!(
                "/api/v1/operations?idempotency_key={}",
                percent_encode_path_component(key)
            )),
            InterfaceAction::Operation { .. } => unreachable!("operation requires a lookup key"),
            InterfaceAction::Reconcile(args) => post(
                "/api/v1/network/reconcile",
                json!({"confirm_irreversible":args.confirm_irreversible,"confirm_interfaces":args.confirm_interfaces}),
            ),
        },
        Command::Admin(_)
        | Command::Quota(_)
        | Command::Maintenance(_)
        | Command::Quickstart
        | Command::Serve { .. }
        | Command::Config(_)
        | Command::Completion { .. }
        | Command::Wan(WanAction::Inspect) => {
            unreachable!("local commands handled before contacting the gateway")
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

    /// `config check` never refuses over a warning, and an external certificate
    /// that is not deployed yet is a warning while one that is present but
    /// malformed is still a `config_tls` error.
    #[test]
    fn config_check_warns_about_missing_material_and_refuses_broken_material() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loimi.kdl");
        let state = dir.path().join("state");
        let token = "0123456789abcdef0123456789abcdef";
        let build = |cert: &std::path::Path, key: &std::path::Path| {
            format!(
                "schema 1\nmanagement {{\n    listen \"0.0.0.0:8787\"\n    token \"{token}\"\n    state-dir {:?}\n    tls {{\n        server-name \"gw.example\"\n        cert-file {:?}\n        key-file {:?}\n    }}\n}}\ndns {{ upstream \"127.0.0.1:9\"; }}\n",
                state, cert, key
            )
        };
        let cert = dir.path().join("cert.der");
        let key = dir.path().join("key.der");
        std::fs::write(&path, build(&cert, &key)).unwrap();

        // Neither file is deployed yet: the file is valid and the report names
        // both missing paths as warnings, without leaking the token.
        let report = config_check_report(&path).unwrap();
        assert_eq!(report["status"], "valid");
        let warnings = report["warnings"].as_array().unwrap();
        assert_eq!(
            warnings
                .iter()
                .filter(|w| w["code"] == "tls_material_unreadable")
                .count(),
            2,
            "{warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .all(|w| !w["message"].as_str().unwrap().contains(token))
        );

        // Present but malformed: still an error, never downgraded by the
        // unreadable check (the files open, so `tls::validate` runs).
        std::fs::write(&cert, b"not a certificate").unwrap();
        std::fs::write(&key, b"not a key").unwrap();
        let mut config = Config::load(&path).unwrap();
        loimi::wan_api::load_override(&mut config).unwrap();
        let state_dir = loimi::tls::state_dir(&config, Some(&path)).unwrap();
        assert!(unreadable_tls_material(&config).is_empty());
        let error = loimi::tls::validate(&config, &state_dir).unwrap_err();
        assert_eq!(error.stage(), "config_tls");
    }

    /// A loose file mode is reported by `config check` but never keeps a valid
    /// configuration from starting.
    #[test]
    fn config_check_reports_loose_permissions_as_a_warning() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loimi.kdl");
        std::fs::write(
            &path,
            "schema 1\nmanagement { listen \"127.0.0.1:8787\"; token \"0123456789abcdef0123456789abcdef\"; }\ndns { upstream \"127.0.0.1:9\"; }\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let report = config_check_report(&path).unwrap();
        assert_eq!(report["status"], "valid");
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["code"] == "config_permissions"),
            "{report}"
        );
    }

    /// A plaintext loopback target for the request-shape tests below. The
    /// production path resolves this from `--server` or the configuration.
    fn loopback_target(address: std::net::SocketAddr) -> client::RemoteTarget {
        let port = address.port();
        client::RemoteTarget {
            url: format!("http://127.0.0.1:{port}"),
            ca: None,
            server_name: "127.0.0.1".into(),
            host_header: format!("127.0.0.1:{port}"),
            address: format!("127.0.0.1:{port}"),
            https: false,
        }
    }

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
                Command::Lan(action) => {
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
        assert!(Cli::try_parse_from(["loimi", "proxy", "check", "node"]).is_err());
        assert!(Cli::try_parse_from(["loimi", "proxy", "check", "--network", "tcp"]).is_err());
        assert!(
            Cli::try_parse_from(["loimi", "proxy", "check", "node", "--network", "icmp"]).is_err()
        );
    }

    #[test]
    fn proxy_refresh_requires_a_subscription_name() {
        assert!(Cli::try_parse_from(["loimi", "proxy", "subscription", "refresh"]).is_err());
        let cli =
            Cli::try_parse_from(["loimi", "proxy", "subscription", "refresh", "远程 / A"]).unwrap();
        assert!(
            matches!(cli.command, Command::Proxy(ProxyAction::Subscription(SubscriptionAction::Refresh {name})) if name == "远程 / A")
        );
    }

    #[test]
    fn proxy_select_requires_exactly_one_action() {
        assert!(Cli::try_parse_from(["loimi", "proxy", "group", "select", "s", "g"]).is_err());
        assert!(
            Cli::try_parse_from([
                "loimi", "proxy", "group", "select", "s", "g", "n", "--reset"
            ])
            .is_err()
        );
    }

    #[test]
    fn operation_status_requires_one_non_blank_query_key() {
        assert!(Cli::try_parse_from(["loimi", "interface", "operation"]).is_err());
        assert!(
            Cli::try_parse_from([
                "loimi",
                "interface",
                "operation",
                "--id",
                "x",
                "--idempotency-key",
                "y"
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["loimi", "interface", "operation", "--id", " "]).is_err());
        assert!(
            Cli::try_parse_from(["loimi", "interface", "operation", "--idempotency-key", "\t"])
                .is_err()
        );
        assert!(Cli::try_parse_from(["loimi", "interface", "operation", "--id", "op-1"]).is_ok());
        assert!(
            Cli::try_parse_from([
                "loimi",
                "interface",
                "operation",
                "--idempotency-key",
                "key-1"
            ])
            .is_ok()
        );
    }

    #[test]
    fn proxy_status_reads_the_daemon() {
        let cli =
            Cli::try_parse_from(["loimi", "proxy", "status", "--config", "loimi.kdl"]).unwrap();
        assert!(matches!(cli.command, Command::Proxy(ProxyAction::Status)));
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
        .map(|(action, method, path, body)| (Command::Lan(action), method, path, body));
        for (command, method, path, body) in lan.chain([
            (Cli::try_parse_from(["loimi", "proxy","check", "node", "--network", "udp"]).unwrap().command,"POST","/api/v1/proxy/check",Some(json!({"name":"node","network":"udp"}))),
            (Command::Proxy(ProxyAction::Status), "GET", "/api/v1/proxy/status", None),
            (
                Cli::try_parse_from(["loimi", "proxy","diagnostics"])
                    .unwrap()
                    .command,
                "GET",
                "/api/v1/proxy/diagnostics",
                None,
            ),
            (
                Cli::try_parse_from(["loimi", "proxy","reload"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/reload",
                Some(json!({})),
            ),
            (
                Cli::try_parse_from(["loimi", "proxy","pause"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/pause",
                Some(json!({})),
            ),
            (
                Cli::try_parse_from(["loimi", "proxy","resume"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/resume",
                Some(json!({})),
            ),
            (Command::Proxy(ProxyAction::Group(GroupAction::List)), "GET", "/api/v1/proxy/groups", None),
(Cli::try_parse_from(["loimi","proxy","group","select","remote","g","--reset","--expected-revision","42"]).unwrap().command,"POST","/api/v1/proxy/groups/select",Some(json!({"subscription":"remote","group":"g","member":null,"expected_revision":42}))),
(Cli::try_parse_from(["loimi","proxy","group","select","remote","g","edge","--expected-revision","42"]).unwrap().command,"POST","/api/v1/proxy/groups/select",Some(json!({"subscription":"remote","group":"g","member":"edge","expected_revision":42}))),
            (
                Cli::try_parse_from(["loimi", "proxy","group","select", "remote", "组 A", "节点 / B"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/groups/select",
                Some(json!({"subscription":"remote","group":"组 A","expected_revision":73,"member":"节点 / B"})),
            ),
            (
                Cli::try_parse_from(["loimi", "proxy","group","select", "remote", "组 A", "--reset"])
                    .unwrap()
                    .command,
                "POST",
                "/api/v1/proxy/groups/select",
                Some(json!({"subscription":"remote","group":"组 A","expected_revision":73,"member":null})),
            ),
            (
                Command::Proxy(ProxyAction::Subscription(SubscriptionAction::Refresh {
                    name: "远程 / A".into(),
                })),
                "POST",
                "/api/v1/proxy/subscriptions/refresh",
                Some(json!({"name":"远程 / A"})),
            ),
        ]) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let fetch = matches!(command,Command::Proxy(ProxyAction::Group(GroupAction::Select{expected_revision:None,..})));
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
            assert_eq!(
                execute_command(&loopback_target(address), "token", &command).unwrap(),
                json!({})
            );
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
                Command::Interface(InterfaceAction::Get {
                    id: "if-eth 1/#%中文".into(),
                }),
                "/api/v1/network/interfaces/if-eth%201%2F%23%25%E4%B8%AD%E6%96%87/config",
            ),
            (
                Command::Interface(InterfaceAction::Operation {
                    id: Some("op /#%中文".into()),
                    idempotency_key: None,
                }),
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
            let _ = execute_command(&loopback_target(address), "token", &command);
            let request = responder.join().unwrap();
            assert!(request.starts_with(&format!("GET {expected_path} HTTP/1.1\r\n")));
        }
    }
}
