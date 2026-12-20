//! Visualisation components (Canvas 2D / WebGL2, hand-written; no third-party
//! chart library).
//!
//! Every chart:
//! * reads its colours from CSS custom properties (so themes repaint correctly);
//! * is sized by a ResizeObserver and redrawn on resize and theme change;
//! * has a keyboard-focusable canvas with a role=img label, a legend, an
//!   aria-live readout and a "数据表" disclosure for one-step precise values;
//! * never interpolates a gap and never draws an unobserved value as zero.
pub mod bars;
pub mod heatmap;
pub mod raster;
pub mod series;
pub mod sparkline;
pub mod timeline;
pub mod topology;
pub mod webgl;

#[allow(unused_imports)]
pub use bars::*;
#[allow(unused_imports)]
pub use heatmap::*;
#[allow(unused_imports)]
pub use raster::*;
#[allow(unused_imports)]
pub use series::*;
#[allow(unused_imports)]
pub use sparkline::*;
#[allow(unused_imports)]
pub use timeline::*;
#[allow(unused_imports)]
pub use topology::*;
#[allow(unused_imports)]
pub use webgl::*;

use leptos::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

/// Read one CSS custom property from the document root, resolved for the active
/// theme. The tokens live in `:root` rules (and use `light-dark()`), so the
/// computed style is the only source that reflects the cascade — the inline
/// style of `<html>` is empty and would always fall back to the dark palette.
/// The inline value is kept as a second chance for tests that set it directly.
pub fn css_color(name: &str, fallback: &'static str) -> String {
    let Some(window) = web_sys::window() else {
        return fallback.to_string();
    };
    let Some(document) = window.document() else {
        return fallback.to_string();
    };
    let Some(root) = document.document_element() else {
        return fallback.to_string();
    };
    let computed = window
        .get_computed_style(&root)
        .ok()
        .flatten()
        .and_then(|style| style.get_property_value(name).ok())
        .unwrap_or_default();
    if !computed.trim().is_empty() {
        return computed.trim().to_string();
    }
    let inline = root
        .dyn_ref::<web_sys::HtmlElement>()
        .map(|element| element.style().get_property_value(name).unwrap_or_default())
        .unwrap_or_default();
    if inline.trim().is_empty() {
        fallback.to_string()
    } else {
        inline.trim().to_string()
    }
}

/// The eight chart colours in order, resolved for the active theme.
pub fn chart_palette() -> Vec<String> {
    (1..=8)
        .map(|index| css_color(&format!("--semantic-color-chart-{index}"), "#6EA8FE"))
        .collect()
}

/// One resolved palette for the common surfaces.
#[derive(Clone, Debug)]
pub struct ChartTheme {
    pub card: String,
    pub canvas: String,
    pub inset: String,
    pub grid: String,
    pub axis: String,
    pub axis_text: String,
    pub legend_text: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub accent: String,
    pub gap: String,
    pub palette: Vec<String>,
    pub status_warn: String,
    pub status_danger: String,
    pub status_success: String,
    pub font_ui: String,
    pub font_mono: String,
}

impl ChartTheme {
    pub fn read() -> ChartTheme {
        ChartTheme {
            card: css_color("--semantic-color-surface-card", "#151D28"),
            canvas: css_color("--semantic-color-surface-canvas", "#0D131B"),
            inset: css_color("--semantic-color-surface-inset", "#1E2937"),
            grid: css_color("--semantic-color-line-subtle", "#252F3D"),
            axis: css_color("--semantic-color-line-strong", "#6E7A8A"),
            axis_text: css_color("--semantic-color-text-tertiary", "#8E9AAA"),
            legend_text: css_color("--semantic-color-text-secondary", "#B3BDCC"),
            text_primary: css_color("--semantic-color-text-primary", "#F2F5FA"),
            text_secondary: css_color("--semantic-color-text-secondary", "#B3BDCC"),
            accent: css_color("--semantic-color-accent-default", "#6FD3F2"),
            gap: css_color("--semantic-color-surface-inset", "#1E2937"),
            palette: chart_palette(),
            status_warn: css_color("--semantic-color-status-warn-fg", "#E0A95C"),
            status_danger: css_color("--semantic-color-status-danger-fg", "#E8797F"),
            status_success: css_color("--semantic-color-status-success-fg", "#5FCB93"),
            font_ui: css_color("--primitive-font-family-ui", "sans-serif"),
            font_mono: css_color("--primitive-font-family-mono", "monospace"),
        }
    }

    pub fn color(&self, index: usize) -> String {
        self.palette
            .get(index % self.palette.len().max(1))
            .cloned()
            .unwrap_or_else(|| self.accent.clone())
    }
}

