use super::non_blank;
use clap::{
    ArgMatches, Args, Command, Error, FromArgMatches, Subcommand, ValueEnum, error::ErrorKind,
};
use loimi_core::network_config::{ChangeRequest, Ipv4Address};

#[derive(Debug, Subcommand)]
pub enum InterfaceAction {
    /// List interfaces and the IDs used by the gateway.
    #[command(after_help = "Example
  loimi interface list")]
    List,
    /// Show the desired configuration and current revision.
    #[command(after_help = "Example
  loimi interface get if-eth0

Use the config revision from this result for set or plan.")]
    Get {
        /// Interface ID from loimi interface list.
        #[arg(value_parser = non_blank)]
        id: String,
    },
    /// Save desired settings without changing the live interface.
    #[command(
        override_usage = "loimi interface set <ID> [OPTIONS]\n       --expected-revision <REV> --admin-up <BOOL>",
        after_help = "Example
  loimi interface set if-eth0 --expected-revision net-1 \\
    --admin-up true --ipv4 192.0.2.1/24

Review loimi interface get before reconciling."
    )]
    Set(SetConfigArgs),
    /// Preview a single change before applying it.
    #[command(after_help = "Examples
  loimi interface plan if-eth0 admin-up --expected-revision net-1
  loimi interface plan if-eth0 ipv4-add --expected-revision net-1 \\
    --ipv4 192.0.2.1/24
  loimi interface plan if-eth0 ipv4-replace --expected-revision net-1 \\
    --replace-target 192.0.2.1/24 --ipv4 192.0.2.2/24

Review before applying. An ipv4-replace without --ipv4 removes the target.")]
    Plan(PlanArgs),
    /// Apply a reviewed plan using a unique idempotency key.
    #[command(
        override_usage = "loimi interface apply <ID> [OPTIONS]\n       --plan-id <PLAN_ID> --idempotency-key <KEY>",
        after_help = "Example
  loimi interface apply if-eth0 --plan-id \"$plan_id\" --idempotency-key change-42

Set plan_id from loimi interface plan. If the result is uncertain, check
loimi interface operation --idempotency-key change-42 before retrying."
    )]
    Apply(ApplyArgs),
    /// Look up an operation by its ID or idempotency key.
    #[command(group(clap::ArgGroup::new("query").required(true).args(["id", "idempotency_key"])),
        after_help = "Examples
  loimi interface operation --idempotency-key change-42
  loimi interface operation --id \"$operation_id\"")]
    Operation {
        /// Operation ID returned by the server.
        #[arg(long, value_parser = non_blank)]
        id: Option<String>,
        /// Key passed to loimi interface apply.
        #[arg(long, value_name = "KEY", value_parser = non_blank)]
        idempotency_key: Option<String>,
    },
    /// Bring live interfaces into line with saved settings.
    #[command(after_help = "Example
  loimi interface reconcile

This can change multiple interfaces. Keep an independent management connection.")]
    Reconcile(ReconcileArgs),
}

#[derive(Debug, Args)]
pub struct ReconcileArgs {
    /// Allow irreversible changes on every reconciled interface.
    #[arg(long)]
    pub confirm_irreversible: bool,
    /// Confirm irreversible changes for one interface ID; repeat for more.
    #[arg(long = "confirm-interface", value_name = "ID", value_parser = non_blank)]
    pub confirm_interfaces: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SetConfigArgs {
    /// Interface ID from loimi interface list.
    #[arg(value_parser = non_blank)]
    pub id: String,
    /// Config revision from loimi interface get.
    #[arg(long, value_name = "REV", value_parser = non_blank)]
    pub expected_revision: String,
    /// Set link state.
    #[arg(long, value_name = "BOOL", action = clap::ArgAction::Set)]
    pub admin_up: bool,
    /// Desired IPv4 address with prefix, if any.
    #[arg(long, value_name = "CIDR", value_parser = Ipv4Address::parse)]
    pub ipv4: Option<Ipv4Address>,
}

#[derive(Debug, Args)]
struct PlanInput {
    /// Interface ID from loimi interface list.
    #[arg(value_parser = non_blank)]
    id: String,
    #[arg(value_enum)]
    action: PlanAction,
    /// Config revision from loimi interface get.
    #[arg(long, value_name = "REV", value_parser = non_blank)]
    expected_revision: String,
    /// New address. Required for ipv4-add.
    #[arg(long, value_name = "CIDR", required_if_eq("action", "ipv4-add"), value_parser = Ipv4Address::parse)]
    ipv4: Option<Ipv4Address>,
    /// Existing address. Required for ipv4-replace.
    #[arg(long, value_name = "CIDR", required_if_eq("action", "ipv4-replace"), value_parser = Ipv4Address::parse)]
    replace_target: Option<Ipv4Address>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PlanAction {
    AdminUp,
    AdminDown,
    Ipv4Add,
    Ipv4Replace,
}

#[derive(Debug)]
pub struct PlanArgs {
    pub id: String,
    pub expected_revision: String,
    pub change: ChangeRequest,
}

// Keep ACTION a positional value so shells can complete it after the interface ID.
// Clap supports conditional requirements but needs help with conditional conflicts.
impl Args for PlanArgs {
    fn augment_args(cmd: Command) -> Command {
        PlanInput::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        PlanInput::augment_args(cmd)
    }
}

impl FromArgMatches for PlanArgs {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, Error> {
        let PlanInput {
            id,
            expected_revision,
            action,
            ipv4,
            replace_target,
        } = PlanInput::from_arg_matches(matches)?;
        let conflict = |message: &str| {
            PlanInput::augment_args(Command::new("loimi interface plan"))
                .error(ErrorKind::ArgumentConflict, message)
        };
        let (action, admin_up) = match action {
            PlanAction::AdminUp | PlanAction::AdminDown
                if ipv4.is_some() || replace_target.is_some() =>
            {
                return Err(conflict(
                    "admin-up and admin-down do not accept --ipv4 or --replace-target",
                ));
            }
            PlanAction::Ipv4Add if replace_target.is_some() => {
                return Err(conflict("ipv4-add does not accept --replace-target"));
            }
            PlanAction::AdminUp => ("admin_up", Some(true)),
            PlanAction::AdminDown => ("admin_down", Some(false)),
            PlanAction::Ipv4Add => ("ipv4_add", None),
            PlanAction::Ipv4Replace => ("ipv4_replace", None),
        };
        Ok(Self {
            id,
            expected_revision,
            change: ChangeRequest {
                action: action.into(),
                admin_up,
                ipv4,
                replace_target,
            },
        })
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    /// Interface ID used to create the plan.
    #[arg(value_parser = non_blank)]
    pub id: String,
    /// Plan ID returned by loimi interface plan.
    #[arg(long, value_parser = non_blank)]
    pub plan_id: String,
    /// Unique request key, at most 128 bytes.
    #[arg(long, value_name = "KEY", value_parser = apply_key)]
    pub idempotency_key: String,
    /// Require a matching configuration revision.
    #[arg(long, value_name = "REV", value_parser = non_blank)]
    pub expected_revision: Option<String>,
    /// Allow irreversible steps in the plan.
    #[arg(long)]
    pub confirm_irreversible: bool,
}

fn apply_key(value: &str) -> Result<String, String> {
    if value.len() > 128 {
        return Err("idempotency key exceeds 128 bytes".into());
    }
    non_blank(value)
}
