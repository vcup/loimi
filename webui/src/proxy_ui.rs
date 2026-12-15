use serde::Deserialize;

#[derive(Clone, Deserialize)]
struct Snapshot {
    schema_version: u32,
    running: bool,
    paused: bool,
    generation: u64,
    nodes: u64,
    tcp_sessions: u64,
    udp_sessions: u64,
    traffic: Option<Traffic>,
    last_tcp_end: Option<TcpEnd>,
    last_chain_failure: Option<ChainFailure>,
    probe_success: Option<u64>,
    probe_failure: Option<u64>,
    no_alive: Option<u64>,
    dns_health_timeouts: Option<u64>,
    borrowed_dns_routes: Option<u64>,
    subscriptions: Vec<Subscription>,
}
#[derive(Clone, Deserialize)]
struct TcpEnd {
    reason: String,
    upload_bytes: u64,
    download_bytes: u64,
}
#[derive(Clone, Deserialize)]
struct ChainFailure {
    hop: u64,
    stage: String,
}
impl Snapshot {
    fn diagnostics(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let (Some(ok), Some(err)) = (self.probe_success, self.probe_failure) {
            lines.push(format!("主动探测 · 成功 {ok} 次 · 失败 {err} 次"));
        }
        if let (Some(dead), Some(timeouts), Some(borrowed)) = (
            self.no_alive,
            self.dns_health_timeouts,
            self.borrowed_dns_routes,
        ) {
            lines.push(format!("无可用节点 {dead} 次 · DNS 健康超时 {timeouts} 次 · 借用 DNS 样本选路 {borrowed} 次"));
        }
        if let Some(end) = &self.last_tcp_end {
            let reason = match end.reason.as_str() {
                "completed" => "正常关闭",
                "unexpected_eof" => "意外断开",
                "reset" => "连接重置",
                "cancelled" => "已取消",
                "timeout" => "超时",
                "broken_pipe" => "写入中断",
                _ => "传输错误",
            };
            lines.push(format!(
                "最近结束的 TCP 连接 · {reason} · 上传 {} · 下载 {}",
                size(end.upload_bytes),
                size(end.download_bytes)
            ));
        }
        if let Some(f) = &self.last_chain_failure {
            let stage = match f.stage.as_str() {
                "resolve" => "地址解析",
                "connect" => "连接",
                "handshake" => "握手",
                _ => "通信",
            };
            lines.push(format!("最近的代理链故障 · 第 {} 跳{stage}失败", f.hop));
        }
        lines
    }
}
impl crate::api::Contract for Snapshot {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}
#[derive(Clone, Deserialize)]
struct Traffic {
    upload_bytes: u64,
    download_bytes: u64,
    udp_upload_packets: u64,
    udp_download_packets: u64,
}
impl Traffic {
    fn summary(&self) -> String {
        format!(
            "代理流量 · 上传 {} · 下载 {} · UDP 上行 {} 包 · 下行 {} 包",
            size(self.upload_bytes),
            size(self.download_bytes),
            self.udp_upload_packets,
            self.udp_download_packets
        )
    }
}
#[derive(Clone, Deserialize)]
struct Subscription {
    account_blocked: Option<bool>,
    interval_secs: Option<u64>,
    name: String,
    nodes: u64,
    state: String,
    cached: Option<bool>,
    fetched_at: Option<u64>,
    account: Option<Account>,
    profile: Option<Profile>,
}
#[derive(Clone, Deserialize)]
struct Account {
    used_bytes: Option<u64>,
    remaining_bytes: Option<u64>,
    total_bytes: Option<u64>,
    expires_at: Option<u64>,
    expires_date: Option<String>,
    expired: Option<bool>,
}
#[derive(Clone, Deserialize, Default)]
#[serde(default)]
struct Profile {
    rules: u64,
    proxy_groups: u64,
    rule_providers: u64,
    dns: bool,
}
fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if value < 1024.0 {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.2} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.2} EiB")
}
#[cfg(all(target_arch = "wasm32", not(test)))]
fn timestamp(secs: u64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(secs as f64 * 1000.));
    if !d.get_time().is_finite() {
        return "未知时间".into();
    }
    let iso = String::from(d.to_iso_string());
    format!(
        "{} UTC",
        iso.split('.').next().unwrap_or_default().replace('T', " ")
    )
}
impl Subscription {
    fn details(&self, time: fn(u64) -> String) -> Vec<String> {
        let mut rows = Vec::new();
        if self.account_blocked == Some(true) {
            rows.push("账户受限，已停用此订阅节点".into());
        }
        if let Some(interval) = self.interval_secs {
            rows.push(format!("刷新间隔 {interval} 秒"));
        }
        if self.cached == Some(true) {
            rows.push("正在使用缓存".into());
        }
        if let Some(t) = self.fetched_at {
            rows.push(format!("上次获取 {}", time(t)));
        }
        if let Some(a) = &self.account {
            let traffic = [
                ("已用", a.used_bytes),
                ("剩余", a.remaining_bytes),
                ("总量", a.total_bytes),
            ]
            .into_iter()
            .filter_map(|(label, b)| b.map(|b| format!("{label} {}", size(b))))
            .collect::<Vec<_>>();
            if !traffic.is_empty() {
                rows.push(traffic.join(" · "));
            }
            let expiry = a.expires_at.map(time).or_else(|| {
                a.expires_date
                    .clone()
                    .filter(|s| s.len() == 10 && s.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
            });
            if let Some(date) = expiry {
                rows.push(format!("账户到期 {date}"));
            }
            if a.expired == Some(true) {
                rows.push("账户已过期".into());
            }
        }
        if let Some(p) = &self.profile
            && (p.rules > 0 || p.proxy_groups > 0 || p.rule_providers > 0 || p.dns)
        {
            rows.push(format!(
                "订阅内容 · {} 条规则 · {} 个代理组 · {} 个规则源 · DNS {}",
                p.rules,
                p.proxy_groups,
                p.rule_providers,
                if p.dns { "已配置" } else { "未配置" }
            ));
        }
        rows
    }
    fn summary(&self) -> String {
        let state = match self.state.as_str() {
            "pending" => "等待更新",
            "ready" => "就绪",
            "failed" => "更新失败",
            "stale" => "数据已过期",
            _ => "状态未知",
        };
        format!("{} · {} 个节点 · {state}", self.name, self.nodes)
    }
}
impl Snapshot {
    fn summary(&self) -> String {
        let state = if self.paused {
            "已暂停"
        } else if self.running {
            "运行中"
        } else {
            "未运行"
        };
        format!(
            "{state} · {} 个节点 · TCP 会话 {} · UDP 会话 {} · 配置代次 {}",
            self.nodes, self.tcp_sessions, self.udp_sessions, self.generation
        )
    }
}

#[cfg(all(target_arch = "wasm32", not(test)))]
use leptos::*;
#[cfg(all(target_arch = "wasm32", not(test)))]
#[cfg(all(target_arch = "wasm32", not(test)))]
mod controls {
    use super::*;
    use gloo_net::http::Request;
    use serde_json::json;
    #[derive(Deserialize)]
    struct Reply {
        schema_version: u32,
        #[serde(default)]
        groups: Vec<Group>,
    }
    impl crate::api::Contract for Reply {
        fn schema_version(&self) -> u32 {
            self.schema_version
        }
    }
    #[derive(Clone, Deserialize)]
    struct Group {
        revision: u64,
        subscription: String,
        group: String,
        members: Vec<String>,
        selected: Option<String>,
        #[serde(rename = "override")]
        manual: bool,
        #[serde(default)]
        invalid: bool,
    }
    #[derive(Clone, Copy)]
    pub(super) struct Actions {
        app: crate::ui::AppContext,
        pub(super) busy: RwSignal<bool>,
        groups: RwSignal<Option<Vec<Group>>>,
        notice: RwSignal<&'static str>,
    }
    impl Actions {
        pub(super) fn new(app: crate::ui::AppContext) -> Self {
            Self {
                app,
                busy: create_rw_signal(false),
                groups: create_rw_signal(None),
                notice: create_rw_signal(""),
            }
        }
        pub(super) fn manage(
            self,
            action: &'static str,
            result: RwSignal<Option<Result<Snapshot, crate::api::ApiFailure>>>,
        ) {
            if self.busy.get_untracked() {
                return;
            }
            let Some(token) = self.app.token.get_untracked() else {
                return;
            };
            self.busy.set(true);
            self.notice.set("正在处理…");
            spawn_local(async move {
                let request = Request::post(&format!("/api/v1/proxy/{action}"))
                    .header("Authorization", &format!("Bearer {token}"))
                    .json(&json!({}))
                    .unwrap();
                let reply = crate::api::json::<Snapshot>(request).await;
                if self.busy.try_set(false).is_some()
                    || self.app.token.get_untracked() != Some(token)
                {
                    return;
                }
                match reply {
                    Ok(data) => {
                        self.groups.set(None);
                        result.set(Some(Ok(data)));
                        self.notice.set(match action {
                            "reload" => "代理配置已重载。",
                            "pause" => "代理已暂停。",
                            _ => "代理已恢复。",
                        });
                    }
                    Err(err) => {
                        self.notice.set(if action == "reload" {
                            "重载失败，请检查代理配置并刷新状态。"
                        } else {
                            "操作失败，请刷新代理状态后重试。"
                        });
                        crate::ui::handle_failure(self.app, err);
                    }
                }
            });
        }
        fn submit(self, path: &'static str, body: Option<serde_json::Value>) {
            if self.busy.get_untracked() {
                return;
            }
            let Some(token) = self.app.token.get_untracked() else {
                return;
            };
            self.busy.set(true);
            self.notice.set("正在处理…");
            spawn_local(async move {
                let auth = format!("Bearer {token}");
                let req = if let Some(data) = body {
                    Request::post(path)
                        .header("Authorization", &auth)
                        .json(&data)
                        .unwrap()
                } else {
                    Request::get(path)
                        .header("Authorization", &auth)
                        .build()
                        .unwrap()
                };
                let response = crate::api::json::<Reply>(req).await;
                if self.busy.try_set(false).is_some()
                    || self.app.token.get_untracked() != Some(token)
                {
                    return;
                }
                match response {
                    Err(err) => {
                        if err.status == Some(409) && path.ends_with("/select") {
                            self.submit("/api/v1/proxy/groups", None);
                            return;
                        }
                        self.notice.set("操作失败，请重新读取状态后重试。");
                        crate::ui::handle_failure(self.app, err);
                    }
                    Ok(reply) => {
                        if path.ends_with("refresh") {
                            self.notice.set("订阅更新已排队，请稍后刷新代理状态。");
                            self.groups.set(None);
                        } else {
                            self.notice.set(if reply.groups.is_empty() {
                                "暂无可选节点组"
                            } else {
                                ""
                            });
                            self.groups.set(Some(reply.groups));
                        }
                    }
                }
            });
        }
        pub(super) fn refresh(self, name: String) -> impl IntoView {
            view! {<button type="button" class="proxy-update" disabled=move||self.busy.get() on:click=move |_|self.submit("/api/v1/proxy/subscriptions/refresh",Some(json!({"name":name})))>"更新订阅"</button>}
        }
        fn row(self, g: Group) -> impl IntoView {
            let current = g.selected.unwrap_or_default();
            let choice = create_rw_signal(current.clone());
            let title = format!(
                "{} / {} · {}",
                g.subscription,
                g.group,
                if g.invalid {
                    "原选择已失效，已恢复默认"
                } else if g.manual {
                    "手动选择"
                } else {
                    "自动选择"
                }
            );
            let apply = move |member: Option<String>| {
                self.submit(
                    "/api/v1/proxy/groups/select",
                    Some(json!({"subscription":g.subscription,"group":g.group,"member":member,"expected_revision":g.revision})),
                )
            };
            let reset = apply.clone();
            view! {<div style="overflow-wrap:anywhere"><label>{title}
            <select style="max-width:100%" disabled=move||self.busy.get() on:change=move|ev|choice.set(event_target_value(&ev))>
            <option value="" disabled selected=current.is_empty()>"请选择节点"</option>
            {g.members.into_iter().map(|m|view!{<option selected=m==current value=m.clone()>{m.clone()}</option>}).collect_view()}
            </select></label>
            <button type="button" class="proxy-apply" disabled=move||self.busy.get()||choice.get().is_empty() on:click=move|_|apply(Some(choice.get_untracked()))>"应用选择"</button>
            <button type="button" class="proxy-reset" disabled=move||self.busy.get()||!(g.manual || g.invalid) on:click=move|_|reset(None)>"撤销选择"</button></div>}
        }
        pub(super) fn panel(self) -> impl IntoView {
            view! {
            <button type="button" id="proxy-choices" disabled=move||self.busy.get() on:click=move|_|{if self.groups.get_untracked().is_some(){self.groups.set(None);self.notice.set("")}else{self.submit("/api/v1/proxy/groups",None)}}>{move||if self.groups.with(|v|v.is_some()){"隐藏节点"}else{"查看节点"}}</button>
            <p role="status">{move||self.notice.get()}</p>
            {move||self.groups.get().unwrap_or_default().into_iter().map(|g|self.row(g)).collect_view()}
            }
        }
    }
}
#[cfg(all(target_arch = "wasm32", not(test)))]
#[component]
pub fn ProxyStatus(app: crate::ui::AppContext) -> impl IntoView {
    let actions = controls::Actions::new(app);
    let result = create_rw_signal(None::<Result<Snapshot, crate::api::ApiFailure>>);
    let refresh = create_rw_signal(0u32);
    create_effect(move |_| {
        let key = (app.reload.get(), refresh.get());
        let Some(token) = app.token.get() else { return };
        result.set(None);
        spawn_local(async move {
            let request = gloo_net::http::Request::get("/api/v1/proxy/status")
                .header("Authorization", &format!("Bearer {token}"))
                .build()
                .unwrap();
            let response = crate::api::json(request).await;
            if refresh.try_get_untracked() != Some(key.1)
                || app.reload.get_untracked() != key.0
                || app.token.get_untracked() != Some(token)
            {
                return;
            }
            if let Err(error) = &response {
                crate::ui::handle_failure(app, error.clone());
            }
            result.try_set(Some(response));
        });
    });
    view! {
    <section class="card" aria-labelledby="proxy-title">
    <h2 id="proxy-title">"透明代理"</h2>
    <button type="button" disabled=move||actions.busy.get() on:click=move |_|refresh.update(|n| *n+=1)>"刷新代理状态"</button>
    <div role="status">{move || match result.get(){
    None=>"正在读取代理状态…".into_view(),
    Some(Err(_))=>"无法读取代理状态，请刷新重试。".into_view(),
    Some(Ok(data))=>view!{
    <p>{data.summary()}</p>
    {data.traffic.as_ref().map(|t|view!{<p>{t.summary()}</p>})}
    {data.diagnostics().into_iter().map(|line|view!{<p>{line}</p>}).collect_view()}
    <div class="toolbar">
    <button id="proxy-reload" type="button" disabled=move||actions.busy.get()||!data.running on:click=move |_|actions.manage("reload",result)>"重载代理配置"</button>
    <button id="proxy-toggle" type="button" disabled=move||actions.busy.get()||!data.running on:click=move |_|actions.manage(if data.paused{"resume"}else{"pause"},result)>{if data.paused{"恢复代理"}else{"暂停代理"}}</button>
    </div>
    <h3>"订阅"</h3>
    {if data.subscriptions.is_empty(){"暂无订阅".into_view()}else{view!{<ul>{data.subscriptions.iter().map(|s|view!{<li style="overflow-wrap:anywhere"><strong>{s.summary()}</strong>{actions.refresh(s.name.clone())}{s.details(timestamp).into_iter().map(|row|view!{<div>{row}</div>}).collect_view()}</li>}).collect_view()}</ul>}.into_view()}}
    }.into_view(),
    }}</div>{actions.panel()}</section>
    }
}

#[test]
fn subscription_details_are_selective() {
    let s: Subscription=serde_json::from_str(r#"{"name":"test","nodes":2,"state":"ready","cached":true,"fetched_at":10,"account":{"remaining_bytes":0,"expires_date":"2030-01-01","expired":false,"secret":"private"},"profile":{"rules":2,"dns":true,"secret":"private"}}"#).unwrap();
    assert_eq!(
        s.details(|v| v.to_string()),
        [
            "正在使用缓存",
            "上次获取 10",
            "剩余 0 B",
            "账户到期 2030-01-01",
            "订阅内容 · 2 条规则 · 0 个代理组 · 0 个规则源 · DNS 已配置"
        ]
    );
}
#[test]
fn traffic_and_admission() {
    let traffic: Traffic = serde_json::from_str(r#"{"upload_bytes":0,"download_bytes":2048,"udp_upload_packets":7,"udp_download_packets":5}"#).unwrap();
    assert_eq!(
        traffic.summary(),
        "代理流量 · 上传 0 B · 下载 2.00 KiB · UDP 上行 7 包 · 下行 5 包"
    );
    let mut feed: Subscription = serde_json::from_str(
        r#"{"name":"test","state":"ready","nodes":2,"account_blocked":true,"interval_secs":60}"#,
    )
    .unwrap();
    assert_eq!(
        feed.details(|_| unreachable!()),
        ["账户受限，已停用此订阅节点", "刷新间隔 60 秒"]
    );
    feed.account_blocked = Some(false);
    assert_eq!(feed.details(|_| unreachable!()), ["刷新间隔 60 秒"]);
}
#[test]
fn proxy_snapshot_contract() {
    let mut snapshot:Snapshot=serde_json::from_str(r#"{"schema_version":1,"running":true,"generation":1,"paused":false,"nodes":3,"tcp_sessions":4,"udp_sessions":5,"subscriptions":[{"name":"来源","nodes":2,"state":"stale"}]}"#).unwrap();
    assert!(crate::api::require_schema(&snapshot).is_ok());
    assert!(snapshot.traffic.is_none());
    assert!(snapshot.diagnostics().is_empty());
    snapshot.last_tcp_end = Some(TcpEnd {
        reason: "secret".into(),
        upload_bytes: 1,
        download_bytes: 2,
    });
    snapshot.last_chain_failure = Some(ChainFailure {
        hop: 3,
        stage: "secret".into(),
    });
    let details = snapshot.diagnostics().join(" ");
    assert!(!details.contains("secret"));
    assert!(details.contains("传输错误") && details.contains("第 3 跳通信失败"));
    assert_eq!(
        snapshot.summary(),
        "运行中 · 3 个节点 · TCP 会话 4 · UDP 会话 5 · 配置代次 1"
    );
    assert_eq!(
        snapshot.subscriptions[0].summary(),
        "来源 · 2 个节点 · 数据已过期"
    );
    assert!(
        snapshot.subscriptions[0]
            .details(|s| s.to_string())
            .is_empty()
    );
    snapshot.schema_version = 2;
    assert!(crate::api::require_schema(&snapshot).is_err());
    assert!(serde_json::from_str::<Snapshot>(r#"{"schema_version":1,"running":false}"#).is_err());
}
