use super::{AppState, serve_access, serve_data_plane, uplinks};
use crate::{
    api::ApiError,
    wan_api::{self, LinkState, Pending, Update},
};
use axum::http::StatusCode;
use loimi_core::{Config, Error};
use serde::Serialize;
use std::{
    future::Future,
    os::fd::AsRawFd,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Notify, oneshot},
    time,
};

const READY_TIMEOUT: Duration = Duration::from_secs(45);
/// How long activation keeps observing a candidate static WAN link before it
/// gives up and rolls back. Bounded so a missing carrier reports `rolled_back`
/// instead of hanging the generation.
const ACTIVATION_VERIFY_WINDOW: Duration = Duration::from_secs(15);

#[derive(Clone, Serialize)]
pub(crate) struct Operation {
    schema_version: u32,
    operation_id: Option<u64>,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'static str>,
}

pub(crate) struct Control {
    baseline: Config,
    state: Mutex<(Operation, Option<Pending>)>,
    changed: Notify,
}

impl Control {
    pub(super) fn new(baseline: Config) -> Self {
        Self {
            baseline,
            state: Mutex::new((
                Operation {
                    schema_version: 1,
                    operation_id: None,
                    status: "idle",
                    error: None,
                },
                None,
            )),
            changed: Notify::new(),
        }
    }

    pub(crate) fn baseline(&self) -> &Config {
        &self.baseline
    }

    pub(crate) fn operation(&self) -> Operation {
        self.state.lock().unwrap().0.clone()
    }

    pub(crate) fn submit(&self, update: Update) -> Result<Operation, ApiError> {
        let mut state = self.state.try_lock().map_err(|_| busy())?;
        if state.0.status == "applying" {
            return Err(busy());
        }
        if state.0.status == "rollback_failed" {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "wan_apply",
                "WAN rollback failed; inspect and recover the gateway before retrying",
            ));
        }
        let pending = wan_api::prepare(&self.baseline, update)?;
        state.0.operation_id = Some(state.0.operation_id.unwrap_or(0) + 1);
        state.0.status = "applying";
        state.0.error = None;
        state.1 = Some(pending);
        self.changed.notify_one();
        Ok(state.0.clone())
    }

    pub(crate) fn save<T>(
        &self,
        work: impl FnOnce() -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let state = self.state.try_lock().map_err(|_| busy())?;
        // Saving a desired WAN configuration is a file operation, not an
        // activation. Only an in-flight generation owns the baseline and must
        // refuse concurrent saves; `rollback_failed` blocks activation, not
        // preparation of the configuration an operator needs to recover.
        if state.0.status == "applying" {
            return Err(busy());
        }
        work()
    }

    /// Only WAN activation is blocked by `applying`/`rollback_failed`;
    /// configuration save, login, admin and read-only diagnostics stay
    /// available to recover.
    pub(super) fn activation_blocked(&self) -> bool {
        self.state.try_lock().map_or(true, |state| {
            matches!(state.0.status, "applying" | "rollback_failed")
        })
    }

    /// Re-run the current generation after `rollback_failed`.
    ///
    /// Recovery is not a retry of the candidate: the candidate was discarded
    /// and the saved configuration is the baseline again. The status becomes
    /// `applying` only while the supervisor actually re-establishes the
    /// current generation; success is recorded as `recovered` only after
    /// readiness was observed, and any failure returns to `rollback_failed`.
    pub(crate) fn recover(&self) -> Result<Operation, ApiError> {
        let mut state = self.state.try_lock().map_err(|_| busy())?;
        if state.0.status != "rollback_failed" {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "wan_apply",
                "WAN is not in rollback_failed state; nothing to recover",
            ));
        }
        if state.1.is_some() {
            return Err(busy());
        }
        state.0.operation_id = Some(state.0.operation_id.unwrap_or(0) + 1);
        state.0.status = "applying";
        state.0.error = Some("recovering current WAN generation");
        self.changed.notify_one();
        Ok(state.0.clone())
    }

    fn finish(&self, status: &'static str, error: Option<&'static str>) {
        let mut state = self.state.lock().unwrap();
        state.0.status = status;
        state.0.error = error;
    }
}

