//! V-26 承载与协议会话 — observed aggregate session counts, traffic series and
//! the named gaps for per-session fields.
//!
//! Data: `/api/v1/proxy/status` (TCP/UDP session gauges, traffic counters,
//! proxy generation) and `/api/v1/observability/series` (sampled series with
//! declared gaps). Per-session rows, per-session processing snapshots and
//! protocol identification have no API and are shown as declared gaps.
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::fmt;
use crate::models::{ProxyStatus, SeriesResponse};
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use crate::viz::series::Sample;
use leptos::*;

const WINDOW_OPTIONS: [(&str, &str); 3] = [("300", "5m"), ("900", "15m"), ("3600", "1h")];

fn series_path(window_secs: u64) -> String {
    format!("/api/v1/observability/series?window={window_secs}")
}

fn latest(series: &SeriesResponse, key: &str) -> Option<f64> {
    series
        .points
        .iter()
        .rev()
        .find_map(|point| point.values.get(key).and_then(serde_json::Value::as_f64))
}

fn samples(series: &SeriesResponse, key: &str) -> Vec<Sample> {
    series
        .points
        .iter()
        .map(|point| Sample {
            t_ms: point.t_ms,
            value: point.values.get(key).and_then(serde_json::Value::as_f64),
        })
        .collect()
}

fn chart_gaps(series: &SeriesResponse) -> Vec<ChartGap> {
    series
        .gaps
        .iter()
        .map(|gap| ChartGap {
            start_ms: gap.start_ms,
            end_ms: gap.end_ms,
            reason: gap.reason.clone(),
        })
        .collect()
}

fn unobserved_metric(series: &SeriesResponse, key: &str) -> Option<String> {
    series
        .metrics
        .iter()
        .find(|metric| metric.key == key && metric.unobserved)
        .map(|metric| metric.reason.clone().unwrap_or_else(|| "unobserved".into()))
}

fn series_stale(series: &SeriesResponse) -> bool {
    let Some(captured) = fmt::parse_rfc3339_ms(&series.captured_at) else {
        return true;
    };
    let interval = series.sample_interval_ms.unwrap_or(5_000);
    let grace = (interval.saturating_mul(3)).max(15_000) as i64;
    api::now_ms() - captured > grace
}

fn status_word(running: bool, paused: bool) -> &'static str {
    if !running || paused {
        "已停用"
    } else {
        "运行中"
    }
}

