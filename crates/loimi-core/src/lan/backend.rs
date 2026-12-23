//! WAN gateways use ownct when masquerading is enabled.
//!
//! # What a backend may not do
//!
//! 1. **Report an unreadable resource as absent.** A failed read is `需恢复`,
//!    never `已停用`; [`NatStatus::owned`] is only `true` when the backend can
//!    prove the resource is its own. A record this build cannot prove it may act
//!    on is different from an unreadable *resource*: it is reported as
//!    `restore_pending` with its path (P0-5), never adopted, restored or deleted,
//!    and it does not by itself turn the observation into `需恢复`.
//! 2. **Claim a resource it did not create.** Ownership is proved by identity
//!    of the owning slice and namespace.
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
mod ebpf;

/// Whether a backend can act on this host and this plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NatAvailability {
    /// The backend can own the configured requirements.
    Available,
    /// The host or this plan cannot run it: a fact the operator can act on.
    Unavailable { why: &'static str },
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
        }
    }
}

/// Operator-visible NAT state, using the closed L1 vocabulary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NatStatus {
    /// `运行中`, `已停用` or `需恢复`.
    pub state: &'static str,
    pub reason: String,
    /// True only when the backend can prove the exclusive resource is its own.
    pub owned: bool,
    /// Observation of `net.ipv4.ip_forward`, or `None` when unreadable.
    pub forwarding: Option<String>,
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
    /// True when the forwarding record is one this build **cannot prove it may
    /// act on** — another namespace incarnation, an earlier build's name, the
    /// pre-global file, or one that cannot be read.
    ///
    /// The record is left exactly as found: not adopted, not rewritten, not
    /// deleted, not restored. This slice owns no baseline for it (a live foreign
    /// owner is a refusal, reported by `state = 需恢复` and `forwarding_foreign`,
    /// and an owned baseline is normal running state). The path is reported beside
    /// it so an operator can find the evidence.
    #[serde(default)]
    pub restore_pending: bool,
    #[serde(default)]
    pub restore_pending_path: Option<String>,
    /// The reverse-path half of the same question, kept separate for the same
    /// reason the two `restore_pending` trait methods are separate: they name
    /// different sysctls.
    #[serde(default)]
    pub source_validation_restore_pending: bool,
    #[serde(default)]
    pub source_validation_restore_pending_path: Option<String>,
}

impl NatStatus {
    pub fn without_table(
        state: &'static str,
        reason: String,
        owned: bool,
        forwarding: Option<String>,
    ) -> Self {
        Self {
            state,
            reason,
            owned,
            forwarding,
            forwarding_owner: None,
            source_validation: crate::lan::source_validation::OFF,
            source_validation_interfaces: Vec::new(),
            source_validation_strict: false,
            source_validation_reason: String::new(),
            restore_pending: false,
            restore_pending_path: None,
            source_validation_restore_pending: false,
            source_validation_restore_pending_path: None,
        }
    }
}

/// The only interface the LAN lifecycle has for address rewriting.
///
/// Implementations are shared behind `Arc<dyn NatController>`, so every method takes
/// `&self`: a backend owns its synchronization, and the lifecycle never holds a
/// `&mut` across a seam call.
pub trait NatController: Send + Sync {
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

    /// True when a durable `ip_forward` baseline is still pending a restore, or a
    /// record exists that this build cannot prove it may act on (P0-5).
    ///
    /// Independent of [`NatStatus::owned`]: the datapath may be gone while the
    /// sysctl this gateway enabled is still on. For cleanup debt and `需恢复`
    /// decisions use [`NatController::forwarding_owns_restore_debt`] instead: an
    /// unprovable record is reported, not owed.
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

    /// True when this namespace's reverse-path (`rp_filter`) record is pending a
    /// restore, or exists without being provable (P0-5).
    ///
    /// A **separate** question from [`NatController::forwarding_restore_pending`],
    /// not a second spelling of it: the two halves can be owed apart (a gateway
    /// that put `ip_forward` back but died before restoring `rp_filter`, or the
    /// other way round), and reporting one as the other names the wrong sysctl to
    /// the operator. A backend that never writes `rp_filter` answers `false`.
    /// Cleanup debt and `需恢复` decisions use
    /// [`NatController::source_validation_owns_restore_debt`].
    fn source_validation_restore_pending(&self) -> bool {
        false
    }

