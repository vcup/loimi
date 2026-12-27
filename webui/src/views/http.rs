//! V-23 反向代理规则, V-24 HTTP 交换 and V-25 应用宿主与插件视图 — design-state
//! gap views. None of the three has a backend endpoint; each renders the
//! declared gap plus an illustrative blueprint that answers the operator
//! questions structurally and leaves every value slot 未观察.
use crate::api::ApiFailure;
use crate::components::primitives::*;
use crate::view_meta;
use crate::views::ViewPage;
use leptos::*;

/// Planned loading / error / empty designs for a view with no backend.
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

// --- V-23 反向代理规则 -------------------------------------------------------

const PRECEDENCE: [(&str, &str); 4] = [
    ("精确 host", "exact host"),
    ("通配 host", "*.example"),
    ("legacy path", "按段前缀"),
    ("fallback", "默认后端"),
];

const RULE_ROWS: [(&str, &str, &str); 4] = [
    ("app.example.com", "/api", "backend-a"),
    ("*.example.com", "/", "backend-b"),
    ("legacy.example", "/v1/", "backend-c"),
    ("*", "*", "fallback"),
];

const RELOAD_STEPS: [&str; 5] = ["读取配置", "校验", "编译计划", "发布", "生效"];

/// V-23: match precedence, host/path → backend rows and the reload result chain.
pub fn rules_view() -> impl IntoView {
    let view = view_meta::view("V-23").unwrap();
    let body = view! {
        <div class="stack http-view">
            <GapState status="设计未实现"
                note="反向代理规则、listener 与 reload 均无 API；下方为设计态结构，规则值与 reload 结果一律未观察。".into()/>
            <div class="http-first-screen">
                <section data-block="rules" data-q="rules" class="http-rules">
                    <h2>"host/path → 后端" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-rule-list" role="table" aria-label="反向代理规则（设计态）">
                        <div class="http-rule-row http-rule-head" role="row">
                            <span role="columnheader">"#"</span>
                            <span role="columnheader">"host"</span>
                            <span role="columnheader">"path"</span>
                            <span role="columnheader">"匹配级"</span>
                            <span role="columnheader">"后端"</span>
                            <span role="columnheader">"值"</span>
                        </div>
                        {RULE_ROWS.iter().enumerate().map(|(index, (host, path, backend))| view! {
                            <div class="http-rule-row" role="row" data-rule=index>
                                <span class="mono" role="cell">{index + 1}</span>
                                <span class="mono" role="cell">{*host}</span>
                                <span class="mono" role="cell">{*path}</span>
                                <span class="meta" role="cell">{PRECEDENCE.get(index).map(|(label, _)| *label).unwrap_or("—")}</span>
                                <span class="mono" role="cell">{*backend}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="http-rewrite-row">
                        <span class="meta">"重写"</span>
                        <span class="mono">"path → path"</span>
                        <span class="unobserved">"未观察"</span>
                        <span class="meta">"尾斜杠重定向"</span>
                        <span class="unobserved">"未观察"</span>
                        <span class="meta">"后端选择算法"</span>
                        <span class="unobserved">"未观察"</span>
                    </div>
                    <div class="kv-inline http-rule-kv">
                        <span><span class="k">"错误分类"</span><span class="meta" data-gap-note>"404 / 502 / 503 / 504 分属不同失败腿"</span></span>
                        <span><span class="k">"上游 TLS 校验"</span><span class="meta" data-gap-note>"与客户端是否接受 loimi CA 无关"</span></span>
                    </div>
                </section>
                <section data-block="order" data-q="order" class="http-order">
                    <h2>"匹配顺序" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-precedence" aria-label="匹配优先级（设计态）">
                        {PRECEDENCE.iter().enumerate().map(|(index, (label, detail))| view! {
                            <div class="http-precedence-step">
                                <span class="http-precedence-rank mono">{index + 1}</span>
                                <div class="stack tight">
                                    <strong>{*label}</strong>
                                    <span class="meta mono">{*detail}</span>
                                </div>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "匹配优先级是固定序列；path group 取最长段前缀（/api 不匹配 /apix）。"
                    </span>
                </section>
                <section data-block="reload" data-q="reload" class="http-reload">
                    <h2>"reload 结果" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="step-chain http-chain" aria-label="reload 状态链（设计态）">
                        {RELOAD_STEPS.iter().enumerate().map(|(index, word)| {
                            let terminal = index + 1 == RELOAD_STEPS.len();
                            view! {
                                <span class="step-node" data-state="unknown">
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*word}</span>
                                </span>
                                {(!terminal).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                            }
                        }).collect_view()}
                    </div>
                    <div class="http-reload-result">
                        <span class="meta">"最近 reload"</span>
                        <span class="unobserved">"未观察"</span>
                        <span class="meta">"失败时保留旧计划"</span>
                        <span class="chip">"配置读取失败 ≠ 合法空规则"</span>
                    </div>
                    <div class="kv-inline http-reload-kv">
                        <span><span class="k">"listener"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"生效点"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"在途连接"</span><span class="meta">"不翻转"</span></span>
                    </div>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-24 HTTP 交换 ----------------------------------------------------------

const ATTEMPT_STATES: [&str; 6] = [
    "未发",
    "部分已接受",
    "请求已发完",
    "已收到响应",
    "未知",
    "失败",
];

const EXCHANGE_COLS: [&str; 7] = ["交换", "规则", "尝试", "提交", "请求", "响应", "处理链快照"];

/// V-24: exchanges (request / response / attempt as parallel axes), retry and
/// commit progress, and which flows are captured.
pub fn exchanges_view() -> impl IntoView {
    let view = view_meta::view("V-24").unwrap();
    let body = view! {
        <div class="stack http-view">
            <GapState status="设计未实现"
                note="HTTP 交换、尝试与连接池无 API；下方为设计态结构，交换值与尝试进度一律未观察。".into()/>
            <div class="http-first-screen">
                <section data-block="exchanges" data-q="exchanges" class="http-exchanges">
                    <h2>"当前交换" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-exchange-grid" role="table" aria-label="HTTP 交换（设计态）">
                        <div class="http-exchange-row http-exchange-head" role="row">
                            {EXCHANGE_COLS.iter().map(|column| view! { <span role="columnheader">{*column}</span> }).collect_view()}
                        </div>
                        {(0..3).map(|index| view! {
                            <div class="http-exchange-row" role="row" data-exchange=index>
                                <span class="mono" role="cell">"交换 " {index + 1}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline http-exchange-kv">
                        <span><span class="k">"当前交换数"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"保留窗口"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"请求 / 响应 / 尝试"</span><span class="meta" data-gap-note>"三个并行维度，非单向枚举"</span></span>
                    </div>
                </section>
                <section data-block="attempts" data-q="attempts" class="http-attempts">
                    <h2>"尝试与提交" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-attempt-track" aria-label="尝试状态（设计态）">
                        {ATTEMPT_STATES.iter().map(|word| view! {
                            <span class="http-attempt-chip" data-state="unknown">
                                <span class="status" data-l1="未知" data-weak="true" data-shape="unknown" data-tone="unknown">
                                    <span class="status-mark" aria-hidden="true"></span>
                                    <span class="status-word">{*word}</span>
                                </span>
                            </span>
                        }).collect_view()}
                    </div>
                    <div class="http-attempt-bars">
                        <span class="http-attempt-bar-row">
                            <span class="meta">"尝试次数"</span>
                            <span class="bar-track"><span class="bar-fill" style="width:0%"></span></span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                        <span class="http-attempt-bar-row">
                            <span class="meta">"已发送字节"</span>
                            <span class="bar-track"><span class="bar-fill" style="width:0%"></span></span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                        <span class="http-attempt-bar-row">
                            <span class="meta">"不可撤销副作用"</span>
                            <span class="bar-track"><span class="bar-fill" style="width:0%"></span></span>
                            <span class="unobserved">"未观察"</span>
                        </span>
                    </div>
                    <div class="kv-inline http-attempt-kv">
                        <span><span class="k">"重试被拒"</span><span class="meta" data-gap-note>"不可重放"</span></span>
                        <span><span class="k">"上游失联但请求已发"</span><span class="meta" data-gap-note>"uncertain，不得当未执行"</span></span>
                        <span><span class="k">"响应已提交后再出错"</span><span class="meta" data-gap-note>"不能改写第二个响应"</span></span>
                    </div>
                </section>
                <section data-block="capture" data-q="capture" class="http-capture">
                    <h2>"被接管的流" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-capture-grid">
                        <div class="http-capture-card">
                            <div class="http-capture-head">
                                <span class="mono">"透明捕获"</span>
                                <span class="meta">"入站连接"</span>
                            </div>
                            <div class="http-capture-row"><span class="meta">"被接管连接"</span><span class="unobserved">"未观察"</span></div>
                            <div class="http-capture-row"><span class="meta">"交换来源"</span><span class="unobserved">"未观察"</span></div>
                        </div>
                        <div class="http-capture-card">
                            <div class="http-capture-head">
                                <span class="mono">"连接池"</span>
                                <span class="meta">"上游连接"</span>
                            </div>
                            <div class="http-capture-row"><span class="meta">"复用连接"</span><span class="unobserved">"未观察"</span></div>
                            <div class="http-capture-row"><span class="meta">"池中空闲"</span><span class="unobserved">"未观察"</span></div>
                        </div>
                        <div class="http-capture-card">
                            <div class="http-capture-head">
                                <span class="mono">"协议"</span>
                                <span class="meta">"承载类型"</span>
                            </div>
                            <div class="http-capture-row"><span class="meta">"HTTP/1.1"</span><span class="unobserved">"未观察"</span></div>
                            <div class="http-capture-row"><span class="meta">"HTTP/2"</span><span class="unobserved">"未观察"</span></div>
                        </div>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "一条 H2 连接可承载多个交换；交换也可以没有透明捕获来源。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

// --- V-25 应用宿主与插件视图 -------------------------------------------------

const PLUGIN_ROWS: [(&str, &str, &str, &str); 3] = [
    ("app-a", "已加载", "声明能力 A", "业务视图 A"),
    ("app-b", "已加载", "声明能力 B", "业务视图 B"),
    ("app-c", "未加载", "—", "—"),
];

const CLAIM_TYPES: [(&str, &str); 4] = [
    ("承载", "消费哪种流 / 连接"),
    ("协议", "处理哪种协议"),
    ("业务视图", "贡献哪个视图"),
    ("持久化", "自有存储边界"),
];

/// V-25: which application plugins run, what they claim, and the contributed
/// business view slots.
pub fn apps_view() -> impl IntoView {
    let view = view_meta::view("V-25").unwrap();
    let body = view! {
        <div class="stack http-view">
            <GapState status="设计未实现"
                note="应用宿主与插件运行无 API；下方为设计态结构，插件列表与声明一律未观察。".into()/>
            <div class="http-first-screen">
                <section data-block="apps" data-q="apps" class="http-apps">
                    <h2>"应用插件" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-app-list" role="table" aria-label="应用插件（设计态）">
                        <div class="http-app-row http-app-head" role="row">
                            <span role="columnheader">"插件"</span>
                            <span role="columnheader">"加载"</span>
                            <span role="columnheader">"声明"</span>
                            <span role="columnheader">"业务视图"</span>
                            <span role="columnheader">"值"</span>
                        </div>
                        {PLUGIN_ROWS.iter().map(|(name, loaded, claim, business)| view! {
                            <div class="http-app-row" role="row">
                                <span class="mono" role="cell">{*name}</span>
                                <span class="meta" role="cell">{*loaded}</span>
                                <span class="meta" role="cell">{*claim}</span>
                                <span class="meta" role="cell">{*business}</span>
                                <span class="unobserved" role="cell">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="http-app-notes">
                        <span class="meta" data-gap-note>"没有应用插件时：未加载任何应用插件，基础网关功能不受影响。"</span>
                        <span class="meta" data-gap-note>"插件不可用：输入不可见，不是没有匹配。"</span>
                    </div>
                </section>
                <section data-block="claims" data-q="claims" class="http-claims">
                    <h2>"声明与边界" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-claims-grid">
                        {CLAIM_TYPES.iter().map(|(label, detail)| view! {
                            <div class="http-claim-card">
                                <span class="meta">{*label}</span>
                                <span class="secondary">{*detail}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline http-claims-kv">
                        <span><span class="k">"声明"</span><span class="meta" data-gap-note>"声明不是沙箱"</span></span>
                        <span><span class="k">"未解密字段"</span><span class="meta" data-gap-note>"unavailable，不等于空值"</span></span>
                        <span><span class="k">"业务保存失败"</span><span class="meta" data-gap-note>"outcome-unknown"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "每个应用有自己的凭证、主体、会话与持久化；不提供跨应用的统一账号视图。"
                    </span>
                </section>
                <section data-block="views" data-q="views" class="http-views">
                    <h2>"插件业务视图" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="http-view-slot">
                        <div class="http-view-slot-head">
                            <span class="meta">"宿主提供"</span>
                            <span class="chip">"插件贡献"</span>
                            <span class="meta">"业务状态归插件"</span>
                        </div>
                        <div class="http-view-slot-body">
                            <span class="unobserved">"未观察"</span>
                            <span class="meta">"插件业务视图由插件定义；宿主无权承诺其可导出"</span>
                        </div>
                    </div>
                    <div class="http-view-slot-rows">
                        <div class="http-view-slot-row">
                            <span class="meta">"插件身份"</span><span class="unobserved">"未观察"</span>
                        </div>
                        <div class="http-view-slot-row">
                            <span class="meta">"artifact digest"</span><span class="unobserved">"未观察"</span>
                        </div>
                        <div class="http-view-slot-row">
                            <span class="meta">"业务视图入口"</span><span class="unobserved">"未观察"</span>
                        </div>
                        <div class="http-view-slot-row">
                            <span class="meta">"宿主状态"</span><span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}
