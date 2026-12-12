//! The v0.3.0 LAN management view.
//!
//! This module renders; it decides nothing. Every judgement — which word may be
//! shown, whether a lifecycle control may be pressed and why not, how a lease
//! state is labelled — comes from the pure functions in `crate::lan`, which the
//! host test target exercises without a browser.
//!
//! The view is read-only apart from the two lifecycle verbs the gateway itself
//! publishes (`POST /api/v1/lan/start`, `/stop`). There is no configuration
//! write surface: `[lan]` is file-owned, and `GET /api/v1/lan/config` exists to
//! be read.

use crate::api::{
    ApiFailure, REQUEST_TIMEOUT_MS, format_time, has_observation, missing_observation,
};
use crate::lan::{
    LAN_CLI_START, LAN_CLI_STOP, LanLeases, LanStatus, NAT_CARD_TITLE, NAT_FOREIGN_BACKEND_NOTE,
    SOURCE_VALIDATION_FOREIGN_NOTE, START_AVAILABLE, STOP_AVAILABLE, UNKNOWN_EXIT_LABEL,
    UNKNOWN_NO_OPERATOR_ACTION, UNKNOWN_OUTCOME_LOCKED, UNKNOWN_RESTART_NOT_OFFERED,
    UNKNOWN_SELF_HEAL_LIMIT, after_status_read, available_backends_text, band_alternative,
    band_detail, band_headline, cli_alternative, control_label, control_reason, dhcp_rows,
    dns_rows, forwarding_owner_text, lan_word, lease_state_label, nat_backend, nat_backend_note,
    nested_reason_note, ordered_leases, plan_rows, policy, reason_note, record_refusal,
    source_validation, source_validation_interfaces_text, source_validation_label,
    source_validation_note, state_shape, unknown_outcome, with_unknown_lock,
};
use crate::ui::{AppContext, Load, aria_flag, handle_failure};
use leptos::*;
use std::sync::Arc;
use wasm_bindgen::JsValue;

fn focus_id(id: &str) {
    use wasm_bindgen::JsCast;
    if let Some(element) = crate::ui::document().get_element_by_id(id) {
        let _ = element.unchecked_ref::<web_sys::HtmlElement>().focus();
    }
}

/// An absolute instant with its offset. The shell's own `Timestamp` lives in the
/// write surface; this view keeps its own so a shared component cannot silently
/// start rendering relative time ("刚刚") — the design forbids it.
#[component]
fn Timestamp(#[prop(into)] value: String) -> impl IntoView {
    let formatted = format_time(&value);
    view! { <time class="timestamp mono" datetime=value title=formatted.clone()>{formatted}</time> }
}

/// A lifecycle word as the screen may show it.
///
/// The `id` is a prop, not a constant: this view renders the word twice (the LAN
/// lifecycle and the NAT ownership word), and two elements sharing one id would
/// make `getElementById` — and every IDREF that resolves to either — pick one of
/// them arbitrarily. Each sighting therefore carries its own unique id.
#[component]
fn LanWord(#[prop(into)] id: &'static str, #[prop(into)] state: String) -> impl IntoView {
    let (word, foreign) = lan_word(&state);
    let raw = state.clone();
    view! {
        <span class="status-word" id=id data-state=word
              data-foreign=move || aria_flag(foreign)>
            <span class=format!("status-mark mark-{}", state_shape(word, foreign)) aria-hidden="true"></span>
            {word}
            {if foreign {
                Some(view! { <span class="meta">"（后端返回词表外的值 " <span class="mono">{raw}</span> "）"</span> }.into_view())
            } else { None }}
        </span>
    }
}

/// A definition row. `dl` children only, so a screen reader reads label→value.
#[component]
fn Row(#[prop(into)] label: &'static str, #[prop(into)] value: String) -> impl IntoView {
    view! { <div class="evidence-field"><dt>{label}</dt><dd class="mono">{value}</dd></div> }
}

#[component]
fn Placeholder(#[prop(into)] text: String) -> impl IntoView {
    let limit = (REQUEST_TIMEOUT_MS / 1000) as u32;
    let waited = RwSignal::new(0u32);
    let ticker = gloo_timers::callback::Interval::new(1000, move || {
        waited.update(|n| *n = (*n + 1).min(limit))
    });
    on_cleanup(move || {
        ticker.cancel();
    });
    // Progress is unknowable, so the placeholder states elapsed time against the
    // request ceiling instead of drawing a bar.
    view! {
        <div class="placeholder" aria-busy="true" role="status">
            {text} "（已等待 " {move || waited.get()} " 秒 / 上限 " {limit} " 秒）"
        </div>
    }
}

/// A 200 that carries no observation boundary is not business data and must not
/// be dressed up as an unnamed gateway failure: it is the one case this client
/// refuses on its own, and the sentence says exactly that.
fn missing_observation_failure(error: &ApiFailure) -> bool {
    !error.network && error.envelope.is_none() && error.status == Some(200)
}

fn failure_sentence(error: &ApiFailure) -> String {
    if missing_observation_failure(error) {
        return "网关响应缺少 captured_at 或 source_revision：不呈现业务数据。".into();
    }
    if error.network {
        return "无法连接网关：无法判断是网关不可达还是本地网络断开。本视图无离线快照，因为 LAN 状态只能在网关侧观测。".into();
    }
    if error.denied() {
        return "访问被拒绝：需要重新提供管理凭据。".into();
    }
    match &error.envelope {
        Some(envelope) => format!(
            "网关返回 {}：{}（stage={}{}）。",
            error
                .status
                .map(|status| status.to_string())
                .unwrap_or_else(|| "未知状态".into()),
            envelope.error,
            envelope.stage,
            envelope
                .kind
                .as_deref()
                .map(|kind| format!(", kind={kind}"))
                .unwrap_or_default()
        ),
        None => "网关响应缺少具名原因或可核验的观察元数据；不呈现业务数据。".into(),
    }
}

/// The failure sentence, plus the record refusal's own exit when the envelope
/// named one.
///
/// A record refusal is a *known* `409` with **zero writes**: the record is
/// readable, and the repair is a named action on a named file
/// (`repair_state_path` / `delete_stale_record` / `delete_legacy_baseline`).
/// Reporting only "网关返回 409" would leave the operator with the one word the
/// classification exists to remove, so the action and its note travel with the
/// sentence. Kept as one string because the shell's action region
/// (`#lan-action-status`, `#lan-unknown-shell-note`) is a single live region: two
/// notes there would be two announcements for one answer.
fn refusal_sentence(error: &ApiFailure) -> String {
    let base = failure_sentence(error);
    match record_refusal(error) {
        Some(refusal) => format!(
            "{base}运维动作（网关公布）：{label}。{sentence}",
            label = refusal.action_label(),
            sentence = refusal.sentence(),
        ),
        None => base,
    }
}

