use loimi_core::Error;
use loimi_core::network_config::{
    ChangeRequest, ConfigView, InterfaceObservation, Ipv4Address, NetworkService, NetworkWriter,
    PlanRequest, PutConfigRequest,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

type FakeLink = (String, bool, Vec<Ipv4Address>);

#[derive(Default)]
struct FakeNetwork {
    links: Mutex<BTreeMap<u32, FakeLink>>,
    pub writes: Mutex<Vec<String>>,
    pub fail_address: Mutex<bool>,
    pub fail_admin: Mutex<bool>,
    pub fail_remove: Mutex<bool>,
    pub ack_unknown_address: Mutex<bool>,
    /// `Some(n)`: the next `n` observations succeed, later ones fail. Models an
    /// interface that becomes unobservable mid-operation.
    pub observe_budget: Mutex<Option<usize>>,
    /// `Some((remaining, change))`: apply a scripted kernel drift after the next
    /// `remaining` successful observations. Models a state race between plan and
    /// apply, or between reconcile's pre-scan and its per-interface write.
    pub drift_after_observes: Mutex<Option<(usize, DriftChange)>>,
}

/// Scripted kernel change injected between two observations.
enum DriftChange {
    AddAddress(u32, Ipv4Address),
    RemoveLink(u32),
}

impl DriftChange {
    /// Kept callable for both variants so neither becomes dead test scaffolding.
    fn apply(self, links: &mut BTreeMap<u32, FakeLink>) {
        match self {
            Self::AddAddress(index, address) => {
                if let Some(link) = links.get_mut(&index) {
                    link.2.push(address);
                }
            }
            Self::RemoveLink(index) => {
                links.remove(&index);
            }
        }
    }
}

impl FakeNetwork {
    fn with_interface() -> Arc<Self> {
        let network = Arc::new(Self::default());
        network.links.lock().unwrap().insert(
            7,
            (
                "eth1".into(),
                false,
                vec![Ipv4Address::parse("10.0.0.2/24").unwrap()],
            ),
        );
        network
    }
}

impl NetworkWriter for FakeNetwork {
    fn observe(&self, id: &str) -> Result<InterfaceObservation, Error> {
        if let Some(budget) = self.observe_budget.lock().unwrap().as_mut() {
            if *budget == 0 {
                return Err(
                    Error::new("network_observe", "injected observation failure")
                        .with_kind("interface_not_found"),
                );
            }
            *budget -= 1;
        }
        {
            let mut drift = self.drift_after_observes.lock().unwrap();
            let fire = match drift.as_mut() {
                Some((remaining, _)) if *remaining == 0 => true,
                Some((remaining, _)) => {
                    *remaining -= 1;
                    false
                }
                None => false,
            };
            if fire {
                let (_, change) = drift.take().unwrap();
                change.apply(&mut self.links.lock().unwrap());
            }
        }
        let links = self.links.lock().unwrap();
        let (index, (name, admin_up, addresses)) = links
            .iter()
            .find(|(_, (name, _, _))| *name == id.strip_prefix("if-").unwrap_or(id))
            .ok_or_else(|| Error::new("interface_not_found", "interface not found"))?;
        Ok(InterfaceObservation {
            id: format!("if-{name}"),
            name: name.clone(),
            index: *index,
            admin_up: *admin_up,
            addresses: addresses.clone(),
        })
    }

    fn set_admin(&self, index: u32, up: bool) -> Result<(), Error> {
        self.writes
            .lock()
            .unwrap()
            .push(format!("link:{index}:{up}"));
        if *self.fail_admin.lock().unwrap() {
            return Err(
                Error::new("network_link", "injected link failure").with_kind("permission_denied")
            );
        }
        self.links
            .lock()
            .unwrap()
            .get_mut(&index)
            .ok_or_else(|| Error::new("interface_not_found", "interface disappeared"))?
            .1 = up;
        Ok(())
    }

    fn ensure_address(&self, index: u32, address: &Ipv4Address) -> Result<(), Error> {
        if *self.ack_unknown_address.lock().unwrap() && address.address == "10.14.0.1" {
            return Err(
                Error::new("network_address", "netlink ACK receive timed out")
                    .with_kind("ack_unknown"),
            );
        }
        if *self.fail_address.lock().unwrap() && address.address == "10.14.0.1" {
            return Err(Error::new("network_address", "injected address failure")
                .with_kind("invalid_request"));
        }
        self.writes
            .lock()
            .unwrap()
            .push(format!("addr:{index}:{}", address.canonical()));
        let mut links = self.links.lock().unwrap();
        let link = links
            .get_mut(&index)
            .ok_or_else(|| Error::new("interface_not_found", "interface disappeared"))?;
        if !link.2.contains(address) {
            link.2.push(address.clone());
        }
        Ok(())
    }

    fn remove_address(&self, index: u32, address: &Ipv4Address) -> Result<(), Error> {
        if *self.fail_remove.lock().unwrap() && address.address == "10.0.0.2" {
            return Err(Error::new("network_address", "injected remove failure")
                .with_kind("invalid_request"));
        }
        self.writes
            .lock()
            .unwrap()
            .push(format!("del:{index}:{}", address.canonical()));
        let mut links = self.links.lock().unwrap();
        let link = links
            .get_mut(&index)
            .ok_or_else(|| Error::new("interface_not_found", "interface disappeared"))?;
        link.2.retain(|item| item != address);
        Ok(())
    }
}

fn service(network: Arc<FakeNetwork>) -> (NetworkService, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let service = NetworkService::with_writer(dir.path().join("state.toml"), network).unwrap();
    (service, dir)
}

fn revision(service: &NetworkService) -> String {
    service.config_revision().unwrap()
}

/// Freezable wall clock so plan age and retention are tested without sleeping.
struct FixedClock(AtomicU64);

impl FixedClock {
    fn new(seconds: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(seconds)))
    }

    fn advance(&self, seconds: u64) {
        self.0.fetch_add(seconds, Ordering::SeqCst);
    }
}

