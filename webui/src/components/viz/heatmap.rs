//! Heatmap: rows × columns grid of optional values drawn on Canvas 2D with a
//! sequential ramp derived from one token colour. `None` cells are drawn as
//! hatched "未观察" cells, never as zero.
use crate::components::viz::{
    ChartTheme, VizDataTable, VizFrame, canvas_metrics, css_color, observe_resize, prepare_2d,
};
use leptos::*;

#[component]
pub fn Heatmap(
    title: &'static str,
    rows: Vec<String>,
    columns: Vec<String>,
    values: Vec<Vec<Option<f64>>>,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] legend: Option<String>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    #[prop(default = 18)] cell_height: u32,
    #[prop(optional_no_strip)] empty_label: Option<String>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let theme = RwSignal::new(ChartTheme::read());
    let rows = store_value(rows);
    let columns = store_value(columns);
    let values = store_value(values);
    let aria_label = aria_label.unwrap_or_else(|| title.to_string());
    let empty_label = empty_label.unwrap_or_else(|| "未观察".into());
    let has_data = values.with_value(|grid| grid.iter().flatten().any(|cell| cell.is_some()));
    let height = move || {
        let row_count = rows.with_value(|rows| rows.len());
        ((row_count.max(1) as u32) * (cell_height + 4) + 40).max(80)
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
        let grid = values.get_value();
        let row_labels = rows.get_value();
        let col_labels = columns.get_value();
        let _ = context.set_fill_style_str(&palette.card);
        let _ = context.fill_rect(0.0, 0.0, width, height_px);
        let label_w = 140.0f64.min(width * 0.4);
        let col_count = col_labels.len().max(1);
        let cell_w = ((width - label_w - 8.0) / col_count as f64).max(4.0);
        let max = grid
            .iter()
            .flatten()
            .filter_map(|value| *value)
            .filter(|v| v.is_finite())
            .fold(0.0f64, f64::max);
        let max = if max <= 0.0 { 1.0 } else { max };
        let ramp_high = css_color("--semantic-color-chart-1", "#6EA8FE");
        let _ = context.set_font(&format!("11px {}", palette.font_mono));
        let _ = context.set_text_baseline("middle");
        let _ = context.set_text_align("center");
        for (col, label) in col_labels.iter().enumerate() {
            let x = label_w + col as f64 * cell_w + cell_w / 2.0;
            let _ = context.set_fill_style_str(&palette.axis_text);
            let short: String = label.chars().take(6).collect();
            let _ = context.fill_text(&short, x, 12.0);
        }
        let _ = context.set_text_align("right");
        for (row, label) in row_labels.iter().enumerate() {
            let y = 32.0 + row as f64 * (cell_height as f64 + 4.0);
            let _ = context.set_fill_style_str(&palette.axis_text);
            let _ = context.fill_text(
                &crate::fmt::short_id(label, 18),
                label_w - 8.0,
                y + cell_height as f64 / 2.0,
            );
            for col in 0..col_count {
                let x = label_w + col as f64 * cell_w;
                match grid
                    .get(row)
                    .and_then(|line| line.get(col))
                    .copied()
                    .flatten()
                {
                    Some(value) if value.is_finite() => {
                        let fraction = (value / max).clamp(0.0, 1.0);
                        let _ = context.set_fill_style_str(&ramp_high);
                        let _ = context.set_global_alpha(0.12 + 0.88 * fraction);
                        let _ = context.fill_rect(x + 1.0, y, cell_w - 2.0, cell_height as f64);
                        let _ = context.set_global_alpha(1.0);
                        if cell_w >= 44.0 {
                            let _ = context.set_fill_style_str(&palette.text_primary);
                            let _ = context.set_text_align("center");
                            let _ = context.fill_text(
                                &format!("{value:.0}"),
                                x + cell_w / 2.0,
                                y + cell_height as f64 / 2.0,
                            );
                            let _ = context.set_text_align("right");
                        }
                    }
                    _ => {
                        let _ = context.set_stroke_style_str(&palette.grid);
                        let _ = context.set_line_width(1.0);
                        let _ = context.stroke_rect(x + 1.0, y, cell_w - 2.0, cell_height as f64);
                        let _ = context.set_fill_style_str(&palette.axis_text);
                        let _ = context.set_text_align("center");
                        if cell_w >= 36.0 {
                            let _ = context.fill_text(
                                "—",
                                x + cell_w / 2.0,
                                y + cell_height as f64 / 2.0,
                            );
                        }
                        let _ = context.set_text_align("right");
                    }
                }
            }
        }
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });
    let table_rows: Vec<Vec<String>> = values.with_value(|grid| {
        let rows_labels = rows.get_value();
        let col_labels = columns.get_value();
        rows_labels
            .iter()
            .enumerate()
            .map(|(row, label)| {
                let mut cells = vec![label.clone()];
                for col in 0..col_labels.len() {
                    cells.push(
                        grid.get(row)
                            .and_then(|line| line.get(col))
                            .copied()
                            .flatten()
                            .map(|value| format!("{value:.0}"))
                            .unwrap_or_else(|| "未观察".into()),
                    );
                }
                cells
            })
            .collect()
    });
    let mut table_columns: Vec<&'static str> = vec!["行"];
    let col_count = columns.with_value(|columns| columns.len());
    for index in 0..col_count {
        table_columns.push(match index {
            0 => "列 1",
            1 => "列 2",
            2 => "列 3",
            3 => "列 4",
            4 => "列 5",
            5 => "列 6",
            6 => "列 7",
            7 => "列 8",
            _ => "列",
        });
    }
    let table = view! { <VizDataTable columns=table_columns rows=table_rows/> };
    let legend_text = legend.or_else(|| Some("颜色越深表示数值越大；— 表示未观察".into()));
    view! {
        <VizFrame title=title evidence=evidence empty=(!has_data).then(|| empty_label.clone())
                  caption=legend_text data_table=Some(table.into_view())>
            <canvas data-chart="heatmap" role="img" aria-label=aria_label tabindex="0"
                    node_ref=canvas style=format!("width:100%;height:{}px", height())></canvas>
        </VizFrame>
    }
}
