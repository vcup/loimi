//! Topology graph: layered node-edge drawing on Canvas 2D with keyboard node
//! selection and a node detail panel slot. Only real nodes/edges are drawn; an
//! edge to a missing node is dropped.
use crate::components::viz::{
    ChartTheme, VizDataTable, VizFrame, canvas_metrics, observe_resize, prepare_2d,
};
use crate::viz::layout::{TopoEdge, TopoNode, layered, valid_edges};
use leptos::*;

#[component]
pub fn TopologyGraph(
    title: &'static str,
    nodes: Vec<TopoNode>,
    edges: Vec<TopoEdge>,
    #[prop(optional_no_strip)] evidence: Option<String>,
    #[prop(optional_no_strip)] aria_label: Option<String>,
    #[prop(optional_no_strip)] selected: Option<RwSignal<Option<String>>>,
    #[prop(default = 280)] height: u32,
    #[prop(optional_no_strip)] empty_label: Option<String>,
) -> impl IntoView {
    let canvas = NodeRef::<leptos::html::Canvas>::new();
    let generation = RwSignal::new(0u32);
    let theme = RwSignal::new(ChartTheme::read());
    let nodes = store_value(nodes);
    let edges = store_value(edges);
    let selected = selected.unwrap_or_else(|| RwSignal::new(None));
    let aria_label = aria_label.unwrap_or_else(|| title.to_string());
    let empty_label = empty_label.unwrap_or_else(|| "没有可显示的节点".into());
    let has_data = nodes.with_value(|nodes| !nodes.is_empty());

    create_effect(move |_| {
        let _ = generation.get();
        let _ = theme.get();
        let _ = selected.get();
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let (width, height_px, dpr) = canvas_metrics(&canvas_element, height as f64);
        let Some(context) = prepare_2d(&canvas_element, width, height_px, dpr) else {
            return;
        };
        let palette = theme.get_untracked();
        let node_list = nodes.get_value();
        let edge_list = edges.get_value();
        let _ = context.set_fill_style_str(&palette.card);
        let _ = context.fill_rect(0.0, 0.0, width, height_px);
        if node_list.is_empty() {
            return;
        }
        let placed = layered(&node_list);
        let valid = valid_edges(&node_list, &edge_list);
        let pad_x = 80.0;
        let pad_y = 36.0;
        let x_of = |x: f64| pad_x + x * (width - pad_x * 2.0);
        let y_of = |y: f64| pad_y + y * (height_px - pad_y * 2.0);
        let position: std::collections::BTreeMap<&str, (f64, f64)> = placed
            .iter()
            .map(|placed| (placed.node.id.as_str(), (x_of(placed.x), y_of(placed.y))))
            .collect();
        // Edges first.
        let _ = context.set_line_width(1.6);
        for edge in &valid {
            let (Some(&(x1, y1)), Some(&(x2, y2))) = (
                position.get(edge.from.as_str()),
                position.get(edge.to.as_str()),
            ) else {
                continue;
            };
            let _ = context.set_stroke_style_str(&palette.axis);
            let _ = context.begin_path();
            let _ = context.move_to(x1, y1);
            let _ = context.line_to(x2, y2);
            let _ = context.stroke();
        }
        // Nodes.
        let _ = context.set_font(&format!("11px {}", palette.font_mono));
        let _ = context.set_text_align("center");
        let _ = context.set_text_baseline("middle");
        for placed in &placed {
            let (x, y) = position[placed.node.id.as_str()];
            let is_selected = selected.get().as_deref() == Some(placed.node.id.as_str());
            let (fill, stroke) = match placed.node.state.as_deref() {
                Some("运行中") => (
                    palette.status_success.clone(),
                    palette.status_success.clone(),
                ),
                Some("降级") => (palette.status_warn.clone(), palette.status_warn.clone()),
                Some("需恢复") => (palette.status_danger.clone(), palette.status_danger.clone()),
                _ => (palette.inset.clone(), palette.axis.clone()),
            };
            let _ = context.set_fill_style_str(&fill);
            let _ = context.set_stroke_style_str(if is_selected {
                &palette.accent
            } else {
                &stroke
            });
            let _ = context.set_line_width(if is_selected { 2.0 } else { 1.0 });
            let _ = context.begin_path();
            let _ = context.begin_path();
            let _ = context.rect(x - 56.0, y - 16.0, 112.0, 32.0);
            let _ = context.fill();
            let _ = context.stroke();
            let _ = context.set_fill_style_str(&palette.text_primary);
            let _ = context.fill_text(&crate::fmt::short_id(&placed.node.label, 14), x, y);
        }
    });
    create_effect(move |_| {
        observe_resize(canvas, generation);
    });

    let on_click = move |event: web_sys::MouseEvent| {
        let Some(canvas_element) = canvas.get() else {
            return;
        };
        let rect = canvas_element.get_bounding_client_rect();
        let px = event.client_x() as f64 - rect.left();
        let py = event.client_y() as f64 - rect.top();
        let node_list = nodes.get_value();
        let placed = layered(&node_list);
        let width = rect.width().max(1.0);
        let height = rect.height().max(1.0);
        let pad_x = 80.0;
        let pad_y = 36.0;
        for placed in &placed {
            let x = pad_x + placed.x * (width - pad_x * 2.0);
            let y = pad_y + placed.y * (height - pad_y * 2.0);
            if (px - x).abs() <= 56.0 && (py - y).abs() <= 16.0 {
                selected.set(Some(placed.node.id.clone()));
                return;
            }
        }
        selected.set(None);
    };

    let table_rows: Vec<Vec<String>> = nodes.with_value(|nodes| {
        nodes
            .iter()
            .map(|node| {
                vec![
                    node.id.clone(),
                    node.label.clone(),
                    node.kind.clone(),
                    node.state.clone().unwrap_or_else(|| "未观察".into()),
                ]
            })
            .collect()
    });
    let table =
        view! { <VizDataTable columns=vec!["ID", "名称", "类型", "状态"] rows=table_rows/> };
    view! {
        <VizFrame title=title evidence=evidence empty=(!has_data).then(|| empty_label.clone())
                  data_table=Some(table.into_view())>
            <canvas data-chart="topology" role="img" aria-label=aria_label tabindex="0"
                    node_ref=canvas style=format!("width:100%;height:{height}px")
                    on:click=on_click
                    on:keydown=move |event: web_sys::KeyboardEvent| {
                        let node_list = nodes.get_value();
                        if node_list.is_empty() { return; }
                        let index = selected.get().and_then(|id| node_list.iter().position(|node| node.id == id)).unwrap_or(0);
                        match event.key().as_str() {
                            "ArrowRight" | "ArrowDown" => { event.prevent_default(); selected.set(Some(node_list[(index + 1) % node_list.len()].id.clone())); }
                            "ArrowLeft" | "ArrowUp" => { event.prevent_default(); selected.set(Some(node_list[(index + node_list.len() - 1) % node_list.len()].id.clone())); }
                            _ => {}
                        }
                    }></canvas>
        </VizFrame>
    }
}
