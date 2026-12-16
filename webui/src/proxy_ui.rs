use serde::Deserialize;

#[derive(Clone, Deserialize)]
struct Snapshot {
    recent_decisions: Option<Vec<Decision>>,
    decisions_evicted: Option<u64>,
    endpoint_cache: Option<EndpointCache>,
    schema_version: u32,
    running: bool,
    paused: bool,
    generation: u64,
    nodes: u64,
    tcp_sessions: u64,
    udp_sessions: u64,
    traffic: Option<Traffic>,
    last_tcp_end: Option<TcpEnd>,
    last_dial_failure: Option<DialFailure>,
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
    flushed_upload_bytes: Option<u64>,
    upload_bytes: u64,
    download_bytes: u64,
}
#[derive(Clone, Deserialize)]
struct ChainFailure {
    hop: u64,
    stage: String,
}
#[derive(Clone, Deserialize)]
struct DialFailure {
    network: String,
    reason: String,
}
#[derive(Clone, Deserialize)]
struct EndpointCache {
    hits: u64,
    misses: u64,
    expired: u64,
    invalidated: u64,
}
impl EndpointCache {
    fn summary(&self) -> String {
        format!(
            "节点地址缓存 · 命中 {} · 未命中 {} · 过期 {} · 失效 {}",
            self.hits, self.misses, self.expired, self.invalidated
        )
    }
}
#[derive(Clone, Deserialize)]
struct Decision {
    sequence: u64,
    network: String,
    action: String,
    result: String,
    reason: Option<String>,
    domain_source: String,
    attempts: u64,
    #[serde(default)]
    borrowed_dns_health: bool,
}
fn decision_lines(mut rows: Vec<Decision>) -> Vec<String> {
    rows.sort_by_key(|d| std::cmp::Reverse(d.sequence));
    rows.iter()
        .take(16)
        .map(|d| {
            let action = match d.action.as_str() {
                "proxy" => "代理",
                "direct" => "直连",
                "reject" => "拒绝",
                _ => "未知动作",
            };
            let result = match d.result.as_str() {
                "connected" => "已连接",
                "rejected" => "已拒绝",
                "failed" => "失败",
                _ => "未知结果",
            };
            let source = match d.domain_source.as_str() {
                "fake_ip" => "Fake IP",
                "dns" => "唯一 DNS 记录",
                "sniff" => "协议探测",
                "none" => "无记录",
                "ambiguous" => "共享地址歧义",
                _ => "未知来源",
            };
            let reason = d
                .reason
                .as_deref()
                .map(|r| format!(" · {}", dial_reason(r)))
                .unwrap_or_default();
            let borrowed = if d.borrowed_dns_health {
                " · 借用 DNS 健康样本"
            } else {
                ""
            };
            format!(
                "#{} · {} · {action} · {result}{reason} · 域名来源：{source} · 尝试 {} 次{borrowed}",
                d.sequence,
                network_label(&d.network),
                d.attempts
            )
        })
        .collect()
}
fn network_label(value: &str) -> &'static str {
    match value {
        "tcp" => "TCP",
        "udp" => "UDP",
        _ => "未知协议",
    }
}
fn dial_reason(value: &str) -> &'static str {
    match value {
        "interrupted" => "已中断",
        "deadline" => "超时",
        "route_retired" => "路由已替换",
        "invalid_mapping" => "映射失效",
        "target_denied" => "目标受限",
        "no_eligible_node" => "无可用节点",
        "direct_failed" => "直连失败",
        "policy_denied" => "策略拒绝",
        "unknown_node" => "节点不存在",
        "account_blocked" => "账户受限",
        "udp_unsupported" => "不支持 UDP",
        "endpoint_denied" => "节点地址受限",
        "transport_failed" => "传输失败",
        _ => "其他原因",
    }
}
impl DialFailure {
    fn summary(&self) -> String {
        let network = network_label(&self.network);
        let reason = dial_reason(&self.reason);
        format!("最近拨号失败 · {network} · {reason}")
    }
}
#[derive(Clone, Deserialize)]
struct Expansion {
    explicit: u64,
    expanded: u64,
    duplicates: u64,
    members: u64,
    default_kind: String,
}
impl Expansion {
    fn summary(&self) -> String {
        let kind = match self.default_kind.as_str() {
            "node" => "节点",
            "group" => "代理组",
            "direct" => "直连",
            "reject" => "拒绝",
            _ => "未知",
        };
        format!(
            "组展开 · 显式 {} · 追加 {} · 重复 {} · 成员 {} · 默认{kind}",
            self.explicit, self.expanded, self.duplicates, self.members
        )
    }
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
        if let Some(f) = &self.last_dial_failure {
            lines.push(f.summary());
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
                "最近结束的 TCP 连接 · {reason} · 上传 {}{} · 下载 {}",
                size(end.upload_bytes),
                end.flushed_upload_bytes
                    .map(|n| format!(" · 已刷新上行 {}", size(n)))
                    .unwrap_or_default(),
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
struct RefreshOutcome {
    parsed_nodes: Option<u64>,
    rejected_nodes: Option<u64>,
    published: bool,
}
#[derive(Clone, Deserialize)]
struct Subscription {
    last_refresh: Option<RefreshOutcome>,
    account_blocked: Option<bool>,
    interval_secs: Option<u64>,
    name: String,
    nodes: u64,
    state: String,
    cached: Option<bool>,
    fetched_at: Option<u64>,
    refresh_attempts: Option<u64>,
    content_revision: Option<u64>,
    persisted_revision: Option<u64>,
    account: Option<Account>,
    profile: Option<Profile>,
    dns_declared: Option<DnsSummary>,
    dns_authorized: Option<bool>,
    node_dns_authorized: Option<bool>,
}
#[derive(Clone, Deserialize)]
struct DnsSummary {
    hosts: u64,
    policies: u64,
    nameservers: u64,
    bootstrap: u64,
    proxy: u64,
    unsupported: u64,
    use_system_hosts: Option<bool>,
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
        if let Some(attempts) = self.refresh_attempts {
            rows.push(format!("本次配置已尝试刷新 {attempts} 次"));
        }
        if let Some(refresh) = &self.last_refresh
            && !refresh.published
            && let (Some(parsed), Some(rejected)) = (refresh.parsed_nodes, refresh.rejected_nodes)
        {
            rows.push(format!(
                "上次刷新未发布，解析通过 {parsed} 个节点，拒绝 {rejected} 个"
            ));
        }
        if let Some(current) = self.content_revision.filter(|v| *v > 0) {
            rows.push(match self.persisted_revision {
                Some(saved) => format!("运行版本 {current}，已保存版本 {saved}"),
                None => format!("运行版本 {current}，尚无已保存版本"),
            });
        }
        if self.cached == Some(true) {
            rows.push(
                if self.state == "ready" {
                    "已保存到缓存"
                } else {
                    "正在使用缓存"
                }
                .into(),
            );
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
                if p.dns { "已声明" } else { "未声明" }
            ));
        }
        if let Some(d) = &self.dns_declared {
            rows.push(format!(
                "DNS 声明 · {} 条主机映射 · {} 条策略 · {} 个上游",
                d.hosts, d.policies, d.nameservers
            ));
            rows.push(format!(
                "引导解析 {} 个 · 节点解析 {} 个 · 不支持 {} 项",
                d.bootstrap, d.proxy, d.unsupported
            ));
            let request = match d.use_system_hosts {
                Some(true) => "订阅请求启用",
                Some(false) => "订阅请求关闭",
                None => "订阅未声明",
            };
            rows.push(format!("系统 hosts 未启用（{request}）"));
        }
        if self.dns_authorized.is_some() || self.node_dns_authorized.is_some() {
            let status = |value| match value {
                Some(true) => "已授权",
                Some(false) => "未授权",
                None => "未知",
            };
            rows.push(format!(
                "本地授权 · 局域网 DNS {} · 节点 DNS {}",
                status(self.dns_authorized),
                status(self.node_dns_authorized)
            ));
        }
        rows
    }
    fn summary(&self) -> String {
        let state = match self.state.as_str() {
            "pending" => "等待更新",
            "persisting" => "已生效，正在写入缓存",
            "ready" if self.cached == Some(false) => "已生效，缓存写入失败",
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

#[cfg(any(test, target_arch = "wasm32"))]
fn selection_failure(status: Option<u16>, kind: Option<&str>) -> (bool, &'static str) {
    match kind {
        Some("revision_conflict") if status == Some(409) => {
            (true, "节点组版本已变化，已刷新，请重新选择。")
        }
        Some("proxy_busy") => (false, "代理正忙，请稍后重试。"),
        Some("proxy_offline") => (false, "代理未运行，请启动后重试。"),
        Some("proxy_storage") => (false, "无法保存节点选择，请检查存储后重试。"),
        Some("proxy_rejected") => (false, "节点选择被拒绝，请检查节点组配置。"),
        _ => (false, "节点选择失败，请重新读取状态后重试。"),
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
        expansion: Option<Expansion>,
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
    #[derive(Clone, Deserialize)]
    struct LocalList {
        schema_version: u32,
        revision: String,
        subscriptions: Vec<String>,
    }
    impl crate::api::Contract for LocalList {
        fn schema_version(&self) -> u32 {
            self.schema_version
        }
    }
    #[derive(Clone, Copy)]
    struct Editor {
        actions: Actions,
        list: RwSignal<Option<LocalList>>,
        notice: RwSignal<&'static str>,
        name: RwSignal<String>,
        fragment: RwSignal<String>,
        confirm: RwSignal<bool>,
    }
    impl Editor {
        fn close(self) {
            self.list.set(None);
            self.name.set(String::new());
            self.fragment.set(String::new());
            self.confirm.set(false);
            self.notice.set("");
        }
        fn request(self, op: &'static str) {
            if self.actions.busy.get_untracked() {
                return;
            }
            let Some(token) = self.actions.app.token.get_untracked() else {
                return;
            };
            let base = "/api/v1/proxy/subscriptions";
            let auth = format!("Bearer {token}");
            let req = if op.is_empty() {
                Request::get(base).header("Authorization", &auth).build()
            } else {
                let Some(list) = self.list.get_untracked() else {
                    return;
                };
                let name = self.name.get_untracked();
                if name.trim().is_empty() {
                    return;
                }
                let mut data = json!({"name":name,"expected_revision":list.revision});
                if op == "put" {
                    data["fragment"] = self.fragment.get_untracked().into();
                } else if !self.confirm.get_untracked() || !list.subscriptions.contains(&name) {
                    return;
                }
                self.confirm.set(false);
                self.fragment.set(String::new());
                Request::post(&format!("{base}/{op}"))
                    .header("Authorization", &auth)
                    .json(&data)
            };
            let Ok(req) = req else {
                self.notice.set("无法构建订阅请求。");
                return;
            };
            self.actions.busy.set(true);
            self.notice.set("正在处理…");
            spawn_local(async move {
                let response = crate::api::json::<LocalList>(req).await;
                if self.actions.busy.try_set(false).is_some()
                    || self.actions.app.token.get_untracked() != Some(token)
                {
                    return;
                }
                match response {
                    Ok(list) => {
                        self.list.set(Some(list));
                        self.notice.set(if op.is_empty() {
                            ""
                        } else {
                            "配置已保存，请手动重载代理配置。"
                        });
                    }
                    Err(e) => {
                        self.close();
                        self.notice.set(match e.status {
                            Some(403) => "本机未开放订阅管理。",
                            Some(409) => "配置版本已变化，请重新打开订阅管理。",
                            _ => "订阅操作失败，请重新打开并核对配置。",
                        });
                        if e.status == Some(401) {
                            crate::ui::handle_failure(self.actions.app, e);
                        }
                    }
                }
            });
        }
    }
    pub(super) fn editor(actions: Actions) -> impl IntoView {
        let ed = Editor {
            actions,
            list: create_rw_signal(None),
            notice: create_rw_signal(""),
            name: create_rw_signal(String::new()),
            fragment: create_rw_signal(String::new()),
            confirm: create_rw_signal(false),
        };
        create_effect(move |_| {
            actions.app.token.track();
            ed.close();
        });
        let busy = move || actions.busy.get();
        view! {
        <section aria-labelledby="proxy-sub-heading" style="overflow-wrap:anywhere">
        <h3 id="proxy-sub-heading">"本地订阅配置"</h3>
        <p role="status" id="proxy-sub-notice">{move||ed.notice.get()}</p>
        {move||match ed.list.get(){
        None=>view!{<button type="button" id="proxy-sub-open" disabled=busy on:click=move|_|ed.request("")>"打开订阅管理"</button>}.into_view(),
        Some(list)=>view!{
        <button type="button" id="proxy-sub-close" disabled=busy on:click=move|_|ed.close()>"关闭订阅管理"</button>
        <p>"已保存的订阅"</p><ul>{list.subscriptions.into_iter().map(|n|view!{<li>{n}</li>}).collect_view()}</ul>
        <label for="proxy-sub-name">"订阅名称"</label>
        <input id="proxy-sub-name" autocomplete="off" style="max-width:100%" disabled=busy prop:value=move||ed.name.get() on:input=move|ev|{ed.confirm.set(false);ed.name.set(event_target_value(&ev));}/>
        <p>"粘贴完整的同名 subscription KDL 节点。保存将替换原节点，提交后清空片段。"</p>
        <label for="proxy-sub-fragment">"订阅片段（可能包含密钥）"</label>
        <textarea id="proxy-sub-fragment" rows="5" style="width:100%;box-sizing:border-box" autocomplete="off" spellcheck="false" disabled=busy prop:value=move||ed.fragment.get() on:input=move|ev|{ed.confirm.set(false);ed.fragment.set(event_target_value(&ev));}></textarea>
        <div class="toolbar">
        <button type="button" id="proxy-sub-put" disabled=move||busy()||ed.name.with(|s|s.trim().is_empty())||ed.fragment.with(|s|s.trim().is_empty()) on:click=move|_|ed.request("put")>"保存订阅"</button>
        <button type="button" id="proxy-sub-delete" disabled=move||busy()||!ed.list.with(|v|v.as_ref().is_some_and(|l|l.subscriptions.contains(&ed.name.get()))) on:click=move|_|ed.confirm.set(true)>"删除订阅"</button>
        </div>
        <Show when=move||ed.confirm.get()><p>"确认删除订阅「"{move||ed.name.get()}"」？"</p>
        <button type="button" id="proxy-sub-confirm" disabled=busy on:click=move|_|ed.request("delete")>"确认删除"</button>
        <button type="button" on:click=move|_|ed.confirm.set(false)>"取消"</button></Show>
        }.into_view()}}
        </section>}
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
            self.request(path, body, None);
        }
        fn request(
            self,
            path: &'static str,
            body: Option<serde_json::Value>,
            refreshed: Option<&'static str>,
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
                        if path.ends_with("/select") {
                            let kind = err.envelope.as_ref().and_then(|e| e.kind.as_deref());
                            let (reread, message) = selection_failure(err.status, kind);
                            if reread {
                                self.request("/api/v1/proxy/groups", None, Some(message));
                                return;
                            }
                            self.notice.set(message);
                        } else {
                            self.notice.set("操作失败，请重新读取状态后重试。");
                        }
                        crate::ui::handle_failure(self.app, err);
                    }
                    Ok(reply) => {
                        if path.ends_with("refresh") {
                            self.notice.set("订阅更新已排队，请稍后刷新代理状态。");
                            self.groups.set(None);
                        } else {
                            self.notice.set(if let Some(message) = refreshed {
                                message
                            } else if reply.groups.is_empty() {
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
            {g.expansion.map(|e|view!{<p class="proxy-expansion">{e.summary()}</p>})}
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
    <details id="proxy-decisions">
    <summary>"最近转发决策"</summary>
    {data.endpoint_cache.as_ref().map(|c|view!{<p>{c.summary()}</p>})}
    {data.decisions_evicted.map(|n|view!{<p>{format!("已淘汰 {n} 条")}</p>})}
    {match data.recent_decisions.clone(){
    None=>"当前版本未提供决策记录".into_view(),
    Some(rows) if rows.is_empty()=>"暂无转发决策".into_view(),
    Some(rows)=>view!{<ul>{decision_lines(rows).into_iter().map(|line|view!{<li>{line}</li>}).collect_view()}</ul>}.into_view(),
    }}
    </details>
        <div class="toolbar">
        <button id="proxy-reload" type="button" disabled=move||actions.busy.get()||!data.running on:click=move |_|actions.manage("reload",result)>"重载代理配置"</button>
        <button id="proxy-toggle" type="button" disabled=move||actions.busy.get()||!data.running on:click=move |_|actions.manage(if data.paused{"resume"}else{"pause"},result)>{if data.paused{"恢复代理"}else{"暂停代理"}}</button>
        </div>
        <h3>"订阅"</h3>
        {if data.subscriptions.is_empty(){"暂无订阅".into_view()}else{view!{<ul>{data.subscriptions.iter().map(|s|view!{<li style="overflow-wrap:anywhere"><strong>{s.summary()}</strong>{actions.refresh(s.name.clone())}{s.details(timestamp).into_iter().map(|row|view!{<div>{row}</div>}).collect_view()}</li>}).collect_view()}</ul>}.into_view()}}
        }.into_view(),
        }}</div>{actions.panel()}{controls::editor(actions)}</section>
        }
}

#[test]
fn selection_errors_are_safe_and_only_conflicts_reread() {
    assert!(selection_failure(Some(409), Some("revision_conflict")).0);
    for kind in [
        Some("proxy_busy"),
        Some("proxy_offline"),
        Some("proxy_storage"),
        Some("proxy_rejected"),
        Some("private"),
        None,
    ] {
        let (reload, message) = selection_failure(Some(409), kind);
        assert!(!reload && !message.is_empty() && !message.contains("private"));
    }
    assert!(!selection_failure(Some(500), Some("revision_conflict")).0);
}

#[test]
fn rejected_batch_preserves_active_count() {
    let feed: Subscription = serde_json::from_str(r#"{"name":"test","nodes":3,"state":"stale","last_refresh":{"parsed_nodes":1,"rejected_nodes":1,"published":false}}"#).unwrap();
    assert!(feed.summary().contains("3 个节点"));
    assert_eq!(
        feed.details(|_| String::new()),
        ["上次刷新未发布，解析通过 1 个节点，拒绝 1 个"]
    );
}
#[test]
fn subscription_revision_details() {
    let feed: Subscription = serde_json::from_str(r#"{"name":"test","nodes":2,"state":"ready","cached":false,"refresh_attempts":4,"content_revision":2,"persisted_revision":1}"#).unwrap();
    assert_eq!(
        feed.details(|_| String::new()),
        ["本次配置已尝试刷新 4 次", "运行版本 2，已保存版本 1"]
    );
}
#[test]
fn subscription_persistence_state() {
    let mut feed: Subscription =
        serde_json::from_str(r#"{"name":"test","nodes":1,"state":"persisting","cached":false}"#)
            .unwrap();
    assert!(feed.summary().contains("正在写入缓存"));
    feed.state = "ready".into();
    assert!(feed.summary().contains("缓存写入失败"));
    feed.cached = Some(true);
    assert!(feed.summary().ends_with("就绪"));
}
#[test]
fn subscription_account_distinguishes_missing_zero_and_expired() {
    let rows = |account: serde_json::Value| {
        let feed: Subscription = serde_json::from_value(serde_json::json!({
            "name": "test", "state": "ready", "nodes": 1, "account": account
        }))
        .unwrap();
        feed.details(|_| unreachable!())
    };
    use serde_json::json;
    assert!(rows(json!(null)).is_empty());
    assert!(rows(json!({"used_bytes": null, "remaining_bytes": null})).is_empty());
    assert_eq!(rows(json!({"used_bytes": 0})), ["已用 0 B"]);
    assert_eq!(
        rows(json!({"remaining_bytes": 0, "expired": false})),
        ["剩余 0 B"]
    );
    assert_eq!(
        rows(json!({"remaining_bytes": 1, "expired": true})),
        ["剩余 1 B", "账户已过期"]
    );
}
#[test]
fn subscription_details_are_selective() {
    let s: Subscription=serde_json::from_str(r#"{"name":"test","nodes":2,"state":"ready","cached":true,"fetched_at":10,"account":{"remaining_bytes":0,"expires_date":"2030-01-01","expired":false,"secret":"private"},"profile":{"rules":2,"dns":true,"secret":"private"}}"#).unwrap();
    assert_eq!(
        s.details(|v| v.to_string()),
        [
            "已保存到缓存",
            "上次获取 10",
            "剩余 0 B",
            "账户到期 2030-01-01",
            "订阅内容 · 2 条规则 · 0 个代理组 · 0 个规则源 · DNS 已声明"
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
fn diagnostics_redact_unknown_values() {
    let mut exp: Expansion = serde_json::from_str(
        r#"{"explicit":2,"expanded":3,"duplicates":1,"members":4,"default_kind":"node"}"#,
    )
    .unwrap();
    assert_eq!(
        exp.summary(),
        "组展开 · 显式 2 · 追加 3 · 重复 1 · 成员 4 · 默认节点"
    );
    exp.default_kind = "secret".into();
    assert!(!exp.summary().contains("secret"));
    let failure: DialFailure =
        serde_json::from_str(r#"{"network":"tcp","reason":"deadline"}"#).unwrap();
    assert_eq!(failure.summary(), "最近拨号失败 · TCP · 超时");
}
#[test]
fn decision_shows_only_explicit_dns_health_borrowing() {
    let mut row = serde_json::json!({
        "sequence": 1, "network": "tcp", "action": "proxy",
        "result": "connected", "domain_source": "dns", "attempts": 1
    });
    for flag in [None, Some(false), Some(true)] {
        if let Some(value) = flag {
            row["borrowed_dns_health"] = value.into();
        }
        let lines = decision_lines(vec![serde_json::from_value(row.clone()).unwrap()]);
        assert_eq!(lines[0].contains("借用 DNS 健康样本"), flag == Some(true));
    }
}

#[test]
fn recent_decisions_are_bounded_and_redacted() {
    let mut row:Decision=serde_json::from_str(r#"{"network":"secret","action":"secret","result":"secret","domain_source":"secret","sequence":0,"reason":"secret","attempts":1}"#).unwrap();
    let lines = decision_lines(
        (1..=18)
            .map(|i| {
                row.sequence = i;
                row.clone()
            })
            .collect(),
    );
    assert_eq!(lines.len(), 16);
    assert!(lines[0].starts_with("#18 "));
    assert!(lines[15].starts_with("#3 "));
    assert!(!lines.join("").contains("secret"));
    let cache = EndpointCache {
        hits: 1,
        misses: 2,
        expired: 3,
        invalidated: 4,
    };
    assert_eq!(
        cache.summary(),
        "节点地址缓存 · 命中 1 · 未命中 2 · 过期 3 · 失效 4"
    );
}
#[test]
fn proxy_snapshot_contract() {
    let mut snapshot:Snapshot=serde_json::from_str(r#"{"schema_version":1,"running":true,"generation":1,"paused":false,"nodes":3,"tcp_sessions":4,"udp_sessions":5,"subscriptions":[{"name":"来源","nodes":2,"state":"stale"}]}"#).unwrap();
    assert!(crate::api::require_schema(&snapshot).is_ok());
    assert!(snapshot.traffic.is_none());
    assert!(
        snapshot.recent_decisions.is_none()
            && snapshot.decisions_evicted.is_none()
            && snapshot.endpoint_cache.is_none()
    );
    assert!(snapshot.diagnostics().is_empty());
    snapshot.last_dial_failure = Some(DialFailure {
        network: "secret".into(),
        reason: "secret".into(),
    });
    snapshot.last_tcp_end = Some(TcpEnd {
        flushed_upload_bytes: Some(1),
        reason: "secret".into(),
        upload_bytes: 1,
        download_bytes: 2,
    });
    snapshot.last_chain_failure = Some(ChainFailure {
        hop: 3,
        stage: "secret".into(),
    });
    let details = snapshot.diagnostics().join(" ");
    assert!(details.contains("已刷新上行 1 B") && details.contains("未知协议 · 其他原因"));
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