#[component]
fn LanFailure(error: ApiFailure, reload: Arc<dyn Fn()>) -> impl IntoView {
    // A record refusal is a known conflicting state, not a broken gateway, and the
    // envelope is the only thing that can say which named file is in the way. The
    // notice therefore carries the action as a labelled evidence row (an exit the
    // page *states*, never a control it cannot carry out: this browser has no
    // privileged channel to any of the three files) and the gateway's own note
    // verbatim beneath it.
    let refusal = record_refusal(&error);
    // The word the title uses: "无法完成观察" would be false for a record refusal —
    // the read *did* answer, and the answer is a named file the operator can repair.
    let title = if error.network {
        "无法连接网关"
    } else if error.denied() {
        "访问被拒绝"
    } else if refusal.is_some() {
        "记录拒绝：网关零写，修法是具名文件上的具名动作"
    } else {
        "无法完成观察"
    };
    // One id for the heading, so a caller can read *this* notice's title rather than
    // searching the page for the string: two notices can be on screen at once.
    let title_id = if refusal.is_some() {
        "lan-record-refusal-title"
    } else {
        "lan-failure-title"
    };
    view! {
        <div class="notice" role="alert">
            <div>
                <strong id=title_id>{title}</strong>
                <p>{failure_sentence(&error)}</p>
                {refusal.clone().map(|refusal| view! {
                    <dl class="evidence-list" id="lan-record-refusal">
                        <Row label="stage（网关命名的环节）" value=refusal.stage.clone()/>
                        <Row label="kind（网关命名的记录拒绝）"
                             value=refusal.kind.clone().unwrap_or_else(|| "—（未提供）".into())/>
                        // The action word is core's (`RECORD_REFUSALS`), carried
                        // verbatim; the label is this page's translation of a word it
                        // publishes, and an unrecognised word is printed as-is.
                        // The action this page *publishes* gets its label; a word it
                        // does not is printed verbatim with the honest fallback above.
                        // The row reads the same thing in both cases (`label / word`
                        // or the raw word), so no row is ever blank.
                        <Row label="运维动作（网关公布）" value=refusal.action_row()/>
                        // Which of the two record-refusal families this kind is:
                        // the four exported namespace words and the pre-global
                        // baseline have different remedies, and core's table is the
                        // only place that decides which is which. A kind outside
                        // both families adds no row rather than a guessed one.
                        {refusal.kind.as_deref()
                            .and_then(crate::lan::record_refusal_family_label)
                            .map(|family| view! {
                                <Row label="拒绝类别（core 分类表）" value=family.to_string()/>
                            })}
                    </dl>
                })}
                {refusal.map(|refusal| view! {
                    <p class="meta" id="lan-record-refusal-note">
                        {format!("网关说明：{}", refusal.operator_action_note)}
                    </p>
                    <p class="meta" id="lan-record-refusal-boundary">
                        {crate::lan::RECORD_ACTION_IS_NOT_A_RESTART}
                    </p>
                    {(!refusal.action_is_known()).then(|| view! {
                        <p class="meta" id="lan-record-refusal-unknown-action">
                            {crate::lan::UNKNOWN_RECORD_OPERATOR_ACTION}
                        </p>
                    })}
                })}
                <button class="button secondary" on:click=move |_| reload()>"重新查询"</button>
            </div>
        </div>
    }
}

