use super::{AppState, serve_access};
use loimi_core::{
    Config, Error,
    config::WanMode,
    uplinks::{Uplink, select},
};
use std::{
    collections::HashMap,
    future::Future,
    time::{Duration, Instant},
};
use tokio::{sync::watch, time::sleep};

#[path = "live_policy.rs"]
pub(super) mod live_policy;

// A managed PPP interface may not exist until the peer starts. Bound
// acquisition by session readiness rather than physical carrier alone.
fn eligible(link: &Uplink) -> bool {
    link.wan.mode == WanMode::Pppoe
        || std::fs::read_to_string(format!("/sys/class/net/{}/carrier", link.wan.interface))
            .is_ok_and(|s| s.trim() == "1")
}

pub(super) struct Progress(watch::Sender<Option<Instant>>);
impl Progress {
    pub(super) fn waiting(&self) {
        self.0.send_if_modified(|deadline| {
            if deadline.is_none() {
                *deadline = Some(Instant::now());
                true
            } else {
                false
            }
        });
    }
    pub(super) fn ready(&self) {
        self.0.send_replace(None);
    }
}

#[test]
fn withdrawal_triggers_failover_without_acquisition_grace() {
    let (tx, rx) = watch::channel(Some(Instant::now() + Duration::from_secs(30)));
    let progress = Progress(tx);
    progress.waiting();
    assert!(rx.borrow().unwrap() > Instant::now());
    progress.ready();
    progress.waiting();
    assert!(rx.borrow().unwrap() <= Instant::now());
}

pub(super) async fn check_tcp(
    interface: &str,
    endpoint: std::net::SocketAddrV4,
) -> std::io::Result<()> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    socket.bind_device(Some(interface.as_bytes()))?;
    tokio::time::timeout(Duration::from_secs(1), socket.connect(endpoint.into())).await??;
    Ok(())
}

// A line whose weighted default could not be installed, or whose client
// preference was skipped because an external resource occupies its reserved
// identity. The gateway stays up; the line reports the reason instead of
// claiming selection.
pub(super) fn unavailable_reason(
    active: &loimi_core::active::Active,
    index: usize,
) -> Option<&'static str> {
    active.unavailable(index).or_else(|| {
        active
            .preference_conflict(index)
            .then_some(loimi_core::active::PREFERENCE_CONFLICT)
    })
}

// A selected line still reports when its per-client preference was skipped,
// so `selected: true` does not imply per-client policy is installed.
pub(super) fn selected_reason(active: &loimi_core::active::Active, index: usize) -> &'static str {
    if active.preference_conflict(index) {
        loimi_core::active::PREFERENCE_CONFLICT
    } else {
        "active"
    }
}

#[derive(Default)]
pub(super) struct Health {
    misses: u8,
    retries: u32,
}
impl Health {
    pub(super) fn observe(&mut self, success: bool, threshold: u8) -> bool {
        if success {
            *self = Self::default();
        } else {
            self.misses = self.misses.saturating_add(1);
        }
        self.misses >= threshold
    }
    fn backoff(&mut self) -> Duration {
        let delay = (30u64 << self.retries).min(300);
        self.retries = (self.retries + 1).min(4);
        Duration::from_secs(delay)
    }
}

#[test]
fn consecutive_failures_and_retry_limit() {
    let mut state = Health::default();
    for delay in [30, 60, 120, 240, 300, 300] {
        state.misses = 0;
        assert!(!state.observe(false, 2));
        assert!(state.observe(false, 2));
        assert_eq!(state.backoff().as_secs(), delay);
    }
    assert!(!state.observe(true, 2));
    assert!(!state.observe(false, 2));
    assert_eq!(state.backoff().as_secs(), 30);
}

/// Drive one multi-uplink generation against the long-lived management state.
///
/// The management listener/router are built once by `serve_with_lan`; a
/// generation only owns WAN/PPP/DHCP/LAN/NAT and publishes its selected uplink
/// and readiness through `AppState`.
pub(super) async fn serve_shared(
    state: AppState,
    config: &Config,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    config.validate()?;
    live_policy::supervise(config, async |policy| {
        if super::active::configured(config) {
            super::active::serve(&state, config, policy, shutdown).await
        } else {
            serve_primary_backup(&state, config, policy, shutdown).await
        }
    })
    .await?
}

