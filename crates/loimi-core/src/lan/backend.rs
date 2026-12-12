//! Backend-neutral NAT ownership.
//!
//! The LAN slice forwards packets and — optionally — rewrites their addresses.
//! Those are two different capabilities, and this module is the seam that keeps
//! the second one from being hard-wired to netfilter:
//!
//! * [`NatBackend`] is the only interface the lifecycle has for address
//!   rewriting. `LanDependencies.nat` is an `Arc<dyn NatBackend>`, so the
//!   service cannot name `nft`, a table or a chain.
//! * [`NatBackendKind::None`] is the **default** and the only backend a default
//!   build contains. It owns `net.ipv4.ip_forward` ([`crate::lan::forwarding`])
//!   and rewrites nothing: a gateway that must forward without NAT is a real
//!   configuration (`[lan].masquerade = false`), not a degraded one.
//! * [`NatBackendKind::Netfilter`] exists only when the `nat-netfilter` Cargo
//!   feature is enabled. It is an **escape hatch and a test reference**, never a
//!   production default: the datapath comparison
//!   (`docs/research/v0.3.1-datapath-architecture-comparison.md`) shows two NAT
//!   implementations on one path are two NATs in series, and a default profile
//!   must run on a machine with neither `nft` nor a netfilter module set.
//! * eBPF is reserved for v0.3.1 and is deliberately **not** a variant here yet:
//!   a config value that names it is refused with a message that says so, instead
//!   of parsing into a backend that does not exist.
//!
//! Three availability answers stay distinct because the operator action differs:
//! [`NatAvailability::Available`] (works), [`NatAvailability::Unavailable`] (the
//! host or the plan cannot run it — a fact the operator can act on) and
//! [`NatAvailability::NotCompiled`] (this binary does not contain it — a
//! packaging decision). Folding `NotCompiled` into `Unavailable` would tell an
//! operator to install a kernel module for a backend the binary never had.
//!
//! # What a backend may not do
//!
//! 1. **Report an unreadable resource as absent.** A failed read is `需恢复`,
//!    never `已停用`; [`NatStatus::owned`] is only `true` when the backend can
//!    prove the resource is its own.
//! 2. **Claim a resource it did not create.** Ownership is proved by identity
//!    (the nftables table's owner comment, which names the subnet *and* the lease
//!    file), not by a matching name or by a matching subnet.
//! 3. **Mutate from `status`.** `status` observes and `availability` probes
//!    without side effects. Only `apply`/`remove` write.
//! 4. **Guess.** A missing capability is a named refusal
//!    ([`NAT_UNAVAILABLE`]), never a silent switch to another backend.

use crate::{
    Error,
    lan::{
        forwarding::{
            ForwardingOwnership, ForwardingStateStore, ForwardingSysctl,
            Observation as ForwardingObservation,
        },
        plan::LanPlan,
        source_validation::{RpFilterSysctl, SourceValidation},
    },
};
use serde::Serialize;
use std::sync::Arc;

/// Which datapath rewrites addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NatBackendKind {
    /// No address rewriting. Owns `net.ipv4.ip_forward` only. The default.
    None,
    /// `nftables` masquerade through the `ip loimi` table. Escape hatch and test
    /// reference, compiled only with the `nat-netfilter` feature.
    Netfilter,
}

impl NatBackendKind {
    /// The stable wire name: what `[lan].nat_backend` accepts and what the API
    /// reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Netfilter => "netfilter",
        }
    }

    /// Parses a configured backend name.
    ///
    /// `"ebpf"` is recognized and refused **by name**: it is the v0.3.1
    /// production backend and does not exist in this build. Accepting the string
    /// and silently falling back would be the "guess" this module forbids, and
    /// refusing it as an unknown word would hide that it is planned.
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "none" => Ok(Self::None),
            "netfilter" => Ok(Self::Netfilter),
            "ebpf" => Err(Error::new(
                "config_lan",
                "lan.nat_backend = \"ebpf\" is the v0.3.1 datapath and is not implemented in this \
                 build; use \"none\" (forward only) or \"netfilter\" (escape hatch)",
            )
            .with_kind("nat_backend_unimplemented")),
            other => Err(Error::new(
                "config_lan",
                format!(
                    "lan.nat_backend {other:?} is not a backend this build knows; expected \"none\" \
                     or \"netfilter\""
                ),
            )
            .with_kind("invalid_lan_config")),
        }
    }
}

