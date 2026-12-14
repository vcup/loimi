use crate::{
    api,
    ui::{AppContext, handle_failure},
    wan_form::{draft, prepare},
};
use gloo_net::http::Request;
use leptos::*;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, serde::Deserialize)]
struct Status {
    schema_version: u32,
    config: Value,
    active: Value,
    restart_required: bool,
    #[serde(default)]
    uplinks: Vec<Value>,
    #[serde(default)]
    active_uplinks: Vec<Value>,
    #[serde(default)]
    active_uplink_ids: Option<Vec<String>>,
    active_uplink: Option<String>,
    offline: Option<bool>,
    uplink_status: Option<Vec<UplinkStatus>>,
}

#[derive(Clone, serde::Deserialize)]
struct UplinkStatus {
    id: String,
    selected: bool,
    reason: String,
}

#[derive(Clone, serde::Deserialize)]
struct Uplink {
    id: String,
    priority: u32,
    weight: Option<u16>,
    wan: Access,
    dns_upstreams: Option<Vec<String>>,
}

#[derive(Clone, serde::Deserialize)]
struct Access {
    interface: String,
    mode: String,
}
#[derive(serde::Deserialize)]
struct Live {
    #[serde(flatten)]
    status: Status,
    observation: Value,
    #[serde(default)]
    interface: Value,
}
impl api::Contract for Live {
    fn schema_version(&self) -> u32 {
        self.status.schema_version
    }
}
impl api::Contract for Status {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(serde::Deserialize)]
struct ApplyStatus {
    schema_version: u32,
    operation_id: Option<u64>,
    status: ApplyPhase,
    error: Option<String>,
}

#[derive(PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ApplyPhase {
    Idle,
    Applying,
    Applied,
    RolledBack,
    RollbackFailed,
}

impl api::Contract for ApplyStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

enum Edit {
    Refresh,
    Save(Value),
    Apply(Value),
}

fn readback_matches(status: &Status) -> bool {
    !status.restart_required
        && if status.uplinks.is_empty() {
            status.active_uplinks.is_empty() && status.config == status.active
        } else {
            status.uplinks == status.active_uplinks
        }
}

fn same_config(a: &Status, b: &Status) -> bool {
    a.config == b.config && a.uplinks == b.uplinks
}

fn same_running(a: &Status, b: &Status) -> bool {
    a.active_uplinks == b.active_uplinks && (!a.active_uplinks.is_empty() || a.active == b.active)
}

async fn application(token: &str, body: Option<Value>) -> Result<ApplyStatus, api::ApiFailure> {
    let auth = format!("Bearer {token}");
    let req = match body {
        Some(body) => Request::post("/api/v1/wan/apply")
            .header("Authorization", &auth)
            .json(&body),
        None => Request::get("/api/v1/wan/apply")
            .header("Authorization", &auth)
            .build(),
    };
    api::json(req.map_err(|_| api::missing_observation())?).await
}

async fn wait_for_apply(token: &str, mut op: ApplyStatus) -> Result<ApplyStatus, api::ApiFailure> {
    let id = op.operation_id;
    // The gateway may need to activate both the candidate and its predecessor.
    let deadline = js_sys::Date::now() + 100_000.0;
    while op.status == ApplyPhase::Applying {
        if id.is_none() || js_sys::Date::now() >= deadline {
            return Err(api::missing_observation());
        }
        gloo_timers::future::sleep(Duration::from_millis(350)).await;
        op = match application(token, None).await {
            Ok(read) => read,
            Err(err) if err.network => continue,
            Err(err) => return Err(err),
        };
        if op.operation_id != id || op.status == ApplyPhase::Idle {
            return Err(api::missing_observation());
        }
    }
    Ok(op)
}

fn reason(error: &api::ApiFailure) -> String {
    error
        .envelope
        .as_ref()
        .map(|e| format!("{} / {}", e.stage, e.error))
        .unwrap_or_else(|| {
            error
                .status
                .map_or_else(|| "连接失败或超时".into(), |s| format!("HTTP {s}"))
        })
}