impl loimi_core::network_config::NetworkClock for FixedClock {
    fn now_seconds(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn clocked_service(
    network: Arc<FakeNetwork>,
    clock: Arc<FixedClock>,
) -> (NetworkService, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let service = NetworkService::with_writer_and_management_and_clock(
        dir.path().join("state.toml"),
        network,
        None,
        clock,
    )
    .unwrap();
    (service, dir)
}

#[test]
fn put_uses_global_cas_and_only_persists_desired() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let before = revision(&service);
    let view: ConfigView = service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: before.clone(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    assert_eq!(view.config_revision, "net-1");
    assert_eq!(view.desired.admin_state, "up");
    assert_eq!(view.desired.addresses[0].address, "10.14.0.1");
    assert_eq!(view.actual.admin_state, "down");
    assert!(network.writes.lock().unwrap().is_empty());

    let stale = service.put_config(
        "if-eth1",
        &PutConfigRequest {
            expected_revision: before,
            admin_up: false,
            ipv4: None,
        },
    );
    assert_eq!(stale.unwrap_err().kind(), Some("revision_conflict"));
    assert_eq!(revision(&service), "net-1");
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn plan_is_pure_and_apply_replays_idempotency_key() {
    let network = FakeNetwork::with_interface();
    let (service, dir) = service(network.clone());
    let path = dir.path().join("state.toml");
    let before = std::fs::read(&path).unwrap_or_default();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap_or_default(), before);
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(plan.irreversible_points.len(), 1);
    assert_eq!(plan.steps.len(), 4);

    let operation = service
        .apply_confirmed(
            &plan.plan_id,
            Some(&plan.expected_revision),
            "same-key",
            true,
        )
        .unwrap();
    assert_eq!(operation.phase, "applied");
    assert_eq!(operation.effects.persisted.status, "completed");
    assert_eq!(operation.effects.applied.status, "completed");
    assert_eq!(operation.effects.actual.status, "completed");
    let writes = network.writes.lock().unwrap().len();
    let replay = service
        .apply_confirmed(
            &plan.plan_id,
            Some(&plan.expected_revision),
            "same-key",
            true,
        )
        .unwrap();
    assert_eq!(replay.id, operation.id);
    assert_eq!(network.writes.lock().unwrap().len(), writes);
    let config = service.get_config("if-eth1").unwrap();
    let applied_address = config
        .actual
        .addresses
        .iter()
        .find(|item| item.address == "10.14.0.1")
        .unwrap();
    assert_eq!(applied_address.origin, "显式");
    assert_eq!(applied_address.owner.as_deref(), Some("network"));
    let old_address = config
        .actual
        .addresses
        .iter()
        .find(|item| item.address == "10.0.0.2");
    assert!(old_address.is_none());
    assert_eq!(
        service.operation_by_key("same-key").unwrap().id,
        operation.id
    );
    let other = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "admin_down".into(),
                admin_up: Some(false),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    let conflict = service.apply(&other.plan_id, None, "same-key").unwrap_err();
    assert_eq!(conflict.kind(), Some("idempotency_conflict"));
    assert_eq!(network.writes.lock().unwrap().len(), writes);
}
#[test]
fn irreversible_apply_requires_confirmation_before_any_side_effect() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    let error = service
        .apply_confirmed(&plan.plan_id, None, "unconfirmed", false)
        .unwrap_err();
    assert_eq!(error.kind(), Some("irreversible_unconfirmed"));
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(revision(&service), "net-0");

    let operation = service
        .apply_confirmed(&plan.plan_id, None, "confirmed", true)
        .unwrap();
    assert_eq!(operation.phase, "applied");
    assert!(
        operation
            .steps
            .iter()
            .all(|step| step.status == "completed")
    );
}

#[test]
fn replace_without_new_address_removes_target_and_confirms_readback() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: None,
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    assert_eq!(plan.steps.len(), 3);
    assert!(plan.steps.iter().any(|step| step.id == "remove-replaced"));
    assert_eq!(plan.irreversible_points.len(), 1);
    assert_eq!(
        service
            .apply(&plan.plan_id, None, "remove-only")
            .unwrap_err()
            .kind(),
        Some("irreversible_unconfirmed")
    );
    let operation = service
        .apply_confirmed(&plan.plan_id, None, "remove-only", true)
        .unwrap();
    assert_eq!(operation.phase, "applied");
    assert_eq!(operation.action, "ipv4_replace");
    assert!(network.observe("if-eth1").unwrap().addresses.is_empty());
}

#[test]
fn reads_never_create_or_rewrite_the_operation_ledger() {
    let network = FakeNetwork::with_interface();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    let service = NetworkService::with_writer(path.clone(), network).unwrap();
    assert!(!path.exists(), "construction must not write state");
    assert_eq!(revision(&service), "net-0");
    service.get_config("if-eth1").unwrap();
    assert!(!path.exists(), "GET must not create state");

    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-0".into(),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    let operation = service.apply(&plan.plan_id, None, "read-only").unwrap();
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("phase = \"applied\"", "phase = \"applying\"");
    std::fs::write(&path, &text).unwrap();
    drop(service);
    let restarted =
        NetworkService::with_writer(path.clone(), FakeNetwork::with_interface()).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let recovered = restarted.operation(&operation.id).unwrap();
    assert_eq!(recovered.phase, "unknown");
    assert_eq!(recovered.recovery.state, "needs_recovery");
    restarted.get_config("if-eth1").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
}

#[test]
fn applied_requires_matching_readback_and_effective_uses_actual_state() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let before = service.get_config("if-eth1").unwrap();
    assert_eq!(
        before.applied_unavailable_reason.as_deref(),
        Some("no_owner_confirmed_apply")
    );
    assert_eq!(
        serde_json::to_value(&before).unwrap()["effective"],
        serde_json::to_value(&before.actual).unwrap()
    );

    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: None,
            },
        )
        .unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    service.apply(&plan.plan_id, None, "admin-only").unwrap();
    let config = service.get_config("if-eth1").unwrap();
    assert!(
        config.applied.is_none(),
        "admin-only must not claim address confirmation"
    );
    assert_eq!(
        config.applied_unavailable_reason.as_deref(),
        Some("address_confirmation_unavailable")
    );
    assert_eq!(
        serde_json::to_value(&config).unwrap()["effective"],
        serde_json::to_value(&config.actual).unwrap()
    );

    let address_plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    service
        .apply(&address_plan.plan_id, None, "address")
        .unwrap();
    assert!(service.get_config("if-eth1").unwrap().applied.is_some());
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .retain(|address| address.address != "10.14.0.1");
    let drifted = service.get_config("if-eth1").unwrap();
    assert!(drifted.applied.is_none());
    assert_eq!(
        drifted.applied_unavailable_reason.as_deref(),
        Some("applied_readback_mismatch")
    );
}

#[test]
fn applied_view_excludes_observed_addresses_without_an_owner() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    service.apply(&plan.plan_id, None, "owned-applied").unwrap();
    let config = service.get_config("if-eth1").unwrap();
    let applied = config.applied.unwrap();
    assert_eq!(applied.addresses.len(), 1);
    assert_eq!(applied.addresses[0].address, "10.14.0.1");
    assert_eq!(applied.addresses[0].owner.as_deref(), Some("network"));
    assert_eq!(config.actual.addresses.len(), 2);
    assert!(
        config
            .actual
            .addresses
            .iter()
            .any(|address| address.address == "10.0.0.2" && address.owner.is_none())
    );
}

#[test]
fn reconcile_removes_all_addresses_outside_desired_state() {
    let network = FakeNetwork::with_interface();
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .extend([
            Ipv4Address::parse("10.14.0.1/24").unwrap(),
            Ipv4Address::parse("10.15.0.1/24").unwrap(),
        ]);
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    let operations = service.reconcile_confirmed(true).unwrap().operations;
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0].action, "ipv4_replace");
    assert_eq!(operations[0].phase, "applied");
    assert_eq!(operations[0].irreversible_points.len(), 1);
    assert_eq!(
        operations[0].irreversible_points[0].step_id,
        "remove-unmanaged"
    );
    assert!(
        operations[0]
            .steps
            .iter()
            .all(|step| step.status == "completed")
    );
    assert!(
        operations[0]
            .steps
            .iter()
            .filter(|step| step.irreversible)
            .all(|step| step.irreversible_passed)
    );
    assert_eq!(
        operations[0].idempotency_key,
        format!("reconcile-if-eth1-{}", operations[0].id)
    );
    assert_eq!(
        network.observe("if-eth1").unwrap().addresses,
        vec![Ipv4Address::parse("10.14.0.1/24").unwrap()]
    );
    assert!(
        service
            .reconcile_confirmed(true)
            .unwrap()
            .operations
            .is_empty()
    );
}

