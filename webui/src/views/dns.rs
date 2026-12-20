//! V-13 解析视图与规则, V-14 本地名与来源, V-15 权威区与 AXFR,
//! V-16 查询解释 and V-17 答案贡献与缓存投影.
//!
//! V-13 reads `/api/v1/lan/status` (plan listen/upstreams plus the real DNS
//! counters) and V-16 reads `/api/v1/dns/resolve`. V-14/V-15/V-17 have no
//! backend and render the declared gap plus an illustrative blueprint. No
//! runtime value is invented: every unobserved slot says 未观察 and every
//! blueprint carries the illustrative evidence badge.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::fmt;
use crate::models::{DnsAnswer, DnsCounters, LanStatus, ResolveRequest};
use crate::router::Route;
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use leptos::*;

fn is_stale(captured_at: &str) -> bool {
    fmt::parse_rfc3339_ms(captured_at).is_some_and(|at| api::now_ms() - at > 60_000)
}

fn source_word(source: Option<&str>) -> String {
    match source {
        Some("local_zone") => "本地权威区".into(),
        Some("upstream") => "上游".into(),
        Some(_) => "未知".into(),
        None => "—（后端未提供）".into(),
    }
}

fn outcome_word(outcome: &str) -> Option<&'static str> {
    match outcome {
        "noerror" => Some("成功"),
        "nxdomain" => Some("名称不存在"),
        "servfail" => Some("解析器失败"),
        "refused" => Some("查询被拒绝"),
        "truncated" => Some("响应被截断"),
        "timeout" => Some("上游超时"),
        "upstream_unreachable" => Some("上游不可达"),
        "protocol_error" => Some("协议错误"),
        "transport_error" => Some("传输错误"),
        "invalid_query" => Some("查询无效"),
        "cached" => Some("缓存命中"),
        "authoritative" => Some("权威回答"),
        "forwarded" => Some("转发回答"),
        "stale" => Some("陈旧缓存"),
        "formerr" => Some("格式错误"),
        "notimp" => Some("未实现"),
        "badvers" => Some("版本不支持"),
        _ => None,
    }
}

fn outcome_tone(outcome: &str) -> Tone {
    match outcome {
        "noerror" => Tone::Success,
        "nxdomain" => Tone::Info,
        "servfail" | "timeout" | "upstream_unreachable" | "transport_error" | "protocol_error" => {
            Tone::Danger
        }
        "refused" | "truncated" | "invalid_query" => Tone::Warn,
        _ => Tone::Neutral,
    }
}

fn outcome_guidance(outcome: &str) -> &'static str {
    match outcome {
        "noerror" => "查询成功；无需处置。",
        "nxdomain" => "NXDOMAIN 是名称不存在的具名答案，不是网络错误；核对名称。",
        "servfail" => "上游解析失败；检查上游状态或更换上游。",
        "refused" => "查询被拒绝；检查上游 ACL 或转发策略。",
        "truncated" => "响应被截断；检查上游 TCP 回退或响应大小。",
        "timeout" => "上游超时；检查上游可达性与超时设置。",
        "upstream_unreachable" => "上游不可达；检查上游地址与连通性。",
        "protocol_error" | "transport_error" => "上游响应或传输异常；检查上游。",
        "invalid_query" => "查询无效；修正名称后重试。",
        _ => "按 outcome 原值核对上游与名称。",
    }
}

fn captured_empty(result: &Option<Result<DnsAnswer, ApiFailure>>) -> bool {
    matches!(result, Some(Ok(answer)) if answer.captured_at.is_empty())
}

fn failure_guidance(failure: &ApiFailure) -> (&'static str, &'static str) {
    let stage = failure.stage.as_deref().unwrap_or("");
    let kind = failure.kind.as_deref().unwrap_or("");
    if failure.network {
        return ("网关不可达", "检查网关是否运行与网络连通后重试。");
    }
    match (stage, kind) {
        ("dns_query", _) | (_, "invalid_query") => (
            "查询无效",
            "修正名称后重新查询：非空、≤253 字符，标签只含字母、数字、连字符与下划线。",
        ),
        ("dns_timeout", _) | (_, "timeout") => ("上游超时", "检查上游可达性与超时设置，稍后重试。"),
        ("dns_upstream", "upstream_unreachable") => {
            ("上游不可达", "检查上游地址与到上游的连通性。")
        }
        ("dns_upstream", "nxdomain") => (
            "名称不存在",
            "NXDOMAIN 是具名否定答案，不是网络错误；核对名称或上游。",
        ),
        ("dns_upstream", "servfail") => ("上游 SERVFAIL", "上游解析失败；检查上游状态或更换上游。"),
        ("dns_upstream", "refused") => ("上游拒绝", "上游拒绝查询；检查上游 ACL 或转发策略。"),
        ("dns_upstream", "truncated") => {
            ("响应截断", "上游响应被截断；检查上游 TCP 回退或响应大小。")
        }
        ("dns_upstream", "protocol_error") => ("协议错误", "上游响应不符合 DNS 协议；检查上游。"),
        ("dns_upstream", "transport_error") => ("传输错误", "上游传输失败；检查网络与上游。"),
        ("dns_upstream", _) => ("上游失败", "检查上游配置与连通性后重试。"),
        ("dns_worker", _) => ("解析工作线程失败", "重试查询；持续失败时检查网关负载。"),
        _ => (
            "查询失败",
            "按错误 kind 处理后重试；重试前先确认上游与名称。",
        ),
    }
}

// --- V-13 解析视图与规则 -----------------------------------------------------

const DNS_GAPS: [(&str, &str); 5] = [
    ("DNSSEC 四态", "无 API"),
    ("EDNS 注入", "无 API"),
    ("隔离视图", "无 API"),
    ("规则与重定向", "无 API"),
    ("上游健康", "无 API"),
];

