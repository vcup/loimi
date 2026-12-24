use super::uplinks::live_policy::Snapshot;
use super::{AppState, LanSurface, WeightedSupervision};
use crate::wan_api::LinkState;
use loimi_core::lan::LanStatus;
use loimi_core::{Config, Error, active::Active, config::WanMode};
use std::{
    future::Future,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

pub(in crate::api) fn configured(config: &Config) -> bool {
    config.uplinks.iter().any(|link| link.weight.is_some())
}

fn combine(result: Result<(), Error>, cleanup: Result<(), Error>) -> Result<(), Error> {
    match (result, cleanup) {
        (Err(first), Err(last)) => Err(Error::new("wan_cleanup", format!("{first}; {last}"))),
        (result, Ok(())) | (Ok(()), result) => result,
    }
}

fn has_carrier(interface: &str) -> bool {
    std::fs::read_to_string(format!("/sys/class/net/{interface}/carrier"))
        .is_ok_and(|value| value.trim() == "1")
}

fn inactive(reason: &'static str) -> LinkState {
    LinkState {
        selected: false,
        reason,
    }
}

/// Operator-facing reason while the gateway is not publishing weighted routes
/// because the LAN slice is stopped, recovering, or not yet started.
const WAITING_REASON: &str = "waiting";

/// What the weighted supervisor should do about the LAN slice this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LanLifecycle {
    /// The slice is running; weighted routes may be installed against it.
    Ready,
    /// The slice is not running (`已停用`).
    Stopped,
    /// The slice reports recovery debt (`需恢复`).
    NeedsRecovery,
}

/// Decide the LAN lifecycle from a status read.
fn classify_lan(status: &LanStatus) -> LanLifecycle {
    match status.state {
        "运行中" => LanLifecycle::Ready,
        "已停用" => LanLifecycle::Stopped,
        _ => LanLifecycle::NeedsRecovery,
    }
}

/// Whether this generation may issue its own `lan.start()` for `status`.
///
/// A manual stop (`lan_stopped`) is the one word that means the operator wants
/// the slice to stay down; `已停用` otherwise includes both a never-started
/// slice (`lan_disabled` is `LanService`'s initial reason) and a refused start.
/// A `需恢复` slice may be attempted: `LanService::start` serializes the attempt
/// behind its lease lock and decides the recovery debt itself, so an initial
/// failure can retry without creating a second owner. Whether retry is allowed
/// at all is the watch's call; this predicate only answers the per-status
/// question.
fn may_auto_start(status: &LanStatus) -> bool {
    match status.state {
        "已停用" => status.reason != "lan_stopped",
        // `需恢复` covers both a real failure this supervisor may retry and a
        // lifecycle call still in flight. Retrying against a call the operator
        // started (`lan_starting`) or stopped (`lan_stopping`) would race it:
        // the transaction lock would let this start run right after an
        // operator stop and resurrect a slice the operator just stopped.
        "需恢复" => !matches!(status.reason.as_str(), "lan_starting" | "lan_stopping"),
        _ => false,
    }
}

/// Backoff for retrying a failed `lan.start()` or `lan.status()` read.
fn lan_retry_delay(attempts: u32) -> Duration {
    let seconds = 2u64.saturating_mul(1u64 << attempts.min(4));
    Duration::from_secs(seconds.min(30))
}

/// Ownership and retry state for the LAN slice during one weighted generation.
///
/// The supervisor must never race the operator for the slice. It starts a
/// stopped slice under retry backoff while it has not yet observed the slice
/// running; once the slice has been running, any later non-running observation
/// is treated as operator control or a LAN-owner recovery debt, and the
/// supervisor only withdraws weighted routes until the slice runs again. Only
/// a slice this generation itself started is stopped on the way out.
#[derive(Debug, Default)]
struct LanWatch {
    /// Whether the configuration has a LAN slice at all. A disabled slice has
    /// nothing to observe and is not a precondition for weighted IPv4 routes.
    enabled: bool,
    /// This generation's own `lan.start()` succeeded and no operator stop has
    /// released it. Only an owned slice is stopped when the generation exits;
    /// leaving a slice started by this generation running would leak its
    /// forwarding baseline and sockets across a generation rollover.
    owned: bool,
    /// This generation has observed the slice `运行中` at least once.
    observed_running: bool,
    /// The slice is under operator control: an explicit stop was observed, or
    /// the slice left `运行中` after this generation had seen it running.
    manual: bool,
    attempts: u32,
    retry_at: Option<Instant>,
    reported: bool,
}

impl LanWatch {
    /// True when the LAN slice is running and weighted routes may be published.
    ///
    /// A first `lan.start()` failure leaves the management plane serving and
    /// schedules a retry with backoff; the LAN owner keeps any recovery debt
    /// itself. After an operator stop the supervisor only waits, and a later
    /// operator start is picked up on a subsequent observation without this
    /// generation ever stopping a slice it did not start.
    fn ready_or_start(&mut self, lan: &LanSurface) -> bool {
        self.step(Instant::now(), || lan.status(), || lan.start())
    }