/// The lifecycle card: the gateway's word, its reason, and the controls the
/// policy allows. A refused control names why, and the reason is an IDREF the
/// button points at, so the explanation is bound to the control, not adjacent to
/// it by sight alone.
#[component]
fn Lifecycle(app: AppContext, value: LanStatus, configured: bool) -> impl IntoView {
    let enabled = configured;
    let state = value.state.clone();
    // The lock is applied *after* the policy is derived: the last observation the
    // operator can see (word, reason, recovery note) survives, and only the controls
    // become unavailable. An unanswered call is not a state, so it may not overwrite
    // the one the gateway reported.
    //
    // It is a memo, not a value, because `lan_unknown` is a different signal from the
    // status prop: a status change rebuilds this component, but the lock changing does
    // not. Reading the memo from every closure is what keeps the buttons, their labels
    // and their reasons in agreement with the notice the moment the lock is set.
    let base_policy = policy(enabled, &state);
    let recovery_note = base_policy.recovery_note;
    let locked_policy =
        create_memo(move |_| with_unknown_lock(&base_policy, app.lan_unknown.get().is_some()));
    let locked = move || app.lan_unknown.get().is_some();
    let reason = value.reason.clone();
    let note = reason_note(&reason);
    // The word the gateway nested inside the reason it published. `nat_residual`
    // pastes the observation's own reason into its text, and a record fault pastes
    // the record's word one level further down, so a lifecycle reason can carry a
    // more specific fact than its own kind — `forwarding_state_no_namespace` is the
    // one that says the next step exactly (delete the file, record a fresh
    // pre-state). Without this paragraph that word would only ever appear unread in
    // the raw reason beside it.
    let nested = nested_reason_note(&reason);
    let observed = value.captured_at.clone();
    let pending = RwSignal::new(false);
    let feedback = app.lan_action;
    // R-29's read-only band is the app's, not the write path's: a lifecycle verb
    // pressed below 1024 would be a stage transition this view never verified at
    // that width. `write_entry_enabled` is the one place that width rule lives.
    let below = move || !crate::write::write_entry_enabled(app.viewport.get());

    // One action at a time, and only the action the policy allows. Below 1024 the
    // whole view is the read-only band: a pressed control there would be a
    // transition this session never verified at that width.
    let act = move |verb: &'static str| {
        // Under the unknown-outcome lock no verb may be sent at all: the exit is the
        // status read below, and a second call would ask the gateway to decide the
        // slice twice for one unanswered request.
        if pending.get_untracked() || below() || app.lan_unknown.get_untracked().is_some() {
            return;
        }
        let Some(token) = app.token.get_untracked() else {
            return;
        };
        pending.set(true);
        // The shell's copy of "a verb is out": it drives the unload guard, and it
        // lives in the shell so a refresh from another route or a re-render of this
        // card cannot lose it. Cleared when the call answers — including an unknown
        // answer, which replaces the in-flight hazard with the lock's own.
        app.lan_in_flight.set(true);
        feedback.set(Some(match verb {
            "start" => "正在请求启动 LAN：网关会先打开租约账本、应用 NAT，再绑定端口。".into(),
            _ => "正在请求停止 LAN：网关会先解绑端口，再撤销 NAT。".into(),
        }));
        spawn_local(async move {
            let result = if verb == "start" {
                crate::lan::start(&token).await
            } else {
                crate::lan::stop(&token).await
            };
            pending.set(false);
            app.lan_in_flight.set(false);
            match result {
                Ok(status)
                    if has_observation(&status.captured_at, &status.source_revision, &status) =>
                {
                    // The response is the gateway's own next observation: it is
                    // never merged with an optimistic guess.
                    feedback.set(Some(format!(
                        "网关返回：{} （{}）",
                        status.state, status.reason
                    )));
                    app.lan.set(Load::Ready(status));
                    refetch_leases(app);
                    refetch_config(app);
                    focus_id(LAN_STATUS_ID);
                }
                Ok(_) => {
                    feedback.set(Some(
                        "网关响应缺少观察时点或 revision；不呈现业务数据。".into(),
                    ));
                    app.lan.set(Load::Failed(missing_observation()));
                }
                Err(failure) => {
                    if failure.denied() {
                        feedback.set(Some(refusal_sentence(&failure)));
                        handle_failure(app, failure);
                        return;
                    }
                    // An unknown outcome is *not* a failure: the gateway could not say
                    // what the call did, and the work was never cancelled. It is
                    // recorded as its own state with the observation this page was
                    // showing, so the exit read has something to compare against.
                    if let Some(unknown) = unknown_outcome(&failure) {
                        // The baseline is the observation this page was showing when
                        // the verb was pressed. It is read from the signal at press
                        // time rather than captured, so a `String` can never make this
                        // closure non-`Copy` — two buttons share it — and so the
                        // baseline is exactly what the operator saw, not what the
                        // component was constructed with.
                        let recorded = match app.lan.get_untracked() {
                            Load::Ready(shown) => {
                                unknown.with_baseline(&shown.state, &shown.reason)
                            }
                            _ => unknown,
                        }
                        .with_verb(verb);
                        // The lock is written through the shell, which also records
                        // whether the store took it: a lock that only lives in this
                        // page's memory is the one a refresh would release, and the
                        // view names that hazard instead of implying a safe reload.
                        crate::ui::set_lan_unknown(app, Some(recorded.clone()));
                        feedback.set(Some(recorded.sentence()));
                        focus_id(LAN_STATUS_ID);
                        return;
                    }
                    // A record refusal names its own exit and must carry it: a
                    // refused `start` that met a stale record leaves the operator
                    // with a named file to repair, not with a retry.
                    feedback.set(Some(refusal_sentence(&failure)));
                    // A refused verb is not an observation of the new state: re-read,
                    // so the word on screen is the gateway's, not a guess about what
                    // the failed attempt left behind.
                    refetch_status(app);
                }
            }
        });
    };

    // The label and the reason are decided together, and both carry the verdict:
    // below 1024 the policy may still *allow* a verb, but this viewport does not,
    // and the button must not read as an offered action. `control_reason` states
    // both causes instead of letting the band overwrite the gateway's own refusal,
    // and appends the local command that is legal for *this* state.
    // Every one of these reads the memo, so a locked control can never keep an
    // offering label, an available reason or the page's primary style on the strength
    // of a policy captured before the lock was set.
    let start_label =
        move || control_label("启动 LAN", !below() && locked_policy.get().start.enabled);
    let stop_label =
        move || control_label("停止 LAN", !below() && locked_policy.get().stop.enabled);
    let start_text = move || {
        let policy = locked_policy.get();
        control_reason(
            &policy.start,
            START_AVAILABLE,
            below(),
            band_alternative(&policy, policy.start.enabled, LAN_CLI_START),
        )
    };
    let stop_text = move || {
        let policy = locked_policy.get();
        control_reason(
            &policy.stop,
            STOP_AVAILABLE,
            below(),
            band_alternative(&policy, policy.stop.enabled, LAN_CLI_STOP),
        )
    };
    // Exactly one accent-solid control can exist on this screen, only when a
    // lifecycle verb is actually available *and* this viewport may press it: a
    // disabled control styled as the page's primary action still reads as the
    // thing to do.
    let start_class = move || {
        if locked_policy.get().start.enabled && !below() {
            "button primary"
        } else {
            "button secondary"
        }
    };
    let stop_class = move || {
        let policy = locked_policy.get();
        if !policy.start.enabled && policy.stop.enabled && !below() {
            "button primary"
        } else {
            "button secondary"
        }
    };
    let state_for_word = value.state.clone();
    let restored = value.restored.to_string();
    // The single exit from an unknown outcome. It is a *read* of the published
    // status path, and it is the only control the locked state offers: no verb may
    // be re-sent, so a second entry point would be an invitation to retry.
    let exit_unknown = move |_: web_sys::MouseEvent| {
        let Some(recorded) = app.lan_unknown.get_untracked() else {
            return;
        };
        exit_lan_unknown(app, recorded, feedback);
    };
    view! {
        <section class="card" aria-labelledby="lan-lifecycle-title">
            <h2 id="lan-lifecycle-title">"生命周期"</h2>
            <dl class="evidence-list">
                <Row label="state（L1 判断词，来自网关）" value=state_for_word.clone()/>
                <div class="evidence-field"><dt>"状态词"</dt><dd><LanWord id=LAN_STATE_ID state=state_for_word/></dd></div>
                <Row label="reason（网关具名原因，原样）" value=reason.clone()/>
                <Row label="captured_at（观察时点）" value=observed.clone()/>
                <Row label="restored（最近一次启动从租约账本恢复的租约数）" value=restored.clone()/>
            </dl>
            {note.map(|note| view! { <p class="meta" id="lan-reason-note">"说明：" {note} "（界面对该原因类别的解释，不是网关的结论。）"</p> })}
            {nested.map(|(kind, note)| view! {
                <p class="meta" id="lan-reason-nested-note">
                    "说明（原因文本里嵌套的具名类别 " <code>{kind}</code> "）：" {note}
                    "（同一段解释规则，不是网关的结论。）"
                </p>
            })}
            {if note.is_none() && !reason.is_empty() {
                Some(view! { <p class="meta">"本视图没有该原因类别的说明；以上原因原样显示，不另作推断。"</p> }.into_view())
            } else { None }}
            {recovery_note.map(|note| view! {
                <div class="notice warn" role="status" id="lan-recovery-note"><div><strong>"需恢复：不提供重试入口"</strong><p>{note}</p></div></div>
            })}
            <h3>"生命周期操作"</h3>
            <p class="meta">
                "唯一可写面是网关公布的两个生命周期动词；LAN 配置由 loimi.toml 所有，本视图不提供配置写入。"
            </p>
            {move || app.lan_unknown.get().map(|unknown| view! {
                // The unknown-outcome card: the state itself, the sentence naming the
                // one exit, and that exit as the only control. The two lifecycle
                // buttons stay on screen but disabled, because their *reasons* are the
                // evidence that no verb may be sent — a hidden button would leave the
                // operator guessing why nothing is pressable.
                //
                // The exit is rendered here *only* while this card is the owner (see
                // `lan::exit_owner`): the shell notice renders the same control when
                // this card cannot, and two of them would be two entries for one read.
                <div class="notice warn" role="alert" id="lan-unknown-outcome"><div>
                    <strong>"生命周期调用结果未知：不提供重试入口"</strong>
                    <p id="lan-unknown-sentence">{unknown.sentence()}</p>
                    <dl class="evidence-list" id="lan-unknown-facts">
                        <Row label="stage（网关命名的环节）" value=unknown.stage.clone()/>
                        <Row label="kind（网关命名的不确定类别）"
                             value=unknown.kind.clone().unwrap_or_else(|| "—（未提供）".into())/>
                        // Which verb is unanswered. The gateway's envelope names the
                        // stage, not the verb; this page sent it, so this is the
                        // page's record — and after a refresh it is what makes the
                        // restored lock readable as "the stop I sent is open".
                        <Row label="未答复的动词（本页记录）"
                             value=unknown.verb_label().map(str::to_string)
                                 .unwrap_or_else(|| "—（记录未提供）".into())/>
                        <Row label="唯一出口（只读）" value=UNKNOWN_EXIT_LABEL.to_string()/>
                        <Row label="退出路径（网关公布）" value=unknown.exit_path().to_string()/>
                        // The gateway's own action and its own explanation, verbatim.
                        // The label is a *label*, not a control: see the paragraph
                        // below, which says why this page cannot carry it out.
                        <Row label="运维动作（网关公布）"
                             value=unknown.operator_action_label()
                                 .map(str::to_string)
                                 .unwrap_or_else(|| UNKNOWN_NO_OPERATOR_ACTION.to_string())/>
                        <Row label="重试" value="不提供：再次发送 start/stop 会把一次未答复的调用变成两次".to_string()/>
                    </dl>
                    <p class="meta" id="lan-unknown-operator-action-note">
                        {unknown.operator_action_note()
                            .map(|note| format!("网关说明：{note}"))
                            .unwrap_or_else(|| UNKNOWN_NO_OPERATOR_ACTION.to_string())}
                    </p>
                    <p class="meta" id="lan-unknown-restart-limit">{UNKNOWN_RESTART_NOT_OFFERED}</p>
                    <p class="meta" id="lan-unknown-self-heal-limit">{UNKNOWN_SELF_HEAL_LIMIT}</p>
                    {move || crate::lan::lan_lock_hazard(&unknown, app.lan_unknown_persisted.get()).map(|hazard| view! {
                        <p id="lan-unknown-unpersisted" class="field-error" role="alert">{hazard}</p>
                    })}
                    <button class="button primary" type="button" id="lan-unknown-exit"
                            aria-describedby="lan-unknown-sentence"
                            on:click=exit_unknown>{UNKNOWN_EXIT_LABEL}</button>
                </div></div>
            })}
            {move || (locked() && feedback.get().is_none()).then(|| view! {
                <p class="meta" id="lan-unknown-reason">{UNKNOWN_OUTCOME_LOCKED}</p>
            })}
            {move || below().then(|| {
                // Derived from the same policy the buttons read: the band names the
                // verb this state actually allows — never `start` under a running or
                // recovery slice, which is the "retry" the design forbids — and the
                // read-only observation is its own separate command.
                let command = cli_alternative(&locked_policy.get());
                // The copy is decided by whether an answer is still owed: under the
                // lock this band sits beside a *usable* status read, so "no usable
                // buttons" would contradict the one control the operator must press.
                // `band_headline`/`band_detail` own that rule.
                let answer_owed = locked();
                view! {
                <div class="notice warn" role="status" id="lan-readonly-below-1024"><div>
                    <strong>{band_headline(answer_owed)}</strong>
                    <p>{band_detail(answer_owed)}</p>
                    <code class="cli" id="lan-readonly-cli">{command}</code>
                    <p class="meta">"只读核对状态：loimi lan status --config loimi.toml"</p>
                </div></div>
                }
            })}
            <div class="action-row">
                <button id="lan-start" type="button"
                        class=start_class
                        disabled=move || {
                            pending.get() || below() || !locked_policy.get().start.enabled
                        }
                        aria-describedby="lan-start-reason"
                        on:click=move |_| act("start")>{start_label}</button>
                <button id="lan-stop" type="button"
                        class=stop_class
                        disabled=move || {
                            pending.get() || below() || !locked_policy.get().stop.enabled
                        }
                        aria-describedby="lan-stop-reason"
                        on:click=move |_| act("stop")>{stop_label}</button>
            </div>
            <p id="lan-start-reason" class="blocker-reason">{start_text}</p>
            <p id="lan-stop-reason" class="blocker-reason">{stop_text}</p>
            <div id=LAN_STATUS_ID class="write-status" role="status" aria-live="polite" tabindex="-1">
                {move || feedback.get().map(|message| view! { <p>{message}</p> })}
            </div>
            <p class="meta">
                "来源：GET /api/v1/lan/status；POST /api/v1/lan/start 与 /stop 的响应就是下一次观察。"
                "本视图不重试、不排队、不宣称补偿。"
            </p>
        </section>
    }
}