pub(crate) fn busy() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "wan_apply",
        "another WAN update is in progress",
    )
}

enum Readiness {
    Waiting,
    Ready,
    Weighted(Arc<RwLock<Vec<LinkState>>>),
}

impl Readiness {
    fn routes_ready(&self, candidate: bool) -> bool {
        match self {
            Self::Ready => true,
            Self::Waiting => false,
            Self::Weighted(flags) => flags.read().is_ok_and(|r| {
                if candidate {
                    !r.is_empty() && r.iter().all(|link| link.selected)
                } else {
                    r.iter().any(|link| link.selected)
                }
            }),
        }
    }
}

#[test]
fn partial_weighted_routes_restore_service_but_do_not_establish_a_candidate() {
    let flags = Arc::new(RwLock::new(vec![
        LinkState {
            selected: true,
            reason: "active",
        },
        LinkState {
            selected: false,
            reason: "awaiting_lease",
        },
    ]));
    let status = Readiness::Weighted(flags.clone());
    assert!(status.routes_ready(false));
    assert!(!status.routes_ready(true));
    flags.write().unwrap()[1].selected = true;
    assert!(status.routes_ready(true));
}
struct Context {
    control: Arc<Control>,
    readiness: Mutex<Readiness>,
    candidate: bool,
    weighted_links: Mutex<Option<Vec<loimi_core::uplinks::Uplink>>>,
}

// Attach the transaction context to routers rebuilt by a generation supervisor.
tokio::task_local! { static CONTEXT: Context; }

pub(super) fn control() -> Option<Arc<Control>> {
    CONTEXT.try_with(|c| c.control.clone()).ok()
}

fn readiness(value: Readiness) {
    let _ = CONTEXT.try_with(|c| *c.readiness.lock().unwrap() = value);
}

pub(super) fn waiting() {
    readiness(Readiness::Waiting);
}
pub(super) fn ready() {
    readiness(Readiness::Ready);
}
pub(super) fn weighted(flags: Arc<RwLock<Vec<LinkState>>>) {
    readiness(Readiness::Weighted(flags));
}

pub(super) fn weighted_snapshot(config: &Config) {
    let _ = CONTEXT.try_with(|c| {
        if c.candidate {
            *c.weighted_links.lock().unwrap() = Some(config.uplinks.clone());
        }
    });
}

async fn generation_ready() -> bool {
    let (flags, links) = match CONTEXT.with(|c| {
        let state = c.readiness.lock().unwrap();
        if !state.routes_ready(c.candidate) {
            return Err(false);
        }
        match &*state {
            Readiness::Weighted(flags) if c.candidate => {
                let links = c.weighted_links.lock().unwrap().clone().ok_or(false)?;
                Ok((flags.clone(), links))
            }
            _ => Err(true),
        }
    }) {
        Ok(candidate) => candidate,
        Err(ready) => return ready,
    };
    if !flags.read().is_ok_and(|state| state.len() == links.len()) {
        return false;
    }
    let mut checks = tokio::task::JoinSet::new();
    for link in links {
        checks.spawn(check_weighted_link(link));
    }
    while let Some(result) = checks.join_next().await {
        if !matches!(result, Ok(true)) {
            return false;
        }
    }
    // The access driver may have replaced or torn down this projection while
    // probes were in flight. Do not combine evidence from different snapshots.
    CONTEXT.with(|c| {
        let state = c.readiness.lock().unwrap();
        matches!(&*state, Readiness::Weighted(current) if Arc::ptr_eq(current, &flags))
            && state.routes_ready(c.candidate)
    })
}

