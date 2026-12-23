//! IPv4 forwarding (`net.ipv4.ip_forward`) and the netns-global ownership record.
//!
//! `/proc/sys/net/ipv4/ip_forward` is a
//! kernel sysctl, and a gateway that forwards without rewriting any address still
//! needs it. Both ownct and forwarding-only gateways share this ownership record.
//!
//! # Why the record is netns-global, and not per lease file
//!
//! Earlier in v0.3.0 the pre-apply value was a per-slice file,
//! `<lease_path>.forwarding`. That record is correct *as a record* and still wrong
//! as an ownership mechanism, because the resource it describes is not per slice:
//!
//! * `net.ipv4.ip_forward` is **one** sysctl for the whole network namespace. Two
//!   gateways serving two lease files both write it, and the cross-process lease
//!   lock cannot order them — it is keyed by lease file, and they have different
//!   ones. The interleaving is a lost update with no error anywhere: slice A
//!   records `0` and writes `1`; slice B reads `1` (A's `1`), records `1`, writes
//!   `1`; A stops and restores `0` **while B is still forwarding**; B's later stop
//!   restores its own `1` and the sysctl never returns to `0`. Each slice
//!   implemented the record faithfully; together they produced a machine that can
//!   never be switched off.
//! * The per-slice file cannot even describe the collision: A's record and B's
//!   record are two files, both "true", and nothing in either says which one names
//!   the value the sysctl must return to.
//!
//! So the ownership truth is **one record per network namespace**
//! ([`crate::lan::netns::RECORD_DIRECTORY`] + the namespace inode, configurable as
//! `lan.forwarding-state-path`), and the record carries the identity of the slice
//! that owns it (see
//! [`crate::lan::identity`]). Consequences:
//!
//! * a slice that does not own the record is refused with `forwarding_foreign`
//!   **without a single sysctl write** — never an adoption, never a restore of
//!   somebody else's pre-state;
//! * the owner is the only one that may restore and clear it, so "the last writer
//!   restores" becomes "the owner restores", and a non-owner cannot disable
//!   forwarding an owner is still using;
//! * a crashed owner is still recoverable: the record survives the process, so the
//!   next process of the **same** slice finds the pre-state and finishes the debt;
//! * mutations are serialised by a `flock` on `<state_path>.lock`, which closes the
//!   record's own read-modify-write race as well: two processes of one slice (a
//!   retry racing a takeover) cannot both decide they created the record.
//!
//! # The recorded value, and why a retry may not recompute it
//!
//! [`ForwardingOwnership::reserve_baseline`] records the value observed **before
//! the first write of this ownership epoch** and never overwrites it. A retry, a
//! takeover by a new process, or a crash between `apply` and `remove` must find the
//! same baseline instead of recording the *current* value (which is already `1`
//! because this gateway, or the attempt before it, enabled it). Losing that record
//! leaves a sysctl enabled by Loimi and no evidence of what it was before, and
//! guessing `0` would disable forwarding some other tool had turned on.
//!
//! # What is refused, and what is only reported (P0-5)
//!
//! Ownership has exactly two outcomes when a record exists that this slice cannot
//! prove it may act on, and they are not the same failure domain:
//!
//! * A **live foreign owner** — another slice `owner` in **this** namespace — is
//!   refused by name (`forwarding_foreign`) with zero sysctl writes. That slice is
//!   alive and using the sysctl; adopting or overwriting its pre-state is the
//!   collision the owner field exists to expose.
//! * An **unprovable baseline** — another namespace incarnation, an earlier build's
//!   default name, the pre-global `<lease_path>.forwarding` file, or a record that
//!   cannot be read — is **not** a start refusal. It is never adopted, rewritten,
//!   deleted or restored, so no sysctl and no record byte moves. The slice starts
//!   (forwarding is used only when the sysctl is already `1`; this build will not
//!   write `1` without a baseline it can restore), and the status reports
//!   `restore_pending` with the record path and its kind word. A `stop` over it is
//!   a no-op for that record.
//!
//! The older phrasing that every such record "is refused" described the mutation
//! half only. What must never happen is adoption, deletion or restoration; blocking
//! the whole gateway added a recovery debt for a resource this slice never touched.
//!
//! Nothing here takes the cross-process **lease** lock ([`crate::lan::lock`]): the
//! lifecycle layer holds that one level up, so a probe or a `stop` on a stopped
//! slice stays a pure observation. The state record has its own, much shorter,
//! `flock`.
//!
//! # The namespace is part of the identity, not part of the path (B7)
//!
//! "One record per namespace" was prose while the record was keyed by a path: `/run`
//! is **not** namespaced, so two network namespaces sharing one `/run` shared one
//! record file. Measured with two namespaces over one record path: A recorded `0`
//! and enabled forwarding; B — whose operator had `ip_forward = 1` — matched A's
//! owner digest, adopted `0` as its own pre-state, and its `stop` then wrote `0` into
//! B's namespace. The mirror case also held: two slices in two *different*
//! namespaces refused each other with `forwarding_foreign` although each fully owned
//! its own namespace.
//!
//! [`ForwardingState`] therefore carries the namespace identity
//! ([`crate::lan::netns::NetnsIdentity`]: `netns_id`, `boot_id`, `netns_cookie`)
//! beside `owner`, and every observation compares them. A record whose namespace is
//! not this namespace *incarnation* is [`Observation::ForeignNamespace`]: **zero
//! sysctl writes** and **zero record writes**, reported as an unprovable baseline
//! with its path, because adopting it would restore a value another namespace
//! observed. Two slices in one namespace are
//! unaffected — that is the collision the `owner` field exists for, and it stays a
//! `forwarding_foreign` refusal. The two are kept apart because the
//! operator's next step differs: one means "another gateway in *this* namespace",
//! the other means "this record belongs to another namespace entirely", and the
//! second is what an explicit `lan.forwarding-state-path` on a durable filesystem
//! produces after the namespace it named is gone.
//!
//! A record *without* the namespace fields is unprovable too
//! ([`SCHEMA_VERSION`] 2 is the first version that has them). It is evidence this
//! build cannot place, and treating it as "no record" would let the next slice
//! overwrite the only evidence of what the sysctl was — the same reasoning the
//! damaged-record path already applies. An operator's next step is to delete it and
//! let the next start record a fresh pre-state, which is exactly what
//! `forwarding_legacy_baseline` already asks for the pre-global file.
//!
//! # The incarnation, after the namespace (B8)
//!
//! B7's pair was `(inode, boot)`, and it was **not unique inside one boot**: nsfs
//! inode numbers come from a low counter and are handed back when a namespace dies,
//! so a second `unshare -n` on this host reported inode `4026532838` again while its
//! cookie was `14336` rather than `14330`. `/run` outlives the namespace, so the dead
//! incarnation's record sat at the path the live one's default was derived from,
//! carried the same pair, matched the owner digest of a gateway deployed from the
//! same template — and was adopted. Its `stop` then wrote the dead incarnation's `0`
//! into a namespace whose operator had `ip_forward = 1`: B7's measured harm, one
//! dimension down. [`SCHEMA_VERSION`] 3 therefore adds `netns_cookie`, read from
//! `SO_NETNS_COOKIE` (`net->net_cookie`, drawn once per namespace and never reused),
//! and the default record *name* carries it too (`forwarding-<inode>-<cookie>.toml`)
//! so two incarnations of one inode are two paths rather than one path and a refusal.
//! A v2 record — one that names a namespace but not an incarnation — is reported as
//! unprovable under [`MISSING_NAMESPACE`], because the only namespace that could
//! claim it is the one whose inode it happens to share.