fn views_empty(lan: &LanStatus) -> bool {
    let counters_zero = lan.dns.as_ref().is_none_or(|counters| {
        counters.forwarded == 0
            && counters.servfail == 0
            && counters.rejected == 0
            && counters.tcp_fallback == 0
            && counters.timeout == 0
            && counters.authoritative.unwrap_or(0) == 0
            && counters.cache_hits.unwrap_or(0) == 0
            && counters.cache_misses.unwrap_or(0) == 0
            && counters.upstream_attempts.unwrap_or(0) == 0
            && counters.upstream_failures.unwrap_or(0) == 0
    });
    lan.plan.is_none() && counters_zero
}

fn views_ready(lan: LanStatus) -> impl IntoView {
    let plan = lan.plan.clone();
    let counters = lan.dns.clone();
    let lan_state = lan.state.clone();
    let lan_reason = lan.reason.clone();
    let source_revision = lan.source_revision.clone();
    let captured_at = lan.captured_at.clone();
    let listen = plan
        .as_ref()
        .map(|plan| plan.dns_listen.trim().to_string())
        .filter(|value| !value.is_empty());
    let upstreams = plan.as_ref().map(|plan| plan.dns_upstreams.clone());

    let opt = |pick: fn(&DnsCounters) -> Option<u64>| counters.as_ref().and_then(pick);
    let val = |pick: fn(&DnsCounters) -> u64| counters.as_ref().map(pick);

    let forwarded = val(|c| c.forwarded);
    let servfail = val(|c| c.servfail);
    let rejected = val(|c| c.rejected);
    let timeout = val(|c| c.timeout);
    let tcp_fallback = val(|c| c.tcp_fallback);
    let authoritative = opt(|c| c.authoritative);
    let cache_hits = opt(|c| c.cache_hits);
    let cache_misses = opt(|c| c.cache_misses);
    let cache_entries = opt(|c| c.cache_entries);
    let cache_capacity = opt(|c| c.cache_capacity);
    let upstream_attempts = opt(|c| c.upstream_attempts);
    let upstream_failures = opt(|c| c.upstream_failures);

    let bar = |label: &str, value: Option<u64>, tone: Option<&'static str>| Bar {
        label: label.to_string(),
        value: value.map(|value| value as f64),
        tone,
    };
    let outcome_bars = vec![
        bar("已转发", forwarded, None),
        bar("SERVFAIL", servfail, Some("danger")),
        bar("已拒绝", rejected, Some("warn")),
        bar("上游超时", timeout, Some("warn")),
        bar("TCP 回退", tcp_fallback, None),
        bar("权威回答", authoritative, None),
        bar("缓存命中", cache_hits, Some("success")),
        bar("缓存未命中", cache_misses, None),
        bar("上游尝试", upstream_attempts, None),
        bar("上游失败", upstream_failures, Some("danger")),
    ];
    let dist_bars = vec![
        bar("权威回答", authoritative, None),
        bar("缓存命中", cache_hits, Some("success")),
        bar("缓存未命中", cache_misses, None),
        bar("已转发", forwarded, None),
    ];

    // Derived only from real counters: total = forwarded + servfail + rejected
    // + authoritative + cache_hits (the client-query outcomes the forwarder
    // counts); success = the non-SERVFAIL share; hit rate = hits / (hits+misses).
    let total_queries = match (forwarded, servfail, rejected) {
        (Some(forwarded), Some(servfail), Some(rejected)) => Some(
            forwarded + servfail + rejected + authoritative.unwrap_or(0) + cache_hits.unwrap_or(0),
        ),
        _ => None,
    };
    let success_queries = match (forwarded, total_queries) {
        (Some(forwarded), Some(_)) => {
            Some(forwarded + authoritative.unwrap_or(0) + cache_hits.unwrap_or(0))
        }
        _ => None,
    };
    let success_text = match (success_queries, total_queries) {
        (Some(success), Some(total)) => fmt::percent(success, total)
            .map(fmt::percent_text)
            .unwrap_or_else(|| "未观察".into()),
        _ => "未观察".into(),
    };
    let hit_text = match (cache_hits, cache_misses) {
        (Some(hits), Some(misses)) => fmt::percent(hits, hits + misses)
            .map(fmt::percent_text)
            .unwrap_or_else(|| "未观察".into()),
        _ => "未观察".into(),
    };
    let total_text = total_queries
        .map(fmt::count)
        .unwrap_or_else(|| "未观察".into());

    let count_text = |value: Option<u64>| value.map(fmt::count).unwrap_or_else(|| "未观察".into());
    let counter_rows: Vec<Vec<String>> = vec![
        vec!["forwarded 已转发".into(), count_text(forwarded)],
        vec!["servfail".into(), count_text(servfail)],
        vec!["rejected 已拒绝".into(), count_text(rejected)],
        vec!["timeout 上游超时".into(), count_text(timeout)],
        vec!["tcp_fallback TCP 回退".into(), count_text(tcp_fallback)],
        vec!["authoritative 权威回答".into(), count_text(authoritative)],
        vec!["cache_hits 缓存命中".into(), count_text(cache_hits)],
        vec!["cache_misses 缓存未命中".into(), count_text(cache_misses)],
        vec![
            "upstream_attempts 上游尝试".into(),
            count_text(upstream_attempts),
        ],
        vec![
            "upstream_failures 上游失败".into(),
            count_text(upstream_failures),
        ],
        vec!["cache_entries 缓存条目".into(), count_text(cache_entries)],
        vec!["cache_capacity 缓存容量".into(), count_text(cache_capacity)],
    ];

    view! {
        <div class="de-first-screen de-dns-first">
            <section data-block="upstreams" data-q="upstreams" class="panel de-upstreams">
                <div class="de-head">
                    <h2>"上游与监听"</h2>
                    <StatusGlyph l1=lan_state.clone() weak=Some(true)/>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/>
                </div>
                <div class="kv-inline">
                    <span>
                        <span class="k">"监听"</span>
                        {match listen.clone() {
                            Some(value) => view! { <span class="mono break">{value}</span> }.into_view(),
                            None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                        }}
                    </span>
                    <span><span class="k">"LAN 原因"</span><span class="mono break">{lan_reason.clone()}</span></span>
                </div>
                {match upstreams.clone() {
                    None => view! {
                        <div class="row wrap"><span class="meta">"上游"</span><span class="unobserved">"未观察"</span></div>
                    }.into_view(),
                    Some(list) if list.is_empty() => view! {
                        <div class="row wrap"><span class="meta">"上游"</span><span class="empty-inline">"计划未配置上游"</span></div>
                    }.into_view(),
                    Some(list) => view! {
                        <ul class="de-upstream-list" aria-label="计划上游">
                            {list.into_iter().map(|upstream| view! {
                                <li class="de-upstream mono break">{upstream}</li>
                            }).collect_view()}
                        </ul>
                    }.into_view(),
                }}
                <div class="de-gap-row" data-gap="true" data-gap-status="设计未实现">
                    <StatusGlyph l1="设计未实现" weak=Some(true)/>
                    <span class="de-gap-name">"按视图路由"</span>
                    <span class="meta" data-gap-note>"无 API：视图与上游作用域不可读"</span>
                </div>
            </section>

            <section data-block="outcomes" data-q="outcomes" class="panel de-outcomes">
                <div class="de-head">
                    <h2>"解析结果与失败类型"</h2>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/>
                </div>
                <div class="grid kpis">
                    <Kpi label="查询总量" value=total_text data_key=Some("queries")
                        hint=Some("已转发+SERVFAIL+拒绝+权威+命中".into())/>
                    <Kpi label="成功率" value=success_text data_key=Some("success")
                        hint=Some("非 SERVFAIL 回答/总量（上界）".into())/>
                    <Kpi label="缓存命中率" value=hit_text data_key=Some("cache-hit")
                        hint=Some("命中 / (命中+未命中)".into())/>
                </div>
                <BarChart title="DNS 计数器" bars=outcome_bars unit=Some("次".into()) height=150
                    evidence=Some("observed".into())
                    aria_label=Some("DNS 计数器：已转发、SERVFAIL、已拒绝、上游超时、TCP 回退、权威回答、缓存命中、缓存未命中、上游尝试、上游失败".into())
                    empty_label=Some("未观察".into())/>
            </section>

            <section data-block="rules" data-q="rules" class="panel de-rules">
                <div class="de-head">
                    <h2>"缓存与规则分布"</h2>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/>
                </div>
                <BarChart title="答案来源分布" bars=dist_bars unit=Some("次".into()) height=70
                    evidence=Some("observed".into())
                    aria_label=Some("权威回答、缓存命中、缓存未命中与已转发的分布".into())
                    empty_label=Some("未观察".into())/>
                <div class="row wrap de-cache-meta">
                    <span class="meta">"缓存条目"</span>
                    {match cache_entries {
                        Some(value) => view! { <span class="mono">{fmt::count(value)}</span> }.into_view(),
                        None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                    }}
                    <span class="meta">"容量"</span>
                    {match cache_capacity {
                        Some(value) => view! { <span class="mono">{fmt::count(value)}</span> }.into_view(),
                        None => view! { <span class="unobserved">"未观察"</span> }.into_view(),
                    }}
                </div>
            </section>

            <section data-block="gaps" data-q="gaps" class="panel de-gaps">
                <div class="de-head">
                    <h2>"未实现面"</h2>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="illustrative"/>
                </div>
                <div class="de-gap-list">
                    {DNS_GAPS.iter().map(|(name, note)| view! {
                        <div class="de-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="de-gap-name">{*name}</span>
                            <span class="meta" data-gap-note>{*note}</span>
                        </div>
                    }).collect_view()}
                </div>
            </section>
        </div>
        <section data-block="counters" class="panel de-counters">
            <div class="de-head">
                <h2>"计数器明细"</h2>
                <span class="grow"></span>
                <EvidenceBadge evidence="observed"/>
            </div>
            <VizDataTable columns=vec!["计数器", "值"] rows=counter_rows numeric=Some(vec![false, true])/>
        </section>
        <div class="row wrap viz-caption" data-evidence-note>
            <span>"LAN 观察于 " <RelativeTime at=captured_at.clone()/></span>
            <span>"source_revision " <span class="mono break">{source_revision.clone()}</span></span>
            <span>"counters 为进程内累计值；计数时点即 LAN 观察时点。"</span>
            <span>"查询总量 = 已转发+SERVFAIL+拒绝+权威+缓存命中；成功率 = (已转发+权威+缓存命中)/总量；forwarded 含上游 SERVFAIL，故为上界。"</span>
        </div>
    }
}

