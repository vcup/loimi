use crate::ui::AppContext;
use leptos::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Deserialize)]
struct Status {
    windows: Vec<Window>,
    timeout_seconds: u64,
    per_line_hourly_limit: u32,
    hourly_budget_cents: u32,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Requested,
    Confirmed,
    Cancelled,
    Expired,
    Succeeded,
    Failed,
}

#[derive(Clone, Copy, Deserialize)]
struct Window {
    id: u64,
    line: u32,
    phase: Phase,
    cost_cents: u32,
    requested_at: u64,
    at: u64,
    address: Option<Address>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Address {
    Unknown,
    Shared,
    Changed,
    Unchanged,
}

impl Window {
    fn active(&self) -> bool {
        matches!(self.phase, Phase::Requested | Phase::Confirmed)
    }

    fn summary(&self) -> String {
        let phase = match self.phase {
            Phase::Requested => "待确认",
            Phase::Confirmed => "已确认，待人工处理",
            Phase::Cancelled => "已取消",
            Phase::Expired => "已超时",
            Phase::Succeeded => "维护成功",
            Phase::Failed => "维护失败",
        };
        format!(
            "请求 #{} · 线路 #{} · {phase} · {} 分",
            self.id, self.line, self.cost_cents
        )
    }

    fn record(&self) -> String {
        let address = match self.address {
            None => "",
            Some(Address::Unknown) => " · 地址未知",
            Some(Address::Shared) => " · 共享地址",
            Some(Address::Changed) => " · 地址已变化",
            Some(Address::Unchanged) => " · 地址未变化",
        };
        format!("{}{address} · 更新于 {}", self.summary(), self.at)
    }
}

async fn post(token: &str, req: Value) -> Result<Status, &'static str> {
    let response = gloo_net::http::Request::post("/api/v1/governance/maintenance")
        .header("Authorization", &format!("Bearer {token}"))
        .json(&req)
        .map_err(|_| "请求格式错误")?
        .send()
        .await
        .map_err(|_| "连接失败，操作结果未知，请刷新记录核查")?;
    match response.status() {
        200 => response
            .json()
            .await
            .map_err(|_| "无法识别维护结果，请刷新记录核查"),
        401 | 403 => Err("需要有效的管理员凭据"),
        400 | 409 | 422 => Err("请求被拒绝，请刷新记录并核对维护状态、次数和预算"),
        _ => Err("操作结果未知，请刷新记录核查"),
    }
}

