use super::uplinks::live_policy::Snapshot;
use super::{ApiError, LanSurface, NetworkService, StatusCode, management_router};
use crate::wan_api::LinkState;
use loimi_core::{Config, Error, active::Active, config::WanMode};
use std::{
    future::Future,
    sync::{Arc, mpsc},
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

pub(super) fn configured(config: &Config) -> bool {
    config.uplinks.iter().any(|link| link.weight.is_some())
}

pub(super) fn allow_manual_lan(config: &Config) -> Result<(), ApiError> {
    if configured(config) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "uplinks",
            "weighted uplinks require gateway-managed LAN startup and shutdown",
        ));
    }
    Ok(())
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
        lan.start()?;
        if ready.send(Vec::new()).is_ok() {
            let _ = updates.recv();
        }
        return lan.stop().map(|_| ());
    }
    let mut config = config;
    config.lan.tcx_order = super::tcx::desired(&config)?;
    let mut active = Active::prepare_projected(&config, leased, &published.slots)?;
    if let Err(error) = lan.start() {
        // A refused start does not grant ownership of the LAN.
        return combine(Err(error), active.cleanup());
    }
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
        loop {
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
    let result = combine(result, lan.stop().map(|_| ()));
    combine(result, active.cleanup())
}

pub(super) async fn serve(
    listener: TcpListener,
    config: &Config,
    policy: tokio::sync::watch::Receiver<Snapshot>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let listener = listener.into_std()?;
    let (halt, halted) = oneshot::channel();
    let runtime = dhcp::run(config, &listener, policy, halted);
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
    let plan = LanPlan::from_config(config)?
        .ok_or_else(|| Error::new("config_lan", "weighted uplinks require LAN"))?;
    if config.uplinks.is_empty() {
        let mut deps = LanDependencies::system(&plan)?;
        deps.nat = Arc::new(LocalOnly::default());
        let service = LanService::new(config, deps)?;
        return LanSurface::with_dependencies(config, Some(plan), Some(service));
    }
    if !plan.masquerade() {
        return Err(Error::new(
            "config_lan",
            "weighted uplinks require LAN with ownct masquerading",
        ));
    }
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
    listener: &std::net::TcpListener,
    desired: &Config,
    config: &Config,
    leased: Vec<String>,
    dns: tokio::sync::watch::Receiver<Option<Config>>,
    policy: tokio::sync::watch::Receiver<Snapshot>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let listener = TcpListener::from_std(listener.try_clone()?)?;
    let lan = Arc::new(snapshot_lan(config)?);
    let network = Arc::new(NetworkService::new(config)?);
    let slots = publication_slots(desired, config);
    let mut flags: Vec<_> = desired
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
        flags[slot] = inactive("starting");
    }
    let published = Published {
        flags: Arc::new(std::sync::RwLock::new(flags)),
        slots,
    };
    let app = management_router(
        config,
        network,
        lan.clone(),
        false,
        false,
        &desired.uplinks,
        Some(published.flags.clone()),
    )
    .map_err(|error| Error::new("api_router", error.message))?;
    super::wan_apply::weighted_snapshot(config);
    let (halt, halted) = oneshot::channel::<()>();
    let runtime = generation(config, leased, lan, published, dns, policy, async {
        let _ = halted.await;
    });
    tokio::pin!(runtime);
    let (drain, drained) = oneshot::channel();
    let server = super::serve_management(listener, app, async {
        let _ = drained.await;
    });
    let serving = async { server.await.map_err(Error::from) };
    tokio::pin!(serving);

    let result = tokio::select! {
        result = &mut runtime => {
            super::wan_apply::waiting();
            let _ = drain.send(());
            return combine(serving.await, result);
        }
        result = &mut serving => result,
        _ = shutdown => {
            super::wan_apply::waiting();
            let _ = drain.send(());
            serving.await
        }
    };
    super::wan_apply::waiting();
    drop(halt);
    combine(result, runtime.await)
}

#[path = "active_dhcp.rs"]
mod dhcp;

struct Published {
    flags: Arc<std::sync::RwLock<Vec<LinkState>>>,
    slots: Vec<usize>,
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
    let Ok(enabled) = started.await else {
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
        _ = shutdown => Ok(()),
    };
    drop(stop);
    combine(result, worker.await.map_err(join_error)?)
}

#[test]
fn weighted_lan_is_owned_by_the_gateway() {
    let mut config = Config::parse(
        r#"schema 1
management {
    listen "127.0.0.1:8080"
    token "01234567890123456789012345678901"
}
dns { upstream "192.0.2.1:53"; }
uplink "a" {
    priority 1
    weight 1
    wan { interface "wan0"; address "192.0.2.2/24"; gateway "192.0.2.1"; }
}
uplink "b" {
    priority 2
    weight 256
    wan { interface "wan1"; address "198.51.100.2/24"; gateway "198.51.100.1"; }
}
"#,
    )
    .unwrap();
    assert_eq!(
        allow_manual_lan(&config).unwrap_err().status,
        StatusCode::CONFLICT
    );
    for link in &mut config.uplinks {
        link.weight = None;
    }
    allow_manual_lan(&config).unwrap();
}