async fn check_weighted_link(link: loimi_core::uplinks::Uplink) -> bool {
    let carrier = || {
        std::fs::read_to_string(format!("/sys/class/net/{}/carrier", link.wan.interface))
            .is_ok_and(|value| value.trim() == "1")
    };
    if !carrier() {
        return false;
    }
    let gateway_ready = match link.wan.mode {
        loimi_core::config::WanMode::Static => {
            let Ok(plan) = link.wan.plan() else {
                return false;
            };
            tokio::task::spawn_blocking(move || {
                trigger_neighbor(&plan).is_ok() && neighbor_reachable(&plan).unwrap_or(false)
            })
            .await
            .unwrap_or(false)
        }
        // A routed, projected PPP session has no Ethernet next hop.
        loimi_core::config::WanMode::Pppoe => link.wan.ppp_address.is_some(),
        loimi_core::config::WanMode::Dhcp => false,
    };
    gateway_ready
        && match link.probe {
            Some(probe) => uplinks::check_tcp(&link.wan.interface, probe.tcp)
                .await
                .is_ok(),
            None => true,
        }
        && carrier()
}

struct Generation {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), Error>>,
    ready: oneshot::Receiver<()>,
}

impl Generation {
    fn spawn(
        listener: &std::net::TcpListener,
        config: Config,
        control: &Arc<Control>,
        candidate: bool,
    ) -> Result<Self, Error> {
        let listener = TcpListener::from_std(listener.try_clone()?)?;
        let (stop, stopped) = oneshot::channel();
        let (publish, ready) = oneshot::channel();
        let context = Context {
            control: control.clone(),
            readiness: Mutex::new(Readiness::Waiting),
            candidate,
            weighted_links: Mutex::new(None),
        };
        let task = tokio::spawn(CONTEXT.scope(context, async move {
            let run = async {
                let shutdown = async {
                    let _ = stopped.await;
                };
                if config.uplinks.is_empty() {
                    serve_access(listener, config, true, shutdown, None, &[]).await
                } else {
                    uplinks::supervise(listener, &config, shutdown).await
                }
            };
            let report = async {
                loop {
                    if generation_ready().await {
                        let _ = publish.send(());
                        break;
                    }
                    time::sleep(if candidate {
                        Duration::from_millis(200)
                    } else {
                        Duration::from_millis(25)
                    })
                    .await;
                }
            };
            tokio::pin!(run);
            tokio::select! {
                biased;
                result = &mut run => result,
                _ = report => run.await,
            }
        }));
        Ok(Self { stop, task, ready })
    }

    /// Spawn one data-plane generation behind the long-lived management plane.
    /// The shared management state and LAN owner outlive the generation; it
    /// only drives WAN/PPP/DHCP/IPv6 and reports readiness through the same
    /// task-local context as the legacy path.
    fn spawn_shared(
        config: Config,
        state: AppState,
        control: &Arc<Control>,
        candidate: bool,
    ) -> Result<Self, Error> {
        let (stop, stopped) = oneshot::channel();
        let (publish, ready) = oneshot::channel();
        let context = Context {
            control: control.clone(),
            readiness: Mutex::new(Readiness::Waiting),
            candidate,
            weighted_links: Mutex::new(None),
        };
        let task = tokio::spawn(CONTEXT.scope(context, async move {
            let shutdown = async move {
                let _ = stopped.await;
            };
            let run = serve_data_plane(config, state, candidate, shutdown);
            tokio::pin!(run);
            let report = async {
                loop {
                    if generation_ready().await {
                        let _ = publish.send(());
                        break;
                    }
                    time::sleep(if candidate {
                        Duration::from_millis(200)
                    } else {
                        Duration::from_millis(25)
                    })
                    .await;
                }
            };
            tokio::select! {
                biased;
                result = &mut run => result,
                _ = report => run.await,
            }
        }));
        Ok(Self { stop, task, ready })
    }

    async fn stop(self) -> Result<(), Error> {
        drop(self.stop);
        result(self.task.await)
    }

