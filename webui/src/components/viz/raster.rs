//! WebGL2 metric raster and pool matrix, with Canvas 2D / DOM fallbacks.
//!
//! WebGL2 is probed once; when unavailable the component draws the same data as
//! a Canvas 2D heatmap. A WebGL failure never blocks the page.
use crate::components::viz::webgl::{GlSupport, gl_context};
use crate::components::viz::{
    ChartTheme, VizDataTable, VizFrame, canvas_metrics, observe_resize, prepare_2d,
};
use leptos::*;

#[derive(Clone, Debug, PartialEq)]
pub struct RasterRow {
    pub label: String,
    pub values: Vec<Option<f64>>,
}

#[component]
pub fn MetricRaster(
    title: &'static str,
    rows: Vec<RasterRow>,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    #[prop(optional_no_strip)] empty_label: Option<String>,
    #[prop(optional_no_strip)] height: Option<u32>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let theme = RwSignal::new(ChartTheme::read());
    let rows = store_value(rows);
    let aria_label = aria_label.unwrap_or_else(|| title.to_string());
    let empty_label = empty_label.unwrap_or_else(|| "未观察".into());
    let has_data = rows.with_value(|rows| {
        rows.iter()
            .any(|row| row.values.iter().any(|value| value.is_some()))
    });
    let height = height.unwrap_or(180);

    create_effect(move |_| {
        let _ = generation.get();
        let _ = theme.get();
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let (width, height_px, dpr) = canvas_metrics(&canvas_element, height as f64);
        let row_list = rows.get_value();
        let palette = theme.get_untracked();
        let support = gl_context(&canvas_element);
        match support {
            GlSupport::WebGl2(context) => {
                canvas_element.set_width((width * dpr).round() as u32);
                canvas_element.set_height((height_px * dpr).round() as u32);
                draw_webgl_raster(&context, &row_list, &palette, width, height_px);
            }
            GlSupport::Unavailable => {
                let Some(context) = prepare_2d(&canvas_element, width, height_px, dpr) else {
                    return;
                };
                let _ = context.set_fill_style_str(&palette.card);
                let _ = context.fill_rect(0.0, 0.0, width, height_px);
                let row_count = row_list.len().max(1);
                let col_count = row_list
                    .iter()
                    .map(|row| row.values.len())
                    .max()
                    .unwrap_or(1)
                    .max(1);
                let label_w = 110.0f64.min(width * 0.35);
                let cell_w = (width - label_w - 8.0) / col_count as f64;
                let cell_h = (height_px - 12.0) / row_count as f64;
                let max = row_list
                    .iter()
                    .flat_map(|row| row.values.iter())
                    .filter_map(|value| *value)
                    .fold(0.0f64, f64::max)
                    .max(1.0);
                let _ = context.set_font(&format!("11px {}", palette.font_mono));
                let _ = context.set_text_baseline("middle");
                let _ = context.set_text_align("right");
                for (row_index, row) in row_list.iter().enumerate() {
                    let y = 6.0 + row_index as f64 * cell_h;
                    let _ = context.set_fill_style_str(&palette.axis_text);
                    let _ = context.fill_text(
                        &crate::fmt::short_id(&row.label, 16),
                        label_w - 6.0,
                        y + cell_h / 2.0,
                    );
                    for (col_index, value) in row.values.iter().enumerate() {
                        let x = label_w + col_index as f64 * cell_w;
                        match value {
                            Some(value) if value.is_finite() => {
                                let _ = context.set_fill_style_str(&palette.color(0));
                                let _ = context.set_global_alpha(
                                    (0.12 + 0.88 * (value / max).clamp(0.0, 1.0)) as f64,
                                );
                                let _ =
                                    context.fill_rect(x + 1.0, y + 1.0, cell_w - 2.0, cell_h - 2.0);
                                let _ = context.set_global_alpha(1.0);
                            }
                            _ => {
                                let _ = context.set_stroke_style_str(&palette.grid);
                                let _ = context.stroke_rect(
                                    x + 1.0,
                                    y + 1.0,
                                    cell_w - 2.0,
                                    cell_h - 2.0,
                                );
                            }
                        }
                    }
                }
            }
        }
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });
    let table_rows: Vec<Vec<String>> = rows.with_value(|rows| {
        rows.iter()
            .map(|row| {
                let mut cells = vec![row.label.clone()];
                for value in &row.values {
                    cells.push(
                        value
                            .map(|value| format!("{value:.0}"))
                            .unwrap_or_else(|| "未观察".into()),
                    );
                }
                cells
            })
            .collect()
    });
    let col_count =
        rows.with_value(|rows| rows.iter().map(|row| row.values.len()).max().unwrap_or(0));
    let mut columns: Vec<&'static str> = vec!["指标"];
    for index in 0..col_count {
        columns.push(match index {
            0 => "t1",
            1 => "t2",
            2 => "t3",
            3 => "t4",
            4 => "t5",
            5 => "t6",
            6 => "t7",
            7 => "t8",
            _ => "t",
        });
    }
    let table = view! { <VizDataTable columns=columns rows=table_rows/> };
    view! {
        <VizFrame title=title evidence=evidence empty=(!has_data).then(|| empty_label.clone())
                  data_table=Some(table.into_view())>
            <canvas data-chart="raster" data-renderer="webgl2|canvas2d" role="img" aria-label=aria_label tabindex="0"
                    node_ref=canvas style=format!("width:100%;height:{height}px")></canvas>
        </VizFrame>
    }
}

