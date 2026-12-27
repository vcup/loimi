//! V-21 证书材料与签发 and V-22 信任关系与终结范围 — design-state gap views.
//!
//! Neither ACME/certificate material nor trust stores/termination have an API.
//! Both views render the declared gap plus an illustrative blueprint (marked
//! `示意（非事实）`) that answers the first-screen questions structurally; no
//! runtime value is invented and every value slot says 未观察.
use crate::api::ApiFailure;
use crate::components::primitives::*;
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use leptos::*;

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

// --- V-21 证书材料与签发 -----------------------------------------------------

const MATERIAL_STATES: [&str; 8] = [
    "候选",
    "已解析",
    "密钥对",
    "身份",
    "可用",
    "生效",
    "退场",
    "撤销/过期",
];

const ISSUANCE_STATES: [&str; 7] = [
    "已创建",
    "待挑战",
    "挑战处理",
    "就绪",
    "finalize",
    "候选可用",
    "完成",
];

const PURPOSES: [(&str, &str); 4] = [
    ("API", "管理 API 服务端证书"),
    ("gateway", "网关入站 listener"),
    ("leaf", "本地检查 leaf"),
    ("mTLS", "mTLS 客户端凭据"),
];

/// V-21: material serving lanes, the issuance operation chain and expiry lanes.
pub fn certs_view() -> impl IntoView {
    let view = view_meta::view("V-21").unwrap();
    let app = expect_context::<App>();
    let to_tls = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/trust/tls");
    };
    let body = view! {
        <div class="stack trust-view">
            <GapState status="设计未实现"
                note="ACME 账户、证书材料与签发/续期/撤销均无 API；下方为设计态结构，数值一律未观察。".into()/>
            <div class="trust-first-screen">
                <section data-block="serving" data-q="serving" class="trust-serving">
                    <h2>"可服务材料" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="trust-track" aria-label="材料状态机（设计态）">
                        {MATERIAL_STATES.iter().enumerate().map(|(index, word)| view! {
                            <span class="trust-track-seg" data-state="unknown" data-index=index>
                                <span class="trust-track-dot" aria-hidden="true"></span>
                                <span class="trust-track-word">{*word}</span>
                            </span>
                        }).collect_view()}
                    </div>
                    <div class="trust-purposes">
                        {PURPOSES.iter().map(|(purpose, detail)| view! {
                            <div class="trust-purpose">
                                <div class="trust-purpose-head">
                                    <span class="trust-purpose-name mono">{*purpose}</span>
                                    <span class="meta">{*detail}</span>
                                </div>
                                <div class="trust-purpose-row">
                                    <span class="meta">"当前材料"</span>
                                    <span class="unobserved">"未观察"</span>
                                    <span class="meta">"revision"</span>
                                    <span class="unobserved">"未观察"</span>
                                    <span class="meta">"fallback"</span>
                                    <span class="unobserved">"未观察"</span>
                                </div>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "材料状态与签发操作是两个独立状态机；处理中不等于旧材料失效。"
                    </span>
                </section>
                <section data-block="issuance" data-q="issuance" class="trust-issuance">
                    <h2>"在签操作" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="trust-issuance-head">
                        <span class="chip">"签发操作 · 虚线轨道"</span>
                        <span class="meta">"在签操作"</span>
                        <span class="unobserved">"未观察"</span>
                    </div>
                    <div class="step-chain trust-chain" aria-label="签发操作状态链（设计态）">
                        {ISSUANCE_STATES.iter().enumerate().map(|(index, word)| {
                            let terminal = index + 1 == ISSUANCE_STATES.len();
                            view! {
                                <span class="step-node" data-state="unknown">
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*word}</span>
                                </span>
                                {(!terminal).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                            }
                        }).collect_view()}
                    </div>
                    <div class="trust-branches">
                        <span class="meta">"终态分支"</span>
                        <span class="chip" data-tone="danger">"失败"</span>
                        <span class="chip" data-tone="warn">"取消请求"</span>
                        <span class="chip">"候选可用"</span>
                    </div>
                    <div class="kv-inline trust-issuance-kv">
                        <span><span class="k">"挑战类型"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"HTTP-01"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"DNS-01"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"远端结果"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                    <span class="viz-caption" data-status-text>
                        "远端结果未知时不得盲重发 finalize；材料过期或撤销后不得回退。"
                    </span>
                </section>
                <section data-block="expiry" data-q="expiry" class="trust-expiry">
                    <h2>"到期与续期" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="trust-expiry-axis" aria-label="到期时间轴（设计态）">
                        <span class="trust-expiry-mark" data-mark="renew">"续期阈值"</span>
                        <span class="trust-expiry-mark" data-mark="expire">"到期"</span>
                        <span class="trust-expiry-mark" data-mark="revoke">"撤销"</span>
                    </div>
                    <div class="trust-expiry-lanes">
                        {PURPOSES.iter().map(|(purpose, _)| view! {
                            <div class="trust-expiry-lane">
                                <span class="trust-expiry-name mono">{*purpose}</span>
                                <span class="trust-expiry-track" aria-hidden="true">
                                    <span class="trust-expiry-fill" style="width:0%"></span>
                                </span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline trust-expiry-kv">
                        <span><span class="k">"到期倒计时"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"续期阈值"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"notBefore"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"notAfter"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                    <a class="button ghost trust-link" href="/trust/tls" on:click=to_tls>
                        "材料用于哪个 listener"
                        {crate::icons::icon("chevron-right", 14)}
                    </a>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-22 信任关系与终结范围 -------------------------------------------------

const DIRECTIONS: [(&str, &str); 4] = [
    ("客户端 → loimi", "入站握手验证 loimi 材料"),
    ("loimi → 源站", "上游 TLS 验证源站"),
    ("loimi → 出口节点", "出站 TLS 验证节点"),
    ("服务端 → 客户端", "客户端验证 loimi"),
];

const STORES: [&str; 3] = ["系统信任库", "loimi CA", "应用自定义 CA"];

const TERMINATION_STEPS: [&str; 6] = [
    "入站 TCP",
    "ClientHello / SNI",
    "终结选择",
    "客户端侧 TLS",
    "源站侧 TLS",
    "上游",
];

const UNKNOWN_CAUSES: [&str; 4] = [
    "信任库不可读",
    "验证方向未配置",
    "客户端未出示 CA",
    "客户端库未知",
];

/// V-22: the four verification directions, the termination path and the meaning
/// of an unknown trust relation.
pub fn tls_view() -> impl IntoView {
    let view = view_meta::view("V-22").unwrap();
    let app = expect_context::<App>();
    let to_certs = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/trust/certs");
    };
    let body = view! {
        <div class="stack trust-view">
            <GapState status="设计未实现"
                note="信任库、验证方向与终结配置均无 API；下方为设计态结构，关系值一律未观察。".into()/>
            <div class="trust-first-screen">
                <section data-block="trust" data-q="trust" class="trust-matrix">
                    <h2>"信任关系" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="trust-matrix-grid" role="table" aria-label="验证方向 × 信任库（设计态）">
                        <div class="trust-matrix-row trust-matrix-head" role="row">
                            <span class="trust-matrix-corner" role="columnheader">"方向 / 信任库"</span>
                            {STORES.iter().map(|store| view! {
                                <span class="trust-matrix-col" role="columnheader">{*store}</span>
                            }).collect_view()}
                        </div>
                        {DIRECTIONS.iter().map(|(direction, detail)| view! {
                            <div class="trust-matrix-row" role="row">
                                <span class="trust-matrix-rowhead" role="rowheader">
                                    <span class="mono">{*direction}</span>
                                    <span class="meta">{*detail}</span>
                                </span>
                                {STORES.iter().map(|store| view! {
                                    <span class="trust-matrix-cell" role="cell">
                                        <span class="matrix-cell" data-state="unknown"
                                            title=format!("未观察：{direction} × {store}")
                                            aria-label=format!("{direction} × {store}：未知")>
                                            "?"
                                        </span>
                                    </span>
                                }).collect_view()}
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="legend-row trust-legend" aria-label="关系取值图例（设计态）">
                        <span><span class="trust-legend-swatch" data-state="accept" aria-hidden="true"></span>"接受"</span>
                        <span><span class="trust-legend-swatch" data-state="reject" aria-hidden="true"></span>"拒绝"</span>
                        <span><span class="trust-legend-swatch" data-state="unknown" aria-hidden="true"></span>"未知"</span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "四个验证方向互不代用；未知是合法值，不得探测客户端是否信任。"
                    </span>
                </section>
                <section data-block="termination" data-q="termination" class="trust-termination">
                    <h2>"终结路径" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="step-chain trust-chain" aria-label="终结路径（设计态）">
                        {TERMINATION_STEPS.iter().enumerate().map(|(index, word)| {
                            let terminal = index + 1 == TERMINATION_STEPS.len();
                            view! {
                                <span class="step-node" data-state="unknown">
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*word}</span>
                                </span>
                                {(!terminal).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                            }
                        }).collect_view()}
                    </div>
                    <div class="trust-termination-scope">
                        <span class="meta">"终结范围"</span>
                        <div class="trust-scope-row">
                            <span class="chip">"不介入"</span>
                            <span class="chip">"仅客户端侧"</span>
                            <span class="chip">"双侧"</span>
                            <span class="meta">"当前范围"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <div class="kv-inline trust-termination-kv">
                        <span><span class="k">"生效点"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"在途连接"</span><span class="meta">"不翻转"</span></span>
                        <span><span class="k">"握手失败"</span><span class="meta">"不保证原地回退"</span></span>
                    </div>
                    <a class="button ghost trust-link" href="/trust/certs" on:click=to_certs>
                        "终结使用的材料"
                        {crate::icons::icon("chevron-right", 14)}
                    </a>
                </section>
                <section data-block="unknown" data-q="unknown" class="trust-unknown">
                    <h2>"未知是什么" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="trust-tristate" aria-label="接受 / 拒绝 / 未知三态分布（设计态）">
                        <span class="trust-tristate-bar" role="img" aria-label="接受 / 拒绝 / 未知三态分布（设计态，数值未观察）">
                            <span class="trust-tristate-seg" data-state="accept" style="flex:1">"接受"</span>
                            <span class="trust-tristate-seg" data-state="reject" style="flex:1">"拒绝"</span>
                            <span class="trust-tristate-seg" data-state="unknown" style="flex:1">"未知"</span>
                        </span>
                        <span class="meta">"三态各自计数；当前分布" <span class="unobserved">"未观察"</span></span>
                    </div>
                    <div class="trust-unknown-list">
                        {UNKNOWN_CAUSES.iter().map(|cause| view! {
                            <div class="trust-unknown-row">
                                <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                <span class="meta">{*cause}</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "未知不得显示为拒绝或接受；不得提供探测客户端信任的动作。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}
