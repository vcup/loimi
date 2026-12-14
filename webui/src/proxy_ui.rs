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
}
impl Subscription {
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
    {if data.subscriptions.is_empty(){"暂无订阅".into_view()}else{view!{<ul>{data.subscriptions.iter().map(|s|view!{<li style="overflow-wrap:anywhere">{s.summary()}</li>}).collect_view()}</ul>}.into_view()}}
    }.into_view(),
    }}</div></section>
    }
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
    snapshot.schema_version = 2;
    assert!(crate::api::require_schema(&snapshot).is_err());
    assert!(serde_json::from_str::<Snapshot>(r#"{"schema_version":1,"running":false}"#).is_err());
}