    async fn establish(&mut self) -> Result<(), &'static str> {
        match time::timeout(READY_TIMEOUT, &mut self.ready).await {
            Ok(Ok(())) if !self.task.is_finished() => Ok(()),
            Ok(_) => Err("WAN generation exited before readiness"),
            Err(_) => Err("WAN readiness deadline exceeded"),
        }
    }
}

fn trigger_neighbor(plan: &loimi_core::wan::WanPlan) -> std::io::Result<()> {
    let socket = std::net::UdpSocket::bind((plan.address, 0))?;
    let name = std::ffi::CString::new(plan.interface.as_str())?;
    // SAFETY: the valid socket and NUL-terminated name live through setsockopt.
    if unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            name.as_ptr().cast(),
            name.as_bytes_with_nul().len() as _,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    socket.send_to(&[], (plan.gateway, 9)).map(|_| ())
}

fn neighbor_reachable(plan: &loimi_core::wan::WanPlan) -> std::io::Result<bool> {
    let output = std::process::Command::new("ip")
        .args([
            "-j",
            "-4",
            "neigh",
            "show",
            "to",
            &plan.gateway.to_string(),
            "dev",
            &plan.interface,
            "nud",
            "reachable",
        ])
        .output()?;
    Ok(output.status.success()
        && serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout)
            .is_ok_and(|v| v.iter().any(|r| r["lladdr"].is_string())))
}

fn result(join: Result<Result<(), Error>, tokio::task::JoinError>) -> Result<(), Error> {
    join.map_err(|e| Error::new("wan_worker", e.to_string()))?
}