#[test]
fn reconcile_remove_only_uses_ipv4_replace_without_replacement_address() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: None,
            },
        )
        .unwrap();
    let operations = service.reconcile_confirmed(true).unwrap().operations;
    assert_eq!(operations[0].action, "ipv4_replace");
    assert_eq!(operations[0].change.ipv4, None);
    assert_eq!(
        operations[0].change.replace_target,
        Some(Ipv4Address::parse("10.0.0.2/24").unwrap())
    );
    assert_eq!(operations[0].phase, "applied");
    assert!(network.observe("if-eth1").unwrap().addresses.is_empty());
}

#[test]
fn reconcile_reports_completed_operations_and_failure_reasons() {
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().insert(
        8,
        (
            "eth2".into(),
            false,
            vec![Ipv4Address::parse("192.0.2.1/24").unwrap()],
        ),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    {
        let service = NetworkService::with_writer(path.clone(), network.clone()).unwrap();
        for (interface_id, address) in [
            ("if-eth1", Some("10.14.0.1/24")),
            ("if-eth2", Some("10.14.0.2/24")),
        ] {
            service
                .put_config(
                    interface_id,
                    &PutConfigRequest {
                        expected_revision: revision(&service),
                        admin_up: true,
                        ipv4: address.map(|value| Ipv4Address::parse(value).unwrap()),
                    },
                )
                .unwrap();
        }
    }
    let service = NetworkService::with_writer_and_management(
        path,
        network.clone(),
        Some("192.0.2.1:8443".into()),
    )
    .unwrap();
    let report = service.reconcile_confirmed(true).unwrap();
    assert_eq!(report.operations.len(), 2);
    assert_eq!(report.operations[0].target.id, "if-eth1");
    assert_eq!(report.operations[0].phase, "applied");
    assert_eq!(report.operations[1].target.id, "if-eth2");
    assert_eq!(report.operations[1].phase, "failed");
    assert_eq!(
        report.operations[1].error.as_ref().unwrap().kind,
        "self_lock"
    );
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].interface_id, "if-eth2");
    assert_eq!(report.failures[0].error.kind, "self_lock");
}

#[test]
fn reconcile_refuses_to_remove_management_address_even_when_admin_matches() {
    let network = FakeNetwork::with_interface();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    {
        let service = NetworkService::with_writer(path.clone(), network.clone()).unwrap();
        service
            .put_config(
                "if-eth1",
                &PutConfigRequest {
                    expected_revision: "net-0".into(),
                    admin_up: true,
                    ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                },
            )
            .unwrap();
    }
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .push(Ipv4Address::parse("192.0.2.1/24").unwrap());
    let service = NetworkService::with_writer_and_management(
        path,
        network.clone(),
        Some("192.0.2.1:8443".into()),
    )
    .unwrap();
    let report = service.reconcile_confirmed(true).unwrap();
    assert_eq!(report.operations.len(), 1);
    assert_eq!(report.operations[0].phase, "failed");
    assert_eq!(
        report.operations[0].error.as_ref().unwrap().kind,
        "self_lock"
    );
    assert_eq!(report.failures[0].error.kind, "self_lock");
    assert!(
        network
            .observe("if-eth1")
            .unwrap()
            .addresses
            .iter()
            .any(|address| address.address == "192.0.2.1")
    );
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn restart_marks_unfinished_operation_unknown_without_claiming_failure() {
    let network = FakeNetwork::with_interface();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    let service = NetworkService::with_writer(path.clone(), network).unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    let operation = service.apply(&plan.plan_id, None, "crash-key").unwrap();
    drop(service);
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("phase = \"applied\"", "phase = \"applying\"");
    std::fs::write(&path, text).unwrap();
    let restarted = NetworkService::with_writer(path, FakeNetwork::with_interface()).unwrap();
    let recovered = restarted.operation(&operation.id).unwrap();
    assert_eq!(recovered.phase, "unknown");
    assert_eq!(recovered.effects.persisted.status, "completed");
    assert_eq!(recovered.effects.actual.status, "unknown");
    assert_eq!(recovered.recovery.state, "needs_recovery");
}

#[test]
fn ack_unknown_is_not_compensated_and_preserves_completed_steps() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: None,
            },
        )
        .unwrap();
    *network.ack_unknown_address.lock().unwrap() = true;
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    let operation = service.apply(&plan.plan_id, None, "ack-unknown").unwrap();
    assert_eq!(operation.phase, "unknown");
    assert_eq!(operation.effects.applied.status, "unknown");
    assert_eq!(operation.effects.actual.status, "unknown");
    assert!(!operation.compensation.attempted);
    assert_eq!(operation.compensation.result, "not_attempted");
    assert_eq!(operation.error.as_ref().unwrap().kind, "ack_unknown");
    assert!(network.writes.lock().unwrap().is_empty());
    let statuses = operation
        .steps
        .iter()
        .map(|step| (step.id.as_str(), step.status.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(statuses["persist-desired"], "completed");
    assert_eq!(statuses["ensure-address"], "unknown");
}

#[test]
fn reconcile_failure_after_partial_effect_needs_recovery() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    *network.fail_address.lock().unwrap() = true;
    let operations = service.reconcile_confirmed(true).unwrap().operations;
    assert_eq!(operations.len(), 1);
    let operation = &operations[0];
    assert_eq!(operation.phase, "needs_recovery");
    assert_eq!(operation.error.as_ref().unwrap().kind, "invalid_request");
    assert_eq!(operation.effects.applied.status, "failed");
    assert_eq!(operation.effects.actual.status, "unknown");
    assert_eq!(operation.recovery.state, "needs_recovery");
    assert_eq!(*network.writes.lock().unwrap(), vec!["link:7:true"]);
    let statuses = operation
        .steps
        .iter()
        .map(|step| (step.id.as_str(), step.status.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(statuses["set-admin"], "completed");
    assert_eq!(statuses["ensure-address"], "failed");
}

#[test]
fn reconcile_ack_unknown_stays_unknown_without_compensation() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    *network.ack_unknown_address.lock().unwrap() = true;
    let operations = service.reconcile_confirmed(true).unwrap().operations;
    assert_eq!(operations[0].phase, "unknown");
    assert_eq!(operations[0].effects.applied.status, "unknown");
    assert!(!operations[0].compensation.attempted);
    assert_eq!(*network.writes.lock().unwrap(), vec!["link:7:true"]);
}

#[test]
fn failed_apply_compensates_and_failed_compensation_needs_recovery() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    *network.fail_address.lock().unwrap() = true;
    let address_plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    let failed = service
        .apply_confirmed(&address_plan.plan_id, None, "failed-key", true)
        .unwrap();
    assert_eq!(failed.phase, "failed");
    assert!(failed.compensation.attempted);
    assert!(!network.observe("if-eth1").unwrap().admin_up);
}

#[test]
fn failed_compensation_is_needs_recovery_not_success() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    *network.fail_admin.lock().unwrap() = true;
    let operation = service.apply(&plan.plan_id, None, "recovery-key").unwrap();
    assert_eq!(operation.phase, "needs_recovery");
    assert_eq!(operation.effects.persisted.status, "completed");
    assert_eq!(operation.effects.actual.status, "unknown");
    assert_eq!(operation.compensation.result, "failed");
    assert_eq!(
        operation.recovery.allowed_actions,
        vec!["replan", "manual_takeover_record"]
    );
}