async fn request(token: &str, body: Option<Value>) -> Result<Status, api::ApiFailure> {
    let auth = format!("Bearer {token}");
    let req = match body {
        Some(data) => Request::put("/api/v1/wan/config")
            .header("Authorization", &auth)
            .json(&data),
        None => Request::get("/api/v1/wan/config")
            .header("Authorization", &auth)
            .build(),
    };
    api::json(req.map_err(|_| api::ApiFailure {
        network: true,
        status: None,
        envelope: None,
    })?)
    .await
}

fn diagnosis(data: Value) -> impl IntoView {
    let reason = data["reason"].as_str().unwrap_or("暂无诊断结论").to_owned();
    let advice = match reason.as_str() {
        "interface_down" => "检查接口是否启用。",
        "no_carrier" => "检查网线、光猫和上游端口。",
        "address_conflict" | "address_missing" => "在接口与链路页核对 IPv4 地址和前缀。",
        "default_missing" | "default_conflict" => "核对主路由表的默认出口和下一跳。",
        "configured" => "本机配置匹配。请另行验证外网连通性。",
        _ => "请结合接口与链路状态核对网关观测。",
    };
    let rows = data
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() != "reason")
        .map(|(k, v)| {
            let label = match k.as_str() {
                "admin_up" => "管理启用",
                "carrier" => "物理载波",
                "address_matches" => "地址匹配",
                "main_default_matches" => "默认路由匹配",
                "reachability" => "外网可达",
                other => other,
            }
            .to_owned();
            let text = match v {
                Value::Null => "未知".into(),
                Value::Bool(true) => "是".into(),
                Value::Bool(false) => "否".into(),
                Value::String(s) => s.clone(),
                _ => v.to_string(),
            };
            view! {<div class="evidence-field"><dt>{label}</dt><dd class="mono">{text}</dd></div>}
        })
        .collect_view();
    view! {<section class="card"><h2>"运行诊断"</h2><p><code>{reason}</code>" · "{advice}</p><dl>{rows}</dl></section>}
}

fn uplink_view(status: Status) -> impl IntoView {
    let ids = status
        .active_uplink_ids
        .unwrap_or_else(|| status.active_uplink.into_iter().collect());
    let summary = if status.offline == Some(true) {
        "离线：当前没有选中的线路。".to_owned()
    } else if ids.is_empty() {
        "当前出口未知".to_owned()
    } else {
        format!("当前出口：{}", ids.join("、"))
    };
    let cards = status.active_uplinks.into_iter().filter_map(|v|serde_json::from_value::<Uplink>(v).ok()).map(|link| {
        let live = status.uplink_status.as_deref().unwrap_or_default().iter().find(|s| s.id == link.id);
        let selected = status.offline != Some(true) && live.map_or_else(|| ids.contains(&link.id), |s| s.selected);
        let reason = match live.map(|s| s.reason.as_str()) {
            Some("active") => "使用中",
            Some("carrier_down") => "物理链路断开",
            Some("probe_failed") => "健康探测失败",
            Some("awaiting_lease") => "等待 DHCP 租约",
            Some("awaiting_session") => "等待 PPPoE 会话",
            Some("waiting") => "等待接入",
            Some("starting") => "启动中",
            Some("unavailable") => "不可用",
            Some("standby") => "备用",
            Some("unmanaged") => "未接管",
            _ => "未知",
        };
        let mode = match link.wan.mode.as_str() {
            "static" => "静态 IPv4",
            "dhcp" => "DHCPv4",
            "pppoe" => "PPPoE",
            _ => "未知",
        };
        let dns = link.dns_upstreams.map(|servers| view! {
            <div class="evidence-field"><dt>"配置 DNS"</dt><dd class="mono">{servers.join("、")}</dd></div>
        });
        view! {
            <article class="card"><h3>{link.id}{selected.then_some(" · 当前出口")}</h3>
            <dl>
                <div class="evidence-field"><dt>"线路状态"</dt><dd>{reason}</dd></div>
                <div class="evidence-field"><dt>"接口"</dt><dd class="mono">{link.wan.interface}</dd></div>
                <div class="evidence-field"><dt>"优先级"</dt><dd>{link.priority}</dd></div>
                {link.weight.map(|w| view! {<div class="evidence-field"><dt>"权重"</dt><dd>{w}</dd></div>})}
                <div class="evidence-field"><dt>"接入方式"</dt><dd>{mode}</dd></div>
                {dns}
            </dl></article>
        }
    }).collect_view();
    view! {<section class="wan-uplinks"><h2>"多线路状态（只读）"</h2><p>{summary}</p>{cards}</section>}
}

