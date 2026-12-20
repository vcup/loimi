//! Primitive components shared by every view.
//!
//! Every component is a thin, token-driven wrapper: no view hand-rolls a button,
//! a status glyph, an evidence badge or an error state. Text inside a block is
//! limited to status, evidence, error and accessible names (the copy budget).
use crate::api::ApiFailure;
use crate::evidence::{self, EVIDENCE};
use crate::models::L1_WORDS;
use leptos::*;
use wasm_bindgen::JsCast;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Success,
    Warn,
    Danger,
    Info,
    Neutral,
}

impl Tone {
    fn word(self) -> &'static str {
        match self {
            Tone::Success => "success",
            Tone::Warn => "warn",
            Tone::Danger => "danger",
            Tone::Info => "info",
            Tone::Neutral => "neutral",
        }
    }
}

/// A button. `kind` defaults to Secondary; Primary is limited to one per screen
/// by the page-level budget (checked in the browser test).
#[component]
pub fn Button(
    #[prop(default = ButtonKind::Secondary)] kind: ButtonKind,
    #[prop(optional_no_strip)] id: Option<&'static str>,
    #[prop(optional_no_strip)] title: Option<String>,
    #[prop(default = false)] disabled: bool,
    #[prop(default = false)] loading: bool,
    #[prop(optional_no_strip)] on_click: Option<Callback<()>>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    children: Children,
) -> impl IntoView {
    let class = match kind {
        ButtonKind::Primary => "button primary",
        ButtonKind::Secondary => "button secondary",
        ButtonKind::Ghost => "button ghost",
        ButtonKind::Danger => "button danger",
    };
    view! {
        <button
            type="button"
            class=class
            id=id
            title=title
            aria-label=aria_label
            disabled=disabled || loading
            aria-busy=move || if loading { Some("true") } else { None }
            on:click=move |_| { if let Some(callback) = on_click { callback.call(()) } }
        >
            {move || if loading { Some(view! { <span class="spinner" aria-hidden="true"></span> }) } else { None }}
            {children()}
        </button>
    }
}

/// An icon-only button with a mandatory accessible name.
#[component]
pub fn IconButton(
    name: &'static str,
    label: String,
    #[prop(optional_no_strip)] id: Option<&'static str>,
    #[prop(default = false)] disabled: bool,
    #[prop(optional_no_strip)] on_click: Option<Callback<()>>,
    #[prop(default = 18)] size: u32,
) -> impl IntoView {
    let label_title = label.clone();
    view! {
        <button type="button" class="icon-button" id=id aria-label=label title=label_title disabled=disabled
                on:click=move |_| { if let Some(callback) = on_click { callback.call(()) } }>
            {crate::icons::icon(name, size)}
        </button>
    }
}

#[component]
pub fn Chip(#[prop(default = Tone::Neutral)] tone: Tone, children: Children) -> impl IntoView {
    view! { <span class="chip" data-tone=tone.word()>{children()}</span> }
}

/// A status glyph: shape + word + tone, never colour alone.
/// `weak` marks a normal state (运行中/已停用) that does not count against the
/// per-screen strong-mark budget.
#[component]
pub fn StatusGlyph(
    #[prop(into)] l1: String,
    #[prop(optional_no_strip)] weak: Option<bool>,
) -> impl IntoView {
    let (word, foreign) = evidence::l1(&l1);
    let shape = evidence::shape(word);
    let tone = evidence::tone(word);
    let weak = weak.unwrap_or(!evidence::is_strong(word));
    let foreign_text = foreign.then(|| l1.clone());
    view! {
        <span class="status" data-l1=word data-weak=if weak { "true" } else { "false" } data-shape=shape data-tone=tone
              title=foreign_text.clone().map(|value| format!("网关返回了词表外的状态：{value}"))>
            <span class="status-mark" aria-hidden="true"></span>
            <span class="status-word">{word}</span>
            {foreign_text.map(|value| view! { <span class="status-foreign meta">"（网关值：" {value} "）"</span> })}
        </span>
    }
}