#[component]
pub fn Maintenance() -> impl IntoView {
    let app = expect_context::<AppContext>();
    let selected = create_rw_signal(None::<u64>);
    let authorized = create_rw_signal(false);
    let action = create_action(move |command: &Option<Value>| {
        let token = app.token.get_untracked();
        let command = command.clone();
        async move {
            let token = token.ok_or("需要有效的管理员凭据")?;
            if let Some(req) = command {
                post(&token, req).await?;
                return post(&token, json!({"op":"status"}))
                    .await
                    .map_err(|_| "操作已登记，但重新读取失败，请刷新记录，勿重复提交");
            }
            post(&token, json!({"op":"status"})).await
        }
    });
    let pending = action.pending();
    let result = action.value();
    let submit = move |command| {
        if !pending.get_untracked() {
            authorized.set(false);
            selected.set(None);
            action.dispatch(command);
        }
    };
    let line = create_rw_signal(String::new());
    let cost = create_rw_signal(String::new());
    let request = move || {
        let line = line.get().trim().parse::<std::num::NonZeroU32>().ok()?;
        let cost_cents = cost
            .get()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n <= 1000)?;
        Some(json!({"op":"request", "line":line, "cost_cents":cost_cents}))
    };

    view! {
        <section id="maintenance">
            <style>{r#"
#maintenance .gov-row { display:flex; flex-wrap:wrap; align-items:center; gap:var(--primitive-dimension-space-12); margin-block:var(--primitive-dimension-space-12); }
#maintenance :is(select,input[type=text]) { display:block; max-width:100%; margin-top:var(--primitive-dimension-space-4); }
#maintenance label { min-width:0; }
#maintenance-output { overflow-wrap:anywhere; font-variant-numeric:tabular-nums; }
#maintenance-output [role=alert] { color:var(--semantic-color-status-danger-fg); }
#maintenance .records { max-height:22rem; overflow:auto; }
"#}</style>
            <header class="page-header"><h1>"线路维护"</h1>
                <p>"维护由外部人员手动执行。确认仅登记授权，不会操作设备。"</p>
            </header>
            <h2>"新建维护请求"</h2>
            <div class="gov-row">
                <label>"线路编号（正整数）"<input id="maintenance-line" type="text" inputmode="numeric" disabled=pending
                    on:input=move |ev| line.set(event_target_value(&ev)) /></label>
                <label>"预计费用（0 至 1000 分）"<input id="maintenance-cost" type="text" inputmode="numeric" disabled=pending
                    on:input=move |ev| cost.set(event_target_value(&ev)) /></label>
                <button class="button primary" id="maintenance-request" disabled=move || pending.get() || request().is_none()
                    on:click=move |_| { if let Some(req) = untrack(request) { submit(Some(req)); } }>"提交请求"</button>
            </div>
            <div class="gov-row">
                <h2>"维护请求"</h2>
                <button class="button secondary" id="maintenance-status" disabled=pending
                    on:click=move |_| submit(None)>"刷新记录"</button>
            </div>
            <div id="maintenance-output" aria-live="polite">{move || {
                if pending.get() { return "正在处理…".into_view(); }
                result.with(|data| {
                    let status = match data {
                        Some(Ok(s)) => s,
                        Some(Err(e)) => return view!{<p role="alert">{*e}</p>}.into_view(),
                        None => return ().into_view(),
                    };
                    if status.windows.is_empty() { return "暂无维护请求".into_view(); }
                    let active: Vec<_> = status.windows.iter().rev().filter(|w| w.active()).copied().collect();
                    let timeout = status.timeout_seconds;
                    let options = active.iter().map(|w| view! {
                        <option value=w.id.to_string()>{w.summary()}</option>
                    }).collect_view();
                    let records = status.windows.iter().rev().map(|w| view!{<p>{w.record()}</p>}).collect_view();
                    view! {
                        <p>{format!("请求有效期 {timeout} 秒 · 每小时每条线路最多确认 {} 次 · 总预算 {} 分/小时", status.per_line_hourly_limit, status.hourly_budget_cents)}</p>
                        <label>"活动请求"
                            <select id="maintenance-id" disabled=active.is_empty() on:change=move |ev| {
                                authorized.set(false);
                                selected.set(event_target_value(&ev).parse().ok());
                            }>
                                <option value="">{if active.is_empty() {"暂无活动请求"} else {"选择请求以预览"}}</option>
                                {options}
                            </select>
                        </label>
                        <div id="maintenance-preview">{move || {
                            let id = selected.get()?;
                            let w = active.iter().find(|w| w.id == id)?;
                            let requested = w.phase == Phase::Requested;
                            Some(view! {
                                <h3>"维护预览"</h3>
                                <p>{format!("{} · 到期时间 {}（Unix 秒）", w.summary(), w.requested_at.saturating_add(timeout))}</p>
                                <p>"该线路的会话可能中断，无法保证地址发生变化。"</p>
                                <div class="gov-row">
                                    {requested.then(|| view! {
                                        <label><input type="checkbox" id="maintenance-authorized" prop:checked=authorized
                                            on:change=move |ev| authorized.set(event_target_checked(&ev))/>
                                            "我已核对线路和费用，并授权本次维护"</label>
                                        <button class="button primary" id="maintenance-confirm" disabled=move || !authorized.get()
                                            on:click=move |_| {
                                                if authorized.get_untracked() && selected.get_untracked() == Some(id) {
                                                    submit(Some(json!({"op":"confirm","id":id,"authorized":true})));
                                                }
                                            }>"确认维护"</button>
                                    })}
                                    <button class="button secondary" id="maintenance-cancel"
                                        on:click=move |_| submit(Some(json!({"op":"cancel","id":id})))>"取消维护"</button>
                                </div>
                            })
                        }}</div>
                        <h2>"维护记录（Unix 秒）"</h2>
                        <div class="records" tabindex="0">{records}</div>
                    }.into_view()
                })
            }}</div>
        </section>
    }
}
