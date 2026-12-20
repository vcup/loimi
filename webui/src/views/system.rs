//! V-03 系统与接入, V-04 配置导入导出与备份, V-38 协作任务与授权, V-39 制作工坊 and
//! the standalone /maintenance ledger tool.
//!
//! V-03 reads four real endpoints in parallel: /api/v1/auth/status,
//! /api/v1/auth/session, /api/v1/status and the optional /healthz probe.
//! A /healthz failure never fails the page. V-04, V-38 and V-39 have no
//! backend: they render the declared gap plus an illustrative blueprint marked
//! 示意（非事实）, and every runtime slot says 未观察.
//!
//! /maintenance is a standalone tool (not one of the 39 views): it renders
//! without ViewPage, reads the ledger on demand only (no fetch before the
//! read button is clicked), and maps 400/409/503 to a named error state.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::Timeline;
use crate::fmt;
use crate::models::{AuthStatus, SessionInfo, Status};
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use leptos::*;
use std::time::Duration;

// --- shared helpers ----------------------------------------------------------

/// The planned loading / error / empty designs for a view with no backend.
/// Rendered below the fold so the first screen stays on the operator questions.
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
                    <div class="gap-state-actions">
                        <Button kind=ButtonKind::Secondary disabled=true
                            title=Some("设计态预览：无后端可重试".into())>"重试"</Button>
                    </div>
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

