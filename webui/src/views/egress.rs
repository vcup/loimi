//! V-18 出口节点与协议链, V-19 分组、选择与健康, V-20 订阅与 provider.
//!
//! Data: /api/v1/proxy/status (runtime snapshot: running/paused/nodes/sessions/
//! traffic/probe counters/recent decisions/feeds), /api/v1/proxy/groups (group
//! membership, selected member, revision, override/invalid flags) and
//! /api/v1/proxy/subscriptions (list + revision). The proxy snapshot has no
//! captured_at, so no page-header freshness is claimed and counts are labelled
//! 计数时点未观察. Writes go through the gateway's expected_revision checks; a
//! revision conflict shows both revisions and never force-overwrites.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::evidence;
use crate::fmt;
use crate::models::{
    CheckRequest, GroupRow, GroupSelectRequest, ProxyGroups, ProxyStatus, RefreshRequest,
    SubscriptionDeleteRequest, SubscriptionList, SubscriptionPutRequest,
};
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use crate::write_policy;
use leptos::*;

fn tone_word(tone: Tone) -> &'static str {
    match tone {
        Tone::Success => "success",
        Tone::Warn => "warn",
        Tone::Danger => "danger",
        Tone::Info => "info",
        Tone::Neutral => "neutral",
    }
}

fn feed_state_word(state: Option<&str>, cached: Option<bool>) -> (&'static str, Tone) {
    match (state, cached) {
        (Some("fresh"), _) | (Some("updated"), _) => ("运行中", Tone::Success),
        (Some("stale"), _) => ("降级", Tone::Warn),
        (Some("failed"), _) => ("需恢复", Tone::Danger),
        (Some("loading") | Some("refreshing"), _) => ("交接中", Tone::Info),
        (Some("idle") | Some("pending"), _) => ("等待", Tone::Info),
        (Some(other), _) => {
            let (word, _) = evidence::l1(other);
            (word, Tone::Warn)
        }
        (None, Some(true)) => ("降级", Tone::Warn),
        (None, Some(false)) => ("未知", Tone::Warn),
        (None, None) => ("未知", Tone::Warn),
    }
}

fn group_override_tone(row: &GroupRow) -> Tone {
    match row.override_state() {
        ("已失效", _) => Tone::Danger,
        ("手动覆盖", _) => Tone::Info,
        _ => Tone::Neutral,
    }
}

fn decision_tone(action: &str, result: &str) -> Tone {
    match (action, result) {
        ("direct", "connected") | ("proxy", "connected") => Tone::Success,
        ("reject", "rejected") => Tone::Warn,
        (_, "failed") => Tone::Danger,
        _ => Tone::Neutral,
    }
}

/// Only render a decision row the gateway could have produced; unknown values
/// are dropped rather than echoed (they may contain private endpoints).
fn safe_decision(decision: &crate::models::Decision) -> bool {
    matches!(decision.network.as_str(), "tcp" | "udp")
        && matches!(decision.action.as_str(), "proxy" | "direct" | "reject")
        && matches!(
            decision.result.as_str(),
            "connected" | "failed" | "rejected"
        )
        && matches!(
            decision.domain_source.as_str(),
            "none" | "dns" | "sniff" | "fake_ip" | "ambiguous"
        )
}

fn safe_reason(reason: Option<&str>) -> Option<String> {
    let reason = reason?;
    const ALLOWED: [&str; 24] = [
        "ok",
        "direct",
        "rejected",
        "no_route",
        "no_node",
        "dial_failed",
        "handshake_failed",
        "timeout",
        "dns_failed",
        "dns_timeout",
        "blocked",
        "policy",
        "health",
        "probe",
        "dns_health",
        "quota",
        "expired",
        "unsupported",
        "invalid",
        "busy",
        "offline",
        "no_healthy_node",
        "tcp_failed",
        "udp_failed",
    ];
    ALLOWED
        .iter()
        .find(|allowed| **allowed == reason)
        .map(|allowed| (*allowed).to_string())
}

fn node_count(proxy: &Result<ProxyStatus, ApiFailure>) -> Option<u64> {
    proxy.as_ref().ok().map(|proxy| proxy.nodes)
}

// --- V-18 出口节点与协议链 ---------------------------------------------------

pub fn nodes_view() -> impl IntoView {
    let view = view_meta::view("V-18").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<NodeData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let (status, groups, subscriptions) = futures::join!(
                api::get::<ProxyStatus>("/api/v1/proxy/status"),
                api::get::<ProxyGroups>("/api/v1/proxy/groups"),
                api::get::<SubscriptionList>("/api/v1/proxy/subscriptions"),
            );
            let all_failed = status.is_err() && groups.is_err() && subscriptions.is_err();
            if all_failed {
                data.set(Some(Err(status.err().unwrap_or_else(ApiFailure::default))));
                return;
            }
            data.set(Some(Ok(NodeData {
                status,
                groups,
                subscriptions,
            })));
        });
    });
    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    move || {
        match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string() note=view.gap_note.to_string()>
                <Loading label="正在读取代理运行时" rows=4/>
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
            let empty = data
                .status
                .as_ref()
                .ok()
                .is_some_and(|status| status.nodes == 0 && status.subscriptions.is_empty())
                && data.groups.as_ref().ok().is_none_or(|groups| groups.groups.is_empty());
            view! {
                <ViewPage view=view state=if empty { "empty" } else { "ready" } evidence="observed".to_string()
                    note=view.gap_note.to_string()>
                    {nodes_ready(view, data, reload)}
                </ViewPage>
            }
            .into_view()
        }
    }
    }
}

#[derive(Clone)]
struct NodeData {
    status: Result<ProxyStatus, ApiFailure>,
    groups: Result<ProxyGroups, ApiFailure>,
    subscriptions: Result<SubscriptionList, ApiFailure>,
}

