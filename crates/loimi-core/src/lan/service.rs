//! LAN lifecycle: start, stop and status.
//!
//! Ordering is the contract. `start` establishes NAT ownership **before** any
//! socket binds, so a bind failure rolls back the NAT table and forwarding instead
//! of leaving a masquerade rule behind a dead service. `stop` unbinds first and
//! only then releases NAT, so no packet is forwarded while the DHCP/DNS handlers
//! are already gone. `status` never mutates: it reads the table, the sysctl and
//! the lease book without writing the lease file.
//!
//! Serialization is the other half of the contract, at two scopes.
//!
//! *In this process*, `start` and `stop` are whole transactions, not phase
//! checks: each takes one transaction mutex before it reads the phase and holds
//! it until the phase is settled, so two operators can never interleave "check,
//! apply NAT, bind, publish". A `start` that meets `Starting`/`Stopping` is
//! refused by phase, not raced.
//!
//! *Across processes*, `start` first takes an exclusive non-blocking `flock` on
//! `<lease_path>.lock` ([`crate::lan::lock`]) and holds it until a `stop` has
//! confirmed the slice released everything it owned, or until the start failed
//! and unwound. The phase and the transaction mutex are per `LanService`, so
//! without that file lock a second process would see a stopped phase, adopt the
//! running gateway's nftables table (adoption is idempotent, so no second table
//! appears), fail to bind the ports the first process holds, and then delete the
//! table in its bind-failure unwind — killing the first gateway's masquerade
//! while it still reports `运行中`. A second process is now refused with
//! `lan_already_running` before the lease book, nftables or a socket is touched,
//! and the kernel releases the lock when the holder exits.
//!
//! Every partial failure ends in `需恢复` with a named reason; the service never
//! reports `已停用` when a resource may still be owned.

use crate::{
    Error,
    config::Config,
    lan::{
        backend::{NatAvailability, NatBackend, NatStatus},
        dhcp::{DhcpCounters, DhcpService},
        dns_forward::{DnsCounters, DnsForwarder},
        leases::{LeaseBook, LeasePersistence, LeaseSummary, RestoreReport, TomlLeaseStore},
        lock::LeaseLock,
        plan::{LanPlan, LanPlanView},
        runtime::{BindSummary, LanClock, LanHandlers, LanRuntime, SystemClock},
    },
};
use serde::Serialize;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Stopped,
    Starting,
    Running,
    Stopping,
    NeedsRecovery,
}

impl Phase {
    fn state(self) -> &'static str {
        match self {
            Self::Running => "运行中",
            Self::Stopped => "已停用",
            Self::Starting | Self::Stopping | Self::NeedsRecovery => "需恢复",
        }
    }
}

struct Inner {
    phase: Phase,
    reason: String,
    nat: Option<NatStatus>,
    bind: Option<BindSummary>,
    restore: RestoreReport,
    /// True while this service holds an opened lease book.
    book_opened: bool,
}

/// Injected seams. Production wiring is [`LanDependencies::system`]:
/// `SystemClock`, `SocketLanRuntime`, the plan's configured [`NatBackend`] and
/// `TomlLeaseStore`.
///
/// `nat` is a trait object on purpose: the lifecycle must not be able to name
/// `nft`, a table or a chain, or the "no hard netfilter dependency" contract
/// would be a comment instead of a type.
pub struct LanDependencies {
    pub runtime: Arc<dyn LanRuntime>,
    pub nat: Arc<dyn NatBackend>,
    pub leases: Arc<dyn LeasePersistence>,
    pub clock: Arc<dyn LanClock>,
}

impl LanDependencies {
    /// Production wiring for a plan.
    ///
    /// The backend comes from [`crate::lan::backend_for`]: `none` by default,
    /// the (feature-gated) nftables escape hatch when configured, and a named
    /// error for a backend this build does not contain. Production wiring never
    /// chooses a backend on the operator's behalf.
    pub fn system(plan: &LanPlan) -> Result<Self, Error> {
        Ok(Self {
            runtime: Arc::new(crate::lan::runtime::SocketLanRuntime::new()),
            nat: crate::lan::backend_for(plan)?,
            leases: Arc::new(TomlLeaseStore::new(plan.lease_path())),
            clock: Arc::new(SystemClock),
        })
    }
}

/// Operator-facing status for the LAN slice.
#[derive(Debug, Clone, Serialize)]
pub struct LanStatus {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    /// `运行中`, `已停用` or `需恢复`.
    pub state: &'static str,
    pub reason: String,
    pub plan: Option<LanPlanView>,
    pub nat: Option<NatStatus>,
    pub dhcp: DhcpCounters,
    pub dns: DnsCounters,
    pub leases: LeaseSummary,
    /// Count of leases restored from the durable file at the last `start`.
    pub restored: usize,
    /// Whether the lease book is currently owned. `false` means the counts above
    /// are a placeholder and `leases.capacity` is the configured pool size.
    pub book_opened: bool,
}