/// The evidence badge: the closed four-level word plus a shape channel.
#[component]
pub fn EvidenceBadge(#[prop(into)] evidence: String) -> impl IntoView {
    let word = evidence::evidence_word(&evidence);
    let shape = evidence::evidence_shape(&evidence);
    let note = evidence::evidence_note(&evidence);
    let level = if EVIDENCE.contains(&evidence.as_str()) {
        evidence.clone()
    } else {
        "unknown".into()
    };
    view! {
        <span class="evidence" data-evidence=level data-shape=shape title=note>
            <span class="evidence-mark" aria-hidden="true"></span>
            <span>{word}</span>
        </span>
    }
}

/// A headline KPI (at most three per screen). The sparkline is optional and
/// purely illustrative of observed samples (gaps are not drawn).
#[component]
pub fn Kpi(
    label: &'static str,
    value: String,
    #[prop(optional_no_strip)] unit: Option<String>,
    #[prop(optional_no_strip)] hint: Option<String>,
    #[prop(optional_no_strip)] tone: Option<Tone>,
    #[prop(optional_no_strip)] data_key: Option<&'static str>,
    #[prop(optional_no_strip)] trend: Option<f64>,
) -> impl IntoView {
    let trend_view = trend.map(|delta| {
        let up = delta >= 0.0;
        let text = if delta.abs() < 0.05 {
            "持平".to_string()
        } else {
            format!("{:.1}%", delta.abs() * 100.0)
        };
        view! {
            <span class="kpi-trend" data-direction=if up { "up" } else { "down" }>
                {crate::icons::icon(if up { "arrow-up" } else { "arrow-down" }, 12)}
                {text}
            </span>
        }
    });
    view! {
        <div class="kpi" data-tone=tone.map(Tone::word).unwrap_or("neutral") data-kpi=data_key>
            <span class="kpi-label">{label}</span>
            <span class="kpi-value-row">
                <span class="kpi-value">{value}</span>
                {unit.map(|unit| view! { <span class="kpi-unit">{unit}</span> })}
                {trend_view}
            </span>
            {hint.map(|hint| view! { <span class="kpi-hint meta">{hint}</span> })}
        </div>
    }
}

/// An inline notice (left bar + text, no colour block).
#[component]
pub fn Notice(
    #[prop(default = Tone::Danger)] tone: Tone,
    #[prop(optional_no_strip)] title: Option<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="notice" data-tone=tone.word() role=if tone == Tone::Danger { "alert" } else { "status" }>
            {title.map(|title| view! { <strong>{title}</strong> })}
            <div class="notice-body">{children()}</div>
        </div>
    }
}

/// A named error state with kind/stage, the next step and a retry control.
#[component]
pub fn ErrorState(
    failure: ApiFailure,
    #[prop(optional_no_strip)] retry: Option<Callback<()>>,
) -> impl IntoView {
    let kind = failure.kind.clone().unwrap_or_else(|| "unknown".into());
    let stage = failure.stage.clone().unwrap_or_default();
    let summary = failure.summary();
    let next = failure.next_step();
    view! {
        <div class="error-state" data-error-state role="alert">
            <div class="error-state-head">
                <span class="error-icon" aria-hidden="true">{crate::icons::icon("warning", 18)}</span>
                <div class="stack tight grow">
                    <strong data-error-message>{summary}</strong>
                    <span class="meta" data-error-kind data-stage=stage.clone()>
                        "kind " <code>{kind.clone()}</code>
                        {(!stage.is_empty()).then(|| view! { " · stage " <code>{stage.clone()}</code> })}
                    </span>
                    <span class="secondary" data-error-next>{next}</span>
                </div>
                {retry.map(|retry| view! {
                    <Button kind=ButtonKind::Secondary on_click=Some(retry)>{crate::icons::icon("refresh", 14)}"重试"</Button>
                })}
            </div>
        </div>
    }
}

/// A loading placeholder with an accessible busy flag.
#[component]
pub fn Loading(
    #[prop(default = "正在读取")] label: &'static str,
    #[prop(default = 3)] rows: usize,
) -> impl IntoView {
    view! {
        <div class="loading" data-loading aria-busy="true" aria-live="polite">
            <span class="sr-only">{label}</span>
            {(0..rows).map(|_| view! { <div class="skeleton" aria-hidden="true"></div> }).collect_view()}
        </div>
    }
}

