use clap::{
    ArgMatches, Args, Command, Error, FromArgMatches, Subcommand, ValueEnum, ValueHint,
    builder::{PossibleValue, TypedValueParser},
    error::ErrorKind,
};
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use std::{
    fmt,
    num::{NonZeroU32, NonZeroU64},
    path::PathBuf,
};
use time::OffsetDateTime;

pub use crate::quota::Scope as QuotaScope;

fn state_dir() -> impl TypedValueParser<Value = PathBuf> {
    clap::builder::PathBufValueParser::new().try_map(|path| {
        path.is_absolute()
            .then_some(path)
            .ok_or("use an absolute path")
    })
}

impl QuotaScope {
    fn name(self) -> &'static str {
        match self {
            Self::Sim => "sim",
            Self::Outlet => "outlet",
            Self::Group => "group",
        }
    }
}

impl ValueEnum for QuotaScope {
    fn value_variants<'a>() -> &'a [Self] {
        &[Self::Sim, Self::Outlet, Self::Group]
    }

    fn to_possible_value(&self) -> Option<PossibleValue> {
        Some(PossibleValue::new(self.name()))
    }
}

impl fmt::Display for QuotaScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Args)]
#[command(after_help = "Examples
  loimi quota list
  loimi quota add sim 1 --soft 800000000 --hard 1000000000
  loimi quota show sim 1

Use the gateway configuration to share its ledger. For a separate ledger,
pass --state-dir with an absolute path to a private directory (mode 0700).")]
struct QuotaInput {
    /// Absolute private directory. Skips KDL loading.
    #[arg(long, global = true, value_name = "DIR", value_hint = ValueHint::DirPath, value_parser = state_dir())]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    action: QuotaAction,
}

#[derive(Debug, Subcommand, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum QuotaAction {
    /// List policies and current usage without reading interface counters.
    #[command(after_help = "Example
  loimi quota list

The same traffic can appear under all three scopes. Do not add their totals.")]
    #[serde(rename = "overview")]
    List,
    /// Show recorded usage for one billing period.
    #[command(after_help = "Examples
  loimi quota show sim 1
  loimi quota show group 2 --at 1704067200

The report includes all samples in the period, even those after --at.
Use loimi quota list to see policies with no samples.")]
    #[serde(rename = "report")]
    Show {
        #[arg(value_enum)]
        scope: QuotaScope,
        /// Local ID from loimi quota list.
        id: NonZeroU32,
        /// Unix second in the billing period (default: now).
        #[arg(long, value_name = "UNIX", value_parser = clap::value_parser!(i64).range(0..=253_370_764_799))]
        #[serde(serialize_with = "report_time")]
        at: Option<i64>,
    },
    /// Add a monthly policy. Repeating identical settings is safe.
    #[command(
        override_usage = "loimi quota add <SCOPE> <ID> --soft <BYTES> --hard <BYTES> [OPTIONS]",
        after_help = "Examples
  loimi quota add sim 1 --soft 800000000 --hard 1000000000
  loimi quota add outlet 1 --soft 800000000 --hard 1000000000 \\
    --day 15 --offset-minutes -300

Thresholds count upload and download together. Existing policies cannot be
overwritten. Use local IDs, never SIM card numbers or serial numbers."
    )]
    #[serde(rename = "configure")]
    Add {
        #[arg(value_enum)]
        scope: QuotaScope,
        /// Positive local ID within this scope.
        id: NonZeroU32,
        /// Warn at this many bytes. Must be below --hard.
        #[arg(long, value_name = "BYTES")]
        soft: NonZeroU64,
        /// Exclude new flows at this many bytes.
        #[arg(long, value_name = "BYTES")]
        hard: NonZeroU64,
        /// Monthly start day (1-28) at midnight.
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=28))]
        day: u8,
        /// UTC offset in minutes (-840 to 840).
        #[arg(long, default_value_t = 0, value_name = "N", allow_negative_numbers = true, value_parser = clap::value_parser!(i16).range(-840..=840))]
        offset_minutes: i16,
    },
    /// Record one reading of a Linux interface's byte counters.
    #[command(
        override_usage = "loimi quota collect <INTERFACE> --sim <ID> --outlet <ID> --group <ID>
       [OPTIONS]",
        after_help = "Example
  loimi quota collect enp1s0 --sim 1 --outlet 1 --group 2