    /// One supervisor tick: observe the slice, start it only while it has never
    /// run in this generation and is not under operator control, and answer
    /// whether weighted routes may be installed right now.
    fn step(
        &mut self,
        now: Instant,
        mut status: impl FnMut() -> Result<LanStatus, Error>,
        mut start: impl FnMut() -> Result<LanStatus, Error>,
    ) -> bool {
        // A disabled LAN owns nothing and is not a precondition for the
        // weighted IPv4 default: there is no slice to observe or start, and
        // `Active::degraded` reports the IPv6 half that cannot run.
        if !self.enabled {
            return true;
        }
        let status = match status() {
            Ok(status) => status,
            Err(error) => {
                if !self.reported {
                    tracing::warn!(%error, "LAN status unreadable; withdrawing weighted routes");
                    self.reported = true;
                }
                self.wait(now);
                return false;
            }
        };
        match classify_lan(&status) {
            LanLifecycle::Ready => {
                // A slice that became running under operator control is not
                // this generation's to stop on the way out.
                if self.manual {
                    self.owned = false;
                }
                self.observed_running = true;
                self.manual = false;
                self.attempts = 0;
                self.retry_at = None;
                self.reported = false;
                return true;
            }
            LanLifecycle::Stopped if status.reason == "lan_stopped" => {
                // The operator stopped the slice: it owns nothing now, so this
                // generation no longer owns it either.
                self.owned = false;
                self.manual = true;
                self.attempts = 0;
                self.retry_at = None;
                if !self.reported {
                    tracing::info!(
                        "weighted LAN stopped by operator; waiting for it to be started again"
                    );
                    self.reported = true;
                }
                return false;
            }
            _ => {}
        }
        if self.manual {
            if !self.reported {
                tracing::warn!(
                    state = status.state,
                    reason = %status.reason,
                    "weighted LAN is waiting for the operator; weighted routes stay withdrawn"
                );
                self.reported = true;
            }
            return false;
        }
        if self.observed_running {
            // The slice was running in this generation and now is not. Do not
            // start it again: a manual stop, an operator start failure, or a
            // LAN recovery debt are all the operator's decision from here.
            // It left `运行中` under operator control, so it is no longer this
            // generation's to stop on exit either.
            self.owned = false;
            self.manual = true;
            if !self.reported {
                tracing::warn!(
                    state = status.state,
                    reason = %status.reason,
                    "weighted LAN left 运行中; withdrawing weighted routes until it runs again"
                );
                self.reported = true;
            }
            return false;
        }
        if self.retry_at.is_some_and(|at| now < at) || !may_auto_start(&status) {
            return false;
        }
        match start() {
            Ok(started) if started.state == "运行中" => {
                self.owned = true;
                self.observed_running = true;
                self.attempts = 0;
                self.retry_at = None;
                self.reported = false;
                true
            }
            Ok(started) => {
                if !self.reported {
                    tracing::warn!(
                        state = started.state,
                        reason = %started.reason,
                        "LAN start did not reach 运行中; retrying"
                    );
                    self.reported = true;
                }
                self.wait(now);
                false
            }
            Err(error) => {
                if !self.reported {
                    tracing::warn!(%error, "LAN start failed; keeping the management plane serving and retrying");
                    self.reported = true;
                }
                if error.kind() == Some("lan_disabled") {
                    // A slice disabled in configuration is never ours to start.
                    self.manual = true;
                    self.retry_at = None;
                } else {
                    self.wait(now);
                }
                false
            }
        }
    }

