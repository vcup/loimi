//! v0.2.0 write surfaces: the interface configuration drawer, the plan review,
//! the modal confirmation and the operation detail page.
//!
//! Every decision (may this be written, may this be executed, what does this
//! failure mean, what may this value be called) lives in `crate::write` as a
//! pure function. This module renders those answers and moves focus.

use crate::api::{ApiFailure, format_time, has_observation, missing_observation};
use crate::ui::{
    AppContext, DRAWER_ORDER, Load, aria_flag, document, handle_failure, navigate,
    set_unresolved_key,
};
use crate::write::{
    Action as WriteAction, ApplyOutcome, ApplyRequest, Blocker, ChangeRequest, CliView, ConfigView,
    ConflictView, FieldError, InterfaceStateView, Operation, POLL_INTERVAL_MS, POLL_MAX_ATTEMPTS,
    Plan, PlanRequest, Presented, Rejection, STATUS_REGION_ID, SubmitState, WriteForm,
    action_blockers, basis_mark, build_change, classify_write_failure, cli_for_config,
    cli_for_operation, config_blockers, confirm_irreversible, conflict_view, describe_change,
    documented_plan_command, execute_blockers, execute_label, irreversible_passed, is_terminal,
    key_requery_unavailable, needs_confirmation, new_idempotency_key, next_writable_action,
    now_seconds, owner_confirmed_applied, plan_has_irreversible_points, poll_attempts_after_tick,
    present_effect_status, present_phase, present_step_status, record_view,
    recovery_action_implementable, recovery_actions, replace_candidates, revisions_view,
    seed_action, storage_blocker, validate_ipv4_syntax, validate_prefix_syntax,
    write_entry_enabled, writes_locked,
};
use leptos::ev::KeyboardEvent;
use leptos::*;
use std::rc::Rc;
use std::sync::Arc;
use wasm_bindgen::prelude::*;

const BUILD: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// small presentational helpers
// ---------------------------------------------------------------------------

fn now_rfc3339() -> String {
    js_sys::Date::new(&JsValue::from_f64(js_sys::Date::now()))
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
}

#[component]
fn Timestamp(value: String) -> impl IntoView {
    let formatted = format_time(&value);
    view! { <time class="timestamp mono" datetime=value title=formatted.clone()>{formatted}</time> }
}

/// A notice with an explicit live-region role. `alert` is used where the screen
/// must interrupt: a named refusal and a revision conflict that invalidates what
/// the operator was looking at.
#[allow(non_snake_case)]
fn NoticeRole(tone: &'static str, role: &'static str, title: String, body: View) -> impl IntoView {
    view! {
        <div class="notice" class:warn=tone == "warn" class:info=tone == "info" role=role>
            <div><strong>{title}</strong><div>{body}</div></div>
        </div>
    }
}

#[allow(non_snake_case)]
fn Notice(tone: &'static str, title: String, body: View) -> impl IntoView {
    NoticeRole(
        tone,
        if tone == "danger" { "alert" } else { "status" },
        title,
        body,
    )
}

/// A status shape. The class is the shape; the text next to it is the word, so
/// colour is never the only channel.
#[allow(non_snake_case)]
fn Mark(class: &'static str) -> impl IntoView {
    view! { <span class=format!("status-mark mark-{class}") aria-hidden="true"></span> }
}

#[component]
fn Presented(presented: Presented) -> impl IntoView {
    let foreign = !presented.known && presented.raw.is_some();
    let raw = presented.raw.clone().unwrap_or_default();
    view! {
        <span class="presented">
            {Mark(presented.class)}
            <span class="mono">{presented.label}</span>
            {if foreign {
                Some(view! { <span class="meta">"（后端词表外的值 " <span class="mono">{raw}</span> "）"</span> }.into_view())
            } else {
                None
            }}
        </span>
    }
}

#[component]
fn Field(label: &'static str, value: String) -> impl IntoView {
    view! { <div class="evidence-field"><dt>{label}</dt><dd class="mono">{value}</dd></div> }
}

#[allow(non_snake_case)]
fn Section(id: &'static str, title: &'static str, body: View) -> impl IntoView {
    view! { <section class="card" aria-labelledby=id><h2 id=id>{title}</h2>{body}</section> }
}

#[component]
fn Placeholder(text: &'static str) -> impl IntoView {
    let limit = (crate::api::REQUEST_TIMEOUT_MS / 1000) as u32;
    let waited = RwSignal::new(0u32);
    let ticker = gloo_timers::callback::Interval::new(1000, move || {
        waited.update(|n| *n = (*n + 1).min(limit))
    });
    on_cleanup(move || {
        ticker.cancel();
    });
    view! {
        <div class="placeholder" aria-busy="true" role="status">
            {text} "（已等待 " {move || waited.get()} " 秒 / 上限 " {limit} " 秒）"
        </div>
    }
}

#[component]
fn CliBlock(cli: CliView) -> impl IntoView {
    view! {
        <div class="local-path">
            <p class="meta">"本地替代路径（" {cli.source} "）："</p>
            <code class="cli">{cli.command}</code>
        </div>
    }
}

#[component]
fn BlockerList(blockers: Vec<Blocker>) -> impl IntoView {
    view! {
        <ul class="blocker-list">
            {blockers.into_iter().map(|blocker| {
                let alternative = blocker.alternative.clone();
                view! {
                    <li>
                        <span>{blocker.reason}</span>
                        {alternative.map(|path| view! { <code class="cli">{path}</code> })}
                    </li>
                }
            }).collect::<Vec<_>>()}
        </ul>
    }
}

/// The local command when no valid intent exists yet: the action and its fields
/// are placeholders, and the text says so.
fn cli_template(config: &ConfigView) -> CliView {
    let change = ChangeRequest {
        action: "<action>".into(),
        ..ChangeRequest::default()
    };
    CliView {
        command: documented_plan_command(
            &config.interface_id,
            config
                .config_revision
                .as_deref()
                .unwrap_or("<config_revision>"),
            &change,
        ),
        source: "由界面给出，非后端声明；请把 <action> 等占位符替换为实际值，并随后调用同接口的 /apply",
    }
}

// ---------------------------------------------------------------------------
// modal confirmation (admin down, address replace)
// ---------------------------------------------------------------------------

/// What a modal confirmation must show before the change is submitted.
#[derive(Clone)]
pub(crate) struct DialogSpec {
    pub title: String,
    pub consequence: String,
    pub items: Vec<String>,
    pub irreversible: Vec<String>,
    pub cli: CliView,
    pub confirm_label: String,
    /// `Rc`, not `Arc`: the confirm callback captures this page's signals and
    /// only ever runs on the single thread that owns them.
    pub on_confirm: Rc<dyn Fn()>,
}

/// The controls the confirmation dialog renders, in DOM order. Which of them a
/// Tab may actually reach is decided at key time from the live DOM: the accept
/// button is disabled until the acknowledgement is ticked, and a disabled control
/// silently ignores `.focus()`.
const CONFIRM_CONTROLS: [&str; 3] = ["confirm-ack", "confirm-cancel", "confirm-accept"];

/// Read the live focus ring of the dialog. Every candidate is checked against the
/// element the DOM actually has, so a control that is disabled, hidden or absent
/// is not a Tab stop and cannot swallow a keystroke.
fn confirm_focus_ring() -> Vec<String> {
    let candidates: Vec<crate::write::FocusCandidate> = CONFIRM_CONTROLS
        .iter()
        .map(|id| {
            let element = document().get_element_by_id(id);
            let html = element
                .clone()
                .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok());
            crate::write::FocusCandidate {
                id: (*id).to_string(),
                enabled: html
                    .as_ref()
                    .is_none_or(|element| !element.has_attribute("disabled")),
                visible: html.is_some_and(|element| !element.hidden()),
            }
        })
        .collect();
    crate::write::focus_ring(&candidates)
}

/// The modal has no scrim token, so the background is made `inert` instead and
/// the dialog carries a 1px strong line for its boundary.
fn set_background_inert(on: bool) {
    let Some(body) = document().body() else {
        return;
    };
    let mut child = body.first_element_child();
    while let Some(element) = child {
        if element.id() != "confirm-dialog" {
            if on {
                let _ = element.set_attribute("inert", "");
            } else {
                let _ = element.remove_attribute("inert");
            }
        }
        child = element.next_element_sibling();
    }
}

fn focus_id(id: &str) {
    if let Some(element) = document().get_element_by_id(id) {
        let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
    }
}

#[allow(non_snake_case)]
pub(crate) fn ConfirmDialog(app: AppContext) -> impl IntoView {
    let ack = RwSignal::new(false);
    let dialog = NodeRef::<html::Div>::new();
    let trigger = RwSignal::new(None::<web_sys::Element>);
    create_effect(move |_| {
        if app.dialog.get().is_some() {
            ack.set(false);
            trigger.set(document().active_element());
            set_background_inert(true);
        } else {
            set_background_inert(false);
        }
    });
    create_effect(move |_| {
        if app.dialog.get().is_some()
            && let Some(node) = dialog.get()
        {
            let _ = node.focus();
        }
    });
    let close = move |confirmed: bool| {
        let spec = app.dialog.get_untracked();
        app.dialog.set(None);
        set_background_inert(false);
        if confirmed {
            // Accepting starts a submit and disables the control that opened the
            // dialog, so the status region takes focus, not the trigger.
            focus_id(STATUS_REGION_ID);
        } else if let Some(element) = trigger.get_untracked() {
            let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
        }
        if confirmed && let Some(spec) = spec {
            (spec.on_confirm)();
        }
    };
    let key = move |event: KeyboardEvent| match event.key().as_str() {
        "Escape" => {
            event.prevent_default();
            close(false);
        }
        // Tab trap over the controls the dialog can actually focus. The ring is
        // computed per keystroke because the accept button becomes focusable the
        // moment the acknowledgement is ticked; a fixed list would send Tab to a
        // disabled control, whose focus() is a no-op, leaving focus on the body.
        "Tab" => {
            let ring = confirm_focus_ring();
            let active = document()
                .active_element()
                .and_then(|element| element.get_attribute("id"));
            if let Some(target) =
                crate::write::trap_target(&ring, active.as_deref(), event.shift_key())
            {
                event.prevent_default();
                focus_id(target);
            }
        }
        _ => {}
    };
    view! {
        {move || app.dialog.get().map(|spec| view! {
            <div id="confirm-dialog" class="dialog" role="dialog" aria-modal="true"
                 aria-labelledby="confirm-title" aria-describedby="confirm-consequence"
                 tabindex="-1" node_ref=dialog on:keydown=key>
                <h2 id="confirm-title">{spec.title}</h2>
                <p id="confirm-consequence">{spec.consequence}</p>
                <h3>"影响范围"</h3>
                <ul>{spec.items.iter().map(|item| view! { <li>{item.clone()}</li> }).collect::<Vec<_>>()}</ul>
                {if spec.irreversible.is_empty() {
                    None
                } else {
                    Some(view! {
                        <div>
                            <h3>"不可逆点"</h3>
                            <ul>{spec.irreversible.iter().map(|item| view! { <li>{item.clone()}</li> }).collect::<Vec<_>>()}</ul>
                        </div>
                    }.into_view())
                }}
                <p>"现在还能退：取消不会提交任何内容，也不会产生 operation。"</p>
                <CliBlock cli=spec.cli/>
                <label class="confirm-ack" for="confirm-ack">
                    <input id="confirm-ack" type="checkbox" prop:checked=ack on:change=move |_| ack.set(!ack.get())/>
                    "我已阅读影响范围"
                </label>
                <div class="dialog-actions">
                    <button id="confirm-cancel" class="button secondary" type="button" on:click=move |_| close(false)>"取消"</button>
                    <button id="confirm-accept" class="button secondary" type="button"
                            disabled=move || !ack.get() aria-describedby="confirm-accept-reason"
                            on:click=move |_| close(true)>{spec.confirm_label}</button>
                </div>
                <p id="confirm-accept-reason" class="meta">
                    {move || if ack.get() { "" } else { "请先勾选“我已阅读影响范围”" }}
                </p>
            </div>
        }.into_view())}
    }
}

