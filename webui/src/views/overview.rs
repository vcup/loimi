//! V-05 待处置队列 — the operator's first screen.
//!
//! Five sources are read independently: gateway status, the observability
//! overview (sampler/block evidence), the operations ledger, the LAN service and
//! the proxy runtime. A source that fails is named as 无法获取, never treated as
//! "nothing to do"; an attention item is derived from a real field, never from a
//! score.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::evidence;
use crate::fmt;
use crate::models::{LanStatus, OperationsReply, ProxyStatus, Status};
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use crate::viz::layout::{TimelineEvent, TimelineRow};
use leptos::*;

#[derive(Clone)]
struct OverviewData {
    status: Result<Status, ApiFailure>,
    overview: Result<serde_json::Value, ApiFailure>,
    operations: Result<OperationsReply, ApiFailure>,
    lan: Result<LanStatus, ApiFailure>,
    proxy: Result<ProxyStatus, ApiFailure>,
}

#[derive(Clone)]
struct AttentionItem {
    tone: Tone,
    word: &'static str,
    title: String,
    detail: String,
    href: Option<String>,
}

fn tone_word(tone: Tone) -> &'static str {
    match tone {
        Tone::Success => "success",
        Tone::Warn => "warn",
        Tone::Danger => "danger",
        Tone::Info => "info",
        Tone::Neutral => "neutral",
    }
}

fn phase_word(phase: &str) -> (&'static str, Tone) {
    match phase {
        "applied" | "succeeded" | "completed" => ("运行中", Tone::Success),
        "needs_recovery" => ("需恢复", Tone::Danger),
        "unknown" => ("未知", Tone::Warn),
        "failed" => ("降级", Tone::Danger),
        "planned" | "pending" | "queued" => ("等待批准", Tone::Info),
        "executing" | "applying" | "in_progress" => ("交接中", Tone::Info),
        "compensated" | "rolled_back" | "cancelled" => ("已停用", Tone::Neutral),
        other => {
            let (word, _) = evidence::l1(other);
            (word, Tone::Neutral)
        }
    }
}

fn attention_items(data: &OverviewData) -> (Vec<AttentionItem>, Vec<&'static str>) {
    let mut items = Vec::new();
    let mut failed = Vec::new();
    match &data.operations {
        Ok(reply) => {
            for row in &reply.operations {
                let phase = row.phase.as_deref().unwrap_or("");
                let id = row.id().unwrap_or("未观察").to_string();
                match phase {
                    "needs_recovery" => items.push(AttentionItem {
                        tone: Tone::Danger,
                        word: "需恢复",
                        title: format!("操作 {id} 需恢复"),
                        detail: format!(
                            "{} → {}",
                            row.action.clone().unwrap_or_else(|| "未观察".into()),
                            row.target.clone().unwrap_or_else(|| "未观察".into())
                        ),
                        href: Some(format!("/runtime/operations/{id}")),
                    }),
                    "unknown" => items.push(AttentionItem {
                        tone: Tone::Warn,
                        word: "未知",
                        title: format!("操作 {id} 结果未知"),
                        detail: "按 idempotency key 重查，不重试".into(),
                        href: Some(format!("/runtime/operations/{id}")),
                    }),
                    "failed" => items.push(AttentionItem {
                        tone: Tone::Danger,
                        word: "降级",
                        title: format!("操作 {id} 失败"),
                        detail: row.error.clone().unwrap_or_else(|| "失败原因未观察".into()),
                        href: Some(format!("/runtime/operations/{id}")),
                    }),
                    _ => {}
                }
            }
        }
        Err(_) => failed.push("operations"),
    }
    match &data.status {
        Ok(status) => {
            for component in status.components.iter().flatten() {
                let (word, _) = evidence::l1(&component.state);
                if evidence::is_attention(&component.state) || word == "未知" {
                    items.push(AttentionItem {
                        tone: if word == "降级" || word == "需恢复" {
                            Tone::Danger
                        } else {
                            Tone::Warn
                        },
                        word,
                        title: component.name.clone(),
                        detail: if component.reason.is_empty() {
                            "原因未观察".into()
                        } else {
                            component.reason.clone()
                        },
                        href: None,
                    });
                }
            }
        }
        Err(_) => failed.push("status"),
    }
    match &data.lan {
        Ok(lan) => {
            if lan.state == "需恢复" {
                items.push(AttentionItem {
                    tone: Tone::Danger,
                    word: "需恢复",
                    title: "LAN 服务".into(),
                    detail: if lan.reason.is_empty() {
                        "原因未观察".into()
                    } else {
                        lan.reason.clone()
                    },
                    href: Some("/network/leases".into()),
                });
            }
        }
        Err(_) => failed.push("lan"),
    }
    match &data.proxy {
        Ok(proxy) => {
            if proxy.running && proxy.paused {
                items.push(AttentionItem {
                    tone: Tone::Warn,
                    word: "已停用",
                    title: "代理已暂停".into(),
                    detail: format!("{} 个节点", proxy.nodes),
                    href: Some("/egress/nodes".into()),
                });
            }
        }
        Err(_) => failed.push("proxy"),
    }
    if data.overview.is_err() {
        failed.push("overview");
    }
    (items, failed)
}

