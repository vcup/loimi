//! Desired interface configuration, CAS, durable operations and recovery.
//!
//! The public seam deliberately separates saving intent from applying it. A plan
//! is pure; every kernel mutation belongs to an operation persisted before the
//! first mutation. `applied` is only reported after a later readback matches.

use crate::{
    Error,
    config::Config,
    observation::{SOURCE_REVISION, captured_at},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    net::Ipv4Addr,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const STATE_VERSION: u32 = 1;
/// Suggested freshness window for a single-interface plan. Exceeding it is an
/// advisory, not a refusal: apply always re-observes and recomputes the steps.
const PLAN_TTL_SECONDS: u64 = 300;
/// Plans stay applicable in memory for a while after the advisory window so a
/// stale plan can still be applied (each apply re-observes). The map is bounded
/// by this retention window and a hard cap; an operation's own ledger row keeps
/// `plan_id` and `input_digest`, so evicting a plan does not break an
/// idempotent replay of an already-applied operation.
const PLAN_RETENTION_SECONDS: u64 = 3600;
const MAX_RETAINED_PLANS: usize = 128;
const STALE_PLAN_WARNING: &str =
    "计划超过建议有效期（300 秒）：应用时会重新观察接口并按最新状态重算步骤";
const STALE_APPLY_WARNING: &str =
    "计划超过建议有效期（300 秒）：已重新观察接口并按最新状态重算步骤";
const RETENTION_POLICY: &str = "durable-until-explicit-maintenance";
const DEFAULT_OPERATION_LIMIT: usize = 50;
const MAX_OPERATION_LIMIT: usize = 200;
static OPERATION_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ipv4Address {
    pub address: String,
    pub prefixlen: u8,
}

impl Ipv4Address {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let (address, prefix) = value.split_once('/').ok_or_else(|| {
            Error::new("network_config", "IPv4 address must include /prefix")
                .with_kind("invalid_input")
        })?;
        let result = Self {
            address: address
                .parse::<Ipv4Addr>()
                .map_err(|_| invalid("invalid IPv4 address"))?
                .to_string(),
            prefixlen: prefix
                .parse::<u8>()
                .map_err(|_| invalid("invalid IPv4 prefix length"))?,
        };
        result.validate()?;
        Ok(result)
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.address.parse::<Ipv4Addr>().is_err() || self.prefixlen > 32 {
            return Err(invalid("IPv4 address or prefix length is invalid"));
        }
        Ok(())
    }

    pub fn canonical(&self) -> String {
        format!("{}/{}", self.address, self.prefixlen)
    }
}

fn invalid(message: &str) -> Error {
    Error::new("network_config", message).with_kind("invalid_input")
}

fn irreversible_unconfirmed() -> Error {
    Error::new(
        "network_apply",
        "plan contains irreversible points; confirm_irreversible must be true",
    )
    .with_kind("irreversible_unconfirmed")
}

fn reconcile_irreversible_unconfirmed() -> Error {
    Error::new(
        "network_reconcile",
        "this interface's fresh plan contains irreversible points; \
         confirm_irreversible must be true",
    )
    .with_kind("irreversible_unconfirmed")
}

fn observe_unknown(interface_id: &str, error: &Error) -> Error {
    Error::new(
        "network_apply",
        format!(
            "cannot re-observe {interface_id} before the first write; nothing was written: {}",
            error.message()
        ),
    )
    .with_kind("observe_unknown")
}