fn editor(
    status: Status,
    switching: bool,
    busy: RwSignal<bool>,
    note: RwSignal<String>,
    sync: impl Fn(Edit) + Copy + 'static,
) -> impl IntoView {
    let rows = RwSignal::new(if switching {
        let wan = if status.config.is_null() {
            json!({"interface":"","mode":"dhcp","address":null,"gateway":null,"ipv6":false})
        } else {
            status.config.clone()
        };
        vec![draft(json!({"id":"primary","priority":10,"wan":wan}))]
    } else {
        status.uplinks.iter().cloned().map(draft).collect()
    });
    let active = store_value(json!(status.active_uplinks));
    let rollback = status.restart_required && !status.active_uplinks.is_empty();
    let save = move |e: ev::SubmitEvent| {
        e.prevent_default();
        match prepare(rows.get_untracked()) {
            Ok(data) if apply_submit(&e) || switching => {
                if confirm_apply() {
                    sync(Edit::Apply(data));
                }
            }
            Ok(data) => sync(Edit::Save(data)),
            Err((index, field, msg)) => {
                note.set(format!("线路 {}：{msg}", index + 1));
                if let Some(el) = document().get_element_by_id(&format!("uplink-{index}-{field}")) {
                    use wasm_bindgen::JsCast;
                    if let Some(input) = el.dyn_ref::<web_sys::HtmlInputElement>() {
                        let _ = input.set_attribute("aria-describedby", "uplink-message");
                        let _ = input.focus();
                    }
                }
            }
        }
    };
    view! {<form class="uplink-editor" on:submit=save><h2>"多线路配置"</h2>
    <p>"刷新线路状态会重置未保存的修改。"{status.restart_required.then_some("已保存，待重启。")}"优先级数字越小越优先。在线应用可能中断远程管理，请先确认备用管理通道。"</p>
    <p>"为每条线路填写权重，按比例分配新连接。全部留空使用主备模式。"</p>
    <p>"仅在权重模式下可指定客户端。首选线路不可用时，新连接回退到其他可用线路，恢复后新连接重新使用首选线路。"</p>
    {move || {let list=rows.get();let last=list.len()==1;list.into_iter().enumerate().map(|(i,row)|{
    let mode=RwSignal::new(row["wan"]["mode"].as_str().unwrap_or_default().to_owned());
    let set=move |key:&str,value:Value|rows.update_untracked(|v|{*v[i].pointer_mut(key).unwrap()=value});
    let field=|name:&'static str,label:&'static str,key:&'static str|{let value=row.pointer(key).and_then(Value::as_str).unwrap_or_default().to_owned();view!{<label>{label}<input id=format!("uplink-{i}-{name}") name=name prop:value=value on:input=move |e|set(key,json!(event_target_value(&e)))/></label>}};
    view!{<article class="card"><h3>{format!("线路 {}",i+1)}</h3><fieldset disabled=busy class="wan-fields">
    {field("id","线路标识","/id")}{field("interface","出口接口","/wan/interface")}{field("priority","优先级","/priority")}{field("weight","权重（1–256）","/weight")}{field("dns","DNS（IP:端口，留空继承）","/dns_upstreams")}
    <p>"同时填写目标和连续失败次数以启用 TCP 探测，两项留空则关闭。"</p>
    {field("probe","TCP 探测目标（IPv4:端口）","/probe/tcp")}{field("failures","探测连续失败次数（1–10）","/probe/failures")}
    {field("clients","首选本线路的客户端（内网 IPv4，逗号分隔）","/prefer_clients")}
    <label>"接入方式"<select name="mode" prop:value=mode on:change=move |e|{mode.set(event_target_value(&e));set("/wan/mode",json!(mode.get_untracked()));}><option value="dhcp">"DHCPv4"</option><option value="static">"静态 IPv4"</option><option value="pppoe">"PPPoE"</option></select></label>
    <label>"IPv6"<select prop:value=row["wan"]["ipv6"].to_string() on:change=move |e|set("/wan/ipv6",json!(event_target_value(&e)=="true"))><option value="false">"关闭"</option><option value="true">"开启"</option></select></label>
    <div hidden=move ||mode.get()!="pppoe"><label>"PPP 对端配置名（可选，不填密码）"<input type="text" autocomplete="off" id=format!("uplink-{i}-peer") prop:value=row["wan"]["peer"].as_str().unwrap_or_default().to_owned() on:input=move |e|set("/wan/peer",json!(event_target_value(&e)))/></label></div>
    <div hidden=move ||mode.get()!="static">{field("address","IPv4 地址 / 前缀长度","/wan/address")}{field("gateway","IPv4 网关","/wan/gateway")}</div>
    <button class="button secondary" type="button" disabled=last aria-label=format!("删除线路 {}",i+1) on:click=move |_|rows.update(|v|{v.remove(i);})>"删除线路"</button></fieldset></article>}
    }).collect_view()}}
    <div class="toolbar"><button class="button secondary" disabled=busy type="button" on:click=move |_|rows.update(|v|v.push(draft(json!({"id":"","priority":100,"wan":{"interface":"","mode":"dhcp","address":null,"gateway":null,"ipv6":false}}))))>"添加线路"</button>
    {(!switching).then(||view!{<button class="button secondary" disabled=busy type="submit">"保存多线路"</button>})}
    <button class="button primary" disabled=busy type="submit" id="wan-apply">"在线应用"</button>
    <button class="button secondary" type="button" disabled=move ||busy.get()||!rollback on:click=move |_|sync(Edit::Save(active.get_value()))>"回滚至运行配置"</button></div></form>}
}
fn confirm_apply() -> bool {
    window()
        .confirm_with_message("在线应用可能中断管理连接。请确认已有备用管理通道。继续应用吗？")
        .unwrap_or(false)
}
fn apply_submit(event: &ev::SubmitEvent) -> bool {
    event.submitter().is_some_and(|el| el.id() == "wan-apply")
}