/// Every backend compiled into this binary, in report order.
///
/// `available_backends` on the wire is this list: a fact about the build, not a
/// guess about the host. It always contains [`NatBackendKind::None`].
pub fn compiled_backends() -> Vec<NatBackendKind> {
    #[cfg(feature = "nat-netfilter")]
    {
        vec![NatBackendKind::None, NatBackendKind::Netfilter]
    }
    #[cfg(not(feature = "nat-netfilter"))]
    {
        vec![NatBackendKind::None]
    }
}

/// The report-order wire names of [`compiled_backends`].
pub fn compiled_backend_names() -> Vec<&'static str> {
    compiled_backends()
        .into_iter()
        .map(NatBackendKind::as_str)
        .collect()
}

/// True when this build can construct `kind`.
pub fn is_compiled(kind: NatBackendKind) -> bool {
    match kind {
        NatBackendKind::None => true,
        NatBackendKind::Netfilter => cfg!(feature = "nat-netfilter"),
    }
}

/// Whether a backend can act on this host and this plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NatAvailability {
    /// The backend can own the configured requirements.
    Available,
    /// The host or this plan cannot run it: a fact the operator can act on.
    Unavailable { why: &'static str },
    /// This binary does not contain it: a packaging decision.
    NotCompiled,
}

impl NatAvailability {
    pub fn is_available(self) -> bool {
        matches!(self, Self::Available)
    }

    /// The reason word for a refusal, so a caller never invents one.
    pub fn why(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable { why } => why,
            Self::NotCompiled => "not_compiled",
        }
    }
}

/// Operator-visible NAT state, using the closed L1 vocabulary.
///
/// `table`/`chain`/`rule`/`nft_available` are **netfilter words**: they stay in
/// the shape for the escape hatch, and a backend that owns no nftables object
/// reports an empty table/chain with `nft_available = false` rather than a
/// plausible-looking lie. [`NatStatus::backend`] says which backend produced the
/// observation, so a reader branches on that instead of on an empty string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NatStatus {
    /// The backend that produced this observation ([`NatBackendKind::as_str`]).
    pub backend: &'static str,
    /// Every backend this binary contains, in report order.
    pub available_backends: Vec<&'static str>,
    /// `运行中`, `已停用` or `需恢复`.
    pub state: &'static str,
    pub reason: String,
    /// True only when the backend can prove the exclusive resource is its own.
    pub owned: bool,
    /// Observation of `net.ipv4.ip_forward`, or `None` when unreadable.
    pub forwarding: Option<String>,
    /// Netfilter escape hatch only; empty for every other backend.
    pub table: &'static str,
    pub chain: &'static str,
    pub rule: Option<String>,
    pub nft_available: bool,
    /// The lease digest named by the namespace's forwarding record, or `None` when
    /// there is no record (or it cannot be read).
    ///
    /// This is the *owner* of `net.ipv4.ip_forward`, which `forwarding == "1"`
    /// deliberately does not report: the sysctl is one value for the whole
    /// namespace and any tool may have set it. A reader that sees another slice's
    /// digest here is looking at a namespace this slice does not own.
    pub forwarding_owner: Option<String>,
    /// Source-address validation for forwarded traffic: the audit's `P0-A`.
    ///
    /// This is a fact about **this observation**, not about configuration:
    /// `source_validation` names the configured policy (`rp_filter` or `off`),
    /// `source_validation_interfaces` the interfaces the slice's epoch made
    /// strict, `source_validation_strict` whether every one of them is
    /// **effectively** strict right now (the kernel's value is
    /// `max(conf.<if>, conf.all)`, so a per-interface `1` under a namespace-wide
    /// `2` is not strict), and `source_validation_reason` the word that says which
    /// state produced it. A reader must branch on `source_validation_strict`, never
    /// on the configured policy: "asked for" is not "in place".
    pub source_validation: &'static str,
    pub source_validation_interfaces: Vec<String>,
    pub source_validation_strict: bool,
    pub source_validation_reason: String,
}

