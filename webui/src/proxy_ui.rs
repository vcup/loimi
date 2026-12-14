use serde::Deserialize;

#[derive(Clone, Deserialize)]
struct Snapshot {
    schema_version: u32,
    running: bool,
    nodes: u64,
    tcp_sessions: u64,
    udp_sessions: u64,
    subscriptions: Vec<Subscription>,
}
impl crate::api::Contract for Snapshot {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}
#[derive(Clone, Deserialize)]
struct Subscription {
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
        let state = if self.running {
            "运行中"
        } else {
            "未运行"
        };
        format!(
            "{state} · {} 个节点 · TCP 会话 {} · UDP 会话 {}",
            self.nodes, self.tcp_sessions, self.udp_sessions
        )
    }
}

#[cfg(all(target_arch = "wasm32", not(test)))]
use leptos::*;
#[cfg(all(target_arch = "wasm32", not(test)))]
#[component]
pub fn ProxyStatus(app: crate::ui::AppContext) -> impl IntoView {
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
    <button type="button" on:click=move |_|refresh.update(|n| *n+=1)>"刷新代理状态"</button>
    <div role="status">{move || match result.get(){
    None=>"正在读取代理状态…".into_view(),
    Some(Err(_))=>"无法读取代理状态，请刷新重试。".into_view(),
    Some(Ok(data))=>view!{
    <p>{data.summary()}</p>
    <h3>"订阅"</h3>
    {if data.subscriptions.is_empty(){"暂无订阅".into_view()}else{view!{<ul>{data.subscriptions.iter().map(|s|view!{<li style="overflow-wrap:anywhere"><strong>{s.summary()}</strong>{s.details(timestamp).into_iter().map(|row|view!{<div>{row}</div>}).collect_view()}</li>}).collect_view()}</ul>}.into_view()}}
    }.into_view(),
    }}</div></section>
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
fn proxy_snapshot_contract() {
    let mut snapshot:Snapshot=serde_json::from_str(r#"{"schema_version":1,"running":true,"nodes":3,"tcp_sessions":4,"udp_sessions":5,"subscriptions":[{"name":"来源","nodes":2,"state":"stale"}]}"#).unwrap();
    assert!(crate::api::require_schema(&snapshot).is_ok());
    assert_eq!(
        snapshot.summary(),
        "运行中 · 3 个节点 · TCP 会话 4 · UDP 会话 5"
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