// ---------------------------------------------------------------------------
// configuration drawer: state and flows
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum SubmitOutcome {
    /// Boxed: an accepted operation carries the whole ledger record, while every
    /// other outcome is a few words. Without the box that record would be paid
    /// for by every submit state this signal holds.
    Accepted(Box<Operation>),
    /// A named refusal (400 / 403 / other): input stays, nothing is retried.
    Rejected(Rejection),
    /// 410: the plan cannot be applied; a new plan is required.
    Expired(Rejection),
    IdempotencyConflict,
    /// Timeout, unreachable, 5xx or an unreadable success: may or may not be accepted.
    Unknown {
        key: String,
        observed_at: String,
    },
    /// The key re-query found nothing: this does not prove nothing happened.
    KeyNotFound {
        key: String,
        observed_at: String,
    },
}

#[derive(Clone, Copy)]
struct Write {
    config: RwSignal<Load<ConfigView>>,
    reload: RwSignal<u32>,
    seeded: RwSignal<bool>,
    action: RwSignal<Option<WriteAction>>,
    address: RwSignal<String>,
    prefix: RwSignal<String>,
    target: RwSignal<String>,
    summary: RwSignal<Vec<FieldError>>,
    /// Once a submit has failed, the summary keeps its slot so a blur-time
    /// validation cannot shift the buttons under the pointer.
    summary_seen: RwSignal<bool>,
    /// Incremented only by a failed submit: focus moves to the summary then,
    /// never on blur.
    summary_focus: RwSignal<u32>,
    plan: RwSignal<Option<Plan>>,
    planning: RwSignal<bool>,
    plan_failure: RwSignal<Option<ApplyOutcome>>,
    submitting: RwSignal<bool>,
    outcome: RwSignal<Option<SubmitOutcome>>,
    requery_note: RwSignal<Option<String>>,
    idem_key: RwSignal<String>,
    conflict: RwSignal<Option<ConflictView>>,
    live: RwSignal<String>,
}

fn form_of(w: Write) -> WriteForm {
    WriteForm {
        action: w.action.get(),
        address: w.address.get(),
        prefix: w.prefix.get(),
        replace_target: w.target.get(),
    }
}

/// The outcome on screen, as the pure decision layer names it.
fn submit_state(outcome: Option<&SubmitOutcome>) -> SubmitState {
    match outcome {
        None => SubmitState::Idle,
        Some(SubmitOutcome::Accepted(_)) => SubmitState::Accepted,
        Some(SubmitOutcome::Rejected(_)) => SubmitState::Rejected,
        Some(SubmitOutcome::Expired(_)) => SubmitState::Expired,
        Some(SubmitOutcome::IdempotencyConflict) => SubmitState::IdempotencyConflict,
        Some(SubmitOutcome::Unknown { .. }) => SubmitState::Unknown,
        Some(SubmitOutcome::KeyNotFound { .. }) => SubmitState::KeyNotFound,
    }
}

/// While an outcome is unaccounted for, no new plan and no new key may exist.
fn locked(w: Write) -> bool {
    writes_locked(submit_state(w.outcome.get_untracked().as_ref()))
}

/// Re-read the interface configuration. A re-read is a read: it never carries
/// an intent and never applies anything.
async fn reread(app: AppContext, w: Write, id: &str) -> Option<ConfigView> {
    let token = app.token.get_untracked()?;
    w.config.set(Load::Loading);
    match crate::write::interface_config(&token, id).await {
        Ok(view) if has_observation(&view.captured_at, &view.source_revision, &view) => {
            w.config.set(Load::Ready(view.clone()));
            Some(view)
        }
        Ok(_) => {
            w.config.set(Load::Failed(missing_observation()));
            None
        }
        Err(failure) => {
            if failure.denied() {
                handle_failure(app, failure.clone());
            }
            w.config.set(Load::Failed(failure));
            None
        }
    }
}

fn start_plan(app: AppContext, w: Write, id: String, config: ConfigView) {
    // A second plan would mint a second idempotency key for an outcome this
    // client cannot account for; the re-query by the original key is the exit.
    if locked(w) {
        w.live
            .set("提交结果未知：不得生成新计划；唯一出口是按原幂等 key 重查".into());
        return;
    }
    let change = match build_change(&form_of(w), &config) {
        Ok(change) => change,
        Err(errors) => {
            // Input is kept; only the fields to correct are marked.
            w.summary.set(errors);
            w.summary_seen.set(true);
            w.summary_focus.update(|count| *count += 1);
            w.plan.set(None);
            w.live.set("计划未生成：表单有需要修正的字段".into());
            return;
        }
    };
    let Some(revision) = config.config_revision.clone() else {
        return;
    };
    let Some(token) = app.token.get_untracked() else {
        return;
    };
    w.summary.set(Vec::new());
    w.summary_seen.set(false);
    w.plan.set(None);
    w.plan_failure.set(None);
    w.conflict.set(None);
    w.planning.set(true);
    // One key per intent: minted with the plan, reused for every submit of it.
    w.idem_key.set(new_idempotency_key());
    w.live.set("正在生成计划…".into());
    spawn_local(async move {
        let request = PlanRequest {
            interface_id: &id,
            expected_revision: &revision,
            change: &change,
        };
        let result = crate::write::plan_interface(&token, &id, &request).await;
        w.planning.set(false);
        match result {
            Ok(plan) if has_observation(&plan.captured_at, &plan.source_revision, &plan) => {
                w.live.set("计划已生成；尚未执行任何变更".into());
                w.plan.set(Some(plan));
            }
            Ok(_) => {
                w.live
                    .set("计划未生成：网关响应缺少观察时点或 revision".into());
                w.plan_failure.set(Some(ApplyOutcome::Rejected(Rejection {
                    status: 200,
                    stage: "observation".into(),
                    kind: None,
                    message: "网关响应缺少观察时点或 revision；不呈现计划".into(),
                })));
            }
            Err(failure) => match classify_write_failure(&failure) {
                ApplyOutcome::Denied => handle_failure(app, failure),
                ApplyOutcome::Conflict => show_conflict(app, w, id, revision, failure),
                other => {
                    w.live.set("计划未生成".into());
                    w.plan_failure.set(Some(other));
                }
            },
        }
    });
}

/// Both sides of a revision conflict on screen: what this client submitted and
/// what the gateway reports now. The re-read is also the first half of the only
/// permitted exit, "re-read and re-plan".
fn show_conflict(app: AppContext, w: Write, id: String, submitted: String, failure: ApiFailure) {
    spawn_local(async move {
        let details = failure
            .envelope
            .as_ref()
            .and_then(|envelope| envelope.details.clone());
        let fresh = reread(app, w, &id).await;
        w.plan.set(None);
        w.conflict.set(Some(conflict_view(
            &submitted,
            details.as_ref(),
            fresh.as_ref(),
        )));
        w.live.set("提交被拒绝：配置已被其他写入者更新".into());
    });
}

/// Submit the reviewed plan. `acknowledged` is true only when a human confirmed
/// the modal for this plan: it is the only source of `confirm_irreversible=true`.
fn start_apply(app: AppContext, w: Write, id: String, acknowledged: bool) {
    if locked(w) {
        return;
    }
    let Load::Ready(config) = w.config.get_untracked() else {
        return;
    };
    let Some(plan) = w.plan.get_untracked() else {
        return;
    };
    // A plan with irreversible points may only be applied with an explicit
    // acknowledgement; without one nothing is sent at all.
    if plan_has_irreversible_points(&plan) && !acknowledged {
        w.live.set("该计划含不可逆点：未确认不得提交".into());
        return;
    }
    let Ok(change) = build_change(&form_of(w), &config) else {
        return;
    };
    if !execute_blockers(&config, Some(&plan), &change, now_seconds()).is_empty() {
        return;
    }
    let (Some(plan_id), Some(expected)) = (
        plan.plan_id.clone(),
        plan.expected_revision
            .clone()
            .or(config.config_revision.clone()),
    ) else {
        return;
    };
    let confirmed_irreversible = confirm_irreversible(&plan, acknowledged);
    let key = w.idem_key.get_untracked();
    if key.is_empty() {
        return;
    }
    let Some(token) = app.token.get_untracked() else {
        return;
    };
    // Re-measure the store at the last moment before the request exists. The
    // page may have lost its write capability since the form was rendered — a
    // quota filled by another tab, a browser policy change — and then an unknown
    // outcome could not be locked after a refresh. Nothing is sent in that case:
    // the plan is still valid to review, and the operator gets the named state
    // instead of an unlocked submit in flight.
    if crate::ui::refresh_storage_health(app).write_entries_disabled() {
        w.live
            .set("存储已不可写：未提交任何请求；只读状态已重新评估".into());
        return;
    }
    w.submitting.set(true);
    w.outcome.set(None);
    w.requery_note.set(None);
    w.live.set("正在提交…".into());
    // The execute control is disabled from here on: focus moves to the region
    // that will report the outcome instead of being dropped on a disabled button.
    focus_id(STATUS_REGION_ID);
    spawn_local(async move {
        let request = ApplyRequest {
            plan_id: &plan_id,
            expected_revision: &expected,
            idempotency_key: &key,
            confirm_irreversible: confirmed_irreversible,
        };
        let result = crate::write::apply_interface(&token, &id, &request).await;
        w.submitting.set(false);
        match result {
            Ok(operation)
                if has_observation(
                    &operation.captured_at,
                    &operation.source_revision,
                    &operation,
                ) =>
            {
                w.live.set(format!(
                    "已受理 operation {}",
                    operation
                        .id
                        .clone()
                        .unwrap_or_else(|| "（后端未提供 id）".into())
                ));
                w.outcome
                    .set(Some(SubmitOutcome::Accepted(Box::new(operation))));
                set_unresolved_key(app, None);
                w.plan.set(None);
                // No optimistic update: the table and the drawer are re-read, and
                // each shows its own new observation time.
                app.reload.update(|n| *n += 1);
                reread(app, w, &id).await;
            }
            Ok(_) => {
                w.live.set("提交结果未知：网关响应无法解析".into());
                set_unresolved_key(app, Some(key.clone()));
                w.outcome.set(Some(SubmitOutcome::Unknown {
                    key,
                    observed_at: now_rfc3339(),
                }));
            }
            Err(failure) => match classify_write_failure(&failure) {
                ApplyOutcome::Denied => handle_failure(app, failure),
                ApplyOutcome::Conflict => show_conflict(app, w, id, expected, failure),
                ApplyOutcome::IdempotencyConflict => {
                    w.live.set("提交被拒绝：幂等 key 已绑定到另一份意图".into());
                    w.outcome.set(Some(SubmitOutcome::IdempotencyConflict));
                }
                ApplyOutcome::InvalidInput(rejection) => {
                    w.live.set("提交被拒绝：网关判定输入无效".into());
                    w.summary.set(vec![FieldError {
                        field: "write-action",
                        message: format!(
                            "网关判定输入无效（stage={} · kind={}）：{}",
                            rejection.stage,
                            rejection.kind.clone().unwrap_or_else(|| "未提供".into()),
                            rejection.message
                        ),
                    }]);
                    w.outcome.set(Some(SubmitOutcome::Rejected(rejection)));
                }
                ApplyOutcome::Expired(rejection) => {
                    w.live.set("计划已不可执行".into());
                    w.plan.set(None);
                    w.outcome.set(Some(SubmitOutcome::Expired(rejection)));
                }
                ApplyOutcome::Rejected(rejection) => {
                    w.live.set("提交被拒绝".into());
                    w.outcome.set(Some(SubmitOutcome::Rejected(rejection)));
                }
                ApplyOutcome::Unknown => {
                    w.live.set("提交结果未知：无法判断变更是否已受理".into());
                    set_unresolved_key(app, Some(key.clone()));
                    w.outcome.set(Some(SubmitOutcome::Unknown {
                        key,
                        observed_at: now_rfc3339(),
                    }));
                }
            },
        }
    });
}