use crate::{
    Error,
    lan::{
        identity::lease_digest,
        netns::{
            NetnsIdentity, SupersededForm, SupersededRecord, is_boot_id, is_netns_cookie,
            is_netns_id, superseded_record,
        },
        plan::LanPlan,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The refusal a record written in **another namespace** produces.
///
/// Distinct from `forwarding_foreign`, which is another *slice* in this namespace:
/// the remedies differ (stop the sibling gateway, versus point this slice at the
/// record its own namespace owns).
pub const FOREIGN_NAMESPACE: &str = "forwarding_foreign_namespace";
/// The refusal a record carrying no namespace identity produces.
pub const MISSING_NAMESPACE: &str = "forwarding_state_no_namespace";
/// The refusal the pre-global per-slice `<lease_path>.forwarding` file produces.
///
/// A constant rather than a literal at the raise site so
/// [`crate::lan::refusal`] classifies the same word the errors carry.
pub const LEGACY_BASELINE: &str = "forwarding_legacy_baseline";

/// The default record path when no namespace identity is available.
///
/// Kept for the documentation value and for the refusal message: it is the path the
/// pre-B7 build used for every namespace at once, and naming it is how an operator
/// recognises the file that caused the collision. Production never *uses* it — a
/// plan's default is [`NetnsIdentity::forwarding_state_path`], one per namespace —
/// and [`crate::lan::plan::LanPlan`] has no way to fall back to it silently.
pub const DEFAULT_STATE_PATH: &str = "/run/loimi/forwarding.toml";

/// Schema version of the persisted record.
///
/// Version 2 added `netns_id`/`boot_id`; version 3 added `netns_cookie`. A record of
/// another version is refused like a corrupt one: it is evidence this build cannot
/// interpret, and versions 1 and 2 in particular cannot be placed in a namespace
/// *incarnation* — version 1 cannot be placed in a namespace at all (B7), and
/// version 2 cannot tell two incarnations of one nsfs inode apart (B8), which is the
/// adoption measured against a reused inode inside one boot.
pub const SCHEMA_VERSION: u32 = 3;

/// The two values `net.ipv4.ip_forward` accepts. Anything else in the record is
/// corruption, not a value to write back.
pub(crate) fn forwarding_value(value: &str) -> Option<&str> {
    match value {
        "0" | "1" => Some(value),
        _ => None,
    }
}

/// Durable per-namespace forwarding ownership.
///
/// `owner` is the lease digest of the slice that claimed the record; `netns_id` and
/// `boot_id` name the network namespace the record belongs to (see
/// [`crate::lan::netns`] for why an inode alone is not enough); `baseline` is the
/// `ip_forward` value observed before the first write; `applied` records whether
/// that owner has written the sysctl within this ownership epoch, which is what lets
/// a rollback tell "reserved, nothing written" from "reserved and written".
///
/// Every field is optional in the *type* so a damaged record decodes and is then
/// refused with a reason, instead of failing at a place that cannot say why — the
/// same shape `leases.rs` uses for a damaged lease file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForwardingState {
    pub schema_version: Option<u32>,
    /// The network-namespace inode (`/proc/self/ns/net`) this pre-state was
    /// observed in. Required: a record that cannot be placed in a namespace is not
    /// evidence any namespace may act on.
    pub netns_id: Option<String>,
    /// The boot the namespace belongs to. Required with `netns_id`, because nsfs
    /// inode numbers recur across boots while a record on a durable filesystem
    /// outlives one.
    pub boot_id: Option<String>,
    /// The namespace **incarnation** (`SO_NETNS_COOKIE`). Required with the other
    /// two, because nsfs inode numbers are also reused *inside* one boot: a dead
    /// namespace's record stays on `/run`, the next incarnation's default path is
    /// derived from the same inode, and the pair alone cannot tell them apart (B8).
    pub netns_cookie: Option<String>,
    pub owner: Option<String>,
    pub baseline: Option<String>,
    pub applied: Option<bool>,
}

impl ForwardingState {
    /// A claimed record for `owner` in `netns`, recording `baseline`.
    pub fn claimed(netns: &NetnsIdentity, owner: &str, baseline: &str) -> Self {
        Self {
            schema_version: Some(SCHEMA_VERSION),
            netns_id: Some(netns.netns_id().to_owned()),
            boot_id: Some(netns.boot_id().to_owned()),
            netns_cookie: Some(netns.cookie().to_owned()),
            owner: Some(owner.to_owned()),
            baseline: Some(baseline.to_owned()),
            applied: Some(false),
        }
    }

    /// Decodes the record's fields, or names why this build cannot use it.
    ///
    /// A record with no owner, an empty owner, a malformed digest or a baseline
    /// that is not `0`/`1` is **not** "no record": treating it as absent would let
    /// the next slice overwrite the only evidence of what the sysctl was, and
    /// treating it as ours would let this slice restore another one's value. A
    /// record with no namespace fields is the same case one level up: it is a pre-B7
    /// record whose namespace nobody can prove, refused by its own name so the
    /// operator's next step (delete it, let the next start record a fresh pre-state)
    /// is the one the message asks for.
    pub fn decode(&self, path: &Path) -> Result<DecodedState, Error> {
        if let Some(version) = self.schema_version
            && version != SCHEMA_VERSION
        {
            // Named with the *incarnation* word, not the generic `forwarding_state`:
            // a v2 record is a readable pre-B8 record whose only defect is that it
            // cannot name the incarnation, and that is exactly what
            // [`MISSING_NAMESPACE`] means (see `refusal::RECORD_REFUSALS`: the
            // envelope answers `409` with `delete_stale_record` instead of `500`
            // "this gateway is broken"). The stage stays the record's own, so a
            // reader can still tell which file it was.
            return Err(state_error_kind(
                path,
                MISSING_NAMESPACE,
                format!(
                    "schema_version {version} is not {SCHEMA_VERSION}; this build's record \
                     names the network namespace *incarnation* it belongs to \
                     (netns_id/boot_id/netns_cookie), and a record that does not cannot be \
                     placed: version 1 names no namespace at all and version 2 cannot tell \
                     two incarnations of one nsfs inode apart. Its default name also moved: \
                     this build writes {}, while version 2 builds wrote {} for the same \
                     inode. Safe upgrade, in this order: (1) read this file first — it is \
                     the only evidence of the pre-state the previous build observed, and \
                     the baseline in it is the value the sysctl should return to; \
                     (2) make net.ipv4.ip_forward hold that value if it no longer does \
                     (the previous build enabled forwarding and nothing restored it here); \
                     (3) delete it; (4) start again, which records the pre-state it observes \
                     as a fresh baseline",
                    self.expected_incarnation_path(),
                    self.expected_b7_path()
                ),
            ));
        }
        let Some(netns_id) = self.netns_id.as_deref().filter(|item| is_netns_id(item)) else {
            return Err(state_error_kind(
                path,
                MISSING_NAMESPACE,
                format!(
                    "{MISSING_NAMESPACE}: the record carries no network-namespace identity \
                     (netns_id {:?}); this build keeps one record per network namespace and \
                     cannot prove which namespace observed this pre-state, so it is refused \
                     rather than adopted: delete it and let the next start record a fresh \
                     value",
                    self.netns_id
                ),
            ));
        };
        let Some(boot_id) = self.boot_id.as_deref().filter(|item| is_boot_id(item)) else {
            return Err(state_error_kind(
                path,
                MISSING_NAMESPACE,
                format!(
                    "{MISSING_NAMESPACE}: the record carries no boot identity (boot_id {:?}); \
                     namespace inode numbers recur across boots, so an inode without its boot \
                     cannot name a record that outlives one",
                    self.boot_id
                ),
            ));
        };
        let Some(cookie) = self
            .netns_cookie
            .as_deref()
            .filter(|item| is_netns_cookie(item))
        else {
            return Err(state_error_kind(
                path,
                MISSING_NAMESPACE,
                format!(
                    "{MISSING_NAMESPACE}: the record carries no namespace-incarnation \
                     identity (netns_cookie {:?}); network-namespace inode numbers are \
                     reused inside one boot, so an inode with its boot but without the \
                     incarnation cookie cannot name a record this build may adopt. \
                     Refused rather than adopted: delete it and let the next start \
                     record a fresh value",
                    self.netns_cookie
                ),
            ));
        };
        let Some(owner) = self.owner.as_deref().filter(|item| !item.is_empty()) else {
            return Err(state_error(path, String::from("carries no owner identity")));
        };
        if !crate::lan::identity::is_lease_digest(owner) {
            return Err(state_error(
                path,
                format!("owner {owner:?} is not a lease digest"),
            ));
        }
        let Some(baseline) = self.baseline.as_deref().and_then(forwarding_value) else {
            return Err(state_error(
                path,
                format!(
                    "baseline {:?} is not an ip_forward value (0 or 1); refusing to guess what this gateway changed",
                    self.baseline
                ),
            ));
        };
        Ok(DecodedState {
            netns: NetnsIdentity::new(netns_id, boot_id, cookie)?,
            owner: owner.to_owned(),
            baseline: baseline.to_owned(),
            applied: self.applied.unwrap_or(true),
        })
    }

    /// The path this build writes for the incarnation the record *does* name, or the
    /// name template when the record cannot name one (the message must never invent
    /// an incarnation — `/run/loimi/forwarding-0-0.toml` reads like a real path).
    fn expected_incarnation_path(&self) -> String {
        match (
            self.netns_id.as_deref(),
            self.boot_id.as_deref(),
            self.netns_cookie.as_deref(),
        ) {
            (Some(netns_id), Some(boot_id), Some(cookie)) => {
                match NetnsIdentity::new(netns_id, boot_id, cookie) {
                    Ok(identity) => identity.forwarding_state_path().display().to_string(),
                    Err(_) => Self::incarnation_name_template(),
                }
            }
            _ => Self::incarnation_name_template(),
        }
    }

    /// The name template, spelled once, for a record whose incarnation cannot be read.
    fn incarnation_name_template() -> String {
        format!(
            "{}/{}<inode>-<cookie>{}",
            crate::lan::netns::RECORD_DIRECTORY,
            crate::lan::netns::FORWARDING_PREFIX,
            crate::lan::netns::RECORD_SUFFIX
        )
    }

    /// The B7 default name for the inode this record names, or the template.
    fn expected_b7_path(&self) -> String {
        match self.netns_id.as_deref() {
            Some(inode) => crate::lan::netns::b7_forwarding_path(inode)
                .display()
                .to_string(),
            None => format!(
                "{}/{}<inode>{}",
                crate::lan::netns::RECORD_DIRECTORY,
                crate::lan::netns::FORWARDING_PREFIX,
                crate::lan::netns::RECORD_SUFFIX
            ),
        }
    }
}

/// One decoded record: which namespace observed it, whose pre-state it holds, and
/// what the sysctl must return to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedState {
    pub netns: NetnsIdentity,
    pub owner: String,
    pub baseline: String,
    pub applied: bool,
}