fn status_state(status: &Result<Status, ApiFailure>) -> &'static str {
    match status {
        Ok(status) if status.captured_at.is_empty() => "尚未核查",
        Ok(_) => "运行中",
        Err(_) => "需恢复",
    }
}

fn lan_state(lan: &Result<LanStatus, ApiFailure>) -> String {
    match lan {
        Ok(lan) => evidence::l1(&lan.state).0.to_string(),
        Err(_) => "未知".into(),
    }
}

fn proxy_state(proxy: &Result<ProxyStatus, ApiFailure>) -> (&'static str, String) {
    match proxy {
        Ok(proxy) if proxy.unavailable.is_some() => ("不可用", "代理冲突，网关继续运行".into()),
        Ok(proxy) if proxy.running && !proxy.paused => ("运行中", format!("{} 节点", proxy.nodes)),
        Ok(proxy) if proxy.running => ("已停用", "已暂停".into()),
        Ok(_) => ("已停用", "未运行".into()),
        Err(_) => ("未知", "无法获取".into()),
    }
}

fn overview_block<'a>(
    overview: &'a Result<serde_json::Value, ApiFailure>,
    key: &str,
) -> Option<&'a serde_json::Value> {
    overview.as_ref().ok()?.get("blocks")?.get(key)
}

fn block_evidence(block: Option<&serde_json::Value>) -> &'static str {
    match block
        .and_then(|block| block.get("evidence"))
        .and_then(serde_json::Value::as_str)
    {
        Some("observed") => "运行中",
        Some(_) => "降级",
        None => "尚未核查",
    }
}

