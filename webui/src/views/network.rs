//! V-07 接口、区域、桥与 WiFi, V-08 上联与寻址, V-09 地址租约与设备,
//! V-10 启动协调与交付 (gap), V-11 IPv6 前缀与 RA (gap).
//!
//! All data is read from the gateway endpoints listed in views.json. Writes go
//! through plan → apply with an idempotency key kept in sessionStorage
//! (`loimi.unresolved_key`): an unknown outcome is resolved by re-querying that
//! key, never by submitting a new plan. Anything without an API (zones, VLAN,
//! WiFi, boot, IPv6) is shown as a named gap.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::evidence;
use crate::fmt;
use crate::models::{ConfigView, Interface, Interfaces, LanLeases, LanStatus};
use crate::router::Route;
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use crate::viz::layout::{TopoEdge, TopoNode};
use crate::write_policy::{self, Action, ChangeRequest, Ipv4Address, Plan};
use leptos::*;
use serde::Deserialize;
use wasm_bindgen::{JsCast, JsValue};

// --- shared helpers ---------------------------------------------------------

fn tone_word(tone: Tone) -> &'static str {
    match tone {
        Tone::Success => "success",
        Tone::Warn => "warn",
        Tone::Danger => "danger",
        Tone::Info => "info",
        Tone::Neutral => "neutral",
    }
}

fn state_word(raw: &str) -> String {
    evidence::l1(raw).0.to_string()
}

fn state_tone(raw: &str) -> Tone {
    let (word, _) = evidence::l1(raw);
    match word {
        "运行中" => Tone::Success,
        "降级" | "需恢复" => Tone::Danger,
        "已停用" => Tone::Neutral,
        "等待批准" | "交接中" => Tone::Info,
        _ => Tone::Warn,
    }
}

fn encode(value: &str) -> String {
    js_sys::encode_uri_component(value)
        .as_string()
        .unwrap_or_default()
}

fn is_stale(captured_at: &str) -> bool {
    fmt::parse_rfc3339_ms(captured_at).is_some_and(|at| api::now_ms() - at > 60_000)
}

fn gap_page(
    view: &'static crate::view_meta::ViewMeta,
    children: impl IntoView + 'static,
) -> impl IntoView {
    let note = view.gap_note.to_string();
    view! {
        <ViewPage view=view state="gap" evidence="illustrative".to_string() note=note>
            {children.into_view()}
        </ViewPage>
    }
}

/// The planned loading / error / empty designs, shown below the fold.
#[component]
fn StateDesign() -> impl IntoView {
    let failure = ApiFailure {
        status: Some(503),
        kind: Some("design_preview".into()),
        stage: Some("view_load".into()),
        message: "接口不可达时的错误态设计：具名 kind/stage、下一步与重试。".into(),
        ..ApiFailure::default()
    };
    view! {
        <section data-block="state-design" class="gap-states">
            <h2>"状态设计" <EvidenceBadge evidence="illustrative"/></h2>
            <div class="gap-state-grid">
                <div class="gap-state-card" data-state-preview="loading">
                    <div class="gap-state-head">
                        <span class="meta">"加载态"</span>
                        <span class="meta">"骨架 + aria-busy"</span>
                    </div>
                    <Loading label="正在读取" rows=2/>
                </div>
                <div class="gap-state-card" data-state-preview="error">
                    <div class="gap-state-head">
                        <span class="meta">"错误态"</span>
                        <span class="meta">"kind / stage / 下一步 / 重试"</span>
                    </div>
                    <ErrorState failure=failure retry=None/>
                </div>
                <div class="gap-state-card" data-state-preview="empty">
                    <div class="gap-state-head">
                        <span class="meta">"空态"</span>
                        <span class="meta">"真实空 ≠ 未观察"</span>
                    </div>
                    <EmptyState title="没有可显示的条目"
                        detail=Some("服务端回答了空；与未观察（服务端未回答）分开呈现。".into())/>
                </div>
            </div>
        </section>
    }
}

fn unobserved() -> impl IntoView {
    view! { <span class="unobserved">"未观察"</span> }
}

fn value_or_unobserved(value: Option<String>) -> View {
    match value {
        Some(value) if !value.is_empty() => {
            view! { <span class="mono break">{value}</span> }.into_view()
        }
        _ => view! { <span class="unobserved">"未观察"</span> }.into_view(),
    }
}

// --- V-07 接口、区域、桥与 WiFi ----------------------------------------------

#[derive(Clone)]
struct InterfaceData {
    inventory: Interfaces,
    configs: Vec<ConfigView>,
}

#[derive(Clone)]
struct WriteState {
    interface: String,
    action: Action,
    plan: Option<Plan>,
    conflict: Option<write_policy::ConflictView>,
    acknowledged: bool,
    busy: bool,
    message: Option<String>,
}

#[derive(Clone)]
enum WriteEvent {
    Plan,
    Apply,
    Acknowledge,
    Dismiss,
}

fn write_action_view(action: Action, interface: &Interface, _data: &InterfaceData) -> View {
    let label = action.label();
    let icon = match action {
        Action::AdminUp => "play",
        Action::AdminDown => "stop",
        Action::Ipv4Add => "plus",
        Action::Ipv4Replace => "refresh",
    };
    view! {
        <button type="button" class="button secondary" data-write-action=action.wire()
            aria-label=format!("{label}：{}", interface.name) title=label>
            {crate::icons::icon(icon, 14)}
            <span>{label}</span>
        </button>
    }
    .into_view()
}

fn config_state_word(view: &ConfigView) -> String {
    if let Some(state) = &view.applied {
        return state.admin_state.clone().unwrap_or_else(|| "未观察".into());
    }
    match &view.applied_unavailable_reason {
        Some(reason) => format!("未观察（{reason}）"),
        None => "未观察".into(),
    }
}

