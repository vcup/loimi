//! Timeline: lanes of events along a shared time axis, drawn on Canvas 2D.
use crate::components::viz::{
    ChartTheme, VizDataTable, VizFrame, canvas_metrics, observe_resize, prepare_2d,
};
use crate::viz::layout::{TimelineRow, time_fraction, timeline_span};
use leptos::*;

#[component]
pub fn Timeline(
    title: &'static str,
    rows: Vec<TimelineRow>,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    #[prop(default = 28)] lane_height: u32,
    #[prop(optional_no_strip)] empty_label: Option<String>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let theme = RwSignal::new(ChartTheme::read());
    let rows = store_value(rows);
    let aria_label = aria_label.unwrap_or_else(|| title.to_string());
    let empty_label = empty_label.unwrap_or_else(|| "暂无事件".into());
    let has_data = rows.with_value(|rows| rows.iter().any(|row| !row.events.is_empty()));
    let height = move || {
        let count = rows.with_value(|rows| rows.len());
        ((count.max(1) as u32) * (lane_height + 6) + 32).max(72)
    };

    create_effect(move |_| {
        let _ = generation.get();
        let _ = theme.get();
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let (width, height_px, dpr) = canvas_metrics(&canvas_element, height() as f64);
        let Some(context) = prepare_2d(&canvas_element, width, height_px, dpr) else {
            return;
        };
        let palette = theme.get_untracked();
        let lane_list = rows.get_value();
        let _ = context.set_fill_style_str(&palette.card);
        let _ = context.fill_rect(0.0, 0.0, width, height_px);
        let Some((start, end)) = timeline_span(&lane_list) else {
            return;
        };
        let label_w = 120.0f64.min(width * 0.35);
        let plot_w = (width - label_w - 16.0).max(10.0);
        let _ = context.set_font(&format!("11px {}", palette.font_mono));
        let _ = context.set_text_baseline("middle");
        let _ = context.set_text_align("right");
        for (index, row) in lane_list.iter().enumerate() {
            let y = 16.0 + index as f64 * (lane_height as f64 + 6.0) + lane_height as f64 / 2.0;
            let _ = context.set_fill_style_str(&palette.axis_text);
            let _ = context.fill_text(&crate::fmt::short_id(&row.label, 16), label_w - 8.0, y);
            let _ = context.set_stroke_style_str(&palette.grid);
            let _ = context.set_line_width(1.0);
            let _ = context.begin_path();
            let _ = context.move_to(label_w, y);
            let _ = context.line_to(label_w + plot_w, y);
            let _ = context.stroke();
            for event in &row.events {
                if let Some(fraction) = time_fraction(event.t_ms, start, end) {
                    let x = label_w + fraction * plot_w;
                    let colour = match event.state.as_deref() {
                        Some("danger") => palette.status_danger.clone(),
                        Some("warn") => palette.status_warn.clone(),
                        Some("success") => palette.status_success.clone(),
                        _ => palette.accent.clone(),
                    };
                    let _ = context.set_fill_style_str(&colour);
                    let _ = context.begin_path();
                    let _ = context.arc(x, y, 4.0, 0.0, std::f64::consts::TAU);
                    let _ = context.fill();
                }
            }
        }
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });
    let table_rows: Vec<Vec<String>> = rows.with_value(|rows| {
        rows.iter()
            .flat_map(|row| {
                row.events.iter().map(move |event| {
                    vec![
                        row.label.clone(),
                        format_time_full(event.t_ms),
                        event.label.clone(),
                    ]
                })
            })
            .collect()
    });
    let table = view! { <VizDataTable columns=vec!["行", "时间", "事件"] rows=table_rows/> };
    view! {
        <VizFrame title=title evidence=evidence empty=(!has_data).then(|| empty_label.clone())
                  data_table=Some(table.into_view())>
            <canvas data-chart="timeline" role="img" aria-label=aria_label tabindex="0"
                    node_ref=canvas style=format!("width:100%;height:{}px", height())></canvas>
        </VizFrame>
    }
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
