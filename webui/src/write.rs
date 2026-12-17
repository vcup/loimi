//! v0.2.0 write path: wire models and the decisions the UI may not guess.
//!
//! Everything that decides whether a write may proceed lives here as a pure
//! function over the frozen task-73 contract, so the host test suite can prove
//! the fail-closed rules without a browser or a gateway.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use crate::api::{ApiFailure, Contract, ErrorDetails};
use serde::{Deserialize, Serialize};

/// One readable reason a write entry or the execute button is unavailable.
/// A disabled control is silent to a screen reader, so every blocker carries
/// text the UI must render next to the control (`aria-describedby`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocker {
    pub code: &'static str,
    pub reason: String,
    /// An executable local path, when the design requires one next to the reason.
    pub alternative: Option<String>,
}

fn blocker(code: &'static str, reason: impl Into<String>) -> Blocker {
    Blocker {
        code,
        reason: reason.into(),
        alternative: None,
    }
}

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

    /// The inverse of [`Action::wire`]; part of the decision surface the host
    /// tests exercise.
    #[allow(dead_code)]
    pub fn from_wire(value: &str) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|action| action.wire() == value)
    }

    /// Admin down and address replace can cut the management session; the design
    /// requires a modal confirmation for exactly these two (S-3.1 grading).
    pub fn needs_modal_confirm(self) -> bool {
        matches!(self, Action::AdminDown | Action::Ipv4Replace)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AddressView {
    pub family: String,
    pub address: String,
    pub prefixlen: u8,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
}

impl AddressView {
    pub fn canonical(&self) -> String {
        format!("{}/{}", self.address, self.prefixlen)
    }
}

/// `addresses: None` means "not provided"; `Some(vec![])` means "observed empty".
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct InterfaceStateView {
    #[serde(default)]
    pub admin_state: Option<String>,
    #[serde(default)]
    pub addresses: Option<Vec<AddressView>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Writable {
    pub admin_state: bool,
    pub ipv4_add: bool,
    pub ipv4_replace: bool,
    #[serde(default)]
    pub unsupported_reason: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ManagementBinding {
    #[serde(default)]
    pub carries_management: Option<bool>,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationSummary {
    pub id: String,
    pub phase: String,
    pub observed_at: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct ClientRequirements {
    pub min_build: String,
}

/// Slots the design marks ⛔ are `Option` here: a gateway that omits one must
/// produce a named block, never a default.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ConfigView {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    pub interface_id: String,
    pub name: String,
    #[serde(default)]
    pub config_revision: Option<String>,
    #[serde(default)]
    pub revision_scope: Option<String>,
    #[serde(default)]
    pub desired: Option<InterfaceStateView>,
    #[serde(default)]
    pub effective: Option<InterfaceStateView>,
    #[serde(default)]
    pub applied: Option<InterfaceStateView>,
    #[serde(default)]
    pub applied_unavailable_reason: Option<String>,
    #[serde(default)]
    pub actual: Option<InterfaceStateView>,
    #[serde(default)]
    pub writable: Option<Writable>,
    #[serde(default)]
    pub management_binding: Option<ManagementBinding>,
    #[serde(default)]
    pub last_operation: Option<OperationSummary>,
    #[serde(default)]
    pub active_operation: Option<OperationSummary>,
    #[serde(default)]
    pub client_requirements: Option<ClientRequirements>,
}

impl Contract for ConfigView {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// Numeric `major.minor.patch` only; anything else is unreadable and therefore
/// not satisfied (fail-closed).
fn parse_build(value: &str) -> Option<[u64; 3]> {
    let mut parts = value.trim().split('.');
    let mut parsed = [0_u64; 3];
    for slot in parsed.iter_mut() {
        let part = parts.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(parsed)
}

pub fn build_satisfies(client_build: &str, min_build: &str) -> bool {
    match (parse_build(client_build), parse_build(min_build)) {
        (Some(client), Some(min)) => client >= min,
        _ => false,
    }
}

/// Blockers that hold for every action on this interface.
pub fn config_blockers(config: &ConfigView, client_build: &str) -> Vec<Blocker> {
    let mut blockers = Vec::new();
    if config.config_revision.as_deref().is_none_or(str::is_empty) {
        blockers.push(blocker(
            "no_revision",
            "后端未提供配置 revision，无法做并发保护",
        ));
    }
    match &config.writable {
        None => blockers.push(blocker("not_writable", "后端未声明可写动作")),
        Some(writable) if !(writable.admin_state || writable.ipv4_add || writable.ipv4_replace) => {
            blockers.push(blocker("not_writable", writable.unsupported_reason.clone()));
        }
        Some(_) => {}
    }
    match &config.client_requirements {
        None => blockers.push(blocker("min_build", "后端未声明最低支持构建")),
        Some(requirements) if !build_satisfies(client_build, &requirements.min_build) => blockers
            .push(blocker(
                "min_build",
                format!(
                    "本客户端构建 {client_build} 低于后端要求的最低构建 {}",
                    requirements.min_build
                ),
            )),
        Some(_) => {}
    }
    blockers
}

/// Blockers specific to one action: the backend's own per-action declaration.
pub fn action_blockers(config: &ConfigView, action: Action) -> Vec<Blocker> {
    let Some(writable) = &config.writable else {
        return vec![blocker("not_writable", "后端未声明可写动作")];
    };
    let declared = match action {
        Action::AdminUp | Action::AdminDown => writable.admin_state,
        Action::Ipv4Add => writable.ipv4_add,
        Action::Ipv4Replace => writable.ipv4_replace,
    };
    if declared {
        return Vec::new();
    }
    let reason = if writable.unsupported_reason.trim().is_empty() {
        "后端声明该动作不可写，但未给出原因".to_owned()
    } else {
        writable.unsupported_reason.clone()
    };
    vec![blocker("not_writable", reason)]
}

/// The actions this interface may offer as radios, in the order the radiogroup
/// renders them. An action the backend did not declare writable is not a control
/// at all: it can never take selection or focus, so the ring never lands on it.
pub fn writable_actions(config: &ConfigView) -> Vec<Action> {
    Action::ALL
        .into_iter()
        .filter(|action| action_blockers(config, *action).is_empty())
        .collect()
}

/// The action the form starts on: the admin target `desired` asks for when the
/// backend declares that action writable, otherwise the first writable action.
/// `None` when the backend declares nothing writable, which is a blocked write
/// entry and not a form waiting for a choice.
pub fn seed_action(config: &ConfigView) -> Option<Action> {
    let writable = writable_actions(config);
    match initial_admin_action(config) {
        Some(action) if writable.contains(&action) => Some(action),
        _ => writable.first().copied(),
    }
}

/// The next writable action in the ring, skipping every action the backend did
/// not declare writable. `None` when `from` is the only writable action, so a
/// radiogroup of one never moves selection off its only option.
pub fn next_writable_action(config: &ConfigView, from: Action, forward: bool) -> Option<Action> {
    let writable = writable_actions(config);
    if writable.len() < 2 {
        return None;
    }
    let index = writable.iter().position(|action| *action == from)?;
    let next = if forward {
        (index + 1) % writable.len()
    } else {
        (index + writable.len() - 1) % writable.len()
    };
    Some(writable[next])
}

fn face_addresses(face: Option<&InterfaceStateView>) -> &[AddressView] {
    face.and_then(|view| view.addresses.as_deref())
        .unwrap_or(&[])
}

fn is_ipv4(address: &AddressView) -> bool {
    address.family == "inet"
}

/// Every IPv4 address seen on any face, each with the reason it cannot be a
/// replace target. The kernel face decides existence; the attribution that
/// decides ownership may come from the face that declares it.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplaceCandidate {
    pub address: AddressView,
    pub selectable: bool,
    pub reason: Option<String>,
}

pub fn replace_candidates(config: &ConfigView) -> Vec<ReplaceCandidate> {
    let declared: Vec<&AddressView> = face_addresses(config.desired.as_ref())
        .iter()
        .chain(face_addresses(config.effective.as_ref()))
        .filter(|item| is_ipv4(item) && item.origin.as_deref() == Some("显式"))
        .collect();
    let observed = face_addresses(config.actual.as_ref());
    let mut candidates: Vec<ReplaceCandidate> = observed
        .iter()
        .map(|item| {
            let explicit = declared
                .iter()
                .any(|declared| declared.canonical() == item.canonical());
            let reason = if !is_ipv4(item) {
                Some("不是 IPv4 地址，v0.2.0 只写 IPv4".to_owned())
            } else if explicit {
                None
            } else {
                match item.origin.as_deref() {
                    None => Some("来源未提供，不能判断是否由 Loimi 管理".to_owned()),
                    Some("显式") => None,
                    Some("继承" | "默认") => {
                        Some("该地址不由 Loimi 显式管理，不能作为被替换地址".to_owned())
                    }
                    Some(other) => Some(format!(
                        "来源为后端词表外值 {other}，不能判断是否由 Loimi 管理"
                    )),
                }
            };
            ReplaceCandidate {
                address: item.clone(),
                selectable: reason.is_none(),
                reason,
            }
        })
        .collect();
    // Declared by Loimi but no longer on the kernel: it exists in the ledger, not
    // in the interface, so it cannot be the address a replace removes.
    candidates.extend(
        declared
            .iter()
            .filter(|item| {
                !observed
                    .iter()
                    .any(|seen| seen.canonical() == item.canonical())
            })
            .map(|item| ReplaceCandidate {
                address: (*item).clone(),
                selectable: false,
                reason: Some("desired 中声明但内核未观察到，不能作为被替换地址".to_owned()),
            }),
    );
    candidates
}

#[allow(dead_code)]
pub fn replaceable_targets(config: &ConfigView) -> Vec<AddressView> {
    replace_candidates(config)
        .into_iter()
        .filter(|candidate| candidate.selectable)
        .map(|candidate| candidate.address)
        .collect()
}

/// `None` when `canonical` may be replaced; otherwise the named reason.
pub fn replace_target_reason(config: &ConfigView, canonical: &str) -> Option<String> {
    let candidates = replace_candidates(config);
    match candidates
        .iter()
        .find(|candidate| candidate.address.canonical() == canonical)
    {
        None => Some("该地址不在接口当前观察到的地址中".to_owned()),
        Some(candidate) => candidate.reason.clone(),
    }
}

/// `prefixlen` is a plain integer on the wire: the client checks syntax only and
/// lets the gateway decide the accepted range, so an out-of-range value is sent
/// and its named rejection is shown as-is.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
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

#[derive(Serialize)]
pub struct PlanRequest<'a> {
    pub interface_id: &'a str,
    pub expected_revision: &'a str,
    pub change: &'a ChangeRequest,
}

#[derive(Serialize)]
pub struct ApplyRequest<'a> {
    pub plan_id: &'a str,
    pub expected_revision: &'a str,
    pub idempotency_key: &'a str,
    /// The wire echo of the operator's acknowledgement. It is `true` only when a
    /// human confirmed a plan that declares irreversible points; a plan without
    /// irreversible points sends `false`.
    pub confirm_irreversible: bool,
}

/// Whether the plan declares irreversible points. A plan that omits the slot is
/// incomplete and cannot be executed at all, so "not declared" is not "none".
pub fn plan_has_irreversible_points(plan: &Plan) -> bool {
    plan.irreversible_points
        .as_ref()
        .is_some_and(|points| !points.is_empty())
}

/// Whether the execute control must open the modal before it may submit: an
/// action that can cut the management session, or any plan that declares
/// irreversible points, which the gateway refuses to apply unconfirmed.
pub fn needs_confirmation(plan: &Plan, action: Action) -> bool {
    action.needs_modal_confirm() || plan_has_irreversible_points(plan)
}

/// The `confirm_irreversible` an apply may carry. A plan with irreversible
/// points may only be submitted with `true`, and `true` exists only because a
/// human acknowledged the confirmation; everything else is `false`.
pub fn confirm_irreversible(plan: &Plan, acknowledged: bool) -> bool {
    acknowledged && plan_has_irreversible_points(plan)
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    pub irreversible: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct IrreversiblePoint {
    pub step_id: String,
    pub description: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PlanImpact {
    pub scope: String,
    #[serde(default)]
    pub affected: Option<Vec<String>>,
    pub management_loss_risk: String,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct SelfLock {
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
    #[serde(default)]
    pub preconditions: Option<Vec<String>>,
}

/// A plan is a proposal with no side effect. Every slot the design marks ⛔ is
/// `Option`: a plan that omits one cannot be executed, it is not "assumed safe".
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Plan {
    pub schema_version: u32,
    pub captured_at: String,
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

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn two_digits(bytes: &[u8], at: usize) -> Option<u32> {
    let digits = bytes.get(at..at + 2)?;
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(u32::from(digits[0] - b'0') * 10 + u32::from(digits[1] - b'0'))
}

/// Seconds since the Unix epoch for an RFC3339 instant, or `None` when the
/// value cannot be read. Plan expiry must be decidable without a browser clock
/// helper so the host tests can prove it.
pub fn parse_rfc3339_seconds(value: &str) -> Option<i64> {
    let bytes = value.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't')
    {
        return None;
    }
    let year: i64 = value
        .get(0..4)?
        .parse()
        .ok()
        .filter(|_| bytes[0..4].iter().all(u8::is_ascii_digit))?;
    let month = two_digits(bytes, 5)?;
    let day = two_digits(bytes, 8)?;
    let hour = two_digits(bytes, 11)?;
    let minute = two_digits(bytes, 14)?;
    let second = two_digits(bytes, 17)?;
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let longest = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap => 29,
        _ => 28,
    };
    if day < 1 || day > longest {
        return None;
    }
    let mut rest = &bytes[19..];
    if rest.first() == Some(&b'.') {
        let fraction = rest
            .iter()
            .skip(1)
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if fraction == 0 {
            return None;
        }
        rest = &rest[1 + fraction..];
    }
    let offset = match rest {
        [b'Z'] | [b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let hours = two_digits(&[*h1, *h2], 0)? as i64;
            let minutes = two_digits(&[*m1, *m2], 0)? as i64;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let magnitude = hours * 3600 + minutes * 60;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    let seconds = days_from_civil(year, month, day) * 86_400
        + i64::from(hour) * 3600
        + i64::from(minute) * 60
        + i64::from(second)
        - offset;
    Some(seconds)
}

/// Minimal JSON string literal: identifiers reach the command from the gateway
/// or from syntax-checked form input, and must never break out of the quoting.
fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control.is_control() => out.push_str(&format!("\\u{:04x}", control as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn address_json(address: &Ipv4Address) -> String {
    format!(
        "{{\"address\":{},\"prefixlen\":{}}}",
        json_string(&address.address),
        address.prefixlen
    )
}

/// The request body of a plan call, used by the documented local command.
pub fn change_json(change: &ChangeRequest) -> String {
    let mut fields = vec![format!("\"action\":{}", json_string(&change.action))];
    if let Some(up) = change.admin_up {
        fields.push(format!("\"admin_up\":{up}"));
    }
    if let Some(address) = &change.ipv4 {
        fields.push(format!("\"ipv4\":{}", address_json(address)));
    }
    if let Some(target) = &change.replace_target {
        fields.push(format!("\"replace_target\":{}", address_json(target)));
    }
    format!("{{{}}}", fields.join(","))
}

/// The documented local path for a plan. The gateway exposes no CLI subcommand
/// for interface configuration in v0.2.0, so the management API call is the
/// executable alternative; the UI must label it as its own, not the backend's.
pub fn documented_plan_command(
    interface_id: &str,
    expected_revision: &str,
    change: &ChangeRequest,
) -> String {
    let body = format!(
        "{{\"interface_id\":{},\"expected_revision\":{},\"change\":{}}}",
        json_string(interface_id),
        json_string(expected_revision),
        change_json(change)
    );
    format!(
        "curl -sS -X POST \"$LOIMI_ORIGIN/api/v1/network/interfaces/{interface_id}/plan\" \
         -H \"Authorization: Bearer $LOIMI_TOKEN\" -H 'Content-Type: application/json' -d '{body}'"
    )
}

fn management_blocker(config: &ConfigView, plan: &Plan) -> Option<Blocker> {
    let alternative = || {
        let interface = plan
            .interface_id
            .clone()
            .unwrap_or_else(|| config.interface_id.clone());
        let revision = plan
            .expected_revision
            .clone()
            .or_else(|| config.config_revision.clone())
            .unwrap_or_else(|| "<config_revision>".into());
        match &plan.change {
            Some(change) => documented_plan_command(&interface, &revision, change),
            None => documented_plan_command(&interface, &revision, &ChangeRequest::default()),
        }
    };
    let loss = |reason: &str| {
        let mut blocker = blocker("management_loss", reason);
        blocker.alternative = Some(alternative());
        blocker
    };
    match config
        .management_binding
        .as_ref()
        .and_then(|binding| binding.carries_management)
    {
        None => {
            return Some(blocker(
                "management_unknown",
                "无法判断该接口是否承载管理会话；按 fail-closed 禁用执行",
            ));
        }
        Some(true) => return Some(loss("该接口承载当前管理会话；在此界面内无法安全改回")),
        Some(false) => {}
    }
    match plan
        .impact
        .as_ref()
        .map(|impact| impact.management_loss_risk.as_str())
    {
        Some("none") => {}
        Some("management_loss") => return Some(loss("计划判定会中断管理会话")),
        // `unknown` and any value outside the frozen vocabulary are not "safe".
        _ => {
            return Some(blocker(
                "management_unknown",
                "计划未判定管理连通风险：无法判断该接口是否承载管理会话；按 fail-closed 禁用执行",
            ));
        }
    }
    if plan
        .self_lock
        .as_ref()
        .is_some_and(|self_lock| self_lock.blocked)
    {
        return Some(loss("计划判定该动作会自锁"));
    }
    None
}

/// Every reason the execute button must stay disabled, in the order the UI
/// shows them. An empty list is the only state that permits submission.
pub fn execute_blockers(
    config: &ConfigView,
    plan: Option<&Plan>,
    intent: &ChangeRequest,
    now_seconds: i64,
) -> Vec<Blocker> {
    let Some(plan) = plan else {
        return vec![blocker("plan_missing", "尚未生成计划；无计划不得执行")];
    };
    let mut incomplete = Vec::new();
    if plan.plan_id.as_deref().is_none_or(str::is_empty)
        || plan.plan_hash.as_deref().is_none_or(str::is_empty)
    {
        incomplete.push(blocker("plan_incomplete", "计划缺少身份，无法绑定执行"));
    }
    if plan.steps.as_ref().is_none_or(Vec::is_empty) {
        incomplete.push(blocker("plan_incomplete", "计划未列出步骤"));
    }
    if plan.irreversible_points.is_none() {
        incomplete.push(blocker("plan_incomplete", "计划未声明不可逆点"));
    }
    if plan.impact.is_none() {
        incomplete.push(blocker("plan_incomplete", "计划未给出影响范围"));
    }
    if plan.self_lock.is_none() {
        incomplete.push(blocker("plan_incomplete", "计划未给出自锁评估"));
    }
    if !incomplete.is_empty() {
        return incomplete;
    }
    let mut blockers = Vec::new();
    if plan.change.as_ref() != Some(intent) {
        blockers.push(blocker("plan_stale", "表单已变更，需重新生成计划"));
    }
    if let Some(expires) = plan
        .validity
        .as_ref()
        .and_then(|validity| validity.expires_at.as_deref())
    {
        match parse_rfc3339_seconds(expires) {
            Some(expires) if now_seconds > expires => {
                blockers.push(blocker("plan_expired", "计划已过期，请重新生成计划"));
            }
            Some(_) => {}
            None => blockers.push(blocker(
                "plan_expired",
                "计划有效期无法判读；按已过期处理，请重新生成计划",
            )),
        }
    }
    if plan.expected_revision.as_deref() != config.config_revision.as_deref() {
        blockers.push(blocker(
            "revision_changed",
            "依据 revision 已变化，请重新读取并重新生成计划",
        ));
    }
    if let Some(blocker) = management_blocker(config, plan) {
        blockers.push(blocker);
    }
    blockers
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Effect {
    pub status: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub evidence: Vec<String>,
}

/// Three independent facts. A missing column stays missing: the UI may never
/// build a verdict out of the two that did arrive.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct EffectVector {
    #[serde(default)]
    pub persisted: Option<Effect>,
    #[serde(default)]
    pub applied: Option<Effect>,
    #[serde(default)]
    pub actual: Option<Effect>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Revisions {
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub expected: Option<String>,
    #[serde(default)]
    pub persisted: Option<String>,
    #[serde(default)]
    pub applied: Option<String>,
    #[serde(default)]
    pub observed: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ErrorInfo {
    pub stage: String,
    pub kind: String,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub irreversible_passed: bool,
    #[serde(default)]
    pub error: Option<ErrorInfo>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Compensation {
    pub attempted: bool,
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub residual: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Recovery {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub known_effects: Option<Vec<String>>,
    #[serde(default)]
    pub owner_recovery_items: Option<Vec<String>>,
    #[serde(default)]
    pub allowed_actions: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Retention {
    #[serde(default)]
    pub policy: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct OperationRecord {
    #[serde(default)]
    pub queryable: Option<bool>,
    #[serde(default)]
    pub persists_across_restart: Option<bool>,
    #[serde(default)]
    pub retention: Option<Retention>,
    #[serde(default)]
    pub expired: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Target {
    pub kind: String,
    pub id: String,
}

/// An operation is a first-class ledger record. Identity, revisions, phase,
/// effects, recovery and record coverage are all `Option` because the design
/// forbids filling any of them with a default.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Operation {
    pub schema_version: u32,
    pub captured_at: String,
    pub source_revision: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub installation_id: Option<String>,
    #[serde(default)]
    pub operation_owner: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub target: Option<Target>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub input_digest: Option<String>,
    #[serde(default)]
    pub change: Option<ChangeRequest>,
    #[serde(default)]
    pub revisions: Option<Revisions>,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub effects: Option<EffectVector>,
    #[serde(default)]
    pub steps: Option<Vec<OperationStep>>,
    #[serde(default)]
    pub irreversible_points: Option<Vec<IrreversiblePoint>>,
    #[serde(default)]
    pub warnings: Option<Vec<String>>,
    #[serde(default)]
    pub error: Option<ErrorInfo>,
    #[serde(default)]
    pub compensation: Option<Compensation>,
    #[serde(default)]
    pub recovery: Option<Recovery>,
    #[serde(default)]
    pub record: Option<OperationRecord>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub cli_equivalent: Option<String>,
}

impl Contract for Operation {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

/// A wire value as the UI may show it: the raw value, a label, a shape class and
/// whether the value belongs to the frozen vocabulary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Presented {
    pub raw: Option<String>,
    pub label: String,
    pub class: &'static str,
    pub known: bool,
}

fn present(
    value: Option<&str>,
    table: &[(&str, &'static str, &'static str)],
    missing: &'static str,
) -> Presented {
    match value {
        Some(raw) => match table.iter().find(|(wire, _, _)| *wire == raw) {
            Some((_, label, class)) => Presented {
                raw: Some(raw.to_owned()),
                label: (*label).to_owned(),
                class,
                known: true,
            },
            None => Presented {
                raw: Some(raw.to_owned()),
                label: "未知".to_owned(),
                class: "foreign",
                known: false,
            },
        },
        None => Presented {
            raw: None,
            label: missing.to_owned(),
            class: "missing",
            known: false,
        },
    }
}

/// Phase is an L2 process dimension. None of these labels is an L1 verdict word.
const PHASES: [(&str, &str, &str); 9] = [
    ("planned", "计划已生成，尚未提交执行", "progress"),
    ("accepted", "已受理，尚未落盘", "progress"),
    ("persisted", "已落盘，尚未写内核", "progress"),
    ("applying", "正在写内核", "progress"),
    ("applied", "owner 已确认（applied）", "confirmed"),
    ("failed", "失败", "failed"),
    ("unknown", "未知（需查证）", "unknown"),
    ("needs_recovery", "部分效果已发生，需要人决定", "recovery"),
    ("rejected", "未受理", "rejected"),
];

pub fn present_phase(phase: Option<&str>) -> Presented {
    present(phase, &PHASES, "阶段未提供")
}

/// Only the phases that describe an unfinished process are polled. A phase the
/// client cannot read is never polled: an endless "in progress" is a defect.
pub fn is_terminal(phase: Option<&str>) -> bool {
    !matches!(
        phase,
        Some("planned" | "accepted" | "persisted" | "applying")
    )
}

const EFFECT_STATUSES: [(&str, &str, &str); 6] = [
    ("not_started", "未开始", "not-started"),
    ("running", "进行中", "running"),
    ("completed", "已完成", "completed"),
    ("failed", "失败", "failed"),
    ("unknown", "未知（需查证）", "unknown"),
    ("not_applicable", "不适用", "not-applicable"),
];

pub fn present_effect_status(status: Option<&str>) -> Presented {
    present(status, &EFFECT_STATUSES, "未提供")
}

const STEP_STATUSES: [(&str, &str, &str); 5] = [
    ("not_started", "未开始", "not-started"),
    ("running", "进行中", "running"),
    ("completed", "已完成", "completed"),
    ("failed", "失败", "failed"),
    // The backend marks a step `unknown` when the kernel acknowledgement never
    // arrived: the step may or may not have taken effect. It is a value of the
    // vocabulary, so it is presented by its own name and shape, never as a
    // foreign value.
    ("unknown", "未知（需查证）", "unknown"),
];

pub fn present_step_status(status: Option<&str>) -> Presented {
    present(status, &STEP_STATUSES, "未提供")
}

/// The only condition under which the UI may say an apply took effect.
pub fn owner_confirmed_applied(operation: &Operation) -> bool {
    operation
        .effects
        .as_ref()
        .and_then(|effects| effects.applied.as_ref())
        .is_some_and(|effect| effect.status == "completed")
}

const RECOVERY_ACTIONS: [(&str, &str); 3] = [
    ("replan", "重新计划"),
    ("handoff", "交回"),
    ("manual_takeover_record", "人工接管并记录"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryAction {
    pub wire: String,
    pub label: &'static str,
    pub enabled: bool,
    /// Exactly one action is the main action of a needs_recovery record, and it
    /// is always one this client can actually perform.
    pub primary: bool,
    pub reason: Option<String>,
}

/// Recovery exits are the backend's to name. `retry` and any value outside the
/// vocabulary are shown by name and disabled: the UI never guesses a semantics.
/// The main action is the first action that has an interface entry, never merely
/// the first known one: offering an action the UI cannot perform as the main
/// action would send the operator to a button that does nothing.
pub fn recovery_actions(recovery: Option<&Recovery>) -> Vec<RecoveryAction> {
    let Some(allowed) = recovery.and_then(|recovery| recovery.allowed_actions.as_ref()) else {
        return Vec::new();
    };
    let mut primary_taken = false;
    allowed
        .iter()
        .map(
            |wire| match RECOVERY_ACTIONS.iter().find(|(known, _)| known == wire) {
                Some((_, label)) => {
                    let primary = !primary_taken && recovery_action_implementable(wire);
                    primary_taken |= primary;
                    RecoveryAction {
                        wire: wire.clone(),
                        label,
                        enabled: true,
                        primary,
                        reason: None,
                    }
                }
                None if wire == "retry" => RecoveryAction {
                    wire: wire.clone(),
                    label: "重试",
                    enabled: false,
                    primary: false,
                    reason: Some("后端给出 retry；重试不是 v0.2.0 的出路，已禁用".to_owned()),
                },
                None => RecoveryAction {
                    wire: wire.clone(),
                    label: "未知恢复行动",
                    enabled: false,
                    primary: false,
                    reason: Some(format!("后端词表外的恢复行动 {wire}，语义未知，已禁用")),
                },
            },
        )
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordView {
    pub queryable: String,
    pub persists_across_restart: String,
    pub policy: String,
    pub expires_at: String,
    pub expired: String,
}

fn yes_no(value: Option<bool>) -> String {
    match value {
        Some(true) => "是",
        Some(false) => "否",
        None => "未提供",
    }
    .to_owned()
}

/// Query coverage and retention exactly as declared: an absent field is named,
/// never read as "not executed".
pub fn record_view(record: Option<&OperationRecord>) -> RecordView {
    RecordView {
        queryable: yes_no(record.and_then(|record| record.queryable)),
        persists_across_restart: yes_no(record.and_then(|record| record.persists_across_restart)),
        policy: record
            .and_then(|record| record.retention.as_ref())
            .and_then(|retention| retention.policy.clone())
            .unwrap_or_else(|| "未提供".to_owned()),
        expires_at: record
            .and_then(|record| record.retention.as_ref())
            .and_then(|retention| retention.expires_at.clone())
            .unwrap_or_else(|| "未提供".to_owned()),
        expired: yes_no(record.and_then(|record| record.expired)),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliView {
    pub command: String,
    pub source: &'static str,
}

pub fn cli_for_operation(operation: &Operation) -> CliView {
    match operation
        .cli_equivalent
        .as_deref()
        .filter(|command| !command.trim().is_empty())
    {
        Some(command) => CliView {
            command: command.to_owned(),
            source: "后端声明",
        },
        None => CliView {
            command: format!(
                "curl -sS -H \"Authorization: Bearer $LOIMI_TOKEN\" \"$LOIMI_ORIGIN/api/v1/operations/{}\"",
                operation.id.as_deref().unwrap_or("<op_id>")
            ),
            source: "由界面给出，非后端声明",
        },
    }
}

/// What the operator has typed so far. The form is never a source of truth for
/// anything but the intent; every other value comes from the gateway.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteForm {
    pub action: Option<Action>,
    pub address: String,
    pub prefix: String,
    pub replace_target: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldError {
    /// The id of the control the error summary links to.
    pub field: &'static str,
    pub message: String,
}

/// Syntax only: four decimal segments of 0–255. No prefix is inferred, no
/// address is rewritten to its network address, no CIDR is split into fields.
pub fn validate_ipv4_syntax(value: &str) -> Result<(), String> {
    if value.contains('/') {
        return Err("地址字段只填 IPv4 地址，不含 /前缀；前缀长度请填在单独字段".to_owned());
    }
    let segments: Vec<&str> = value.split('.').collect();
    let valid = segments.len() == 4
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment.len() <= 3
                && segment.bytes().all(|byte| byte.is_ascii_digit())
                && (segment.len() == 1 || !segment.starts_with('0'))
                && segment.parse::<u16>().is_ok_and(|number| number <= 255)
        });
    if valid {
        Ok(())
    } else {
        Err("IPv4 地址需为四段 0–255 的十进制数，不含空格或其他字符".to_owned())
    }
}

/// Syntax only: a non-negative integer. The accepted range belongs to the
/// gateway, so an out-of-range integer is sent and its named rejection shown.
pub fn validate_prefix_syntax(value: &str) -> Result<u32, String> {
    let integer =
        value.len() <= 9 && !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit());
    integer
        .then(|| value.parse().ok())
        .flatten()
        .ok_or_else(|| "前缀长度需为整数；取值范围由网关判定".to_owned())
}

/// The form's initial admin target: `desired` only. `actual` and `link_state`
/// describe what the kernel shows, not what the operator asked for.
pub fn initial_admin_action(config: &ConfigView) -> Option<Action> {
    match config
        .desired
        .as_ref()
        .and_then(|desired| desired.admin_state.as_deref())
    {
        Some("up") => Some(Action::AdminUp),
        Some("down") => Some(Action::AdminDown),
        _ => None,
    }
}

fn check_form(form: &WriteForm, config: &ConfigView) -> (Vec<FieldError>, Option<ChangeRequest>) {
    let mut errors = Vec::new();
    let mut change = ChangeRequest::default();
    let address = form.address.trim();
    let prefix = form.prefix.trim();
    match form.action {
        None => errors.push(FieldError {
            field: "write-action",
            message: "尚未选择动作".to_owned(),
        }),
        Some(action @ (Action::AdminUp | Action::AdminDown)) => {
            change.action = action.wire().to_owned();
            change.admin_up = Some(action == Action::AdminUp);
        }
        Some(action @ (Action::Ipv4Add | Action::Ipv4Replace)) => {
            change.action = action.wire().to_owned();
            match validate_ipv4_syntax(address) {
                Ok(()) => {}
                Err(message) => errors.push(FieldError {
                    field: "write-address",
                    message,
                }),
            }
            match validate_prefix_syntax(prefix) {
                Ok(prefixlen) => {
                    if errors.is_empty() {
                        change.ipv4 = Some(Ipv4Address {
                            address: address.to_owned(),
                            prefixlen,
                        });
                    }
                }
                Err(message) => errors.push(FieldError {
                    field: "write-prefix",
                    message,
                }),
            }
            if action == Action::Ipv4Replace {
                let target = form.replace_target.trim();
                let parsed = target
                    .split_once('/')
                    .and_then(|(address, prefix)| {
                        Some((address, validate_prefix_syntax(prefix).ok()?))
                    })
                    .filter(|(address, _)| validate_ipv4_syntax(address).is_ok());
                match parsed {
                    None => errors.push(FieldError {
                        field: "write-replace-target",
                        message: "尚未选择被替换的地址".to_owned(),
                    }),
                    Some((address, prefixlen)) => {
                        let canonical = format!("{address}/{prefixlen}");
                        match replace_target_reason(config, &canonical) {
                            None => {
                                change.replace_target = Some(Ipv4Address {
                                    address: address.to_owned(),
                                    prefixlen,
                                })
                            }
                            Some(reason) => errors.push(FieldError {
                                field: "write-replace-target",
                                message: reason,
                            }),
                        }
                    }
                }
            }
        }
    }
    let change = if errors.is_empty() {
        Some(change)
    } else {
        None
    };
    (errors, change)
}

/// Every field that must be corrected, for the error summary and the inline errors.
#[allow(dead_code)]
pub fn form_errors(form: &WriteForm, config: &ConfigView) -> Vec<FieldError> {
    check_form(form, config).0
}

/// The intent sent to the gateway, or the errors that prevent it. The typed
/// strings are carried as typed (minus surrounding whitespace).
pub fn build_change(
    form: &WriteForm,
    config: &ConfigView,
) -> Result<ChangeRequest, Vec<FieldError>> {
    let (errors, change) = check_form(form, config);
    match change {
        Some(change) => Ok(change),
        None => Err(errors),
    }
}

/// The execute button names the consequence, never "OK / submit / save".
pub fn execute_label(form: &WriteForm, interface_name: &str) -> String {
    let address = form.address.trim();
    let prefix = form.prefix.trim();
    let to = match (address.is_empty(), prefix.is_empty()) {
        (true, _) => String::new(),
        (false, true) => format!(" {address}"),
        (false, false) => format!(" {address}/{prefix}"),
    };
    match form.action {
        None => "执行（尚未选择动作）".to_owned(),
        Some(Action::AdminUp) => format!("启用接口 {interface_name}"),
        Some(Action::AdminDown) => format!("停用接口 {interface_name}"),
        Some(Action::Ipv4Add) => format!("为 {interface_name} 添加地址{to}"),
        Some(Action::Ipv4Replace) => {
            let target = form.replace_target.trim();
            let from = if target.is_empty() {
                "所选地址"
            } else {
                target
            };
            format!("把 {interface_name} 的 {from} 替换为{to}")
        }
    }
}

/// A named refusal, shown as the gateway named it. The UI never rewrites it
/// into "input error" or "failed".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub status: u16,
    pub stage: String,
    pub kind: Option<String>,
    pub message: String,
}

/// What a failed write call means for the operator. There is no `Retry`:
/// the only exits are re-read and re-plan, or re-query by idempotency key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// The credential was refused; the session ends and the gate returns.
    Denied,
    /// Someone else moved the configuration forward (409).
    Conflict,
    /// The key is already bound to a different intent (409).
    IdempotencyConflict,
    /// 400: the request was refused before anything happened; input is kept.
    InvalidInput(Rejection),
    /// 410: the plan can no longer be applied; a new plan is required.
    Expired(Rejection),
    /// Any other named refusal, including 403 from the kernel and 404.
    Rejected(Rejection),
    /// Timeout, unreachable gateway, 5xx or an unreadable success body: the
    /// write may or may not have been accepted.
    Unknown,
}

fn rejection(failure: &ApiFailure, status: u16) -> Rejection {
    match &failure.envelope {
        Some(envelope) => Rejection {
            status,
            stage: envelope.stage.clone(),
            kind: envelope.kind.clone(),
            message: envelope.error.clone(),
        },
        None => Rejection {
            status,
            stage: "未提供".to_owned(),
            kind: None,
            message: "网关未返回具名原因".to_owned(),
        },
    }
}

pub fn classify_write_failure(failure: &ApiFailure) -> ApplyOutcome {
    let stage = failure
        .envelope
        .as_ref()
        .map(|envelope| envelope.stage.as_str());
    let kind = failure
        .envelope
        .as_ref()
        .and_then(|envelope| envelope.kind.as_deref());
    match failure.status {
        None => ApplyOutcome::Unknown,
        Some(401) => ApplyOutcome::Denied,
        Some(403) if stage == Some("authentication") => ApplyOutcome::Denied,
        // A 2xx whose body cannot be read is not a failure: the write may have
        // been accepted, so it is an unknown outcome to be re-queried by key.
        Some(status) if (200..300).contains(&status) || status >= 500 => ApplyOutcome::Unknown,
        Some(409) if kind == Some("idempotency_conflict") => ApplyOutcome::IdempotencyConflict,
        // Every other 409 on this path is a revision conflict; a nameless one is
        // not turned into a retry.
        Some(409) => ApplyOutcome::Conflict,
        Some(410) => ApplyOutcome::Expired(rejection(failure, 410)),
        Some(400) => ApplyOutcome::InvalidInput(rejection(failure, 400)),
        Some(status) => ApplyOutcome::Rejected(rejection(failure, status)),
    }
}

/// Which submit outcome the write form is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitState {
    Idle,
    Accepted,
    Rejected,
    Expired,
    IdempotencyConflict,
    /// Timeout, unreachable, 5xx or an unreadable success: may or may not be accepted.
    Unknown,
    /// The re-query by key found nothing, which does not prove nothing happened.
    KeyNotFound,
}

/// Whether the write form may plan or submit again. After an unknown outcome —
/// including a key re-query that found no record — nothing may be planned or
/// submitted: a new plan mints a new idempotency key, and a second key would
/// create a second intent for an outcome this client cannot account for. The
/// only exit is a re-query by the original key.
pub fn writes_locked(state: SubmitState) -> bool {
    matches!(state, SubmitState::Unknown | SubmitState::KeyNotFound)
}

/// True only when the gateway has no route for the idempotency-key re-query, in
/// which case a submit whose outcome is unknown cannot be resolved safely.
pub fn key_requery_unavailable(failure: &ApiFailure) -> bool {
    let stage = failure
        .envelope
        .as_ref()
        .map(|envelope| envelope.stage.as_str());
    matches!(failure.status, Some(404 | 405)) && matches!(stage, Some("http_route" | "http_method"))
}

pub fn describe_face(label: &str, face: Option<&InterfaceStateView>) -> String {
    let Some(view) = face else {
        return format!("{label}：未提供");
    };
    let admin = view
        .admin_state
        .clone()
        .unwrap_or_else(|| "未提供".to_owned());
    let addresses = match &view.addresses {
        None => "地址未提供".to_owned(),
        Some(list) if list.is_empty() => "无地址".to_owned(),
        Some(list) => list
            .iter()
            .map(AddressView::canonical)
            .collect::<Vec<_>>()
            .join("、"),
    };
    format!("{label}：admin_state={admin}；地址 {addresses}")
}

/// Both sides of a revision conflict, each labelled with where it came from.
/// `submitted` is what this client sent; the current side is the gateway's own
/// `details` when present, otherwise the config re-read after the conflict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictView {
    pub expected_revision: String,
    pub current_revision: String,
    pub current_source: &'static str,
    pub summary: Vec<String>,
}

pub fn conflict_view(
    submitted: &str,
    details: Option<&ErrorDetails>,
    fresh: Option<&ConfigView>,
) -> ConflictView {
    let from_details = details.and_then(|details| details.current.as_ref());
    let current = from_details.or(fresh);
    let current_revision = details
        .and_then(|details| details.current_revision.clone())
        .filter(|revision| !revision.is_empty())
        .or_else(|| current.and_then(|view| view.config_revision.clone()))
        .unwrap_or_else(|| "未提供".to_owned());
    let current_source = if details.is_some_and(|details| details.current_revision.is_some())
        || from_details.is_some()
    {
        "冲突响应"
    } else if fresh.is_some() {
        "冲突后重新读取"
    } else {
        "未提供"
    };
    let summary = match current {
        Some(view) => vec![
            describe_face("desired", view.desired.as_ref()),
            describe_face("actual", view.actual.as_ref()),
        ],
        None => vec!["当前配置摘要未提供".to_owned()],
    };
    ConflictView {
        expected_revision: submitted.to_owned(),
        current_revision,
        current_source,
        summary,
    }
}

/// The revision this screen works from, once a conflict has proved it is no
/// longer the gateway's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BasisMark {
    /// What the screen was working from; `None` when the gateway never gave one.
    pub basis_revision: Option<String>,
    pub current_revision: String,
    pub current_source: &'static str,
}

/// Whether the basis revision shown on screen is expired. A revision conflict is
/// the gateway refusing a submit made at this basis, so the basis is expired as
/// soon as a conflict is on screen — whatever the conflict reports. Comparing
/// the two revisions would let a conflict that names the same revision, or none
/// at all, leave a refused basis looking current. `None` means no conflict is on
/// screen and the basis stands.
pub fn basis_mark(basis: Option<&str>, conflict: Option<&ConflictView>) -> Option<BasisMark> {
    let conflict = conflict?;
    Some(BasisMark {
        basis_revision: basis.map(str::to_owned),
        current_revision: conflict.current_revision.clone(),
        current_source: conflict.current_source,
    })
}

/// Below 1024 CSS px the app is a read-only band: the config panel renders no
/// form at all, only the named reason and the local alternative (R-29).
pub fn write_entry_enabled(viewport_width: u32) -> bool {
    viewport_width >= 1024
}

/// Whether sessionStorage can hold the unresolved-key lock right now.
///
/// The failures are different, and each must stay separate: `Unavailable` is a
/// missing store (the browser refused it, or the document has none), `Unwritable`
/// is a store that rejects every write — a blocked mutation, an opaque origin —
/// and `Partial` is a store that still takes small values but has no room left
/// for a value the length of a real idempotency key. `Partial` is the reason the
/// health probe writes a key-shaped value: a store with 8 bytes left answers a
/// short probe happily and then refuses the lock that an unknown submit needs.
/// `LockUnpersisted` is not a property of the store but of this page: it holds a
/// lock it could not write, so a refresh would release it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageHealth {
    Ready,
    Unavailable,
    Partial,
    Unwritable,
    LockUnpersisted,
}

impl StorageHealth {
    /// A key that cannot be persisted cannot restore the unknown-outcome lock
    /// after a refresh, so every write entry must be disabled: an unlocked form
    /// would let a fresh page mint a second idempotency key for the submit this
    /// one already made.
    pub fn write_entries_disabled(self) -> bool {
        !matches!(self, StorageHealth::Ready)
    }

    /// True only when this page is already locked by a lock it could not write.
    /// Only that state has a single exit (write the lock); every other refused
    /// state has none and must not pretend to offer one.
    pub fn unpersisted_lock(self) -> bool {
        matches!(self, StorageHealth::LockUnpersisted)
    }

    /// Why reloading this page is unsafe, when it is. A refused store is a
    /// reproducible condition: the reload meets the same store and the same named
    /// read-only state. A lock that lives only in memory is not — the reload
    /// drops it, and the page would come back Ready and unlocked while the submit
    /// it guards is still unaccounted for. That case names the hazard instead of
    /// promising a reload that would silently release the lock.
    pub fn refresh_hazard(self) -> Option<&'static str> {
        match self {
            StorageHealth::LockUnpersisted => Some(
                "本页的锁定只存在于内存中：刷新会丢弃该锁并使写入口重新可用，而那次提交仍未确认",
            ),
            _ => None,
        }
    }

    /// The named reason the user is shown. It is never a generic "error": it
    /// names what failed and what still works.
    pub fn reason(self) -> Option<&'static str> {
        match self {
            StorageHealth::Ready => None,
            StorageHealth::Unavailable => Some(
                "浏览器未提供 sessionStorage：无法持久化未确认提交的幂等 key，刷新后无法继续锁定写入口，因此写入口保持禁用",
            ),
            StorageHealth::Partial => Some(
                "sessionStorage 剩余配额不足一个幂等 key 的长度：写入未确认提交的幂等 key 会失败，刷新后无法继续锁定写入口，因此写入口保持禁用",
            ),
            StorageHealth::Unwritable => Some(
                "sessionStorage 不可写（写入被拒绝或浏览器策略禁止）：无法持久化未确认提交的幂等 key，刷新后无法继续锁定写入口，因此写入口保持禁用",
            ),
            StorageHealth::LockUnpersisted => Some(
                "引擎无法保存本次未确认提交的幂等 key：该锁只存在于本页内存中，刷新即失效，因此写入口保持锁定",
            ),
        }
    }

    /// The blocker code, so the read-only surface names one cause per state
    /// instead of one merged "storage error".
    pub fn blocker_code(self) -> &'static str {
        match self {
            StorageHealth::Ready => "storage_ready",
            StorageHealth::Unavailable => "storage_unavailable",
            StorageHealth::Partial => "storage_partial",
            StorageHealth::Unwritable => "storage_unwritable",
            StorageHealth::LockUnpersisted => "storage_lock_unpersisted",
        }
    }
}

/// The throwaway slot the storage probe writes. It never holds a real value.
///
/// Its name is exactly as long as the slot it stands next to — `loimi.unresolved_key`,
/// 20 characters — and that is not decoration. A `sessionStorage` entry costs its
/// name and its value, so a probe written into a shorter slot asks for less than
/// the write it is standing in for: a store with only the difference left answers
/// `Ready` and then refuses the lock that an unaccounted submit needs. Equal-length
/// names leave the value as the only difference between the two writes, so `Ready`
/// is an answer about the lock, not about a cheaper slot. The value it holds is a
/// canary — a key-shaped constant that no submit ever minted — so a leftover from a
/// crashed page cannot be read back as a lock or a re-query target.
pub const STORAGE_PROBE_SLOT: &str = "loimi.storage-canary";

/// The unresolved-key slot. Only this slot is ever restored as a lock.
pub const UNRESOLVED_KEY_SLOT: &str = "loimi.unresolved_key";

/// The value the storage probe writes. It has exactly the length and shape of a
/// minted idempotency key (`format_idempotency_key`), so the probe asks the store
/// the same question the lock will ask: can you take this value? A shorter
/// placeholder would answer a different question and report a store with a few
/// free bytes as Ready. The value is a fixed constant, and it is written to its own
/// slot, so a value a crashed page left behind never restores as a real key: only
/// `UNRESOLVED_KEY_SLOT` is read back, and the probe never writes it.
pub fn storage_probe_value() -> String {
    format_idempotency_key(1, 0)
}

/// The blocker the read-only surface renders when storage is unhealthy. It is a
/// `Blocker`, so it flows through the same reason + local-alternative rendering
/// the other refusals use, and the CLI path is offered next to it.
pub fn storage_blocker(health: StorageHealth) -> Option<Blocker> {
    health
        .reason()
        .map(|reason| blocker(health.blocker_code(), reason))
}

/// One candidate in a modal's focus order, as the DOM actually reports it. A
/// disabled control cannot take focus, so including it in the ring would send
/// `Tab` at a boundary to an element that silently ignores `.focus()` and leave
/// the keystroke unhandled on the document body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusCandidate {
    pub id: String,
    pub enabled: bool,
    pub visible: bool,
}

impl FocusCandidate {
    pub fn focusable(&self) -> bool {
        self.enabled && self.visible && !self.id.is_empty()
    }
}

/// The ring a modal trap may move through, in DOM order.
pub fn focus_ring(candidates: &[FocusCandidate]) -> Vec<String> {
    candidates
        .iter()
        .filter(|candidate| candidate.focusable())
        .map(|candidate| candidate.id.clone())
        .collect()
}

/// Where `Tab` (or `Shift+Tab`) goes inside a modal. `None` means the browser's
/// own order already keeps focus in the ring, so the key is left alone — but only
/// while focus is genuinely on a ring member. Focus anywhere else (the dialog
/// container, body, or a control that just became disabled) is wrapped back into
/// the ring instead of escaping to the page behind the modal.
pub fn trap_target<'a>(ring: &'a [String], active: Option<&str>, shift: bool) -> Option<&'a str> {
    let last = ring.len().checked_sub(1)?;
    let first = ring[0].as_str();
    match (
        shift,
        active.and_then(|active| ring.iter().position(|id| id == active)),
    ) {
        (true, Some(0)) | (true, None) => Some(ring[last].as_str()),
        (true, Some(_)) => None,
        (false, Some(at)) if at == last => Some(first),
        (false, Some(_)) => None,
        (false, None) => Some(first),
    }
}

/// The tab a horizontal tablist moves to. Both directions wrap, so a tablist is
/// symmetric: every tab answers all four arrow keys instead of only the one
/// pointing at its neighbour.
pub fn tablist_target(index: usize, len: usize, key: &str) -> Option<usize> {
    if len == 0 || index >= len {
        return None;
    }
    match key {
        "ArrowRight" | "ArrowDown" => Some((index + 1) % len),
        "ArrowLeft" | "ArrowUp" => Some((index + len - 1) % len),
        "Home" => Some(0),
        "End" => Some(len - 1),
        _ => None,
    }
}

/// The single tab stop of a tablist: exactly the selected tab is reachable by
/// `Tab`, every other tab is reached with the arrow keys.
pub fn tab_stop(index: usize, selected: usize) -> &'static str {
    if index == selected { "0" } else { "-1" }
}

pub const POLL_INTERVAL_MS: u32 = 2_000;
/// Bounded waiting: after this many polls a non-terminal operation stops being
/// polled and the operator is told the last successful observation time.
pub const POLL_MAX_ATTEMPTS: u32 = 30;

/// The attempt count after one poll tick. A hidden page is paused, not failed:
/// it spends no attempt, so the ceiling counts only reads that were really made
/// and a background tab never exhausts the budget of a visible one.
pub fn poll_attempts_after_tick(attempts: u32, hidden: bool) -> u32 {
    if hidden {
        attempts
    } else {
        attempts.saturating_add(1)
    }
}

/// The element that receives focus when a submit starts. The execute control is
/// disabled while the submit is in flight, so focus moves to the status region
/// that reports what happened instead of being dropped on a disabled button.
pub const STATUS_REGION_ID: &str = "write-status";

/// One key per intent. The gateway binds a key to a plan digest, so a replay
/// with the same key returns the original operation instead of applying twice.
pub fn format_idempotency_key(entropy: u64, stamp_ms: u64) -> String {
    format!("idem-{entropy:016x}{stamp_ms:012x}")
}

/// Whether a value read back from sessionStorage may be restored as the
/// unresolved idempotency key. Only the shape this client mints is accepted: a
/// tampered, truncated or foreign value must never become a re-query target, nor
/// a key that locks every write surface until it is resolved.
pub fn is_restorable_idempotency_key(value: &str) -> bool {
    const PREFIX: &str = "idem-";
    value.len() > PREFIX.len()
        && value.len() <= 128
        && value.starts_with(PREFIX)
        && value[PREFIX.len()..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
}

pub fn cli_for_config(config: &ConfigView, change: &ChangeRequest) -> CliView {
    CliView {
        command: documented_plan_command(
            &config.interface_id,
            config
                .config_revision
                .as_deref()
                .unwrap_or("<config_revision>"),
            change,
        ),
        source: "由界面给出，非后端声明",
    }
}

/// Percent-encoding for the unreserved set only, so an identifier can never
/// escape its path segment or query value.
pub fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
mod http {
    use super::*;
    use crate::api::{ApiFailure, json};
    use gloo_net::http::Request;

    fn bearer(token: &str) -> String {
        format!("Bearer {token}")
    }

    /// `GET /api/v1/network/interfaces/{id}/config`
    pub async fn interface_config(
        token: &str,
        interface_id: &str,
    ) -> Result<ConfigView, ApiFailure> {
        json(
            Request::get(&format!(
                "/api/v1/network/interfaces/{}/config",
                encode_component(interface_id)
            ))
            .header("Authorization", &bearer(token))
            .build()
            .expect("config request"),
        )
        .await
    }

    /// `POST /api/v1/network/interfaces/{id}/plan` — no side effect by contract.
    pub async fn plan_interface(
        token: &str,
        interface_id: &str,
        request: &PlanRequest<'_>,
    ) -> Result<Plan, ApiFailure> {
        json(
            Request::post(&format!(
                "/api/v1/network/interfaces/{}/plan",
                encode_component(interface_id)
            ))
            .header("Authorization", &bearer(token))
            .json(request)
            .expect("plan request"),
        )
        .await
    }

    /// `POST /api/v1/network/interfaces/{id}/apply` — the only phase transition.
    pub async fn apply_interface(
        token: &str,
        interface_id: &str,
        request: &ApplyRequest<'_>,
    ) -> Result<Operation, ApiFailure> {
        json(
            Request::post(&format!(
                "/api/v1/network/interfaces/{}/apply",
                encode_component(interface_id)
            ))
            .header("Authorization", &bearer(token))
            .json(request)
            .expect("apply request"),
        )
        .await
    }

    /// `GET /api/v1/operations/{id}`
    pub async fn operation(token: &str, id: &str) -> Result<Operation, ApiFailure> {
        json(
            Request::get(&format!("/api/v1/operations/{}", encode_component(id)))
                .header("Authorization", &bearer(token))
                .build()
                .expect("operation request"),
        )
        .await
    }

    /// `GET /api/v1/operations?idempotency_key=…` — the only way out of an
    /// unknown submit outcome; it is a read and never re-applies.
    pub async fn operation_by_key(token: &str, key: &str) -> Result<Operation, ApiFailure> {
        json(
            Request::get(&format!(
                "/api/v1/operations?idempotency_key={}",
                encode_component(key)
            ))
            .header("Authorization", &bearer(token))
            .build()
            .expect("operation by key request"),
        )
        .await
    }
}

#[cfg(target_arch = "wasm32")]
pub use http::{apply_interface, interface_config, operation, operation_by_key, plan_interface};

#[cfg(target_arch = "wasm32")]
pub fn now_seconds() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

/// One key per intent: a fresh key is minted whenever a new plan is generated,
/// and the same key is reused for every submit attempt of that plan.
#[cfg(target_arch = "wasm32")]
pub fn new_idempotency_key() -> String {
    use std::cell::Cell;
    thread_local! { static COUNTER: Cell<u32> = const { Cell::new(0) }; }
    let counter = COUNTER.with(|counter| {
        counter.set(counter.get().wrapping_add(1));
        counter.get()
    });
    let random = (js_sys::Math::random() * 9_007_199_254_740_992.0) as u64;
    format_idempotency_key(
        random ^ (u64::from(counter) << 48),
        js_sys::Date::now() as u64,
    )
}

/// The actual request, echoed from the operation record (never from the form).
pub fn describe_change(change: &ChangeRequest) -> String {
    let mut parts = vec![format!("action={}", change.action)];
    if let Some(up) = change.admin_up {
        parts.push(format!("admin_up={up}"));
    }
    if let Some(address) = &change.ipv4 {
        parts.push(format!("ipv4={}", address.canonical()));
    }
    if let Some(target) = &change.replace_target {
        parts.push(format!("replace_target={}", target.canonical()));
    }
    parts.join("；")
}

/// The five revisions side by side. A slot the owner has not confirmed is a
/// dash: it is never borrowed from a neighbouring value.
pub fn revisions_view(revisions: Option<&Revisions>) -> [(&'static str, String); 5] {
    let slot = |label: &'static str, value: Option<&String>| {
        (label, value.cloned().unwrap_or_else(|| "—".to_owned()))
    };
    match revisions {
        None => [
            ("base", "—".to_owned()),
            ("expected", "—".to_owned()),
            ("persisted", "—".to_owned()),
            ("applied", "—".to_owned()),
            ("observed", "—".to_owned()),
        ],
        Some(revisions) => [
            slot("base", revisions.base.as_ref()),
            slot("expected", revisions.expected.as_ref()),
            slot("persisted", revisions.persisted.as_ref()),
            slot("applied", revisions.applied.as_ref()),
            slot("observed", revisions.observed.as_ref()),
        ],
    }
}

/// Whether an irreversible point was passed, read from the step the backend
/// names. `None` means the record does not say; it is not "not passed".
pub fn irreversible_passed(steps: Option<&Vec<OperationStep>>, step_id: &str) -> Option<bool> {
    steps?
        .iter()
        .find(|step| step.id == step_id)
        .map(|step| step.irreversible_passed)
}

/// v0.2.0 can return to the config panel to re-plan. Handing off and recording
/// a manual takeover have no interface entry; they must not be drawn as if they did.
pub fn recovery_action_implementable(wire: &str) -> bool {
    wire == "replan"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ErrorEnvelope, require_schema};

    const CONFIG: &str = r#"{
        "schema_version": 1, "captured_at": "2026-12-09T04:38:44Z", "source_revision": "loimi-0.2.0",
        "interface_id": "if-lan0", "name": "lan0", "config_revision": "net-7",
        "revision_scope": "network-desired",
        "desired": {"admin_state": "down", "addresses": [{"family": "inet", "address": "10.14.0.1", "prefixlen": 24, "scope": "universe", "origin": "显式", "owner": "network"}]},
        "effective": {"admin_state": "down", "addresses": [{"family": "inet", "address": "10.14.0.1", "prefixlen": 24, "scope": "universe", "origin": "显式", "owner": "network"}]},
        "applied": null, "applied_unavailable_reason": "no owner-confirmed apply for this interface",
        "actual": {"admin_state": "up", "addresses": [
            {"family": "inet", "address": "10.14.0.1", "prefixlen": 24, "scope": "universe", "origin": "observed", "owner": null},
            {"family": "inet", "address": "10.14.0.2", "prefixlen": 24, "scope": "universe", "origin": "observed", "owner": null},
            {"family": "inet6", "address": "2001:db8::1", "prefixlen": 64, "scope": "universe", "origin": "observed", "owner": null}]},
        "writable": {"admin_state": true, "ipv4_add": true, "ipv4_replace": true,
                     "unsupported_reason": "IPv6 write and address deletion are not exposed in v0.2.0"},
        "management_binding": {"carries_management": null, "evidence": "management_listen_address_not_observed_on_interface"},
        "last_operation": {"id": "op-1", "phase": "applied", "observed_at": "2026-12-09T04:00:00Z"},
        "active_operation": null,
        "client_requirements": {"min_build": "0.1.0"}
    }"#;

    fn config() -> ConfigView {
        serde_json::from_str(CONFIG).expect("contract-shaped config fixture")
    }

    #[test]
    fn config_fixture_keeps_unconfirmed_applied_and_unknown_management_binding() {
        let value = config();
        assert_eq!(require_schema(&value), Ok(()));
        assert_eq!(value.config_revision.as_deref(), Some("net-7"));
        // `applied` is unconfirmed: it must stay absent, never be filled from `actual`.
        assert_eq!(value.applied, None);
        assert_eq!(
            value.applied_unavailable_reason.as_deref(),
            Some("no owner-confirmed apply for this interface")
        );
        assert_eq!(
            value.actual.as_ref().unwrap().admin_state.as_deref(),
            Some("up")
        );
        // Unknown is not "safe": a null binding is preserved as null.
        assert_eq!(
            value
                .management_binding
                .as_ref()
                .unwrap()
                .carries_management,
            None
        );
        assert_eq!(value.active_operation, None);
        assert_eq!(value.last_operation.as_ref().unwrap().phase, "applied");
    }

    #[test]
    fn config_fixture_distinguishes_empty_addresses_from_missing_ones() {
        let value: ConfigView = serde_json::from_str(
            r#"{"schema_version":1,"captured_at":"2026-12-09T04:38:44Z","source_revision":"loimi-0.2.0",
                "interface_id":"if-lan0","name":"lan0","config_revision":"net-7",
                "desired":{"admin_state":"unknown","addresses":[]},
                "effective":{"admin_state":"unknown"},
                "actual":{"admin_state":"up","addresses":[]}}"#,
        )
        .unwrap();
        assert_eq!(
            value
                .desired
                .as_ref()
                .unwrap()
                .addresses
                .as_ref()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(value.effective.as_ref().unwrap().addresses, None);
        assert_eq!(value.writable, None);
        assert_eq!(value.client_requirements, None);
    }

    #[test]
    fn only_explicitly_owned_ipv4_addresses_can_be_replaced() {
        let value = config();
        let targets = replaceable_targets(&value);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].address, "10.14.0.1");
        // The observed IPv4 address and every IPv6 address stay out of the picker.
        assert!(replace_target_reason(&value, "10.14.0.1/24").is_none());
        assert_eq!(
            replace_target_reason(&value, "2001:db8::1/64").as_deref(),
            Some("不是 IPv4 地址，v0.2.0 只写 IPv4")
        );
        // Observed only, with an attribution outside the L3 vocabulary: never selectable.
        assert_eq!(
            replace_target_reason(&value, "10.14.0.2/24").as_deref(),
            Some("来源为后端词表外值 observed，不能判断是否由 Loimi 管理")
        );
        // Declared by Loimi but absent from the kernel: it cannot be the replaced address.
        let mut drifted = config();
        drifted
            .actual
            .as_mut()
            .unwrap()
            .addresses
            .as_mut()
            .unwrap()
            .retain(|item| item.address != "10.14.0.1");
        assert_eq!(
            replace_target_reason(&drifted, "10.14.0.1/24").as_deref(),
            Some("desired 中声明但内核未观察到，不能作为被替换地址")
        );
        assert_eq!(replaceable_targets(&drifted), Vec::new());
    }

    #[test]
    fn a_fully_declared_config_blocks_nothing_before_a_plan_exists() {
        assert_eq!(config_blockers(&config(), "0.1.0"), Vec::new());
    }

    #[test]
    fn missing_revision_writability_or_minimum_build_blocks_every_action() {
        let mut value = config();
        value.config_revision = None;
        assert_eq!(config_blockers(&value, "0.1.0")[0].code, "no_revision");
        let mut value = config();
        value.writable = None;
        assert_eq!(config_blockers(&value, "0.1.0")[0].code, "not_writable");
        let mut value = config();
        value.client_requirements = None;
        assert_eq!(config_blockers(&value, "0.1.0")[0].code, "min_build");
        // A newer gateway than this build refuses writes; an unreadable minimum too.
        assert_eq!(config_blockers(&config(), "0.0.9")[0].code, "min_build");
        let mut value = config();
        value.client_requirements = Some(ClientRequirements {
            min_build: String::new(),
        });
        assert_eq!(config_blockers(&value, "0.1.0")[0].code, "min_build");
    }

    #[test]
    fn an_undeclared_action_is_blocked_with_the_backend_reason() {
        let mut value = config();
        value.writable = Some(Writable {
            admin_state: false,
            ipv4_add: false,
            ipv4_replace: false,
            unsupported_reason: "read-only fixture".into(),
        });
        let blockers = action_blockers(&value, Action::AdminDown);
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].code, "not_writable");
        assert_eq!(blockers[0].reason, "read-only fixture");
        assert_eq!(
            action_blockers(&value, Action::Ipv4Add)[0].code,
            "not_writable"
        );
    }

    const PLAN: &str = r#"{
        "schema_version": 1, "captured_at": "2026-12-09T04:38:44Z", "source_revision": "loimi-0.2.0",
        "plan_id": "plan-abc", "plan_hash": "abc", "interface_id": "if-lan0", "expected_revision": "net-7",
        "change": {"action": "admin_down", "admin_up": false},
        "steps": [
            {"id": "persist-desired", "title": "持久化 desired", "irreversible": false},
            {"id": "set-admin", "title": "设置管理状态", "irreversible": true},
            {"id": "readback", "title": "读回内核状态", "irreversible": false}],
        "irreversible_points": [{"step_id": "set-admin", "description": "停用接口会中断该接口上的现有通信"}],
        "impact": {"scope": "single-interface", "affected": ["if-lan0"], "management_loss_risk": "none",
                   "evidence": "management_listen_is_loopback"},
        "self_lock": {"blocked": false, "reason": "management_listen_is_loopback", "alternative_path": null},
        "expected_revisions": ["net-7"],
        "validity": {"expires_at": "2026-12-09T04:43:44Z", "preconditions": ["revision 精确匹配", "接口 name 与 ifindex 仍一致"]},
        "compensation": "失败时尝试恢复旧管理状态与地址，并再次 readback",
        "warnings": ["补偿只尝试恢复观察到的旧状态，不承诺自动回滚"]
    }"#;

    fn plan() -> Plan {
        serde_json::from_str(PLAN).expect("contract-shaped plan fixture")
    }

    /// The fixture with one slot removed or replaced, so a test states which slot
    /// it changes instead of depending on the fixture's whitespace.
    fn plan_edited(edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) -> Plan {
        let mut value: serde_json::Value = serde_json::from_str(PLAN).expect("plan fixture");
        edit(value.as_object_mut().expect("plan fixture object"));
        serde_json::from_value(value).expect("plan fixture with edited slots")
    }

    /// A config the backend positively cleared of any management session.
    fn cleared_config() -> ConfigView {
        let mut value = config();
        value.management_binding = Some(ManagementBinding {
            carries_management: Some(false),
            evidence: "management_listen_is_loopback".into(),
        });
        value
    }

    fn admin_down() -> ChangeRequest {
        ChangeRequest {
            action: "admin_down".into(),
            admin_up: Some(false),
            ipv4: None,
            replace_target: None,
        }
    }

    /// 2026-12-09T04:40:00Z, inside the fixture plan's validity window.
    const NOW: i64 = 1_796_791_200;

    #[test]
    fn plan_fixture_keeps_every_review_slot() {
        let value = plan();
        assert_eq!(require_schema(&value), Ok(()));
        assert_eq!(value.plan_id.as_deref(), Some("plan-abc"));
        assert_eq!(value.change, Some(admin_down()));
        let steps = value.steps.as_ref().unwrap();
        assert_eq!(
            steps
                .iter()
                .map(|step| step.id.as_str())
                .collect::<Vec<_>>(),
            ["persist-desired", "set-admin", "readback"]
        );
        assert!(steps[1].irreversible && !steps[0].irreversible);
        assert_eq!(
            value.irreversible_points.as_ref().unwrap()[0].step_id,
            "set-admin"
        );
        assert_eq!(value.impact.as_ref().unwrap().management_loss_risk, "none");
        assert!(!value.self_lock.as_ref().unwrap().blocked);
        assert_eq!(
            value
                .validity
                .as_ref()
                .unwrap()
                .preconditions
                .as_ref()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(value.warnings.as_ref().unwrap().len(), 1);
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&value), &admin_down(), NOW),
            Vec::new()
        );
    }

    #[test]
    fn a_plan_missing_identity_steps_irreversible_points_impact_or_self_lock_cannot_be_executed() {
        for (slot, expected) in [
            ("plan_id", "计划缺少身份"),
            ("steps", "计划未列出步骤"),
            ("irreversible_points", "计划未声明不可逆点"),
            ("impact", "计划未给出影响范围"),
            ("self_lock", "计划未给出自锁评估"),
        ] {
            let value = plan_edited(|object| {
                object.remove(slot);
            });
            let blockers = execute_blockers(&cleared_config(), Some(&value), &admin_down(), NOW);
            assert_eq!(
                blockers.first().map(|blocker| blocker.code),
                Some("plan_incomplete"),
                "{slot}"
            );
            assert!(
                blockers[0].reason.contains(expected),
                "{slot}: {}",
                blockers[0].reason
            );
        }
        // An empty step list is as unusable as a missing one: there is nothing to review.
        let value = plan_edited(|object| {
            object.insert("steps".into(), serde_json::json!([]));
        });
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&value), &admin_down(), NOW)[0].code,
            "plan_incomplete"
        );
    }

    #[test]
    fn an_empty_irreversible_point_list_is_a_declaration_not_a_gap() {
        let value = plan_edited(|object| {
            object.insert("irreversible_points".into(), serde_json::json!([]));
        });
        assert_eq!(value.irreversible_points.as_ref().unwrap().len(), 0);
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&value), &admin_down(), NOW),
            Vec::new()
        );
    }

    #[test]
    fn unknown_management_risk_and_self_lock_block_execution_before_submission() {
        let unknown_risk =
            plan_edited(|object| object["impact"]["management_loss_risk"] = "unknown".into());
        let blockers = execute_blockers(&cleared_config(), Some(&unknown_risk), &admin_down(), NOW);
        assert_eq!(blockers[0].code, "management_unknown");
        assert!(
            blockers[0].reason.contains("无法判断"),
            "{}",
            blockers[0].reason
        );

        // A binding the gateway could not decide is not "safe".
        let blockers = execute_blockers(&config(), Some(&plan()), &admin_down(), NOW);
        assert_eq!(blockers[0].code, "management_unknown");

        // A value outside the frozen vocabulary is not "none" either.
        let foreign_risk =
            plan_edited(|object| object["impact"]["management_loss_risk"] = "low".into());
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&foreign_risk), &admin_down(), NOW)[0].code,
            "management_unknown"
        );

        let loss = plan_edited(|object| {
            object["impact"]["management_loss_risk"] = "management_loss".into()
        });
        let blockers = execute_blockers(&cleared_config(), Some(&loss), &admin_down(), NOW);
        assert_eq!(blockers[0].code, "management_loss");
        assert!(
            blockers[0]
                .alternative
                .as_deref()
                .is_some_and(|path| !path.trim().is_empty())
        );

        let blocked = plan_edited(|object| object["self_lock"]["blocked"] = true.into());
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&blocked), &admin_down(), NOW)[0].code,
            "management_loss"
        );

        let mut carrying = cleared_config();
        carrying.management_binding = Some(ManagementBinding {
            carries_management: Some(true),
            evidence: "observed".into(),
        });
        assert_eq!(
            execute_blockers(&carrying, Some(&plan()), &admin_down(), NOW)[0].code,
            "management_loss"
        );
    }

    #[test]
    fn an_expired_plan_a_stale_form_or_a_moved_revision_cannot_be_executed() {
        let expired = parse_rfc3339_seconds("2026-12-09T04:43:45Z").unwrap();
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&plan()), &admin_down(), expired)[0].code,
            "plan_expired"
        );
        let edge = parse_rfc3339_seconds("2026-12-09T04:43:44Z").unwrap();
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&plan()), &admin_down(), edge),
            Vec::new()
        );

        let other = ChangeRequest {
            action: "admin_up".into(),
            admin_up: Some(true),
            ipv4: None,
            replace_target: None,
        };
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&plan()), &other, NOW)[0].code,
            "plan_stale"
        );

        let mut moved = cleared_config();
        moved.config_revision = Some("net-8".into());
        assert_eq!(
            execute_blockers(&moved, Some(&plan()), &admin_down(), NOW)[0].code,
            "revision_changed"
        );

        assert_eq!(
            execute_blockers(&cleared_config(), None, &admin_down(), NOW)[0].code,
            "plan_missing"
        );
    }

    #[test]
    fn rfc3339_expiry_is_read_in_utc_including_offsets() {
        assert_eq!(parse_rfc3339_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_seconds("2026-12-09T04:38:44Z"),
            Some(1_796_791_124)
        );
        assert_eq!(
            parse_rfc3339_seconds("2026-12-09T13:38:44+09:00"),
            Some(1_796_791_124)
        );
        assert_eq!(
            parse_rfc3339_seconds("2026-12-09T04:38:44.250Z"),
            Some(1_796_791_124)
        );
        for unreadable in [
            "",
            "2026-12-09",
            "2026-13-09T04:38:44Z",
            "2026-12-09T04:38:44",
            "not-a-time",
        ] {
            assert_eq!(parse_rfc3339_seconds(unreadable), None, "{unreadable}");
        }
    }

    #[test]
    fn a_plan_whose_expiry_cannot_be_read_is_treated_as_expired() {
        let value = plan_edited(|object| object["validity"]["expires_at"] = "soon".into());
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&value), &admin_down(), NOW)[0].code,
            "plan_expired"
        );
    }
    const OPERATION: &str = r#"{
        "schema_version": 1, "captured_at": "2026-12-09T04:38:44Z", "source_revision": "loimi-0.2.0",
        "id": "op-4c19", "installation_id": "loimi-local", "operation_owner": "network",
        "request_id": "req-op-4c19", "idempotency_key": "idem-7f3c",
        "target": {"kind": "interface", "id": "if-lan0"}, "action": "admin_down", "input_digest": "abc",
        "change": {"action": "admin_down", "admin_up": false},
        "revisions": {"base": "net-7", "expected": "net-7", "persisted": "net-8", "applied": "net-8", "observed": "net-8"},
        "phase": "applied",
        "effects": {
            "persisted": {"status": "completed", "reason": "desired and operation atomically persisted", "evidence": ["loimi-state.toml"]},
            "applied": {"status": "completed", "reason": "kernel writes acknowledged", "evidence": ["netlink-ack"]},
            "actual": {"status": "completed", "reason": "readback matches desired", "evidence": ["ifindex:3"]}},
        "steps": [
            {"id": "persist-desired", "title": "持久化 desired", "status": "completed",
             "started_at": "2026-12-09T04:38:44Z", "finished_at": "2026-12-09T04:38:44Z",
             "irreversible": false, "irreversible_passed": false, "error": null},
            {"id": "set-admin", "title": "设置管理状态", "status": "completed",
             "started_at": "2026-12-09T04:38:44Z", "finished_at": "2026-12-09T04:38:44Z",
             "irreversible": true, "irreversible_passed": true, "error": null},
            {"id": "readback", "title": "读回内核状态", "status": "completed",
             "started_at": "2026-12-09T04:38:44Z", "finished_at": "2026-12-09T04:38:44Z",
             "irreversible": false, "irreversible_passed": false, "error": null}],
        "irreversible_points": [{"step_id": "set-admin", "description": "停用接口会中断该接口上的现有通信"}],
        "warnings": ["补偿只尝试恢复观察到的旧状态，不承诺自动回滚"],
        "error": null,
        "compensation": {"attempted": false, "result": "not_attempted", "residual": []},
        "recovery": {"state": "none", "known_effects": [], "owner_recovery_items": [], "allowed_actions": []},
        "record": {"queryable": true, "persists_across_restart": true,
                   "retention": {"policy": "durable-until-explicit-maintenance", "expires_at": null}, "expired": false},
        "created_at": "2026-12-09T04:38:44Z", "updated_at": "2026-12-09T04:38:44Z",
        "cli_equivalent": "loimi interface operation --id op-4c19"
    }"#;

    fn operation() -> Operation {
        serde_json::from_str(OPERATION).expect("contract-shaped operation fixture")
    }

    fn operation_edited(
        edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>),
    ) -> Operation {
        let mut value: serde_json::Value =
            serde_json::from_str(OPERATION).expect("operation fixture");
        edit(value.as_object_mut().expect("operation fixture object"));
        serde_json::from_value(value).expect("operation fixture with edited slots")
    }

    #[test]
    fn operation_fixture_keeps_identity_effects_revisions_and_record() {
        let value = operation();
        assert_eq!(require_schema(&value), Ok(()));
        assert_eq!(value.id.as_deref(), Some("op-4c19"));
        assert_eq!(value.installation_id.as_deref(), Some("loimi-local"));
        assert_eq!(value.operation_owner.as_deref(), Some("network"));
        assert_eq!(value.request_id.as_deref(), Some("req-op-4c19"));
        assert_eq!(value.idempotency_key.as_deref(), Some("idem-7f3c"));
        assert_eq!(value.target.as_ref().unwrap().id, "if-lan0");
        assert_eq!(value.change, Some(admin_down()));
        let revisions = value.revisions.as_ref().unwrap();
        assert_eq!(revisions.base.as_deref(), Some("net-7"));
        assert_eq!(revisions.persisted.as_deref(), Some("net-8"));
        assert_eq!(revisions.applied.as_deref(), Some("net-8"));
        assert_eq!(revisions.observed.as_deref(), Some("net-8"));
        let effects = value.effects.as_ref().unwrap();
        assert_eq!(effects.applied.as_ref().unwrap().status, "completed");
        assert_eq!(effects.actual.as_ref().unwrap().evidence, ["ifindex:3"]);
        assert!(value.steps.as_ref().unwrap()[1].irreversible_passed);
        assert_eq!(value.record.as_ref().unwrap().queryable, Some(true));
        assert_eq!(
            value
                .record
                .as_ref()
                .unwrap()
                .retention
                .as_ref()
                .unwrap()
                .expires_at,
            None
        );
    }

    #[test]
    fn phase_presentation_separates_progress_confirmation_failure_unknown_and_recovery() {
        // L2 phases describe a process; none of them may be dressed as an L1 verdict.
        for phase in [
            "planned",
            "accepted",
            "persisted",
            "applying",
            "applied",
            "failed",
            "unknown",
            "needs_recovery",
            "rejected",
        ] {
            let presented = present_phase(Some(phase));
            assert!(presented.known, "{phase}");
            assert!(!presented.label.is_empty(), "{phase}");
            assert!(
                !crate::api::valid_l1(&presented.label),
                "{phase} must not become an L1 word: {}",
                presented.label
            );
        }
        // The four phases that describe an unfinished process are the only ones polled.
        for phase in ["planned", "accepted", "persisted", "applying"] {
            assert!(!is_terminal(Some(phase)), "{phase} is still running");
        }
        for phase in ["applied", "failed", "unknown", "needs_recovery", "rejected"] {
            assert!(is_terminal(Some(phase)), "{phase}");
        }
        // The five phases that describe an unfinished process are the only ones polled.
        assert_eq!(present_phase(Some("applying")).class, "progress");
        assert_eq!(present_phase(Some("applied")).class, "confirmed");
        assert_eq!(present_phase(Some("failed")).class, "failed");
        assert_eq!(present_phase(Some("needs_recovery")).class, "recovery");
        assert_eq!(present_phase(Some("rejected")).class, "rejected");
        // Each terminal state reads differently: never one "success" boolean.
        let labels: Vec<String> = ["applied", "failed", "unknown", "needs_recovery", "rejected"]
            .into_iter()
            .map(|phase| present_phase(Some(phase)).label)
            .collect();
        for (index, label) in labels.iter().enumerate() {
            assert!(
                !labels[index + 1..].contains(label),
                "duplicate label {label}"
            );
        }
    }

    #[test]
    fn a_phase_outside_the_vocabulary_or_a_missing_phase_is_named_and_never_polled() {
        let foreign = present_phase(Some("rolling_back"));
        assert!(!foreign.known);
        assert_eq!(foreign.label, "未知");
        assert_eq!(foreign.raw.as_deref(), Some("rolling_back"));
        assert!(is_terminal(Some("rolling_back")));

        let missing = present_phase(None);
        assert!(!missing.known);
        assert_eq!(missing.class, "missing");
        assert!(is_terminal(None));
    }

    #[test]
    fn effect_statuses_stay_a_vector_and_never_collapse_into_success() {
        for status in [
            "not_started",
            "running",
            "completed",
            "failed",
            "unknown",
            "not_applicable",
        ] {
            let presented = present_effect_status(Some(status));
            assert!(presented.known, "{status}");
            assert_eq!(presented.raw.as_deref(), Some(status));
        }
        assert!(!present_effect_status(Some("rolled_back")).known);
        assert_eq!(present_effect_status(Some("rolled_back")).label, "未知");
        assert_eq!(present_effect_status(None).class, "missing");
        // Every status has its own shape class: `unknown` is not "unchanged" and
        // `not_applicable` is not an empty cell.
        let classes: Vec<&str> = [
            "not_started",
            "running",
            "completed",
            "failed",
            "unknown",
            "not_applicable",
        ]
        .into_iter()
        .map(|status| present_effect_status(Some(status)).class)
        .collect();
        let mut unique = classes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), classes.len());

        // Persisted and observed facts never prove the owner confirmed the apply.
        let unconfirmed = operation_edited(|object| {
            object["effects"]["applied"]["status"] = "not_started".into()
        });
        assert!(!owner_confirmed_applied(&unconfirmed));
        assert!(owner_confirmed_applied(&operation()));
        assert!(!owner_confirmed_applied(&operation_edited(|object| {
            object.remove("effects");
        })));
    }

    #[test]
    fn step_statuses_are_presented_without_inventing_a_step_that_was_not_reported() {
        for status in ["not_started", "running", "completed", "failed", "unknown"] {
            assert!(present_step_status(Some(status)).known, "{status}");
        }
        assert!(!present_step_status(Some("skipped")).known);
        assert_eq!(present_step_status(None).class, "missing");
    }

    #[test]
    fn an_unknown_step_status_is_named_and_never_rendered_as_a_foreign_value() {
        // The backend reports a step whose kernel acknowledgement never arrived
        // as `unknown`. It belongs to the vocabulary, so it keeps its own label
        // and shape instead of falling into the generic foreign bucket.
        let unknown = present_step_status(Some("unknown"));
        assert!(unknown.known);
        assert_eq!(unknown.class, "unknown");
        assert_eq!(unknown.raw.as_deref(), Some("unknown"));
        assert_eq!(unknown.label, "未知（需查证）");
        // A value the backend never declared is still shown by name, not guessed.
        let foreign = present_step_status(Some("skipped"));
        assert!(!foreign.known);
        assert_eq!(foreign.class, "foreign");
        assert_eq!(foreign.raw.as_deref(), Some("skipped"));
    }

    #[test]
    fn recovery_actions_come_from_the_backend_and_never_include_retry() {
        assert!(recovery_actions(None).is_empty());
        assert!(recovery_actions(operation().recovery.as_ref()).is_empty());

        let needs = operation_edited(|object| {
            object["phase"] = "needs_recovery".into();
            object["recovery"] = serde_json::json!({
                "state": "needs_recovery",
                "known_effects": ["persisted desired remains newer than actual"],
                "owner_recovery_items": ["persisted desired remains newer than actual"],
                "allowed_actions": ["replan", "manual_takeover_record"]});
        });
        let actions = recovery_actions(needs.recovery.as_ref());
        assert_eq!(actions.len(), 2);
        assert!(actions[0].primary && actions[0].enabled);
        assert_eq!(actions[0].wire, "replan");
        assert!(!actions[1].primary && actions[1].enabled);

        // A retry is never an exit, and a value outside the vocabulary is disabled by name.
        let foreign = operation_edited(|object| {
            object["recovery"] = serde_json::json!({
                "state": "needs_recovery", "known_effects": [], "owner_recovery_items": [],
                "allowed_actions": ["retry", "replay", "handoff"]});
        });
        let actions = recovery_actions(foreign.recovery.as_ref());
        assert_eq!(actions.len(), 3);
        assert!(!actions[0].enabled && !actions[1].enabled);
        assert!(
            actions[0]
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("retry"))
        );
        assert!(
            actions[1]
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("replay"))
        );
        assert!(actions[2].enabled && !actions[2].primary);

        // The main action is the first action this client can perform, not the
        // first one it recognises: an action without an interface entry must
        // never take the primary slot.
        let reversed = operation_edited(|object| {
            object["recovery"] = serde_json::json!({
                "state": "needs_recovery", "known_effects": [], "owner_recovery_items": [],
                "allowed_actions": ["manual_takeover_record", "handoff", "replan"]});
        });
        let actions = recovery_actions(reversed.recovery.as_ref());
        assert_eq!(actions.iter().filter(|action| action.primary).count(), 1);
        assert!(!actions[0].primary && !actions[1].primary);
        assert!(actions[2].primary && actions[2].wire == "replan");

        // No known action at all: nothing may be offered as the main action.
        let none_known = operation_edited(|object| {
            object["recovery"] = serde_json::json!({
                "state": "needs_recovery", "known_effects": [], "owner_recovery_items": [],
                "allowed_actions": ["retry"]});
        });
        assert!(
            recovery_actions(none_known.recovery.as_ref())
                .iter()
                .all(|action| !action.primary)
        );
    }

    #[test]
    fn record_coverage_and_retention_are_reported_as_given() {
        let value = operation();
        let record = record_view(value.record.as_ref());
        assert_eq!(record.queryable, "是");
        assert_eq!(record.persists_across_restart, "是");
        assert_eq!(record.expired, "否");
        assert_eq!(record.policy, "durable-until-explicit-maintenance");
        assert_eq!(record.expires_at, "未提供");

        let missing = record_view(None);
        assert_eq!(missing.queryable, "未提供");
        assert_eq!(missing.expired, "未提供");

        let expired = operation_edited(|object| {
            object["record"]["expired"] = true.into();
            object["record"]["retention"]["expires_at"] = "2026-12-10T04:38:44Z".into();
        });
        let record = record_view(expired.record.as_ref());
        assert_eq!(record.expired, "是");
        assert_eq!(record.expires_at, "2026-12-10T04:38:44Z");
    }

    #[test]
    fn cli_equivalent_prefers_the_backend_command_and_labels_its_own_fallback() {
        let value = operation();
        let cli = cli_for_operation(&value);
        assert_eq!(cli.command, "loimi interface operation --id op-4c19");
        assert_eq!(cli.source, "后端声明");

        let without = operation_edited(|object| {
            object.remove("cli_equivalent");
        });
        let cli = cli_for_operation(&without);
        assert_eq!(cli.source, "由界面给出，非后端声明");
        assert!(cli.command.contains("op-4c19"));
    }
    #[test]
    fn the_initial_admin_target_comes_from_desired_and_never_from_actual() {
        // desired says down, actual says up: the form starts from desired.
        assert_eq!(initial_admin_action(&config()), Some(Action::AdminDown));
        let mut unknown = config();
        unknown.desired = Some(InterfaceStateView {
            admin_state: Some("unknown".into()),
            addresses: Some(vec![]),
        });
        assert_eq!(initial_admin_action(&unknown), None);
        let mut missing = config();
        missing.desired = None;
        assert_eq!(initial_admin_action(&missing), None);
        // A face that did not provide the slot is not "up".
        let mut partial = config();
        partial.desired = Some(InterfaceStateView {
            admin_state: None,
            addresses: None,
        });
        assert_eq!(initial_admin_action(&partial), None);
    }

    #[test]
    fn a_change_carries_exactly_what_was_typed_without_inference() {
        let form = WriteForm {
            action: Some(Action::Ipv4Add),
            address: " 10.14.0.9 ".into(),
            prefix: "24".into(),
            replace_target: String::new(),
        };
        let change = build_change(&form, &config()).expect("valid add");
        assert_eq!(
            change,
            ChangeRequest {
                action: "ipv4_add".into(),
                admin_up: None,
                ipv4: Some(Ipv4Address {
                    address: "10.14.0.9".into(),
                    prefixlen: 24
                }),
                replace_target: None,
            }
        );

        let form = WriteForm {
            action: Some(Action::Ipv4Replace),
            address: "10.14.0.9".into(),
            prefix: "24".into(),
            replace_target: "10.14.0.1/24".into(),
        };
        let change = build_change(&form, &config()).expect("valid replace");
        assert_eq!(
            change.replace_target,
            Some(Ipv4Address {
                address: "10.14.0.1".into(),
                prefixlen: 24
            })
        );
        assert_eq!(change.ipv4.as_ref().unwrap().address, "10.14.0.9");

        let form = WriteForm {
            action: Some(Action::AdminDown),
            ..WriteForm::default()
        };
        assert_eq!(build_change(&form, &config()).unwrap(), admin_down());
        let form = WriteForm {
            action: Some(Action::AdminUp),
            ..WriteForm::default()
        };
        assert_eq!(build_change(&form, &config()).unwrap().admin_up, Some(true));
    }

    #[test]
    fn ipv4_syntax_is_checked_without_guessing_a_prefix_or_rewriting_an_address() {
        for good in ["10.14.0.9", "0.0.0.0", "255.255.255.255", "192.0.2.1"] {
            assert_eq!(validate_ipv4_syntax(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "10.14.0",
            "10.14.0.256",
            "10.14.0.01",
            "10.14.0.1.2",
            "10.14.0.-1",
            "ten.14.0.1",
            "10.14.0.1/24",
            "10.14.0.1 ",
            " 10.14.0.1",
        ] {
            assert!(
                validate_ipv4_syntax(bad).is_err(),
                "{bad:?} must be refused"
            );
        }
        // A typed CIDR is refused as typed: the client never splits it into fields.
        let error = validate_ipv4_syntax("10.14.0.1/24").unwrap_err();
        assert!(error.contains('/'), "{error}");
    }

    #[test]
    fn prefix_syntax_is_an_integer_check_and_the_range_stays_the_gateways_decision() {
        for good in ["0", "24", "32", "33", "300"] {
            assert_eq!(
                validate_prefix_syntax(good),
                Ok(good.parse().unwrap()),
                "{good}"
            );
        }
        for bad in ["", " ", "/24", "-1", "2.5", "24 ", "abc", "二十四"] {
            assert!(
                validate_prefix_syntax(bad).is_err(),
                "{bad:?} must be refused"
            );
        }
    }

    #[test]
    fn every_missing_or_invalid_field_is_named_for_the_error_summary() {
        let mut form = WriteForm {
            action: Some(Action::Ipv4Add),
            address: String::new(),
            prefix: String::new(),
            replace_target: String::new(),
        };
        let errors = form_errors(&form, &config());
        assert_eq!(
            errors.iter().map(|error| error.field).collect::<Vec<_>>(),
            ["write-address", "write-prefix"]
        );

        form.address = "10.14.0.1/24".into();
        form.prefix = "24x".into();
        let errors = form_errors(&form, &config());
        assert_eq!(
            errors.iter().map(|error| error.field).collect::<Vec<_>>(),
            ["write-address", "write-prefix"]
        );

        form.action = Some(Action::Ipv4Replace);
        form.address = "10.14.0.9".into();
        form.prefix = "24".into();
        // An address that is not a selectable replace target is an error, not a silent drop.
        form.replace_target = "10.14.0.2/24".into();
        let errors = form_errors(&form, &config());
        assert_eq!(
            errors.iter().map(|error| error.field).collect::<Vec<_>>(),
            ["write-replace-target"]
        );
        assert!(errors[0].message.contains("observed"));

        form.replace_target = String::new();
        assert_eq!(
            form_errors(&form, &config())[0].field,
            "write-replace-target"
        );

        let unselected = WriteForm::default();
        assert_eq!(form_errors(&unselected, &config())[0].field, "write-action");
        assert!(build_change(&unselected, &config()).is_err());
    }

    #[test]
    fn a_valid_form_has_no_errors_and_an_invalid_one_cannot_become_a_change() {
        let form = WriteForm {
            action: Some(Action::AdminUp),
            ..WriteForm::default()
        };
        assert!(form_errors(&form, &config()).is_empty());
        let form = WriteForm {
            action: Some(Action::Ipv4Add),
            address: "10.14.0".into(),
            prefix: "24".into(),
            replace_target: String::new(),
        };
        assert!(build_change(&form, &config()).is_err());
    }

    #[test]
    fn the_execute_label_names_the_consequence_and_is_never_a_generic_submit() {
        let up = WriteForm {
            action: Some(Action::AdminUp),
            ..WriteForm::default()
        };
        assert_eq!(execute_label(&up, "lan0"), "启用接口 lan0");
        let down = WriteForm {
            action: Some(Action::AdminDown),
            ..WriteForm::default()
        };
        assert_eq!(execute_label(&down, "lan0"), "停用接口 lan0");
        let add = WriteForm {
            action: Some(Action::Ipv4Add),
            address: "10.14.0.9".into(),
            prefix: "24".into(),
            replace_target: String::new(),
        };
        assert_eq!(execute_label(&add, "lan0"), "为 lan0 添加地址 10.14.0.9/24");
        let replace = WriteForm {
            action: Some(Action::Ipv4Replace),
            address: "10.14.0.9".into(),
            prefix: "24".into(),
            replace_target: "10.14.0.1/24".into(),
        };
        assert_eq!(
            execute_label(&replace, "lan0"),
            "把 lan0 的 10.14.0.1/24 替换为 10.14.0.9/24"
        );
        // Before anything is chosen there is no action to describe.
        assert_eq!(
            execute_label(&WriteForm::default(), "lan0"),
            "执行（尚未选择动作）"
        );
        for form in [&up, &down, &add, &replace] {
            for word in ["确定", "提交", "保存"] {
                assert!(!execute_label(form, "lan0").contains(word), "{word}");
            }
        }
    }
    fn failure(status: u16, stage: &str, kind: &str) -> ApiFailure {
        ApiFailure {
            status: Some(status),
            envelope: serde_json::from_str(&format!(
                r#"{{"schema_version":1,"status":"failed","stage":"{stage}","kind":"{kind}","error":"fixture"}}"#
            ))
            .ok()
            .map(Box::new),
            network: false,
        }
    }

    #[test]
    fn a_timeout_a_5xx_or_an_unreadable_success_is_an_unknown_outcome_not_a_failure() {
        for unknown in [
            ApiFailure {
                status: None,
                envelope: None,
                network: true,
            },
            failure(500, "network_state_write", "io"),
            failure(502, "network_link", "netlink"),
            ApiFailure {
                status: Some(200),
                envelope: None,
                network: false,
            },
        ] {
            assert_eq!(classify_write_failure(&unknown), ApplyOutcome::Unknown);
        }
    }

    #[test]
    fn only_a_rejected_credential_is_a_denial_and_a_named_kernel_refusal_is_a_rejection() {
        assert_eq!(
            classify_write_failure(&failure(401, "authentication", "unauthorized")),
            ApplyOutcome::Denied
        );
        assert_eq!(
            classify_write_failure(&failure(403, "authentication", "forbidden")),
            ApplyOutcome::Denied
        );
        // Losing a kernel write to permissions must not sign the operator out.
        assert_eq!(
            classify_write_failure(&failure(403, "network_link", "permission_denied")),
            ApplyOutcome::Rejected(Rejection {
                status: 403,
                stage: "network_link".into(),
                kind: Some("permission_denied".into()),
                message: "fixture".into(),
            })
        );
    }

    #[test]
    fn conflicts_and_expired_plans_are_told_apart_from_input_errors_and_missing_targets() {
        assert_eq!(
            classify_write_failure(&failure(409, "network_cas", "revision_conflict")),
            ApplyOutcome::Conflict
        );
        assert_eq!(
            classify_write_failure(&failure(409, "network_apply", "idempotency_conflict")),
            ApplyOutcome::IdempotencyConflict
        );
        // A 409 without a readable kind is still a conflict, never "retry".
        let nameless = ApiFailure {
            status: Some(409),
            envelope: None,
            network: false,
        };
        assert_eq!(classify_write_failure(&nameless), ApplyOutcome::Conflict);
        assert!(matches!(
            classify_write_failure(&failure(410, "network_plan", "plan_expired")),
            ApplyOutcome::Expired(_)
        ));
        assert!(matches!(
            classify_write_failure(&failure(410, "network_precondition", "precondition_failed")),
            ApplyOutcome::Expired(_)
        ));
        assert!(matches!(
            classify_write_failure(&failure(400, "request_json", "invalid_json")),
            ApplyOutcome::InvalidInput(_)
        ));
        assert!(matches!(
            classify_write_failure(&failure(400, "network_config", "invalid_input")),
            ApplyOutcome::InvalidInput(_)
        ));
        assert!(matches!(
            classify_write_failure(&failure(404, "network_observe", "interface_not_found")),
            ApplyOutcome::Rejected(_)
        ));
        assert!(matches!(
            classify_write_failure(&failure(404, "operation_lookup", "operation_not_found")),
            ApplyOutcome::Rejected(_)
        ));
        // A status without a readable envelope still names what is known.
        let bare = ApiFailure {
            status: Some(418),
            envelope: None,
            network: false,
        };
        assert_eq!(
            classify_write_failure(&bare),
            ApplyOutcome::Rejected(Rejection {
                status: 418,
                stage: "未提供".into(),
                kind: None,
                message: "网关未返回具名原因".into()
            })
        );
    }

    #[test]
    fn the_key_requery_is_unavailable_only_when_the_route_itself_is_missing() {
        assert!(key_requery_unavailable(&failure(
            404,
            "http_route",
            "http_route"
        )));
        assert!(key_requery_unavailable(&failure(
            405,
            "http_method",
            "method_not_allowed"
        )));
        assert!(!key_requery_unavailable(&failure(
            404,
            "operation_lookup",
            "operation_not_found"
        )));
        assert!(!key_requery_unavailable(&ApiFailure {
            status: None,
            envelope: None,
            network: true
        }));
    }

    #[test]
    fn a_conflict_shows_both_revisions_and_the_current_configuration_with_their_sources() {
        let with_details: ErrorEnvelope = serde_json::from_str(
            r#"{"schema_version":1,"status":"failed","stage":"network_cas","kind":"revision_conflict",
                "error":"expected net-7, current net-8",
                "details":{"expected_revision":"net-7","current_revision":"net-8","current":{"schema_version":1,
                    "captured_at":"2026-12-09T04:39:00Z","source_revision":"loimi-0.2.0","interface_id":"if-lan0","name":"lan0",
                    "config_revision":"net-8","desired":{"admin_state":"up","addresses":[]},
                    "actual":{"admin_state":"up","addresses":[]}}}}"#,
        )
        .unwrap();
        let view = conflict_view("net-7", with_details.details.as_ref(), None);
        assert_eq!(view.expected_revision, "net-7");
        assert_eq!(view.current_revision, "net-8");
        assert_eq!(view.current_source, "冲突响应");
        assert_eq!(
            view.summary,
            [
                "desired：admin_state=up；地址 无地址",
                "actual：admin_state=up；地址 无地址"
            ]
        );

        // Without structured details the freshly re-read config is the current side.
        let view = conflict_view("net-7", None, Some(&config()));
        assert_eq!(view.current_revision, "net-7");
        assert_eq!(view.current_source, "冲突后重新读取");
        assert!(view.summary[0].contains("admin_state=down"));

        let view = conflict_view("net-7", None, None);
        assert_eq!(view.current_revision, "未提供");
        assert_eq!(view.current_source, "未提供");
        assert_eq!(view.summary, ["当前配置摘要未提供"]);
    }
    #[test]
    fn the_degraded_read_only_band_below_1024_has_no_write_entry() {
        assert!(write_entry_enabled(1440));
        assert!(write_entry_enabled(1024));
        assert!(!write_entry_enabled(1023));
        assert!(!write_entry_enabled(320));
    }

    #[test]
    fn a_storage_the_page_cannot_persist_to_disables_every_write_entry_by_name() {
        // The normal path keeps the sessionStorage lock.
        assert!(!StorageHealth::Ready.write_entries_disabled());
        assert_eq!(StorageHealth::Ready.reason(), None);
        assert_eq!(storage_blocker(StorageHealth::Ready), None);
        assert!(!StorageHealth::Ready.unpersisted_lock());
        // Every refused state is fail-closed, and each names its own cause: a
        // refresh that cannot restore the unknown-outcome lock must never leave an
        // unlocked form behind.
        let refused = [
            StorageHealth::Unavailable,
            StorageHealth::Partial,
            StorageHealth::Unwritable,
            StorageHealth::LockUnpersisted,
        ];
        for health in refused {
            assert!(health.write_entries_disabled(), "{health:?}");
            let blocker = storage_blocker(health).expect("named reason");
            assert_eq!(blocker.code, health.blocker_code(), "{health:?}");
            assert!(
                blocker.reason.contains("写入口保持锁定")
                    || blocker.reason.contains("写入口保持禁用"),
                "{health:?}"
            );
        }
        // The causes are distinguishable to the user, not one merged message.
        let reasons: Vec<_> = refused
            .iter()
            .filter_map(|health| health.reason())
            .collect();
        for (index, first) in reasons.iter().enumerate() {
            for second in &reasons[index + 1..] {
                assert_ne!(first, second);
            }
        }
        assert!(StorageHealth::Partial.reason().unwrap().contains("配额"));
        assert!(
            StorageHealth::Unavailable
                .reason()
                .unwrap()
                .contains("未提供")
        );
        assert!(
            StorageHealth::Unwritable
                .reason()
                .unwrap()
                .contains("不可写")
        );
    }

    #[test]
    fn a_partially_full_store_is_not_ready_only_the_lock_that_lives_in_memory_is_special() {
        // Only the in-memory lock has an exit this page can complete on its own;
        // a refused store gets no such offer, because nothing on the page can
        // make room in it.
        assert!(StorageHealth::LockUnpersisted.unpersisted_lock());
        for health in [
            StorageHealth::Ready,
            StorageHealth::Unavailable,
            StorageHealth::Partial,
            StorageHealth::Unwritable,
        ] {
            assert!(!health.unpersisted_lock(), "{health:?}");
            assert_eq!(health.refresh_hazard(), None, "{health:?}");
        }
        // A refresh is the hazard exactly for the lock that was never written:
        // the reload drops it and comes back Ready.
        let hazard = StorageHealth::LockUnpersisted
            .refresh_hazard()
            .expect("a refresh releases an unwritten lock");
        assert!(hazard.contains("刷新"), "{hazard}");
        assert!(hazard.contains("未确认"), "{hazard}");
    }

    #[test]
    fn the_storage_probe_asks_for_the_same_shape_as_the_lock_it_guards() {
        // A probe that writes a one-byte placeholder reports a store with a few
        // free bytes as Ready and then fails the write that actually matters.
        let probe = storage_probe_value();
        let lock = format_idempotency_key(0x0123_4567_89ab_cdef, 1_796_791_124_000);
        assert_eq!(probe.len(), lock.len());
        assert_eq!(probe.len(), "idem-".len() + 16 + 12);
        assert!(is_restorable_idempotency_key(&probe));
        // Nothing but the shape is shared: the probe is not a lock nobody
        // submitted, so it stays identifiable if a crashed page leaves it behind.
        assert_ne!(probe, lock);
        assert_eq!(probe, storage_probe_value());
        assert_ne!(storage_probe_value(), format_idempotency_key(2, 0));
    }

    #[test]
    fn the_probe_slot_costs_exactly_what_the_lock_slot_costs() {
        // A sessionStorage entry costs its name plus its value, so the probe's
        // answer is only about the lock when the two slots cost the same. A shorter
        // probe name would ask for less than the write that matters: a store with
        // exactly that difference left would answer Ready and then refuse the lock.
        assert_eq!(STORAGE_PROBE_SLOT.len(), UNRESOLVED_KEY_SLOT.len());
        assert_eq!(STORAGE_PROBE_SLOT.len(), 20);
        // Distinct slots: a probe writing into the lock's slot would overwrite the
        // lock it guards, and its own cleanup would drop that lock, so a refresh
        // over an unaccounted submit would come back unlocked.
        assert_ne!(STORAGE_PROBE_SLOT, UNRESOLVED_KEY_SLOT);
        // The stored lock's name is a contract with pages already open: renaming
        // that slot would strand the very lock it exists to restore.
        assert_eq!(UNRESOLVED_KEY_SLOT, "loimi.unresolved_key");
    }

    #[test]
    fn the_focus_trap_walks_only_the_controls_that_can_take_focus() {
        let ring = vec![
            FocusCandidate {
                id: "confirm-ack".into(),
                enabled: true,
                visible: true,
            },
            // Every confirmation starts with the accept button disabled: it must
            // not become a Tab stop, or Tab would vanish into a no-op.
            FocusCandidate {
                id: "confirm-accept".into(),
                enabled: false,
                visible: true,
            },
            FocusCandidate {
                id: "confirm-cancel".into(),
                enabled: true,
                visible: true,
            },
            FocusCandidate {
                id: "confirm-hidden".into(),
                enabled: true,
                visible: false,
            },
            FocusCandidate {
                id: String::new(),
                enabled: true,
                visible: true,
            },
        ];
        let ring = focus_ring(&ring);
        assert_eq!(ring, ["confirm-ack", "confirm-cancel"]);
        // Forward from the last focusable control wraps to the first, backward
        // from the first wraps to the last.
        assert_eq!(
            trap_target(&ring, Some("confirm-cancel"), false),
            Some("confirm-ack")
        );
        assert_eq!(
            trap_target(&ring, Some("confirm-ack"), true),
            Some("confirm-cancel")
        );
        // Inside the ring the browser's order is already correct.
        assert_eq!(trap_target(&ring, Some("confirm-ack"), false), None);
        assert_eq!(trap_target(&ring, Some("confirm-cancel"), true), None);
        // Focus on a control that is not in the ring — the dialog container
        // itself, body, or a control disabled a moment ago — is wrapped back in
        // rather than left to escape the modal.
        assert_eq!(trap_target(&ring, None, false), Some("confirm-ack"));
        assert_eq!(trap_target(&ring, None, true), Some("confirm-cancel"));
        assert_eq!(
            trap_target(&ring, Some("confirm-dialog"), false),
            Some("confirm-ack")
        );
        assert_eq!(
            trap_target(&ring, Some("confirm-accept"), false),
            Some("confirm-ack")
        );
        // A dialog with nothing focusable to move to has no trap target at all:
        // the caller must not claim the key was handled.
        assert_eq!(trap_target(&[], None, false), None);
        let none_focusable = vec![FocusCandidate {
            id: "confirm-accept".into(),
            enabled: false,
            visible: true,
        }];
        assert!(focus_ring(&none_focusable).is_empty());
        assert_eq!(trap_target(&focus_ring(&none_focusable), None, false), None);
    }

    #[test]
    fn every_tab_in_a_tablist_answers_every_arrow_key_and_the_ring_wraps() {
        // Symmetric: the first tab is reachable from the last and from its own
        // ArrowLeft, so no tab is a dead end.
        for (index, key) in [
            (0, "ArrowRight"),
            (0, "ArrowLeft"),
            (1, "ArrowRight"),
            (1, "ArrowLeft"),
            (0, "ArrowDown"),
            (1, "ArrowUp"),
        ] {
            assert!(tablist_target(index, 2, key).is_some(), "{index} {key}");
        }
        assert_eq!(tablist_target(0, 2, "ArrowRight"), Some(1));
        assert_eq!(tablist_target(1, 2, "ArrowRight"), Some(0));
        assert_eq!(tablist_target(0, 2, "ArrowLeft"), Some(1));
        assert_eq!(tablist_target(1, 2, "ArrowLeft"), Some(0));
        assert_eq!(tablist_target(1, 3, "Home"), Some(0));
        assert_eq!(tablist_target(1, 3, "End"), Some(2));
        // Not a tablist key, and never a target outside the list.
        assert_eq!(tablist_target(0, 2, "Tab"), None);
        assert_eq!(tablist_target(0, 2, " "), None);
        assert_eq!(tablist_target(0, 0, "ArrowRight"), None);
        assert_eq!(tablist_target(2, 2, "ArrowRight"), None);
    }

    #[test]
    fn a_tablist_has_exactly_one_tab_stop_and_it_is_the_selected_tab() {
        let stops: Vec<&str> = (0..2).map(|index| tab_stop(index, 1)).collect();
        assert_eq!(stops, ["-1", "0"]);
        assert_eq!(stops.iter().filter(|stop| **stop == "0").count(), 1);
        let stops: Vec<&str> = (0..2).map(|index| tab_stop(index, 0)).collect();
        assert_eq!(stops, ["0", "-1"]);
        assert_eq!(stops.iter().filter(|stop| **stop == "0").count(), 1);
    }

    #[test]
    fn an_unknown_outcome_locks_every_write_path_until_the_key_is_re_queried() {
        // An unknown outcome and a key re-query that found nothing both leave the
        // submit unaccounted for: planning again would mint a second key.
        assert!(writes_locked(SubmitState::Unknown));
        assert!(writes_locked(SubmitState::KeyNotFound));
        // Every named outcome leaves the form usable: nothing was submitted, or
        // the gateway answered for this exact intent.
        for state in [
            SubmitState::Idle,
            SubmitState::Accepted,
            SubmitState::Rejected,
            SubmitState::Expired,
            SubmitState::IdempotencyConflict,
        ] {
            assert!(!writes_locked(state), "{state:?}");
        }
    }

    #[test]
    fn a_hidden_page_is_paused_and_never_spends_a_poll_attempt() {
        assert_eq!(poll_attempts_after_tick(0, false), 1);
        assert_eq!(poll_attempts_after_tick(0, true), 0);
        assert_eq!(
            poll_attempts_after_tick(POLL_MAX_ATTEMPTS - 1, false),
            POLL_MAX_ATTEMPTS
        );
        // A page hidden for any number of ticks still has its whole budget when
        // it becomes visible again.
        let hidden_ticks =
            (0..1_000).fold(0, |attempts, _| poll_attempts_after_tick(attempts, true));
        assert_eq!(hidden_ticks, 0);
    }

    #[test]
    fn a_conflict_expires_the_basis_revision_the_form_was_working_from() {
        let conflict = ConflictView {
            expected_revision: "net-7".into(),
            current_revision: "net-8".into(),
            current_source: "冲突响应",
            summary: vec!["当前配置摘要未提供".into()],
        };
        let expired = basis_mark(Some("net-7"), Some(&conflict)).expect("stale basis");
        assert_eq!(expired.basis_revision.as_deref(), Some("net-7"));
        assert_eq!(expired.current_revision, "net-8");
        assert_eq!(expired.current_source, "冲突响应");

        // The gateway refused a submit made at this basis, so the basis is expired
        // even when the conflict names the same revision back: comparing the two
        // would let a refused basis look current.
        let same = ConflictView {
            expected_revision: "net-7".into(),
            current_revision: "net-7".into(),
            current_source: "冲突响应",
            summary: vec!["当前配置摘要未提供".into()],
        };
        assert!(basis_mark(Some("net-7"), Some(&same)).is_some());
        // A conflict that names no current revision at all proves nothing about
        // the basis, and an unprovable basis is not a usable one.
        let unnamed = ConflictView {
            expected_revision: "net-7".into(),
            current_revision: "未提供".into(),
            current_source: "未提供",
            summary: vec!["当前配置摘要未提供".into()],
        };
        assert!(basis_mark(Some("net-7"), Some(&unnamed)).is_some());
        // Nothing proves a missing basis is current, so it is expired too.
        assert!(basis_mark(None, Some(&conflict)).is_some());
        // Without a conflict on screen the basis stands.
        assert_eq!(basis_mark(Some("net-7"), None), None);
    }

    #[test]
    fn the_action_radiogroup_offers_only_writable_actions_and_seeds_one_of_them() {
        // Every declared action is offered, in the frozen order.
        assert_eq!(
            writable_actions(&config()),
            [
                Action::AdminUp,
                Action::AdminDown,
                Action::Ipv4Add,
                Action::Ipv4Replace
            ]
        );
        assert_eq!(seed_action(&config()), Some(Action::AdminDown));

        // `desired` asks for an action the backend does not declare writable: the
        // form may not start on a control that does not exist, so it starts on the
        // first writable action.
        let mut admin_only = config();
        admin_only.writable = Some(Writable {
            admin_state: false,
            ipv4_add: true,
            ipv4_replace: false,
            unsupported_reason: "admin state is read-only for this interface".into(),
        });
        assert_eq!(writable_actions(&admin_only), [Action::Ipv4Add]);
        assert_eq!(seed_action(&admin_only), Some(Action::Ipv4Add));
        // The ring skips what is not writable in both directions and never
        // leaves the only writable action.
        assert_eq!(
            next_writable_action(&admin_only, Action::Ipv4Add, true),
            None
        );
        assert_eq!(
            next_writable_action(&admin_only, Action::Ipv4Add, false),
            None
        );

        let mut no_admin = config();
        no_admin.writable = Some(Writable {
            admin_state: false,
            ipv4_add: true,
            ipv4_replace: true,
            unsupported_reason: "admin state is read-only for this interface".into(),
        });
        assert_eq!(seed_action(&no_admin), Some(Action::Ipv4Add));
        assert_eq!(
            next_writable_action(&no_admin, Action::Ipv4Add, true),
            Some(Action::Ipv4Replace)
        );
        assert_eq!(
            next_writable_action(&no_admin, Action::Ipv4Add, false),
            Some(Action::Ipv4Replace)
        );
        assert_eq!(
            next_writable_action(&no_admin, Action::Ipv4Replace, true),
            Some(Action::Ipv4Add)
        );

        // Nothing writable at all: no seed and no ring, which is a blocked entry.
        let mut read_only = config();
        read_only.writable = None;
        assert!(writable_actions(&read_only).is_empty());
        assert_eq!(seed_action(&read_only), None);
        assert_eq!(
            next_writable_action(&read_only, Action::AdminUp, true),
            None
        );
    }

    #[test]
    fn confirm_irreversible_is_only_ever_true_for_an_acknowledged_irreversible_plan() {
        // The fixture plan declares one irreversible point.
        assert!(plan_has_irreversible_points(&plan()));
        assert!(needs_confirmation(&plan(), Action::AdminUp));
        assert!(needs_confirmation(&plan(), Action::AdminDown));
        assert!(confirm_irreversible(&plan(), true));
        // Without an acknowledgement there is nothing to send: an unconfirmed
        // irreversible plan must never reach the gateway.
        assert!(!confirm_irreversible(&plan(), false));

        // An empty list is a declaration that there is none: no confirmation and
        // no `true` on the wire.
        let reversible = plan_edited(|object| {
            object.insert("irreversible_points".into(), serde_json::json!([]));
        });
        assert!(!plan_has_irreversible_points(&reversible));
        assert!(!needs_confirmation(&reversible, Action::AdminUp));
        assert!(!needs_confirmation(&reversible, Action::Ipv4Add));
        assert!(!confirm_irreversible(&reversible, true));
        assert!(!confirm_irreversible(&reversible, false));
        // The actions that can cut the management session still confirm.
        assert!(needs_confirmation(&reversible, Action::AdminDown));
        assert!(needs_confirmation(&reversible, Action::Ipv4Replace));

        // A plan that omits the slot is incomplete; it is not "no irreversible
        // point" and may not be executed at all.
        let undeclared = plan_edited(|object| {
            object.remove("irreversible_points");
        });
        assert!(!plan_has_irreversible_points(&undeclared));
        assert_eq!(
            execute_blockers(&cleared_config(), Some(&undeclared), &admin_down(), NOW)[0].code,
            "plan_incomplete"
        );
    }

    #[test]
    fn only_a_key_this_client_minted_may_be_restored_from_session_storage() {
        let minted = format_idempotency_key(0x0123_4567_89ab_cdef, 1_796_791_124_000);
        assert!(is_restorable_idempotency_key(&minted));
        for rejected in [
            "",
            "idem-",
            "idem-zz",
            "idem-7f3c/../other",
            "idem-7f3c ",
            " idem-7f3c",
            "7f3c",
            "token-0123",
            &format!("idem-{}", "a".repeat(200)),
        ] {
            assert!(
                !is_restorable_idempotency_key(rejected),
                "{rejected:?} must not be restored"
            );
        }
    }

    #[test]
    fn an_idempotency_key_is_one_per_intent_and_fits_the_gateways_limit() {
        let first = format_idempotency_key(0x0123_4567_89ab_cdef, 1_796_791_124_000);
        let second = format_idempotency_key(0xfedc_ba98_7654_3210, 1_796_791_124_000);
        assert_eq!(
            first,
            format_idempotency_key(0x0123_4567_89ab_cdef, 1_796_791_124_000)
        );
        assert_ne!(first, second);
        assert!(first.starts_with("idem-"));
        assert!(first.len() <= 128);
        assert!(
            first["idem-".len()..]
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
    }

    #[test]
    fn the_documented_local_command_is_executable_and_labelled_as_the_interfaces_own() {
        let cli = cli_for_config(&config(), &admin_down());
        assert_eq!(cli.source, "由界面给出，非后端声明");
        assert!(
            cli.command
                .contains("/api/v1/network/interfaces/if-lan0/plan")
        );
        assert!(cli.command.contains("\"expected_revision\":\"net-7\""));
        assert!(cli.command.contains("\"action\":\"admin_down\""));
        assert!(cli.command.contains("\"admin_up\":false"));
        // The token stays a shell variable: the command never carries a literal.
        assert!(cli.command.contains("$LOIMI_TOKEN"));
        assert!(!cli.command.contains("contract-fixture-token"));
    }

    #[test]
    fn a_gateway_identifier_cannot_break_out_of_the_quoted_command() {
        let command = documented_plan_command("if-x\"; rm -rf /; echo \"", "net-7", &admin_down());
        assert!(command.contains("if-x\\\"; rm -rf /; echo \\\""));
        assert_eq!(command.matches('"').count() % 2, 0, "{command}");
    }

    #[test]
    fn the_change_body_carries_only_the_fields_the_action_uses() {
        assert_eq!(
            change_json(&admin_down()),
            r#"{"action":"admin_down","admin_up":false}"#
        );
        let add = ChangeRequest {
            action: "ipv4_add".into(),
            admin_up: None,
            ipv4: Some(Ipv4Address {
                address: "10.14.0.9".into(),
                prefixlen: 24,
            }),
            replace_target: None,
        };
        assert_eq!(
            change_json(&add),
            r#"{"action":"ipv4_add","ipv4":{"address":"10.14.0.9","prefixlen":24}}"#
        );
        let replace = ChangeRequest {
            action: "ipv4_replace".into(),
            admin_up: None,
            ipv4: Some(Ipv4Address {
                address: "10.14.0.9".into(),
                prefixlen: 24,
            }),
            replace_target: Some(Ipv4Address {
                address: "10.14.0.1".into(),
                prefixlen: 24,
            }),
        };
        assert_eq!(
            change_json(&replace),
            r#"{"action":"ipv4_replace","ipv4":{"address":"10.14.0.9","prefixlen":24},"replace_target":{"address":"10.14.0.1","prefixlen":24}}"#
        );
    }

    #[test]
    fn the_apply_body_carries_the_acknowledgement_and_nothing_else() {
        let confirmed = ApplyRequest {
            plan_id: "plan-abc",
            expected_revision: "net-7",
            idempotency_key: "idem-7f3c",
            confirm_irreversible: true,
        };
        assert_eq!(
            serde_json::to_value(&confirmed).unwrap(),
            serde_json::json!({
                "plan_id": "plan-abc",
                "expected_revision": "net-7",
                "idempotency_key": "idem-7f3c",
                "confirm_irreversible": true
            })
        );
        // A plan without irreversible points still sends the field, as false: it
        // is never omitted, so the gateway never has to guess.
        let unconfirmed = ApplyRequest {
            confirm_irreversible: false,
            ..confirmed
        };
        assert_eq!(
            serde_json::to_value(&unconfirmed).unwrap()["confirm_irreversible"],
            serde_json::json!(false)
        );
    }

    #[test]
    fn polling_is_bounded_and_slow_enough_not_to_turn_the_live_region_into_noise() {
        const { assert!(POLL_INTERVAL_MS >= 1_000) };
        assert!(u64::from(POLL_INTERVAL_MS) * u64::from(POLL_MAX_ATTEMPTS) <= 120_000);
        const { assert!(POLL_MAX_ATTEMPTS > 0) };
    }
    #[test]
    fn path_and_query_values_are_percent_encoded_outside_the_unreserved_set() {
        assert_eq!(encode_component("if-lan0"), "if-lan0");
        assert_eq!(encode_component("idem-7f3c"), "idem-7f3c");
        assert_eq!(encode_component("a/b?c&d=e f"), "a%2Fb%3Fc%26d%3De%20f");
        assert_eq!(encode_component("..%2F"), "..%252F");
        assert_eq!(encode_component("中文"), "%E4%B8%AD%E6%96%87");
    }
    #[test]
    fn the_request_echo_and_the_revision_five_values_are_formatted_in_one_place() {
        assert_eq!(
            describe_change(&admin_down()),
            "action=admin_down；admin_up=false"
        );
        let replace = ChangeRequest {
            action: "ipv4_replace".into(),
            admin_up: None,
            ipv4: Some(Ipv4Address {
                address: "10.14.0.9".into(),
                prefixlen: 24,
            }),
            replace_target: Some(Ipv4Address {
                address: "10.14.0.1".into(),
                prefixlen: 24,
            }),
        };
        assert_eq!(
            describe_change(&replace),
            "action=ipv4_replace；ipv4=10.14.0.9/24；replace_target=10.14.0.1/24"
        );

        let five = revisions_view(operation().revisions.as_ref());
        assert_eq!(five[0], ("base", "net-7".to_owned()));
        assert_eq!(five[1], ("expected", "net-7".to_owned()));
        assert_eq!(five[2], ("persisted", "net-8".to_owned()));
        assert_eq!(five[3], ("applied", "net-8".to_owned()));
        assert_eq!(five[4], ("observed", "net-8".to_owned()));
        // An unconfirmed applied revision is a dash, never the persisted value.
        let unconfirmed = operation_edited(|object| {
            object["revisions"]["applied"] = serde_json::Value::Null;
        });
        assert_eq!(
            revisions_view(unconfirmed.revisions.as_ref())[3],
            ("applied", "—".to_owned())
        );
        assert!(revisions_view(None).iter().all(|(_, value)| value == "—"));
    }

    #[test]
    fn an_irreversible_point_is_reported_as_passed_only_from_its_own_step() {
        let value = operation();
        assert_eq!(
            irreversible_passed(value.steps.as_ref(), "set-admin"),
            Some(true)
        );
        assert_eq!(
            irreversible_passed(value.steps.as_ref(), "remove-replaced"),
            None
        );
        assert_eq!(irreversible_passed(None, "set-admin"), None);
        // Passing an irreversible point says nothing about success.
        let failed = operation_edited(|object| {
            object["phase"] = "failed".into();
            object["steps"][1]["irreversible_passed"] = true.into();
        });
        assert_eq!(
            irreversible_passed(failed.steps.as_ref(), "set-admin"),
            Some(true)
        );
    }

    #[test]
    fn only_replanning_has_an_interface_entry_among_the_recovery_actions() {
        assert!(recovery_action_implementable("replan"));
        assert!(!recovery_action_implementable("handoff"));
        assert!(!recovery_action_implementable("manual_takeover_record"));
        assert!(!recovery_action_implementable("retry"));
    }
}
