//! Bar chart (horizontal or vertical) for distributions and counts.
use crate::components::viz::{
    ChartTheme, VizDataTable, VizFrame, canvas_metrics, observe_resize, prepare_2d,
};
use leptos::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub label: String,
    pub value: Option<f64>,
    pub tone: Option<&'static str>,
}

#[component]
pub fn BarChart(
    title: &'static str,
    bars: Vec<Bar>,
    #[prop(optional_no_strip)] unit: Option<String>,
    #[prop(default = 200)] height: u32,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    #[prop(optional_no_strip)] empty_label: Option<String>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let theme = RwSignal::new(ChartTheme::read());
    let bars = store_value(bars);
    let aria_label = aria_label.unwrap_or_else(|| title.to_string());
    let has_data = bars.with_value(|bars| bars.iter().any(|bar| bar.value.is_some()));
    let empty_label = empty_label.unwrap_or_else(|| "未观察".into());
    let unit = unit.unwrap_or_default();
    let unit_for_draw = unit.clone();

    create_effect(move |_| {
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
        let bar_list = bars.get_value();
        let _ = context.set_fill_style_str(&palette.card);
        let _ = context.fill_rect(0.0, 0.0, width, height_px);
        let label_w = 96.0f64.min(width * 0.35);
        let value_w = 64.0;
        let plot_w = (width - label_w - value_w).max(10.0);
        let max = bar_list
            .iter()
            .filter_map(|bar| bar.value)
            .filter(|v| v.is_finite())
            .fold(0.0f64, f64::max);
        let max = if max <= 0.0 { 1.0 } else { max };
        let row_h = (height_px / bar_list.len().max(1) as f64).min(36.0);
        let _ = context.set_font(&format!("11px {}", palette.font_mono));
        let _ = context.set_text_baseline("middle");
        for (index, bar) in bar_list.iter().enumerate() {
            let y = index as f64 * row_h + row_h / 2.0;
            let _ = context.set_fill_style_str(&palette.axis_text);
            let _ = context.set_text_align("right");
            let _ = context.fill_text(&bar.label, label_w - 8.0, y);
            let _ = context.set_text_align("left");
            match bar.value {
                Some(value) if value.is_finite() => {
                    let width_px = (value / max) * plot_w;
                    let colour = match bar.tone {
                        Some("danger") => palette.status_danger.clone(),
                        Some("warn") => palette.status_warn.clone(),
                        Some("success") => palette.status_success.clone(),
                        _ => palette.accent.clone(),
                    };
                    let _ = context.set_fill_style_str(&colour);
                    let _ = context.set_global_alpha(0.85);
                    let bar_h = (row_h * 0.56).max(6.0);
                    let _ = context.fill_rect(label_w, y - bar_h / 2.0, width_px.max(1.0), bar_h);
                    let _ = context.set_global_alpha(1.0);
                    let _ = context.set_fill_style_str(&palette.text_primary);
                    let _ = context.fill_text(
                        &format_value(value, &unit_for_draw),
                        label_w + plot_w + 8.0,
                        y,
                    );
                }
                _ => {
                    let _ = context.set_fill_style_str(&palette.axis_text);
                    let _ = context.fill_text("未观察", label_w + 8.0, y);
                }
            }
        }
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });
    let table_rows: Vec<Vec<String>> = bars.with_value(|bars| {
        bars.iter()
            .map(|bar| {
                vec![
                    bar.label.clone(),
                    bar.value
                        .map(|v| format_value(v, &unit))
                        .unwrap_or_else(|| "未观察".into()),
                ]
            })
            .collect()
    });
    let table = view! { <VizDataTable columns=vec!["项", "值"] rows=table_rows numeric=Some(vec![false, true])/> };
    view! {
        <VizFrame title=title evidence=evidence empty=(!has_data).then(|| empty_label.clone())
                  data_table=Some(table.into_view())>
            <canvas data-chart="bars" role="img" aria-label=aria_label tabindex="0"
                    node_ref=canvas style=format!("width:100%;height:{height}px")></canvas>
        </VizFrame>
    }
}

fn format_value(value: f64, unit: &str) -> String {
    let text = if value.abs() >= 1_000_000.0 {
        format!("{:.1}M", value / 1_000_000.0)
    } else if value.abs() >= 1000.0 {
        format!("{:.1}k", value / 1000.0)
    } else if value.fract().abs() < 1e-9 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    if unit.is_empty() {
        text
    } else {
        format!("{text} {unit}")
    }
}