async fn serve_primary_backup(
    state: &AppState,
    config: &Config,
    policy: watch::Receiver<live_policy::Snapshot>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    tokio::pin!(shutdown);
    let mut retry = HashMap::new();
    let mut health = HashMap::<String, Health>::new();
    let slots: HashMap<_, _> = config
        .uplinks
        .iter()
        .enumerate()
        .map(|(i, link)| (link.id.as_str(), i))
        .collect();
    let policy_open = |link: &Uplink| {
        policy
            .borrow()
            .get(slots[link.id.as_str()])
            .reason()
            .is_none()
    };
    let available = |link: &Uplink, retry: &HashMap<String, Instant>| {
        policy_open(link)
            && retry
                .get(&link.id)
                .is_none_or(|until| Instant::now() >= *until)
            && eligible(link)
    };
    loop {
        let preferred = |retry: &HashMap<String, Instant>| {
            select(&config.uplinks, |link| available(link, retry))
        };
        let Some(active) = preferred(&retry) else {
            // No eligible uplink: the management plane keeps serving and
            // reports waiting through the shared supervision state.
            state.supervision.set_waiting(true);
            state
                .supervision
                .set("wan", "waiting", "no eligible uplink");
            if let Some(flags) = state.weighted_flags() {
                for row in flags.write().unwrap().iter_mut() {
                    row.selected = false;
                    row.reason = "waiting";
                }
            }
            tokio::select! {
                _ = &mut shutdown => return Ok(()),
                _ = async {
                    while preferred(&retry).is_none() {
                        sleep(Duration::from_millis(500)).await;
                    }
                } => {}
            }
            continue;
        };
        tracing::info!(uplink=%active.id,"activating uplink");
        state.supervision.set_waiting(true);
        state
            .supervision
            .set("wan", "waiting", format!("activating uplink {}", active.id));
        if let Some(flags) = state.weighted_flags() {
            for row in flags.write().unwrap().iter_mut() {
                row.selected = false;
                row.reason = "waiting";
            }
        }
        let (tx, rx) = watch::channel(Some(Instant::now() + Duration::from_secs(30)));
        let mut finished = false;
        let mut failed = false;
        let mut delay = Duration::from_secs(60);
        let health = health.entry(active.id.clone()).or_default();
        health.misses = 0;
        let mut next = Instant::now();
        let stop = async {
            loop {
                tokio::select! {
                    _ = &mut shutdown => { finished = true; break; }
                    _ = sleep(Duration::from_millis(500)) => {}
                }
                if !policy_open(active) || !eligible(active) {
                    // Carrier already excludes this link. Do not penalize it for
                    // another minute once the physical connection returns.
                    break;
                }
                if rx.borrow().is_some() {
                    health.misses = 0;
                } else if let Some(probe) = active.probe
                    && Instant::now() >= next
                {
                    let result = tokio::select! {
                        _ = &mut shutdown => { finished = true; break; }
                        result = check_tcp(&active.wan.interface,probe.tcp) => result,
                    };
                    next = Instant::now() + Duration::from_secs(2);
                    if rx.borrow().is_some() {
                        health.misses = 0;
                        continue;
                    }
                    health.observe(result.is_ok(), probe.failures);
                    if let Err(error) = result {
                        tracing::warn!(uplink=%active.id,%error,misses=health.misses,"uplink TCP probe failed");
                    }
                }
                let deadline = *rx.borrow();
                let unhealthy = deadline.is_none()
                    && active
                        .probe
                        .is_some_and(|probe| health.misses >= probe.failures);
                if (unhealthy || deadline.is_some_and(|deadline| Instant::now() >= deadline))
                    && config
                        .uplinks
                        .iter()
                        .any(|link| link != active && available(link, &retry))
                {
                    if unhealthy {
                        delay = health.backoff();
                    }
                    failed = true;
                    break;
                }
                let Some(candidate) = preferred(&retry).filter(|link| *link != active) else {
                    continue;
                };
                if candidate.wan.mode == loimi_core::config::WanMode::Dhcp {
                    // Keep serving the backup while checking for a responsive server.
                    let offered = tokio::select! {
                        _ = &mut shutdown => { finished = true; break; }
                        result = loimi_core::dhcp_client::probe(&candidate.wan.interface) => result,
                    };
                    if !matches!(offered, Ok(true)) {
                        retry.insert(
                            candidate.id.clone(),
                            Instant::now() + Duration::from_secs(10),
                        );
                        continue;
                    }
                    if preferred(&retry) != Some(candidate) {
                        continue;
                    }
                }
                break;
            }
        };
        // Never cancel an owning future. Drain HTTP and release WAN/LAN
        // ownership before another access mode can publish its route.
        let result = serve_access(
            state,
            config,
            active.project(config),
            true,
            stop,
            Some(&Progress(tx)),
            &config.uplinks,
        )
        .await;
        if let Err(error) = result {
            if finished
                || !matches!(
                    error.stage(),
                    "wan"
                        | "pppoe"
                        | "wan_dhcp"
                        | "dhcp_client"
                        | "ipv6"
                        | "config_wan"
                        | "lan_start"
                        | "lan_bind"
                        | "lan_nat"
                )
                || error.message().contains("rollback failed")
            {
                return Err(error);
            }
            tracing::warn!(uplink=%active.id,%error,"activation failed");
            failed = true;
        }
        if finished {
            return Ok(());
        }
        if failed {
            retry.insert(active.id.clone(), Instant::now() + delay);
        }
    }
}
