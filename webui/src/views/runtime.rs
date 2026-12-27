//! Runtime domain views: V-06 capability catalog & detail, V-27 extensions,
//! V-28 composition, V-29 datapath, V-30 operation ledger and V-31 config layers.
//!
//! Runtime state is either read from the endpoints named in views.json or shown
//! as 尚未核查 / 未观察 with the reason. There is no capability, claim,
//! composition or layer-stack API: those parts render the declared gap and the
//! design-state structure (marked 示意) instead of invented runtime data.
use crate::api::{self, ApiFailure};
use crate::catalog::{self, CAPABILITIES, Capability, MODELS};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::evidence;
use crate::fmt;
use crate::models::{
    AddressView, ConfigView, Effect, Interface, InterfaceStateView, Interfaces, Operation,
    OperationRow, OperationsReply, RoutesResponse, Status, TcxChain, TcxChains,
};
use crate::router::Route;
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use crate::viz::layout::{TopoEdge, TopoNode};
use leptos::*;

// --- shared helpers ----------------------------------------------------------

fn encode(value: &str) -> String {
    js_sys::encode_uri_component(value)
        .as_string()
        .unwrap_or_default()
}

fn stale_from(captured_at: &str) -> bool {
    fmt::parse_rfc3339_ms(captured_at).is_some_and(|at| api::now_ms() - at > 60_000)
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

fn coverage_tone(coverage: &str) -> Tone {
    match coverage {
        "已实现" => Tone::Success,
        "部分实现" => Tone::Warn,
        _ => Tone::Neutral,
    }
}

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

// --- V-06 能力目录与能力详情 --------------------------------------------------

/// Capabilities whose declared backend includes the observability overview, and
/// the block that carries their only observation evidence. Everything else has
/// no endpoint this page reads and stays 尚未核查.
const OVERVIEW_CAPABILITY_BLOCKS: [(&str, &str); 4] = [
    ("L-NET-01", "interfaces"),
    ("L-NAT-01", "nat"),
    ("L-OBS-01", "sampler"),
    ("D-OBS-01", "sampler"),
];

const FIVE_VIEWS: [(&str, &str); 5] = [
    ("期望", "desired"),
    ("生效", "effective"),
    ("已应用", "applied"),
    ("实际", "actual"),
    ("操作", "operation"),
];

#[derive(Clone)]
struct CapabilityData {
    status: Status,
    overview: Result<serde_json::Value, ApiFailure>,
}

fn overview_blocks(
    overview: &Result<serde_json::Value, ApiFailure>,
) -> Option<&serde_json::Map<String, serde_json::Value>> {
    overview.as_ref().ok()?.get("blocks")?.as_object()
}

fn capability_block(cap: &Capability) -> Option<&'static str> {
    if !cap.backend.contains(&"/api/v1/observability/overview") {
        return None;
    }
    OVERVIEW_CAPABILITY_BLOCKS
        .iter()
        .find(|(id, _)| *id == cap.id)
        .map(|(_, block)| *block)
}

fn capability_component(cap: &Capability) -> Option<&'static str> {
    if !cap.backend.contains(&"/api/v1/status") {
        return None;
    }
    if cap.id.starts_with("L-DNS") || cap.id.starts_with("D-DNS") {
        Some("dns")
    } else if cap.id.starts_with("D-CLI")
        || cap.id.starts_with("D-API")
        || cap.id.starts_with("L-UI")
    {
        Some("gateway")
    } else {
        Some("network")
    }
}

fn block_detail(key: &str, block: &serde_json::Value) -> String {
    match key {
        "interfaces" => block
            .get("count")
            .and_then(serde_json::Value::as_u64)
            .map(|count| format!("{count} 个接口"))
            .unwrap_or_else(|| "已观察".into()),
        "sampler" => block
            .get("samples")
            .and_then(serde_json::Value::as_u64)
            .map(|samples| format!("{samples} 个样本"))
            .unwrap_or_else(|| "已观察".into()),
        "nat" => block
            .get("attach_count")
            .and_then(serde_json::Value::as_u64)
            .map(|count| format!("{count} 个 attach"))
            .unwrap_or_else(|| "已观察".into()),
        _ => "已观察".into(),
    }
}

#[derive(Clone)]
struct CapabilityObservation {
    word: &'static str,
    detail: String,
    observed: bool,
}

fn observe_capability(
    cap: &Capability,
    status: &Status,
    overview: &Result<serde_json::Value, ApiFailure>,
) -> CapabilityObservation {
    if let Some(component_id) = capability_component(cap) {
        let component = status
            .components
            .as_ref()
            .and_then(|components| components.iter().find(|item| item.id == component_id));
        return match component {
            Some(component) => {
                let (word, _) = evidence::l1(&component.state);
                let word = match word {
                    "运行中" => "运行中",
                    "降级" => "降级",
                    "需恢复" => "需恢复",
                    "已停用" => "已停用",
                    _ => "未知",
                };
                CapabilityObservation {
                    word,
                    detail: if component.reason.is_empty() {
                        "未观察".into()
                    } else {
                        component.reason.clone()
                    },
                    observed: true,
                }
            }
            None => CapabilityObservation {
                word: "尚未核查",
                detail: format!("status 未返回组件 {component_id}"),
                observed: false,
            },
        };
    }
    if let Some(block_key) = capability_block(cap) {
        let block = overview_blocks(overview).and_then(|blocks| blocks.get(block_key));
        return match block {
            Some(block)
                if block.get("evidence").and_then(serde_json::Value::as_str)
                    == Some("observed") =>
            {
                CapabilityObservation {
                    word: "运行中",
                    detail: block_detail(block_key, block),
                    observed: true,
                }
            }
            Some(block) => CapabilityObservation {
                word: "未知",
                detail: block
                    .get("reason")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unobserved")
                    .to_string(),
                observed: true,
            },
            None => CapabilityObservation {
                word: "尚未核查",
                detail: if overview.is_ok() {
                    "overview 未返回该区块".into()
                } else {
                    "overview 未返回".into()
                },
                observed: false,
            },
        };
    }
    CapabilityObservation {
        word: "尚未核查",
        detail: "无能力 API".into(),
        observed: false,
    }
}

#[derive(Clone)]
struct BlockRow {
    source: String,
    state: String,
    stage: String,
    caps: Vec<&'static str>,
}

fn blocking_rows(
    status: &Status,
    overview: &Result<serde_json::Value, ApiFailure>,
) -> Vec<BlockRow> {
    let mut rows: Vec<BlockRow> = Vec::new();
    for component in status.components.iter().flatten() {
        let (word, _) = evidence::l1(&component.state);
        if evidence::is_attention(&component.state) || word == "未知" {
            rows.push(BlockRow {
                source: format!("组件 {}", component.name),
                state: word.to_string(),
                stage: if component.reason.is_empty() {
                    "未观察".into()
                } else {
                    component.reason.clone()
                },
                caps: Vec::new(),
            });
        }
    }
    match overview {
        Ok(value) => {
            if let Some(blocks) = value.get("blocks").and_then(serde_json::Value::as_object) {
                let mut names: Vec<&String> = blocks.keys().collect();
                names.sort();
                for name in names {
                    let block = &blocks[name];
                    if block.get("evidence").and_then(serde_json::Value::as_str) == Some("observed")
                    {
                        continue;
                    }
                    let caps: Vec<&'static str> = CAPABILITIES
                        .iter()
                        .filter(|cap| capability_block(cap) == Some(name.as_str()))
                        .map(|cap| cap.id)
                        .collect();
                    rows.push(BlockRow {
                        source: format!("区块 {name}"),
                        state: "未知".into(),
                        stage: block
                            .get("reason")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("unobserved")
                            .to_string(),
                        caps,
                    });
                }
            }
        }
        Err(_) => {
            let caps: Vec<&'static str> = CAPABILITIES
                .iter()
                .filter(|cap| capability_block(cap).is_some())
                .map(|cap| cap.id)
                .collect();
            rows.push(BlockRow {
                source: "区块 overview".into(),
                state: "尚未核查".into(),
                stage: "观测概览未返回".into(),
                caps,
            });
        }
    }
    rows
}

#[derive(Clone)]
struct ModelOwnerRow {
    key: &'static str,
    label: &'static str,
    total: usize,
    done: usize,
    partial: usize,
    gap: usize,
    views: Vec<&'static str>,
}

fn model_owner_rows() -> Vec<ModelOwnerRow> {
    MODELS
        .iter()
        .map(|(key, label)| {
            let caps: Vec<&Capability> = CAPABILITIES
                .iter()
                .filter(|cap| cap.model == *key)
                .collect();
            let mut views: Vec<&'static str> = Vec::new();
            for cap in &caps {
                for view in cap.views {
                    if !views.contains(view) {
                        views.push(view);
                    }
                }
            }
            views.sort();
            ModelOwnerRow {
                key,
                label,
                total: caps.len(),
                done: caps.iter().filter(|cap| cap.coverage == "已实现").count(),
                partial: caps.iter().filter(|cap| cap.coverage == "部分实现").count(),
                gap: caps
                    .iter()
                    .filter(|cap| cap.coverage == "设计未实现")
                    .count(),
                views,
            }
        })
        .collect()
}

