//! V-12 分流策略 — RPDB rules, route tables, derived FIB lookup and declared gaps.
//!
//! Data: `/api/v1/observability/routes` (rules, tables, optional lookup) and
//! `/api/v1/lan/status` (NAT summary). A lookup is a kernel FIB computation
//! (`derived`), never a packet trace; a lookup that was not requested is
//! shown as 未观察, never as a route.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::fmt;
use crate::models::{LanStatus, RoutesResponse};
use crate::router::Route;
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use leptos::*;

#[derive(Clone, Debug, Default)]
struct FibRow {
    dst: String,
    prefixlen: u64,
    gateway: Option<String>,
    dev: Option<String>,
    metric: Option<u64>,
    protocol: String,
}

impl FibRow {
    fn from_value(value: &serde_json::Value) -> FibRow {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        FibRow {
            dst: text("dst").unwrap_or_else(|| "未观察".into()),
            prefixlen: value
                .get("prefixlen")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            gateway: text("gateway"),
            dev: text("dev"),
            metric: value.get("metric").and_then(serde_json::Value::as_u64),
            protocol: text("protocol").unwrap_or_default(),
        }
    }

    fn cidr(&self) -> String {
        if self.dst == "default" {
            "default".into()
        } else {
            format!("{}/{}", self.dst, self.prefixlen)
        }
    }
}

#[derive(Clone, Debug, Default)]
struct FibTable {
    family: String,
    table: String,
    table_id: Option<i64>,
    routes: Vec<FibRow>,
}

#[derive(Clone, Debug)]
struct LookupView {
    evidence: String,
    unobserved: bool,
    reason: Option<String>,
    destination: Option<String>,
    source: Option<String>,
    family: Option<String>,
    table: Option<String>,
    route_type: Option<String>,
    scope: Option<String>,
    protocol: Option<String>,
    gateway: Option<String>,
    dev: Option<String>,
    prefsrc: Option<String>,
    matched_prefixlen: Option<u64>,
    note: Option<String>,
}

impl LookupView {
    fn from_value(value: &serde_json::Value) -> LookupView {
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let unobserved = value
            .get("unobserved")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
            || value.get("evidence").and_then(serde_json::Value::as_str) == Some("unobserved");
        LookupView {
            evidence: text("evidence").unwrap_or_else(|| "unobserved".into()),
            unobserved,
            reason: text("reason"),
            destination: text("destination"),
            source: text("source"),
            family: text("family"),
            table: text("table").or_else(|| text("table_name")),
            route_type: text("route_type"),
            scope: text("scope"),
            protocol: text("protocol"),
            gateway: text("gateway"),
            dev: text("dev"),
            prefsrc: text("prefsrc"),
            matched_prefixlen: value
                .get("matched_prefixlen")
                .and_then(serde_json::Value::as_u64),
            note: text("note"),
        }
    }

    fn not_requested() -> LookupView {
        LookupView {
            evidence: "unobserved".into(),
            unobserved: true,
            reason: Some("destination_not_requested".into()),
            destination: None,
            source: None,
            family: None,
            table: None,
            route_type: None,
            scope: None,
            protocol: None,
            gateway: None,
            dev: None,
            prefsrc: None,
            matched_prefixlen: None,
            note: None,
        }
    }
}

#[derive(Clone, Debug)]
struct RoutingData {
    routes: RoutesResponse,
    lan: Result<LanStatus, ApiFailure>,
    lookup: LookupView,
    tables: Vec<FibTable>,
}

#[derive(Clone, Debug, PartialEq)]
enum Query {
    Idle,
    Running,
    Failed(ApiFailure),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldId {
    Destination,
    Source,
}

#[derive(Clone, Copy)]
struct PoliciesCtx {
    destination: RwSignal<String>,
    source: RwSignal<String>,
    form_error: RwSignal<Option<(FieldId, String)>>,
    query: RwSignal<Query>,
    data: RwSignal<Option<Result<RoutingData, ApiFailure>>>,
}

fn encode(value: &str) -> String {
    js_sys::encode_uri_component(value)
        .as_string()
        .unwrap_or_default()
}

/// Record the lookup in the address bar without re-routing: the view keeps its
/// state and a reload re-runs the same lookup from the query string.
fn replace_url(path: &str) {
    if let Some(window) = web_sys::window()
        && let Ok(history) = window.history()
    {
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(path));
    }
}