fn nodes_ready(
    view: &'static crate::view_meta::ViewMeta,
    data: NodeData,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let _ = view;
    let status = data.status.clone().ok();
    let groups = data.groups.clone().ok();
    let subscriptions = data.subscriptions.clone().ok();
    let rows: Vec<GroupRow> = groups
        .as_ref()
        .map(|groups| groups.groups.clone())
        .unwrap_or_default();
    let node_total = status.as_ref().map(|status| status.nodes).unwrap_or(0);
    let running = status.as_ref().is_some_and(|status| status.running);
    let paused = status.as_ref().is_some_and(|status| status.paused);
    let feeds: Vec<crate::models::FeedStatus> = status
        .as_ref()
        .map(|status| status.subscriptions.clone())
        .unwrap_or_default();
    let group_count = rows.len();
    let member_count: usize = rows.iter().map(|row| row.members.len()).sum();
    let override_count = rows.iter().filter(|row| row.override_state().1).count();
    let subscription_count = subscriptions
        .as_ref()
        .map(|list| list.subscriptions.len())
        .unwrap_or(0);
    let unavailable = status
        .as_ref()
        .and_then(|status| status.unavailable.as_ref());
    let (state_word, state_tone) = if unavailable.is_some() {
        ("不可用", Tone::Warn)
    } else if running && paused {
        ("已停用", Tone::Warn)
    } else if running {
        ("运行中", Tone::Success)
    } else if status.is_some() {
        ("已停用", Tone::Neutral)
    } else {
        ("未知", Tone::Warn)
    };
    let probe_success = status.as_ref().and_then(|status| status.probe_success);
    let probe_failure = status.as_ref().and_then(|status| status.probe_failure);
    let no_alive = status.as_ref().and_then(|status| status.no_alive);
    let dns_timeouts = status
        .as_ref()
        .and_then(|status| status.dns_health_timeouts);
    let last_dial = status
        .as_ref()
        .and_then(|status| status.last_dial_failure.clone());
    let endpoint_cache = status
        .as_ref()
        .and_then(|status| status.endpoint_cache.clone());
    let last_dial_text = last_dial
        .as_ref()
        .and_then(|value| value.get("reason").or_else(|| value.get("kind")))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let health_cells: Vec<(&'static str, String)> = vec![
        (
            "探测成功",
            probe_success
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "探测失败",
            probe_failure
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "无存活节点",
            no_alive
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "DNS 健康超时",
            dns_timeouts
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "最近拨号失败",
            last_dial_text.clone().unwrap_or_else(|| "未观察".into()),
        ),
        (
            "端点缓存",
            endpoint_cache
                .as_ref()
                .map(|cache| format!("命中 {} / 未命中 {}", cache.hits, cache.misses))
                .unwrap_or_else(|| "未观察".into()),
        ),
    ];
    let graph_nodes: Vec<crate::viz::layout::TopoNode> = {
        let mut nodes = Vec::new();
        for (feed_index, feed) in feeds.iter().enumerate() {
            nodes.push(crate::viz::layout::TopoNode {
                id: format!("feed-{}", feed.name),
                label: feed.name.clone(),
                layer: 0,
                kind: "subscription".into(),
                state: Some(
                    feed_state_word(feed.state.as_deref(), feed.cached)
                        .0
                        .to_string(),
                ),
            });
            let _ = feed_index;
        }
        for (index, row) in rows.iter().enumerate() {
            let id = format!("group-{}", index);
            nodes.push(crate::viz::layout::TopoNode {
                id: id.clone(),
                label: row.group.clone(),
                layer: 1,
                kind: "group".into(),
                state: row.selected.as_ref().map(|_| "运行中".to_string()),
            });
            if let Some(subscription) = &row.subscription {
                nodes.push(crate::viz::layout::TopoNode {
                    id: format!("sub-{subscription}"),
                    label: subscription.clone(),
                    layer: 0,
                    kind: "subscription".into(),
                    state: None,
                });
            }
            for (member_index, member) in row.members.iter().enumerate() {
                let member_id = format!("member-{index}-{member_index}");
                nodes.push(crate::viz::layout::TopoNode {
                    id: member_id.clone(),
                    label: member.clone(),
                    layer: 2,
                    kind: "node".into(),
                    state: (row.selected.as_deref() == Some(member.as_str()))
                        .then(|| "运行中".to_string()),
                });
            }
        }
        nodes
    };
    let graph_edges: Vec<crate::viz::layout::TopoEdge> = {
        let mut edges = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let group_id = format!("group-{index}");
            if let Some(subscription) = &row.subscription {
                edges.push(crate::viz::layout::TopoEdge {
                    from: format!("sub-{subscription}"),
                    to: group_id.clone(),
                    label: None,
                });
            }
            for (member_index, _) in row.members.iter().enumerate() {
                edges.push(crate::viz::layout::TopoEdge {
                    from: group_id.clone(),
                    to: format!("member-{index}-{member_index}"),
                    label: None,
                });
            }
        }
        edges
    };
    let has_graph = !graph_nodes.is_empty();

    view! {
        <div class="eg-view">
            <div class="eg-first-screen">
                <section data-block="nodes" data-q="nodes" class="panel">
                    <div class="panel-head">
                        <h2>"节点"</h2>
                        <span class="badge-count">{node_total}</span>
                        <span class="grow"></span>
                        <Chip tone=state_tone>{state_word}</Chip>
                        <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| reload.update(|value| *value += 1)))>
                            {crate::icons::icon("refresh", 14)}"刷新"
                        </Button>
                    </div>
                    <div class="row wrap">
                        <span class="stat-inline"><span class="stat-value">{node_total}</span><span class="stat-label">"节点"</span></span>
                        <span class="stat-inline"><span class="stat-value">{group_count}</span><span class="stat-label">"分组"</span></span>
                        <span class="stat-inline"><span class="stat-value">{member_count}</span><span class="stat-label">"成员"</span></span>
                        <span class="stat-inline"><span class="stat-value">{override_count}</span><span class="stat-label">"已失效覆盖"</span></span>
                        <span class="stat-inline"><span class="stat-value">{subscription_count}</span><span class="stat-label">"订阅"</span></span>
                        <span class="meta">"计数时点未观察"</span>
                    </div>
                    {if has_graph {
                        view! {
                            <TopologyGraph title="订阅 → 分组 → 节点" nodes=graph_nodes edges=graph_edges
                                evidence=Some("observed".into())
                                aria_label=Some("订阅、分组与成员节点的关系拓扑".into())
                                height=210/>
                        }.into_view()
                    } else {
                        view! { <span class="empty-inline">"没有分组或订阅"</span> }.into_view()
                    }}
                </section>

                <section data-block="chains" data-q="chains" class="panel">
                    <div class="panel-head">
                        <h2>"协议链"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="step-chain" aria-label="协议链阶段（设计态）">
                        {["客户端", "本地规则", "节点协议", "传输", "上游"].iter().enumerate().map(|(index, word)| view! {
                            <span class="step-node" data-state="unknown" data-index=index>
                                <span class="step-mark" aria-hidden="true"></span>
                                <span>{*word}</span>
                            </span>
                        }).collect_view()}
                    </div>
                    <ul class="eg-gap-list">
                        <li><span>"节点协议与传输参数"</span><span class="unobserved">"无 API"</span></li>
                        <li><span>"凭据引用"</span><span class="unobserved">"无 API"</span></li>
                        <li><span>"链跳详情"</span><span class="unobserved">"无 API"</span></li>
                    </ul>
                </section>

                <section data-block="health" data-q="health" class="panel">
                    <div class="panel-head">
                        <h2>"健康"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="eg-health-grid">
                        {health_cells.iter().map(|(label, value)| view! {
                            <div class="eg-health-cell">
                                <span class="meta">{*label}</span>
                                <span class="mono">{value.clone()}</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="meta">"计数时点未观察"</div>
                </section>

                <section data-block="gaps" data-q="gaps" class="panel">
                    <div class="panel-head">
                        <h2>"缺口"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <ul class="eg-gap-list">
                        {[
                            ("节点协议 / 传输调优", "无 API"),
                            ("凭据引用", "无 API"),
                            ("链跳与上游详情", "无 API"),
                        ].iter().map(|(name, why)| view! {
                            <li><span>{*name}</span><span class="unobserved">{*why}</span></li>
                        }).collect_view()}
                    </ul>
                </section>
            </div>
        </div>
    }
}

// --- V-19 分组、选择与健康 ---------------------------------------------------

pub fn groups_view() -> impl IntoView {
    let view = view_meta::view("V-19").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<GroupData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let busy = RwSignal::new(false);
    let notice = RwSignal::new(None::<(Tone, String)>);
    let probe = RwSignal::new(None::<(String, bool)>);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let (groups, status, subscriptions) = futures::join!(
                api::get::<ProxyGroups>("/api/v1/proxy/groups"),
                api::get::<ProxyStatus>("/api/v1/proxy/status"),
                api::get::<SubscriptionList>("/api/v1/proxy/subscriptions"),
            );
            let all_failed = groups.is_err() && status.is_err() && subscriptions.is_err();
            if all_failed {
                data.set(Some(Err(groups.err().unwrap_or_else(ApiFailure::default))));
                return;
            }
            data.set(Some(Ok(GroupData {
                groups,
                status,
                subscriptions,
            })));
        });
    });

    let select = Callback::new(
        move |(subscription, group, member, revision): (
            String,
            String,
            Option<String>,
            Option<u64>,
        )| {
            if busy.get_untracked() {
                return;
            }
            let Some(revision) = revision else {
                notice.set(Some((
                    Tone::Warn,
                    "revision 未观察：拒绝提交，先刷新。".into(),
                )));
                return;
            };
            if !write_policy::write_entry_allowed(app.viewport.get()) {
                notice.set(Some((
                    Tone::Warn,
                    write_policy::readonly_reason(app.viewport.get())
                        .unwrap_or("只读")
                        .to_string(),
                )));
                return;
            }
            busy.set(true);
            notice.set(None);
            spawn_local(async move {
                let request = GroupSelectRequest {
                    expected_revision: revision,
                    subscription: &subscription,
                    group: &group,
                    member: member.as_deref(),
                };
                let result: Result<ProxyGroups, ApiFailure> =
                    api::post("/api/v1/proxy/groups/select", request).await;
                busy.set(false);
                match result {
                    Ok(groups) => {
                        data.update(|current| {
                            if let Some(Ok(current)) = current {
                                current.groups = Ok(groups);
                            }
                        });
                        notice.set(Some((
                            Tone::Success,
                            if member.is_some() {
                                "已切换成员".into()
                            } else {
                                "已恢复自动选择".into()
                            },
                        )));
                    }
                    Err(failure) => {
                        let kind = failure.kind.as_deref().unwrap_or("");
                        let message = match kind {
                            "revision_conflict" => {
                                "节点组版本已变化，已刷新，请重新选择。".to_string()
                            }
                            "proxy_busy" => "代理正忙：稍后重试。".to_string(),
                            "proxy_offline" => "代理未运行：无法切换。".to_string(),
                            "proxy_storage" => "选择无法持久化：检查订阅存储。".to_string(),
                            _ => failure.summary(),
                        };
                        notice.set(Some((Tone::Danger, message)));
                        reload.update(|value| *value += 1);
                    }
                }
            });
        },
    );

    let check = Callback::new(move |(name, network): (String, &'static str)| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            let request = CheckRequest {
                name: &name,
                network,
            };
            let result = api::post_value(
                "/api/v1/proxy/check",
                &serde_json::to_value(&request).unwrap_or(serde_json::Value::Null),
            )
            .await;
            busy.set(false);
            match result {
                Ok(value) => {
                    let ok = value
                        .get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    probe.set(Some((name.clone(), ok)));
                    notice.set(Some((
                        if ok { Tone::Success } else { Tone::Danger },
                        format!("{} 探测：{}", name, if ok { "成功" } else { "失败" }),
                    )));
                }
                Err(failure) => {
                    let kind = failure.kind.as_deref().unwrap_or("");
                    let message = match kind {
                        "check_busy" => "探测并发已满：稍后重试。".to_string(),
                        "check_unavailable" => {
                            "节点检查不可用：代理未运行或节点不存在。".to_string()
                        }
                        "check_failed" => format!("{} 探测失败。", name),
                        _ => failure.summary(),
                    };
                    notice.set(Some((Tone::Danger, message)));
                }
            }
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取分组" rows=3/>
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
            let rows = data
                .groups
                .as_ref()
                .map(|groups| groups.groups.clone())
                .unwrap_or_default();
            let empty = rows.is_empty();
            view! {
                <ViewPage view=view state=if empty { "empty" } else { "ready" } evidence="observed".to_string()>
                    {groups_ready(app, data, rows, busy, notice, probe, select, check, reload)}
                </ViewPage>
            }
            .into_view()
        }
    }
}