pub struct LanService {
    config: Config,
    plan: Option<LanPlan>,
    dependencies: LanDependencies,
    book: Mutex<Option<LeaseBook>>,
    dhcp: Mutex<Option<Arc<DhcpService>>>,
    dns: Mutex<Option<Arc<DnsForwarder>>>,
    inner: Mutex<Inner>,
    /// Serializes whole `start`/`stop` transactions. Distinct from `inner` so a
    /// long `start` never blocks a read-only `status`.
    transaction: Mutex<()>,
    /// The cross-process lease lock, held from a successful `start` until `stop`
    /// has released what the slice owned. Never held across a `status`.
    lease_lock: Mutex<Option<LeaseLock>>,
}

impl LanService {
    pub fn new(config: &Config, dependencies: LanDependencies) -> Result<Self, Error> {
        config.validate().map_err(|error| {
            Error::new("config_validation", error.message()).with_kind(error.stage())
        })?;
        let plan = LanPlan::from_config(config)?;
        Ok(Self {
            config: config.clone(),
            plan,
            dependencies,
            book: Mutex::new(None),
            dhcp: Mutex::new(None),
            dns: Mutex::new(None),
            inner: Mutex::new(Inner {
                phase: Phase::Stopped,
                reason: "lan_disabled".into(),
                nat: None,
                bind: None,
                restore: RestoreReport::default(),
                book_opened: false,
            }),
            transaction: Mutex::new(()),
            lease_lock: Mutex::new(None),
        })
    }

    pub fn plan(&self) -> Option<&LanPlan> {
        self.plan.as_ref()
    }