/// The only exit from an unknown submit outcome: a read by idempotency key.
/// It never re-applies and never mints a new key.
fn requery_by_key(app: AppContext, w: Write, key: String) {
    spawn_local(async move {
        let Some(token) = app.token.get_untracked() else {
            return;
        };
        match crate::write::operation_by_key(&token, &key).await {
            Ok(operation)
                if has_observation(
                    &operation.captured_at,
                    &operation.source_revision,
                    &operation,
                ) =>
            {
                match operation.id.clone().filter(|id| !id.is_empty()) {
                    Some(id) => {
                        // The record exists, so this key is accounted for again.
                        set_unresolved_key(app, None);
                        navigate(app, &format!("/operations/{id}"));
                    }
                    None => w.requery_note.set(Some(
                        "按 key 查到的记录缺 id；无法打开 operation 详情".into(),
                    )),
                }
            }
            Ok(_) => w.requery_note.set(Some(
                "按 key 重查的响应缺少观察时点或 revision；结果仍未确认".into(),
            )),
            Err(failure) if key_requery_unavailable(&failure) => {
                app.key_requery.set(false);
                w.requery_note.set(Some(
                    "后端未提供按幂等 key 重查；无法安全处理提交结果未知".into(),
                ));
            }
            Err(failure) if failure.status == Some(404) => {
                w.requery_note.set(None);
                set_unresolved_key(app, Some(key.clone()));
                w.outcome.set(Some(SubmitOutcome::KeyNotFound {
                    key,
                    observed_at: now_rfc3339(),
                }));
            }
            Err(failure) if failure.denied() => handle_failure(app, failure),
            Err(_) => w
                .requery_note
                .set(Some("按 key 重查失败；提交结果仍然未知，可再次重查".into())),
        }
    });
}

/// The same re-query, for the shell notice that survives a refresh: it reads by
/// the original key, never re-applies, and only a found record clears the key.
/// A key that is not found leaves the lock in place, because absence proves
/// nothing.
pub(crate) fn requery_unresolved_key(app: AppContext, key: String) {
    spawn_local(async move {
        let Some(token) = app.token.get_untracked() else {
            return;
        };
        match crate::write::operation_by_key(&token, &key).await {
            Ok(operation)
                if has_observation(
                    &operation.captured_at,
                    &operation.source_revision,
                    &operation,
                ) =>
            {
                match operation.id.clone().filter(|id| !id.is_empty()) {
                    Some(id) => {
                        app.requery_note.set(None);
                        set_unresolved_key(app, None);
                        navigate(app, &format!("/operations/{id}"));
                    }
                    None => app.requery_note.set(Some(
                        "按 key 查到的记录缺 id；无法打开 operation 详情".into(),
                    )),
                }
            }
            Ok(_) => app.requery_note.set(Some(
                "按 key 重查的响应缺少观察时点或 revision；结果仍未确认".into(),
            )),
            Err(failure) if key_requery_unavailable(&failure) => {
                app.key_requery.set(false);
                app.requery_note.set(Some(
                    "后端未提供按幂等 key 重查；无法安全处理提交结果未知".into(),
                ));
            }
            Err(failure) if failure.status == Some(404) => app.requery_note.set(Some(
                "未找到该幂等 key 的记录；这不证明变更从未执行，写入口仍然锁定".into(),
            )),
            Err(failure) if failure.denied() => handle_failure(app, failure),
            Err(_) => app
                .requery_note
                .set(Some("按 key 重查失败；提交结果仍然未知，可再次重查".into())),
        }
    });
}

#[allow(non_snake_case)]
pub(crate) fn ConfigDrawer(app: AppContext, id: String) -> impl IntoView {
    let heading = NodeRef::<html::H2>::new();
    let previous_focus = RwSignal::new(None::<web_sys::Element>);
    let w = Write {
        config: RwSignal::new(Load::Loading),
        reload: RwSignal::new(0),
        seeded: RwSignal::new(false),
        action: RwSignal::new(None),
        address: RwSignal::new(String::new()),
        prefix: RwSignal::new(String::new()),
        target: RwSignal::new(String::new()),
        summary: RwSignal::new(Vec::new()),
        summary_seen: RwSignal::new(false),
        summary_focus: RwSignal::new(0),
        plan: RwSignal::new(None),
        planning: RwSignal::new(false),
        plan_failure: RwSignal::new(None),
        submitting: RwSignal::new(false),
        outcome: RwSignal::new(None),
        requery_note: RwSignal::new(None),
        idem_key: RwSignal::new(String::new()),
        conflict: RwSignal::new(None),
        live: RwSignal::new(String::new()),
    };
    // A submit this session cannot account for locks every write surface, not
    // only the drawer that sent it: closing and re-opening the drawer — or
    // reloading the page — must not become a way to mint a second key.
    if let Some(key) = app.unresolved_key.get_untracked() {
        w.idem_key.set(key.clone());
        w.outcome.set(Some(SubmitOutcome::Unknown {
            key,
            observed_at: now_rfc3339(),
        }));
        w.live
            .set("上一次提交的结果仍未确认：表单已锁定，唯一出口是按原幂等 key 重查".into());
    }
    let load_id = id.clone();
    create_effect(move |_| {
        let _ = w.reload.get();
        // The drawer is reachable while unauthenticated and it needs the token to
        // read the configuration; without this dependency a drawer opened at the
        // gate would keep saying "正在读取配置…" after the operator signs in.
        if app.token.get().is_none() {
            return;
        }
        let id = load_id.clone();
        spawn_local(async move {
            reread(app, w, &id).await;
        });
    });
    // The initial admin target comes from `desired`, once, and never from `actual`;
    // when the backend does not declare that action writable the form starts on
    // the first writable action instead of on a control that does not exist.
    create_effect(move |_| {
        if let Load::Ready(view) = w.config.get()
            && !w.seeded.get_untracked()
        {
            w.seeded.set(true);
            w.action.set(seed_action(&view));
        }
    });
    create_effect(move |_| {
        previous_focus.set(document().active_element());
        if let Some(node) = heading.get() {
            let _ = node.focus();
        }
    });
    let close = move |_| {
        crate::ui::close_drawer(app);
        if let Some(element) = previous_focus.get_untracked() {
            let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
        }
    };
    let key = move |event: KeyboardEvent| {
        if event.key() == "Escape" {
            close(());
        }
    };
    let title_id = id.clone();
    let body_id = id.clone();
    let status_id = id.clone();
    let to_detail_id = id.clone();
    let key_detail_id = to_detail_id.clone();
    view! {
        <aside class="drawer" role="dialog" aria-modal="false" aria-labelledby="config-drawer-title" on:keydown=key>
            <button class="button ghost close" aria-label="关闭详情" on:click=move |_| close(())>"关闭"</button>
            <h2 id="config-drawer-title" tabindex="-1" node_ref=heading>
                {move || match w.config.get() {
                    Load::Ready(view) => format!("{} · {}", view.name, view.interface_id),
                    _ => title_id.clone(),
                }}
            </h2>
            // The config tab is the selected one in this drawer, so it is the
            // tablist's only tab stop. Both tabs answer every arrow key, Home and
            // End; this tablist is the mirror image of the detail drawer's.
            <div class="tabbar" role="tablist" aria-label="抽屉模式"
                 on:keydown=move |event: KeyboardEvent| {
                     match crate::ui::tablist_target_key(&event, &DRAWER_ORDER, 1) {
                         Some("detail") => {
                             crate::ui::update_query_panel(app, "table", Some(&key_detail_id), None);
                             gloo_timers::callback::Timeout::new(0, move || crate::ui::focus_tab("drawer-detail-tab")).forget();
                         }
                         Some(_) => crate::ui::focus_tab("drawer-config-tab"),
                         None => {}
                     }
                 }>
                <button id="drawer-detail-tab" role="tab" aria-selected="false" tabindex="-1"
                        on:click=move |_| crate::ui::update_query_panel(app, "table", Some(&to_detail_id), None)>"详情"</button>
                <button id="drawer-config-tab" role="tab" aria-selected="true" tabindex="0" aria-controls="config-panel">"配置"</button>
            </div>
            <div id="config-panel" role="tabpanel" aria-labelledby="drawer-config-tab">
                {move || match w.config.get() {
                    Load::Idle | Load::Loading => view! { <Placeholder text="正在读取配置…"/> }.into_view(),
                    Load::Failed(failure) => view! {
                        <div>
                            {Notice("danger", "无法读取接口配置".into(), view! {
                                <p>{failure_text(&failure)}</p>
                                <button class="button secondary" on:click=move |_| w.reload.update(|n| *n += 1)>"重新读取"</button>
                            }.into_view())}
                            <CliBlock cli=cli_template(&ConfigView {
                                schema_version: 0, captured_at: String::new(), source_revision: String::new(),
                                interface_id: body_id.clone(), name: String::new(), config_revision: None, revision_scope: None,
                                desired: None, effective: None, applied: None, applied_unavailable_reason: None, actual: None,
                                writable: None, management_binding: None, last_operation: None, active_operation: None,
                                client_requirements: None,
                            })/>
                        </div>
                    }.into_view(),
                    Load::Ready(view) => view! {
                        <div>
                            <p class="meta observation">
                                "依据 revision " <span class="mono">{view.config_revision.clone().unwrap_or_else(|| "未提供".into())}</span>
                                {move || {
                                    let basis = match w.config.get() {
                                        Load::Ready(view) => view.config_revision,
                                        _ => None,
                                    };
                                    basis_mark(basis.as_deref(), w.conflict.get().as_ref()).map(|mark| view! {
                                        <span id="drawer-basis-stale" class="stale-mark">
                                            "已过期：网关已拒绝以此 revision 的提交；网关当前为 "
                                            <span class="mono">{mark.current_revision}</span>
                                            "（来源 " {mark.current_source} "）"
                                        </span>
                                    })
                                }}
                                " · 观察于 " <Timestamp value=view.captured_at.clone()/>
                                " · 覆盖范围 " <span class="mono">{view.revision_scope.clone().unwrap_or_else(|| "未提供".into())}</span>
                                " · L0 · I-（CSR 子集）"
                            </p>
                            <StateBlock view=view.clone()/>
                            <WriteArea app w id=body_id.clone() view=view/>
                        </div>
                    }.into_view(),
                }}
            </div>
            // The status region lives outside the configuration branch on
            // purpose: a re-read after a submit re-renders the form, and this
            // region must keep the focus a submit gave it.
            <div id="write-status" class="write-status" role="status" tabindex="-1"
                 aria-label="提交状态" aria-live="polite">
                {WriteStatus(app, w, status_id.clone())}
            </div>
            <p class="sr-only" aria-live="polite">{move || w.live.get()}</p>
        </aside>
    }
}