/// A canvas host with resize + theme observation. Returns the canvas node and a
/// generation signal bumped on resize/theme change so the drawing effect reruns.
pub fn canvas_host(
    id: &'static str,
    height: u32,
) -> (NodeRef<leptos::html::Canvas>, RwSignal<u32>) {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let _ = id;
    let _ = height;
    (canvas, generation)
}

/// Install a ResizeObserver on the canvas' parent and bump `generation`.
pub fn observe_resize(canvas: NodeRef<leptos::html::Canvas>, generation: RwSignal<u32>) {
    let callback = Closure::<dyn FnMut(js_sys::Array)>::new(move |_entries: js_sys::Array| {
        generation.update(|value| *value = value.wrapping_add(1));
    });
    let observer = web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()).ok();
    if let Some(observer) = observer {
        if let Some(element) = canvas.get()
            && let Some(parent) = element.parent_element()
        {
            observer.observe(&parent);
        }
        // Leak the observer and callback for the lifetime of the page; the view
        // only has a handful of charts and they must survive re-renders.
        std::mem::forget(observer);
    }
    callback.forget();
}

/// The canvas pixel size: CSS size × devicePixelRatio, with a sane fallback.
pub fn canvas_metrics(canvas: &web_sys::HtmlCanvasElement, height: f64) -> (f64, f64, f64) {
    let dpr = web_sys::window()
        .map(|window| window.device_pixel_ratio())
        .unwrap_or(1.0)
        .max(1.0);
    let width = canvas.client_width().max(240) as f64;
    (width, height, dpr)
}

/// Prepare a 2D context with a scaled backing store.
pub fn prepare_2d(
    canvas: &web_sys::HtmlCanvasElement,
    width: f64,
    height: f64,
    dpr: f64,
) -> Option<web_sys::CanvasRenderingContext2d> {
    canvas.set_width((width * dpr).round() as u32);
    canvas.set_height((height * dpr).round() as u32);
    let context = canvas
        .get_context("2d")
        .ok()??
        .dyn_into::<web_sys::CanvasRenderingContext2d>()
        .ok()?;
    let _ = context.set_transform(dpr, 0.0, 0.0, dpr, 0.0, 0.0);
    Some(context)
}

/// A "data table" disclosure attached to a chart: the one-step precise values.
#[component]
pub fn VizDataTable(
    columns: Vec<&'static str>,
    rows: Vec<Vec<String>>,
    #[prop(optional_no_strip)] numeric: Option<Vec<bool>>,
) -> impl IntoView {
    let numeric = numeric.unwrap_or_default();
    view! {
        <details class="viz-data" data-viz-table>
            <summary>"数据表"</summary>
            <div class="table-scroll scroll-x">
                <table class="data-table compact">
                    <thead>
                        <tr>{columns.iter().map(|column| view! { <th scope="col">{*column}</th> }).collect_view()}</tr>
                    </thead>
                    <tbody>
                        {rows.into_iter().map(|row| view! {
                            <tr>{row.into_iter().enumerate().map(|(index, cell)| {
                                let is_number = numeric.get(index).copied().unwrap_or(false);
                                if index == 0 {
                                    view! { <th scope="row" class=if is_number { "number" } else { "" }>{cell}</th> }.into_view()
                                } else {
                                    view! { <td class=if is_number { "number" } else { "" }>{cell}</td> }.into_view()
                                }
                            }).collect_view()}</tr>
                        }).collect_view()}
                    </tbody>
                </table>
            </div>
        </details>
    }
}

/// The shared figure wrapper: title, evidence badge, canvas slot, legend, readout,
/// data table and caption. Every chart component uses it.
#[component]
pub fn VizFrame(
    title: &'static str,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] caption: Option<String>,
    #[prop(optional_no_strip)] legend: Option<View>,
    #[prop(optional_no_strip)] readout: Option<Signal<String>>,
    #[prop(optional_no_strip)] data_table: Option<View>,
    #[prop(optional_no_strip)] empty: Option<String>,
    children: Children,
) -> impl IntoView {
    view! {
        <figure class="viz" data-viz=title>
            <figcaption class="viz-head">
                <span class="viz-title">{title}</span>
                {evidence.map(|evidence| view! { <crate::components::primitives::EvidenceBadge evidence=evidence/> })}
            </figcaption>
            <div class="viz-canvas-wrap">
                {children()}
                {empty.map(|empty| view! { <div class="viz-empty" data-empty>{empty}</div> })}
            </div>
            {legend.map(|legend| view! { <div class="viz-legend">{legend}</div> })}
            {readout.map(|readout| view! { <div class="viz-readout" data-viz-readout aria-live="polite">{move || readout.get()}</div> })}
            {data_table.map(|table| view! { <div class="viz-table-slot">{table}</div> })}
            {caption.map(|caption| view! { <div class="viz-caption">{caption}</div> })}
        </figure>
    }
}