/// A design-state chain: one dashed node per stage, no stage claimed done.
fn design_chain(words: &[&'static str], label: &'static str) -> impl IntoView {
    let last = words.len().saturating_sub(1);
    let words: Vec<&'static str> = words.to_vec();
    view! {
        <div class="step-chain sys-chain" aria-label=label>
            {words.iter().enumerate().map(|(index, word)| view! {
                <span class="step-node" data-state="unknown">
                    <span class="step-mark" aria-hidden="true"></span>
                    <span>{*word}</span>
                </span>
                {(index < last).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
            }).collect_view()}
        </div>
    }
}

// --- V-03 系统与接入 ---------------------------------------------------------

#[derive(Clone, Debug)]
struct HealthProbe {
    version: String,
    status: String,
    captured_at: String,
    source_revision: String,
}

#[derive(Clone, Debug)]
struct AccessData {
    auth: AuthStatus,
    session: SessionInfo,
    status: Status,
    /// /healthz is optional: None means the probe itself failed, which is
    /// displayed as a gap, never as a page error.
    health: Option<HealthProbe>,
}

fn loopback_host(listen: &str) -> bool {
    let host = listen
        .trim()
        .trim_start_matches('[')
        .split(']')
        .next()
        .unwrap_or("")
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or_else(|| listen.trim());
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .map(|address| address.is_loopback())
            .unwrap_or(false)
}

/// Whether the instance answered the optional health probe. The probe has no
/// schema contract of its own: any JSON object with a version string counts.
fn health_probe(value: &serde_json::Value) -> Option<HealthProbe> {
    let version = value.get("version")?.as_str()?.to_string();
    Some(HealthProbe {
        version,
        status: value
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("未观察")
            .to_string(),
        captured_at: value
            .get("captured_at")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string(),
        source_revision: value
            .get("source_revision")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

pub fn access_view() -> impl IntoView {
    let view = view_meta::view("V-03").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<AccessData, ApiFailure>>);
    let reload = RwSignal::new(0u32);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let _ = app.route.get().path.clone();
        data.set(None);
        spawn_local(async move {
            let result = async {
                let (auth, session, status, health) = futures::future::join4(
                    api::get::<AuthStatus>("/api/v1/auth/status"),
                    api::get::<SessionInfo>("/api/v1/auth/session"),
                    api::get::<Status>("/api/v1/status"),
                    api::get_value("/healthz"),
                )
                .await;
                let auth = auth?;
                let session = session?;
                let status = status?;
                let health = health.ok().and_then(|value| health_probe(&value));
                Ok(AccessData {
                    auth,
                    session,
                    status,
                    health,
                })
            }
            .await;
            data.set(Some(result));
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    let note = view.gap_note.to_string();

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string() note=note.clone()>
                <Loading label="正在读取管理入口、会话与实例状态" rows=4/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string() note=note.clone()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(data)) => {
            let captured = data.status.captured_at.clone();
            let stale =
                fmt::parse_rfc3339_ms(&captured).is_some_and(|at| api::now_ms() - at > 60_000);
            let page_note = note.clone();
            view! {
                <ViewPage view=view state="ready" evidence="observed".to_string()
                    freshness=(captured, stale) note=page_note>
                    {access_ready(data)}
                </ViewPage>
            }
            .into_view()
        }
    }
}

fn access_ready(data: AccessData) -> impl IntoView {
    let AccessData {
        auth,
        session,
        status,
        health,
    } = data;
    let listen = auth.listen.clone().unwrap_or_default();
    let tls = auth.tls;
    let public_url = auth
        .public_url
        .clone()
        .filter(|value| !value.trim().is_empty());
    let listen_text = if listen.is_empty() {
        "未观察".to_string()
    } else {
        listen.clone()
    };
    let tls_glyph = if tls { "运行中" } else { "已停用" };
    let remote_exposed = !listen.is_empty() && !loopback_host(&listen);
    let plain_remote = remote_exposed && !tls;
    let exposure = match (remote_exposed, tls) {
        (true, true) => ("公网可达", "运行中"),
        (true, false) => ("远程明文", "需恢复"),
        (false, true) => ("本机回环", "运行中"),
        (false, false) => ("本机回环", "已停用"),
    };

    let version = status.version.clone();
    let revision = status.source_revision.clone();
    let health_version = health.as_ref().map(|probe| probe.version.clone());
    let health_revision = health.as_ref().map(|probe| probe.source_revision.clone());
    let health_captured = health.as_ref().map(|probe| probe.captured_at.clone());
    let health_status = health.as_ref().map(|probe| probe.status.clone());
    let health_versions_differ = health_version
        .as_deref()
        .is_some_and(|value| value != version.as_str());
    let health_revisions_differ = health_revision
        .as_deref()
        .is_some_and(|value| !value.is_empty() && value != revision.as_str());
    let health_any_differ = health_versions_differ || health_revisions_differ;

    let session_name = if session.username.is_empty() {
        auth.username.clone().unwrap_or_default()
    } else {
        session.username.clone()
    };
    let session_name = if session_name.is_empty() {
        "未观察".to_string()
    } else {
        session_name
    };
    let totp_glyph = if session.totp_enabled {
        "运行中"
    } else {
        "已停用"
    };
    let expires = session.expires_at.clone().filter(|value| !value.is_empty());

    let components = status.components.clone().unwrap_or_default();
    let component_rows: Vec<Vec<String>> = components
        .iter()
        .map(|component| {
            vec![
                component.name.clone(),
                component.state.clone(),
                if component.reason.is_empty() {
                    "—".to_string()
                } else {
                    component.reason.clone()
                },
                if component.observed_at.is_empty() {
                    "未观察".to_string()
                } else {
                    component.observed_at.clone()
                },
            ]
        })
        .collect();
    let has_components = !components.is_empty();
    let component_keys: Vec<String> = components
        .iter()
        .map(|component| component.id.clone())
        .collect();

    view! {
        <div class="stack sys-view">
            <div class="sys-first-screen">
                <section data-block="entry" data-q="entry" class="panel sys-entry">
                    <div class="panel-head">
                        <h2>"管理入口"</h2>
                        <span class="grow"></span>
                        <StatusGlyph l1=exposure.1.to_string() weak=Some(true)/>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="sys-entry-grid">
                        <div class="sys-fact" data-fact="listen">
                            <span class="meta">"监听"</span>
                            <span class="mono sys-fact-value break">{listen_text.clone()}</span>
                        </div>
                        <div class="sys-fact" data-fact="tls">
                            <span class="meta">"TLS"</span>
                            <StatusGlyph l1=tls_glyph.to_string() weak=Some(true)/>
                        </div>
                        <div class="sys-fact" data-fact="public-url">
                            <span class="meta">"公开地址"</span>
                            {match public_url.clone() {
                                Some(url) => view! { <span class="mono break">{url}</span> }.into_view(),
                                None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                            }}
                        </div>
                        <div class="sys-fact" data-fact="exposure">
                            <span class="meta">"暴露面"</span>
                            <span class="sys-fact-value">{exposure.0}</span>
                        </div>
                    </div>
                    {plain_remote.then(|| view! {
                        <Notice tone=Tone::Danger title=Some("远程明文管理入口".into())>
                            "监听地址不在回环上且 TLS 已停用：网关会拒绝远程访问（tls_required）；请启用 TLS 或改回 127.0.0.1。"
                        </Notice>
                    })}
                    <span class="viz-caption" data-gap-note>
                        "入口可写性未观察：本页不提供停用入口的动作，也不显示推测的入口计数。"
                    </span>
                </section>

                <section data-block="sessions" data-q="sessions" class="panel sys-sessions">
                    <div class="panel-head">
                        <h2>"登录身份与会话"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="sys-session-head">
                        <span class="sys-identity">{session_name}</span>
                        <span class="stat-inline">
                            <span class="stat-value">{fmt::count(session.sessions_count)}</span>
                            <span class="stat-label">"个会话"</span>
                        </span>
                    </div>
                    <div class="sys-fact-row">
                        <span class="sys-fact sys-fact-inline">
                            <span class="meta">"TOTP"</span>
                            <StatusGlyph l1=totp_glyph.to_string() weak=Some(true)/>
                        </span>
                        <span class="sys-fact sys-fact-inline">
                            <span class="meta">"会话到期"</span>
                            {match expires.clone() {
                                Some(at) => view! { <RelativeTime at=at/> }.into_view(),
                                None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                            }}
                        </span>
                    </div>
                    <div class="kv-inline sys-session-kv">
                        <span><span class="k">"认证已配置"</span><span class="mono">{if auth.configured { "是" } else { "否" }}</span></span>
                        <span><span class="k">"已认证"</span><span class="mono">{if auth.authenticated { "是" } else { "否" }}</span></span>
                        <span><span class="k">"引导可用"</span><span class="mono">{if auth.bootstrap_available { "是" } else { "否" }}</span></span>
                    </div>
                </section>

                <section data-block="identity" data-q="identity" class="panel sys-identity-block">
                    <div class="panel-head">
                        <h2>"实例版本与源修订"</h2>
                        <span class="grow"></span>
                        {health_any_differ.then(|| view! {
                            <Chip tone=Tone::Warn>"两处不一致"</Chip>
                        })}
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="sys-identity-grid">
                        <div class="sys-fact" data-source="/api/v1/status">
                            <span class="meta">"版本"</span>
                            <span class="mono sys-fact-value break">{version.clone()}</span>
                            <span class="meta">"源修订"</span>
                            <span class="mono break">{if revision.is_empty() { "未观察".to_string() } else { revision.clone() }}</span>
                        </div>
                        <div class="sys-fact" data-source="/healthz">
                            <span class="meta">"健康探针版本"</span>
                            {match health_version.clone() {
                                Some(value) => view! { <span class="mono sys-fact-value break">{value}</span> }.into_view(),
                                None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                            }}
                            <span class="meta">"健康探针源修订"</span>
                            {match health_revision.clone() {
                                Some(value) if !value.is_empty() => view! { <span class="mono break">{value}</span> }.into_view(),
                                _ => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                            }}
                        </div>
                    </div>
                    <div class="kv-inline sys-identity-kv">
                        <span>
                            <span class="k">"健康探针"</span>
                            {match health_status.clone() {
                                Some(value) => view! { <StatusGlyph l1=value weak=Some(true)/> }.into_view(),
                                None => view! { <span class="unobserved">"未观察（/healthz 未返回）"</span> }.into_view(),
                            }}
                        </span>
                        <span>
                            <span class="k">"探针观察于"</span>
                            {match health_captured.clone() {
                                Some(at) if !at.is_empty() => view! { <RelativeTime at=at/> }.into_view(),
                                _ => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                            }}
                        </span>
                        <span><span class="k">"实例身份（除版本）"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                </section>

                <section data-block="recovery" data-q="recovery" class="panel sys-recovery">
                    <div class="panel-head">
                        <h2>"控制面自恢复"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="sys-recovery-grid">
                        <div class="sys-fact sys-fact-gap" data-fact="self-recovery">
                            <span class="meta">"自恢复探针"</span>
                            <StatusGlyph l1="尚未核查" weak=Some(true)/>
                            <span class="unobserved">"未观察（无后端）"</span>
                        </div>
                        <div class="sys-fact" data-fact="configured">
                            <span class="meta">"认证已配置"</span>
                            <StatusGlyph l1=if auth.configured { "运行中" } else { "已停用" }.to_string() weak=Some(true)/>
                        </div>
                        <div class="sys-fact" data-fact="authenticated">
                            <span class="meta">"当前会话已认证"</span>
                            <StatusGlyph l1=if auth.authenticated { "运行中" } else { "已停用" }.to_string() weak=Some(true)/>
                        </div>
                        <div class="sys-fact" data-fact="writable-entry">
                            <span class="meta">"可写入口数"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "控制面自恢复探针、可写入口计数与停用最后一个入口的预检均无后端；不显示推测值。"
                    </span>
                </section>
            </div>

            <div class="sys-below">
                <section data-block="system-gaps" class="panel">
                    <div class="panel-head">
                        <h2>"系统时间与缺口"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    <div class="sys-gap-list">
                        <div class="sys-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="sys-gap-name">"系统时间与 NTP"</span>
                            <span class="meta" data-gap-note>"无时间/时区/NTP 端点：系统时钟、同步结果、退避阶段均不可读"</span>
                        </div>
                        <div class="sys-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="sys-gap-name">"控制面自恢复探针"</span>
                            <span class="meta" data-gap-note>"无自恢复探针端点：是否保留可写入口不可读"</span>
                        </div>
                        <div class="sys-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="sys-gap-name">"实例身份"</span>
                            <span class="meta" data-gap-note>"除版本与源修订外无实例身份端点（实例 id、启动时间、部署模式均不可读）"</span>
                        </div>
                    </div>
                </section>

                <section data-block="components" class="panel">
                    <div class="panel-head">
                        <h2>"组件状态"</h2>
                        <span class="badge-count">{components.len()}</span>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if has_components {
                        view! {
                            <div class="sys-components">
                                {components.iter().map(|component| view! {
                                    <div class="sys-component" data-component-id=component.id.clone()>
                                        <span class="mono sys-component-name">{component.name.clone()}</span>
                                        <StatusGlyph l1=component.state.clone() weak=Some(true)/>
                                        <span class="meta break">{if component.reason.is_empty() { "—".to_string() } else { component.reason.clone() }}</span>
                                        <span class="meta mono">{if component.observed_at.is_empty() { "未观察".to_string() } else { component.observed_at.clone() }}</span>
                                    </div>
                                }).collect_view()}
                            </div>
                            <details class="sys-components-data">
                                <summary class="meta">"组件明细表"</summary>
                                <DataTable caption="实例组件状态"
                                    columns=vec!["组件", "状态", "原因", "观察时间"]
                                    rows=component_rows
                                    row_keys=Some(component_keys)/>
                            </details>
                        }
                        .into_view()
                    } else {
                        view! {
                            <EmptyState title="没有组件状态"
                                detail=Some("实例状态未返回组件列表；未观察不等于没有组件。".into())/>
                        }
                        .into_view()
                    }}
                </section>
            </div>
        </div>
    }
}

// --- V-04 配置导入导出与备份 -------------------------------------------------

const CONFIG_STATES: [&str; 4] = ["仅验证通过", "persisted_for_boot", "当前生效", "失败"];

const CONFIG_OWNERS: [(&str, &str); 4] = [
    ("network", "接口、地址、路由"),
    ("lan", "DHCP、NAT、转发"),
    ("proxy", "节点、分组、订阅"),
    ("auth", "管理员、TOTP、会话"),
];

const CONFIG_EXCLUDED: [&str; 4] = [
    "运行时状态与计数器",
    "会话与 Cookie",
    "日志与审计流",
    "临时文件与锁",
];

/// V-04: export manifest, the boot-vs-runtime distinction and what a backup
/// does and does not carry. No backend exists; every value is 未观察.
pub fn config_view() -> impl IntoView {
    let view = view_meta::view("V-04").unwrap();
    let body = view! {
        <div class="stack sys-view">
            <GapState status="设计未实现"
                note="配置导入导出、备份与 schema 迁移均无 API；下方为设计态结构，manifest 与结果值一律未观察。".into()/>
            <div class="sys-first-screen">
                <section data-block="export" data-q="export" class="panel sys-config-export">
                    <div class="panel-head">
                        <h2>"导出 manifest"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-config-manifest">
                        <div class="sys-fact">
                            <span class="meta">"产品版本"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="sys-fact">
                            <span class="meta">"文件上限"</span>
                            <span class="mono">"16 MiB"</span>
                        </div>
                        <div class="sys-fact">
                            <span class="meta">"秘密材料完整性"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="sys-fact">
                            <span class="meta">"一致性级别"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <div class="sys-owner-list" role="table" aria-label="各 owner 的 schema 与 revision（设计态）">
                        <div class="sys-owner-row sys-owner-head" role="row">
                            <span role="columnheader">"owner"</span>
                            <span role="columnheader">"包含对象"</span>
                            <span role="columnheader">"schema"</span>
                            <span role="columnheader">"revision"</span>
                            <span role="columnheader">"状态"</span>
                        </div>
                        {CONFIG_OWNERS.iter().map(|(owner, scope)| view! {
                            <div class="sys-owner-row" role="row">
                                <span class="mono" role="cell">{*owner}</span>
                                <span class="meta" role="cell">{*scope}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="sys-config-excluded">
                        <span class="meta">"不包含"</span>
                        {CONFIG_EXCLUDED.iter().map(|item| view! {
                            <span class="chip">{*item}</span>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "缺任一 manifest 字段（产品版本、每 owner 的 schema/revision、包含/排除、秘密完整性、一致性级别）即不得宣称可恢复。"
                    </span>
                </section>

                <section data-block="boot" data-q="boot" class="panel sys-config-boot">
                    <div class="panel-head">
                        <h2>"导入结果与生效点"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    {design_chain(&CONFIG_STATES, "导入结果状态（设计态）")}
                    <div class="sys-config-boot-grid">
                        <div class="sys-fact">
                            <span class="meta">"仅验证"</span>
                            <span class="secondary">"不写入任何状态"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="sys-fact">
                            <span class="meta">"写为下次启动导入"</span>
                            <span class="secondary">"持久化；当前运行不变"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="sys-fact">
                            <span class="meta">"当前生效"</span>
                            <span class="secondary">"已加载；与持久化分开报告"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "导入返回 200 不等于运行已生效：仅验证通过、已持久化为下次启动、当前生效三者分开报告。"
                    </span>
                </section>

                <section data-block="backup" data-q="backup" class="panel sys-config-backup">
                    <div class="panel-head">
                        <h2>"备份范围"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-backup-matrix" role="table" aria-label="备份内容矩阵（设计态）">
                        <div class="sys-backup-row sys-backup-head" role="row">
                            <span role="columnheader">"内容"</span>
                            <span role="columnheader">"配置"</span>
                            <span role="columnheader">"业务数据"</span>
                            <span role="columnheader">"凭据"</span>
                        </div>
                        {[
                            ("owner 配置", "包含", "不包含", "不包含"),
                            ("业务账本", "不包含", "包含", "不包含"),
                            ("凭据材料", "不包含", "不包含", "未观察"),
                            ("运行时状态", "不包含", "不包含", "不包含"),
                        ].iter().map(|(item, config, data, credential)| view! {
                            <div class="sys-backup-row" role="row">
                                <span class="meta" role="cell">{*item}</span>
                                <span class="meta" role="cell">{*config}</span>
                                <span class="meta" role="cell">{*data}</span>
                                <span class="meta" role="cell">{*credential}</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline sys-backup-kv">
                        <span><span class="k">"配置与业务数据"</span><span class="meta" data-gap-note>"分开导出，不合并为单文件"</span></span>
                        <span><span class="k">"凭据是否包含"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"状态是否包含"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-38 协作任务与授权 -----------------------------------------------------

const PROPOSAL_ROWS: [(&str, &str); 3] = [
    ("行动提案", "Agent 提出要做什么"),
    ("已校验计划", "网关校验过的精确计划"),
    ("执行授权", "绑定计划摘要的授权"),
];

const GRANT_FIELDS: [(&str, &str); 6] = [
    ("plan digest", "计划摘要"),
    ("目标", "作用对象"),
    ("数据范围", "可读数据边界"),
    ("预算", "费用/次数上限"),
    ("有效期", "过期时刻"),
    ("次数", "剩余可用次数"),
];

const EVIDENCE_SOURCES: [(&str, &str); 4] = [
    ("owner receipt", "owner 生成的收据"),
    ("诊断记录", "网关诊断输出"),
    ("独立验证", "验证者署名报告"),
    ("Agent 文本", "不作为完成证据"),
];

const UNVERIFIED: [&str; 4] = ["未验证项 1", "未验证项 2", "未验证项 3", "未验证项 4"];

/// V-38: proposals vs validated plans vs execution grants, the grant binding
/// fields, and the separation of evidence sources from Agent text.
pub fn assistance_view() -> impl IntoView {
    let view = view_meta::view("V-38").unwrap();
    let body = view! {
        <div class="stack sys-view">
            <GapState status="设计未实现"
                note="协作任务、行动提案与授权均无 API；下方为设计态结构，提案、授权与证据一律未观察。".into()/>
            <div class="sys-first-screen">
                <section data-block="proposals" data-q="proposals" class="panel sys-proposals">
                    <div class="panel-head">
                        <h2>"提案 → 计划 → 授权"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-proposal-grid">
                        {PROPOSAL_ROWS.iter().map(|(stage, detail)| view! {
                            <div class="sys-proposal-card">
                                <span class="sys-proposal-stage">{*stage}</span>
                                <span class="meta">{*detail}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline sys-proposal-kv">
                        <span><span class="k">"任务阶段"</span><span class="meta" data-gap-note>"仅导航：active / waiting_for_approval / waiting_for_evidence / takeover / closing / closed"</span></span>
                        <span><span class="k">"closed"</span><span class="meta" data-gap-note>"关闭不等于成功：结果另分轴报告"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "行动提案 ≠ 已校验计划 ≠ 执行授权；三者必须分列，不得把提案当作可执行。"
                    </span>
                </section>

                <section data-block="grants" data-q="grants" class="panel sys-grants">
                    <div class="panel-head">
                        <h2>"授权绑定"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-grant-grid">
                        {GRANT_FIELDS.iter().map(|(field, detail)| view! {
                            <div class="sys-grant-card">
                                <span class="mono sys-grant-field">{*field}</span>
                                <span class="meta">{*detail}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline sys-grant-kv">
                        <span><span class="k">"授权形态"</span><span class="meta" data-gap-note>"绑定 (plan digest, 目标, 数据范围, 预算, 有效期, 次数)，不是布尔"</span></span>
                        <span><span class="k">"过期计划"</span><span class="meta" data-gap-note>"旧 grant 失效"</span></span>
                        <span><span class="k">"接管"</span><span class="meta" data-gap-note>"撤销未使用 grant"</span></span>
                    </div>
                </section>

                <section data-block="evidence" data-q="evidence" class="panel sys-evidence">
                    <div class="panel-head">
                        <h2>"证据与未验证"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-evidence-grid">
                        {EVIDENCE_SOURCES.iter().map(|(source, detail)| view! {
                            <div class="sys-evidence-card" data-evidence-source=*source>
                                <span class="mono sys-evidence-name">{*source}</span>
                                <span class="meta">{*detail}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="sys-unverified">
                        <span class="meta">"剩余未验证"</span>
                        {UNVERIFIED.iter().map(|item| view! {
                            <span class="chip" data-tone="warn">
                                <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                <span>{*item}</span>
                            </span>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "验证者 ≠ 作者：验证报告署名者与作者必须不同；证据来源与 Agent 文本分开呈现。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-39 制作工坊 -----------------------------------------------------------

const WORKSHOP_STAGES: [&str; 8] = [
    "源码候选",
    "fixture",
    "构建",
    "独立验证",
    "签名",
    "runtime publish",
    "consumer 启用",
    "业务验证",
];

const SEPARATION_ROWS: [(&str, &str, &str); 4] = [
    ("作者", "提交候选与构建", "不能自签"),
    ("独立验证者", "署名验证报告", "与作者不同"),
    ("打包", "生成 artifact", "不等于发布"),
    ("发布者", "认可发布", "工坊不持有生产签名认可"),
];

/// V-39: the eight workshop stages, the author/verifier/publisher separation and
/// the release confirmation requirements. No workspace API exists.
pub fn workshop_view() -> impl IntoView {
    let view = view_meta::view("V-39").unwrap();
    let body = view! {
        <div class="stack sys-view">
            <GapState status="设计未实现"
                note="制作工坊工作区无 API；下方为设计态结构，阶段、摘要与验证结果一律未观察。".into()/>
            <div class="sys-first-screen">
                <section data-block="stages" data-q="stages" class="panel sys-stages">
                    <div class="panel-head">
                        <h2>"工坊阶段"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    {design_chain(&WORKSHOP_STAGES, "工坊阶段链（设计态）")}
                    <div class="sys-stage-grid">
                        {WORKSHOP_STAGES.iter().map(|stage| view! {
                            <div class="sys-stage-card">
                                <span class="sys-stage-name">{*stage}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline sys-stage-kv">
                        <span><span class="k">"候选 digest"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"工作区 revision"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"构建环境"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"每阶段"</span><span class="meta" data-gap-note>"独立 operation 与授权"</span></span>
                    </div>
                </section>

                <section data-block="separation" data-q="separation" class="panel sys-separation">
                    <div class="panel-head">
                        <h2>"角色分离"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-separation-list" role="table" aria-label="工坊角色与边界（设计态）">
                        <div class="sys-separation-row sys-separation-head" role="row">
                            <span role="columnheader">"角色"</span>
                            <span role="columnheader">"职责"</span>
                            <span role="columnheader">"约束"</span>
                        </div>
                        {SEPARATION_ROWS.iter().map(|(role, duty, constraint)| view! {
                            <div class="sys-separation-row" role="row">
                                <span class="mono" role="cell">{*role}</span>
                                <span class="meta" role="cell">{*duty}</span>
                                <span class="meta" role="cell">{*constraint}</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline sys-separation-kv">
                        <span><span class="k">"作者自签"</span><span class="meta" data-gap-note>"被拒绝"</span></span>
                        <span><span class="k">"工坊签名认可"</span><span class="meta" data-gap-note>"不持有生产签名认可"</span></span>
                        <span><span class="k">"打包"</span><span class="meta" data-gap-note>"不等于发布"</span></span>
                    </div>
                </section>

                <section data-block="release" data-q="release" class="panel sys-release">
                    <div class="panel-head">
                        <h2>"发布确认"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="sys-release-grid">
                        {["独立验证", "签名", "发布者认可"].iter().map(|requirement| view! {
                            <div class="sys-release-card">
                                <span class="meta">"发布确认"</span>
                                <span class="sys-release-name">{*requirement}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline sys-release-kv">
                        <span><span class="k">"发布确认"</span><span class="meta" data-gap-note>"独立验证 + 签名 + 发布者认可"</span></span>
                        <span><span class="k">"构建成功"</span><span class="meta" data-gap-note>"不等于可加载"</span></span>
                        <span><span class="k">"源码草稿许可"</span><span class="meta" data-gap-note>"不包含 build/open/publish"</span></span>
                    </div>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}
// --- /maintenance 维护窗口工具（独立路由，非 39 视图） -------------------------

/// One ledger window. The production gateway sends Unix-second timestamps plus
/// a phase history; the older fixture sends RFC3339 strings and omits
/// `at`/`history`. Both decode into this tolerant local shape.
#[derive(Clone, Debug, Default)]
struct MaintWindow {
    id: u64,
    line: u32,
    cost_cents: u32,
    phase: String,
    requested_at: Option<u64>,
    confirmed_at: Option<u64>,
    at: Option<u64>,
    address: Option<String>,
    history: Vec<MaintTransition>,
}

#[derive(Clone, Debug, Default)]
struct MaintTransition {
    phase: String,
    at: Option<u64>,
}

#[derive(Clone, Debug, Default)]
struct MaintLedger {
    execution: String,
    impact: String,
    timeout_seconds: u64,
    per_line_hourly_limit: u32,
    hourly_budget_cents: u32,
    windows: Vec<MaintWindow>,
}

fn json_u64(value: &serde_json::Value) -> Option<u64> {
    match value {
        serde_json::Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64)),
        serde_json::Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

/// Accept Unix seconds, RFC3339 strings or numeric strings as a timestamp.
fn json_secs(value: &serde_json::Value) -> Option<u64> {
    match value {
        serde_json::Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64)),
        serde_json::Value::String(text) => {
            let text = text.trim();
            if let Some(ms) = fmt::parse_rfc3339_ms(text) {
                Some((ms / 1000).max(0) as u64)
            } else {
                text.parse::<u64>().ok()
            }
        }
        _ => None,
    }
}

fn json_text(value: Option<&serde_json::Value>) -> String {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .unwrap_or_default()
}

fn decode_maint_ledger(value: &serde_json::Value) -> Option<MaintLedger> {
    let windows = value.get("windows")?.as_array()?;
    let mut decoded = Vec::with_capacity(windows.len());
    for window in windows {
        let mut history = Vec::new();
        if let Some(entries) = window.get("history").and_then(serde_json::Value::as_array) {
            for entry in entries {
                history.push(MaintTransition {
                    phase: json_text(entry.get("phase")),
                    at: entry.get("at").and_then(json_secs),
                });
            }
        }
        let requested_at = window.get("requested_at").and_then(json_secs);
        let confirmed_at = window.get("confirmed_at").and_then(json_secs);
        let at = window
            .get("at")
            .and_then(json_secs)
            .or_else(|| history.last().and_then(|transition| transition.at))
            .or_else(|| window.get("completed_at").and_then(json_secs))
            .or_else(|| window.get("cancelled_at").and_then(json_secs))
            .or(confirmed_at)
            .or(requested_at);
        decoded.push(MaintWindow {
            id: window.get("id").and_then(json_u64).unwrap_or(0),
            line: window.get("line").and_then(json_u64).unwrap_or(0) as u32,
            cost_cents: window.get("cost_cents").and_then(json_u64).unwrap_or(0) as u32,
            phase: json_text(window.get("phase")),
            requested_at,
            confirmed_at,
            at,
            address: window
                .get("address")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            history,
        });
    }
    Some(MaintLedger {
        execution: json_text(value.get("execution")),
        impact: json_text(value.get("impact")),
        timeout_seconds: value.get("timeout_seconds").and_then(json_u64).unwrap_or(0),
        per_line_hourly_limit: value
            .get("per_line_hourly_limit")
            .and_then(json_u64)
            .unwrap_or(0) as u32,
        hourly_budget_cents: value
            .get("hourly_budget_cents")
            .and_then(json_u64)
            .unwrap_or(0) as u32,
        windows: decoded,
    })
}

fn maint_phase_word(phase: &str) -> &'static str {
    match phase {
        "requested" => "待确认",
        "confirmed" => "已确认",
        "cancelled" => "已取消",
        "expired" => "已超时",
        "succeeded" => "维护成功",
        "failed" => "维护失败",
        _ => "未知",
    }
}

fn maint_phase_l1(phase: &str) -> &'static str {
    match phase {
        "requested" => "等待批准",
        "confirmed" => "交接中",
        "cancelled" | "expired" => "已停用",
        "succeeded" => "运行中",
        "failed" => "需恢复",
        _ => "未知",
    }
}

fn maint_phase_tone(phase: &str) -> &'static str {
    match phase {
        "requested" => "warn",
        "confirmed" => "handoff",
        "succeeded" => "success",
        "failed" => "danger",
        _ => "neutral",
    }
}

fn maint_address_word(address: Option<&str>) -> &'static str {
    match address {
        Some("unknown") => "未知",
        Some("shared") => "共享地址",
        Some("changed") => "地址已变化",
        Some("unchanged") => "地址未变化",
        _ => "未知",
    }
}

fn maint_active(phase: &str) -> bool {
    matches!(phase, "requested" | "confirmed")
}

fn maint_hhmm(seconds: u64) -> String {
    let day = seconds.rem_euclid(86_400);
    format!("{:02}:{:02}", day / 3600, (day % 3600) / 60)
}

/// A Unix-second instant as RFC3339 text, for `<RelativeTime>`.
fn maint_rfc3339(seconds: u64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64((seconds as f64) * 1000.0));
    date.to_iso_string().as_string().unwrap_or_default()
}

/// The per-window phase chain: 请求 → 确认 → terminal, with each node's state.
fn maint_chain(window: &MaintWindow) -> Vec<(&'static str, &'static str)> {
    let confirmed = window.confirmed_at.is_some()
        || window
            .history
            .iter()
            .any(|transition| transition.phase == "confirmed");
    let terminal = match window.phase.as_str() {
        "cancelled" => "取消",
        "expired" => "超时",
        "succeeded" => "成功",
        "failed" => "失败",
        _ => "待完成",
    };
    let requested_state = if window.phase == "requested" {
        "current"
    } else {
        "done"
    };
    let confirmed_state = match window.phase.as_str() {
        "confirmed" => "current",
        "requested" => "unknown",
        "cancelled" | "expired" if !confirmed => "unknown",
        _ => "done",
    };
    let terminal_state = match window.phase.as_str() {
        "succeeded" => "done",
        "failed" => "failed",
        "cancelled" | "expired" => "unknown",
        _ => "unknown",
    };
    vec![
        ("请求", requested_state),
        ("确认", confirmed_state),
        (terminal, terminal_state),
    ]
}

/// Real transition instants for a window (history when present, otherwise the
/// requested/confirmed/updated timestamps). Nothing is invented.
fn maint_events(window: &MaintWindow) -> Vec<(u64, String, &'static str)> {
    let mut events: Vec<(u64, String, &'static str)> = Vec::new();
    if !window.history.is_empty() {
        for transition in &window.history {
            if let Some(at) = transition.at {
                events.push((
                    at,
                    maint_phase_word(&transition.phase).to_string(),
                    maint_phase_tone(&transition.phase),
                ));
            }
        }
        return events;
    }
    if let Some(at) = window.requested_at {
        events.push((at, "待确认".into(), "warn"));
    }
    if let Some(at) = window.confirmed_at {
        events.push((at, "已确认".into(), "handoff"));
    }
    if matches!(
        window.phase.as_str(),
        "succeeded" | "failed" | "cancelled" | "expired"
    ) && let Some(at) = window.at
    {
        events.push((
            at,
            maint_phase_word(&window.phase).to_string(),
            maint_phase_tone(&window.phase),
        ));
    }
    events
}

fn maint_timeline_rows(ledger: &MaintLedger) -> Vec<crate::viz::layout::TimelineRow> {
    ledger
        .windows
        .iter()
        .map(|window| crate::viz::layout::TimelineRow {
            id: format!("window-{}", window.id),
            label: format!("#{} 线路 {}", window.id, window.line),
            events: maint_events(window)
                .into_iter()
                .map(|(at, label, tone)| crate::viz::layout::TimelineEvent {
                    t_ms: (at as i64) * 1000,
                    label,
                    state: Some(tone.to_string()),
                })
                .collect(),
        })
        .collect()
}

async fn maint_post(body: serde_json::Value) -> Result<MaintLedger, ApiFailure> {
    let value = api::post_value("/api/v1/governance/maintenance", &body).await?;
    decode_maint_ledger(&value).ok_or_else(|| ApiFailure {
        status: Some(200),
        kind: Some("response_decode".into()),
        stage: Some("decode".into()),
        message: "维护账本响应缺少 windows 数组，无法解码。".into(),
        ..ApiFailure::default()
    })
}

#[derive(Clone, Copy)]
struct MaintCtx {
    app: App,
    ledger: RwSignal<Option<MaintLedger>>,
    failure: RwSignal<Option<ApiFailure>>,
    notice: RwSignal<Option<String>>,
    loading: RwSignal<bool>,
    line: RwSignal<String>,
    cost: RwSignal<String>,
    selected: RwSignal<Option<u64>>,
    authorized: RwSignal<bool>,
    complete_success: RwSignal<Option<bool>>,
    complete_address: RwSignal<Option<String>>,
    tick: RwSignal<u32>,
}

fn maint_read(ctx: MaintCtx) {
    if ctx.loading.get_untracked() {
        return;
    }
    ctx.loading.set(true);
    ctx.failure.set(None);
    ctx.notice.set(None);
    spawn_local(async move {
        match maint_post(serde_json::json!({"op": "status"})).await {
            Ok(ledger) => {
                if let Some(id) = ctx.selected.get_untracked()
                    && !ledger
                        .windows
                        .iter()
                        .any(|window| window.id == id && maint_active(&window.phase))
                {
                    ctx.selected.set(None);
                    ctx.authorized.set(false);
                }
                ctx.ledger.set(Some(ledger));
                ctx.failure.set(None);
            }
            Err(failure) => {
                ctx.ledger.set(None);
                ctx.failure.set(Some(failure));
            }
        }
        ctx.loading.set(false);
    });
}

/// Run one write command, then re-read the full ledger (a write reply only
/// carries the affected window). A failed re-read keeps the old ledger and
/// says so; it never pretends the new state was observed.
fn maint_command(ctx: MaintCtx, command: serde_json::Value) {
    if ctx.loading.get_untracked() {
        return;
    }
    ctx.loading.set(true);
    ctx.failure.set(None);
    ctx.notice.set(None);
    spawn_local(async move {
        match maint_post(command).await {
            Ok(_) => {
                ctx.authorized.set(false);
                ctx.complete_success.set(None);
                ctx.complete_address.set(None);
                match maint_post(serde_json::json!({"op": "status"})).await {
                    Ok(ledger) => {
                        if let Some(id) = ctx.selected.get_untracked()
                            && !ledger
                                .windows
                                .iter()
                                .any(|window| window.id == id && maint_active(&window.phase))
                        {
                            ctx.selected.set(None);
                        }
                        ctx.ledger.set(Some(ledger));
                        ctx.failure.set(None);
                    }
                    Err(error) => {
                        ctx.notice.set(Some(format!(
                            "操作已登记，但重新读取账本失败（{}）；请刷新记录，勿重复提交。",
                            error.summary()
                        )));
                        ctx.failure.set(Some(error));
                    }
                }
            }
            Err(failure) => ctx.failure.set(Some(failure)),
        }
        ctx.loading.set(false);
    });
}

fn maint_request_ready(ctx: MaintCtx) -> bool {
    let line = ctx
        .line
        .get()
        .trim()
        .parse::<u32>()
        .ok()
        .is_some_and(|value| value > 0);
    let cost = ctx
        .cost
        .get()
        .trim()
        .parse::<u32>()
        .ok()
        .is_some_and(|value| value <= 1000);
    line && cost
}

fn maint_request(ctx: MaintCtx) {
    let line = ctx
        .line
        .get_untracked()
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|value| *value > 0);
    let cost = ctx
        .cost
        .get_untracked()
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|value| *value <= 1000);
    let (Some(line), Some(cost_cents)) = (line, cost) else {
        return;
    };
    maint_command(
        ctx,
        serde_json::json!({"op": "request", "line": line, "cost_cents": cost_cents}),
    );
}

fn maint_confirm(ctx: MaintCtx) {
    if !ctx.authorized.get_untracked() {
        return;
    }
    let Some(id) = ctx.selected.get_untracked() else {
        return;
    };
    maint_command(
        ctx,
        serde_json::json!({"op": "confirm", "id": id, "authorized": true}),
    );
}

fn maint_cancel(ctx: MaintCtx) {
    let Some(id) = ctx.selected.get_untracked() else {
        return;
    };
    maint_command(ctx, serde_json::json!({"op": "cancel", "id": id}));
}

fn maint_complete(ctx: MaintCtx) {
    let Some(id) = ctx.selected.get_untracked() else {
        return;
    };
    let (Some(success), Some(address)) = (
        ctx.complete_success.get_untracked(),
        ctx.complete_address.get_untracked(),
    ) else {
        return;
    };
    maint_command(
        ctx,
        serde_json::json!({"op": "complete", "id": id, "success": success, "address": address}),
    );
}

fn maint_output(ctx: MaintCtx) -> impl IntoView {
    move || {
        let loading = ctx.loading.get();
        let ledger = ctx.ledger.get();
        let failure = ctx.failure.get();
        let notice = ctx.notice.get();
        if loading {
            return view! { <Loading label="正在读取维护账本" rows=2/> }.into_view();
        }
        let now = (api::now_ms() / 1000).max(0) as u64;
        let mut parts: Vec<View> = Vec::new();
        if let Some(text) = notice.clone() {
            parts.push(view! { <Notice tone=Tone::Warn>{text}</Notice> }.into_view());
        }
        if let Some(error) = failure.clone() {
            parts.push(
                view! { <ErrorState failure=error retry=Some(Callback::new(move |_| maint_read(ctx)))/> }
                    .into_view(),
            );
        }
        match ledger.clone() {
            Some(ledger) => parts.push(maint_ledger_view(ctx, ledger, now).into_view()),
            None if failure.is_none() => {
                parts.push(
                    view! { <span class="empty-inline">"尚未读取账本：点击「刷新记录」读取。"</span> }
                        .into_view(),
                );
            }
            None => {}
        }
        view! { <div class="stack maint-output-body">{parts}</div> }.into_view()
    }
}

fn maint_ledger_view(ctx: MaintCtx, ledger: MaintLedger, now: u64) -> impl IntoView {
    let timeout = ledger.timeout_seconds;
    let budget = ledger.hourly_budget_cents;
    let per_line_limit = ledger.per_line_hourly_limit;
    let confirmed: Vec<&MaintWindow> = ledger
        .windows
        .iter()
        .filter(|window| {
            let at = window.confirmed_at.or_else(|| {
                window
                    .history
                    .iter()
                    .find(|transition| transition.phase == "confirmed")
                    .and_then(|transition| transition.at)
            });
            at.is_some_and(|at| now.saturating_sub(at) < 3600)
        })
        .collect();
    let spent: u32 = confirmed.iter().map(|window| window.cost_cents).sum();
    let fraction = if budget > 0 {
        (spent as f64 / budget as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let budget_tone = if budget > 0 && spent > budget {
        "danger"
    } else if fraction >= 0.8 {
        "warn"
    } else {
        "success"
    };
    let mut per_line: Vec<(u32, u32)> = Vec::new();
    for window in &confirmed {
        match per_line.iter_mut().find(|(line, _)| *line == window.line) {
            Some((_, count)) => *count += 1,
            None => per_line.push((window.line, 1)),
        }
    }
    let timeline_rows = maint_timeline_rows(&ledger);
    let distinct_times: Vec<i64> = {
        let mut times: Vec<i64> = timeline_rows
            .iter()
            .flat_map(|row| row.events.iter().map(|event| event.t_ms))
            .collect();
        times.sort_unstable();
        times.dedup();
        times
    };
    let has_timeline = distinct_times.len() >= 2;
    let windows: Vec<MaintWindow> = ledger.windows.iter().rev().cloned().collect();
    let active: Vec<MaintWindow> = ledger
        .windows
        .iter()
        .filter(|window| maint_active(&window.phase))
        .cloned()
        .collect();
    let active_empty = active.is_empty();
    let windows_empty = windows.is_empty();
    let records_rows: Vec<Vec<String>> = ledger
        .windows
        .iter()
        .map(|window| {
            vec![
                format!("#{}", window.id),
                format!("#{}", window.line),
                format!("{} 分", window.cost_cents),
                maint_phase_word(&window.phase).to_string(),
                window
                    .requested_at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "未观察".into()),
                window
                    .confirmed_at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "未观察".into()),
                window
                    .at
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "未观察".into()),
                if matches!(window.phase.as_str(), "succeeded" | "failed") {
                    maint_address_word(window.address.as_deref()).to_string()
                } else {
                    "—".into()
                },
            ]
        })
        .collect();

    view! {
        <div class="stack maint-ledger-body">
            <div class="maint-budget">
                <div class="maint-budget-head">
                    <span class="meta">"最近 3600 秒已确认费用"</span>
                    <span class="stat-inline">
                        <span class="stat-value">{fmt::count(spent as u64)}</span>
                        <span class="stat-label">{format!(" / {budget} 分")}</span>
                    </span>
                    <span class="grow"></span>
                    <span class="meta">{format!("每条线路每小时 {per_line_limit} 次")}</span>
                </div>
                <div class="bar-track maint-budget-track" role="img"
                    aria-label=format!("最近 3600 秒已确认费用 {spent} 分，每小时预算 {budget} 分")>
                    <span class="bar-fill" data-tone=budget_tone style=format!("width:{:.1}%", fraction * 100.0)></span>
                </div>
                <div class="kv-inline maint-budget-kv">
                    <span><span class="k">"请求有效期"</span><span class="mono">{if timeout > 0 { fmt::duration_secs(timeout) } else { "未观察".into() }}</span></span>
                    <span><span class="k">"执行方"</span><span class="mono">{if ledger.execution.is_empty() { "未观察".into() } else { ledger.execution.clone() }}</span></span>
                    <span><span class="k">"影响"</span><span class="meta break">{if ledger.impact.is_empty() { "未观察".into() } else { ledger.impact.clone() }}</span></span>
                </div>
                {(!per_line.is_empty()).then(|| view! {
                    <div class="maint-per-line">
                        {per_line.iter().map(|(line, count)| {
                            let chip_tone = if *count >= per_line_limit { "warn" } else { "success" };
                            let chip_width = (*count as f64 / per_line_limit.max(1) as f64 * 100.0).min(100.0);
                            view! {
                                <span class="maint-per-line-chip">
                                    <span class="meta">"线路"</span>
                                    <span class="mono">{format!("#{line}")}</span>
                                    <span class="meta">{format!("{count} / {per_line_limit}")}</span>
                                    <span class="bar-track maint-per-line-track" aria-hidden="true">
                                        <span class="bar-fill" data-tone=chip_tone
                                            style=format!("width:{chip_width:.0}%")></span>
                                    </span>
                                </span>
                            }
                        }).collect_view()}
                    </div>
                })}
            </div>
            {has_timeline.then(|| view! {
                <Timeline title="窗口阶段时间线" rows=timeline_rows evidence=Some("observed".into())
                    aria_label=Some("各维护窗口的阶段变化时间线".into()) lane_height=24/>
            })}
            {if windows_empty {
                view! { <span class="empty-inline">"暂无维护请求"</span> }.into_view()
            } else {
                view! {
                    <div class="maint-windows">
                        {windows.iter().map(|window| {
                            let chain = maint_chain(window);
                            let last = chain.len().saturating_sub(1);
                            let address_word = matches!(window.phase.as_str(), "succeeded" | "failed")
                                .then(|| maint_address_word(window.address.as_deref()));
                            let phase_l1 = maint_phase_l1(&window.phase).to_string();
                            let chain_label = format!("请求 #{} 的阶段链", window.id);
                            view! {
                                <div class="maint-window" data-window-id=window.id.to_string() data-phase=window.phase.clone()>
                                    <div class="maint-window-head">
                                        <span class="mono">{format!("#{}", window.id)}</span>
                                        <span class="meta">"线路"</span>
                                        <span class="mono">{format!("#{}", window.line)}</span>
                                        <StatusGlyph l1=phase_l1 weak=Some(true)/>
                                        <span class="meta" data-status-text>{maint_phase_word(&window.phase)}</span>
                                        <span class="mono">{format!("{} 分", window.cost_cents)}</span>
                                        {address_word.map(|word| view! {
                                            <span class="meta">"地址变化 " <span class="sys-fact-value">{word}</span></span>
                                        })}
                                        <span class="grow"></span>
                                        {window.at.map(|at| view! {
                                            <span class="meta">"更新于 " <RelativeTime at=maint_rfc3339(at)/></span>
                                        })}
                                    </div>
                                    <div class="step-chain maint-window-chain" aria-label=chain_label>
                                        {chain.iter().enumerate().map(|(index, (label, state))| view! {
                                            <span class="step-node" data-state=*state>
                                                <span class="step-mark" aria-hidden="true"></span>
                                                <span>{*label}</span>
                                            </span>
                                            {(index < last).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                                        }).collect_view()}
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                    <div class="maint-active">
                        <div class="field maint-active-field">
                            <label for="maintenance-id">"活动请求"</label>
                            <select id="maintenance-id" disabled=move || active_empty
                                prop:value=move || ctx.selected.get().map(|id| id.to_string()).unwrap_or_default()
                                on:change=move |event| {
                                    let value = event_target_value(&event);
                                    ctx.authorized.set(false);
                                    ctx.complete_success.set(None);
                                    ctx.complete_address.set(None);
                                    ctx.selected.set(value.parse::<u64>().ok());
                                }>
                                <option value="">{if active_empty { "暂无活动请求" } else { "选择请求以预览" }}</option>
                                {active.iter().map(|window| view! {
                                    <option value=window.id.to_string()>{format!("#{} · 线路 #{} · {} · {} 分", window.id, window.line, maint_phase_word(&window.phase), window.cost_cents)}</option>
                                }).collect_view()}
                            </select>
                        </div>
                        {maint_preview(ctx)}
                    </div>
                }.into_view()
            }}
            <details class="maint-records">
                <summary class="meta">"账本明细表（Unix 秒）"</summary>
                <DataTable caption="维护窗口账本"
                    columns=vec!["请求", "线路", "费用", "阶段", "请求于", "确认于", "更新于", "地址变化"]
                    rows=records_rows
                    numeric=Some(vec![false, false, true, false, true, true, true, false])/>
            </details>
        </div>
    }
}

fn maint_preview(ctx: MaintCtx) -> impl IntoView {
    move || {
        let Some(ledger) = ctx.ledger.get() else {
            return ().into_view();
        };
        let Some(id) = ctx.selected.get() else {
            return ().into_view();
        };
        let Some(window) = ledger
            .windows
            .iter()
            .find(|window| window.id == id)
            .cloned()
        else {
            return ().into_view();
        };
        if !maint_active(&window.phase) {
            return ().into_view();
        }
        let timeout = ledger.timeout_seconds;
        let requested_at = window.requested_at;
        let confirmed_at = window.confirmed_at;
        let deadline_text = move || {
            let _ = ctx.tick.get();
            let now = (api::now_ms() / 1000).max(0) as u64;
            match requested_at {
                Some(at) if timeout > 0 => {
                    let deadline = at.saturating_add(timeout);
                    if now >= deadline {
                        format!("已到期（{} UTC）", maint_hhmm(deadline))
                    } else {
                        format!(
                            "剩余 {}（{} UTC）",
                            fmt::duration_secs(deadline - now),
                            maint_hhmm(deadline)
                        )
                    }
                }
                _ => "未观察".into(),
            }
        };
        let phase_l1 = maint_phase_l1(&window.phase).to_string();
        let is_requested = window.phase == "requested";
        let is_confirmed = window.phase == "confirmed";
        let can_write = move || crate::write_policy::write_entry_allowed(ctx.app.viewport.get());
        let readonly = move || {
            let viewport = ctx.app.viewport.get();
            if crate::write_policy::write_entry_allowed(viewport) {
                return ().into_view();
            }
            let reason = crate::write_policy::readonly_reason(viewport)
                .unwrap_or("视口小于 1024px：降级只读区，写入口已禁用");
            view! { <span class="meta" data-readonly-reason=reason>{reason}</span> }.into_view()
        };
        view! {
            <div class="maint-preview" data-preview-window=window.id.to_string()>
                <div class="maint-preview-head">
                    <span class="mono">{format!("请求 #{}", window.id)}</span>
                    <span class="meta">"线路"</span>
                    <span class="mono">{format!("#{}", window.line)}</span>
                    <StatusGlyph l1=phase_l1 weak=Some(true)/>
                    <span class="mono">{format!("{} 分", window.cost_cents)}</span>
                </div>
                <div class="kv-inline maint-preview-kv">
                    <span>
                        <span class="k">"请求于"</span>
                        {match requested_at {
                            Some(at) => view! { <RelativeTime at=maint_rfc3339(at)/> }.into_view(),
                            None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                        }}
                    </span>
                    <span><span class="k">"到期倒计时"</span><span class="mono">{deadline_text}</span></span>
                    <span>
                        <span class="k">"确认于"</span>
                        {match confirmed_at {
                            Some(at) => view! { <RelativeTime at=maint_rfc3339(at)/> }.into_view(),
                            None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                        }}
                    </span>
                </div>
                <div class="maint-preview-note meta" data-status-text>
                    "该线路的会话可能中断；地址变化不保证。确认仅登记授权，不操作设备。"
                </div>
                <div class="maint-preview-actions">
                    {is_requested.then(|| view! {
                        <label class="maint-check" for="maintenance-authorized">
                            <input type="checkbox" id="maintenance-authorized"
                                on:change=move |event| ctx.authorized.set(event_target_checked(&event))/>
                            <span>"我已核对线路和费用，并授权本次维护"</span>
                        </label>
                    })}
                    {is_requested.then(|| view! {
                        <button type="button" class="button secondary" id="maintenance-confirm"
                            disabled=move || !ctx.authorized.get() || !can_write() || ctx.loading.get()
                            on:click=move |_| maint_confirm(ctx)>"确认维护"</button>
                    })}
                    <button type="button" class="button secondary" id="maintenance-cancel"
                        disabled=move || !can_write() || ctx.loading.get()
                        on:click=move |_| maint_cancel(ctx)>"取消维护"</button>
                    {readonly()}
                </div>
                {is_confirmed.then(|| view! {
                    <form id="maintenance-complete-form" class="maint-complete"
                        on:submit=move |event: web_sys::SubmitEvent| {
                            event.prevent_default();
                            maint_complete(ctx);
                        }>
                        <div class="field">
                            <label for="maintenance-complete-success">"结果"</label>
                            <select id="maintenance-complete-success"
                                on:change=move |event| {
                                    let value = event_target_value(&event);
                                    ctx.complete_success.set(match value.as_str() {
                                        "true" => Some(true),
                                        "false" => Some(false),
                                        _ => None,
                                    });
                                }>
                                <option value="">"选择结果"</option>
                                <option value="true">"成功"</option>
                                <option value="false">"失败"</option>
                            </select>
                        </div>
                        <div class="field">
                            <label for="maintenance-complete-address">"地址变化"</label>
                            <select id="maintenance-complete-address"
                                on:change=move |event| {
                                    let value = event_target_value(&event);
                                    ctx.complete_address.set((!value.is_empty()).then_some(value));
                                }>
                                <option value="">"选择地址变化"</option>
                                <option value="unknown">"unknown（未知）"</option>
                                <option value="shared">"shared（共享）"</option>
                                <option value="changed">"changed（已变化）"</option>
                                <option value="unchanged">"unchanged（未变化）"</option>
                            </select>
                        </div>
                        <button type="submit" class="button secondary" id="maintenance-complete"
                            disabled=move || ctx.complete_success.get().is_none()
                                || ctx.complete_address.get().is_none()
                                || !can_write() || ctx.loading.get()>"登记维护完成"</button>
                    </form>
                })}
            </div>
        }
        .into_view()
    }
}

/// The standalone maintenance tool: request, confirm, complete and cancel a
/// maintenance window. The ledger is read on demand only.
pub fn maintenance_view() -> impl IntoView {
    let app = expect_context::<App>();
    let ctx = MaintCtx {
        app,
        ledger: RwSignal::new(None),
        failure: RwSignal::new(None),
        notice: RwSignal::new(None),
        loading: RwSignal::new(false),
        line: RwSignal::new(String::new()),
        cost: RwSignal::new(String::new()),
        selected: RwSignal::new(None),
        authorized: RwSignal::new(false),
        complete_success: RwSignal::new(None),
        complete_address: RwSignal::new(None),
        tick: RwSignal::new(0u32),
    };
    // The countdown ticks once a second; nothing is fetched by the timer.
    let interval = set_interval_with_handle(
        move || ctx.tick.update(|value| *value = value.wrapping_add(1)),
        Duration::from_millis(1000),
    );
    on_cleanup(move || {
        if let Ok(handle) = interval {
            handle.clear();
        }
    });
    let can_write = move || crate::write_policy::write_entry_allowed(app.viewport.get());
    view! {
        <div class="view maint-view" data-view-id="maintenance" data-view-route="/maintenance" data-view-state="ready">
            <nav data-breadcrumb aria-label="面包屑">
                <a href="/overview" on:click=move |event| { crate::state::on_link(app, &event, "/overview") }>"总览"</a>
                <span aria-hidden="true">"/"</span>
                <span>"维护窗口"</span>
            </nav>
            <div class="page-header">
                <div class="page-header-main">
                    <h1 data-page-title>"维护窗口" <span class="view-id">"/maintenance"</span></h1>
                    <div class="page-header-meta">
                        <EvidenceBadge evidence="observed"/>
                        <span class="chip">"外部人员手动执行"</span>
                    </div>
                    <p data-page-note>"维护窗口由外部人员手动执行：请求、确认授权、完成后登记结果或取消。"</p>
                </div>
            </div>
            <div class="maint-first-screen">
                <section data-block="request" class="panel maint-request">
                    <div class="panel-head">
                        <h2>"新建维护请求"</h2>
                        <span class="grow"></span>
                        {move || {
                            let viewport = app.viewport.get();
                            if crate::write_policy::write_entry_allowed(viewport) {
                                return ().into_view();
                            }
                            let reason = crate::write_policy::readonly_reason(viewport)
                                .unwrap_or("视口小于 1024px：降级只读区，写入口已禁用");
                            view! { <span class="meta" data-readonly-reason=reason>{reason}</span> }.into_view()
                        }}
                    </div>
                    <div class="maint-form">
                        <div class="field">
                            <label for="maintenance-line">"线路编号（正整数）"</label>
                            <input id="maintenance-line" type="text" inputmode="numeric" autocomplete="off"
                                disabled=move || ctx.loading.get() || !can_write()
                                prop:value=move || ctx.line.get()
                                on:input=move |event| ctx.line.set(event_target_value(&event))/>
                        </div>
                        <div class="field">
                            <label for="maintenance-cost">"预计费用（0 至 1000 分）"</label>
                            <input id="maintenance-cost" type="text" inputmode="numeric" autocomplete="off"
                                disabled=move || ctx.loading.get() || !can_write()
                                prop:value=move || ctx.cost.get()
                                on:input=move |event| ctx.cost.set(event_target_value(&event))/>
                        </div>
                        <button type="button" class="button primary" id="maintenance-request"
                            disabled=move || ctx.loading.get() || !maint_request_ready(ctx) || !can_write()
                            on:click=move |_| maint_request(ctx)>"提交请求"</button>
                    </div>
                    <div class="kv-inline maint-request-kv">
                        <span><span class="k">"执行方"</span><span class="meta">"外部人员手动"</span></span>
                        <span><span class="k">"确认含义"</span><span class="meta">"仅登记授权"</span></span>
                        <span><span class="k">"完成登记"</span><span class="meta">"成功/失败与地址变化分开"</span></span>
                    </div>
                </section>
                <section data-block="ledger" class="panel maint-ledger">
                    <div class="panel-head">
                        <h2>"维护账本"</h2>
                        <span class="grow"></span>
                        <button type="button" class="button secondary" id="maintenance-status"
                            disabled=move || ctx.loading.get()
                            on:click=move |_| maint_read(ctx)>"刷新记录"</button>
                    </div>
                    <div id="maintenance-output" class="maint-output" aria-live="polite">
                        {maint_output(ctx)}
                    </div>
                </section>
            </div>
        </div>
    }
}