    /// Opens the lease book, establishes NAT, then binds. Any failure after NAT
    /// ownership releases it and leaves `需恢复` with a named reason.
    ///
    /// The whole sequence runs under one transaction lock, so a concurrent
    /// `start` or `stop` observes only the phase before it or the phase after it,
    /// never a half-applied gateway. A `start` that finds `Starting`, `Stopping`
    /// or `Running` is refused by phase and touches nothing.
    ///
    /// Before the lease book, nftables or a socket, `start` takes the
    /// cross-process lease lock (see the module docs). Another *process* holding
    /// it — or a second `LanService` in this process that was started over the
    /// same lease file — is refused with `lan_already_running`, and this attempt
    /// then owns nothing: no lease file read, no `nft` call, no bind, no
    /// `ip_forward` write. The guard is reused when this service already holds
    /// it from an earlier attempt that could not confirm its unwind, so a retry
    /// is not locked out by itself. A stopped slice records the refusal as its
    /// reason (the only state this attempt touches); a `需恢复` reason is a fact
    /// about *this* slice and is left alone.
    pub fn start(&self) -> Result<LanStatus, Error> {
        let Some(plan) = self.plan.as_ref() else {
            return Err(
                Error::new("lan_start", "LAN slice is disabled in configuration")
                    .with_kind("lan_disabled"),
            );
        };
        let _transaction = self.begin()?;
        {
            let inner = self.lock_inner()?;
            match inner.phase {
                Phase::Running => {
                    return Err(Error::new("lan_start", "LAN slice is already running")
                        .with_kind("already_started"));
                }
                Phase::Starting => {
                    return Err(Error::new("lan_start", "LAN slice is already starting")
                        .with_kind("already_starting"));
                }
                Phase::Stopping => {
                    return Err(Error::new("lan_start", "LAN slice is stopping")
                        .with_kind("already_stopping"));
                }
                Phase::Stopped | Phase::NeedsRecovery => {}
            }
        }
        // Refusal point for the second gateway. Nothing below is reached unless
        // this attempt is the sole owner of the slice's durable state, so a
        // refused start cannot adopt a table, open a book or bind a port.
        let lease_lock = match self.acquire_lease_lock(plan) {
            Ok(lock) => lock,
            Err(error) => {
                let mut inner = self.lock_inner()?;
                // Only a stopped slice may adopt the refusal as its reason: a
                // `需恢复` reason names a failure of *this* slice and must not be
                // overwritten by a fact about another gateway.
                if inner.phase == Phase::Stopped {
                    inner.reason = format!(
                        "{}: {}",
                        error.kind().unwrap_or("lease_lock"),
                        error.message()
                    );
                }
                return Err(Error::new("lan_start", error.message())
                    .with_kind(error.kind().unwrap_or("lease_lock")));
            }
        };
        // A capability gap is refused **before** the phase leaves `Stopped` and
        // before the lease book, nftables or a port is touched. It is a fact about
        // this build or this host, not a failure of the slice, so the phase stays
        // `Stopped` and only the stored reason names the gap: a reader sees "not
        // started because this build cannot" instead of "started and broke"
        // (`需恢复`).
        //
        // The probe runs *after* the lease lock on purpose. A second gateway must
        // be refused without a single `nft` call (the lock's whole contract), and
        // a refusal that first probed the backend would run `nft --version` on a
        // slice someone else owns. The guard is dropped by the early return, so a
        // gap refuses without leaving the slice locked.
        if let Some(error) = self.backend_gap() {
            let mut inner = self.lock_inner()?;
            if inner.phase == Phase::Stopped {
                inner.reason = format!(
                    "{}: {}",
                    error.kind().unwrap_or(crate::lan::NAT_UNAVAILABLE),
                    error.message()
                );
                inner.nat = Some(self.dependencies.nat.status());
            }
            return Err(error);
        }
        {
            let mut inner = self.lock_inner()?;
            inner.phase = Phase::Starting;
            inner.reason = "lan_starting".into();
        }
        let (book, restore) = match LeaseBook::load(
            plan.pool().clone(),
            self.dependencies.leases.clone(),
            plan.lease_seconds(),
            plan.offer_seconds(),
            plan.quarantine_seconds(),
            self.dependencies.clock.now_seconds(),
        ) {
            Ok(value) => value,
            // No NAT, no socket and no lease book is owned yet, so there is
            // nothing to roll back and nothing is released here.
            Err(error) => return Err(self.fail("lan_start", error)),
        };
        let dhcp = match DhcpService::new(book.clone(), plan.clone()) {
            Ok(service) => Arc::new(service),
            Err(error) => return Err(self.fail("lan_start", error)),
        };
        let dns = match DnsForwarder::new(&self.config, plan) {
            Ok(forwarder) => Arc::new(forwarder),
            Err(error) => return Err(self.fail("lan_start", error)),
        };

        let nat = match self.dependencies.nat.apply() {
            Ok(status) => status,
            // `apply` already unwound whatever it created; a second release here
            // would delete an adopted table and rewrite `ip_forward`. A rollback
            // that could not finish is still an owned table, so the lock is kept
            // in that case: another gateway must not adopt-or-delete what this
            // attempt may still hold while it is in `需恢复`.
            Err(error) => {
                let owned = self.dependencies.nat.status().owned;
                let failure = self.fail("lan_start", error);
                if owned {
                    self.park_lock(lease_lock);
                }
                return Err(failure);
            }
        };
        let handlers = LanHandlers {
            dhcp: dhcp.clone(),
            dns: dns.clone(),
            dhcp_bind: plan.dhcp_bind(),
            dns_bind: plan.dns_listen(),
        };
        let bind = match self.dependencies.runtime.start(handlers) {
            Ok(summary) => summary,
            Err(error) => {
                // NAT is owned by this attempt but nothing is bound: release it,
                // then report. The lease book was never published, so it needs no
                // unwinding.
                let cleanup = self.dependencies.nat.remove();
                let reason = match cleanup {
                    Ok(_) => format!("bind_failed_after_nat_rollback: {}", error.message()),
                    Err(ref cleanup) => format!(
                        "bind_failed_and_nat_cleanup_failed: {}; {}",
                        error.message(),
                        cleanup.message()
                    ),
                };
                let mut inner = self.lock_inner()?;
                inner.phase = Phase::NeedsRecovery;
                inner.reason = reason;
                let released = cleanup.is_ok();
                inner.nat = Some(match cleanup {
                    Ok(status) => status,
                    Err(_) => self.dependencies.nat.status(),
                });
                inner.book_opened = false;
                drop(inner);
                // The lock outlives a failure only while this attempt might
                // still own kernel state. A confirmed unwind releases it, so the
                // next gateway is not blocked by a gateway that owns nothing.
                if !released {
                    self.park_lock(lease_lock);
                }
                return Err(Error::new("lan_start", error.message())
                    .with_kind(error.kind().unwrap_or("bind_failed")));
            }
        };
        // Publish the resources before the phase: a concurrent `status` then sees
        // either `Starting` with no book or `Running` with the real book, never
        // `Running` with an empty one. A lock failure here is a partial start, so
        // it unwinds like one instead of returning a bare error over live sockets.
        let published = (|| -> Result<(), Error> {
            *self.book.lock().map_err(lock_error)? = Some(book);
            *self.dhcp.lock().map_err(lock_error)? = Some(dhcp);
            *self.dns.lock().map_err(lock_error)? = Some(dns);
            Ok(())
        })();
        if let Err(error) = published {
            let unbind = self.dependencies.runtime.stop();
            let cleanup = self.dependencies.nat.remove();
            let released = unbind.is_ok() && cleanup.is_ok();
            let mut inner = self.lock_inner()?;
            inner.phase = Phase::NeedsRecovery;
            inner.reason = format!(
                "lan_publish_failed: {}; unbind={} nat={}",
                error.message(),
                unbind.is_ok(),
                cleanup.is_ok()
            );
            inner.nat = Some(match cleanup {
                Ok(status) => status,
                Err(_) => self.dependencies.nat.status(),
            });
            inner.bind = None;
            inner.book_opened = false;
            drop(inner);
            if !released {
                self.park_lock(lease_lock);
            }
            return Err(Error::new("lan_start", error.message()).with_kind("lan_lock"));
        }
        // Ownership is settled: park the guard before publishing `Running` so a
        // reader never sees a running slice whose lock this service does not
        // hold, and hold it until a `stop` confirms the release.
        self.park_lock(lease_lock);
        let mut inner = self.lock_inner()?;
        inner.phase = Phase::Running;
        inner.reason = "lan_running".into();
        inner.nat = Some(nat);
        inner.bind = Some(bind);
        inner.restore = restore;
        inner.book_opened = true;
        drop(inner);
        self.status()
    }