/// V-13: planned listen/upstreams, the real DNS counters, the cache/source
/// distribution and the declared gaps (rules, DNSSEC/EDNS, isolated views).
pub fn views_view() -> impl IntoView {
    let view = view_meta::view("V-13").unwrap();
    let app = expect_context::<App>();
    let data = RwSignal::new(None::<Result<LanStatus, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        data.set(None);
        spawn_local(async move {
            let result = api::get::<LanStatus>("/api/v1/lan/status").await;
            data.set(Some(result));
        });
    });
    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    let note = view.gap_note.to_string();
    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string() note=note.clone()>
                <Loading label="正在读取 LAN DNS 状态" rows=3/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string() note=note.clone()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(lan)) => {
            let captured = lan.captured_at.clone();
            let stale = is_stale(&captured);
            let empty = views_empty(&lan);
            let state = if empty { "empty" } else { "ready" };
            view! {
                <ViewPage view=view state=state evidence="observed".to_string()
                    freshness=(captured, stale) note=note.clone()>
                    <div class="stack de-view dns-views">
                        {empty.then(|| view! {
                            <EmptyState title="没有可显示的解析视图"
                                detail=Some("LAN 计划未提供且 DNS 计数器全为零；下方仍列出已声明的缺口。".into())/>
                        })}
                        {views_ready(lan)}
                    </div>
                </ViewPage>
            }
            .into_view()
        }
    }
}

