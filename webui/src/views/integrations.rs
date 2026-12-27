//! V-35 容器, V-36 动态 DNS and V-37 规则数据集 — design-state gap views.
//!
//! Docker management, DDNS jobs/providers and geo/rule-data sets have no API.
//! Each view renders the declared gap plus an illustrative blueprint marked
//! 示意（非事实） that answers the operator questions structurally; no runtime
//! value is invented and every value slot says 未观察.
use crate::api::ApiFailure;
use crate::components::primitives::*;
use crate::view_meta;
use crate::views::ViewPage;
use leptos::*;

/// The planned loading / error / empty designs for a view with no backend.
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
        <div class="step-chain intg-chain" aria-label=label>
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

// --- V-35 容器 ---------------------------------------------------------------

const CONTAINER_LIFECYCLE: [&str; 5] = ["created", "started", "running", "stopped", "removed"];

const CONTAINER_ROWS: [(&str, &str, &str); 3] = [
    ("容器 A", "镜像 A", "未观察"),
    ("容器 B", "镜像 B", "未观察"),
    ("容器 C", "镜像 C", "未观察"),
];

const NETWORK_MODES: [(&str, &str, &str); 3] = [
    ("bridge", "注册到 loimi 网络", "流量接管独立"),
    ("host", "共享宿主网络栈", "无独立网络"),
    ("none", "仅回环", "无外部网络"),
];

const DELETE_FACTS: [(&str, &str); 3] = [
    ("容器删除", "不可逆：删除后无法恢复容器对象"),
    ("卷", "不删除：卷与容器内业务数据归外部系统"),
    ("确认", "需确认：删除前必须核对容器实际 ID，不是名称"),
];

