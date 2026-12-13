use loimi_core::{
    Error,
    network_config::{
        ChangeRequest, InterfaceObservation, Ipv4Address, NetworkService, NetworkWriter, Plan,
        PlanRequest,
    },
};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const INTERFACE: &str = "if-test0";
const INDEX: u32 = 7;

#[derive(Default)]
struct Link {
    state: Mutex<(bool, Vec<bool>)>,
    obstruct_on_observe: Mutex<Option<PathBuf>>,
}

impl NetworkWriter for Link {
    fn observe(&self, id: &str) -> Result<InterfaceObservation, Error> {
        assert_eq!(id, INTERFACE);
        if let Some(path) = self.obstruct_on_observe.lock().unwrap().take() {
            fs::create_dir(path).unwrap();
        }
        Ok(InterfaceObservation {
            id: id.into(),
            name: "test0".into(),
            index: INDEX,
            admin_up: self.state.lock().unwrap().0,
            addresses: vec![],
        })
    }

    fn set_admin(&self, index: u32, up: bool) -> Result<(), Error> {
        assert_eq!(index, INDEX);
        let mut state = self.state.lock().unwrap();
        state.0 = up;
        state.1.push(up);
        Ok(())
    }

    fn ensure_address(&self, _: u32, _: &Ipv4Address) -> Result<(), Error> {
        panic!("an admin-only operation must not add an address")
    }

    fn remove_address(&self, _: u32, _: &Ipv4Address) -> Result<(), Error> {
        panic!("an admin-only operation must not remove an address")
    }
}

fn fixture() -> (tempfile::TempDir, Arc<Link>, NetworkService, Plan) {
    let directory = tempfile::tempdir().unwrap();
    let link = Arc::new(Link::default());
    let service =
        NetworkService::with_writer(directory.path().join("state.toml"), link.clone()).unwrap();
    let plan = service
        .plan(&PlanRequest {
            interface_id: INTERFACE.into(),
            expected_revision: service.config_revision().unwrap(),
            change: ChangeRequest {
                action: "admin_up".into(),
                admin_up: Some(true),
                ipv4: None,
                replace_target: None,
            },
        })
        .unwrap();
    (directory, link, service, plan)
}

#[test]
fn failed_ledger_save_does_not_reach_the_network_writer() {
    let (directory, link, service, plan) = fixture();
    let path = directory.path().join("state.toml");
    // Obstruct the save after the service reloads state and observes the link.
    // A file cannot be renamed over a directory, even when running as root.
    *link.obstruct_on_observe.lock().unwrap() = Some(path.clone());
    let error = service
        .apply(&plan.plan_id, None, "blocked-save")
        .unwrap_err();
    assert!(
        error.to_string().contains("network_state_rename"),
        "{error}"
    );
    assert_eq!(*link.state.lock().unwrap(), (false, vec![]));
    assert!(path.is_dir());
    fs::remove_dir(&path).unwrap();
    let reopened = NetworkService::with_writer(&path, link).unwrap();
    assert_eq!(reopened.config_revision().unwrap(), plan.expected_revision);
    assert!(reopened.operation_by_key("blocked-save").is_err());
}

#[test]
fn durable_operation_replays_after_reopening_without_another_write() {
    let (directory, link, service, plan) = fixture();
    let key = "lost-response";
    let applied = service.apply(&plan.plan_id, None, key).unwrap();
    assert_eq!(applied.phase, "applied");
    assert_eq!(applied.effects.actual.status, "completed");
    let committed_revision = service.config_revision().unwrap();
    assert_ne!(committed_revision, plan.expected_revision);
    drop(service);

    let reopened =
        NetworkService::with_writer(directory.path().join("state.toml"), link.clone()).unwrap();
    let replayed = reopened
        .apply(&plan.plan_id, Some(&plan.expected_revision), key)
        .unwrap();
    assert_eq!(replayed.id, applied.id);
    assert_eq!(replayed.phase, "applied");
    assert_eq!(reopened.operation_by_key(key).unwrap().id, applied.id);
    assert_eq!(reopened.config_revision().unwrap(), committed_revision);
    assert_eq!(*link.state.lock().unwrap(), (true, vec![true]));
}