// --- V-16 查询解释 -----------------------------------------------------------

fn validate_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("名称为空：请输入要解析的名称。".into());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("名称格式无效：不允许空白字符。".into());
    }
    let name = trimmed.strip_suffix('.').unwrap_or(trimmed);
    if name.is_empty() {
        return Err("名称为空：请输入要解析的名称。".into());
    }
    if name.len() > 253 {
        return Err("名称过长：最多 253 个字符。".into());
    }
    for label in name.split('.') {
        if label.is_empty() {
            return Err("名称格式无效：标签不能为空。".into());
        }
        if label.len() > 63 {
            return Err("名称格式无效：单个标签最多 63 个字符。".into());
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err("名称格式无效：标签只允许字母、数字、连字符与下划线。".into());
        }
    }
    Ok(name.to_string())
}

fn answer_view(answer: &DnsAnswer) -> View {
    let outcome = answer.outcome.clone().unwrap_or_else(|| "未观察".into());
    let outcome_desc = outcome_word(&outcome).unwrap_or("未知分类");
    let source = source_word(answer.source.as_deref());
    let source_text = format!("答案来源 {source}");
    let answers = &answer.answers;
    view! {
        <div class="stack tight">
            <div class="row wrap de-answer-head">
                <h3 id="dns-result-title" class="row">
                    <Chip tone=outcome_tone(&outcome)>{outcome.clone()}</Chip>
                    <span class="meta">{outcome_desc}</span>
                </h3>
                <span class="meta">
                    <span class="mono">{answer.name.clone()}</span>
                    " / "
                    <span class="mono">{answer.record_type.clone()}</span>
                </span>
                <span class="grow"></span>
                <span class="mono break" data-answer-source=answer.source.clone().unwrap_or_default()>{source_text}</span>
                <EvidenceBadge evidence="observed"/>
            </div>
            {if answers.is_empty() {
                view! { <span class="empty-inline">"查询成功，无答案记录"</span> }.into_view()
            } else {
                view! {
                    <ul class="de-answer-list" aria-label="答案记录">
                        {answers.iter().map(|entry| view! {
                            <li class="de-answer-row">
                                <span class="de-answer-addr mono break">{entry.address.clone()}</span>
                                <span class="meta">"TTL " <span class="mono">{entry.ttl}</span></span>
                            </li>
                        }).collect_view()}
                    </ul>
                }
                .into_view()
            }}
            {answer.error.clone().map(|error| view! {
                <span class="meta" data-error-note>"error " <span class="mono break">{error}</span></span>
            })}
        </div>
    }
    .into_view()
}

fn path_view(answer: &DnsAnswer) -> View {
    let attempts = &answer.attempts;
    if attempts.is_empty() {
        let local = answer.source.as_deref() == Some("local_zone");
        return view! {
            <div class="stack tight">
                {local.then(|| view! {
                    <span class="meta" data-path-empty="local-zone">"本地权威区回答：未联系上游（attempts 为空）"</span>
                })}
                {(!local).then(|| view! {
                    <span class="unobserved" data-path-empty="no-attempts">"未观察：响应未携带 attempts"</span>
                })}
            </div>
        }
        .into_view();
    }
    view! {
        <div class="stack tight">
            <div class="step-chain de-chain" aria-label="真实上游尝试（按顺序）">
                {attempts.iter().enumerate().map(|(index, attempt)| {
                    let failed = attempt.outcome.as_deref() != Some("noerror");
                    let upstream = attempt.upstream.clone().unwrap_or_else(|| "未观察".into());
                    let outcome = attempt.outcome.clone().unwrap_or_else(|| "未观察".into());
                    let elapsed = attempt
                        .elapsed_ms
                        .map(fmt::elapsed_ms)
                        .unwrap_or_else(|| "未观察".into());
                    view! {
                        <span class="step-node de-hop" data-state=if failed { "failed" } else { "done" }>
                            <span class="step-mark" aria-hidden="true"></span>
                            <span class="de-hop-body">
                                <span class="mono de-hop-name break">{upstream}</span>
                                <span class="meta">{outcome} " · " {elapsed}</span>
                            </span>
                        </span>
                        {(index + 1 < attempts.len()).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                    }
                }).collect_view()}
            </div>
            <span class="meta">"真实尝试 " {attempts.len()} " 次（按顺序）"</span>
        </div>
    }
    .into_view()
}

fn evidence_view(answer: &DnsAnswer) -> View {
    let captured = answer.captured_at.clone();
    let revision = answer.source_revision.clone();
    let upstream = answer.upstream.clone().unwrap_or_else(|| "未观察".into());
    let elapsed = fmt::elapsed_ms(answer.elapsed_ms);
    let outcome = answer.outcome.clone().unwrap_or_else(|| "未观察".into());
    let source = source_word(answer.source.as_deref());
    let attempt_rows: Vec<Vec<String>> = answer
        .attempts
        .iter()
        .map(|attempt| {
            vec![
                attempt.upstream.clone().unwrap_or_else(|| "未观察".into()),
                attempt.outcome.clone().unwrap_or_else(|| "未观察".into()),
                attempt
                    .elapsed_ms
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "未观察".into()),
            ]
        })
        .collect();
    let has_attempts = !attempt_rows.is_empty();
    let revision_text = if revision.is_empty() {
        "未观察".into()
    } else {
        revision
    };
    view! {
        <div class="stack tight">
            <div class="kv-inline">
                <span>
                    <span class="k">"观察时点"</span>
                    {if captured.is_empty() {
                        view! { <span class="unobserved">"未观察"</span> }.into_view()
                    } else {
                        view! { <RelativeTime at=captured.clone()/> }.into_view()
                    }}
                </span>
                <span><span class="k">"source_revision"</span><span class="mono break">{revision_text}</span></span>
                <span><span class="k">"upstream"</span><span class="mono break">{upstream}</span></span>
                <span><span class="k">"elapsed"</span><span class="mono">{elapsed}</span></span>
                <span><span class="k">"答案来源"</span><span class="mono">{source}</span></span>
                <span><span class="k">"outcome"</span><span class="mono">{outcome}</span></span>
            </div>
            {if has_attempts {
                view! {
                    <VizDataTable columns=vec!["上游", "结果", "耗时 (ms)"] rows=attempt_rows
                        numeric=Some(vec![false, false, true])/>
                }
                .into_view()
            } else {
                view! { <span class="empty-inline">"无尝试记录（attempts 为空）"</span> }.into_view()
            }}
            <span class="meta" data-answer-source-legacy>
                "缓存/上游归因槽 answer_source：答案来源 —（后端未提供）；本响应只带 source。"
            </span>
        </div>
    }
    .into_view()
}