fn check_candidate_link(config: &Config) -> Result<(), &'static str> {
    use loimi_core::config::WanMode;

    // Weighted generations have their own selected-link readiness. A single
    // static generation can start without carrier, so check before publishing
    // its settings, not during ordinary startup or restoration.
    if config.uplinks.is_empty()
        && let Some(wan) = &config.wan
        && wan.mode == WanMode::Static
    {
        let status = wan
            .plan()
            .and_then(|plan| plan.status())
            .map_err(|_| "could not verify candidate static WAN link")?;
        if status["admin_up"].as_bool() != Some(true) {
            return Err("candidate static WAN interface is not up");
        }
        if status["carrier"].as_bool() != Some(true) {
            return Err("candidate static WAN has no carrier");
        }
        // Trigger neighbor resolution without requiring an ICMP echo responder.
        // Only a confirmed neighbor on this interface is evidence of a live next hop.
        let plan = wan.plan().map_err(|_| "invalid static WAN plan")?;
        trigger_neighbor(&plan).map_err(|_| "cannot reach WAN gateway")?;
        for _ in 0..30 {
            if neighbor_reachable(&plan).map_err(|_| "cannot read gateway neighbor")? {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        return Err("static WAN gateway did not respond");
    }
    Ok(())
}

/// Bounded activation check for a static single-WAN candidate.
///
/// Saving and activating are separate: a candidate may be saved while its
/// link is absent. Activation retries observation for a bounded window before
/// giving up and rolling back; it never requires the link to be ready at save
/// time. Only failures of this observation are retried here — nothing is
/// written while waiting.
fn verify_candidate_link_now(config: &Config) -> Result<(), &'static str> {
    let deadline = std::time::Instant::now() + ACTIVATION_VERIFY_WINDOW;
    loop {
        let last = match check_candidate_link(config) {
            Ok(()) => return Ok(()),
            Err(reason) => reason,
        };
        if std::time::Instant::now() >= deadline {
            return Err(last);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn finish_shared(
    control: &Control,
    state: &AppState,
    status: &'static str,
    error: Option<&'static str>,
) {
    control.finish(status, error);
    let (lifecycle, reason) = match status {
        "applied" | "recovered" => ("ready", status),
        "rolled_back" => ("degraded", error.unwrap_or(status)),
        "rollback_failed" => ("needs_recovery", error.unwrap_or("WAN rollback failed")),
        _ => ("degraded", status),
    };
    state.supervision.set("wan", lifecycle, reason);
}

/// Legacy generation supervisor that owns the listener (weighted uplinks and the
/// pre-shared single-WAN path).
pub(super) async fn supervise(
    listener: TcpListener,
    effective: Config,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let socket = listener.into_std()?;
    let control = Arc::new(Control::new(effective.clone()));
    let mut current = effective;
    let mut generation = Some(Generation::spawn(
        &socket,
        current.clone(),
        &control,
        false,
    )?);
    tokio::pin!(shutdown);
    loop {
        let mut stop_now = false;
        if let Some(running) = generation.as_mut() {
            tokio::select! {
                biased;
                _ = &mut shutdown => stop_now = true,
                outcome = &mut running.task => return result(outcome),
                _ = control.changed.notified() => {}
            }
        } else {
            tokio::select! {
                biased;
                _ = &mut shutdown => return Ok(()),
                _ = control.changed.notified() => {}
            }
        }
        if stop_now && let Some(running) = generation.take() {
            return running.stop().await;
        }
        let pending = control.state.lock().unwrap().1.take();
        let Some(pending) = pending else {
            // `recover()` re-arms the current generation after a rollback
            // failure; no candidate is pending in that case. Recovery is not
            // a retry of the candidate: the saved configuration is the
            // baseline again, and success is reported only after readiness.
            if let Some(running) = generation.take()
                && let Err(error) = running.stop().await
            {
                tracing::error!(
                    stage = error.stage(),
                    "current WAN cleanup failed during recovery"
                );
                control.finish(
                    "rollback_failed",
                    Some("current WAN cleanup failed during recovery; inspect the gateway"),
                );
                continue;
            }
            match Generation::spawn(&socket, current.clone(), &control, false) {
                Ok(mut next) => {
                    let ready = tokio::select! {
                        biased;
                        _ = &mut shutdown => return next.stop().await,
                        ready = next.establish() => ready,
                    };
                    match ready {
                        Ok(()) => {
                            generation = Some(next);
                            control.finish("recovered", None);
                        }
                        Err(reason) => {
                            tracing::warn!(%reason, "WAN recovery did not reach readiness");
                            let _ = next.stop().await;
                            control.finish(
                                "rollback_failed",
                                Some("WAN recovery did not reach readiness; inspect the gateway"),
                            );
                        }
                    }
                }
                Err(_) => {
                    control.finish("rollback_failed", Some("could not restart current WAN"));
                }
            }
            continue;
        };
        if let Some(running) = generation.take()
            && let Err(error) = running.stop().await
        {
            tracing::error!(stage = error.stage(), "previous WAN cleanup failed");
            drop(pending);
            control.finish(
                "rollback_failed",
                Some("previous WAN cleanup failed; inspect the gateway before retrying"),
            );
            continue;
        }
        let candidate = pending.candidate.clone();
        let (error, disk_restored) =
            match Generation::spawn(&socket, candidate.clone(), &control, true) {
                Err(error) => {
                    tracing::warn!(stage = error.stage(), "cannot start candidate WAN");
                    drop(pending);
                    ("could not start candidate WAN", true)
                }
                Ok(mut next) => {
                    let ready = tokio::select! {
                        biased;
                        _ = &mut shutdown => return next.stop().await,
                        ready = next.establish() => ready,
                    };
                    let (error, disk_restored) = match ready {
                        Ok(()) => match tokio::task::spawn_blocking(move || {
                            // Activation checks the candidate link for a bounded
                            // window before persisting it. Save never required
                            // the link to be ready; a failure here rolls back.
                            if let Err(reason) = verify_candidate_link_now(&pending.candidate) {
                                return Err((reason, true));
                            }
                            pending.commit().map_err(|restored| {
                                ("could not save active WAN configuration", restored)
                            })
                        })
                        .await
                        {
                            Ok(Ok(())) => {
                                current = candidate;
                                generation = Some(next);
                                control.finish("applied", None);
                                continue;
                            }
                            Ok(Err(failed)) => failed,
                            Err(_) => ("WAN storage outcome is unknown", false),
                        },
                        Err(error) => {
                            drop(pending);
                            (error, true)
                        }
                    };
                    if let Err(cleanup) = next.stop().await {
                        tracing::warn!(
                            stage = cleanup.stage(),
                            "candidate WAN stopped with an error"
                        );
                        if cleanup.stage() == "wan_cleanup"
                            || cleanup.message().contains("rollback failed")
                        {
                            control.finish(
                            "rollback_failed",
                            Some(
                                "candidate WAN cleanup failed; inspect the gateway before retrying",
                            ),
                        );
                            continue;
                        }
                    }
                    (error, disk_restored)
                }
            };
        match Generation::spawn(&socket, current.clone(), &control, false) {
            Ok(mut previous) => {
                let restored = tokio::select! {
                    biased;
                    _ = &mut shutdown => return previous.stop().await,
                    ready = previous.establish() => ready,
                };
                if restored.is_ok() {
                    generation = Some(previous);
                    if disk_restored {
                        control.finish("rolled_back", Some(error));
                    } else {
                        control.finish(
                            "rollback_failed",
                            Some("previous WAN is active but saved configuration is uncertain"),
                        );
                    }
                } else {
                    let _ = previous.stop().await;
                    control.finish("rollback_failed", Some("previous WAN did not become ready"));
                }
            }
            Err(_) => {
                control.finish("rollback_failed", Some("could not restart previous WAN"));
            }
        }
    }
}

/// Supervise the single-WAN data plane behind the long-lived management plane.
///
/// Same activation/verification/rollback/recovery loop as [`supervise`], but each
/// generation is driven by [`serve_data_plane`] against shared management state
/// instead of owning the listener. Operation outcomes are mirrored into
/// `Supervision` so the management plane can report them.
pub(super) async fn supervise_shared(
    control: Arc<Control>,
    state: AppState,
    effective: Config,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let mut current = effective;
    let mut generation = Some(Generation::spawn_shared(
        current.clone(),
        state.clone(),
        &control,
        false,
    )?);
    tokio::pin!(shutdown);
    loop {
        let mut stop_now = false;
        if let Some(running) = generation.as_mut() {
            tokio::select! {
                biased;
                _ = &mut shutdown => stop_now = true,
                outcome = &mut running.task => return result(outcome),
                _ = control.changed.notified() => {}
            }
        } else {
            tokio::select! {
                biased;
                _ = &mut shutdown => return Ok(()),
                _ = control.changed.notified() => {}
            }
        }
        if stop_now && let Some(running) = generation.take() {
            return running.stop().await;
        }
        let pending = control.state.lock().unwrap().1.take();
        let Some(pending) = pending else {
            // `recover()` re-arms the current generation after a rollback
            // failure; no candidate is pending in that case. Recovery is not
            // a retry of the candidate: the saved configuration is the
            // baseline again, and success is reported only after readiness.
            if let Some(running) = generation.take()
                && let Err(error) = running.stop().await
            {
                tracing::error!(
                    stage = error.stage(),
                    "current WAN cleanup failed during recovery"
                );
                finish_shared(
                    &control,
                    &state,
                    "rollback_failed",
                    Some("current WAN cleanup failed during recovery; inspect the gateway"),
                );
                continue;
            }
            match Generation::spawn_shared(current.clone(), state.clone(), &control, false) {
                Ok(mut next) => {
                    let ready = tokio::select! {
                        biased;
                        _ = &mut shutdown => return next.stop().await,
                        ready = next.establish() => ready,
                    };
                    match ready {
                        Ok(()) => {
                            generation = Some(next);
                            finish_shared(&control, &state, "recovered", None);
                        }
                        Err(reason) => {
                            tracing::warn!(%reason, "WAN recovery did not reach readiness");
                            let _ = next.stop().await;
                            finish_shared(
                                &control,
                                &state,
                                "rollback_failed",
                                Some("WAN recovery did not reach readiness; inspect the gateway"),
                            );
                        }
                    }
                }
                Err(_) => {
                    finish_shared(
                        &control,
                        &state,
                        "rollback_failed",
                        Some("could not restart current WAN"),
                    );
                }
            }
            continue;
        };
        if let Some(running) = generation.take()
            && let Err(error) = running.stop().await
        {
            tracing::error!(stage = error.stage(), "previous WAN cleanup failed");
            drop(pending);
            finish_shared(
                &control,
                &state,
                "rollback_failed",
                Some("previous WAN cleanup failed; inspect the gateway before retrying"),
            );
            continue;
        }
        let candidate = pending.candidate.clone();
        let (error, disk_restored) = match Generation::spawn_shared(
            candidate.clone(),
            state.clone(),
            &control,
            true,
        ) {
            Err(error) => {
                tracing::warn!(stage = error.stage(), "cannot start candidate WAN");
                drop(pending);
                ("could not start candidate WAN", true)
            }
            Ok(mut next) => {
                let ready = tokio::select! {
                    biased;
                    _ = &mut shutdown => return next.stop().await,
                    ready = next.establish() => ready,
                };
                let (error, disk_restored) = match ready {
                    Ok(()) => match tokio::task::spawn_blocking(move || {
                        // Activation checks the candidate link for a bounded
                        // window before persisting it. Save never required
                        // the link to be ready; a failure here rolls back.
                        if let Err(reason) = verify_candidate_link_now(&pending.candidate) {
                            return Err((reason, true));
                        }
                        pending.commit().map_err(|restored| {
                            ("could not save active WAN configuration", restored)
                        })
                    })
                    .await
                    {
                        Ok(Ok(())) => {
                            current = candidate;
                            generation = Some(next);
                            finish_shared(&control, &state, "applied", None);
                            continue;
                        }
                        Ok(Err(failed)) => failed,
                        Err(_) => ("WAN storage outcome is unknown", false),
                    },
                    Err(error) => {
                        drop(pending);
                        (error, true)
                    }
                };
                if let Err(cleanup) = next.stop().await {
                    tracing::warn!(
                        stage = cleanup.stage(),
                        "candidate WAN stopped with an error"
                    );
                    if cleanup.stage() == "wan_cleanup"
                        || cleanup.message().contains("rollback failed")
                    {
                        finish_shared(
                            &control,
                            &state,
                            "rollback_failed",
                            Some(
                                "candidate WAN cleanup failed; inspect the gateway before retrying",
                            ),
                        );
                        continue;
                    }
                }
                (error, disk_restored)
            }
        };
        match Generation::spawn_shared(current.clone(), state.clone(), &control, false) {
            Ok(mut previous) => {
                let restored = tokio::select! {
                    biased;
                    _ = &mut shutdown => return previous.stop().await,
                    ready = previous.establish() => ready,
                };
                if restored.is_ok() {
                    generation = Some(previous);
                    if disk_restored {
                        finish_shared(&control, &state, "rolled_back", Some(error));
                    } else {
                        finish_shared(
                            &control,
                            &state,
                            "rollback_failed",
                            Some("previous WAN is active but saved configuration is uncertain"),
                        );
                    }
                } else {
                    let _ = previous.stop().await;
                    finish_shared(
                        &control,
                        &state,
                        "rollback_failed",
                        Some("previous WAN did not become ready"),
                    );
                }
            }
            Err(_) => {
                finish_shared(
                    &control,
                    &state,
                    "rollback_failed",
                    Some("could not restart previous WAN"),
                );
            }
        }
    }
}