fn routes_path(destination: &str, source: &str) -> String {
    let destination = destination.trim();
    let source = source.trim();
    if destination.is_empty() {
        "/api/v1/observability/routes".into()
    } else if source.is_empty() {
        format!(
            "/api/v1/observability/routes?destination={}",
            encode(destination)
        )
    } else {
        format!(
            "/api/v1/observability/routes?destination={}&source={}",
            encode(destination),
            encode(source)
        )
    }
}

fn build_tables(response: &RoutesResponse) -> Vec<FibTable> {
    let mut tables: Vec<FibTable> = response
        .tables
        .iter()
        .map(|table| FibTable {
            family: table.family.clone().unwrap_or_default(),
            table: table.display_name(),
            table_id: table.numeric_id(),
            routes: table.routes.iter().map(FibRow::from_value).collect(),
        })
        .collect();
    tables.sort_by(|left, right| {
        (left.family.clone(), left.table_id.unwrap_or(i64::MAX))
            .cmp(&(right.family.clone(), right.table_id.unwrap_or(i64::MAX)))
    });
    tables
}

fn table_label(table: &FibTable) -> String {
    match table.table_id {
        Some(id) => format!("{} {}({id})", table.family, table.table),
        None => format!("{} {}", table.family, table.table),
    }
}

fn rule_condition(rule: &crate::models::Rule) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(dst) = &rule.dst {
        parts.push(format!("dst {dst}"));
    }
    if let Some(src) = &rule.src {
        parts.push(format!("src {src}"));
    }
    if let Some(iif) = &rule.iif {
        parts.push(format!("iif {iif}"));
    }
    if let Some(oif) = &rule.oif {
        parts.push(format!("oif {oif}"));
    }
    if let Some(fwmark) = &rule.fwmark {
        match &rule.fwmask {
            Some(mask) => parts.push(format!("fwmark {fwmark}/{mask}")),
            None => parts.push(format!("fwmark {fwmark}")),
        }
    }
    if parts.is_empty() {
        "任何".into()
    } else {
        parts.join(" · ")
    }
}

fn rule_target(rule: &crate::models::Rule) -> String {
    let action = rule.action.as_deref().unwrap_or("未观察");
    match action {
        "goto" => match rule.goto {
            Some(priority) => format!("goto {priority}"),
            None => "goto".into(),
        },
        "lookup" => match (&rule.table_name, rule.table_id) {
            (Some(name), Some(id)) => format!("{name}({id})"),
            (Some(name), None) => name.clone(),
            (None, Some(id)) => id.to_string(),
            (None, None) => rule.table.clone().unwrap_or_else(|| "未观察".into()),
        },
        _ => action.to_string(),
    }
}

/// A table reference a rule points at, normalised to a comparable key.
fn rule_table_key(rule: &crate::models::Rule) -> Option<String> {
    let action = rule.action.as_deref().unwrap_or("");
    if action != "lookup" {
        return None;
    }
    if let Some(id) = rule.table_id {
        return Some(format!("id:{id}"));
    }
    rule.table_name
        .clone()
        .or_else(|| rule.table.clone())
        .map(|name| format!("name:{name}"))
}

fn observed_table_keys(tables: &[FibTable]) -> Vec<(String, String, String)> {
    tables
        .iter()
        .map(|table| {
            let id = table
                .table_id
                .map(|id| format!("id:{id}"))
                .unwrap_or_default();
            let name = format!("name:{}", table.table);
            (id, name, table.family.clone())
        })
        .collect()
}

/// Whether a rule's target table is observed in the table dump. A rule that
/// points at a table the kernel did not list is a real, derivable mismatch —
/// never filled in as "probably empty".
fn rule_target_observed(rule: &crate::models::Rule, tables: &[FibTable]) -> Option<bool> {
    let key = rule_table_key(rule)?;
    let family = rule.family.clone().unwrap_or_default();
    let observed = observed_table_keys(tables);
    let family_any = observed
        .iter()
        .any(|(id, name, _)| *id == key || *name == key);
    let family_match = observed
        .iter()
        .any(|(id, name, table_family)| (*id == key || *name == key) && *table_family == family);
    Some(family_any && family_match)
}