fn failure_text(failure: &ApiFailure) -> String {
    if failure.network {
        "无法连接网关：无法判断是网关不可达还是本地网络断开。".to_owned()
    } else if failure.denied() {
        "访问被拒绝：需要重新提供凭据。".to_owned()
    } else {
        match &failure.envelope {
            Some(envelope) => format!(
                "网关返回 {}：{}（stage={}）。",
                failure
                    .status
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "未知状态".into()),
                envelope.error,
                envelope.stage
            ),
            None => failure
                .status
                .map(|s| format!("网关返回 {s}；不是网络不可达。"))
                .unwrap_or_else(|| "网关响应无法解析。".into()),
        }
    }
}

#[component]
fn FaceRow(
    label: &'static str,
    face: Option<InterfaceStateView>,
    unconfirmed: Option<String>,
) -> impl IntoView {
    let (admin, addresses) = match &face {
        None => (None, None),
        Some(view) => (view.admin_state.clone(), view.addresses.clone()),
    };
    // An unconfirmed face shows its named absence, not "not provided" twice and
    // never a value borrowed from another face.
    let body = match unconfirmed {
        Some(reason) => view! { <span class="secondary">"—（" {reason} "）"</span> }.into_view(),
        None => view! {
            <span>
                {match admin {
                    None => view! { <span class="secondary">"未提供"</span> }.into_view(),
                    Some(admin) => view! { <span class="mono">{admin}</span> }.into_view(),
                }}
                {match addresses {
                    None => view! { <span class="secondary">" · 地址未提供"</span> }.into_view(),
                    Some(list) if list.is_empty() => view! { <span class="secondary">" · 无地址（取到了空）"</span> }.into_view(),
                    Some(list) => view! {
                        <ul class="addresses">
                            {list.into_iter().map(|address| {
                                let family = address.family.clone();
                                let canonical = address.canonical();
                                let origin = address.origin.clone().unwrap_or_else(|| "未提供".into());
                                view! { <li class="mono">{family} " " {canonical} " origin=" {origin}</li> }
                            }).collect::<Vec<_>>()}
                        </ul>
                    }.into_view(),
                }}
            </span>
        }.into_view(),
    };
    view! { <div class="evidence-field"><dt>{label}</dt><dd>{body}</dd></div> }
}

/// The four faces, side by side. `applied` is shown only when the owner has
/// confirmed it; it is never filled from `actual`.
#[component]
fn StateBlock(view: ConfigView) -> impl IntoView {
    // The UI's own label plus the gateway's reason: an unconfirmed apply is a
    // named absence, never a value borrowed from `actual`.
    let applied_reason = view.applied.is_none().then(|| {
        format!(
            "owner 未确认：{}",
            view.applied_unavailable_reason
                .clone()
                .unwrap_or_else(|| "后端未提供原因".into())
        )
    });
    view! {
        <section class="card" aria-labelledby="config-faces-title">
            <h3 id="config-faces-title">"当前状态（四面分列）"</h3>
            <dl class="evidence-list">
                <FaceRow label="desired" face=view.desired.clone() unconfirmed=None/>
                <FaceRow label="effective" face=view.effective.clone() unconfirmed=None/>
                <FaceRow label="applied" face=view.applied.clone() unconfirmed=applied_reason/>
                <FaceRow label="actual" face=view.actual.clone() unconfirmed=None/>
            </dl>
            <p class="meta">"来源：GET /api/v1/network/interfaces/{id}/config 的 desired / effective / applied / actual。L2 值原样显示。"</p>
        </section>
    }
}

/// The headline of the refused write area. It names the state, so the operator
/// sees which of the storage failures happened, not one merged "error".
fn storage_readonly_title(health: crate::write::StorageHealth) -> &'static str {
    match health {
        crate::write::StorageHealth::LockUnpersisted => "写入口已锁定：幂等 key 未能持久化（只读）",
        crate::write::StorageHealth::Partial => "写入口已关闭：存储剩余配额不足（只读）",
        _ => "写入口已关闭：无法持久化幂等 key（只读）",
    }
}

fn storage_readonly_body(health: crate::write::StorageHealth) -> &'static str {
    match health {
        crate::write::StorageHealth::LockUnpersisted => {
            "本页已提交、但结果未能确认，而这次提交的幂等 key 无法写入 sessionStorage：锁定只存在于本页内存中，刷新会丢弃它并使写入口重新可用。请在本页按原幂等 key 重查，直到结果被确认；不要刷新该页面。"
        }
        _ => {
            "本页不渲染表单。写路径要求 sessionStorage 能以幂等 key 的实际长度保存未确认提交的 key：刷新后仍要靠它锁定写入口，否则刷新就等于给未决提交换一把新 key 的出口。"
        }
    }
}

/// The one honest exit from the read-only state, when there is one. A refused
/// store is a condition of the browser, not of this page: reloading re-measures
/// the same store and the same named state, so the page offers exactly that and
/// nothing more. A lock that lives only in memory is the opposite case — the
/// reload would release it — so no reload is offered, only the re-query that
/// accounts for the key.
fn storage_readonly_exit(app: AppContext, health: crate::write::StorageHealth) -> impl IntoView {
    if health.unpersisted_lock() {
        let key = app.unresolved_key.get();
        view! {
            <p id="storage-refresh-hazard" class="meta">
                "刷新会丢弃这个只存在于内存中的锁；不得用刷新作为解锁手段。"
            </p>
            {key.map(|key| view! {
                <button class="button secondary" type="button" id="storage-requery-by-key"
                        on:click=move |_| requery_unresolved_key(app, key.clone())>"按原幂等 key 重查"</button>
            })}
        }
        .into_view()
    } else {
        view! {
            <p class="meta">
                "可以恢复 sessionStorage 的可用空间或写入权限后重新加载页面，或改用本地 CLI。"
            </p>
            <button class="button secondary" type="button" id="storage-recheck"
                    on:click=move |_| {
                        // A manual re-measure, for a store that was repaired while
                        // this page stayed open. It never offers the form itself:
                        // the render above decides that from the measurement.
                        crate::ui::refresh_storage_health(app);
                    }>"重新检测存储"</button>
        }
        .into_view()
    }
}

#[component]
fn WriteArea(app: AppContext, w: Write, id: String, view: ConfigView) -> impl IntoView {
    view! {
        <section class="card" aria-labelledby="write-title">
            <h3 id="write-title">"变更"</h3>
            {move || {
                // Fail closed on the storage the lock depends on, before any other
                // reason: without a store that can hold the lock, an unknown
                // outcome cannot survive a refresh, so no form may be offered at
                // all. The value is re-measured on every render — a page that just
                // lost its store, or that holds a lock it failed to write, must
                // not keep an entry it can no longer make safe.
                //
                // The tracked read is what makes a loss mid-page visible: the
                // measurement publishes a changed answer, and this closure re-runs
                // on it. It converges because the measurement only writes a value
                // that differs.
                let _ = app.storage_health.get();
                let storage_health = crate::ui::refresh_storage_health(app);
                let mut blockers = config_blockers(&view, BUILD);
                if !app.key_requery.get() {
                    blockers.push(Blocker {
                        code: "no_key_requery",
                        reason: "后端未提供按幂等 key 重查，无法安全处理提交结果未知".into(),
                        alternative: None,
                    });
                }
                if storage_health.write_entries_disabled() {
                    // Named read-only state, not a silent disappearance: the reason
                    // says which storage condition caused it and the CLI path stays
                    // available. `data-storage-state` carries the same word for the
                    // acceptance gate, so no run has to guess from prose.
                    blockers.extend(storage_blocker(storage_health));
                    return view! {
                        <div id="storage-readonly" class="storage-readonly"
                             data-storage-state=storage_health.blocker_code()>
                            {Notice("warn", storage_readonly_title(storage_health).into(), view! {
                                <p>{storage_readonly_body(storage_health)}</p>
                                <BlockerList blockers/>
                                <p>"只读视图与总览、接口清单照常可用。"</p>
                            }.into_view())}
                            {storage_readonly_exit(app, storage_health)}
                            <CliBlock cli=cli_template(&view)/>
                        </div>
                    }.into_view();
                }
                if !write_entry_enabled(app.viewport.get()) {
                    // The form is not rendered at all below 1024: a half-filled
                    // form that is refused afterwards is the failure this avoids.
                    return view! {
                        <div>
                            {Notice("warn", "当前视口为降级只读区（<1024），v0.2.0 不提供写入口".into(), view! {
                                <p>"此宽度下配置态不渲染表单。请在 1024 px 及以上视口操作，或使用本地替代路径。"</p>
                            }.into_view())}
                            <CliBlock cli=cli_template(&view)/>
                        </div>
                    }.into_view();
                }
                if !blockers.is_empty() {
                    return view! {
                        <div>
                            {Notice("warn", "写入口不可用".into(), view! { <BlockerList blockers/> }.into_view())}
                            <CliBlock cli=cli_template(&view)/>
                        </div>
                    }.into_view();
                }
                view! { <WriteFormArea app w id=id.clone() view=view.clone()/> }.into_view()
            }}
        </section>
    }
}