#[component]
pub(crate) fn WanView(app: AppContext) -> impl IntoView {
    let busy = RwSignal::new(false);
    let note = RwSignal::new(String::new());
    let observation = RwSignal::new(Value::Null);
    let current = RwSignal::new(None::<Status>);
    let edit_multi = RwSignal::new(false);
    let previous = RwSignal::new(None::<Value>);
    let mode = RwSignal::new(String::new());
    let interface = RwSignal::new(String::new());
    let address = RwSignal::new(String::new());
    let gateway = RwSignal::new(String::new());
    let peer = RwSignal::new(String::new());
    let ipv6 = RwSignal::new(false);
    let fill = move |v: Value| {
        for (key, field) in [
            ("mode", mode),
            ("interface", interface),
            ("address", address),
            ("gateway", gateway),
            ("peer", peer),
        ] {
            field.set(v[key].as_str().unwrap_or_default().into());
        }
        ipv6.set(v["ipv6"].as_bool().unwrap_or(false));
    };
    let sync = move |change: Edit| {
        if busy.get_untracked() {
            return;
        }
        let Some(token) = app.token.get_untracked() else {
            return;
        };
        let (writing, applying, body) = match change {
            Edit::Refresh => (false, false, None),
            Edit::Save(ref value) | Edit::Apply(ref value) => {
                let Some(old) = current.get_untracked() else {
                    return;
                };
                let mut payload = if old.uplinks.is_empty() {
                    json!({"expected":old.config})
                } else {
                    json!({"expected_uplinks":old.uplinks})
                };
                payload[if value.is_array() {
                    "uplinks"
                } else {
                    "config"
                }] = value.clone();
                (true, matches!(change, Edit::Apply(_)), Some(payload))
            }
        };
        busy.set(true);
        note.set(
            if applying {
                "正在在线应用，请勿重复提交…"
            } else if writing {
                "正在保存并读回配置…"
            } else {
                "正在查询…"
            }
            .into(),
        );
        spawn_local(async move {
            let result = async {
                let mut saved = None;
                let mut operation = None;
                if applying {
                    let op = application(&token, body).await?;
                    if op.status != ApplyPhase::Applying || op.operation_id.is_none() {
                        return Err(api::missing_observation());
                    }
                    operation = Some(wait_for_apply(&token, op).await?);
                } else if writing {
                    saved = Some(request(&token, body).await?);
                } else {
                    match application(&token, None).await {
                        Ok(op) if op.status != ApplyPhase::Idle => {
                            if op.status == ApplyPhase::Applying {
                                note.try_set("正在查询在线应用结果…".into());
                            }
                            operation = Some(wait_for_apply(&token, op).await?);
                        }
                        Err(err) if err.denied() => return Err(err),
                        _ => {}
                    }
                }
                let result = request(&token, None).await?;
                let live = api::json::<Live>(
                    Request::get("/api/v1/wan/status")
                        .header("Authorization", &format!("Bearer {token}"))
                        .build()
                        .unwrap(),
                )
                .await;
                Ok::<_, api::ApiFailure>((saved, operation, result, live))
            }
            .await;
            if busy.try_set(false).is_some() || app.token.get_untracked().as_ref() != Some(&token) {
                return;
            }
            match result {
                Ok((saved, operation, status, live)) => {
                    let diagnosed = live.as_ref().is_ok_and(|live| {
                        same_config(&status, &live.status) && same_running(&status, &live.status)
                    });
                    match live {
                        Ok(mut l) => {
                            if l.interface.is_object() {
                                for (key, label) in [
                                    ("name", "接口名称"),
                                    ("link_state", "链路状态"),
                                    ("mtu", "MTU"),
                                    ("addresses", "接口地址"),
                                    ("observed_at", "观测时间"),
                                ] {
                                    if let Some(v) = l.interface.get(key) {
                                        l.observation[label] = v.clone();
                                    }
                                }
                            }
                            observation.set(l.observation);
                        }
                        Err(err) => {
                            if err.denied() {
                                handle_failure(app, err);
                                return;
                            }
                            observation.set(json!({"reason":"运行诊断查询失败"}));
                        }
                    }
                    if let Some(old) = current.get_untracked()
                        && old.uplinks.is_empty()
                        && status.uplinks.is_empty()
                        && old.config != status.config
                        && (saved.is_some()
                            || applying
                                && operation
                                    .as_ref()
                                    .is_some_and(|op| op.status == ApplyPhase::Applied))
                    {
                        previous.set(Some(old.config));
                    }
                    let feedback = operation.as_ref().and_then(|op| {
                        let verified = diagnosed
                            && (readback_matches(&status)
                                || op.status == ApplyPhase::RolledBack
                                    && current.get_untracked().is_some_and(|old| {
                                        same_config(&old, &status) && same_running(&old, &status)
                                    }));
                        let detail = op.error.as_deref().unwrap_or("原因未提供");
                        match op.status {
                            ApplyPhase::Applied if applying && verified => {
                                Some("已在线应用并读回一致。".into())
                            }
                            ApplyPhase::Applied if applying => {
                                Some("应用完成，但无法确认运行读回，请重新查询。".into())
                            }
                            ApplyPhase::RolledBack if verified => {
                                Some(format!("在线应用失败：{detail}。已回滚并读回一致。"))
                            }
                            ApplyPhase::RolledBack => Some(format!(
                                "在线应用失败：{detail}。网关报告已回滚，但无法确认运行读回。"
                            )),
                            ApplyPhase::RollbackFailed => Some(format!(
                                "在线应用失败且回滚失败：{detail}。请使用备用管理通道检查网关。"
                            )),
                            _ => None,
                        }
                    });
                    note.set(feedback.unwrap_or_else(|| {
                        match saved {
                            None => "已读取网关配置。",
                            Some(v) if v.config == status.config && v.uplinks == status.uplinks => {
                                "已保存并读回一致。"
                            }
                            Some(_) => "读回与保存响应不一致，请核对当前配置。",
                        }
                        .into()
                    }));
                    fill(status.config.clone());
                    edit_multi.set(!status.uplinks.is_empty());
                    current.set(Some(status));
                }
                Err(err) => {
                    // Preserve the draft on validation errors; uncertain writes require a reload.
                    if !writing || !matches!(err.status, Some(400 | 422)) {
                        current.set(None);
                    }
                    let reason = reason(&err);
                    note.set(format!(
                        "{reason}。{}",
                        if applying && matches!(err.status, Some(400 | 422)) {
                            "请核对输入后重新应用。"
                        } else if applying {
                            "未确认在线应用结果，请重新查询；不要重复提交。"
                        } else if writing && matches!(err.status, Some(400 | 422)) {
                            "请核对输入后重新保存。"
                        } else if writing {
                            "保存结果未确认，请重新查询。"
                        } else {
                            "请重新查询。"
                        }
                    ));
                    handle_failure(app, err);
                }
            }
        });
    };
    sync(Edit::Refresh);
    let submit = move |event: ev::SubmitEvent| {
        event.prevent_default();
        let m = mode.get_untracked();
        let mut next = if m.is_empty() {
            Value::Null
        } else {
            json!({"mode":m,"interface":interface.get_untracked().trim(),"ipv6":ipv6.get_untracked(),"address":null,"gateway":null})
        };
        if m == "pppoe" {
            let name = peer.get_untracked();
            let name = name.trim();
            next["peer"] = json!((!name.is_empty()).then_some(name));
        }
        if m == "static" {
            next["address"] = json!(address.get_untracked().trim());
            next["gateway"] = json!(gateway.get_untracked().trim());
        }
        if apply_submit(&event)
            || current.with(|s| s.as_ref().is_some_and(|s| !s.uplinks.is_empty()))
        {
            if confirm_apply() {
                sync(Edit::Apply(next));
            }
        } else {
            sync(Edit::Save(next));
        }
    };
    view! {<div class="wan-view">
        <div class="toolbar"><button class="button secondary" disabled=busy on:click=move |_|sync(Edit::Refresh)>{move || if current.with(|s| s.as_ref().is_some_and(|s| !s.uplinks.is_empty())) {"刷新线路状态"} else {"重新查询并重置表单"}}</button><span id="uplink-message" role="status">{note}</span></div>
        {move || current.get().map(|s| if s.active_uplinks.is_empty() { diagnosis(observation.get()).into_view() } else { uplink_view(s).into_view() })}
        <Show when=move ||current.with(Option::is_some)>
        <fieldset disabled=busy><legend>"编辑 WAN 配置模式"</legend>
        <label><input type="radio" name="wan-layout" value="single" prop:checked=move ||!edit_multi.get() on:change=move |_| {
            if let Some(s) = current.get_untracked() {
                fill(if s.uplinks.is_empty() { s.config } else { s.active });
            }
            edit_multi.set(false);
        }/>"单线路"</label>
        <label><input type="radio" name="wan-layout" value="multi" prop:checked=edit_multi on:change=move |_|edit_multi.set(true)/>"多线路"</label>
        </fieldset></Show>
        {move || edit_multi.get().then(|| current.get().map(|s| { let switching=s.uplinks.is_empty(); editor(s,switching,busy,note,sync) }))}
        <Show when=move ||current.with(Option::is_some) && !edit_multi.get()>
        <form class="card" on:submit=submit>
        <h2>"接入配置"</h2>
    <p>"当前运行："<code>{move ||current.get().map(|s|if s.active.is_null(){"未配置".into()}else{s.active.to_string()})}</code></p>
    <p>{move ||current.get().filter(|s|s.restart_required).map(|_|"有待生效的更改，请重启网关服务后重新查询。")}</p>
        <p>"已保存："<code>{move ||current.get().map(|s|if s.config.is_null(){"未配置".into()}else{s.config.to_string()})}</code></p>
        <fieldset class="wan-fields" disabled=busy>
        <label>"接入方式"<select prop:value=mode on:change=move |e|mode.set(event_target_value(&e))><option value="">"移除 WAN 配置"</option><option value="dhcp">"DHCPv4"</option><option value="static">"静态 IPv4"</option><option value="pppoe">"PPPoE"</option></select></label>
        <Show when=move ||!mode.get().is_empty()>
        <label>"出口接口"<input required maxlength="15" prop:value=interface on:input=move |e|interface.set(event_target_value(&e))/></label>
        <label>"IPv6"<select prop:value=move ||ipv6.get().to_string() on:change=move |e|ipv6.set(event_target_value(&e)=="true")><option value="false">"关闭"</option><option value="true">"开启"</option></select></label>
        </Show>
        <Show when=move ||mode.get()=="pppoe">
        <label>"PPP 对端配置名（可选）"<input autocomplete="off" prop:value=peer on:input=move |e|peer.set(event_target_value(&e))/></label>
        </Show>
        <Show when=move ||mode.get()=="static">
        <label>"IPv4 地址 / 前缀长度"<input required placeholder="192.0.2.2/24" prop:value=address on:input=move |e|address.set(event_target_value(&e))/></label>
        <label>"IPv4 网关"<input required placeholder="192.0.2.1" prop:value=gateway on:input=move |e|gateway.set(event_target_value(&e))/></label>
        </Show></fieldset>
        <Show when=move ||mode.get()=="pppoe"><p>"拨号凭据由网关主机保管，请在主机上配置 PPP 对端。"</p></Show>
        <p>"仅保存需重启或在线应用才能生效。在线应用可能中断远程管理，请先确认备用管理通道。"</p>
        <div class="toolbar"><Show when=move ||current.with(|s|s.as_ref().is_some_and(|s|s.uplinks.is_empty()))>
        <button class="button secondary" disabled=busy type="submit">{move ||if mode.get().is_empty(){"确认移除 WAN"}else{"保存配置"}}</button>
        </Show><button class="button primary" disabled=busy type="submit" id="wan-apply">"在线应用"</button>
        <button type="button" class="button secondary" disabled=move || busy.get() || !current.with(|s|s.as_ref().is_some_and(|s|s.restart_required))
            on:click=move |_|if let Some(status)=current.get_untracked().filter(|s|s.restart_required){
                fill(status.active);
                note.set("已载入运行配置，保存后撤销待生效的更改。".into());
            }>"载入运行配置"</button>
        <button type="button" class="button secondary" disabled=move ||busy.get()||previous.with(Option::is_none) on:click=move |_|if let Some(v)=previous.get_untracked(){fill(v);note.set("已载入上次写入前的配置，保存后回滚。".into());}>"载入上次配置"</button></div>
        </form></Show><TcxOrder app=app busy=busy/></div>}
}