fn view_links(app: App, ids: &[&'static str]) -> impl IntoView {
    ids.iter()
        .filter_map(|id| view_meta::view(id).map(|meta| (*id, meta.route, meta.title)))
        .map(|(id, route, title)| {
            let href = route.to_string();
            view! {
                <a class="run-view-link" href=href.clone() title=title
                   on:click=move |event| { crate::state::on_link(app, &event, &href) }>{id}</a>
            }
        })
        .collect_view()
}

pub fn capabilities_view(_param: Option<String>, route: Route) -> impl IntoView {
    let view = view_meta::view("V-06").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<CapabilityData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let active = RwSignal::new(route.capability_id().map(str::to_string));

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let current = app.route.get();
        active.set(current.capability_id().map(str::to_string));
        data.set(None);
        spawn_local(async move {
            let result = async {
                let status = api::get::<Status>("/api/v1/status").await?;
                let overview = api::get_value("/api/v1/observability/overview").await;
                Ok(CapabilityData { status, overview })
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
                <Loading label="正在读取网关状态与观测概览" rows=3/>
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
            let stale = stale_from(&captured);
            let cap_id = active.get();
            match cap_id {
                Some(id) => match catalog::capability(&id) {
                    Some(cap) => {
                        capability_detail_view(view, app, &data, cap, captured, stale).into_view()
                    }
                    None => capability_not_found_view(view, app, id.clone()).into_view(),
                },
                None => {
                    let empty = data
                        .status
                        .components
                        .as_ref()
                        .is_none_or(|components| components.is_empty())
                        && overview_blocks(&data.overview).is_none_or(|blocks| blocks.is_empty());
                    let state = if empty { "empty" } else { "ready" };
                    view! {
                        <ViewPage view=view state=state evidence="observed".to_string()
                            freshness=(captured.clone(), stale) note=note.clone()>
                            {capabilities_ready(app, &data, empty)}
                        </ViewPage>
                    }
                    .into_view()
                }
            }
        }
    }
}

fn capabilities_ready(app: App, data: &CapabilityData, empty: bool) -> impl IntoView {
    let total = CAPABILITIES.len();
    let done = CAPABILITIES
        .iter()
        .filter(|cap| cap.coverage == "已实现")
        .count();
    let partial = CAPABILITIES
        .iter()
        .filter(|cap| cap.coverage == "部分实现")
        .count();
    let gap = CAPABILITIES
        .iter()
        .filter(|cap| cap.coverage == "设计未实现")
        .count();
    let observations: Vec<CapabilityObservation> = CAPABILITIES
        .iter()
        .map(|cap| observe_capability(cap, &data.status, &data.overview))
        .collect();
    let observed_count = observations.iter().filter(|item| item.observed).count();
    let unchecked = total - observed_count;
    let blocked = blocking_rows(&data.status, &data.overview);
    let owners = model_owner_rows();

    // Coverage matrix: 12 models × 3 coverage classes (counts, 0 is a real count).
    let heat_rows: Vec<String> = owners.iter().map(|row| row.label.to_string()).collect();
    let heat_columns: Vec<String> = vec!["已实现".into(), "部分实现".into(), "设计未实现".into()];
    let heat_values: Vec<Vec<Option<f64>>> = owners
        .iter()
        .map(|row| {
            vec![
                Some(row.done as f64),
                Some(row.partial as f64),
                Some(row.gap as f64),
            ]
        })
        .collect();

    let gap_caps: Vec<&'static Capability> = CAPABILITIES
        .iter()
        .filter(|cap| cap.coverage == "设计未实现")
        .collect();

    let lookup_rows: Vec<Vec<String>> = CAPABILITIES
        .iter()
        .enumerate()
        .map(|(index, cap)| {
            let observation = &observations[index];
            let observed_text = if observation.observed {
                format!("{} · {}", observation.word, observation.detail)
            } else {
                observation.word.to_string()
            };
            vec![
                cap.id.to_string(),
                cap.name.to_string(),
                catalog::model_label(cap.model).to_string(),
                cap.coverage.to_string(),
                observed_text,
                cap.views.join(" "),
                if cap.backend.is_empty() {
                    "无".into()
                } else {
                    cap.backend.join(" ")
                },
            ]
        })
        .collect();
    let lookup_keys: Vec<String> = CAPABILITIES.iter().map(|cap| cap.id.to_string()).collect();
    let jump = move |event: web_sys::Event| {
        let id = event_target_value(&event);
        if !id.is_empty() {
            app.navigate(&format!("/runtime/capabilities/{}", encode(&id)));
        }
    };

    view! {
        <div class="stack run-view">
            <div class="run-first run-cap-first">
                <section data-block="catalog" data-q="catalog" class="run-cap-catalog">
                    <h2>"能力目录" <span class="meta">"62 个 · 12 模型"</span> <span class="grow"></span>
                        <EvidenceBadge evidence="derived"/></h2>
                    <div class="grid kpis run-kpis">
                        <Kpi label="能力" value=total.to_string() unit=Some("个".into()) data_key=Some("capabilities")/>
                        <Kpi label="有观察证据" value=observed_count.to_string() unit=Some("个".into()) data_key=Some("observed")/>
                        <Kpi label="尚未核查" value=unchecked.to_string() unit=Some("个".into()) data_key=Some("unchecked")/>
                    </div>
                    <div class="run-cover-strip">
                        <span class="stat-inline"><span class="stat-value">{done}</span><span class="stat-label">"已实现"</span></span>
                        <span class="stat-inline"><span class="stat-value">{partial}</span><span class="stat-label">"部分实现"</span></span>
                        <span class="stat-inline"><span class="stat-value">{gap}</span><span class="stat-label">"设计未实现"</span></span>
                        <span class="grow"></span>
                        <span class="meta">"覆盖来自静态总账"</span>
                    </div>
                    <Heatmap title="模型 × 交付覆盖" rows=heat_rows columns=heat_columns values=heat_values
                        evidence=Some("derived".into())
                        legend=Some("数值 = 该模型下此覆盖档的能力数；覆盖来自静态能力总账".into())
                        aria_label=Some("12 个模型在已实现、部分实现、设计未实现三档上的能力数量矩阵".into())
                        cell_height=11 empty_label=Some("未观察".into())/>
                </section>

                <section data-block="blocking" data-q="blocking" class="run-cap-blocking">
                    <h2>"阻断" <span class="badge-count">{blocked.len()}</span> <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/></h2>
                    {if empty {
                        view! {
                            <EmptyState title="没有可用的观察证据"
                                detail=Some("status 未返回组件，overview 未返回区块；阻断无法判断。".into())/>
                        }
                        .into_view()
                    } else if blocked.is_empty() {
                        view! {
                            <div class="empty-inline">
                                {crate::icons::icon("check", 14)}
                                "没有阻断：组件与观测区块均已观察"
                            </div>
                        }
                        .into_view()
                    } else {
                        view! {
                    <div class="run-block-list">
                        {blocked.into_iter().map(|row| view! {
                            <div class="run-block-row" data-block-source=row.source.clone()>
                                <StatusGlyph l1=row.state.clone() weak=Some(true)/>
                                <span class="run-block-name">{row.source.clone()}</span>
                                <span class="run-block-stage">
                                    <span class="meta">"卡在 "</span>
                                    <span class="mono run-clamp" title=row.stage.clone()>{row.stage.clone()}</span>
                                </span>
                                        {(!row.caps.is_empty()).then(|| view! {
                                            <span class="run-block-caps">
                                                {row.caps.iter().map(|id| {
                                                    let href = format!("/runtime/capabilities/{id}");
                                                    view! {
                                                        <a class="run-gap-id" href=href.clone()
                                                           on:click=move |event| { crate::state::on_link(app, &event, &href) }>{*id}</a>
                                                    }
                                                }).collect_view()}
                                            </span>
                                        })}
                                    </div>
                                }).collect_view()}
                            </div>
                        }
                        .into_view()
                    }}
                </section>

                <section data-block="owners" data-q="owners" class="run-cap-owners">
                    <h2>"模型归属与落点" <span class="meta">"12 模型 · 62 能力"</span></h2>
                    <div class="run-owner-legend legend-row" aria-label="覆盖图例">
                        <span><span class="run-swatch" data-kind="done" aria-hidden="true"></span>"已实现"</span>
                        <span><span class="run-swatch" data-kind="partial" aria-hidden="true"></span>"部分实现"</span>
                        <span><span class="run-swatch" data-kind="gap" aria-hidden="true"></span>"设计未实现"</span>
                        <span class="meta">"条形 = 该模型能力构成"</span>
                    </div>
                    <div class="run-owner-list">
                        {owners.into_iter().map(|row| {
                            let ModelOwnerRow { key, label, total: count, done, partial, gap, views } = row;
                            let total_f = count.max(1) as f64;
                            let done_w = done as f64 / total_f * 100.0;
                            let partial_w = partial as f64 / total_f * 100.0;
                            let gap_w = gap as f64 / total_f * 100.0;
                            let view_links = view_links(app, &views);
                            view! {
                                <div class="run-owner-row" data-model=key>
                                    <span class="run-owner-model">
                                        <strong>{label}</strong>
                                        <span class="meta mono">{key}</span>
                                    </span>
                                    <span class="run-owner-count mono">{count}</span>
                                    <span class="run-owner-bar" aria-hidden="true">
                                        <span class="run-owner-seg" data-kind="done" style=format!("width:{done_w:.1}%")></span>
                                        <span class="run-owner-seg" data-kind="partial" style=format!("width:{partial_w:.1}%")></span>
                                        <span class="run-owner-seg" data-kind="gap" style=format!("width:{gap_w:.1}%")></span>
                                    </span>
                                    <span class="run-owner-views">{view_links}</span>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                </section>

                <section data-block="gaps" data-q="gaps" class="run-cap-gaps">
                    <h2>"设计未实现" <span class="badge-count">{gap}</span> <span class="grow"></span>
                        <StatusGlyph l1="设计未实现" weak=Some(true)/></h2>
                    <div class="run-gap-ids">
                        {gap_caps.iter().map(|cap| {
                            let href = format!("/runtime/capabilities/{}", cap.id);
                            view! {
                                <a class="run-gap-id" href=href.clone() data-model=cap.model
                                   title=cap.name
                                   on:click=move |event| { crate::state::on_link(app, &event, &href) }>{cap.id}</a>
                            }
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "设计未实现 = 后端无对应 API；不进入运行态判断，状态一律尚未核查。"
                    </span>
                </section>
            </div>

            <section data-block="lookup" class="run-cap-lookup">
                <h2>"逐能力查值" <span class="meta">"62 行 · 精确查值"</span></h2>
                <div class="run-lookup-tools">
                    <label for="run-cap-jump" class="meta">"打开能力详情"</label>
                    <select id="run-cap-jump" on:change=jump>
                        <option value="">"选择能力 ID"</option>
                        {CAPABILITIES.iter().map(|cap| view! {
                            <option value=cap.id>{cap.id} " · " {cap.name}</option>
                        }).collect_view()}
                    </select>
                </div>
                <DataTable caption="62 个能力的覆盖、观察证据、归属与落点"
                    columns=vec!["能力 ID", "名称", "模型", "覆盖", "观察", "落在视图", "后端端点"]
                    rows=lookup_rows row_keys=Some(lookup_keys)/>
            </section>

            <div class="run-provenance viz-caption" data-evidence-note>
                <span>"观察证据来自 /api/v1/status 与 /api/v1/observability/overview；覆盖来自能力总账。"</span>
                <span>"其余端点未在本页读取，一律尚未核查。"</span>
            </div>
        </div>
    }
}

fn capability_detail_view(
    view: &'static view_meta::ViewMeta,
    app: App,
    data: &CapabilityData,
    cap: &'static Capability,
    captured: String,
    stale: bool,
) -> impl IntoView {
    let observation = observe_capability(cap, &data.status, &data.overview);
    let model_label = catalog::model_label(cap.model);
    let landing = view_links(app, cap.views);
    let siblings: Vec<&'static Capability> = CAPABILITIES
        .iter()
        .filter(|item| item.model == cap.model && item.id != cap.id)
        .collect();
    let gap_count = CAPABILITIES
        .iter()
        .filter(|item| item.coverage == "设计未实现")
        .count();
    let endpoints: Vec<(&'static str, bool)> = cap
        .backend
        .iter()
        .map(|endpoint| {
            let observed = match *endpoint {
                "/api/v1/status" => true,
                "/api/v1/observability/overview" => data.overview.is_ok(),
                _ => false,
            };
            (*endpoint, observed)
        })
        .collect();
    let block_state = capability_block(cap).map(|key| {
        let block = overview_blocks(&data.overview).and_then(|blocks| blocks.get(key));
        let word = match block {
            Some(block)
                if block.get("evidence").and_then(serde_json::Value::as_str)
                    == Some("observed") =>
            {
                "运行中"
            }
            Some(_) => "未知",
            None => "尚未核查",
        };
        let detail = match block {
            Some(block) => block
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| block_detail(key, block)),
            None => {
                if data.overview.is_ok() {
                    "overview 未返回该区块".into()
                } else {
                    "overview 未返回".into()
                }
            }
        };
        (key, word, detail)
    });
    let component_state = capability_component(cap).map(|component_id| {
        let component = data
            .status
            .components
            .as_ref()
            .and_then(|components| components.iter().find(|item| item.id == component_id));
        match component {
            Some(component) => {
                let (word, _) = evidence::l1(&component.state);
                (component_id, word.to_string(), component.reason.clone())
            }
            None => (
                component_id,
                "尚未核查".to_string(),
                "status 未返回该组件".to_string(),
            ),
        }
    });
    let is_gap = cap.coverage == "设计未实现";
    let note = if cap.note.is_empty() {
        "无说明".to_string()
    } else {
        cap.note.to_string()
    };
    let back = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/runtime/capabilities");
    };
    let back_ops = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/runtime/operations");
    };
    let endpoint_rows: Vec<(&'static str, bool)> = endpoints.clone();
    let any_observed = endpoints.iter().any(|(_, observed)| *observed);
    let has_block = block_state.is_some();
    let has_component = component_state.is_some();
    let block_rows: Vec<(&'static str, &'static str, String)> = block_state.into_iter().collect();
    let component_rows: Vec<(&'static str, String, String)> = component_state.into_iter().collect();
    view! {
        <ViewPage view=view state="ready" evidence="observed".to_string()
            freshness=(captured, stale) note=view.gap_note.to_string()>
            <div class="stack run-view">
                <div class="run-back-row">
                    <a class="run-back" href="/runtime/capabilities" on:click=back>"← 能力目录"</a>
                    <span class="meta mono">{cap.id}</span>
                </div>
                <div class="run-first run-cap-detail">
                    <section data-block="capability" data-q="catalog" class="run-cap-identity">
                        <h2>{cap.name} <span class="meta mono">{cap.id}</span></h2>
                        <div class="run-cap-badges">
                            <Chip tone=coverage_tone(cap.coverage)>{cap.coverage}</Chip>
                            <StatusGlyph l1=observation.word.to_string() weak=Some(true)/>
                            <span class="meta break">{observation.detail.clone()}</span>
                        </div>
                        <div class="run-fiveview" aria-label="能力五视图（无能力 API）">
                            {FIVE_VIEWS.iter().map(|(label, key)| view! {
                                <div class="run-fiveview-cell" data-view-face=*key>
                                    <span class="meta">{*label}</span>
                                    <span class="mono">{*key}</span>
                                    <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                </div>
                            }).collect_view()}
                        </div>
                        <span class="viz-caption" data-evidence-note>
                            "能力状态 API 不存在：期望/生效/已应用/实际/操作一律尚未核查。"
                        </span>
                    </section>

                    <section data-block="evidence" data-q="blocking" class="run-cap-evidence">
                        <h2>"后端端点与阻断段" <EvidenceBadge evidence="observed"/></h2>
                        {if endpoint_rows.is_empty() {
                            view! { <span class="empty-inline">"没有声明后端端点"</span> }.into_view()
                        } else {
                            view! {
                                <div class="run-endpoint-list">
                                    {endpoint_rows.into_iter().map(|(endpoint, observed)| view! {
                                        <div class="run-endpoint-row" data-endpoint=endpoint>
                                            <span class="mono break">{endpoint}</span>
                                            <StatusGlyph l1=if observed { "运行中" } else { "尚未核查" } weak=Some(true)/>
                                            <span class="meta">{if observed { "本页已读取" } else { "本页未读取" }}</span>
                                        </div>
                                    }).collect_view()}
                                </div>
                            }.into_view()
                        }}
                        {block_rows.into_iter().map(|(key, word, detail)| view! {
                            <div class="run-block-row" data-block-source=key>
                                <StatusGlyph l1=word weak=Some(true)/>
                                <span class="run-block-name">"区块 " <span class="mono">{key}</span></span>
                                <span class="run-block-stage">
                                    <span class="meta">"卡在 "</span>
                                    <span class="mono break">{detail}</span>
                                </span>
                            </div>
                        }).collect_view()}
                        {component_rows.into_iter().map(|(component_id, word, reason)| view! {
                            <div class="run-block-row" data-block-source=component_id>
                                <StatusGlyph l1=word weak=Some(true)/>
                                <span class="run-block-name">"组件 " <span class="mono">{component_id}</span></span>
                                <span class="run-block-stage">
                                    <span class="meta">"原因 "</span>
                                    <span class="mono break">{reason}</span>
                                </span>
                            </div>
                        }).collect_view()}
                        {(!any_observed && !has_block && !has_component).then(|| view! {
                            <span class="viz-caption" data-gap-note>"没有本页可读取的端点：此能力运行态一律尚未核查。"</span>
                        })}
                    </section>

                    <section data-block="ownership" data-q="owners" class="run-cap-ownership">
                        <h2>"归属与落点"</h2>
                        <div class="run-kv-grid">
                            <div class="run-kv">
                                <span class="meta">"模型"</span>
                                <span><strong>{model_label}</strong> <span class="meta mono">{cap.model}</span></span>
                            </div>
                            <div class="run-kv">
                                <span class="meta">"落在视图"</span>
                                <span class="run-owner-views">{landing}</span>
                            </div>
                            <div class="run-kv">
                                <span class="meta">"来源"</span>
                                <span class="meta mono break">{cap.source}</span>
                            </div>
                        </div>
                        <div class="run-siblings">
                            <span class="meta">"同模型能力" <span class="badge-count">{siblings.len()}</span></span>
                            <div class="run-sibling-list">
                                {siblings.into_iter().map(|item| {
                                    let href = format!("/runtime/capabilities/{}", item.id);
                                    view! {
                                        <a class="run-sibling" href=href.clone() data-coverage=item.coverage
                                           title=item.name
                                           on:click=move |event| { crate::state::on_link(app, &event, &href) }>{item.id}</a>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                        <div class="run-landing">
                            <a class="button secondary" href="/runtime/operations" on:click=back_ops>
                                {crate::icons::icon("activity", 14)}"operation 账本"</a>
                            <a class="button ghost" href="/runtime/capabilities" on:click=back>
                                {crate::icons::icon("layers", 14)}"全部能力"</a>
                        </div>
                    </section>

                    <section data-block="gaps" data-q="gaps" class="run-cap-gaps">
                        <h2>"设计缺口"</h2>
                        <div class="run-gap-summary">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="stat-inline"><span class="stat-value">{gap_count}</span><span class="stat-label">"个能力为设计未实现"</span></span>
                            <Chip tone=if is_gap { Tone::Warn } else { Tone::Neutral }>
                                {if is_gap { "本能力属设计未实现" } else { "本能力不在其中" }}
                            </Chip>
                        </div>
                        <div class="callout" data-tone="info" data-gap-note>
                            <span class="meta break">{note}</span>
                        </div>
                        <div class="run-cap-links">
                            <span class="meta">"操作历史见 "</span>
                            <a class="run-link" href="/runtime/operations" on:click=back_ops>"operation 账本"</a>
                            <span class="meta">" · 目录见 "</span>
                            <a class="run-link" href="/runtime/capabilities" on:click=back>"能力目录"</a>
                        </div>
                    </section>
                </div>
            </div>
        </ViewPage>
    }
}

fn capability_not_found_view(
    view: &'static view_meta::ViewMeta,
    app: App,
    id: String,
) -> impl IntoView {
    let back = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/runtime/capabilities");
    };
    view! {
        <ViewPage view=view state="empty" evidence="observed".to_string()
            note=view.gap_note.to_string()>
            <div class="stack run-view">
                <div class="run-back-row">
                    <a class="run-back" href="/runtime/capabilities" on:click=back>"← 能力目录"</a>
                </div>
                <div class="run-notfound" data-not-found="capability">
                    <StatusGlyph l1="尚未核查" weak=Some(true)/>
                    <h2>"能力 ID 不存在"</h2>
                    <div class="callout" data-tone="warn">
                        <div class="stack tight">
                            <span class="mono break">{id.clone()}</span>
                            <span class="meta">"能力目录只有 62 个固定 ID；这个 ID 不在 catalog 中。"</span>
                        </div>
                    </div>
                    <a class="button secondary" href="/runtime/capabilities" on:click=back>"返回能力目录"</a>
                </div>
            </div>
        </ViewPage>
    }
}

// --- V-27 扩展目录与运行代 ----------------------------------------------------

const GENERATION_STATES: [&str; 6] = [
    "live",
    "stopping",
    "draining",
    "finalizing",
    "released",
    "quarantined",
];
const CONSUMER_STATES: [&str; 4] = ["serving", "stopping-new", "no-new-work", "drained"];
const HANDLE_STATES: [&str; 2] = ["published", "roots-closed"];
const REF_KINDS: [(&str, &str); 4] = [
    ("root", "根引用"),
    ("derived", "派生引用"),
    ("background", "后台任务"),
    ("internal", "内部回收保留"),
];
const PUBLISH_STEPS: [(&str, &str, bool); 4] = [
    ("校验 manifest 与签名", "拒绝即止", false),
    ("装载", "可能已初始化", false),
    ("建立根句柄", "目录", false),
    ("发布确认", "不可逆", true),
];
const RETIRE_STEPS: [(&str, &str, bool); 6] = [
    ("请求退役", "不可逆", true),
    ("consumer 停止新工作", "consumer 确认", true),
    ("排空在途", "在途", false),
    ("finalizing", "释放", false),
    ("释放根", "根句柄确认", true),
    ("退役完成", "quarantined ≠ 已清理", false),
];

fn track_states(title: &'static str, aria: &'static str, states: &[&'static str]) -> impl IntoView {
    let states: Vec<&'static str> = states.to_vec();
    let count = states.len();
    view! {
        <div class="run-track">
            <div class="run-track-head">
                <span class="meta">{title}</span>
                <span class="unobserved">"当前 未观察"</span>
            </div>
            <div class="step-chain" aria-label=aria>
                {states.into_iter().enumerate().map(|(index, word)| {
                    let terminal = index + 1 == count;
                    view! {
                        <span class="step-node" data-state="unknown">
                            <span class="step-mark" aria-hidden="true"></span>
                            <span class="mono">{word}</span>
                        </span>
                        {(!terminal).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

pub fn extensions_view() -> impl IntoView {
    let view = view_meta::view("V-27").unwrap();
    let _app = expect_context::<App>();
    let note = view.gap_note.to_string();
    let body = view! {
        <div class="stack run-view">
            <GapState status="设计未实现"
                note="扩展包、运行代与引用计数均无 API；下方为设计态结构，数值一律未观察。".into()/>
            <div class="run-first run-ext-first">
                <section data-block="packages" data-q="packages" class="run-ext-packages">
                    <h2>"被认可的扩展包" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="run-pkg-card">
                        <div class="run-pkg-row">
                            <span class="meta">"规范化 manifest digest"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="run-pkg-row">
                            <span class="meta">"image digest"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="run-pkg-row">
                            <span class="meta">"发布者信任"</span>
                            <StatusGlyph l1="尚未核查" weak=Some(true)/>
                        </div>
                        <div class="run-pkg-row">
                            <span class="meta">"路径 / 文件名"</span>
                            <span class="meta">"不是身份"</span>
                        </div>
                    </div>
                    <div class="run-trust-track" aria-label="发布者信任状态（设计态）">
                        {["受信", "已撤销", "未知"].iter().map(|word| view! {
                            <span class="run-trust-node" data-state="unknown">
                                <span class="run-dot" aria-hidden="true"></span>
                                <span>{*word}</span>
                            </span>
                        }).collect_view()}
                    </div>
                    <div class="run-pkg-foot">
                        <span class="meta">"当前认可包数"</span>
                        <span class="unobserved">"未观察"</span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "路径与文件名不是身份；撤销信任 ≠ 运行中的代码已退出。"
                    </span>
                </section>

                <section data-block="generations" data-q="generations" class="run-ext-generations">
                    <h2>"运行代与引用" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="run-track-group">
                        {track_states("运行代状态", "运行代状态机（设计态）", &GENERATION_STATES)}
                        {track_states("consumer 准入", "consumer 准入状态机（设计态）", &CONSUMER_STATES)}
                        {track_states("目录 / 根句柄", "目录与根句柄状态（设计态）", &HANDLE_STATES)}
                    </div>
                    <div class="run-ref-grid">
                        <span class="meta">"引用计数分类" <span class="unobserved">"未观察"</span></span>
                        {REF_KINDS.iter().map(|(key, label)| view! {
                            <div class="run-ref-cell" data-ref-kind=*key>
                                <span class="mono">{*key}</span>
                                <span class="meta">{*label}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="run-pkg-foot">
                        <span class="meta">"代数"</span>
                        <span class="unobserved">"未观察"</span>
                        <span class="meta">"当前代"</span>
                        <span class="unobserved">"未观察"</span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "退役 ≠ consumer 停止新业务 ≠ 在途排空；三组状态独立。"
                    </span>
                </section>

                <section data-block="lifecycle" data-q="lifecycle" class="run-ext-lifecycle">
                    <h2>"发布与退役确认点" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="run-life-col">
                        <div class="run-life-head">
                            <span class="meta">"发布"</span>
                            <Chip tone=Tone::Warn>"需确认"</Chip>
                        </div>
                        <ol class="run-life-list">
                            {PUBLISH_STEPS.iter().map(|(label, tag, confirm)| view! {
                                <li class="run-life-step" data-confirm=confirm.then_some("true")>
                                    <span class="run-life-mark" aria-hidden="true"></span>
                                    <span class="run-life-label">{*label}</span>
                                    <span class="run-life-tag meta">{*tag}</span>
                                </li>
                            }).collect_view()}
                        </ol>
                    </div>
                    <div class="run-life-col">
                        <div class="run-life-head">
                            <span class="meta">"退役"</span>
                            <Chip tone=Tone::Warn>"需确认"</Chip>
                        </div>
                        <ol class="run-life-list">
                            {RETIRE_STEPS.iter().map(|(label, tag, confirm)| view! {
                                <li class="run-life-step" data-confirm=confirm.then_some("true")>
                                    <span class="run-life-mark" aria-hidden="true"></span>
                                    <span class="run-life-label">{*label}</span>
                                    <span class="run-life-tag meta">{*tag}</span>
                                </li>
                            }).collect_view()}
                        </ol>
                    </div>
                    <div class="run-life-confirms">
                        <span class="meta">"当前确认状态"</span>
                        <span class="unobserved">"未观察"</span>
                        <span class="meta">"发布确认 · 退役确认 · consumer 确认"</span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "quarantined 不等于已清理；退役需三处独立确认。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    view! {
        <ViewPage view=view state="gap" evidence="illustrative".to_string() note=note>
            {body}
        </ViewPage>
    }
}

// --- V-28 运行组合 ------------------------------------------------------------

const HANDOFF_ROLES: [&str; 4] = ["pxe_boot", "lease", "tftp_listener", "http_artifact"];
const COMPOSE_STEPS: [(&str, bool); 6] = [
    ("校验输入摘要", false),
    ("持久化计划", false),
    ("停用共享 provider", true),
    ("排空 consumer", false),
    ("释放对象", true),
    ("读回实际", false),
];
const IRREVERSIBLE_POINTS: [(&str, &str); 3] = [
    (
        "级联停用",
        "停用共享 provider 必须列出仍活跃的必需 consumer",
    ),
    ("provider handoff", "外部 provider 逐角色确认接管/释放"),
    ("schema 迁移", "旧代对象在迁移完成前仍可达"),
];

pub fn composition_view() -> impl IntoView {
    let view = view_meta::view("V-28").unwrap();
    let _app = expect_context::<App>();
    let note = view.gap_note.to_string();

    // Illustrative cascade: one shared provider and the roles that depend on it.
    let mut nodes: Vec<TopoNode> = vec![TopoNode {
        id: "provider".into(),
        label: "共享 provider".into(),
        layer: 0,
        kind: "provider".into(),
        state: None,
    }];
    let mut edges: Vec<TopoEdge> = Vec::new();
    for role in HANDOFF_ROLES.iter() {
        // Topology nodes draw fixed-width boxes; keep the in-canvas label short
        // and keep the full role id for the data table and cascade rows.
        let id = (*role).to_string();
        let label = role.split('_').next().unwrap_or(role).to_string();
        nodes.push(TopoNode {
            id: id.clone(),
            label,
            layer: 1,
            kind: "consumer".into(),
            state: None,
        });
        edges.push(TopoEdge {
            from: "provider".into(),
            to: id,
            label: Some("必需依赖".into()),
        });
    }

    let body = view! {
        <div class="stack run-view">
            <GapState status="设计未实现"
                note="运行组合、激活依赖与级联停用计划无 API；下方为设计态结构，数值一律未观察。".into()/>
            <div class="run-first run-comp-first">
                <section data-block="impact" data-q="impact" class="run-comp-impact">
                    <h2>"级联影响" <EvidenceBadge evidence="illustrative"/></h2>
                    <TopologyGraph title="停用共享 provider 的级联（设计态）" nodes=nodes edges=edges
                        evidence=Some("illustrative".into())
                        aria_label=Some("共享 provider 与四个 consumer 角色的依赖关系（示意）".into())
                        height=132 empty_label=Some("未观察".into())/>
                    <div class="run-cascade">
                        <div class="run-cascade-head">
                            <span class="meta">"角色"</span>
                            <span class="meta">"作用域"</span>
                            <span class="meta">"顺序"</span>
                            <span class="meta">"自身 desired"</span>
                            <span class="meta">"派生状态"</span>
                        </div>
                        {HANDOFF_ROLES.iter().map(|role| view! {
                            <div class="run-cascade-row" data-role=*role>
                                <span class="mono">{*role}</span>
                                <span class="unobserved">"未观察"</span>
                                <span class="unobserved">"未观察"</span>
                                <span class="unobserved">"未观察"</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "级联不改写 consumer 的自身 desired；外部 provider 的 scope 逐角色枚举。"
                    </span>
                </section>

                <section data-block="composition" data-q="composition" class="run-comp-composition">
                    <h2>"当前组合与激活依赖" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="run-kv-grid">
                        <div class="run-kv"><span class="meta">"当前组合"</span><span class="unobserved">"未观察"</span></div>
                        <div class="run-kv"><span class="meta">"已启用能力"</span><span class="unobserved">"未观察"</span></div>
                        <div class="run-kv"><span class="meta">"激活依赖"</span><span class="unobserved">"未观察"</span></div>
                        <div class="run-kv"><span class="meta">"各 owner schema / revision"</span><span class="unobserved">"未观察"</span></div>
                        <div class="run-kv"><span class="meta">"必需 provider"</span><span class="unobserved">"未观察"</span></div>
                    </div>
                    <div class="run-handoff">
                        <div class="run-handoff-head">
                            <span class="meta">"外部 provider 交接"</span>
                            <Chip tone=Tone::Info>"两条独立路径"</Chip>
                        </div>
                        <div class="run-handoff-paths">
                            <div class="run-path" data-path="loimi">
                                <span class="mono">"A"</span>
                                <strong>"loimi 停新工作并退休自己的对象"</strong>
                                <span class="meta">"确认 " <span class="unobserved">"未观察"</span></span>
                            </div>
                            <div class="run-path" data-path="provider">
                                <span class="mono">"B"</span>
                                <strong>"外部 provider 以自身接口确认接管/释放"</strong>
                                <span class="meta">"确认 " <span class="unobserved">"未观察"</span></span>
                            </div>
                        </div>
                        <span class="viz-caption" data-gap-note>
                            "两边都确认前不报成功；roles 逐项枚举，pxe_boot 不隐含 lease / TFTP / artifact。"
                        </span>
                    </div>
                </section>

                <section data-block="irreversible" data-q="irreversible" class="run-comp-irreversible">
                    <h2>"不可逆点" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="step-chain" aria-label="组合变更步骤与不可逆点（设计态）">
                        {COMPOSE_STEPS.iter().enumerate().map(|(index, (label, irreversible))| {
                            let terminal = index + 1 == COMPOSE_STEPS.len();
                            view! {
                                <span class="step-node" data-state="unknown"
                                      data-irreversible=irreversible.then_some("true")>
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*label}</span>
                                    {(*irreversible).then(|| view! {
                                        <span class="run-irr-flag">"不可逆"</span>
                                    })}
                                </span>
                                {(!terminal).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                            }
                        }).collect_view()}
                    </div>
                    <div class="run-irr-list">
                        {IRREVERSIBLE_POINTS.iter().map(|(name, detail)| view! {
                            <div class="run-irr-row" data-irreversible="true">
                                <span class="run-irr-mark" aria-hidden="true"></span>
                                <span class="run-irr-name">{*name}</span>
                                <Chip tone=Tone::Warn>"需确认"</Chip>
                                <span class="meta break">{*detail}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="run-validity">
                        <span class="meta">"计划有效期"</span>
                        <span class="unobserved">"未观察"</span>
                        <span class="meta">"过期必须重新 plan"</span>
                    </div>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    view! {
        <ViewPage view=view state="gap" evidence="illustrative".to_string() note=note>
            {body}
        </ViewPage>
    }
}

// --- V-29 资源、claim 与数据面 ------------------------------------------------

#[derive(Clone)]
struct DatapathData {
    routes: Result<RoutesResponse, ApiFailure>,
    interfaces: Result<Interfaces, ApiFailure>,
    chains: Result<TcxChains, ApiFailure>,
    overview: Result<serde_json::Value, ApiFailure>,
}

fn attachment_verified(text: &str) -> Option<bool> {
    if text.contains("verified true") {
        Some(true)
    } else if text.contains("verified false") {
        Some(false)
    } else {
        None
    }
}

fn route_cells(value: &serde_json::Value) -> Vec<String> {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    let dst = text("dst").unwrap_or_else(|| "未观察".into());
    let prefixlen = value
        .get("prefixlen")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let cidr = if dst == "default" {
        "default".to_string()
    } else {
        format!("{dst}/{prefixlen}")
    };
    vec![
        cidr,
        text("gateway").unwrap_or_else(|| "未观察".into()),
        text("dev").unwrap_or_else(|| "未观察".into()),
        value
            .get("metric")
            .and_then(serde_json::Value::as_u64)
            .map(|metric| metric.to_string())
            .unwrap_or_else(|| "未观察".into()),
        text("protocol").unwrap_or_else(|| "未观察".into()),
    ]
}

pub fn datapath_view() -> impl IntoView {
    let view = view_meta::view("V-29").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<DatapathData, ApiFailure>>);
    let reload = RwSignal::new(0u32);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let (routes, interfaces, chains, overview) = futures::join!(
                api::get::<RoutesResponse>("/api/v1/observability/routes"),
                api::get::<Interfaces>("/api/v1/network/interfaces"),
                api::get::<TcxChains>("/api/v1/lan/tcx-chains"),
                api::get_value("/api/v1/observability/overview"),
            );
            if routes.is_err() && interfaces.is_err() && chains.is_err() {
                let failure = routes.err().unwrap_or_else(ApiFailure::default);
                data.set(Some(Err(failure)));
                return;
            }
            data.set(Some(Ok(DatapathData {
                routes,
                interfaces,
                chains,
                overview,
            })));
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    let note = view.gap_note.to_string();

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string() note=note.clone()>
                <Loading label="正在读取路由、接口、TCX 链与观测概览" rows=4/>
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
            let captured = data
                .routes
                .as_ref()
                .ok()
                .map(|routes| routes.captured_at.clone())
                .filter(|captured| !captured.is_empty())
                .or_else(|| {
                    data.interfaces
                        .as_ref()
                        .ok()
                        .map(|inventory| inventory.captured_at.clone())
                })
                .unwrap_or_default();
            let stale = stale_from(&captured);
            let routes_unobserved = data
                .routes
                .as_ref()
                .ok()
                .is_some_and(|routes| routes.unobserved);
            let empty = routes_unobserved
                && data
                    .interfaces
                    .as_ref()
                    .ok()
                    .is_some_and(|inventory| inventory.interfaces.is_empty())
                && data
                    .chains
                    .as_ref()
                    .ok()
                    .is_some_and(|chains| chains.chains.is_empty());
            let state = if empty { "empty" } else { "ready" };
            let body = datapath_ready(app, data, retry);
            if captured.is_empty() {
                view! {
                    <ViewPage view=view state=state evidence="observed".to_string() note=note.clone()>
                        {body}
                    </ViewPage>
                }
                .into_view()
            } else {
                view! {
                    <ViewPage view=view state=state evidence="observed".to_string()
                        freshness=(captured, stale) note=note.clone()>
                        {body}
                    </ViewPage>
                }
                .into_view()
            }
        }
    }
}

fn datapath_ready(_app: App, data: DatapathData, retry: Callback<()>) -> impl IntoView {
    let DatapathData {
        routes,
        interfaces,
        chains,
        overview,
    } = data;
    let overview_ok = overview.is_ok();
    let nat_block = overview_blocks(&overview)
        .and_then(|blocks| blocks.get("nat"))
        .cloned();

    // Routes.
    let (rules, tables, routes_unobserved, routes_reason, routes_source) = match &routes {
        Ok(routes) => (
            routes.rules.clone(),
            routes.tables.clone(),
            routes.unobserved,
            routes.reason.clone().unwrap_or_default(),
            routes.source.clone().unwrap_or_default(),
        ),
        Err(_) => (Vec::new(), Vec::new(), true, String::new(), String::new()),
    };
    let route_count: usize = tables.iter().map(|table| table.routes.len()).sum();
    let fib_bars: Vec<Bar> = tables
        .iter()
        .map(|table| Bar {
            label: table.display_name(),
            value: Some(table.routes.len() as f64),
            tone: None,
        })
        .collect();

    // Interfaces and kinds.
    let iface_list: Vec<Interface> = interfaces
        .as_ref()
        .map(|inventory| inventory.interfaces.clone())
        .unwrap_or_default();
    let mut kinds: Vec<(String, usize)> = Vec::new();
    for iface in &iface_list {
        let kind = if iface.kind.is_empty() {
            "未观察".to_string()
        } else {
            iface.kind.clone()
        };
        match kinds.iter_mut().find(|(name, _)| *name == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let kind_bars: Vec<Bar> = kinds
        .iter()
        .map(|(kind, count)| Bar {
            label: kind.clone(),
            value: Some(*count as f64),
            tone: None,
        })
        .collect();
    let iface_names: Vec<String> = iface_list.iter().map(|iface| iface.name.clone()).collect();

    // TCX chains.
    let chain_list: Vec<TcxChain> = chains
        .as_ref()
        .map(|reply| reply.chains.clone())
        .unwrap_or_default();
    let entry_count: usize = chain_list.iter().map(|chain| chain.entries.len()).sum();
    let owned_true: usize = chain_list
        .iter()
        .flat_map(|chain| chain.entries.iter())
        .filter(|entry| entry.owned)
        .count();
    let owned_false: usize = chain_list
        .iter()
        .flat_map(|chain| chain.entries.iter())
        .filter(|entry| !entry.owned)
        .count();

    // Interface → TCX chain topology (only observed nodes and edges).
    let mut topo_nodes: Vec<TopoNode> = Vec::new();
    let mut topo_edges: Vec<TopoEdge> = Vec::new();
    for iface in &iface_list {
        topo_nodes.push(TopoNode {
            id: format!("if:{}", iface.name),
            label: iface.name.clone(),
            layer: 0,
            kind: iface.kind.clone(),
            state: (iface.link_state == "up").then(|| "运行中".into()),
        });
    }
    for chain in &chain_list {
        let chain_id = format!("chain:{}:{}", chain.interface, chain.direction);
        let all_owned = !chain.entries.is_empty() && chain.entries.iter().all(|entry| entry.owned);
        topo_nodes.push(TopoNode {
            id: chain_id.clone(),
            label: format!("{} {}", chain.interface, chain.direction),
            layer: 1,
            kind: "tcx-chain".into(),
            state: all_owned.then(|| "运行中".into()),
        });
        if iface_names.contains(&chain.interface) {
            topo_edges.push(TopoEdge {
                from: format!("if:{}", chain.interface),
                to: chain_id,
                label: Some(format!("{} 条", chain.entries.len())),
            });
        }
    }

    // NAT block: explicitly unobserved; attachments are the only NAT evidence.
    let (nat_reason, attach_count, attachments) = match &nat_block {
        Some(block) => (
            block
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unobserved")
                .to_string(),
            block
                .get("attach_count")
                .and_then(serde_json::Value::as_u64),
            block
                .get("attachments")
                .and_then(serde_json::Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        ),
        None => (
            if overview_ok {
                "overview 未返回 nat 区块".to_string()
            } else {
                "overview 未返回".to_string()
            },
            None,
            Vec::new(),
        ),
    };
    let nat_attachments_for_claims = attachments.clone();

    // Writer evidence rows: TCX owned flags and NAT verified flags.
    let mut writer_rows: Vec<(&'static str, String, String, Option<bool>, String)> = Vec::new();
    for chain in &chain_list {
        for entry in &chain.entries {
            writer_rows.push((
                "TCX",
                format!("{} {}", chain.interface, chain.direction),
                format!(
                    "{} · program {} · link {}",
                    if entry.name.is_empty() {
                        "未命名".to_string()
                    } else {
                        entry.name.clone()
                    },
                    entry.program_id,
                    entry.link_id
                ),
                Some(entry.owned),
                "owned".into(),
            ));
        }
    }
    for text in &nat_attachments_for_claims {
        writer_rows.push((
            "NAT",
            text.clone(),
            String::new(),
            attachment_verified(text),
            "verified".into(),
        ));
    }
    let writer_count = writer_rows.len();

    let mount_rows: Vec<Vec<String>> = iface_list
        .iter()
        .map(|iface| {
            vec![
                iface.name.clone(),
                iface.kind.clone(),
                iface
                    .iflink
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "未观察".into()),
                iface.master.clone().unwrap_or_else(|| "—".into()),
                match &iface.bridge_members {
                    Some(members) if members.is_empty() => "无成员".into(),
                    Some(members) => members.join(" "),
                    None => "非桥/未观察".into(),
                },
                iface.netns.clone().unwrap_or_else(|| "未观察".into()),
            ]
        })
        .collect();

    let fib_bars_empty = fib_bars.is_empty();
    let kind_bars_empty = kind_bars.is_empty();
    let has_chains = !chain_list.is_empty();
    let has_attachments = !attachments.is_empty();

    view! {
        <div class="stack run-view">
            <div class="run-first run-dp-first">
                <section data-block="datapath" data-q="datapath" class="run-dp-datapath">
                    <h2>"内核数据面" <span class="grow"></span> <EvidenceBadge evidence="observed"/></h2>
                    <div class="run-stat-strip">
                        <span class="stat-inline"><span class="stat-value">{tables.len()}</span><span class="stat-label">"路由表"</span></span>
                        <span class="stat-inline"><span class="stat-value">{route_count}</span><span class="stat-label">"路由"</span></span>
                        <span class="stat-inline"><span class="stat-value">{rules.len()}</span><span class="stat-label">"RPDB 规则"</span></span>
                        <span class="stat-inline"><span class="stat-value">{iface_list.len()}</span><span class="stat-label">"接口"</span></span>
                        <span class="stat-inline"><span class="stat-value">{chain_list.len()}</span><span class="stat-label">"TCX 链"</span></span>
                        <span class="stat-inline"><span class="stat-value">{entry_count}</span><span class="stat-label">"TCX 条目"</span></span>
                    </div>
                    {routes_unobserved.then(|| view! {
                        <div class="callout" data-tone="warn" data-gap-note>
                            <span class="meta">"路由观察未完成：" <span class="mono">{routes_reason.clone()}</span></span>
                        </div>
                    })}
                    {match &routes {
                        Err(failure) => view! { <ErrorState failure=failure.clone() retry=Some(retry)/> }.into_view(),
                        Ok(_) => view! {
                            <div class="run-dp-charts">
                                {if fib_bars_empty {
                                    view! { <span class="empty-inline">"没有可显示的路由表"</span> }.into_view()
                                } else {
                                    view! {
                                        <BarChart title="各路由表路由数" bars=fib_bars unit=Some("条".into()) height=88
                                            evidence=Some("observed".into())
                                            aria_label=Some("各路由表的路由条数".into())
                                            empty_label=Some("未观察".into())/>
                                    }.into_view()
                                }}
                                {if kind_bars_empty {
                                    view! { <span class="empty-inline">"没有可显示的接口"</span> }.into_view()
                                } else {
                                    view! {
                                        <BarChart title="接口类型分布" bars=kind_bars unit=Some("个".into()) height=88
                                            evidence=Some("observed".into())
                                            aria_label=Some("接口按类型的数量分布".into())
                                            empty_label=Some("未观察".into())/>
                                    }.into_view()
                                }}
                            </div>
                        }.into_view(),
                    }}
                    {match &interfaces {
                        Err(failure) => view! { <ErrorState failure=failure.clone() retry=Some(retry)/> }.into_view(),
                        Ok(_) => ().into_view(),
                    }}
                </section>

                <section data-block="mounts" data-q="mounts" class="run-dp-mounts">
                    <h2>"接口挂载与 TCX 链" <span class="meta">{iface_list.len()} " 接口 · " {chain_list.len()} " 链 · " {entry_count} " 条目"</span>
                        <span class="grow"></span> <EvidenceBadge evidence="observed"/></h2>
                    {match &interfaces {
                        Err(failure) => view! { <ErrorState failure=failure.clone() retry=Some(retry)/> }.into_view(),
                        Ok(_) => ().into_view(),
                    }}
                    {match &chains {
                        Err(failure) => view! { <ErrorState failure=failure.clone() retry=Some(retry)/> }.into_view(),
                        Ok(_) => ().into_view(),
                    }}
                    <TopologyGraph title="接口 → TCX 链" nodes=topo_nodes edges=topo_edges
                        evidence=Some("observed".into())
                        aria_label=Some("接口到 TCX 链的挂载关系".into())
                        height=118 empty_label=Some("没有可显示的接口或 TCX 链".into())/>
                    {if has_chains {
                        view! {
                            <div class="run-chain-list">
                                {chain_list.clone().into_iter().map(|chain| {
                                    let revision = if chain.revision.is_empty() {
                                        "未观察".to_string()
                                    } else {
                                        chain.revision.clone()
                                    };
                                    view! {
                                        <div class="run-chain-row" data-chain-interface=chain.interface.clone()
                                             data-chain-direction=chain.direction.clone()>
                                            <span class="run-chain-name">
                                                <span class="mono">{chain.interface.clone()}</span>
                                                <Chip tone=Tone::Info>{chain.direction.clone()}</Chip>
                                                <span class="meta">"rev " <span class="mono">{revision}</span></span>
                                            </span>
                                            <span class="run-chain-entries">
                                                {chain.entries.iter().map(|entry| {
                                                    view! {
                                                        <span class="run-chain-entry" data-owned=if entry.owned { "true" } else { "false" }>
                                                            <span class="mono">{if entry.name.is_empty() { "未命名".to_string() } else { entry.name.clone() }}</span>
                                                            <span class="meta mono">"prog " {entry.program_id} " · link " {entry.link_id}</span>
                                                            {if entry.owned {
                                                                view! { <Chip tone=Tone::Info>"owned"</Chip> }.into_view()
                                                            } else {
                                                                view! { <Chip tone=Tone::Warn>"非 loimi"</Chip> }.into_view()
                                                            }}
                                                        </span>
                                                    }
                                                }).collect_view()}
                                                {chain.entries.is_empty().then(|| view! { <span class="empty-inline">"链为空"</span> })}
                                            </span>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_view()
                    } else {
                        view! {
                            <span class="empty-inline">"没有 TCX 链：/api/v1/lan/tcx-chains 返回空列表。"</span>
                        }.into_view()
                    }}
                </section>

                <section data-block="claims" data-q="claims" class="run-dp-claims">
                    <h2>"资源 claim 与写入者" <span class="grow"></span> <EvidenceBadge evidence="observed"/></h2>
                    <GapState status="设计未实现"
                        note="资源 claim/owner 六态与 map 清单无 API；下方为设计态六态，以及本页可读的写入者标志。".into()/>
                    <div class="run-claim-grid" aria-label="claim 六态（设计态，全部未观察）">
                        {[
                            ("available", "无人占用"),
                            ("claimed", "loimi 持有写入权"),
                            ("foreign", "他方持有，不抢占"),
                            ("conflict", "claim 互斥"),
                            ("drift", "与声明不符"),
                            ("recovery", "部分完成待恢复"),
                        ].iter().map(|(key, meaning)| view! {
                            <div class="run-claim-cell" data-claim-state=*key>
                                <span class="mono">{*key}</span>
                                <span class="meta">{*meaning}</span>
                                <StatusGlyph l1="尚未核查" weak=Some(true)/>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="run-claim-map">
                        <span class="meta">"map 清单 / pin / schema / owner"</span>
                        <span class="unobserved">"未观察"</span>
                    </div>
                    <div class="run-writer-list">
                        <div class="run-writer-head">
                            <span class="meta">"写入者证据" <span class="badge-count">{writer_count}</span></span>
                            <span class="meta">"仅 TCX owned 与 NAT verified 标志"</span>
                        </div>
                        {if writer_rows.is_empty() {
                            view! {
                                <span class="empty-inline">"没有可读的写入者标志：TCX 链为空或未观察，NAT attachments 未观察。"</span>
                            }.into_view()
                        } else {
                            view! {
                                <div class="run-writer-rows">
                                    {writer_rows.into_iter().map(|(source, object, detail, flag, flag_name)| view! {
                                        <div class="run-writer-row" data-writer-source=source>
                                            <span class="meta mono">{source}</span>
                                            <span class="mono break">{object}</span>
                                            {(!detail.is_empty()).then(|| view! { <span class="meta mono break">{detail}</span> })}
                                            {match flag {
                                                Some(true) => view! { <Chip tone=Tone::Info>{format!("{flag_name}=true")}</Chip> }.into_view(),
                                                Some(false) => view! { <Chip tone=Tone::Warn>{format!("{flag_name}=false")}</Chip> }.into_view(),
                                                None => view! { <span class="unobserved">{format!("{flag_name} 未观察")}</span> }.into_view(),
                                            }}
                                        </div>
                                    }).collect_view()}
                                </div>
                            }.into_view()
                        }}
                        <span class="meta">"TCX 条目：owned=true " {owned_true} " · owned=false " {owned_false}</span>
                    </div>
                </section>

                <section data-block="nat" data-q="nat" class="run-dp-nat">
                    <h2>"NAT 会话与 bindings" <span class="grow"></span> <EvidenceBadge evidence="unobserved"/></h2>
                    <div class="run-nat-head">
                        <StatusGlyph l1="尚未核查" weak=Some(true)/>
                        <span class="mono break">{nat_reason.clone()}</span>
                    </div>
                    <div class="run-nat-grid">
                        <div class="run-nat-cell">
                            <span class="meta">"NAT 会话表"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="run-nat-cell">
                            <span class="meta">"bindings"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="run-nat-cell">
                            <span class="meta">"attach_count"</span>
                            <span class="mono">{attach_count.map(|count| count.to_string()).unwrap_or_else(|| "未观察".into())}</span>
                        </div>
                        <div class="run-nat-cell">
                            <span class="meta">"attachments"</span>
                            <span class="mono">{attachments.len()}</span>
                        </div>
                    </div>
                    {if has_attachments {
                        view! {
                            <div class="run-nat-attachments">
                                {attachments.iter().map(|text| {
                                    let verified = attachment_verified(text);
                                    view! {
                                        <div class="run-nat-attachment">
                                            <span class="mono break">{text.clone()}</span>
                                            {match verified {
                                                Some(true) => view! { <Chip tone=Tone::Info>"verified"</Chip> }.into_view(),
                                                Some(false) => view! { <Chip tone=Tone::Warn>"未验证"</Chip> }.into_view(),
                                                None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                                            }}
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_view()
                    } else {
                        view! { <span class="empty-inline">"overview.nat 未返回 attachments。"</span> }.into_view()
                    }}
                    <span class="viz-caption" data-gap-note>
                        "NAT 会话与 bindings 明确未观察：会话表由 ownct 声明为不可观察，attachments 是唯一的 NAT 证据。"
                    </span>
                </section>
            </div>

            <section data-block="routes" class="run-dp-routes">
                <h2>"路由表明细" <span class="meta">{tables.len()} " 张表 · " {route_count} " 条路由"</span></h2>
                {if tables.is_empty() {
                    view! { <span class="empty-inline">"没有路由表（或观察未完成）。"</span> }.into_view()
                } else {
                    view! {
                        <div class="run-route-tables">
                            {tables.iter().map(|table| {
                                let label = format!("{} {}", table.family.clone().unwrap_or_default(), table.display_name());
                                let rows: Vec<Vec<String>> = table.routes.iter().map(route_cells).collect();
                                let count = rows.len();
                                view! {
                                    <div class="run-route-table">
                                        <div class="run-route-table-head">
                                            <strong class="mono">{label.clone()}</strong>
                                            <span class="meta">{count} " 条"</span>
                                        </div>
                                        <DataTable caption=format!("{label} 路由表")
                                            columns=vec!["目的", "网关", "设备", "metric", "协议"]
                                            rows=rows numeric=Some(vec![false, false, false, true, false])/>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }.into_view()
                }}
            </section>

            <section data-block="mounts-detail" class="run-dp-mounts-detail">
                <h2>"接口挂载明细" <span class="meta">{iface_list.len()} " 个接口"</span></h2>
                {if iface_list.is_empty() {
                    view! { <span class="empty-inline">"没有接口清单。"</span> }.into_view()
                } else {
                    view! {
                        <div class="table-scroll scroll-x run-mount-table">
                            <table class="data-table compact" data-table>
                                <caption class="sr-only">"接口挂载：kind / iflink / master / bridge_members / netns"</caption>
                                <thead><tr>
                                    <th scope="col">"接口"</th>
                                    <th scope="col">"kind"</th>
                                    <th scope="col">"iflink"</th>
                                    <th scope="col">"master"</th>
                                    <th scope="col">"bridge_members"</th>
                                    <th scope="col">"netns"</th>
                                </tr></thead>
                                <tbody>
                                    {mount_rows.into_iter().map(|row| view! {
                                        <tr>
                                            {row.into_iter().enumerate().map(|(index, cell)| {
                                                if index == 0 {
                                                    view! { <th scope="row" class="mono">{cell}</th> }.into_view()
                                                } else {
                                                    view! { <td class="mono">{cell}</td> }.into_view()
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

            <section data-block="addresses" class="run-dp-addresses">
                <h2>"接口地址" <span class="meta">{iface_list.len()} " 个接口"</span></h2>
                {if iface_list.is_empty() {
                    view! { <span class="empty-inline">"没有接口地址可显示。"</span> }.into_view()
                } else {
                    let rows: Vec<Vec<String>> = iface_list.iter().flat_map(|iface| {
                        let name = iface.name.clone();
                        let link = iface.link_state.clone();
                        let addresses = iface.addresses.clone().unwrap_or_default();
                        if addresses.is_empty() {
                            vec![vec![name.clone(), link.clone(), "—".into(), "—".into(), "—".into(), "未观察".into()]]
                        } else {
                            addresses.into_iter().map(|address| vec![
                                name.clone(),
                                link.clone(),
                                address.family.clone(),
                                format!("{}/{}", address.address, address.prefixlen),
                                address.scope.clone().unwrap_or_else(|| "未观察".into()),
                                "直接观察".into(),
                            ]).collect()
                        }
                    }).collect();
                    view! {
                        <DataTable caption="接口地址清单"
                            columns=vec!["接口", "link_state", "族", "地址", "scope", "证据"]
                            rows=rows/>
                    }.into_view()
                }}
            </section>

            <div class="run-provenance viz-caption" data-evidence-note>
                <span>"路由来自 " <span class="mono">{if routes_source.is_empty() { "未观察".into() } else { routes_source }}</span></span>
                <span>"接口与 TCX 链为直接观察；NAT 会话表未观察。"</span>
                <span>"TCX 链按 models::TcxChains 解码；NAT 会话表未观察。"</span>
            </div>
        </div>
    }
}

// --- V-30 operation 账本 ------------------------------------------------------

const OPERATION_PHASES: [(&str, &str); 4] = [
    ("accepted", "受理"),
    ("persisted", "持久化"),
    ("applying", "应用"),
    ("result", "结果"),
];

fn phase_word(phase: &str) -> (&'static str, Tone) {
    match phase {
        "applied" | "succeeded" | "completed" => ("运行中", Tone::Success),
        "needs_recovery" => ("需恢复", Tone::Danger),
        "unknown" => ("未知", Tone::Warn),
        "failed" => ("降级", Tone::Danger),
        "accepted" | "persisted" | "planned" | "pending" | "queued" => ("等待批准", Tone::Info),
        "applying" | "executing" | "in_progress" => ("交接中", Tone::Info),
        "compensated" | "rolled_back" | "cancelled" => ("已停用", Tone::Neutral),
        other => (evidence::l1(other).0, Tone::Neutral),
    }
}

fn phase_rank(phase: &str) -> usize {
    match phase {
        "accepted" => 0,
        "persisted" => 1,
        "applying" => 2,
        _ => 3,
    }
}

fn phase_node_state(index: usize, phase: &str) -> &'static str {
    let rank = phase_rank(phase);
    if index < rank {
        return "done";
    }
    if index > rank {
        return "unknown";
    }
    match phase {
        "applied" => "done",
        "failed" | "needs_recovery" => "failed",
        "unknown" => "unknown",
        "accepted" | "persisted" | "applying" => "current",
        _ => "unknown",
    }
}

fn phase_node_label(index: usize, phase: &str) -> String {
    if index < OPERATION_PHASES.len() - 1 {
        return OPERATION_PHASES[index].1.to_string();
    }
    if phase.is_empty() {
        "未观察".to_string()
    } else {
        phase.to_string()
    }
}

fn effect_l1(status: &str) -> &'static str {
    match status {
        "completed" => "运行中",
        "failed" => "降级",
        "unknown" => "未知",
        "running" => "交接中",
        "not_started" | "" => "尚未核查",
        other => evidence::l1(other).0,
    }
}

fn step_l1(status: Option<&str>) -> &'static str {
    match status.unwrap_or("") {
        "completed" => "运行中",
        "running" => "交接中",
        "failed" => "降级",
        "unknown" => "未知",
        "not_started" | "" => "尚未核查",
        other => evidence::l1(other).0,
    }
}

fn is_unknown_step(step: &crate::models::OperationStep) -> bool {
    step.status.as_deref() == Some("unknown") || step.error.is_some()
}

fn operation_target_text(op: &Operation) -> String {
    match &op.target {
        Some(target) => {
            if target.kind.is_empty() {
                target.id.clone()
            } else {
                format!("{} {}", target.kind, target.id)
            }
        }
        None => "未观察".into(),
    }
}

fn operation_identity_rows(op: &Operation) -> Vec<(&'static str, String)> {
    vec![
        ("operation id", op.id().unwrap_or("未观察").to_string()),
        (
            "installation_id",
            op.installation_id
                .clone()
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "operation_owner",
            op.operation_owner
                .clone()
                .unwrap_or_else(|| "未观察".into()),
        ),
        (
            "request_id",
            op.request_id.clone().unwrap_or_else(|| "未观察".into()),
        ),
        (
            "idempotency_key",
            op.idempotency_key
                .clone()
                .unwrap_or_else(|| "未观察".into()),
        ),
    ]
}

fn effect_card(label: &'static str, key: &'static str, effect: Option<&Effect>) -> impl IntoView {
    match effect {
        Some(effect) => {
            let word = effect_l1(&effect.status);
            let evidence_text = if effect.evidence.is_empty() {
                "未观察".to_string()
            } else {
                effect.evidence.join(" ")
            };
            view! {
                <div class="run-effect-card" data-effect=key>
                    <span class="run-effect-head">
                        <span class="meta">{label}</span>
                        <StatusGlyph l1=word.to_string() weak=Some(true)/>
                        <span class="meta mono">{effect.status.clone()}</span>
                    </span>
                    <span class="meta run-clamp-2" title=effect.reason.clone()>{effect.reason.clone()}</span>
                    <span class="meta mono run-clamp" title=evidence_text.clone()>"证据 " {evidence_text}</span>
                </div>
            }
            .into_view()
        }
        None => view! {
            <div class="run-effect-card" data-effect=key>
                <span class="meta">{label}</span>
                <span class="unobserved">"未观察"</span>
            </div>
        }
        .into_view(),
    }
}

fn phase_chain_view(op: &Operation) -> impl IntoView + use<> {
    let phase = op.phase.clone().unwrap_or_default();
    let count = OPERATION_PHASES.len();
    view! {
        <div class="step-chain run-phase-chain" aria-label="operation 阶段链">
            {OPERATION_PHASES.iter().enumerate().map(|(index, (key, _))| {
                let state = phase_node_state(index, &phase);
                let label = phase_node_label(index, &phase);
                let terminal = index + 1 == count;
                view! {
                    <span class="step-node" data-state=state data-phase=*key>
                        <span class="step-mark" aria-hidden="true"></span>
                        <span>{label}</span>
                    </span>
                    {(!terminal).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                }
            }).collect_view()}
        </div>
    }
}

fn steps_compact_view(op: &Operation) -> impl IntoView + use<> {
    let steps = op.steps.clone().unwrap_or_default();
    if steps.is_empty() {
        return view! { <span class="empty-inline">"步骤未观察：operation 未返回 steps。"</span> }
            .into_view();
    }
    view! {
        <div class="run-step-list" role="list" aria-label="operation 步骤">
            {steps.iter().map(|step| {
                let unknown = is_unknown_step(step);
                let word = step_l1(step.status.as_deref());
                view! {
                    <div class="run-step-row" role="listitem" data-step-id=step.id.clone()
                         data-step-status=step.status.clone().unwrap_or_default()
                         data-unknown=unknown.then_some("true")
                         data-irreversible=step.irreversible.then_some("true")>
                        <span class="mono run-step-id">{step.id.clone()}</span>
                        <span class="run-step-title">{step.title.clone()}</span>
                        <StatusGlyph l1=word.to_string() weak=Some(true)/>
                        {step.irreversible.then(|| view! {
                            <span class="run-irr-flag">"不可逆"</span>
                        })}
                        {step.irreversible.then(|| view! {
                            <span class="meta">{if step.irreversible_passed { "已越过" } else { "未越过" }}</span>
                        })}
                        {step.error.as_ref().map(|error| view! {
                            <span class="meta mono break">{format!("{} · {}", error.stage, error.kind)}</span>
                        })}
                    </div>
                }
            }).collect_view()}
        </div>
    }
    .into_view()
}

fn effects_view(op: &Operation) -> impl IntoView + use<> {
    let effects = op.effects.clone();
    view! {
        <div class="run-effects" aria-label="效果向量（persisted / applied / actual 三列独立）">
            {effect_card("persisted 已持久化", "persisted", effects.as_ref().and_then(|value| value.persisted.as_ref()))}
            {effect_card("applied 已应用", "applied", effects.as_ref().and_then(|value| value.applied.as_ref()))}
            {effect_card("actual 实际", "actual", effects.as_ref().and_then(|value| value.actual.as_ref()))}
        </div>
    }
}

fn revisions_view(op: &Operation) -> impl IntoView + use<> {
    let revisions = op.revisions.clone();
    let cell = |label: &'static str, value: Option<String>| {
        let value = value.unwrap_or_else(|| "未观察".into());
        view! {
            <span class="run-rev-cell">
                <span class="meta">{label}</span>
                <span class="mono">{value}</span>
            </span>
        }
    };
    view! {
        <div class="run-revisions" aria-label="revision 五值">
            {cell("base", revisions.as_ref().and_then(|value| value.base.clone()))}
            {cell("expected", revisions.as_ref().and_then(|value| value.expected.clone()))}
            {cell("persisted", revisions.as_ref().and_then(|value| value.persisted.clone()))}
            {cell("applied", revisions.as_ref().and_then(|value| value.applied.clone()))}
            {cell("observed", revisions.as_ref().and_then(|value| value.observed.clone()))}
        </div>
    }
}

fn identity_view(op: &Operation) -> impl IntoView + use<> {
    let rows = operation_identity_rows(op);
    view! {
        <div class="run-identity" aria-label="身份四元组（可关联、不可代用）">
            {rows.into_iter().map(|(label, value)| view! {
                <span class="run-id-cell">
                    <span class="meta">{label}</span>
                    <span class="mono break">{value}</span>
                </span>
            }).collect_view()}
        </div>
    }
}

fn cli_view(op: &Operation) -> impl IntoView + use<> {
    match &op.cli_equivalent {
        Some(cli) if !cli.is_empty() => view! {
            <div class="run-cli">
                <span class="meta">"cli_equivalent"</span>
                <CodeBlock code=cli.clone()/>
            </div>
        }
        .into_view(),
        _ => view! {
            <div class="run-cli">
                <span class="meta">"cli_equivalent"</span>
                <span class="unobserved">"未观察：后端未给出 CLI 等价命令"</span>
            </div>
        }
        .into_view(),
    }
}

/// The single main recovery action. It is never "retry": needs_recovery and
/// unknown outcomes are resolved by re-planning or by an out-of-band record.
fn recovery_main_action(op: &Operation) -> Option<(&'static str, String, &'static str)> {
    let recovery = op.recovery.as_ref()?;
    let actions = recovery.allowed_actions.clone().unwrap_or_default();
    let target_id = op
        .target
        .as_ref()
        .map(|target| target.id.clone())
        .filter(|id| !id.is_empty());
    if actions.iter().any(|action| action == "replan") {
        let href = match &target_id {
            Some(id) => format!("/network/interfaces?if={}", encode(id)),
            None => "/network/interfaces".to_string(),
        };
        return Some(("重新计划", href, "link"));
    }
    if actions
        .iter()
        .any(|action| action == "manual_takeover_record")
    {
        return Some(("人工接管并记录", String::new(), "cli"));
    }
    None
}

#[component]
fn RequeryForm(initial: String) -> impl IntoView {
    let app = expect_context::<App>();
    let key = RwSignal::new(initial);
    let error = RwSignal::new(None::<String>);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let value = key.get_untracked().trim().to_string();
        if value.is_empty() {
            error.set(Some("填写 idempotency_key 后再查询。".into()));
            return;
        }
        error.set(None);
        app.navigate(&format!(
            "/runtime/operations?idempotency_key={}",
            encode(&value)
        ));
    };
    view! {
        <form class="run-requery" on:submit=submit novalidate>
            <div class="field" class:invalid=move || error.get().is_some()>
                <label for="run-requery-key">"按幂等 key 重查"</label>
                <input id="run-requery-key" name="idempotency_key" type="text" autocomplete="off"
                    placeholder="idem-…"
                    aria-invalid=move || error.get().is_some().then_some("true")
                    aria-describedby="run-requery-hint run-requery-error"
                    prop:value=move || key.get()
                    on:input=move |event| { error.set(None); key.set(event_target_value(&event)); }/>
                <span id="run-requery-hint" class="field-hint meta">"重查不重新执行；404 不证明从未执行。"</span>
                <span id="run-requery-error" class="field-error" role="alert">
                    {move || error.get().unwrap_or_default()}
                </span>
            </div>
            <button type="submit" class="button secondary">
                {crate::icons::icon("search", 14)}"查询"
            </button>
        </form>
    }
}

#[derive(Clone)]
enum OpsData {
    Detail {
        op: Result<Operation, ApiFailure>,
        history: Result<OperationsReply, ApiFailure>,
        via_key: Option<String>,
        requested_id: String,
    },
    List {
        list: OperationsReply,
        latest: Option<Result<Operation, ApiFailure>>,
    },
}

fn history_rows_view(
    app: App,
    rows: Vec<OperationRow>,
    current: Option<String>,
    limit: Option<usize>,
) -> impl IntoView {
    if rows.is_empty() {
        return view! { <span class="empty-inline">"保留期内没有其他 operation。"</span> }
            .into_view();
    }
    let shown: Vec<OperationRow> = rows.into_iter().take(limit.unwrap_or(usize::MAX)).collect();
    view! {
        <div class="run-history-list">
            {shown.into_iter().map(|row| {
                let id = row.id().unwrap_or("未观察").to_string();
                let href = format!("/runtime/operations/{id}");
                let (word, tone) = phase_word(row.phase.as_deref().unwrap_or(""));
                let is_current = current.as_deref().is_some_and(|current| current == id);
                view! {
                    <a class="run-history-row" href=href.clone() data-current=is_current.then_some("true")
                       data-phase=row.phase.clone().unwrap_or_default()
                       on:click=move |event| { crate::state::on_link(app, &event, &href) }>
                        <Chip tone=tone>{word}</Chip>
                        <span class="mono run-history-id">{id.clone()}</span>
                        <span class="run-history-action">{row.action.clone().unwrap_or_else(|| "未观察".into())}</span>
                        <span class="meta mono">{row.target.clone().unwrap_or_else(|| "未观察".into())}</span>
                        <span class="grow"></span>
                        <RelativeTime at=row.created_at.clone().unwrap_or_default()/>
                        {row.error.clone().map(|error| view! { <span class="meta break">{error}</span> })}
                    </a>
                }
            }).collect_view()}
        </div>
    }
    .into_view()
}

fn phase_bars(rows: &[OperationRow]) -> Vec<Bar> {
    let mut counts: Vec<(String, f64)> = Vec::new();
    for row in rows {
        let phase = row.phase.clone().unwrap_or_else(|| "未观察".into());
        match counts.iter_mut().find(|(name, _)| *name == phase) {
            Some((_, count)) => *count += 1.0,
            None => counts.push((phase, 1.0)),
        }
    }
    counts
        .into_iter()
        .map(|(label, count)| Bar {
            label,
            value: Some(count),
            tone: None,
        })
        .collect()
}

fn retention_view(op: &Operation) -> impl IntoView + use<> {
    let record = op.record.clone();
    let queryable = record.as_ref().and_then(|record| record.queryable);
    let persists = record
        .as_ref()
        .and_then(|record| record.persists_across_restart);
    let expired = record.as_ref().and_then(|record| record.expired);
    let policy = record
        .as_ref()
        .and_then(|record| record.retention.as_ref())
        .and_then(|retention| retention.policy.clone());
    let expires_at = record
        .as_ref()
        .and_then(|record| record.retention.as_ref())
        .and_then(|retention| retention.expires_at.clone());
    let flag = |value: Option<bool>| match value {
        Some(true) => "是".to_string(),
        Some(false) => "否".to_string(),
        None => "未观察".to_string(),
    };
    view! {
        <div class="stack tight">
            {(expired == Some(true)).then(|| view! {
                <div class="callout" data-tone="warn" data-gap-note>
                    <span class="meta">"记录已过保留期：过期不等于从未执行；查询不到 ≠ 没做过。"</span>
                </div>
            })}
            {(queryable == Some(false)).then(|| view! {
                <div class="callout" data-tone="warn" data-gap-note>
                    <span class="meta">"记录当前不可查询；不可查询不等于从未执行。"</span>
                </div>
            })}
            <div class="run-kv-grid">
                <div class="run-kv"><span class="meta">"queryable"</span><span class="mono">{flag(queryable)}</span></div>
                <div class="run-kv"><span class="meta">"persists_across_restart"</span><span class="mono">{flag(persists)}</span></div>
                <div class="run-kv"><span class="meta">"retention.policy"</span><span class="mono break">{policy.unwrap_or_else(|| "未观察".into())}</span></div>
                <div class="run-kv"><span class="meta">"retention.expires_at"</span><span class="mono break">{expires_at.unwrap_or_else(|| "未观察".into())}</span></div>
                <div class="run-kv"><span class="meta">"expired"</span><span class="mono">{flag(expired)}</span></div>
                <div class="run-kv"><span class="meta">"created_at"</span><span class="mono break">{op.created_at.clone().unwrap_or_else(|| "未观察".into())}</span></div>
                <div class="run-kv"><span class="meta">"updated_at"</span><span class="mono break">{op.updated_at.clone().unwrap_or_else(|| "未观察".into())}</span></div>
            </div>
            <span class="viz-caption" data-gap-note>
                "404 operation_not_found 与 record.expired 是两件事：两者都不证明变更从未执行。"
            </span>
        </div>
    }
}

fn recovery_view(app: App, op: &Operation) -> impl IntoView + use<> {
    let phase = op.phase.clone().unwrap_or_default();
    let recovery = op.recovery.clone();
    let state = recovery
        .as_ref()
        .and_then(|recovery| recovery.state.clone())
        .unwrap_or_else(|| "未观察".into());
    let known_effects = recovery
        .as_ref()
        .and_then(|recovery| recovery.known_effects.clone())
        .unwrap_or_default();
    let owner_items = recovery
        .as_ref()
        .and_then(|recovery| recovery.owner_recovery_items.clone())
        .unwrap_or_default();
    let allowed = recovery
        .as_ref()
        .and_then(|recovery| recovery.allowed_actions.clone())
        .unwrap_or_default();
    let unknown_steps: Vec<crate::models::OperationStep> = op
        .steps
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(is_unknown_step)
        .collect();
    let needs = phase == "needs_recovery" || phase == "unknown" || state == "needs_recovery";
    let main = recovery_main_action(op);
    let target_id = op
        .target
        .as_ref()
        .map(|target| target.id.clone())
        .unwrap_or_default();
    let cli = op.cli_equivalent.clone().unwrap_or_default();
    let action_view = match main {
        Some(("重新计划", href, "link")) => {
            let href_for_click = href.clone();
            view! {
                <div class="run-recovery-action" data-main-action="replan">
                    <a class="button primary" href=href.clone()
                       on:click=move |event| { crate::state::on_link(app, &event, &href_for_click) }>
                        {crate::icons::icon("refresh", 14)}"重新计划"
                    </a>
                    <span class="meta">"唯一主行动：先读回当前状态，再重新 plan；不重试本次 apply。"</span>
                </div>
            }
            .into_view()
        }
        Some((label, _, _)) => view! {
            <div class="run-recovery-action" data-main-action="manual_takeover_record">
                <span class="run-recovery-label">
                    {crate::icons::icon("warning", 14)}
                    <strong>{label}</strong>
                </span>
                <span class="meta">"带外动作：按 cli_equivalent 人工接管并记录；本页不提供重试。"</span>
                {(!cli.is_empty()).then(|| view! { <CodeBlock code=cli.clone()/> })}
            </div>
        }
        .into_view(),
        None => view! {
            <span class="meta">"没有可执行的主行动：allowed_actions 未给出本页可执行项。"</span>
        }
        .into_view(),
    };
    let has_detail = op.error.is_some()
        || op.compensation.is_some()
        || !op.warnings.clone().unwrap_or_default().is_empty()
        || !unknown_steps.is_empty();
    view! {
        <div class="stack tight">
            {if needs {
                view! {
                    <div class="run-recovery-head" data-recovery-state=state.clone()>
                        <StatusGlyph l1=if phase == "unknown" { "未知" } else { "需恢复" } weak=Some(false)/>
                        <span class="meta">"recovery.state " <span class="mono">{state.clone()}</span></span>
                        <Chip tone=Tone::Warn>"不重试"</Chip>
                    </div>
                }.into_view()
            } else {
                view! {
                    <div class="run-recovery-head" data-recovery-state=state.clone()>
                        <StatusGlyph l1="运行中" weak=Some(true)/>
                        <span class="meta">"无未知步骤；recovery.state " <span class="mono">{state.clone()}</span></span>
                    </div>
                }.into_view()
            }}
            {if needs {
                view! {
                    <div class="run-unknown-steps">
                        <span class="meta">"未知步骤 " <span class="badge-count">{unknown_steps.len()}</span></span>
                        {if unknown_steps.is_empty() {
                            view! { <span class="empty-inline">"没有未知步骤"</span> }.into_view()
                        } else {
                            view! {
                                <div class="run-unknown-list">
                                    {unknown_steps.iter().map(|step| view! {
                                        <div class="run-unknown-row" data-unknown-step=step.id.clone()>
                                            <span class="mono">{step.id.clone()}</span>
                                            <span>{step.title.clone()}</span>
                                            {step.error.as_ref().map(|error| {
                                                let text = format!("{} · {}", error.stage, error.kind);
                                                view! { <span class="meta mono run-clamp" title=text.clone()>{text}</span> }
                                            })}
                                        </div>
                                    }).collect_view()}
                                </div>
                            }.into_view()
                        }}
                    </div>
                }.into_view()
            } else {
                ().into_view()
            }}
            {action_view}
            <div class="run-recovery-lists">
                <div class="run-recovery-list">
                    <span class="meta">"known_effects"</span>
                    {if known_effects.is_empty() {
                        view! { <span class="empty-inline">"无"</span> }.into_view()
                    } else {
                        view! { <ul class="run-plain-list">{known_effects.into_iter().map(|item| view! { <li class="meta run-clamp" title=item.clone()>{item}</li> }).collect_view()}</ul> }.into_view()
                    }}
                </div>
                <div class="run-recovery-list">
                    <span class="meta">"owner_recovery_items"</span>
                    {if owner_items.is_empty() {
                        view! { <span class="empty-inline">"无"</span> }.into_view()
                    } else {
                        view! { <ul class="run-plain-list">{owner_items.into_iter().map(|item| view! { <li class="meta run-clamp" title=item.clone()>{item}</li> }).collect_view()}</ul> }.into_view()
                    }}
                </div>
                <div class="run-recovery-list">
                    <span class="meta">"allowed_actions"</span>
                    {if allowed.is_empty() {
                        view! { <span class="empty-inline">"无"</span> }.into_view()
                    } else {
                        view! {
                            <div class="tag-list">
                                {allowed.into_iter().map(|action| view! {
                                    <Chip tone=if action == "replan" { Tone::Info } else { Tone::Neutral }>{action}</Chip>
                                }).collect_view()}
                            </div>
                        }.into_view()
                    }}
                </div>
            </div>
            {(!target_id.is_empty() && needs).then(|| view! {
                <span class="meta">"目标 " <span class="mono">{target_id.clone()}</span>
                    {has_detail.then(|| view! { <span class="meta">" · 完整错误、补偿与警告知见下方“恢复详情”"</span> })}
                </span>
            })}
        </div>
    }
}

/// Full-length recovery evidence: error message, compensation residual, warnings
/// and the complete unknown-step errors. Rendered below the first screen so the
/// compact block above answers "which step is unknown, how to recover" without
/// truncating the operator's evidence.
fn recovery_detail_view(op: &Operation) -> impl IntoView + use<> {
    let unknown_steps: Vec<crate::models::OperationStep> = op
        .steps
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter(is_unknown_step)
        .collect();
    let error = op.error.clone();
    let compensation = op.compensation.clone();
    let warnings = op.warnings.clone().unwrap_or_default();
    let nothing = error.is_none()
        && compensation.is_none()
        && warnings.is_empty()
        && unknown_steps.is_empty();
    view! {
        <div class="stack tight">
            {nothing.then(|| view! { <span class="empty-inline">"没有未知步骤、错误、补偿或警告。"</span> })}
            {(!unknown_steps.is_empty()).then(|| view! {
                <div class="run-unknown-list">
                    {unknown_steps.iter().map(|step| view! {
                        <div class="run-unknown-row" data-unknown-step=step.id.clone()>
                            <span class="mono">{step.id.clone()}</span>
                            <span>{step.title.clone()}</span>
                            {step.error.as_ref().map(|error| view! {
                                <span class="meta mono break">{format!("{} · {} · {}", error.stage, error.kind, error.message)}</span>
                            })}
                        </div>
                    }).collect_view()}
                </div>
            })}
            {error.map(|error| view! {
                <div class="run-error-info" data-error-info>
                    <span class="meta">"error"</span>
                    <span class="mono break">{format!("stage {} · kind {} · outcome {}", error.stage, error.kind, error.outcome.clone().unwrap_or_else(|| "未观察".into()))}</span>
                    <span class="meta break">{error.message}</span>
                </div>
            })}
            {compensation.map(|compensation| view! {
                <div class="run-comp-info">
                    <span class="meta">"compensation"</span>
                    <span class="mono">"attempted " {if compensation.attempted { "true" } else { "false" }} " · result " {compensation.result.clone()}</span>
                    {(!compensation.residual.is_empty()).then(|| view! {
                        <span class="meta break">"residual " {compensation.residual.join(" ")}</span>
                    })}
                </div>
            })}
            {(!warnings.is_empty()).then(|| view! {
                <ul class="run-plain-list run-warnings">
                    {warnings.into_iter().map(|warning| view! { <li class="meta break">{warning}</li> }).collect_view()}
                </ul>
            })}
        </div>
    }
}

fn operation_ledger_block(op: &Operation) -> impl IntoView + use<> {
    let action = op.action.clone().unwrap_or_else(|| "未观察".into());
    let target = operation_target_text(op);
    let phase = op.phase.clone().unwrap_or_default();
    let (word, tone) = phase_word(&phase);
    let effect_status = op.effect_status.clone();
    view! {
        <div class="stack tight">
            <div class="run-op-head">
                <Chip tone=tone>{word}</Chip>
                <strong class="mono">{action}</strong>
                <span class="meta mono break">{target}</span>
                {effect_status.map(|status| view! {
                    <span class="meta">"effect_status " <span class="mono">{status}</span></span>
                })}
                <span class="grow"></span>
                <span class="meta">"phase " <span class="mono">{if phase.is_empty() { "未观察".to_string() } else { phase.clone() }}</span></span>
            </div>
            {phase_chain_view(op)}
            <div class="run-subhead"><span class="meta">"步骤"</span><span class="meta">"未知步骤高亮；不可逆点带标记"</span></div>
            {steps_compact_view(op)}
            <div class="run-subhead"><span class="meta">"效果向量"</span><span class="meta">"persisted / applied / actual 三列独立"</span></div>
            {effects_view(op)}
            <div class="run-subhead"><span class="meta">"revisions"</span><span class="meta">"旧 / 期望 / 持久化 / 已应用 / 观察"</span></div>
            {revisions_view(op)}
            <div class="run-subhead"><span class="meta">"身份"</span><span class="meta">"可关联、不可代用"</span></div>
            {identity_view(op)}
            {cli_view(op)}
        </div>
    }
}

fn not_found_view(
    view: &'static view_meta::ViewMeta,
    app: App,
    id: String,
    via_key: Option<String>,
    history: Result<OperationsReply, ApiFailure>,
    requery_initial: String,
) -> impl IntoView {
    let back = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/runtime/operations");
    };
    let rows = history
        .map(|reply| reply.operations.clone())
        .unwrap_or_default();
    let history_view = history_rows_view(app, rows, None, Some(6));
    view! {
        <ViewPage view=view state="empty" evidence="observed".to_string()>
            <div class="stack run-view">
                <div class="run-back-row">
                    <a class="run-back" href="/runtime/operations" on:click=back>"← operation 账本"</a>
                </div>
                <div class="run-notfound" data-not-found="operation">
                    <StatusGlyph l1="尚未核查" weak=Some(true)/>
                    <h2>"未找到该 operation 记录"</h2>
                    <div class="callout" data-tone="warn" data-gap-note>
                        <div class="stack tight">
                            {via_key.clone().map(|key| view! { <span class="meta">"idempotency_key " <span class="mono break">{key.clone()}</span></span> })}
                            {(!id.is_empty()).then(|| view! { <span class="meta">"operation id " <span class="mono break">{id.to_string()}</span></span> })}
                            <span class="meta">"后端返回 404 operation_not_found：这不证明变更从未执行；记录可能已过保留期，或从未建立。"</span>
                        </div>
                    </div>
                    <RequeryForm initial=requery_initial/>
                    <div class="run-history-inline">
                        <span class="meta">"保留期内的其他 operation"</span>
                        {history_view}
                    </div>
                </div>
            </div>
        </ViewPage>
    }
}

pub fn operations_view(param: Option<String>, _route: Route) -> impl IntoView {
    let view = view_meta::view("V-30").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<OpsData, ApiFailure>>);
    let reload = RwSignal::new(0u32);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let current = app.route.get();
        let operation_id = current
            .operation_id()
            .map(str::to_string)
            .or_else(|| param.clone());
        let key = current.query_value("idempotency_key");
        data.set(None);
        spawn_local(async move {
            if let Some(operation_id) = operation_id {
                let detail_path = format!("/api/v1/operations/{}", encode(&operation_id));
                let (op, history) = futures::join!(
                    api::get::<Operation>(&detail_path),
                    api::get::<OperationsReply>("/api/v1/operations?limit=50"),
                );
                data.set(Some(Ok(OpsData::Detail {
                    op,
                    history,
                    via_key: None,
                    requested_id: operation_id,
                })));
                return;
            }
            if let Some(key) = key {
                let key_path = format!("/api/v1/operations?idempotency_key={}", encode(&key));
                let (op, history) = futures::join!(
                    api::get::<Operation>(&key_path),
                    api::get::<OperationsReply>("/api/v1/operations?limit=50"),
                );
                data.set(Some(Ok(OpsData::Detail {
                    op,
                    history,
                    via_key: Some(key),
                    requested_id: String::new(),
                })));
                return;
            }
            match api::get::<OperationsReply>("/api/v1/operations?limit=50").await {
                Err(failure) => data.set(Some(Err(failure))),
                Ok(list) => {
                    let newest = list
                        .operations
                        .iter()
                        .find_map(|row| row.id().map(str::to_string));
                    let latest = match newest {
                        Some(id) => Some(
                            api::get::<Operation>(&format!("/api/v1/operations/{}", encode(&id)))
                                .await,
                        ),
                        None => None,
                    };
                    data.set(Some(Ok(OpsData::List { list, latest })));
                }
            }
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取 operation 账本" rows=4/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(OpsData::List { list, latest })) => {
            let state = if list.operations.is_empty() {
                "empty"
            } else {
                "ready"
            };
            view! {
                <ViewPage view=view state=state evidence="observed".to_string()>
                    {operations_list_ready(app, list, latest, reload)}
                </ViewPage>
            }
            .into_view()
        }
        Some(Ok(OpsData::Detail {
            op,
            history,
            via_key,
            requested_id,
        })) => match op {
            Err(failure) if failure.kind.as_deref() == Some("operation_not_found") => {
                let initial = via_key
                    .clone()
                    .or_else(|| op_initial_key(&failure))
                    .unwrap_or_default();
                not_found_view(
                    view,
                    app,
                    requested_id.clone(),
                    via_key.clone(),
                    history,
                    initial,
                )
                .into_view()
            }
            Err(failure) => view! {
                <ViewPage view=view state="error" evidence="observed".to_string()>
                    <ErrorState failure=failure retry=Some(retry)/>
                </ViewPage>
            }
            .into_view(),
            Ok(op) => {
                let captured = op.captured_at.clone();
                let stale = stale_from(&captured);
                let body = operation_detail_ready(app, op, history, via_key, reload);
                if captured.is_empty() {
                    view! {
                        <ViewPage view=view state="ready" evidence="observed".to_string()>
                            {body}
                        </ViewPage>
                    }
                    .into_view()
                } else {
                    view! {
                        <ViewPage view=view state="ready" evidence="observed".to_string()
                            freshness=(captured, stale)>
                            {body}
                        </ViewPage>
                    }
                    .into_view()
                }
            }
        },
    }
}

fn op_initial_key(_failure: &ApiFailure) -> Option<String> {
    None
}

fn operations_list_ready(
    app: App,
    list: OperationsReply,
    latest: Option<Result<Operation, ApiFailure>>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let latest: Option<Result<Operation, ApiFailure>> = latest;
    let rows = list.operations.clone();
    let total = list.total.unwrap_or(rows.len() as u64);
    let limit = list.limit.unwrap_or(0);
    let bars = phase_bars(&rows);
    let has_rows = !rows.is_empty();
    let latest_op_owned: Option<Operation> = latest
        .as_ref()
        .and_then(|result| result.as_ref().ok().cloned());
    let latest_op = latest_op_owned.clone();
    let latest_error = latest
        .as_ref()
        .and_then(|result| result.as_ref().err())
        .map(|failure| failure.summary());
    let refresh = Callback::new(move |_| reload.update(|value| *value += 1));
    let empty = rows.is_empty();
    let top_rows: Vec<OperationRow> = rows.iter().take(8).cloned().collect();
    let history_view = history_rows_view(app, top_rows.clone(), None, None);
    let ledger_view = match latest_op.as_ref() {
        Some(op) => operation_ledger_block(op).into_view(),
        None => view! {
            <EmptyState title="尚未发生变更"
                detail=Some("保留期内没有 operation 记录；没有记录不等于没有写过，列表窗口为有界投影。".into())/>
        }
        .into_view(),
    };
    let recovery_body = match latest_op.as_ref() {
        Some(op) => recovery_view(app, op).into_view(),
        None => view! { <span class="empty-inline">"没有 operation 可判断恢复状态。"</span> }
            .into_view(),
    };
    let retention_body = match latest_op.as_ref() {
        Some(op) => retention_view(op).into_view(),
        None => view! {
            <div class="run-kv-grid">
                <div class="run-kv"><span class="meta">"列表窗口"</span><span class="mono">"limit " {limit} " · total " {total}</span></div>
                <div class="run-kv"><span class="meta">"记录保留期"</span><span class="unobserved">"未观察（需打开详情）"</span></div>
            </div>
        }
        .into_view(),
    };
    view! {
        <div class="stack run-view">
            {latest_error.clone().map(|reason| view! {
                <div class="callout" data-tone="warn" data-gap-note>
                    <span class="meta">"最新 operation 详情未读取：" <span class="mono break">{reason}</span></span>
                </div>
            })}
            <div class="run-first run-op-list-first">
                <section data-block="ledger" data-q="ledger" class="run-op-ledger">
                    <h2>"最新一次变更" <span class="meta">"列表 " {rows.len()} " 条 · 保留期内 " {total} " 条"</span>
                        <span class="grow"></span>
                        <Button kind=ButtonKind::Secondary on_click=Some(refresh)>{crate::icons::icon("refresh", 14)}"刷新"</Button>
                    </h2>
                    {ledger_view}
                </section>
                <section data-block="recovery" data-q="recovery" class="run-op-recovery">
                    <h2>"恢复状态" <EvidenceBadge evidence="observed"/></h2>
                    {recovery_body}
                </section>
                <section data-block="history" data-q="history" class="run-op-history">
                    <h2>"保留期内操作" <span class="meta">"total " {total} " · limit " {limit}</span></h2>
                    {if has_rows {
                        view! {
                            <BarChart title="各阶段 operation 数" bars=bars unit=Some("条".into()) height=84
                                evidence=Some("observed".into())
                                aria_label=Some("保留期内 operation 按阶段的数量分布".into())
                                empty_label=Some("未观察".into())/>
                        }.into_view()
                    } else {
                        ().into_view()
                    }}
                    {history_view}
                </section>
                <section data-block="retention" data-q="retention" class="run-op-retention">
                    <h2>"保留与查询" <EvidenceBadge evidence="observed"/></h2>
                    {retention_body}
                </section>
            </div>
            {latest_op_owned.map(|op| {
                let op_id = op.id().unwrap_or("未观察").to_string();
                view! {
                    <section data-block="recovery-detail" class="run-op-recovery-detail">
                        <h2>"恢复详情" <span class="meta mono">{op_id}</span> <span class="grow"></span>
                            <EvidenceBadge evidence="observed"/></h2>
                        {recovery_detail_view(&op)}
                    </section>
                }
            })}
            <section data-block="requery" class="run-op-requery">
                <h2>"按幂等 key 重查"</h2>
                <RequeryForm initial=String::new()/>
            </section>
            <section data-block="all-operations" class="run-op-all">
                <h2>"全部 operation" <span class="meta">{rows.len()} " 条 · 最新在前"</span></h2>
                {if empty {
                    view! { <EmptyState title="保留期内没有 operation" detail=Some("列表是有界投影：没有记录不等于没有发生过写入。".into())/> }.into_view()
                } else {
                    view! {
                        <div class="table-scroll scroll-x">
                            <table class="data-table compact" data-table aria-label="操作列表">
                                <caption class="sr-only">"operation 账本列表（最新在前）"</caption>
                                <thead><tr>
                                    <th scope="col">"阶段"</th>
                                    <th scope="col">"operation id"</th>
                                    <th scope="col">"动作"</th>
                                    <th scope="col">"目标"</th>
                                    <th scope="col">"幂等 key"</th>
                                    <th scope="col">"创建"</th>
                                    <th scope="col">"更新"</th>
                                    <th scope="col">"错误"</th>
                                </tr></thead>
                                <tbody>
                                    {rows.iter().map(|row| {
                                        let id = row.id().unwrap_or("未观察").to_string();
                                        let href = format!("/runtime/operations/{id}");
                                        let (word, tone) = phase_word(row.phase.as_deref().unwrap_or(""));
                                        view! {
                                            <tr data-row-key=id.clone()>
                                                <td><Chip tone=tone>{word}</Chip></td>
                                                <th scope="row" class="mono">
                                                    <a href=href.clone()
                                                       on:click=move |event| { crate::state::on_link(app, &event, &href) }>{id.clone()}</a>
                                                </th>
                                                <td class="mono">{row.action.clone().unwrap_or_else(|| "未观察".into())}</td>
                                                <td class="mono">{row.target.clone().unwrap_or_else(|| "未观察".into())}</td>
                                                <td class="mono break">{row.idempotency_key.clone().unwrap_or_else(|| "未观察".into())}</td>
                                                <td class="mono">{row.created_at.clone().unwrap_or_else(|| "未观察".into())}</td>
                                                <td class="mono">{row.updated_at.clone().unwrap_or_else(|| "未观察".into())}</td>
                                                <td class="meta break">{row.error.clone().unwrap_or_default()}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }.into_view()
                }}
            </section>
            <div class="run-provenance viz-caption" data-evidence-note>
                <span>"operation 账本是只读记录；恢复动作是新的 operation，不重试本次 apply。"</span>
                <span>"unknown ≠ failure；404 ≠ 从未执行。"</span>
            </div>
        </div>
    }
}

fn operation_detail_ready(
    app: App,
    op: Operation,
    history: Result<OperationsReply, ApiFailure>,
    via_key: Option<String>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let op_id = op.id().unwrap_or("未观察").to_string();
    let rows = history
        .as_ref()
        .map(|reply| reply.operations.clone())
        .unwrap_or_default();
    let total = history
        .as_ref()
        .map(|reply| reply.total.unwrap_or(reply.operations.len() as u64))
        .unwrap_or(0);
    let limit = history
        .as_ref()
        .ok()
        .and_then(|reply| reply.limit)
        .unwrap_or(0);
    let bars = phase_bars(&rows);
    let has_rows = !rows.is_empty();
    let history_view = history_rows_view(app, rows.clone(), Some(op_id.clone()), Some(8));
    let refresh = Callback::new(move |_| reload.update(|value| *value += 1));
    let back = move |event: web_sys::MouseEvent| {
        crate::state::on_link(app, &event, "/runtime/operations");
    };
    let initial_key = via_key
        .clone()
        .or_else(|| op.idempotency_key.clone())
        .unwrap_or_default();
    let target_link = op
        .target
        .as_ref()
        .map(|target| target.id.clone())
        .filter(|id| !id.is_empty())
        .map(|id| format!("/network/interfaces?if={}", encode(&id)));
    view! {
        <div class="stack run-view">
            <div class="run-back-row">
                <a class="run-back" href="/runtime/operations" on:click=back>"← operation 账本"</a>
                <span class="meta mono break">{op_id.clone()}</span>
                <span class="grow"></span>
                {via_key.clone().map(|key| view! {
                    <span class="meta">"按 idempotency_key 重查 " <span class="mono break">{key}</span></span>
                })}
                <Button kind=ButtonKind::Secondary on_click=Some(refresh)>{crate::icons::icon("refresh", 14)}"刷新"</Button>
            </div>
            <div class="run-first run-op-detail-first">
                <section data-block="ledger" data-q="ledger" class="run-op-ledger">
                    <h2>"这次变更" <span class="meta mono">{op_id.clone()}</span> <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/></h2>
                    {operation_ledger_block(&op)}
                </section>
                <section data-block="recovery" data-q="recovery" class="run-op-recovery">
                    <h2>"恢复" <EvidenceBadge evidence="observed"/></h2>
                    {recovery_view(app, &op)}
                </section>
                <section data-block="history" data-q="history" class="run-op-history">
                    <h2>"保留期内操作" <span class="meta">"total " {total} " · limit " {limit}</span></h2>
                    {match &history {
                        Err(failure) => view! {
                            <div class="callout" data-tone="warn" data-gap-note>
                                <span class="meta">"列表未读取：" <span class="mono break">{failure.summary()}</span></span>
                            </div>
                        }.into_view(),
                        Ok(_) => {
                            if has_rows {
                                view! {
                                    <BarChart title="各阶段 operation 数" bars=bars unit=Some("条".into()) height=84
                                        evidence=Some("observed".into())
                                        aria_label=Some("保留期内 operation 按阶段的数量分布".into())
                                        empty_label=Some("未观察".into())/>
                                }.into_view()
                            } else {
                                ().into_view()
                            }
                        }
                    }}
                    {history_view}
                    {target_link.clone().map(|href| {
                        let href_for_click = href.clone();
                        view! {
                            <a class="run-link" href=href.clone()
                               on:click=move |event| { crate::state::on_link(app, &event, &href_for_click) }>
                                "打开目标接口的 plan/apply 流程"
                            </a>
                        }
                    })}
                </section>
                <section data-block="retention" data-q="retention" class="run-op-retention">
                    <h2>"保留与查询" <EvidenceBadge evidence="observed"/></h2>
                    {retention_view(&op)}
                </section>
            </div>
            <section data-block="recovery-detail" class="run-op-recovery-detail">
                <h2>"恢复详情" <span class="meta mono">{op_id.clone()}</span> <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/></h2>
                {recovery_detail_view(&op)}
            </section>
            <section data-block="requery" class="run-op-requery">
                <h2>"按幂等 key 重查"</h2>
                <RequeryForm initial=initial_key.clone()/>
            </section>
            <div class="run-provenance viz-caption" data-evidence-note>
                <span>"operation 账本是只读记录；恢复动作是新的 operation，不重试本次 apply。"</span>
                <span>"unknown ≠ failure；404 ≠ 从未执行。"</span>
            </div>
        </div>
    }
}

// --- V-31 配置层与覆盖 --------------------------------------------------------

const LAYER_FACES: [(&str, &str, &str); 4] = [
    ("desired", "期望", "desired"),
    ("effective", "生效", "effective"),
    ("applied", "已应用", "applied"),
    ("actual", "实际", "actual"),
];

const GLOBAL_STACK: [(&str, &str); 4] = [
    ("defaults", "内置默认"),
    ("bundle", "bundle 配置"),
    ("local_base", "本地基础"),
    ("user_overlay", "用户 overlay"),
];

fn address_canonical(address: &AddressView) -> String {
    format!("{}/{}", address.address, address.prefixlen)
}

fn address_key(address: &AddressView) -> String {
    format!(
        "{}|{}|{}|{}",
        address.family,
        address.address,
        address.prefixlen,
        address.scope.clone().unwrap_or_default()
    )
}

fn admin_word(state: Option<&InterfaceStateView>) -> String {
    match state.and_then(|view| view.admin_state.clone()) {
        Some(value) if !value.is_empty() => value,
        _ => "未观察".into(),
    }
}

fn origin_label(origin: Option<&str>) -> &'static str {
    match origin {
        Some("显式") => "显式",
        Some("observed") => "observed",
        Some(_) => "未观察",
        None => "未观察",
    }
}

fn owner_label(owner: Option<&str>) -> String {
    match owner {
        Some(value) if !value.is_empty() => value.to_string(),
        _ => "未观察".into(),
    }
}

/// Compare two address lists by canonical identity; returns the addresses only
/// in the left list and only in the right list.
fn address_diff(
    left: &[AddressView],
    right: &[AddressView],
) -> (Vec<AddressView>, Vec<AddressView>) {
    let left_keys: Vec<String> = left.iter().map(address_key).collect();
    let right_keys: Vec<String> = right.iter().map(address_key).collect();
    let only_left = left
        .iter()
        .filter(|address| !right_keys.contains(&address_key(address)))
        .cloned()
        .collect();
    let only_right = right
        .iter()
        .filter(|address| !left_keys.contains(&address_key(address)))
        .cloned()
        .collect();
    (only_left, only_right)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Same,
    Different,
    Unobserved,
}

impl Verdict {
    fn word(self) -> &'static str {
        match self {
            Verdict::Same => "运行中",
            Verdict::Different => "降级",
            Verdict::Unobserved => "尚未核查",
        }
    }

    fn text(self) -> &'static str {
        match self {
            Verdict::Same => "一致",
            Verdict::Different => "不一致",
            Verdict::Unobserved => "未观察",
        }
    }

    fn tone(self) -> Tone {
        match self {
            Verdict::Same => Tone::Success,
            Verdict::Different => Tone::Warn,
            Verdict::Unobserved => Tone::Neutral,
        }
    }
}

fn compare_states(
    left: Option<&InterfaceStateView>,
    right: Option<&InterfaceStateView>,
) -> Verdict {
    match (left, right) {
        (Some(left), Some(right)) => {
            let left_admin = left.admin_state.clone().unwrap_or_default();
            let right_admin = right.admin_state.clone().unwrap_or_default();
            let left_addresses = left.addresses.clone().unwrap_or_default();
            let right_addresses = right.addresses.clone().unwrap_or_default();
            let (only_left, only_right) = address_diff(&left_addresses, &right_addresses);
            if left_admin == right_admin && only_left.is_empty() && only_right.is_empty() {
                Verdict::Same
            } else {
                Verdict::Different
            }
        }
        _ => Verdict::Unobserved,
    }
}

#[derive(Clone)]
struct ConfigLayersData {
    interfaces: Interfaces,
    selected: Option<String>,
    config: Option<Result<ConfigView, ApiFailure>>,
}

pub fn config_layers_view(route: Route) -> impl IntoView {
    let view = view_meta::view("V-31").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<ConfigLayersData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let requested_if = route.query_value("if");

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let current = app.route.get();
        let requested = current.query_value("if").or_else(|| requested_if.clone());
        data.set(None);
        spawn_local(async move {
            let inventory = match api::get::<Interfaces>("/api/v1/network/interfaces").await {
                Ok(inventory) => inventory,
                Err(failure) => {
                    data.set(Some(Err(failure)));
                    return;
                }
            };
            let selected = requested
                .filter(|id| inventory.interfaces.iter().any(|iface| &iface.id == id))
                .or_else(|| inventory.interfaces.first().map(|iface| iface.id.clone()));
            let config = match &selected {
                Some(id) => Some(
                    api::get::<ConfigView>(&format!(
                        "/api/v1/network/interfaces/{}/config",
                        encode(id)
                    ))
                    .await,
                ),
                None => None,
            };
            data.set(Some(Ok(ConfigLayersData {
                interfaces: inventory,
                selected,
                config,
            })));
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    let note = view.gap_note.to_string();

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string() note=note.clone()>
                <Loading label="正在读取接口清单与配置层" rows=4/>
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
            let captured = data
                .config
                .as_ref()
                .and_then(|result| result.as_ref().ok())
                .map(|config| config.captured_at.clone())
                .unwrap_or_default();
            let stale = stale_from(&captured);
            let state = match &data.config {
                Some(Err(_)) => "error",
                Some(Ok(config)) => {
                    if config.desired.is_none()
                        && config.effective.is_none()
                        && config.applied.is_none()
                        && config.actual.is_none()
                    {
                        "empty"
                    } else {
                        "ready"
                    }
                }
                None => "empty",
            };
            let body = config_layers_ready(app, data, reload);
            if captured.is_empty() {
                view! {
                    <ViewPage view=view state=state evidence="observed".to_string() note=note.clone()>
                        {body}
                    </ViewPage>
                }
                .into_view()
            } else {
                view! {
                    <ViewPage view=view state=state evidence="observed".to_string()
                        freshness=(captured, stale) note=note.clone()>
                        {body}
                    </ViewPage>
                }
                .into_view()
            }
        }
    }
}

fn config_layers_ready(app: App, data: ConfigLayersData, reload: RwSignal<u32>) -> impl IntoView {
    let ConfigLayersData {
        interfaces,
        selected,
        config,
    } = data;
    let iface_list = interfaces.interfaces.clone();
    let inventory_captured = interfaces.captured_at.clone();
    let on_pick = move |event: web_sys::Event| {
        let id = event_target_value(&event);
        if !id.is_empty() {
            app.navigate(&format!("/runtime/config?if={}", encode(&id)));
        }
    };
    let picker = view! {
        <div class="run-cfg-picker">
            <label for="run-cfg-if" class="meta">"接口"</label>
            <select id="run-cfg-if" on:change=on_pick>
                {iface_list.iter().map(|iface| {
                    let selected_attr = selected.as_deref() == Some(iface.id.as_str());
                    view! {
                        <option value=iface.id.clone() selected=selected_attr>
                            {iface.name.clone()} " · " {iface.kind.clone()}
                        </option>
                    }
                }).collect_view()}
            </select>
            <span class="meta">"清单 " {iface_list.len()} " 个接口"</span>
            <span class="grow"></span>
            <a class="button secondary" href="/network/interfaces"
               on:click=move |event| { crate::state::on_link(app, &event, "/network/interfaces") }>
                {crate::icons::icon("network", 14)}"V-07 接口写入口"</a>
        </div>
    };
    let picker_for_body = picker.clone();
    let no_interfaces = iface_list.is_empty();
    let body = match config {
        None => view! {
            <div class="stack run-view">
                {picker_for_body}
                <EmptyState title="没有可选的接口"
                    detail=Some("接口清单为空；没有接口就没有可读的配置层。".into())/>
            </div>
        }
        .into_view(),
        Some(Err(failure)) => {
            let retry = Callback::new(move |_| reload.update(|value| *value += 1));
            view! {
                <div class="stack run-view">
                    {picker_for_body}
                    <ErrorState failure=failure retry=Some(retry)/>
                </div>
            }
            .into_view()
        }
        Some(Ok(config)) => {
            let readonly_reason = format!(
                "本页只读：写入口在 V-07 接口视图（/network/interfaces?if={}）。",
                if config.interface_id.is_empty() {
                    "…".to_string()
                } else {
                    encode(&config.interface_id)
                }
            );
            let v07_href = if config.interface_id.is_empty() {
                "/network/interfaces".to_string()
            } else {
                format!("/network/interfaces?if={}", encode(&config.interface_id))
            };
            let v07_click = {
                let href = v07_href.clone();
                move |event: web_sys::MouseEvent| {
                    crate::state::on_link(app, &event, &href);
                }
            };
            let desired = config.desired.clone();
            let effective = config.effective.clone();
            let applied = config.applied.clone();
            let actual = config.actual.clone();
            let applied_reason = config
                .applied_unavailable_reason
                .clone()
                .filter(|reason| !reason.is_empty());
            let revision_scope = config
                .revision_scope
                .clone()
                .unwrap_or_else(|| "未观察".into());
            let config_revision = config
                .config_revision
                .clone()
                .unwrap_or_else(|| "未观察".into());

            // Layer matrix: 4 faces × (admin_state + addresses).
            let face_cells: Vec<(
                &'static str,
                &'static str,
                Option<InterfaceStateView>,
                Option<String>,
            )> = vec![
                ("desired", "期望", desired.clone(), None),
                ("effective", "生效", effective.clone(), None),
                ("applied", "已应用", applied.clone(), applied_reason.clone()),
                ("actual", "实际", actual.clone(), None),
            ];

            // Winner: effective values with origin/owner, plus revision scope.
            let effective_addresses: Vec<AddressView> = effective
                .as_ref()
                .and_then(|view| view.addresses.clone())
                .unwrap_or_default();
            let winner_rows: Vec<Vec<String>> = effective_addresses
                .iter()
                .map(|address| {
                    vec![
                        address.family.clone(),
                        address_canonical(address),
                        origin_label(address.origin.as_deref()).to_string(),
                        owner_label(address.owner.as_deref()),
                    ]
                })
                .collect();
            let winner_admin = admin_word(effective.as_ref());

            // Drift verdicts.
            let desired_vs_actual = compare_states(desired.as_ref(), actual.as_ref());
            let applied_vs_actual = compare_states(applied.as_ref(), actual.as_ref());
            let desired_vs_effective = compare_states(desired.as_ref(), effective.as_ref());
            let missing_applied = applied.is_none();
            let drift_verdict = if missing_applied {
                Verdict::Unobserved
            } else if desired_vs_actual == Verdict::Different
                || applied_vs_actual == Verdict::Different
            {
                Verdict::Different
            } else if desired_vs_actual == Verdict::Same && applied_vs_actual == Verdict::Same {
                Verdict::Same
            } else {
                Verdict::Unobserved
            };
            let desired_addresses = desired
                .as_ref()
                .and_then(|view| view.addresses.clone())
                .unwrap_or_default();
            let actual_addresses = actual
                .as_ref()
                .and_then(|view| view.addresses.clone())
                .unwrap_or_default();
            let (only_desired, only_actual) = address_diff(&desired_addresses, &actual_addresses);
            let desired_admin = admin_word(desired.as_ref());
            let actual_admin = admin_word(actual.as_ref());
            let applied_admin = admin_word(applied.as_ref());
            let applied_addresses = applied
                .as_ref()
                .and_then(|view| view.addresses.clone())
                .unwrap_or_default();
            let (only_applied, only_actual_applied) =
                address_diff(&applied_addresses, &actual_addresses);

            let binding = config.management_binding.clone();
            let writable = config.writable.clone();
            let last_operation = config.last_operation.clone();
            let active_operation = config.active_operation.clone();
            let stale_note = if stale_from(&config.captured_at) {
                Some("已过期")
            } else {
                None
            };
            view! {
                <div class="stack run-view">
                    {picker_for_body}
                    <div class="run-cfg-strip">
                        <Chip tone=Tone::Info>"只读"</Chip>
                        <span class="meta mono break" data-readonly-reason=readonly_reason.clone()>{readonly_reason.clone()}</span>
                        <span class="grow"></span>
                        {stale_note.map(|word| view! { <Chip tone=Tone::Warn>{word}</Chip> })}
                    </div>
                    <div class="run-first run-cfg-first">
                        <section data-block="layer" data-q="layer" class="run-cfg-layer">
                            <h2>"四层视图" <span class="meta mono">{config.name.clone()} " · " {config.interface_id.clone()}</span>
                                <span class="grow"></span><EvidenceBadge evidence="observed"/></h2>
                            <div class="run-face-matrix" role="table" aria-label="desired / effective / applied / actual 四视图">
                                <div class="run-face-row run-face-head" role="row">
                                    <span role="columnheader">"层"</span>
                                    <span role="columnheader">"admin_state"</span>
                                    <span role="columnheader">"地址"</span>
                                    <span role="columnheader">"不可用原因"</span>
                                </div>
                                {face_cells.iter().map(|(key, label, state, reason)| {
                                    let admin = admin_word(state.as_ref());
                                    let addresses = state
                                        .as_ref()
                                        .and_then(|view| view.addresses.clone())
                                        .unwrap_or_default();
                                    let missing = state.is_none();
                                    view! {
                                        <div class="run-face-row" role="row" data-face=*key
                                             data-missing=missing.then_some("true")>
                                            <span role="rowheader" class="run-face-name">
                                                <span class="mono">{*key}</span>
                                                <span class="meta">{*label}</span>
                                            </span>
                                            <span role="cell" class="run-face-admin">
                                                <span class="mono">{admin}</span>
                                            </span>
                                            <span role="cell" class="run-face-addresses">
                                                {if missing {
                                                    view! { <span class="unobserved">"未观察"</span> }.into_view()
                                                } else if addresses.is_empty() {
                                                    view! { <span class="meta">"—"</span> }.into_view()
                                                } else {
                                                    view! {
                                                        <span class="run-addr-list">
                                                            {addresses.clone().into_iter().map(|address| view! {
                                                                <span class="run-addr" data-origin=origin_label(address.origin.as_deref())>
                                                                    <span class="mono">{address_canonical(&address)}</span>
                                                                    <Chip tone=if address.origin.as_deref() == Some("显式") { Tone::Info } else { Tone::Neutral }>
                                                                        {origin_label(address.origin.as_deref())}
                                                                    </Chip>
                                                                    <span class="meta">"owner " <span class="mono">{owner_label(address.owner.as_deref())}</span></span>
                                                                </span>
                                                            }).collect_view()}
                                                        </span>
                                                    }.into_view()
                                                }}
                                            </span>
                                            <span role="cell" class="run-face-reason">
                                                {match reason {
                                                    Some(reason) => view! { <span class="mono run-clamp-2" title=reason.clone()>{reason.clone()}</span> }.into_view(),
                                                    None => view! { <span class="meta">"—"</span> }.into_view(),
                                                }}
                                            </span>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                            <span class="viz-caption" data-evidence-note>
                                "effective 来自后端 effective 字段；applied 缺失时按 applied_unavailable_reason 具名。"
                            </span>
                        </section>

                        <section data-block="winner" data-q="winner" class="run-cfg-winner">
                            <h2>"胜出层与 revision" <EvidenceBadge evidence="observed"/></h2>
                            <div class="run-kv-grid run-cfg-rev">
                                <div class="run-kv">
                                    <span class="meta">"config_revision"</span>
                                    <span class="mono">{config_revision.clone()}</span>
                                </div>
                                <div class="run-kv">
                                    <span class="meta">"revision_scope"</span>
                                    <span class="mono">{revision_scope.clone()}</span>
                                </div>
                                <div class="run-kv">
                                    <span class="meta">"effective admin_state"</span>
                                    <span class="mono">{winner_admin.clone()}</span>
                                </div>
                            </div>
                            <div class="run-winner-list">
                                <div class="run-winner-head">
                                    <span class="meta">"生效地址"</span>
                                    <span class="meta">"origin"</span>
                                    <span class="meta">"owner"</span>
                                </div>
                                {if winner_rows.is_empty() {
                                    view! { <span class="empty-inline">"effective 未给出地址"</span> }.into_view()
                                } else {
                                    view! {
                                        <div class="run-winner-rows">
                                            {winner_rows.clone().into_iter().map(|row| {
                                                let origin = row.get(2).cloned().unwrap_or_default();
                                                let tone = if origin == "显式" { Tone::Info } else { Tone::Neutral };
                                                view! {
                                                    <div class="run-winner-row">
                                                        <span class="mono">{row[0].clone()} " " {row[1].clone()}</span>
                                                        <Chip tone=tone>{origin}</Chip>
                                                        <span class="meta mono">{row[3].clone()}</span>
                                                    </div>
                                                }
                                            }).collect_view()}
                                        </div>
                                    }.into_view()
                                }}
                            </div>
                            <div class="run-kv-grid run-cfg-extra">
                                <div class="run-kv">
                                    <span class="meta">"management_binding"</span>
                                    <span class="mono">{match &binding { Some(binding) => match binding.carries_management { Some(true) => "承载管理".to_string(), Some(false) => "不承载管理".to_string(), None => "未观察".to_string() }, None => "未观察".to_string() }}</span>
                                </div>
                                <div class="run-kv">
                                    <span class="meta">"binding 证据"</span>
                                    <span class="meta mono break">{binding.as_ref().map(|binding| if binding.evidence.is_empty() { "未观察".to_string() } else { binding.evidence.clone() }).unwrap_or_else(|| "未观察".to_string())}</span>
                                </div>
                                <div class="run-kv">
                                    <span class="meta">"可写面"</span>
                                    <span class="meta mono">{match &writable { Some(writable) => format!("admin {} · ipv4_add {} · ipv4_replace {}", writable.admin_state, writable.ipv4_add, writable.ipv4_replace), None => "未观察".to_string() }}</span>
                                </div>
                                <div class="run-kv">
                                    <span class="meta">"last_operation"</span>
                                    <span class="mono break">{match &last_operation { Some(op) => format!("{} · {}", op.id, op.phase), None => "无".to_string() }}</span>
                                </div>
                                <div class="run-kv">
                                    <span class="meta">"active_operation"</span>
                                    <span class="mono break">{match &active_operation { Some(op) => format!("{} · {}", op.id, op.phase), None => "无".to_string() }}</span>
                                </div>
                            </div>
                        </section>

                        <section data-block="drift" data-q="drift" class="run-cfg-drift">
                            <h2>"漂移判定" <Chip tone=drift_verdict.tone()>{drift_verdict.text()}</Chip>
                                <span class="grow"></span><EvidenceBadge evidence="derived"/></h2>
                            <div class="run-drift-rows">
                                <div class="run-drift-row" data-pair="desired-actual">
                                    <span class="meta">"desired ↔ actual"</span>
                                    <StatusGlyph l1=desired_vs_actual.word().to_string() weak=Some(true)/>
                                    <span class="run-drift-detail">
                                        <span class="meta">"admin " <span class="mono">{desired_admin.clone()}</span> " → " <span class="mono">{actual_admin.clone()}</span></span>
                                        {(!only_desired.is_empty() || !only_actual.is_empty()).then(|| view! {
                                            <span class="meta mono break">
                                                {(!only_desired.is_empty()).then(|| format!("仅 desired: {}", only_desired.iter().map(address_canonical).collect::<Vec<_>>().join(" ")))}
                                                {(!only_actual.is_empty()).then(|| format!("仅 actual: {}", only_actual.iter().map(address_canonical).collect::<Vec<_>>().join(" ")))}
                                            </span>
                                        })}
                                    </span>
                                </div>
                                <div class="run-drift-row" data-pair="desired-effective">
                                    <span class="meta">"desired ↔ effective"</span>
                                    <StatusGlyph l1=desired_vs_effective.word().to_string() weak=Some(true)/>
                                    <span class="run-drift-detail">
                                        <span class="meta">"effective 为后端生效视图"</span>
                                    </span>
                                </div>
                                <div class="run-drift-row" data-pair="applied-actual" data-missing=missing_applied.then_some("true")>
                                    <span class="meta">"applied ↔ actual"</span>
                                    <StatusGlyph l1=applied_vs_actual.word().to_string() weak=Some(true)/>
                                    <span class="run-drift-detail">
                                        {if missing_applied {
                                            view! {
                                                <span class="meta">"applied 缺失：" <span class="mono break">{applied_reason.clone().unwrap_or_else(|| "未观察".into())}</span></span>
                                            }.into_view()
                                        } else {
                                            view! {
                                                <span class="meta">"admin " <span class="mono">{applied_admin.clone()}</span> " → " <span class="mono">{actual_admin.clone()}</span></span>
                                                {(!only_applied.is_empty() || !only_actual_applied.is_empty()).then(|| view! {
                                                    <span class="meta mono break">
                                                        {(!only_applied.is_empty()).then(|| format!("仅 applied: {}", only_applied.iter().map(address_canonical).collect::<Vec<_>>().join(" ")))}
                                                        {(!only_actual_applied.is_empty()).then(|| format!("仅 actual: {}", only_actual_applied.iter().map(address_canonical).collect::<Vec<_>>().join(" ")))}
                                                    </span>
                                                })}
                                            }.into_view()
                                        }}
                                    </span>
                                </div>
                            </div>
                            {missing_applied.then(|| view! {
                                <div class="callout" data-tone="warn" data-gap-note>
                                    <span class="meta">"applied 未观察：" <span class="mono break">{applied_reason.clone().unwrap_or_else(|| "applied_unavailable_reason 未返回".into())}</span></span>
                                </div>
                            })}
                            <span class="viz-caption" data-gap-note>
                                "drift 为确定性推导：只比较已观察的 admin_state 与地址集合，不推断未观察层。"
                            </span>
                        </section>

                        <section data-block="gaps" data-q="gaps" class="run-cfg-gaps">
                            <h2>"不可见的层栈" <span class="grow"></span><EvidenceBadge evidence="illustrative"/></h2>
                            <GapState status="设计未实现"
                                note="全局配置层栈、include 合并与默认值来源无 API；接口级四视图可见，全局层栈未观察。".into()/>
                            <div class="run-stack">
                                {GLOBAL_STACK.iter().enumerate().map(|(index, (key, label))| view! {
                                    <div class="run-stack-row" data-layer=*key data-order=index>
                                        <span class="run-stack-order mono">{index + 1}</span>
                                        <span class="run-stack-name">{*label} <span class="meta mono">{*key}</span></span>
                                        <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                    </div>
                                }).collect_view()}
                            </div>
                            <div class="run-cfg-gap-rows">
                                <div class="run-cfg-gap-row" data-gap="true" data-gap-status="设计未实现">
                                    <StatusGlyph l1="设计未实现" weak=Some(true)/>
                                    <span class="meta">"include 合并"</span>
                                    <span class="meta mono">"未观察"</span>
                                </div>
                                <div class="run-cfg-gap-row" data-gap="true" data-gap-status="设计未实现">
                                    <StatusGlyph l1="设计未实现" weak=Some(true)/>
                                    <span class="meta">"默认值来源"</span>
                                    <span class="meta mono">"未观察"</span>
                                </div>
                                <div class="run-cfg-gap-row" data-gap="true" data-gap-status="尚未核查">
                                    <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                    <span class="meta">"每层 revision / 摘要"</span>
                                    <span class="meta mono">"未观察"</span>
                                </div>
                            </div>
                            <span class="viz-caption" data-gap-note>
                                "可见的只有接口级 desired/effective/applied/actual 与 revision_scope。"
                            </span>
                        </section>
                    </div>
                    <div class="run-cfg-foot">
                        <a class="button secondary" href=v07_href.clone() on:click=v07_click>
                            {crate::icons::icon("network", 14)}"打开 V-07 接口配置与写入口"</a>
                        <span class="meta">"清单观察于 " <span class="mono">{inventory_captured.clone()}</span></span>
                    </div>
                    {no_interfaces.then(|| view! {
                        <span class="meta">"接口清单为空：没有可读的接口级配置。"</span>
                    })}
                    <div class="run-provenance viz-caption" data-evidence-note>
                        <span>"数据来自 /api/v1/network/interfaces 与 /api/v1/network/interfaces/{id}/config。"</span>
                        <span>"origin 取值 显式 / observed；applied 缺失时由 applied_unavailable_reason 具名。"</span>
                    </div>
                </div>
            }
            .into_view()
        }
    };
    view! {
        <div class="stack run-view">
            {picker}
            {body}
        </div>
    }
}
