//! V-32 指标与历史, V-33 实时观测, V-34 录制与回放.
//!
//! Data: `/api/v1/observability/series?window=` (real samples, gaps and metric
//! declarations), `/api/v1/observability/stream` (SSE snapshots, with a series
//! polling fallback) and the optional `/api/v1/observability/overview` sampler
//! block. Gaps break the line; unobserved metrics are named; nothing is zero-
//! filled. V-34 is a declared gap (no recording/replay API).
use crate::api::{self, ApiFailure};
use crate::components::primitives::*;
use crate::components::viz::*;
use crate::fmt;
use crate::models::{MetricDecl, SeriesResponse, Snapshot, WireGap, WirePoint};
use crate::router::Route;
use crate::state::App;
use crate::view_meta;
use crate::views::ViewPage;
use crate::viz::layout::{TimelineEvent, TimelineRow};
use crate::viz::series::Sample;
use leptos::*;

const WINDOWS: [(&str, &str); 5] = [
    ("300", "5m"),
    ("900", "15m"),
    ("3600", "1h"),
    ("21600", "6h"),
    ("43200", "12h"),
];

fn window_label(seconds: u64) -> &'static str {
    WINDOWS
        .iter()
        .find(|(value, _)| value.parse::<u64>().ok() == Some(seconds))
        .map(|(_, label)| *label)
        .unwrap_or("自定义")
}

fn series_path(window: u64) -> String {
    format!("/api/v1/observability/series?window={window}")
}

fn is_stale(captured_at: &str, interval_ms: u64) -> bool {
    fmt::parse_rfc3339_ms(captured_at).is_some_and(|at| {
        let grace = interval_ms.saturating_mul(3).max(15_000) as i64;
        api::now_ms() - at > grace
    })
}

fn samples(points: &[WirePoint], key: &str) -> Vec<Sample> {
    points
        .iter()
        .map(|point| Sample {
            t_ms: point.t_ms,
            value: point.values.get(key).and_then(serde_json::Value::as_f64),
        })
        .collect()
}

fn chart_gaps(gaps: &[WireGap]) -> Vec<ChartGap> {
    gaps.iter()
        .map(|gap| ChartGap {
            start_ms: gap.start_ms,
            end_ms: gap.end_ms,
            reason: gap.reason.clone(),
        })
        .collect()
}

/// Human value for a metric declaration's unit.
fn unit_value(value: f64, unit: &str) -> String {
    match unit {
        "bytes" => fmt::bytes(value.max(0.0).round() as u64),
        "bytes_per_sec" => fmt::rate(value),
        "sessions" | "count" | "packets" => fmt::count(value.max(0.0).round() as u64),
        "bool" => {
            if value >= 0.5 {
                "1".into()
            } else {
                "0".into()
            }
        }
        "ratio" => format!("{value:.3}"),
        "ms" => fmt::elapsed_ms(value.max(0.0).round() as u64),
        _ => {
            if value.fract().abs() < 1e-9 {
                fmt::count(value.max(0.0).round() as u64)
            } else {
                format!("{value:.2}")
            }
        }
    }
}

fn unit_label(unit: &str) -> &'static str {
    match unit {
        "bytes" => "字节",
        "bytes_per_sec" => "字节/秒",
        "sessions" => "会话",
        "count" => "次",
        "packets" => "包",
        "bool" => "0/1",
        "ratio" => "比例",
        "ms" => "毫秒",
        _ => "值",
    }
}

fn latest(points: &[WirePoint], key: &str) -> Option<f64> {
    points
        .iter()
        .rev()
        .find_map(|point| point.values.get(key).and_then(serde_json::Value::as_f64))
}

// --- V-32 指标与历史 ---------------------------------------------------------

#[derive(Clone)]
struct MetricsData {
    series: SeriesResponse,
    overview: Option<serde_json::Value>,
    window: u64,
}

pub fn metrics_view(route: Route) -> impl IntoView {
    let view = view_meta::view("V-32").unwrap();
    let app = expect_context::<App>();
    let window = RwSignal::new(
        route
            .query_value("window")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| {
                WINDOWS
                    .iter()
                    .any(|(w, _)| w.parse::<u64>().ok() == Some(*value))
            })
            .unwrap_or(300),
    );
    let data = RwSignal::new(None::<Result<MetricsData, ApiFailure>>);
    let reload = RwSignal::new(0u32);

    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let requested = window.get();
        data.set(None);
        spawn_local(async move {
            let result = async {
                let series = api::get::<SeriesResponse>(&series_path(requested)).await?;
                let overview = api::get_value("/api/v1/observability/overview").await.ok();
                Ok(MetricsData {
                    series,
                    overview,
                    window: requested,
                })
            }
            .await;
            data.set(Some(result));
        });
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));

    move || match data.get() {
        None => view! {
            <ViewPage view=view state="loading" evidence="observed".to_string()>
                <Loading label="正在读取采样序列" rows=4/>
            </ViewPage>
        }
        .into_view(),
        Some(Err(failure)) => view! {
            <ViewPage view=view state="error" evidence="observed".to_string()>
                <ErrorState failure=failure retry=Some(retry)/>
            </ViewPage>
        }
        .into_view(),
        Some(Ok(data)) => metrics_ready(view, app, data, window, reload).into_view(),
    }
}

