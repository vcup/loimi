//! Management surface for the LAN slice.
//!
//! `loimi-core::lan::LanService` owns the lifecycle; this module owns the
//! *management* contract on top of it and nothing else:
//!
//! * `GET  /api/v1/lan/status`  – `LanStatus` verbatim (state word, reason, plan,
//!   NAT, DHCP/DNS counters, lease summary).
//! * `GET  /api/v1/lan/config`  – a **read-only** projection of the plan. There
//!   is no write verb: LAN configuration is file-owned (`loimi.kdl`), and
//!   exposing a PUT here would create a second, unvalidated configuration owner.
//! * `GET  /api/v1/lan/leases`  – read-only lease evidence.
//! * `POST /api/v1/lan/start`   – lifecycle start.
//! * `POST /api/v1/lan/stop`    – lifecycle stop.
//!
//! Three invariants are enforced here rather than in `loimi-core`:
//!
//! 1. **No rewriting of core evidence.** `state`/`reason` reach the operator
//!    exactly as `LanService` produced them; this layer only *projects* (adds
//!    `enabled`, strips the duplicated MAC field). In particular a configured
//!    but never-started slice reports `已停用` with `lan_disabled`, which is
//!    `LanService`'s initial reason — see `LAN_STOPPED_REASON_NOTE`.
//! 2. **Read-only lease privacy.** The lease surface is `GET` only, bearer-token
//!    gated, and never carries a writable knob. It exposes the opaque `client`
//!    key plus `address`/`state`/`hostname`/timestamps; the duplicate raw `mac`
//!    field is dropped so a reader cannot mistake a hardware address for an
//!    authorization token (there is no per-MAC authorization in this slice).
//! 3. **A lifecycle timeout is an unknown outcome, never a failure.** `start`
//!    and `stop` mutate kernel and filesystem state through seams that a
//!    request timeout cannot cancel: the blocking task keeps running after the
//!    HTTP request gave up. Reporting that as `failed` would invite the operator
//!    to retry a call that may already have taken effect, so a timed-out
//!    lifecycle call answers `503 lan_outcome_unknown` and names
//!    [`LAN_STATUS_PATH`] as the only way to learn what happened. While such a
//!    call is still in flight a second one is refused (`lifecycle_busy`) rather
//!    than queued behind it — `loimi-core` would otherwise serialize the retry
//!    and report a *later* outcome for it, hiding that the first call is still
//!    the one deciding the slice's state.

use crate::api::ApiError;
use loimi_core::{
    ComponentStatus, Error,
    config::Config,
    lan::{
        BindingView, DhcpCounters, DnsCounters, LanDependencies, LanPlan, LanService, LanStatus,
        LeaseSummary, TomlLeaseStore,
    },
    observation::{SOURCE_REVISION, captured_at},
};
use serde_json::{Value, json};
use std::sync::Arc;

/// Why a configured-but-stopped slice still reports core's `lan_disabled`.
///
/// `LanService` initialises its phase to `Stopped` with that reason and this
/// layer must not rewrite it. It means "the LAN service is not running"; the
/// authoritative answer to "is this slice configured" is `enabled` on
/// `GET /api/v1/lan/config` (and the presence of the `lan` status component).
pub const LAN_STOPPED_REASON_NOTE: &str =
    "configured-but-stopped slices report LanService's initial reason verbatim";

/// Read-only plan projection plus the lifecycle handle.
pub struct LanSurface {
    plan: Option<LanPlan>,
    service: Option<LanService>,
    /// Which lifecycle call this surface has unanswered. See [`LifecycleGate`].
    gate: Arc<LifecycleGate>,
    /// How long one seam call may take before the request owes an answer it
    /// does not have. Defaults to [`LAN_CALL_TIMEOUT`]; a test or a deployment
    /// that wants a different bound sets it once, here, instead of the const.
    deadline: std::time::Duration,
}