#[derive(Clone)]
struct GroupData {
    groups: Result<ProxyGroups, ApiFailure>,
    status: Result<ProxyStatus, ApiFailure>,
    subscriptions: Result<SubscriptionList, ApiFailure>,
}

#[allow(clippy::too_many_arguments)]
fn groups_ready(
    app: App,
    data: GroupData,
    rows: Vec<GroupRow>,
    busy: RwSignal<bool>,
    notice: RwSignal<Option<(Tone, String)>>,
    probe: RwSignal<Option<(String, bool)>>,
    select: Callback<(String, String, Option<String>, Option<u64>)>,
    check: Callback<(String, &'static str)>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let status = data.status.clone().ok();
    let allowed = write_policy::write_entry_allowed(app.viewport.get());
    let readonly = write_policy::readonly_reason(app.viewport.get());
    let selected_group = rows.iter().find(|row| row.selected.is_some());
    let selected_text = selected_group
        .map(|row| format!("{}/{}", row.group, row.selected.clone().unwrap_or_default()))
        .unwrap_or_else(|| "未观察".into());
    let override_count = rows.iter().filter(|row| row.override_state().1).count();
    let invalid_count = rows
        .iter()
        .filter(|row| row.invalid.unwrap_or(false))
        .count();
    let total_members: usize = rows.iter().map(|row| row.members.len()).sum();
    let decisions: Vec<crate::models::Decision> = status
        .as_ref()
        .map(|status| {
            status
                .recent_decisions
                .iter()
                .filter(|decision| safe_decision(decision))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut sorted_decisions = decisions.clone();
    sorted_decisions.sort_by_key(|decision| std::cmp::Reverse(decision.sequence));
    sorted_decisions.truncate(8);
    let decisions_for_view = sorted_decisions.clone();
    let decisions_for_count = sorted_decisions.len();
    let probe_success = status.as_ref().and_then(|status| status.probe_success);
    let probe_failure = status.as_ref().and_then(|status| status.probe_failure);
    let no_alive = status.as_ref().and_then(|status| status.no_alive);
    let dns_timeouts = status
        .as_ref()
        .and_then(|status| status.dns_health_timeouts);
    let last_dial_text = status
        .as_ref()
        .and_then(|status| status.last_dial_failure.as_ref())
        .and_then(|value| value.get("reason").or_else(|| value.get("kind")))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let health_cells: Vec<(&'static str, String)> = vec![
        (
            "探测成功",
            probe_success
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "探测失败",
            probe_failure
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "无存活节点",
            no_alive
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "DNS 健康超时",
            dns_timeouts
                .map(|value| value.to_string())
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "最近拨号失败",
            last_dial_text.unwrap_or_else(|| "未观察".into()),
        ),
    ];
    let mut health_bars: Vec<Bar> = Vec::new();
    if let Some(value) = probe_success {
        health_bars.push(Bar {
            label: "探测成功".into(),
            value: Some(value as f64),
            tone: Some("success"),
        });
    }
    if let Some(value) = probe_failure {
        health_bars.push(Bar {
            label: "探测失败".into(),
            value: Some(value as f64),
            tone: Some("danger"),
        });
    }
    if let Some(value) = no_alive {
        health_bars.push(Bar {
            label: "无存活".into(),
            value: Some(value as f64),
            tone: Some("warn"),
        });
    }
    let has_health_bars = !health_bars.is_empty();
    let decision_timeline: Vec<crate::viz::layout::TimelineRow> = {
        let events: Vec<crate::viz::layout::TimelineEvent> = sorted_decisions
            .iter()
            .rev()
            .map(|decision| crate::viz::layout::TimelineEvent {
                t_ms: api::now_ms()
                    - (sorted_decisions
                        .last()
                        .map(|last| last.sequence)
                        .unwrap_or(0) as i64
                        - decision.sequence as i64)
                        .max(0)
                        * 1000,
                label: format!(
                    "{} {} {}",
                    decision.network, decision.action, decision.result
                ),
                state: Some(match decision_tone(&decision.action, &decision.result) {
                    Tone::Success => "success".into(),
                    Tone::Warn => "warn".into(),
                    Tone::Danger => "danger".into(),
                    _ => "neutral".into(),
                }),
            })
            .collect();
        if events.is_empty() {
            Vec::new()
        } else {
            vec![crate::viz::layout::TimelineRow {
                id: "decisions".into(),
                label: "最近决策".into(),
                events,
            }]
        }
    };
    let has_timeline = !decision_timeline.is_empty();
    let rows_for_switch = rows.clone();

    view! {
        <div class="eg-view">
            <div class="eg-first-screen">
                <section data-block="selection" data-q="selection" class="panel">
                    <div class="panel-head">
                        <h2>"选择"</h2>
                        <span class="grow"></span>
                        <Chip tone=Tone::Info>{format!("{} 组", rows.len())}</Chip>
                    </div>
                    <div class="row wrap">
                        <span class="meta">"当前选择"</span>
                        <strong class="mono">{selected_text}</strong>
                        <span class="meta">"手动覆盖 " {override_count}</span>
                        <span class="meta">"已失效 " {invalid_count}</span>
                        <span class="meta">"成员 " {total_members}</span>
                        <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| reload.update(|value| *value += 1)))>
                            {crate::icons::icon("refresh", 14)}"刷新"
                        </Button>
                    </div>
                    {move || notice.get().map(|(tone, message)| view! {
                        <div class="callout" data-tone=tone_word(tone) role="status">
                            <span class="break">{message}</span>
                        </div>
                    })}
                    {move || probe.get().map(|(name, ok)| view! {
                        <div class="callout" data-tone=if ok { "success" } else { "danger" } role="status">
                            <span>{format!("探测 {name}：{}", if ok { "成功" } else { "失败" })}</span>
                        </div>
                    })}
                    {(!allowed).then(|| view! {
                        <span class="meta" data-readonly-reason=readonly.unwrap_or("")>{readonly.unwrap_or("")}</span>
                    })}
                </section>

                <section data-block="health" data-q="health" class="panel">
                    <div class="panel-head">
                        <h2>"健康"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="eg-health-grid">
                        {health_cells.into_iter().map(|(label, value)| view! {
                            <div class="eg-health-cell">
                                <span class="meta">{label}</span>
                                <span class="mono">{value}</span>
                            </div>
                        }).collect_view()}
                    </div>
                    {if has_health_bars {
                        view! {
                            <BarChart title="探测计数" bars=health_bars unit=None height=72
                                evidence=Some("observed".into())
                                aria_label=Some("探测成功、失败与无存活计数".into())/>
                        }.into_view()
                    } else { ().into_view() }}
                    <div class="meta">"计数时点未观察"</div>
                </section>
                <section data-block="switch" data-q="switch" class="panel eg-switch">
                    <div class="panel-head">
                        <h2>"切换成员"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if rows_for_switch.is_empty() {
                        view! { <span class="empty-inline">"没有可选分组"</span> }.into_view()
                    } else {
                        view! {
                            <div class="stack">
                                {rows_for_switch.iter().enumerate().map(|(index, row)| {
                                    let subscription = row.subscription.clone().unwrap_or_default();
                                    let group = row.group.clone();
                                    let revision = row.revision;
                                    let (override_word, _invalid) = row.override_state();
                                    let selected_member = row.selected.clone();
                                    let members = row.members.clone();
                                    let expansion = row.expansion.clone();
                                    let probe_member = selected_member.clone().or_else(|| members.first().cloned());
                                    let probe_member_udp = probe_member.clone();
                                    let auto_subscription = subscription.clone();
                                    let auto_group = group.clone();
                                    view! {
                                        <div class="eg-group" data-group=format!("{}/{}", subscription, group)>
                                            <div class="eg-group-head">
                                                <strong class="mono">{format!("{}/{}", subscription, group)}</strong>
                                                <Chip tone=group_override_tone(row)>{override_word}</Chip>
                                                <span class="meta">"revision " {revision.map(|value| value.to_string()).unwrap_or_else(|| "未观察".into())}</span>
                                                {expansion.as_ref().map(|expansion| view! {
                                                    <span class="meta">{format!("显式 {} · 展开 {} · 去重 {} · 成员 {} · 默认 {}", expansion.explicit, expansion.expanded, expansion.duplicates, expansion.members, expansion.default_kind.clone().unwrap_or_else(|| "未观察".into()))}</span>
                                                })}
                                                <span class="grow"></span>
                                                <button type="button" class="button secondary" disabled=!allowed || busy.get()
                                                    on:click=move |_| {
                                                        select.call((auto_subscription.clone(), auto_group.clone(), None, revision));
                                                    }>"恢复自动"</button>
                                            </div>
                                            <div class="eg-members">
                                                {members.iter().map(|member| {
                                                    let is_selected = selected_member.as_deref() == Some(member.as_str());
                                                    let subscription = subscription.clone();
                                                    let group = group.clone();
                                                    let member_name = member.clone();
                                                    let _ = index;
                                                    view! {
                                                        <button type="button" class="eg-member" aria-pressed=if is_selected { "true" } else { "false" }
                                                            disabled=!allowed || busy.get()
                                                            on:click=move |_| {
                                                                select.call((subscription.clone(), group.clone(), Some(member_name.clone()), revision));
                                                            }>
                                                            {member.clone()}
                                                        </button>
                                                    }
                                                }).collect_view()}
                                            </div>
                                            <div class="row wrap">
                                                <button type="button" class="button ghost" disabled=busy.get()
                                                    on:click=move |_| {
                                                        if let Some(name) = probe_member.clone() {
                                                            check.call((name, "tcp"));
                                                        }
                                                    }>"探测 TCP"</button>
                                                <button type="button" class="button ghost" disabled=busy.get()
                                                    on:click=move |_| {
                                                        if let Some(name) = probe_member_udp.clone() {
                                                            check.call((name, "udp"));
                                                        }
                                                    }>"探测 UDP"</button>
                                            </div>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_view()
                    }}
                </section>
                <section data-block="decisions" data-q="decisions" class="panel">
                    <div class="panel-head">
                        <h2>"最近决策"</h2>
                        <span class="badge-count">{decisions_for_count}</span>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if sorted_decisions.is_empty() {
                        view! { <span class="empty-inline">"没有决策记录"</span> }.into_view()
                    } else {
                        view! {
                            <div class="eg-decisions">
                                {decisions_for_view.clone().into_iter().map(|decision| view! {
                                    <div class="eg-decision" data-decision=decision.sequence>
                                        <span class="mono">{format!("#{}", decision.sequence)}</span>
                                        <Chip tone=decision_tone(&decision.action, &decision.result)>{format!("{} / {}", decision.network, decision.action)}</Chip>
                                        <span class="meta">{decision.result.clone()}</span>
                                        <span class="meta">
                                            {safe_reason(decision.reason.as_deref()).unwrap_or_else(|| "未观察".into())}
                                            " · 尝试 " {decision.attempts}
                                            {decision.borrowed_dns_health.then_some(" · 借用 DNS 健康")}
                                        </span>
                                    </div>
                                }).collect_view()}
                            </div>
                        }.into_view()
                    }}
                    {if has_timeline {
                        view! { <Timeline title="决策时间线" rows=decision_timeline evidence=Some("observed".into())
                            aria_label=Some("最近决策时间线".into()) lane_height=22/> }.into_view()
                    } else { ().into_view() }}
                </section>
            </div>

        </div>
    }
}

// --- V-20 订阅与 provider ----------------------------------------------------

pub fn subscriptions_view() -> impl IntoView {
    let view = view_meta::view("V-20").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<SubData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let busy = RwSignal::new(false);
    let notice = RwSignal::new(None::<(Tone, String)>);
    let editing = RwSignal::new(false);
    let edit_name = RwSignal::new(String::new());
    let edit_fragment = RwSignal::new(String::new());
    let delete_armed = RwSignal::new(false);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let (list, status) = futures::join!(
                api::get::<SubscriptionList>("/api/v1/proxy/subscriptions"),
                api::get::<ProxyStatus>("/api/v1/proxy/status"),
            );
            if list.is_err() && status.is_err() {
                data.set(Some(Err(list.err().unwrap_or_else(ApiFailure::default))));
                return;
            }
            data.set(Some(Ok(SubData { list, status })));
        });
    });

    let refresh_feed = Callback::new(move |name: String| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            let request = RefreshRequest { name: &name };
            let result = api::post_value(
                "/api/v1/proxy/subscriptions/refresh",
                &serde_json::to_value(&request).unwrap_or(serde_json::Value::Null),
            )
            .await;
            busy.set(false);
            match result {
                Ok(_) => notice.set(Some((Tone::Info, "已排队刷新".into()))),
                Err(failure) => notice.set(Some((Tone::Danger, failure.summary()))),
            }
        });
    });

    let save = Callback::new(move |_| {
        if busy.get_untracked() {
            return;
        }
        let list = data
            .get_untracked()
            .and_then(|value| value.ok())
            .and_then(|value| value.list.ok());
        let Some(list) = list else {
            notice.set(Some((Tone::Warn, "订阅列表未读取：先刷新。".into())));
            return;
        };
        let name = edit_name.get_untracked().trim().to_string();
        let fragment = edit_fragment.get_untracked();
        if name.is_empty() || fragment.trim().is_empty() {
            notice.set(Some((Tone::Warn, "订阅名与片段均不能为空。".into())));
            return;
        }
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            let request = SubscriptionPutRequest {
                name: &name,
                expected_revision: &list.revision,
                fragment: &fragment,
            };
            let result = api::post_value(
                "/api/v1/proxy/subscriptions/put",
                &serde_json::to_value(&request).unwrap_or(serde_json::Value::Null),
            )
            .await;
            busy.set(false);
            match result {
                Ok(_) => {
                    notice.set(Some((Tone::Success, "已保存订阅".into())));
                    editing.set(false);
                    reload.update(|value| *value += 1);
                }
                Err(failure) => {
                    let message = match failure.status {
                        Some(403) => "本机未开放订阅管理".to_string(),
                        Some(409) => "配置版本已变化：已重新读取，请再保存。".to_string(),
                        _ => failure.summary(),
                    };
                    notice.set(Some((Tone::Danger, message)));
                    if failure.status == Some(409) {
                        reload.update(|value| *value += 1);
                    }
                }
            }
        });
    });

    let remove = Callback::new(move |_| {
        if busy.get_untracked() {
            return;
        }
        let list = data
            .get_untracked()
            .and_then(|value| value.ok())
            .and_then(|value| value.list.ok());
        let Some(list) = list else {
            return;
        };
        let name = edit_name.get_untracked().trim().to_string();
        if name.is_empty() {
            notice.set(Some((Tone::Warn, "填写要删除的订阅名。".into())));
            return;
        }
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            let request = SubscriptionDeleteRequest {
                name: &name,
                expected_revision: &list.revision,
            };
            let result = api::post_value(
                "/api/v1/proxy/subscriptions/delete",
                &serde_json::to_value(&request).unwrap_or(serde_json::Value::Null),
            )
            .await;
            busy.set(false);
            delete_armed.set(false);
            match result {
                Ok(_) => {
                    notice.set(Some((Tone::Success, "已删除订阅".into())));
                    editing.set(false);
                    reload.update(|value| *value += 1);
                }
                Err(failure) => {
                    let message = match failure.status {
                        Some(403) => "本机未开放订阅管理".to_string(),
                        Some(409) => "配置版本已变化：已重新读取，请再删除。".to_string(),
                        _ => failure.summary(),
                    };
                    notice.set(Some((Tone::Danger, message)));
                    if failure.status == Some(409) {
                        reload.update(|value| *value += 1);
                    }
                }
            }
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取订阅" rows=3/>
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
            let forbidden = data
                .list
                .as_ref()
                .err()
                .is_some_and(|failure| failure.status == Some(403));
            let empty = data
                .list
                .as_ref()
                .ok()
                .is_some_and(|list| list.subscriptions.is_empty())
                && data
                    .status
                    .as_ref()
                    .ok()
                    .is_none_or(|status| status.subscriptions.is_empty());
            let state = if forbidden {
                "ready"
            } else if empty {
                "empty"
            } else {
                "ready"
            };
            view! {
                <ViewPage view=view state=state evidence="observed".to_string()>
                    {subs_ready(app, data, busy, notice, editing, edit_name, edit_fragment, delete_armed, refresh_feed, save, remove, reload, forbidden)}
                </ViewPage>
            }
            .into_view()
        }
    }
}