pub(crate) const LAN_STATE_ID: &str = "lan-state";
pub(crate) const LAN_NAT_STATE_ID: &str = "lan-nat-state";
pub(crate) const LAN_STATUS_ID: &str = "lan-action-status";

/// The one exit from the unknown state, wherever it is offered.
///
/// It is a *read* of the published status path, and it is the same read whether
/// the control was the LAN card's or the shell notice's — the shell renders one
/// when the card cannot (another route, or a LAN view whose status or config
/// projection is not an observation). Two implementations would be two rules, and
/// the whole point of the state is that there is exactly one: only a moved
/// observation resolves it, so a page that read the same state cannot claim the
/// call finished.
pub(crate) fn exit_lan_unknown(
    app: AppContext,
    recorded: crate::lan::UnknownOutcome,
    feedback: RwSignal<Option<String>>,
) {
    let Some(token) = app.token.get_untracked() else {
        return;
    };
    feedback.set(Some(
        "正在刷新 status（唯一出口）：读取网关的下一次观察。".into(),
    ));
    spawn_local(async move {
        match crate::lan::status(&token).await {
            Ok(fresh) if has_observation(&fresh.captured_at, &fresh.source_revision, &fresh) => {
                // The rule lives in `lan::after_status_read`: only a moved
                // observation resolves the lock, so a page that read the same
                // state cannot claim the call finished. The store's record goes
                // with the lock — a slot left behind would restore as a lock
                // nobody can account for.
                let (resolved, sentence) =
                    after_status_read(&recorded, &fresh.state, &fresh.reason);
                // Publish the answer *before* releasing the lock. Clearing the lock
                // first leaves a render in which the notice is gone and the sentence
                // explaining why has not arrived yet — a page that silently unlocks.
                // On a route whose only record of the read is the shell notice, that
                // window is the difference between "the observation moved" and
                // nothing at all.
                feedback.set(Some(format!(
                    "{sentence} 网关返回：{} （{}）",
                    fresh.state, fresh.reason
                )));
                if resolved {
                    crate::ui::set_lan_unknown(app, None);
                }
                app.lan.set(Load::Ready(fresh));
                refetch_leases(app);
                refetch_config(app);
                focus_id(LAN_STATUS_ID);
            }
            Ok(_) => {
                feedback.set(Some(
                    "status 响应缺少观察时点或 revision：不呈现业务数据，结果仍然未知。".into(),
                ));
                app.lan.set(Load::Failed(missing_observation()));
            }
            Err(failure) => {
                if failure.denied() {
                    handle_failure(app, failure);
                    return;
                }
                // A failed *read* is not a mutation: repeating it is safe, and it is
                // still the only exit, so the lock stays and the note says the read
                // did not answer.
                feedback.set(Some(format!(
                    "status 刷新失败，结果仍然未知；本视图不重试生命周期动词，只可再次刷新 status。{}",
                    refusal_sentence(&failure)
                )));
            }
        }
    });
}