/// The record as this slice reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    /// No record: nobody claimed the sysctl.
    Absent,
    /// The record is this slice's, in this namespace.
    Ours(DecodedState),
    /// The record belongs to another slice **in this namespace**: `owner`, and the
    /// baseline it owes.
    Foreign(DecodedState),
    /// The record names another network namespace (or another boot). This slice owes
    /// nothing here and may write nothing: the pre-state belongs to a resource this
    /// gateway does not have. Unprovable (P0-5): reported with `restore_pending`,
    /// never adopted, deleted or restored, and not a start refusal.
    ForeignNamespace(DecodedState),
    /// The record cannot be read or interpreted. Never treated as absence: the file
    /// is evidence, so it is reported as `restore_pending` with its path and left
    /// exactly as found.
    Unreadable(Error),
    /// A pre-global `<lease_path>.forwarding` file is present and unmigrated.
    /// Unprovable: reported and left as evidence, never adopted.
    Legacy(PathBuf),
    /// An **earlier build's default record** is present where this build no longer
    /// looks: B7's `forwarding-<inode>.toml`, or the pre-B7 `forwarding.toml` every
    /// namespace shared. Neither names the incarnation this build needs.
    ///
    /// This used to be invisible, and that was the measured defect: a v2 record at
    /// B7's default name was never opened by this build (the derived name carries the
    /// cookie), so a gateway started with `baseline = 1` in that file, treats the
    /// sysctl as somebody else's, and its `stop` leaves forwarding on. Naming the file
    /// here is what turns "silently ignored" into a report naming the file, its
    /// carried baseline and the upgrade steps; it is never adopted.
    Superseded(SupersededRecord),
}

