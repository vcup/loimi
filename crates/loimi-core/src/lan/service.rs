//! LAN lifecycle: start, stop and status.
//!
//! Ordering is the contract. `start` reserves the sockets **before** any NAT or
//! sysctl write: a port that is already taken is a fact about the host, owns
//! nothing, and is retryable as `已停用`. Only once the sockets are bound does NAT
//! take a baseline and enable forwarding, and only once that succeeded does the
//! runtime begin serving. If a step after binding fails, the attempt unbinds and
//! releases NAT in reverse order and is `已停用` when the cleanup is confirmed;
//! it is `需恢复` **only** when this slice may still hold kernel state it could not
//! confirm it released. `stop` unbinds first and only then releases NAT, so no
//! packet is forwarded while the DHCP/DNS handlers are already gone. `status`
//! never mutates: it reads the resource, the sysctl and the lease book without
//! writing the lease file.
//!
//! The failure domain is split three ways (P0-4/P0-5):
//!
//! * **Input, host and capability facts** — a corrupt lease file, a bind failure,
//!   a missing ingress that leaves no target at all — own nothing, stay `已停用`
//!   with the cause named, and keep the guard released so the next start is a retry.
//! * **Unprovable records** — a forwarding or reverse-path baseline written by
//!   another namespace incarnation, an earlier build's name, or a file that cannot be
//!   read — are never adopted, restored or deleted. The start proceeds, claims no
//!   ownership of that record, and the NAT observation reports `restore_pending`
//!   with the record's path. They do not make a `Stopped` slice `需恢复`.
//! * **A live foreign owner** — another slice in this namespace whose record names
//!   it — is a refusal with zero writes, and a stopped slice that meets one is
//!   `需恢复` because a table or sysctl it cannot answer for is present.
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
//! running gateway's resources and release them on bind failure. Refuse with
//! `lan_already_running` before the lease book, NAT or a socket is touched,
//! and the kernel releases the lock when the holder exits.
//!
//! The service never reports `已停用` when a resource may still be owned; a
//! partial failure that cannot be confirmed as clean ends in `需恢复` with a named
//! reason.

