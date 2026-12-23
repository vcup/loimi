//! Write-path policy: actions, plan parsing, irreversible confirmation and the
//! blockers that decide whether a write may even be offered.
//!
//! Pure so the host tests can decide the policy without a browser. The rules
//! mirror the gateway contract:
//! * a plan is a proposal with no side effect;
//! * a plan that omits a required slot cannot be executed (not "assumed safe");
//! * `confirm_irreversible` is true only when a human acknowledged a plan that
//!   declares irreversible points;
//! * a revision conflict shows both revisions and never force-overwrites;
//! * an unknown outcome is resolved only by re-querying the idempotency key.
use crate::models::{Contract, SchemaMismatch};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    AdminUp,
    AdminDown,
    Ipv4Add,
    Ipv4Replace,
}

impl Action {
    pub const ALL: [Action; 4] = [
        Action::AdminUp,
        Action::AdminDown,
        Action::Ipv4Add,
        Action::Ipv4Replace,
    ];

    pub fn wire(self) -> &'static str {
        match self {
            Action::AdminUp => "admin_up",
            Action::AdminDown => "admin_down",
            Action::Ipv4Add => "ipv4_add",
            Action::Ipv4Replace => "ipv4_replace",
        }
    }

    pub fn from_wire(value: &str) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|action| action.wire() == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::AdminUp => "启用接口",
            Action::AdminDown => "停用接口",
            Action::Ipv4Add => "添加 IPv4 地址",
            Action::Ipv4Replace => "替换 IPv4 地址",
        }
    }

    /// Admin down and address replace can cut the management session; the design
    /// requires a modal confirmation for exactly these two.
    pub fn needs_modal_confirm(self) -> bool {
        matches!(self, Action::AdminDown | Action::Ipv4Replace)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Ipv4Address {
    pub address: String,
    pub prefixlen: u32,
}

impl Ipv4Address {
    pub fn canonical(&self) -> String {
        format!("{}/{}", self.address, self.prefixlen)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ChangeRequest {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_up: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv4: Option<Ipv4Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replace_target: Option<Ipv4Address>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlanStep {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub irreversible: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct IrreversiblePoint {
    pub step_id: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlanImpact {
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub affected: Option<Vec<String>>,
    #[serde(default)]
    pub management_loss_risk: String,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SelfLock {
    #[serde(default)]
    pub blocked: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub alternative_path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlanValidity {
    #[serde(default)]
    pub expires_at: Option<String>,
    /// Whether the expiry timestamp is advisory. Apply always re-observes and
    /// recomputes its steps, so passing the suggested window never blocks it.
    #[serde(default)]
    pub advisory: bool,
    #[serde(default)]
    pub preconditions: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Plan {
    pub schema_version: u32,
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub source_revision: String,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub plan_hash: Option<String>,
    #[serde(default)]
    pub interface_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<String>,
    #[serde(default)]
    pub change: Option<ChangeRequest>,
    #[serde(default)]
    pub steps: Option<Vec<PlanStep>>,
    #[serde(default)]
    pub irreversible_points: Option<Vec<IrreversiblePoint>>,
    #[serde(default)]
    pub impact: Option<PlanImpact>,
    #[serde(default)]
    pub self_lock: Option<SelfLock>,
    #[serde(default)]
    pub expected_revisions: Option<Vec<String>>,
    #[serde(default)]
    pub validity: Option<PlanValidity>,
    #[serde(default)]
    pub compensation: Option<String>,
    #[serde(default)]
    pub warnings: Option<Vec<String>>,
}

impl Contract for Plan {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// Whether the plan declares irreversible points. A plan that omits the slot is
/// incomplete and cannot be executed at all, so "not declared" is not "none".
pub fn plan_has_irreversible_points(plan: &Plan) -> bool {
    plan.irreversible_points
        .as_ref()
        .is_some_and(|points| !points.is_empty())
}

/// Whether the execute control must open the modal before it may submit.
pub fn needs_confirmation(plan: &Plan, action: Action) -> bool {
    action.needs_modal_confirm() || plan_has_irreversible_points(plan)
}

/// The `confirm_irreversible` an apply may carry.
pub fn confirm_irreversible(plan: &Plan, acknowledged: bool) -> bool {
    acknowledged && plan_has_irreversible_points(plan)
}

/// Why a plan cannot be executed. Empty means the plan is executable.
pub fn plan_blockers(plan: &Plan, action: Action) -> Vec<&'static str> {
    let mut blockers = Vec::new();
    if plan.plan_id.as_deref().unwrap_or("").is_empty() {
        blockers.push("计划缺少 plan_id，无法执行");
    }
    if plan.steps.is_none() {
        blockers.push("计划未声明步骤，视为不完整");
    }
    if plan.irreversible_points.is_none() {
        blockers.push("计划未声明不可逆点（未声明不等于没有）");
    }
    if plan.impact.is_none() {
        blockers.push("计划未声明影响范围");
    }
    if plan.self_lock.is_none() {
        blockers.push("计划未声明自锁判定");
    }
    if plan.validity.is_none() {
        blockers.push("计划未声明有效期与前提");
    }
    if plan.expected_revision.as_deref().unwrap_or("").is_empty() {
        blockers.push("计划未绑定 expected_revision");
    }
    if let Some(lock) = &plan.self_lock
        && lock.blocked
    {
        blockers.push("计划被自锁判定拒绝：不得执行");
    }
    if let Some(change) = &plan.change
        && change.action != action.wire()
    {
        blockers.push("计划动作与当前选择不一致");
    }
    blockers
}

/// Whether a plan's suggested freshness window has passed at `now_ms`.
///
/// This is an advisory, not a blocker: apply re-observes the interface and
/// recomputes the real steps, and the gateway reports the re-observation. The
/// UI keeps the apply control enabled and shows the notice instead.
pub fn plan_expired(plan: &Plan, now_ms: i64) -> Option<bool> {
    let expires = plan.validity.as_ref()?.expires_at.as_deref()?;
    let at = crate::fmt::parse_rfc3339_ms(expires)?;
    Some(now_ms >= at)
}

/// The named notice shown when the suggested window has passed. Empty when the
/// plan is fresh or the wire timestamp is unreadable (unobserved, not fresh).
pub fn stale_plan_notice(plan: &Plan, now_ms: i64) -> Option<&'static str> {
    (plan_expired(plan, now_ms) == Some(true)).then_some(STALE_PLAN_NOTICE)
}

pub const STALE_PLAN_NOTICE: &str =
    "计划超过建议有效期：仍可应用，应用时会重新观察接口并按最新状态重算步骤";

/// Whether the write entry is offered at this viewport width (<1024 is a
/// degraded read-only zone; write entries are disabled and named).
pub fn write_entry_allowed(viewport_width: u32) -> bool {
    viewport_width >= 1024
}

/// The named reason a write entry is disabled, or `None` when it is allowed.
pub fn readonly_reason(viewport_width: u32) -> Option<&'static str> {
    (viewport_width < 1024).then_some("视口小于 1024px：降级只读区，写入口已禁用")
}

/// A revision conflict carries both revisions; the UI must show both and never
/// offer a force-overwrite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictView {
    pub expected: Option<String>,
    pub current: Option<String>,
}

impl ConflictView {
    pub fn both_known(&self) -> bool {
        self.expected.is_some() && self.current.is_some()
    }
}

/// Which action the operator may take after an unknown outcome. Only re-querying
/// the original idempotency key is offered: no retry with a new key, no new plan.
pub const UNKNOWN_EXIT: &str = "按原幂等 key 重查";

/// Whether a submit with a new idempotency key is forbidden while a key is unresolved.
pub fn new_key_forbidden(unresolved_key: Option<&str>) -> bool {
    unresolved_key.is_some()
}

/// Validate a plan response's schema version, returning the mismatch if any.
pub fn check_schema(plan: &Plan) -> Result<(), SchemaMismatch> {
    crate::models::require_schema(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_json() -> &'static str {
        r#"{"schema_version":1,"captured_at":"2026-12-18T10:00:00Z","source_revision":"r1","plan_id":"plan-1","interface_id":"if-eth0","expected_revision":"rev-1","change":{"action":"admin_down"},"steps":[{"id":"s1","title":"停止接口","irreversible":false}],"irreversible_points":[],"impact":{"scope":"interface","affected":["if-eth0"],"management_loss_risk":"none","evidence":"observed"},"self_lock":{"blocked":false,"reason":""},"validity":{"expires_at":"2026-12-18T10:05:00Z","preconditions":["interface exists"]}}"#
    }

    #[test]
    fn action_wire_round_trips() {
        for action in Action::ALL {
            assert_eq!(Action::from_wire(action.wire()), Some(action));
        }
        assert_eq!(Action::from_wire("bogus"), None);
        assert!(Action::AdminDown.needs_modal_confirm());
        assert!(Action::Ipv4Replace.needs_modal_confirm());
        assert!(!Action::AdminUp.needs_modal_confirm());
        assert!(!Action::Ipv4Add.needs_modal_confirm());
    }

    #[test]
    fn a_complete_plan_has_no_blockers() {
        let plan: Plan = serde_json::from_str(plan_json()).unwrap();
        assert!(plan_blockers(&plan, Action::AdminDown).is_empty());
        assert!(!plan_has_irreversible_points(&plan));
        assert!(needs_confirmation(&plan, Action::AdminDown));
        assert!(!needs_confirmation(&plan, Action::AdminUp));
        assert!(!confirm_irreversible(&plan, true));
    }

    #[test]
    fn missing_declarations_block_the_plan() {
        let mut value: serde_json::Value = serde_json::from_str(plan_json()).unwrap();
        value.as_object_mut().unwrap().remove("irreversible_points");
        let plan: Plan = serde_json::from_value(value).unwrap();
        assert!(plan.irreversible_points.is_none());
        assert!(
            plan_blockers(&plan, Action::AdminDown)
                .iter()
                .any(|b| b.contains("不可逆点"))
        );
    }

    #[test]
    fn a_self_locked_plan_is_refused() {
        let mut value: serde_json::Value = serde_json::from_str(plan_json()).unwrap();
        value["self_lock"] =
            serde_json::json!({"blocked": true, "reason": "last management entry"});
        let plan: Plan = serde_json::from_value(value).unwrap();
        assert!(
            plan_blockers(&plan, Action::AdminDown)
                .iter()
                .any(|b| b.contains("自锁"))
        );
    }

    #[test]
    fn irreversible_points_require_an_acknowledged_confirmation() {
        let mut value: serde_json::Value = serde_json::from_str(plan_json()).unwrap();
        value["irreversible_points"] =
            serde_json::json!([{"step_id":"s1","description":"地址被移除"}]);
        let plan: Plan = serde_json::from_value(value).unwrap();
        assert!(plan_has_irreversible_points(&plan));
        assert!(needs_confirmation(&plan, Action::AdminUp));
        assert!(confirm_irreversible(&plan, true));
        assert!(!confirm_irreversible(&plan, false));
    }

    #[test]
    fn plan_expiry_is_decidable_from_the_wire_timestamp() {
        let plan: Plan = serde_json::from_str(plan_json()).unwrap();
        let before = crate::fmt::parse_rfc3339_ms("2026-12-18T10:04:59Z").unwrap();
        let after = crate::fmt::parse_rfc3339_ms("2026-12-18T10:05:00Z").unwrap();
        assert_eq!(plan_expired(&plan, before), Some(false));
        assert_eq!(plan_expired(&plan, after), Some(true));
        assert_eq!(stale_plan_notice(&plan, before), None);
        let notice = stale_plan_notice(&plan, after).unwrap();
        assert!(notice.contains("建议有效期") && notice.contains("重新观察"));
        // The suggested window is advisory: a stale plan is still executable and
        // never becomes a blocker or suppresses the apply control.
        assert!(plan_blockers(&plan, Action::AdminDown).is_empty());
    }

    #[test]
    fn an_advisory_validity_window_parses_from_the_wire() {
        let mut value: serde_json::Value = serde_json::from_str(plan_json()).unwrap();
        value["validity"]["advisory"] = serde_json::json!(true);
        let plan: Plan = serde_json::from_value(value).unwrap();
        assert!(plan.validity.unwrap().advisory);
    }

    #[test]
    fn write_entries_are_off_below_the_declared_viewport() {
        assert!(write_entry_allowed(1440));
        assert!(write_entry_allowed(1024));
        assert!(!write_entry_allowed(1023));
        assert!(readonly_reason(800).unwrap().contains("1024"));
        assert_eq!(readonly_reason(1024), None);
    }

    #[test]
    fn conflicts_need_both_revisions_and_never_force() {
        let conflict = ConflictView {
            expected: Some("rev-1".into()),
            current: Some("rev-2".into()),
        };
        assert!(conflict.both_known());
        let partial = ConflictView {
            expected: Some("rev-1".into()),
            current: None,
        };
        assert!(!partial.both_known());
    }

    #[test]
    fn an_unresolved_key_forbids_a_new_plan_or_key() {
        assert!(new_key_forbidden(Some("key-1")));
        assert!(!new_key_forbidden(None));
        assert_eq!(UNKNOWN_EXIT, "按原幂等 key 重查");
    }

    #[test]
    fn schema_mismatch_is_detected() {
        let mut value: serde_json::Value = serde_json::from_str(plan_json()).unwrap();
        value["schema_version"] = serde_json::json!(2);
        let plan: Plan = serde_json::from_value(value).unwrap();
        assert_eq!(
            check_schema(&plan),
            Err(SchemaMismatch {
                found: 2,
                expected: 1
            })
        );
    }
}