impl Observation {
    /// True for another slice's record **in this namespace**: the one ownership
    /// collision a write must never cross.
    ///
    /// A live foreign owner is refused by every mutating path. It is kept apart
    /// from [`Observation::is_unprovable`] on purpose: the repair is "stop the
    /// sibling gateway", not "read and delete a stale file", and it is still a
    /// refusal rather than a degraded start.
    pub fn is_live_foreign(&self) -> bool {
        matches!(self, Self::Foreign(_))
    }

    /// True when a record exists that this build cannot prove it may act on:
    /// another namespace incarnation, an earlier build's default name, the
    /// pre-global per-slice file, or an unreadable/corrupt record.
    ///
    /// Such a record is never adopted, deleted or restored, and its carried
    /// value is never written. The lifecycle treats it as a reported
    /// `restore_pending` observation instead of a start refusal: no sysctl or
    /// record write is made for it, while the forwarder stays usable (or reports
    /// forwarding not enabled when the sysctl reads `0`).
    pub fn is_unprovable(&self) -> bool {
        matches!(
            self,
            Self::ForeignNamespace(_) | Self::Unreadable(_) | Self::Legacy(_) | Self::Superseded(_)
        )
    }

    /// The baseline this slice owes a restore for, or `None`.
    pub fn owed_baseline(&self) -> Option<&str> {
        match self {
            Self::Ours(state) => Some(&state.baseline),
            _ => None,
        }
    }

    pub fn is_ours(&self) -> bool {
        matches!(self, Self::Ours(_))
    }

    /// The decoded record, whoever it belongs to, or `None` when there is none.
    ///
    /// A namespace mismatch is decoded like an owner mismatch: both are "a record
    /// exists and is not mine", and a reader that wants the *baseline of a record*
    /// (rather than the baseline this slice owes) must be able to see it.
    pub fn decoded(&self) -> Option<&DecodedState> {
        match self {
            Self::Ours(state) | Self::Foreign(state) | Self::ForeignNamespace(state) => Some(state),
            _ => None,
        }
    }

    /// The earlier build's record this observation met, if any.
    ///
    /// Exposed so a status can name the file and its value: the operator's next step
    /// is to read that value (it is the only evidence of the pre-state an older build
    /// observed), delete the file, and start again — never to adopt it.
    pub fn superseded(&self) -> Option<&SupersededRecord> {
        match self {
            Self::Superseded(record) => Some(record),
            _ => None,
        }
    }
}

/// Filesystem seam for `ip_forward`.
pub trait ForwardingSysctl: Send + Sync {
    fn read(&self) -> Result<String, Error>;
    fn write(&self, value: &str) -> Result<(), Error>;
}

/// `/proc/sys/net/ipv4/ip_forward` under a configurable root.
#[derive(Debug, Clone)]
pub struct ProcSysctl {
    root: PathBuf,
}

impl ProcSysctl {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn system() -> Self {
        Self::new("/proc/sys/net/ipv4")
    }

    fn path(&self) -> PathBuf {
        self.root.join("ip_forward")
    }
}

impl Default for ProcSysctl {
    fn default() -> Self {
        Self::system()
    }
}

impl ForwardingSysctl for ProcSysctl {
    fn read(&self) -> Result<String, Error> {
        let path = self.path();
        std::fs::read_to_string(&path)
            .map(|text| text.trim().to_owned())
            .map_err(|error| {
                Error::new("lan_forwarding", format!("{}: {error}", path.display()))
                    .with_kind("forwarding_unavailable")
            })
    }

    fn write(&self, value: &str) -> Result<(), Error> {
        let path = self.path();
        std::fs::write(&path, format!("{value}\n")).map_err(|error| {
            Error::new("lan_forwarding", format!("{}: {error}", path.display()))
                .with_kind("forwarding_write")
        })
    }
}

/// Filesystem seam for the ownership record itself.
pub trait ForwardingStateStore: Send + Sync {
    fn path(&self) -> PathBuf;
    fn load(&self) -> Result<Option<ForwardingState>, Error>;
    fn save(&self, state: &ForwardingState) -> Result<(), Error>;
    fn clear(&self) -> Result<(), Error>;
}

/// The record on disk, replaced atomically.
#[derive(Debug, Clone)]
pub struct TomlStateStore {
    path: PathBuf,
}

impl TomlStateStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl ForwardingStateStore for TomlStateStore {
    fn path(&self) -> PathBuf {
        self.path.clone()
    }

    fn load(&self) -> Result<Option<ForwardingState>, Error> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(state_error(&self.path, format!("cannot be read: {error}")));
            }
        };
        toml::from_str(&text)
            .map(Some)
            .map_err(|error| state_error(&self.path, format!("is not a valid record: {error}")))
    }

    fn save(&self, state: &ForwardingState) -> Result<(), Error> {
        let text = toml::to_string_pretty(state).map_err(|error| {
            Error::new("lan_forwarding_state", error.to_string()).with_kind("forwarding_state")
        })?;
        let parent = self
            .path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)
            .map_err(|error| state_error(parent, format!("cannot be created: {error}")))?;
        // Through a temporary name: a half-written record must never be readable as
        // an owner's pre-state, because the next start would restore a value that
        // was never observed.
        let temporary = self.path.with_file_name(format!(
            "{}.{}.tmp",
            self.path
                .file_name()
                .and_then(|item| item.to_str())
                .unwrap_or("forwarding.toml"),
            std::process::id()
        ));
        let write = || -> io::Result<()> {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temporary, &self.path)?;
            File::open(parent)?.sync_all()?;
            Ok(())
        };
        write().map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            state_error(&self.path, format!("cannot be written: {error}"))
        })
    }

    fn clear(&self) -> Result<(), Error> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(state_error(
                    &self.path,
                    format!("cannot be removed: {error}"),
                ));
            }
        }
        // The directory entry is what a reader sees; syncing the parent is what
        // makes the removal durable rather than a rename-shaped hope.
        if let Some(parent) = self
            .path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
            && let Ok(directory) = File::open(parent)
        {
            let _ = directory.sync_all();
        }
        Ok(())
    }
}

/// Serialises this namespace's record mutations.
///
/// One `flock` per namespace, not per slice: the record is one file, and the
/// read-modify-write that decides "who owns it" must not interleave. Not holding
/// this lock is not a safety problem for *reads* (the file is replaced atomically),
/// but a mutation without it is a lost update waiting for two processes.
pub trait ForwardingSerializer: Send + Sync {
    /// Blocks until the guard is held. The guard releases on drop, so a crashed
    /// holder leaves nothing behind for the kernel to wait on forever.
    fn acquire(&self) -> Result<ForwardingGuard, Error>;
}

/// A held serialisation guard. Dropping it closes the descriptor, which releases
/// the `flock`; `None` is the in-memory guard a test seam returns.
#[derive(Debug)]
pub struct ForwardingGuard {
    _file: Option<File>,
}

impl ForwardingGuard {
    /// A guard that serialises nothing, for a seam that has no filesystem.
    pub fn none() -> Self {
        Self { _file: None }
    }
}