/// Re-read the status. Used after a refused verb: the state on screen must be
/// the gateway's answer, never an inference from the failure.
fn refetch_status(app: AppContext) {
    let Some(token) = app.token.get_untracked() else {
        return;
    };
    spawn_local(async move {
        match crate::lan::status(&token).await {
            Ok(value) if has_observation(&value.captured_at, &value.source_revision, &value) => {
                // A refused verb re-reads, and that re-read is also an exit read when
                // an earlier call's outcome is unknown: one rule, applied once.
                if let Some(unknown) = app.lan_unknown.get_untracked() {
                    let (resolved, sentence) =
                        after_status_read(&unknown, &value.state, &value.reason);
                    // Answer first, then release: the same ordering rule as the exit
                    // read, so no render shows an unlock nobody explained.
                    app.lan_action.set(Some(format!(
                        "{sentence} 网关返回：{} （{}）",
                        value.state, value.reason
                    )));
                    if resolved {
                        crate::ui::set_lan_unknown(app, None);
                    }
                }
                app.lan.set(Load::Ready(value))
            }
            Ok(_) => app.lan.set(Load::Failed(missing_observation())),
            Err(failure) => {
                app.lan.set(Load::Failed(failure.clone()));
                handle_failure(app, failure);
            }
        }
    });
}

/// Re-read the plan projection. It answers "is this slice configured", which the
/// lifecycle word cannot: a configured-but-stopped slice reports `已停用` with
/// core's `lan_disabled` reason.
fn refetch_config(app: AppContext) {
    let Some(token) = app.token.get_untracked() else {
        return;
    };
    spawn_local(async move {
        match crate::lan::config(&token).await {
            Ok(value) if has_observation(&value.captured_at, &value.source_revision, &value) => {
                app.lan_config.set(Load::Ready(value))
            }
            Ok(_) => app.lan_config.set(Load::Failed(missing_observation())),
            Err(failure) => {
                app.lan_config.set(Load::Failed(failure.clone()));
                handle_failure(app, failure);
            }
        }
    });
}

fn refetch_leases(app: AppContext) {
    let Some(token) = app.token.get_untracked() else {
        return;
    };
    spawn_local(async move {
        match crate::lan::leases(&token).await {
            Ok(value) if has_observation(&value.captured_at, &value.source_revision, &value) => {
                app.lan_leases.set(Load::Ready(value))
            }
            Ok(_) => app.lan_leases.set(Load::Failed(missing_observation())),
            Err(failure) => {
                app.lan_leases.set(Load::Failed(failure.clone()));
                handle_failure(app, failure);
            }
        }
    });
}

#[component]
fn Plan(plan: crate::lan::LanPlanView) -> impl IntoView {
    let rows = plan_rows(&plan);
    view! {
        <section class="card" aria-labelledby="lan-plan-title">
            <h2 id="lan-plan-title">"计划（配置投影，只读）"</h2>
            <p class="secondary">
                "这些值是配置事实，不是观测：本视图不会因为读到 lease_path 就认为文件可写，也不会因为读到 dns_listen 就认为端口已绑定。"
                "forwarding_state_path 是命名空间化身的（netns_id、boot_id、netns_cookie 三元组）那条转发记录的位置，不是本切片的账本：读到它不代表记录存在、可读或属于本切片。"
                "source_validation 同样是配置：策略词说的是「要求了什么」，是否真的受保护由 NAT 卡片上的 strict 位回答。"
            </p>
            <dl class="evidence-list" id="lan-plan">
                {rows.into_iter().map(|(label, value)| view! { <Row label=label value=value/> }).collect::<Vec<_>>()}
            </dl>
        </section>
    }
}

