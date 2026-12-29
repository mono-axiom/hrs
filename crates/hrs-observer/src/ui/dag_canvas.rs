use std::collections::BTreeMap;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use hrs_rules::EventId;

use crate::dag::{DagFocusModel, DagNodeId, DagNodeKind};

const DAG_BG: Color32 = Color32::from_rgb(16, 20, 26);
const SEED_COLOR: Color32 = Color32::from_rgb(98, 198, 130);
const EVENT_COLOR: Color32 = Color32::from_rgb(98, 158, 232);
const PERTURB_COLOR: Color32 = Color32::from_rgb(240, 88, 190);
const TRUNC_COLOR: Color32 = Color32::from_rgb(220, 166, 78);
const EDGE_COLOR: Color32 = Color32::from_rgb(92, 108, 128);
const SELECT_RING: Color32 = Color32::from_rgb(255, 224, 98);

/// Interactive pan/scroll state for the causal DAG focus canvas.
#[derive(Debug, Clone, Copy, Default)]
pub struct DagCamera {
    pub pan: [f32; 2],
}

/// Renders the bounded causal DAG focus model layered horizontally by `birth_depth`.
///
/// Returns `Some(event_id)` when the user clicks an `Event` node.
pub fn show_dag_canvas(
    ui: &mut Ui,
    model: &DagFocusModel,
    camera: &mut DagCamera,
) -> Option<EventId> {
    let available = ui.available_size();
    let size = Vec2::new(available.x.max(120.0), available.y.max(96.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, DAG_BG);

    if response.dragged() {
        let d = response.drag_delta();
        camera.pan[0] += d.x;
        camera.pan[1] += d.y;
    }

    if model.nodes.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No causal events retained in current mode.",
            FontId::proportional(12.0),
            Color32::from_rgb(138, 152, 170),
        );
        return None;
    }

    let mut layer_to_col: BTreeMap<u64, usize> = BTreeMap::new();
    for (col, &layer) in model.layers.iter().enumerate() {
        layer_to_col.insert(layer, col);
    }

    let col_w = 92.0_f32;
    let row_h = 34.0_f32;
    let origin = Pos2::new(
        rect.left() + 56.0 + camera.pan[0],
        rect.top() + 34.0 + camera.pan[1],
    );

    // Draw column depth labels along top edge.
    for (&layer, &col) in &layer_to_col {
        let x = origin.x + (col as f32) * col_w;
        if x < rect.left() - 40.0 || x > rect.right() + 40.0 {
            continue;
        }
        painter.line_segment(
            [Pos2::new(x, rect.top() + 20.0), Pos2::new(x, rect.bottom())],
            Stroke::new(0.5, Color32::from_rgb(30, 36, 46)),
        );
        painter.text(
            Pos2::new(x, rect.top() + 10.0),
            Align2::CENTER_CENTER,
            format!("d={layer}"),
            FontId::monospace(9.5),
            Color32::from_rgb(120, 134, 152),
        );
    }

    let mut node_pos: BTreeMap<DagNodeId, Pos2> = BTreeMap::new();
    for node in &model.nodes {
        let col = layer_to_col.get(&node.layer).copied().unwrap_or(0);
        let p = Pos2::new(
            origin.x + (col as f32) * col_w,
            origin.y + (node.lane as f32) * row_h,
        );
        node_pos.insert(node.id, p);
    }

    for edge in &model.edges {
        let (Some(&a), Some(&b)) = (node_pos.get(&edge.from), node_pos.get(&edge.to)) else {
            continue;
        };
        let color = match edge.from {
            DagNodeId::ExternalPerturbation(_) => PERTURB_COLOR.linear_multiply(0.85),
            DagNodeId::TruncatedAncestor(_) => TRUNC_COLOR.linear_multiply(0.8),
            DagNodeId::SeedRoot => SEED_COLOR.linear_multiply(0.75),
            DagNodeId::Event(_) => EDGE_COLOR,
        };
        painter.line_segment([a, b], Stroke::new(1.1, color));
    }

    let hover_pos = response.hover_pos();
    let mut hovered_node: Option<&crate::dag::DagNode> = None;
    let mut clicked_event: Option<EventId> = None;

    for node in &model.nodes {
        let Some(&p) = node_pos.get(&node.id) else {
            continue;
        };
        if !rect.expand(48.0).contains(p) {
            continue;
        }
        let hit = hover_pos.is_some_and(|hp| hp.distance(p) <= 14.0);
        if hit {
            hovered_node = Some(node);
        }
        match &node.kind {
            DagNodeKind::Seed => {
                let r = Rect::from_center_size(p, Vec2::new(16.0, 16.0));
                painter.rect_filled(r, 2.0, SEED_COLOR);
                painter.text(
                    p + Vec2::new(0.0, 13.0),
                    Align2::CENTER_TOP,
                    "Seed",
                    FontId::monospace(8.5),
                    SEED_COLOR,
                );
            }
            DagNodeKind::Event(rec) => {
                let r = Rect::from_center_size(p, Vec2::new(44.0, 18.0));
                painter.rect_filled(r, 9.0, Color32::from_rgb(36, 62, 98));
                painter.rect_stroke(
                    r,
                    9.0,
                    Stroke::new(
                        if node.is_selected { 2.0 } else { 1.0 },
                        if node.is_selected {
                            SELECT_RING
                        } else {
                            EVENT_COLOR
                        },
                    ),
                    StrokeKind::Outside,
                );
                painter.text(
                    p,
                    Align2::CENTER_CENTER,
                    format!("e{}", rec.id),
                    FontId::monospace(9.0),
                    Color32::from_rgb(228, 238, 248),
                );
                if node.outside_focus_parents > 0 {
                    painter.text(
                        Pos2::new(r.left() - 3.0, r.top()),
                        Align2::RIGHT_TOP,
                        format!("+{}", node.outside_focus_parents),
                        FontId::monospace(8.0),
                        Color32::from_rgb(160, 180, 200),
                    );
                }
                if hit && response.clicked() {
                    clicked_event = Some(rec.id);
                }
            }
            DagNodeKind::ExternalPerturbation { edge_id, .. } => {
                let d = 11.0;
                let diamond = vec![
                    Pos2::new(p.x, p.y - d),
                    Pos2::new(p.x + d, p.y),
                    Pos2::new(p.x, p.y + d),
                    Pos2::new(p.x - d, p.y),
                ];
                painter.add(egui::Shape::convex_polygon(
                    diamond,
                    PERTURB_COLOR,
                    Stroke::new(1.0, Color32::WHITE),
                ));
                painter.text(
                    p + Vec2::new(0.0, 13.0),
                    Align2::CENTER_TOP,
                    format!("Pert:e{edge_id}"),
                    FontId::monospace(8.5),
                    PERTURB_COLOR,
                );
            }
            DagNodeKind::TruncatedAncestor { missing_parent_id } => {
                let trap = vec![
                    Pos2::new(p.x - 16.0, p.y - 8.0),
                    Pos2::new(p.x + 16.0, p.y - 8.0),
                    Pos2::new(p.x + 22.0, p.y + 8.0),
                    Pos2::new(p.x - 22.0, p.y + 8.0),
                ];
                painter.add(egui::Shape::convex_polygon(
                    trap,
                    Color32::from_rgb(82, 60, 28),
                    Stroke::new(1.2, TRUNC_COLOR),
                ));
                painter.text(
                    p,
                    Align2::CENTER_CENTER,
                    format!("trunc:{missing_parent_id}"),
                    FontId::monospace(7.5),
                    TRUNC_COLOR,
                );
            }
        }
    }

    if let Some(node) = hovered_node {
        let tip = match &node.kind {
            DagNodeKind::Seed => "Seed edges (birth_depth = 0)".to_owned(),
            DagNodeKind::Event(rec) => format!(
                "Event e{} (step {}, depth {})\nconsumed={:?}\ncreated_edges={:?}\ncreated_nodes={:?}\nparents={:?}\nClick to select & cross-highlight.",
                rec.id,
                rec.step_index,
                rec.birth_depth,
                rec.consumed_edges,
                rec.created_edges,
                rec.created_nodes,
                rec.parent_events
            ),
            DagNodeKind::ExternalPerturbation {
                edge_id,
                birth_depth,
            } => format!(
                "ExternalPerturbation edge e{edge_id}\ninherited birth_depth={birth_depth} (not counted in total_events)"
            ),
            DagNodeKind::TruncatedAncestor { missing_parent_id } => format!(
                "TruncatedAncestor (evicted event e{missing_parent_id} < window_floor)\nNever confused with Seed."
            ),
        };
        response.on_hover_text(tip);
    }

    clicked_event
}