pub fn interfaces_view(_route: Route) -> impl IntoView {
    let view = view_meta::view("V-07").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<InterfaceData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let write = RwSignal::new(None::<WriteState>);
    let selected = RwSignal::new(None::<String>);
    let drawer = RwSignal::new(false);
    let drawer_id = RwSignal::new(String::new());
    let drawer_config = RwSignal::new(None::<Result<ConfigView, ApiFailure>>);
    let form_address = RwSignal::new(String::new());
    let form_gateway = RwSignal::new(String::new());
    let form_error = RwSignal::new(None::<String>);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let result = async {
                let inventory = api::get::<Interfaces>("/api/v1/network/interfaces").await?;
                let mut configs = Vec::new();
                for interface in &inventory.interfaces {
                    if let Ok(config) = api::get::<ConfigView>(&format!(
                        "/api/v1/network/interfaces/{}/config",
                        encode(&interface.id)
                    ))
                    .await
                    {
                        configs.push(config);
                    }
                }
                Ok(InterfaceData { inventory, configs })
            }
            .await;
            data.set(Some(result));
        });
    });

    // Open the configuration drawer for one interface.
    let open_config = Callback::new(move |id: String| {
        drawer_id.set(id.clone());
        drawer.set(true);
        drawer_config.set(None);
        spawn_local(async move {
            let path = format!("/api/v1/network/interfaces/{}/config", encode(&id));
            drawer_config.set(Some(api::get::<ConfigView>(&path).await));
        });
    });

    // One state machine drives plan → apply → resolve. It is a plain closure
    // invoked directly by the buttons (not a signal effect): the write actions
    // must run in the same turn as the click and must never be dropped by a
    // self-clearing signal.
    let run: std::rc::Rc<dyn Fn(WriteEvent)> = std::rc::Rc::new(move |current| {
        let Some(state) = write.get_untracked() else {
            return;
        };
        match current {
            WriteEvent::Dismiss => write.set(None),
            WriteEvent::Acknowledge => {
                write.update(|state| {
                    if let Some(state) = state {
                        state.acknowledged = true;
                    }
                });
            }
            WriteEvent::Plan => {
                let interface_id = state.interface.clone();
                let action = state.action;
                let address = form_address.get_untracked();
                let gateway = form_gateway.get_untracked();
                let config = data
                    .get_untracked()
                    .and_then(|result| result.ok())
                    .and_then(|data| {
                        data.configs
                            .into_iter()
                            .find(|config| config.interface_id == interface_id)
                    });
                let Some(config) = config else {
                    write.update(|state| {
                        if let Some(state) = state {
                            state.message = Some("接口配置未观察，无法生成计划。".into());
                        }
                    });
                    return;
                };
                let revision = config.config_revision.clone().unwrap_or_default();
                let change = match build_change(action, &address, &gateway) {
                    Ok(change) => change,
                    Err(message) => {
                        write.update(|state| {
                            if let Some(state) = state {
                                state.message = Some(message);
                            }
                        });
                        return;
                    }
                };
                form_error.set(None);
                write.update(|state| {
                    if let Some(state) = state {
                        state.busy = true;
                        state.message = Some("正在生成计划…".into());
                        state.conflict = None;
                    }
                });
                spawn_local(async move {
                    let body = serde_json::json!({
                        "interface_id": interface_id,
                        "expected_revision": revision,
                        "change": change,
                    });
                    let path = format!("/api/v1/network/interfaces/{}/plan", encode(&interface_id));
                    let result: Result<Plan, ApiFailure> = api::post(&path, &body).await;
                    write.update(|state| {
                        if let Some(state) = state {
                            state.busy = false;
                            match result {
                                Ok(plan) => {
                                    state.plan = Some(plan);
                                    state.message = Some("计划已生成：确认后应用。".into());
                                }
                                Err(failure) => {
                                    if failure.kind.as_deref() == Some("revision_conflict") {
                                        state.conflict = Some(conflict_of(&failure, &revision));
                                        state.message = Some(
                                            "配置版本已变化：显示两侧 revision，不强制覆盖。"
                                                .into(),
                                        );
                                    } else {
                                        state.message = Some(failure.summary());
                                    }
                                }
                            }
                        }
                    });
                });
            }
            WriteEvent::Apply => {
                let Some(plan) = state.plan.clone() else {
                    return;
                };
                let blockers = write_policy::plan_blockers(&plan, state.action);
                if !blockers.is_empty() {
                    write.update(|state| {
                        if let Some(state) = state {
                            state.message = Some(format!("计划不可执行：{}", blockers.join("；")));
                        }
                    });
                    return;
                }
                let interface_id = state.interface.clone();
                let acknowledged = state.acknowledged;
                let needs_confirm = write_policy::needs_confirmation(&plan, state.action);
                if needs_confirm && !acknowledged {
                    write.update(|state| {
                        if let Some(state) = state {
                            state.message =
                                Some("该操作可能中断管理连接：勾选确认后再应用。".into());
                        }
                    });
                    return;
                }
                let confirm_irreversible = write_policy::confirm_irreversible(&plan, acknowledged);
                let plan_id = plan.plan_id.clone().unwrap_or_default();
                let expected_revision = plan.expected_revision.clone();
                let key = match unresolved_key() {
                    Some(key) => key,
                    None => new_key(),
                };
                let _ = store_unresolved(&key);
                // A plan past its suggested window is still applicable: the
                // gateway re-observes before writing. Tell the operator that the
                // apply will refresh instead of silently submitting a stale plan.
                let stale_notice = write_policy::stale_plan_notice(&plan, api::now_ms());
                write.update(|state| {
                    if let Some(state) = state {
                        state.busy = true;
                        state.message = Some(match stale_notice {
                            Some(notice) => format!("正在应用（{notice}）…"),
                            None => "正在应用…".into(),
                        });
                    }
                });
                spawn_local(async move {
                    let body = serde_json::json!({
                        "plan_id": plan_id,
                        "expected_revision": expected_revision,
                        "idempotency_key": key,
                        "confirm_irreversible": confirm_irreversible,
                    });
                    let path =
                        format!("/api/v1/network/interfaces/{}/apply", encode(&interface_id));
                    let result = api::post_value(&path, &body).await;
                    match result {
                        Ok(value) => {
                            let phase = value
                                .get("phase")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("");
                            match phase {
                                "applied" => {
                                    let _ = clear_unresolved();
                                    reload.update(|value| *value += 1);
                                    write.update(|state| {
                                        if let Some(state) = state {
                                            state.busy = false;
                                            state.plan = None;
                                            state.message = Some("已应用并读回一致。".into());
                                        }
                                    });
                                }
                                "unknown" | "needs_recovery" => {
                                    write.update(|state| {
                                        if let Some(state) = state {
                                            state.busy = false;
                                            state.message =
                                                Some("结果未知：按 key 重查，不重新提交。".into());
                                        }
                                    });
                                    requery_key(&interface_id, key.clone(), write).await;
                                }
                                other => {
                                    write.update(|state| {
                                        if let Some(state) = state {
                                            state.busy = false;
                                            state.message =
                                                Some(format!("应用结果：{}", phase_word(other)));
                                        }
                                    });
                                }
                            }
                        }
                        Err(failure) => {
                            let message = failure.summary();
                            write.update(|state| {
                                if let Some(state) = state {
                                    state.busy = false;
                                    state.message = Some(message.clone());
                                }
                            });
                            if failure.network || matches!(failure.status, Some(500 | 502 | 504)) {
                                requery_key(&interface_id, key.clone(), write).await;
                            }
                        }
                    }
                });
            }
        }
    });

    let run_store: StoredValue<std::rc::Rc<dyn Fn(WriteEvent)>> = StoredValue::new(run);

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取接口清单" rows=4/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(data)) => {
            let captured = data.inventory.captured_at.clone();
            let stale = is_stale(&captured);
            let state = if data.inventory.interfaces.is_empty() {
                "empty"
            } else {
                "ready"
            };
            let page = view! {
                <ViewPage view=view state=state evidence="observed".to_string()
                    freshness=(captured.clone(), stale) note=view.gap_note.to_string()>
                    {interfaces_ready(view, app, data, write, run_store, selected, drawer, drawer_id,
                        drawer_config, open_config, form_address, form_gateway, form_error, reload)}
                </ViewPage>
            };
            page.into_view()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn interfaces_ready(
    _view: &'static crate::view_meta::ViewMeta,
    app: App,
    data: InterfaceData,
    write: RwSignal<Option<WriteState>>,
    run: StoredValue<std::rc::Rc<dyn Fn(WriteEvent)>>,
    selected: RwSignal<Option<String>>,
    drawer: RwSignal<bool>,
    drawer_id: RwSignal<String>,
    drawer_config: RwSignal<Option<Result<ConfigView, ApiFailure>>>,
    open_config: Callback<String>,
    form_address: RwSignal<String>,
    form_gateway: RwSignal<String>,
    form_error: RwSignal<Option<String>>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let inventory = data.inventory.clone();
    let interfaces = inventory.interfaces.clone();
    let configs = std::rc::Rc::new(data.configs.clone());
    let configs_for_write = configs.clone();
    let config_for = move |id: &str| -> Option<ConfigView> {
        configs
            .iter()
            .find(|config| config.interface_id == id)
            .cloned()
    };
    let writable_count = interfaces
        .iter()
        .filter(|interface| {
            config_for(&interface.id)
                .and_then(|config| config.writable)
                .is_some_and(|writable| {
                    writable.admin_state || writable.ipv4_add || writable.ipv4_replace
                })
        })
        .count();
    let up_count = interfaces
        .iter()
        .filter(|interface| {
            interface.link_state == "运行中" || interface.state.as_deref() == Some("up")
        })
        .count();
    let bridge_count = interfaces
        .iter()
        .filter(|interface| interface.bridge_members.is_some())
        .count();

    // Topology: interfaces as nodes; master/bridge membership and iflink peers as
    // edges. Only observed relations are drawn.
    let mut nodes: Vec<TopoNode> = Vec::new();
    let mut edges: Vec<TopoEdge> = Vec::new();
    for interface in &interfaces {
        let layer = match interface.kind.as_str() {
            "bridge" | "bond" => 0,
            "ethernet" | "tunnel" | "wireless" => 1,
            "veth" | "loopback" | "dummy" => 2,
            _ => 1,
        };
        nodes.push(TopoNode {
            id: interface.id.clone(),
            label: interface.name.clone(),
            layer,
            kind: interface.kind.clone(),
            state: Some(interface.link_state.clone()),
        });
    }
    for interface in &interfaces {
        if let Some(members) = interface.members() {
            for member in members {
                edges.push(TopoEdge {
                    from: interface.id.clone(),
                    to: format!("if-{member}"),
                    label: Some("桥成员".into()),
                });
            }
        }
        if let Some(master) = &interface.master {
            edges.push(TopoEdge {
                from: format!("if-{master}"),
                to: interface.id.clone(),
                label: Some("主设备".into()),
            });
        }
    }
    // Drop edges to nodes that do not exist in the inventory.
    edges.retain(|edge| {
        nodes.iter().any(|node| node.id == edge.from) && nodes.iter().any(|node| node.id == edge.to)
    });

    let interfaces_addr = interfaces.clone();
    let interfaces_write = interfaces.clone();

    view! {
        <div class="net-view">
            <div class="net-first-screen">
                <section data-block="links" data-q="links" class="net-links panel">
                    <div class="panel-head">
                        <h2>"接口"</h2>
                        <span class="badge-count">{interfaces.len()}</span>
                        <span class="grow"></span>
                        <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| reload.update(|value| *value += 1)))>
                            {crate::icons::icon("refresh", 14)}"刷新"
                        </Button>
                    </div>
                    <div class="net-links-strip">
                        <span class="stat-inline"><span class="stat-value">{up_count}</span><span class="stat-label">"已启用"</span></span>
                        <span class="stat-inline"><span class="stat-value">{interfaces.len() - up_count}</span><span class="stat-label">"已停用"</span></span>
                        <span class="stat-inline"><span class="stat-value">{bridge_count}</span><span class="stat-label">"桥"</span></span>
                        <span class="stat-inline"><span class="stat-value">{writable_count}</span><span class="stat-label">"可写"</span></span>
                    </div>
                    <div class="net-links-grid">
                        {interfaces.iter().map(|interface| {
                            let id = interface.id.clone();
                            let name = interface.name.clone();
                            let kind = interface.kind.clone();
                            let l1 = state_word(&interface.link_state);
                            let tone = state_tone(&interface.link_state);
                            let id_check = id.clone();
                            view! {
                                <button type="button" class="net-link" data-interface=id.clone()
                                    aria-pressed=move || if selected.get().as_deref() == Some(id_check.as_str()) { "true" } else { "false" }
                                    on:click=move |_| selected.set(Some(id.clone()))>
                                    <span class="net-link-name mono">{name}</span>
                                    <Chip tone=tone>{l1}</Chip>
                                    <span class="meta">{kind}</span>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                    {(!interfaces.is_empty()).then(|| view! {
                        <TopologyGraph title="接口关系" nodes=nodes.clone() edges=edges.clone()
                            evidence=Some("observed".into())
                            aria_label=Some("接口与桥/主设备/对端关系拓扑".into())
                            selected=Some(selected) height=120/>
                    })}
                </section>

                <section data-block="addressing" data-q="addressing" class="net-addressing panel">
                    <div class="panel-head">
                        <h2>"寻址"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {move || match selected.get().and_then(|id| interfaces_addr.iter().find(|interface| interface.id == id).cloned()) {
                        None => view! { <span class="empty-inline">"选择一个接口查看地址"</span> }.into_view(),
                        Some(interface) => {
                            let addresses = interface.addresses.clone().unwrap_or_default();
                            let name = interface.name.clone();
                            view! {
                                <div class="stack tight">
                                    <div class="net-addr-head">
                                        <strong class="mono">{name}</strong>
                                        <span class="meta">"MTU " {interface.mtu}</span>
                                        <span class="meta">"MAC " {interface.mac.clone().unwrap_or_else(|| "未观察".into())}</span>
                                    </div>
                                    {if addresses.is_empty() {
                                        view! { <span class="empty-inline">"没有地址"</span> }.into_view()
                                    } else {
                                        view! {
                                            <ul class="net-addrs">
                                                {addresses.into_iter().map(|address| view! {
                                                    <li>
                                                        <span class="mono">{format!("{}/{}", address.address, address.prefixlen)}</span>
                                                        <span class="meta">{address.family.clone()}</span>
                                                        {address.scope.clone().map(|scope| view! { <span class="meta">{scope}</span> })}
                                                    </li>
                                                }).collect_view()}
                                            </ul>
                                        }.into_view()
                                    }}
                                </div>
                            }.into_view()
                        }
                    }}
                </section>

                <section data-block="membership" data-q="membership" class="net-membership panel">
                    <div class="panel-head">
                        <h2>"成员与命名空间"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="net-members">
                        {interfaces.iter().filter(|interface| {
                            interface.bridge_members.is_some() || interface.master.is_some() || interface.iflink.is_some()
                        }).map(|interface| {
                            let name = interface.name.clone();
                            let members = interface.members().map(|members| members.to_vec());
                            let master = interface.master.clone();
                            let peer = interface.peer(&interfaces).map(|peer| peer.name.clone());
                            view! {
                                <div class="net-member">
                                    <span class="mono">{name}</span>
                                    <span class="net-member-facts">
                                        {members.map(|members| view! {
                                            <span class="meta">"成员 " <span class="mono">{if members.is_empty() { "（空）".into() } else { members.join(", ") }}</span></span>
                                        })}
                                        {master.map(|master| view! { <span class="meta">"主设备 " <span class="mono">{master}</span></span> })}
                                        {peer.map(|peer| view! { <span class="meta">"对端 " <span class="mono">{peer}</span></span> })}
                                    </span>
                                </div>
                            }
                        }).collect_view()}
                        {interfaces.iter().all(|interface| interface.bridge_members.is_none() && interface.master.is_none() && interface.iflink.is_none())
                            .then(|| view! { <span class="empty-inline">"没有桥/主设备/对端关系"</span> })}
                    </div>
                    <div class="net-netns">
                        <span class="meta">"netns"</span>
                        {match inventory.interfaces.iter().find_map(|interface| interface.netns.clone()) {
                            Some(ns) => view! { <span class="mono">{ns}</span> }.into_view(),
                            None => unobserved().into_view(),
                        }}
                    </div>
                </section>

                <section data-block="writable" data-q="writable" class="net-writable panel">
                    <div class="panel-head">
                        <h2>"写入口"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {move || match selected.get().and_then(|id| interfaces_write.iter().find(|interface| interface.id == id).cloned()) {
                        None => view! { <span class="empty-inline">"选择接口后可写"</span> }.into_view(),
                        Some(interface) => {
                            let id = interface.id.clone();
                            let config = configs_for_write.iter().find(|config| config.interface_id == id).cloned();
                            let writable = config.as_ref().and_then(|config| config.writable.clone());
                            let allowed = write_policy::write_entry_allowed(app.viewport.get());
                            let reason = write_policy::readonly_reason(app.viewport.get());
                            let can_admin = allowed && writable.as_ref().is_some_and(|writable| writable.admin_state);
                            let can_ipv4 = allowed && writable.as_ref().is_some_and(|writable| writable.ipv4_add);
                            let can_replace = allowed && writable.as_ref().is_some_and(|writable| writable.ipv4_replace);
                            let unsupported = writable.as_ref().map(|writable| writable.unsupported_reason.clone()).unwrap_or_default();
                            let name = interface.name.clone();
                            let target_id = id.clone();
                            let open_target = id.clone();
                            let start = Callback::new(move |action: Action| {
                                let interface = target_id.clone();
                                write.set(Some(WriteState {
                                    interface,
                                    action,
                                    plan: None,
                                    conflict: None,
                                    acknowledged: false,
                                    busy: false,
                                    message: None,
                                }));
                                form_error.set(None);
                                let run = run.get_value();
                                run(WriteEvent::Plan);
                            });
                            view! {
                                <div class="stack tight">
                                    <div class="row wrap">
                                        <button type="button" class="button secondary" data-write-action="admin_up"
                                            disabled=!can_admin on:click=move |_| start.call(Action::AdminUp)>
                                            {crate::icons::icon("play", 14)}"启用接口"
                                        </button>
                                        <button type="button" class="button secondary" data-write-action="admin_down"
                                            disabled=!can_admin on:click=move |_| start.call(Action::AdminDown)>
                                            {crate::icons::icon("stop", 14)}"停用接口"
                                        </button>
                                        <button type="button" class="button secondary" data-write-action="ipv4_add"
                                            disabled=!can_ipv4 on:click=move |_| start.call(Action::Ipv4Add)>
                                            {crate::icons::icon("plus", 14)}"添加 IPv4"
                                        </button>
                                        <button type="button" class="button secondary" data-write-action="ipv4_replace"
                                            disabled=!can_replace on:click=move |_| start.call(Action::Ipv4Replace)>
                                            {crate::icons::icon("refresh", 14)}"替换 IPv4"
                                        </button>
                                        <button type="button" class="button ghost" data-open-config
                                            aria-label=format!("打开 {name} 的配置") on:click=move |_| {
                                                let target = open_target.clone();
                                                open_config.call(target);
                                            }>
                                            {crate::icons::icon("settings", 14)}"配置"
                                        </button>
                                    </div>
                                    {(!allowed).then(|| view! {
                                        <span class="meta" data-readonly-reason=reason.unwrap_or("")>{reason.unwrap_or("")}</span>
                                    })}
                                    {(!unsupported.is_empty()).then(|| view! {
                                        <span class="meta">"不可写原因 " <span class="mono">{unsupported}</span></span>
                                    })}
                                    <div class="meta">
                                        {match config.as_ref().and_then(|config| config.applied_unavailable_reason.clone()) {
                                            Some(reason) => format!("applied 未观察：{reason}"),
                                            None => format!("applied：{}", config.as_ref().map(config_state_word).unwrap_or_else(|| "未观察".into())),
                                        }}
                                    </div>
                                </div>
                            }.into_view()
                        }
                    }}
                    {write_plan_panel(write, run, form_address, form_gateway, form_error, reload, app)}
                </section>

                <section data-block="gaps" data-q="gaps" class="net-gaps panel">
                    <div class="panel-head">
                        <h2>"缺口"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <ul class="net-gap-list">
                        {[
                            ("区域（zone）", "无 API"),
                            ("VLAN / overlay", "无 API"),
                            ("WiFi", "无 API"),
                        ].iter().map(|(name, why)| view! {
                            <li><span>{*name}</span><span class="unobserved">{*why}</span></li>
                        }).collect_view()}
                    </ul>
                </section>
            </div>

            {drawer_view(drawer, drawer_id, drawer_config)}
        </div>
    }
}

fn conflict_of(failure: &ApiFailure, expected: &str) -> write_policy::ConflictView {
    let details = failure.details.as_ref();
    write_policy::ConflictView {
        expected: details
            .and_then(|details| details.get("expected_revision"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .or_else(|| (!expected.is_empty()).then(|| expected.to_string())),
        current: details
            .and_then(|details| details.get("current_revision"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
    }
}

fn build_change(action: Action, address: &str, gateway: &str) -> Result<ChangeRequest, String> {
    match action {
        Action::AdminUp | Action::AdminDown => Ok(ChangeRequest {
            action: action.wire().into(),
            admin_up: Some(action == Action::AdminUp),
            ipv4: None,
            replace_target: None,
        }),
        Action::Ipv4Add => {
            let parsed = parse_ipv4(address)?;
            Ok(ChangeRequest {
                action: action.wire().into(),
                admin_up: None,
                ipv4: Some(parsed),
                replace_target: None,
            })
        }
        Action::Ipv4Replace => {
            let parsed = parse_ipv4(address)?;
            let target = parse_ipv4(gateway)?;
            Ok(ChangeRequest {
                action: action.wire().into(),
                admin_up: None,
                ipv4: Some(parsed),
                replace_target: Some(target),
            })
        }
    }
}

fn parse_ipv4(value: &str) -> Result<Ipv4Address, String> {
    let value = value.trim();
    let (address, prefix) = value
        .split_once('/')
        .ok_or_else(|| "地址需为 地址/前缀，例如 192.0.2.2/24。".to_string())?;
    let prefix: u32 = prefix
        .parse()
        .map_err(|_| "前缀长度必须是 0–32 的数字。".to_string())?;
    if prefix > 32 || address.parse::<std::net::Ipv4Addr>().is_err() {
        return Err("地址必须是 IPv4，前缀 0–32。".into());
    }
    Ok(Ipv4Address {
        address: address.to_string(),
        prefixlen: prefix,
    })
}

fn phase_word(phase: &str) -> &'static str {
    match phase {
        "applied" | "succeeded" | "completed" => "运行中",
        "needs_recovery" => "需恢复",
        "unknown" => "未知",
        "failed" => "降级",
        "planned" | "pending" | "queued" => "等待批准",
        "executing" | "applying" | "in_progress" => "交接中",
        _ => "已停用",
    }
}

fn unresolved_key() -> Option<String> {
    session_storage()
        .and_then(|storage| storage.get_item("loimi.unresolved_key").ok())
        .flatten()
}

fn store_unresolved(key: &str) -> bool {
    session_storage()
        .and_then(|storage| storage.set_item("loimi.unresolved_key", key).ok())
        .is_some()
}

fn clear_unresolved() -> bool {
    session_storage()
        .and_then(|storage| storage.remove_item("loimi.unresolved_key").ok())
        .is_some()
}

fn session_storage() -> Option<web_sys::Storage> {
    let window = crate::state::window();
    let value = js_sys::Reflect::get(&window, &JsValue::from_str("sessionStorage")).ok()?;
    value.dyn_into::<web_sys::Storage>().ok()
}

fn new_key() -> String {
    let random = js_sys::Math::random();
    let now = api::now_ms();
    format!("webui-{now:x}-{:x}", (random * 1_000_000.0) as u64)
}

async fn requery_key(interface: &str, key: String, write: RwSignal<Option<WriteState>>) {
    let path = format!("/api/v1/operations?idempotency_key={}", encode(&key));
    match api::get_value(&path).await {
        Ok(value) => {
            let phase = value
                .get("phase")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let operation = value
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("未观察")
                .to_string();
            match phase {
                "applied" => {
                    let _ = clear_unresolved();
                }
                "needs_recovery" | "unknown" | "failed" => {}
                _ => {}
            }
            write.update(|state| {
                if let Some(state) = state {
                    state.busy = false;
                    state.message =
                        Some(format!("按 key 重查：{operation} · {}", phase_word(phase)));
                }
            });
            let _ = interface;
        }
        Err(failure) => {
            write.update(|state| {
                if let Some(state) = state {
                    state.busy = false;
                    state.message = Some(format!("按 key 重查失败：{}", failure.summary()));
                }
            });
        }
    }
}

fn write_plan_panel(
    write: RwSignal<Option<WriteState>>,
    run: StoredValue<std::rc::Rc<dyn Fn(WriteEvent)>>,
    form_address: RwSignal<String>,
    form_gateway: RwSignal<String>,
    form_error: RwSignal<Option<String>>,
    reload: RwSignal<u32>,
    app: App,
) -> impl IntoView {
    move || {
        let Some(state) = write.get() else {
            return ().into_view();
        };
        let action = state.action;
        let needs_modal = action.needs_modal_confirm();
        let show_form = matches!(action, Action::Ipv4Add | Action::Ipv4Replace);
        let plan = state.plan.clone();
        let blockers = plan
            .as_ref()
            .map(|plan| write_policy::plan_blockers(plan, action))
            .unwrap_or_default();
        let stale_notice = plan
            .as_ref()
            .and_then(|plan| write_policy::stale_plan_notice(plan, api::now_ms()));
        let needs_confirm = plan
            .as_ref()
            .is_some_and(|plan| write_policy::needs_confirmation(plan, action))
            || needs_modal;
        let can_apply = plan.is_some()
            && blockers.is_empty()
            && (!needs_confirm || state.acknowledged)
            && !state.busy;
        let action_label = action.label();
        view! {
            <div class="net-write panel" data-plan-panel>
                <div class="panel-head">
                    <h3>"写入计划"</h3>
                    <Chip tone=Tone::Info>{action_label}</Chip>
                    <span class="grow"></span>
                    <button type="button" class="button ghost" on:click=move |_| { run.get_value()(WriteEvent::Dismiss); }>"关闭"</button>
                </div>
                {show_form.then(|| view! {
                    <div class="net-write-form">
                        <div class="field">
                            <label for="net-address">"IPv4 地址 / 前缀"</label>
                            <input id="net-address" type="text" placeholder="192.0.2.2/24"
                                prop:value=form_address
                                on:input=move |event| form_address.set(event_target_value(&event))/>
                        </div>
                        {matches!(action, Action::Ipv4Replace).then(|| view! {
                            <div class="field">
                                <label for="net-target">"被替换的地址 / 前缀"</label>
                                <input id="net-target" type="text" placeholder="192.0.2.2/24"
                                    prop:value=form_gateway
                                    on:input=move |event| form_gateway.set(event_target_value(&event))/>
                            </div>
                        })}
                        {move || form_error.get().map(|message| view! {
                            <span class="field-error" role="alert">{message}</span>
                        })}
                    </div>
                })}
                {move || state.message.clone().map(|message| view! {
                    <div class="callout" data-tone="info"><span class="break">{message}</span></div>
                })}
                {match &state.conflict {
                    Some(conflict) => view! {
                        <div class="callout" data-tone="danger" data-conflict>
                            <div class="stack tight">
                                <strong>"版本冲突"</strong>
                                <span class="meta">"期望 revision " <span class="mono">{conflict.expected.clone().unwrap_or_else(|| "未观察".into())}</span></span>
                                <span class="meta">"当前 revision " <span class="mono">{conflict.current.clone().unwrap_or_else(|| "未观察".into())}</span></span>
                            </div>
                        </div>
                    }.into_view(),
                    None => ().into_view(),
                }}
                {plan.as_ref().map(|plan| view! {
                    <div class="net-plan">
                        <div class="net-plan-head">
                            <span class="meta">"plan_id"</span>
                            <span class="mono">{plan.plan_id.clone().unwrap_or_else(|| "未观察".into())}</span>
                            <span class="meta">"expected_revision"</span>
                            <span class="mono">{plan.expected_revision.clone().unwrap_or_else(|| "未观察".into())}</span>
                        </div>
                        <div class="step-chain">
                            {plan.steps.as_ref().map(|steps| steps.iter().enumerate().map(|(index, step)| view! {
                                <span class="step-node" data-state="unknown" data-index=index>
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{step.title.clone()}</span>
                                    {step.irreversible.then(|| view! { <span class="meta">"不可逆"</span> })}
                                </span>
                            }).collect_view()).unwrap_or_else(|| view! { <span class="unobserved">"未声明步骤"</span> }.into_view())}
                        </div>
                        <div class="net-plan-grid">
                            <KeyValue rows=vec![
                                ("影响范围", plan.impact.as_ref().map(|impact| impact.scope.clone()).unwrap_or_default()),
                                ("管理连通风险", plan.impact.as_ref().map(|impact| impact.management_loss_risk.clone()).unwrap_or_default()),
                                ("自锁", plan.self_lock.as_ref().map(|lock| if lock.blocked { format!("已拒绝：{}", lock.reason) } else { "通过".into() }).unwrap_or_default()),
                                ("有效期", plan.validity.as_ref().and_then(|validity| validity.expires_at.clone()).unwrap_or_default()),
                            ]/>
                            <div class="stack tight">
                                {plan.irreversible_points.as_ref().map(|points| {
                                    if points.is_empty() {
                                        view! { <span class="meta">"不可逆点：无"</span> }.into_view()
                                    } else {
                                        view! {
                                            <span class="meta">"不可逆点"</span>
                                            <ul class="net-irreversible">
                                                {points.iter().map(|point| view! {
                                                    <li><span class="mono">{point.step_id.clone()}</span> <span>{point.description.clone()}</span></li>
                                                }).collect_view()}
                                            </ul>
                                        }.into_view()
                                    }
                                }).unwrap_or_else(|| view! { <span class="unobserved">"未声明不可逆点"</span> }.into_view())}
                                {(!blockers.is_empty()).then(|| view! {
                                    <ul class="net-blockers">
                                        {blockers.iter().map(|blocker| view! { <li class="meta">{*blocker}</li> }).collect_view()}
                                    </ul>
                                })}
                                {stale_notice.map(|notice| view! {
                                    <div class="callout" data-tone="warn" data-plan-stale>
                                        <span class="break">{notice}</span>
                                    </div>
                                })}
                                {plan.warnings.as_ref().map(|warnings| warnings.iter().map(|warning| view! {
                                    <span class="meta">{warning.clone()}</span>
                                }).collect_view())}
                            </div>
                        </div>
                        {needs_confirm.then(|| view! {
                            <label class="check-row">
                                <input type="checkbox" data-confirm-irreversible
                                    prop:checked=state.acknowledged
                                    on:change=move |input_event| {
                                        if event_target_checked(&input_event) {
                                            run.get_value()(WriteEvent::Acknowledge);
                                        }
                                    }/>
                                <span>"我确认已核对影响与不可逆点"</span>
                            </label>
                        })}
                        <div class="row wrap">
                            <button type="button" class="button primary" data-apply
                                disabled=!can_apply on:click=move |_| { run.get_value()(WriteEvent::Apply); }>
                                "应用计划"
                            </button>
                            <button type="button" class="button ghost" on:click=move |_| { run.get_value()(WriteEvent::Dismiss); }>"取消"</button>
                        </div>
                    </div>
                })}
                {let _ = (app, reload);}
            </div>
        }.into_view()
    }
}

fn drawer_view(
    drawer: RwSignal<bool>,
    drawer_id: RwSignal<String>,
    drawer_config: RwSignal<Option<Result<ConfigView, ApiFailure>>>,
) -> impl IntoView {
    let close = Callback::new(move |_| drawer.set(false));
    view! {
        <Drawer open=drawer title="接口配置" subtitle=Some(drawer_id.get())>
            {move || match drawer_config.get() {
                None => view! { <Loading label="正在读取接口配置" rows=3/> }.into_view(),
                Some(Err(failure)) => view! {
                    <ErrorState failure=failure retry=Some(Callback::new(move |_| drawer.set(false)))/>
                }.into_view(),
                Some(Ok(config)) => {
                    let addresses = config
                        .desired
                        .as_ref()
                        .map(|state| state.addresses.clone().unwrap_or_default())
                        .unwrap_or_default();
                    let actual = config
                        .actual
                        .as_ref()
                        .map(|state| state.addresses.clone().unwrap_or_default())
                        .unwrap_or_default();
                    view! {
                        <div class="stack">
                            <KeyValue rows=vec![
                                ("接口", config.name.clone()),
                                ("config_revision", config.config_revision.clone().unwrap_or_default()),
                                ("revision_scope", config.revision_scope.clone().unwrap_or_default()),
                                ("desired", config.desired.as_ref().map(|state| state.admin_state.clone().unwrap_or_default()).unwrap_or_default()),
                                ("effective", config.effective.as_ref().map(|state| state.admin_state.clone().unwrap_or_default()).unwrap_or_default()),
                                ("applied", config.applied.as_ref().map(|state| state.admin_state.clone().unwrap_or_default()).unwrap_or_default()),
                                ("applied 不可用原因", config.applied_unavailable_reason.clone().unwrap_or_default()),
                                ("actual", config.actual.as_ref().map(|state| state.admin_state.clone().unwrap_or_default()).unwrap_or_default()),
                            ]/>
                            <div class="net-drawer-addr">
                                <span class="meta">"desired 地址"</span>
                                {if addresses.is_empty() {
                                    view! { <span class="empty-inline">"无"</span> }.into_view()
                                } else {
                                    view! {
                                        <ul>{addresses.into_iter().map(|address| view! {
                                            <li><span class="mono">{address.canonical()}</span>
                                                <span class="meta">{address.origin.clone().unwrap_or_default()}</span></li>
                                        }).collect_view()}</ul>
                                    }.into_view()
                                }}
                                <span class="meta">"actual 地址"</span>
                                {if actual.is_empty() {
                                    view! { <span class="empty-inline">"无"</span> }.into_view()
                                } else {
                                    view! {
                                        <ul>{actual.into_iter().map(|address| view! {
                                            <li><span class="mono">{address.canonical()}</span></li>
                                        }).collect_view()}</ul>
                                    }.into_view()
                                }}
                            </div>
                            <button type="button" class="button secondary" on:click=move |_| close.call(())>"关闭"</button>
                        </div>
                    }.into_view()
                }
            }}
        </Drawer>
    }
}

// --- V-08 上联与寻址 ---------------------------------------------------------

#[derive(Clone, Deserialize)]
struct TcxEntry {
    program_id: u64,
    link_id: u64,
    name: String,
    owned: bool,
}

#[derive(Clone, Deserialize)]
struct TcxChain {
    interface: String,
    direction: String,
    revision: String,
    entries: Vec<TcxEntry>,
}

#[derive(Clone, Deserialize)]
struct TcxOrderStatus {
    schema_version: u32,
    chains: Vec<TcxChain>,
}

impl crate::models::Contract for TcxOrderStatus {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone, Deserialize)]
struct WanOrder {
    schema_version: u32,
    tcx_order: String,
}

impl crate::models::Contract for WanOrder {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }
}

#[derive(Clone)]
struct WanData {
    status: serde_json::Value,
    config: serde_json::Value,
    tcx: Result<TcxOrderStatus, ApiFailure>,
    order: Result<WanOrder, ApiFailure>,
}

/// Every editable field of V-08. Signals are Copy, so the whole form is Copy and
/// can be captured by the callbacks without cloning.
#[derive(Clone, Copy)]
struct WanForm {
    busy: RwSignal<bool>,
    note: RwSignal<String>,
    note_tone: RwSignal<Tone>,
    multi: RwSignal<bool>,
    mode: RwSignal<String>,
    interface: RwSignal<String>,
    address: RwSignal<String>,
    gateway: RwSignal<String>,
    /// Managed PPPoE credentials. `password` is write-only: it starts blank on
    /// every load and is never populated from a readback.
    device: RwSignal<String>,
    username: RwSignal<String>,
    password: RwSignal<String>,
    ipv6: RwSignal<bool>,
    /// Multi-uplink draft rows. Numeric fields stay strings while editing so a
    /// half-typed value can be validated (and named) instead of silently coerced.
    rows: RwSignal<Vec<serde_json::Value>>,
    /// Bumped only when the row structure changes (load/add/remove/rollback),
    /// so typing in one field does not re-render the whole editor.
    rows_version: RwSignal<u32>,
    previous: RwSignal<Option<serde_json::Value>>,
    tcx: RwSignal<Option<Result<TcxOrderStatus, ApiFailure>>>,
    order: RwSignal<Option<String>>,
    order_input: RwSignal<String>,
}

impl WanForm {
    fn new() -> WanForm {
        WanForm {
            busy: RwSignal::new(false),
            note: RwSignal::new(String::new()),
            note_tone: RwSignal::new(Tone::Info),
            multi: RwSignal::new(false),
            mode: RwSignal::new(String::new()),
            interface: RwSignal::new(String::new()),
            address: RwSignal::new(String::new()),
            gateway: RwSignal::new(String::new()),
            device: RwSignal::new(String::new()),
            username: RwSignal::new(String::new()),
            password: RwSignal::new(String::new()),
            ipv6: RwSignal::new(false),
            rows: RwSignal::new(Vec::new()),
            rows_version: RwSignal::new(0),
            previous: RwSignal::new(None),
            tcx: RwSignal::new(None),
            order: RwSignal::new(None),
            order_input: RwSignal::new(String::new()),
        }
    }

    fn fill_from(&self, value: &serde_json::Value) {
        self.mode.set(text_at(value, "mode"));
        self.interface.set(text_at(value, "interface"));
        self.address.set(text_at(value, "address"));
        self.gateway.set(text_at(value, "gateway"));
        self.device.set(text_at(value, "device"));
        self.username.set(text_at(value, "username"));
        // The API never returns a password. Every load (saved, running,
        // previous) therefore starts blank, which means "keep the saved one".
        self.password.set(String::new());
        self.ipv6.set(
            value
                .get("ipv6")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        );
    }

    fn load(&self, data: &WanData) {
        let saved = data
            .config
            .get("config")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        self.fill_from(&saved);
        let uplinks = data
            .config
            .get("uplinks")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.multi.set(!uplinks.is_empty());
        self.rows.set(uplinks.iter().map(draft_row).collect());
        self.rows_version.update(|value| *value += 1);
        self.tcx.set(Some(data.tcx.clone()));
        self.order.set(
            data.order
                .as_ref()
                .ok()
                .map(|order| order.tcx_order.clone()),
        );
        self.order_input.set(
            data.order
                .as_ref()
                .ok()
                .map(|order| order.tcx_order.clone())
                .unwrap_or_default(),
        );
        if self.note.get_untracked().is_empty() {
            self.note.set("已读取网关配置".into());
            self.note_tone.set(Tone::Success);
        }
    }
}

fn text_at(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn text_or_empty(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn list_text(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(serde_json::Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

fn number_text(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_u64)
        .map(|number| number.to_string())
        .unwrap_or_default()
}

/// A saved uplink as an editable draft (numeric/array fields become text).
fn draft_row(uplink: &serde_json::Value) -> serde_json::Value {
    let wan = uplink.get("wan").cloned().unwrap_or(serde_json::json!({}));
    let probe = uplink.get("probe");
    serde_json::json!({
        "id": text_at(uplink, "id"),
        "priority": number_text(uplink.get("priority")),
        "weight": number_text(uplink.get("weight")),
        "prefer_clients": list_text(uplink.get("prefer_clients")),
        "dns_upstreams": list_text(uplink.get("dns_upstreams")),
        "probe": {
            "tcp": text_or_empty(probe.and_then(|probe| probe.get("tcp"))),
            "failures": number_text(probe.and_then(|probe| probe.get("failures"))),
        },
        "wan": {
            "mode": text_at(&wan, "mode"),
            "interface": text_at(&wan, "interface"),
            "address": text_or_empty(wan.get("address")),
            "gateway": text_or_empty(wan.get("gateway")),
            "device": text_at(&wan, "device"),
            "username": text_at(&wan, "username"),
            // Never read a password back from the API; a draft always starts
            // blank and only holds what the operator just typed.
            "password": "",
            "ipv6": wan.get("ipv6").and_then(serde_json::Value::as_bool).unwrap_or(false),
        },
    })
}

fn draft_from_single(form: &WanForm) -> serde_json::Value {
    let password = if form.mode.get_untracked() == "pppoe" {
        form.password.get_untracked()
    } else {
        String::new()
    };
    serde_json::json!({
        "id": "primary",
        "priority": "10",
        "weight": "",
        "prefer_clients": "",
        "dns_upstreams": "",
        "probe": {"tcp": "", "failures": ""},
        "wan": {
            "mode": form.mode.get_untracked(),
            "interface": form.interface.get_untracked(),
            "address": form.address.get_untracked(),
            "gateway": form.gateway.get_untracked(),
            "device": form.device.get_untracked(),
            "username": form.username.get_untracked(),
            "password": password,
            "ipv6": form.ipv6.get_untracked(),
        },
    })
}

/// What the gateway can keep when a PPPoE password is left blank. Readback
/// never includes the secret itself, so only the saved identities are kept:
/// the single-line PPPoE `(device, username)` and each uplink's
/// `(id, device, username)`. This mirrors the backend inheritance rules:
/// same-line saves inherit by old mode, multi saves by uplink id, and
/// single ↔ multi switches by matching device and account.
#[derive(Clone, Default)]
struct SavedSecrets {
    single: Option<(String, String)>,
    links: Vec<(String, String, String)>,
}

impl SavedSecrets {
    fn from_saved(current_config: &serde_json::Value, saved_uplinks: &[serde_json::Value]) -> Self {
        let single = (text_at(current_config, "mode") == "pppoe").then(|| {
            (
                text_at(current_config, "device"),
                text_at(current_config, "username"),
            )
        });
        let links = saved_uplinks
            .iter()
            .filter_map(|uplink| {
                let wan = uplink.get("wan")?;
                (text_at(wan, "mode") == "pppoe").then(|| {
                    (
                        text_at(uplink, "id"),
                        text_at(wan, "device"),
                        text_at(wan, "username"),
                    )
                })
            })
            .collect();
        Self { single, links }
    }

    /// `Update::Single` keeps the saved secret whenever the saved line was
    /// PPPoE, regardless of the new device or account.
    fn keeps_single(&self) -> bool {
        self.single.is_some()
    }

    /// `Update::Multi` keeps the secret only for the same uplink id.
    fn keeps_link(&self, id: &str) -> bool {
        self.links.iter().any(|(link, _, _)| link == id)
    }

    /// Switching between single and multi matches a saved PPPoE line by its
    /// physical device and account.
    fn keeps_matching(&self, device: &str, username: &str) -> bool {
        self.single
            .as_ref()
            .is_some_and(|(saved_device, saved_username)| {
                saved_device == device && saved_username == username
            })
            || self.links.iter().any(|(_, saved_device, saved_username)| {
                saved_device == device && saved_username == username
            })
    }
}

fn valid_netdev_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 16
        && !matches!(name, "lo" | "." | "..")
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

/// Validate the managed-PPPoE credential trio. `saved` says whether a blank
/// password can keep an existing secret on the gateway. Returns the trimmed
/// device, trimmed username and the password to send (`None` keeps the saved
/// one). Messages never include the password value.
fn pppoe_credentials(
    device: &str,
    username: &str,
    password: &str,
    interface: &str,
    saved: impl FnOnce(&str, &str) -> bool,
) -> Result<(String, String, Option<String>), (&'static str, &'static str)> {
    let device = device.trim();
    if device.is_empty() {
        return Err(("device", "请填写物理以太网接口。"));
    }
    if !valid_netdev_name(device) {
        return Err((
            "device",
            "物理以太网接口须为 1–15 个字母、数字或 -_.，不能以 - 开头，也不能是 lo。",
        ));
    }
    if device == interface {
        return Err(("device", "物理以太网接口必须与出口接口不同。"));
    }
    let username = username.trim();
    if username.is_empty() {
        return Err(("username", "请填写运营商账号。"));
    }
    if username.len() > 253
        || !username
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"@._+-".contains(&byte))
    {
        return Err((
            "username",
            "运营商账号仅限字母、数字及 @._+-，最长 253 字节。",
        ));
    }
    // Passwords are never trimmed: leading and trailing spaces are significant.
    let password = if password.is_empty() {
        if !saved(device, username) {
            return Err(("password", "没有可沿用的已保存密码，请填写运营商密码。"));
        }
        None
    } else {
        if password.len() > 254
            || password
                .bytes()
                .any(|byte| matches!(byte, b'\r' | b'\n' | 0))
        {
            return Err((
                "password",
                "运营商密码不能包含回车、换行或 NUL，最长 254 字节。",
            ));
        }
        Some(password.to_string())
    };
    Ok((device.to_string(), username.to_string(), password))
}

/// Validate the draft rows and convert them to the wire shape. Mirrors the
/// gateway's own rules so a bad value is named at the field, not as a generic
/// 400. Returns (row index, field suffix, message).
fn prepare_rows(
    rows: Vec<serde_json::Value>,
    saved: &SavedSecrets,
    switching: bool,
) -> Result<Vec<serde_json::Value>, (usize, &'static str, &'static str)> {
    use std::collections::HashSet;
    use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
    let mut ids: HashSet<String> = HashSet::new();
    let mut interfaces: HashSet<String> = HashSet::new();
    let mut devices: HashSet<String> = HashSet::new();
    let mut clients: HashSet<Ipv4Addr> = HashSet::new();
    // A PPPoE physical device may not shadow any line's logical interface.
    let logical: HashSet<String> = rows
        .iter()
        .filter_map(|row| row.get("wan"))
        .map(|wan| text_at(wan, "interface"))
        .filter(|iface| !iface.is_empty())
        .collect();
    let weighted = rows
        .iter()
        .any(|row| !text_at(row, "weight").trim().is_empty());
    let mut out = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let id = text_at(row, "id");
        if id.is_empty()
            || id.len() > 64
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            || !ids.insert(id.clone())
        {
            return Err((
                index,
                "id",
                "线路标识须唯一，仅限字母、数字、下划线和连字符。",
            ));
        }
        let wan = row.get("wan").cloned().unwrap_or(serde_json::json!({}));
        let iface = text_at(&wan, "interface");
        if iface.is_empty()
            || iface.len() > 15
            || iface.chars().any(char::is_whitespace)
            || !interfaces.insert(iface.clone())
        {
            return Err((index, "interface", "接口不能为空或重复。"));
        }
        let priority: u32 = text_at(row, "priority")
            .trim()
            .parse()
            .map_err(|_| (index, "priority", "优先级须为 0 至 4294967295 的整数。"))?;
        let mut wire = serde_json::json!({
            "id": id,
            "priority": priority,
            "wan": {
                "mode": text_at(&wan, "mode"),
                "interface": iface,
                "ipv6": wan.get("ipv6").and_then(serde_json::Value::as_bool).unwrap_or(false),
            },
        });
        if weighted {
            let weight: u16 = text_at(row, "weight")
                .trim()
                .parse()
                .ok()
                .filter(|weight| (1..=256).contains(weight))
                .ok_or((
                    index,
                    "weight",
                    "请为每条线路填写 1 至 256 的整数权重，或全部留空以使用主备模式。",
                ))?;
            wire["weight"] = serde_json::json!(weight);
        }
        let client_text = text_at(row, "prefer_clients").trim().to_string();
        if !client_text.is_empty() {
            if !weighted {
                return Err((index, "clients", "指定首选客户端需要为每条线路填写权重。"));
            }
            let mut addresses = Vec::new();
            for item in client_text.split(',') {
                let ip: Ipv4Addr = item.trim().parse().map_err(|_| {
                    (
                        index,
                        "clients",
                        "客户端请填写内网 IPv4 地址，多个地址用逗号分隔。",
                    )
                })?;
                if !clients.insert(ip) {
                    return Err((
                        index,
                        "clients",
                        "客户端地址不能在同一线路或不同线路中重复。",
                    ));
                }
                addresses.push(ip);
            }
            wire["prefer_clients"] = serde_json::json!(addresses);
        }
        let probe = row.get("probe").cloned().unwrap_or(serde_json::json!({}));
        let tcp = text_at(&probe, "tcp").trim().to_string();
        let failures = text_at(&probe, "failures").trim().to_string();
        if !tcp.is_empty() || !failures.is_empty() {
            let target: SocketAddrV4 = tcp
                .parse::<SocketAddrV4>()
                .ok()
                .filter(|addr| {
                    let ip = addr.ip();
                    addr.port() != 0 && !ip.is_loopback() && (1..224).contains(&ip.octets()[0])
                })
                .ok_or((
                    index,
                    "probe",
                    "探测目标须为非回环 IPv4 单播地址和非零端口。",
                ))?;
            let failures: u8 = failures
                .parse()
                .ok()
                .filter(|count| (1..=10).contains(count))
                .ok_or((index, "failures", "探测连续失败次数须为 1 至 10 的整数。"))?;
            wire["probe"] = serde_json::json!({"tcp": target.to_string(), "failures": failures});
        }
        let dns_text = text_at(row, "dns_upstreams").trim().to_string();
        if !dns_text.is_empty() {
            let mut servers: Vec<SocketAddr> = Vec::new();
            for item in dns_text.split(',') {
                let addr: SocketAddr = item
                    .trim()
                    .parse()
                    .map_err(|_| (index, "dns", "DNS 请填写 IP:端口，多个地址用逗号分隔。"))?;
                if addr.port() == 0
                    || addr.ip().is_unspecified()
                    || addr.ip().is_multicast()
                    || servers.contains(&addr)
                {
                    return Err((index, "dns", "DNS 地址无效或重复。"));
                }
                servers.push(addr);
            }
            wire["dns_upstreams"] = serde_json::json!(servers);
        }
        let mode = text_at(&wan, "mode");
        if mode == "pppoe" {
            // Blank means "keep the saved secret". A plain multi save inherits
            // by uplink id; switching single → multi matches a saved PPPoE line
            // by its physical device and account. Anything else needs a typed
            // password, so a new line is never stored without one.
            let keeps = |device: &str, username: &str| {
                if switching {
                    saved.keeps_matching(device, username)
                } else {
                    saved.keeps_link(&id)
                }
            };
            let (device, username, password) = pppoe_credentials(
                &text_at(&wan, "device"),
                &text_at(&wan, "username"),
                &text_at(&wan, "password"),
                &iface,
                keeps,
            )
            .map_err(|(field, message)| (index, field, message))?;
            if logical.contains(&device) {
                return Err((
                    index,
                    "device",
                    "物理以太网接口不能与任何线路的出口接口相同。",
                ));
            }
            if !devices.insert(device.clone()) {
                return Err((index, "device", "物理以太网接口不能重复。"));
            }
            wire["wan"]["device"] = serde_json::json!(device);
            wire["wan"]["username"] = serde_json::json!(username);
            if let Some(password) = password {
                wire["wan"]["password"] = serde_json::json!(password);
            }
        }
        if mode == "static" {
            let address = text_at(&wan, "address").trim().to_string();
            let gateway = text_at(&wan, "gateway").trim().to_string();
            wire["wan"]["address"] = serde_json::json!(address);
            wire["wan"]["gateway"] = serde_json::json!(gateway);
        }
        out.push(wire);
    }
    Ok(out)
}

fn focus_field(index: usize, field: &str) {
    let id = format!("uplink-{index}-{field}");
    if let Some(element) = crate::state::window()
        .document()
        .and_then(|document| document.get_element_by_id(&id))
    {
        let _ = element.set_attribute("aria-describedby", "uplink-message");
        if let Some(input) = element.dyn_ref::<web_sys::HtmlInputElement>() {
            let _ = input.focus();
        }
    }
}

fn focus_wan_field(field: &str) {
    let id = format!("wan-{field}");
    if let Some(element) = crate::state::window()
        .document()
        .and_then(|document| document.get_element_by_id(&id))
    {
        let _ = element.set_attribute("aria-describedby", "uplink-message");
        if let Some(input) = element.dyn_ref::<web_sys::HtmlInputElement>() {
            let _ = input.focus();
        }
    }
}

fn diagnosis_word(reason: &str) -> &'static str {
    match reason {
        "interface_down" => "检查接口是否启用。",
        "no_carrier" => "检查网线、光猫和上游端口。",
        "address_conflict" | "address_missing" => "在接口与地址页核对 IPv4 地址和前缀。",
        "default_missing" | "default_conflict" => "核对主路由表的默认出口和下一跳。",
        "default_external" => "已检测到外部默认路由；网关尚未发布自有路由。",
        "default_shared" => "自有默认路由与外部默认路由并存；请核对实际出口与度量值。",
        "configured" => "网关配置匹配；请另行验证外网连通性。",
        _ => "请结合接口与链路状态核对网关观测。",
    }
}

fn uplink_reason_word(reason: &str) -> &'static str {
    match reason {
        "active" => "使用中",
        "carrier_down" => "物理链路断开",
        "probe_failed" => "健康探测失败",
        "awaiting_lease" => "等待 DHCP 租约",
        "awaiting_session" => "等待 PPPoE 会话",
        "waiting" => "等待接入",
        "starting" => "启动中",
        "unavailable" => "不可用",
        "preference_conflict" => "客户端偏好未启用",
        "standby" => "备用",
        "unmanaged" => "未接管",
        _ => "未知",
    }
}

fn mode_word(mode: &str) -> &'static str {
    match mode {
        "static" => "静态 IPv4",
        "dhcp" => "DHCPv4",
        "pppoe" => "PPPoE",
        _ => "未观察",
    }
}

pub fn wan_view() -> impl IntoView {
    let view = view_meta::view("V-08").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<WanData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let form = WanForm::new();

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let result = async {
                let status = api::get_value("/api/v1/wan/status").await?;
                let config = api::get_value("/api/v1/wan/config").await?;
                let tcx = api::get::<TcxOrderStatus>("/api/v1/lan/tcx-chains").await;
                let order = api::get::<WanOrder>("/api/v1/lan/tcx-order").await;
                Ok(WanData {
                    status,
                    config,
                    tcx,
                    order,
                })
            }
            .await;
            data.set(Some(result));
        });
    });
    create_effect(move |_| {
        if let Some(Ok(data)) = data.get() {
            form.load(&data);
        }
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));

    move || {
        match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string() note=view.gap_note.to_string()>
                <Loading label="正在读取 WAN 配置" rows=4/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string() note=view.gap_note.to_string()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(data)) => {
            let captured = data
                .status
                .get("captured_at")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string();
            let stale = is_stale(&captured);
            let state = if data.config.get("config").is_none_or(serde_json::Value::is_null)
                && data
                    .config
                    .get("uplinks")
                    .and_then(serde_json::Value::as_array)
                    .is_none_or(Vec::is_empty)
            {
                "empty"
            } else {
                "ready"
            };
            view! {
                <ViewPage view=view state=state evidence="observed".to_string()
                    freshness=(captured, stale) note=view.gap_note.to_string()>
                    {wan_ready(app, data, form, reload)}
                </ViewPage>
            }
            .into_view()
        }
    }
    }
}