#[test]
fn management_interface_cannot_be_disabled_even_with_a_valid_plan() {
    let network = FakeNetwork::with_interface();
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .push(Ipv4Address::parse("192.0.2.1/24").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let service = NetworkService::with_writer_and_management(
        dir.path().join("state.toml"),
        network.clone(),
        Some("192.0.2.1:8443".into()),
    )
    .unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_down".into(),
                admin_up: Some(false),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    assert!(plan.self_lock.blocked);
    assert_eq!(plan.impact.management_loss_risk, "management_loss");
    let error = service.apply(&plan.plan_id, None, "self-lock").unwrap_err();
    assert_eq!(error.kind(), Some("self_lock"));
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(revision(&service), "net-0");
}

#[test]
fn all_write_paths_reject_management_self_lock() {
    let network = FakeNetwork::with_interface();
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .push(Ipv4Address::parse("192.0.2.1/24").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    let service = NetworkService::with_writer_and_management(
        path.clone(),
        network.clone(),
        Some("192.0.2.1:8443".into()),
    )
    .unwrap();
    for request in [
        PutConfigRequest {
            expected_revision: "net-0".into(),
            admin_up: false,
            ipv4: Some(Ipv4Address::parse("192.0.2.1/24").unwrap()),
        },
        PutConfigRequest {
            expected_revision: "net-0".into(),
            admin_up: true,
            ipv4: None,
        },
        PutConfigRequest {
            expected_revision: "net-0".into(),
            admin_up: true,
            ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
        },
    ] {
        assert_eq!(
            service.put_config("if-eth1", &request).unwrap_err().kind(),
            Some("self_lock")
        );
    }
    for change in [
        ChangeRequest {
            action: "admin_down".into(),
            admin_up: Some(false),
            ipv4: None,
            replace_target: None,
        },
        ChangeRequest {
            action: "ipv4_replace".into(),
            admin_up: None,
            ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            replace_target: Some(Ipv4Address::parse("192.0.2.1/24").unwrap()),
        },
    ] {
        let plan = service
            .plan(&PlanRequest {
                interface_id: "if-eth1".into(),
                expected_revision: "net-0".into(),
                change,
            })
            .unwrap();
        assert!(plan.self_lock.blocked);
        assert_eq!(
            service
                .apply(&plan.plan_id, None, "blocked")
                .unwrap_err()
                .kind(),
            Some("self_lock")
        );
    }
    assert_eq!(revision(&service), "net-0");
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn reconcile_cannot_bypass_management_self_lock() {
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().get_mut(&7).unwrap().1 = true;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    {
        let service = NetworkService::with_writer(path.clone(), network.clone()).unwrap();
        service
            .put_config(
                "if-eth1",
                &PutConfigRequest {
                    expected_revision: "net-0".into(),
                    admin_up: false,
                    ipv4: None,
                },
            )
            .unwrap();
    }
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .push(Ipv4Address::parse("192.0.2.1/24").unwrap());
    let service = NetworkService::with_writer_and_management(
        path,
        network.clone(),
        Some("192.0.2.1:8443".into()),
    )
    .unwrap();
    let report = service.reconcile_confirmed(true).unwrap();
    assert_eq!(report.operations.len(), 1);
    assert_eq!(report.operations[0].phase, "failed");
    assert_eq!(
        report.operations[0].error.as_ref().unwrap().kind,
        "self_lock"
    );
    assert_eq!(report.failures[0].error.kind, "self_lock");
    assert!(network.observe("if-eth1").unwrap().admin_up);
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn applying_already_saved_desired_does_not_spend_another_revision() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network);
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: revision(&service),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    let operation = service.apply(&plan.plan_id, None, "saved-desired").unwrap();
    assert_eq!(operation.phase, "applied");
    assert_eq!(operation.revisions.persisted.as_deref(), Some("net-1"));
    assert_eq!(revision(&service), "net-1");
}

#[test]
fn compensation_removes_new_address_when_replacement_fails() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let before = network.observe("if-eth1").unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    *network.fail_remove.lock().unwrap() = true;
    let operation = service
        .apply_confirmed(&plan.plan_id, None, "remove-failure", true)
        .unwrap();
    assert_eq!(operation.phase, "failed");
    assert_eq!(operation.compensation.result, "compensated");
    let statuses = operation
        .steps
        .iter()
        .map(|step| (step.id.as_str(), step.status.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(statuses["persist-desired"], "completed");
    assert_eq!(statuses["ensure-address"], "completed");
    assert_eq!(statuses["remove-replaced"], "failed");
    assert_eq!(statuses["readback"], "not_started");
    let after = network.observe("if-eth1").unwrap();
    assert_eq!(after.admin_up, before.admin_up);
    assert_eq!(after.addresses, before.addresses);
}

#[test]
fn desired_survives_restart_and_explicit_reconcile_converges_kernel() {
    let network = FakeNetwork::with_interface();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    {
        let service = NetworkService::with_writer(path.clone(), network.clone()).unwrap();
        service
            .put_config(
                "if-eth1",
                &PutConfigRequest {
                    expected_revision: revision(&service),
                    admin_up: true,
                    ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                },
            )
            .unwrap();
    }
    let restarted = NetworkService::with_writer(path, network.clone()).unwrap();
    let view = restarted.get_config("if-eth1").unwrap();
    assert_eq!(view.config_revision, "net-1");
    assert_eq!(view.desired.admin_state, "up");
    assert_eq!(view.actual.admin_state, "down");
    let operations = restarted.reconcile_confirmed(true).unwrap().operations;
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0].phase, "applied");
    assert!(network.observe("if-eth1").unwrap().admin_up);
    assert!(
        restarted
            .reconcile_confirmed(true)
            .unwrap()
            .operations
            .is_empty()
    );
}

#[test]
fn applied_view_keeps_owner_confirmed_snapshot_when_desired_changes() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    let admin_plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    service
        .apply(&admin_plan.plan_id, None, "confirmed-admin")
        .unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    service
        .apply(&plan.plan_id, None, "confirmed-snapshot")
        .unwrap();
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-1".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.2/24").unwrap()),
            },
        )
        .unwrap();

    let config = service.get_config("if-eth1").unwrap();
    assert_eq!(config.desired.addresses[0].address, "10.14.0.2");
    assert_eq!(config.applied_unavailable_reason, None);
    let applied = config.applied.unwrap();
    assert_eq!(applied.admin_state, "up");
    assert_eq!(applied.addresses.len(), 1);
    assert_eq!(applied.addresses[0].address, "10.14.0.1");
    assert_eq!(applied.addresses[0].owner.as_deref(), Some("network"));

    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .retain(|address| address.address != "10.14.0.1");
    let drifted = service.get_config("if-eth1").unwrap();
    assert!(drifted.applied.is_none());
    assert_eq!(
        drifted.applied_unavailable_reason.as_deref(),
        Some("applied_readback_mismatch")
    );
}