    /// The named refusal a capability gap produces, or `None` when the backend can
    /// act on this host and plan.
    ///
    /// Two kinds of gap are folded here because both are facts about the plan or the
    /// host **before** anything was owned, and both must leave the slice `已停用`
    /// with a named reason rather than `需恢复`:
    ///
    /// * [`crate::lan::NAT_UNAVAILABLE`] — the configured backend cannot act here.
    ///   Its two answers stay distinct because `NotCompiled` is a packaging decision
    ///   and `Unavailable` an environment fact: folding them into one word would
    ///   send an operator to install a kernel module for a backend the binary never
    ///   had.
    /// * the reverse-path capability refusals (`source_validation_override`,
    ///   `source_validation_unknown_interface`) — the namespace cannot honour the
    ///   policy, or the named ingress does not exist in it.
    ///
    /// The second used to surface from `NatBackend::apply`, which meant `start`
    /// created `ip_forward` and its record, unwound them, and then routed the error
    /// through [`Self::fail`] into `需恢复`. A slice that never ran has no debt, and
    /// `需恢复` claimed one. The preflight is read-only, so consulting it here costs
    /// two `/proc` reads on a path that is about to write sysctls anyway.
    fn backend_gap(&self) -> Option<Error> {
        match self.dependencies.nat.availability() {
            NatAvailability::Available => {}
            NatAvailability::NotCompiled => return Some(self.unavailable_gap("not_compiled")),
            NatAvailability::Unavailable { why } => return Some(self.unavailable_gap(why)),
        }
        self.dependencies.nat.capability_refusal()
    }

    /// The [`crate::lan::NAT_UNAVAILABLE`] wording for a backend that cannot act.
    fn unavailable_gap(&self, why: &str) -> Error {
        Error::new(
            "lan_start",
            format!(
                "the configured NAT backend ({}) cannot act on this host or plan ({why}); \
                 set lan.masquerade = false to forward without NAT, or build/configure a \
                 backend that is available here",
                self.dependencies.nat.kind().as_str()
            ),
        )
        .with_kind(crate::lan::NAT_UNAVAILABLE)
    }