fn block_reason(block: Option<&serde_json::Value>) -> Option<String> {
    block
        .and_then(|block| block.get("reason"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

pub fn overview_view() -> impl IntoView {
    let view = view_meta::view("V-05").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<OverviewData, ApiFailure>>);
    let reload = RwSignal::new(0u32);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let (status, overview, operations, lan, proxy) = futures::join!(
                api::get::<Status>("/api/v1/status"),
                api::get_value("/api/v1/observability/overview"),
                api::get::<OperationsReply>("/api/v1/operations?limit=8"),
                api::get::<LanStatus>("/api/v1/lan/status"),
                api::get::<ProxyStatus>("/api/v1/proxy/status"),
            );
            let all_failed = status.is_err()
                && overview.is_err()
                && operations.is_err()
                && lan.is_err()
                && proxy.is_err();
            if all_failed {
                let failure = status.err().unwrap_or_else(ApiFailure::default);
                data.set(Some(Err(failure)));
                return;
            }
            data.set(Some(Ok(OverviewData {
                status,
                overview,
                operations,
                lan,
                proxy,
            })));
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取网关状态" rows=4/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(data)) => ready_view(view, app, data, reload).into_view(),
    }
}

fn ready_view(
    view: &'static crate::view_meta::ViewMeta,
    app: App,
    data: OverviewData,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let (attention, failed_sources) = attention_items(&data);
    let attention_count = attention.len();
    let captured = data
        .status
        .as_ref()
        .map(|status| status.captured_at.clone())
        .unwrap_or_default();
    let stale = fmt::parse_rfc3339_ms(&captured).is_some_and(|at| api::now_ms() - at > 60_000);
    let retry = Callback::new(move |_| reload.update(|value| *value += 1));

    // Pulse glyphs.
    let gateway_word = status_state(&data.status);
    let proxy_word = proxy_state(&data.proxy).0;
    let proxy_detail = proxy_state(&data.proxy).1;
    let lan_word = lan_state(&data.lan);
    let dns_block = overview_block(&data.overview, "dns").cloned();
    let dns_word = block_evidence(dns_block.as_ref());
    let sampler_block = overview_block(&data.overview, "sampler").cloned();
    let sampler_word = block_evidence(sampler_block.as_ref());
    let sampler_detail = sampler_block
        .as_ref()
        .and_then(|block| block.get("samples"))
        .and_then(serde_json::Value::as_u64)
        .map(|samples| format!("{samples} 样本"))
        .unwrap_or_else(|| "样本未观察".into());
    let network_word = match &data.status {
        Ok(status) => match &status.network {
            Some(network) if network.up_count > 0 => "运行中",
            Some(_) => "已停用",
            None => "尚未核查",
        },
        Err(_) => "需恢复",
    };
    let (tcp_sessions, udp_sessions, nodes) = match &data.proxy {
        Ok(proxy) => (proxy.tcp_sessions, proxy.udp_sessions, proxy.nodes),
        Err(_) => (0, 0, 0),
    };

    // Last change: newest operations first.
    let mut ops: Vec<crate::models::OperationRow> = data
        .operations
        .as_ref()
        .map(|reply| reply.operations.clone())
        .unwrap_or_default();
    ops.sort_by(|left, right| right.created_at.cmp(&left.created_at));
    let latest = ops.first().cloned();
    let operations_meta = match &data.operations {
        Ok(reply) => format!(
            "{} 条 · limit {}",
            reply.total.unwrap_or(reply.operations.len() as u64),
            reply.limit.unwrap_or(0)
        ),
        Err(_) => "无法获取".into(),
    };
    let history_events: Vec<TimelineEvent> = ops
        .iter()
        .rev()
        .filter_map(|row| {
            let created = row.created_at.as_deref()?;
            let t_ms = fmt::parse_rfc3339_ms(created)?;
            let (word, tone) = phase_word(row.phase.as_deref().unwrap_or(""));
            Some(TimelineEvent {
                t_ms,
                label: format!(
                    "{} · {}",
                    row.action.clone().unwrap_or_else(|| "未观察".into()),
                    word
                ),
                state: Some(
                    match tone {
                        Tone::Success => "success",
                        Tone::Warn => "warn",
                        Tone::Danger => "danger",
                        Tone::Info => "info",
                        Tone::Neutral => "neutral",
                    }
                    .into(),
                ),
            })
        })
        .collect();
    let has_history = !history_events.is_empty();
    let history_rows = vec![TimelineRow {
        id: "ops".into(),
        label: "变更".into(),
        events: history_events,
    }];

    // Freshness: unobserved overview blocks and failed sources.
    let mut unobserved_blocks: Vec<(String, String)> = Vec::new();
    if let Ok(overview) = &data.overview
        && let Some(blocks) = overview
            .get("blocks")
            .and_then(serde_json::Value::as_object)
    {
        for (name, block) in blocks {
            let evidence_word = block
                .get("evidence")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            if evidence_word != "observed" {
                unobserved_blocks.push((
                    name.clone(),
                    block
                        .get("reason")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unobserved")
                        .to_string(),
                ));
            }
        }
    }
    let source_names: Vec<(&'static str, &'static str)> = vec![
        ("status", "网关状态"),
        ("overview", "观测概览"),
        ("operations", "操作账本"),
        ("lan", "LAN"),
        ("proxy", "代理"),
    ];
    let failed_rows: Vec<(String, String)> = failed_sources
        .iter()
        .map(|key| {
            let label = source_names
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, label)| *label)
                .unwrap_or(*key);
            (label.to_string(), "无法获取".to_string())
        })
        .collect();
    let freshness_state = if stale { "已过期" } else { "新鲜" };
    let age = fmt::parse_rfc3339_ms(&captured)
        .map(|at| fmt::relative_age(api::now_ms(), at))
        .unwrap_or_else(|| "未观察".into());
    let state = "ready";
    let app_href = app;

    view! {
        <ViewPage view=view state=state evidence="observed".to_string()
            freshness=(captured.clone(), stale)>
            <div class="ov-first-screen">
                <section data-block="attention" data-q="attention" class="ov-attention">
                    <div class="panel-head">
                        <h2>"待处置"</h2>
                        <span class="badge-count">{attention_count}</span>
                        <span class="grow"></span>
                        <Button kind=ButtonKind::Secondary on_click=Some(retry)>{crate::icons::icon("refresh", 14)}"刷新"</Button>
                    </div>
                    {if attention_count == 0 {
                        view! {
                            <div class="ov-clear">
                                {crate::icons::icon("check", 16)}
                                <span>"没有待处置项"</span>
                                {(!failed_rows.is_empty()).then(|| view! {
                                    <span class="unobserved">{format!("{} 个来源无法获取", failed_rows.len())}</span>
                                })}
                            </div>
                        }.into_view()
                    } else {
                        view! {
                            <ul class="ov-queue">
                                {attention.into_iter().map(|item| {
                                    let href = item.href.clone();
                                    let body = view! {
                                        <span class="ov-queue-bar" data-tone=tone_word(item.tone) aria-hidden="true"></span>
                                        <StatusGlyph l1=item.word.to_string() weak=Some(true)/>
                                        <span class="ov-queue-main">
                                            <strong>{item.title.clone()}</strong>
                                            <span class="meta break">{item.detail.clone()}</span>
                                        </span>
                                        <span class="grow"></span>
                                        {href.clone().map(|_| view! { <span class="ov-queue-go" aria-hidden="true">"›"</span> })}
                                    };
                                    match href {
                                        Some(href) => view! {
                                            <li>
                                                <a class="ov-queue-row" href=href.clone()
                                                   on:click=move |event| { crate::state::on_link(app_href, &event, &href) }>
                                                    {body}
                                                </a>
                                            </li>
                                        }.into_view(),
                                        None => view! { <li class="ov-queue-row">{body}</li> }.into_view(),
                                    }
                                }).collect_view()}
                            </ul>
                        }.into_view()
                    }}
                </section>

                <section data-block="pulse" data-q="pulse" class="ov-pulse">
                    <div class="panel-head">
                        <h2>"运行脉搏"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="ov-pulse-grid">
                        <div class="ov-pulse-cell">
                            <span class="meta">"网关"</span>
                            <StatusGlyph l1=gateway_word.to_string() weak=Some(true)/>
                        </div>
                        <div class="ov-pulse-cell">
                            <span class="meta">"网络"</span>
                            <StatusGlyph l1=network_word.to_string() weak=Some(true)/>
                        </div>
                        <div class="ov-pulse-cell">
                            <span class="meta">"LAN"</span>
                            <StatusGlyph l1=lan_word.clone() weak=Some(true)/>
                        </div>
                        <div class="ov-pulse-cell">
                            <span class="meta">"DNS"</span>
                            <StatusGlyph l1=dns_word.to_string() weak=Some(true)/>
                            {block_reason(dns_block.as_ref()).map(|reason| view! { <span class="meta mono">{reason}</span> })}
                        </div>
                        <div class="ov-pulse-cell">
                            <span class="meta">"代理"</span>
                            <StatusGlyph l1=proxy_word.to_string() weak=Some(true)/>
                            <span class="meta">{proxy_detail}</span>
                        </div>
                        <div class="ov-pulse-cell">
                            <span class="meta">"采样器"</span>
                            <StatusGlyph l1=sampler_word.to_string() weak=Some(true)/>
                            <span class="meta">{sampler_detail}</span>
                        </div>
                    </div>
                    <div class="ov-pulse-counts">
                        <span class="stat-inline"><span class="stat-value">{nodes}</span><span class="stat-label">"节点"</span></span>
                        <span class="stat-inline"><span class="stat-value">{tcp_sessions}</span><span class="stat-label">"TCP 会话"</span></span>
                        <span class="stat-inline"><span class="stat-value">{udp_sessions}</span><span class="stat-label">"UDP 会话"</span></span>
                        <span class="meta">"计数时点未观察"</span>
                    </div>
                </section>

                <section data-block="last-change" data-q="last-change" class="ov-last-change">
                    <div class="panel-head">
                        <h2>"最近变更"</h2>
                        <span class="meta">{operations_meta}</span>
                        <span class="grow"></span>
                        <a class="ov-link" href="/runtime/operations"
                           on:click=move |event| { crate::state::on_link(app_href, &event, "/runtime/operations") }>"操作账本"</a>
                    </div>
                    {match latest {
                        None => view! {
                            <div class="empty-inline">
                                {if data.operations.is_err() { "无法获取" } else { "还没有操作记录" }}
                            </div>
                        }.into_view(),
                        Some(row) => {
                            let phase = row.phase.clone().unwrap_or_default();
                            let (word, tone) = phase_word(&phase);
                            let id = row.id().unwrap_or("未观察").to_string();
                            let href = format!("/runtime/operations/{id}");
                            let error = row.error.clone();
                            let action = row.action.clone().unwrap_or_else(|| "未观察".into());
                            let target = row.target.clone().unwrap_or_else(|| "未观察".into());
                            let created = row.created_at.clone().unwrap_or_default();
                            view! {
                                <div class="ov-change">
                                    <a class="ov-change-head" href=href.clone()
                                       on:click=move |event| { crate::state::on_link(app_href, &event, &href) }>
                                        <Chip tone=tone>{word}</Chip>
                                        <strong>{action}</strong>
                                        <span class="meta mono">{target}</span>
                                        <span class="grow"></span>
                                        <span class="meta">{id}</span>
                                    </a>
                                    <div class="ov-change-meta">
                                        <RelativeTime at=created/>
                                        {error.clone().map(|error| view! { <span class="meta break">{error}</span> })}
                                    </div>
                                </div>
                            }.into_view()
                        }
                    }}
                    {if has_history {
                        view! {
                            <Timeline title="最近 8 次变更" rows=history_rows evidence=Some("observed".into())
                                aria_label=Some("最近操作的时间线，按阶段着色".into()) lane_height=24/>
                        }.into_view()
                    } else { ().into_view() }}
                </section>

                <section data-block="freshness" data-q="freshness" class="ov-freshness">
                    <div class="panel-head">
                        <h2>"证据新鲜度"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="ov-freshness-strip">
                        <StatusGlyph l1=freshness_state.to_string() weak=Some(true)/>
                        <span class="meta">"采样于 " <RelativeTime at=captured.clone()/></span>
                        <span class="meta">"年龄 " {age}</span>
                        {stale.then(|| view! { <Chip tone=Tone::Warn>"已过期"</Chip> })}
                    </div>
                    <div class="ov-freshness-cols">
                        <div>
                            <span class="meta">"未观察区块"</span>
                            {if unobserved_blocks.is_empty() {
                                view! { <span class="empty-inline">"无"</span> }.into_view()
                            } else {
                                view! {
                                    <ul class="ov-plain-list">
                                        {unobserved_blocks.into_iter().map(|(name, reason)| view! {
                                            <li><span class="mono">{name}</span> <span class="meta break">{reason}</span></li>
                                        }).collect_view()}
                                    </ul>
                                }.into_view()
                            }}
                        </div>
                        <div>
                            <span class="meta">"来源"</span>
                            {if failed_rows.is_empty() {
                                view! { <span class="empty-inline">"全部已读取"</span> }.into_view()
                            } else {
                                view! {
                                    <ul class="ov-plain-list">
                                        {failed_rows.into_iter().map(|(label, reason)| view! {
                                            <li><span>{label}</span> <span class="unobserved">{reason}</span></li>
                                        }).collect_view()}
                                    </ul>
                                }.into_view()
                            }}
                        </div>
                    </div>
                </section>
            </div>
        </ViewPage>
    }
}