/// A real empty state: the data was read and is empty (not unobserved).
#[component]
pub fn EmptyState(
    title: &'static str,
    #[prop(optional_no_strip)] detail: Option<String>,
    #[prop(optional_no_strip)] action: Option<Children>,
    #[prop(default = "empty")] kind: &'static str,
) -> impl IntoView {
    view! {
        <div class="empty-state" data-empty-state data-kind=kind>
            <div class="empty-icon" aria-hidden="true">{crate::icons::icon("box", 22)}</div>
            <strong>{title}</strong>
            {detail.map(|detail| view! { <span class="secondary">{detail}</span> })}
            {action.map(|action| view! { <div class="empty-action">{action()}</div> })}
        </div>
    }
}

/// A declared gap: no backend exists. Renders the design state, never fake data.
#[component]
pub fn GapState(
    #[prop(into)] status: String,
    note: String,
    #[prop(optional_no_strip)] children: Option<Children>,
) -> impl IntoView {
    let word = evidence::l1(&status).0;
    view! {
        <div class="gap-state" data-gap="true" data-gap-status=word>
            <div class="gap-head">
                <StatusGlyph l1=word weak=Some(true)/>
                <span class="evidence" data-evidence="illustrative" data-shape="hatched">
                    <span class="evidence-mark" aria-hidden="true"></span>
                    <span>"示意（非事实）"</span>
                </span>
            </div>
            <div class="gap-note" data-gap-note>{note}</div>
            {children.map(|children| view! { <div class="gap-body">{children()}</div> })}
        </div>
    }
}

/// A segmented control (radio group) for filters and window selection.
#[component]
pub fn Segmented(
    label: &'static str,
    options: Vec<(&'static str, &'static str)>,
    value: RwSignal<String>,
    #[prop(optional_no_strip)] on_change: Option<Callback<String>>,
) -> impl IntoView {
    view! {
        <div class="segmented" role="radiogroup" aria-label=label>
            {options.into_iter().map(|(key, text)| {
                let key_string = key.to_string();
                let key_check = key_string.clone();
                let key_active = key_string.clone();
                view! {
                    <button type="button" role="radio"
                        aria-checked=move || if value.get() == key_check { "true" } else { "false" }
                        class:active=move || value.get() == key_active
                        on:click=move |_| {
                            value.set(key.to_string());
                            if let Some(callback) = on_change { callback.call(key.to_string()) }
                        }>{text}</button>
                }
            }).collect_view()}
        </div>
    }
}

/// A labelled form field with error wiring.
#[component]
pub fn Field(
    #[prop(into)] label: String,
    #[prop(optional_no_strip)] for_id: Option<&'static str>,
    #[prop(optional_no_strip)] hint: Option<String>,
    #[prop(optional_no_strip)] error: Option<String>,
    children: Children,
) -> impl IntoView {
    let error_id = error
        .as_ref()
        .map(|_| format!("{}-error", for_id.unwrap_or("field")));
    view! {
        <div class="field" class:invalid=error.is_some()>
            <label for=for_id>{label}</label>
            {children()}
            {hint.map(|hint| view! { <span class="field-hint meta">{hint}</span> })}
            {error.map(|error| view! { <span class="field-error" id=error_id role="alert">{error}</span> })}
        </div>
    }
}

/// A copy-to-clipboard button for an id or command.
#[component]
pub fn CopyButton(text: String) -> impl IntoView {
    let app = expect_context::<crate::state::App>();
    view! {
        <button type="button" class="icon-button small" aria-label="复制" title="复制"
            on:click=move |_| {
                let value = text.clone();
                let navigator = js_sys::Reflect::get(&crate::state::window(), &wasm_bindgen::JsValue::from_str("navigator")).ok();
                let clipboard = navigator.as_ref().and_then(|navigator| js_sys::Reflect::get(navigator, &wasm_bindgen::JsValue::from_str("clipboard")).ok());
                let write = clipboard.as_ref().and_then(|clipboard| js_sys::Reflect::get(clipboard, &wasm_bindgen::JsValue::from_str("writeText")).ok());
                if let Some(write) = write.and_then(|value| value.dyn_into::<js_sys::Function>().ok()) {
                    let _ = write.call1(&wasm_bindgen::JsValue::NULL, &wasm_bindgen::JsValue::from_str(&value));
                }
                app.toast(crate::state::ToastKind::Info, "已复制");
            }>
            {crate::icons::icon("copy", 14)}
        </button>
    }
}