#[component]
fn WriteFormArea(app: AppContext, w: Write, id: String, view: ConfigView) -> impl IntoView {
    // Shared, so each event handler can own a cheap handle without the view
    // being moved out of the form once.
    let view = Arc::new(view);
    let summary_ref = NodeRef::<html::Div>::new();
    // Only a failed submit moves focus into the summary; blur validation never does.
    create_effect(move |_| {
        let _ = w.summary_focus.get();
        if let Some(node) = summary_ref.get() {
            let _ = node.focus();
        }
    });
    let apply_id = id.clone();
    let plan_id = id.clone();
    let confirm_id = id.clone();
    let touch = move |field: &'static str, message: Option<String>| {
        w.summary.update(|errors| {
            errors.retain(|error| error.field != field);
            if let Some(message) = message {
                errors.push(FieldError { field, message });
            }
        });
    };
    let field_error = move |field: &'static str| {
        w.summary
            .get()
            .into_iter()
            .find(|error| error.field == field)
    };
    // Every reason the execute button is unavailable, derived once so the button
    // and its readable reason can never disagree.
    let blockers_view = view.clone();
    let is_locked = move || writes_locked(submit_state(w.outcome.get().as_ref()));
    let blockers = create_memo(move |_| -> Vec<Blocker> {
        if is_locked() {
            return vec![Blocker {
                code: "unknown_outcome",
                reason: "提交结果未知：不得换 key 再提交；唯一出口是按原幂等 key 重查".into(),
                alternative: None,
            }];
        }
        if w.planning.get() {
            return vec![Blocker {
                code: "busy",
                reason: "正在生成计划…".into(),
                alternative: None,
            }];
        }
        if w.submitting.get() {
            return vec![Blocker {
                code: "busy",
                reason: "正在提交…".into(),
                alternative: None,
            }];
        }
        match build_change(&form_of(w), &blockers_view) {
            Err(_) => vec![Blocker {
                code: "form",
                reason: "表单尚未填写完整；请先生成计划".into(),
                alternative: None,
            }],
            Ok(change) => execute_blockers(
                &blockers_view,
                w.plan.get().as_ref(),
                &change,
                now_seconds(),
            ),
        }
    });
    let summary_seen = w.summary_seen;
    let fields_view = view.clone();
    let label_view = view.clone();
    let panel_view = view.clone();
    let candidates = replace_candidates(&view);
    let plan_view = view.clone();
    let execute_view = view.clone();
    let basis_view = view.clone();
    view! {
        <div>
            {move || summary_seen.get().then(|| view! {
                <div class="error-summary-slot" class:empty=move || w.summary.get().is_empty()>
                    {move || {
                        let errors = w.summary.get();
                        if errors.is_empty() {
                            None
                        } else {
                            Some(view! {
                                <div id="write-error-summary" role="alert" tabindex="-1"
                                     aria-labelledby="write-error-summary-title" node_ref=summary_ref>
                                    <strong id="write-error-summary-title">"需要修正："</strong>
                                    <ul>
                                        {errors.into_iter().map(|error| view! {
                                            <li><a href=format!("#{}", error.field)>{error.message}</a></li>
                                        }).collect::<Vec<_>>()}
                                    </ul>
                                </div>
                            }.into_view())
                        }
                    }}
                </div>
            }.into_view())}
            <h4 id="write-action-label">"动作"</h4>
            <div id="write-action" class="action-group" role="radiogroup" aria-labelledby="write-action-label">
                {WriteAction::ALL.into_iter().map(|action| {
                    let action_view = view.clone();
                    let unsupported = action_blockers(&view, action).first().map(|blocker| blocker.reason.clone());
                    let chosen = move || w.action.get() == Some(action);
                    match unsupported {
                        // Not writable: no control is rendered, only the reason, so
                        // the ring can neither select it nor stop on it.
                        Some(reason) => view! {
                            <div class="action-unavailable">
                                <span class="mono">{action.wire()}</span>
                                <span class="secondary">"不可写：" {reason}</span>
                            </div>
                        }.into_view(),
                        None => view! {
                            <button type="button" role="radio" aria-checked=move || aria_flag(chosen())
                                    tabindex=move || if chosen() { "0" } else { "-1" }
                                    disabled=is_locked
                                    on:click=move |_| { w.action.set(Some(action)); w.plan.set(None); }
                                    on:keydown=move |event: KeyboardEvent| {
                                        // The ring holds only writable actions: an
                                        // action the backend did not declare writable
                                        // is skipped, never landed on.
                                        let forward = match event.key().as_str() {
                                            "ArrowRight" | "ArrowDown" => Some(true),
                                            "ArrowLeft" | "ArrowUp" => Some(false),
                                            _ => None,
                                        };
                                        if let Some(forward) = forward {
                                            event.prevent_default();
                                            if let Some(target) = next_writable_action(&action_view, action, forward) {
                                                w.action.set(Some(target));
                                                w.plan.set(None);
                                                if let Some(element) = document().get_element_by_id(&format!("write-action-{}", target.wire())) {
                                                    let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
                                                }
                                            }
                                        }
                                    }
                                    id=format!("write-action-{}", action.wire())>
                                <span class="mono">{action.wire()}</span>
                            </button>
                        }.into_view(),
                    }
                }).collect::<Vec<_>>()}
            </div>
            <p class="meta">"作用域固定为单个接口、单个动作；v0.2.0 不提供批量或“全部”写入口。"</p>

            {move || match w.action.get() {
                Some(WriteAction::AdminUp) | Some(WriteAction::AdminDown) => view! {
                    <fieldset class="form-field">
                        <legend>"目标管理状态（初值来自 desired.admin_state）"</legend>
                        <label for="write-admin-up">
                            <input id="write-admin-up" type="radio" name="write-admin" value="up"
                                   prop:checked=move || w.action.get() == Some(WriteAction::AdminUp)
                                   disabled=is_locked
                                   on:change=move |_| { w.action.set(Some(WriteAction::AdminUp)); w.plan.set(None); }/>
                            "up"
                        </label>
                        <label for="write-admin-down">
                            <input id="write-admin-down" type="radio" name="write-admin" value="down"
                                   prop:checked=move || w.action.get() == Some(WriteAction::AdminDown)
                                   disabled=is_locked
                                   on:change=move |_| { w.action.set(Some(WriteAction::AdminDown)); w.plan.set(None); }/>
                            "down"
                        </label>
                    </fieldset>
                }.into_view(),
                Some(WriteAction::Ipv4Add) | Some(WriteAction::Ipv4Replace) => view! {
                    <div>
                        {if w.action.get() == Some(WriteAction::Ipv4Replace) {
                            Some(view! {
                                <div class="form-field">
                                    <label for="write-replace-target">"被替换地址（仅 Loimi 显式管理且内核已观察到的 IPv4）"</label>
                                    <select id="write-replace-target" prop:value=w.target
                                            aria-invalid=move || aria_flag(field_error("write-replace-target").is_some())
                                            aria-describedby="write-replace-target-error"
                                            disabled=is_locked
                                            on:change=move |event| { w.target.set(event_target_value(&event)); w.plan.set(None); }>
                                        <option value="">"请选择"</option>
                                        {candidates.iter().map(|candidate| {
                                            let canonical = candidate.address.canonical();
                                            let reason = candidate.reason.clone();
                                            view! {
                                                <option value=canonical.clone() disabled=!candidate.selectable>
                                                    {canonical.clone()}
                                                    {reason.map(|reason| format!("（{reason}）"))}
                                                </option>
                                            }
                                        }).collect::<Vec<_>>()}
                                    </select>
                                    <p id="write-replace-target-error" class="field-error">{move || field_error("write-replace-target").map(|error| error.message).unwrap_or_default()}</p>
                                    {if candidates.iter().all(|candidate| !candidate.selectable) {
                                        Some(view! {
                                            <div class="empty">
                                                <p>"该接口没有可替换的 IPv4 地址（观察于 " <Timestamp value=fields_view.captured_at.clone()/> "）。"</p>
                                                <button class="button secondary" type="button" disabled=is_locked on:click=move |_| { w.action.set(Some(WriteAction::Ipv4Add)); w.plan.set(None); }>"添加地址"</button>
                                            </div>
                                        }.into_view())
                                    } else {
                                        None
                                    }}
                                </div>
                            }.into_view())
                        } else {
                            None
                        }}
                        <div class="form-field">
                            <label for="write-address">"IPv4 地址"</label>
                            <input id="write-address" class="mono" type="text" inputmode="decimal" autocomplete="off"
                                   prop:value=w.address
                                   aria-invalid=move || aria_flag(field_error("write-address").is_some())
                                   aria-describedby="write-address-help write-address-error"
                                   disabled=is_locked
                                   on:input=move |event| { w.address.set(event_target_value(&event)); w.plan.set(None); }
                                   on:blur=move |_| {
                                       // No premature validation: only what was typed is checked.
                                       let value = w.address.get();
                                       if !value.trim().is_empty() {
                                           touch("write-address", validate_ipv4_syntax(value.trim()).err());
                                       }
                                   }/>
                            <p id="write-address-help" class="meta">"只做语法校验（四段 0–255）；不自动补全前缀，不改写为网络地址。"</p>
                            <p id="write-address-error" class="field-error">{move || field_error("write-address").map(|error| error.message).unwrap_or_default()}</p>
                        </div>
                        <div class="form-field">
                            <label for="write-prefix">"前缀长度"</label>
                            <input id="write-prefix" class="mono" type="text" inputmode="numeric" autocomplete="off"
                                   prop:value=w.prefix
                                   aria-invalid=move || aria_flag(field_error("write-prefix").is_some())
                                   aria-describedby="write-prefix-help write-prefix-error"
                                   disabled=is_locked
                                   on:input=move |event| { w.prefix.set(event_target_value(&event)); w.plan.set(None); }
                                   on:blur=move |_| {
                                       let value = w.prefix.get();
                                       if !value.trim().is_empty() {
                                           touch("write-prefix", validate_prefix_syntax(value.trim()).err());
                                       }
                                   }/>
                            <p id="write-prefix-help" class="meta">"只校验是否为整数；取值范围由网关判定并原样显示其拒绝。"</p>
                            <p id="write-prefix-error" class="field-error">{move || field_error("write-prefix").map(|error| error.message).unwrap_or_default()}</p>
                        </div>
                        <p class="meta">"v0.2.0 不提供删除地址入口；撤销只能用 replace 覆盖为原值。"</p>
                    </div>
                }.into_view(),
                None => view! { <p class="secondary">"尚未选择动作。"</p> }.into_view(),
            }}
            <p class="meta">
                "依据 revision " <span class="mono">{view.config_revision.clone().unwrap_or_else(|| "未提供".into())}</span>
                "（只读显示，不可手输）"
                {move || basis_mark(basis_view.config_revision.as_deref(), w.conflict.get().as_ref()).map(|mark| view! {
                    <span id="basis-stale" class="stale-mark">
                        "已过期：网关已拒绝以此 revision 的提交；网关当前为 "
                        <span class="mono">{mark.current_revision}</span>
                        "（来源 " {mark.current_source} "）；此依据不可用于提交"
                    </span>
                })}
            </p>

            <div class="action-row">
                <button class="button secondary" type="button" id="generate-plan"
                        aria-busy=move || aria_flag(w.planning.get())
                        disabled=move || w.planning.get() || w.submitting.get() || is_locked()
                        on:click=move |_| start_plan(app, w, plan_id.clone(), plan_view.as_ref().clone())>
                    {move || if w.planning.get() { "正在生成计划…" } else { "生成计划" }}
                </button>
                <button class="button primary" type="button" id="execute"
                        aria-describedby="execute-reason"
                        aria-busy=move || aria_flag(w.submitting.get())
                        disabled=move || !blockers.get().is_empty()
                        on:click=move |_| {
                            let Some(action) = w.action.get() else { return };
                            let Some(plan) = w.plan.get() else { return };
                            // An action that can cut the management session, and any
                            // plan that declares irreversible points, may only be
                            // submitted through the modal: `confirm_irreversible` is
                            // true only because a human accepted it there.
                            if !needs_confirmation(&plan, action) {
                                start_apply(app, w, apply_id.clone(), false);
                                return;
                            }
                            let Ok(change) = build_change(&form_of(w), &execute_view) else { return };
                            let impact = plan.impact.as_ref();
                            let confirm_id = confirm_id.clone();
                            app.dialog.set(Some(DialogSpec {
                                title: format!("确认：{}", execute_label(&form_of(w), &execute_view.name)),
                                consequence: "提交后会立即创建 operation 并开始执行；此确认框之外不会产生任何副作用。".into(),
                                items: impact
                                    .and_then(|impact| impact.affected.clone())
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|item| format!("受影响对象：{item}"))
                                    .collect(),
                                irreversible: plan
                                    .irreversible_points
                                    .clone()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|point| format!("步骤 {}：{}", point.step_id, point.description))
                                    .collect(),
                                cli: cli_for_config(&execute_view, &change),
                                confirm_label: format!("确认{}", execute_label(&form_of(w), &execute_view.name)),
                                on_confirm: Rc::new(move || start_apply(app, w, confirm_id.clone(), true)),
                            }));
                        }>
                    {move || if w.submitting.get() { "正在提交…".to_owned() } else { execute_label(&form_of(w), &label_view.name) }}
                </button>
            </div>
            <p id="execute-reason" class="meta blocker-reason">
                {move || blockers.get().into_iter().map(|blocker| blocker.reason).collect::<Vec<_>>().join("；")}
            </p>
            <p class="sr-only" role="status">{move || if w.planning.get() { "正在生成计划…" } else { "" }}</p>

            {move || w.plan.get().map(|plan| view! { <PlanPanel plan view=panel_view.as_ref().clone()/> }.into_view())}

            {move || {
                let key = w.idem_key.get();
                if key.is_empty() {
                    None
                } else {
                    Some(view! { <p class="meta">"本次意图的幂等 key（非秘密）：" <span class="mono">{key}</span></p> }.into_view())
                }
            }}
            {move || {
                let cli_view = view.clone();
                match build_change(&form_of(w), &cli_view) {
                    Ok(change) => view! { <CliBlock cli=cli_for_config(&cli_view, &change)/> }.into_view(),
                    Err(_) => view! { <CliBlock cli=cli_template(&cli_view)/> }.into_view(),
                }
            }}
            <p class="meta">"生成计划与重新读取是证据收集；执行是本屏唯一的阶段转换。"</p>
        </div>
    }
}