/// The real `flock` on `<state_path>.lock`.
#[derive(Debug, Clone)]
pub struct FileSerializer {
    path: PathBuf,
}

impl FileSerializer {
    pub fn new(state_path: &Path) -> Self {
        let mut name = state_path.as_os_str().to_owned();
        name.push(".lock");
        Self {
            path: PathBuf::from(name),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl ForwardingSerializer for FileSerializer {
    fn acquire(&self) -> Result<ForwardingGuard, Error> {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|item| !item.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| state_error(parent, format!("cannot be created: {error}")))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&self.path)
            .map_err(|error| state_error(&self.path, format!("cannot be opened: {error}")))?;
        // Blocking: the critical section is a few file operations on a tmpfs, and a
        // non-blocking refusal would turn a concurrent start into `forwarding_busy`
        // — an error the operator cannot act on. `flock` is released by the kernel
        // when the holder dies, so "blocking" cannot become "hanging forever".
        //
        // SAFETY: `file` is live for the whole call and is moved into the returned
        // guard, which is what holds the lock until it drops.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            let error = io::Error::last_os_error();
            return Err(state_error(
                &self.path,
                format!("cannot be locked: {error}"),
            ));
        }
        Ok(ForwardingGuard { _file: Some(file) })
    }
}

/// What one `reserve` observed, so a failure unwinds exactly that and no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardingGrant {
    /// The value a rollback or `remove` must restore (the recorded baseline).
    pub before: String,
    /// True when *this call* created the record.
    pub record_created: bool,
    /// True when the record met here is one this build cannot prove it may act
    /// on (another namespace incarnation, an earlier build's default name, the
    /// pre-global file, or an unreadable record). No record was created, no
    /// sysctl may be written, and a rollback must restore nothing: the record
    /// is evidence and the status reports it as `restore_pending` with its path.
    pub unprovable: bool,
}

/// Owns `net.ipv4.ip_forward` and the namespace's record for one slice.
///
/// All backends share one record protocol to preserve the pre-start state.
pub struct ForwardingOwnership {
    lease_path: PathBuf,
    owner: String,
    /// The network namespace this ownership acts in. Every record it reads must name
    /// the same one, and every record it writes carries it.
    netns: NetnsIdentity,
    state_path: PathBuf,
    sysctl: Arc<dyn ForwardingSysctl>,
    store: Arc<dyn ForwardingStateStore>,
    serializer: Arc<dyn ForwardingSerializer>,
}

impl ForwardingOwnership {
    /// Production ownership for `plan`: the plan's lease file is the identity, the
    /// plan's `forwarding_state_path` is the record, and the plan's namespace is the
    /// namespace every record must name.
    pub fn system(plan: &LanPlan) -> Self {
        Self::with_store(
            plan.lease_path(),
            plan.forwarding_state_path(),
            plan.netns().clone(),
            Arc::new(ProcSysctl::system()),
        )
    }

    /// Production ownership with only the sysctl seam replaced (a temp `/proc`).
    pub fn with_store(
        lease_path: impl Into<PathBuf>,
        state_path: impl Into<PathBuf>,
        netns: NetnsIdentity,
        sysctl: Arc<dyn ForwardingSysctl>,
    ) -> Self {
        let state_path = state_path.into();
        Self::with_parts(
            lease_path,
            state_path.clone(),
            netns,
            sysctl,
            Arc::new(TomlStateStore::new(state_path.clone())),
            Arc::new(FileSerializer::new(&state_path)),
        )
    }

    /// Explicit seams, so a test can decide every failure this type can meet.
    ///
    /// `netns` is not a seam: it is the fact the record is keyed by, so a test that
    /// wants a second namespace constructs a second identity rather than faking a
    /// read.
    pub fn with_parts(
        lease_path: impl Into<PathBuf>,
        state_path: impl Into<PathBuf>,
        netns: NetnsIdentity,
        sysctl: Arc<dyn ForwardingSysctl>,
        store: Arc<dyn ForwardingStateStore>,
        serializer: Arc<dyn ForwardingSerializer>,
    ) -> Self {
        let lease_path = lease_path.into();
        Self {
            owner: lease_digest(&lease_path),
            netns,
            state_path: state_path.into(),
            sysctl,
            store,
            serializer,
            lease_path,
        }
    }

    /// This slice's identity in the record: the digest of its configured lease path.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// The network namespace this ownership acts in, as its record names it.
    pub fn netns(&self) -> &NetnsIdentity {
        &self.netns
    }

    /// The namespace's record path.
    pub fn state_path(&self) -> PathBuf {
        self.state_path.clone()
    }

    /// The pre-global per-slice record this build refuses to adopt.
    pub fn legacy_path(&self) -> PathBuf {
        let mut name = self.lease_path.as_os_str().to_owned();
        name.push(".forwarding");
        PathBuf::from(name)
    }

    pub fn lease_path(&self) -> &Path {
        &self.lease_path
    }

    /// Reads the sysctl without mutating anything.
    pub fn read(&self) -> Result<String, Error> {
        self.sysctl.read()
    }

    /// Reads the record and decodes it into what it means for *this* slice.
    ///
    /// A pre-global file outranks the record: while an unmigrated record exists this
    /// build cannot prove the namespace's pre-state is complete, so it refuses both
    /// to adopt the global record and to claim there is none.
    ///
    /// The **namespace** is compared before the owner, and the order is the fix for
    /// B7 rather than a detail. A record naming another namespace is not "another
    /// slice's record" — it is a pre-state observed on a resource this gateway does
    /// not have, and the two differ in what the operator must do. Comparing the
    /// owner first would report the namespace collision as a sibling-slice collision
    /// whenever the two happened to share a lease digest (which is exactly what two
    /// gateways deployed from one config template do).
    pub fn observe(&self) -> Observation {
        let legacy = self.legacy_path();
        if legacy.exists() {
            return Observation::Legacy(legacy);
        }
        // An earlier build's *default* record outranks this build's own: while one
        // sits at the name this build used to derive, the namespace's pre-state is
        // exactly what nobody can place, and treating the absence of *this* build's
        // file as "no record" is how forwarding is left on. See
        // [`Observation::Superseded`].
        if let Some(record) = superseded_record(
            &self.state_path,
            crate::lan::netns::FORWARDING_PREFIX,
            &self.netns,
        ) {
            return Observation::Superseded(record);
        }
        match self.store.load() {
            Ok(None) => Observation::Absent,
            Ok(Some(state)) => match state.decode(&self.store.path()) {
                Ok(decoded) if !decoded.netns.same(&self.netns) => {
                    Observation::ForeignNamespace(decoded)
                }
                Ok(decoded) if decoded.owner == self.owner => Observation::Ours(decoded),
                Ok(decoded) => Observation::Foreign(decoded),
                Err(error) => Observation::Unreadable(error),
            },
            Err(error) => Observation::Unreadable(error),
        }
    }