impl NatStatus {
    /// A status for a backend that owns no nftables object.
    pub fn without_table(
        backend: NatBackendKind,
        state: &'static str,
        reason: String,
        owned: bool,
        forwarding: Option<String>,
    ) -> Self {
        Self {
            backend: backend.as_str(),
            available_backends: compiled_backend_names(),
            state,
            reason,
            owned,
            forwarding,
            table: "",
            chain: "",
            rule: None,
            nft_available: false,
            forwarding_owner: None,
            source_validation: crate::lan::source_validation::OFF,
            source_validation_interfaces: Vec::new(),
            source_validation_strict: false,
            source_validation_reason: String::new(),
        }
    }
}

/// The only interface the LAN lifecycle has for address rewriting.
///
/// Implementations are shared behind `Arc<dyn NatBackend>`, so every method takes
/// `&self`: a backend owns its synchronization, and the lifecycle never holds a
/// `&mut` across a seam call.
pub trait NatBackend: Send + Sync {
    /// Which backend this is. Never derived from configuration: the value is a
    /// property of the implementation.
    fn kind(&self) -> NatBackendKind;

    /// Zero-side-effect probe of whether this backend can act here and now.
    ///
    /// `start` consults it once and refuses with [`NAT_UNAVAILABLE`] rather than
    /// discovering the same fact as a mid-transaction failure. `status` reports
    /// the current observation instead of re-probing.
    fn availability(&self) -> NatAvailability;

    /// Observes without mutating: safe from `status` and from probes.
    fn status(&self) -> NatStatus;

    /// Takes ownership: enables forwarding, rewrites addresses if this backend
    /// does, and reads the result back.
    fn apply(&self) -> Result<NatStatus, Error>;

    /// Ends ownership: unwinds what `apply` took and restores the persisted
    /// forwarding baseline.
    fn remove(&self) -> Result<NatStatus, Error>;

    /// True when a durable `ip_forward` baseline is still owed a restore.
    ///
    /// Independent of [`NatStatus::owned`]: the datapath may be gone while the
    /// sysctl this gateway enabled is still on.
    fn forwarding_restore_pending(&self) -> bool;

    /// A **capability** refusal this backend would meet on this host, read-only, or
    /// `None`.
    ///
    /// Not a probe of whether `apply` will succeed: it answers "may this slice
    /// start at all here", for the refusals that are facts about the plan and the
    /// namespace rather than failures of a running slice. [`LanService::start`]
    /// consults it while the phase is still `Stopped`, so a plan that cannot be
    /// honoured leaves the slice `已停用` with a named reason instead of creating
    /// `ip_forward` and its record and then unwinding into `需恢复`.
    ///
    /// A backend performs no writes and opens no record here. The default answers
    /// `None`: a built-in backend with no capability conditions has nothing to
    /// say, and a backend that must read `/proc` says so by overriding this.
    ///
    /// [`LanService::start`]: crate::lan::service::LanService::start
    fn capability_refusal(&self) -> Option<Error> {
        None
    }

    /// True when this namespace's reverse-path (`rp_filter`) record still owes a
    /// restore.
    ///
    /// A **separate** question from [`NatBackend::forwarding_restore_pending`],
    /// not a second spelling of it: the two halves can be owed apart (a gateway
    /// that put `ip_forward` back but died before restoring `rp_filter`, or the
    /// other way round), and reporting one as the other names the wrong sysctl to
    /// the operator. A backend that never writes `rp_filter` answers `false`.
    fn source_validation_restore_pending(&self) -> bool {
        false
    }
}

/// The name of the refusal a capability gap produces.
pub const NAT_UNAVAILABLE: &str = "nat_unavailable";