#[derive(Clone)]
struct SubData {
    list: Result<SubscriptionList, ApiFailure>,
    status: Result<ProxyStatus, ApiFailure>,
}

#[allow(clippy::too_many_arguments)]
fn subs_ready(
    app: App,
    data: SubData,
    busy: RwSignal<bool>,
    notice: RwSignal<Option<(Tone, String)>>,
    editing: RwSignal<bool>,
    edit_name: RwSignal<String>,
    edit_fragment: RwSignal<String>,
    delete_armed: RwSignal<bool>,
    refresh_feed: Callback<String>,
    save: Callback<()>,
    remove: Callback<()>,
    reload: RwSignal<u32>,
    forbidden: bool,
) -> impl IntoView {
    let status = data.status.clone().ok();
    let list = data.list.clone().ok();
    let feeds: Vec<crate::models::FeedStatus> = status
        .as_ref()
        .map(|status| status.subscriptions.clone())
        .unwrap_or_default();
    let names: Vec<String> = list
        .as_ref()
        .map(|list| list.subscriptions.clone())
        .unwrap_or_default();
    let revision = list
        .as_ref()
        .map(|list| list.revision.clone())
        .unwrap_or_default();
    let allowed = write_policy::write_entry_allowed(app.viewport.get());
    let readonly = write_policy::readonly_reason(app.viewport.get());
    let mut total_nodes = 0u64;
    for feed in &feeds {
        total_nodes += feed.node_count().unwrap_or(0);
    }
    let stale_count = feeds
        .iter()
        .filter(|feed| matches!(feed.state.as_deref(), Some("stale" | "failed")))
        .count();
    let fallback_feeds: Vec<&crate::models::FeedStatus> = feeds
        .iter()
        .filter(|feed| {
            feed.cached == Some(true)
                || matches!(feed.state.as_deref(), Some("stale" | "failed"))
                || feed.persisted_revision.is_some_and(|persisted| {
                    feed.content_revision
                        .is_some_and(|content| persisted != content)
                })
        })
        .collect();
    let has_fallback = !fallback_feeds.is_empty();
    let refresh_attempts: u64 = feeds.iter().filter_map(|feed| feed.refresh_attempts).sum();
    let editable = !forbidden && allowed;
    let revision_text = if revision.is_empty() {
        "未观察".to_string()
    } else {
        revision.clone()
    };
    let editing_now = editing.get();
    let feeds_for_refresh = feeds.clone();
    let delete_now = delete_armed.get();
    let feed_rows: Vec<Vec<String>> = feeds
        .iter()
        .map(|feed| {
            let outcome = feed.refresh_outcome();
            let (parsed, rejected, candidate, published, persisted) = outcome
                .as_ref()
                .map(|outcome| {
                    (
                        outcome
                            .parsed_nodes
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "未观察".into()),
                        outcome
                            .rejected_nodes
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "未观察".into()),
                        outcome
                            .candidate_nodes
                            .map(|value| value.to_string())
                            .unwrap_or_else(|| "未观察".into()),
                        if outcome.published {
                            "是".to_string()
                        } else {
                            "否".to_string()
                        },
                        outcome
                            .persisted
                            .map(|value| {
                                if value {
                                    "是".to_string()
                                } else {
                                    "否".to_string()
                                }
                            })
                            .unwrap_or_else(|| "未观察".into()),
                    )
                })
                .unwrap_or_else(|| {
                    (
                        "未观察".into(),
                        "未观察".into(),
                        "未观察".into(),
                        "未观察".into(),
                        "未观察".into(),
                    )
                });
            vec![
                feed.name.clone(),
                feed.node_count()
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "未观察".into()),
                parsed,
                rejected,
                candidate,
                published,
                persisted,
                feed_state_word(feed.state.as_deref(), feed.cached)
                    .0
                    .to_string(),
            ]
        })
        .collect();

    view! {
        <div class="eg-view">
            <div class="eg-first-screen">
                <section data-block="content" data-q="content" class="panel">
                    <div class="panel-head">
                        <h2>"订阅内容"</h2>
                        <span class="badge-count">{names.len()}</span>
                        <span class="grow"></span>
                        <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| reload.update(|value| *value += 1)))>
                            {crate::icons::icon("refresh", 14)}"刷新"
                        </Button>
                    </div>
                    <div class="row wrap">
                        <span class="stat-inline"><span class="stat-value">{feeds.len()}</span><span class="stat-label">"数据源"</span></span>
                        <span class="stat-inline"><span class="stat-value">{total_nodes}</span><span class="stat-label">"节点"</span></span>
                        <span class="stat-inline"><span class="stat-value">{stale_count}</span><span class="stat-label">"旧内容"</span></span>
                        <span class="meta">"revision " <span class="mono">{revision_text.clone()}</span></span>
                        <span class="meta">"计数时点未观察"</span>
                    </div>
                    {if feeds.is_empty() {
                        view! { <span class="empty-inline">"没有订阅数据源"</span> }.into_view()
                    } else {
                        view! {
                            <div class="table-scroll scroll-x">
                                <table class="data-table compact" data-table>
                                    <caption class="sr-only">"订阅数据源"</caption>
                                    <thead><tr>
                                        <th scope="col">"名称"</th><th scope="col">"节点"</th><th scope="col">"解析"</th>
                                        <th scope="col">"拒绝"</th><th scope="col">"候选"</th><th scope="col">"已发布"</th>
                                        <th scope="col">"已持久化"</th><th scope="col">"状态"</th>
                                    </tr></thead>
                                    <tbody>
                                        {feed_rows.into_iter().map(|row| view! {
                                            <tr>
                                                {row.into_iter().enumerate().map(|(index, cell)| {
                                                    if index == 0 {
                                                        view! { <th scope="row" class="mono">{cell}</th> }.into_view()
                                                    } else {
                                                        view! { <td>{cell}</td> }.into_view()
                                                    }
                                                }).collect_view()}
                                            </tr>
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        }.into_view()
                    }}
                </section>

                <section data-block="fallback" data-q="fallback" class="panel">
                    <div class="panel-head">
                        <h2>"旧内容回退"</h2>
                        <span class="badge-count">{fallback_feeds.len()}</span>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if !has_fallback {
                        view! { <span class="empty-inline">"没有使用旧内容的数据源"</span> }.into_view()
                    } else {
                        view! {
                            <div class="stack tight">
                                {fallback_feeds.iter().map(|feed| view! {
                                    <div class="eg-feed">
                                        <div class="eg-feed-head">
                                            <strong class="mono">{feed.name.clone()}</strong>
                                            <Chip tone=feed_state_word(feed.state.as_deref(), feed.cached).1>{"服务旧内容"}</Chip>
                                            {feed.fetched_at_rfc3339().map(|at| view! { <RelativeTime at=at/> })}
                                        </div>
                                        <div class="eg-feed-facts">
                                            <span class="meta">"content_revision " <span class="mono">{feed.content_revision.map(|value| value.to_string()).unwrap_or_else(|| "未观察".into())}</span></span>
                                            <span class="meta">"persisted_revision " <span class="mono">{feed.persisted_revision.map(|value| value.to_string()).unwrap_or_else(|| "未观察".into())}</span></span>
                                            <span class="meta">"cached " {feed.cached.map(|value| if value { "是" } else { "否" }).unwrap_or("未观察")}</span>
                                        </div>
                                    </div>
                                }).collect_view()}
                            </div>
                        }.into_view()
                    }}
                </section>
                <section data-block="refresh" data-q="refresh" class="panel">
                    <div class="panel-head">
                        <h2>"刷新与账户"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="row wrap">
                        <span class="stat-inline"><span class="stat-value">{refresh_attempts}</span><span class="stat-label">"刷新尝试"</span></span>
                        {status.as_ref().and_then(|status| status.running.then_some(())).map(|_| view! { <Chip tone=Tone::Success>"运行中"</Chip> })}
                        {status.as_ref().and_then(|status| status.unavailable.as_ref()).map(|unavailable| view! {
                            <Chip tone=Tone::Warn>"不可用"</Chip>
                            <span class="meta">{unavailable.reason.clone()}: {unavailable.error.clone()}</span>
                        })}
                        {(!status.as_ref().is_some_and(|status| status.running)
                            && !status.as_ref().is_some_and(|status| status.unavailable.is_some())).then(|| view! { <Chip tone=Tone::Neutral>"已停用"</Chip> })}
                    </div>
                    {if feeds.is_empty() {
                        view! { <span class="empty-inline">"没有数据源"</span> }.into_view()
                    } else {
                        view! {
                            <div class="stack">
                                {feeds_for_refresh.clone().into_iter().map(|feed| {
                                    let name = feed.name.clone();
                                    let (feed_word, feed_tone) = feed_state_word(feed.state.as_deref(), feed.cached);
                                    let account = feed.account.clone();
                                    let remaining = account
                                        .as_ref()
                                        .and_then(|account| account.get("remaining_bytes"))
                                        .and_then(serde_json::Value::as_u64)
                                        .map(fmt::bytes);
                                    let expired = account
                                        .as_ref()
                                        .and_then(|account| account.get("expired"))
                                        .and_then(serde_json::Value::as_bool);
                                    let expires = account
                                        .as_ref()
                                        .and_then(|account| account.get("expires_date"))
                                        .and_then(serde_json::Value::as_str)
                                        .map(str::to_string);
                                    let profile = feed.profile.clone();
                                    let dns_declared = feed.dns_declared.clone();
                                    let target = name.clone();
                                    view! {
                                        <div class="eg-feed" data-feed=name.clone()>
                                            <div class="eg-feed-head">
                                                <strong class="mono">{name.clone()}</strong>
                                                <Chip tone=feed_tone>{feed_word}</Chip>
                                                <span class="grow"></span>
                                                <button type="button" class="button secondary" disabled=busy.get()
                                                    on:click=move |_| refresh_feed.call(target.clone())>"刷新"</button>
                                            </div>
                                            <div class="eg-feed-facts">
                                                <span class="meta">"间隔 " {feed.interval_secs.map(fmt::duration_secs).unwrap_or_else(|| "未观察".into())}</span>
                                                <span class="meta">"上次错误 " <span class="mono">{feed.last_error.clone().unwrap_or_else(|| "无".into())}</span></span>
                                                <span class="meta">"HTTP " {feed.last_http_status.map(|value| value.to_string()).unwrap_or_else(|| "未观察".into())}</span>
                                                <span class="meta">"账户封禁 " {feed.account_blocked.map(|value| if value { "是" } else { "否" }).unwrap_or("未观察")}</span>
                                                <span class="meta">"剩余 " {remaining.unwrap_or_else(|| "未观察".into())}</span>
                                                <span class="meta">"过期 " {expired.map(|value| if value { "是" } else { "否" }).unwrap_or("未观察")}</span>
                                                <span class="meta">"到期日 " {expires.unwrap_or_else(|| "未观察".into())}</span>
                                                {feed.fetched_at_rfc3339().map(|at| view! { <RelativeTime at=at/> })}
                                            </div>
                                            {profile.map(|profile| view! {
                                                <span class="meta">"profile " <span class="mono">{profile.to_string()}</span></span>
                                            })}
                                            {dns_declared.map(|dns| view! {
                                                <span class="meta">"dns_declared " <span class="mono">{dns.to_string()}</span></span>
                                            })}
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_view()
                    }}
                </section>

                <section data-block="writable" data-q="writable" class="panel">
                    <div class="panel-head">
                        <h2>"订阅写入"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if forbidden {
                        view! {
                            <Notice tone=Tone::Warn title=Some("本机未开放订阅管理".into())>
                                "订阅列表返回 403；本页不提供写入口。"
                            </Notice>
                        }.into_view()
                    } else {
                        view! {
                            <div class="stack">
                                {move || notice.get().map(|(tone, message)| view! {
                                    <div class="callout" data-tone=tone_word(tone) role="status">
                                        <span class="break">{message}</span>
                                    </div>
                                })}
                                <div class="row wrap">
                                    <span class="meta">"列表 revision " <span class="mono">{revision_text.clone()}</span></span>
                                    <Button kind=ButtonKind::Secondary on_click=Some(Callback::new(move |_| {
                                        editing.set(true);
                                        delete_armed.set(false);
                                    }))>"编辑订阅"</Button>
                                    {(!allowed).then(|| view! {
                                        <span class="meta" data-readonly-reason=readonly.unwrap_or("")>{readonly.unwrap_or("")}</span>
                                    })}
                                </div>
                                {editing_now.then(|| view! {
                                    <div class="eg-sub-editor">
                                        <div class="field">
                                            <label for="sub-name">"订阅名"</label>
                                            <input id="sub-name" name="name" type="text" autocomplete="off"
                                                prop:value=edit_name
                                                on:input=move |event| edit_name.set(event_target_value(&event))/>
                                        </div>
                                        <div class="field">
                                            <label for="sub-fragment">"KDL 片段"</label>
                                            <textarea id="sub-fragment" name="fragment" rows="8"
                                                prop:value=edit_fragment
                                                on:input=move |event| edit_fragment.set(event_target_value(&event))></textarea>
                                        </div>
                                        <div class="eg-sub-actions">
                                            <button type="button" class="button primary" disabled=!editable || busy.get()
                                                on:click=move |_| save.call(())>"保存订阅"</button>
                                            <button type="button" class="button secondary" disabled=!editable || busy.get()
                                                on:click=move |_| {
                                                    if delete_now {
                                                        remove.call(());
                                                    } else {
                                                        delete_armed.set(true);
                                                    }
                                                }>{if delete_now { "确认删除" } else { "删除订阅" }}</button>
                                            <button type="button" class="button ghost" on:click=move |_| {
                                                editing.set(false);
                                                delete_armed.set(false);
                                            }>"取消"</button>
                                            {(!allowed).then(|| view! {
                                                <span class="meta" data-readonly-reason=readonly.unwrap_or("")>{readonly.unwrap_or("")}</span>
                                            })}
                                        </div>
                                    </div>
                                })}
                            </div>
                        }.into_view()
                    }}
                </section>
            </div>

        </div>
    }
}