Add policies for all three IDs first. A new counter generation starts with
a baseline. Earlier traffic on the device is not counted retroactively."
    )]
    Collect {
        /// Linux interface name.
        #[arg(value_parser = interface_name)]
        interface: String,
        /// Local SIM or wired line ID.
        #[arg(long, value_name = "ID")]
        sim: NonZeroU32,
        /// Logical outlet ID.
        #[arg(long, value_name = "ID")]
        outlet: NonZeroU32,
        /// Shared group ID.
        #[arg(long, value_name = "ID")]
        group: NonZeroU32,
        /// Require this counter generation.
        #[arg(long, value_name = "N")]
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_generation: Option<NonZeroU64>,
    },
    /// Estimate how far current usage could exceed the hard limit.
    #[command(
        override_usage = "loimi quota exposure <SCOPE> <ID> [OPTIONS]
       --rate-bps <N> --reaction-seconds <N>",
        after_help = "Example
  loimi quota exposure group 2 --rate-bps 8000000 --reaction-seconds 5

The estimate assumes all traffic stops within the specified delay.
Blocking only new flows cannot guarantee this bound."
    )]
    Exposure {
        #[arg(value_enum)]
        scope: QuotaScope,
        /// Local ID from loimi quota list.
        id: NonZeroU32,
        /// Peak bits/s for all links, both directions.
        #[arg(long, value_name = "N")]
        rate_bps: NonZeroU64,
        /// Seconds needed to stop all traffic.
        #[arg(long, value_name = "N")]
        reaction_seconds: u64,
    },
    /// Compare one SIM's recorded usage with a carrier statement.
    #[command(
        override_usage = "loimi quota reconcile <SIM> [OPTIONS]
       --period-start <UNIX> --at <UNIX> --billed-bytes <N>",
        after_help = "Example
  loimi quota reconcile 1 --period-start 1704067200 --at 1704153600 \\
    --billed-bytes 12000000

This compares usage through the cutoff without saving the bill or changing
any counters. Missing or delayed samples can cause differences."
    )]
    Reconcile {
        /// Local SIM ID.
        sim: NonZeroU32,
        /// Period start from loimi quota show (Unix seconds).
        #[arg(long, value_name = "UNIX", allow_negative_numbers = true)]
        period_start: i64,
        /// Carrier cutoff in Unix seconds (inclusive).
        #[arg(long, value_name = "UNIX", value_parser = clap::value_parser!(i64).range(0..=253_370_764_799))]
        at: i64,
        /// Cumulative bytes charged in this period.
        #[arg(long, value_name = "N")]
        billed_bytes: u64,
    },
}

fn interface_name(value: &str) -> Result<String, &'static str> {
    if value.is_empty()
        || value.starts_with('.')
        || value.contains(['/', ':'])
        || value.contains(char::is_whitespace)
    {
        return Err("use a Linux interface name such as enp1s0");
    }
    Ok(value.to_owned())
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

fn report_time<S: Serializer>(at: &Option<i64>, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_i64(at.unwrap_or_else(now))
}

impl QuotaAction {
    pub fn request(&self) -> Value {
        json!(self)
    }
}

// Clap can check ranges, but comparisons need both parsed values.
#[derive(Debug)]
pub struct QuotaArgs {
    pub state_dir: Option<PathBuf>,
    pub action: QuotaAction,
}

impl Args for QuotaArgs {
    fn augment_args(cmd: Command) -> Command {
        QuotaInput::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        QuotaInput::augment_args(cmd)
    }
}