/// Everything that reports what a plan or a submit did. It is rendered by the
/// drawer outside the configuration branch, so the region itself survives a
/// re-read of the configuration and keeps the focus a submit gave it.
#[allow(non_snake_case)]
fn WriteStatus(app: AppContext, w: Write, id: String) -> impl IntoView {
    let conflict_id = id.clone();
    let expired_id = id;
    view! {
        <div>
            {move || w.plan_failure.get().map(|outcome| view! {
                <div>
                    {match outcome {
                        ApplyOutcome::Unknown => Notice("warn", "计划生成结果未知".into(), view! {
                            <p>"无法判断网关是否返回了计划。计划按合同无副作用（不落盘、不建 operation、不触碰内核），可重新生成计划。"</p>
                        }.into_view()),
                        ApplyOutcome::Expired(rejection) => Notice("warn", "计划不可用（410）".into(), view! {
                            <p>{format!("stage={} · kind={}：{}", rejection.stage, rejection.kind.clone().unwrap_or_else(|| "未提供".into()), rejection.message)}</p>
                        }.into_view()),
                        ApplyOutcome::InvalidInput(rejection) | ApplyOutcome::Rejected(rejection) => Notice("danger", "计划被拒绝".into(), view! {
                            <p>{format!("HTTP {} · stage={} · kind={}：{}", rejection.status, rejection.stage, rejection.kind.clone().unwrap_or_else(|| "未提供".into()), rejection.message)}</p>
                            <p>"表单输入已保留。"</p>
                        }.into_view()),
                        _ => Notice("warn", "计划未生成".into(), view! { <p>"请重新读取后重试。"</p> }.into_view()),
                    }}
                </div>
            }.into_view())}

            {move || {
                let conflict_id = conflict_id.clone();
                w.conflict.get().map(move |conflict| view! {
                <div>
                    {NoticeRole("warn", "alert", "配置已被其他写入者更新（409 revision_conflict）".into(), view! {
                        <dl class="evidence-list">
                            <div class="evidence-field"><dt>"我提交的 expected_revision"</dt><dd class="mono">{conflict.expected_revision.clone()}</dd></div>
                            <div class="evidence-field"><dt>"后端当前 revision"</dt><dd class="mono">{conflict.current_revision.clone()}</dd></div>
                            <div class="evidence-field"><dt>"当前 revision 来源"</dt><dd>{conflict.current_source}</dd></div>
                        </dl>
                        <ul>{conflict.summary.iter().map(|line| view! { <li>{line.clone()}</li> }).collect::<Vec<_>>()}</ul>
                        <p>"我方输入已保留；冲突为零副作用：本次提交没有改变任何配置。"</p>
                        <button class="button secondary" type="button" id="reread-and-replan"
                                on:click=move |_| {
                                    let id = conflict_id.clone();
                                    spawn_local(async move {
                                        if let Some(fresh) = reread(app, w, &id).await {
                                            w.conflict.set(None);
                                            start_plan(app, w, id, fresh);
                                        }
                                    });
                                }>"重新读取并重新计划"</button>
                    }.into_view())}
                </div>
            }.into_view())
            }}

            {move || {
                let expired_id = expired_id.clone();
                match w.outcome.get() {
                None => None,
                Some(SubmitOutcome::Accepted(operation)) => {
                    let operation_id = operation.id.clone().unwrap_or_default();
                    let target = operation.target.as_ref().map(|target| target.id.clone()).unwrap_or_default();
                    let action = operation.action.clone().unwrap_or_else(|| "未提供".into());
                    let observed = operation.captured_at.clone();
                    Some(view! {
                        <div>
                            {Notice("info", "已受理".into(), view! {
                                <p>"operation " <span class="mono">{operation_id.clone()}</span>
                                   "（目标 " <span class="mono">{target}</span> "，动作 " <span class="mono">{action}</span> "）· 观察于 " <Timestamp value=observed/></p>
                                <button class="button secondary" type="button" id="view-operation"
                                        on:click=move |_| navigate(app, &format!("/operations/{operation_id}"))>"查看 operation"</button>
                            }.into_view())}
                        </div>
                    }.into_view())
                }
                Some(SubmitOutcome::Rejected(rejection)) => Some(view! {
                    <div>
                        {Notice("danger", "提交被拒绝".into(), view! {
                            <p>{format!("HTTP {} · stage={} · kind={}：{}", rejection.status, rejection.stage, rejection.kind.clone().unwrap_or_else(|| "未提供".into()), rejection.message)}</p>
                            <p>"表单输入已保留。网关未声明“未产生任何副作用”，因此界面不作此断言。"</p>
                            <button class="button secondary" type="button" on:click=move |_| w.reload.update(|n| *n += 1)>"重新读取配置"</button>
                        }.into_view())}
                    </div>
                }.into_view()),
                Some(SubmitOutcome::Expired(rejection)) => Some(view! {
                    <div>
                        {Notice("warn", "计划已过期或前置条件失败（410）".into(), view! {
                            <p>{format!("stage={} · kind={}：{}", rejection.stage, rejection.kind.clone().unwrap_or_else(|| "未提供".into()), rejection.message)}</p>
                            <button class="button secondary" type="button" on:click=move |_| {
                                if let Load::Ready(view) = w.config.get_untracked() {
                                    start_plan(app, w, expired_id.clone(), view);
                                }
                            }>"重新生成计划"</button>
                        }.into_view())}
                    </div>
                }.into_view()),
                Some(SubmitOutcome::IdempotencyConflict) => Some(view! {
                    <div>
                        {Notice("warn", "幂等 key 已绑定到另一份意图（409 idempotency_conflict）".into(), view! {
                            <p>"同一 key 不能用于不同的计划。请查看该 key 已绑定的 operation。"</p>
                            <button class="button secondary" type="button" on:click=move |_| requery_by_key(app, w, w.idem_key.get())>"查看该 key 已绑定的 operation"</button>
                        }.into_view())}
                    </div>
                }.into_view()),
                Some(SubmitOutcome::Unknown { key, observed_at }) => Some(view! {
                    <div>
                        {Notice("warn", "提交结果未知：无法判断变更是否已受理".into(), view! {
                            <p>"幂等 key（非秘密）：" <span class="mono">{key.clone()}</span> " · 观察于 " <Timestamp value=observed_at/></p>
                            <p>"不会自动重发，也不会换 key 重试。唯一出口是按幂等 key 重查。"</p>
                            <p>"表单已锁定：动作、输入、生成计划与执行都不可用，直到按原 key 重查得到结果。"</p>
                            <button class="button secondary" type="button" id="requery-by-key"
                                    on:click=move |_| requery_by_key(app, w, key.clone())>"按幂等 key 查询该 operation"</button>
                        }.into_view())}
                    </div>
                }.into_view()),
                Some(SubmitOutcome::KeyNotFound { key, observed_at }) => Some(view! {
                    <div>
                        {Notice("warn", "未找到该幂等 key 的记录".into(), view! {
                            <p>"幂等 key " <span class="mono">{key.clone()}</span> " · 观察于 " <Timestamp value=observed_at/> "。这不证明变更从未执行。"</p>
                            <p>"表单仍已锁定：结果仍未确认，不得换 key 再提交；唯一出口是按原 key 再次重查。"</p>
                            <button class="button secondary" type="button" id="requery-by-key-again"
                                    on:click=move |_| requery_by_key(app, w, key.clone())>"按原幂等 key 再次重查"</button>
                        }.into_view())}
                    </div>
                }.into_view()),
                }
            }}
            {move || w.requery_note.get().map(|note| view! { <p class="field-error" role="alert">{note}</p> })}
        </div>
    }
}

#[component]
fn PlanPanel(plan: Plan, view: ConfigView) -> impl IntoView {
    let steps = plan.steps.clone().unwrap_or_default();
    let points = plan.irreversible_points.clone().unwrap_or_default();
    let impact = plan.impact.clone();
    let self_lock = plan.self_lock.clone();
    let validity = plan.validity.clone();
    let revisions = plan.expected_revisions.clone();
    let warnings = plan.warnings.clone();
    let is_ipv4 = plan
        .change
        .as_ref()
        .is_some_and(|change| change.action.starts_with("ipv4"));
    let _ = view;
    view! {
        <section class="plan-panel" aria-labelledby="plan-title">
            <h4 id="plan-title">"计划评审"</h4>
            <p class="meta">"计划无副作用：未落盘、未创建 operation、未触碰内核。生成计划不等于已执行。"</p>
            <h5>"步骤"</h5>
            <ol class="step-list">
                {steps.into_iter().map(|step| {
                    let irreversible = step.irreversible;
                    view! {
                        <li>
                            <span class="mono">{step.id}</span> " " {step.title}
                            {if irreversible {
                                Some(view! { <span class="irreversible-mark"><span aria-hidden="true">"◆"</span>" 不可逆点"</span> }.into_view())
                            } else {
                                None
                            }}
                        </li>
                    }
                }).collect::<Vec<_>>()}
            </ol>
            <h5>"不可逆点"</h5>
            {if points.is_empty() {
                view! { <p>"计划声明此变更没有不可逆点。"</p> }.into_view()
            } else {
                view! {
                    <ul>{points.into_iter().map(|point| view! { <li><span class="mono">{point.step_id}</span> "：" {point.description}</li> }).collect::<Vec<_>>()}</ul>
                }.into_view()
            }}
            <h5>"影响范围"</h5>
            {match impact {
                None => view! { <p>"影响范围未提供。"</p> }.into_view(),
                Some(impact) => view! {
                    <div>
                        <p>"scope " <span class="mono">{impact.scope}</span> " · management_loss_risk " <span class="mono">{impact.management_loss_risk}</span></p>
                        <ul>{impact.affected.clone().unwrap_or_default().into_iter().map(|item| view! { <li class="mono">{item}</li> }).collect::<Vec<_>>()}</ul>
                        <p class="meta">"证据：" {impact.evidence}</p>
                    </div>
                }.into_view(),
            }}
            <h5>"自锁评估"</h5>
            {match self_lock {
                None => view! { <p>"自锁评估未提供。"</p> }.into_view(),
                Some(self_lock) => view! {
                    <div>
                        <p>"blocked " <span class="mono">{self_lock.blocked.to_string()}</span> "：" {self_lock.reason}</p>
                        {self_lock.alternative_path.map(|path| view! { <p class="meta">"后端给出的替代路径说明：" {path}</p> })}
                    </div>
                }.into_view(),
            }}
            <h5>"依据 revision"</h5>
            <p>{match revisions { Some(list) if !list.is_empty() => list.join("、"), _ => "计划未声明依据 revision".into() }}</p>
            <h5>"有效期"</h5>
            {match validity {
                None => view! { <p>"有效期未提供。"</p> }.into_view(),
                Some(validity) => view! {
                    <div>
                        <p>{match validity.expires_at { Some(expires) => view! { <span>"过期时刻 " <Timestamp value=expires/></span> }.into_view(), None => view! { <span>"过期时刻未提供"</span> }.into_view() }}</p>
                        <ul>{validity.preconditions.clone().unwrap_or_default().into_iter().map(|item| view! { <li>{item}</li> }).collect::<Vec<_>>()}</ul>
                    </div>
                }.into_view(),
            }}
            <h5>"补偿"</h5>
            <p>{plan.compensation.clone().unwrap_or_else(|| "补偿未提供".into())}</p>
            <p class="meta">"界面不声明自动回滚；以上为后端原样报告。"</p>
            {if is_ipv4 {
                Some(view! { <p class="meta">"v0.2.0 不提供删除地址入口；撤销只能用 replace 覆盖为原值。"</p> }.into_view())
            } else {
                None
            }}
            {if warnings.as_ref().is_some_and(|list| !list.is_empty()) {
                Some(view! { <ul>{warnings.unwrap_or_default().into_iter().map(|warning| view! { <li>{warning}</li> }).collect::<Vec<_>>()}</ul> }.into_view())
            } else {
                None
            }}
        </section>
    }
}