use crate::{
    Error,
    config::Config,
    lan::{
        backend::{NatAvailability, NatController, NatStatus},
        dhcp::{DhcpCounters, DhcpService},
        dns_service::{DnsCounters, DnsHandler, DnsService, DnsTransport},
        leases::{LeaseBook, LeasePersistence, LeaseSummary, RestoreReport, TomlLeaseStore},
        lock::LeaseLock,
        plan::{LanPlan, LanPlanView},
        runtime::{BindSummary, DnsBindFailure, LanClock, LanHandlers, LanRuntime, SystemClock},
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
    /// DNS bind failure carried from the last successful (DHCP-serving) start.
    dns_bind_error: Option<DnsBindFailure>,
    restore: RestoreReport,
    /// True while this service holds an opened lease book.
    book_opened: bool,
}

/// Injected seams. Production wiring is [`LanDependencies::system`]:
/// `SystemClock`, `SocketLanRuntime`, the plan's configured [`NatController`] and
/// `TomlLeaseStore`.
pub struct LanDependencies {
    pub runtime: Arc<dyn LanRuntime>,
    pub nat: Arc<dyn NatController>,
    pub leases: Arc<dyn LeasePersistence>,
    pub clock: Arc<dyn LanClock>,
}

impl LanDependencies {
    /// Production wiring for a plan.
    pub fn system(plan: &LanPlan) -> Result<Self, Error> {
        Ok(Self {
            runtime: Arc::new(crate::lan::runtime::SocketLanRuntime::new()),
            nat: crate::lan::nat_controller(plan)?,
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
    /// The DNS socket role that did not bind, when DHCP still serves.
    ///
    /// `None` on every normal start and whenever DNS was not attempted (DNS does
    /// not block the start). `Some` means the slice is serving DHCP and
    /// forwarding **without** a DNS listener: `dns` counters are zeros, DHCP
    /// replies omit option 6, and `reason` names the failed role. `state` stays
    /// the lifecycle word (`运行中`); the management projection reports the LAN
    /// component as `降级` from this field.
    pub dns_bind_error: Option<DnsBindFailure>,
    pub leases: LeaseSummary,
    /// Count of leases restored from the durable file at the last `start`.
    pub restored: usize,
    /// Whether the lease book is currently owned. `false` means the counts above
    /// are a placeholder and `leases.capacity` is the configured pool size.
    pub book_opened: bool,
}

// Snapshot before doing any network I/O, including zone transfers.
struct LiveDns(Mutex<(Arc<DnsService>, LanPlanView)>);

impl LiveDns {
    fn replace(&self, next: Arc<DnsService>, plan: LanPlanView) -> Result<(), Error> {
        let mut live = self.0.lock().map_err(lock_error)?;
        next.activate_projection();
        *live = (next, plan);
        Ok(())
    }

    fn snapshot(&self) -> Arc<DnsService> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
    }
}
impl DnsHandler for LiveDns {
    fn handle_query(&self, transport: DnsTransport, query: &[u8]) -> Result<Vec<u8>, Error> {
        self.snapshot().handle_query(transport, query)
    }
    fn handle_query_from(
        &self,
        peer: std::net::IpAddr,
        transport: DnsTransport,
        query: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.snapshot().handle_query_from(peer, transport, query)
    }
    fn transfer(
        &self,
        peer: std::net::IpAddr,
        query: &[u8],
        out: &mut dyn std::io::Write,
    ) -> std::io::Result<bool> {
        self.snapshot().transfer(peer, query, out)
    }
}

pub struct LanService {
    config: Config,
    plan: Option<LanPlan>,
    dependencies: LanDependencies,
    book: Mutex<Option<LeaseBook>>,
    dhcp: Mutex<Option<Arc<DhcpService>>>,
    dns: Mutex<Option<Arc<LiveDns>>>,
    inner: Mutex<Inner>,
    /// Serializes whole `start`/`stop` transactions. Distinct from `inner` so a
    /// long `start` never blocks a read-only `status`.
    transaction: Mutex<()>,
    /// The cross-process lease lock, held from a successful `start` until `stop`
    /// has released what the slice owned. Never held across a `status`.
    lease_lock: Mutex<Option<LeaseLock>>,
}

impl LanService {
    /// Builds the service from a configuration that has already passed
    /// [`Config::validate`] — parsing ([`Config::parse`], [`Config::load`]) is the
    /// one gate, and [`LanPlan::from_config`] re-checks only the LAN section it
    /// turns into a plan. Re-running the whole configuration validator here was a
    /// second conclusion over the same file (P1-7) and could only ever disagree
    /// with the first.
    pub fn new(config: &Config, dependencies: LanDependencies) -> Result<Self, Error> {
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
                dns_bind_error: None,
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

    /// Replace upstream selection for this run without changing other settings.
    pub fn reload_dns(&self, config: &Config) -> Result<(), Error> {
        let _transaction = self.begin()?;
        let inactive =
            || Error::new("lan_dns", "LAN slice is not running").with_kind("lan_not_running");
        if self.lock_inner()?.phase != Phase::Running {
            return Err(inactive());
        }
        check_dns_reload(&self.config, config)?;
        let book = self
            .book
            .lock()
            .map_err(lock_error)?
            .clone()
            .ok_or_else(inactive)?;
        let plan = LanPlan::from_config(config)?.ok_or_else(inactive)?;
        let next = self.forwarder(config, &plan, book)?;
        let dns = self
            .dns
            .lock()
            .map_err(lock_error)?
            .clone()
            .ok_or_else(inactive)?;
        dns.replace(next, plan.view())
    }

    fn forwarder(
        &self,
        config: &Config,
        plan: &LanPlan,
        source: LeaseBook,
    ) -> Result<Arc<DnsService>, Error> {
        let clock = self.dependencies.clock.clone();
        DnsService::new(config, plan)?
            .with_leases(
                config.dns.lease_domain.as_deref(),
                plan.pool().network(),
                plan.pool().broadcast(),
                move || source.live_names(clock.now_seconds()),
            )
            .map(Arc::new)
    }

    /// Opens the lease book, reserves the sockets, then establishes NAT and begins
    /// serving. A failure before any kernel state is taken (a corrupt book, a busy
    /// port, a capability gap) leaves the slice `已停用` with the cause named and the
    /// guard released; a failure after the sockets are bound unbinds and releases NAT
    /// and is `已停用` when that cleanup is confirmed, `需恢复` only when it is not.
    ///
    /// The whole sequence runs under one transaction lock, so a concurrent
    /// `start` or `stop` observes only the phase before it or the phase after it,
    /// never a half-applied gateway. A `start` that finds `Starting`, `Stopping`
    /// or `Running` is refused by phase and touches nothing.
    ///
    /// Before the lease book, NAT or a socket, `start` takes the
    /// cross-process lease lock (see the module docs). Another *process* holding
    /// it — or a second `LanService` in this process that was started over the
    /// same lease file — is refused with `lan_already_running`, and this attempt
    /// then owns nothing: no lease file read, no NAT call, no bind, no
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
        // refused start cannot adopt a resource, open a book or bind a port.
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
        // before the lease book, NAT or a port is touched. It is a fact about
        // this build or this host, not a failure of the slice, so the phase stays
        // `Stopped` and only the stored reason names the gap: a reader sees "not
        // started because this build cannot" instead of "started and broke"
        // (`需恢复`).
        //
        // The probe runs *after* the lease lock on purpose. A second gateway must
        // be refused before probing resources another process owns.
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
        // Construction only: the lease book, the DHCP service and the DNS forwarder
        // are all in memory. A corrupt lease file, an unresolvable DNS setting or a
        // book for another pool is a fact about the input, not kernel state, so the
        // slice returns to `Stopped` with the cause named and **no** recovery debt:
        // nothing was bound, applied or recorded, and the guard is dropped so the
        // operator can fix the file and retry (or another gateway can take over).
        let loaded =
            (|| -> Result<(LeaseBook, RestoreReport, Arc<DhcpService>, Arc<LiveDns>), Error> {
                let (book, restore) = LeaseBook::load(
                    plan.pool().clone(),
                    self.dependencies.leases.clone(),
                    plan.lease_seconds(),
                    plan.offer_seconds(),
                    plan.quarantine_seconds(),
                    self.dependencies.clock.now_seconds(),
                )?;
                let dhcp = Arc::new(DhcpService::new(book.clone(), plan.clone())?);
                let dns = Arc::new(LiveDns(Mutex::new((
                    self.forwarder(&self.config, plan, book.clone())?,
                    plan.view(),
                ))));
                Ok((book, restore, dhcp, dns))
            })();
        let (book, restore, dhcp, dns) = match loaded {
            Ok(value) => value,
            Err(error) => return Err(self.start_failed_before_bind(error, lease_lock)),
        };

        // P0-4: reserve the sockets **before** any NAT/sysctl write. A DHCP port
        // that is already taken is a retryable fact about the host, so a failure
        // here owns nothing at all: no `ip_forward` write, no record, no lease
        // book. DNS is a separate failure domain: its bind failure arrives in the
        // summary with the DHCP socket bound, so there is no `stop` on the DHCP
        // failure path and no recovery debt on the DNS one.
        let handlers = LanHandlers {
            dhcp: dhcp.clone(),
            dns: dns.clone(),
            dhcp_bind: plan.dhcp_bind(),
            dns_bind: plan.dns_listen(),
        };
        let bind = match self.dependencies.runtime.bind(handlers) {
            Ok(summary) => summary,
            Err(error) => return Err(self.bind_failed(error, lease_lock)),
        };
        // A DNS bind failure must not abandon the bound DHCP socket: the summary
        // says whether a resolver is actually listening, and the DHCP service is
        // told before activation so no reply can advertise an unbound resolver.
        if let Some(failure) = &bind.dns_error {
            tracing::warn!(
                role = failure.role,
                address = %failure.address,
                error = %failure.message,
                "LAN DNS did not bind; DHCP continues without advertising a resolver"
            );
        }
        dhcp.set_dns_advertised(bind.dns.is_some());
        let nat = match self.dependencies.nat.apply() {
            Ok(status) => status,
            // The sockets are bound but NAT may be partly owned. Unbind first (no
            // packet is forwarded for sockets that are gone), then let the backend
            // release whatever it took. A confirmed cleanup is a retryable
            // `Stopped` failure; only an unconfirmable one becomes `需恢复` and
            // keeps the guard so no other gateway adopts-or-deletes residue.
            Err(error) => return Err(self.unwind_start(error, lease_lock, None)),
        };
        // Only now, with NAT applied and its records written, does the runtime begin
        // serving on the reserved sockets. An activation failure unwinds both halves
        // exactly like an apply failure.
        if let Err(error) = self.dependencies.runtime.activate() {
            return Err(self.unwind_start(error, lease_lock, None));
        }
        // Publish the resources before the phase: a concurrent `status` then sees
        // either `Starting` with no book or `Running` with the real book, never
        // `Running` with an empty one. A lock failure here is a partial start, so
        // it unwinds like one instead of returning a bare error over live sockets.
        let published = (|| -> Result<(), Error> {
            *self.book.lock().map_err(lock_error)? = Some(book);
            *self.dhcp.lock().map_err(lock_error)? = Some(dhcp);
            *self.dns.lock().map_err(lock_error)? = Some(dns.clone());
            Ok(())
        })();
        if let Err(error) = published {
            return Err(self.unwind_start(error, lease_lock, Some("lan_publish_failed")));
        }
        // Ownership is settled: park the guard before publishing `Running` so a
        // reader never sees a running slice whose lock this service does not
        // hold, and hold it until a `stop` confirms the release.
        self.park_lock(lease_lock);
        let mut inner = self.lock_inner()?;
        inner.phase = Phase::Running;
        inner.reason = match &bind.dns_error {
            // The slice is serving DHCP and forwarding; only DNS is absent. The
            // word stays `运行中`, and the reason + `dns_bind_error` say what is
            // missing so a reader cannot mistake this for a full start.
            Some(failure) => format!("lan_running_dns_bind_failed: {}", failure.message),
            None => "lan_running".into(),
        };
        inner.nat = Some(nat);
        inner.bind = Some(bind.clone());
        inner.dns_bind_error = bind.dns_error;
        inner.restore = restore;
        inner.book_opened = true;
        drop(inner);
        let status = self.status()?;
        dns.snapshot().activate_projection();
        Ok(status)
    }

    /// A start failure that happened before any kernel state was taken: the phase
    /// stays `Stopped`, the cause is named, and the lease guard is released.
    ///
    /// The error keeps the backend's own kind, so a classified fact (a corrupt
    /// lease file, a plan mismatch) is not flattened into a generic start failure.
    fn start_failed_before_bind(&self, error: Error, lease_lock: LeaseLock) -> Error {
        let reason = format!(
            "{}: {}",
            error.kind().unwrap_or("lan_start"),
            error.message()
        );
        if let Ok(mut inner) = self.lock_inner() {
            inner.phase = Phase::Stopped;
            inner.reason = reason;
            inner.nat = self.plan.as_ref().map(|_| self.dependencies.nat.status());
            inner.bind = None;
            inner.dns_bind_error = None;
            inner.book_opened = false;
        }
        drop(lease_lock);
        Error::new("lan_start", error.message()).with_kind(error.kind().unwrap_or("lan_start"))
    }

    /// A socket bind failure: the role and address are in the message, the slice
    /// stays `Stopped`, and nothing was owned — so it is retryable without repair.
    fn bind_failed(&self, error: Error, lease_lock: LeaseLock) -> Error {
        let reason = format!("bind_failed: {}", error.message());
        if let Ok(mut inner) = self.lock_inner() {
            inner.phase = Phase::Stopped;
            inner.reason = reason;
            inner.nat = self.plan.as_ref().map(|_| self.dependencies.nat.status());
            inner.bind = None;
            inner.dns_bind_error = None;
            inner.book_opened = false;
        }
        drop(lease_lock);
        Error::new("lan_start", error.message()).with_kind(error.kind().unwrap_or("bind_failed"))
    }

    /// Unwinds a start that failed after sockets and/or NAT were taken.
    ///
    /// Order: unbind first, then release NAT (the reverse of acquisition), so no
    /// packet is forwarded for sockets that are gone. Cleanup is *confirmed* from
    /// three observations — unbind succeeded, the backend owns nothing, and this
    /// slice owes no restore debt on either record half. A confirmed cleanup is a
    /// retryable `Stopped` failure and the guard is dropped; only an unconfirmable
    /// one keeps the guard and `需恢复`, because another gateway must not
    /// adopt-or-delete what this attempt may still hold.
    ///
    /// `label` names a phase-specific failure (the publish step); otherwise the
    /// reason starts with the error's own kind, so a live foreign owner still reads
    /// `forwarding_foreign:` and a capability gap `nat_unavailable:`.
    fn unwind_start(&self, error: Error, lease_lock: LeaseLock, label: Option<&str>) -> Error {
        let unbind = self.dependencies.runtime.stop();
        let cleanup = self.dependencies.nat.remove();
        let observed = self.dependencies.nat.status();
        let confirmed = unbind.is_ok()
            && cleanup.is_ok()
            && !observed.owned
            && !self.dependencies.nat.forwarding_owns_restore_debt()
            && !self.dependencies.nat.source_validation_owns_restore_debt();
        let detail = match label {
            Some(label) => format!("{label}: {}", error.message()),
            None => format!(
                "{}: {}",
                error.kind().unwrap_or("lan_start"),
                error.message()
            ),
        };
        let kind = error.kind().unwrap_or("lan_start");
        if confirmed {
            if let Ok(mut inner) = self.lock_inner() {
                inner.phase = Phase::Stopped;
                inner.reason = detail;
                inner.nat = Some(observed);
                inner.bind = None;
                inner.dns_bind_error = None;
                inner.book_opened = false;
            }
            drop(lease_lock);
            return Error::new("lan_start", error.message()).with_kind(kind);
        }
        let reason = format!(
            "{detail}; cleanup unconfirmed: unbind={} nat={} owned={} pending={}/{}",
            unbind
                .as_ref()
                .err()
                .map(|failure| failure.kind().unwrap_or("stop_failed"))
                .unwrap_or("ok"),
            cleanup
                .as_ref()
                .err()
                .map(|failure| failure.kind().unwrap_or("nat_error"))
                .unwrap_or("ok"),
            observed.owned,
            self.dependencies.nat.forwarding_owns_restore_debt(),
            self.dependencies.nat.source_validation_owns_restore_debt(),
        );
        if let Ok(mut inner) = self.lock_inner() {
            inner.phase = Phase::NeedsRecovery;
            inner.reason = reason;
            inner.nat = Some(observed);
            inner.bind = None;
            inner.dns_bind_error = None;
            inner.book_opened = false;
        }
        // Whatever may still be owned must not be adopted-and-deleted by the next
        // gateway, so the guard stays parked.
        self.park_lock(lease_lock);
        Error::new("lan_start", error.message()).with_kind(kind)
    }

    /// The named refusal a capability gap produces, or `None` when the backend can
    /// act on this host and plan.
    ///
    /// Two kinds of gap are folded here because both are facts about the plan or the
    /// host **before** anything was owned, and both must leave the slice `已停用`
    /// with a named reason rather than `需恢复`:
    ///
    /// * [`crate::lan::NAT_UNAVAILABLE`] — the configured backend cannot act here.
    /// * the reverse-path capability refusal (`source_validation_unknown_interface`)
    ///   — the named ingress does not exist in the namespace, so there is nothing
    ///   to make strict. An overriding `conf.all.rp_filter = 2` is deliberately not
    ///   here: `apply` tolerates it by writing nothing and the status reports
    ///   `strict=false` with `source_validation_override`, so the gateway still
    ///   forwards instead of refusing startup.
    ///
    /// The second used to surface from `NatController::apply`, which meant `start`
    /// created `ip_forward` and its record, unwound them, and then reported `需恢复`
    /// over a slice that never ran and owes nothing. The preflight is read-only, so
    /// consulting it here costs one `/proc` read per configured ingress on a path
    /// that is about to write sysctls anyway.
    fn backend_gap(&self) -> Option<Error> {
        match self.dependencies.nat.availability() {
            NatAvailability::Available => {}
            NatAvailability::Unavailable { why } => return Some(self.unavailable_gap(why)),
        }
        self.dependencies.nat.capability_refusal()
    }

    /// The [`crate::lan::NAT_UNAVAILABLE`] wording for a backend that cannot act.
    fn unavailable_gap(&self, why: &str) -> Error {
        Error::new(
            "lan_start",
            format!("LAN forwarding unavailable on this host or plan ({why})"),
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
    /// resource (and the durable forwarding baseline) behind with no process holding
    /// them. Such a stop must **release** that residue, not answer `已停用` over a
    /// live masquerade resource — which is what [`LanService::stop_stopped`] does.
    pub fn stop(&self) -> Result<LanStatus, Error> {
        let _transaction = self.begin()?;
        self.stop_locked()
    }

    /// Process shutdown may release only a lease acquired by this instance.
    /// Unlike an explicit operator stop, it must never recover unrelated state.
    pub fn shutdown(&self) -> Result<(), Error> {
        let _transaction = self.begin()?;
        if self.lease_slot().is_none() {
            return Ok(());
        }
        self.stop_locked().map(|_| ())
    }

    fn stop_locked(&self) -> Result<LanStatus, Error> {
        // The phase guard is scoped so it is always released before `status()`
        // runs. `std::sync::Mutex` is not reentrant: holding it across a call
        // that re-locks `inner` deadlocks instead of stopping.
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
        inner.dns_bind_error = None;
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
    /// and whose phase was then re-read as `Stopped` — may leave owned resources
    /// or unrestored sysctls. Reacquire the lock before attempting cleanup.
    fn stop_stopped(&self) -> Result<LanStatus, Error> {
        let Some(plan) = self.plan.as_ref() else {
            // A disabled slice owns no NAT, so there is nothing to observe.
            self.release_lock();
            return self.status();
        };
        let observed = self.dependencies.nat.status();
        // A partial cleanup may leave either baseline after the resource is gone.
        // Only baselines this slice *owns* are its cleanup debt: a record it cannot
        // prove it may act on is reported by `status` and left untouched, never
        // adopted or deleted on the way out (P0-5).
        let pending = self.dependencies.nat.forwarding_owns_restore_debt()
            || self.dependencies.nat.source_validation_owns_restore_debt();
        if !observed.owned && !pending {
            // Nothing of ours is in the kernel. Forwarding alone never proves
            // ownership, so a foreign or absent resource with no
            // recorded baseline stays a no-op however the sysctl reads.
            self.release_lock();
            return self.status();
        }
        let lease_lock = match self.acquire_lease_lock(plan) {
            Ok(lock) => lock,
            // A lock this process cannot take means the slice is someone else's
            // right now. An owned resource is then a *live* gateway's, and deleting
            // it is the interleaving the lock exists for, so this stop is
            // `需恢复` and mutates nothing. With no owned resource, whatever the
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
        inner.dns_bind_error = None;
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
    /// A running service whose NAT has disappeared is drift: the
    /// status flips to `需恢复` with a `nat_drift:` reason. A `Stopped` service
    /// whose kernel state still shows an owned resource is the mirror image — a
    /// predecessor's residue — and reports `需恢复` with `nat_residual:` instead of
    /// `已停用`. Both are the same rule: a state word is never allowed to claim a
    /// resource this gateway is not sure it released. Every other field is still
    /// observed so a reader never sees an empty lease summary pretending to be the
    /// whole truth.
    ///
    /// The residue under `Stopped` is deliberately **two** observations, exactly
    /// like [`LanService::stop_stopped`]: an owned resource, or a recorded
    /// forwarding baseline this slice still owes a restore for. The second one is
    /// invisible to a resource read — a predecessor can enable forwarding and then
    /// lose its resource (an operator deleted it, or its own failed readback rolled
    /// it back) — so reading only `nat.owned` would report `已停用` while
    /// `net.ipv4.ip_forward` is still on and the namespace's forwarding record
    /// (`lan.forwarding-state-path`) still names this slice and the value that
    /// belongs back. `forwarding_restore_pending()` also
    /// answers `true` for a baseline file that cannot be read or whose content is
    /// not `0`/`1`: "cannot read the record" is not "there is no record", and a
    /// corrupt record is a debt this gateway must not silently drop.
    pub fn status(&self) -> Result<LanStatus, Error> {
        let now = self.dependencies.clock.now_seconds();
        let (phase, stored_reason, stored_nat, stored_dns_error, restore, book_opened) = {
            let inner = self.lock_inner()?;
            (
                inner.phase,
                inner.reason.clone(),
                inner.nat.clone(),
                inner.dns_bind_error.clone(),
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
        //
        // P0-5: only a baseline **this slice owns** is a residue it owes a restore
        // for. A record it cannot prove it may act on is reported by the NAT
        // observation (`restore_pending` + path) and is not a reason to call a
        // clean stop `需恢复`: this slice wrote nothing and has nothing to put
        // back.
        let forwarding_pending = self.plan.is_some()
            && phase == Phase::Stopped
            && self.dependencies.nat.forwarding_owns_restore_debt();
        // The third namespace half, read under the same guard: a `Stopped` slice
        // whose reverse-path record still names it owes a real restore, and
        // `已停用` would answer for a sysctl this gateway may still be holding.
        let source_validation_pending = self.plan.is_some()
            && phase == Phase::Stopped
            && self.dependencies.nat.source_validation_owns_restore_debt();
        let nat = if self.plan.is_some() {
            match (phase, observed_nat) {
                (Phase::Running | Phase::NeedsRecovery, Some(observed)) => Some(observed),
                (_, observed) => observed.or(stored_nat),
            }
        } else {
            None
        };
        let (state, reason) = match (phase, nat.as_ref()) {
            // A running slice whose forwarding is not `运行中` is drift — **except**
            // when the NAT observation reports an unprovable record: this slice then
            // owns no forwarding to have lost, `ip_forward` may legitimately still be
            // 0 (nothing was written), and the record is reported as `restore_pending`
            // with its path rather than as a recovery debt. The slice is serving
            // DHCP/DNS and is `运行中`; the NAT block carries the named gap.
            (Phase::Running, Some(observed))
                if observed.state != "运行中"
                    && !((observed.restore_pending
                        || observed.source_validation_restore_pending)
                        && !observed.owned) =>
            {
                ("需恢复", format!("nat_drift: {}", observed.reason))
            }
            // A stopped slice is only `已停用` when it can positively show that
            // nothing of ours is left. Three observations make that impossible,
            // and all of them are recovery, not "already clean":
            //
            // * an owned resource — the residue a predecessor left when it died
            //   between `apply` and `remove`;
            // * unreadable state requires recovery even if ownership is uncertain.
            (Phase::Stopped, Some(observed)) if observed.owned || observed.state == "需恢复" => {
                (
                    "需恢复",
                    format!("nat_residual: {}; last={stored_reason}", observed.reason),
                )
            }
            // Forwarding may still need restoration after NAT cleanup.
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
        let (plan, dns) = self.dns_status()?;
        Ok(LanStatus {
            schema_version: 1,
            captured_at: crate::observation::captured_at(),
            source_revision: crate::observation::SOURCE_REVISION.into(),
            state,
            reason,
            plan,
            nat,
            dhcp: self.counters()?,
            dns,
            dns_bind_error: stored_dns_error,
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

    fn dns_status(&self) -> Result<(Option<LanPlanView>, DnsCounters), Error> {
        let dns = self.dns.lock().map_err(lock_error)?.clone();
        if let Some(dns) = dns {
            let (forwarder, plan) = dns.0.lock().map_err(lock_error)?.clone();
            Ok((Some(plan), forwarder.counters()))
        } else {
            Ok((
                self.plan.as_ref().map(LanPlan::view),
                DnsCounters::default(),
            ))
        }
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
    /// accident would let a second gateway adopt and delete a live resource, which
    /// is the whole failure this lock exists to prevent. Recovering the slot is
    /// therefore strictly safer than propagating the poison. No contract test
    /// covers this: the slot is private and poisoning it requires a panic inside
    /// the service itself.
    fn lease_slot(&self) -> MutexGuard<'_, Option<LeaseLock>> {
        self.lease_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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

fn check_dns_reload(original: &Config, next: &Config) -> Result<(), Error> {
    let mut allowed = original.clone();
    allowed.dns.upstreams.clone_from(&next.dns.upstreams);
    allowed
        .dns
        .learned_devices
        .clone_from(&next.dns.learned_devices);
    allowed.dns.awaiting_lease = next.dns.awaiting_lease;
    allowed
        .lan
        .dns_upstreams
        .clone_from(&next.lan.dns_upstreams);
    if allowed != *next {
        return Err(
            Error::new("lan_dns", "non-upstream settings changed; restart LAN")
                .with_kind("lan_dns_restart_required"),
        );
    }
    Ok(())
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
#[cfg(test)]
#[test]
fn live_dns_keeps_inflight_snapshot_and_routes_new_queries_to_new_counters() {
    let mut config = Config::parse(
        r#"
schema 1
management { listen "127.0.0.1:8080"; token "0123456789abcdef0123456789abcdef" }
dns { upstream "192.0.2.53:53" }
lan {
    enabled #true
    interface "eth1"
    address "10.14.0.1/24"
    pool-start "10.14.0.100"
    pool-end "10.14.0.110"
    lease-path "/run/loimi/leases.toml"
}
"#,
    )
    .unwrap();

    let build = |config: &Config| {
        let plan = LanPlan::from_config(config).unwrap().unwrap();
        (
            Arc::new(DnsService::new(config, &plan).unwrap()),
            plan.view(),
        )
    };
    let handler = LiveDns(Mutex::new(build(&config)));
    let old = handler.snapshot();
    let original = config.clone();
    config.dns.upstreams = vec!["192.0.2.54:53".parse().unwrap()];
    assert!(check_dns_reload(&original, &config).is_ok());
    let mut changed = config.clone();
    changed.lan.dns_listen = Some("10.14.0.1:5353".parse().unwrap());
    assert_eq!(
        check_dns_reload(&original, &changed).unwrap_err().kind(),
        Some("lan_dns_restart_required")
    );
    let (next, view) = build(&config);
    handler.replace(next, view).unwrap();
    let _ = handler.handle_query(DnsTransport::Udp, &[]);
    assert_eq!(old.counters().rejected, 0);
    assert_eq!(handler.snapshot().counters().rejected, 1);
}