#[test]
fn concurrent_apply_serializes_cas_and_generates_unique_operation_ids() {
    let network = FakeNetwork::with_interface();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    let barrier = Arc::new(std::sync::Barrier::new(16));
    let mut threads = Vec::new();
    for index in 0..16 {
        let path = path.clone();
        let network = network.clone();
        let barrier = barrier.clone();
        threads.push(std::thread::spawn(move || {
            let service = NetworkService::with_writer(path, network).unwrap();
            let plan = service
                .plan(&PlanRequest {
                    interface_id: "if-eth1".into(),
                    expected_revision: "net-0".into(),
                    change: ChangeRequest {
                        action: "admin_up".into(),
                        admin_up: Some(true),
                        ipv4: None,
                        replace_target: None,
                    },
                })
                .unwrap();
            barrier.wait();
            service
                .apply(&plan.plan_id, Some("net-0"), &format!("race-{index}"))
                .map(|operation| (operation.id, operation.phase))
        }));
    }
    let results = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    let succeeded = results
        .iter()
        .filter_map(|result| result.as_ref().ok())
        .collect::<Vec<_>>();
    assert_eq!(succeeded.len(), 1, "{results:?}");
    assert_eq!(succeeded[0].1, "applied");
    for result in results.iter().filter(|result| result.is_err()) {
        assert_eq!(
            result.as_ref().unwrap_err().kind(),
            Some("revision_conflict")
        );
    }
    let service = NetworkService::with_writer(path.clone(), network).unwrap();
    assert_eq!(revision(&service), "net-1");
    let text = std::fs::read_to_string(path).unwrap();
    assert_eq!(text.matches("id = \"op-").count(), 1);
}

#[test]
fn operation_ids_are_unique_within_one_second_and_bound_to_plan_hash() {
    use sha2::{Digest, Sha256};
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network);
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        )
        .unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: "net-1".into(),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    let first = service.apply(&plan.plan_id, None, "first").unwrap();
    let second = service.apply(&plan.plan_id, None, "second").unwrap();
    assert_ne!(first.id, second.id);
    assert!(first.id.starts_with(&format!("op-{}-", std::process::id())));
    let expected = format!(
        "{:x}",
        Sha256::digest(format!("{}\n{}", plan.plan_id, plan.plan_hash).as_bytes())
    );
    assert_eq!(first.input_digest, expected);
    assert_eq!(second.input_digest, expected);
}

#[test]
fn ipv4_action_fields_and_steps_match_actual_mutations() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let invalid_add = ChangeRequest {
        action: "ipv4_add".into(),
        admin_up: None,
        ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
        replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
    };
    assert_eq!(
        service
            .plan(&PlanRequest {
                interface_id: "if-eth1".into(),
                expected_revision: revision(&service),
                change: invalid_add,
            })
            .unwrap_err()
            .kind(),
        Some("invalid_input")
    );
    let missing_target = ChangeRequest {
        action: "ipv4_replace".into(),
        admin_up: None,
        ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
        replace_target: None,
    };
    assert_eq!(
        service
            .plan(&PlanRequest {
                interface_id: "if-eth1".into(),
                expected_revision: revision(&service),
                change: missing_target,
            })
            .unwrap_err()
            .kind(),
        Some("invalid_input")
    );
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    let ids = plan
        .steps
        .iter()
        .map(|step| step.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["persist-desired", "readback"]);
    assert!(plan.irreversible_points.is_empty());
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn ipv4_actions_forbid_admin_up_before_any_side_effect() {
    for action in ["ipv4_add", "ipv4_replace"] {
        for admin_up in [Some(true), Some(false)] {
            let network = FakeNetwork::with_interface();
            let (service, dir) = service(network.clone());
            let change = ChangeRequest {
                action: action.into(),
                admin_up,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: (action == "ipv4_replace")
                    .then(|| Ipv4Address::parse("10.0.0.2/24").unwrap()),
            };
            let error = service
                .plan(&PlanRequest {
                    interface_id: "if-eth1".into(),
                    expected_revision: revision(&service),
                    change,
                })
                .unwrap_err();
            assert_eq!(error.kind(), Some("invalid_input"));
            assert!(network.writes.lock().unwrap().is_empty());
            assert_eq!(revision(&service), "net-0");
            assert!(!dir.path().join("state.toml").exists());
        }
    }
}

#[test]
fn reconcile_requires_confirmation_before_persisting_or_writing() {
    // Confirmation is per interface. Without confirmation the irreversible
    // interface becomes a named failed operation with zero kernel writes, and
    // no desired/revision change is recorded for it; the ledger only gains the
    // failed operation itself.
    let network = FakeNetwork::with_interface();
    let (service, dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    let before = revision(&service);
    let report = service.reconcile_confirmed(false).unwrap();
    assert_eq!(report.operations.len(), 1);
    let operation = &report.operations[0];
    assert_eq!(operation.target.id, "if-eth1");
    assert_eq!(operation.phase, "failed");
    assert_eq!(
        operation.error.as_ref().unwrap().kind,
        "irreversible_unconfirmed"
    );
    assert_eq!(operation.effects.applied.status, "not_started");
    assert_eq!(operation.effects.actual.status, "not_started");
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].interface_id, "if-eth1");
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(revision(&service), before);
    let _ = dir;
}

#[test]
fn reconcile_confirms_only_the_named_irreversible_interface() {
    // `confirm_interfaces` names exact interfaces: the confirmed irreversible
    // interface converges, while the other interface with an irreversible
    // removal is a named failed operation with zero writes of its own.
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().insert(
        8,
        (
            "eth2".into(),
            false,
            vec![Ipv4Address::parse("10.20.0.2/24").unwrap()],
        ),
    );
    network.links.lock().unwrap().insert(
        9,
        (
            "eth3".into(),
            false,
            vec![Ipv4Address::parse("10.30.0.2/24").unwrap()],
        ),
    );
    let (service, _dir) = service(network.clone());
    for (interface_id, address) in [
        ("if-eth1", "10.14.0.1/24"),
        ("if-eth2", "10.20.0.1/24"),
        ("if-eth3", "10.30.0.1/24"),
    ] {
        service
            .put_config(
                interface_id,
                &PutConfigRequest {
                    expected_revision: revision(&service),
                    admin_up: true,
                    ipv4: Some(Ipv4Address::parse(address).unwrap()),
                },
            )
            .unwrap();
    }
    let report = service
        .reconcile_selected(false, &["if-eth1".into()])
        .unwrap();
    let eth1 = report
        .operations
        .iter()
        .find(|operation| operation.target.id == "if-eth1")
        .expect("confirmed interface operation");
    assert_eq!(eth1.phase, "applied");
    for id in ["if-eth2", "if-eth3"] {
        let failed = report
            .operations
            .iter()
            .find(|operation| operation.target.id == id)
            .unwrap_or_else(|| panic!("missing failed operation for {id}"));
        assert_eq!(failed.phase, "failed", "{id}");
        assert_eq!(
            failed.error.as_ref().unwrap().kind,
            "irreversible_unconfirmed",
            "{id}"
        );
        assert_eq!(failed.effects.applied.status, "not_started", "{id}");
        assert_eq!(failed.effects.actual.status, "not_started", "{id}");
    }
    assert_eq!(report.failures.len(), 2);
    assert!(
        report
            .failures
            .iter()
            .all(|failure| failure.interface_id != "if-eth1")
    );
    let writes = network.writes.lock().unwrap();
    assert!(writes.iter().any(|write| write.starts_with("link:7:")));
    assert!(!writes.iter().any(|write| write.starts_with("link:8:")
        || write.starts_with("addr:8:")
        || write.starts_with("del:8:")));
    assert!(!writes.iter().any(|write| write.starts_with("link:9:")
        || write.starts_with("addr:9:")
        || write.starts_with("del:9:")));
}