// ---------------------------------------------------------------------------
// operation detail
// ---------------------------------------------------------------------------

/// The signals one polling loop reads and writes. They travel together because
/// they describe a single loop: what it announces, what it has marked stale, and
/// whether it is still allowed to run.
#[derive(Clone, Copy)]
struct PollSignals {
    live: RwSignal<String>,
    stale: RwSignal<bool>,
    exhausted: RwSignal<bool>,
    polling: RwSignal<bool>,
    spent: RwSignal<u32>,
    alive: RwSignal<bool>,
}

/// Bounded polling of a non-terminal operation: a read that never re-applies,
/// pauses while the page is hidden, and stops at a terminal phase or at the
/// attempt ceiling instead of showing "in progress" forever. A hidden page is
/// paused rather than failed: it spends no attempt, so the ceiling counts only
/// the reads that were really made.
async fn poll(app: AppContext, id: String, signals: PollSignals) {
    let PollSignals {
        live,
        stale,
        exhausted,
        polling,
        spent,
        alive,
    } = signals;
    let Some(token) = app.token.get_untracked() else {
        polling.set(false);
        return;
    };
    let mut attempts = 0u32;
    while attempts < POLL_MAX_ATTEMPTS {
        gloo_timers::future::sleep(std::time::Duration::from_millis(u64::from(
            POLL_INTERVAL_MS,
        )))
        .await;
        if !alive.get_untracked() {
            return;
        }
        let after_tick = poll_attempts_after_tick(attempts, document().hidden());
        if after_tick == attempts {
            // Hidden: wait for the next tick without spending an attempt.
            continue;
        }
        attempts = after_tick;
        spent.set(attempts);
        let previous = match app.operation.get_untracked() {
            Load::Ready(operation) => operation.phase.clone(),
            _ => None,
        };
        match crate::write::operation(&token, &id).await {
            Ok(operation)
                if has_observation(
                    &operation.captured_at,
                    &operation.source_revision,
                    &operation,
                ) =>
            {
                stale.set(false);
                let terminal = is_terminal(operation.phase.as_deref());
                let changed = operation.phase != previous;
                if changed || terminal {
                    // One short announcement per phase change, never per poll.
                    live.set(format!(
                        "operation 阶段：{}",
                        present_phase(operation.phase.as_deref()).label
                    ));
                }
                app.operation.set(Load::Ready(operation));
                if terminal {
                    polling.set(false);
                    return;
                }
            }
            Ok(_) => {
                stale.set(true);
                polling.set(false);
                live.set("查询失败：网关响应缺少观察时点或 revision".into());
                return;
            }
            Err(failure) => {
                if failure.denied() {
                    polling.set(false);
                    handle_failure(app, failure);
                    return;
                }
                stale.set(true);
                polling.set(false);
                live.set("查询失败；最后一次成功观察已标注".into());
                return;
            }
        }
    }
    polling.set(false);
    exhausted.set(true);
    live.set("轮询已达上限，未观察到终态".into());
}

#[allow(non_snake_case)]
pub(crate) fn OperationView(app: AppContext, id: String) -> impl IntoView {
    let live = RwSignal::new(String::new());
    let stale = RwSignal::new(false);
    let exhausted = RwSignal::new(false);
    let polling = RwSignal::new(false);
    let spent = RwSignal::new(0u32);
    let alive = RwSignal::new(true);
    let signals = PollSignals {
        live,
        stale,
        exhausted,
        polling,
        spent,
        alive,
    };
    on_cleanup(move || alive.set(false));
    let poll_id = id.clone();
    create_effect(move |_| {
        if let Load::Ready(operation) = app.operation.get()
            && !is_terminal(operation.phase.as_deref())
            && !polling.get_untracked()
        {
            polling.set(true);
            spent.set(0);
            let id = poll_id.clone();
            spawn_local(async move {
                poll(app, id, signals).await;
            });
        }
    });
    let refresh = move |_| {
        stale.set(false);
        exhausted.set(false);
        app.reload.update(|n| *n += 1);
    };
    view! {
        <header class="page-header">
            <h1>"operation 详情 / Operation detail"</h1>
            <p class="secondary">"operation 是独立的一级账本记录。v0.2.0 不提供取消；已受理的变更会继续执行。v0.2.0 未实现 operation 列表。"</p>
        </header>
        {move || match app.operation.get() {
            Load::Idle | Load::Loading => view! { <Placeholder text="正在读取 operation…"/> }.into_view(),
            Load::Failed(failure) => OperationFailure(app, failure).into_view(),
            Load::Ready(operation) => {
                if operation.id.as_deref().is_none_or(str::is_empty) {
                    return view! {
                        {Notice("danger", "该 operation 缺 id".into(), view! {
                            <p>"记录身份缺失；不渲染记录内容。"</p>
                        }.into_view())}
                    }.into_view();
                }
                OperationBody(app, operation, stale.get(), exhausted.get(), polling.get(), spent.get(), refresh).into_view()
            }
        }}
        <p class="sr-only" aria-live="polite">{move || live.get()}</p>
    }
}

#[allow(non_snake_case)]
fn OperationFailure(app: AppContext, failure: ApiFailure) -> impl IntoView {
    let kind = failure
        .envelope
        .as_ref()
        .and_then(|envelope| envelope.kind.clone());
    let stage = failure
        .envelope
        .as_ref()
        .map(|envelope| envelope.stage.clone())
        .unwrap_or_default();
    let message = failure
        .envelope
        .as_ref()
        .map(|envelope| envelope.error.clone())
        .unwrap_or_else(|| "网关未返回具名原因".into());
    let (title, body) = if failure.status == Some(404) {
        (
            "未找到该 operation 记录".to_owned(),
            format!(
                "{message}（stage={stage}）。这不证明变更从未执行；不得把记录消失当作安全重试。"
            ),
        )
    } else if failure.status == Some(410) {
        (
            format!(
                "记录已过保留期（410 · kind={}）",
                kind.clone().unwrap_or_else(|| "未提供".into())
            ),
            format!("{message}。记录已过保留期，不得推断变更未执行。"),
        )
    } else {
        ("无法读取 operation".to_owned(), failure_text(&failure))
    };
    view! {
        <div>
            {Notice("danger", title, view! {
                <p>{body}</p>
                <button class="button secondary" type="button" on:click=move |_| navigate(app, "/network/interfaces")>"查看接口当前状态"</button>
            }.into_view())}
        </div>
    }
}