fn family_word(family: Option<&str>) -> String {
    match family {
        Some("inet") => "IPv4".into(),
        Some("inet6") => "IPv6".into(),
        Some("unspec") => "双栈".into(),
        Some(other) => other.to_string(),
        None => "未观察".into(),
    }
}

fn start_lookup(ctx: PoliciesCtx) {
    let destination = ctx.destination.get_untracked().trim().to_string();
    let source = ctx.source.get_untracked().trim().to_string();
    ctx.form_error.set(None);
    if destination.is_empty() {
        ctx.form_error.set(Some((
            FieldId::Destination,
            "填写目的地址后再查询；例如 203.0.113.10 或 2001:db8::1。".into(),
        )));
        return;
    }
    if destination.parse::<std::net::IpAddr>().is_err() {
        ctx.form_error.set(Some((
            FieldId::Destination,
            "目的地址必须是 IPv4 或 IPv6 地址。".into(),
        )));
        return;
    }
    if !source.is_empty() && source.parse::<std::net::IpAddr>().is_err() {
        ctx.form_error.set(Some((
            FieldId::Source,
            "来源地址必须是 IPv4 或 IPv6 地址。".into(),
        )));
        return;
    }
    if !source.is_empty() {
        let destination_is_v6 = destination.contains(':');
        let source_is_v6 = source.contains(':');
        if destination_is_v6 != source_is_v6 {
            ctx.form_error.set(Some((
                FieldId::Source,
                "来源与目的地址必须同族（同为 IPv4 或同为 IPv6）。".into(),
            )));
            return;
        }
    }
    ctx.destination.set(destination.clone());
    ctx.source.set(source.clone());
    ctx.query.set(Query::Running);
    let path = routes_path(&destination, &source);
    let full = if source.is_empty() {
        format!("/routing/policies?destination={}", encode(&destination))
    } else {
        format!(
            "/routing/policies?destination={}&source={}",
            encode(&destination),
            encode(&source)
        )
    };
    spawn_local(async move {
        match api::get::<RoutesResponse>(&path).await {
            Ok(response) => {
                let lookup = match response.lookup.clone() {
                    Some(value) => LookupView::from_value(&value),
                    None => LookupView::not_requested(),
                };
                let tables = build_tables(&response);
                let current = ctx.data.get_untracked();
                match current {
                    Some(Ok(mut existing)) => {
                        existing.routes = response;
                        existing.lookup = lookup;
                        existing.tables = tables;
                        ctx.data.set(Some(Ok(existing)));
                    }
                    _ => {
                        let lan = api::get::<LanStatus>("/api/v1/lan/status").await;
                        ctx.data.set(Some(Ok(RoutingData {
                            routes: response,
                            lan,
                            lookup,
                            tables,
                        })));
                    }
                }
                ctx.query.set(Query::Idle);
                replace_url(&full);
            }
            Err(failure) => ctx.query.set(Query::Failed(failure)),
        }
    });
}

