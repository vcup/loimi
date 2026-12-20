//! Layout geometry for topology graphs, timelines and path flows.
//!
//! Pure: given nodes and edges, compute positions in a 0..1 unit box. The layout
//! only positions what it was given; it never adds a peer, a hop or an edge.

/// One node of a topology graph.
#[derive(Clone, Debug, PartialEq)]
pub struct TopoNode {
    pub id: String,
    pub label: String,
    pub layer: usize,
    pub kind: String,
    pub state: Option<String>,
}

/// One edge; directed by convention from `from` to `to`.
#[derive(Clone, Debug, PartialEq)]
pub struct TopoEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

/// A positioned node in unit coordinates (x, y in 0..1).
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedNode {
    pub node: TopoNode,
    pub x: f64,
    pub y: f64,
}

/// Position nodes in layers: layer 0 at the top, one row per layer, nodes spread
/// evenly across the width. An empty input yields no positions.
pub fn layered(nodes: &[TopoNode]) -> Vec<PlacedNode> {
    if nodes.is_empty() {
        return Vec::new();
    }
    let max_layer = nodes.iter().map(|node| node.layer).max().unwrap_or(0);
    let mut out = Vec::with_capacity(nodes.len());
    for layer in 0..=max_layer {
        let row: Vec<&TopoNode> = nodes.iter().filter(|node| node.layer == layer).collect();
        if row.is_empty() {
            continue;
        }
        let count = row.len();
        for (index, node) in row.into_iter().enumerate() {
            let x = (index as f64 + 0.5) / count as f64;
            let y = if max_layer == 0 {
                0.5
            } else {
                layer as f64 / max_layer as f64
            };
            out.push(PlacedNode {
                node: node.clone(),
                x,
                y,
            });
        }
    }
    out
}

/// Filter edges to those whose both endpoints are present in the node set.
/// An edge to an unknown node is dropped, never drawn to an invented peer.
pub fn valid_edges(nodes: &[TopoNode], edges: &[TopoEdge]) -> Vec<TopoEdge> {
    edges
        .iter()
        .filter(|edge| {
            nodes.iter().any(|node| node.id == edge.from)
                && nodes.iter().any(|node| node.id == edge.to)
        })
        .cloned()
        .collect()
}

/// A timeline lane: one subject's events along a time span.
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineEvent {
    pub t_ms: i64,
    pub label: String,
    pub state: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineRow {
    pub id: String,
    pub label: String,
    pub events: Vec<TimelineEvent>,
}

/// Map an instant into [0, 1] across the span; `None` when the span is empty.
pub fn time_fraction(t_ms: i64, start_ms: i64, end_ms: i64) -> Option<f64> {
    if end_ms <= start_ms {
        return None;
    }
    Some(((t_ms - start_ms) as f64 / (end_ms - start_ms) as f64).clamp(0.0, 1.0))
}

/// The overall span of all timeline events, or `None` when there are none.
pub fn timeline_span(rows: &[TimelineRow]) -> Option<(i64, i64)> {
    let mut times = rows
        .iter()
        .flat_map(|row| row.events.iter().map(|event| event.t_ms));
    let first = times.next()?;
    let mut min = first;
    let mut max = first;
    for value in times {
        min = min.min(value);
        max = max.max(value);
    }
    Some((min, max))
}

/// A path-flow stage: one hop of a request path.
#[derive(Clone, Debug, PartialEq)]
pub struct PathStage {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
    pub state: Option<String>,
    pub elapsed_ms: Option<u64>,
}

/// A radial or linear path layout: stage centres evenly spaced across the width.
/// Returns (x, y) in unit coordinates; `count == 0` yields no positions.
pub fn path_layout(count: usize) -> Vec<(f64, f64)> {
    if count == 0 {
        return Vec::new();
    }
    (0..count)
        .map(|index| ((index as f64 + 0.5) / count as f64, 0.5))
        .collect()
}

/// An arc between two path stages for a Sankey-like ribbon; returns the control
/// point for a quadratic curve in unit coordinates.
pub fn ribbon_control(from_x: f64, to_x: f64) -> (f64, f64) {
    ((from_x + to_x) / 2.0, 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, layer: usize) -> TopoNode {
        TopoNode {
            id: id.into(),
            label: id.into(),
            layer,
            kind: "interface".into(),
            state: None,
        }
    }

    #[test]
    fn layered_layout_places_every_node_once_inside_the_unit_box() {
        let nodes = vec![node("a", 0), node("b", 1), node("c", 1)];
        let placed = layered(&nodes);
        assert_eq!(placed.len(), 3);
        assert!(
            placed
                .iter()
                .all(|p| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y))
        );
        let layer0: Vec<&PlacedNode> = placed.iter().filter(|p| p.node.layer == 0).collect();
        assert_eq!(layer0.len(), 1);
        assert_eq!(layer0[0].y, 0.0);
        let layer1: Vec<&PlacedNode> = placed.iter().filter(|p| p.node.layer == 1).collect();
        assert_eq!(layer1.len(), 2);
        assert!(layer1.iter().all(|p| p.y == 1.0));
        assert_ne!(layer1[0].x, layer1[1].x);
    }

    #[test]
    fn a_single_layer_centres_vertically() {
        let placed = layered(&[node("a", 0), node("b", 0)]);
        assert!(placed.iter().all(|p| p.y == 0.5));
    }

    #[test]
    fn empty_topology_has_no_positions() {
        assert!(layered(&[]).is_empty());
    }

    #[test]
    fn edges_to_missing_nodes_are_dropped_not_invented() {
        let nodes = vec![node("a", 0), node("b", 1)];
        let edges = vec![
            TopoEdge {
                from: "a".into(),
                to: "b".into(),
                label: None,
            },
            TopoEdge {
                from: "a".into(),
                to: "ghost".into(),
                label: None,
            },
            TopoEdge {
                from: "ghost".into(),
                to: "b".into(),
                label: None,
            },
        ];
        let valid = valid_edges(&nodes, &edges);
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].to, "b");
    }

    #[test]
    fn time_fraction_maps_into_the_unit_interval_and_refuses_empty_spans() {
        assert_eq!(time_fraction(5, 0, 10), Some(0.5));
        assert_eq!(time_fraction(20, 0, 10), Some(1.0));
        assert_eq!(time_fraction(-5, 0, 10), Some(0.0));
        assert_eq!(time_fraction(5, 10, 10), None);
    }

    #[test]
    fn timeline_span_covers_all_rows() {
        let rows = vec![
            TimelineRow {
                id: "a".into(),
                label: "A".into(),
                events: vec![TimelineEvent {
                    t_ms: 100,
                    label: "x".into(),
                    state: None,
                }],
            },
            TimelineRow {
                id: "b".into(),
                label: "B".into(),
                events: vec![TimelineEvent {
                    t_ms: 500,
                    label: "y".into(),
                    state: None,
                }],
            },
        ];
        assert_eq!(timeline_span(&rows), Some((100, 500)));
        assert_eq!(timeline_span(&[]), None);
    }

    #[test]
    fn path_layout_spaces_stages_evenly() {
        let points = path_layout(4);
        assert_eq!(points.len(), 4);
        assert_eq!(points[0].0, 0.125);
        assert_eq!(points[3].0, 0.875);
        assert!(points.iter().all(|(_, y)| *y == 0.5));
        assert!(path_layout(0).is_empty());
    }

    #[test]
    fn ribbon_control_sits_between_the_stages() {
        let (x, y) = ribbon_control(0.2, 0.8);
        assert!((x - 0.5).abs() < 1e-9);
        assert_eq!(y, 0.5);
    }
}