/// Draw the raster with WebGL2: each cell is two triangles, colour mapped from
/// the chart-1 token. Missing values are drawn as a dim inset quad.
fn draw_webgl_raster(
    context: &web_sys::WebGl2RenderingContext,
    rows: &[RasterRow],
    palette: &ChartTheme,
    width: f64,
    height: f64,
) {
    let row_count = rows.len().max(1);
    let col_count = rows
        .iter()
        .map(|row| row.values.len())
        .max()
        .unwrap_or(1)
        .max(1);
    let max = rows
        .iter()
        .flat_map(|row| row.values.iter())
        .filter_map(|value| *value)
        .fold(0.0f64, f64::max)
        .max(1.0);
    let mut vertices: Vec<f32> = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        for col_index in 0..col_count {
            let x0 = (col_index as f64 / col_count as f64) * 2.0 - 1.0;
            let x1 = ((col_index + 1) as f64 / col_count as f64) * 2.0 - 1.0;
            let y0 = 1.0 - (row_index as f64 / row_count as f64) * 2.0;
            let y1 = 1.0 - ((row_index + 1) as f64 / row_count as f64) * 2.0;
            let (r, g, b) = match row.values.get(col_index).copied().flatten() {
                Some(value) if value.is_finite() => {
                    let fraction = (value / max).clamp(0.0, 1.0);
                    let (r, g, b) = parse_rgb(&palette.color(0));
                    (
                        r * (0.15 + 0.85 * fraction),
                        g * (0.15 + 0.85 * fraction),
                        b * (0.15 + 0.85 * fraction),
                    )
                }
                _ => (0.12, 0.14, 0.17),
            };
            let quad: [[f32; 2]; 6] = [
                [x0 as f32, y0 as f32],
                [x1 as f32, y0 as f32],
                [x0 as f32, y1 as f32],
                [x1 as f32, y0 as f32],
                [x1 as f32, y1 as f32],
                [x0 as f32, y1 as f32],
            ];
            for point in quad {
                vertices.extend_from_slice(&[point[0], point[1], r as f32, g as f32, b as f32]);
            }
        }
    }
    let _ = context.viewport(0, 0, width.round() as i32, height.round() as i32);
    let _ = context.clear_color(0.0, 0.0, 0.0, 0.0);
    let _ = context.clear(web_sys::WebGl2RenderingContext::COLOR_BUFFER_BIT);
    let program = crate::components::viz::webgl::raster_program(context);
    let Some(program) = program else { return };
    let _ = context.use_program(Some(&program));
    let buffer = context.create_buffer();
    let Some(buffer) = buffer else { return };
    let _ = context.bind_buffer(web_sys::WebGl2RenderingContext::ARRAY_BUFFER, Some(&buffer));
    let bytes: &[u8] =
        unsafe { std::slice::from_raw_parts(vertices.as_ptr() as *const u8, vertices.len() * 4) };
    let _ = context.buffer_data_with_u8_array(
        web_sys::WebGl2RenderingContext::ARRAY_BUFFER,
        bytes,
        web_sys::WebGl2RenderingContext::STATIC_DRAW,
    );
    let stride = 5 * 4;
    let _ = context.enable_vertex_attrib_array(0);
    let _ = context.vertex_attrib_pointer_with_i32(
        0,
        2,
        web_sys::WebGl2RenderingContext::FLOAT,
        false,
        stride,
        0,
    );
    let _ = context.enable_vertex_attrib_array(1);
    let _ = context.vertex_attrib_pointer_with_i32(
        1,
        3,
        web_sys::WebGl2RenderingContext::FLOAT,
        false,
        stride,
        2 * 4,
    );
    let _ = context.draw_arrays(
        web_sys::WebGl2RenderingContext::TRIANGLES,
        0,
        (vertices.len() / 5) as i32,
    );
}

fn parse_rgb(value: &str) -> (f64, f64, f64) {
    let text = value.trim().trim_start_matches('#');
    if text.len() >= 6 {
        let parse = |start: usize| {
            u8::from_str_radix(&text[start..start + 2], 16)
                .map(|v| v as f64 / 255.0)
                .unwrap_or(0.5)
        };
        return (parse(0), parse(2), parse(4));
    }
    (0.5, 0.5, 0.5)
}