#[allow(non_snake_case)]
fn OperationBody(
    app: AppContext,
    operation: Operation,
    stale: bool,
    exhausted: bool,
    polling: bool,
    spent: u32,
    refresh: impl Fn(web_sys::MouseEvent) + Copy + 'static,
) -> impl IntoView {
    let phase = present_phase(operation.phase.as_deref());
    let terminal = is_terminal(operation.phase.as_deref());
    let applied_confirmed = owner_confirmed_applied(&operation);
    let target_id = operation
        .target
        .as_ref()
        .map(|target| target.id.clone())
        .unwrap_or_default();
    let effects = operation.effects.clone();
    let revisions = revisions_view(operation.revisions.as_ref());
    let steps = operation.steps.clone();
    let points = operation.irreversible_points.clone().unwrap_or_default();
    let compensation = operation.compensation.clone();
    let recovery = operation.recovery.clone();
    let actions = recovery_actions(recovery.as_ref());
    let record = record_view(operation.record.as_ref());
    let cli = cli_for_operation(&operation);
    let replan_target = target_id.clone();
    let status_target = target_id.clone();
    let plan_action = actions
        .iter()
        .find(|action| action.primary && recovery_action_implementable(&action.wire))
        .cloned();
    let other_actions: Vec<_> = actions
        .iter()
        .filter(|action| !action.primary || !recovery_action_implementable(&action.wire))
        .cloned()
        .collect();
    view! {
        <div>
            <p class="meta observation">
                "观察于 " <Timestamp value=operation.captured_at.clone()/>
                " · revision " <span class="mono">{operation.source_revision.clone()}</span>
                " · L0 · I-（CSR 子集）"
            </p>
            <div class="action-row">
                <button class="button secondary" type="button" id="refresh-operation" on:click=refresh>"重新查询"</button>
            </div>
            {if stale {
                Some(view! {
                    {Notice("warn", "查询失败：以下内容为最后一次成功观察，未刷新".into(), view! {
                        <p>"最后一次成功观察于 " <Timestamp value=operation.captured_at.clone()/> "。无法判断当前阶段。"</p>
                        <button class="button secondary" type="button" on:click=refresh>"重新查询"</button>
                    }.into_view())}
                }.into_view())
            } else {
                None
            }}
            {if exhausted {
                Some(view! {
                    {Notice("warn", "轮询已达上限，未观察到终态".into(), view! {
                        <p>"最后一次成功观察于 " <Timestamp value=operation.captured_at.clone()/> "。"</p>
                        <button class="button secondary" type="button" on:click=refresh>"重新查询"</button>
                    }.into_view())}
                }.into_view())
            } else {
                None
            }}
            {if polling {
                Some(view! { <p class="meta" id="poll-budget">"受限轮询中：每 " {POLL_INTERVAL_MS / 1000} " 秒查询一次，已查询 " {spent} " / 上限 " {POLL_MAX_ATTEMPTS} " 次；页面不可见时暂停且不消耗次数，终态到达即停。"</p> }.into_view())
            } else {
                None
            }}
            {if terminal {
                Some(view! {
                    <div class="action-row">
                        {match operation.phase.as_deref() {
                            Some("needs_recovery") => match plan_action {
                                Some(action) => view! {
                                    <button class="button secondary" type="button" id="recovery-primary"
                                            on:click=move |_| crate::ui::open_interface(app, &replan_target, "config")>{action.label}</button>
                                }.into_view(),
                                None => view! {
                                    <button class="button secondary" type="button" id="view-interface-state"
                                            on:click=move |_| crate::ui::open_interface(app, &status_target, "detail")>"查看接口当前状态"</button>
                                }.into_view(),
                            },
                            _ => view! {
                                <button class="button secondary" type="button" id="view-interface-state"
                                        on:click=move |_| crate::ui::open_interface(app, &status_target, "detail")>"查看接口当前状态"</button>
                            }.into_view(),
                        }}
                    </div>
                }.into_view())
            } else {
                None
            }}

            {Section("operation-identity", "身份", view! {
                <dl class="evidence-list">
                    <Field label="id" value=operation.id.clone().unwrap_or_else(|| "未提供".into())/>
                    <Field label="installation_id" value=operation.installation_id.clone().unwrap_or_else(|| "未提供".into())/>
                    <Field label="operation_owner" value=operation.operation_owner.clone().unwrap_or_else(|| "未提供".into())/>
                    <Field label="request_id" value=operation.request_id.clone().unwrap_or_else(|| "未提供".into())/>
                    <Field label="idempotency_key" value=operation.idempotency_key.clone().unwrap_or_else(|| "未提供".into())/>
                    <Field label="created_at" value=operation.created_at.clone().unwrap_or_else(|| "未提供".into())/>
                    <Field label="updated_at" value=operation.updated_at.clone().unwrap_or_else(|| "未提供".into())/>
                </dl>
                <p class="meta">"可关联、不可代用：request_id 标识一次传输请求，幂等 key 标识某作用域中的重复意图，operation id 才是地址。幂等 key 非秘密，不含令牌。"</p>
            }.into_view())}

            {Section("operation-target", "目标与输入", view! {
                <dl class="evidence-list">
                    <Field label="target" value=operation.target.as_ref().map(|target| format!("{} / {}", target.kind, target.id)).unwrap_or_else(|| "未提供".into())/>
                    <Field label="action" value=operation.action.clone().unwrap_or_else(|| "动作未提供".into())/>
                    <Field label="input_digest" value=operation.input_digest.clone().unwrap_or_else(|| "请求摘要未提供".into())/>
                    <Field label="change（实际请求回显）" value=operation.change.as_ref().map(describe_change).unwrap_or_else(|| "未提供".into())/>
                    <Field label="expected_revision" value=revisions[1].1.clone()/>
                </dl>
                <p class="meta">"回显的是后端记录的实际请求，不是表单输入。"</p>
            }.into_view())}

            {Section("operation-effects", "阶段与效果向量", view! {
                <div>
                    <p>"阶段（L2）：" <Presented presented=phase.clone()/>
                        {if applied_confirmed { " · owner 已确认生效" } else { " · applied 未由 owner 确认，不称已生效" }}</p>
                    <div class="table-scroll">
                        <table aria-labelledby="operation-effects">
                            <caption>"来源：GET /api/v1/operations/{id} 的 effects.*；三列独立，不合并为成功或失败。"</caption>
                            <thead><tr><th scope="col">"列"</th><th scope="col">"状态"</th><th scope="col">"具名原因"</th><th scope="col">"证据"</th></tr></thead>
                            <tbody>
                                {[
                                    ("persisted（配置持久化）", effects.as_ref().and_then(|effects| effects.persisted.clone())),
                                    ("applied（运行生效）", effects.as_ref().and_then(|effects| effects.applied.clone())),
                                    ("actual（实际观察）", effects.as_ref().and_then(|effects| effects.actual.clone())),
                                ].into_iter().map(|(label, effect)| {
                                    let status = present_effect_status(effect.as_ref().map(|effect| effect.status.as_str()));
                                    let reason = effect.as_ref().map(|effect| effect.reason.clone()).unwrap_or_else(|| "未提供".into());
                                    let evidence = effect.as_ref().map(|effect| effect.evidence.join("、")).filter(|list| !list.is_empty()).unwrap_or_else(|| "未提供".into());
                                    view! {
                                        <tr>
                                            <th scope="row">{label}</th>
                                            <td><Presented presented=status/></td>
                                            <td>{reason}</td>
                                            <td class="mono">{evidence}</td>
                                        </tr>
                                    }
                                }).collect::<Vec<_>>()}
                            </tbody>
                        </table>
                    </div>
                    <h3 id="operation-revisions">"revision 五值"</h3>
                    <div class="table-scroll">
                        <table aria-labelledby="operation-revisions">
                            <thead><tr>{revisions.iter().map(|(label, _)| view! { <th scope="col" class="mono">{*label}</th> }).collect::<Vec<_>>()}</tr></thead>
                            <tbody><tr>{revisions.iter().map(|(_, value)| view! { <td class="mono number">{value.clone()}</td> }).collect::<Vec<_>>()}</tr></tbody>
                        </table>
                    </div>
                    <p class="meta">"applied 只有在 owner 确认后才赋值；未确认显示为 —，不由 persisted 或 actual 顶替。"</p>
                </div>
            }.into_view())}

            {Section("operation-steps", "步骤时序", view! {
                <div>
                    {match steps {
                        None => view! { <p>"步骤未提供。"</p> }.into_view(),
                        Some(steps) if steps.is_empty() => view! { <p>"后端返回了空的步骤集合。"</p> }.into_view(),
                        Some(steps) => view! {
                            <ol class="step-list">
                                {steps.into_iter().map(|step| {
                                    let status = present_step_status(step.status.as_deref());
                                    let started = step.started_at.clone();
                                    let finished = step.finished_at.clone();
                                    let error = step.error.clone();
                                    view! {
                                        <li>
                                            <span class="mono">{step.id}</span> " " <strong>{step.title}</strong> " " <Presented presented=status/>
                                            {started.map(|value| view! { <span>" · 起 " <Timestamp value/></span> })}
                                            {finished.map(|value| view! { <span>" · 止 " <Timestamp value/></span> })}
                                            {if step.irreversible {
                                                Some(view! {
                                                    <span class="irreversible-mark">
                                                        <span aria-hidden="true">"◆"</span>
                                                        {if step.irreversible_passed { " 不可逆点（已过）" } else { " 不可逆点（未过）" }}
                                                    </span>
                                                }.into_view())
                                            } else {
                                                None
                                            }}
                                            {error.map(|error| view! {
                                                <p class="field-error">{format!("stage={} · kind={}：{}", error.stage, error.kind, error.message)}</p>
                                            })}
                                        </li>
                                    }
                                }).collect::<Vec<_>>()}
                            </ol>
                        }.into_view(),
                    }}
                </div>
            }.into_view())}

            {Section("operation-irreversible", "不可逆点与补偿", view! {
                <div>
                    {if points.is_empty() {
                        view! { <p>"不可逆点未提供或为空。"</p> }.into_view()
                    } else {
                        view! {
                            <ul>
                                {points.iter().map(|point| {
                                    let passed = irreversible_passed(operation.steps.as_ref(), &point.step_id);
                                    view! {
                                        <li>
                                            <span class="mono">{point.step_id.clone()}</span> "：" {point.description.clone()}
                                            " · " {match passed { Some(true) => "已过", Some(false) => "未过", None => "是否已过未提供" }}
                                        </li>
                                    }
                                }).collect::<Vec<_>>()}
                            </ul>
                        }.into_view()
                    }}
                    <p class="meta">"不可逆点已过不等于失败；它只说明该步骤已经发生。"</p>
                    <h3>"补偿"</h3>
                    {match compensation {
                        None => view! { <p>"补偿未提供。"</p> }.into_view(),
                        Some(compensation) => view! {
                            <div>
                                <p>"attempted " <span class="mono">{compensation.attempted.to_string()}</span>
                                   " · result " <span class="mono">{compensation.result}</span></p>
                                {if compensation.residual.is_empty() {
                                    None
                                } else {
                                    Some(view! { <ul>{compensation.residual.iter().map(|item| view! { <li>{item.clone()}</li> }).collect::<Vec<_>>()}</ul> }.into_view())
                                }}
                                {if compensation.attempted {
                                    Some(view! { <p>"曾经发送过：该 operation 已产生过副作用；补偿不抹去这一事实，也不表示“未修改”。"</p> }.into_view())
                                } else {
                                    None
                                }}
                            </div>
                        }.into_view(),
                    }}
                </div>
            }.into_view())}

            {Section("operation-recovery", "恢复与查询覆盖", view! {
                <div>
                    <h3>"恢复"</h3>
                    {match recovery {
                        None => view! { <p>"恢复事项未提供；不显示为成功或失败。"</p> }.into_view(),
                        Some(recovery) => view! {
                            <div>
                                <p>"state " <span class="mono">{recovery.state.clone().unwrap_or_else(|| "未提供".into())}</span></p>
                                <h4>"已知效果"</h4>
                                {match recovery.known_effects.clone() {
                                    None => view! { <p>"未提供。"</p> }.into_view(),
                                    Some(list) if list.is_empty() => view! { <p>"无。"</p> }.into_view(),
                                    Some(list) => view! { <ul>{list.into_iter().map(|item| view! { <li>{item}</li> }).collect::<Vec<_>>()}</ul> }.into_view(),
                                }}
                                <h4>"owner 恢复项"</h4>
                                {match recovery.owner_recovery_items.clone() {
                                    None => view! { <p>"未提供。"</p> }.into_view(),
                                    Some(list) if list.is_empty() => view! { <p>"无。"</p> }.into_view(),
                                    Some(list) => view! { <ul>{list.into_iter().map(|item| view! { <li>{item}</li> }).collect::<Vec<_>>()}</ul> }.into_view(),
                                }}
                                <h4>"允许的恢复行动"</h4>
                                {if actions.is_empty() {
                                    view! { <p>"后端未给出恢复行动。"</p> }.into_view()
                                } else {
                                    view! {
                                        <ul class="recovery-actions">
                                            {other_actions.iter().map(|action| {
                                                let reason = if !action.enabled {
                                                    action.reason.clone().unwrap_or_else(|| "已禁用".into())
                                                } else {
                                                    "v0.2.0 未实现该恢复行动的界面入口；请按 owner 恢复项与本地 CLI 处理".to_owned()
                                                };
                                                view! {
                                                    <li>
                                                        <button class="button ghost" type="button" disabled=true aria-describedby=format!("recovery-{}", action.wire)>
                                                            {action.label} <span class="mono">{action.wire.clone()}</span>
                                                        </button>
                                                        <span id=format!("recovery-{}", action.wire) class="meta">{reason}</span>
                                                    </li>
                                                }
                                            }).collect::<Vec<_>>()}
                                        </ul>
                                    }.into_view()
                                }}
                                <p class="meta">"恢复动作本身是新的 operation；v0.2.0 不提供一键恢复原状，也不提供重试。"</p>
                            </div>
                        }.into_view(),
                    }}
                    <h3>"查询覆盖与保留期"</h3>
                    <dl class="evidence-list">
                        <Field label="queryable" value=record.queryable.clone()/>
                        <Field label="persists_across_restart" value=record.persists_across_restart.clone()/>
                        <Field label="retention.policy" value=record.policy.clone()/>
                        <Field label="retention.expires_at" value=record.expires_at.clone()/>
                        <Field label="expired" value=record.expired.clone()/>
                    </dl>
                    <p class="meta">"记录不存在或已过保留期都不证明变更从未执行。"</p>
                    <h3>"本地替代路径"</h3>
                    <CliBlock cli=cli/>
                </div>
            }.into_view())}
        </div>
    }
}