    /// Unbinds first, then releases NAT. A cleanup failure is `需恢复`, not a
    /// silent success, and it keeps the cross-process lock: whatever may still be
    /// owned is not handed to another gateway. Only a stop that confirmed both
    /// the unbind and the NAT release drops the lock and lets another process
    /// take over the slice.
    ///
    /// A slice whose phase is already `Stopped` is not automatically clean: a
    /// predecessor may have died between `apply` and `remove`, leaving the owned
    /// table (and the durable forwarding baseline) behind with no process holding
    /// them. Such a stop must **release** that residue, not answer `已停用` over a
    /// live masquerade table — which is what [`LanService::stop_stopped`] does.
    pub fn stop(&self) -> Result<LanStatus, Error> {
        // The phase guard is scoped so it is always released before `status()`
        // runs. `std::sync::Mutex` is not reentrant: holding it across a call
        // that re-locks `inner` deadlocks instead of stopping.
        let _transaction = self.begin()?;
        let already_stopped = {
            let mut inner = self.lock_inner()?;
            match inner.phase {
                Phase::Stopped => true,
                Phase::Running | Phase::NeedsRecovery | Phase::Starting => {
                    inner.phase = Phase::Stopping;
                    inner.reason = "lan_stopping".into();
                    false
                }
                Phase::Stopping => {
                    return Err(Error::new("lan_stop", "LAN slice is already stopping")
                        .with_kind("already_stopping"));
                }
            }
        };
        if already_stopped {
            return self.stop_stopped();
        }
        let unbind = self.dependencies.runtime.stop();
        let cleanup = self.dependencies.nat.remove();
        *self.book.lock().map_err(lock_error)? = None;
        *self.dhcp.lock().map_err(lock_error)? = None;
        *self.dns.lock().map_err(lock_error)? = None;
        let mut inner = self.lock_inner()?;
        inner.bind = None;
        inner.book_opened = false;
        inner.nat = Some(match &cleanup {
            Ok(status) => status.clone(),
            Err(_) => self.dependencies.nat.status(),
        });
        match (unbind, cleanup) {
            (Ok(()), Ok(_)) => {
                inner.phase = Phase::Stopped;
                inner.reason = "lan_stopped".into();
                drop(inner);
                self.release_lock();
                self.status()
            }
            (unbind, cleanup) => {
                inner.phase = Phase::NeedsRecovery;
                inner.reason = format!(
                    "lan_stop_incomplete: unbind={} nat={}",
                    unbind
                        .as_ref()
                        .err()
                        .map(|error| format!(
                            "{} ({})",
                            error.message(),
                            error.kind().unwrap_or("stop_failed")
                        ))
                        .unwrap_or_else(|| "ok".into()),
                    cleanup
                        .as_ref()
                        .err()
                        .map(|error| format!(
                            "{} ({})",
                            error.message(),
                            error.kind().unwrap_or("nat_error")
                        ))
                        .unwrap_or_else(|| "ok".into()),
                );
                let message = inner.reason.clone();
                drop(inner);
                // A record refusal met on the way out is the *same* refusal `start`
                // answers, not a stop failure: the file is readable, this stop wrote
                // nothing, and the repair is the named action on that file. Folding it
                // into `stop_incomplete` is what made `stop` answer the generic `500`
                // while `start` answered the classified `409` — one refusal, two
                // statuses, decided by the verb that met it (M-a).
                let kind = cleanup_refusal_kind(unbind, cleanup);
                Err(Error::new("lan_stop", message).with_kind(kind))
            }
        }
    }

    /// `stop` on a slice whose phase is already `Stopped`.
    ///
    /// The phase alone is not evidence that nothing is owned. Kernel state
    /// outlives the process that wrote it, so a predecessor that died between
    /// `apply` and `remove` — or a start whose NAT cleanup could not be confirmed
    /// and whose phase was then re-read as `Stopped` — leaves an owned table and a
    /// durable forwarding baseline behind. Answering `已停用` there would be the
    /// lie this path exists to prevent, and it would also let a later `start`
    /// adopt a table whose baseline nobody restored.
    ///
    /// The three outcomes:
    ///
    /// "Residue" is deliberately two observations, not one: an owned table, **or**
    /// a recorded baseline whose value has not been restored. The table can be
    /// gone while the forwarding this gateway enabled is still on, and only the
    /// file says which value belongs back.
    ///
    /// The outcomes:
    ///
    /// * no residue — a pure observation, no unbind, no `nft` mutation, no
    ///   `ip_forward` write, and any stale guard this service still held is
    ///   dropped because a slice that owns nothing protects nothing;
    /// * residue and this process can take the slice — it is **actually
    ///   released** through [`NatController::remove`], which deletes the table,
    ///   restores the persisted baseline and deletes it;
    /// * an owned table but the cross-process lock is held by someone else —
    ///   that table is a *live* gateway's, not residue. Deleting it is exactly the
    ///   interleaving the lock exists for, so the delete is refused, the phase
    ///   becomes `需恢复` and the reason names the refusal. No socket, no `nft`
    ///   mutation and no sysctl write happens here;
    /// * an unowned slice whose baseline is held by someone else — whatever that
    ///   record says is the other holder's to restore, so this stop stays an
    ///   observation and leaves the guard where it is.
    fn stop_stopped(&self) -> Result<LanStatus, Error> {
        let Some(plan) = self.plan.as_ref() else {
            // A disabled slice owns no NAT, so there is nothing to observe.
            self.release_lock();
            return self.status();
        };
        let observed = self.dependencies.nat.status();
        // A partial cleanup may leave either baseline after the table is gone.
        let pending = self.dependencies.nat.forwarding_restore_pending()
            || self.dependencies.nat.source_validation_restore_pending();
        if !observed.owned && !pending {
            // Nothing of ours is in the kernel. Forwarding alone never proves
            // ownership (`nat.rs` §5.3), so a foreign or absent table with no
            // recorded baseline stays a no-op however the sysctl reads.
            self.release_lock();
            return self.status();
        }
        let lease_lock = match self.acquire_lease_lock(plan) {
            Ok(lock) => lock,
            // A lock this process cannot take means the slice is someone else's
            // right now. An owned table is then a *live* gateway's, and deleting
            // it is the interleaving the lock exists for, so this stop is
            // `需恢复` and mutates nothing. With no owned table, whatever the
            // baseline says belongs to that other holder: this slice observes
            // and returns, exactly like a stop on a slice that owns nothing.
            Err(_) if !observed.owned => {
                self.release_lock();
                return self.status();
            }
            Err(error) => {
                let reason = format!(
                    "nat_residual_locked: {}: {}",
                    error.kind().unwrap_or("lease_lock"),
                    error.message()
                );
                let mut inner = self.lock_inner()?;
                inner.phase = Phase::NeedsRecovery;
                inner.reason = reason.clone();
                inner.nat = Some(observed);
                drop(inner);
                return Err(Error::new("lan_stop", reason).with_kind("stop_incomplete"));
            }
        };
        let cleanup = self.dependencies.nat.remove();
        let mut inner = self.lock_inner()?;
        inner.book_opened = false;
        inner.bind = None;
        inner.nat = Some(match &cleanup {
            Ok(status) => status.clone(),
            Err(_) => self.dependencies.nat.status(),
        });
        match cleanup {
            Ok(_) => {
                inner.phase = Phase::Stopped;
                inner.reason = "lan_stopped".into();
                drop(inner);
                // The residue is released, so the slice is the next gateway's to
                // take; dropping the guard here is what hands it over.
                drop(lease_lock);
                self.release_lock();
                self.status()
            }
            Err(error) => {
                inner.phase = Phase::NeedsRecovery;
                inner.reason = format!(
                    "lan_stop_incomplete: unbind=not_owned nat={} ({})",
                    error.message(),
                    error.kind().unwrap_or("nat_error")
                );
                drop(inner);
                // Whatever may still be owned must not be adopted-and-deleted by
                // the next gateway, so the guard stays parked.
                self.park_lock(lease_lock);
                // Same rule as the confirmed-phase stop: a classified record refusal
                // keeps its own word (and therefore its `409` + operator action),
                // because nothing was written and the repair is the file's.
                let kind = record_refusal_kind(&error).unwrap_or("stop_incomplete");
                Err(Error::new(
                    "lan_stop",
                    format!(
                        "{}: {}",
                        error.message(),
                        error.kind().unwrap_or("nat_error")
                    ),
                )
                .with_kind(kind))
            }
        }
    }