/// A relative timestamp that keeps the exact RFC3339 text in the title.
#[component]
pub fn RelativeTime(#[prop(into)] at: String) -> impl IntoView {
    let parsed = crate::fmt::parse_rfc3339_ms(&at);
    let now = crate::api::now_ms();
    let text = parsed
        .map(|ms| crate::fmt::relative_age(now, ms))
        .unwrap_or_else(|| "未观察".into());
    let absolute = at.clone();
    view! { <time class="timestamp" datetime=at.clone() title=absolute>{text}</time> }
}

/// Freshness of an observation: captured_at plus a stale flag.
#[component]
pub fn Freshness(
    #[prop(into)] captured_at: String,
    #[prop(default = false)] stale: bool,
) -> impl IntoView {
    let parsed = crate::fmt::parse_rfc3339_ms(&captured_at);
    let now = crate::api::now_ms();
    let age = parsed
        .map(|ms| crate::fmt::relative_age(now, ms))
        .unwrap_or_else(|| "未观察".into());
    view! {
        <span data-freshness data-stale=if stale { "true" } else { "false" } title=captured_at.clone()>
            <span class="fresh-dot" aria-hidden="true"></span>
            <span>"观察于 " {age}</span>
            {stale.then(|| view! { <span>"· 已过期"</span> })}
        </span>
    }
}

