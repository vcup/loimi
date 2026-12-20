//! Time-series chart: Canvas 2D line/area chart with gap shading, hover readout
//! and a one-step data table. Multiple series share one time axis.
use crate::components::viz::{
    ChartTheme, VizDataTable, VizFrame, canvas_metrics, observe_resize, prepare_2d,
};
use crate::viz::scale::{Domain, time_ticks};
use crate::viz::series::{Sample, segments};
use leptos::*;

#[derive(Clone, Debug, PartialEq)]
pub struct ChartSeries {
    pub name: String,
    /// Observed samples in time order; `None` value = not observed (line break).
    pub samples: Vec<Sample>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChartGap {
    pub start_ms: i64,
    pub end_ms: i64,
    pub reason: String,
}

#[component]
pub fn TimeSeriesChart(
    title: &'static str,
    series: Vec<ChartSeries>,
    #[prop(optional_no_strip)] gaps: Vec<ChartGap>,
    #[prop(default = "auto")] unit: &'static str,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(default = 220)] height: u32,
    #[prop(optional_no_strip)] empty_label: Option<String>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    #[prop(default = false)] show_legend: bool,
    #[prop(optional_no_strip)] readout_signal: Option<RwSignal<String>>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let theme = RwSignal::new(ChartTheme::read());
    let hover = RwSignal::new(None::<usize>);
    let readout = RwSignal::new(String::new());
    let series = store_value(series);
    let gaps = store_value(gaps);
    let aria_label = aria_label.unwrap_or_else(|| title.to_string());
    let has_data = series.with_value(|series| {
        series
            .iter()
            .any(|line| line.samples.iter().any(|s| s.value.is_some()))
    });
    let empty_label = empty_label.unwrap_or_else(|| "未观察".into());

    // Theme changes repaint: watch the shared theme signal.
    let app = use_context::<crate::state::App>();
    create_effect(move |_| {
        if let Some(app) = app {
            let _ = app.theme.get();
        }
        theme.set(ChartTheme::read());
        generation.update(|value| *value = value.wrapping_add(1));
    });

    let draw = move || {
        let _ = generation.get();
        let _ = theme.get();
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let (width, height_px, dpr) = canvas_metrics(&canvas_element, height as f64);
        let Some(context) = prepare_2d(&canvas_element, width, height_px, dpr) else {
            return;
        };
        let palette = theme.get_untracked();
        let line_list = series.get_value();
        let gap_list = gaps.get_value();
        let left = 52.0;
        let right = 12.0;
        let top = 12.0;
        let bottom = 26.0;
        let plot_w = (width - left - right).max(10.0);
        let plot_h = (height_px - top - bottom).max(10.0);

        // Domain from all observed samples.
        let mut min_t = i64::MAX;
        let mut max_t = i64::MIN;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for line in &line_list {
            for sample in &line.samples {
                min_t = min_t.min(sample.t_ms);
                max_t = max_t.max(sample.t_ms);
                if let Some(value) = sample.value
                    && value.is_finite()
                {
                    min_v = min_v.min(value);
                    max_v = max_v.max(value);
                }
            }
        }
        if min_t == i64::MAX || !min_v.is_finite() {
            return;
        }
        if max_t == min_t {
            max_t = min_t + 1000;
        }
        let value_domain = Domain {
            min: min_v,
            max: max_v,
        }
        .nice(4);
        let (domain, _step) = value_domain;

        let x_of = |t: i64| left + ((t - min_t) as f64 / (max_t - min_t) as f64) * plot_w;
        let y_of = |v: f64| top + (1.0 - domain.map(v, 0.0, 1.0)) * plot_h;

        let _ = context.set_fill_style_str(&palette.card);
        let _ = context.fill_rect(0.0, 0.0, width, height_px);

        // Horizontal grid + y labels.
        let grid_step = crate::viz::scale::nice_step(domain.max - domain.min, 4);
        let y_ticks = crate::viz::scale::ticks(domain, grid_step);
        let _ = context.set_font(&format!("11px {}", palette.font_mono));
        let _ = context.set_text_align("right");
        let _ = context.set_text_baseline("middle");
        for tick in &y_ticks {
            let y = y_of(*tick);
            let _ = context.set_stroke_style_str(&palette.grid);
            let _ = context.set_line_width(1.0);
            let _ = context.begin_path();
            let _ = context.move_to(left, y);
            let _ = context.line_to(left + plot_w, y);
            let _ = context.stroke();
            let _ = context.set_fill_style_str(&palette.axis_text);
            let _ = context.fill_text(&format_tick(*tick), left - 6.0, y);
        }

        // Time ticks + x labels.
        let x_ticks = time_ticks(min_t, max_t, 5);
        let _ = context.set_text_align("center");
        let _ = context.set_text_baseline("top");
        for tick in &x_ticks {
            let x = x_of(*tick);
            let _ = context.set_stroke_style_str(&palette.grid);
            let _ = context.begin_path();
            let _ = context.move_to(x, top);
            let _ = context.line_to(x, top + plot_h);
            let _ = context.stroke();
            let _ = context.set_fill_style_str(&palette.axis_text);
            let _ = context.fill_text(&format_time(*tick), x, top + plot_h + 6.0);
        }

        // Gap shading.
        for gap in &gap_list {
            let x0 = x_of(gap.start_ms.max(min_t));
            let x1 = x_of(gap.end_ms.min(max_t));
            let _ = context.set_fill_style_str(&palette.gap);
            let _ = context.set_global_alpha(0.55);
            let _ = context.fill_rect(x0, top, (x1 - x0).max(1.0), plot_h);
            let _ = context.set_global_alpha(1.0);
            let _ = context.set_stroke_style_str(&palette.axis_text);
            let _ = context.set_line_width(1.0);
            let _ = context.set_line_dash(&js_sys::Array::of2(&4.into(), &4.into()));
            let _ = context.begin_path();
            let _ = context.move_to(x0, top);
            let _ = context.line_to(x0, top + plot_h);
            let _ = context.stroke();
            let _ = context.set_line_dash(&js_sys::Array::new());
        }

        // Series lines: each segment is drawn independently; no line crosses a gap.
        for (index, line) in line_list.iter().enumerate() {
            let colour = palette.color(index);
            let sample_vec = line.samples.clone();
            let gap_vec: Vec<crate::viz::series::Gap> = gap_list
                .iter()
                .map(|gap| crate::viz::series::Gap {
                    start_ms: gap.start_ms,
                    end_ms: gap.end_ms,
                    reason: gap.reason.clone(),
                    missing: Vec::new(),
                })
                .collect();
            let parts = segments(&sample_vec, &gap_vec);
            let _ = context.set_stroke_style_str(&colour);
            let _ = context.set_line_width(2.0);
            let _ = context.set_line_dash(&js_sys::Array::new());
            for part in parts {
                if part.points.len() == 1 {
                    let sample = part.points[0];
                    if let Some(value) = sample.value {
                        let _ = context.set_fill_style_str(&colour);
                        let _ = context.begin_path();
                        let _ = context.arc(
                            x_of(sample.t_ms),
                            y_of(value),
                            2.5,
                            0.0,
                            std::f64::consts::TAU,
                        );
                        let _ = context.fill();
                    }
                    continue;
                }
                let _ = context.begin_path();
                let mut started = false;
                for sample in &part.points {
                    let Some(value) = sample.value else { continue };
                    let x = x_of(sample.t_ms);
                    let y = y_of(value);
                    if started {
                        let _ = context.line_to(x, y);
                    } else {
                        let _ = context.move_to(x, y);
                        started = true;
                    }
                }
                let _ = context.stroke();
            }
        }

        // Hover crosshair.
        if let Some(index) = hover.get()
            && let Some(first) = line_list.first()
            && let Some(sample) = first.samples.get(index)
        {
            let x = x_of(sample.t_ms);
            let _ = context.set_stroke_style_str(&palette.axis);
            let _ = context.set_line_width(1.0);
            let _ = context.begin_path();
            let _ = context.move_to(x, top);
            let _ = context.line_to(x, top + plot_h);
            let _ = context.stroke();
            for (series_index, line) in line_list.iter().enumerate() {
                if let Some(sample) = line.samples.get(index)
                    && let Some(value) = sample.value
                {
                    let _ = context.set_fill_style_str(&palette.color(series_index));
                    let _ = context.begin_path();
                    let _ = context.arc(x, y_of(value), 4.0, 0.0, std::f64::consts::TAU);
                    let _ = context.fill();
                }
            }
        }
    };

    create_effect(move |_| {
        draw();
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });
    // Publish readout text to the parent when it asks for a signal.
    create_effect(move |_| {
        if let Some(signal) = readout_signal {
            signal.set(readout.get());
        }
    });

    let on_move = move |event: web_sys::MouseEvent| {
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let rect = canvas_element.get_bounding_client_rect();
        let x = event.client_x() as f64 - rect.left();
        let width = rect.width().max(1.0);
        let left = 52.0;
        let right = 12.0;
        let plot_w = (width - left - right).max(10.0);
        let fraction = ((x - left) / plot_w).clamp(0.0, 1.0);
        let line_list = series.get_value();
        let Some(first) = line_list.first() else {
            return;
        };
        if first.samples.is_empty() {
            return;
        }
        let min_t = first.samples.first().map(|s| s.t_ms).unwrap_or(0);
        let max_t = first.samples.last().map(|s| s.t_ms).unwrap_or(1);
        let target = min_t + ((max_t - min_t) as f64 * fraction) as i64;
        let index = first
            .samples
            .iter()
            .enumerate()
            .min_by_key(|(_, sample)| (sample.t_ms - target).abs())
            .map(|(index, _)| index)
            .unwrap_or(0);
        hover.set(Some(index));
        let stamp = first
            .samples
            .get(index)
            .map(|sample| sample.t_ms)
            .unwrap_or(0);
        let mut text = format_time_full(stamp);
        for line in &line_list {
            if let Some(sample) = line.samples.get(index) {
                let value = match sample.value {
                    Some(value) => format!("{} {}", format_tick(value), unit),
                    None => "未观察".to_string(),
                };
                text.push_str(&format!(" · {} {}", line.name, value));
            }
        }
        readout.set(text);
    };

    let legend_items: Vec<(String, String)> = series.with_value(|series| {
        series
            .iter()
            .enumerate()
            .map(|(index, line)| (line.name.clone(), theme.get().color(index)))
            .collect()
    });
    let table_rows: Vec<Vec<String>> = {
        let line_list = series.get_value();
        let mut rows = Vec::new();
        if let Some(first) = line_list.first() {
            for (index, sample) in first.samples.iter().enumerate() {
                let mut row = vec![format_time_full(sample.t_ms)];
                for line in &line_list {
                    row.push(
                        line.samples
                            .get(index)
                            .and_then(|s| s.value)
                            .map(format_tick)
                            .unwrap_or_else(|| "未观察".into()),
                    );
                }
                rows.push(row);
            }
            rows.reverse();
            rows.truncate(200);
        }
        rows
    };
    let table_columns = {
        let mut columns = vec!["时间"];
        for line in series.with_value(|series| series.clone()) {
            let _ = line;
        }
        let names: Vec<String> =
            series.with_value(|series| series.iter().map(|line| line.name.clone()).collect());
        let _ = names;
        columns.extend(["值1"]);
        columns
    };
    let _ = table_columns;

    let table_columns: Vec<&'static str> = {
        let mut columns = vec!["时间"];
        let count = series.with_value(|series| series.len());
        for index in 0..count {
            columns.push(match index {
                0 => "序列 A",
                1 => "序列 B",
                2 => "序列 C",
                3 => "序列 D",
                _ => "序列",
            });
        }
        columns
    };
    let legend_view = show_legend.then(|| {
        let items = legend_items.clone();
        view! {
            {items.into_iter().map(|(name, colour)| view! {
                <span class="viz-legend-item">
                    <span class="viz-swatch" style=format!("background:{colour}")></span>
                    <span>{name}</span>
                </span>
            }).collect_view()}
        }
        .into_view()
    });
    let empty_text = if has_data {
        None
    } else {
        Some(empty_label.clone())
    };
    let data_table = view! { <VizDataTable columns=table_columns rows=table_rows/> };
    let readout_signal: Signal<String> = readout.into();
    view! {
        <VizFrame title=title evidence=evidence legend=legend_view
                  readout=Some(readout_signal)
                  data_table=Some(data_table.into_view())
                  empty=empty_text
                  caption=None>
            <canvas data-chart="series" role="img" aria-label=aria_label tabindex="0"
                    node_ref=canvas style=format!("width:100%;height:{height}px")
                    on:mousemove=on_move
                    on:mouseleave=move |_| { hover.set(None); readout.set(String::new()); }
                    on:keydown=move |event: web_sys::KeyboardEvent| {
                        let line_list = series.get_value();
                        let Some(first) = line_list.first() else { return };
                        let len = first.samples.len();
                        if len == 0 { return; }
                        let current = hover.get().unwrap_or(0);
                        match event.key().as_str() {
                            "ArrowRight" => { event.prevent_default(); let next = (current + 1).min(len - 1); hover.set(Some(next)); update_readout(&line_list, next, unit, &readout); }
                            "ArrowLeft" => { event.prevent_default(); let next = current.saturating_sub(1); hover.set(Some(next)); update_readout(&line_list, next, unit, &readout); }
                            "Home" => { event.prevent_default(); hover.set(Some(0)); update_readout(&line_list, 0, unit, &readout); }
                            "End" => { event.prevent_default(); hover.set(Some(len - 1)); update_readout(&line_list, len - 1, unit, &readout); }
                            _ => {}
                        }
                    }
            ></canvas>
        </VizFrame>
    }
}

fn update_readout(lines: &[ChartSeries], index: usize, unit: &str, readout: &RwSignal<String>) {
    let stamp = lines
        .first()
        .and_then(|line| line.samples.get(index))
        .map(|sample| sample.t_ms)
        .unwrap_or(0);
    let mut text = format_time_full(stamp);
    for line in lines {
        if let Some(sample) = line.samples.get(index) {
            let value = match sample.value {
                Some(value) => format!("{} {}", format_tick(value), unit),
                None => "未观察".into(),
            };
            text.push_str(&format!(" · {} {}", line.name, value));
        }
    }
    readout.set(text);
}

fn format_tick(value: f64) -> String {
    if value.abs() >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value.abs() >= 1000.0 {
        format!("{:.1}k", value / 1000.0)
    } else if value.fract().abs() < 1e-9 {
        format!("{value:.0}")
    } else if value.abs() < 1.0 {
        format!("{value:.2}")
    } else {
        format!("{value:.1}")
    }
}

fn format_time(ms: i64) -> String {
    let seconds = ms.div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
}

fn format_time_full(ms: i64) -> String {
    let seconds = ms.div_euclid(1000).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}