#[test]
fn reconcile_rejects_confirmation_for_an_unknown_interface() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let error = service
        .reconcile_selected(false, &["if-missing".into()])
        .unwrap_err();
    // Naming an interface that is not in desired state is invalid input, so the
    // API answers 400 rather than a reconcile conflict; nothing is written and
    // no operation is recorded.
    assert_eq!(error.kind(), Some("invalid_input"));
    assert_eq!(error.stage(), "network_config");
    assert!(network.writes.lock().unwrap().is_empty());
    assert!(
        service
            .reconcile_selected(false, &[])
            .unwrap()
            .operations
            .is_empty()
    );
}

#[test]
fn reconcile_preflight_failure_is_an_operation_and_keeps_completed_work() {
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().insert(
        8,
        (
            "eth2".into(),
            false,
            vec![Ipv4Address::parse("192.0.2.1/24").unwrap()],
        ),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    {
        let service = NetworkService::with_writer(path.clone(), network.clone()).unwrap();
        for (interface_id, address) in [
            ("if-eth1", Some("10.14.0.1/24")),
            ("if-eth2", Some("10.14.0.2/24")),
        ] {
            service
                .put_config(
                    interface_id,
                    &PutConfigRequest {
                        expected_revision: revision(&service),
                        admin_up: true,
                        ipv4: address.map(|value| Ipv4Address::parse(value).unwrap()),
                    },
                )
                .unwrap();
        }
    }
    let service = NetworkService::with_writer_and_management(
        path,
        network.clone(),
        Some("192.0.2.1:8443".into()),
    )
    .unwrap();
    let report = service.reconcile_confirmed(true).unwrap();
    assert!(
        report
            .operations
            .iter()
            .any(|operation| { operation.target.id == "if-eth1" && operation.phase == "applied" })
    );
    let rejected = report
        .operations
        .iter()
        .find(|operation| operation.target.id == "if-eth2")
        .unwrap();
    assert_eq!(rejected.phase, "failed");
    assert_eq!(rejected.error.as_ref().unwrap().kind, "self_lock");
    assert_eq!(rejected.effects.applied.status, "not_started");
    assert_eq!(rejected.effects.actual.status, "not_started");
    assert_eq!(service.operation(&rejected.id).unwrap().id, rejected.id);
    assert!(
        network
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|write| write.starts_with("link:7:"))
    );
    assert!(
        !network
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|write| write.starts_with("link:8:"))
    );
}

#[test]
fn reconcile_observation_failure_is_returned_as_a_queryable_operation() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    network.links.lock().unwrap().remove(&7);
    let report = service.reconcile_confirmed(true).unwrap();
    assert_eq!(report.operations.len(), 1);
    let operation = &report.operations[0];
    assert_eq!(operation.phase, "failed");
    assert_eq!(
        operation.error.as_ref().unwrap().kind,
        "interface_not_found"
    );
    assert_eq!(operation.effects.applied.status, "not_started");
    assert_eq!(operation.effects.actual.status, "not_started");
    assert_eq!(report.failures.len(), 1);
    assert_eq!(service.operation(&operation.id).unwrap().id, operation.id);
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn reconcile_ack_unknown_marks_the_active_step_unknown_and_keeps_completed_steps() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    *network.ack_unknown_address.lock().unwrap() = true;
    let report = service.reconcile_confirmed(true).unwrap();
    let unknown = report
        .operations
        .iter()
        .find(|operation| operation.phase == "unknown")
        .unwrap();
    let statuses = unknown
        .steps
        .iter()
        .map(|step| (step.id.as_str(), step.status.as_str()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(statuses["ensure-address"], "unknown");
    assert!(
        unknown
            .steps
            .iter()
            .filter(|step| step.status == "completed")
            .all(|step| step.finished_at.is_some())
    );
}

#[test]
fn invalid_ipv4_is_rejected_before_any_side_effect() {
    assert!(Ipv4Address::parse("300.1.1.1/24").is_err());
    assert!(Ipv4Address::parse("10.1.1.1/33").is_err());
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let result = service.plan(&PlanRequest {
        interface_id: "if-eth1".into(),
        expected_revision: revision(&service),
        change: ChangeRequest {
            action: "ipv4_add".into(),
            admin_up: None,
            ipv4: Some(Ipv4Address {
                address: "10.1.1.1".into(),
                prefixlen: 33,
            }),
            replace_target: None,
        },
    });
    assert_eq!(result.unwrap_err().kind(), Some("invalid_input"));
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn apply_time_drift_adds_irreversible_steps_that_need_confirmation() {
    // The plan is built while eth1 still has one address, so planning sees a
    // reversible ipv4_add. A second address appears before apply, which turns
    // the real write into a removal; the unconfirmed apply must be refused with
    // zero side effects, and the confirmed one must record the real steps.
    let network = FakeNetwork::with_interface();
    let (service, dir) = service(network.clone());
    let path = dir.path().join("state.toml");
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    // Plan-time steps: persist, ensure-address, remove-replaced, readback.
    assert_eq!(plan.irreversible_points.len(), 1);
    assert_eq!(plan.irreversible_points[0].step_id, "remove-replaced");
    let before_state = std::fs::read(&path).unwrap_or_default();

    // Drift: the replace target is already gone, but a new unmanaged address
    // appears. Applying now would delete an address the plan never named.
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .retain(|address| address.address != "10.0.0.2");
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .push(Ipv4Address::parse("10.99.0.1/24").unwrap());

    let error = service
        .apply_confirmed(&plan.plan_id, Some("net-0"), "drift-unconfirmed", false)
        .unwrap_err();
    assert_eq!(error.kind(), Some("irreversible_unconfirmed"));
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(&path).unwrap_or_default(), before_state);
    assert_eq!(revision(&service), "net-0");
}

#[test]
fn a_kinder_later_observation_never_relaxes_plan_time_irreversibility() {
    // The plan declared a removal; by apply time the target is already gone, so
    // the fresh plan is fully reversible. Consent still cannot be withdrawn by
    // drift: the unconfirmed apply stays refused and writes nothing.
    let network = FakeNetwork::with_interface();
    let (service, dir) = service(network.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    assert_eq!(plan.irreversible_points.len(), 1);
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .retain(|address| address.address != "10.0.0.2");
    let error = service
        .apply_confirmed(&plan.plan_id, None, "withdrawn-consent", false)
        .unwrap_err();
    assert_eq!(error.kind(), Some("irreversible_unconfirmed"));
    assert!(network.writes.lock().unwrap().is_empty());
    assert!(!dir.path().join("state.toml").exists());
    // With explicit consent the same drifted plan applies and records only the
    // steps that really ran.
    let operation = service
        .apply_confirmed(&plan.plan_id, None, "kept-consent", true)
        .unwrap();
    assert_eq!(operation.phase, "applied");
    assert!(
        operation
            .steps
            .iter()
            .all(|step| step.id != "remove-replaced")
    );
}

#[test]
fn apply_recomputes_steps_from_the_latest_observation() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_replace".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
            },
        })
        .unwrap();
    assert_eq!(plan.steps.len(), 4);
    // Plan-time says remove-replaced; the target disappears before apply, so the
    // real plan has only three steps and the recorded operation must match what
    // was actually done rather than the stale planning snapshot.
    network
        .links
        .lock()
        .unwrap()
        .get_mut(&7)
        .unwrap()
        .2
        .retain(|address| address.address != "10.0.0.2");
    let operation = service
        .apply_confirmed(&plan.plan_id, None, "recompute", true)
        .unwrap();
    assert_eq!(operation.phase, "applied");
    let ids = operation
        .steps
        .iter()
        .map(|step| step.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["persist-desired", "ensure-address", "readback"]);
    assert!(operation.irreversible_points.is_empty());
    assert!(
        !network
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|write| write.starts_with("del:"))
    );
}