fn wan_ready(app: App, data: WanData, form: WanForm, reload: RwSignal<u32>) -> impl IntoView {
    let status = data.status.clone();
    let config = data.config.clone();
    let saved_config = config
        .get("config")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let saved_uplinks = config
        .get("uplinks")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let current_config = saved_config.clone();
    let active = config
        .get("active")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let active_uplinks = config
        .get("active_uplinks")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let active_uplink = config
        .get("active_uplink")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let offline = config
        .get("offline")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(active_uplinks.is_empty());
    let restart_required = config
        .get("restart_required")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let read_only = config
        .get("read_only")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let observation = status
        .get("observation")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let observed_interface = status
        .get("interface")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let diagnosis_reason = observation
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("未观察")
        .to_string();
    // Backend observation keys: address_matches / main_default_matches.
    let address_match = observation
        .get("address_matches")
        .and_then(serde_json::Value::as_bool)
        .or_else(|| {
            observation
                .get("address_match")
                .and_then(serde_json::Value::as_bool)
        });
    let gateway_match = observation
        .get("main_default_matches")
        .and_then(serde_json::Value::as_bool)
        .or_else(|| {
            observation
                .get("gateway_match")
                .and_then(serde_json::Value::as_bool)
        });
    let uplink_status = config
        .get("uplink_status")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    let allowed = write_policy::write_entry_allowed(app.viewport.get());
    let readonly = write_policy::readonly_reason(app.viewport.get());

    // --- write actions -----------------------------------------------------
    let save: std::rc::Rc<dyn Fn(bool)> = {
        let current_config = current_config.clone();
        let active = active.clone();
        let saved_uplinks = saved_uplinks.clone();
        let active_uplinks = active_uplinks.clone();
        std::rc::Rc::new(move |apply: bool| {
            if form.busy.get_untracked() {
                return;
            }
            let single = form.mode.get_untracked();
            let multi_now = form.multi.get_untracked();
            let switching = saved_uplinks.is_empty();
            let saved_secrets = SavedSecrets::from_saved(&current_config, &saved_uplinks);
            // Switching single → multi is only accepted by the online apply path
            // (ToMulti); a plain save would send an expected_uplinks the gateway
            // cannot match. Treat it as an apply, with the same confirmation.
            let apply = apply || (multi_now && switching);
            // Leaving multi mode for single is likewise an online apply only;
            // a plain save would be refused by the gateway after a round trip.
            if !multi_now && !saved_uplinks.is_empty() && !apply {
                form.note.set("多线路配置只能在线应用为单线路。".into());
                form.note_tone.set(Tone::Danger);
                return;
            }
            let mut next = if single.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::json!({
                    "mode": single,
                    "interface": form.interface.get_untracked().trim(),
                    "ipv6": form.ipv6.get_untracked(),
                    "address": if single == "static" { serde_json::json!(form.address.get_untracked().trim()) } else { serde_json::Value::Null },
                    "gateway": if single == "static" { serde_json::json!(form.gateway.get_untracked().trim()) } else { serde_json::Value::Null },
                })
            };
            // A multi save is validated from the draft rows; the single form may
            // still hold an unrelated half-edited PPPoE line after a layout
            // switch, so it must not block that save.
            if !multi_now && single == "pppoe" {
                // A plain save keeps the saved secret only when the saved line
                // was PPPoE; switching multi → single matches a saved PPPoE
                // line by its physical device and account instead.
                let keeps = |device: &str, username: &str| {
                    if saved_uplinks.is_empty() {
                        saved_secrets.keeps_single()
                    } else {
                        saved_secrets.keeps_matching(device, username)
                    }
                };
                match pppoe_credentials(
                    &form.device.get_untracked(),
                    &form.username.get_untracked(),
                    &form.password.get_untracked(),
                    form.interface.get_untracked().trim(),
                    keeps,
                ) {
                    Ok((device, username, password)) => {
                        next["device"] = serde_json::json!(device);
                        next["username"] = serde_json::json!(username);
                        if let Some(password) = password {
                            next["password"] = serde_json::json!(password);
                        }
                    }
                    Err((field, message)) => {
                        form.note.set(message.to_string());
                        form.note_tone.set(Tone::Danger);
                        focus_wan_field(field);
                        return;
                    }
                }
            }
            let body = if multi_now {
                let rows = form.rows.get_untracked();
                match prepare_rows(rows, &saved_secrets, switching) {
                    Ok(wire) => {
                        if apply && switching {
                            serde_json::json!({"expected": current_config.clone(), "uplinks": wire})
                        } else {
                            serde_json::json!({"expected_uplinks": saved_uplinks.clone(), "uplinks": wire})
                        }
                    }
                    Err((index, field, message)) => {
                        form.note.set(format!("线路 {}：{message}", index + 1));
                        form.note_tone.set(Tone::Danger);
                        focus_field(index, field);
                        return;
                    }
                }
            } else if apply && !saved_uplinks.is_empty() {
                serde_json::json!({"expected_uplinks": saved_uplinks.clone(), "config": next})
            } else {
                serde_json::json!({"expected": current_config.clone(), "config": next})
            };
            if apply {
                let confirm = crate::state::window()
                    .confirm_with_message(
                        "在线应用可能中断管理连接。请确认已有备用管理通道。继续应用吗？",
                    )
                    .unwrap_or(false);
                if !confirm {
                    return;
                }
            }
            form.busy.set(true);
            form.note.set(if apply {
                "正在在线应用，请勿重复提交…".into()
            } else {
                "正在保存并读回配置…".into()
            });
            form.note_tone.set(Tone::Info);
            let old_saved = current_config.clone();
            let active_fallback = active.clone();
            let active_uplinks_fallback = active_uplinks.clone();
            spawn_local(async move {
                let result = async {
                    if apply {
                        let op = api::post_value("/api/v1/wan/apply", &body).await?;
                        let mut current = op;
                        let id = current
                            .get("operation_id")
                            .and_then(serde_json::Value::as_u64);
                        let mut phase = current
                            .get("status")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let deadline = api::now_ms() + 100_000;
                        while phase == "applying" {
                            if id.is_none() || api::now_ms() >= deadline {
                                return Err(ApiFailure {
                                    message: "在线应用结果未知：请重新查询，不要重复提交。".into(),
                                    ..ApiFailure::default()
                                });
                            }
                            gloo_timers::future::sleep(std::time::Duration::from_millis(350)).await;
                            match api::get_value("/api/v1/wan/apply").await {
                                Ok(read) => {
                                    current = read;
                                    phase = current
                                        .get("status")
                                        .and_then(serde_json::Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                }
                                Err(error) if error.network => continue,
                                Err(error) => return Err(error),
                            }
                        }
                        let live = api::get_value("/api/v1/wan/status").await?;
                        let live_reason = live
                            .get("observation")
                            .and_then(|observation| observation.get("reason"))
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("");
                        let verified = live_reason == "configured";
                        let error_text = current
                            .get("error")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("原因未提供")
                            .to_string();
                        let message = match phase.as_str() {
                            "applied" if verified => "已在线应用并读回一致".to_string(),
                            "applied" => "应用完成，但无法确认运行读回，请重新查询。".into(),
                            "rolled_back" if verified => {
                                format!("在线应用失败：{error_text}。已回滚并读回一致。")
                            }
                            "rolled_back" => format!(
                                "在线应用失败：{error_text}。网关报告已回滚，但无法确认运行读回。"
                            ),
                            "rollback_failed" => format!(
                                "在线应用失败且回滚失败：{error_text}。请使用备用管理通道检查网关。"
                            ),
                            other => format!("在线应用结果：{}", phase_word(other)),
                        };
                        let applied = phase == "applied" || phase == "rolled_back";
                        Ok::<_, ApiFailure>((message, applied, true))
                    } else {
                        let saved = api::put_value("/api/v1/wan/config", &body).await?;
                        let readback = api::get_value("/api/v1/wan/config").await?;
                        let same = saved.get("config") == readback.get("config")
                            && saved.get("uplinks") == readback.get("uplinks");
                        Ok::<_, ApiFailure>((
                            if same {
                                "已保存并读回一致".to_string()
                            } else {
                                "读回与保存响应不一致，请核对当前配置。".into()
                            },
                            same,
                            false,
                        ))
                    }
                }
                .await;
                form.busy.set(false);
                match result {
                    Ok((message, changed, applied)) => {
                        if changed {
                            if applied && multi_now {
                                let _ = (&active_fallback, &active_uplinks_fallback);
                            } else if !multi_now {
                                form.previous.set(Some(old_saved.clone()));
                            }
                        }
                        form.note.set(message);
                        form.note_tone.set(Tone::Success);
                        reload.update(|value| *value += 1);
                    }
                    Err(failure) => {
                        let prefix = if apply {
                            "在线应用未确认"
                        } else {
                            "保存未确认"
                        };
                        form.note.set(format!("{}：{}", prefix, failure.summary()));
                        form.note_tone.set(Tone::Danger);
                        if !matches!(failure.status, Some(400 | 422)) {
                            reload.update(|value| *value += 1);
                        }
                    }
                }
            });
        })
    };
    let save_store: StoredValue<std::rc::Rc<dyn Fn(bool)>> = StoredValue::new(save.clone());

    let refresh = Callback::new(move |_: ()| {
        form.note.set(String::new());
        reload.update(|value| *value += 1);
    });
    let active_for_running = active.clone();
    let load_running = Callback::new(move |_: ()| {
        let running = active_for_running.clone();
        if running.is_null() {
            // The running configuration is "no WAN": clear the form to match it.
            form.fill_from(&serde_json::json!({}));
        } else {
            form.fill_from(&running);
        }
        form.note.set("已载入运行配置".into());
        form.note_tone.set(Tone::Info);
    });
    let load_previous = Callback::new(move |_: ()| {
        if let Some(value) = form.previous.get_untracked() {
            form.fill_from(&value);
            form.note.set("已载入上次写入前的配置".into());
            form.note_tone.set(Tone::Info);
        }
    });
    let saved_for_single = saved_config.clone();
    let active_for_single = active.clone();
    let saved_uplinks_for_switch = saved_uplinks.clone();
    let fill_running_for_single = Callback::new(move |_: ()| {
        if saved_uplinks_for_switch.is_empty() {
            form.fill_from(&saved_for_single);
        } else {
            form.fill_from(&active_for_single);
        }
    });

    // TCX reorder.
    let tcx_move = Callback::new(
        move |(interface, direction, revision, position): (String, String, String, usize)| {
            form.busy.set(true);
            spawn_local(async move {
                let body = serde_json::json!({
                    "interface": interface,
                    "direction": direction,
                    "revision": revision,
                    "position": position,
                });
                match api::put_value("/api/v1/lan/tcx-chains", &body).await {
                    Ok(_) => {
                        form.note.set("已调整 TCX 顺序".into());
                        form.note_tone.set(Tone::Success);
                    }
                    Err(failure) => {
                        form.note
                            .set(format!("TCX 顺序未调整：{}", failure.summary()));
                        form.note_tone.set(Tone::Danger);
                    }
                }
                form.busy.set(false);
                reload.update(|value| *value += 1);
            });
        },
    );
    let order_change = Callback::new(move |value: String| {
        let current = form.order.get_untracked();
        spawn_local(async move {
            let body = serde_json::json!({"expected": current, "tcx_order": value});
            match api::put_value("/api/v1/lan/tcx-order", &body).await {
                Ok(reply) => {
                    form.order.set(
                        reply
                            .get("tcx_order")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                    );
                    form.note.set("已保存 TCX 顺序".into());
                    form.note_tone.set(Tone::Success);
                }
                Err(failure) => {
                    form.note
                        .set(format!("TCX 顺序未保存：{}", failure.summary()));
                    form.note_tone.set(Tone::Danger);
                }
            }
        });
    });

    let edit_row = Callback::new(
        move |(index, key, value): (usize, &'static str, serde_json::Value)| {
            // The address/credential fields appear only for their mode: re-render
            // the row when the mode itself changes (typing in text fields must not).
            let mode_change = key == "/wan/mode";
            // Never keep a typed secret around once the row is no longer a PPPoE
            // line; the draft carries it only while the field shows.
            let leaving_pppoe = mode_change && value.as_str() != Some("pppoe");
            form.rows.update(|rows| {
                if let Some(row) = rows.get_mut(index) {
                    if leaving_pppoe
                        && let Some(wan) = row
                            .get_mut("wan")
                            .and_then(serde_json::Value::as_object_mut)
                    {
                        for field in ["device", "username", "password"] {
                            wan.insert(field.to_string(), serde_json::json!(""));
                        }
                    }
                    set_pointer(row, key, value);
                }
            });
            if mode_change {
                form.rows_version.update(|value| *value += 1);
            }
        },
    );
    let add_row = Callback::new(move |_: ()| {
        form.rows.update(|rows| {
            let next = rows.len() + 1;
            rows.push(serde_json::json!({
                "id": format!("uplink-{next}"),
                "priority": "100",
                "weight": "",
                "prefer_clients": "",
                "dns_upstreams": "",
                "probe": {"tcp": "", "failures": ""},
                "wan": {"mode": "dhcp", "interface": "", "address": "", "gateway": "", "device": "", "username": "", "password": "", "ipv6": false},
            }));
        });
        form.rows_version.update(|value| *value += 1);
    });
    let remove_row = Callback::new(move |index: usize| {
        form.rows.update(|rows| {
            if index < rows.len() && rows.len() > 1 {
                rows.remove(index);
            }
        });
        form.rows_version.update(|value| *value += 1);
    });

    let switching = saved_uplinks.is_empty();
    let order_value = form.order.get();
    let multi_now = form.multi.get();

    view! {
        <div class="wan-view" data-status=move || if form.note.get().starts_with("已读取") || form.note.get().is_empty() { "read" } else { "changed" }>
            <div class="wan-toolbar">
                <button type="button" class="button secondary" disabled=form.busy.get()
                    on:click=move |_| refresh.call(())>
                    {move || if form.multi.get() { "刷新线路状态" } else { "重新查询并重置表单" }}
                </button>
                <span id="uplink-message" data-wan-message role="status" data-tone=move || tone_word(form.note_tone.get())>{move || form.note.get()}</span>
                <span class="grow"></span>
                {(!allowed).then(|| view! { <span class="meta" data-readonly-reason=readonly.unwrap_or("")>{readonly.unwrap_or("")}</span> })}
            </div>
            <div class="wan-first-screen">
                <section data-block="active-uplink" data-q="active-uplink" class="wan-active panel">
                    <div class="panel-head">
                        <h2>"当前出口"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {match (&active_uplink, multi_now) {
                        (Some(id), _) => view! {
                            <div class="wan-active-row">
                                <span class="meta">"当前出口："</span>
                                <strong class="mono">{id.clone()}</strong>
                                <Chip tone=Tone::Success>"运行中"</Chip>
                                {offline.then(|| view! { <Chip tone=Tone::Warn>"离线"</Chip> })}
                            </div>
                        }.into_view(),
                        (None, true) => view! {
                            <div class="wan-active-row">
                                <span class="meta">"当前出口："</span>
                                <span class="unobserved">"未观察"</span>
                                <Chip tone=Tone::Warn>"离线"</Chip>
                            </div>
                        }.into_view(),
                        (None, false) => view! {
                            <div class="wan-active-row">
                                <span class="meta">"当前出口："</span>
                                <span class="unobserved">"未配置"</span>
                            </div>
                        }.into_view(),
                    }}
                    {let active_uplinks_any = !active_uplinks.is_empty();
                    move || {
                        let multi_now = form.multi.get();
                        let _ = form.rows_version.get();
                        let rows_now = form.rows.get_untracked();
                        (multi_now || active_uplinks_any).then(|| view! {
                    <div class="wan-uplinks" data-offline=if offline { "true" } else { "false" }>
                        <div class="wan-uplinks-summary meta">
                            {match (&active_uplink, offline) {
                                (_, true) | (None, _) => "离线：当前没有选中的线路".to_string(),
                                (Some(id), false) => format!("当前出口：{id}"),
                            }}
                        </div>
                        {rows_now.iter().map(|uplink| {
                            let id = text_at(uplink, "id");
                            let wan = uplink.get("wan").cloned().unwrap_or(serde_json::json!({}));
                            let iface = text_at(&wan, "interface");
                            let mode = text_at(&wan, "mode");
                            let priority = text_at(uplink, "priority");
                            let dns = text_at(uplink, "dns_upstreams");
                            let selected = active_uplink.as_deref() == Some(id.as_str());
                            let status_word = if offline {
                                "未接管"
                            } else if selected {
                                "运行中"
                            } else {
                                "已停用"
                            };
                            let live_reason = uplink_status
                                .iter()
                                .find(|row| row.get("id").and_then(serde_json::Value::as_str) == Some(id.as_str()))
                                .and_then(|row| row.get("reason"))
                                .and_then(serde_json::Value::as_str)
                                .map(uplink_reason_word)
                                .unwrap_or("未知");
                            view! {
                                <article class="wan-uplink" data-uplink=id.clone()>
                                    <div class="wan-uplink-head">
                                        <strong class="mono">{id.clone()}</strong>
                                        <span class="meta">{iface.clone()}</span>
                                        <Chip tone=if selected && !offline { Tone::Success } else { Tone::Neutral }>{status_word}</Chip>
                                    </div>
                                    <div class="wan-uplink-facts">
                                        <span class="meta">"优先级"</span>
                                        <span class="meta mono">{priority}</span>
                                        <span class="meta">{mode_word(&mode)}</span>
                                        {(!dns.is_empty()).then(|| view! { <span class="meta mono">{dns.clone()}</span> })}
                                        <span class="meta">{live_reason}</span>
                                        {offline.then(|| view! { <span class="unobserved">"未接管"</span> })}
                                    </div>
                                </article>
                            }
                        }).collect_view()}
                    </div>
                        })
                    }}
                </section>

                <section data-block="drift" data-q="drift" class="wan-drift panel">
                    <div class="panel-head">
                        <h2>"配置与实际"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="wan-drift-rows">
                        <div class="wan-drift-row">
                            <span class="meta">"待生效"</span>
                            {if restart_required {
                                view! { <Chip tone=Tone::Warn>"有待生效 · 待重启"</Chip> }.into_view()
                            } else {
                                view! { <Chip tone=Tone::Success>"一致"</Chip> }.into_view()
                            }}
                        </div>
                        <div class="wan-drift-row">
                            <span class="meta">"只读"</span>
                            {if read_only {
                                view! { <Chip tone=Tone::Warn>"等待"</Chip> }.into_view()
                            } else {
                                view! { <Chip tone=Tone::Neutral>"可写"</Chip> }.into_view()
                            }}
                        </div>
                        <div class="wan-drift-row">
                            <span class="meta">"诊断"</span>
                            <code class="mono" data-diagnosis>{diagnosis_reason.clone()}</code>
                        </div>
                        <div class="wan-drift-row" data-match="address">
                            <span class="meta">"地址匹配"</span>
                            <span>{match address_match { Some(true) => "是", Some(false) => "否", None => "未观察" }}</span>
                        </div>
                        <div class="wan-drift-row" data-match="gateway">
                            <span class="meta">"网关匹配"</span>
                            <span>{match gateway_match { Some(true) => "是", Some(false) => "否", None => "未观察" }}</span>
                        </div>
                    </div>
                </section>

                <section data-block="diagnosis" class="wan-diagnosis panel">
                    <h2>"运行诊断"</h2>
                    <EvidenceBadge evidence="observed"/>
                    <p class="wan-diagnosis-line">
                        <code class="mono" data-diagnosis>{diagnosis_reason.clone()}</code>
                        <span class="meta">{diagnosis_word(&diagnosis_reason)}</span>
                    </p>
                    <dl class="kv wan-diagnosis-kv">
                        <div class="kv-row"><dt>"地址匹配"</dt><dd>{match address_match { Some(true) => "是", Some(false) => "否", None => "未观察" }}</dd></div>
                        <div class="kv-row"><dt>"网关匹配"</dt><dd>{match gateway_match { Some(true) => "是", Some(false) => "否", None => "未观察" }}</dd></div>
                    </dl>
                </section>

                <section data-block="tcx" data-q="tcx" class="wan-tcx panel">
                    <div class="panel-head">
                        <h2>"TCX 挂载"</h2>
                        <span class="grow"></span>
                        <button type="button" class="button secondary" disabled=form.busy.get() on:click=move |_| refresh.call(())>"刷新 TCX 列表"</button>
                    </div>
                    {move || match form.tcx.get() {
                        Some(Err(failure)) => view! { <ErrorState failure=failure retry=Some(refresh)/> }.into_view(),
                        None => view! { <Loading label="正在读取 TCX 链" rows=2/> }.into_view(),
                        Some(Ok(status)) => {
                            let tcx_rows: Vec<TcxChain> = status.chains.clone();
                            if tcx_rows.is_empty() {
                                view! { <span class="empty-inline">"暂无 TCX 链"</span> }.into_view()
                            } else {
                                view! {
                                    <div class="stack tight">
                                        {tcx_rows.iter().map(|chain| {
                                            let interface = chain.interface.clone();
                                            let direction = chain.direction.clone();
                                            let revision = chain.revision.clone();
                                            let entries = chain.entries.clone();
                                            let owned_index = entries.iter().position(|entry| entry.owned);
                                            view! {
                                                <div class="tcx-chain" data-interface=interface.clone() data-direction=direction.clone()>
                                                    <div class="tcx-chain-head">
                                                        <span class="mono">{format!("{} · {}", interface, direction)}</span>
                                                        <span class="meta">"revision " {revision.clone()}</span>
                                                    </div>
                                                    <div class="tcx-entries">
                                                        {entries.iter().enumerate().map(|(index, entry)| {
                                                            let movable = entry.owned && allowed && entries.len() > 1;
                                                            let owned = entry.owned;
                                                            view! {
                                                                <div class="tcx-entry" data-index=index
                                                                    draggable=if movable { "true" } else { "false" }>
                                                                    <span class="tcx-entry-name mono">{entry.name.clone()}</span>
                                                                    <span class="meta">{format!("program {} · link {}", entry.program_id, entry.link_id)}</span>
                                                                    {owned.then(|| view! { <Chip tone=Tone::Info>"ownct"</Chip> })}
                                                                </div>
                                                            }
                                                        }).collect_view()}
                                                    </div>
                                                    {owned_index.map(|owned| {
                                                        let targets: Vec<usize> = (0..entries.len()).filter(|index| *index != owned).collect();
                                                        view! {
                                                            <div class="tcx-gaps">
                                                                {targets.into_iter().map(|position| {
                                                                    let interface = interface.clone();
                                                                    let direction = direction.clone();
                                                                    let revision = revision.clone();
                                                                    view! {
                                                                        <button type="button" class="button ghost tcx-gap" data-position=position
                                                                            disabled=!allowed || form.busy.get()
                                                                            aria-label=format!("把 ownct 移到位置 {}", position + 1)
                                                                            on:click=move |_| tcx_move.call((interface.clone(), direction.clone(), revision.clone(), position))>
                                                                            {format!("移到位置 {}", position + 1)}
                                                                        </button>
                                                                    }
                                                                }).collect_view()}
                                                            </div>
                                                        }
                                                    })}
                                                </div>
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_view()
                            }
                        }
                    }}
                    <div class="wan-tcx-order">
                        <span class="meta">"顺序"</span>
                        <Segmented label="TCX 顺序" options=vec![("first", "置前"), ("last", "置后")]
                            value=form.order_input
                            on_change=Some(order_change)/>
                        <span class="meta">{order_value.unwrap_or_else(|| "未观察".into())}</span>
                    </div>
                </section>

                <section data-block="acquisition" data-q="acquisition" class="wan-acquisition panel">
                    <div class="panel-head">
                        <h2>"地址获取"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {match &observed_interface {
                        serde_json::Value::Object(_) => {
                            let name = text_at(&observed_interface, "name");
                            let link = text_at(&observed_interface, "link_state");
                            let addrs = observed_interface.get("addresses").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
                            let gw = text_at(&observed_interface, "gateway");
                            let reason = text_at(&observed_interface, "reason");
                            view! {
                                <div class="stack tight">
                                    <div class="wan-acq-head">
                                        <strong class="mono">{name}</strong>
                                        <StatusGlyph l1=state_word(&link) weak=Some(true)/>
                                        {(!reason.is_empty()).then(|| view! { <code class="mono">{reason}</code> })}
                                    </div>
                                    <div class="row wrap">
                                        {addrs.iter().map(|address| view! { <span class="mono">{address.as_str().unwrap_or("").to_string()}</span> }).collect_view()}
                                        {(!gw.is_empty()).then(|| view! { <span class="meta">"网关 " <span class="mono">{gw}</span></span> })}
                                    </div>
                                </div>
                            }.into_view()
                        }
                        _ => view! { <span class="empty-inline">"没有可观察的接口"</span> }.into_view(),
                    }}
                    <div class="wan-acq-mode">
                        <span class="meta">"模式"</span>
                        <span class="mono">{mode_word(&text_at(&saved_config, "mode"))}</span>
                        <span class="meta">"接口"</span>
                        <span class="mono">{if text_at(&saved_config, "interface").is_empty() { "未观察".into() } else { text_at(&saved_config, "interface") }}</span>
                    </div>
                </section>

                <section data-block="management-risk" data-q="management-risk" class="wan-risk panel">
                    <div class="panel-head">
                        <h2>"管理连通风险"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="inferred"/>
                    </div>
                    <div class="stack tight">
                        {app.auth.get().map(|auth| view! {
                            <KeyValue rows=vec![
                                ("监听", auth.listen.clone().unwrap_or_default()),
                                ("TLS", if auth.tls { "已启用".into() } else { "未启用".into() }),
                                ("公开地址", auth.public_url.clone().unwrap_or_default()),
                            ]/>
                        })}
                        <span class="meta">"在线应用可能中断远程管理：请先确认备用管理通道。"</span>
                        <span class="meta">{diagnosis_word(&diagnosis_reason)}</span>
                    </div>
                </section>

            </div>

            <div class="wan-editor-area">
                <fieldset class="wan-layout" disabled=form.busy.get()>
                    <legend>"配置模式"</legend>
                    <label><input type="radio" name="wan-layout" value="single"
                        prop:checked=move || !form.multi.get()
                        on:change=move |_| {
                            form.multi.set(false);
                            fill_running_for_single.call(());
                        }/>"单线路"</label>
                    <label><input type="radio" name="wan-layout" value="multi"
                        prop:checked=move || form.multi.get()
                        on:change=move |_| {
                            if form.rows.get_untracked().is_empty() {
                                form.rows.set(vec![draft_from_single(&form)]);
                                form.rows_version.update(|value| *value += 1);
                            }
                            form.multi.set(true);
                        }/>"多线路"</label>
                </fieldset>

                {move || {
                    let save_only = save_store.get_value();
                    let save_apply = save_only.clone();
                    let form = form;
                    (!form.multi.get()).then(move || view! {
                        <form class="wan-fields" on:submit=move |event| {
                            event.prevent_default();
                            save_only(false);
                        }>
                            <div class="wan-fields-grid">
                                <div class="field">
                                    <label for="wan-mode">"接入方式"</label>
                                    <select id="wan-mode" name="mode" prop:value=move || form.mode.get()
                                        on:change=move |event| {
                                            let value = event_target_value(&event);
                                            // A typed secret only lives while PPPoE is selected.
                                            if value != "pppoe" {
                                                form.password.set(String::new());
                                            }
                                            form.mode.set(value);
                                        }>
                                        <option value="">"移除 WAN 配置"</option>
                                        <option value="dhcp">"DHCPv4"</option>
                                        <option value="static">"静态 IPv4"</option>
                                        <option value="pppoe">"PPPoE"</option>
                                    </select>
                                </div>
                                {move || (!form.mode.get().is_empty()).then(|| view! {
                                    <div class="field">
                                        <label for="wan-interface">"出口接口"</label>
                                        <input id="wan-interface" name="interface" type="text" maxlength="15" required
                                            prop:value=move || form.interface.get()
                                            on:input=move |event| form.interface.set(event_target_value(&event))/>
                                    </div>
                                })}
                                {move || (form.mode.get() == "static").then(|| view! {
                                    <div class="field">
                                        <label for="wan-address">"IPv4 地址 / 前缀"</label>
                                        <input id="wan-address" name="address" type="text" placeholder="192.0.2.2/24" required
                                            prop:value=move || form.address.get()
                                            on:input=move |event| form.address.set(event_target_value(&event))/>
                                    </div>
                                    <div class="field">
                                        <label for="wan-gateway">"IPv4 网关"</label>
                                        <input id="wan-gateway" name="gateway" type="text" placeholder="192.0.2.1" required
                                            prop:value=move || form.gateway.get()
                                            on:input=move |event| form.gateway.set(event_target_value(&event))/>
                                    </div>
                                })}
                                {move || (form.mode.get() == "pppoe").then(|| view! {
                                    <div class="field">
                                        <label for="wan-device">"物理以太网接口"</label>
                                        <input id="wan-device" name="device" type="text" maxlength="15" required
                                            autocomplete="off" autocapitalize="none" spellcheck="false"
                                            aria-describedby="wan-device-hint"
                                            prop:value=move || form.device.get()
                                            on:input=move |event| form.device.set(event_target_value(&event))/>
                                        <span id="wan-device-hint" class="field-hint meta">"如 eth1；须与出口接口不同"</span>
                                    </div>
                                    <div class="field">
                                        <label for="wan-username">"运营商账号"</label>
                                        <input id="wan-username" name="username" type="text" maxlength="253" required
                                            autocomplete="off" autocapitalize="none" spellcheck="false"
                                            aria-describedby="wan-username-hint"
                                            prop:value=move || form.username.get()
                                            on:input=move |event| form.username.set(event_target_value(&event))/>
                                        <span id="wan-username-hint" class="field-hint meta">"字母、数字及 @._+-"</span>
                                    </div>
                                    <div class="field">
                                        <label for="wan-password">"运营商密码"</label>
                                        <input id="wan-password" name="password" type="password" maxlength="254"
                                            autocomplete="off" placeholder="留空沿用已保存密码"
                                            aria-describedby="wan-password-hint"
                                            prop:value=move || form.password.get()
                                            on:input=move |event| form.password.set(event_target_value(&event))/>
                                        <span id="wan-password-hint" class="field-hint meta">"只写：读回不显示；留空沿用已保存密码，填写则替换"</span>
                                    </div>
                                })}
                                {move || (!form.mode.get().is_empty()).then(|| view! {
                                    <div class="field">
                                        <label for="wan-ipv6">"IPv6"</label>
                                        <select id="wan-ipv6" name="ipv6" prop:value=move || form.ipv6.get().to_string()
                                            on:change=move |event| form.ipv6.set(event_target_value(&event) == "true")>
                                            <option value="false">"关闭"</option>
                                            <option value="true">"开启"</option>
                                        </select>
                                    </div>
                                })}
                            </div>
                            <div class="wan-actions row wrap">
                                <button type="submit" class="button secondary" disabled=form.busy.get()>
                                    {move || if form.mode.get().is_empty() { "确认移除 WAN" } else { "保存配置" }}
                                </button>
                                <button type="button" class="button primary" id="wan-apply" disabled=form.busy.get()
                                    on:click=move |_| save_apply(true)>"在线应用"</button>
                                <button type="button" class="button secondary"
                                    disabled=move || form.busy.get() || !restart_required
                                    on:click=move |_| load_running.call(())>"载入运行配置"</button>
                                <button type="button" class="button secondary"
                                    disabled=move || form.busy.get() || form.previous.get().is_none()
                                    on:click=move |_| load_previous.call(())>"载入上次配置"</button>
                            </div>
                        </form>
                    })
                }}

                {move || {
                    let save_only = save_store.get_value();
                    let save_apply = save_only.clone();
                    let form = form;
                    let active_uplinks = active_uplinks.clone();
                    form.multi.get().then(move || view! {
                        <form class="wan-uplink-editor" on:submit=move |event| {
                            event.prevent_default();
                            save_only(false);
                        }>
                            <div class="uplink-editor">
                                {move || {
                                    let _ = form.rows_version.get();
                                    form.rows.get_untracked().into_iter().enumerate().map(|(index, uplink)| {
                                    let wan = uplink.get("wan").cloned().unwrap_or(serde_json::json!({}));
                                    let id = text_at(&uplink, "id");
                                    let iface = text_at(&wan, "interface");
                                    let mode_value = text_at(&wan, "mode");
                                    let mode_for_editor = mode_value.clone();
                                    let priority = text_at(&uplink, "priority");
                                    let weight = text_at(&uplink, "weight");
                                    let clients = text_at(&uplink, "prefer_clients");
                                    let dns = text_at(&uplink, "dns_upstreams");
                                    let probe = uplink.get("probe").cloned().unwrap_or(serde_json::json!({}));
                                    let probe_tcp = text_at(&probe, "tcp");
                                    let failures = text_at(&probe, "failures");
                                    let address_value = text_at(&wan, "address");
                                    let gateway_value = text_at(&wan, "gateway");
                                    let device_value = text_at(&wan, "device");
                                    let username_value = text_at(&wan, "username");
                                    // The draft's own typed secret (empty after every
                                    // load); it is never populated from API readback.
                                    let password_value = text_at(&wan, "password");
                                    let single = form.rows.get_untracked().len() <= 1;
                                    view! {
                                        <article class="uplink-row" data-uplink-index=index>
                                            <div class="uplink-row-head">
                                                <strong>"线路 " {index + 1}</strong>
                                                <span class="grow"></span>
                                                <button type="button" class="button ghost" disabled=form.busy.get() || single
                                                    on:click=move |_| remove_row.call(index)>"删除线路"</button>
                                            </div>
                                            <div class="uplink-fields">
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-id")>"线路标识"</label>
                                                    <input id=format!("uplink-{index}-id") name="id" type="text"
                                                        prop:value=id
                                                        on:input=move |event| edit_row.call((index, "/id", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-interface")>"出口接口"</label>
                                                    <input id=format!("uplink-{index}-interface") name="interface" type="text"
                                                        prop:value=iface
                                                        on:input=move |event| edit_row.call((index, "/wan/interface", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-priority")>"优先级"</label>
                                                    <input id=format!("uplink-{index}-priority") name="priority" type="text"
                                                        prop:value=priority
                                                        on:input=move |event| edit_row.call((index, "/priority", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-weight")>"权重（1–256）"</label>
                                                    <input id=format!("uplink-{index}-weight") name="weight" type="text"
                                                        prop:value=weight
                                                        on:input=move |event| edit_row.call((index, "/weight", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-clients")>"首选客户端"</label>
                                                    <input id=format!("uplink-{index}-clients") name="clients" type="text"
                                                        prop:value=clients
                                                        on:input=move |event| edit_row.call((index, "/prefer_clients", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-dns")>"DNS 上游"</label>
                                                    <input id=format!("uplink-{index}-dns") name="dns" type="text"
                                                        prop:value=dns
                                                        on:input=move |event| edit_row.call((index, "/dns_upstreams", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-probe")>"探测地址"</label>
                                                    <input id=format!("uplink-{index}-probe") name="probe" type="text"
                                                        prop:value=probe_tcp
                                                        on:input=move |event| edit_row.call((index, "/probe/tcp", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-failures")>"探测失败阈值"</label>
                                                    <input id=format!("uplink-{index}-failures") name="failures" type="text"
                                                        prop:value=failures
                                                        on:input=move |event| edit_row.call((index, "/probe/failures", serde_json::json!(event_target_value(&event))))/>
                                                </div>
                                                <div class="field">
                                                    <label for=format!("uplink-{index}-mode")>"接入方式"</label>
                                                    <select id=format!("uplink-{index}-mode") name="mode" prop:value=mode_for_editor
                                                        on:change=move |event| {
                                                            let value = event_target_value(&event);
                                                            edit_row.call((index, "/wan/mode", serde_json::json!(value)));
                                                        }>
                                                        <option value="dhcp">"DHCPv4"</option>
                                                        <option value="static">"静态 IPv4"</option>
                                                        <option value="pppoe">"PPPoE"</option>
                                                    </select>
                                                </div>
                                                { (mode_value == "static").then(|| view! {
                                                    <div class="field">
                                                        <label for=format!("uplink-{index}-address")>"IPv4 地址 / 前缀"</label>
                                                        <input id=format!("uplink-{index}-address") name="address" type="text"
                                                            prop:value=address_value
                                                            on:input=move |event| edit_row.call((index, "/wan/address", serde_json::json!(event_target_value(&event))))/>
                                                    </div>
                                                    <div class="field">
                                                        <label for=format!("uplink-{index}-gateway")>"IPv4 网关"</label>
                                                        <input id=format!("uplink-{index}-gateway") name="gateway" type="text"
                                                            prop:value=gateway_value
                                                            on:input=move |event| edit_row.call((index, "/wan/gateway", serde_json::json!(event_target_value(&event))))/>
                                                    </div>
                                                })}
                                                { (mode_value == "pppoe").then(|| view! {
                                                    <div class="field">
                                                        <label for=format!("uplink-{index}-device")>"物理以太网接口"</label>
                                                        <input id=format!("uplink-{index}-device") name="device" type="text" maxlength="15"
                                                            autocomplete="off" autocapitalize="none" spellcheck="false"
                                                            aria-describedby=format!("uplink-{index}-device-hint")
                                                            prop:value=device_value
                                                            on:input=move |event| edit_row.call((index, "/wan/device", serde_json::json!(event_target_value(&event))))/>
                                                        <span id=format!("uplink-{index}-device-hint") class="field-hint meta">"如 eth1；须与出口接口不同"</span>
                                                    </div>
                                                    <div class="field">
                                                        <label for=format!("uplink-{index}-username")>"运营商账号"</label>
                                                        <input id=format!("uplink-{index}-username") name="username" type="text" maxlength="253"
                                                            autocomplete="off" autocapitalize="none" spellcheck="false"
                                                            aria-describedby=format!("uplink-{index}-username-hint")
                                                            prop:value=username_value
                                                            on:input=move |event| edit_row.call((index, "/wan/username", serde_json::json!(event_target_value(&event))))/>
                                                        <span id=format!("uplink-{index}-username-hint") class="field-hint meta">"字母、数字及 @._+-"</span>
                                                    </div>
                                                    <div class="field">
                                                        <label for=format!("uplink-{index}-password")>"运营商密码"</label>
                                                        <input id=format!("uplink-{index}-password") name="password" type="password" maxlength="254"
                                                            autocomplete="off" placeholder="留空沿用已保存密码"
                                                            aria-describedby=format!("uplink-{index}-password-hint")
                                                            prop:value=password_value
                                                            on:input=move |event| edit_row.call((index, "/wan/password", serde_json::json!(event_target_value(&event))))/>
                                                        <span id=format!("uplink-{index}-password-hint") class="field-hint meta">"只写：读回不显示；留空沿用已保存密码，填写则替换"</span>
                                                    </div>
                                                })}
                                            </div>
                                        </article>
                                    }
                                }).collect_view()
                                }}
                            </div>
                            <div class="wan-actions row wrap">
                                <button type="button" class="button secondary" disabled=form.busy.get() on:click=move |_| add_row.call(())>"添加线路"</button>
                                {(!switching).then(|| view! {
                                    <button type="submit" class="button secondary" disabled=form.busy.get()>"保存多线路"</button>
                                })}
                                <button type="button" class="button primary" id="wan-apply" disabled=form.busy.get()
                                    on:click={
                                        let save_apply = save_apply.clone();
                                        move |_| { save_apply(true); }
                                    }>"在线应用"</button>
                                <button type="button" class="button secondary" disabled=form.busy.get()
                                    on:click={
                                        let save_apply = save_apply.clone();
                                        move |_| {
                                            form.rows.set(active_uplinks.iter().map(draft_row).collect());
                                            form.rows_version.update(|value| *value += 1);
                                            save_apply(false);
                                        }
                                    }>"回滚至运行配置"</button>
                            </div>
                        </form>
                    })
                }}
            </div>

            <section data-block="raw-config" class="panel wan-raw">
                <div class="panel-head">
                    <h2>"配置原文"</h2>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/>
                </div>
                    <div class="wan-config-raw">
                        <span class="meta">"已保存"</span>
                        <code class="mono break">{if saved_config.is_null() { "未配置".to_string() } else { saved_config.to_string() }}</code>
                        <span class="meta">"运行中"</span>
                        <code class="mono break">{if active.is_null() { "未配置".to_string() } else { active.to_string() }}</code>
                    </div>
            </section>
        </div>
    }
}

fn set_pointer(value: &mut serde_json::Value, pointer: &str, next: serde_json::Value) {
    let parts: Vec<&str> = pointer.trim_start_matches('/').split('/').collect();
    let mut current = value;
    for (index, part) in parts.iter().enumerate() {
        if index + 1 == parts.len() {
            if let Some(object) = current.as_object_mut() {
                object.insert((*part).to_string(), next);
            }
            return;
        }
        if !current.is_object() {
            *current = serde_json::json!({});
        }
        current = current
            .as_object_mut()
            .unwrap()
            .entry((*part).to_string())
            .or_insert_with(|| serde_json::json!({}));
    }
}

// --- V-09 地址租约与设备 -----------------------------------------------------

#[derive(Clone)]
struct LeaseData {
    leases: LanLeases,
    status: Result<LanStatus, ApiFailure>,
    config: Result<crate::models::LanConfig, ApiFailure>,
}

pub fn leases_view() -> impl IntoView {
    let view = view_meta::view("V-09").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<LeaseData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let result = async {
                let leases = api::get::<LanLeases>("/api/v1/lan/leases").await?;
                let status = api::get::<LanStatus>("/api/v1/lan/status").await;
                let config = api::get::<crate::models::LanConfig>("/api/v1/lan/config").await;
                Ok(LeaseData {
                    leases,
                    status,
                    config,
                })
            }
            .await;
            data.set(Some(result));
        });
    });
    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取租约" rows=3/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(data)) => {
            let captured = data.leases.captured_at.clone();
            let stale = is_stale(&captured);
            let state = if data.leases.leases.is_empty() && data.leases.summary.bound == 0 {
                "empty"
            } else {
                "ready"
            };
            let page = view! {
                <ViewPage view=view state=state evidence="observed".to_string()
                    freshness=(captured.clone(), stale) note=view.gap_note.to_string()>
                    {leases_ready(view, app, data, reload)}
                </ViewPage>
            };
            page.into_view()
        }
    }
}

fn leases_ready(
    view: &'static crate::view_meta::ViewMeta,
    _app: App,
    data: LeaseData,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let _ = view;
    let leases = data.leases.clone();
    let summary = leases.summary.clone();
    let dhcp = data
        .status
        .as_ref()
        .ok()
        .and_then(|status| status.dhcp.clone());
    let plan = data
        .status
        .as_ref()
        .ok()
        .and_then(|status| status.plan.clone());
    let pool_capacity = plan
        .as_ref()
        .map(|plan| plan.pool_capacity)
        .unwrap_or(summary.capacity);
    let lease_seconds = plan.as_ref().map(|plan| plan.lease_seconds).unwrap_or(0);
    let offer_seconds = plan.as_ref().map(|plan| plan.offer_seconds).unwrap_or(0);
    let pool_bars: Vec<Bar> = vec![
        Bar {
            label: "已分配".into(),
            value: Some(summary.bound as f64),
            tone: Some("success"),
        },
        Bar {
            label: "已提供".into(),
            value: Some(summary.offered as f64),
            tone: None,
        },
        Bar {
            label: "隔离".into(),
            value: Some(summary.quarantined as f64),
            tone: Some("warn"),
        },
        Bar {
            label: "空闲".into(),
            value: Some(summary.free as f64),
            tone: None,
        },
    ];
    let (dhcp_bars, dhcp_failures): (Vec<Bar>, u64) = match &dhcp {
        Some(counters) => {
            let bars = vec![
                Bar {
                    label: "discover".into(),
                    value: Some(counters.discover as f64),
                    tone: None,
                },
                Bar {
                    label: "request".into(),
                    value: Some(counters.request as f64),
                    tone: None,
                },
                Bar {
                    label: "offers".into(),
                    value: Some(counters.offers as f64),
                    tone: None,
                },
                Bar {
                    label: "acks".into(),
                    value: Some(counters.acks as f64),
                    tone: Some("success"),
                },
                Bar {
                    label: "naks".into(),
                    value: Some(counters.naks as f64),
                    tone: Some("warn"),
                },
                Bar {
                    label: "decline".into(),
                    value: Some(counters.decline as f64),
                    tone: Some("warn"),
                },
                Bar {
                    label: "other_server".into(),
                    value: Some(counters.other_server as f64),
                    tone: Some("warn"),
                },
                Bar {
                    label: "malformed".into(),
                    value: Some(counters.malformed as f64),
                    tone: Some("danger"),
                },
                Bar {
                    label: "lease_errors".into(),
                    value: Some(counters.lease_errors as f64),
                    tone: Some("danger"),
                },
                Bar {
                    label: "quarantined".into(),
                    value: Some(counters.quarantined as f64),
                    tone: Some("warn"),
                },
                Bar {
                    label: "silent".into(),
                    value: Some(counters.silent as f64),
                    tone: Some("warn"),
                },
            ];
            let failures = counters.naks
                + counters.decline
                + counters.other_server
                + counters.malformed
                + counters.lease_errors
                + counters.quarantined
                + counters.silent;
            (bars, failures)
        }
        None => (Vec::new(), 0),
    };
    let has_dhcp = !dhcp_bars.is_empty();
    let config_state = data
        .config
        .as_ref()
        .ok()
        .map(|config| config.state.clone())
        .unwrap_or_else(|| "未观察".into());
    let enabled = data.config.as_ref().ok().map(|config| config.enabled);
    let book_opened = data
        .status
        .as_ref()
        .ok()
        .and_then(|status| status.book_opened);
    let restored = data.status.as_ref().ok().and_then(|status| status.restored);
    let lan_state = data
        .status
        .as_ref()
        .ok()
        .map(|status| status.state.clone())
        .unwrap_or_else(|| "未观察".into());

    view! {
        <div class="lease-view">
            <div class="lease-first-screen">
                <section data-block="leases" data-q="leases" class="lease-table panel">
                    <div class="panel-head">
                        <h2>"租约"</h2>
                        <span class="badge-count">{leases.leases.len()}</span>
                        <span class="grow"></span>
                        <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| reload.update(|value| *value += 1)))>
                            {crate::icons::icon("refresh", 14)}"刷新"
                        </Button>
                    </div>
                    {if leases.leases.is_empty() {
                        view! { <span class="empty-inline">"没有租约"</span> }.into_view()
                    } else {
                        view! {
                            <div class="table-scroll scroll-x">
                                <table class="data-table compact" data-table>
                                    <caption class="sr-only">"当前租约"</caption>
                                    <thead><tr>
                                        <th scope="col">"地址"</th><th scope="col">"客户端"</th>
                                        <th scope="col">"主机名"</th><th scope="col">"状态"</th><th scope="col">"剩余"</th>
                                    </tr></thead>
                                    <tbody>
                                        {leases.leases.iter().map(|lease| view! {
                                            <tr data-lease-address=lease.address.clone() data-lease-client=lease.client.clone()>
                                                <th scope="row" class="mono">{lease.address.clone()}</th>
                                                <td class="mono">{lease.client.clone()}</td>
                                                <td>{lease.hostname.clone().unwrap_or_else(|| "未观察".into())}</td>
                                                <td>{state_word(&lease.state)}</td>
                                                <td class="number">{fmt::duration_secs(lease.seconds_remaining)}</td>
                                            </tr>
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        }.into_view()
                    }}
                    <div class="lease-open">
                        <span class="meta">"租约文件"</span>
                        <StatusGlyph l1=if leases.opened { "运行中" } else { "已停用" }.to_string() weak=Some(true)/>
                        <span class="meta">{if leases.opened { "已打开" } else { "未打开" }}</span>
                        {(!leases.enabled).then(|| view! { <Chip tone=Tone::Neutral>"LAN 未启用"</Chip> })}
                    </div>
                </section>

                <section data-block="pool" data-q="pool" class="lease-pool panel">
                    <div class="panel-head">
                        <h2>"地址池"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="lease-pool-kpis">
                        <span class="stat-inline"><span class="stat-value">{summary.bound}</span><span class="stat-label">"已分配"</span></span>
                        <span class="stat-inline"><span class="stat-value">{summary.capacity}</span><span class="stat-label">"容量"</span></span>
                        <span class="stat-inline"><span class="stat-value">{summary.free}</span><span class="stat-label">"空闲"</span></span>
                        <span class="stat-inline"><span class="stat-value">{summary.quarantined}</span><span class="stat-label">"隔离"</span></span>
                    </div>
                    <BarChart title="地址池占用" bars=pool_bars height=96
                        evidence=Some("observed".into())
                        aria_label=Some("地址池已分配/已提供/隔离/空闲".into())/>
                    <div class="lease-pool-meta">
                        <span class="meta">"池容量 " {pool_capacity}</span>
                        <span class="meta">"租期 " {fmt::duration_secs(lease_seconds)}</span>
                        <span class="meta">"提供期 " {fmt::duration_secs(offer_seconds)}</span>
                        {plan.as_ref().map(|plan| view! { <span class="meta mono">{format!("{} – {}", plan.pool_start, plan.pool_end)}</span> })}
                    </div>
                </section>

                <section data-block="dhcp-health" data-q="dhcp-health" class="lease-dhcp panel">
                    <div class="panel-head">
                        <h2>"DHCP 事务"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if has_dhcp {
                        view! {
                            <div class="stack tight">
                                <div class="lease-dhcp-kpis">
                                    <span class="stat-inline"><span class="stat-value">{dhcp_failures}</span><span class="stat-label">"失败类合计"</span></span>
                                    <span class="meta">"计数时点未观察"</span>
                                </div>
                                <BarChart title="DHCP 计数" bars=dhcp_bars height=96
                                    evidence=Some("observed".into())
                                    aria_label=Some("DHCP 各类事务计数".into())/>
                            </div>
                        }.into_view()
                    } else {
                        view! { <span class="empty-inline">"未观察"</span> }.into_view()
                    }}
                </section>

                <section data-block="persistence" data-q="persistence" class="lease-persistence panel">
                    <div class="panel-head">
                        <h2>"持久化"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="lease-persist-grid">
                        <div class="lease-persist-cell">
                            <span class="meta">"LAN 状态"</span>
                            <StatusGlyph l1=state_word(&lan_state) weak=Some(true)/>
                        </div>
                        <div class="lease-persist-cell">
                            <span class="meta">"配置"</span>
                            <span class="meta">{config_state.clone()}</span>
                            {enabled.map(|enabled| view! { <span class="meta">{if enabled { "已启用" } else { "未启用" }}</span> })}
                        </div>
                        <div class="lease-persist-cell">
                            <span class="meta">"租约账本"</span>
                            <span>{match book_opened { Some(true) => "已打开", Some(false) => "未打开", None => "未观察" }}</span>
                        </div>
                        <div class="lease-persist-cell">
                            <span class="meta">"重启后恢复"</span>
                            <span>{restored.map(|count| count.to_string()).unwrap_or_else(|| "未观察".into())}</span>
                        </div>
                    </div>
                    <div class="meta">"DHCP 事件钩子：无 API"</div>
                </section>
            </div>
        </div>
    }
}

// --- V-10 启动协调与交付 (gap) -----------------------------------------------

pub fn boot_view() -> impl IntoView {
    let view = view_meta::view("V-10").unwrap();
    let _app = expect_context::<App>();
    gap_page(
        view,
        view! {
            <div class="stack boot-view">
                <GapState status="设计未实现"
                    note="启动决策、relay/ProxyDHCP 与 TFTP 交付均无 API；下方为设计态结构，数值一律未观察。".into()/>
                <div class="boot-first-screen">
                    <section data-block="decision" data-q="decision">
                        <h2>"启动决策" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="step-chain" aria-label="启动决策阶段（设计态）">
                            {["请求到达", "身份识别", "策略匹配", "决策产生", "交付"].iter().enumerate().map(|(index, word)| view! {
                                <span class="step-node" data-state="unknown" data-index=index>
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*word}</span>
                                </span>
                            }).collect_view()}
                        </div>
                        <KeyValue rows=vec![
                            ("客户端", "未观察".into()),
                            ("决策", "未观察".into()),
                            ("原因", "未观察".into()),
                        ]/>
                    </section>
                    <section data-block="delivery" data-q="delivery">
                        <h2>"启动资料交付" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="table-scroll scroll-x">
                            <table class="data-table compact" data-table>
                                <caption class="sr-only">"启动交付阶段（设计态）"</caption>
                                <thead><tr><th scope="col">"阶段"</th><th scope="col">"结果"</th></tr></thead>
                                <tbody>
                                    {["response_build", "address_reply", "boot_decision", "delivery_attempt", "client_execution"].iter().map(|stage| view! {
                                        <tr><th scope="row" class="mono">{*stage}</th><td class="unobserved">"未观察"</td></tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                        <span class="meta">"服务器发出 ≠ 客户端收到"</span>
                    </section>
                    <section data-block="stages" data-q="stages">
                        <h2>"五类结果" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="boot-stages">
                            {["响应已构建", "地址已应答", "启动决策", "交付尝试", "客户端执行"].iter().map(|word| view! {
                                <div class="boot-stage">
                                    <span class="boot-stage-word">{*word}</span>
                                    <span class="unobserved">"未观察"</span>
                                </div>
                            }).collect_view()}
                        </div>
                    </section>
                    <section data-block="gaps" data-q="gaps">
                        <h2>"缺口" <EvidenceBadge evidence="illustrative"/></h2>
                        <ul class="net-gap-list">
                            {[
                                ("PXE / iPXE", "无 API"),
                                ("relay / ProxyDHCP", "无 API；relay 与 server 同接口即冲突"),
                                ("TFTP 交付", "无 API"),
                                ("BOOTP", "不支持，可诊断"),
                            ].iter().map(|(name, why)| view! {
                                <li><span>{*name}</span><span class="unobserved">{*why}</span></li>
                            }).collect_view()}
                        </ul>
                    </section>
                </div>
                <StateDesign/>
            </div>
        },
    )
}

// --- V-11 IPv6 前缀与 RA (gap) -----------------------------------------------

pub fn ipv6_view() -> impl IntoView {
    let view = view_meta::view("V-11").unwrap();
    let _app = expect_context::<App>();
    gap_page(
        view,
        view! {
            <div class="stack ipv6-view">
                <GapState status="设计未实现"
                    note="IPv6 前缀、RA、DHCPv6 均无 API；本视图为设计态，数值一律未观察。".into()/>
                <div class="ipv6-first-screen">
                    <section data-block="prefix" data-q="prefix">
                        <h2>"上游前缀" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="ipv6-prefix">
                            <div class="ipv6-prefix-row">
                                <span class="meta">"前缀"</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                            <div class="ipv6-prefix-row">
                                <span class="meta">"状态"</span>
                                <span class="unobserved">"等待前缀"</span>
                            </div>
                            <div class="ipv6-prefix-row">
                                <span class="meta">"DUID"</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        </div>
                        <div class="meta">"等待前缀时不伪造前缀"</div>
                    </section>
                    <section data-block="delegation" data-q="delegation">
                        <h2>"委派与寿命" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="ipv6-gates">
                            {["actual ≤ WAN 期望", "WAN 期望 ≤ LAN 计划"].iter().map(|gate| view! {
                                <div class="ipv6-gate"><span class="meta">{*gate}</span><span class="unobserved">"未观察"</span></div>
                            }).collect_view()}
                        </div>
                        <div class="table-scroll scroll-x">
                            <table class="data-table compact" data-table>
                                <caption class="sr-only">"RA 与 DHCPv6 选项（设计态）"</caption>
                                <thead><tr><th scope="col">"项"</th><th scope="col">"值"</th></tr></thead>
                                <tbody>
                                    {["RA M", "RA O", "RA A", "autonomous", "RDNSS", "DNSSL"].iter().map(|item| view! {
                                        <tr><th scope="row">{*item}</th><td class="unobserved">"未观察"</td></tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    </section>
                    <section data-block="lifetime" data-q="lifetime">
                        <h2>"撤销与换号" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="step-chain" aria-label="前缀生命周期（设计态）">
                            {["等待前缀", "容量不满足", "已规划待安装", "已发布", "撤销换号"].iter().enumerate().map(|(index, word)| view! {
                                <span class="step-node" data-state="unknown" data-index=index>
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*word}</span>
                                </span>
                            }).collect_view()}
                        </div>
                        <div class="meta">"撤销只能通过零寿命覆盖；RDNSS/DNSSL 寿命偏差需单独核对"</div>
                    </section>
                </div>
                <StateDesign/>
            </div>
        },
    )
}