    /// True only when **this slice itself** owns a baseline it still owes a
    /// restore for.
    ///
    /// The lifecycle's `需恢复` decisions and cleanup debt stay on this narrower
    /// question: a record this build cannot prove it may act on is reported as
    /// `restore_pending` but is not a debt this slice can discharge, and a stop
    /// over it is a no-op. Backends that only have the combined pending question
    /// fall back to it.
    fn forwarding_owns_restore_debt(&self) -> bool {
        self.forwarding_restore_pending()
    }

    /// The reverse-path half of [`NatController::forwarding_owns_restore_debt`].
    fn source_validation_owns_restore_debt(&self) -> bool {
        self.source_validation_restore_pending()
    }
}

/// The name of the refusal a capability gap produces.
pub const NAT_UNAVAILABLE: &str = "nat_unavailable";

pub fn nat_controller(plan: &LanPlan) -> Result<Arc<dyn NatController>, Error> {
    let order = plan.tcx_order;
    nat_controller_with_order(plan, move || Ok(order))
}

pub fn nat_controller_with_order(
    plan: &LanPlan,
    order: impl Fn() -> Result<crate::config::TcxOrder, Error> + Send + Sync + 'static,
) -> Result<Arc<dyn NatController>, Error> {
    if plan.masquerade() {
        Ok(Arc::new(ebpf::Backend::new(plan, Box::new(order))?))
    } else {
        Ok(Arc::new(Forwarding::new(plan)))
    }
}

/// Forwarding without address translation is a
/// supported configuration — an upstream router does the NAT, or the LAN is
/// routed — and it must still own `ip_forward` and its durable baseline, or a
/// stopped gateway would silently keep forwarding.
pub struct Forwarding {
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

impl Forwarding {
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
    /// The namespace record comes from the plan (`lan.forwarding-state-path`), so a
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
        // Unprovable-record reports for both halves: a record left as found because
        // this build cannot prove it may act on it. The path names the evidence so
        // the operator can read it without guessing. A record this slice owns is
        // normal ownership (or a `需恢复` debt named by the service), and a live
        // foreign owner is a refusal, not a pending report.
        let forwarding_pending = self.forwarding.unprovable_pending();
        let source_pending = self.source_validation.unprovable_pending();
        NatStatus {
            source_validation: source.policy,
            source_validation_interfaces: source.interfaces,
            source_validation_strict: source.strict,
            source_validation_reason: source.reason,
            restore_pending: forwarding_pending.is_some(),
            restore_pending_path: forwarding_pending
                .as_ref()
                .map(|(path, _)| path.display().to_string()),
            source_validation_restore_pending: source_pending.is_some(),
            source_validation_restore_pending_path: source_pending
                .as_ref()
                .map(|(path, _)| path.display().to_string()),
            ..status
        }
    }