fn metrics_ready(
    view: &'static crate::view_meta::ViewMeta,
    app: App,
    data: MetricsData,
    window: RwSignal<u64>,
    reload: RwSignal<u32>,
) -> impl IntoView {
    let series = data.series;
    let points = series.points.clone();
    let gaps = series.gaps.clone();
    let metrics = series.metrics.clone();
    let captured = series.captured_at.clone();
    let interval_ms = series.sample_interval_ms.unwrap_or(5_000);
    let stale = is_stale(&captured, interval_ms);
    let unobserved_fields = series.unobserved_fields();
    let sampler_not_started = series.sampler_not_started();
    let sampler = data
        .overview
        .as_ref()
        .and_then(|overview| overview.get("blocks"))
        .and_then(|blocks| blocks.get("sampler"))
        .cloned();
    let sampler_persisted = sampler
        .as_ref()
        .and_then(|block| block.get("persisted"))
        .and_then(serde_json::Value::as_bool);
    let sampler_started = sampler
        .as_ref()
        .and_then(|block| block.get("started_at"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let observed_metrics: Vec<MetricDecl> = metrics
        .iter()
        .filter(|metric| {
            !metric.unobserved
                && points
                    .iter()
                    .any(|point| point.values.contains_key(&metric.key))
        })
        .cloned()
        .collect();
    let unobserved_metrics: Vec<MetricDecl> = metrics
        .iter()
        .filter(|metric| metric.unobserved)
        .cloned()
        .collect();
    let is_empty = points.is_empty();
    let state = if sampler_not_started || is_empty {
        "empty"
    } else {
        "ready"
    };
    let gap_chart = chart_gaps(&gaps);
    let window_secs = data.window;

    // Trend charts: pick a small set of representative observed series so the
    // first screen shows the shape without a wall of charts. Each chart groups
    // series with the same unit; values are never summed across units.
    let traffic: Vec<&MetricDecl> = observed_metrics
        .iter()
        .filter(|metric| metric.key.starts_with("proxy.traffic") && metric.unit == "bytes")
        .collect();
    let sessions: Vec<&MetricDecl> = observed_metrics
        .iter()
        .filter(|metric| metric.unit == "sessions" || metric.key.ends_with(".sessions"))
        .collect();
    let dhcp: Vec<&MetricDecl> = observed_metrics
        .iter()
        .filter(|metric| metric.key.starts_with("lan.dhcp."))
        .collect();
    let dns: Vec<&MetricDecl> = observed_metrics
        .iter()
        .filter(|metric| metric.key.starts_with("lan.dns."))
        .collect();
    let iface: Vec<&MetricDecl> = observed_metrics
        .iter()
        .filter(|metric| metric.key.starts_with("iface.") || metric.key.starts_with("nat."))
        .collect();
    let rate_metrics: Vec<&MetricDecl> = observed_metrics
        .iter()
        .filter(|metric| metric.unit == "bytes_per_sec")
        .collect();

    let build_series = |group: &[&MetricDecl]| -> Vec<ChartSeries> {
        group
            .iter()
            .map(|metric| ChartSeries {
                name: metric.label.clone(),
                samples: samples(&points, &metric.key),
            })
            .collect()
    };

    let first_traffic = build_series(&traffic);
    let first_sessions = build_series(&sessions);
    let first_rates = build_series(&rate_metrics);
    let first_dhcp = build_series(&dhcp);
    let first_dns = build_series(&dns);
    let first_iface = build_series(&iface);
    let has_traffic = !first_traffic.is_empty();
    let has_sessions = !first_sessions.is_empty();
    let has_rates = !first_rates.is_empty();
    let has_dhcp = !first_dhcp.is_empty();
    let has_dns = !first_dns.is_empty();
    let has_iface = !first_iface.is_empty();

    // KPI strip: at most three headline numbers (latest observed values).
    let kpi_candidates: Vec<(&'static str, String, String)> = {
        let mut rows = Vec::new();
        let pick =
            |keys: &[&str], label: &'static str, rows: &mut Vec<(&'static str, String, String)>| {
                for key in keys {
                    if let Some(decl) = metrics.iter().find(|metric| metric.key == *key)
                        && let Some(value) = latest(&points, key)
                    {
                        rows.push((
                            label,
                            unit_value(value, &decl.unit),
                            unit_label(&decl.unit).to_string(),
                        ));
                        return;
                    }
                }
            };
        pick(&["proxy.traffic_down_bytes"], "代理下载", &mut rows);
        pick(
            &["proxy.tcp_sessions", "proxy.udp_sessions"],
            "代理会话",
            &mut rows,
        );
        pick(&["lan.dns.forwarded"], "DNS 转发", &mut rows);
        rows
    };

    let window_value = RwSignal::new(window_secs.to_string());
    let on_window = Callback::new(move |value: String| {
        if let Ok(seconds) = value.parse::<u64>() {
            window.set(seconds);
            app.navigate(&format!("/observability/metrics?window={seconds}"));
        }
    });
    let refresh = Callback::new(move |_| reload.update(|value| *value += 1));

    // Coverage strip data.
    let window_text = window_label(window_secs).to_string();
    let sample_count = points.len();
    let retention = series
        .retention_secs
        .map(fmt::duration_secs)
        .unwrap_or_else(|| "未观察".into());
    let interval_text = fmt::elapsed_ms(interval_ms);
    let first_t = points.first().map(|point| point.t_ms).unwrap_or(0);
    let last_t = points.last().map(|point| point.t_ms).unwrap_or(0);
    let span_text = if sample_count > 1 {
        format!(
            "{} → {}",
            fmt::duration_secs(0),
            fmt::duration_secs(((last_t - first_t).max(0) / 1000) as u64)
        )
    } else {
        "未观察".into()
    };
    let gap_rows: Vec<Vec<String>> = gaps
        .iter()
        .map(|gap| {
            vec![
                format!(
                    "+{}",
                    fmt::duration_secs(((gap.start_ms - first_t).max(0) / 1000) as u64)
                ),
                fmt::duration_secs((((gap.end_ms - gap.start_ms).max(0)) / 1000) as u64),
                gap.reason.clone(),
                gap.missing.to_string(),
            ]
        })
        .collect();
    let timeline_rows: Vec<TimelineRow> = {
        let mut rows = Vec::new();
        if !gaps.is_empty() {
            rows.push(TimelineRow {
                id: "gaps".into(),
                label: "采样缺口".into(),
                events: gaps
                    .iter()
                    .map(|gap| TimelineEvent {
                        t_ms: gap.start_ms,
                        label: format!("{} · 缺 {} 个样本", gap.reason, gap.missing),
                        state: Some("warn".into()),
                    })
                    .collect(),
            });
        }
        rows.push(TimelineRow {
            id: "samples".into(),
            label: "样本".into(),
            events: points
                .iter()
                .take(64)
                .map(|point| TimelineEvent {
                    t_ms: point.t_ms,
                    label: "样本".into(),
                    state: Some("success".into()),
                })
                .collect(),
        });
        rows
    };
    let has_timeline = !timeline_rows.is_empty();

    // The all-metric raster: observed values across every declared metric row
    // (first 24 rows to keep the canvas readable). Missing cells stay None.
    let raster_rows: Vec<RasterRow> = metrics
        .iter()
        .take(24)
        .map(|metric| RasterRow {
            label: metric.label.clone(),
            values: points
                .iter()
                .rev()
                .take(16)
                .rev()
                .map(|point| {
                    point
                        .values
                        .get(&metric.key)
                        .and_then(serde_json::Value::as_f64)
                })
                .collect(),
        })
        .collect();
    let has_raster = !raster_rows.is_empty();

    let unobserved_rows: Vec<Vec<String>> = {
        let mut rows = Vec::new();
        for metric in &unobserved_metrics {
            rows.push(vec![
                metric.label.clone(),
                metric.key.clone(),
                metric.reason.clone().unwrap_or_else(|| "unobserved".into()),
            ]);
        }
        for (field, reason) in &unobserved_fields {
            if !rows.iter().any(|row| row[1] == *field) {
                rows.push(vec![field.clone(), field.clone(), reason.clone()]);
            }
        }
        rows
    };
    let errors_rows: Vec<Vec<String>> = series
        .errors
        .iter()
        .map(|(key, value)| vec![key.clone(), value.as_str().unwrap_or("error").to_string()])
        .collect();

    let window_control = view! {
        <Segmented label="时间窗口" options=WINDOWS.iter().map(|(_, label)| (*label, *label)).collect()
            value=window_value on_change=Some(on_window)/>
    };
    let state_attr = state;
    view! {
        <ViewPage view=view state=state_attr evidence=series.evidence.clone().unwrap_or_else(|| "observed".into())
            freshness=(captured.clone(), stale)>
            <div class="obs-toolbar">
                {window_control}
                <Button kind=ButtonKind::Secondary on_click=Some(refresh)>{crate::icons::icon("refresh", 14)}"刷新"</Button>
            </div>
            <div class="obs-kpis grid kpis" data-q="coverage">
                {kpi_candidates.iter().map(|(label, value, unit)| view! {
                    <Kpi label=label value=value.clone() unit=Some(unit.clone())/>
                }).collect_view()}
                <div class="obs-coverage">
                    <span class="stat-inline"><span class="stat-value">{window_text}</span><span class="stat-label">"窗口"</span></span>
                    <span class="stat-inline"><span class="stat-value">{sample_count}</span><span class="stat-label">"样本"</span></span>
                    <span class="stat-inline"><span class="stat-value">{interval_text}</span><span class="stat-label">"间隔"</span></span>
                    <span class="stat-inline"><span class="stat-value">{retention}</span><span class="stat-label">"保留"</span></span>
                    <span class="stat-inline">
                        <span class="stat-value">{sampler_persisted.map(|p| if p { "持久" } else { "内存" }).unwrap_or("未观察")}</span>
                        <span class="stat-label">"采样器"</span>
                    </span>
                    <span class="meta">{span_text}</span>
                </div>
            </div>
            <Show when=move || sampler_not_started fallback=|| view! {}>
                <Notice tone=Tone::Warn title=Some("采样器尚未启动".into())>
                    "没有样本；未观察不等于 0。序列重启后为空，不补零。"
                </Notice>
            </Show>
            <div class="obs-first-screen">
                <section data-block="trend" data-q="trend" class="panel obs-trend">
                    <div class="panel-head">
                        <h3>"趋势"</h3>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if has_traffic {
                        view! {
                            <TimeSeriesChart title="代理流量" series=first_traffic.clone() gaps=gap_chart.clone()
                                unit="bytes" evidence=Some("observed".into()) height=140 show_legend=true
                                aria_label=Some("代理流量随时间变化（字节）".into())
                                empty_label=Some("未观察".into())/>
                        }.into_view()
                    } else { view! { <span class="empty-inline">"没有代理流量序列"</span> }.into_view() }}

                </section>
                <section data-block="gaps" data-q="gaps" class="panel obs-gaps">
                    <div class="panel-head">
                        <h3>"缺口"</h3>
                        <span class="badge-count">{gaps.len()}</span>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if gaps.is_empty() {
                        view! { <span class="empty-inline">"窗口内没有采样缺口"</span> }.into_view()
                    } else {
                        view! {
                            <VizDataTable columns=vec!["起点", "时长", "原因", "缺失样本"] rows=gap_rows numeric=Some(vec![false, true, false, true])/>
                        }.into_view()
                    }}
                    {if has_timeline {
                        view! { <Timeline title="采样与缺口" rows=timeline_rows evidence=Some("observed".into())
                            aria_label=Some("采样样本与缺口时间线".into()) lane_height=22/> }.into_view()
                    } else { ().into_view() }}
                </section>
                <section data-block="unobserved" data-q="unobserved" class="panel obs-unobserved">
                    <div class="panel-head">
                        <h3>"未观察"</h3>
                        <span class="badge-count">{unobserved_rows.len()}</span>
                        <span class="grow"></span>
                        <EvidenceBadge evidence="observed"/>
                    </div>
                    {if unobserved_rows.is_empty() && errors_rows.is_empty() {
                        view! { <span class="empty-inline">"没有未观察字段"</span> }.into_view()
                    } else {
                        view! {
                            <div class="table-scroll scroll-x">
                                <table class="data-table compact" data-table>
                                    <caption class="sr-only">"未观察字段"</caption>
                                    <thead><tr><th scope="col">"指标"</th><th scope="col">"键"</th><th scope="col">"原因"</th></tr></thead>
                                    <tbody>
                                        {unobserved_rows.into_iter().map(|row| view! {
                                            <tr>
                                                <th scope="row">{row[0].clone()}</th>
                                                <td class="mono">{row[1].clone()}</td>
                                                <td class="mono">{row[2].clone()}</td>
                                            </tr>
                                        }).collect_view()}
                                        {errors_rows.into_iter().map(|row| view! {
                                            <tr>
                                                <th scope="row">"错误"</th>
                                                <td class="mono">{row[0].clone()}</td>
                                                <td class="mono">{row[1].clone()}</td>
                                            </tr>
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            </div>
                        }.into_view()
                    }}
                    {sampler_started.map(|started| view! { <span class="meta">"采样器启动于 " <RelativeTime at=started/></span> })}
                </section>
            </div>
            <section data-block="trend-more" class="panel">
                <div class="panel-head">
                    <h3>"更多趋势"</h3>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/>
                </div>
                <div class="obs-chart-grid">
                {has_sessions.then(|| view! {
                    <TimeSeriesChart title="代理会话" series=first_sessions.clone() gaps=gap_chart.clone()
                        unit="sessions" evidence=Some("observed".into()) height=110 show_legend=true
                        aria_label=Some("代理 TCP/UDP 会话数随时间变化".into())/>
                })}
                {has_rates.then(|| view! {
                    <TimeSeriesChart title="速率" series=first_rates.clone() gaps=gap_chart.clone()
                        unit="bytes_per_sec" evidence=Some("derived".into()) height=110 show_legend=true
                        aria_label=Some("代理流量速率（字节每秒）".into())/>
                })}
                {has_dhcp.then(|| view! {
                    <TimeSeriesChart title="DHCP 计数" series=first_dhcp.clone() gaps=gap_chart.clone()
                        unit="count" evidence=Some("observed".into()) height=110 show_legend=false
                        aria_label=Some("DHCP 计数随时间变化".into())/>
                })}
                {has_dns.then(|| view! {
                    <TimeSeriesChart title="DNS 计数" series=first_dns.clone() gaps=gap_chart.clone()
                        unit="count" evidence=Some("observed".into()) height=150 show_legend=false
                        aria_label=Some("DNS 计数随时间变化".into())/>
                })}
                {has_iface.then(|| view! {
                    <TimeSeriesChart title="接口与 NAT" series=first_iface.clone() gaps=gap_chart.clone()
                        unit="auto" evidence=Some("observed".into()) height=110 show_legend=false
                        aria_label=Some("接口字节与 NAT 计数随时间变化".into())/>
                })}
            </div>
            </section>
            <section data-block="raster" class="panel">
                <div class="panel-head">
                    <h3>"全部指标"</h3>
                    <span class="badge-count">{metrics.len()}</span>
                    <span class="grow"></span>
                    <EvidenceBadge evidence="observed"/>
                </div>
                {if has_raster {
                    view! { <MetricRaster title="指标栅格（最近 16 个样本）" rows=raster_rows
                        evidence=Some("observed".into()) height=Some(220)
                        aria_label=Some("全部已声明指标最近样本栅格，缺失为未观察".into())/> }.into_view()
                } else { view! { <span class="empty-inline">"没有指标声明"</span> }.into_view() }}
            </section>
        </ViewPage>
    }
}

// --- V-33 实时观测 -----------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum StreamState {
    Connecting,
    Streaming,
    Reconnecting(String),
    Paused,
    Polling,
    Failed(String),
}

fn stream_word(state: &StreamState) -> &'static str {
    match state {
        StreamState::Connecting => "连接中",
        StreamState::Streaming => "运行中",
        StreamState::Reconnecting(_) => "降级",
        StreamState::Paused => "已停用",
        StreamState::Polling => "降级",
        StreamState::Failed(_) => "需恢复",
    }
}

