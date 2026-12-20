use clap::{Args, Parser, Subcommand, ValueEnum, ValueHint, builder::TypedValueParser};
use std::path::PathBuf;

pub mod admin;
mod governance;
mod interface;
mod proxy;
#[cfg(test)]
mod tests;

pub use admin::{AdminAction, AdminArgs};
pub use governance::*;
pub use interface::{ApplyArgs, InterfaceAction, PlanArgs, ReconcileArgs, SetConfigArgs};
pub use proxy::{GroupAction, ProxyAction, SubscriptionAction};

#[derive(Debug, Parser)]
#[command(
    name = "loimi",
    bin_name = "loimi",
    version,
    about = "Configure, run and inspect a Loimi gateway",
    disable_help_subcommand = true,
    max_term_width = 80,
    help_template = "{about}\n{usage-heading} {usage}\n{all-args}{after-help}",
    after_long_help = "Examples
  loimi quickstart
  loimi config check -c gateway.kdl
  loimi status -o json
  loimi completion bash --install

Remote commands use --server https://host:port (plain HTTP only for loopback)
and verify TLS with --ca, management.tls.ca-file or the self-signed
certificate in this host's management state directory. Without --server the
address and scheme come from the configuration's listen address and tls block.

Auto output uses text on a terminal and JSON in pipes.
Add --help at any level. Try loimi interface plan --help."
)]
pub struct Cli {
    #[command(flatten)]
    pub config: ConfigArgs,
    /// text or json. Auto uses JSON in pipes.
    #[arg(
        short,
        long,
        global = true,
        value_enum,
        value_name = "MODE",
        hide_possible_values = true,
        default_value = "auto",
        help_heading = "Global options"
    )]
    pub output: Output,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    /// KDL file.
    #[arg(short, long, global = true, value_name = "FILE", value_hint = ValueHint::FilePath,
        env = "LOIMI_CONFIG", hide_env_values = true, default_value = "loimi.kdl", help_heading = "Global options")]
    pub config: PathBuf,
    /// Management server URL (https://host:port) for remote commands.
    #[arg(
        long,
        global = true,
        value_name = "URL",
        env = "LOIMI_SERVER",
        hide_env_values = true,
        hide_short_help = true,
        help_heading = "Global options"
    )]
    pub server: Option<String>,
    /// CA certificate file (PEM or DER) for the management server.
    #[arg(long, global = true, value_name = "FILE", value_hint = ValueHint::FilePath, hide_short_help = true,
        env = "LOIMI_CA", hide_env_values = true, help_heading = "Global options")]
    pub ca: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Output {
    Auto,
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
    Nushell,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Try the dashboard on loopback without starting the gateway.
    #[command(after_help = "Example
  loimi quickstart

Open http://127.0.0.1:8787/ and use the token in the private KDL file.
Only an unchanged starter file can be reused. Press Ctrl+C to stop.")]
    Quickstart,
    /// Run the management server with the configured settings.
    #[command(after_help = "Example
  loimi serve -c gateway.kdl

Run loimi config check and review WAN and LAN settings before using --start-lan.")]
    Serve {
        /// Start configured network services and stop them on shutdown.
        #[arg(long)]
        start_lan: bool,
    },
    /// Show gateway health from the running management server.
    #[command(after_help = "Examples
  loimi status
  loimi status -c gateway.kdl -o json")]
    Status,
    /// Create or validate a local configuration file.
    #[command(
        subcommand,
        after_help = "Examples
  loimi config init -c gateway.kdl
  loimi config check -c gateway.kdl"
    )]
    Config(ConfigAction),
    /// Check uplinks through the server or inspect the local host.
    #[command(
        subcommand,
        after_help = "Examples
  loimi wan status
  loimi wan inspect -c gateway.kdl"
    )]
    Wan(WanAction),
    /// Inspect LAN settings and leases or control LAN services.
    #[command(
        subcommand,
        after_help = "Examples
  loimi lan status
  loimi lan leases -o json"
    )]
    Lan(LanAction),
    /// Query the DNS resolver on the gateway.
    #[command(
        subcommand,
        after_help = "Example
  loimi dns resolve example.org AAAA"
    )]
    Dns(DnsAction),
    /// Inspect interfaces, plan changes and track operations.
    #[command(
        subcommand,
        after_help = "Examples
  loimi interface list
  loimi interface get if-eth0
  loimi interface plan if-eth0 admin-up --expected-revision net-1