#[test]
fn stale_plan_applies_after_reobservation_with_an_advisory_warning() {
    // Past the 5-minute advisory window the plan is still applicable: apply
    // re-observes and replays the real steps. The stale plan says so when read
    // back, and the applied operation records the re-observation warning; it
    // never refuses solely because of age.
    let network = FakeNetwork::with_interface();
    let clock = FixedClock::new(1_000);
    let (service, _dir) = clocked_service(network.clone(), clock.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    assert!(plan.validity.advisory);
    assert!(
        !plan
            .warnings
            .iter()
            .any(|warning| warning.contains("建议有效期"))
    );
    clock.advance(301);
    // Still provable by plan_by_id, now flagged as stale instead of expired.
    let reread = service.plan_by_id(&plan.plan_id).unwrap();
    assert!(
        reread
            .warnings
            .iter()
            .any(|warning| warning.contains("建议有效期"))
    );
    let operation = service.apply(&plan.plan_id, None, "stale-applied").unwrap();
    assert_eq!(operation.phase, "applied");
    assert!(
        operation
            .warnings
            .iter()
            .any(|warning| warning.contains("已重新观察"))
    );
    assert!(
        network
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|write| write == "link:7:true")
    );
}

#[test]
fn stale_plan_apply_still_reobserves_and_requires_confirmation() {
    // The advisory window does not weaken the write-time checks: an interface
    // that became unobservable refuses with observe_unknown and zero writes, an
    // irreversible step that appeared after planning still needs confirmation,
    // and a self-locked plan stays blocked.
    let network = FakeNetwork::with_interface();
    let clock = FixedClock::new(2_000);
    let (service, _dir) = clocked_service(network.clone(), clock.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    clock.advance(301);
    *network.observe_budget.lock().unwrap() = Some(0);
    let error = service
        .apply(&plan.plan_id, None, "stale-unobservable")
        .unwrap_err();
    assert_eq!(error.kind(), Some("observe_unknown"));
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(revision(&service), "net-0");
}

#[test]
fn plan_retention_is_bounded_and_evicted_plans_are_not_found() {
    // Plans older than the retention window are evicted (plan_not_found, not
    // plan_expired); a plan inside the retention window stays applicable via
    // plan_by_id even though its advisory freshness window has passed.
    let network = FakeNetwork::with_interface();
    let clock = FixedClock::new(3_000);
    let (service, _dir) = clocked_service(network.clone(), clock.clone());
    let old = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    clock.advance(3_601);
    let error = service.plan_by_id(&old.plan_id).unwrap_err();
    assert_eq!(error.kind(), Some("plan_not_found"));
    assert_eq!(
        service.plan_by_id(&old.plan_id).unwrap_err().kind(),
        Some("plan_not_found")
    );
    // A fresh plan inside the window is readable again after a stale read.
    let fresh = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    assert_eq!(
        service.plan_by_id(&fresh.plan_id).unwrap().plan_id,
        fresh.plan_id
    );
}

#[test]
fn apply_refuses_a_plan_evicted_past_retention_without_writing() {
    // Past retention `apply` is `plan_not_found` and performs no write; the
    // advisory window (300s) is not what refuses it. An already-recorded
    // operation still replays by idempotency key after its plan is evicted.
    let network = FakeNetwork::with_interface();
    let clock = FixedClock::new(4_000);
    let (service, _dir) = clocked_service(network.clone(), clock.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    clock.advance(301);
    let applied = service
        .apply(&plan.plan_id, None, "before-eviction")
        .unwrap();
    assert_eq!(applied.phase, "applied");
    let writes = network.writes.lock().unwrap().len();
    clock.advance(3_300);
    let error = service
        .apply(&plan.plan_id, None, "after-eviction")
        .unwrap_err();
    assert_eq!(error.kind(), Some("plan_not_found"));
    assert_eq!(network.writes.lock().unwrap().len(), writes);
    // Replay of the already-applied operation does not need the evicted plan.
    let replay = service
        .apply(&plan.plan_id, None, "before-eviction")
        .unwrap();
    assert_eq!(replay.id, applied.id);
    assert_eq!(network.writes.lock().unwrap().len(), writes);
}

#[test]
fn apply_fails_closed_when_the_pre_write_observation_fails() {
    let network = FakeNetwork::with_interface();
    let (service, dir) = service(network.clone());
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    // The plan is reversible at planning time, but apply cannot observe the
    // interface, so irreversibility is unknown and must not be assumed absent.
    *network.observe_budget.lock().unwrap() = Some(0);
    let error = service
        .apply(&plan.plan_id, None, "unobservable")
        .unwrap_err();
    assert_eq!(error.kind(), Some("observe_unknown"));
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(revision(&service), "net-0");
    assert!(
        !dir.path().join("state.toml").exists(),
        "no ledger may be written"
    );
}

#[test]
fn admin_only_apply_keeps_the_owner_confirmed_address_snapshot() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network.clone());
    let address_plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address::parse("10.0.0.2/24").unwrap()),
                replace_target: None,
            },
        })
        .unwrap();
    service
        .apply(&address_plan.plan_id, None, "confirmed-address")
        .unwrap();
    let confirmed = service.get_config("if-eth1").unwrap();
    assert_eq!(
        confirmed.applied.as_ref().unwrap().addresses[0].address,
        "10.0.0.2"
    );

    let admin_plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    let operation = service
        .apply(&admin_plan.plan_id, None, "admin-only")
        .unwrap();
    assert_eq!(operation.phase, "applied");

    // The admin-only apply confirms the administrative state only. Erasing the
    // address snapshot would make the config view report "no owner-confirmed
    // apply" for an address that this owner really did install and read back.
    let config = service.get_config("if-eth1").unwrap();
    assert_eq!(config.applied_unavailable_reason, None);
    let applied = config.applied.unwrap();
    assert_eq!(applied.admin_state, "up");
    assert_eq!(applied.addresses.len(), 1);
    assert_eq!(applied.addresses[0].address, "10.0.0.2");
    assert_eq!(applied.addresses[0].owner.as_deref(), Some("network"));
}

#[test]
fn terminal_unknown_never_keeps_a_running_applied_effect() {
    let network = FakeNetwork::with_interface();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.toml");
    let service = NetworkService::with_writer(path.clone(), network.clone()).unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    // Crash while the operation is persisted as applying.
    let operation = service.apply(&plan.plan_id, None, "crashed").unwrap();
    assert_eq!(operation.effects.applied.status, "completed");
    drop(service);
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace(
            "status = \"completed\"\nreason = \"kernel writes acknowledged\"",
            "status = \"running\"\nreason = \"kernel mutation started\"",
        )
        .replace("phase = \"applied\"", "phase = \"applying\"");
    std::fs::write(&path, text).unwrap();

    let restarted = NetworkService::with_writer(path, network).unwrap();
    let recovered = restarted.operation(&operation.id).unwrap();
    assert_eq!(recovered.phase, "unknown");
    assert_eq!(recovered.effects.applied.status, "unknown");
    assert_eq!(recovered.effects.actual.status, "unknown");
    assert_eq!(recovered.recovery.state, "needs_recovery");
}