    /// Observes without mutating any resource.
    ///
    /// A running service whose nftables table has disappeared is drift: the
    /// status flips to `需恢复` with a `nat_drift:` reason. A `Stopped` service
    /// whose kernel state still shows an owned table is the mirror image — a
    /// predecessor's residue — and reports `需恢复` with `nat_residual:` instead of
    /// `已停用`. Both are the same rule: a state word is never allowed to claim a
    /// resource this gateway is not sure it released. Every other field is still
    /// observed so a reader never sees an empty lease summary pretending to be the
    /// whole truth.
    ///
    /// The residue under `Stopped` is deliberately **two** observations, exactly
    /// like [`LanService::stop_stopped`]: an owned table, or a recorded
    /// forwarding baseline this slice still owes a restore for. The second one is
    /// invisible to a table read — a predecessor can enable forwarding and then
    /// lose its table (an operator deleted it, or its own failed readback rolled
    /// it back) — so reading only `nat.owned` would report `已停用` while
    /// `net.ipv4.ip_forward` is still on and the namespace's forwarding record
    /// (`lan.forwarding_state_path`) still names this slice and the value that
    /// belongs back. `forwarding_restore_pending()` also
    /// answers `true` for a baseline file that cannot be read or whose content is
    /// not `0`/`1`: "cannot read the record" is not "there is no record", and a
    /// corrupt record is a debt this gateway must not silently drop.
    pub fn status(&self) -> Result<LanStatus, Error> {
        let now = self.dependencies.clock.now_seconds();
        let (phase, stored_reason, stored_nat, restore, book_opened) = {
            let inner = self.lock_inner()?;
            (
                inner.phase,
                inner.reason.clone(),
                inner.nat.clone(),
                inner.restore,
                inner.book_opened,
            )
        };
        let observed_nat = self.plan.as_ref().map(|_| self.dependencies.nat.status());
        // Read only for the one branch that can use it. The durable record lives
        // next to the lease file, so a read on every `status` of a running slice
        // would both cost a syscall per scrape and turn an unrelated file fault
        // into a status failure; a `Stopped` slice is the only phase whose word
        // this observation is allowed to change.
        let forwarding_pending = self.plan.is_some()
            && phase == Phase::Stopped
            && self.dependencies.nat.forwarding_restore_pending();
        // The third namespace half, read under the same guard: a `Stopped` slice
        // whose reverse-path record still names it owes a real restore, and
        // `已停用` would answer for a sysctl this gateway may still be holding.
        let source_validation_pending = self.plan.is_some()
            && phase == Phase::Stopped
            && self.dependencies.nat.source_validation_restore_pending();
        let nat = if self.plan.is_some() {
            match (phase, observed_nat) {
                (Phase::Running | Phase::NeedsRecovery, Some(observed)) => Some(observed),
                (_, observed) => observed.or(stored_nat),
            }
        } else {
            None
        };
        let (state, reason) = match (phase, nat.as_ref()) {
            (Phase::Running, Some(observed)) if observed.state != "运行中" => {
                ("需恢复", format!("nat_drift: {}", observed.reason))
            }
            // A stopped slice is only `已停用` when it can positively show that
            // nothing of ours is left. Three observations make that impossible,
            // and all of them are recovery, not "already clean":
            //
            // * an owned table — the residue a predecessor left when it died
            //   between `apply` and `remove`;
            // * a NAT observation that is itself `需恢复` — an unreadable `nft`
            //   listing or sysctl, or a foreign `ip loimi` table. The NAT layer
            //   only uses that word when it cannot prove ownership, so letting a
            //   `Stopped` phase collapse it into `已停用` would answer for a
            //   resource this gateway cannot read, which is exactly the lie the
            //   words exist to prevent. (See the third branch for the debt that no
            //   table read can see.)
            //
            // `nat_residual` says which observation produced the word, and the
            // stored reason is kept as a suffix: it may name a fact this
            // observation cannot see (a refusal from another gateway whose table
            // this is), and no reason may silently replace another.
            (Phase::Stopped, Some(observed)) if observed.owned || observed.state == "需恢复" => {
                (
                    "需恢复",
                    format!("nat_residual: {}; last={stored_reason}", observed.reason),
                )
            }
            // The other half of the same residue, and the one no table read can
            // see: a recorded `<lease_path>.forwarding` baseline this slice still
            // owes a restore for. The table can be gone while the forwarding this
            // gateway enabled is still on. A baseline that cannot be read, or
            // whose content is not `0`/`1`, is a debt too — ignoring it would
            // discard the only evidence of what the sysctl was before this
            // gateway touched it. The reason names the observation
            // (`forwarding_restore_pending`) rather than a `NatStatus` reason,
            // because there is no table read to quote; `last=` still carries the
            // stored reason, which this observation cannot replace.
            (Phase::Stopped, _) if forwarding_pending => (
                "需恢复",
                format!("nat_residual: forwarding_restore_pending; last={stored_reason}"),
            ),
            // The source-validation debt is a **third** observation and it is not
            // the forwarding debt under another name: the reverse-path record can
            // be owed a restore while `ip_forward` was already put back, or the
            // other way round. Folding it into `forwarding_restore_pending` would
            // report the wrong sysctl to the operator, and ignoring it would let
            // `已停用` cover a namespace this gateway left strict — traffic being
            // discarded under a record nobody owns. `forwarding_restore_pending()`
            // answers `true` for both namespaces, so this branch only ever fires
            // when the forwarding half is clean.
            (Phase::Stopped, _) if source_validation_pending => (
                "需恢复",
                format!("nat_residual: source_validation_pending; last={stored_reason}"),
            ),
            _ => (phase.state(), stored_reason),
        };
        // A closed book reports the configured pool size, not zero: the pool size
        // is a configuration fact, and `0` would read as an exhausted pool. The
        // counts themselves stay placeholders, which `book_opened` states.
        let leases = match self.book.lock().map_err(lock_error)?.as_ref() {
            Some(book) => book.summary(now),
            None => LeaseSummary {
                capacity: self
                    .plan
                    .as_ref()
                    .map(|plan| plan.pool().capacity())
                    .unwrap_or_default(),
                ..LeaseSummary::default()
            },
        };
        Ok(LanStatus {
            schema_version: 1,
            captured_at: crate::observation::captured_at(),
            source_revision: crate::observation::SOURCE_REVISION.into(),
            state,
            reason,
            plan: self.plan.as_ref().map(LanPlan::view),
            nat,
            dhcp: self.counters()?,
            dns: self.dns_counters()?,
            leases,
            restored: restore.restored,
            book_opened,
        })
    }