/// The backend a plan asks for, or a named refusal.
///
/// This is the single place a backend is constructed, so "no silent fallback"
/// is enforced by construction rather than by every caller remembering it:
///
/// * `none` — [`NoneNatBackend`], always present;
/// * `netfilter` — the escape hatch, only when `--features nat-netfilter`
///   compiled it. A production build that names it gets
///   `nat_backend_not_compiled`, which says the *binary* lacks it; reporting a
///   host capability would send an operator looking for a missing kernel module
///   in a binary that never had the code.
///
/// Configuration is validated before this runs (`LanConfig::validate`), so a
/// failure here is a bug in that ordering rather than a hostile config — it is
/// still named instead of panicking.
pub fn backend_for(plan: &LanPlan) -> Result<Arc<dyn NatBackend>, Error> {
    match plan.nat_backend() {
        NatBackendKind::None => Ok(Arc::new(NoneNatBackend::new(plan))),
        #[cfg(feature = "nat-netfilter")]
        NatBackendKind::Netfilter => Ok(Arc::new(crate::lan::nat::NatController::new(
            plan,
            Arc::new(crate::lan::nat::SystemCommandRunner),
        ))),
        #[cfg(not(feature = "nat-netfilter"))]
        NatBackendKind::Netfilter => Err(Error::new(
            "config_lan",
            "lan.nat_backend = \"netfilter\" is not compiled into this build; rebuild with \
             --features nat-netfilter or use lan.nat_backend = \"none\"",
        )
        .with_kind("nat_backend_not_compiled")),
    }
}

/// The default backend: forwards, rewrites nothing.
///
/// It is a real backend, not a stub. A gateway with `masquerade = false` is a
/// supported configuration — an upstream router does the NAT, or the LAN is
/// routed — and it must still own `ip_forward` and its durable baseline, or a
/// stopped gateway would silently keep forwarding.
pub struct NoneNatBackend {
    plan: LanPlan,
    forwarding: ForwardingOwnership,
    /// This namespace's reverse-path (§ `rp_filter`) ownership for this slice.
    ///
    /// It is composed here rather than inside `forwarding` because it describes a
    /// different resource, but it is applied **after** the forwarding record is
    /// granted: "may this gateway forward" and "may it tighten reverse-path
    /// filtering" are one decision about one namespace, not two.
    source_validation: SourceValidation,
    /// Whether **this backend instance** applied.
    ///
    /// The sysctl alone never proves ownership: it is machine-global state any
    /// tool may have set, and a probe or a fresh process must not read `1` as
    /// "this gateway is running". The flag is per instance on purpose — a new
    /// process inherits the sysctl but not the claim, which is exactly the
    /// distinction [`crate::lan::lock`] and the durable baseline exist for.
    applied: std::sync::atomic::AtomicBool,
}

