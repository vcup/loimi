use super::{serve_access, serve_waiting, uplinks};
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
    fn new(baseline: Config) -> Self {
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
        if matches!(state.0.status, "applying" | "rollback_failed") {
            return Err(busy());
        }
        work()
    }

    pub(super) fn mutation_blocked(&self) -> bool {
        self.state.try_lock().map_or(true, |state| {
            matches!(state.0.status, "applying" | "rollback_failed")
        })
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

pub(super) async fn supervise(
    listener: TcpListener,
    effective: Config,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Error> {
    let socket = listener.into_std()?;
    let control = Arc::new(Control::new(effective.clone()));
    let mut current = effective;
    let mut generation = Generation::spawn(&socket, current.clone(), &control, false)?;
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => return generation.stop().await,
            outcome = &mut generation.task => return result(outcome),
            _ = control.changed.notified() => {}
        }
        let pending = control
            .state
            .lock()
            .unwrap()
            .1
            .take()
            .expect("notification owns a candidate");
        if let Err(error) = generation.stop().await {
            tracing::error!(stage = error.stage(), "previous WAN cleanup failed");
            drop(pending);
            control.finish(
                "rollback_failed",
                Some("previous WAN cleanup failed; inspect the gateway before retrying"),
            );
            break;
        }
        let candidate = pending.candidate.clone();
        let (error, disk_restored) =
            match Generation::spawn(&socket, candidate.clone(), &control, true) {
                Err(error) => {
                    tracing::warn!(stage = error.stage(), "cannot start candidate WAN");
                    drop(pending);
                    ("could not start candidate WAN", true)
                }
                Ok(next) => {
                    generation = next;
                    let ready = tokio::select! {
                        biased;
                        _ = &mut shutdown => return generation.stop().await,
                        ready = generation.establish() => ready,
                    };
                    let (error, disk_restored) = match ready {
                        Ok(()) => match tokio::task::spawn_blocking(move || {
                            check_candidate_link(&pending.candidate)
                                .map_err(|error| (error, true))?;
                            pending.commit().map_err(|restored| {
                                ("could not save active WAN configuration", restored)
                            })
                        })
                        .await
                        {
                            Ok(Ok(())) => {
                                current = candidate;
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
                    if let Err(cleanup) = generation.stop().await {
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
                            break;
                        }
                    }
                    (error, disk_restored)
                }
            };
        match Generation::spawn(&socket, current.clone(), &control, false) {
            Ok(previous) => generation = previous,
            Err(_) => {
                control.finish("rollback_failed", Some("could not restart previous WAN"));
                break;
            }
        }
        let restored = tokio::select! {
            biased;
            _ = &mut shutdown => return generation.stop().await,
            ready = generation.establish() => ready,
        };
        if restored.is_ok() {
            if disk_restored {
                control.finish("rolled_back", Some(error));
            } else {
                control.finish(
                    "rollback_failed",
                    Some("previous WAN is active but saved configuration is uncertain"),
                );
            }
        } else {
            if let Err(error) = generation.stop().await {
                tracing::error!(stage = error.stage(), "previous WAN did not recover");
            }
            control.finish("rollback_failed", Some("previous WAN did not become ready"));
            break;
        }
    }
    // Keep failure status readable without claiming ownership or readiness.
    CONTEXT
        .scope(
            Context {
                control,
                readiness: Mutex::new(Readiness::Waiting),
                candidate: false,
                weighted_links: Mutex::new(None),
            },
            async {
                serve_waiting(
                    TcpListener::from_std(socket)?,
                    &current,
                    &[],
                    std::future::pending(),
                    shutdown,
                )
                .await
            },
        )
        .await
        .map(|_| ())
}