    /// Current lease bindings for evidence surfaces.
    pub fn leases(&self) -> Result<Vec<crate::lan::leases::BindingView>, Error> {
        let now = self.dependencies.clock.now_seconds();
        let book = self.book.lock().map_err(lock_error)?;
        Ok(book
            .as_ref()
            .map(|book| book.snapshot(now))
            .unwrap_or_default())
    }

    fn counters(&self) -> Result<DhcpCounters, Error> {
        Ok(self
            .dhcp
            .lock()
            .map_err(lock_error)?
            .as_ref()
            .map(|service| service.counters())
            .unwrap_or_default())
    }

    fn dns_counters(&self) -> Result<DnsCounters, Error> {
        Ok(self
            .dns
            .lock()
            .map_err(lock_error)?
            .as_ref()
            .map(|forwarder| forwarder.counters())
            .unwrap_or_default())
    }

    /// Takes the guard for this attempt: the one this service already holds when
    /// it is parked from an earlier attempt, otherwise a fresh non-blocking
    /// `flock` on `<lease_path>.lock`.
    ///
    /// The guard is moved out of the slot for the duration of the attempt, so a
    /// failure path that returns early releases it by dropping it. That is the
    /// whole reason a refused or unwound start leaves no lock behind.
    fn acquire_lease_lock(&self, plan: &LanPlan) -> Result<LeaseLock, Error> {
        let mut slot = self.lease_slot();
        match slot.take() {
            Some(held) => Ok(held),
            None => LeaseLock::try_acquire(plan.lease_path()),
        }
    }

