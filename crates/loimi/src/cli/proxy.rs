use super::non_blank;
use clap::{Subcommand, ValueHint};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum ProxyAction {
    /// Show live proxy sessions and subscription status.
    #[command(after_help = "Example
  loimi proxy status")]
    Status,
    /// Read redacted diagnostics from the running proxy.
    #[command(after_help = "Example
  loimi proxy diagnostics -o json > diagnostics.json")]
    Diagnostics,
    /// Reload proxy settings from the configuration on the server.
    #[command(after_help = "Example
  loimi proxy reload

Check loimi proxy status after reloading.")]
    Reload,
    /// Pause the running proxy.
    #[command(after_help = "Example
  loimi proxy pause

Use loimi proxy resume to restore service.")]
    Pause,
    /// Resume the paused proxy.
    #[command(after_help = "Example
  loimi proxy resume

Check loimi proxy status to verify recovery.")]
    Resume,
    /// Check a configured node over TCP or UDP.
    #[command(after_help = "Examples
  loimi proxy check edge --network tcp
  loimi proxy check \"West Coast\" --network udp")]
    Check {
        /// Node name from the active proxy configuration.
        #[arg(value_parser = non_blank)]
        name: String,
        /// Transport to check.
        #[arg(long, value_parser = ["tcp", "udp"])]
        network: String,
    },
    /// Inspect groups and choose members on the running proxy.
    #[command(
        subcommand,
        after_help = "Examples
  loimi proxy group list
  loimi proxy group select remote region edge"
    )]
    Group(GroupAction),
    /// Edit local subscription settings or request a live refresh.
    #[command(
        subcommand,
        after_help = "Examples
  loimi proxy subscription list -c gateway.kdl
  loimi proxy subscription refresh remote

List, put and delete use the local KDL file. Refresh contacts the server."
    )]
    Subscription(SubscriptionAction),
}

#[derive(Debug, Subcommand)]
pub enum GroupAction {
    /// List groups, member choices and numeric revisions.
    #[command(after_help = "Example
  loimi proxy group list -o json")]
    List,
    /// Select a member or reset the group to automatic selection.
    #[command(after_help = "Examples
  loimi proxy group select remote region \"West Coast\"
  loimi proxy group select remote region --reset

Use names from loimi proxy group list. Quote names containing spaces.")]
    Select {
        /// Subscription containing the group.
        #[arg(value_parser = non_blank)]
        subscription: String,
        /// Group to update.
        #[arg(value_parser = non_blank)]
        group: String,
        /// Member to select. Required unless using --reset.
        #[arg(required_unless_present = "reset", value_parser = non_blank)]
        member: Option<String>,
        /// Clear the manual selection.
        #[arg(long, conflicts_with = "member")]
        reset: bool,
        /// Group revision. Defaults to the latest.
        #[arg(long, value_name = "REV")]
        expected_revision: Option<usize>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SubscriptionAction {
    /// List subscription names and the revision of the local KDL file.
    #[command(after_help = "Example
  loimi proxy subscription list -o json

Use the revision from this result for put or delete.")]
    List,
    /// Add or replace a subscription in the local KDL file.
    #[command(
        override_usage = "loimi proxy subscription put <NAME> [OPTIONS]\n       --file <FILE> --expected-revision <REV>",
        after_help = "Example
  loimi proxy subscription put remote --file feed.kdl --expected-revision \"$rev\"

Set rev to the latest revision from loimi proxy subscription list.
Run loimi proxy reload to activate the change on the server."
    )]
    Put {
        /// Subscription name matching the fragment.
        #[arg(value_parser = non_blank)]
        name: String,
        /// KDL fragment containing one subscription.
        #[arg(long, value_hint = ValueHint::FilePath)]
        file: PathBuf,
        /// File revision from the subscription list.
        #[arg(long, value_name = "REV", value_parser = non_blank)]
        expected_revision: String,
    },
    /// Remove a subscription from the local KDL file.
    #[command(
        override_usage = "loimi proxy subscription delete <NAME> [OPTIONS]\n       --expected-revision <REV>",
        after_help = "Example
  loimi proxy subscription delete remote --expected-revision \"$rev\"

Set rev to the latest revision from loimi proxy subscription list.
Run loimi proxy reload to activate the change on the server."
    )]
    Delete {
        /// Subscription name to remove.
        #[arg(value_parser = non_blank)]
        name: String,
        /// File revision from the subscription list.
        #[arg(long, value_name = "REV", value_parser = non_blank)]
        expected_revision: String,
    },
    /// Queue an immediate refresh of a subscription on the server.
    #[command(after_help = "Example
  loimi proxy subscription refresh remote

Use loimi proxy status to check the result.")]
    Refresh {
        /// Subscription name in the running configuration.
        #[arg(value_parser = non_blank)]
        name: String,
    },
}