impl LanSurface {
    /// Builds the surface. A configured slice that cannot be constructed is a
    /// named failure (`config_lan`, …) rather than a management endpoint that
    /// silently pretends the slice is absent.
    pub fn new(config: &Config) -> Result<Self, Error> {
        let mut effective = config.clone();
        effective.lan.tcx_order = match crate::api::tcx::desired(config) {
            Ok(order) => order,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "cannot read private TCX order; using configured order"
                );
                config.lan.tcx_order
            }
        };
        let source = config.clone();
        let fallback_order = config.lan.tcx_order;
        let config = &effective;
        let plan = LanPlan::from_config(config).map_err(|error| {
            // `LanConfig::validate` names the stage but not a kind; a management
            // surface owes its clients a `kind` so they can classify the failure
            // without parsing the message.
            if error.kind().is_some() {
                error
            } else {
                error.with_kind("invalid_lan_config")
            }
        })?;
        let service = match plan.as_ref() {
            Some(plan) => Some(LanService::new(
                config,
                LanDependencies {
                    runtime: Arc::new(loimi_core::lan::SocketLanRuntime::new()),
                    nat: loimi_core::lan::backend::nat_controller_with_order(plan, move || {
                        match crate::api::tcx::desired(&source) {
                            Ok(order) => Ok(order),
                            Err(error) => {
                                tracing::warn!(
                                    %error,
                                    "cannot read private TCX order; using configured order"
                                );
                                Ok(fallback_order)
                            }
                        }
                    })?,
                    leases: Arc::new(TomlLeaseStore::new(plan.lease_path())),
                    clock: Arc::new(loimi_core::lan::SystemClock),
                },
            )?),
            None => None,
        };
        Ok(Self {
            plan,
            service,
            gate: Arc::new(LifecycleGate::default()),
            deadline: LAN_CALL_TIMEOUT,
        })
    }

    /// Builds a surface over injected seams.
    ///
    /// Production wires them in [`LanSurface::new`]; this constructor exists so
    /// the management contract can be exercised over a seam that deliberately
    /// blocks, which is how the unknown-outcome path is reachable without a
    /// wedged gateway. It validates the config exactly like `new`, so an
    /// injected seam cannot smuggle in a configuration the API would refuse.
    pub fn with_dependencies(
        config: &Config,
        plan: Option<LanPlan>,
        service: Option<LanService>,
    ) -> Result<Self, Error> {
        config.validate().map_err(|error| {
            if error.kind().is_some() {
                error
            } else {
                error.with_kind("invalid_lan_config")
            }
        })?;
        Ok(Self {
            plan,
            service,
            gate: Arc::new(LifecycleGate::default()),
            deadline: LAN_CALL_TIMEOUT,
        })
    }

    /// Overrides the per-call deadline. Only the bound changes; a call past it
    /// is still an unknown outcome rather than a failure.
    pub fn with_deadline(mut self, deadline: std::time::Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// The per-call deadline this surface applies.
    pub fn deadline(&self) -> std::time::Duration {
        self.deadline
    }

    /// The gate that keeps at most one unanswered lifecycle call at a time.
    pub fn gate(&self) -> Arc<LifecycleGate> {
        self.gate.clone()
    }

    pub fn enabled(&self) -> bool {
        self.plan.is_some()
    }

    /// Status for the disabled slice: the same shape as an enabled one, with a
    /// zeroed pool and no plan, so a reader needs no branch to render it.
    fn disabled_status(&self) -> LanStatus {
        LanStatus {
            schema_version: 1,
            captured_at: captured_at(),
            source_revision: SOURCE_REVISION.into(),
            state: "已停用",
            reason: "lan_disabled".into(),
            plan: None,
            nat: None,
            dhcp: DhcpCounters::default(),
            dns: DnsCounters::default(),
            dns_bind_error: None,
            leases: LeaseSummary::default(),
            restored: 0,
            book_opened: false,
        }
    }

    pub fn status(&self) -> Result<LanStatus, Error> {
        match self.service.as_ref() {
            Some(service) => service.status(),
            None => Ok(self.disabled_status()),
        }
    }

    /// `GET /api/v1/lan/config`: plan projection only. Reading it never opens
    /// the lease book or changes network state.
    pub fn config(&self) -> Result<Value, Error> {
        Ok(json!({
            "schema_version": 1,
            "captured_at": captured_at(),
            "source_revision": SOURCE_REVISION,
            "enabled": self.enabled(),
            "state": if self.enabled() { "configured" } else { "disabled" },
            "plan": self.plan.as_ref().map(LanPlan::view),
        }))
    }

    /// `GET /api/v1/lan/leases`: read-only, privacy-reduced lease evidence.
    ///
    /// `opened` is `LanStatus::book_opened` verbatim — core's own fact about
    /// whether this service currently owns the book. It distinguishes "no lease
    /// book exists" from "the book is empty" without re-deriving the answer from
    /// a lifecycle word: `需恢复` covers both a started-and-broken slice (book
    /// still owned) and a start that failed before opening one, so a word match
    /// would claim an open book that was never opened, or hide one that was.
    ///
    /// When the book is closed, core already reports the **configured pool** as
    /// `capacity` with zeroed counts, because the pool size is a configuration
    /// fact and `0` would read as an exhausted pool. This surface republishes
    /// that summary unchanged rather than rebuilding it, so there is exactly one
    /// place that decides what a closed book reports.
    pub fn leases(&self) -> Result<Value, Error> {
        let (opened, summary, bindings) = match self.service.as_ref() {
            Some(service) => {
                let status = service.status()?;
                (status.book_opened, status.leases, service.leases()?)
            }
            None => (false, self.disabled_status().leases, Vec::new()),
        };
        Ok(json!({
            "schema_version": 1,
            "captured_at": captured_at(),
            "source_revision": SOURCE_REVISION,
            "enabled": self.enabled(),
            "opened": opened,
            "summary": summary,
            "leases": bindings.iter().map(lease_view).collect::<Vec<_>>(),
        }))
    }

    pub fn start(&self) -> Result<LanStatus, Error> {
        match self.service.as_ref() {
            Some(service) => service.start(),
            None => Err(
                Error::new("lan_start", "LAN slice is disabled in configuration")
                    .with_kind("lan_disabled"),
            ),
        }
    }

    pub(crate) fn reload_dns(&self, config: &Config) -> Result<(), Error> {
        self.service
            .as_ref()
            .ok_or_else(|| Error::new("lan_dns", "LAN is disabled"))?
            .reload_dns(config)
    }

    pub(crate) fn shutdown(&self) -> Result<(), Error> {
        self.service.as_ref().map_or(Ok(()), LanService::shutdown)
    }

    pub fn stop(&self) -> Result<LanStatus, Error> {
        match self.service.as_ref() {
            Some(service) => service.stop(),
            None => Ok(self.disabled_status()),
        }
    }

    /// Status component for `GET /api/v1/status`.
    ///
    /// Returns `None` when `lan` is not configured: an unconfigured service is
    /// not "healthy", and listing it as `已停用` would let the overview page
    /// count a slice the operator never enabled.
    ///
    /// When configured, the component state is a projection into the closed L1
    /// vocabulary, and every step of it is decided from core evidence — no word
    /// is invented here:
    ///
    /// | observed | L1 |
    /// | --- | --- |
    /// | core `运行中` and the pool can still admit a client | `运行中` |
    /// | core `运行中` but `leases.free == 0` (`lan_pool_exhausted`) | `降级` |
    /// | core `运行中` with `dns_bind_error` (`lan_dns_bind_failed`) | `降级` |
    /// | core `需恢复` | `需恢复` |
    /// | core `已停用` | `已停用` |
    /// | status unobservable (lock/worker error) | `未知` |
    ///
    /// `降级` is an upper-layer judgement, which the core design deliberately
    /// leaves to this aggregation: a running gateway that cannot hand out a
    /// lease is up but not serving. `已停用` stays `已停用` (they are different
    /// main actions), and a foreign word never leaks upward.
    pub fn component(&self) -> Result<Option<ComponentStatus>, Error> {
        if !self.enabled() {
            return Ok(None);
        }
        let observed_at = captured_at();
        let status = match self.status() {
            Ok(status) => status,
            Err(error) => {
                return Ok(Some(ComponentStatus {
                    id: "lan",
                    name: "LAN",
                    state: "未知",
                    reason: format!(
                        "lan_status_unavailable: {} ({})",
                        error.message(),
                        error.kind().unwrap_or("lan_status")
                    ),
                    observed_at,
                }));
            }
        };
        let (state, reason) = component_state(&status);
        Ok(Some(ComponentStatus {
            id: "lan",
            name: "LAN",
            state,
            reason,
            observed_at,
        }))
    }
}