    /// Keeps the guard beyond this attempt, because the slice may still own
    /// kernel state that another gateway must not adopt or delete.
    fn park_lock(&self, lock: LeaseLock) {
        *self.lease_slot() = Some(lock);
    }

    /// Ends ownership: dropping the guard closes the descriptor, which is what
    /// releases the `flock`.
    fn release_lock(&self) {
        *self.lease_slot() = None;
    }

    /// The lock slot, poison-tolerant on purpose.
    ///
    /// The slot holds one `Option<LeaseLock>` and no invariant a panic could
    /// corrupt, but a panic in another thread must not make this service
    /// *forget* that it owns the cross-process lock: dropping a held guard by
    /// accident would let a second gateway adopt and delete a live table, which
    /// is the whole failure this lock exists to prevent. Recovering the slot is
    /// therefore strictly safer than propagating the poison. No contract test
    /// covers this: the slot is private and poisoning it requires a panic inside
    /// the service itself.
    fn lease_slot(&self) -> MutexGuard<'_, Option<LeaseLock>> {
        self.lease_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn fail(&self, stage: &'static str, error: Error) -> Error {
        if let Ok(mut inner) = self.inner.lock() {
            inner.phase = Phase::NeedsRecovery;
            inner.reason = format!(
                "{}: {}",
                error.kind().unwrap_or("lan_error"),
                error.message()
            );
        }
        Error::new(stage, error.message()).with_kind(error.kind().unwrap_or("lan_error"))
    }

    fn lock_inner(&self) -> Result<std::sync::MutexGuard<'_, Inner>, Error> {
        self.inner.lock().map_err(lock_error)
    }

    /// Takes the transaction lock, so callers serialize instead of interleaving.
    ///
    /// The second caller waits here and then re-reads the phase inside the lock:
    /// it sees the finished transaction's phase and refuses or proceeds honestly,
    /// never a half-applied gateway. A caller with its own deadline (the
    /// management surface bounds every call) turns a long wait into a named
    /// timeout instead of a wedge.
    fn begin(&self) -> Result<MutexGuard<'_, ()>, Error> {
        self.transaction.lock().map_err(lock_error)
    }
}

fn lock_error<T>(_: std::sync::PoisonError<T>) -> Error {
    Error::new("lan_lock", "LAN service lock poisoned").with_kind("lan_lock")
}

/// The kind a release failure must carry: its own when core classifies it, otherwise
/// the stage's generic word.
///
/// A record refusal is a **known** conflicting state with zero writes, and
/// [`crate::lan::refusal::RECORD_REFUSALS`] is the one table that says so. Replacing
/// that word with `stop_incomplete` here would answer `500` ("this gateway is
/// broken") for a readable file an operator can repair — and it would answer a
/// different status for the same refusal depending on whether `start` or `stop` met
/// it first.
fn record_refusal_kind(error: &Error) -> Option<&'static str> {
    error
        .kind()
        .filter(|kind| crate::lan::refusal_facts(kind).is_some())
}

/// [`record_refusal_kind`] over the two independent halves of a `stop`.
///
/// The unbind half is a socket operation and never a record refusal; the NAT half is
/// where a record is read, released and deleted, so that is the one whose kind may
/// survive. The first classified kind wins, and the caller keeps the composed
/// message, so the operator still sees both halves.
fn cleanup_refusal_kind(
    unbind: Result<(), Error>,
    cleanup: Result<NatStatus, Error>,
) -> &'static str {
    let from_cleanup = cleanup.err().and_then(|error| record_refusal_kind(&error));
    let from_unbind = unbind.err().and_then(|error| record_refusal_kind(&error));
    from_cleanup.or(from_unbind).unwrap_or("stop_incomplete")
}