/// V-35: container objects (created ≠ started), network registration vs traffic
/// handoff, and the irreversibility of deletion.
pub fn docker_view() -> impl IntoView {
    let view = view_meta::view("V-35").unwrap();
    let body = view! {
        <div class="stack intg-view">
            <GapState status="设计未实现"
                note="Docker 管理、网络注册与流量交接均无 API；下方为设计态结构，容器与网络值一律未观察。".into()/>
            <div class="intg-first-screen">
                <section data-block="containers" data-q="containers" class="panel intg-containers">
                    <div class="panel-head">
                        <h2>"容器与镜像"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    {design_chain(&CONTAINER_LIFECYCLE, "容器生命周期（设计态）")}
                    <div class="intg-container-grid" role="table" aria-label="容器与镜像（设计态）">
                        <div class="intg-container-row intg-container-head" role="row">
                            <span role="columnheader">"容器 ID"</span>
                            <span role="columnheader">"镜像"</span>
                            <span role="columnheader">"created"</span>
                            <span role="columnheader">"started"</span>
                            <span role="columnheader">"运行态"</span>
                        </div>
                        {CONTAINER_ROWS.iter().map(|(container, image, _)| view! {
                            <div class="intg-container-row" role="row">
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="mono" role="cell">{*image}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="meta" role="cell">{*container}</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline intg-container-kv">
                        <span><span class="k">"容器标识"</span><span class="meta" data-gap-note>"容器实际 ID，不是名称"</span></span>
                        <span><span class="k">"created / started"</span><span class="meta" data-gap-note>"两个步骤：created=true, started=false 是合法中间态"</span></span>
                        <span><span class="k">"daemon 不可达"</span><span class="meta" data-gap-note>"与「没有容器」是两个不同状态"</span></span>
                    </div>
                    <div class="intg-empty-modes">
                        <span class="intg-mode" data-mode="daemon-down">
                            <StatusGlyph l1="未知" weak=Some(true)/>
                            <span class="meta">"daemon 不可达"</span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                        <span class="intg-mode" data-mode="no-containers">
                            <StatusGlyph l1="尚未核查" weak=Some(true)/>
                            <span class="meta">"没有容器"</span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                    </div>
                </section>

                <section data-block="networks" data-q="networks" class="panel intg-networks">
                    <div class="panel-head">
                        <h2>"网络注册与流量交接"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="intg-network-grid" role="table" aria-label="容器网络与流量交接（设计态）">
                        <div class="intg-network-row intg-network-head" role="row">
                            <span role="columnheader">"网络模式"</span>
                            <span role="columnheader">"注册到 loimi 网络"</span>
                            <span role="columnheader">"流量交接"</span>
                            <span role="columnheader">"值"</span>
                        </div>
                        {NETWORK_MODES.iter().map(|(mode, registered, handoff)| view! {
                            <div class="intg-network-row" role="row">
                                <span class="mono" role="cell">{*mode}</span>
                                <span class="meta" role="cell">{*registered}</span>
                                <span class="meta" role="cell">{*handoff}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="intg-network-split">
                        <div class="intg-network-card">
                            <span class="meta">"注册"</span>
                            <span class="secondary">"容器接入某个网络"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="intg-network-arrow" aria-hidden="true">"≠"</div>
                        <div class="intg-network-card">
                            <span class="meta">"流量交接"</span>
                            <span class="secondary">"流量被 loimi 接管"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "网络注册成功 ≠ 流量交接已安装：两件事分开报告；容器对象不等于网络 flow。"
                    </span>
                </section>

                <section data-block="delete" data-q="delete" class="panel intg-delete">
                    <div class="panel-head">
                        <h2>"删除的影响"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="intg-delete-grid">
                        {DELETE_FACTS.iter().map(|(title, detail)| view! {
                            <div class="intg-delete-card">
                                <span class="intg-delete-title">{*title}</span>
                                <span class="meta">{*detail}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline intg-delete-kv">
                        <span><span class="k">"删除入口"</span><span class="meta" data-gap-note>"不可逆操作，需确认"</span></span>
                        <span><span class="k">"卷"</span><span class="meta" data-gap-note>"容器删除不删除卷"</span></span>
                        <span><span class="k">"重试"</span><span class="meta" data-gap-note>"start 失败但容器已创建时先 inspect 同一对象，不按名字盲创建第二个"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "删除容器不可逆；卷与容器内业务数据归外部系统，不在 loimi 的删除范围内。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-36 动态 DNS -----------------------------------------------------------

const DDNS_FAMILIES: [(&str, &str, &str); 2] = [
    ("IPv4 (A)", "本地地址来源", "未观察"),
    ("IPv6 (AAAA)", "本地地址来源", "未观察"),
];

const DDNS_RETRY_STAGES: [&str; 3] = ["fetch 地址", "provider 请求", "远端确认"];

const DDNS_RULES: [(&str, &str); 4] = [
    ("按 record / family 记账", "IPv4 成功不代表 IPv6 成功"),
    (
        "job id ≠ sync op id",
        "任务 id 与同步操作 id 不是同一个标识",
    ),
    ("本地取消 ≠ 远端撤销", "取消只是请求，不证明远端记录已撤销"),
    ("本地删除 ≠ 远端消失", "删除本地配置不证明远端记录消失"),
];

/// V-36: per-record/per-family sync accounting, next-sync schedule (unobserved)
/// and the fetch → provider → remote-confirm retry chain.
pub fn ddns_view() -> impl IntoView {
    let view = view_meta::view("V-36").unwrap();
    let body = view! {
        <div class="stack intg-view">
            <GapState status="设计未实现"
                note="DDNS 任务与 provider 配置均无 API；下方为设计态结构，同步结果与时间一律未观察。".into()/>
            <div class="intg-first-screen">
                <section data-block="sync" data-q="sync" class="panel intg-sync">
                    <div class="panel-head">
                        <h2>"记录与地址族同步"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="intg-sync-matrix" role="table" aria-label="record × family 同步结果（设计态）">
                        <div class="intg-sync-row intg-sync-head" role="row">
                            <span role="columnheader">"family"</span>
                            <span role="columnheader">"本地地址"</span>
                            <span role="columnheader">"远端结果"</span>
                            <span role="columnheader">"上次成功"</span>
                            <span role="columnheader">"值"</span>
                        </div>
                        {DDNS_FAMILIES.iter().map(|(family, source, _)| view! {
                            <div class="intg-sync-row" role="row">
                                <span class="mono" role="cell">{*family}</span>
                                <span class="meta" role="cell">{*source}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="intg-id-row">
                        <span class="intg-id-card">
                            <span class="meta">"job id"</span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                        <span class="intg-id-sep" aria-hidden="true">"≠"</span>
                        <span class="intg-id-card">
                            <span class="meta">"sync op id"</span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                        <span class="intg-id-card">
                            <span class="meta">"provider profile"</span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "按 record/family 分别记账：IPv4 成功不代表 IPv6 成功；本地取消不证明远端已撤销。"
                    </span>
                </section>

                <section data-block="schedule" data-q="schedule" class="panel intg-schedule">
                    <div class="panel-head">
                        <h2>"下次同步"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="intg-schedule-grid">
                        <div class="intg-schedule-card">
                            <span class="meta">"下次同步"</span>
                            <span class="unobserved intg-schedule-value">"未观察"</span>
                            <span class="meta">"间隔"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="intg-schedule-card">
                            <span class="meta">"触发条件"</span>
                            <span class="secondary">"地址变化事件"</span>
                            <span class="meta">"手动 sync"</span>
                            <span class="secondary">"重复占用 vs 自动触发合并为 pending"</span>
                        </div>
                    </div>
                    <div class="intg-schedule-timeline" aria-label="同步时序（设计态）">
                        <span class="intg-schedule-mark" data-mark="now">"现在"</span>
                        <span class="intg-schedule-mark" data-mark="next">"下次同步"</span>
                        <span class="intg-schedule-mark" data-mark="remote">"远端确认"</span>
                    </div>
                    <div class="kv-inline intg-schedule-kv">
                        <span><span class="k">"地址来源"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"最近一次 sync"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"provider 凭据"</span><span class="meta" data-gap-note>"与证书材料共享凭据边界"</span></span>
                    </div>
                </section>

                <section data-block="retry" data-q="retry" class="panel intg-retry">
                    <div class="panel-head">
                        <h2>"失败重试阶段"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    {design_chain(&DDNS_RETRY_STAGES, "重试阶段链（设计态）")}
                    <div class="intg-retry-grid">
                        {DDNS_RETRY_STAGES.iter().map(|stage| view! {
                            <div class="intg-retry-card">
                                <span class="intg-retry-name">{*stage}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline intg-retry-kv">
                        <span><span class="k">"远端超时"</span><span class="meta" data-gap-note>"先查询现状再重试"</span></span>
                        <span><span class="k">"凭证缺失"</span><span class="meta" data-gap-note>"在 provider 阶段失败"</span></span>
                        <span><span class="k">"部分 family 失败"</span><span class="meta" data-gap-note>"另一 family 的结果不代替它"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "fetch → provider → 远端确认三段分报；本地取消只是请求，不证明远端已撤销。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-37 规则数据集 ---------------------------------------------------------

const RULE_VERSION_CHAIN: [&str; 3] = ["raw 摘要", "snapshot 摘要", "已加载 revision"];

const RULE_BUILD_STAGES: [&str; 3] = ["fetch", "build", "apply"];

const RULE_CONSUMERS: [(&str, &str, &str, &str); 3] = [
    ("V-12 分流策略", "规则消费方", "TXT / DAT", "未观察"),
    ("V-13 DNS 视图", "DNS 消费方", "TXT", "未观察"),
    ("AdGuard", "外部消费方", "AdGuard", "未观察"),
];

const RULE_FORMATS: [&str; 3] = ["TXT", "DAT", "AdGuard"];

/// V-37: the raw → snapshot → loaded version chain, the three separate build
/// results and the consumers that install the dataset.
pub fn rule_data_view() -> impl IntoView {
    let view = view_meta::view("V-37").unwrap();
    let body = view! {
        <div class="stack intg-view">
            <GapState status="设计未实现"
                note="geo/规则数据集的版本、构建与消费安装均无 API；下方为设计态结构，摘要与结果一律未观察。".into()/>
            <div class="intg-first-screen">
                <section data-block="version" data-q="version" class="panel intg-version">
                    <div class="panel-head">
                        <h2>"版本链"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    {design_chain(&RULE_VERSION_CHAIN, "规则数据版本链（设计态）")}
                    <div class="intg-version-grid">
                        {RULE_VERSION_CHAIN.iter().map(|stage| view! {
                            <div class="intg-version-card">
                                <span class="meta">{*stage}</span>
                                <span class="unobserved">"未观察"</span>
                                <span class="meta">"摘要"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline intg-version-kv">
                        <span><span class="k">"raw digest"</span><span class="meta" data-gap-note>"下载输入的摘要"</span></span>
                        <span><span class="k">"snapshot digest"</span><span class="meta" data-gap-note>"构建产物的摘要"</span></span>
                        <span><span class="k">"已加载 revision"</span><span class="meta" data-gap-note>"消费方实际加载的版本"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "raw 摘要 ≠ snapshot 摘要 ≠ 已加载 revision；下载状态不是网络安装 epoch。"
                    </span>
                </section>

                <section data-block="build" data-q="build" class="panel intg-build">
                    <div class="panel-head">
                        <h2>"构建三段结果"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    {design_chain(&RULE_BUILD_STAGES, "构建阶段链（设计态）")}
                    <div class="intg-build-grid">
                        {RULE_BUILD_STAGES.iter().map(|stage| view! {
                            <div class="intg-build-card">
                                <span class="intg-build-name">{*stage}</span>
                                <span class="unobserved">"未观察"</span>
                                <span class="meta">"独立结果"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline intg-build-kv">
                        <span><span class="k">"fetch 完成"</span><span class="meta" data-gap-note>"拿到 raw"</span></span>
                        <span><span class="k">"snapshot 可用"</span><span class="meta" data-gap-note>"build 产物"</span></span>
                        <span><span class="k">"规则已发布"</span><span class="meta" data-gap-note>"apply 完成"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "fetch → build → apply 三段分报；构建成功 ≠ 已加载，apply 失败不宣称规则已更新。"
                    </span>
                </section>

                <section data-block="consumers" data-q="consumers" class="panel intg-consumers">
                    <div class="panel-head">
                        <h2>"消费方安装"</h2>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="illustrative"/>
                    </div>
                    <div class="intg-consumer-grid" role="table" aria-label="规则数据消费方（设计态）">
                        <div class="intg-consumer-row intg-consumer-head" role="row">
                            <span role="columnheader">"消费方"</span>
                            <span role="columnheader">"角色"</span>
                            <span role="columnheader">"格式"</span>
                            <span role="columnheader">"已安装"</span>
                        </div>
                        {RULE_CONSUMERS.iter().map(|(consumer, role, format, _)| view! {
                            <div class="intg-consumer-row" role="row">
                                <span class="mono" role="cell">{*consumer}</span>
                                <span class="meta" role="cell">{*role}</span>
                                <span class="meta" role="cell">{*format}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="intg-format-row">
                        <span class="meta">"来源格式"</span>
                        {RULE_FORMATS.iter().map(|format| view! {
                            <span class="chip">{*format}</span>
                        }).collect_view()}
                        <span class="meta" data-gap-note>"格式与转换结果分开"</span>
                    </div>
                    <div class="kv-inline intg-consumer-kv">
                        <span><span class="k">"V-12"</span><span class="meta" data-gap-note>"规则消费它"</span></span>
                        <span><span class="k">"V-13"</span><span class="meta" data-gap-note>"DNS 消费它"</span></span>
                        <span><span class="k">"旧生效 snapshot"</span><span class="meta" data-gap-note>"build 失败时保留"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "消费方装上了吗：每个消费方独立记录加载 revision；替换数据集会改变全部匹配结果。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}