impl FromArgMatches for QuotaArgs {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, Error> {
        let QuotaInput { state_dir, action } = QuotaInput::from_arg_matches(matches)?;
        let invalid = |name: &str, message: &str| {
            let mut cmd = QuotaInput::augment_args(Command::new("loimi quota"));
            cmd.build();
            cmd.find_subcommand_mut(name)
                .expect("known quota action")
                .error(ErrorKind::ValueValidation, message)
        };
        match &action {
            QuotaAction::Add { soft, hard, .. } if soft >= hard => {
                return Err(invalid("add", "--soft must be less than --hard"));
            }
            QuotaAction::Reconcile {
                period_start, at, ..
            } if period_start > at => {
                return Err(invalid(
                    "reconcile",
                    "--period-start must not be later than --at",
                ));
            }
            QuotaAction::Reconcile { at, .. } if *at > now() => {
                return Err(invalid("reconcile", "--at must not be in the future"));
            }
            _ => {}
        }
        Ok(Self { state_dir, action })
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[derive(Debug, Args)]
#[command(after_help = "Examples
  loimi maintenance status
  loimi maintenance request 1 --cost-cents 200

Use the gateway configuration to share its maintenance windows. To select
a private directory (mode 0700), pass --state-dir with an absolute path.")]
pub struct MaintenanceArgs {
    /// Absolute private directory. Skips KDL loading.
    #[arg(long, global = true, value_name = "DIR", value_hint = ValueHint::DirPath, value_parser = state_dir())]
    pub state_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub action: MaintenanceAction,
}

#[derive(Debug, Subcommand, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MaintenanceAction {
    /// Show maintenance windows, their IDs and recent history.
    #[command(after_help = "Example
  loimi maintenance status

Use the window ID to confirm, complete or cancel a request.")]
    Status,
    /// Reserve a line immediately for up to 15 minutes.
    #[command(after_help = "Example
  loimi maintenance request 1 --cost-cents 200

This may interrupt traffic on the line. Review the window ID, cost and
impact before running loimi maintenance confirm.")]
    Request {
        /// Positive local line ID.
        line: NonZeroU32,
        /// Expected cost in cents (0-1000).
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(..=1000))]
        cost_cents: u32,
    },
    /// Confirm the cost and impact of a requested window.
    #[command(after_help = "Example
  loimi maintenance confirm 3 --yes

Sessions may disconnect. A change of address is not guaranteed. Perform the
work manually, then record the outcome with loimi maintenance complete.")]
    Confirm {
        /// Window ID from loimi maintenance status.
        id: NonZeroU64,
        /// Accept the cost and possible service interruption.
        #[arg(long, required = true)]
        #[serde(rename = "authorized")]
        yes: bool,
    },
    /// Record the result of manual work in a confirmed window.
    #[command(after_help = "Examples
  loimi maintenance complete 3 success --address unchanged
  loimi maintenance complete 4 failure

Check connectivity on the line before recording success. If you have not
checked the address, omit --address to record it as unknown.")]
    Complete {
        /// Window ID from loimi maintenance status.
        id: NonZeroU64,
        /// Outcome of the manual work.
        #[arg(value_enum)]
        #[serde(rename = "success", serialize_with = "succeeded")]
        result: MaintenanceResult,
        /// Observed address status.
        #[arg(
            long,
            value_enum,
            value_name = "STATE",
            default_value = "unknown",
            hide_default_value = true,
            help = "",
            long_help = "Observed address status. Defaults to unknown."
        )]
        address: MaintenanceAddress,
    },
    /// Cancel a requested or confirmed window.
    #[command(after_help = "Example
  loimi maintenance cancel 3

Cancellation cannot stop external work or restore a confirmed budget.")]
    Cancel {
        /// Window ID from loimi maintenance status.
        id: NonZeroU64,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum MaintenanceResult {
    Success,
    Failure,
}

fn succeeded<S: Serializer>(result: &MaintenanceResult, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(matches!(result, MaintenanceResult::Success))
}

#[derive(Debug, Clone, Copy, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MaintenanceAddress {
    /// No observation available.
    Unknown,
    /// The observed address is shared.
    Shared,
    /// The address differs from the previous one.
    Changed,
    /// The address stayed the same.
    Unchanged,
}