    /// The baseline this slice owes a restore for, or `None` when it owes none.
    ///
    /// A record this build cannot prove it may act on is not this slice's
    /// baseline: it owes no restore and must never write one, so it answers
    /// `None` rather than a value (or a refusal) here. Only a live foreign owner
    /// still refuses, because it names another *slice* in this namespace whose
    /// pre-state must not be read as a baseline to restore.
    pub fn baseline(&self) -> Result<Option<String>, Error> {
        match self.observe() {
            Observation::Ours(state) => Ok(Some(state.baseline)),
            Observation::Absent => Ok(None),
            Observation::Foreign(state) => Err(Error::new(
                "lan_forwarding",
                format!(
                    "{} is owned by lease {} and records baseline {}; this slice ({}) owns no forwarding and must not restore another one's pre-state",
                    self.state_path.display(),
                    state.owner,
                    state.baseline,
                    self.owner
                ),
            )
            .with_kind("forwarding_foreign")),
            // Unprovable records: nothing to restore and nothing this slice may
            // write. The status reports them as `restore_pending` with their path.
            Observation::ForeignNamespace(_)
            | Observation::Unreadable(_)
            | Observation::Legacy(_)
            | Observation::Superseded(_) => Ok(None),
        }
    }

    /// Whether this observation reports a record that still needs restoration or
    /// cannot be cleared by this build.
    ///
    /// True for a record this slice owns (the ordinary durable baseline) and for
    /// every record this build cannot prove it may act on: another namespace
    /// incarnation, an earlier build's name, the pre-global file, or an unreadable
    /// one. The caller reports the latter as `restore_pending` with the record path;
    /// this method alone does not say that this slice may restore it. A **live**
    /// foreign record is another slice's and is not pending for this one.
    pub fn restore_pending(&self) -> bool {
        let observation = self.observe();
        observation.is_ours() || observation.is_unprovable()
    }

    /// True only when this slice itself owns a record it must restore.
    ///
    /// The lifecycle keeps cleanup debt and `需恢复` decisions on this narrower
    /// question: an unprovable record is reported as a pending observation, not a
    /// baseline this slice can restore or delete.
    pub fn owns_restore_debt(&self) -> bool {
        self.observe().is_ours()
    }

    /// The path and explanation of an unprovable record, for a status report.
    ///
    /// Returns `None` for records this build can act on (a baseline it owns, an
    /// absent record, or a live foreign owner, which is a refusal rather than a
    /// pending observation). The error's kind is the record's own word; its message
    /// is the operator instruction sheet, which is why a status embeds it rather
    /// than inventing a shorter one.
    pub fn unprovable_pending(&self) -> Option<(PathBuf, Error)> {
        match self.observe() {
            Observation::ForeignNamespace(state) => Some((
                self.state_path.clone(),
                self.foreign_namespace_error(&state),
            )),
            Observation::Legacy(path) => Some((path, self.legacy_error())),
            Observation::Unreadable(error) => Some((self.state_path.clone(), error)),
            Observation::Superseded(record) => {
                let path = record.path.clone();
                let error = self.superseded_error(&record);
                Some((path, error))
            }
            Observation::Ours(_) | Observation::Foreign(_) | Observation::Absent => None,
        }
    }

    /// The record path a pending report names, for either this slice's own
    /// baseline or an unprovable one. `None` when there is nothing pending.
    pub fn pending_path(&self) -> Option<PathBuf> {
        match self.observe() {
            Observation::Ours(_) => Some(self.state_path.clone()),
            Observation::ForeignNamespace(_) | Observation::Unreadable(_) => {
                Some(self.state_path.clone())
            }
            Observation::Legacy(path) => Some(path),
            Observation::Superseded(record) => Some(record.path),
            Observation::Absent | Observation::Foreign(_) => None,
        }
    }

    /// The refusal a pre-global record produces, named for the operator's next step.
    ///
    /// The message is the operator's whole instruction sheet, because this refusal is
    /// the *only* thing standing between a stale `0`/`1` on `<lease_path>.forwarding`
    /// and a start that adopts it: it must name the old baseline's path, the value
    /// found when the file is readable, the record this build expects instead, and
    /// the three steps that end the refusal safely. A message that only said "delete
    /// it" would leave an operator deleting a file whose content *is* the evidence of
    /// what the sysctl was.
    fn legacy_error(&self) -> Error {
        let legacy = self.legacy_path();
        // Read for the message only. The value is never adopted, never written and
        // never compared against the sysctl: this build cannot prove whose pre-state
        // it describes, which is the whole reason for the refusal.
        let carried = std::fs::read_to_string(&legacy)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        let found = match carried.as_deref() {
            Some(value) => format!("It carries {value:?}"),
            None => String::from("Its content cannot be read as text"),
        };
        Error::new(
            "lan_forwarding",
            format!(
                "{} is a pre-global per-slice forwarding record (the old baseline file); \
                 {found}, and this build cannot prove whose pre-state that value is. This \
                 build keeps one record per network namespace *incarnation* ({}, naming \
                 netns_id/boot_id/netns_cookie), so adopting the old file would restore a \
                 value another slice or another namespace observed. Nothing was written: \
                 no sysctl, no record. Safe recovery, in this order: (1) read {} and note \
                 the value and which slice it described, if that is still known; (2) stop \
                 any gateway that could still own it, then delete {} — it is a file from a \
                 form this build no longer writes, and durably copying its value into a \
                 new record would require the owner, the boot and the incarnation the file \
                 does not carry; (3) run `start` again, which observes the current \
                 ip_forward in this namespace incarnation and records it as a fresh \
                 baseline. If the value it carried was not what this namespace's \
                 ip_forward should return to, set that value with `sysctl` (or `ip`) \
                 before step (3), because the next start records what it observes",
                legacy.display(),
                self.state_path.display(),
                legacy.display(),
                legacy.display()
            ),
        )
        .with_kind(LEGACY_BASELINE)
    }