/// The NAT/forwarding card.
///
/// This card is where "two capabilities, two facts" has to be visible. A gateway
/// that forwards and rewrites nothing is the **default** profile, not a degraded
/// one: its `table`/`chain` are empty and `nft_available` is false because that
/// backend owns no nftables object at all. The card therefore branches on the
/// gateway's own `backend` word — never on an empty string — and says which
/// branch it is looking at, what this build contains (`available_backends`), and
/// what the empty nftables words do and do not mean.
#[component]
fn Nat(nat: crate::lan::NatStatus, masquerade: Option<bool>) -> impl IntoView {
    let branch = nat_backend(&nat, masquerade);
    let reason = nat.reason.clone();
    let note = reason_note(&reason);
    // The nested word, when the reason carries one this view can explain. Named
    // apart from `note` on purpose: the two paragraphs answer different words, and
    // a single variable would let one sighting replace the other.
    let nested = nested_reason_note(&reason);
    let nat_state = nat.state.clone();
    let backend = nat.backend.clone();
    let available = available_backends_text(&nat.available_backends);
    let rule = nat
        .rule
        .clone()
        .unwrap_or_else(|| "—（本档后端未声明规则）".into());
    let forwarding = nat
        .forwarding
        .clone()
        .unwrap_or_else(|| "—（不可读）".into());
    // The record's owner is a *third* fact: the sysctl is namespace-global, so a
    // `1` cannot say whose it is, and `owned` is this instance's own claim rather
    // than the record's. Derived from the reason as well as the value, because the
    // two `None` shapes ("no record" / "this read produced no owner") are not one.
    let owner = forwarding_owner_text(&nat.forwarding_owner, &reason);
    let owner_reason = reason.clone();
    // Source validation is the card's third capability, and its branch key is the
    // **strict bit**, never the policy word: `rp_filter` is what was asked for, and
    // the kernel's effective value is `max(conf.<if>, conf.all)` — a per-interface
    // `1` under a namespace-wide `2` protects nothing. Branching on the word would
    // print "protected" over exactly that shape.
    let source_branch = source_validation(&nat);
    let source_policy = nat.source_validation.clone();
    let source_strict = nat.source_validation_strict;
    let source_interfaces = source_validation_interfaces_text(&nat);
    let source_reason = nat.source_validation_reason.clone();
    let source_label = source_validation_label(source_branch);
    let source_note = source_validation_note(source_branch);
    // The word this reason nests, when it nests one: `source_validation_state_no_namespace`
    // only ever reaches the screen this way (the record's codec failure is reported
    // as `source_validation_unreadable: …`), so without this paragraph one of B7's
    // four words would never be explained anywhere.
    let source_nested = nested_reason_note(&source_reason);
    let branch_note = nat_backend_note(branch);
    // A note for the branch's own verdict, or the explicit statement that this
    // view has none: a foreign backend word is named, never glossed.
    let backend_note = move || match branch {
        crate::lan::NatBackend::Foreign => Some(NAT_FOREIGN_BACKEND_NOTE.to_string()),
        _ => branch_note.map(str::to_string),
    };
    view! {
        <section class="card" aria-labelledby="lan-nat-title">
            <h2 id="lan-nat-title">{NAT_CARD_TITLE}</h2>
            <p class="secondary">
                "转发与地址改写是两件事：是否改写由网关报告的 backend 决定，不由空的表名或链名决定。"
                "所有权由回读决定，不由「我们刚创建过」决定——ip_forward 单独为 1 不证明本网关拥有任何东西。"
            </p>
            <dl class="evidence-list" id="lan-nat">
                <div class="evidence-field"><dt>"state（L1 判断词）"</dt><dd><LanWord id=LAN_NAT_STATE_ID state=nat_state/></dd></div>
                // The branch key, first: every row below it is read in this context.
                <div class="evidence-field"><dt>"backend（本轮观测它的后端）"</dt>
                    <dd class="mono" id="lan-nat-backend">{backend.clone()}</dd></div>
                <div class="evidence-field"><dt>"available_backends（本构建包含的后端）"</dt>
                    <dd class="mono" id="lan-nat-available-backends">{available}</dd></div>
                {match branch {
                    // The default profile: forwarding only. The nftables words are
                    // empty by design, so they are shown as *not applicable* rather
                    // than as four empty rows a reader would take for missing data.
                    crate::lan::NatBackend::NoneForwardOnly
                    | crate::lan::NatBackend::NoneMasqueradeRefused => view! {
                        <div class="evidence-field"><dt>"table / chain（本档不适用）"</dt>
                            <dd class="mono" id="lan-nat-nft-not-applicable">"—（none 档不拥有 nftables 对象：空值是设计，不是缺失）"</dd></div>
                        <Row label="net.ipv4.ip_forward" value=forwarding/>
                        <div class="evidence-field"><dt>"forwarding_owner（记录指向的 owner）"</dt>
                            <dd class="mono" id="lan-nat-forwarding-owner">{owner.clone()}</dd></div>
                        <Row label="owned（本网关持有）" value=nat.owned.to_string()/>
                    }.into_view(),
                    // The escape hatch: these words are readback evidence.
                    crate::lan::NatBackend::Netfilter => view! {
                        <Row label="table" value=nat.table.clone()/>
                        <Row label="chain" value=nat.chain.clone()/>
                        <Row label="rule" value=rule/>
                        <Row label="net.ipv4.ip_forward" value=forwarding/>
                        <div class="evidence-field"><dt>"forwarding_owner（记录指向的 owner）"</dt>
                            <dd class="mono" id="lan-nat-forwarding-owner">{owner.clone()}</dd></div>
                        <Row label="owned（本网关持有）" value=nat.owned.to_string()/>
                        <Row label="nft_available（可执行 nft）" value=nat.nft_available.to_string()/>
                    }.into_view(),
                    // An unknown backend word: nothing about its resources is
                    // inferred, so no table/chain/rule row is rendered at all. The
                    // forwarding record is not a nftables word, though — every
                    // backend keeps one — so the sysctl and its owner stay.
                    crate::lan::NatBackend::Foreign => view! {
                        <div class="evidence-field"><dt>"nftables 字段"</dt>
                            <dd class="mono" id="lan-nat-nft-unknown">"—（backend 词表外，本视图不解读表/链/规则/nft_available）"</dd></div>
                        <Row label="net.ipv4.ip_forward" value=forwarding/>
                        <div class="evidence-field"><dt>"forwarding_owner（记录指向的 owner）"</dt>
                            <dd class="mono" id="lan-nat-forwarding-owner">{owner.clone()}</dd></div>
                    }.into_view(),
                }}
                <Row label="reason" value=reason.clone()/>
            </dl>
            // The third capability, with its own heading and its own branch. It sits
            // outside the `dl` above because it is not one row: the strict bit, the
            // interfaces it covers and the word that produced it are three facts,
            // and an operator deciding whether the gateway is protected needs all
            // three together.
            <h3 id="lan-nat-source-title">"源地址校验（转发流量的反向路径过滤）"</h3>
            <p class="secondary">
                "转发、地址改写、源地址校验是三个正交能力：上面那张表/链/规则属于地址改写，与这里是否校验源地址无关。"
            </p>
            <dl class="evidence-list" id="lan-nat-source">
                <div class="evidence-field"><dt>"source_validation（配置的策略词）"</dt>
                    <dd class="mono" id="lan-nat-source-policy">{source_policy.clone()}</dd></div>
                <div class="evidence-field"><dt>"source_validation_strict（此刻是否真的生效）"</dt>
                    <dd class="mono" id="lan-nat-source-strict" data-strict=source_strict.to_string()>{source_strict.to_string()}</dd></div>
                <div class="evidence-field"><dt>"source_validation_interfaces（本切片写成 strict 的接口）"</dt>
                    <dd class="mono" id="lan-nat-source-interfaces">{source_interfaces}</dd></div>
                <Row label="source_validation_reason" value=source_reason.clone()/>
            </dl>
            // The verdict word, not the policy word: `off` (the shipped default
            // `auto` resolves to it without a named ingress) must not read as
            // unknown, while a configured `rp_filter` with `strict = false` must
            // not read as protection.
            // The reverse-path reason can nest a word too: a record that names no
            // namespace is a codec failure, so the wire text is
            // `source_validation_unreadable: source_validation_state: <path>:
            // source_validation_state_no_namespace: …`. This paragraph explains the
            // innermost word, under its own id, so the two resources' nested
            // paragraphs cannot be confused for one another.
            {source_nested.map(|(kind, note)| view! {
                <p class="meta" id="lan-nat-source-nested-note">
                    "说明（原因文本里嵌套的具名类别 " <code>{kind}</code> "）：" {note}
                </p>
            })}
            <p class="meta" id="lan-nat-source-verdict">
                "判定：" <strong id="lan-nat-source-label">{source_label}</strong>
            </p>
            {match source_note {
                Some(note) => view! {
                    <p class="meta" id="lan-nat-source-note">"说明：" {note} "（界面对该状态类别的解释，不是网关的结论。）"</p>
                }.into_view(),
                // A policy word outside this vocabulary: named, never glossed. The
                // raw word is already printed above, so this silence is only about
                // the *interpretation* the view declines to make.
                None => view! {
                    <p class="meta" id="lan-nat-source-unknown">"本视图不认识这个策略词：" {SOURCE_VALIDATION_FOREIGN_NOTE}</p>
                }.into_view(),
            }}
            {backend_note().map(|note| view! { <p class="meta" id="lan-nat-backend-note">"说明：" {note}</p> })}
            // The word the gateway nested *inside* the reason it published. Two of
            // the record's kinds never arrive at the top level: a record that names
            // no namespace is a codec failure, so the wire text is
            // `forwarding_state_unreadable: forwarding_state: <path>: forwarding_state_no_namespace: …`.
            // Without this paragraph the operator would be told "the record could not
            // be read" for the one case whose next step is exact — delete the file
            // and let the next start record a fresh pre-state — and the word naming
            // that step would sit unread in the raw reason above. Only a reason that
            // really nests a *different* explained kind gets a second paragraph, and
            // the paragraph says how it was found, so a reader can check it against
            // the raw text.
            {nested.map(|(kind, note)| view! {
                <p class="meta" id="lan-nat-reason-nested-note">
                    "说明（原因文本里嵌套的具名类别 " <code>{kind}</code> "）：" {note}
                </p>
            })}
            // The *card's own* note for the forwarding record. The `reason` above is
            // the gateway's; this paragraph is the view's reading of it, scoped to
            // the owner row it sits under. `reason_note` answers it for the record's
            // six kinds, so the paragraph and the row are explained together, and a
            // reason this view has no note for leaves the row bare rather than
            // borrowing a neighbouring gloss.
            {reason_note(&owner_reason).filter(|_| owner_reason.starts_with("forwarding_")).map(|note| view! {
                <p class="meta" id="lan-nat-forwarding-note">"记录说明：" {note} "（界面对该原因类别的解释，不是网关的结论。）"</p>
            })}
            // The reason row above is evidence; this paragraph is the view's own
            // gloss, or the explicit statement that it has none. The fallback is
            // the same answer `reason_note` gives (`None`), said on *this* card
            // too: the NAT reason is a separate wire field from the lifecycle
            // reason, so a reader who only looks at this card must not be left to
            // guess whether the silence is a missing note or a missing reason.
            // Each sighting keeps its own id, so no IDREF resolves to the other
            // card's paragraph.
            {note.map(|note| view! {
                <p class="meta" id="lan-nat-reason-note">"说明：" {note} "（界面对该原因类别的解释，不是网关的结论。）"</p>
            })}
            {if note.is_none() && !reason.is_empty() {
                Some(view! {
                    <p class="meta" id="lan-nat-reason-unknown">
                        "本视图没有该原因类别的说明；以上原因原样显示，不另作推断。"
                    </p>
                }.into_view())
            } else { None }}
        </section>
    }
}