    fn masquerade_refusal(&self) -> Error {
        Error::new(
            "lan_start",
            "forwarding alone cannot masquerade: configure a WAN for ownct or set lan.masquerade #false",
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

impl NatController for Forwarding {
    /// The reverse-path capability refusal, read-only.
    ///
    /// `masquerade = true` is already `Unavailable` through `availability`, which
    /// `start` consults first; this adds the one refusal only a `/proc` read can
    /// see. An overriding `conf.all.rp_filter = 2` is tolerated by `apply` (no
    /// writes, `strict=false` with `source_validation_override`), so it is not a
    /// refusal here. The check stays out of `availability` on purpose:
    /// `availability` is called by tests that deliberately never open the
    /// `rp_filter` seam, and a probe that read `/proc` behind their back would make
    /// their verdict depend on the host.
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
                why: "forwarding_only_cannot_masquerade",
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
                "已停用",
                format!("{NAT_UNAVAILABLE}: {}", self.masquerade_refusal().message()),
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
            // Unprovable records (P0-5): another namespace incarnation, an earlier
            // build's default name, the pre-global file, or one that cannot be read.
            // They are never adopted, rewritten, deleted or restored, so they are not
            // a failure of this slice either: the status stays `已停用` and reports
            // the record as `restore_pending` (with its path, via the fields filled by
            // `with_source_observation`) plus the record's own kind word and
            // instruction sheet. The four words below stay for the sysctl values.
            ForwardingObservation::Legacy(_)
            | ForwardingObservation::Superseded(_)
            | ForwardingObservation::Unreadable(_)
            | ForwardingObservation::ForeignNamespace(_) => {
                let (kind, message) = match &record {
                    ForwardingObservation::Legacy(path) => (
                        crate::lan::forwarding::LEGACY_BASELINE,
                        format!(
                            "{} is a pre-global per-slice record this build refuses to adopt",
                            path.display()
                        ),
                    ),
                    ForwardingObservation::Superseded(record) => (
                        crate::lan::forwarding::MISSING_NAMESPACE,
                        format!(
                            "{} is an earlier build's default record ({}) this build cannot place \
                             in a namespace incarnation; it carries {:?} and is left as found \
                             (this build writes {})",
                            record.path.display(),
                            record.form.as_str(),
                            record.carried,
                            self.forwarding.state_path().display()
                        ),
                    ),
                    ForwardingObservation::Unreadable(error) => (
                        error.kind().unwrap_or("forwarding_state"),
                        format!(
                            "{}: {}",
                            self.forwarding.state_path().display(),
                            error.message()
                        ),
                    ),
                    ForwardingObservation::ForeignNamespace(state) => (
                        crate::lan::forwarding::FOREIGN_NAMESPACE,
                        format!(
                            "{} was written in network namespace incarnation {} by lease {} \
                             (baseline {}), so it cannot describe this namespace's forwarding",
                            self.forwarding.state_path().display(),
                            state.netns,
                            state.owner,
                            state.baseline
                        ),
                    ),
                    _ => unreachable!("only unprovable records reach this arm"),
                };
                (
                    "已停用",
                    format!("nat_forwarding_pending: {kind}: {message}"),
                )
            }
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
            ..NatStatus::without_table(state, reason, false, forwarding)
        })
    }

    fn apply(&self) -> Result<NatStatus, Error> {
        if self.plan.masquerade() {
            return Err(self.masquerade_refusal());
        }
        // A capability refusal is decided **before the first write of any kind**:
        // no `ip_forward` write, no record, no `rp_filter` write. The readback of
        // `apply` already refused it, but only after enabling forwarding and
        // recording its baseline, and a caller that is not the lifecycle (a test, a
        // future one-shot CLI) would then own a write it has to unwind. Deciding it
        // here makes "zero side effects" a property of the refusal itself rather
        // than of the caller's cleanup.
        if let Some(refusal) = self.capability_refusal() {
            return Err(refusal);
        }
        let observed = self.forwarding.read()?;
        // The claim is made only once the sysctl is confirmed at `1`.
        let grant = match self.forwarding.enable(&observed) {
            Ok(grant) => grant,
            Err(error) => {
                // A failed enable owns nothing. If the sysctl still holds the
                // pre-state, a baseline this call created is stale evidence of a
                // write that never happened; keeping it would make a later
                // `stop` report a debt nobody owes.
                self.discard_baseline_if_unchanged(&observed);
                return Err(error);
            }
        };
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
        // A record this build cannot prove it may act on is never adopted: no
        // baseline exists that could be restored on `stop`, so this attempt must
        // not claim ownership, and `ip_forward` is never written to `1` without
        // one. Forwarding is used only if the sysctl already reads `1`; the status
        // reports the record as `restore_pending` with its path.
        self.applied
            .store(!grant.unprovable, std::sync::atomic::Ordering::SeqCst);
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

    fn forwarding_owns_restore_debt(&self) -> bool {
        self.forwarding.owns_restore_debt()
    }

    fn source_validation_owns_restore_debt(&self) -> bool {
        self.source_validation.owns_restore_debt()
    }
}
