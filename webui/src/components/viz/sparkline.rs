//! Sparkline for KPI cards: observed values only, line breaks on None.
use crate::components::viz::{canvas_metrics, css_color, observe_resize, prepare_2d};
use leptos::*;

#[component]
pub fn Sparkline(
    values: Vec<Option<f64>>,
    #[prop(default = 60)] width: u32,
    #[prop(default = 20)] height: u32,
    #[prop(optional_no_strip)] colour: Option<String>,
    #[prop(optional_no_strip)] label: Option<String>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let app = use_context::<crate::state::App>();
    let values = store_value(values);
    let colour = colour.unwrap_or_else(|| css_color("--semantic-color-accent-default", "#6FD3F2"));
    create_effect(move |_| {
        let _ = generation.get();
        if let Some(app) = app {
            let _ = app.theme.get();
        }
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let (w, h, dpr) = canvas_metrics(&canvas_element, height as f64);
        let Some(context) = prepare_2d(&canvas_element, w, h, dpr) else {
            return;
        };
        let list = values.get_value();
        let finite: Vec<f64> = list
            .iter()
            .filter_map(|value| *value)
            .filter(|value| value.is_finite())
            .collect();
        if finite.is_empty() {
            return;
        }
        let min = finite.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = finite.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let span = (max - min).max(f64::EPSILON);
        let step = w / (list.len().max(2) - 1) as f64;
        let _ = context.set_stroke_style_str(&colour);
        let _ = context.set_line_width(1.5);
        let _ = context.begin_path();
        let mut started = false;
        for (index, value) in list.iter().enumerate() {
            let Some(value) = value else {
                started = false;
                continue;
            };
            if !value.is_finite() {
                started = false;
                continue;
            }
            let x = index as f64 * step;
            let y = h - 2.0 - ((value - min) / span) * (h - 4.0);
            if started {
                let _ = context.line_to(x, y);
            } else {
                let _ = context.move_to(x, y);
                started = true;
            }
        }
        let _ = context.stroke();
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });
    view! {
        <canvas data-chart="sparkline" role="img" aria-label=label.unwrap_or_else(|| "趋势".into())
                node_ref=canvas style=format!("width:{width}px;height:{height}px")></canvas>
    }
}
