use crate::quota::{Binding, sample_live};
use loimi_core::Config;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{oneshot, watch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::api) enum Gate {
    Open,
    Maintenance,
    QuotaLimit,
    QuotaUnavailable,
    MaintenanceUnavailable,
}

impl Gate {
    pub(in crate::api) fn reason(self) -> Option<&'static str> {
        match self {
            Self::Open => None,
            Self::Maintenance => Some("maintenance"),
            Self::QuotaLimit => Some("quota_limit"),
            Self::QuotaUnavailable => Some("quota_unavailable"),
            Self::MaintenanceUnavailable => Some("maintenance_unavailable"),
        }
    }
}

#[derive(Clone)]
pub(in crate::api) struct Snapshot(Arc<[Gate]>);
impl Snapshot {
    pub(in crate::api) fn get(&self, slot: usize) -> Gate {
        self.0[slot]
    }
}

struct Line {
    id: String,
    maintenance: Option<u32>,
    quota: Option<(String, Binding)>,
}
struct Policy {
    network_state: PathBuf,
    lines: Vec<Line>,
}

impl Policy {
    fn new(config: &Config) -> Self {
        Self {
            network_state: config.network.state_path.clone(),
            lines: config
                .uplinks
                .iter()
                .map(|link| Line {
                    id: link.id.clone(),
                    maintenance: link.maintenance_line,
                    quota: link.quota.as_ref().map(|quota| {
                        (
                            quota
                                .interface
                                .as_ref()
                                .unwrap_or(&link.wan.interface)
                                .clone(),
                            Binding {
                                sim: quota.sim,
                                outlet: quota.outlet,
                                group: quota.group,
                            },
                        )
                    }),
                })
                .collect(),
        }
    }

    fn evaluate(&self) -> Snapshot {
        let mut gates: Vec<_> = self
            .lines
            .iter()
            .map(|line| {
                if line.maintenance.is_some() {
                    Gate::MaintenanceUnavailable
                } else if line.quota.is_some() {
                    Gate::QuotaUnavailable
                } else {
                    Gate::Open
                }
            })
            .collect();
        if gates.iter().all(|gate| *gate == Gate::Open) {
            return Snapshot(gates.into());
        }
        let Ok((_lock, pinned)) = crate::state::governance(&self.network_state) else {
            return Snapshot(gates.into());
        };
        let at = time::OffsetDateTime::now_utc().unix_timestamp();
        let limits: Vec<_> = self
            .lines
            .iter()
            .enumerate()
            .filter_map(|(slot, line)| {
                line.quota
                    .as_ref()
                    .map(|(device, binding)| (slot, (device.as_str(), *binding)))
            })
            .collect();
        if !limits.is_empty() {
            let counters: Vec<_> = limits.iter().map(|(_, counter)| *counter).collect();
            let samples = sample_live(&pinned, &counters, at);
            for (index, &(slot, _)) in limits.iter().enumerate() {
                gates[slot] = match &samples {
                    Ok(results) => match results[index] {
                        Ok(true) => Gate::QuotaLimit,
                        Ok(false) => Gate::Open,
                        Err(_) => Gate::QuotaUnavailable,
                    },
                    Err(_) => Gate::QuotaUnavailable,
                };
            }
        }
        if self.lines.iter().any(|line| line.maintenance.is_some()) {
            let windows = u64::try_from(at)
                .map_err(|_| "invalid system time".to_owned())
                .and_then(|now| crate::maintenance::active_lines(&pinned, now));
            for (line, gate) in self.lines.iter().zip(&mut gates) {
                if let Some(id) = line.maintenance {
                    match &windows {
                        Ok(active) if active.contains(&id) => *gate = Gate::Maintenance,
                        Ok(_) if line.quota.is_none() => *gate = Gate::Open,
                        Ok(_) => {}
                        Err(_) => *gate = Gate::MaintenanceUnavailable,
                    }
                }
            }
        }
        Snapshot(gates.into())
    }
}

/// Run exactly one sampler for the full configuration, across projected generations.
pub(in crate::api) async fn supervise<T>(
    config: &Config,
    run: impl AsyncFnOnce(watch::Receiver<Snapshot>) -> T,
) -> Result<T, loimi_core::Error> {
    let policy = Arc::new(Policy::new(config));
    let sample = || {
        let policy = policy.clone();
        async move {
            tokio::task::spawn_blocking(move || policy.evaluate())
                .await
                .map_err(|error| loimi_core::Error::new("wan_policy", error.to_string()))
        }
    };
    let initial = sample().await?;
    for (line, &gate) in policy.lines.iter().zip(initial.0.iter()) {
        if let Some(reason) = gate.reason() {
            tracing::warn!(uplink=%line.id, reason, "WAN governance gate closed at startup");
        }
    }
    let (send, receive) = watch::channel(initial);
    let (stop, mut stopped) = oneshot::channel::<()>();
    let serving = async move {
        let value = run(receive).await;
        drop(stop);
        value
    };
    let monitor = async {
        let mut timer = tokio::time::interval(Duration::from_secs(2));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        timer.tick().await;
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => return Ok::<(), loimi_core::Error>(()),
                _ = timer.tick() => {},
            }
            let next = sample().await?;
            send.send_if_modified(|last| {
                if last.0 == next.0 {
                    return false;
                }
                for (slot, (&before, &after)) in last.0.iter().zip(next.0.iter()).enumerate() {
                    if before != after {
                        tracing::info!(uplink=%policy.lines[slot].id, ?before, ?after, "WAN governance gate changed");
                    }
                }
                *last = next;
                true
            });
        }
    };
    let (value, monitored) = tokio::join!(serving, monitor);
    monitored?;
    Ok(value)
}