#[component]
fn Counters(status: LanStatus) -> impl IntoView {
    let dhcp = dhcp_rows(&status.dhcp);
    let dns = dns_rows(&status.dns);
    view! {
        <section class="card" aria-labelledby="lan-counters-title">
            <h2 id="lan-counters-title">"DHCP 与 DNS 计数器"</h2>
            <p class="secondary">
                "v0.3.0 的计数器只在内存、不持久化：0 表示自启动以来没有处理到该类帧，不是「未观测」。"
            </p>
            <h3 id="lan-dhcp-title">"DHCPv4"</h3>
            <div class="table-scroll" id="lan-dhcp">
                <table aria-labelledby="lan-dhcp-title">
                    <thead><tr><th scope="col">"计数器"</th><th scope="col">"含义"</th><th scope="col">"值"</th></tr></thead>
                    <tbody>
                        {dhcp.into_iter().map(|(wire, label, value)| view! {
                            <tr><td class="mono">{wire}</td><td>{label}</td><td class="number mono">{value}</td></tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>
            <h3 id="lan-dns-title">"透明 DNS 转发"</h3>
            <div class="table-scroll" id="lan-dns">
                <table aria-labelledby="lan-dns-title">
                    <thead><tr><th scope="col">"计数器"</th><th scope="col">"含义"</th><th scope="col">"值"</th></tr></thead>
                    <tbody>
                        {dns.into_iter().map(|(wire, label, value)| view! {
                            <tr><td class="mono">{wire}</td><td>{label}</td><td class="number mono">{value}</td></tr>
                        }).collect::<Vec<_>>()}
                    </tbody>
                </table>
            </div>
        </section>
    }
}

#[component]
fn Leases(value: Option<LanLeases>) -> impl IntoView {
    view! {
        <section class="card" aria-labelledby="lan-leases-title">
            <h2 id="lan-leases-title">"租约（只读证据）"</h2>
            <p class="secondary">
                "租约面是只读的：本视图没有「分配 / 释放 / 删除租约」入口。client 是租约键（由硬件地址格式化），不是授权凭证。"
            </p>
            {move || match value.clone() {
                None => view! { <Placeholder text="正在取租约证据…"/> }.into_view(),
                Some(leases) => {
                    let ordered = ordered_leases(&leases.leases);
                    let opened = leases.opened;
                    let summary = leases.summary.clone();
                    view! {
                        <div>
                            <dl class="evidence-list" id="lan-lease-summary">
                                <Row label="opened（账本已打开）" value=opened.to_string()/>
                                <Row label="capacity（配置容量）" value=summary.capacity.to_string()/>
                                <Row label="offered" value=summary.offered.to_string()/>
                                <Row label="bound" value=summary.bound.to_string()/>
                                <Row label="quarantined" value=summary.quarantined.to_string()/>
                                <Row label="free" value=summary.free.to_string()/>
                            </dl>
                            {if !opened {
                                Some(view! {
                                    <p class="notice warn" role="status" id="lan-leases-unopened">
                                        "账本未打开：offered / bound / quarantined / free 的 0 是占位值，不是观测；"
                                        "capacity 来自配置（地址池大小是配置事实）。"
                                    </p>
                                }.into_view())
                            } else { None }}
                            {if ordered.is_empty() {
                                view! { <div class="empty" id="lan-leases-empty"><p>"账本已打开，当前没有租约。"</p></div> }.into_view()
                            } else {
                                view! {
                                    <div class="table-scroll" id="lan-leases-table">
                                        <table aria-labelledby="lan-leases-title">
                                            <thead><tr>
                                                <th scope="col">"client（租约键）"</th>
                                                <th scope="col">"地址"</th>
                                                <th scope="col">"状态（租约 L2 值）"</th>
                                                <th scope="col">"hostname"</th>
                                                <th scope="col">"剩余秒"</th>
                                                <th scope="col">"到期"</th>
                                            </tr></thead>
                                            <tbody>
                                                {ordered.into_iter().map(|lease| {
                                                    let (label, foreign) = lease_state_label(&lease.state);
                                                    let raw = lease.state.clone();
                                                    let hostname = lease.hostname.clone().unwrap_or_else(|| "—（未提供）".into());
                                                    view! {
                                                        <tr>
                                                            <td class="mono">{lease.client}</td>
                                                            <td class="mono">{lease.address}</td>
                                                            <td>{label}
                                                                {if foreign { Some(view! { <span class="meta">"（后端词表外的值 " <span class="mono">{raw}</span> "）"</span> }.into_view()) } else { None }}
                                                            </td>
                                                            <td>{hostname}</td>
                                                            <td class="number mono">{lease.seconds_remaining}</td>
                                                            <td>
                                                                <Timestamp value=unix_rfc3339(lease.expires_at)/>
                                                                <div class="meta mono">"epoch " {lease.expires_at}</div>
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect::<Vec<_>>()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_view()
                            }}
                        </div>
                    }.into_view()
                }
            }}
        </section>
    }
}

/// `expires_at` is a unix second (a lease fact), so it is rendered as an absolute
/// instant with its offset — never as "just now" or a relative countdown. A value
/// the browser cannot parse is shown as the raw epoch, not as a friendly guess.
fn unix_rfc3339(value: u64) -> String {
    let date = js_sys::Date::new(&JsValue::from_f64(value as f64 * 1000.0));
    if !date.get_time().is_finite() {
        return value.to_string();
    }
    date.to_iso_string()
        .as_string()
        .unwrap_or_else(|| value.to_string())
}

#[component]
pub(crate) fn LanView(app: AppContext, reload: Arc<dyn Fn()>) -> impl IntoView {
    // The observation is fetched by the shell (`load_current`) for this route; a
    // reload (button, navigate, popstate) is a fresh read, never a local patch.
    let leases = app.lan_leases;
    view! {
        <header class="page-header">
            <h1 id="lan-title">"LAN / 网关上网切片"</h1>
            <p class="secondary">
                "v0.3.0 交付的是 DHCPv4 接入、透明 DNS 转发与 nftables masquerade 的网关侧切片。"
                "未实现：DHCPv6/RA、PXE、权威区、缓存、按客户端授权。状态词只用 R3 封闭词表，界面不把 L2 值投影成 L1。"
            </p>
        </header>
        {move || {
            // A clone per render: the reload handle is an `Arc`, and a click
            // closure that took it out of this environment would make the whole
            // render a `FnOnce`.
            let reload_hint = reload.clone();
            match app.lan.get() {
            Load::Loading | Load::Idle => view! { <Placeholder text="正在取 LAN 状态…"/> }.into_view(),
            Load::Failed(error) => view! { <LanFailure error reload=reload.clone()/> }.into_view(),
            Load::Ready(value) => {
                if !has_observation(&value.captured_at, &value.source_revision, &value) {
                    return view! {
                        <div class="notice" role="alert"><div><strong>"无法呈现"</strong>
                            <p>"网关响应缺少 captured_at 或 source_revision：不呈现 LAN 业务数据。"</p></div></div>
                    }.into_view();
                }
                // The config projection is fetched before the status on this route,
                // but the two are separate signals: "not answered yet" must not be
                // dressed up as "unavailable", or the page would claim a failure it
                // never observed.
                if matches!(app.lan_config.get(), Load::Idle | Load::Loading) {
                    return view! {
                        <div class="placeholder" aria-busy="true" role="status" id="lan-config-loading">
                            "正在取配置投影（GET /api/v1/lan/config）；在它返回前不呈现生命周期操作。"
                        </div>
                    }.into_view();
                }
                let configured = match app.lan_config.get() {
                    Load::Ready(config) if has_observation(&config.captured_at, &config.source_revision, &config) => Some(config.enabled),
                    _ => None,
                };
                if configured.is_none() {
                    return view! {
                        <div class="notice" role="alert" id="lan-config-unavailable"><div>
                            <strong>"配置投影不可用，生命周期操作不提供"</strong>
                            <p>"GET /api/v1/lan/config 是\"本切片是否被配置\"的权威答案：配置过但未启动的切片会以已停用 + lan_disabled 报告，单看状态词无法区分。"
                                "因此本页只呈现只读观测，不呈现可用按钮。"</p>
                            <button class="button secondary" on:click=move |_| reload_hint()>"重新查询"</button>
                        </div></div>
                    }.into_view();
                }
                let configured = configured.unwrap_or(false);
                let meta = value.captured_at.clone();
                let revision = value.source_revision.clone();
                let refresh = reload.clone();
                view! { <div>
                    <div class="toolbar">
                        <p class="meta observation">"观察于 " <Timestamp value=meta/> " · revision " <span class="mono">{revision}</span> " · L0 · I-（CSR 子集）"</p>
                        <button class="button secondary" id="lan-refresh" on:click=move |_| refresh()>"重新查询"</button>
                    </div>
                    <Lifecycle app value=value.clone() configured=configured/>
                    {value.plan.clone().map(|plan| view! { <Plan plan/> })}
                    {match value.nat.clone() {
                        // The plan is a separate read, so `masquerade` may be absent:
                        // the card then branches on the backend alone instead of
                        // claiming the `none` backend refuses anything.
                        Some(nat) => view! {
                            <Nat nat masquerade=value.plan.clone().map(|plan| plan.masquerade)/>
                        }.into_view(),
                        None => view! {
                            <section class="card" aria-labelledby="lan-nat-absent-title">
                                <h2 id="lan-nat-absent-title">{NAT_CARD_TITLE}</h2>
                                <p>"网关未提供 NAT 观测（未配置，或状态不可读）。此处不推断「没有规则」，也不推断后端能力：没有 backend 词就没有分支。"</p>
                            </section>
                        }.into_view(),
                    }}
                    <Counters status=value.clone()/>
                    {move || match leases.get() {
                        Load::Loading | Load::Idle => view! { <Leases value=None/> }.into_view(),
                        Load::Ready(value) if has_observation(&value.captured_at, &value.source_revision, &value) => {
                            view! { <Leases value=Some(value)/> }.into_view()
                        }
                        Load::Ready(_) | Load::Failed(_) => {
                            // A lease response the shell cannot accept — no
                            // observation boundary, an unreachable gateway, or a
                            // named refusal — renders as a refusal. No lease row
                            // survives it, because a stale row would read as a
                            // current lease.
                            let error = match leases.get_untracked() {
                                Load::Failed(error) => error,
                                _ => missing_observation(),
                            };
                            let title = if missing_observation_failure(&error) {
                                "租约响应缺少观察边界，不呈现租约数据"
                            } else {
                                "租约证据不可用"
                            };
                            view! {
                                <section class="card" aria-labelledby="lan-leases-title">
                                    <h2 id="lan-leases-title">"租约（只读证据）"</h2>
                                    <div class="notice" role="alert" id="lan-leases-refused"><div>
                                        <strong>{title}</strong>
                                        <p>{failure_sentence(&error)}</p>
                                        <p class="meta">"账本已打开与否同样不可呈现：未打开时的 0 是占位值，与\"零租约\"不可混淆。"</p>
                                    </div></div>
                                </section>
                            }.into_view()
                        }
                    }}
                    <p class="meta">
                        "来源：GET /api/v1/lan/status、/config、/leases。LAN 配置由 loimi.toml 所有；本视图不提供 PUT。"
                    </p>
                </div> }.into_view()
            }
            }
        }}
    }
}