/// The view: session gauges, session/traffic mix, processing snapshots and the
/// per-session fields this backend cannot observe.
pub fn sessions_view() -> impl IntoView {
    let view = view_meta::view("V-26").unwrap();
    let app = expect_context::<App>();
    let proxy = RwSignal::new(None::<Result<ProxyStatus, ApiFailure>>);
    let series = RwSignal::new(None::<Result<SeriesResponse, ApiFailure>>);
    let reload = RwSignal::new(0u32);
    let window = RwSignal::new("300".to_string());
    let series_loading = RwSignal::new(false);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        proxy.set(None);
        spawn_local(async move {
            let result = api::get::<ProxyStatus>("/api/v1/proxy/status").await;
            proxy.set(Some(result));
        });
    });

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let seconds = window
            .get()
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0)
            .unwrap_or(300);
        // A window switch keeps the current chart on screen and only marks the
        // trend block as refreshing; the first load (no data yet) uses the
        // page-level loading state.
        if series.get_untracked().is_none() {
            series.set(None);
        } else {
            series_loading.set(true);
        }
        spawn_local(async move {
            let result = api::get::<SeriesResponse>(&series_path(seconds)).await;
            series_loading.set(false);
            series.set(Some(result));
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    let note = view.gap_note.to_string();

    move || {
        let proxy_state = proxy.get();
        let series_state = series.get();
        match (proxy_state, series_state) {
            (Some(Err(failure)), _) => view! {
                <ViewPage view=view state="error" evidence="observed".to_string() note=note.clone()>
                    <ErrorState failure=failure retry=Some(retry)/>
                </ViewPage>
            }
            .into_view(),
            (_, Some(Err(failure))) => view! {
                <ViewPage view=view state="error" evidence="observed".to_string() note=note.clone()>
                    <ErrorState failure=failure retry=Some(retry)/>
                </ViewPage>
            }
            .into_view(),
            (Some(Ok(proxy)), Some(Ok(series))) => {
                let empty = !proxy.running && series.points.is_empty();
                let state = if empty { "empty" } else { "ready" };
                let captured = series.captured_at.clone();
                let refreshing = series_loading.get();
                let stale = series_stale(&series);
                if captured.is_empty() {
                    view! {
                        <ViewPage view=view state=state evidence="observed".to_string() note=note.clone()>
                            {ready_view(proxy, series, window, refreshing)}
                        </ViewPage>
                    }
                    .into_view()
                } else {
                    view! {
                        <ViewPage view=view state=state evidence="observed".to_string()
                            freshness=(captured, stale) note=note.clone()>
                            {ready_view(proxy, series, window, refreshing)}
                        </ViewPage>
                    }
                    .into_view()
                }
            }
            _ => view! {
                <ViewPage view=view state="loading" evidence="observed".to_string() note=note.clone()>
                    <Loading label="正在读取代理状态与会话序列"/>
                </ViewPage>
            }
            .into_view(),
        }
    }
}

fn ready_view(
    proxy: ProxyStatus,
    series: SeriesResponse,
    window: RwSignal<String>,
    refreshing: bool,
) -> impl IntoView {
    let running = proxy.running;
    let paused = proxy.paused;
    let generation = proxy.generation;
    let nodes = proxy.nodes;
    let tcp = proxy.tcp_sessions;
    let udp = proxy.udp_sessions;
    let traffic = proxy.traffic.clone();
    let probe_success = proxy.probe_success;
    let probe_failure = proxy.probe_failure;
    let no_alive = proxy.no_alive;
    let tcx_order = proxy.tcx_order.clone();
    let decisions = proxy.recent_decisions.clone();
    let decisions_evicted = proxy.decisions_evicted;
    let endpoint_cache = proxy.endpoint_cache.clone();
    let captured = series.captured_at.clone();
    let window_secs = series.window_secs.unwrap_or(300);
    let interval = series
        .sample_interval_ms
        .map(|ms| format!("{} ms", fmt::count(ms)))
        .unwrap_or_else(|| "未观察".into());
    let retention = series
        .retention_secs
        .map(fmt::duration_secs)
        .unwrap_or_else(|| "未观察".into());
    let series_gaps = series.gaps.clone();
    let sampler_not_started = series.sampler_not_started();
    let nat_unobserved = unobserved_metric(&series, "nat.sessions");
    let session_series = vec![
        ChartSeries {
            name: "TCP 会话".into(),
            samples: samples(&series, "proxy.tcp_sessions"),
        },
        ChartSeries {
            name: "UDP 会话".into(),
            samples: samples(&series, "proxy.udp_sessions"),
        },
    ];
    let traffic_series = vec![
        ChartSeries {
            name: "上传".into(),
            samples: samples(&series, "proxy.traffic_up_bytes"),
        },
        ChartSeries {
            name: "下载".into(),
            samples: samples(&series, "proxy.traffic_down_bytes"),
        },
    ];
    let traffic_gaps = chart_gaps(&series);
    let session_gaps = chart_gaps(&series);
    let up_rate = latest(&series, "proxy.traffic_up_rate_bytes_per_sec");
    let down_rate = latest(&series, "proxy.traffic_down_rate_bytes_per_sec");
    let up_bytes = traffic
        .as_ref()
        .filter(|_| running)
        .map(|value| value.upload_bytes);
    let down_bytes = traffic
        .as_ref()
        .filter(|_| running)
        .map(|value| value.download_bytes);
    let total_bytes = match (up_bytes, down_bytes) {
        (Some(up), Some(down)) => Some(up.saturating_add(down)),
        _ => None,
    };
    let up_share = match (up_bytes, total_bytes) {
        (Some(up), Some(total)) if total > 0 => Some(up as f64 / total as f64 * 100.0),
        _ => None,
    };
    let down_share = match (down_bytes, total_bytes) {
        (Some(down), Some(total)) if total > 0 => Some(down as f64 / total as f64 * 100.0),
        _ => None,
    };
    let session_total = tcp.saturating_add(udp);
    let tcp_share =
        (running && session_total > 0).then(|| tcp as f64 / session_total as f64 * 100.0);
    let udp_share =
        (running && session_total > 0).then(|| udp as f64 / session_total as f64 * 100.0);
    let mix_bars = vec![
        Bar {
            label: "TCP".into(),
            value: running.then_some(tcp as f64),
            tone: None,
        },
        Bar {
            label: "UDP".into(),
            value: running.then_some(udp as f64),
            tone: None,
        },
    ];
    let status = status_word(running, paused);
    let probe_text = match (probe_success, probe_failure) {
        (Some(ok), Some(fail)) if running => {
            format!("{} 成功 / {} 失败", fmt::count(ok), fmt::count(fail))
        }
        _ => "未观察".into(),
    };
    let tcp_text = if running {
        fmt::count(tcp)
    } else {
        "未观察".into()
    };
    let udp_text = if running {
        fmt::count(udp)
    } else {
        "未观察".into()
    };
    let nodes_text = if running {
        fmt::count(nodes)
    } else {
        "未观察".into()
    };
    let no_alive_text = if running {
        no_alive.map(fmt::count).unwrap_or_else(|| "未观察".into())
    } else {
        "未观察".into()
    };
    let generation_text = if running {
        generation.to_string()
    } else {
        "未观察".into()
    };
    let tcx_text = if running {
        tcx_order.clone().unwrap_or_else(|| "未观察".into())
    } else {
        "未观察".into()
    };
    let sessions_empty = running && tcp == 0 && udp == 0;
    let mut gap_reasons: Vec<(String, String)> = Vec::new();
    for key in [
        "proxy.tcp_sessions",
        "proxy.udp_sessions",
        "proxy.traffic_up_bytes",
        "proxy.traffic_down_bytes",
    ] {
        if let Some(reason) = series.errors.get(key).and_then(serde_json::Value::as_str) {
            gap_reasons.push((key.to_string(), reason.to_string()));
        }
    }
    for (field, reason) in series.unobserved_fields() {
        gap_reasons.push((field, reason));
    }
    let window_label = format!("窗口 {}", fmt::duration_secs(window_secs));
    let window_value = window;
    let tcp_spark: Vec<Option<f64>> = samples(&series, "proxy.tcp_sessions")
        .into_iter()
        .map(|sample| sample.value)
        .collect();
    let udp_spark: Vec<Option<f64>> = samples(&series, "proxy.udp_sessions")
        .into_iter()
        .map(|sample| sample.value)
        .collect();
    let captured_for_strip = captured.clone();
    let captured_for_kv = captured.clone();

    view! {
        <div class="stack tr-view">
            {if !running || paused {
                view! {
                    <div class="callout" data-tone="warn" data-status-text>
                        <span class="meta">
                            {if !running {
                                "代理未运行：会话计数与流量统计不适用。"
                            } else {
                                "代理已暂停：新会话不再接管。"
                            }}
                        </span>
                    </div>
                }
                .into_view()
            } else {
                view! {}.into_view()
            }}
            <div class="tr-first-screen">
                <section data-block="sessions" data-q="sessions" class="tr-sessions">
                    <h2>
                        "接管会话"
                        <span class="meta">
                            <StatusGlyph l1=status weak=Some(true)/>
                        </span>
                    </h2>
                    {if sessions_empty {
                        view! {
                            <EmptyState title="此刻没有接管的会话"
                                detail=Some("代理运行中，TCP 与 UDP 会话计数均为 0。".into())/>
                        }
                        .into_view()
                    } else {
                        view! {
                            <div class="grid kpis tr-kpis">
                                <Kpi label="TCP 会话" value=tcp_text unit=Some("个".into())
                                    data_key=Some("tcp-sessions")/>
                                <Kpi label="UDP 会话" value=udp_text unit=Some("个".into())
                                    data_key=Some("udp-sessions")/>
                            </div>
                        }
                        .into_view()
                    }}
                    <div class="tr-spark-row">
                        <div class="tr-spark">
                            <span class="meta">"TCP 趋势"</span>
                            {if tcp_spark.iter().any(|value| value.is_some()) {
                                view! { <Sparkline values=tcp_spark width=140 height=28
                                    label=Some("TCP 会话趋势".into())/> }.into_view()
                            } else {
                                view! { <span class="unobserved">"未观察"</span> }.into_view()
                            }}
                        </div>
                        <div class="tr-spark">
                            <span class="meta">"UDP 趋势"</span>
                            {if udp_spark.iter().any(|value| value.is_some()) {
                                view! { <Sparkline values=udp_spark width=140 height=28
                                    label=Some("UDP 会话趋势".into())/> }.into_view()
                            } else {
                                view! { <span class="unobserved">"未观察"</span> }.into_view()
                            }}
                        </div>
                        <span class="meta tr-window-label">{window_label.clone()}</span>
                    </div>
                    <div class="tr-strip">
                        <span class="tr-reading"><span class="meta">"节点"</span><span class="mono">{nodes_text}</span></span>
                        <span class="tr-reading"><span class="meta">"探测"</span><span class="mono">{probe_text}</span></span>
                        <span class="tr-reading"><span class="meta">"无可用节点"</span><span class="mono">{no_alive_text}</span></span>
                        <span class="tr-reading"><span class="meta">"计数时点"</span><span class="unobserved">"未观察"</span></span>
                    </div>
                </section>
                <section data-block="mix" data-q="mix" class="tr-mix">
                    <h2>"会话与流量构成"</h2>
                    <div class="tr-mix-grid">
                        <div class="tr-mix-col">
                            <span class="meta">"会话构成"</span>
                            <BarChart title="会话构成" bars=mix_bars unit=Some("个".into()) height=96
                                evidence=Some("observed".into())
                                aria_label=Some("TCP 与 UDP 会话数".into())
                                empty_label=Some("未观察".into())/>
                            <div class="tr-shares">
                                <span class="tr-share">
                                    <span class="meta">"TCP"</span>
                                    <span class="bar-track"><span class="bar-fill" style=format!("width:{:.1}%", tcp_share.unwrap_or(0.0))></span></span>
                                    <span class="mono">{tcp_share.map(fmt::percent_text).unwrap_or_else(|| "未观察".into())}</span>
                                </span>
                                <span class="tr-share">
                                    <span class="meta">"UDP"</span>
                                    <span class="bar-track"><span class="bar-fill" style=format!("width:{:.1}%", udp_share.unwrap_or(0.0))></span></span>
                                    <span class="mono">{udp_share.map(fmt::percent_text).unwrap_or_else(|| "未观察".into())}</span>
                                </span>
                            </div>
                        </div>
                        <div class="tr-mix-col">
                            <span class="meta">"隧道边界流量"</span>
                            <div class="tr-traffic-row">
                                <span class="meta">"上传"</span>
                                <span class="mono">{up_bytes.map(fmt::bytes).unwrap_or_else(|| "未观察".into())}</span>
                                <span class="meta">"下载"</span>
                                <span class="mono">{down_bytes.map(fmt::bytes).unwrap_or_else(|| "未观察".into())}</span>
                            </div>
                            <div class="tr-shares">
                                <span class="tr-share">
                                    <span class="meta">"上传"</span>
                                    <span class="bar-track"><span class="bar-fill" style=format!("width:{:.1}%", up_share.unwrap_or(0.0))></span></span>
                                    <span class="mono">{up_share.map(fmt::percent_text).unwrap_or_else(|| "未观察".into())}</span>
                                </span>
                                <span class="tr-share">
                                    <span class="meta">"下载"</span>
                                    <span class="bar-track"><span class="bar-fill" style=format!("width:{:.1}%", down_share.unwrap_or(0.0))></span></span>
                                    <span class="mono">{down_share.map(fmt::percent_text).unwrap_or_else(|| "未观察".into())}</span>
                                </span>
                            </div>
                            <div class="tr-traffic-row">
                                <span class="meta">"上传速率"</span>
                                <span class="mono">{up_rate.map(fmt::rate).unwrap_or_else(|| "未观察".into())}</span>
                                <span class="meta">"下载速率"</span>
                                <span class="mono">{down_rate.map(fmt::rate).unwrap_or_else(|| "未观察".into())}</span>
                            </div>
                        </div>
                    </div>
                </section>
                <section data-block="snapshots" data-q="snapshots" class="tr-snapshots">
                    <h2>"处理快照"</h2>
                    <div class="step-chain tr-chain" aria-label="处理快照链">
                        <span class="step-node" data-state="done">
                            <span class="step-mark" aria-hidden="true"></span>
                            <span>"配置代 " <span class="mono">{generation_text}</span></span>
                        </span>
                        <span class="step-link" aria-hidden="true"></span>
                        <span class="step-node" data-state="unknown">
                            <span class="step-mark" aria-hidden="true"></span>
                            <span>"在途快照 " <span class="unobserved">"未观察"</span></span>
                        </span>
                        <span class="step-link" aria-hidden="true"></span>
                        <span class="step-node" data-state="unknown">
                            <span class="step-mark" aria-hidden="true"></span>
                            <span>"逐会话固定 " <span class="unobserved">"未观察"</span></span>
                        </span>
                    </div>
                    <div class="kv-inline tr-snap-kv">
                        <span><span class="k">"tcx 顺序"</span><span class="mono">{tcx_text}</span></span>
                        <span><span class="k">"端点缓存"</span><span class="mono">{match &endpoint_cache { Some(cache) => format!("命中 {} · 未命中 {} · 过期 {} · 失效 {}", fmt::count(cache.hits), fmt::count(cache.misses), fmt::count(cache.expired), fmt::count(cache.invalidated)), None => "未观察".into() }}</span></span>
                        <span><span class="k">"序列观察于"</span><span class="mono">{if captured_for_kv.is_empty() { "未观察".into() } else { captured_for_kv.clone() }}</span></span>
                    </div>
                    <GapState status="尚未核查"
                        note="逐会话处理快照无 API：在途单位各自固定哪版处理链不可读，只能观察代理配置代。".into()/>
                </section>
                <section data-block="gaps" data-q="gaps" class="tr-gaps">
                    <h2>"未观察的逐会话字段"</h2>
                    <div class="tr-gap-list">
                        <div class="tr-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="tr-gap-name">"逐会话列表"</span>
                            <span class="meta" data-gap-note>"五元组、原目标与方向字节无 API（A-TRAFFIC-01）"</span>
                        </div>
                        <div class="tr-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="tr-gap-name">"协议识别"</span>
                            <span class="meta" data-gap-note>"TLS/HTTP/QUIC 元数据与识别结果无 API（D-SNIFF-01）"</span>
                        </div>
                        <div class="tr-gap-row" data-gap="true" data-gap-status="设计未实现">
                            <StatusGlyph l1="设计未实现" weak=Some(true)/>
                            <span class="tr-gap-name">"处理版本"</span>
                            <span class="meta" data-gap-note>"工作单位与协议处理版本无 API（A-LIFE-01）"</span>
                        </div>
                        <div class="tr-gap-row" data-gap="true" data-gap-status="尚未核查">
                            <StatusGlyph l1="尚未核查" weak=Some(true)/>
                            <span class="tr-gap-name">"会话计数时点"</span>
                            <span class="meta" data-gap-note>"/api/v1/proxy/status 不带 captured_at：当前计数无法标时点"</span>
                        </div>
                        {nat_unobserved.clone().map(|reason| view! {
                            <div class="tr-gap-row" data-gap="true" data-gap-status="尚未核查">
                                <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                <span class="tr-gap-name">"NAT 会话表"</span>
                                <span class="meta" data-gap-note>{reason}</span>
                            </div>
                        })}
                        {sampler_not_started.then(|| view! {
                            <div class="tr-gap-row" data-gap="true" data-gap-status="尚未核查">
                                <StatusGlyph l1="尚未核查" weak=Some(true)/>
                                <span class="tr-gap-name">"采样器"</span>
                                <span class="meta" data-gap-note>"sampler_not_started：没有历史点，趋势不补零"</span>
                            </div>
                        })}
                    </div>
                </section>
            </div>
            <section data-block="trend" class="tr-trend" aria-busy=refreshing.then_some("true")>
                <h2>"会话与流量趋势" <span class="meta">{window_label}</span>
                    {refreshing.then(|| view! { <span class="meta" data-refreshing>"正在读取…"</span> })}
                </h2>
                <div class="tr-trend-controls">
                    <Segmented label="时间窗" options=WINDOW_OPTIONS.to_vec() value=window_value/>
                    <span class="meta">"采样间隔 " <span class="mono">{interval}</span> " · 保留 " <span class="mono">{retention}</span></span>
                </div>
                <div class="viz-grid">
                    <TimeSeriesChart title="会话数" series=session_series gaps=session_gaps
                        unit="个" evidence=Some("observed".into()) height=150
                        aria_label=Some("TCP 与 UDP 会话数随时间变化".into())
                        empty_label=Some("未观察".into()) show_legend=true/>
                    <TimeSeriesChart title="隧道边界累计字节（B）" series=traffic_series gaps=traffic_gaps
                        unit="" evidence=Some("observed".into()) height=150
                        aria_label=Some("代理上传与下载累计字节随时间变化（字节）".into())
                        empty_label=Some("未观察".into()) show_legend=true/>
                </div>
                {(!series_gaps.is_empty()).then(|| view! {
                    <div class="tr-series-gaps" data-status-text>
                        <span class="meta">"采样缺口"</span>
                        <div class="tr-gap-table">
                            {series_gaps.iter().map(|gap| view! {
                                <span class="tr-gap-cell">
                                    <span class="mono">{fmt::duration_secs(((gap.end_ms - gap.start_ms).max(0) / 1000) as u64)}</span>
                                    <span class="meta">{gap.reason.clone()}</span>
                                    <span class="meta">"缺失 " {gap.missing} " 个采样"</span>
                                </span>
                            }).collect_view()}
                        </div>
                    </div>
                })}
            </section>
            <section data-block="decisions" class="tr-decisions">
                <h2>"最近接管决定" <span class="meta">{decisions.len()} " 条 · 已淘汰 " {decisions_evicted.map(fmt::count).unwrap_or_else(|| "未观察".into())} " 条"</span></h2>
                {if decisions.is_empty() {
                    view! { <EmptyState title="尚无接管决定" detail=Some("代理尚未记录任何接管决定。".into())/> }.into_view()
                } else {
                    view! {
                        <div class="table-scroll">
                            <table class="data-table" data-table>
                                <caption class="sr-only">"最近接管决定（按序号）"</caption>
                                <thead><tr>
                                    <th scope="col">"序号"</th>
                                    <th scope="col">"网络"</th>
                                    <th scope="col">"动作"</th>
                                    <th scope="col">"结果"</th>
                                    <th scope="col">"原因"</th>
                                    <th scope="col">"域名来源"</th>
                                    <th scope="col">"尝试"</th>
                                </tr></thead>
                                <tbody>
                                    {decisions.iter().map(|decision| view! {
                                        <tr data-row-key=decision.sequence.to_string()>
                                            <th scope="row" class="number">{decision.sequence}</th>
                                            <td class="mono">{decision.network.clone()}</td>
                                            <td class="mono">{decision.action.clone()}</td>
                                            <td class="mono">{decision.result.clone()}</td>
                                            <td class="mono">{decision.reason.clone().unwrap_or_else(|| "—".into())}</td>
                                            <td class="mono">{decision.domain_source.clone()}</td>
                                            <td class="number">{decision.attempts}</td>
                                        </tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }
                    .into_view()
                }}
            </section>
            {(!gap_reasons.is_empty()).then(|| view! {
                <section data-block="unobserved" class="tr-unobserved">
                    <h2>"序列未观察字段"</h2>
                    <div class="tr-gap-table">
                        {gap_reasons.iter().map(|(field, reason)| view! {
                            <span class="tr-gap-cell">
                                <span class="mono">{field.clone()}</span>
                                <span class="meta">{reason.clone()}</span>
                            </span>
                        }).collect_view()}
                    </div>
                </section>
            })}
            <div class="tr-provenance viz-caption" data-evidence-note>
                <span>"会话计数来自 /api/v1/proxy/status；趋势与流量来自 /api/v1/observability/series。"</span>
                <span>"当前计数时点未观察；序列观察于 " <span class="mono">{captured_for_strip}</span></span>
            </div>
        </div>
    }
}