fn stream_tone(state: &StreamState) -> Tone {
    match state {
        StreamState::Streaming => Tone::Success,
        StreamState::Connecting => Tone::Info,
        StreamState::Reconnecting(_) | StreamState::Polling => Tone::Warn,
        StreamState::Paused => Tone::Neutral,
        StreamState::Failed(_) => Tone::Danger,
    }
}

#[derive(Clone)]
struct LiveData {
    snapshot: Snapshot,
    series: Option<SeriesResponse>,
}

pub fn live_view(route: Route) -> impl IntoView {
    let view = view_meta::view("V-33").unwrap();
    let app = expect_context::<App>();
    let window = RwSignal::new(
        route
            .query_value("window")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| {
                WINDOWS
                    .iter()
                    .any(|(w, _)| w.parse::<u64>().ok() == Some(*value))
            })
            .unwrap_or(300),
    );
    let data = RwSignal::new(None::<Result<LiveData, ApiFailure>>);
    let state = RwSignal::new(StreamState::Connecting);
    let paused = RwSignal::new(false);
    let events = RwSignal::new(Vec::<TimelineEvent>::new());
    let last_event_ms = RwSignal::new(None::<i64>);
    let dropped = RwSignal::new(0u64);
    let degraded = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0u32);
    // StreamHandle is an Rc<Cell<u32>>; store the Rc so the handle can be cloned
    // out of the StoredValue without requiring StreamHandle: Clone.
    let handle = StoredValue::new(None::<std::rc::Rc<std::cell::Cell<u32>>>);

    // Initial series read: supplies the trend and the snapshot fallback.
    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let requested = window.get();
        data.set(None);
        spawn_local(async move {
            let result = async {
                let series = api::get::<SeriesResponse>(&series_path(requested)).await?;
                let snapshot = snapshot_from_series(&series);
                Ok(LiveData {
                    snapshot,
                    series: Some(series),
                })
            }
            .await;
            data.set(Some(result));
        });
    });

    // Stream: EventSource while visible and not paused; a stream failure falls
    // back to polling the series. On 401 the shell's hook ends the session.
    create_effect(move |_| {
        let _ = app.epoch.get();
        let _ = reload.get();
        let requested = window.get();
        let is_paused = paused.get();
        if is_paused {
            state.set(StreamState::Paused);
            if let Some(existing) = handle.get_value() {
                existing.set(existing.get().wrapping_add(1));
            }
            return;
        }
        if let Some(existing) = handle.get_value() {
            existing.set(existing.get().wrapping_add(1));
        }
        state.set(StreamState::Connecting);
        let handle_new = api::stream_snapshots(
            requested,
            move |snapshot| {
                if paused.get_untracked() {
                    return;
                }
                let now = api::now_ms();
                last_event_ms.set(Some(now));
                if let Some(events_now) = snapshot.dropped_events {
                    dropped.set(events_now);
                }
                degraded.set(
                    snapshot
                        .source_degraded
                        .as_ref()
                        .and_then(|value| value.get("reason"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string),
                );
                events.update(|list| {
                    list.push(TimelineEvent {
                        t_ms: snapshot.t_ms_or(now),
                        label: format!("快照 #{}", snapshot.sequence.unwrap_or(0)),
                        state: Some("success".into()),
                    });
                    if list.len() > 64 {
                        list.drain(0..list.len() - 64);
                    }
                });
                let existing_series = data
                    .get_untracked()
                    .and_then(|value| value.ok())
                    .and_then(|value| value.series);
                data.set(Some(Ok(LiveData {
                    snapshot,
                    series: existing_series,
                })));
                state.set(StreamState::Streaming);
            },
            move |kind, message| match kind {
                "streaming" => state.set(StreamState::Streaming),
                "reconnecting" => state.set(StreamState::Reconnecting(
                    message.unwrap_or_else(|| "实时流断开，正在重连".into()),
                )),
                _ => state.set(StreamState::Connecting),
            },
        );
        handle.set_value(Some(handle_new.generation.clone()));
    });
    on_cleanup(move || {
        if let Some(existing) = handle.get_value() {
            existing.set(existing.get().wrapping_add(1));
        }
    });

    let retry = Callback::new(move |_| reload.update(|value| *value += 1));
    let toggle_pause = Callback::new(move |_| paused.update(|value| *value = !*value));
    let window_value = RwSignal::new(window.get_untracked().to_string());
    let on_window = Callback::new(move |value: String| {
        if let Ok(seconds) = value.parse::<u64>() {
            window.set(seconds);
            app.navigate(&format!("/observability/live?window={seconds}"));
        }
    });

    move || {
        let toolbar = view! {
            <div class="obs-toolbar">
                <Segmented label="时间窗口" options=WINDOWS.iter().map(|(_, label)| (*label, *label)).collect()
                    value=window_value on_change=Some(on_window)/>
                <Button kind=ButtonKind::Secondary on_click=Some(toggle_pause)>
                    {move || if paused.get() { "继续" } else { "暂停" }}
                </Button>
                <Button kind=ButtonKind::Secondary on_click=Some(retry)>{crate::icons::icon("refresh", 14)}"刷新"</Button>
            </div>
        };
        match data.get() {
            None => view! {
                <ViewPage view=view state="loading" evidence="observed".to_string()>
                    {toolbar.clone()}
                    <Loading label="正在连接实时观测" rows=3/>
                </ViewPage>
            }
            .into_view(),
            Some(Err(failure)) => view! {
                <ViewPage view=view state="error" evidence="observed".to_string()>
                    {toolbar.clone()}
                    <ErrorState failure=failure retry=Some(retry)/>
                </ViewPage>
            }
            .into_view(),
            Some(Ok(data)) => {
                let snapshot = data.snapshot;
                let series = data.series;
                let captured = snapshot.captured_at.clone().unwrap_or_default();
                let age_ms = snapshot.age_ms.unwrap_or(0);
                let stale = snapshot.stale.unwrap_or(false) || age_ms > 15_000;
                let values = snapshot.values.clone();
                let unobserved_rows: Vec<(String, String)> = snapshot
                    .unobserved
                    .iter()
                    .filter_map(|item| {
                        let field = item.get("field").and_then(serde_json::Value::as_str)?;
                        let reason = item.get("reason").and_then(serde_json::Value::as_str).unwrap_or("unobserved");
                        Some((field.to_string(), reason.to_string()))
                    })
                    .collect();
                let snapshot_rows: Vec<Vec<String>> = values
                    .iter()
                    .map(|(key, value)| {
                        vec![key.clone(), value.as_f64().map(|number| format!("{number}")).unwrap_or_else(|| "未观察".into())]
                    })
                    .collect();
                let bar_rows: Vec<Bar> = values
                    .iter()
                    .filter_map(|(key, value)| value.as_f64().map(|number| (key.clone(), number)))
                    .filter(|(key, _)| key.contains("sessions") || key.contains("procs") || key.contains("forwarded"))
                    .map(|(key, number)| Bar { label: key.clone(), value: Some(number), tone: None })
                    .collect();
                let has_bar = !bar_rows.is_empty();
                let captured_for_header = captured.clone();
                let timeline_rows: Vec<TimelineRow> = {
                    let events_now = events.get();
                    if events_now.is_empty() {
                        Vec::new()
                    } else {
                        vec![TimelineRow { id: "events".into(), label: "快照事件".into(), events: events_now }]
                    }
                };
                let has_timeline = !timeline_rows.is_empty();
                let event_count = events.get().len();
                let last_ms = last_event_ms.get();
                let dropped_count = dropped.get();
                let degraded_reason = degraded.get();
                let state_now = state.get();
                let state_word_now = stream_word(&state_now);
                let series_unobserved: Vec<(String, String)> = series
                    .as_ref()
                    .map(|series| series.unobserved_fields())
                    .unwrap_or_default();
                let state_attr = if values.is_empty() && unobserved_rows.is_empty() { "empty" } else { "ready" };
                let empty_state = values.is_empty() && unobserved_rows.is_empty();
                let empty_label = series.as_ref().filter(|s| s.sampler_not_started()).map(|_| "采样器尚未启动：没有快照，未观察不等于 0".to_string());
                view! {
                    <ViewPage view=view state=state_attr evidence="observed".to_string()
                        freshness=(captured_for_header, stale)>
                        {toolbar.clone()}
                        <div class="obs-live-strip">
                            <StatusGlyph l1=state_word_now weak=Some(false)/>
                            <Chip tone=stream_tone(&state_now)>{state_word_now}</Chip>
                            {last_ms.map(|ms| view! { <span class="meta">"最近事件 " {fmt::relative_age(api::now_ms(), ms)}</span> })}
                            <span class="meta">"年龄 " {fmt::elapsed_ms(age_ms)}</span>
                            {dropped_count.gt(&0).then(|| view! { <Chip tone=Tone::Warn>{format!("丢事件 {dropped_count}")}</Chip> })}
                            {degraded_reason.clone().map(|reason| view! { <Chip tone=Tone::Warn>{format!("源降级 {reason}")}</Chip> })}
                            <span class="grow"></span>
                            <span class="meta">"事件 " {event_count}</span>
                        </div>
                        {empty_state.then(|| view! {
                            <EmptyState title="没有可显示的实时快照"
                                detail=empty_label.clone().or_else(|| Some("流尚未送来快照；未观察不等于 0。".into()))/>
                        })}
                        <div class="obs-first-screen obs-live-grid">
                            <section data-block="live" data-q="live" class="panel obs-trend">
                                <div class="panel-head">
                                    <h3>"当前值"</h3>
                                    <span class="grow"></span>
                                    <EvidenceBadge evidence="observed"/>
                                </div>
                                {if has_bar {
                                    view! { <BarChart title="会话与转发" bars=bar_rows height=100
                                        evidence=Some("observed".into())
                                        aria_label=Some("快照中的会话与转发计数".into())/> }.into_view()
                                } else { view! { <span class="empty-inline">"没有可绘制的数值"</span> }.into_view() }}

                            </section>
                            <section data-block="freshness" data-q="freshness" class="panel">
                                <div class="panel-head">
                                    <h3>"新鲜度"</h3>
                                    <span class="grow"></span>
                                    <EvidenceBadge evidence="observed"/>
                                </div>
                                <KeyValue rows=vec![
                                    ("流状态", state_word_now.to_string()),
                                    ("快照时间", captured.clone()),
                                    ("年龄", fmt::elapsed_ms(age_ms)),
                                    ("过期", if stale { "是".into() } else { "否".into() }),
                                    ("最近事件", last_ms.map(|ms| fmt::relative_age(api::now_ms(), ms)).unwrap_or_else(|| "未观察".into())),
                                    ("丢事件", dropped_count.to_string()),
                                ]/>
                            </section>
<section data-block="errors" data-q="errors" class="panel">
                            <div class="panel-head">
                                <h3>"未观察与错误"</h3>
                                <span class="badge-count">{unobserved_rows.len() + series_unobserved.len()}</span>
                                <span class="grow"></span>
                                <EvidenceBadge evidence="observed"/>
                            </div>
                            {if unobserved_rows.is_empty() && series_unobserved.is_empty() {
                                view! { <span class="empty-inline">"没有未观察字段"</span> }.into_view()
                            } else {
                                view! {
                                    <div class="table-scroll scroll-x">
                                        <table class="data-table compact" data-table>
                                            <caption class="sr-only">"实时快照的未观察字段"</caption>
                                            <thead><tr><th scope="col">"字段"</th><th scope="col">"原因"</th></tr></thead>
                                            <tbody>
                                                {unobserved_rows.into_iter().map(|(field, reason)| view! {
                                                    <tr><th scope="row" class="mono">{field}</th><td class="mono">{reason}</td></tr>
                                                }).collect_view()}
                                                {series_unobserved.into_iter().map(|(field, reason)| view! {
                                                    <tr><th scope="row" class="mono">{field}</th><td class="mono">{reason}</td></tr>
                                                }).collect_view()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_view()
                            }}
                        </section>
                        <section data-block="events" data-q="events" class="panel">
                            <div class="panel-head">
                                <h3>"事件时间线"</h3>
                                <span class="badge-count">{event_count}</span>
                                <span class="grow"></span>
                                <EvidenceBadge evidence="observed"/>
                            </div>
                            {if has_timeline {
                                view! { <Timeline title="收到的快照" rows=timeline_rows evidence=Some("observed".into())
                                    aria_label=Some("本次会话收到的快照事件时间线".into()) lane_height=22/> }.into_view()
                            } else { view! { <span class="empty-inline">"尚未收到事件"</span> }.into_view() }}
                            <VizDataTable columns=vec!["键", "值"] rows=snapshot_rows numeric=Some(vec![false, true])/>
                        </section>
                                            </div>
                        </ViewPage>
                }
            }.into_view(),
        }
    }
}

fn snapshot_from_series(series: &SeriesResponse) -> Snapshot {
    let point = series.points.last();
    let captured_at = point
        .and_then(|point| point.captured_at.clone())
        .or_else(|| (!series.captured_at.is_empty()).then(|| series.captured_at.clone()));
    let mut unobserved = Vec::new();
    for metric in &series.metrics {
        if metric.unobserved {
            unobserved.push(serde_json::json!({"field": metric.key, "reason": metric.reason.clone().unwrap_or_else(|| "unobserved".into())}));
        }
    }
    for (field, reason) in series.unobserved_fields() {
        unobserved.push(serde_json::json!({"field": field, "reason": reason}));
    }
    Snapshot {
        schema_version: series.schema_version,
        id: None,
        sequence: None,
        captured_at,
        age_ms: fmt::parse_rfc3339_ms(&series.captured_at)
            .map(|at| (api::now_ms() - at).max(0) as u64),
        stale: None,
        values: point.map(|point| point.values.clone()).unwrap_or_default(),
        unobserved,
        dropped_events: None,
        source_degraded: None,
    }
}

trait SnapshotTime {
    fn t_ms_or(&self, fallback: i64) -> i64;
}

impl SnapshotTime for Snapshot {
    fn t_ms_or(&self, fallback: i64) -> i64 {
        self.captured_at
            .as_deref()
            .and_then(fmt::parse_rfc3339_ms)
            .unwrap_or(fallback)
    }
}

// --- V-34 录制与回放 ---------------------------------------------------------

pub fn recording_view() -> impl IntoView {
    let view = view_meta::view("V-34").unwrap();
    let _app = expect_context::<App>();
    let note = view.gap_note.to_string();
    view! {
        <ViewPage view=view state="gap" evidence="illustrative".to_string() note=note>
            <div class="stack obs-recording">
                <GapState status="设计未实现"
                    note="录制、封口与回放均无 API；下方为设计态结构，数值一律未观察。".into()/>
                <div class="obs-first-screen">
                    <section data-block="sealing" data-q="sealing">
                        <h2>"封口状态" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="step-chain" aria-label="录制封口状态机（设计态）">
                            {["录制中", "封口中", "已封口", "封口不完整", "中断"].iter().enumerate().map(|(index, word)| view! {
                                <span class="step-node" data-state="unknown" data-index=index>
                                    <span class="step-mark" aria-hidden="true"></span>
                                    <span>{*word}</span>
                                </span>
                                { (index < 4).then(|| view! { <span class="step-link" aria-hidden="true"></span> }) }
                            }).collect_view()}
                        </div>
                        <KeyValue rows=vec![
                            ("录制 id", "未观察".into()),
                            ("开始时间", "未观察".into()),
                            ("封口时间", "未观察".into()),
                            ("缺口数", "未观察".into()),
                        ]/>
                    </section>
                    <section data-block="gaps" data-q="gaps">
                        <h2>"缺口清单" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="table-scroll scroll-x">
                            <table class="data-table compact" data-table>
                                <caption class="sr-only">"录制缺口分类（设计态）"</caption>
                                <thead><tr><th scope="col">"类别"</th><th scope="col">"含义"</th><th scope="col">"数量"</th></tr></thead>
                                <tbody>
                                    {[
                                        ("录制中断", "录制进程停止或崩溃"),
                                        ("时钟跳变", "时间源前后跳变"),
                                        ("订阅滞后", "采样订阅落后于保留窗口"),
                                        ("未观察字段", "字段在当时未被观察"),
                                    ].iter().map(|(kind, meaning)| view! {
                                        <tr><th scope="row">{*kind}</th><td>{*meaning}</td><td class="number unobserved">"未观察"</td></tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    </section>
                    <section data-block="replay" data-q="replay">
                        <h2>"回放能力" <EvidenceBadge evidence="illustrative"/></h2>
                        <div class="stack">
                            {[
                                ("确定性回放", "同一录制 + 同一版本 → 同一结论"),
                                ("近似回放", "依赖外部状态，只能近似"),
                                ("不可复现", "缺少必要证据，明确不可复现"),
                            ].iter().map(|(kind, meaning)| view! {
                                <div class="callout" data-tone="info">
                                    <div class="stack tight">
                                        <strong>{*kind}</strong>
                                        <span class="meta">{*meaning}</span>
                                        <span class="unobserved">"状态：未观察"</span>
                                    </div>
                                </div>
                            }).collect_view()}
                        </div>
                    </section>
                </div>
                <section data-block="state-design">
                    <h2>"状态设计" <EvidenceBadge evidence="illustrative"/></h2>
                    <div class="gap-state-grid">
                        <div class="gap-state-card" data-state-preview="loading">
                            <Loading label="正在读取" rows=2/>
                        </div>
                        <div class="gap-state-card" data-state-preview="error">
                            <ErrorState failure=ApiFailure {
                                status: Some(503),
                                kind: Some("design_preview".into()),
                                stage: Some("view_load".into()),
                                message: "录制不可用时的错误态设计：具名 kind/stage、下一步与重试。".into(),
                                ..ApiFailure::default()
                            } retry=None/>
                        </div>
                        <div class="gap-state-card" data-state-preview="empty">
                            <EmptyState title="没有录制" detail=Some("真实空与未观察分开呈现。".into())/>
                        </div>
                    </div>
                </section>
            </div>
        </ViewPage>
    }
}