Use the ID from list and the current config revision from get."
    )]
    Interface(InterfaceAction),
    /// Manage the proxy, group selections and subscriptions.
    #[command(
        subcommand,
        after_help = "Examples
  loimi proxy status
  loimi proxy group list
  loimi proxy subscription list -c gateway.kdl"
    )]
    Proxy(ProxyAction),
    /// Manage the administrator account, sessions and bootstrap token.
    #[command(after_help = "Examples
  loimi admin reset-password -c /etc/loimi/loomi.kdl
  loimi admin reset-password --remote --server https://gw.example:8787
  loimi admin revoke-sessions --remote --server https://gw.example:8787

--remote contacts the running gateway over TLS with the management token;
without it the same state directory is edited directly on this host. No
command accepts the password as an argument; use the prompt or --password-stdin.")]
    Admin(AdminArgs),
    /// Set limits and track WAN usage on this host.
    Quota(QuotaArgs),
    /// Manage manual WAN maintenance windows on this host.
    Maintenance(MaintenanceArgs),
    /// Print a shell completion script or install it for this user.
    #[command(
        arg_required_else_help = true,
        after_help = "Examples
  loimi completion bash --install
  loimi completion zsh > _loimi
  loimi completion fish | source

Without --install, stdout contains only the script."
    )]
    Completion {
        #[arg(value_enum)]
        shell: Shell,
        /// Write the user completion file and show activation steps.
        #[arg(long)]
        install: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Create a private starter file without overwriting an existing file.
    #[command(after_help = "Example
  loimi config init -c gateway.kdl

Use a directory you own that others cannot write to. Keep the token private.")]
    Init,
    /// Validate the KDL, stored WAN settings and resolver locally.
    #[command(after_help = "Example
  loimi config check -c gateway.kdl

This check starts no services and makes no network changes.")]
    Check,
}

#[derive(Debug, Subcommand)]
pub enum WanAction {
    /// Read live WAN status from the management server.
    #[command(after_help = "Example
  loimi wan status

Use loimi wan inspect if the server is offline.")]
    Status,
    /// Read desired and active WAN settings from the management server.
    #[command(after_help = "Example
  loimi wan config -o json")]
    Config,
    /// Inspect local WAN links against the desired settings offline.
    #[command(after_help = "Example
  loimi wan inspect -c gateway.kdl

Local observations cannot tell which uplink the running gateway selected.")]
    Inspect,
}

#[derive(Debug, Subcommand)]
pub enum LanAction {
    /// Show whether the server has started LAN services.
    #[command(after_help = "Example
  loimi lan status")]
    Status,
    /// Show the server plan for addressing, DHCP, DNS and forwarding.
    #[command(after_help = "Example
  loimi lan config -o json")]
    Config,
    /// List DHCP leases reported by the server.
    #[command(after_help = "Example
  loimi lan leases")]
    Leases,
    /// Start the configured LAN services on the gateway.
    #[command(after_help = "Example
  loimi lan start

Review loimi lan config first. Check loimi lan status before retrying a timeout.")]
    Start,
    /// Stop LAN services on the gateway. Clients may lose connectivity.
    #[command(after_help = "Example
  loimi lan stop

Keep a separate management connection. Check loimi lan status before retrying.")]
    Stop,
}

#[derive(Debug, Subcommand)]
pub enum DnsAction {
    /// Resolve a name using the running gateway and its upstreams.
    #[command(after_help = "Examples
  loimi dns resolve example.org
  loimi dns resolve example.org AAAA")]
    Resolve {
        /// DNS name, with an optional trailing dot.
        #[arg(value_parser = dns_name, value_hint = ValueHint::Hostname)]
        name: String,
        /// Address record type.
        #[arg(value_name = "TYPE", default_value = "A", ignore_case = true,
            value_parser = clap::builder::PossibleValuesParser::new(["A", "AAAA"]).map(|s| s.to_ascii_uppercase()))]
        record_type: String,
    },
}

fn dns_name(name: &str) -> Result<String, loimi_core::Error> {
    loimi_core::dns::validate_query(name, "A")?;
    Ok(name.to_owned())
}

fn non_blank(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        Err("value must not be blank".into())
    } else {
        Ok(value.to_owned())
    }
}