    fn wait(&mut self, now: Instant) {
        let delay = lan_retry_delay(self.attempts);
        self.attempts = self.attempts.saturating_add(1);
        self.retry_at = Some(now + delay);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Availability {
    Ready,
    CarrierDown,
    ProbeFailed,
}
impl Availability {
    fn enabled(self) -> bool {
        self == Self::Ready
    }
    fn inactive_state(self) -> LinkState {
        inactive(match self {
            Self::Ready => "unavailable",
            Self::CarrierDown => "carrier_down",
            Self::ProbeFailed => "probe_failed",
        })
    }
}

enum LinkCheck {
    CarrierDown,
    CarrierOnly,
    Probe(bool, u8),
}

enum Update {
    Health(Vec<Availability>),
    Dns(Box<Config>),
    Policy(Snapshot),
}

async fn monitor(
    config: &Config,
    updates: &mpsc::Sender<Update>,
    mut enabled: Vec<Availability>,
) -> Result<(), Error> {
    let mut health: Vec<_> = config
        .uplinks
        .iter()
        .map(|_| super::uplinks::Health::default())
        .collect();
    let mut timer = tokio::time::interval(Duration::from_secs(2));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let mut checks = tokio::task::JoinSet::new();
        // Keep checking connected gateways even after withdrawing every nexthop.
        for (index, link) in config.uplinks.iter().enumerate() {
            let interface = link.wan.interface.clone();
            let probe = link.probe;
            checks.spawn(async move {
                if !has_carrier(&interface) {
                    return (index, LinkCheck::CarrierDown);
                }
                let Some(probe) = probe else {
                    return (index, LinkCheck::CarrierOnly);
                };
                let result = super::uplinks::check_tcp(&interface, probe.tcp).await;
                if !has_carrier(&interface) {
                    return (index, LinkCheck::CarrierDown);
                }
                if let Err(error) = &result {
                    tracing::warn!(%interface, %error, "weighted TCP probe failed");
                }
                (index, LinkCheck::Probe(result.is_ok(), probe.failures))
            });
        }
        let changed = collect_checks(checks, &mut health, &mut enabled).await?;
        if changed && updates.send(Update::Health(enabled.clone())).is_err() {
            return Ok(());
        }
    }
}

async fn collect_checks(
    mut checks: tokio::task::JoinSet<(usize, LinkCheck)>,
    health: &mut [super::uplinks::Health],
    enabled: &mut [Availability],
) -> Result<bool, Error> {
    let mut changed = false;
    while let Some(outcome) = checks.join_next().await {
        let (i, check) = outcome.map_err(|e| Error::new("wan_probe", e.to_string()))?;
        let up = match check {
            LinkCheck::CarrierDown => {
                health[i] = super::uplinks::Health::default();
                Availability::CarrierDown
            }
            LinkCheck::CarrierOnly => Availability::Ready,
            LinkCheck::Probe(success, threshold) => {
                let failed = health[i].observe(success, threshold);
                // A failure below the threshold can keep an active link up,
                // but only a successful probe can rejoin a withdrawn link.
                if success || (enabled[i].enabled() && !failed) {
                    Availability::Ready
                } else {
                    Availability::ProbeFailed
                }
            }
        };
        changed |= enabled[i] != up;
        enabled[i] = up;
    }

    Ok(changed)
}

#[tokio::test]
async fn weighted_independent_thresholds_and_recovery() {
    let mut health = [
        super::uplinks::Health::default(),
        super::uplinks::Health::default(),
    ];
    let mut enabled = [Availability::Ready; 2];
    for (results, expected) in [
        ([false, false], [true, false]),
        ([false, false], [false, false]),
        ([false, true], [false, true]),
        ([true, true], [true, true]),
    ] {
        let mut checks = tokio::task::JoinSet::new();
        checks.spawn(async move { (1, LinkCheck::Probe(results[1], 1)) });
        checks.spawn(async move { (0, LinkCheck::Probe(results[0], 2)) });
        assert!(
            collect_checks(checks, &mut health, &mut enabled)
                .await
                .unwrap()
        );
        assert_eq!(enabled.map(Availability::enabled), expected);
    }
}

#[tokio::test]
async fn weighted_carrier_loss_and_recovery() {
    use LinkCheck::{CarrierDown, CarrierOnly, Probe};

    let mut health = [
        super::uplinks::Health::default(),
        super::uplinks::Health::default(),
    ];
    let mut enabled = [Availability::Ready; 2];
    for (results, expected, changed) in [
        ([CarrierOnly, Probe(false, 3)], [true, true], false),
        ([CarrierDown, Probe(true, 3)], [false, true], true),
        ([CarrierDown, CarrierDown], [false, false], true),
        ([CarrierDown, Probe(false, 3)], [false, false], true),
        ([CarrierOnly, Probe(false, 3)], [true, false], true),
        ([CarrierOnly, Probe(true, 3)], [true, true], true),
        ([CarrierOnly, Probe(false, 3)], [true, true], false),
    ] {
        let mut checks = tokio::task::JoinSet::new();
        for (i, result) in results.into_iter().enumerate() {
            checks.spawn(async move { (i, result) });
        }
        assert_eq!(
            collect_checks(checks, &mut health, &mut enabled)
                .await
                .unwrap(),
            changed
        );
        assert_eq!(enabled.map(Availability::enabled), expected);
    }
}

#[tokio::test]
async fn weighted_withdrawn_reason_tracks_monitor() {
    let mut health = [super::uplinks::Health::default()];
    let mut enabled = [Availability::Ready];
    for (check, reason) in [
        (LinkCheck::Probe(false, 1), "probe_failed"),
        (LinkCheck::CarrierDown, "carrier_down"),
        (LinkCheck::Probe(false, 3), "probe_failed"),
    ] {
        let mut checks = tokio::task::JoinSet::new();
        checks.spawn(async move { (0, check) });
        assert!(
            collect_checks(checks, &mut health, &mut enabled)
                .await
                .unwrap()
        );
        assert!(!enabled[0].enabled());
        assert_eq!(enabled[0].inactive_state().reason, reason);
    }
}

// One blocking owner keeps all network changes ordered, including when the
// HTTP task is cancelled and the stop sender is dropped.
fn supervise(
    config: Config,
    leased: &[String],
    lan: Arc<LanSurface>,
    ready: oneshot::Sender<Vec<Availability>>,
    updates: mpsc::Receiver<Update>,
    published: Published,
    mut policy: Snapshot,
) -> Result<(), Error> {
    if config.uplinks.is_empty() {
        // Offline LAN-only generation: no weighted routes exist, but the LAN
        // slice still follows the same operator-ownership rule. A disabled LAN
        // has no slice to observe; an operator stop is waited out, and only a
        // slice this generation started is stopped when it is replaced.
        let mut watch = LanWatch {
            enabled: lan.enabled(),
            ..LanWatch::default()
        };
        let mut ready = Some(ready);
        loop {
            let running = watch.ready_or_start(&lan);
            // The LAN-only generation has no WAN to negotiate; the management
            // plane reports the LAN slice as its readiness and stops waiting
            // as soon as the slice runs (or when the LAN is disabled, which is
            // a deliberate deployment choice rather than a failure).
            if published.wan_expected {
                // A weighted DHCP/PPPoE generation starts as a LAN-only
                // projection while its leases/sessions establish. The
                // gateway is still waiting for WAN, not ready.
                published.supervision.set_waiting(true);
                published
                    .supervision
                    .set("wan", "waiting", "waiting for WAN readiness");
            } else {
                published.supervision.set_waiting(!running);
            }
            if lan.enabled() {
                if running && !published.wan_expected {
                    published.supervision.set("lan", "ready", "lan_running");
                } else if !running {
                    published
                        .supervision
                        .set("lan", "waiting", "LAN slice is not running");
                }
            }
            if running
                && !published.wan_expected
                && let Some(sender) = ready.take()
                && sender.send(Vec::new()).is_err()
            {
                break;
            }
            match updates.recv_timeout(Duration::from_secs(1)) {
                Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
        return if watch.owned {
            lan.stop().map(|_| ())
        } else {
            Ok(())
        };
    }
    let mut config = config;
    // A TCX order read failure is a private-file problem, not a reason to take
    // the weighted gateway down: keep the configured order and say so once.
    match super::tcx::desired(&config) {
        Ok(order) => config.lan.tcx_order = order,
        Err(error) => tracing::warn!(%error, "cannot read TCX order; using the configured order"),
    }
    let mut active = Active::prepare_projected(&config, leased, &published.slots)?;
    let mut watch = LanWatch {
        enabled: config.lan.enabled,
        ..LanWatch::default()
    };
    let result = (|| {
        let mut enabled: Vec<_> = config
            .uplinks
            .iter()
            .map(|link| {
                if has_carrier(&link.wan.interface) {
                    Availability::Ready
                } else {
                    Availability::CarrierDown
                }
            })
            .collect();
        let mut ready = Some(ready);
        // The owner, not the watch sender, commits a resolver change. Keep only
        // the latest request and retry transient route conflicts without taking
        // down the LAN, current resolver, or unrelated NAT mappings.
        let mut pending_dns: Option<Box<Config>> = None;
        let mut withdrawal_failed = false;
        loop {
            // The LAN slice is the precondition for every weighted route. A
            // supervisor that cannot observe it, or does not own it, publishes
            // the withdrawal reason instead of routes and never answers `ready`.
            let lan_ready = watch.ready_or_start(&lan);
            if !lan_ready {
                // Route withdrawal is retried every tick: failing the
                // generation here would take the management plane down over a
                // transient netlink error while the LAN is already stopped.
                if let Err(error) = active.remove_route() {
                    if !withdrawal_failed {
                        tracing::warn!(%error, "weighted route withdrawal failed while waiting for LAN; retrying");
                        withdrawal_failed = true;
                    }
                } else {
                    withdrawal_failed = false;
                }
                published
                    .flags
                    .write()
                    .unwrap()
                    .fill(inactive(WAITING_REASON));
                let degraded = active.degraded();
                published.supervision.set_weighted(WeightedSupervision {
                    nat_unavailable: degraded.nat_unavailable,
                    ipv6_unavailable: degraded.ipv6_unavailable,
                    multipath_hash_policy: active.multipath_hash_policy(),
                    multipath_hash_policy_degraded: active.multipath_hash_policy_degraded(),
                });
                published.supervision.set_waiting(true);
                published.supervision.set(
                    "wan",
                    "waiting",
                    "weighted routes are withdrawn while the LAN is not running",
                );
                if lan.enabled() {
                    published
                        .supervision
                        .set("lan", "waiting", "LAN slice is not running");
                }
                // The DNS request is retained: a resolver reload requires the
                // LAN slice, and it is retried once the slice runs again.
                match updates.recv_timeout(Duration::from_secs(1)) {
                    Ok(Update::Health(next)) => enabled = next,
                    Ok(Update::Dns(next)) => pending_dns = Some(next),
                    Ok(Update::Policy(next)) => policy = next,
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                continue;
            }
            withdrawal_failed = false;
            let mask: Vec<_> = enabled
                .iter()
                .zip(&published.slots)
                .map(|(state, &slot)| state.enabled() && policy.get(slot).reason().is_none())
                .collect();
            active.reconcile_enabled(&mask)?;
            {
                let mut flags = published.flags.write().unwrap();
                for (index, (&slot, state)) in published.slots.iter().zip(&enabled).enumerate() {
                    let blocked = super::uplinks::unavailable_reason(&active, index);
                    flags[slot] = policy.get(slot).reason().map_or_else(
                        || blocked.map_or_else(|| state.inactive_state(), inactive),
                        inactive,
                    );
                }
                // A vanished PPP device requires new ownct bindings. Publish
                // the surviving set only once its replacement generation owns them.
                let changing = config.uplinks.iter().any(|link| {
                    link.wan.ppp_address.is_some()
                        && !std::path::Path::new("/sys/class/net")
                            .join(&link.wan.interface)
                            .exists()
                });
                if !changing {
                    for &index in active.selected() {
                        let slot = published.slots[index];
                        flags[slot] = LinkState {
                            selected: true,
                            reason: super::uplinks::selected_reason(&active, index),
                        };
                    }
                }
            }
            // Weighted routing is the deployment's main service: the
            // deployment-shape gaps (`nat_unavailable`, `ipv6_unavailable`) and
            // the L4 hash-policy state are published beside the lifecycle
            // instead of failing the generation. `waiting` clears once at
            // least one weighted default is installed, even when degraded.
            let degraded = active.degraded();
            published.supervision.set_weighted(WeightedSupervision {
                nat_unavailable: degraded.nat_unavailable,
                ipv6_unavailable: degraded.ipv6_unavailable,
                multipath_hash_policy: active.multipath_hash_policy(),
                multipath_hash_policy_degraded: active.multipath_hash_policy_degraded(),
            });
            let selected = active.selected().len();
            published.supervision.set_waiting(selected == 0);
            if lan.enabled() {
                published.supervision.set("lan", "ready", "lan_running");
            }
            if selected > 0 {
                let mut gaps = Vec::new();
                if degraded.nat_unavailable {
                    gaps.push("nat_unavailable: LAN is forwarding-only");
                }
                if degraded.ipv6_unavailable {
                    gaps.push("ipv6_unavailable: weighted IPv6 requires an enabled LAN");
                }
                if active.multipath_hash_policy_degraded() {
                    gaps.push("multipath_hash_policy_degraded");
                }
                if gaps.is_empty() {
                    published
                        .supervision
                        .set("wan", "ready", "weighted_routes_installed");
                } else {
                    published.supervision.set(
                        "wan",
                        "degraded",
                        format!("weighted_routes_installed; {}", gaps.join("; ")),
                    );
                }
            } else {
                published
                    .supervision
                    .set("wan", "waiting", "no weighted uplink is selected yet");
            }
            if degraded.ipv6_unavailable {
                published.supervision.set(
                    "ipv6",
                    "degraded",
                    "weighted IPv6 prefix delegation requires an enabled LAN",
                );
            }
            if let Some(sender) = ready.take()
                && sender.send(enabled.clone()).is_err()
            {
                break;
            }
            match updates.recv_timeout(Duration::from_secs(1)) {
                Ok(Update::Health(next)) => enabled = next,
                Ok(Update::Dns(next)) => pending_dns = Some(next),
                Ok(Update::Policy(next)) => policy = next,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if let Some(next) = pending_dns.take() {
                match active.reload_dns(&next, || lan.reload_dns(&next)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == Some("dns_applied_cleanup") => {
                        tracing::warn!(%error, "DNS applied; stale host routes pending cleanup");
                    }
                    Err(error) => {
                        tracing::warn!(%error, "DNS update rejected; retaining current resolver");
                        pending_dns = Some(next);
                    }
                }
            }
        }
        Ok(())
    })();
    // Keep ownct attached during a retry if route withdrawal failed.
    let withdrawal = active.remove_route().or_else(|first| {
        tracing::warn!(%first, "retrying weighted route withdrawal");
        active.remove_route()
    });
    if withdrawal.is_ok() {
        published
            .flags
            .write()
            .unwrap()
            .fill(inactive("unavailable"));
    }
    let result = combine(result, withdrawal);
    // Only a slice this generation started is stopped on the way out. A slice
    // an operator started (or one that was already running) stays running.
    let lan_stop = if watch.owned {
        lan.stop().map(|_| ())
    } else {
        Ok(())
    };
    let result = combine(result, lan_stop);
    combine(result, active.cleanup())
}

/// Drive one weighted generation against the shared management state.
///
/// The listener, authentication and router are built once by
/// `serve_with_lan`; this generation only owns DHCP/PPP workers and the LAN
/// slice, publishing its projected owners and readiness through `AppState`.
pub(in crate::api) async fn serve(
    state: &AppState,
    config: &Config,
    policy: tokio::sync::watch::Receiver<Snapshot>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let (halt, halted) = oneshot::channel();
    let runtime = dhcp::run(state, config, policy, halted);
    tokio::pin!(runtime);
    tokio::select! {
        result = &mut runtime => return result,
        _ = shutdown => {}
    }
    drop(halt);
    runtime.await
}

// The normal non-masquerading backend still enables IP forwarding.
// This generation owns only the local DHCP and DNS sockets.
#[derive(Default)]
struct LocalOnly(std::sync::atomic::AtomicBool);
use loimi_core::lan::{
    LanDependencies, LanPlan, LanService, NatAvailability, NatController, NatStatus,
};
use std::sync::atomic::Ordering;
impl NatController for LocalOnly {
    fn availability(&self) -> NatAvailability {
        NatAvailability::Available
    }
    fn status(&self) -> NatStatus {
        NatStatus::without_table(
            if self.0.load(Ordering::Relaxed) {
                "运行中"
            } else {
                "已停用"
            },
            "offline_lan_only".into(),
            false,
            None,
        )
    }
    fn apply(&self) -> Result<NatStatus, Error> {
        self.0.store(true, Ordering::Relaxed);
        Ok(self.status())
    }
    fn remove(&self) -> Result<NatStatus, Error> {
        self.0.store(false, Ordering::Relaxed);
        Ok(self.status())
    }
    fn forwarding_restore_pending(&self) -> bool {
        false
    }
}
fn snapshot_lan(config: &Config) -> Result<LanSurface, Error> {
    let Some(plan) = LanPlan::from_config(config)? else {
        // A disabled LAN is absent, not an error: weighted IPv4 routes still
        // install against the uplinks and `Active::degraded` reports the IPv6
        // half that cannot run without a downstream LAN. The surface has no
        // slice to start or stop.
        return LanSurface::new(config);
    };
    if config.uplinks.is_empty() {
        let mut deps = LanDependencies::system(&plan)?;
        deps.nat = Arc::new(LocalOnly::default());
        let service = LanService::new(config, deps)?;
        return LanSurface::with_dependencies(config, Some(plan), Some(service));
    }
    // `lan.masquerade #false` is a forwarding-only LAN: the weighted IPv4
    // default still installs and the NAT half is reported as unavailable by
    // `Active::degraded`, not refused here. `LanSurface::new` picks the
    // Forwarding backend from the plan's own `masquerade` flag.
    LanSurface::new(config)
}
#[test]
fn weighted_offline_never_owns_forwarding() {
    let backend = LocalOnly::default();
    let active = backend.apply().unwrap();
    assert!(!active.owned);
    assert!(active.forwarding.is_none());
    assert_eq!(active.state, "运行中");
    assert_eq!(backend.remove().unwrap().state, "已停用");
}

async fn serve_snapshot(
    state: &AppState,
    desired: &Config,
    config: &Config,
    leased: Vec<String>,
    dns: tokio::sync::watch::Receiver<Option<Config>>,
    policy: tokio::sync::watch::Receiver<Snapshot>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let lan = Arc::new(snapshot_lan(config)?);
    let slots = publication_slots(desired, config);
    let flags = state
        .weighted_flags()
        .unwrap_or_else(|| Arc::new(std::sync::RwLock::new(Vec::new())));
    {
        // The flags are shared across generations: reset every row to its
        // pre-generation state so a vanished link never keeps a stale
        // `selected` flag from the previous generation.
        let mut guard = flags.write().unwrap();
        *guard = desired
            .uplinks
            .iter()
            .map(|link| {
                inactive(match link.wan.mode {
                    WanMode::Dhcp => "awaiting_lease",
                    WanMode::Pppoe => "awaiting_session",
                    WanMode::Static => "unavailable",
                })
            })
            .collect();
        for &slot in &slots {
            guard[slot] = inactive("starting");
        }
    }
    let published = Published {
        flags,
        slots,
        supervision: state.supervision.clone(),
        wan_expected: !desired.uplinks.is_empty(),
    };
    // The long-lived management plane reads these owners on every request:
    // install the projected generation before its LAN watch starts driving the
    // slice, and keep the previous owner only until this one takes over.
    // The settings API reads the desired uplink list while `active.wan` is
    // the single WAN this generation actually negotiated; weighted
    // generations have no single WAN and keep the base shape.
    state.publish_generation(desired.clone(), config, lan.clone());
    let degraded = loimi_core::active::degraded(config);
    state.supervision.set_weighted(WeightedSupervision {
        nat_unavailable: degraded.nat_unavailable,
        ipv6_unavailable: degraded.ipv6_unavailable,
        multipath_hash_policy: "not_applied",
        multipath_hash_policy_degraded: false,
    });
    state.supervision.set_waiting(true);
    super::wan_apply::weighted_snapshot(config);
    let result = generation(config, leased, lan, published, dns, policy, shutdown).await;
    super::wan_apply::waiting();
    result
}

#[path = "active_dhcp.rs"]
mod dhcp;

struct Published {
    flags: Arc<std::sync::RwLock<Vec<LinkState>>>,
    slots: Vec<usize>,
    supervision: super::Supervision,
    /// Whether the desired configuration expects a WAN. A weighted generation
    /// whose leases/sessions have not established yet runs a LAN-only
    /// projection; that is waiting for WAN, not an offline LAN gateway.
    wan_expected: bool,
}

fn publication_slots(desired: &Config, effective: &Config) -> Vec<usize> {
    effective
        .uplinks
        .iter()
        .map(|link| {
            desired
                .uplinks
                .iter()
                .position(|original| original.id == link.id)
                .expect("projected uplink belongs to desired config")
        })
        .collect()
}

async fn generation(
    config: &Config,
    leased: Vec<String>,
    lan: Arc<LanSurface>,
    published: Published,
    mut dns: tokio::sync::watch::Receiver<Option<Config>>,
    mut policy: tokio::sync::watch::Receiver<Snapshot>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let (ready, started) = oneshot::channel();
    let (stop, stopped) = mpsc::channel();
    let owned = config.clone();
    let initial = policy.borrow_and_update().clone();
    let mut worker = tokio::task::spawn_blocking(move || {
        supervise(owned, &leased, lan, ready, stopped, published, initial)
    });
    let join_error = |error: tokio::task::JoinError| Error::new("lan_worker", error.to_string());
    // A weighted generation does not answer `ready` until the LAN slice is
    // running and its routes are installed. `shutdown` must still be able to
    // end it while that is pending; otherwise a LAN that never starts would
    // hold the management plane open through SIGTERM.
    tokio::pin!(shutdown);
    let Ok(enabled) = (tokio::select! {
        enabled = started => enabled,
        _ = shutdown.as_mut() => {
            drop(stop);
            return worker.await.map_err(join_error)?;
        }
    }) else {
        return worker.await.map_err(join_error)?;
    };
    loimi_core::proxy::runtime::gateway_ready();

    let refresh = async {
        while dns.changed().await.is_ok() {
            if let Some(next) = dns.borrow_and_update().clone()
                && stop.send(Update::Dns(Box::new(next))).is_err()
            {
                break;
            }
        }
        std::future::pending::<()>().await
    };
    let result = tokio::select! {
        _ = refresh => unreachable!(),
        _ = async {
            while policy.changed().await.is_ok() {
                if stop.send(Update::Policy(policy.borrow_and_update().clone())).is_err() {
                    break;
                }
            }
            std::future::pending::<()>().await
        } => unreachable!(),
        result = monitor(config, &stop, enabled), if !config.uplinks.is_empty() => result,
        result = &mut worker => return result.map_err(join_error)?,
        _ = shutdown.as_mut() => Ok(()),
    };
    drop(stop);
    combine(result, worker.await.map_err(join_error)?)
}

#[cfg(test)]
fn lan_status(state: &'static str, reason: &str) -> LanStatus {
    LanStatus {
        schema_version: 1,
        captured_at: String::new(),
        source_revision: String::new(),
        state,
        reason: reason.into(),
        plan: None,
        nat: None,
        dhcp: Default::default(),
        dns: Default::default(),
        dns_bind_error: None,
        leases: Default::default(),
        restored: 0,
        book_opened: false,
    }
}

#[cfg(test)]
fn lan_watch() -> LanWatch {
    LanWatch {
        enabled: true,
        ..LanWatch::default()
    }
}

#[test]
fn weighted_lan_lifecycle_words_are_classified() {
    assert_eq!(
        classify_lan(&lan_status("运行中", "lan_running")),
        LanLifecycle::Ready
    );
    assert_eq!(
        classify_lan(&lan_status("已停用", "lan_stopped")),
        LanLifecycle::Stopped
    );
    assert_eq!(
        classify_lan(&lan_status("需恢复", "nat_drift: x")),
        LanLifecycle::NeedsRecovery
    );
    // A manual stop is never restarted by the supervisor; a never-started or
    // refused-stopped slice may be attempted, and recovery debt may be retried.
    assert!(!may_auto_start(&lan_status("已停用", "lan_stopped")));
    assert!(may_auto_start(&lan_status("已停用", "lan_disabled")));
    assert!(may_auto_start(&lan_status(
        "已停用",
        "lan_already_running: x"
    )));
    assert!(may_auto_start(&lan_status("需恢复", "nat_drift: x")));
    // An in-flight operator lifecycle call owns the slice: a retry would race
    // it and could restart a slice the operator is stopping.
    assert!(!may_auto_start(&lan_status("需恢复", "lan_stopping")));
    assert!(!may_auto_start(&lan_status("需恢复", "lan_starting")));
    assert!(!may_auto_start(&lan_status("运行中", "lan_running")));
    assert_eq!(lan_retry_delay(0), Duration::from_secs(2));
    assert_eq!(lan_retry_delay(1), Duration::from_secs(4));
    assert_eq!(lan_retry_delay(4), Duration::from_secs(30));
    assert_eq!(lan_retry_delay(99), Duration::from_secs(30));
}

#[test]
fn weighted_lan_watch_waits_out_an_operator_stop_and_follows_a_manual_start() {
    let mut watch = lan_watch();
    let mut starts = 0u32;
    // A never-started slice: this generation starts it and owns it.
    let mut current = lan_status("已停用", "lan_disabled");
    let ready = watch.step(
        Instant::now(),
        || Ok(current.clone()),
        || {
            starts += 1;
            Ok(lan_status("运行中", "lan_running"))
        },
    );
    assert!(ready);
    assert_eq!(starts, 1);
    assert!(watch.owned);

    // The operator stops the slice: routes are withdrawn and the supervisor
    // does not start it again, and it no longer owns what it must not stop.
    current = lan_status("已停用", "lan_stopped");
    let ready = watch.step(
        Instant::now(),
        || Ok(current.clone()),
        || {
            starts += 1;
            Ok(lan_status("运行中", "lan_running"))
        },
    );
    assert!(!ready);
    assert_eq!(
        starts, 1,
        "a manual stop must not be restarted automatically"
    );
    assert!(!watch.owned);

    // The operator starts the slice by hand: routes come back, but the slice
    // is not this generation's to stop on exit.
    current = lan_status("运行中", "lan_running");
    let ready = watch.step(
        Instant::now(),
        || Ok(current.clone()),
        || {
            starts += 1;
            Ok(lan_status("运行中", "lan_running"))
        },
    );
    assert!(ready);
    assert_eq!(starts, 1);
    assert!(!watch.owned, "a hand-started slice is not stopped on exit");
}

#[test]
fn weighted_lan_watch_retries_an_initial_failure_with_backoff() {
    let mut watch = lan_watch();
    let starts = std::cell::Cell::new(0u32);
    let current = lan_status("已停用", "lan_disabled");
    let mut start = || {
        starts.set(starts.get() + 1);
        if starts.get() == 1 {
            Err(Error::new("lan_start", "bind failed").with_kind("bind_failed"))
        } else {
            Ok(lan_status("运行中", "lan_running"))
        }
    };
    let now = Instant::now();
    // The first attempt fails: the supervisor answers not-ready and schedules
    // a retry instead of ending the management generation.
    assert!(!watch.step(now, || Ok(current.clone()), &mut start));
    assert_eq!(starts.get(), 1);
    assert!(!watch.owned);
    // Within the backoff window no second attempt is made.
    assert!(!watch.step(
        now + Duration::from_millis(500),
        || Ok(current.clone()),
        &mut start
    ));
    assert_eq!(starts.get(), 1);
    // The retry succeeds and the slice is owned. The status read still reports
    // the stopped slice: it is the start call that brings it up.
    assert!(watch.step(
        now + Duration::from_secs(2),
        || Ok(current.clone()),
        &mut start
    ));
    assert_eq!(starts.get(), 2);
    assert!(watch.owned);
    assert!(watch.observed_running);
}

#[test]
fn weighted_lan_watch_does_not_touch_a_disabled_lan() {
    let mut watch = LanWatch::default();
    // `enabled: false`: there is no slice to observe or start, and weighted
    // IPv4 routes publish without one. Neither seam may be called at all.
    assert!(watch.step(
        Instant::now(),
        || panic!("a disabled LAN has no status to read"),
        || panic!("a disabled LAN cannot be started"),
    ));
    assert!(!watch.owned);
}

#[test]
fn weighted_lan_watch_withdraws_routes_when_a_running_slice_needs_recovery() {
    let mut watch = lan_watch();
    let mut starts = 0u32;
    let current = lan_status("运行中", "lan_running");
    assert!(watch.step(
        Instant::now(),
        || Ok(current.clone()),
        || {
            starts += 1;
            Ok(lan_status("运行中", "lan_running"))
        }
    ));
    // Drift after this generation saw the slice running: withdraw and wait for
    // the LAN owner/operator to clear the debt rather than starting over it.
    let drift = lan_status("需恢复", "nat_drift: table missing");
    assert!(!watch.step(
        Instant::now(),
        || Ok(drift.clone()),
        || {
            starts += 1;
            Ok(lan_status("运行中", "lan_running"))
        }
    ));
    assert_eq!(starts, 0);
    // Once it runs again, routes are published and the slice is no longer
    // this generation's to stop.
    assert!(watch.step(
        Instant::now(),
        || Ok(current.clone()),
        || {
            starts += 1;
            Ok(lan_status("运行中", "lan_running"))
        }
    ));
    assert_eq!(starts, 0);
    assert!(
        !watch.owned,
        "a slice the operator restarted is not ours to stop"
    );
}

#[test]
fn weighted_forwarding_only_lan_is_not_refused() {
    // `lan.masquerade #false` used to be refused here as "weighted uplinks
    // require LAN with ownct masquerading". It is a forwarding-only LAN now:
    // the surface is built and the NAT half is reported by `Active::degraded`.
    let dir = tempfile::tempdir().unwrap();
    let config = Config::parse(&format!(
        r#"schema 1
management {{
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{}"; }}
lan {{
    enabled #true
    interface "lan0"
    address "10.1.0.1/24"
    lease-path "{}"
    masquerade #false
}}
uplink "a" {{
    priority 1
    weight 1
    wan {{ interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1"; }}
}}
"#,
        dir.path().join("network.toml").display(),
        dir.path().join("leases.toml").display(),
    ))
    .unwrap();
    config.validate().unwrap();
    let surface = snapshot_lan(&config).unwrap();
    assert!(surface.enabled());
}

#[test]
fn weighted_without_lan_builds_a_disabled_surface() {
    // `lan.enabled #false` with weighted IPv6 and IPv4 is a reportable
    // degradation, not a refused configuration: IPv4 weighted routes install
    // and `Active::degraded` reports the IPv6 half. There is no slice to start
    // or stop, so the surface is disabled rather than an error.
    let dir = tempfile::tempdir().unwrap();
    let config = Config::parse(&format!(
        r#"schema 1
management {{
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}}
dns {{ upstream "192.0.2.1:53"; }}
network {{ state-path "{}"; }}
uplink "a" {{
    priority 1
    weight 1
    wan {{ interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1"; ipv6 #true; }}
}}
"#,
        dir.path().join("network.toml").display(),
    ))
    .unwrap();
    config.validate().unwrap();
    let codes = config.warnings().iter().map(|w| w.code).collect::<Vec<_>>();
    assert_eq!(codes, ["weighted_ipv6_unavailable", "ipv6_without_lan"]);
    let surface = snapshot_lan(&config).unwrap();
    assert!(!surface.enabled());
    assert_eq!(surface.status().unwrap().state, "已停用");
}