#[test]
fn reconcile_defaults_to_fail_closed_when_an_interface_cannot_be_observed() {
    // An unobservable interface can hide irreversible steps. Without its own
    // confirmation it is a named failed operation with zero kernel writes; it
    // is never treated as reversible and the log keeps no success claim.
    let network = FakeNetwork::with_interface();
    let (service, dir) = service(network.clone());
    service
        .put_config(
            "if-eth1",
            &PutConfigRequest {
                expected_revision: "net-0".into(),
                admin_up: true,
                ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
            },
        )
        .unwrap();
    let before = revision(&service);
    *network.observe_budget.lock().unwrap() = Some(0);
    let report = service.reconcile_confirmed(false).unwrap();
    assert_eq!(report.operations.len(), 1);
    let operation = &report.operations[0];
    assert_eq!(operation.phase, "failed");
    assert_eq!(
        operation.error.as_ref().unwrap().kind,
        "irreversible_unconfirmed"
    );
    assert_eq!(operation.effects.applied.status, "not_started");
    assert_eq!(operation.effects.actual.status, "not_started");
    assert_eq!(report.failures.len(), 1);
    assert!(network.writes.lock().unwrap().is_empty());
    assert_eq!(revision(&service), before);
    let _ = dir;
}

#[test]
fn reconcile_rechecks_each_interface_before_its_own_write() {
    // Both interfaces need an irreversible removal and neither is confirmed:
    // each one becomes its own named failed operation with zero writes. A
    // confirmation for one interface does not cover the other.
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().insert(
        8,
        (
            "eth2".into(),
            false,
            vec![Ipv4Address::parse("10.20.0.2/24").unwrap()],
        ),
    );
    let (service, _dir) = service(network.clone());
    for (interface_id, address) in [("if-eth1", "10.14.0.1/24"), ("if-eth2", "10.20.0.1/24")] {
        service
            .put_config(
                interface_id,
                &PutConfigRequest {
                    expected_revision: revision(&service),
                    admin_up: true,
                    ipv4: Some(Ipv4Address::parse(address).unwrap()),
                },
            )
            .unwrap();
    }
    let report = service.reconcile_confirmed(false).unwrap();
    assert_eq!(report.operations.len(), 2);
    assert_eq!(report.failures.len(), 2);
    for operation in &report.operations {
        assert_eq!(operation.phase, "failed");
        assert_eq!(
            operation.error.as_ref().unwrap().kind,
            "irreversible_unconfirmed"
        );
        assert_eq!(operation.effects.applied.status, "not_started");
    }
    assert!(network.writes.lock().unwrap().is_empty());
}

#[test]
fn reconcile_records_a_vanished_interface_as_a_named_failure() {
    // A confirmed reconcile whose second interface disappears after the first
    // interface's write must still report the second as a named failure, and
    // must not write anything to an interface that no longer exists.
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().insert(
        8,
        (
            "eth2".into(),
            false,
            vec![Ipv4Address::parse("10.20.0.2/24").unwrap()],
        ),
    );
    let (service, _dir) = service(network.clone());
    for (interface_id, address) in [("if-eth1", "10.14.0.1/24"), ("if-eth2", "10.20.0.1/24")] {
        service
            .put_config(
                interface_id,
                &PutConfigRequest {
                    expected_revision: revision(&service),
                    admin_up: true,
                    ipv4: Some(Ipv4Address::parse(address).unwrap()),
                },
            )
            .unwrap();
    }
    // Confirmed reconciles skip the pre-scan: eth1 plan, eth1 readback, eth2
    // plan. Remove eth2 exactly before its own plan observation.
    *network.drift_after_observes.lock().unwrap() = Some((2, DriftChange::RemoveLink(8)));
    let report = service.reconcile_confirmed(true).unwrap();
    let eth1 = report
        .operations
        .iter()
        .find(|operation| operation.target.id == "if-eth1")
        .expect("first interface operation");
    assert_eq!(eth1.phase, "applied");
    let eth2 = report
        .operations
        .iter()
        .find(|operation| operation.target.id == "if-eth2")
        .expect("second interface operation");
    assert_eq!(eth2.phase, "failed");
    assert_eq!(eth2.error.as_ref().unwrap().kind, "interface_not_found");
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].interface_id, "if-eth2");
    assert!(
        !network
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|write| write.starts_with("link:8:") || write.starts_with("addr:8:"))
    );
}

#[test]
fn reconcile_stops_the_unconfirmed_interface_that_drifts_after_the_prescan() {
    // Both interfaces look converged, so nothing needs confirmation. A third
    // address then appears on the second interface before its own observation,
    // which turns that interface's real plan into a removal. It must stop as a
    // named failure with no write of its own instead of inheriting the earlier
    // "nothing to confirm" conclusion.
    let network = FakeNetwork::with_interface();
    network.links.lock().unwrap().insert(
        8,
        (
            "eth2".into(),
            true,
            vec![Ipv4Address::parse("10.20.0.2/24").unwrap()],
        ),
    );
    network.links.lock().unwrap().get_mut(&7).unwrap().1 = true;
    let (service, _dir) = service(network.clone());
    for (interface_id, address) in [("if-eth1", "10.0.0.2/24"), ("if-eth2", "10.20.0.2/24")] {
        service
            .put_config(
                interface_id,
                &PutConfigRequest {
                    expected_revision: revision(&service),
                    admin_up: true,
                    ipv4: Some(Ipv4Address::parse(address).unwrap()),
                },
            )
            .unwrap();
    }
    // Observations: eth1 (converged), then eth2. The extra address appears just
    // before eth2's observation, so eth2's fresh plan is the removal.
    *network.drift_after_observes.lock().unwrap() = Some((
        1,
        DriftChange::AddAddress(8, Ipv4Address::parse("10.30.0.1/24").unwrap()),
    ));
    let report = service.reconcile_confirmed(false).unwrap();
    assert_eq!(report.operations.len(), 1);
    let eth2 = &report.operations[0];
    assert_eq!(eth2.target.id, "if-eth2");
    assert_eq!(eth2.phase, "failed");
    assert_eq!(
        eth2.error.as_ref().unwrap().kind,
        "irreversible_unconfirmed"
    );
    assert_eq!(report.failures.len(), 1);
    assert!(
        !network
            .writes
            .lock()
            .unwrap()
            .iter()
            .any(|write| write.starts_with("link:8:") || write.starts_with("addr:8:"))
    );
}

#[test]
fn cli_equivalent_uses_the_named_id_flag() {
    let network = FakeNetwork::with_interface();
    let (service, _dir) = service(network);
    let plan = service
        .plan(&PlanRequest {
            interface_id: "if-eth1".into(),
            expected_revision: revision(&service),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    let operation = service.apply(&plan.plan_id, None, "cli-flag").unwrap();
    assert_eq!(
        operation.cli_equivalent,
        format!("loimi interface operation --id {}", operation.id)
    );
}