    /// The refusal an **earlier build's default record** produces. Zero sysctl writes.
    ///
    /// This is the second half of M-b. A v2 record at B7's default name
    /// (`forwarding-<inode>.toml`) used to be invisible: this build derives
    /// `forwarding-<inode>-<cookie>.toml`, so the old file was never opened, the
    /// derived name was absent, and the slice reported "no record" over a file that
    /// still names a baseline. If that baseline was `1`, nothing ever restored it:
    /// the operator deletes the stale file, and the forwarding stays on.
    ///
    /// The refusal therefore has to be an instruction sheet with the two facts the
    /// operator cannot get anywhere else: **the value the old file carries** (it is
    /// the only evidence of the pre-state an older build observed) and **the path this
    /// build now writes**, so the next start records a fresh baseline there. Adopting
    /// the old value is refused for the B7/B8 reason: the file names no namespace
    /// incarnation, so no incarnation may claim it.
    ///
    /// The kind is [`MISSING_NAMESPACE`] rather than a word of its own, because that is
    /// exactly what is wrong with it — it carries no incarnation identity — and
    /// because that word already has a classification (`409`, `delete_stale_record`)
    /// and a note that says why a retry cannot help. The *stage* stays
    /// `lan_forwarding_state`, so a reader can still tell which layer refused.
    fn superseded_error(&self, record: &SupersededRecord) -> Error {
        let found = match record.carried.as_deref() {
            // The *baseline* field, not the whole document: that is the value the
            // previous build observed and the sysctl still holds, and it is the one
            // number an operator has to decide about. The rest of the file is read by
            // opening it, which step (1) below asks for.
            Some(text) => match toml::from_str::<ForwardingState>(text)
                .ok()
                .and_then(|state| state.baseline)
            {
                Some(baseline) => format!("It carries baseline {baseline:?}"),
                None => format!("It carries {text:?}"),
            },
            None => String::from("Its content cannot be read as text"),
        };
        let form = match record.form {
            SupersededForm::Inode => format!(
                "a default record from a build before the namespace-incarnation cookie \
                 (schema_version 2 at {})",
                crate::lan::netns::FORWARDING_PREFIX.to_owned() + "<inode>.toml"
            ),
            SupersededForm::Shared => String::from(
                "the pre-global default record every network namespace on this host shared \
                 (`forwarding.toml`)",
            ),
        };
        state_error_kind(
            &record.path,
            MISSING_NAMESPACE,
            format!(
                "{} is {form}; {found}, and this build cannot prove which namespace \
                 incarnation observed that value, so it is refused rather than adopted. This \
                 build keeps one record per incarnation and writes {}. Nothing was written: no \
                 sysctl, no record. Safe upgrade, in this order: (1) read {} and note the value \
                 — it is the only evidence of the pre-state the previous build observed; \
                 (2) if the baseline it carries says forwarding was enabled, make sure \
                 net.ipv4.ip_forward holds the value this namespace should return to, because \
                 the previous build turned forwarding on and nothing has put it back; \
                 (3) delete {}; (4) run `start` again, which observes the current ip_forward \
                 in this namespace incarnation and records it as a fresh baseline at {}",
                record.path.display(),
                self.state_path.display(),
                record.path.display(),
                record.path.display(),
                self.state_path.display()
            ),
        )
    }

    /// The refusal a foreign record produces. Zero sysctl writes.
    fn foreign_error(&self, state: &DecodedState) -> Error {
        Error::new(
            "lan_forwarding",
            format!(
                "{} is owned by lease {} (baseline {}); this slice is lease {} and must not adopt or overwrite another slice's pre-state",
                self.state_path.display(),
                state.owner,
                state.baseline,
                self.owner
            ),
        )
        .with_kind("forwarding_foreign")
    }

    /// The refusal a record from **another namespace incarnation** produces. Zero
    /// sysctl writes.
    ///
    /// Kept apart from [`Self::foreign_error`] because the operator's next step is
    /// different: a sibling slice in this namespace is stopped, whereas a record
    /// naming another namespace incarnation means this slice is pointed at a file
    /// that can never describe its own resource — the shared-`/run`, explicit
    /// `lan.forwarding-state-path`, post-reboot, or (B8) reused-inode case.
    ///
    /// The message names all three dimensions of the recorded identity and all three
    /// of this gateway's, because "another namespace" is unactionable on its own: the
    /// inode can be identical in both and only the cookie tells them apart.
    fn foreign_namespace_error(&self, state: &DecodedState) -> Error {
        Error::new(
            "lan_forwarding",
            format!(
                "{FOREIGN_NAMESPACE}: {} was written in network namespace incarnation \
                 {} by lease {} (baseline {}), but this gateway is in {}; one record \
                 describes one namespace incarnation's pre-state, so this slice writes no \
                 sysctl and restores nothing: point lan.forwarding_state_path at this \
                 namespace's own record (the default is per-incarnation) or let the next \
                 start record a fresh value",
                self.state_path.display(),
                state.netns,
                state.owner,
                state.baseline,
                self.netns
            ),
        )
        .with_kind(FOREIGN_NAMESPACE)
    }