/// Projects one [`LanStatus`] onto `(L1 word, reason)`.
///
/// The only word this layer adds is `降级`: a running slice whose pool cannot
/// admit another client or whose DNS listener did not bind. Core keeps the
/// lifecycle word `运行中` because DHCP and forwarding are serving, and names
/// the DNS gap beside it; the projection surfaces that gap as `降级` so an
/// operator cannot read a DNS-less gateway as fully healthy. Everything else is
/// core's own lifecycle word, and an unreachable word becomes `未知` rather
/// than leaking a foreign word upward.
fn component_state(status: &LanStatus) -> (&'static str, String) {
    match l1_state(status.state) {
        "运行中" if status.leases.free == 0 || status.dns_bind_error.is_some() => {
            let mut reasons = Vec::new();
            if let Some(failure) = &status.dns_bind_error {
                reasons.push(format!("lan_dns_bind_failed: {}", failure.message));
            }
            if status.leases.free == 0 {
                reasons.push(format!(
                    "lan_pool_exhausted: {} of {} addresses are leased",
                    status.leases.capacity, status.leases.capacity
                ));
            }
            ("降级", reasons.join("; "))
        }
        state => (state, status.reason.clone()),
    }
}

/// Maps a core LAN lifecycle word onto the closed L1 vocabulary. Unreachable
/// words still map to `未知` instead of leaking a foreign word upward.
fn l1_state(state: &'static str) -> &'static str {
    match state {
        "运行中" => "运行中",
        "已停用" => "已停用",
        "需恢复" => "需恢复",
        _ => "未知",
    }
}

/// Lease projection: keeps the operator-facing facts, drops the duplicated raw
/// MAC field. `client` is the DHCP hardware address formatted as a lease key and
/// is documented as such; it is *not* an authorization credential.
fn lease_view(binding: &BindingView) -> Value {
    json!({
        "client": binding.client,
        "address": binding.address,
        "state": binding.state,
        "hostname": binding.hostname,
        "expires_at": binding.expires_at,
        "seconds_remaining": binding.seconds_remaining,
    })
}

/// Upper bound for one LAN seam call. A sysctl read and a socket bind are
/// all fast on a healthy gateway; a call that exceeds this is a hung seam, not a
/// slow one, and must be surfaced instead of holding a management request open.
pub const LAN_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The only endpoint that answers "what did that timed-out call do?".
///
/// A timed-out `start`/`stop` cannot be cancelled: the blocking task keeps
/// running and may still settle the slice's phase. Naming this path in the
/// failure envelope is what lets an operator (or a script) learn the outcome
/// instead of retrying a mutation that may already have happened.
pub const LAN_STATUS_PATH: &str = "/api/v1/lan/status";

/// Stage of a lifecycle call whose outcome is unknown because the request timed
/// out. Distinct from `lan_timeout`, which describes a read: no mutation is in
/// flight for a read, so a retry there is safe.
pub const LAN_OUTCOME_UNKNOWN: &str = "lan_outcome_unknown";

/// The one named operator action a wedged lifecycle worker leaves.
///
/// `start`/`stop` run on a blocking thread that nothing in this slice can
/// cancel: no timeout, signal handler or supervisor hook stops it, and no
/// mechanism notices that it never answered and retries it on the operator's
/// behalf. When the gate stays held (a `lifecycle_busy` that survives a status
/// read, or an `outcome_unknown` whose read never moves), the only remaining
/// exit is to end the process that owns the worker — `restart_process`. It is
/// named here so the envelope, the CLI and the WebUI publish the same word
/// instead of each inventing one: an operator who reads "retry" or "self-heal
/// pending" would wait for recovery that this slice cannot deliver.
///
/// Restart is not a retry of the verb. The process exit releases the lease lock
/// and ends the unanswered call, so the slice is left `已停用` (or `需恢复` when
/// the worker died owning kernel state) and the next `start` decides afresh.
pub const LAN_OPERATOR_ACTION: &str = "restart_process";

/// Why [`LAN_OPERATOR_ACTION`] is the only action, in the gateway's own words.
///
/// An envelope that named an action without saying why would read like advice;
/// this states the boundary the operator is being handed: the blocking work is
/// uncancellable, so waiting and retrying cannot make progress, and the process
/// restart (not a second `start`/`stop`) is what releases the wedged worker.
pub const LAN_OPERATOR_ACTION_NOTE: &str = "this slice cannot cancel the blocking lifecycle worker or repair it on its own: waiting or retrying start/stop cannot settle this call, and ending the process that owns the worker (restart_process) is the only remaining exit";

/// The same boundary stated for a `409 lifecycle_busy`.
///
/// The refusal itself is not proof of a wedge: an earlier call that is merely
/// slow produces it too, and one that finishes releases the gate. This note says
/// what turns the refusal into the restart case instead of claiming it already
/// is: if the status read still reports the earlier call unanswered, the owner is
/// wedged and `restart_process` is the only exit — retrying `start`/`stop` cannot
/// be, because the gate does not queue calls and that worker cannot be cancelled.
pub const LAN_OPERATOR_ACTION_NOTE_BUSY: &str = "an earlier lifecycle call still owns this gate and cannot be cancelled from here: if the status read still reports it unanswered the owner is wedged, and ending the process that owns the worker (restart_process) is the only remaining exit — retrying start/stop is not";

/// Tracks the lifecycle calls the *API* has launched and not yet seen finish.
///
/// `LanService` serializes whole transactions behind its own mutex, so without
/// this guard a second `start` would simply queue behind a stopped-answering
/// first one and then report `already_started` — a *later* outcome attributed to
/// the wrong request, and the operator would never learn that the first call is
/// still running. Refusing the second call keeps one unanswered mutation at a
/// time, which is the only state this surface can describe honestly.
#[derive(Debug, Default)]
pub struct LifecycleGate {
    in_flight: std::sync::Mutex<Option<&'static str>>,
}

impl LifecycleGate {
    /// Claims the gate for `verb`, or reports which verb already holds it.
    fn enter(&self, verb: &'static str) -> Result<(), &'static str> {
        let mut slot = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match *slot {
            Some(held) => Err(held),
            None => {
                *slot = Some(verb);
                Ok(())
            }
        }
    }

    fn leave(&self) {
        let mut slot = self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = None;
    }

    /// Verb currently in flight, if any. Used by tests and by the refusal.
    pub fn in_flight(&self) -> Option<&'static str> {
        *self
            .in_flight
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// Runs a read-only surface call off the async reactor.
///
/// LAN reads may stat the lease file or join a socket thread;
/// none of that belongs on a reactor thread. The call is also bounded: a seam
/// that never returns (a deadlocked mutex) becomes a named
/// `lan_timeout` failure rather than a request that hangs until the client gives
/// up, so the operator learns which seam stalled. Repeating a *read* after a
/// timeout is safe, which is why this path keeps its own word.
pub async fn blocking<T, F>(surface: Arc<LanSurface>, work: F) -> Result<T, ApiError>
where
    F: FnOnce(&LanSurface) -> Result<T, Error> + Send + 'static,
    T: Send + 'static,
{
    let deadline = surface.deadline;
    let task = tokio::task::spawn_blocking(move || work(&surface));
    match tokio::time::timeout(deadline, task).await {
        Ok(joined) => joined
            .map_err(|error| {
                ApiError::internal("lan_worker", format!("LAN worker failed: {error}"))
            })?
            .map_err(ApiError::from_error),
        // A read leaves nothing behind, so repeating it after a timeout is safe:
        // this keeps its own word instead of claiming an unknown outcome.
        Err(_) => Err(ApiError::timeout(
            "lan_timeout",
            format!(
                "the LAN seam did not answer within {}s; the service may be wedged",
                deadline.as_secs_f32()
            ),
        )),
    }
}

/// Runs a mutating lifecycle call (`start`/`stop`) off the async reactor and
/// reports a timeout as an **unknown outcome**, not a failure.
///
/// Cancelling the `JoinHandle` would not stop the blocking task: it is already
/// past the point of no return during socket binds and lease writes. The
/// request therefore answers `503 lan_outcome_unknown` and names
/// [`LAN_STATUS_PATH`]; only a fresh status read can say whether the slice
/// started, stopped or needs recovery.
pub async fn lifecycle<T, F>(
    service: Arc<LanSurface>,
    gate: Arc<LifecycleGate>,
    verb: &'static str,
    work: F,
) -> Result<T, ApiError>
where
    F: FnOnce(&LanSurface) -> Result<T, Error> + Send + 'static,
    T: Send + 'static,
{
    let deadline = service.deadline;
    lifecycle_within(service, gate, verb, deadline, work).await
}

/// [`lifecycle`] with an explicit deadline, so the timeout path is reachable in
/// tests without waiting [`LAN_CALL_TIMEOUT`].
pub async fn lifecycle_within<T, F>(
    service: Arc<LanSurface>,
    gate: Arc<LifecycleGate>,
    verb: &'static str,
    deadline: std::time::Duration,
    work: F,
) -> Result<T, ApiError>
where
    F: FnOnce(&LanSurface) -> Result<T, Error> + Send + 'static,
    T: Send + 'static,
{
    if let Err(held) = gate.enter(verb) {
        return Err(ApiError::in_flight(
            LAN_OUTCOME_UNKNOWN,
            format!(
                "a `lan {held}` is still in flight; the slice's outcome is unknown until {} \
                 answers. Do not start another lifecycle call",
                LAN_STATUS_PATH
            ),
        ));
    }
    let worker_gate = gate.clone();
    let task = tokio::task::spawn_blocking(move || {
        // The gate is released by the worker, not by the request: on a timeout
        // the request returns while this closure keeps mutating, so releasing it
        // from the request side would either leak the gate forever or let a
        // retry run beside a call that is still deciding the slice's phase.
        let _guard = LifecycleGuard { gate: worker_gate };
        work(&service)
    });
    match tokio::time::timeout(deadline, task).await {
        Ok(joined) => joined
            .map_err(|error| {
                ApiError::internal("lan_worker", format!("LAN worker failed: {error}"))
            })?
            .map_err(ApiError::from_error),
        // The worker was not cancelled and is still running: its outcome is not
        // "failed", and no retry may be issued from here.
        Err(_) => Err(ApiError::unknown_outcome(
            LAN_OUTCOME_UNKNOWN,
            format!(
                "`lan {verb}` did not answer within {}s, so its outcome is unknown: it may still \
                 start or stop, and may still be running. Query {} and do not retry before it \
                 answers",
                deadline.as_secs_f32(),
                LAN_STATUS_PATH
            ),
        )),
    }
}

/// Releases the gate when the worker settles, whether it succeeded, failed or
/// outlived the request that launched it.
struct LifecycleGuard {
    gate: Arc<LifecycleGate>,
}

impl Drop for LifecycleGuard {
    fn drop(&mut self) {
        self.gate.leave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loimi_core::{
        config::{DnsConfig, LanConfig, ManagementConfig, NetworkConfig},
        lan::leases::BindingView,
    };
    use std::sync::Mutex;

    /// Built field by field instead of parsed, so a test can construct a config
    /// that `Config::parse` would already have rejected; the surface must refuse
    /// it on its own.
    fn config(lan: LanConfig) -> Config {
        Config {
            version: 1,
            management: ManagementConfig {
                listen: "127.0.0.1:9000".parse().unwrap(),
                token: "0123456789abcdef0123456789abcdef".into(),
                state_dir: None,
                public_url: None,
                tls: None,
            },
            dns: DnsConfig {
                upstreams: vec!["127.0.0.1:9".parse().unwrap()],
                timeout_ms: 500,
                ..Default::default()
            },
            network: NetworkConfig::default(),
            lan,
            wan: None,
            uplinks: Vec::new(),
            proxy: None,
        }
    }

    fn disabled_lan() -> LanConfig {
        LanConfig::default()
    }

    /// Fixture home for lease files that no test opens.
    ///
    /// `lan.lease-path` must be absolute (B6), so these fixtures cannot use a
    /// bare `lan-leases.toml` any more: a relative spelling is refused at the
    /// configuration stage, before the surface exists. The directory lives in the
    /// system temp dir and is never created by the surface — the tests below
    /// assert exactly that, so "reading the projection creates nothing" stays a
    /// real assertion instead of an accident of where the path points.
    fn api_scratch_dir() -> std::path::PathBuf {
        static BASE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        BASE.get_or_init(|| {
            std::env::temp_dir().join(format!("loimi-lan-api-{}", std::process::id()))
        })
        .clone()
    }

    /// A distinct absolute lease path per call, so two fixtures never share an
    /// identity (the lock is keyed by the spelling).
    fn unique_lease_path() -> std::path::PathBuf {
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        api_scratch_dir().join(format!("lan-leases-{unique}.toml"))
    }

    fn enabled_lan() -> LanConfig {
        LanConfig {
            enabled: true,
            interface: Some("eth1".into()),
            address: Some("10.9.0.1/24".into()),
            pool_start: Some("10.9.0.10".into()),
            pool_end: Some("10.9.0.20".into()),
            lease_path: unique_lease_path(),
            forwarding_state_path: Some(unique_state_path()),
            ..LanConfig::default()
        }
    }

    /// A fixture-private namespace record.
    ///
    /// The production default (`/run/loimi/forwarding.toml`) is one record for the
    /// whole namespace, so a test that used it would share that record with every
    /// other test — and, on an unprivileged host, fail on its permissions rather
    /// than on the contract. Each fixture therefore gets its own namespace, which is
    /// the same thing `unique_lease_path` does for the slice.
    fn unique_state_path() -> std::path::PathBuf {
        let mut name = unique_lease_path().into_os_string();
        name.push(".forwarding.toml");
        std::path::PathBuf::from(name)
    }

    use loimi_core::lan::{NatAvailability, NatController, NatStatus};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct NoBindRuntime;

    impl loimi_core::lan::LanRuntime for NoBindRuntime {
        fn start(
            &self,
            handlers: loimi_core::lan::LanHandlers,
        ) -> Result<loimi_core::lan::BindSummary, Error> {
            Ok(loimi_core::lan::BindSummary {
                dhcp: handlers.dhcp_bind,
                dns: Some(handlers.dns_bind),
                dns_error: None,
            })
        }

        fn stop(&self) -> Result<(), Error> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct TestBackend {
        fail_apply: bool,
        running: AtomicBool,
    }

    impl NatController for TestBackend {
        fn availability(&self) -> NatAvailability {
            NatAvailability::Available
        }
        fn status(&self) -> NatStatus {
            let running = self.running.load(Ordering::Relaxed);
            let state = if running { "运行中" } else { "已停用" };
            NatStatus::without_table(state, state.into(), false, None)
        }
        fn apply(&self) -> Result<NatStatus, Error> {
            if self.fail_apply {
                return Err(Error::new("nat_apply", "injected failure").with_kind("apply_failed"));
            }
            self.running.store(true, Ordering::Relaxed);
            Ok(self.status())
        }
        fn remove(&self) -> Result<NatStatus, Error> {
            self.running.store(false, Ordering::Relaxed);
            Ok(self.status())
        }
        fn forwarding_restore_pending(&self) -> bool {
            false
        }
    }

    fn test_surface(dir: &std::path::Path, nat: Arc<TestBackend>) -> LanSurface {
        let mut lan = enabled_lan();
        lan.lease_path = dir.join("leases.toml");
        lan.forwarding_state_path = Some(dir.join("forwarding.toml"));
        let config = config(lan);
        let plan = LanPlan::from_config(&config).unwrap().unwrap();
        let service = LanService::new(
            &config,
            LanDependencies {
                runtime: Arc::new(NoBindRuntime),
                nat,
                leases: Arc::new(TomlLeaseStore::new(plan.lease_path())),
                clock: Arc::new(loimi_core::lan::SystemClock),
            },
        )
        .unwrap();

        LanSurface {
            plan: Some(plan),
            service: Some(service),
            gate: Arc::new(LifecycleGate::default()),
            deadline: LAN_CALL_TIMEOUT,
        }
    }

    #[test]
    fn configured_slice_lists_as_a_component() {
        let dir = tempfile::tempdir().unwrap();
        let surface = test_surface(dir.path(), Arc::default());
        let component = surface.component().unwrap().expect("a component");
        assert_eq!(component.id, "lan");
        assert_eq!(component.name, "LAN");
        assert_eq!(component.state, "已停用");
        assert_eq!(component.reason, "lan_disabled");

        assert!(!component.observed_at.is_empty());
    }

    #[tokio::test]
    async fn failed_start_keeps_book_closed() {
        let dir = tempfile::tempdir().unwrap();
        let surface = test_surface(
            dir.path(),
            Arc::new(TestBackend {
                fail_apply: true,
                ..Default::default()
            }),
        );
        let error = surface.start().unwrap_err();
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("apply_failed"));
        let status = surface.status().unwrap();
        // A confirmed unwind returns to `已停用`: nothing is left owned, so the
        // slice owes no recovery and can be retried without repair.
        assert_eq!(status.state, "已停用", "{}", status.reason);
        assert!(
            status.reason.starts_with("apply_failed:"),
            "{}",
            status.reason
        );
        assert!(
            !status.book_opened,
            "the book was never published, so it is not owned"
        );
        let leases = surface.leases().unwrap();
        assert_eq!(
            leases["opened"], false,
            "a closed book after a confirmed failed start must not claim to be open"
        );
        // Core's own placeholder: the configured pool, zeroed counts.
        assert_eq!(leases["summary"]["capacity"], 11);
        assert_eq!(leases["summary"]["bound"], 0);
        assert_eq!(leases["summary"]["free"], 0);
    }

    #[tokio::test]
    async fn drift_keeps_book_open_until_stop() {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(TestBackend::default());
        let surface = test_surface(dir.path(), backend.clone());
        let started = surface.start().expect("a healthy slice starts");
        assert_eq!(started.state, "运行中");
        assert!(started.book_opened);
        assert_eq!(surface.leases().unwrap()["opened"], true);
        backend.running.store(false, Ordering::Relaxed);
        let status = surface.status().unwrap();
        assert_eq!(status.state, "需恢复", "{}", status.reason);
        assert!(status.reason.starts_with("nat_drift:"), "{}", status.reason);
        assert!(
            status.book_opened,
            "a running slice that drifted still owns its book"
        );
        let leases = surface.leases().unwrap();
        assert_eq!(
            leases["opened"], true,
            "an owned book under `需恢复` is still open"
        );
        // An open book reports its real capacity, not a placeholder.
        assert_eq!(leases["summary"]["capacity"], 11);
        // Stopping releases the book and the surface falls back to the pool.
        let stopped = surface.stop().expect("a stop succeeds");
        assert!(!stopped.book_opened);
        assert_eq!(stopped.state, "已停用");
        let leases = surface.leases().unwrap();
        assert_eq!(leases["opened"], false);
        assert_eq!(leases["summary"]["capacity"], 11);
    }

    #[test]
    fn a_disabled_slice_is_inert_and_reports_stopped_without_a_plan() {
        let surface = LanSurface::new(&config(disabled_lan())).unwrap();
        assert!(!surface.enabled());
        let status = surface.status().unwrap();
        assert_eq!(status.state, "已停用");
        assert_eq!(status.reason, "lan_disabled");
        assert!(status.plan.is_none());
        assert!(status.nat.is_none());
        assert_eq!(status.leases.capacity, 0);
        let projection = surface.config().unwrap();
        assert_eq!(projection["enabled"], false);
        assert_eq!(projection["plan"], Value::Null);
        // An unconfigured slice is not a component: counting it would let the
        // overview claim a healthy service the operator never enabled.
        assert!(surface.component().unwrap().is_none());
    }

    #[test]
    fn starting_a_disabled_slice_fails_closed_with_a_named_kind() {
        let surface = LanSurface::new(&config(disabled_lan())).unwrap();
        let error = surface.start().unwrap_err();
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(error.kind(), Some("lan_disabled"));
        // Stopping a slice that never ran is already its target state.
        assert_eq!(surface.stop().unwrap().state, "已停用");
    }

    #[test]
    fn a_configured_slice_projects_the_plan() {
        let configured = config(enabled_lan());
        let lease_path = configured.lan.lease_path.clone();
        let surface = LanSurface::new(&configured).unwrap();
        assert!(surface.enabled());
        let projection = surface.config().unwrap();
        assert_eq!(projection["enabled"], true);
        assert_eq!(projection["plan"]["interface"], "eth1");
        assert_eq!(projection["plan"]["gateway"], "10.9.0.1");
        assert_eq!(projection["plan"]["lan_cidr"], "10.9.0.0/24");
        assert_eq!(projection["plan"]["pool_capacity"], 11);
        assert_eq!(
            projection["plan"]["lease_path"],
            json!(lease_path.to_string_lossy())
        );
        assert!(
            lease_path.is_absolute(),
            "the fixture must exercise the absolute contract: {}",
            lease_path.display()
        );
        // Reading the projection is pure: it does not create the lease file.
        assert!(!lease_path.exists());
    }

    #[test]
    fn invalid_lan_configuration_fails_at_the_configuration_stage() {
        // Half-configured: an explicit pool start without its end. A pool that
        // names neither end is derived from `lan.address`, but one named end
        // still needs the other; the surface must refuse to exist rather than
        // serve an endpoint that pretends no LAN is configured.
        let mut half = enabled_lan();
        half.pool_end = None;
        let error = LanSurface::new(&config(half))
            .err()
            .expect("a half-configured LAN slice is refused");
        assert_eq!(error.stage(), "config_lan");
        assert_eq!(error.kind(), Some("invalid_lan_config"));
    }

    #[test]
    fn core_lifecycle_words_map_into_the_closed_l1_vocabulary() {
        assert_eq!(l1_state("运行中"), "运行中");
        assert_eq!(l1_state("已停用"), "已停用");
        assert_eq!(l1_state("需恢复"), "需恢复");
        // A word this slice does not own must not leak upward.
        assert_eq!(l1_state("降级"), "未知");
        assert_eq!(l1_state("running"), "未知");
    }

    #[test]
    fn a_stopped_book_reports_opened_false_with_the_configured_capacity() {
        let configured = config(enabled_lan());
        let lease_path = configured.lan.lease_path.clone();
        let surface = LanSurface::new(&configured).unwrap();
        let leases = surface.leases().unwrap();
        // Not opened: zeros are placeholders, and `opened` says so.
        assert_eq!(leases["opened"], false);
        assert_eq!(leases["leases"], json!([]));
        // The pool size is a configuration fact, so it is still reported.
        assert_eq!(leases["summary"]["capacity"], 11);
        assert_eq!(leases["summary"]["bound"], 0);
        // Reading it never creates the lease file.
        assert!(!lease_path.exists());
    }

    /// M5: a lifecycle call that outlives its deadline is an **unknown
    /// outcome**, not a failure, and it names the status endpoint.
    ///
    /// `spawn_blocking` work is not cancelled by the timeout: pending
    /// socket binds and lease writes inside it keep going. Answering `failed`
    /// here would invite a retry of a mutation that may already have applied.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_timed_out_lifecycle_call_is_a_named_unknown_outcome() {
        let entered_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let gate = Arc::new(LifecycleGate::default());
        let surface = Arc::new(gate_only_surface());
        let held = {
            let surface = surface.clone();
            let gate = gate.clone();
            let entered_flag = entered_flag.clone();
            let release = release.clone();
            tokio::spawn(async move {
                lifecycle_within(
                    surface,
                    gate,
                    "start",
                    std::time::Duration::from_millis(80),
                    move |_surface| {
                        entered_flag.store(true, std::sync::atomic::Ordering::SeqCst);
                        let (lock, ready) = &*release;
                        let mut released = lock.lock().unwrap();
                        while !*released {
                            released = ready.wait(released).unwrap();
                        }
                        Ok("late success".to_owned())
                    },
                )
                .await
            })
        };
        // Wait until the worker is inside the seam, so the timeout is what ends
        // the request and not a scheduling accident.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !entered_flag.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "the injected seam was never entered"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let error = held
            .await
            .expect("the lifecycle task must not panic")
            .expect_err("a call past its deadline cannot report an outcome");
        assert_eq!(error.stage(), LAN_OUTCOME_UNKNOWN);
        assert_eq!(error.kind(), Some("outcome_unknown"));
        assert_eq!(error.outcome(), Some("unknown"));
        assert_eq!(error.status_code(), 503);
        assert!(
            error.message().contains(LAN_STATUS_PATH),
            "the failure must name the only authority: {}",
            error.message()
        );
        assert!(
            error.details().contains_key("status_path"),
            "the envelope must carry the status path: {:?}",
            error.details()
        );
        assert_eq!(error.details()["retry"], "query_status_first");
        // Both unresolved envelopes name the one action left, because the
        // worker here cannot be cancelled: a caller told only "query status"
        // would refresh forever against a call that never settles.
        assert_eq!(error.details()["operator_action"], "restart_process");
        assert!(
            error.details()["operator_action_note"]
                .as_str()
                .unwrap_or_default()
                .contains("restart_process"),
            "the note must name the action it explains: {:?}",
            error.details()
        );
        // The gate stays held: the worker is still mutating, so a retry must be
        // refused rather than queued behind it.
        assert_eq!(gate.in_flight(), Some("start"));
        let refused = lifecycle_within(
            surface.clone(),
            gate.clone(),
            "stop",
            std::time::Duration::from_millis(80),
            |_surface| Ok("never runs".to_owned()),
        )
        .await
        .expect_err("a second lifecycle call must be refused while one is unanswered");
        assert_eq!(refused.status_code(), 409);
        assert_eq!(refused.kind(), Some("lifecycle_busy"));
        assert_eq!(refused.outcome(), Some("unknown"));
        assert!(refused.message().contains(LAN_STATUS_PATH));
        // The refusal is not proof of a wedge, so its note is conditional — but
        // the action is still named, because the gate does not queue calls and a
        // caller left waiting on it has no other exit.
        assert_eq!(refused.details()["operator_action"], "restart_process");
        assert!(
            refused.details()["operator_action_note"]
                .as_str()
                .unwrap_or_default()
                .contains("wedged"),
            "{:?}",
            refused.details()
        );

        // Once the worker settles the gate reopens; the answer it finally got is
        // discarded by the timed-out request but must not wedge the surface.
        {
            let (lock, ready) = &*release;
            *lock.lock().unwrap() = true;
            ready.notify_all();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while gate.in_flight().is_some() && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(gate.in_flight(), None, "the worker released the gate");
        let after = lifecycle_within(
            surface,
            gate,
            "stop",
            std::time::Duration::from_millis(500),
            |_surface| Ok("later success".to_owned()),
        )
        .await
        .expect("a settled gate admits the next lifecycle call");
        assert_eq!(after, "later success");
    }

    /// A completed lifecycle call is still its own outcome, and errors raised
    /// inside the seam stay ordinary named failures (a known outcome).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lifecycle_call_that_answers_in_time_keeps_its_own_result() {
        let gate = Arc::new(LifecycleGate::default());
        let surface = Arc::new(gate_only_surface());
        let value = lifecycle_within(
            surface.clone(),
            gate.clone(),
            "start",
            std::time::Duration::from_secs(5),
            |_surface| Ok("started".to_owned()),
        )
        .await
        .expect("an answered call returns its value");
        assert_eq!(value, "started");
        assert_eq!(gate.in_flight(), None, "an answered call releases the gate");

        let error = lifecycle_within(
            surface,
            gate,
            "start",
            std::time::Duration::from_secs(5),
            |_surface| -> Result<String, Error> {
                Err(Error::new("lan_start", "LAN slice is already running")
                    .with_kind("already_started"))
            },
        )
        .await
        .expect_err("a refusal inside the seam stays an error");
        assert_eq!(error.stage(), "lan_start");
        assert_eq!(
            error.kind(),
            Some("already_started"),
            "a known refusal must not be relabelled as an unknown outcome"
        );
    }

    /// The minimum surface a lifecycle seam needs: no plan, no service, because
    /// the injected closure never calls into one.
    fn gate_only_surface() -> LanSurface {
        LanSurface {
            plan: None,
            service: None,
            gate: Arc::new(LifecycleGate::default()),
            deadline: LAN_CALL_TIMEOUT,
        }
    }

    #[test]
    fn a_lease_projection_drops_the_raw_mac_and_keeps_lease_facts() {
        let view = lease_view(&BindingView {
            client: "hw:02:00:00:00:00:01".into(),
            mac: "02:00:00:00:00:01".into(),
            address: "10.9.0.10".into(),
            state: "bound".into(),
            hostname: Some("laptop".into()),
            expires_at: 1_800,
            seconds_remaining: 600,
        });
        // Privacy: the raw MAC field is not published twice; `client` is the
        // lease key and carries no authorization meaning.
        assert!(view.get("mac").is_none(), "{view}");
        assert_eq!(view["client"], "hw:02:00:00:00:00:01");
        assert_eq!(view["address"], "10.9.0.10");
        assert_eq!(view["state"], "bound");
        assert_eq!(view["hostname"], "laptop");
        assert_eq!(view["expires_at"], 1_800);
        assert_eq!(view["seconds_remaining"], 600);
    }
}

#[cfg(test)]
mod component_tests {
    use super::*;
    use loimi_core::lan::DnsBindFailure;
    use loimi_core::lan::{DhcpCounters, DnsCounters, LeaseSummary};

    fn status(state: &'static str, free: usize, capacity: usize) -> LanStatus {
        LanStatus {
            schema_version: 1,
            captured_at: String::new(),
            source_revision: String::new(),
            state,
            reason: format!("core_reason_for_{state}"),
            plan: None,
            nat: None,
            dhcp: DhcpCounters::default(),
            dns: DnsCounters::default(),
            dns_bind_error: None,
            leases: LeaseSummary {
                capacity,
                offered: 0,
                bound: capacity - free,
                quarantined: 0,
                free,
            },
            restored: 0,
            book_opened: true,
        }
    }

    #[test]
    fn a_running_slice_with_a_free_pool_is_running() {
        let (state, reason) = component_state(&status("运行中", 5, 21));
        assert_eq!(state, "运行中");
        assert_eq!(reason, "core_reason_for_运行中");
    }

    #[test]
    fn a_running_slice_whose_pool_is_exhausted_is_degraded_not_running() {
        let (state, reason) = component_state(&status("运行中", 0, 21));
        assert_eq!(state, "降级");
        assert!(reason.starts_with("lan_pool_exhausted:"), "{reason}");
        assert!(reason.contains("21"), "{reason}");
    }

    #[test]
    fn stopped_and_recovery_slices_keep_their_own_word() {
        // `已停用` and `需恢复` have different main actions; a pool state must not
        // merge them, and a stopped slice is never "degraded".
        let (state, reason) = component_state(&status("已停用", 0, 21));
        assert_eq!(state, "已停用");
        assert_eq!(reason, "core_reason_for_已停用");
        let (state, reason) = component_state(&status("需恢复", 0, 21));
        assert_eq!(state, "需恢复");
        assert_eq!(reason, "core_reason_for_需恢复");
    }

    #[test]
    fn an_unreachable_core_word_becomes_unknown_rather_than_leaking() {
        let (state, _) = component_state(&status("封装中", 1, 21));
        assert_eq!(state, "未知");
    }

    #[test]
    fn every_produced_word_is_in_the_closed_l1_vocabulary() {
        const L1: [&str; 12] = [
            "运行中",
            "已停用",
            "降级",
            "需恢复",
            "未知",
            "未安装",
            "不支持",
            "暂不可用",
            "设计未实现",
            "尚未核查",
            "交接中",
            "等待批准",
        ];
        for state in ["运行中", "已停用", "需恢复", "封装中"] {
            for free in [0, 1] {
                let (word, _) = component_state(&status(state, free, 21));
                assert!(L1.contains(&word), "{state}/{free} produced {word}");
            }
        }
    }

    #[test]
    fn a_running_slice_without_a_dns_listener_is_degraded_and_names_the_bind() {
        // The slice still serves DHCP and forwarding: core's state stays `运行中`
        // and the DNS role that failed is named in `dns_bind_error`. The overview
        // must not present that as a fully healthy LAN component.
        let mut failed = status("运行中", 5, 21);
        failed.dns_bind_error = Some(DnsBindFailure {
            role: "dns_tcp",
            address: "10.14.0.1:53".parse().unwrap(),
            message: "dns_tcp 10.14.0.1:53: Address already in use (os error 98)".into(),
        });
        let (state, reason) = component_state(&failed);
        assert_eq!(state, "降级");
        assert!(reason.starts_with("lan_dns_bind_failed:"), "{reason}");
        assert!(reason.contains("dns_tcp"), "{reason}");

        // Both degradations present: both are named, and neither hides the other.
        failed.leases.free = 0;
        let (state, reason) = component_state(&failed);
        assert_eq!(state, "降级");
        assert!(reason.contains("lan_dns_bind_failed:"), "{reason}");
        assert!(reason.contains("lan_pool_exhausted:"), "{reason}");

        // Without the DNS failure the healthy running word is unchanged.
        let healthy = status("运行中", 5, 21);
        assert_eq!(
            component_state(&healthy),
            ("运行中", "core_reason_for_运行中".into())
        );
    }
}