fn reconcile_unconfirmed(interface_id: &str, error: &Error) -> Error {
    Error::new(
        "network_reconcile",
        format!(
            "cannot observe {interface_id} while confirming irreversible reconcile steps; \
             confirmation is required because the plan cannot be proven reversible: {}",
            error.message()
        ),
    )
    .with_kind("irreversible_unconfirmed")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterfaceObservation {
    pub id: String,
    pub name: String,
    pub index: u32,
    pub admin_up: bool,
    pub addresses: Vec<Ipv4Address>,
}

/// Kernel seam. Production uses raw rtnetlink; tests inject a deterministic adapter.
pub trait NetworkWriter: Send + Sync {
    fn observe(&self, id: &str) -> Result<InterfaceObservation, Error>;
    fn set_admin(&self, ifindex: u32, up: bool) -> Result<(), Error>;
    fn ensure_address(&self, ifindex: u32, address: &Ipv4Address) -> Result<(), Error>;
    fn remove_address(&self, ifindex: u32, address: &Ipv4Address) -> Result<(), Error>;
}

/// Wall clock seam for plan age, advisory expiry and plan retention. Production
/// uses [`SystemNetworkClock`]; tests freeze and advance time deterministically.
pub trait NetworkClock: Send + Sync {
    fn now_seconds(&self) -> u64;
}

#[derive(Debug, Clone, Copy)]
pub struct SystemNetworkClock;

impl NetworkClock for SystemNetworkClock {
    fn now_seconds(&self) -> u64 {
        unix_now()
    }
}

#[derive(Debug, Clone)]
pub struct SystemNetworkWriter;

impl NetworkWriter for SystemNetworkWriter {
    fn observe(&self, id: &str) -> Result<InterfaceObservation, Error> {
        #[cfg(target_os = "linux")]
        {
            super::network_config::linux::observe(id)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = id;
            Err(Error::new(
                "network_unavailable",
                "network writes require Linux",
            ))
        }
    }

    fn set_admin(&self, ifindex: u32, up: bool) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        {
            super::network_config::linux::set_admin(ifindex, up)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (ifindex, up);
            Err(Error::new(
                "network_unavailable",
                "network writes require Linux",
            ))
        }
    }

    fn ensure_address(&self, ifindex: u32, address: &Ipv4Address) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        {
            super::network_config::linux::ensure_address(ifindex, address)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (ifindex, address);
            Err(Error::new(
                "network_unavailable",
                "network writes require Linux",
            ))
        }
    }

    fn remove_address(&self, ifindex: u32, address: &Ipv4Address) -> Result<(), Error> {
        #[cfg(target_os = "linux")]
        {
            super::network_config::linux::remove_address(ifindex, address)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (ifindex, address);
            Err(Error::new(
                "network_unavailable",
                "network writes require Linux",
            ))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutConfigRequest {
    pub expected_revision: String,
    pub admin_up: bool,
    pub ipv4: Option<Ipv4Address>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRequest {
    pub action: String,
    pub admin_up: Option<bool>,
    pub ipv4: Option<Ipv4Address>,
    pub replace_target: Option<Ipv4Address>,
}

impl ChangeRequest {
    fn validate(&self) -> Result<(), Error> {
        match self.action.as_str() {
            "admin_up" | "admin_down" => {
                let expected = self.action == "admin_up";
                if self.admin_up != Some(expected)
                    || self.ipv4.is_some()
                    || self.replace_target.is_some()
                {
                    return Err(invalid("admin action has inconsistent fields"));
                }
            }
            "ipv4_add" => {
                if self.admin_up.is_some() {
                    return Err(invalid("ipv4_add forbids admin_up"));
                }
                let address = self
                    .ipv4
                    .as_ref()
                    .ok_or_else(|| invalid("IPv4 action requires ipv4"))?;
                address.validate()?;
                if self.replace_target.is_some() {
                    return Err(invalid("ipv4_add forbids replace_target"));
                }
            }
            "ipv4_replace" => {
                if self.admin_up.is_some() {
                    return Err(invalid("ipv4_replace forbids admin_up"));
                }
                if let Some(address) = &self.ipv4 {
                    address.validate()?;
                }
                self.replace_target
                    .as_ref()
                    .ok_or_else(|| invalid("ipv4_replace requires replace_target"))?
                    .validate()?;
            }
            _ => return Err(invalid("unsupported action")),
        }
        if let Some(target) = &self.replace_target {
            target.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    pub interface_id: String,
    pub expected_revision: String,
    pub change: ChangeRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddressView {
    pub family: String,
    pub address: String,
    pub prefixlen: u8,
    pub scope: String,
    pub origin: String,
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterfaceStateView {
    pub admin_state: String,
    pub addresses: Vec<AddressView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Writable {
    pub admin_state: bool,
    pub ipv4_add: bool,
    pub ipv4_replace: bool,
    pub unsupported_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagementBinding {
    pub carries_management: Option<bool>,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationSummary {
    pub id: String,
    pub phase: String,
    pub observed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigView {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub interface_id: String,
    pub name: String,
    pub config_revision: String,
    pub revision_scope: String,
    pub desired: InterfaceStateView,
    pub effective: Option<InterfaceStateView>,
    pub applied: Option<InterfaceStateView>,
    pub applied_unavailable_reason: Option<String>,
    pub actual: InterfaceStateView,
    pub writable: Writable,
    pub management_binding: ManagementBinding,
    pub last_operation: Option<OperationSummary>,
    pub active_operation: Option<OperationSummary>,
    pub client_requirements: ClientRequirements,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientRequirements {
    pub min_build: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    pub irreversible: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IrreversiblePoint {
    pub step_id: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanImpact {
    pub scope: String,
    pub affected: Vec<String>,
    pub management_loss_risk: String,
    pub evidence: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SelfLock {
    pub blocked: bool,
    pub reason: String,
    pub alternative_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub plan_id: String,
    pub plan_hash: String,
    pub interface_id: String,
    pub expected_revision: String,
    pub change: ChangeRequest,
    pub steps: Vec<PlanStep>,
    pub irreversible_points: Vec<IrreversiblePoint>,
    pub impact: PlanImpact,
    pub self_lock: SelfLock,
    pub expected_revisions: Vec<String>,
    pub validity: PlanValidity,
    pub compensation: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanValidity {
    pub expires_at: Option<String>,
    /// Whether `expires_at` is advisory: apply re-observes and never refuses
    /// solely because the suggested window has passed.
    pub advisory: bool,
    pub preconditions: Vec<String>,
}

#[derive(Debug, Clone)]
struct StoredPlan {
    plan: Plan,
    observation: InterfaceObservation,
    created_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Effect {
    pub status: String,
    pub reason: String,
    pub evidence: Vec<String>,
}

impl Effect {
    fn not_started(reason: &str) -> Self {
        Self {
            status: "not_started".into(),
            reason: reason.into(),
            evidence: vec![],
        }
    }
    fn completed(reason: &str, evidence: Vec<String>) -> Self {
        Self {
            status: "completed".into(),
            reason: reason.into(),
            evidence,
        }
    }
    fn failed(reason: &str) -> Self {
        Self {
            status: "failed".into(),
            reason: reason.into(),
            evidence: vec![],
        }
    }
    fn unknown(reason: &str) -> Self {
        Self {
            status: "unknown".into(),
            reason: reason.into(),
            evidence: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectVector {
    pub persisted: Effect,
    pub applied: Effect,
    pub actual: Effect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revisions {
    pub base: Option<String>,
    pub expected: String,
    pub persisted: Option<String>,
    pub applied: Option<String>,
    pub observed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationStep {
    pub id: String,
    pub title: String,
    pub status: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub irreversible: bool,
    pub irreversible_passed: bool,
    pub error: Option<ErrorInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub stage: String,
    pub kind: String,
    pub outcome: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Compensation {
    pub attempted: bool,
    pub result: String,
    pub residual: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recovery {
    pub state: String,
    pub known_effects: Vec<String>,
    pub owner_recovery_items: Vec<String>,
    pub allowed_actions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationRecord {
    pub queryable: bool,
    pub persists_across_restart: bool,
    pub retention: Retention,
    pub expired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Retention {
    pub policy: String,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Target {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub id: String,
    #[serde(default)]
    pub plan_id: String,
    #[serde(default)]
    pub plan_hash: String,
    pub installation_id: String,
    pub operation_owner: String,
    pub request_id: String,
    pub idempotency_key: String,
    pub target: Target,
    pub action: String,
    pub input_digest: String,
    pub change: ChangeRequest,
    pub revisions: Revisions,
    pub phase: String,
    pub effects: EffectVector,
    pub steps: Vec<OperationStep>,
    pub irreversible_points: Vec<IrreversiblePoint>,
    pub warnings: Vec<String>,
    pub error: Option<ErrorInfo>,
    pub compensation: Compensation,
    pub recovery: Recovery,
    pub record: OperationRecord,
    pub created_at: String,
    pub updated_at: String,
    pub cli_equivalent: String,
}

/// One row of `GET /api/v1/operations`. Deliberately a projection: the ledger
/// keeps plans, changes, steps and evidence, but a list must not become a bulk
/// export of every recorded request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationListRow {
    pub id: String,
    pub phase: String,
    pub action: String,
    pub target: String,
    pub created_at: String,
    pub updated_at: String,
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationList {
    pub operations: Vec<OperationListRow>,
    pub limit: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DesiredInterface {
    admin_up: bool,
    ipv4: Option<Ipv4Address>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppliedInterface {
    admin_up: bool,
    ipv4: Option<Ipv4Address>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u32,
    revision: u64,
    #[serde(default)]
    desired: BTreeMap<String, DesiredInterface>,
    #[serde(default)]
    applied: BTreeMap<String, AppliedInterface>,
    #[serde(default)]
    operations: BTreeMap<String, Operation>,
}

/// Holds both the advisory lock and the snapshot read under it. Dropping the
/// guard releases the lock only after the caller finishes its state transition.
struct StateLock {
    _lock: File,
    state: State,
}

impl std::ops::Deref for StateLock {
    type Target = State;

    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl std::ops::DerefMut for StateLock {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}

pub struct NetworkService {
    path: PathBuf,
    writer: Arc<dyn NetworkWriter>,
    clock: Arc<dyn NetworkClock>,
    plans: Mutex<BTreeMap<String, StoredPlan>>,
    management_listen: Option<String>,
}

impl NetworkService {
    pub fn new(config: &Config) -> Result<Self, Error> {
        Self::with_options(
            config.network.state_path.clone(),
            Arc::new(SystemNetworkWriter),
            Some(config.management.listen.to_string()),
            Arc::new(SystemNetworkClock),
        )
    }

    pub fn with_writer(
        path: impl Into<PathBuf>,
        writer: Arc<dyn NetworkWriter>,
    ) -> Result<Self, Error> {
        Self::with_options(path.into(), writer, None, Arc::new(SystemNetworkClock))
    }

    /// Embedding seam that binds plans to the actual management listener.
    pub fn with_writer_and_management(
        path: impl Into<PathBuf>,
        writer: Arc<dyn NetworkWriter>,
        management_listen: Option<String>,
    ) -> Result<Self, Error> {
        Self::with_options(
            path.into(),
            writer,
            management_listen,
            Arc::new(SystemNetworkClock),
        )
    }

    /// Embedding and test seam that also injects the wall clock used for the
    /// advisory plan validity and in-memory plan retention.
    pub fn with_writer_and_management_and_clock(
        path: impl Into<PathBuf>,
        writer: Arc<dyn NetworkWriter>,
        management_listen: Option<String>,
        clock: Arc<dyn NetworkClock>,
    ) -> Result<Self, Error> {
        Self::with_options(path.into(), writer, management_listen, clock)
    }

    fn with_options(
        path: PathBuf,
        writer: Arc<dyn NetworkWriter>,
        management_listen: Option<String>,
        clock: Arc<dyn NetworkClock>,
    ) -> Result<Self, Error> {
        if path.as_os_str().is_empty() {
            return Err(Error::new(
                "network_state_path",
                "state_path must not be empty",
            ));
        }
        let service = Self {
            path,
            writer,
            clock,
            plans: Mutex::new(BTreeMap::new()),
            management_listen,
        };
        let _ = service.lock_state()?;
        Ok(service)
    }

    fn lock_state(&self) -> Result<StateLock, Error> {
        if let Some(parent) = self
            .path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| Error::new("network_state_dir", error.to_string()))?;
        }
        let lock_path = self.path.with_extension("lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| {
                Error::new(
                    "network_state_lock",
                    format!("{}: {error}", lock_path.display()),
                )
            })?;
        // SAFETY: the descriptor is live; LOCK_EX is released by closing `lock`.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(Error::new(
                "network_state_lock",
                std::io::Error::last_os_error().to_string(),
            ));
        }
        let state = load_state(&self.path)?;
        Ok(StateLock { _lock: lock, state })
    }

    pub fn config_revision(&self) -> Result<String, Error> {
        Ok(revision_string(self.lock_state()?.revision))
    }

    pub fn get_config(&self, interface_id: &str) -> Result<ConfigView, Error> {
        let state = self.lock_state()?;
        let actual = self.writer.observe(interface_id)?;
        self.config_view(&state, actual)
    }

    fn config_view(
        &self,
        state: &State,
        actual: InterfaceObservation,
    ) -> Result<ConfigView, Error> {
        let desired = state.desired.get(&actual.id);
        let desired_view = InterfaceStateView {
            admin_state: desired
                .map(|item| admin_state(item.admin_up).into())
                .unwrap_or("unknown".into()),
            addresses: desired
                .and_then(|item| item.ipv4.as_ref())
                .map(address_view)
                .into_iter()
                .collect(),
        };
        let actual_view = InterfaceStateView {
            admin_state: admin_state(actual.admin_up).into(),
            addresses: actual
                .addresses
                .iter()
                .map(|item| {
                    let configured =
                        desired.is_some_and(|wanted| wanted.ipv4.as_ref() == Some(item));
                    AddressView {
                        family: "inet".into(),
                        address: item.address.clone(),
                        prefixlen: item.prefixlen,
                        scope: "universe".into(),
                        origin: if configured {
                            "显式".into()
                        } else {
                            "observed".into()
                        },
                        owner: configured.then(|| "network".into()),
                    }
                })
                .collect(),
        };
        let stored_applied = state.applied.get(&actual.id);
        let applied_unavailable_reason = match stored_applied {
            None => Some("no_owner_confirmed_apply".into()),
            Some(item) if item.admin_up != actual.admin_up => {
                Some("applied_readback_mismatch".into())
            }
            Some(item) if item.ipv4.is_none() && !actual.addresses.is_empty() => {
                Some("address_confirmation_unavailable".into())
            }
            Some(item)
                if item
                    .ipv4
                    .as_ref()
                    .is_some_and(|address| !actual.addresses.contains(address)) =>
            {
                Some("applied_readback_mismatch".into())
            }
            Some(_) => None,
        };
        let applied = stored_applied
            .filter(|_| applied_unavailable_reason.is_none())
            .map(|item| InterfaceStateView {
                admin_state: admin_state(item.admin_up).into(),
                // Applied is the owner-confirmed snapshot, not desired projected
                // onto today's readback. A newer unapplied desired revision must
                // not erase or relabel the address that was actually confirmed.
                addresses: item.ipv4.iter().map(address_view).collect(),
            });
        let last = state
            .operations
            .values()
            .filter(|item| item.target.id == actual.id)
            .max_by(|a, b| a.created_at.cmp(&b.created_at));
        let active = last
            .filter(|item| matches!(item.phase.as_str(), "accepted" | "persisted" | "applying"));
        let management_binding = self.management_binding(&actual);
        Ok(ConfigView {
            schema_version: 1,
            captured_at: captured_at(),
            source_revision: SOURCE_REVISION.into(),
            interface_id: actual.id.clone(),
            name: actual.name,
            config_revision: revision_string(state.revision),
            revision_scope: "network-desired".into(),
            effective: Some(actual_view.clone()),
            desired: desired_view,
            applied_unavailable_reason,
            applied,
            actual: actual_view,
            writable: Writable {
                admin_state: true,
                ipv4_add: true,
                ipv4_replace: true,
                unsupported_reason: "IPv6 write and address deletion are not exposed in v0.2.0"
                    .into(),
            },
            management_binding,
            last_operation: last.map(|item| OperationSummary {
                id: item.id.clone(),
                phase: item.phase.clone(),
                observed_at: item.updated_at.clone(),
            }),
            active_operation: active.map(|item| OperationSummary {
                id: item.id.clone(),
                phase: item.phase.clone(),
                observed_at: item.updated_at.clone(),
            }),
            client_requirements: ClientRequirements {
                min_build: env!("CARGO_PKG_VERSION").into(),
            },
        })
    }

    fn management_binding(&self, actual: &InterfaceObservation) -> ManagementBinding {
        let Some(listen) = &self.management_listen else {
            return ManagementBinding {
                carries_management: None,
                evidence: "management_listen_not_configured".into(),
            };
        };
        let Ok(address) = listen.parse::<std::net::SocketAddr>() else {
            return ManagementBinding {
                carries_management: None,
                evidence: "management_listen_invalid".into(),
            };
        };
        if address.ip().is_loopback() {
            return ManagementBinding {
                carries_management: Some(false),
                evidence: "management_listen_is_loopback".into(),
            };
        }
        if self.management_address(actual).is_some() {
            return ManagementBinding {
                carries_management: Some(true),
                evidence: "management_listen_address_observed_on_interface".into(),
            };
        }
        ManagementBinding {
            carries_management: Some(false),
            evidence: "management_listen_address_not_observed_on_interface".into(),
        }
    }

    fn management_address(&self, actual: &InterfaceObservation) -> Option<Ipv4Address> {
        let address = self
            .management_listen
            .as_ref()?
            .parse::<std::net::SocketAddr>()
            .ok()?;
        if address.ip().is_loopback() {
            return None;
        }
        if address.ip().is_unspecified() {
            return actual.addresses.first().cloned();
        }
        let ip = address.ip().to_string();
        actual
            .addresses
            .iter()
            .find(|item| item.address == ip)
            .cloned()
    }

    fn check_self_lock(
        &self,
        actual: &InterfaceObservation,
        admin_up: Option<bool>,
        ipv4: Option<&Ipv4Address>,
        replace_target: Option<&Ipv4Address>,
    ) -> Result<(), Error> {
        if self.management_binding(actual).carries_management != Some(true) {
            return Ok(());
        }
        let management = self.management_address(actual);
        let removes_management = management
            .as_ref()
            .is_some_and(|address| replace_target == Some(address) && ipv4 != Some(address));
        if admin_up == Some(false) || removes_management {
            return Err(
                Error::new("network_plan", "target carries the management listener")
                    .with_kind("self_lock"),
            );
        }
        Ok(())
    }

    pub fn put_config(
        &self,
        interface_id: &str,
        request: &PutConfigRequest,
    ) -> Result<ConfigView, Error> {
        if let Some(address) = &request.ipv4 {
            address.validate()?;
        }
        let mut state = self.lock_state()?;
        check_revision(&state, &request.expected_revision)?;
        let actual = self.writer.observe(interface_id)?;
        let management = self.management_address(&actual);
        let replace_target = management.filter(|address| request.ipv4.as_ref() != Some(address));
        self.check_self_lock(
            &actual,
            Some(request.admin_up),
            request.ipv4.as_ref(),
            replace_target.as_ref(),
        )?;
        state.desired.insert(
            actual.id.clone(),
            DesiredInterface {
                admin_up: request.admin_up,
                ipv4: request.ipv4.clone(),
            },
        );
        state.revision += 1;
        save_state_to(&self.path, &state)?;
        self.config_view(&state, actual)
    }

    pub fn plan(&self, request: &PlanRequest) -> Result<Plan, Error> {
        request.change.validate()?;
        let state = self.lock_state()?;
        check_revision(&state, &request.expected_revision)?;
        let observation = self.writer.observe(&request.interface_id)?;
        let management = self.management_binding(&observation);
        let blocked = self
            .check_self_lock(
                &observation,
                request.change.admin_up,
                request.change.ipv4.as_ref(),
                request.change.replace_target.as_ref(),
            )
            .is_err();
        let risk = if blocked {
            "management_loss".into()
        } else if request.change.action == "admin_down" {
            match management.carries_management {
                Some(true) => "management_loss",
                Some(false) => "none",
                None => "unknown",
            }
            .into()
        } else {
            "none".into()
        };
        let steps = plan_steps(&state, &observation, &request.change);
        let irreversible_points = irreversible_points_from_steps(&steps);
        let mut warnings = vec!["补偿只尝试恢复观察到的旧状态，不承诺自动回滚".into()];
        if request.change.action.starts_with("ipv4") {
            warnings.push("v0.2.0 不提供公开删除地址入口；replace 需要显式旧地址".into());
        }
        let plan_hash = digest(
            &serde_json::to_vec(request)
                .map_err(|error| Error::new("plan_json", error.to_string()))?,
        );
        let now = self.clock.now_seconds();
        let plan = Plan {
            schema_version: 1,
            captured_at: captured_at(),
            source_revision: SOURCE_REVISION.into(),
            plan_id: format!("plan-{}", &plan_hash[..24]),
            plan_hash,
            interface_id: observation.id.clone(),
            expected_revision: request.expected_revision.clone(),
            change: request.change.clone(),
            steps,
            irreversible_points,
            impact: PlanImpact {
                scope: "single-interface".into(),
                affected: vec![observation.id.clone()],
                management_loss_risk: risk,
                evidence: management.evidence.clone(),
            },
            self_lock: SelfLock {
                blocked,
                reason: if blocked {
                    "target carries the management listener".into()
                } else {
                    management.evidence
                },
                alternative_path: blocked.then(|| "use an out-of-band management path".into()),
            },
            expected_revisions: vec![request.expected_revision.clone()],
            validity: PlanValidity {
                expires_at: Some(expires_at(now + PLAN_TTL_SECONDS)),
                advisory: true,
                preconditions: vec![
                    "revision 精确匹配".into(),
                    "接口 name 与 ifindex 仍一致".into(),
                ],
            },
            compensation: "失败时尝试恢复旧管理状态与地址，并再次 readback".into(),
            warnings,
        };
        let mut plans = self
            .plans
            .lock()
            .map_err(|_| Error::new("network_plan_lock", "plan lock poisoned"))?;
        // A stale plan stays applicable until the retention window ends: every
        // apply re-observes and recomputes the steps, so age is an advisory.
        // Plans are in-memory only and never needed to replay an existing
        // operation (the ledger carries plan_id and input digest), so the
        // retention window and the cap below are the whole bound.
        plans.retain(|_, stored| now.saturating_sub(stored.created_unix) <= PLAN_RETENTION_SECONDS);
        plans.insert(
            plan.plan_id.clone(),
            StoredPlan {
                plan: plan.clone(),
                observation,
                created_unix: now,
            },
        );
        // Bound the map even when many plans are issued within the window.
        while plans.len() > MAX_RETAINED_PLANS {
            let oldest = plans
                .iter()
                .min_by_key(|(_, stored)| stored.created_unix)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => {
                    plans.remove(&id);
                }
                None => break,
            }
        }
        Ok(plan)
    }

    pub fn plan_by_id(&self, plan_id: &str) -> Result<Plan, Error> {
        let mut plans = self
            .plans
            .lock()
            .map_err(|_| Error::new("network_plan_lock", "plan lock poisoned"))?;
        let now = self.clock.now_seconds();
        let stored = plans.get(plan_id).ok_or_else(|| {
            Error::new("network_plan", "plan not found; create a new plan")
                .with_kind("plan_not_found")
        })?;
        if now.saturating_sub(stored.created_unix) > PLAN_RETENTION_SECONDS {
            plans.remove(plan_id);
            return Err(
                Error::new("network_plan", "plan not found; create a new plan")
                    .with_kind("plan_not_found"),
            );
        }
        let mut plan = stored.plan.clone();
        // Past the suggested freshness window the plan is still applicable, but
        // its own response says so instead of pretending it is fresh.
        if now.saturating_sub(stored.created_unix) > PLAN_TTL_SECONDS {
            push_warning(&mut plan.warnings, STALE_PLAN_WARNING);
        }
        Ok(plan)
    }

    pub fn apply(
        &self,
        plan_id: &str,
        expected_revision: Option<&str>,
        idempotency_key: &str,
    ) -> Result<Operation, Error> {
        self.apply_confirmed(plan_id, expected_revision, idempotency_key, false)
    }

    pub fn apply_confirmed(
        &self,
        plan_id: &str,
        expected_revision: Option<&str>,
        idempotency_key: &str,
        confirm_irreversible: bool,
    ) -> Result<Operation, Error> {
        self.apply_inner(
            plan_id,
            None,
            expected_revision,
            idempotency_key,
            confirm_irreversible,
        )
    }

    pub fn apply_for_interface(
        &self,
        plan_id: &str,
        interface_id: &str,
        expected_revision: Option<&str>,
        idempotency_key: &str,
    ) -> Result<Operation, Error> {
        self.apply_for_interface_confirmed(
            plan_id,
            interface_id,
            expected_revision,
            idempotency_key,
            false,
        )
    }

    pub fn apply_for_interface_confirmed(
        &self,
        plan_id: &str,
        interface_id: &str,
        expected_revision: Option<&str>,
        idempotency_key: &str,
        confirm_irreversible: bool,
    ) -> Result<Operation, Error> {
        self.apply_inner(
            plan_id,
            Some(interface_id),
            expected_revision,
            idempotency_key,
            confirm_irreversible,
        )
    }

    fn apply_inner(
        &self,
        plan_id: &str,
        interface_id: Option<&str>,
        expected_revision: Option<&str>,
        idempotency_key: &str,
        confirm_irreversible: bool,
    ) -> Result<Operation, Error> {
        if idempotency_key.trim().is_empty() || idempotency_key.len() > 128 {
            return Err(invalid("idempotency_key must contain 1..=128 bytes"));
        }
        let mut state = self.lock_state()?;
        let mut plans = self
            .plans
            .lock()
            .map_err(|_| Error::new("network_plan_lock", "plan lock poisoned"))?;
        let now = self.clock.now_seconds();
        let stored = plans.get(plan_id).cloned();
        // Past the retention window the plan is evicted exactly as `plan_by_id`
        // would; an existing operation still replays by idempotency key below.
        let stored = match stored {
            Some(stored) if now.saturating_sub(stored.created_unix) > PLAN_RETENTION_SECONDS => {
                plans.remove(plan_id);
                None
            }
            other => other,
        };
        if let Some(existing) = state
            .operations
            .values()
            .find(|item| item.idempotency_key == idempotency_key)
        {
            let same_plan = existing.plan_id == plan_id
                && stored.as_ref().is_none_or(|stored| {
                    existing.input_digest == operation_input_digest(&stored.plan)
                });
            if same_plan && interface_id.is_none_or(|id| existing.target.id == id) {
                if !existing.irreversible_points.is_empty() && !confirm_irreversible {
                    return Err(irreversible_unconfirmed());
                }
                return Ok(existing.clone());
            }
            return Err(Error::new(
                "network_apply",
                "idempotency key is bound to a different plan",
            )
            .with_kind("idempotency_conflict"));
        }
        drop(plans);
        let stored = stored.ok_or_else(|| {
            Error::new("network_plan", "plan not found; create a new plan")
                .with_kind("plan_not_found")
        })?;
        if interface_id.is_some_and(|id| id != stored.plan.interface_id) {
            return Err(
                Error::new("network_apply", "plan target does not match path")
                    .with_kind("precondition_failed"),
            );
        }
        if stored.plan.self_lock.blocked {
            return Err(Error::new(
                "network_plan",
                "plan would disable the management interface",
            )
            .with_kind("self_lock"));
        }
        if !stored.plan.irreversible_points.is_empty() && !confirm_irreversible {
            return Err(irreversible_unconfirmed());
        }
        // The advisory freshness window never blocks apply: the write path
        // re-observes and recomputes the real steps below. Record the stale
        // advisory on the operation so the response states it truthfully.
        let stale = now.saturating_sub(stored.created_unix) > PLAN_TTL_SECONDS;
        if let Some(expected) = expected_revision
            && expected != stored.plan.expected_revision
        {
            return Err(
                Error::new("network_apply", "expected_revision does not match plan")
                    .with_kind("revision_conflict"),
            );
        }
        check_revision(&state, &stored.plan.expected_revision)?;
        // The plan's irreversible points are a planning-time observation, and the
        // kernel can drift before the first write. Re-observe and recompute the
        // real steps here so that a step that appeared since planning is not
        // executed unconfirmed, and so the recorded steps match what really runs.
        // An unobservable interface is an unknown outcome, never "there is
        // nothing irreversible to confirm".
        let before = match self.writer.observe(&stored.plan.interface_id) {
            Ok(before) => before,
            Err(error) => {
                return Err(observe_unknown(&stored.plan.interface_id, &error));
            }
        };
        if before.index != stored.observation.index || before.name != stored.observation.name {
            return Err(Error::new(
                "network_precondition",
                "interface identity changed; observe and replan",
            )
            .with_kind("precondition_failed"));
        }
        self.check_self_lock(
            &before,
            stored.plan.change.admin_up,
            stored.plan.change.ipv4.as_ref(),
            stored.plan.change.replace_target.as_ref(),
        )?;
        let fresh_steps = plan_steps(&state, &before, &stored.plan.change);
        let fresh_irreversible = irreversible_points_from_steps(&fresh_steps);
        // Consent is a union, never an intersection: a point this observation
        // newly reveals needs its own consent, and a plan-time point that this
        // observation no longer predicts was still consented to, so a kinder
        // later reading must not withdraw consent. The recorded operation keeps
        // only the points the executed step list really contains, so it never
        // claims an irreversible point that did not run.
        let consented =
            !stored.plan.irreversible_points.is_empty() || !fresh_irreversible.is_empty();
        if consented && !confirm_irreversible {
            return Err(irreversible_unconfirmed());
        }
        let mut operation = new_operation(&stored.plan, &state, idempotency_key);
        operation.steps = operation_steps(&fresh_steps);
        operation.irreversible_points = fresh_irreversible;
        if stale {
            push_warning(&mut operation.warnings, STALE_APPLY_WARNING);
        }
        operation.phase = "accepted".into();
        state
            .operations
            .insert(operation.id.clone(), operation.clone());
        save_state_to(&self.path, &state)?; // ledger precedes the first business side effect

        let desired = desired_after(&state, &before, &stored.plan.change);
        let desired_changed = state.desired.get(&before.id) != Some(&desired);
        if desired_changed {
            state.revision += 1;
            state.desired.insert(before.id.clone(), desired);
        }
        let persisted_revision = revision_string(state.revision);
        operation.revisions.persisted = Some(persisted_revision.clone());
        operation.effects.persisted = Effect::completed(
            "desired and operation atomically persisted",
            vec![self.path.display().to_string()],
        );
        operation.phase = "persisted".into();
        state
            .operations
            .insert(operation.id.clone(), operation.clone());
        save_state_to(&self.path, &state)?;

        complete_step(&mut operation, "persist-desired");
        start_next_step(&mut operation);
        operation.phase = "applying".into();
        operation.effects.applied = Effect {
            status: "running".into(),
            reason: "kernel mutation started".into(),
            evidence: vec![],
        };
        state
            .operations
            .insert(operation.id.clone(), operation.clone());
        save_state_to(&self.path, &state)?;

        let mut executed = Vec::new();
        let result =
            Self::execute_change(&self.writer, &before, &stored.plan.change, &mut executed);
        match result {
            Ok(()) => {
                for id in executed {
                    complete_step(&mut operation, &id);
                }
                start_next_step(&mut operation);
                match self.writer.observe(&before.id) {
                    Ok(observed) if readback_matches(&observed, &stored.plan.change) => {
                        operation.phase = "applied".into();
                        operation.revisions.applied = Some(persisted_revision.clone());
                        operation.revisions.observed = Some(persisted_revision);
                        operation.effects.applied = Effect::completed(
                            "kernel writes acknowledged",
                            vec!["netlink-ack".into()],
                        );
                        operation.effects.actual = Effect::completed(
                            "readback matches desired",
                            vec![format!("ifindex:{}", observed.index)],
                        );
                        operation.steps.iter_mut().for_each(|step| {
                            step.status = "completed".into();
                            step.finished_at = Some(captured_at());
                            step.irreversible_passed = step.irreversible;
                        });
                        // An admin-only apply must not erase an earlier
                        // owner-confirmed address snapshot; an address action
                        // replaces it with the address this apply confirmed.
                        let snapshot =
                            next_applied(&state, &before.id, &observed, &stored.plan.change);
                        state.applied.insert(before.id.clone(), snapshot);
                    }
                    Ok(_) => {
                        let error =
                            Error::new("network_readback", "readback does not match desired")
                                .with_kind("readback_mismatch");
                        return self.finish_failure(&mut state, &mut operation, &before, error);
                    }
                    Err(error) => {
                        operation.effects.actual = Effect::unknown("readback unavailable");
                        // The kernel writes were acknowledged but the readback
                        // that would confirm them never happened, so `applied`
                        // cannot stay "running" in a terminal unknown state.
                        if operation.effects.applied.status == "running" {
                            operation.effects.applied =
                                Effect::unknown("readback unavailable; write outcome unconfirmed");
                        }
                        operation.phase = "unknown".into();
                        operation.error = Some(error_info(&error));
                        operation.steps.iter_mut().for_each(|step| {
                            if step.status == "running" {
                                step.status = "unknown".into();
                                step.finished_at = Some(captured_at());
                                step.error = Some(error_info(&error));
                            }
                        });
                        operation.recovery =
                            recovery("needs_recovery", vec!["actual state is unknown".into()]);
                        state
                            .operations
                            .insert(operation.id.clone(), operation.clone());
                        save_state_to(&self.path, &state)?;
                        return Ok(operation);
                    }
                }
            }
            Err(error) => {
                for id in &executed {
                    complete_step(&mut operation, id);
                }
                start_next_step(&mut operation);
                if error.kind() == Some("ack_unknown") {
                    operation.phase = "unknown".into();
                    operation.error = Some(error_info(&error));
                    operation.effects.applied = Effect::unknown(error.message());
                    operation.effects.actual =
                        Effect::unknown("mutation outcome is unknown; readback not attempted");
                    operation.recovery = recovery(
                        "needs_recovery",
                        vec!["inspect actual state; do not compensate an unknown ACK".into()],
                    );
                    operation.steps.iter_mut().for_each(|step| {
                        if step.status == "running" {
                            step.status = "unknown".into();
                            step.finished_at = Some(captured_at());
                        }
                    });
                    operation.updated_at = captured_at();
                    state
                        .operations
                        .insert(operation.id.clone(), operation.clone());
                    save_state_to(&self.path, &state)?;
                    return Ok(operation);
                }
                return self.finish_failure(&mut state, &mut operation, &before, error);
            }
        }
        operation.updated_at = captured_at();
        state
            .operations
            .insert(operation.id.clone(), operation.clone());
        save_state_to(&self.path, &state)?;
        Ok(operation)
    }

    fn execute_change(
        writer: &Arc<dyn NetworkWriter>,
        before: &InterfaceObservation,
        change: &ChangeRequest,
        executed: &mut Vec<String>,
    ) -> Result<(), Error> {
        if let Some(up) = change.admin_up
            && before.admin_up != up
        {
            writer.set_admin(before.index, up)?;
            executed.push("set-admin".into());
        }
        if let Some(address) = &change.ipv4
            && !before.addresses.contains(address)
        {
            writer.ensure_address(before.index, address)?;
            executed.push("ensure-address".into());
        }
        if let Some(target) = &change.replace_target
            && change.ipv4.as_ref().is_none_or(|address| target != address)
            && before.addresses.contains(target)
        {
            writer.remove_address(before.index, target)?;
            executed.push("remove-replaced".into());
        }
        Ok(())
    }

    fn finish_failure(
        &self,
        state: &mut State,
        operation: &mut Operation,
        before: &InterfaceObservation,
        error: Error,
    ) -> Result<Operation, Error> {
        operation.error = Some(error_info(&error));
        operation.effects.applied = Effect::failed(error.message());
        operation.compensation.attempted = true;
        let rollback = (|| {
            if let Some(address) = &operation.change.ipv4
                && !before.addresses.contains(address)
            {
                self.writer.remove_address(before.index, address)?;
            }
            self.writer.set_admin(before.index, before.admin_up)?;
            for address in &before.addresses {
                self.writer.ensure_address(before.index, address)?;
            }
            Ok::<(), Error>(())
        })();
        match rollback {
            Ok(()) => match self.writer.observe(&before.id) {
                Ok(observed)
                    if observed.admin_up == before.admin_up
                        && same_addresses(&observed.addresses, &before.addresses) =>
                {
                    operation.phase = "failed".into();
                    operation.compensation.result = "compensated".into();
                    operation.effects.actual = Effect::completed(
                        "rollback readback matches prior actual state",
                        vec![format!("ifindex:{}", observed.index)],
                    );
                }
                Ok(_) => {
                    operation.phase = "needs_recovery".into();
                    operation.compensation.result = "readback_mismatch".into();
                    operation
                        .compensation
                        .residual
                        .push("rollback readback differs from prior state".into());
                    operation.effects.actual = Effect::failed("rollback readback mismatch");
                }
                Err(error) => {
                    operation.phase = "unknown".into();
                    operation.compensation.result = "unobservable".into();
                    operation.effects.actual = Effect::unknown("rollback readback unavailable");
                    // A terminal unknown must not keep the earlier "failed"
                    // verdict: neither the write nor the rollback is confirmed.
                    operation.effects.applied =
                        Effect::unknown("rollback unobservable; write outcome unconfirmed");
                    operation.error = Some(error_info(&error));
                }
            },
            Err(error) => {
                operation.phase = "needs_recovery".into();
                operation.compensation.result = "failed".into();
                operation.compensation.residual.push(error.message().into());
                operation.effects.actual = Effect::unknown("rollback failed; inspect actual state");
            }
        }
        operation.recovery = if operation.phase == "failed" {
            recovery("none", vec![])
        } else {
            recovery(
                "needs_recovery",
                vec!["persisted desired remains newer than actual".into()],
            )
        };
        operation.steps.iter_mut().for_each(|step| {
            if step.status == "running" {
                step.status = "failed".into();
                step.finished_at = Some(captured_at());
            }
        });
        operation.updated_at = captured_at();
        state
            .operations
            .insert(operation.id.clone(), operation.clone());
        save_state_to(&self.path, state)?;
        Ok(operation.clone())
    }

    pub fn operation(&self, id: &str) -> Result<Operation, Error> {
        let state = self.lock_state()?;
        state.operations.get(id).cloned().ok_or_else(|| {
            Error::new(
                "operation_lookup",
                "operation not found; this does not prove it was never executed",
            )
            .with_kind("operation_not_found")
        })
    }

    pub fn operation_by_key(&self, key: &str) -> Result<Operation, Error> {
        let state = self.lock_state()?;
        state
            .operations
            .values()
            .find(|item| item.idempotency_key == key)
            .cloned()
            .ok_or_else(|| {
                Error::new(
                    "operation_lookup",
                    "operation key not found; this does not prove it was never executed",
                )
                .with_kind("operation_not_found")
            })
    }

    /// Bounded, newest-first view of the operation ledger for the list API.
    ///
    /// `limit` defaults to 50 and must be `1..=200`; a caller cannot ask for the
    /// whole ledger, so response size does not grow with history. Operations
    /// that still carry a recovery responsibility (`planned`, `accepted`,
    /// `persisted`, `applying`, `unknown`, `needs_recovery`, `rejected`) are
    /// always part of the window: the bound evicts only settled rows. Rows are
    /// a projection, never the full ledger record, so a list cannot leak plan
    /// inputs, evidence or anything else the detail endpoints already guard.
    pub fn list_operations(&self, limit: Option<usize>) -> Result<OperationList, Error> {
        let limit = limit.unwrap_or(DEFAULT_OPERATION_LIMIT);
        if !(1..=MAX_OPERATION_LIMIT).contains(&limit) {
            return Err(Error::new(
                "operation_list",
                format!("limit must be 1..={MAX_OPERATION_LIMIT}"),
            )
            .with_kind("invalid_request"));
        }
        let state = self.lock_state()?;
        let total = state.operations.len();
        let mut operations: Vec<&Operation> = state.operations.values().collect();
        operations.sort_by(|left, right| {
            (right.created_at.as_str(), right.id.as_str())
                .cmp(&(left.created_at.as_str(), left.id.as_str()))
        });
        let unresolved =
            |operation: &&Operation| !matches!(operation.phase.as_str(), "applied" | "failed");
        let (unresolved, settled): (Vec<&Operation>, Vec<&Operation>) =
            operations.into_iter().partition(unresolved);
        let mut selected: Vec<&Operation> = unresolved.into_iter().take(limit).collect();
        let remaining = limit.saturating_sub(selected.len());
        selected.extend(settled.into_iter().take(remaining));
        // Membership favors recovery responsibility; presentation stays newest first.
        selected.sort_by(|left, right| {
            (right.created_at.as_str(), right.id.as_str())
                .cmp(&(left.created_at.as_str(), left.id.as_str()))
        });
        let rows = selected
            .into_iter()
            .map(|operation| OperationListRow {
                id: operation.id.clone(),
                phase: operation.phase.clone(),
                action: operation.action.clone(),
                target: operation.target.id.clone(),
                created_at: operation.created_at.clone(),
                updated_at: operation.updated_at.clone(),
                idempotency_key: operation.idempotency_key.clone(),
                error: operation.error.as_ref().map(|error| {
                    if error.message.is_empty() {
                        error.kind.clone()
                    } else {
                        format!("{}: {}", error.kind, error.message)
                    }
                }),
            })
            .collect();
        Ok(OperationList {
            operations: rows,
            limit,
            total,
        })
    }

    /// Explicitly converge persisted desired state after restart or observed drift.
    pub fn reconcile(&self) -> Result<ReconcileReport, Error> {
        self.reconcile_confirmed(false)
    }

    /// Convergence with confirmation granularity at the interface level.
    ///
    /// `confirm_irreversible` remains the explicit "confirm every interface"
    /// shorthand. `confirm_interfaces` names individual interface IDs confirmed
    /// for irreversible steps. Every interface is still re-observed and its
    /// steps recomputed immediately before its own write; an interface that is
    /// not confirmed and either has an irreversible step or cannot be observed
    /// (irreversibility unknown) becomes a named `failed` operation with zero
    /// kernel writes, while confirmed or fully reversible interfaces converge.
    /// There is no batch-wide refusal: a confirmation for one interface never
    /// vouches for another, and no irreversible write runs without consent.
    pub fn reconcile_confirmed(
        &self,
        confirm_irreversible: bool,
    ) -> Result<ReconcileReport, Error> {
        self.reconcile_selected(confirm_irreversible, &[])
    }

    pub fn reconcile_selected(
        &self,
        confirm_irreversible: bool,
        confirm_interfaces: &[String],
    ) -> Result<ReconcileReport, Error> {
        let mut state = self.lock_state()?;
        let desired = state.desired.clone();
        for id in confirm_interfaces {
            if !desired.contains_key(id) {
                // A request naming a nonexistent interface is invalid input,
                // not a reconcile conflict: the API maps `network_config` to
                // 400 and `network_reconcile` to 409.
                return Err(invalid(&format!(
                    "confirm_interfaces names unknown interface {id}"
                )));
            }
        }
        // Confirmation is per interface: the boolean confirms all, the list
        // confirms exactly the named interfaces. An interface absent from both
        // must run no irreversible step, and an unobservable one is unknown,
        // never "reversible".
        let confirmed =
            |id: &str| confirm_irreversible || confirm_interfaces.iter().any(|item| item == id);
        let mut result = Vec::new();
        let mut failures = Vec::new();
        for (id, wanted) in desired {
            let before = match self.writer.observe(&id) {
                Ok(before) => before,
                Err(error) => {
                    let synthetic = InterfaceObservation {
                        id: id.clone(),
                        name: id.clone(),
                        index: 0,
                        admin_up: false,
                        addresses: Vec::new(),
                    };
                    let management = ManagementBinding {
                        carries_management: None,
                        evidence: error.message().into(),
                    };
                    // An unobservable interface may hide irreversible steps, so
                    // its plan is recorded as the observation failure and never
                    // as a reversible plan: no irreversible step is executed.
                    let plan = reconcile_plan(
                        &state,
                        &synthetic,
                        &wanted,
                        &[],
                        &management,
                        None,
                        Some(&error),
                    )?;
                    let error = if confirmed(&id) {
                        error
                    } else {
                        reconcile_unconfirmed(&id, &error)
                    };
                    let operation = self.record_reconcile_failure(&mut state, &plan, error)?;
                    failures.push(ReconcileFailure {
                        interface_id: id,
                        error: operation.error.clone().unwrap(),
                    });
                    result.push(operation);
                    continue;
                }
            };
            let desired_addresses = wanted.ipv4.iter().cloned().collect::<BTreeSet<_>>();
            let actual_addresses = before.addresses.iter().cloned().collect::<BTreeSet<_>>();
            if before.admin_up == wanted.admin_up && desired_addresses == actual_addresses {
                continue;
            }
            let extra_addresses = before
                .addresses
                .iter()
                .filter(|address| !desired_addresses.contains(*address))
                .cloned()
                .collect::<Vec<_>>();
            let preflight = (|| {
                self.check_self_lock(&before, Some(wanted.admin_up), wanted.ipv4.as_ref(), None)?;
                for address in &extra_addresses {
                    self.check_self_lock(&before, None, wanted.ipv4.as_ref(), Some(address))?;
                }
                Ok::<(), Error>(())
            })();
            if let Err(error) = preflight {
                let management = self.management_binding(&before);
                let management_address = self.management_address(&before);
                let plan = reconcile_plan(
                    &state,
                    &before,
                    &wanted,
                    &extra_addresses,
                    &management,
                    management_address.as_ref(),
                    Some(&error),
                )?;
                let operation = self.record_reconcile_failure(&mut state, &plan, error)?;
                failures.push(ReconcileFailure {
                    interface_id: id,
                    error: operation.error.clone().unwrap(),
                });
                result.push(operation);
                continue;
            }
            let management = self.management_binding(&before);
            let management_address = self.management_address(&before);
            let plan = reconcile_plan(
                &state,
                &before,
                &wanted,
                &extra_addresses,
                &management,
                management_address.as_ref(),
                None,
            )?;
            // The kernel can drift while an earlier interface is being written.
            // Re-check this interface's own fresh plan before its kernel
            // mutation: an unconfirmed irreversible step must stop here with
            // zero side effects for this interface. Confirmation for a different
            // interface never covers this one.
            if !confirmed(&id) && !plan.irreversible_points.is_empty() {
                let operation = self.record_reconcile_failure(
                    &mut state,
                    &plan,
                    reconcile_irreversible_unconfirmed(),
                )?;
                failures.push(ReconcileFailure {
                    interface_id: id,
                    error: operation.error.clone().unwrap(),
                });
                result.push(operation);
                continue;
            }
            let mut operation = new_operation(&plan, &state, "");
            operation.idempotency_key = format!("reconcile-{}-{}", id, operation.id);
            operation.phase = "applying".into();
            operation.effects.persisted = Effect::completed(
                "existing desired reused without revision change",
                vec![self.path.display().to_string()],
            );
            operation.revisions.persisted = Some(revision_string(state.revision));
            state
                .operations
                .insert(operation.id.clone(), operation.clone());
            save_state_to(&self.path, &state)?;
            let mut executed = Vec::new();
            let applied = (|| {
                if before.admin_up != wanted.admin_up {
                    self.writer.set_admin(before.index, wanted.admin_up)?;
                    executed.push("set-admin".to_string());
                    complete_step(&mut operation, "set-admin");
                    start_next_step(&mut operation);
                }
                if let Some(address) = &wanted.ipv4
                    && !before.addresses.contains(address)
                {
                    self.writer.ensure_address(before.index, address)?;
                    executed.push("ensure-address".to_string());
                    complete_step(&mut operation, "ensure-address");
                    start_next_step(&mut operation);
                }
                for address in &extra_addresses {
                    self.writer.remove_address(before.index, address)?;
                    executed.push("remove-unmanaged".to_string());
                    complete_step(&mut operation, "remove-unmanaged");
                    start_next_step(&mut operation);
                }
                let after = self.writer.observe(&id)?;
                let observed_addresses = after.addresses.iter().cloned().collect::<BTreeSet<_>>();
                if after.admin_up != wanted.admin_up || observed_addresses != desired_addresses {
                    return Err(
                        Error::new("network_readback", "reconcile readback mismatch")
                            .with_kind("readback_mismatch"),
                    );
                }
                Ok(after)
            })();
            match applied {
                Ok(after) => {
                    operation.phase = "applied".into();
                    operation.steps.iter_mut().for_each(|step| {
                        step.status = "completed".into();
                        step.started_at.get_or_insert_with(captured_at);
                        step.finished_at = Some(captured_at());
                        step.irreversible_passed = step.irreversible;
                    });
                    operation.effects.applied =
                        Effect::completed("reconcile writes acknowledged", vec![]);
                    operation.effects.actual = Effect::completed(
                        "reconcile readback matches desired",
                        vec![format!("ifindex:{}", after.index)],
                    );
                    operation.revisions.applied = Some(revision_string(state.revision));
                    operation.revisions.observed = operation.revisions.applied.clone();
                    state.applied.insert(
                        id,
                        AppliedInterface {
                            admin_up: after.admin_up,
                            ipv4: wanted
                                .ipv4
                                .clone()
                                .filter(|address| after.addresses.contains(address)),
                        },
                    );
                }
                Err(error) => {
                    operation.phase = if error.kind() == Some("ack_unknown") {
                        "unknown".into()
                    } else if executed.is_empty()
                        && matches!(
                            error.kind(),
                            Some("permission_denied" | "interface_not_found" | "invalid_request")
                        )
                    {
                        "failed".into()
                    } else {
                        "needs_recovery".into()
                    };
                    operation.error = Some(error_info(&error));
                    let unknown = error.kind() == Some("ack_unknown");
                    operation.steps.iter_mut().for_each(|step| {
                        if step.status == "running" {
                            step.status = if unknown { "unknown" } else { "failed" }.into();
                            step.finished_at = Some(captured_at());
                            step.error = Some(error_info(&error));
                        }
                    });
                    // A terminal unknown never claims success in the effect
                    // vector: neither the kernel writes nor the readback were
                    // confirmed, whatever the completed ledger says.
                    operation.effects.applied = if unknown {
                        Effect::unknown(error.message())
                    } else {
                        Effect::failed(error.message())
                    };
                    operation.effects.actual =
                        Effect::unknown("reconcile did not confirm actual state");
                    operation.recovery =
                        recovery("needs_recovery", vec!["desired remains persisted".into()]);
                }
            }
            operation.updated_at = captured_at();
            state
                .operations
                .insert(operation.id.clone(), operation.clone());
            save_state_to(&self.path, &state)?;
            result.push(operation);
        }
        Ok(ReconcileReport {
            operations: result,
            failures,
        })
    }

    fn record_reconcile_failure(
        &self,
        state: &mut State,
        plan: &Plan,
        error: Error,
    ) -> Result<Operation, Error> {
        let mut operation = new_operation(plan, state, "");
        operation.idempotency_key = format!("reconcile-{}-{}", plan.interface_id, operation.id);
        operation.phase = "failed".into();
        operation.error = Some(error_info(&error));
        operation.effects.persisted = Effect::completed(
            "reconcile failure recorded without kernel mutation",
            vec![self.path.display().to_string()],
        );
        operation.revisions.persisted = Some(revision_string(state.revision));
        operation.effects.applied = Effect::not_started("reconcile preflight failed");
        operation.effects.actual = Effect::not_started("reconcile preflight failed");
        operation.steps.iter_mut().for_each(|step| {
            step.status = "not_started".into();
            step.started_at = None;
            step.finished_at = None;
            step.error = Some(error_info(&error));
        });
        operation.recovery = recovery("none", vec![]);
        operation.updated_at = captured_at();
        state
            .operations
            .insert(operation.id.clone(), operation.clone());
        save_state_to(&self.path, state)?;
        Ok(operation)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileFailure {
    pub interface_id: String,
    pub error: ErrorInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileReport {
    pub operations: Vec<Operation>,
    pub failures: Vec<ReconcileFailure>,
}

fn reconcile_plan(
    state: &State,
    before: &InterfaceObservation,
    wanted: &DesiredInterface,
    extra_addresses: &[Ipv4Address],
    management: &ManagementBinding,
    management_address: Option<&Ipv4Address>,
    preflight_error: Option<&Error>,
) -> Result<Plan, Error> {
    let change = if !extra_addresses.is_empty() {
        ChangeRequest {
            action: "ipv4_replace".into(),
            admin_up: None,
            ipv4: wanted.ipv4.clone(),
            replace_target: extra_addresses.first().cloned(),
        }
    } else if wanted
        .ipv4
        .as_ref()
        .is_some_and(|address| !before.addresses.contains(address))
    {
        ChangeRequest {
            action: "ipv4_add".into(),
            admin_up: None,
            ipv4: wanted.ipv4.clone(),
            replace_target: None,
        }
    } else {
        ChangeRequest {
            action: if wanted.admin_up {
                "admin_up"
            } else {
                "admin_down"
            }
            .into(),
            admin_up: Some(wanted.admin_up),
            ipv4: None,
            replace_target: None,
        }
    };
    let steps = reconcile_steps(before, wanted, extra_addresses.len());
    let irreversible_points = steps
        .iter()
        .filter(|step| step.irreversible)
        .map(|step| IrreversiblePoint {
            step_id: step.id.clone(),
            description: step.title.clone(),
        })
        .collect();
    let blocked = preflight_error.is_some_and(|error| error.kind() == Some("self_lock"));
    let removes_management = change.replace_target.as_ref().is_some_and(|target| {
        management_address == Some(target) && change.ipv4.as_ref() != Some(target)
    });
    let management_loss_point = change.action == "admin_down" || removes_management;
    let management_loss_risk = if blocked
        || (management_loss_point && management.carries_management == Some(true))
    {
        "management_loss"
    } else if steps.iter().any(|step| step.irreversible) && management.carries_management.is_none()
    {
        "unknown"
    } else {
        "none"
    };
    let mut preconditions = vec![
        "revision 精确匹配".into(),
        "接口 name 与 ifindex 仍一致".into(),
    ];
    if steps
        .iter()
        .any(|step| matches!(step.id.as_str(), "ensure-address" | "remove-unmanaged"))
    {
        preconditions.push("IPv4 地址集合仍与计划快照一致".into());
    }
    if management.carries_management == Some(true) {
        preconditions.push("管理监听地址保持在接口上且接口保持启用".into());
    }
    let plan_hash = digest(
        &serde_json::to_vec(&(&before.id, wanted, &change, &steps, &before.addresses))
            .map_err(|error| Error::new("plan_json", error.to_string()))?,
    );
    Ok(Plan {
        schema_version: 1,
        captured_at: captured_at(),
        source_revision: SOURCE_REVISION.into(),
        plan_id: format!("reconcile-{}", &plan_hash[..24]),
        plan_hash,
        interface_id: before.id.clone(),
        expected_revision: revision_string(state.revision),
        change,
        steps,
        irreversible_points,
        impact: PlanImpact {
            scope: "single-interface".into(),
            affected: vec![before.id.clone()],
            management_loss_risk: management_loss_risk.into(),
            evidence: management.evidence.clone(),
        },
        self_lock: SelfLock {
            blocked,
            reason: preflight_error
                .map(|error| error.message().to_owned())
                .unwrap_or_else(|| management.evidence.clone()),
            alternative_path: blocked.then(|| "use an out-of-band management path".into()),
        },
        expected_revisions: vec![revision_string(state.revision)],
        validity: PlanValidity {
            expires_at: None,
            advisory: false,
            preconditions,
        },
        compensation: "failure leaves desired persisted and reports needs_recovery".into(),
        warnings: vec!["补偿只尝试恢复观察到的旧状态，不承诺自动回滚".into()],
    })
}

fn recovery(state: &str, items: Vec<String>) -> Recovery {
    Recovery {
        state: state.into(),
        known_effects: items.clone(),
        owner_recovery_items: items,
        allowed_actions: if state == "none" {
            vec![]
        } else {
            vec!["replan".into(), "manual_takeover_record".into()]
        },
    }
}

fn new_operation(plan: &Plan, state: &State, key: &str) -> Operation {
    let now = captured_at();
    let id = format!(
        "op-{}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        OPERATION_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let steps = operation_steps(&plan.steps);
    Operation {
        schema_version: 1,
        captured_at: now.clone(),
        source_revision: SOURCE_REVISION.into(),
        id: id.clone(),
        plan_id: plan.plan_id.clone(),
        plan_hash: plan.plan_hash.clone(),
        installation_id: "loimi-local".into(),
        operation_owner: "network".into(),
        request_id: format!("req-{id}"),
        idempotency_key: key.into(),
        target: Target {
            kind: "interface".into(),
            id: plan.interface_id.clone(),
        },
        action: plan.change.action.clone(),
        input_digest: operation_input_digest(plan),
        change: plan.change.clone(),
        revisions: Revisions {
            base: Some(revision_string(state.revision)),
            expected: plan.expected_revision.clone(),
            persisted: None,
            applied: None,
            observed: None,
        },
        phase: "planned".into(),
        effects: EffectVector {
            persisted: Effect::not_started("operation ledger is being persisted"),
            applied: Effect::not_started("no kernel mutation"),
            actual: Effect::not_started("no readback"),
        },
        steps,
        irreversible_points: plan.irreversible_points.clone(),
        warnings: plan.warnings.clone(),
        error: None,
        compensation: Compensation {
            attempted: false,
            result: "not_attempted".into(),
            residual: vec![],
        },
        recovery: recovery("none", vec![]),
        record: OperationRecord {
            queryable: true,
            persists_across_restart: true,
            retention: Retention {
                policy: RETENTION_POLICY.into(),
                expires_at: None,
            },
            expired: false,
        },
        created_at: now.clone(),
        updated_at: now,
        cli_equivalent: format!("loimi interface operation --id {id}"),
    }
}

fn operation_steps(steps: &[PlanStep]) -> Vec<OperationStep> {
    let now = captured_at();
    steps
        .iter()
        .enumerate()
        .map(|(index, step)| OperationStep {
            id: step.id.clone(),
            title: step.title.clone(),
            status: if index == 0 {
                "running".into()
            } else {
                "not_started".into()
            },
            started_at: (index == 0).then(|| now.clone()),
            finished_at: None,
            irreversible: step.irreversible,
            irreversible_passed: false,
            error: None,
        })
        .collect()
}

fn complete_step(operation: &mut Operation, id: &str) {
    if let Some(step) = operation.steps.iter_mut().find(|step| step.id == id) {
        step.status = "completed".into();
        step.started_at.get_or_insert_with(captured_at);
        step.finished_at = Some(captured_at());
        step.irreversible_passed = step.irreversible;
    }
}

fn start_next_step(operation: &mut Operation) {
    if let Some(step) = operation
        .steps
        .iter_mut()
        .find(|step| step.status == "not_started")
    {
        step.status = "running".into();
        step.started_at = Some(captured_at());
    }
}

fn operation_input_digest(plan: &Plan) -> String {
    digest(format!("{}\n{}", plan.plan_id, plan.plan_hash).as_bytes())
}

/// Owner-confirmed snapshot to store after a successful apply.
///
/// The address that an operation confirms belongs to that operation only: an
/// admin-only apply re-confirms the administrative state and keeps the earlier
/// address confirmation, while an address action replaces the snapshot. The
/// confirmed address is the readback that matched, never a projection of the
/// change that happened to be requested.
fn next_applied(
    state: &State,
    interface_id: &str,
    observed: &InterfaceObservation,
    change: &ChangeRequest,
) -> AppliedInterface {
    let previous = state.applied.get(interface_id);
    let ipv4 = match change.action.as_str() {
        "ipv4_add" | "ipv4_replace" => change
            .ipv4
            .as_ref()
            .filter(|address| observed.addresses.contains(*address))
            .cloned(),
        _ => previous.and_then(|item| item.ipv4.clone()),
    };
    AppliedInterface {
        admin_up: observed.admin_up,
        ipv4,
    }
}

fn desired_after(
    state: &State,
    before: &InterfaceObservation,
    change: &ChangeRequest,
) -> DesiredInterface {
    let mut desired = state
        .desired
        .get(&before.id)
        .cloned()
        .unwrap_or(DesiredInterface {
            admin_up: before.admin_up,
            ipv4: None,
        });
    match change.action.as_str() {
        "admin_up" | "admin_down" => desired.admin_up = change.admin_up.unwrap_or(before.admin_up),
        "ipv4_add" | "ipv4_replace" => {
            if let Some(up) = change.admin_up {
                desired.admin_up = up;
            }
            desired.ipv4 = change.ipv4.clone();
        }
        _ => {}
    }
    desired
}

fn plan_steps(
    state: &State,
    before: &InterfaceObservation,
    change: &ChangeRequest,
) -> Vec<PlanStep> {
    let mut steps = Vec::new();
    if state.desired.get(&before.id) != Some(&desired_after(state, before, change)) {
        steps.push(PlanStep {
            id: "persist-desired".into(),
            title: "持久化 desired".into(),
            irreversible: false,
        });
    }
    if change.admin_up.is_some_and(|up| before.admin_up != up) {
        steps.push(PlanStep {
            id: "set-admin".into(),
            title: "设置管理状态".into(),
            irreversible: change.action == "admin_down",
        });
    }
    if let Some(address) = &change.ipv4
        && !before.addresses.contains(address)
    {
        steps.push(PlanStep {
            id: "ensure-address".into(),
            title: "安装 IPv4 地址".into(),
            irreversible: false,
        });
    }
    if let Some(target) = &change.replace_target
        && change.ipv4.as_ref().is_none_or(|address| target != address)
        && before.addresses.contains(target)
    {
        steps.push(PlanStep {
            id: "remove-replaced".into(),
            title: "移除被替换地址".into(),
            irreversible: true,
        });
    }
    steps.push(PlanStep {
        id: "readback".into(),
        title: "读回内核状态".into(),
        irreversible: false,
    });
    steps
}

fn irreversible_points_from_steps(steps: &[PlanStep]) -> Vec<IrreversiblePoint> {
    steps
        .iter()
        .filter(|step| step.irreversible)
        .map(|step| IrreversiblePoint {
            step_id: step.id.clone(),
            description: irreversible_description(&step.id),
        })
        .collect()
}

fn irreversible_description(step_id: &str) -> String {
    match step_id {
        "set-admin" => "停用接口会中断该接口上的现有通信".into(),
        "remove-replaced" => "被替换的旧地址会从内核移除".into(),
        "remove-unmanaged" => "desired 之外的地址会从内核移除".into(),
        _ => "该步骤在成功后不可撤销".into(),
    }
}

fn reconcile_steps(
    before: &InterfaceObservation,
    wanted: &DesiredInterface,
    extra_addresses: usize,
) -> Vec<PlanStep> {
    let mut steps = Vec::new();
    if before.admin_up != wanted.admin_up {
        steps.push(PlanStep {
            id: "set-admin".into(),
            title: "设置管理状态".into(),
            irreversible: !wanted.admin_up,
        });
    }
    if let Some(address) = &wanted.ipv4
        && !before.addresses.contains(address)
    {
        steps.push(PlanStep {
            id: "ensure-address".into(),
            title: "安装 IPv4 地址".into(),
            irreversible: false,
        });
    }
    if extra_addresses > 0 {
        steps.push(PlanStep {
            id: "remove-unmanaged".into(),
            title: format!("移除 desired 外地址（{extra_addresses}）"),
            irreversible: true,
        });
    }
    steps.push(PlanStep {
        id: "readback".into(),
        title: "读回内核状态".into(),
        irreversible: false,
    });
    steps
}

fn check_revision(state: &State, expected: &str) -> Result<(), Error> {
    if expected != revision_string(state.revision) {
        return Err(Error::new(
            "network_cas",
            format!(
                "expected {expected}, current {}",
                revision_string(state.revision)
            ),
        )
        .with_kind("revision_conflict"));
    }
    Ok(())
}

fn revision_string(revision: u64) -> String {
    format!("net-{revision}")
}
fn admin_state(up: bool) -> &'static str {
    if up { "up" } else { "down" }
}
fn address_view(address: &Ipv4Address) -> AddressView {
    AddressView {
        family: "inet".into(),
        address: address.address.clone(),
        prefixlen: address.prefixlen,
        scope: "universe".into(),
        origin: "显式".into(),
        owner: Some("network".into()),
    }
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn expires_at(unix: u64) -> String {
    time::OffsetDateTime::from_unix_timestamp(unix.min(i64::MAX as u64) as i64)
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}
/// Append an advisory warning once, so a replay or repeated read never grows
/// the warning list without bound.
fn push_warning(warnings: &mut Vec<String>, warning: &str) {
    if !warnings.iter().any(|item| item == warning) {
        warnings.push(warning.into());
    }
}
fn error_info(error: &Error) -> ErrorInfo {
    ErrorInfo {
        stage: error.stage().into(),
        kind: error.kind().unwrap_or(error.stage()).into(),
        outcome: error.kind().unwrap_or(error.stage()).into(),
        message: error.message().into(),
    }
}
fn same_addresses(left: &[Ipv4Address], right: &[Ipv4Address]) -> bool {
    left.iter().collect::<BTreeSet<_>>() == right.iter().collect::<BTreeSet<_>>()
}
fn readback_matches(observed: &InterfaceObservation, change: &ChangeRequest) -> bool {
    if change.admin_up.is_some_and(|up| up != observed.admin_up) {
        return false;
    }
    if let Some(address) = &change.ipv4
        && !observed.addresses.contains(address)
    {
        return false;
    }
    if let Some(target) = &change.replace_target
        && change.ipv4.as_ref().is_none_or(|address| target != address)
        && observed.addresses.contains(target)
    {
        return false;
    }
    true
}

fn load_state(path: &Path) -> Result<State, Error> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let state = State {
                version: STATE_VERSION,
                ..State::default()
            };
            return Ok(state);
        }
        Err(error) => {
            return Err(Error::new(
                "network_state_read",
                format!("{}: {error}", path.display()),
            ));
        }
    };
    let mut state: State = toml::from_str(&text).map_err(|error| {
        Error::new(
            "network_state_parse",
            format!("{}: {error}", path.display()),
        )
    })?;
    if state.version != STATE_VERSION {
        return Err(Error::new(
            "network_state_version",
            format!(
                "{}: unsupported state version {}",
                path.display(),
                state.version
            ),
        ));
    }
    for operation in state.operations.values_mut() {
        if matches!(
            operation.phase.as_str(),
            "accepted" | "persisted" | "applying"
        ) {
            operation.phase = "unknown".into();
            operation.effects.actual =
                Effect::unknown("process restarted before owner-confirmed result");
            // Restart is itself an unconfirmed terminal state: `applied` must be
            // `unknown` (or stay `not_started` when nothing was written), never
            // `running`, because the process that could have confirmed it is gone.
            if operation.effects.applied.status == "running" {
                operation.effects.applied =
                    Effect::unknown("process restarted before owner-confirmed result");
            }
            operation.steps.iter_mut().for_each(|step| {
                if step.status == "running" {
                    step.status = "unknown".into();
                    step.finished_at = Some(captured_at());
                }
            });
            operation.recovery = recovery(
                "needs_recovery",
                vec!["run explicit reconcile; do not replay blindly".into()],
            );
            operation.updated_at = captured_at();
        }
    }
    Ok(state)
}

fn save_state_to(path: &Path, state: &State) -> Result<(), Error> {
    let text = toml::to_string_pretty(state).map_err(|error| {
        Error::new(
            "network_state_encode",
            format!("{}: {error}", path.display()),
        )
    })?;
    let parent = path
        .parent()
        .filter(|item| !item.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|item| item.to_str())
        .unwrap_or("loimi-state.toml");
    let temp = parent.join(format!(
        ".{file_name}.{}.{}.{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)
        .map_err(|error| {
            Error::new(
                "network_state_write",
                format!("{}: {error}", temp.display()),
            )
        })?;
    use std::io::Write;
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            Error::new(
                "network_state_write",
                format!("{}: {error}", path.display()),
            )
        })?;
    drop(file);
    std::fs::rename(&temp, path).map_err(|error| {
        Error::new(
            "network_state_rename",
            format!("{} -> {}: {error}", temp.display(), path.display()),
        )
    })?;
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| {
            Error::new("network_state_sync", format!("{}: {error}", path.display()))
        })?;
    Ok(())
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn plan(service: &NetworkService, revision: &str) -> Plan {
        service
            .plan(&PlanRequest {
                interface_id: "if-lo".into(),
                expected_revision: revision.into(),
                change: ChangeRequest {
                    action: "admin_up".into(),
                    admin_up: Some(true),
                    ipv4: None,
                    replace_target: None,
                },
            })
            .unwrap()
    }

    #[test]
    fn reconcile_plan_fields_come_from_steps_and_management_binding() {
        let state = State {
            revision: 3,
            ..State::default()
        };
        let before = InterfaceObservation {
            id: "if-eth1".into(),
            name: "eth1".into(),
            index: 7,
            admin_up: false,
            addresses: vec![
                Ipv4Address::parse("10.0.0.2/24").unwrap(),
                Ipv4Address::parse("192.0.2.1/24").unwrap(),
            ],
        };
        let wanted = DesiredInterface {
            admin_up: false,
            ipv4: Some(Ipv4Address::parse("10.14.0.1/24").unwrap()),
        };
        let management = ManagementBinding {
            carries_management: Some(true),
            evidence: "management_listen_address_observed_on_interface".into(),
        };
        let management_address = Ipv4Address::parse("192.0.2.1/24").unwrap();
        let self_lock = Error::new("network_plan", "target carries the management listener")
            .with_kind("self_lock");
        let plan = reconcile_plan(
            &state,
            &before,
            &wanted,
            &before.addresses,
            &management,
            Some(&management_address),
            Some(&self_lock),
        )
        .unwrap();
        assert_eq!(plan.change.action, "ipv4_replace");
        assert_eq!(plan.change.admin_up, None);
        assert_eq!(plan.expected_revisions, vec!["net-3"]);
        assert_eq!(plan.impact.management_loss_risk, "management_loss");
        assert_eq!(
            plan.impact.evidence,
            "management_listen_address_observed_on_interface"
        );
        assert!(plan.self_lock.blocked);
        assert_eq!(
            plan.self_lock.reason,
            "target carries the management listener"
        );
        assert!(
            plan.validity
                .preconditions
                .iter()
                .any(|item| item.contains("IPv4"))
        );
        assert!(
            plan.validity
                .preconditions
                .iter()
                .any(|item| item.contains("管理监听"))
        );
        assert_eq!(plan.irreversible_points.len(), 1);
        assert_eq!(plan.irreversible_points[0].step_id, "remove-unmanaged");
    }

    #[test]
    fn plan_retention_is_bounded_and_stale_plans_stay_applicable() {
        // The 5-minute window is advisory; the in-memory map is bounded by a
        // longer retention window and a hard cap. Evicted plans report
        // plan_not_found; an already-applied operation still replays by key.
        struct Fixed(u64);
        impl NetworkClock for Fixed {
            fn now_seconds(&self) -> u64 {
                self.0
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let service = NetworkService::with_writer_and_management_and_clock(
            dir.path().join("state.toml"),
            Arc::new(SystemNetworkWriter),
            None,
            Arc::new(Fixed(10_000)),
        )
        .unwrap();
        let used = plan(&service, "net-0");
        assert!(used.validity.advisory);
        let orphan = service
            .plan(&PlanRequest {
                interface_id: "if-lo".into(),
                expected_revision: "net-0".into(),
                change: ChangeRequest {
                    action: "admin_down".into(),
                    admin_up: Some(false),
                    ipv4: None,
                    replace_target: None,
                },
            })
            .unwrap();
        let operation = service.apply(&used.plan_id, None, "ttl-replay").unwrap();
        // Aged past the advisory window but inside retention: still readable and
        // flagged stale, and the idempotent replay still returns the operation.
        {
            let mut plans = service.plans.lock().unwrap();
            plans.get_mut(&used.plan_id).unwrap().created_unix = 10_000 - PLAN_TTL_SECONDS - 1;
            plans.get_mut(&orphan.plan_id).unwrap().created_unix = 10_000 - PLAN_TTL_SECONDS - 1;
        }
        let reread = service.plan_by_id(&used.plan_id).unwrap();
        assert!(
            reread
                .warnings
                .iter()
                .any(|warning| warning.contains("建议有效期"))
        );
        let replay = service.apply(&used.plan_id, None, "ttl-replay").unwrap();
        assert_eq!(replay.id, operation.id);
        // Past retention both are pruned; the applied operation still replays
        // from the ledger without the in-memory plan.
        {
            let mut plans = service.plans.lock().unwrap();
            plans.get_mut(&used.plan_id).unwrap().created_unix =
                10_000 - PLAN_RETENTION_SECONDS - 1;
            plans.get_mut(&orphan.plan_id).unwrap().created_unix =
                10_000 - PLAN_RETENTION_SECONDS - 1;
        }
        plan(&service, "net-1");
        assert!(!service.plans.lock().unwrap().contains_key(&used.plan_id));
        assert!(!service.plans.lock().unwrap().contains_key(&orphan.plan_id));
        assert_eq!(
            service.plan_by_id(&used.plan_id).unwrap_err().kind(),
            Some("plan_not_found")
        );
        let replay = service.apply(&used.plan_id, None, "ttl-replay").unwrap();
        assert_eq!(replay.id, operation.id);
    }

    #[test]
    fn plan_map_is_capped_even_within_the_retention_window() {
        struct Advancing(Arc<std::sync::atomic::AtomicU64>);
        impl NetworkClock for Advancing {
            fn now_seconds(&self) -> u64 {
                self.0.load(std::sync::atomic::Ordering::SeqCst)
            }
        }
        let clock = Arc::new(std::sync::atomic::AtomicU64::new(20_000));
        let dir = tempfile::tempdir().unwrap();
        let service = NetworkService::with_writer_and_management_and_clock(
            dir.path().join("state.toml"),
            Arc::new(SystemNetworkWriter),
            None,
            Arc::new(Advancing(clock.clone())),
        )
        .unwrap();
        let mut issued = Vec::new();
        for index in 0..MAX_RETAINED_PLANS + 8 {
            // A distinct change gives a distinct plan id; `plan` is pure, so
            // repeating one request would only rewrite the same map entry.
            let planned = service
                .plan(&PlanRequest {
                    interface_id: "if-lo".into(),
                    expected_revision: "net-0".into(),
                    change: ChangeRequest {
                        action: "ipv4_add".into(),
                        admin_up: None,
                        ipv4: Some(
                            Ipv4Address::parse(&format!(
                                "10.{}.{}.1/32",
                                index / 250,
                                index % 250 + 1
                            ))
                            .unwrap(),
                        ),
                        replace_target: None,
                    },
                })
                .unwrap();
            issued.push(planned.plan_id);
            clock.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let newest = plan(&service, "net-0").plan_id;
        let plans = service.plans.lock().unwrap();
        assert!(plans.len() <= MAX_RETAINED_PLANS, "len {}", plans.len());
        assert!(!plans.contains_key(&issued[0]));
        assert!(plans.contains_key(&newest));
        assert!(plans.contains_key(issued.last().unwrap()));
    }

    #[test]
    fn operation_list_is_bounded_newest_first_and_keeps_recovery_rows() {
        let dir = tempfile::tempdir().unwrap();
        let service = NetworkService::with_writer(
            dir.path().join("state.toml"),
            Arc::new(SystemNetworkWriter),
        )
        .unwrap();
        let empty = service.list_operations(None).unwrap();
        assert_eq!(empty.limit, 50);
        assert_eq!(empty.total, 0);
        assert!(empty.operations.is_empty());
        let mut created = Vec::new();
        for index in 0..3 {
            let revision = service.config_revision().unwrap();
            let planned = plan(&service, &revision);
            created.push(
                service
                    .apply(&planned.plan_id, None, &format!("list-{index}"))
                    .unwrap(),
            );
        }
        let full = service.list_operations(None).unwrap();
        assert_eq!(full.limit, 50);
        assert_eq!(full.total, 3);
        assert_eq!(
            full.operations
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            [
                created[2].id.as_str(),
                created[1].id.as_str(),
                created[0].id.as_str()
            ]
        );
        let row = &full.operations[0];
        assert_eq!(row.phase, "applied");
        assert_eq!(row.action, "admin_up");
        assert_eq!(row.target, "if-lo");
        assert_eq!(row.idempotency_key, "list-2");
        assert_eq!(row.created_at, created[2].created_at);
        assert_eq!(row.updated_at, created[2].updated_at);
        assert!(row.error.is_none());
        // The window is bounded and reports the full ledger size separately.
        let one = service.list_operations(Some(1)).unwrap();
        assert_eq!(one.limit, 1);
        assert_eq!(one.total, 3);
        assert_eq!(one.operations.len(), 1);
        assert_eq!(one.operations[0].id, created[2].id);
        let all = service.list_operations(Some(200)).unwrap();
        assert_eq!(all.limit, 200);
        assert_eq!(all.operations.len(), 3);
        for bad in [0, 201, usize::MAX] {
            let error = service.list_operations(Some(bad)).unwrap_err();
            assert_eq!(error.stage(), "operation_list");
            assert_eq!(error.kind(), Some("invalid_request"));
        }
        // An operation that still carries a recovery responsibility keeps its
        // slot even when newer settled rows would otherwise fill the window.
        let mut state = service.lock_state().unwrap();
        let id = created[0].id.clone();
        let operation = state.operations.get_mut(&id).unwrap();
        operation.phase = "unknown".into();
        operation.error = Some(ErrorInfo {
            stage: "network_apply".into(),
            kind: "ack_unknown".into(),
            outcome: "ack_unknown".into(),
            message: "netlink acknowledgement was never received".into(),
        });
        operation.recovery = recovery("needs_recovery", vec!["inspect actual state".into()]);
        save_state_to(&service.path, &state).unwrap();
        drop(state);
        let window = service.list_operations(Some(1)).unwrap();
        assert_eq!(window.total, 3);
        assert_eq!(window.operations.len(), 1);
        assert_eq!(window.operations[0].id, id);
        assert_eq!(window.operations[0].phase, "unknown");
        assert_eq!(
            window.operations[0].error.as_deref(),
            Some("ack_unknown: netlink acknowledgement was never received")
        );
        // With a wider window both the recovery row and newer settled rows are
        // present, still newest-first.
        let wide = service.list_operations(Some(2)).unwrap();
        assert_eq!(wide.operations.len(), 2);
        assert_eq!(wide.operations[0].id, created[2].id);
        assert_eq!(wide.operations[1].id, id);
    }
}