    /// Records `observed` as the namespace baseline **once**, before any write.
    ///
    /// Returns the value a rollback or `remove` must restore, plus whether this call
    /// created the record. A pre-existing record of *this* slice always wins: a
    /// retry, a takeover by a new process after a crash, or a second `apply` after a
    /// failed readback each observe whatever the sysctl happens to hold now — after
    /// a first attempt wrote `1`, that observation is `1`, and recording it would
    /// destroy the true pre-state permanently.
    pub fn reserve_baseline(&self, observed: &str) -> Result<ForwardingGrant, Error> {
        // Ownership is decided before the record is touched. A **live** foreign
        // record (another slice of this namespace) is a refusal with zero side
        // effects. A record this build cannot prove it may act on -- another
        // namespace incarnation, an earlier build's name, the pre-global file, or
        // an unreadable one -- is not a refusal: it is never adopted, rewritten or
        // deleted, so the grant is marked `unprovable` and no sysctl write follows.
        let _guard = self.serializer.acquire()?;
        match self.observe() {
            Observation::Ours(state) => {
                return Ok(ForwardingGrant {
                    before: state.baseline,
                    record_created: false,
                    unprovable: false,
                });
            }
            Observation::Foreign(state) => return Err(self.foreign_error(&state)),
            Observation::ForeignNamespace(_)
            | Observation::Legacy(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => {
                return Ok(ForwardingGrant {
                    before: observed.to_owned(),
                    record_created: false,
                    unprovable: true,
                });
            }
            Observation::Absent => {}
        }
        let value = forwarding_value(observed).ok_or_else(|| {
            state_error(
                &self.state_path,
                format!("ip_forward read {observed:?}, which is not 0 or 1"),
            )
        })?;
        // `applied: false` — the record exists, the sysctl has not been written by
        // this epoch yet. A rollback deletes the record in that case (nothing was
        // written), and a crash right here leaves the sysctl holding the value the
        // record names, which the next start then re-observes rather than guesses.
        self.store
            .save(&ForwardingState::claimed(&self.netns, &self.owner, value))?;
        Ok(ForwardingGrant {
            before: value.to_owned(),
            record_created: true,
            unprovable: false,
        })
    }

    /// Writes `1`, marks the record applied, and confirms the readback.
    ///
    /// The record says `applied = true` **before** the write, because the record
    /// exists to say "this value must be restored": over-claiming at worst restores
    /// a value that is already current, while under-claiming leaves an enabled
    /// sysctl with no evidence of what it was. The unwinding paths that never write
    /// the sysctl delete the record instead (`clear_record`).
    pub fn write_enabled(&self) -> Result<(), Error> {
        let _guard = self.serializer.acquire()?;
        match self.observe() {
            Observation::Ours(state) => {
                self.store.save(&ForwardingState {
                    schema_version: Some(SCHEMA_VERSION),
                    netns_id: Some(self.netns.netns_id().to_owned()),
                    boot_id: Some(self.netns.boot_id().to_owned()),
                    netns_cookie: Some(self.netns.cookie().to_owned()),
                    owner: Some(self.owner.clone()),
                    baseline: Some(state.baseline),
                    applied: Some(true),
                })?;
            }
            Observation::Foreign(state) => return Err(self.foreign_error(&state)),
            // An unprovable record is left exactly as found: no sysctl write, no
            // record rewrite. The caller's status reports it as `restore_pending`.
            Observation::ForeignNamespace(_)
            | Observation::Legacy(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => return Ok(()),
            // No record and no reservation: writing the sysctl here would be a claim
            // without a pre-state, which is the bug the reserve step exists to stop.
            Observation::Absent => {
                return Err(state_error(
                    &self.state_path,
                    String::from("no recorded baseline; refusing to write ip_forward"),
                ));
            }
        }
        self.sysctl.write("1")?;
        let forwarding = self.sysctl.read()?;
        if forwarding != "1" {
            return Err(Error::new(
                "lan_forwarding",
                format!("readback: ip_forward is {forwarding} after enabling"),
            )
            .with_kind("forwarding_readback"));
        }
        Ok(())
    }

    /// Reserves the baseline (if not already recorded) and enables forwarding.
    pub fn enable(&self, observed: &str) -> Result<ForwardingGrant, Error> {
        let grant = self.reserve_baseline(observed)?;
        self.write_enabled()?;
        Ok(grant)
    }

    /// Writes `value` back and confirms the readback.
    pub fn restore(&self, value: &str) -> Result<(), Error> {
        self.sysctl.write(value)?;
        let forwarding = self.sysctl.read()?;
        if forwarding != value {
            return Err(Error::new(
                "lan_forwarding",
                format!("readback: ip_forward is {forwarding} after restore (expected {value})"),
            )
            .with_kind("forwarding_readback"));
        }
        Ok(())
    }

    /// Drops a record this call created when the sysctl provably still holds the
    /// pre-state: the record exists to undo a write, and there was no write.
    ///
    /// A read failure keeps the record — "cannot prove nothing changed" is not
    /// "nothing changed" — and a foreign/legacy record is never touched.
    pub fn discard_unwritten(&self, observed: &str) -> bool {
        match self.observe() {
            Observation::Ours(_) => {}
            _ => return false,
        }
        match self.sysctl.read() {
            Ok(current) if current == observed => self.end_record().is_ok(),
            _ => false,
        }
    }

    /// Ends ownership: restores the recorded baseline and deletes the record.
    ///
    /// A slice with no record is not ours to rewrite: this returns `Ok(())` without
    /// a sysctl write, so a `remove` on a gateway that never applied anything stays
    /// a pure observation. A record owned by another slice is left where it is —
    /// but it is **not** silently ignored either: the caller learns it is foreign,
    /// because a `stop` that says "clean" over a namespace whose forwarding another
    /// slice owns is a different claim than one over a namespace with no claim.
    ///
    /// A restore that cannot be confirmed is a named failure and **keeps** the
    /// record: the debt is still owed, and the next attempt must find what to write
    /// back.
    ///
    /// An unprovable record is a no-op: this slice never restored it, never
    /// adopted its value and must not delete the evidence. The caller's status
    /// reports it as `restore_pending` with its path, so a clean `stop` does not
    /// overwrite the fact that the file is still there.
    pub fn release(&self) -> Result<(), Error> {
        let _guard = self.serializer.acquire()?;
        match self.observe() {
            Observation::Absent => Ok(()),
            Observation::Foreign(_) => Ok(()),
            // Unprovable records are not this slice's to restore or delete. No
            // sysctl write and no file mutation: the status reports the record's
            // path and `restore_pending` instead.
            Observation::ForeignNamespace(_)
            | Observation::Legacy(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => Ok(()),
            Observation::Ours(state) => {
                if state.applied {
                    self.restore(&state.baseline)?;
                }
                self.store.clear()
            }
        }
    }

    /// Writes the recorded baseline back, but only when this slice owns the record.
    ///
    /// The ownership check belongs here rather than in each caller: restoring a
    /// value the record does not name is the whole defect this module exists to
    /// prevent, and a caller that forgot the check would write another slice's
    /// pre-state over a live one.
    pub fn restore_owned(&self, value: &str) -> Result<(), Error> {
        match self.observe() {
            Observation::Ours(_) => self.restore(value),
            Observation::Absent => Err(state_error(
                &self.state_path,
                String::from("no record; this slice owns no forwarding to restore"),
            )),
            Observation::Foreign(state) => Err(self.foreign_error(&state)),
            // Restoring an unprovable record would be the adoption this build
            // refuses: the value it names was observed on a resource this slice
            // cannot prove is its own. Nothing is written; the status reports the
            // record as `restore_pending` with its path.
            Observation::ForeignNamespace(_)
            | Observation::Legacy(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => Ok(()),
        }
    }

    /// Deletes this slice's record without touching the sysctl.
    ///
    /// Only a record this slice owns is deleted: a foreign one is another slice's
    /// evidence, and deleting it would let whoever writes next claim a pre-state
    /// nobody observed.
    pub fn end_record(&self) -> Result<(), Error> {
        let _guard = self.serializer.acquire()?;
        match self.observe() {
            Observation::Ours(_) => self.store.clear(),
            Observation::Foreign(_) => Ok(()),
            // A record this build cannot prove it may act on is not deleted: it is
            // the only evidence of the pre-state it observed (another namespace's,
            // another build's, or one that cannot be read at all). It is left
            // byte-for-byte as found and reported as `restore_pending`.
            Observation::ForeignNamespace(_)
            | Observation::Legacy(_)
            | Observation::Unreadable(_)
            | Observation::Superseded(_) => Ok(()),
            Observation::Absent => Ok(()),
        }
    }
}

fn state_error(path: &Path, detail: String) -> Error {
    state_error_kind(path, "forwarding_state", detail)
}

/// [`state_error`] carrying `kind`: a refusal whose *classification* is a named row
/// of [`crate::lan::refusal::RECORD_REFUSALS`] keeps that word on the wire, because
/// the kind is what selects the HTTP status, the operator action and the note.
///
/// The stage stays `lan_forwarding_state` for all of them: it names the layer that
/// refused, which is a different question from which repair ends it.
fn state_error_kind(path: &Path, kind: &'static str, detail: String) -> Error {
    Error::new(
        "lan_forwarding_state",
        format!("{}: {detail}", path.display()),
    )
    .with_kind(kind)
}