/// V-16: a single recursive resolve as evidence. The path chain is drawn from
/// the real attempts only; a failure envelope carries no attempts, so no hop is
/// drawn for it.
pub fn explain_view(route: Route) -> impl IntoView {
    let view = view_meta::view("V-16").unwrap();
    let initial_name = route.query_value("name").unwrap_or_default();
    let initial_type = match route.query_value("type").as_deref() {
        Some("AAAA") => "AAAA",
        _ => "A",
    };
    let name = RwSignal::new(initial_name);
    let record_type = RwSignal::new(initial_type.to_string());
    let form_error = RwSignal::new(None::<String>);
    let submitting = RwSignal::new(false);
    let result = RwSignal::new(None::<Result<DnsAnswer, ApiFailure>>);

    let submit = std::rc::Rc::new(move || {
        if submitting.get_untracked() {
            return;
        }
        let raw = name.get_untracked();
        let record = record_type.get_untracked();
        if record != "A" && record != "AAAA" {
            form_error.set(Some("类型必须是 A 或 AAAA。".into()));
            return;
        }
        match validate_name(&raw) {
            Ok(clean) => {
                form_error.set(None);
                submitting.set(true);
                result.set(None);
                spawn_local(async move {
                    let request = ResolveRequest {
                        name: &clean,
                        record_type: &record,
                    };
                    let outcome = api::post::<DnsAnswer>("/api/v1/dns/resolve", request).await;
                    result.set(Some(outcome));
                    submitting.set(false);
                });
            }
            Err(message) => form_error.set(Some(message)),
        }
    });
    let retry = {
        let submit = submit.clone();
        Callback::new(move |_| submit())
    };
    move || {
        let on_submit = {
            let submit = submit.clone();
            move |event: web_sys::SubmitEvent| {
                event.prevent_default();
                submit();
            }
        };
        let running = submitting.get();
        let current = result.get();
        let state = if running {
            "loading"
        } else {
            match &current {
                None => "empty",
                Some(Ok(answer)) if answer.captured_at.is_empty() => "error",
                Some(Ok(_)) => "ready",
                Some(Err(_)) => "error",
            }
        };
        let freshness = match &current {
            Some(Ok(answer)) if !answer.captured_at.is_empty() => {
                let at = answer.captured_at.clone();
                let stale = is_stale(&at);
                Some((at, stale))
            }
            _ => None,
        };

        let answer_block: View = if running {
            view! { <Loading label="正在查询" rows=2/> }.into_view()
        } else {
            match &current {
                None => view! { <span class="empty-inline">"尚未发起查询"</span> }.into_view(),
                Some(Err(failure)) => view! {
                    <div class="stack tight">
                        <span class="meta">"本次查询失败，无答案。"</span>
                        <span class="unobserved mono">{failure.status_label()}</span>
                    </div>
                }
                .into_view(),
                Some(Ok(answer)) if answer.captured_at.is_empty() => view! {
                    <Notice tone=Tone::Danger title=Some("无法完成观察".into())>
                        <span class="meta">"响应缺少 captured_at；答案不呈现。"</span>
                    </Notice>
                }
                .into_view(),
                Some(Ok(answer)) => answer_view(answer),
            }
        };

        let path_block: View = if running {
            view! { <Loading label="正在查询" rows=1/> }.into_view()
        } else {
            match &current {
                None => {
                    view! { <span class="empty-inline">"查询后显示真实上游尝试"</span> }.into_view()
                }
                Some(Err(_)) => view! {
                    <div class="stack tight" data-path-empty="failure-envelope">
                        <span class="meta">"失败 envelope 不携带 attempts"</span>
                        <span class="unobserved">"无逐跳记录；不补画上游跳。"</span>
                    </div>
                }
                .into_view(),
                Some(Ok(answer)) if answer.captured_at.is_empty() => {
                    view! { <span class="unobserved">"未观察：无法完成观察"</span> }.into_view()
                }
                Some(Ok(answer)) => path_view(answer),
            }
        };

        let failure_block: View = if running {
            view! { <Loading label="正在查询" rows=1/> }.into_view()
        } else {
            match &current {
                None => view! { <span class="empty-inline">"查询后显示失败分类与下一步"</span> }
                    .into_view(),
                Some(Err(failure)) => {
                    let (class, guidance) = failure_guidance(failure);
                    let failure_for_retry = failure.clone();
                    view! {
                        <div class="stack tight">
                            <div class="row wrap de-failure-class">
                                <span class="meta">"分类"</span>
                                <Chip tone=Tone::Danger>{class}</Chip>
                                <span class="secondary" data-guidance>{guidance}</span>
                            </div>
                            <ErrorState failure=failure_for_retry retry=Some(retry)/>
                        </div>
                    }
                    .into_view()
                }
                Some(Ok(_)) if captured_empty(&current) => {
                    let failure = ApiFailure {
                        status: Some(200),
                        kind: Some("observation_missing".into()),
                        stage: Some("observation".into()),
                        message: "响应缺少观察时点与 revision；不呈现答案与路径。".into(),
                        ..ApiFailure::default()
                    };
                    view! { <ErrorState failure=failure retry=Some(retry)/> }.into_view()
                }
                Some(Ok(answer)) => {
                    let outcome = answer.outcome.clone().unwrap_or_else(|| "未观察".into());
                    let desc = outcome_word(&outcome).unwrap_or("未知分类");
                    let guidance = outcome_guidance(&outcome);
                    view! {
                        <div class="stack tight">
                            <div class="row wrap">
                                <span class="meta">"outcome"</span>
                                <span class="mono">{outcome.clone()}</span>
                                <Chip tone=outcome_tone(&outcome)>{desc}</Chip>
                            </div>
                            <span class="secondary" data-guidance>{guidance}</span>
                            {answer.error.clone().map(|error| view! {
                                <span class="meta" data-error-note>"error " <span class="mono break">{error}</span></span>
                            })}
                        </div>
                    }
                    .into_view()
                }
            }
        };

        let evidence_block: View = if running {
            view! { <Loading label="正在查询" rows=1/> }.into_view()
        } else {
            match &current {
                None => view! { <span class="empty-inline">"尚未发起查询"</span> }.into_view(),
                Some(Err(failure)) => view! {
                    <div class="stack tight">
                        <div class="kv-inline">
                            <span><span class="k">"status"</span><span class="mono">{failure.status_label()}</span></span>
                            <span><span class="k">"kind"</span><span class="mono">{failure.kind.clone().unwrap_or_else(|| "未观察".into())}</span></span>
                            <span><span class="k">"stage"</span><span class="mono">{failure.stage.clone().unwrap_or_else(|| "未观察".into())}</span></span>
                        </div>
                        <span class="meta" data-evidence-note>"失败 envelope 不携带 attempts；无逐跳证据。"</span>
                    </div>
                }
                .into_view(),
                Some(Ok(answer)) if answer.captured_at.is_empty() => {
                    view! { <span class="unobserved">"未观察：captured_at 缺失"</span> }.into_view()
                }
                Some(Ok(answer)) => evidence_view(answer),
            }
        };

        let body = view! {
            <div class="stack de-view dns-explain">
                    <section data-block="query" class="panel de-query">
                        <div class="panel-head">
                            <h2>"单次查询"</h2>
                            <span class="grow"></span>
                            <EvidenceBadge evidence="observed"/>
                        </div>
                        <form class="de-query-form" on:submit=on_submit novalidate>
                            <div class="field" class:invalid=move || form_error.get().is_some()>
                                <label for="dns-name">"名称"</label>
                                <input id="dns-name" name="name" type="text" autocomplete="off" spellcheck="false"
                                    placeholder="example.com"
                                    aria-invalid=move || form_error.get().is_some().then_some("true")
                                    aria-describedby="dns-name-error"
                                    prop:value=move || name.get()
                                    on:input=move |event| { form_error.set(None); name.set(event_target_value(&event)); }/>
                                <span id="dns-name-error" class="field-error" role="alert">
                                    {move || form_error.get().unwrap_or_default()}
                                </span>
                            </div>
                            <div class="field">
                                <label for="dns-type">"类型"</label>
                                <select id="dns-type" name="record_type" prop:value=move || record_type.get()
                                    on:change=move |event| record_type.set(event_target_value(&event))>
                                    <option value="A">"A"</option>
                                    <option value="AAAA">"AAAA"</option>
                                </select>
                            </div>
                            <div class="de-query-actions">
                                <button type="submit" class="button primary" id="dns-submit"
                                    disabled=move || submitting.get()>
                                    {move || if submitting.get() { "正在查询…" } else { "查询" }}
                                </button>
                            </div>
                        </form>
                    </section>
                    <div class="de-explain-grid">
                        <section data-block="answer" data-q="answer" class="panel de-answer">
                            <div class="panel-head"><h2>"答案"</h2><span class="grow"></span><EvidenceBadge evidence="observed"/></div>
                            {answer_block}
                        </section>
                        <section data-block="path" data-q="path" class="panel de-path">
                            <div class="panel-head"><h2>"查询路径"</h2><span class="grow"></span><EvidenceBadge evidence="observed"/></div>
                            {path_block}
                        </section>
                        <section data-block="failure" data-q="failure" class="panel de-failure">
                            <div class="panel-head"><h2>"失败与下一步"</h2><span class="grow"></span><EvidenceBadge evidence="observed"/></div>
                            {failure_block}
                        </section>
                        <section data-block="evidence" data-q="evidence" class="panel de-evidence">
                            <div class="panel-head"><h2>"证据"</h2><span class="grow"></span><EvidenceBadge evidence="observed"/></div>
                            {evidence_block}
                        </section>
                    </div>
            </div>
        };
        let note = view.gap_note.to_string();
        match freshness {
            Some((captured, stale)) => view! {
                <ViewPage view=view state=state evidence="observed".to_string()
                    freshness=(captured, stale) note=note>
                    {body}
                </ViewPage>
            }
            .into_view(),
            None => view! {
                <ViewPage view=view state=state evidence="observed".to_string() note=note>
                    {body}
                </ViewPage>
            }
            .into_view(),
        }
    }
}