/// The view: a lookup panel, the rule-priority rail, the derived FIB by table
/// and the declared gaps (flow rules, firewall, static NAT).
pub fn policies_view(route: Route) -> impl IntoView {
    let view = view_meta::view("V-12").unwrap();
    let app = expect_context::<App>();
    let destination = RwSignal::new(route.query_value("destination").unwrap_or_default());
    let source = RwSignal::new(route.query_value("source").unwrap_or_default());
    let form_error = RwSignal::new(None::<(FieldId, String)>);
    let query = RwSignal::new(Query::Idle);
    let data = RwSignal::new(None::<Result<RoutingData, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let ctx = PoliciesCtx {
        destination,
        source,
        form_error,
        query,
        data,
    };

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        let requested_destination = destination.get_untracked();
        let requested_source = source.get_untracked();
        spawn_local(async move {
            let result = async {
                let routes = api::get::<RoutesResponse>(&routes_path(
                    &requested_destination,
                    &requested_source,
                ))
                .await?;
                let lan = api::get::<LanStatus>("/api/v1/lan/status").await;
                let lookup = match routes.lookup.clone() {
                    Some(value) => LookupView::from_value(&value),
                    None => LookupView::not_requested(),
                };
                let tables = build_tables(&routes);
                Ok(RoutingData {
                    routes,
                    lan,
                    lookup,
                    tables,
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
                <Loading label="正在读取路由规则与表"/>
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
            let captured = data.routes.captured_at.clone();
            let parsed = fmt::parse_rfc3339_ms(&captured);
            let stale = parsed.is_some_and(|at| api::now_ms() - at > 60_000);
            let state = if data.routes.unobserved {
                "empty"
            } else {
                "ready"
            };
            let page_note = note.clone();
            let page = view! {
                <ViewPage view=view state=state evidence="observed".to_string()
                    freshness=(captured, stale) note=page_note>
                    {ready_view(data, ctx)}
                </ViewPage>
            };
            page.into_view()
        }
    }
}

fn ready_view(data: RoutingData, ctx: PoliciesCtx) -> impl IntoView {
    let RoutingData {
        routes,
        lan,
        lookup,
        tables,
    } = data;
    let rules = routes.rules.clone();
    let rule_count = rules.len();
    let table_count = tables.len();
    let route_count: usize = tables.iter().map(|table| table.routes.len()).sum();
    let families: Vec<&'static str> = {
        let mut found: Vec<&'static str> = Vec::new();
        for rule in &rules {
            match rule.family.as_deref() {
                Some("inet") if !found.contains(&"IPv4") => found.push("IPv4"),
                Some("inet6") if !found.contains(&"IPv6") => found.push("IPv6"),
                Some("unspec") if !found.contains(&"双栈") => found.push("双栈"),
                _ => {}
            }
        }
        found
    };
    let has_tables = !tables.is_empty();
    let has_rules = !rules.is_empty();
    let rules_for_view = rules.clone();

    let fib_bars: Vec<Bar> = tables
        .iter()
        .map(|table| Bar {
            label: table_label(table),
            value: Some(table.routes.len() as f64),
            tone: None,
        })
        .collect();

    // RPDB ↔ FIB consistency: every lookup rule names a table; if the table
    // dump did not list it for the rule's family, that is a derivable
    // mismatch (the rule has nowhere to land), not "probably empty".
    let mut mismatches: Vec<String> = Vec::new();
    let mut checked_rules = 0usize;
    for rule in &rules {
        if let Some(observed) = rule_target_observed(rule, &tables) {
            checked_rules += 1;
            if !observed {
                mismatches.push(format!(
                    "规则 {}（{}）→ 表 {} 未在 {} 表中出现",
                    rule.priority.unwrap_or(0),
                    family_word(rule.family.as_deref()),
                    rule_target(rule),
                    family_word(rule.family.as_deref())
                ));
            }
        }
    }
    // "一致" is only claimed when the observation is complete: a rule dump that
    // came back unobserved (rules empty, unobserved flag) cannot be compared.
    let observation_incomplete = routes.unobserved;
    let consistency_verdict = if observation_incomplete || checked_rules == 0 {
        "unknown"
    } else if mismatches.is_empty() {
        "consistent"
    } else {
        "mismatch"
    };
    let consistency_note = match consistency_verdict {
        "consistent" => format!("{checked_rules} 条 lookup 规则的目标表都在 FIB 中出现"),
        "mismatch" => format!(
            "{checked_rules} 条 lookup 规则中 {} 条的目标表未在 FIB 中出现",
            mismatches.len()
        ),
        _ => "无法判定：没有可对照的 lookup 规则或规则未观察".to_string(),
    };
    let consistency_l1 = match consistency_verdict {
        "consistent" => "运行中",
        "mismatch" => "降级",
        _ => "尚未核查",
    };

    let lan_block = match lan {
        Ok(lan) => {
            let state = lan.state.clone();
            let nat_state = lan
                .nat
                .as_ref()
                .map(|nat| nat.state.clone())
                .unwrap_or_else(|| "未观察".into());
            let nat_forwarding = lan
                .nat
                .as_ref()
                .and_then(|nat| nat.forwarding.clone())
                .unwrap_or_else(|| "未观察".into());
            let nat_reason = lan
                .nat
                .as_ref()
                .map(|nat| nat.reason.clone())
                .unwrap_or_default();
            let masquerade = lan
                .plan
                .as_ref()
                .map(|plan| {
                    if plan.masquerade {
                        "已启用"
                    } else {
                        "未启用"
                    }
                })
                .unwrap_or("未观察");
            let captured = lan.captured_at.clone();
            Some((
                state,
                nat_state,
                nat_forwarding,
                nat_reason,
                masquerade,
                captured,
            ))
        }
        Err(_) => None,
    };

    let rules_meta = format!("{rule_count} 条 · {}", families.join(" / "));
    let fib_meta = format!("{table_count} 张表 · {route_count} 条路由");
    let unobserved = routes.unobserved;
    let reason = routes.reason.clone().unwrap_or_default();
    let source = routes.source.clone().unwrap_or_default();

    view! {
        <div class="stack rt-view">
            {unobserved.then(|| view! {
                <div class="callout" data-tone="warn" data-gap-note>
                    <span class="meta">"RPDB 观察未完成：" <span class="mono">{reason.clone()}</span></span>
                </div>
            })}
            <div class="rt-first-screen">
                <section data-block="lookup" data-q="lookup" class="rt-lookup">
                    <h2>"FIB 查询"</h2>
                    <LookupPanel ctx=ctx lookup=lookup.clone()/>
                </section>
                <section data-block="rules" data-q="rules" class="rt-rules">
                    <h2>"规则顺序" <span class="meta">{rules_meta}</span></h2>
                    {if has_rules {
                        view! { <RuleRail rules=rules_for_view/> }.into_view()
                    } else {
                        view! {
                            <EmptyState title="没有 RPDB 规则"
                                detail=Some("内核未返回任何策略规则；未观察不等于没有规则。".into())/>
                        }
                        .into_view()
                    }}
                </section>
                <section data-block="fib" data-q="fib" class="rt-fib">
                    <h2>"派生 FIB 与表" <span class="meta">{fib_meta.clone()}</span></h2>
                    <div class="rt-consistency" data-consistency=consistency_verdict data-status-text>
                        <StatusGlyph l1=consistency_l1 weak=Some(true)/>
                        <span class="rt-consistency-text">{consistency_note}</span>
                        {(!mismatches.is_empty()).then(|| view! {
                            <details class="rt-consistency-details">
                                <summary class="meta">"查看不一致明细"</summary>
                                <ul class="rt-consistency-list">
                                    {mismatches.iter().map(|line| view! { <li class="meta break">{line.clone()}</li> }).collect_view()}
                                </ul>
                            </details>
                        })}
                    </div>
                    {if has_tables {
                        view! {
                            <div class="rt-fib-grid">
                                <BarChart title="各表路由数" bars=fib_bars unit=Some("条".into()) height=92
                                    evidence=Some("observed".into()) aria_label=Some("各路由表的路由条数".into())
                                    empty_label=Some("未观察".into())/>
                                <div class="table-scroll rt-fib-summary">
                                    <table class="data-table compact" data-table>
                                        <caption class="sr-only">"路由表摘要"</caption>
                                        <thead><tr>
                                            <th scope="col">"表"</th>
                                            <th scope="col">"族"</th>
                                            <th scope="col">"路由"</th>
                                            <th scope="col">"默认网关"</th>
                                        </tr></thead>
                                        <tbody>
                                            {tables.iter().take(6).map(|table| {
                                                let matched = lookup.evidence == "derived"
                                                    && lookup
                                                        .table
                                                        .as_deref()
                                                        .is_some_and(|name| name == table.table);
                                                let default_gateway = table
                                                    .routes
                                                    .iter()
                                                    .find(|route| route.dst == "default")
                                                    .and_then(|route| route.gateway.clone())
                                                    .unwrap_or_else(|| "—".into());
                                                view! {
                                                    <tr data-lookup-match=matched.then_some("true")>
                                                        <th scope="row" class="mono">
                                                            {table.table.clone()}
                                                            {table.table_id.map(|id| view! { <span class="meta">" ("{id}")"</span> })}
                                                            {matched.then(|| view! { <span class="chip" data-tone="info">"命中"</span> })}
                                                        </th>
                                                        <td class="mono">{table.family.clone()}</td>
                                                        <td class="number">{table.routes.len()}</td>
                                                        <td class="mono">{default_gateway}</td>
                                                    </tr>
                                                }
                                            }).collect_view()}
                                        </tbody>
                                    </table>
                                </div>
                            </div>
                            {(tables.len() > 6).then(|| view! {
                                <span class="meta">"另有 " {tables.len() - 6} " 张表见下方「路由表明细」"</span>
                            })}
                        }
                        .into_view()
                    } else {
                        view! {
                            <EmptyState title="没有可显示的路由表"
                                detail=Some("内核未返回任何路由表。".into())/>
                        }
                        .into_view()
                    }}
                </section>
                <section data-block="gaps" data-q="gaps" class="rt-gaps">
                    <h2>"规则面缺口"</h2>
                    <div class="rt-gap-list">
                        <div class="rt-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="rt-gap-name">"策略流"</span>
                            <span class="meta" data-gap-note>"flow rules 无 API：没有可读的流表或分类器"</span>
                        </div>
                        <div class="rt-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="rt-gap-name">"防火墙 / MSS"</span>
                            <span class="meta" data-gap-note>"无规则集、命中计数或拒绝原因"</span>
                        </div>
                        <div class="rt-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="rt-gap-name">"静态 NAT"</span>
                            <span class="meta" data-gap-note>"端口区间、原始/转换端点与存在期不可读"</span>
                        </div>
                    </div>
                    {match lan_block {
                        Some((state, nat_state, nat_forwarding, nat_reason, masquerade, captured)) => view! {
                            <div class="rt-nat-summary" data-status-text>
                                <div class="row wrap">
                                    <span class="meta">"LAN"</span>
                                    <StatusGlyph l1=state weak=Some(true)/>
                                    <span class="meta">"NAT"</span>
                                    <StatusGlyph l1=nat_state weak=Some(true)/>
                                    <span class="meta">"masquerade"</span>
                                    <span class="mono">{masquerade}</span>
                                    <span class="meta">"转发"</span>
                                    <span class="mono">{nat_forwarding}</span>
                                </div>
                                {(!nat_reason.is_empty()).then(|| view! { <span class="meta break">{nat_reason}</span> })}
                                <span class="meta">"LAN 观察于 " <time datetime=captured.clone()>{captured}</time></span>
                            </div>
                        }
                        .into_view(),
                        None => view! {
                            <div class="callout" data-tone="warn" data-gap-note>
                                <span class="meta">"LAN 状态不可读：NAT 摘要未观察（/api/v1/lan/status 未返回）。"</span>
                            </div>
                        }
                        .into_view(),
                    }}
                </section>
            </div>
            {has_tables.then(|| view! {
                <section data-block="fib-tables" class="rt-fib-tables-block">
                    <h2>"路由表明细" <span class="meta">{fib_meta.clone()}</span></h2>
                    <div class="rt-fib-tables">
                        {tables.iter().map(|table| {
                            let label = table_label(table);
                            let count = table.routes.len();
                            let rows: Vec<Vec<String>> = table.routes.iter().map(|route| vec![
                                route.cidr(),
                                route.gateway.clone().unwrap_or_else(|| "未观察".into()),
                                route.dev.clone().unwrap_or_else(|| "未观察".into()),
                                route.metric.map(|value| value.to_string()).unwrap_or_else(|| "未观察".into()),
                                route.protocol.clone(),
                            ]).collect();
                            view! {
                                <div class="rt-fib-table">
                                    <div class="rt-fib-table-head">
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
                </section>
            })}
            <div class="rt-provenance viz-caption" data-evidence-note>
                <span>"规则来源 " <span class="mono">{source}</span></span>
                <span>"RPDB 与路由表为直接观察；lookup 为确定性推导，不发送报文。"</span>
            </div>
        </div>
    }
}

#[component]
fn LookupPanel(ctx: PoliciesCtx, lookup: LookupView) -> impl IntoView {
    let on_submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        start_lookup(ctx);
    };
    let retry_lookup = Callback::new(move |_| start_lookup(ctx));
    let destination = ctx.destination;
    let source = ctx.source;
    let form_error = ctx.form_error;
    let query = ctx.query;
    let lookup_for_error = lookup.clone();
    let requested_destination = ctx.destination;
    let requested_source = ctx.source;
    view! {
        <form class="rt-lookup-form" on:submit=on_submit novalidate>
            <div class="field" class:invalid=move || matches!(form_error.get(), Some((FieldId::Destination, _)))>
                <label for="routing-destination">"目的地址"</label>
                <input id="routing-destination" name="destination" type="text" autocomplete="off"
                    placeholder="203.0.113.10 或 2001:db8::1"
                    aria-invalid=move || matches!(form_error.get(), Some((FieldId::Destination, _))).then_some("true")
                    aria-describedby="routing-destination-error"
                    prop:value=move || destination.get()
                    on:input=move |event| { form_error.set(None); destination.set(event_target_value(&event)); }/>
                <span id="routing-destination-error" class="field-error" role="alert">
                    {move || match form_error.get() {
                        Some((FieldId::Destination, message)) => message,
                        _ => String::new(),
                    }}
                </span>
            </div>
            <div class="field" class:invalid=move || matches!(form_error.get(), Some((FieldId::Source, _)))>
                <label for="routing-source">"来源地址（可选）"</label>
                <input id="routing-source" name="source" type="text" autocomplete="off"
                    placeholder="198.51.100.7"
                    aria-invalid=move || matches!(form_error.get(), Some((FieldId::Source, _))).then_some("true")
                    aria-describedby="routing-source-hint routing-source-error"
                    prop:value=move || source.get()
                    on:input=move |event| { form_error.set(None); source.set(event_target_value(&event)); }/>
                <span id="routing-source-hint" class="field-hint meta">"必须与目的地址同族"</span>
                <span id="routing-source-error" class="field-error" role="alert">
                    {move || match form_error.get() {
                        Some((FieldId::Source, message)) => message,
                        _ => String::new(),
                    }}
                </span>
            </div>
            <div class="rt-lookup-actions">
                <button type="submit" class="button primary"
                    disabled=move || matches!(query.get(), Query::Running)
                    aria-busy=move || matches!(query.get(), Query::Running).then_some("true")>
                    {move || if matches!(query.get(), Query::Running) { "正在查询…" } else { "查询" }}
                </button>
            </div>
        </form>
        <div class="rt-lookup-result" aria-live="polite">
            {move || match query.get() {
                Query::Running => view! { <Loading label="正在计算 FIB 路由" rows=1/> }.into_view(),
                Query::Failed(failure) => view! {
                    <ErrorState failure=failure retry=Some(retry_lookup)/>
                }
                .into_view(),
                Query::Idle => {
                    let destination = requested_destination.get();
                    let source = requested_source.get();
                    let requested = if destination.trim().is_empty() {
                        None
                    } else {
                        Some((destination, source))
                    };
                    lookup_result(lookup_for_error.clone(), requested)
                }
            }}
        </div>
    }
}

fn lookup_result(lookup: LookupView, requested: Option<(String, String)>) -> View {
    if lookup.unobserved {
        let reason = lookup.reason.clone().unwrap_or_else(|| "未观察".into());
        let asked = lookup.destination.is_some() || requested.is_some();
        let target = lookup
            .destination
            .clone()
            .or_else(|| {
                requested
                    .as_ref()
                    .map(|(destination, _)| destination.clone())
            })
            .unwrap_or_default();
        let source = lookup
            .source
            .clone()
            .or_else(|| requested.as_ref().map(|(_, source)| source.clone()))
            .filter(|value| !value.is_empty());
        let detail = if asked {
            "请求已发出，但内核 FIB 计算未返回结果；未观察不表示无路由。"
        } else {
            "填写目的地址后查询内核 FIB 路由；本结果不来自报文探测。"
        };
        return view! {
            <div class="rt-lookup-empty" data-empty-state>
                <div class="row wrap">
                    <span class="meta">"查询结果未观察"</span>
                    {(!target.is_empty()).then(|| view! {
                        <span class="mono">{target}</span>
                        {source.map(|source| view! { <span class="meta">"来源 " <span class="mono">{source}</span></span> })}
                    })}
                </div>
                <span class="unobserved mono">{reason}</span>
                <span class="meta">{detail}</span>
            </div>
        }
        .into_view();
    }
    let table = lookup.table.clone().unwrap_or_else(|| "未观察".into());
    let family = family_word(lookup.family.as_deref());
    let route_type = lookup.route_type.clone().unwrap_or_else(|| "未观察".into());
    let scope = lookup.scope.clone().unwrap_or_else(|| "未观察".into());
    let protocol = lookup.protocol.clone().unwrap_or_else(|| "未观察".into());
    let gateway = lookup.gateway.clone().unwrap_or_else(|| "未观察".into());
    let dev = lookup.dev.clone().unwrap_or_else(|| "未观察".into());
    let prefsrc = lookup.prefsrc.clone().unwrap_or_else(|| "未观察".into());
    let prefixlen = lookup
        .matched_prefixlen
        .map(|value| format!("/{value}"))
        .unwrap_or_default();
    let destination = lookup
        .destination
        .clone()
        .unwrap_or_else(|| "未观察".into());
    let source = lookup.source.clone().unwrap_or_else(|| "未指定".into());
    let note = lookup.note.clone().unwrap_or_default();
    view! {
        <div class="rt-lookup-card">
            <div class="rt-lookup-head">
                <span class="mono rt-lookup-dest">{destination}{prefixlen}</span>
                <span class="meta">"来源 " <span class="mono">{source}</span></span>
                <EvidenceBadge evidence="derived"/>
            </div>
            <div class="rt-lookup-chain">
                <div class="rt-lookup-stage">
                    <span class="meta">"表"</span>
                    <strong class="mono">{table}</strong>
                </div>
                <span class="step-link" aria-hidden="true"></span>
                <div class="rt-lookup-stage">
                    <span class="meta">"类型"</span>
                    <strong class="mono">{route_type}</strong>
                </div>
                <span class="step-link" aria-hidden="true"></span>
                <div class="rt-lookup-stage">
                    <span class="meta">"网关"</span>
                    <strong class="mono">{gateway}</strong>
                </div>
                <span class="step-link" aria-hidden="true"></span>
                <div class="rt-lookup-stage">
                    <span class="meta">"设备"</span>
                    <strong class="mono">{dev}</strong>
                </div>
            </div>
            <div class="kv-inline">
                <span><span class="k">"地址族"</span><span class="mono">{family}</span></span>
                <span><span class="k">"scope"</span><span class="mono">{scope}</span></span>
                <span><span class="k">"protocol"</span><span class="mono">{protocol}</span></span>
                <span><span class="k">"prefsrc"</span><span class="mono">{prefsrc}</span></span>
            </div>
            {(!note.is_empty()).then(|| view! { <span class="viz-caption" data-evidence-note>{note}</span> })}
        </div>
    }
    .into_view()
}

#[component]
fn RuleRail(rules: Vec<crate::models::Rule>) -> impl IntoView {
    let max_priority = rules
        .iter()
        .filter_map(|rule| rule.priority)
        .max()
        .unwrap_or(1)
        .max(1);
    let rows = rules.clone();
    view! {
        <div class="rt-rule-rail" role="list" aria-label="RPDB 规则（按优先级）">
            {rows.into_iter().map(|rule| {
                let priority = rule.priority.unwrap_or(0);
                let fraction = (priority as f64 / max_priority as f64).clamp(0.02, 1.0);
                let family = family_word(rule.family.as_deref());
                let condition = rule_condition(&rule);
                let target = rule_target(&rule);
                let flags = rule.flags.clone();
                let protocol = rule.protocol.clone();
                let extra = {
                    let mut parts = flags.clone();
                    if let Some(word) = &protocol {
                        parts.push(word.clone());
                    }
                    parts.join(" · ")
                };
                view! {
                    <div class="rt-rule-row" role="listitem" data-priority=priority>
                        <span class="rt-rule-priority mono">{priority}</span>
                        <span class="rt-rule-axis" aria-hidden="true">
                            <span class="rt-rule-axis-fill" style=format!("width:{:.1}%", fraction * 100.0)></span>
                        </span>
                        <span class="rt-rule-family mono">{family}</span>
                        <span class="rt-rule-match">
                            <span class="rt-rule-cond mono break">{condition}</span>
                            <span class="rt-rule-target mono break">
                                <span class="rt-rule-arrow" aria-hidden="true">"→ "</span>{target}
                            </span>
                        </span>
                        <span class="rt-rule-flags meta">{extra}</span>
                    </div>
                }
            }).collect_view()}
        </div>
    }
}
