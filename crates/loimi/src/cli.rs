use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(name = "loimi", version, about = "Loimi gateway management service")]
pub struct Cli {
    #[command(flatten)]
    pub config: ConfigArgs,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    /// Path to the Loimi KDL configuration.
    #[arg(long, global = true, default_value = "loimi.kdl")]
    pub config: PathBuf,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum LocalAction {
    Quota,
    Policy,
    /// Exercise one route per address family in a disposable veth namespace.
    WanLab,
    /// Preview or apply a scoped route inside a dedicated network namespace.
    WanRoute,
    Maintenance,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Process one JSON request from stdin locally; no management server required.
    Local {
        #[arg(value_enum)]
        action: LocalAction,
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Sample WAN quota counters and reconcile a confirmed namespace route.
    WatchRoute {
        #[arg(long)]
        state_dir: PathBuf,
        #[arg(long,value_parser=clap::value_parser!(u64).range(1..=3600))]
        seconds: u64,
    },
    /// Run the management API.
    Serve {
        /// Start the configured LAN slice before serving and stop it on shutdown.
        #[arg(long)]
        start_lan: bool,
    },
    /// Validate the configuration locally without starting any services.
    CheckConfig,
    /// Compare local IPv4 link, address and default route against the wan node.
    WanStatus,
    /// Read live proxy sessions and subscription status from the management API.
    ProxyStatus,
    /// Export redacted proxy diagnostics as JSON.
    ProxyDiagnostics,
    /// Reload proxy settings from the daemon configuration file.
    ProxyReload,
    /// Pause the running proxy.
    ProxyPause,
    /// Resume the paused proxy.
    ProxyResume,
    /// Show available subscription groups and the current choices.
    ProxyGroups,
    /// List subscription names and the local config revision.
    ProxySubscriptions,
    /// Add or replace one subscription in the local configuration.
    ProxySubscriptionPut {
        name: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        expected_revision: String,
    },
    /// Remove one subscription from the local configuration.
    ProxySubscriptionDelete {
        name: String,
        #[arg(long)]
        expected_revision: String,
    },
    /// Choose a group member, or reset the group to automatic selection.
    ProxySelect {
        subscription: String,
        group: String,
        #[arg(required_unless_present = "reset")]
        member: Option<String>,
        #[arg(long, conflicts_with = "member")]
        reset: bool,
        /// Only apply if the revision shown by proxy-groups is still current.
        #[arg(long)]
        expected_revision: Option<usize>,
    },
    /// Check one configured proxy node over TCP or UDP.
    ProxyCheck {
        name: String,
        #[arg(long, value_parser = ["tcp", "udp"])]
        network: String,
    },
    /// Queue an immediate refresh of a named proxy subscription.
    ProxyRefresh { name: String },
    /// Read the management API status over HTTP.
    Status,
    /// Read or save one interface's desired configuration.
    InterfaceConfig {
        id: String,
        #[command(subcommand)]
        action: InterfaceConfigAction,
    },
    /// Build a side-effect-free interface change plan.
    Plan(PlanArgs),
    /// Apply a previously built plan exactly once per idempotency key.
    Apply(ApplyArgs),
    /// Query an operation by exactly one non-blank identifier.
    #[command(group(clap::ArgGroup::new("query").required(true).args(["id", "idempotency_key"])))]
    OperationStatus {
        /// Operation ID returned by the daemon.
        #[arg(long, value_parser = non_blank)]
        id: Option<String>,
        /// Idempotency key supplied to apply.
        #[arg(long, value_parser = non_blank)]
        idempotency_key: Option<String>,
    },
    /// Explicitly converge persisted desired state after restart or drift.
    Reconcile(ReconcileArgs),
    /// Inspect or control the LAN slice (DHCP/DNS/forwarding).
    Lan {
        #[command(subcommand)]
        action: LanAction,
    },
}

fn non_blank(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        Err("value must not be blank".into())
    } else {
        Ok(value.to_owned())
    }
}

#[derive(Debug, Subcommand)]
pub enum LanAction {
    /// Read the LAN lifecycle status.
    Status,
    /// Read the read-only LAN plan projection.
    Config,
    /// Read current lease evidence.
    Leases,
    /// Start the LAN slice: open leases, own NAT, then bind.
    Start,
    /// Stop the LAN slice: unbind first, then release NAT.
    Stop,
}

#[derive(Debug, Args)]
pub struct ReconcileArgs {
    /// Confirm the reconcile plan's irreversible points before applying it.
    #[arg(long)]
    pub confirm_irreversible: bool,
}

#[derive(Debug, Subcommand)]
pub enum InterfaceConfigAction {
    Get,
    Set(SetConfigArgs),
}

#[derive(Debug, Args)]
pub struct SetConfigArgs {
    #[arg(long)]
    pub expected_revision: String,
    #[arg(long, action = clap::ArgAction::Set)]
    pub admin_up: bool,
    /// IPv4 address/prefix, for example 10.14.0.1/24.
    #[arg(long)]
    pub ipv4: Option<String>,
}

#[derive(Debug, Args)]
pub struct PlanArgs {
    pub id: String,
    #[arg(value_enum)]
    pub action: PlanAction,
    #[arg(long)]
    pub expected_revision: String,
    #[arg(long)]
    pub admin_up: Option<bool>,
    #[arg(long)]
    pub ipv4: Option<String>,
    #[arg(long)]
    pub replace_target: Option<String>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum PlanAction {
    AdminUp,
    AdminDown,
    Ipv4Add,
    Ipv4Replace,
}

impl PlanAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AdminUp => "admin_up",
            Self::AdminDown => "admin_down",
            Self::Ipv4Add => "ipv4_add",
            Self::Ipv4Replace => "ipv4_replace",
        }
    }
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    pub id: String,
    #[arg(long)]
    pub plan_id: String,
    #[arg(long)]
    pub idempotency_key: String,
    #[arg(long)]
    pub expected_revision: Option<String>,
    /// Confirm the plan's irreversible points before applying it.
    #[arg(long)]
    pub confirm_irreversible: bool,
}