impl MaintenanceAction {
    pub fn request(&self) -> Value {
        json!(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    fn parse(args: &str) -> Result<Cli, Error> {
        Cli::try_parse_from(["loimi"].into_iter().chain(args.split_whitespace()))
    }

    fn request(args: &str) -> Value {
        match parse(args).unwrap().command {
            Command::Quota(args) => args.action.request(),
            Command::Maintenance(args) => args.action.request(),
            _ => panic!("unexpected command: {args}"),
        }
    }

    #[test]
    fn explicit_state_dir_is_absolute_and_preserves_os_bytes() {
        let dir = OsStr::from_bytes(b"/private/state-\xff");
        for (group, action) in [("quota", "list"), ("maintenance", "status")] {
            for args in [
                ["loimi", group, action, "--state-dir", "dir"],
                ["loimi", group, "--state-dir", "dir", action],
            ] {
                assert!(Cli::try_parse_from(args).is_err());
            }
            let cli = Cli::try_parse_from(
                ["loimi", group, action, "--state-dir"]
                    .map(OsStr::new)
                    .into_iter()
                    .chain([dir]),
            )
            .unwrap();
            let path = match cli.command {
                Command::Quota(args) => args.state_dir,
                Command::Maintenance(args) => args.state_dir,
                _ => panic!(),
            };
            assert_eq!(path.unwrap(), dir);
        }
    }

    #[test]
    fn quota_policies_and_reports_resolve_defaults() {
        assert_eq!(request("quota list"), json!({"op":"overview"}));
        assert_eq!(
            request("quota add sim 1 --soft 50 --hard 100"),
            json!({"op":"configure","scope":"sim","id":1,"day":1,"offset_minutes":0,"soft":50,"hard":100})
        );
        let add = request("quota add outlet 2 --soft 1 --hard 2 --offset-minutes -840 --day 28");
        assert_eq!(add["offset_minutes"], -840);
        assert_eq!(add["day"], 28);
        assert_eq!(
            request("quota show group 3 --at 0"),
            json!({"op":"report","scope":"group","id":3,"at":0})
        );
        let before = now();
        let at = request("quota show sim 1")["at"].as_i64().unwrap();
        assert!((before..=now()).contains(&at));
    }

    #[test]
    fn quota_readings_and_estimates_keep_bindings_and_units() {
        let collect = "quota collect eth0 --sim 1 --outlet 2 --group 3";
        assert_eq!(
            request(collect),
            json!({"op":"collect","interface":"eth0","sim":1,"outlet":2,"group":3})
        );
        assert_eq!(
            request(&format!("{collect} --expected-generation 4"))["expected_generation"],
            4
        );
        assert_eq!(
            request("quota exposure outlet 2 --rate-bps 8 --reaction-seconds 0"),
            json!({"op":"exposure","scope":"outlet","id":2,"rate_bps":8,"reaction_seconds":0})
        );
        assert_eq!(
            request("quota reconcile 1 --period-start 0 --at 42 --billed-bytes 0"),
            json!({"op":"reconcile","sim":1,"period_start":0,"at":42,"billed_bytes":0})
        );
    }

    #[test]
    fn quota_rejects_invalid_scopes_bindings_and_limits_before_io() {
        for args in [
            "quota set sim 1 --soft 1 --hard 2",
            "quota sample",
            "quota collect-batch",
            "quota show sim 0",
            "quota show line 1",
            "quota show group 1 --at 253370764800",
            "quota add sim 1 --soft 0 --hard 100",
            "quota add sim 1 --soft 2 --hard 1",
            "quota add sim 1 --soft 1 --hard 2 --day 29",
            "quota add sim 1 --soft 1 --hard 2 --offset-minutes -841",
            "quota collect ../eth0 --sim 1 --outlet 2 --group 3",
            "quota collect eth0 --sim 1 --outlet 2",
            "quota collect eth0 --sim 1 --outlet 2 --group 3 --expected-generation 0",
            "quota exposure sim 1 --rate-bps 0 --reaction-seconds 1",
            "quota reconcile 1 --period-start 2 --at 1 --billed-bytes 0",
            "quota reconcile 1 --period-start 0 --at 253370764799 --billed-bytes 0",
        ] {
            assert!(parse(args).is_err(), "{args}");
        }
        let error = parse("quota add sim 1 --soft 2 --hard 2")
            .unwrap_err()
            .to_string();
        assert!(error.contains("Usage: loimi quota add"), "{error}");
        assert!(error.contains("--soft must be less than --hard"), "{error}");
    }

    #[test]
    fn maintenance_requires_consent_and_separates_outcome_from_address() {
        for args in [
            "maintenance request 0 --cost-cents 0",
            "maintenance request 1 --cost-cents 1001",
            "maintenance confirm 0 --yes",
            "maintenance confirm 1",
            "maintenance confirm 1 --yes=false",
            "maintenance complete 1 true",
            "maintenance complete 1 success --address 192.0.2.1",
        ] {
            assert!(parse(args).is_err(), "{args}");
        }
        assert_eq!(request("maintenance status"), json!({"op":"status"}));
        assert_eq!(
            request("maintenance request 1 --cost-cents 1000"),
            json!({"op":"request","line":1,"cost_cents":1000})
        );
        assert_eq!(
            request("maintenance confirm 2 --yes"),
            json!({"op":"confirm","id":2,"authorized":true})
        );
        assert_eq!(
            request("maintenance complete 2 failure"),
            json!({"op":"complete","id":2,"success":false,"address":"unknown"})
        );
        assert_eq!(
            request("maintenance complete 2 success --address unchanged"),
            json!({"op":"complete","id":2,"success":true,"address":"unchanged"})
        );
        assert_eq!(
            request("maintenance cancel 2"),
            json!({"op":"cancel","id":2})
        );
    }
}