/// A key/value pair list for precise values in drawers and side panels.
#[component]
pub fn KeyValue(rows: Vec<(&'static str, String)>) -> impl IntoView {
    view! {
        <dl class="kv">
            {rows.into_iter().map(|(key, value)| view! {
                <div class="kv-row">
                    <dt>{key}</dt>
                    <dd>{if value.is_empty() { "未观察".to_string() } else { value }}</dd>
                </div>
            }).collect_view()}
        </dl>
    }
}

/// A code block for CLI equivalents and raw ids.
#[component]
pub fn CodeBlock(code: String) -> impl IntoView {
    view! {
        <div class="code-block">
            <code class="break">{code.clone()}</code>
            <CopyButton text=code/>
        </div>
    }
}

/// A toast host: one message at a time, announced politely.
#[component]
pub fn ToastHost() -> impl IntoView {
    let app = expect_context::<crate::state::App>();
    view! {
        <div class="toast-host" aria-live="polite" aria-atomic="true">
            {move || app.toast.get().map(|toast| {
                let tone = match toast.kind {
                    crate::state::ToastKind::Success => "success",
                    crate::state::ToastKind::Danger => "danger",
                    crate::state::ToastKind::Info => "info",
                };
                view! {
                    <div class="toast" data-toast data-tone=tone role="status">
                        {toast.text}
                    </div>
                }
            })}
        </div>
    }
}

/// A slide-over drawer with focus management and Escape to close.
#[component]
pub fn Drawer(
    open: RwSignal<bool>,
    #[prop(into)] title: String,
    #[prop(optional_no_strip)] subtitle: Option<String>,
    children: ChildrenFn,
) -> impl IntoView {
    let close = move || open.set(false);
    view! {
        <Show when=move || open.get() fallback=|| view! {}>
            <div class="drawer-layer">
                <aside class="drawer" data-drawer role="dialog" aria-modal="false" aria-labelledby="drawer-title"
                       on:keydown=move |event: web_sys::KeyboardEvent| {
                           if event.key() == "Escape" { close(); }
                       }>
                    <header class="drawer-head">
                        <div class="stack tight grow">
                            <h2 id="drawer-title">{title.clone()}</h2>
                            {subtitle.clone().map(|subtitle| view! { <span class="meta">{subtitle}</span> })}
                        </div>
                        <button type="button" class="icon-button" id="drawer-close" aria-label="关闭" on:click=move |_| close()>
                            {crate::icons::icon("close", 18)}
                        </button>
                    </header>
                    <div class="drawer-body">{children()}</div>
                </aside>
            </div>
        </Show>
    }
}

/// A modal confirmation dialog. The danger solid button is allowed here only.
#[component]
pub fn Dialog(
    open: RwSignal<bool>,
    #[prop(into)] title: String,
    #[prop(optional_no_strip)] confirm_label: Option<String>,
    #[prop(default = false)] danger: bool,
    #[prop(optional_no_strip)] on_confirm: Option<Callback<()>>,
    children: ChildrenFn,
) -> impl IntoView {
    let close = move || open.set(false);
    let confirm = confirm_label.clone();
    view! {
        <Show when=move || open.get() fallback=|| view! {}>
            <div class="dialog-layer">
                <div class="dialog" data-dialog role="dialog" aria-modal="true" aria-labelledby="dialog-title"
                     on:keydown=move |event: web_sys::KeyboardEvent| {
                         if event.key() == "Escape" { close(); }
                     }>
                    <h2 id="dialog-title">{title.clone()}</h2>
                    <div class="dialog-body">{children()}</div>
                    <div class="dialog-actions">
                        <Button kind=ButtonKind::Ghost on_click=Some(Callback::new(move |_| close()))>"取消"</Button>
                        {confirm.clone().map(|label| view! {
                            <Button kind=if danger { ButtonKind::Danger } else { ButtonKind::Primary }
                                on_click=Some(Callback::new(move |_| {
                                    if let Some(callback) = on_confirm { callback.call(()) }
                                    close();
                                }))>{label}</Button>
                        })}
                    </div>
                </div>
            </div>
        </Show>
    }
}

/// A summary of validation errors, focused on submit failure.
#[component]
pub fn ErrorSummary(errors: RwSignal<Vec<String>>) -> impl IntoView {
    view! {
        <Show when=move || !errors.get().is_empty() fallback=|| view! {}>
            <div class="error-summary" data-error-summary role="alert" tabindex="-1">
                <strong>"无法提交"</strong>
                <ul>
                    {move || errors.get().into_iter().map(|error| view! { <li>{error}</li> }).collect_view()}
                </ul>
            </div>
        </Show>
    }
}

/// A precise-value table. Used only when row/column lookup or field comparison
/// is the task; charts are the default for structure, trend and distribution.
#[component]
pub fn DataTable(
    #[prop(into)] caption: String,
    columns: Vec<&'static str>,
    rows: Vec<Vec<String>>,
    #[prop(optional_no_strip)] numeric: Option<Vec<bool>>,
    #[prop(optional_no_strip)] row_keys: Option<Vec<String>>,
) -> impl IntoView {
    let numeric = numeric.unwrap_or_default();
    let row_keys = row_keys.unwrap_or_default();
    view! {
        <div class="table-scroll scroll-x">
            <table class="data-table" data-table>
                <caption class="sr-only">{caption}</caption>
                <thead>
                    <tr>{columns.iter().map(|column| view! { <th scope="col">{*column}</th> }).collect_view()}</tr>
                </thead>
                <tbody>
                    {rows.into_iter().enumerate().map(|(row_index, row)| {
                        let key = row_keys.get(row_index).cloned();
                        view! {
                            <tr data-row-key=key>
                                {row.into_iter().enumerate().map(|(cell_index, cell)| {
                                    let is_number = numeric.get(cell_index).copied().unwrap_or(false);
                                    if cell_index == 0 {
                                        view! { <th scope="row" class=if is_number { "number" } else { "" }>{cell}</th> }.into_view()
                                    } else {
                                        view! { <td class=if is_number { "number" } else { "" }>{cell}</td> }.into_view()
                                    }
                                }).collect_view()}
                            </tr>
                        }
                    }).collect_view()}
                </tbody>
            </table>
        </div>
    }
}

/// A generic status word for an arbitrary L1 value (helper for legends).
pub fn l1_words() -> &'static [&'static str] {
    &L1_WORDS
}