impl NoneNatBackend {
    /// Production wiring for `plan`.
    pub fn new(plan: &LanPlan) -> Self {
        Self {
            plan: plan.clone(),
            forwarding: ForwardingOwnership::system(plan),
            source_validation: SourceValidation::system(plan),
            applied: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Test wiring: a sysctl seam, so `ip_forward` can be a temp file.
    ///
    /// The namespace record comes from the plan (`lan.forwarding_state_path`), so a
    /// test that overrides only the sysctl still shares one record per fixture plan
    /// — exactly the topology production has, where the record is namespace-global
    /// and the sysctl is too.
    pub fn with_sysctl(plan: &LanPlan, sysctl: Arc<dyn ForwardingSysctl>) -> Self {
        Self {
            plan: plan.clone(),
            forwarding: ForwardingOwnership::with_store(
                plan.lease_path(),
                plan.forwarding_state_path(),
                plan.netns().clone(),
                sysctl,
            ),
            // The real `/proc` by default: a test that replaces only the
            // `ip_forward` seam must not silently write the host's `rp_filter`,
            // so a fixture turns the policy on *and* supplies `with_source_sysctl`.
            source_validation: SourceValidation::system(plan),
            applied: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Both sysctl halves replaced, for a test that exercises source validation.
    ///
    /// Source validation is a **second** kernel resource under the same
    /// namespace, so it needs its own seam: a test that replaced only
    /// `ip_forward` while the policy is on would reach the host's `rp_filter`.
    pub fn with_source_sysctl(
        plan: &LanPlan,
        sysctl: Arc<dyn ForwardingSysctl>,
        source: Arc<dyn RpFilterSysctl>,
    ) -> Self {
        Self {
            source_validation: SourceValidation::with_sysctl(plan, source),
            ..Self::with_sysctl(plan, sysctl)
        }
    }

    /// Explicit seams for both halves the record touches: the sysctl and the store.
    pub fn with_parts(
        plan: &LanPlan,
        sysctl: Arc<dyn ForwardingSysctl>,
        store: Arc<dyn ForwardingStateStore>,
    ) -> Self {
        Self {
            plan: plan.clone(),
            forwarding: ForwardingOwnership::with_parts(
                plan.lease_path(),
                plan.forwarding_state_path(),
                plan.netns().clone(),
                sysctl,
                store,
                Arc::new(crate::lan::forwarding::FileSerializer::new(
                    plan.forwarding_state_path(),
                )),
            ),
            source_validation: SourceValidation::system(plan),
            applied: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The namespace's forwarding ownership record (not a per-slice file).
    pub fn baseline_path(&self) -> std::path::PathBuf {
        self.forwarding.state_path()
    }

    /// The persisted baseline, or `None` when this slice never wrote forwarding.
    pub fn baseline(&self) -> Result<Option<String>, Error> {
        self.forwarding.baseline()
    }

    /// Fills the four source-validation fields from a **live** observation.
    ///
    /// Every `status` branch goes through this, including the ones that return
    /// early because forwarding itself is unreadable: the reverse-path half is a
    /// separate resource, so "cannot read `ip_forward`" says nothing about whether
    /// this namespace is strict — and an empty reason field would be exactly the
    /// silent shape this codebase forbids. A `需恢复` on the forwarding half
    /// therefore still carries the reverse-path verdict, named as its own word.
    fn with_source_observation(&self, status: NatStatus) -> NatStatus {
        let source = self.source_validation.status();
        NatStatus {
            source_validation: source.policy,
            source_validation_interfaces: source.interfaces,
            source_validation_strict: source.strict,
            source_validation_reason: source.reason,
            ..status
        }
    }

    /// The refusal a masquerade plan meets here: named, and with the two ways
    /// out spelled out. `已停用` is the state word because a missing capability is
    /// not a damaged slice (design §8.1, `nat_unavailable`).
    fn masquerade_refusal(&self) -> Error {
        Error::new(
            "lan_start",
            format!(
                "lan.masquerade = true needs a NAT backend, but the configured backend is {:?}: set \
                 lan.masquerade = false to forward without NAT, or build with --features \
                 nat-netfilter and set lan.nat_backend = \"netfilter\" (escape hatch, not the \
                 production path)",
                self.plan.nat_backend().as_str()
            ),
        )
        .with_kind(NAT_UNAVAILABLE)
    }

    /// Drops a baseline this `apply` created when the sysctl provably still holds
    /// the pre-state: the record exists to undo a write, and there was no write.
    ///
    /// A read failure keeps the record — "cannot prove nothing changed" is not
    /// "nothing changed".
    fn discard_baseline_if_unchanged(&self, observed: &str) -> bool {
        self.forwarding.discard_unwritten(observed)
    }
}

impl NatBackend for NoneNatBackend {
    fn kind(&self) -> NatBackendKind {
        NatBackendKind::None
    }

    /// The reverse-path capability refusals, read-only.
    ///
    /// `masquerade = true` is already `Unavailable` through `availability`, which
    /// `start` consults first; this adds the two refusals only a `/proc` read can
    /// see. It stays out of `availability` on purpose: `availability` is called by
    /// tests that deliberately never open the `rp_filter` seam, and a probe that
    /// read `/proc` behind their back would make their verdict depend on the host.
    fn capability_refusal(&self) -> Option<Error> {
        if self.plan.masquerade() {
            return None;
        }
        self.source_validation.preflight()
    }

    /// `Unavailable` when the plan asks for masquerade, because no rewriting
    /// exists here; `Available` otherwise. Both answers are plan-level facts and
    /// touch nothing.
    fn availability(&self) -> NatAvailability {
        if self.plan.masquerade() {
            NatAvailability::Unavailable {
                why: "nat_masquerade_requires_a_compiled_backend",
            }
        } else {
            NatAvailability::Available
        }
    }

    fn status(&self) -> NatStatus {
        let forwarding = match self.forwarding.read() {
            Ok(value) => Some(value),
            // A read failure is not "stopped": this backend cannot tell whether
            // forwarding it enabled is still on, and `已停用` would invite a
            // second start on top of it.
            Err(error) => {
                return self.with_source_observation(NatStatus::without_table(
                    NatBackendKind::None,
                    "需恢复",
                    format!(
                        "forwarding_unreadable: {}: {}",
                        error.kind().unwrap_or("forwarding_readback"),
                        error.message()
                    ),
                    false,
                    None,
                ));
            }
        };
        if self.plan.masquerade() {
            // Named, and `已停用`: a capability gap is not a damaged slice.
            return self.with_source_observation(NatStatus::without_table(
                NatBackendKind::None,
                "已停用",
                format!(
                    "{NAT_UNAVAILABLE}: backend=\"none\" cannot masquerade; set lan.masquerade = \
                     false or install a NAT backend"
                ),
                false,
                forwarding,
            ));
        }
        // The word answers "is the resource this backend took still in place",
        // and only this instance can answer it: the sysctl is machine-global, so
        // a `1` on a fresh process may be another tool's. `owned` stays false in
        // every branch — forwarding is shared and proves nothing about who set it.
        let applied = self.applied.load(std::sync::atomic::Ordering::SeqCst);
        let enabled = forwarding.as_deref() == Some("1");
        // The namespace record answers the one question the sysctl cannot: *who*
        // owns forwarding here. A foreign record outranks the four words below
        // because none of them is about ownership: reading `1` and reporting
        // "enabled elsewhere" over a record that names another slice would hide the
        // collision the record exists to expose, and a record this build cannot read
        // is a debt that must not collapse into 已停用.
        let record = self.forwarding.observe();
        let forwarding_owner = match &record {
            ForwardingObservation::Ours(state) | ForwardingObservation::Foreign(state) => {
                Some(state.owner.clone())
            }
            _ => None,
        };
        let (state, reason) = match &record {
            ForwardingObservation::Foreign(state) => (
                "需恢复",
                format!(
                    "forwarding_foreign: {} is owned by lease {} (baseline {})",
                    self.forwarding.state_path().display(),
                    state.owner,
                    state.baseline
                ),
            ),
            ForwardingObservation::Legacy(path) => (
                "需恢复",
                format!(
                    "forwarding_legacy_baseline: {} is a pre-global per-slice record this build refuses to adopt",
                    path.display()
                ),
            ),
            // An earlier build's default record (B7's `forwarding-<inode>.toml`, or the
            // pre-B7 shared file) is the observation this backend used to miss
            // entirely: the derived name carries the cookie, so the old file was never
            // opened and the sysctl read as somebody else's. It is a debt now, named
            // with its own kind and with the value it carries, because that value is
            // the only evidence of the pre-state the older build observed.
            ForwardingObservation::Superseded(record) => (
                "需恢复",
                format!(
                    "{}: {} is an earlier build's default record ({}); it carries {:?} and \
                     names no namespace incarnation this build can place, so it is refused \
                     rather than adopted — read it, put net.ipv4.ip_forward back to the value \
                     it names if that is what this namespace should hold, delete it, and start \
                     again (this build writes {})",
                    crate::lan::forwarding::MISSING_NAMESPACE,
                    record.path.display(),
                    record.form.as_str(),
                    record.carried,
                    self.forwarding.state_path().display()
                ),
            ),
            ForwardingObservation::Unreadable(error) => (
                "需恢复",
                format!(
                    "forwarding_state_unreadable: {}: {}",
                    error.kind().unwrap_or("forwarding_state"),
                    error.message()
                ),
            ),
            // The record is a real, readable record -- of another network
            // namespace. It cannot describe this namespace's `ip_forward`, so this
            // slice owns no forwarding here and owes no restore; but the *reason*
            // must say that, because the operator's next step is to fix
            // `lan.forwarding_state_path` (or delete a stale file), and the four
            // words below would report a clean stopped slice over a record that
            // points somewhere else entirely.
            ForwardingObservation::ForeignNamespace(state) => (
                "需恢复",
                format!(
                    "{}: {} was written in network namespace {} by lease {} (baseline {}), \
                     so it cannot describe this namespace's forwarding",
                    crate::lan::forwarding::FOREIGN_NAMESPACE,
                    self.forwarding.state_path().display(),
                    state.netns,
                    state.owner,
                    state.baseline
                ),
            ),
            _ => {
                let (state, reason) = match (applied, enabled) {
                    (true, true) => ("运行中", "nat_forwarding_owned"),
                    // Drift: this backend enabled it and it is off now, which no
                    // successful `apply` may leave behind.
                    (true, false) => ("需恢复", "nat_forwarding_drift"),
                    // Not ours: the value may be another tool's, and the service
                    // layer decides what a stopped slice's word means.
                    (false, true) => ("已停用", "nat_forwarding_enabled_elsewhere"),
                    (false, false) => ("已停用", "nat_forwarding_disabled"),
                };
                (state, reason.to_owned())
            }
        };
        self.with_source_observation(NatStatus {
            forwarding_owner,
            ..NatStatus::without_table(NatBackendKind::None, state, reason, false, forwarding)
        })
    }

    fn apply(&self) -> Result<NatStatus, Error> {
        if self.plan.masquerade() {
            return Err(self.masquerade_refusal());
        }
        // A capability refusal is decided **before the first write of any kind**:
        // no `ip_forward` write, no record, no `rp_filter` write. The readback of
        // `apply` already refused these two, but only after enabling forwarding and
        // recording its baseline, and a caller that is not the lifecycle (a test, a
        // future one-shot CLI) would then own a write it has to unwind. Deciding it
        // here makes "zero side effects" a property of the refusal itself rather
        // than of the caller's cleanup.
        if let Some(refusal) = self.capability_refusal() {
            return Err(refusal);
        }
        let observed = self.forwarding.read()?;
        // The claim is made only once the sysctl is confirmed at `1`.
        match self.forwarding.enable(&observed) {
            Ok(_grant) => {}
            Err(error) => {
                // A failed enable owns nothing. If the sysctl still holds the
                // pre-state, a baseline this call created is stale evidence of a
                // write that never happened; keeping it would make a later
                // `stop` report a debt nobody owes.
                self.discard_baseline_if_unchanged(&observed);
                return Err(error);
            }
        }
        // Forwarding is now owned, so this slice has the right to tighten the
        // namespace's reverse-path filtering. It is applied **after** that grant
        // on purpose: `rp_filter` is another namespace-global resource, and a
        // slice that may not enable forwarding has no business writing it.
        //
        // A failure here unwinds both halves. Restoring `ip_forward` while an
        // `rp_filter` write of ours might remain would leave the namespace
        // discarding traffic under a record nobody owns, so the reverse-path half
        // is released first and a failure to release it is named rather than
        // hidden under the first error.
        if let Err(error) = self.source_validation.apply() {
            let cleanup = self.forwarding.release();
            let reason = match cleanup {
                Ok(()) => error,
                Err(cleanup) => Error::new(
                    error.stage(),
                    format!(
                        "{}: {}; forwarding release after the source-validation failure also \
                         failed: {}",
                        error.kind().unwrap_or("source_validation"),
                        error.message(),
                        cleanup.message()
                    ),
                )
                .with_kind(error.kind().unwrap_or("source_validation")),
            };
            return Err(reason);
        }
        self.applied
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(self.status())
    }

    fn remove(&self) -> Result<NatStatus, Error> {
        // Idempotent: a slice that never applied anything has no baseline, so
        // this is a pure observation and never writes an assumed `0`.
        //
        // The reverse-path half goes first for the same reason it was applied
        // last: while this call is unwinding, the forwarding this slice enabled is
        // still on, so no packet is discarded by a filter whose record is already
        // gone.
        let source = self.source_validation.release();
        let forwarding = self.forwarding.release();
        self.applied
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // Both halves run before either is reported: the reverse-path release must
        // not be skipped because the forwarding one failed, and vice versa. The
        // failures then surface one at a time, never folded: a successful forwarding
        // release must not cover a namespace this gateway left strict.
        source?;
        forwarding?;
        Ok(self.status())
    }

    fn forwarding_restore_pending(&self) -> bool {
        self.forwarding.restore_pending()
    }

    fn source_validation_restore_pending(&self) -> bool {
        self.source_validation.restore_pending()
    }
}