#[derive(Clone, serde::Deserialize)]
struct TcxEntry {
    program_id: u32,
    link_id: u32,
    name: String,
    owned: bool,
}
#[derive(Clone, serde::Deserialize)]
struct TcxChain {
    interface: String,
    direction: String,
    revision: String,
    entries: Vec<TcxEntry>,
}
#[derive(serde::Deserialize)]
struct OrderStatus {
    schema_version: u32,
    chains: Vec<TcxChain>,
}
impl api::Contract for OrderStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

async fn order_request(token: &str, next: Option<Value>) -> Result<OrderStatus, api::ApiFailure> {
    const PATH: &str = "/api/v1/lan/tcx-chains";
    let auth = format!("Bearer {token}");
    let request = match next {
        Some(body) => Request::put(PATH)
            .header("Authorization", &auth)
            .json(&body),
        None => Request::get(PATH).header("Authorization", &auth).build(),
    };
    api::json(request.map_err(|_| api::ApiFailure {
        network: true,
        status: None,
        envelope: None,
    })?)
    .await
}

#[component]
fn TcxOrder(app: AppContext, busy: RwSignal<bool>) -> impl IntoView {
    let chains = RwSignal::new(Vec::<TcxChain>::new());
    let loading = RwSignal::new(false);
    let dragging = RwSignal::new(None::<usize>);
    let note = RwSignal::new(String::new());
    let disabled = move || loading.get() || busy.get();
    let sync = move |next: Option<Value>| {
        let Some(token) = app.token.get_untracked() else {
            return;
        };
        let write = next.is_some();
        if loading.get_untracked() || (write && busy.get_untracked()) {
            return;
        }
        dragging.set(None);
        loading.set(true);
        if write {
            busy.set(true)
        }
        note.set(
            if write {
                "正在移动 Loimi…"
            } else {
                "正在读取…"
            }
            .into(),
        );
        spawn_local(async move {
            let result = order_request(&token, next).await;
            if loading.try_set(false).is_some() {
                return;
            }
            if write {
                busy.set(false)
            }
            if app.token.get_untracked().as_ref() != Some(&token) {
                return;
            }
            match result {
                Ok(status) => {
                    note.set(
                        if status.chains.is_empty() {
                            "暂无 TCX 链"
                        } else if write {
                            "已更新 TCX 顺序"
                        } else {
                            ""
                        }
                        .into(),
                    );
                    chains.set(status.chains);
                }
                Err(err) => {
                    chains.set(vec![]);
                    note.set(if err.status == Some(503) {
                        "无法读取内核 TCX 链，请检查服务权限和内核支持，刷新后确认实际顺序。".into()
                    } else if err.status == Some(409) {
                        "顺序已变化，请刷新 TCX 列表后重试。".into()
                    } else {
                        format!("{}。请刷新 TCX 列表。", reason(&err))
                    });
                    handle_failure(app, err);
                }
            }
        });
    };
    sync(None);
    view! {<section class="card"><h2>"WAN 的 TCX 挂载顺序"</h2>
        <p id="tcx-help">"置前时，后续程序可能看到转换后的地址。置后时，前面的程序若终止处理，loimi 将收不到该包。请自行核对其他程序的规则并处理冲突。"</p>
    <p>"拖动 Loimi 到同一方向的目标位置，或用 Tab 选择位置并按 Enter。同一方向的 Loimi 实例一起移动。重新挂载时处理可能短暂中断，本次位置仅对当前挂载生效。"</p>
    <button type="button" class="button secondary" disabled=disabled on:click=move |_|sync(None)>"刷新 TCX 列表"</button><p role="status">{note}</p>
    {move ||chains.get().into_iter().enumerate().map(|(index,c)|{
    let owned=c.entries.iter().filter(|e|e.owned).count();
    let movable=owned>0 && owned<c.entries.len();
    let mut rows=Vec::new(); let mut position=0;
    let gap=|position:usize|{
    let body=json!({"interface":c.interface,"direction":c.direction,"revision":c.revision,"position":position});
    let apply=move ||sync(Some(body.clone()));let click=apply.clone();
    view!{<button type="button" class="button secondary tcx-gap" data-position=position disabled=disabled
    on:click=move |_|click() on:dragover=move |ev|if dragging.get_untracked()==Some(index){ev.prevent_default()}
    on:drop=move |ev|{ev.prevent_default();if dragging.get_untracked()==Some(index){apply()}}>
    {format!("移到位置 {}",position+1)}</button>}.into_view()
    };
    for e in &c.entries {
    if movable && !e.owned {rows.push(gap(position));}
    let source=e.owned && movable;
    let label=if e.owned{"Loimi"}else{"外部"};
    rows.push(view!{<div class="tcx-entry" draggable=move ||if source && !disabled(){"true"}else{"false"}
    on:dragstart=move |ev|if source && !disabled(){dragging.set(Some(index))}else{ev.prevent_default()}
    on:dragend=move |_|dragging.set(None)>
    {format!("{label} · {} · program #{} · link #{}",e.name,e.program_id,e.link_id)}</div>}.into_view());
    if !e.owned {position+=1;}
    }
    if movable {rows.push(gap(position));}
    view!{<section class="tcx-chain" data-interface=c.interface.clone() data-direction=c.direction.clone()><h3>{format!("{} · {}",c.interface,c.direction)}</h3>
    {if c.entries.is_empty(){"暂无 TCX 程序"}else if owned==0{"未挂载 Loimi"}else{""}}{rows}</section>}
    }).collect_view()}</section>}
}