// --- gap views: V-14, V-15, V-17 ---------------------------------------------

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

const LOCAL_SOURCES: [(&str, &str); 5] = [
    ("hosts 文件", "系统 hosts 与附加 hosts"),
    ("host-record", "配置记录"),
    ("DHCP 租约名", "设备目录 adapter"),
    ("interface-name / dynamic-host", "跟随接口当前地址"),
    ("mDNS", "固定 .local 应答"),
];

/// V-14: where a local answer comes from, what a local TTL means and whether
/// lease hostnames enter resolution — design state only.
pub fn local_view() -> impl IntoView {
    let view = view_meta::view("V-14").unwrap();
    let body = view! {
        <div class="stack de-view dns-local">
            <GapState status="设计未实现"
                note="本地名来源（hosts、租约主机名、mDNS）无 API；下方为设计态结构，数值一律未观察。".into()/>
            <div class="de-gap-first">
                <section data-block="source" data-q="source" class="panel">
                    <h2>"本地答案来源" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="stack tight" aria-label="本地名来源分类（设计态）">
                        {LOCAL_SOURCES.iter().map(|(name, note)| view! {
                            <div class="de-src-row">
                                <span class="de-src-name">
                                    <span class="mono">{*name}</span>
                                    " "
                                    <span class="meta">{*note}</span>
                                </span>
                                <span class="row">
                                    <span class="matrix-cell" data-state="unknown" aria-hidden="true">"?"</span>
                                    <span class="unobserved">"未观察"</span>
                                </span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="legend-row">
                        <span><span class="matrix-cell" data-state="unknown" aria-hidden="true">"?"</span>"进入解析：未观察"</span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "来源冲突与上游 NXDOMAIN 的本地改写规则均无 API。"
                    </span>
                </section>
                <section data-block="ttl" data-q="ttl" class="panel">
                    <h2>"本地 TTL 语义" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="stack tight" aria-label="本地 TTL 三态（设计态）">
                        <div class="de-ttl-mark">
                            <span class="mono">"0"</span>
                            <span class="meta">"下游不应缓存 ≠ 永久有效"</span>
                        </div>
                        <div class="de-ttl-mark">
                            <span class="mono">"local-ttl"</span>
                            <span class="meta">"显式秒数"</span>
                        </div>
                        <div class="de-ttl-mark">
                            <span class="mono">"租约有效期"</span>
                            <span class="meta">"随租约撤销"</span>
                        </div>
                    </div>
                    <div class="stack tight">
                        <div class="row wrap">
                            <span class="mono grow">"ReplyTTL"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="row wrap">
                            <span class="mono grow">"CacheTTL"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="row wrap">
                            <span class="mono grow">"ContributionValidity"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <div class="kv-inline">
                        <span><span class="k">"0 的含义"</span><span class="meta">"下游不应缓存"</span></span>
                        <span><span class="k">"当前值"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "TTL 三量必须独立变化；本地答案不得塞进上游缓存冒充新鲜目录状态。"
                    </span>
                </section>
                <section data-block="lease-names" data-q="lease-names" class="panel">
                    <h2>"租约主机名是否进入解析" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="step-chain" aria-label="租约名进入解析的路径（设计态）">
                        {["DHCP 租约", "目录 adapter", "本地名", "答案贡献"].iter().enumerate().map(|(index, word)| view! {
                            <span class="step-node" data-state="unknown">
                                <span class="step-mark" aria-hidden="true"></span>
                                <span>{*word}</span>
                            </span>
                            {(index < 3).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                        }).collect_view()}
                    </div>
                    <div class="stack tight">
                        <div class="de-src-row de-src-row-2">
                            <span class="mono">"租约名 → 地址"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="de-src-row de-src-row-2">
                            <span class="mono">"租约撤销 → 贡献撤销"</span>
                            <span class="meta">"设计：撤销"</span>
                        </div>
                        <div class="de-src-row de-src-row-2">
                            <span class="mono">"同名冲突"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                        <div class="de-src-row de-src-row-2">
                            <span class="mono">"目录 revision"</span>
                            <span class="unobserved">"未观察"</span>
                        </div>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "DNS 不读租约文件、不共享缓存行；租约撤销必须撤销对应贡献。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

const ZONE_ROWS: [(&str, &str); 4] = [
    ("正向前向区", "本机权威回答"),
    ("反向区", "按网段生成"),
    ("排除项", "不进入权威"),
    ("AXFR 区", "受 ACL 约束"),
];

const ACL_ROWS: [(&str, &str); 3] = [
    ("auth-peer", "显式列出的拉区来源"),
    ("auth-sec-servers", "次级服务器"),
    ("其他来源", "默认拒绝"),
];

/// V-15: authoritative zones, AXFR ACL and cache isolation — design state only.
pub fn authoritative_view() -> impl IntoView {
    let view = view_meta::view("V-15").unwrap();
    let body = view! {
        <div class="stack de-view dns-authoritative">
            <GapState status="设计未实现"
                note="权威区、AXFR ACL 与 DNSSEC 均无 API；下方为设计态结构，数值一律未观察。".into()/>
            <div class="de-gap-first">
                <section data-block="zones" data-q="zones" class="panel de-auth-zones">
                    <h2>"权威区" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="stack tight" aria-label="权威区类别（设计态）">
                        {ZONE_ROWS.iter().map(|(name, role)| view! {
                            <div class="row wrap">
                                <span class="mono grow">{*name}</span>
                                <span class="meta">{*role}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline">
                        <span><span class="k">"权威监听面"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"SOA / TTL"</span><span class="unobserved">"未观察"</span></span>
                        <span><span class="k">"DNSSEC"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "权威服务是独立运行职能，不与转发视图共享 CacheIdentity。"
                    </span>
                </section>
                <section data-block="acl" data-q="acl" class="panel de-auth-acl">
                    <h2>"AXFR ACL" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="stack tight" aria-label="AXFR 授权来源（设计态）">
                        {ACL_ROWS.iter().map(|(name, role)| view! {
                            <div class="row wrap">
                                <span class="mono">{*name}</span>
                                <span class="meta grow">{*role}</span>
                                <span class="matrix-cell" data-state="unknown" aria-hidden="true">"?"</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="legend-row">
                        <span><span class="matrix-cell" data-state="unknown" aria-hidden="true">"?"</span>"允许 AXFR：未观察"</span>
                    </div>
                    <div class="step-chain" aria-label="AXFR 授权路径（设计态）">
                        {["AXFR 请求", "授权判定", "REFUSED（终结）"].iter().enumerate().map(|(index, word)| view! {
                            <span class="step-node" data-state="unknown">
                                <span class="step-mark" aria-hidden="true"></span>
                                <span>{*word}</span>
                            </span>
                            {(index < 2).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "未授权 AXFR 必须在本职能内显式 REFUSED，不得泄漏给上游。"
                    </span>
                </section>
                <section data-block="isolation" data-q="isolation" class="panel de-auth-isolation">
                    <h2>"权威与缓存隔离" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="stack tight" aria-label="权威职能与转发缓存的隔离（设计态）">
                        <div class="de-isolation-side">
                            <span class="meta">"权威职能"</span>
                            <span class="de-isolation-word mono">"authoritative"</span>
                        </div>
                        <span class="de-isolation-bar" aria-hidden="true"></span>
                        <div class="de-isolation-side">
                            <span class="meta">"转发缓存"</span>
                            <span class="de-isolation-word mono">"cache"</span>
                        </div>
                    </div>
                    <div class="stack tight" aria-label="隔离项（设计态）">
                        {[
                            ("权威答案进入转发缓存", "不进"),
                            ("转发答案冒充权威", "不得"),
                            ("权威侧 AD 位", "无条件清零"),
                            ("共享 CacheIdentity", "不共享"),
                        ].iter().map(|(name, design)| view! {
                            <div class="row wrap">
                                <span class="grow">{*name}</span>
                                <span class="meta">{*design}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "权威数据不经缓存，也不参与答案贡献；隔离状态当前未观察。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}

const CACHE_CATEGORIES: [&str; 5] = [
    "正向命中",
    "NXDOMAIN 负缓存",
    "NODATA 负缓存",
    "serve-stale",
    "解析失败",
];

/// V-17: answer contribution projection, install watermark and per-class cache
/// hits — design state only (only aggregate counters exist on V-13).
pub fn cache_view() -> impl IntoView {
    let view = view_meta::view("V-17").unwrap();
    let body = view! {
        <div class="stack de-view dns-cache">
            <GapState status="设计未实现"
                note="答案贡献、安装 epoch 与逐项缓存命中均未观察；只存在聚合计数器。".into()/>
            <div class="de-gap-first">
                <section data-block="projection" data-q="projection" class="panel de-cache-projection">
                    <h2>"答案贡献与投影" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="step-chain" aria-label="答案贡献到转发投影（设计态）">
                        {["DNS 答案", "答案贡献", "路由投影", "安装 epoch"].iter().enumerate().map(|(index, word)| view! {
                            <span class="step-node" data-state="unknown">
                                <span class="step-mark" aria-hidden="true"></span>
                                <span>{*word}</span>
                            </span>
                            {(index < 3).then(|| view! { <span class="step-link" aria-hidden="true"></span> })}
                        }).collect_view()}
                    </div>
                    <div class="stack tight" aria-label="投影状态（设计态）">
                        {[
                            ("已安装", "地址已进入转发侧"),
                            ("未安装", "尚未投影"),
                            ("投影失败", "安装或合并失败"),
                        ].iter().map(|(name, meaning)| view! {
                            <div class="row wrap">
                                <span class="mono">{*name}</span>
                                <span class="meta grow">{*meaning}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "DNS 产出带视图与有效期的贡献；网络消费者维护投影与安装 epoch。"
                    </span>
                </section>
                <section data-block="watermark" data-q="watermark" class="panel de-cache-watermark">
                    <h2>"水位与缺口" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="de-watermark" aria-label="快照/增量水位与缺口（设计态）">
                        {["快照水位", "增量水位", "安装 epoch", "缺口数"].iter().map(|word| view! {
                            <span class="de-watermark-cell">
                                <span class="meta">{*word}</span>
                                <span class="unobserved mono">"未观察"</span>
                            </span>
                        }).collect_view()}
                    </div>
                    <div class="stack tight" aria-label="缺口类型（设计态）">
                        {["事件丢失", "重启恢复", "map 满", "陈旧贡献"].iter().map(|name| view! {
                            <div class="row wrap">
                                <span class="grow">{*name}</span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "重启不沿用旧单调时钟 expiry；快照与增量水位必须可核对。"
                    </span>
                </section>
                <section data-block="cache" data-q="cache" class="panel de-cache-class">
                    <h2>"缓存命中分类" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="de-cat-list" aria-label="逐类缓存命中（设计态）">
                        {CACHE_CATEGORIES.iter().map(|name| view! {
                            <div class="de-cat-row">
                                <span class="de-cat-name">{*name}</span>
                                <span class="bar-track grow" aria-hidden="true"><span class="bar-fill" style="width:0%"></span></span>
                                <span class="unobserved">"未观察"</span>
                            </div>
                        }).collect_view()}
                    </div>
                    <div class="kv-inline">
                        <span><span class="k">"聚合计数器"</span><span class="meta">"见 V-13：cache_hits / cache_misses"</span></span>
                        <span><span class="k">"逐项归因"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                    <span class="viz-caption" data-gap-note>
                        "逐项命中分类与缓存身份无 API；聚合命中率不等同于逐类分布。"
                    </span>
                </section>
            </div>
            <StateDesign/>
        </div>
    };
    gap_page(view, body)
}
