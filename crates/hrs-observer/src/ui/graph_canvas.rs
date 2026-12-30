use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::{PI, TAU};

use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use hrs_core::{EdgeProvenance, ResolvedProvenance, UniverseView};
use hrs_rules::{EdgeId, NodeId};

use crate::fork::{ForkDiffVisualModel, ForkSandbox, ForkViewMode};
use crate::layout::LayoutEngine2D;
use crate::session::UniverseSource;

/// Read-only 2D camera state for panning and zooming a graph viewport.
#[derive(Debug, Clone, Copy)]
pub struct Camera2D {
    pub center: [f32; 2],
    pub zoom: f32,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            zoom: 1.0,
        }
    }
}

impl Camera2D {
    #[must_use]
    pub fn world_to_screen(self, rect: Rect, world: [f32; 2]) -> Pos2 {
        let mid = rect.center();
        Pos2::new(
            mid.x + (world[0] - self.center[0]) * self.zoom,
            mid.y + (world[1] - self.center[1]) * self.zoom,
        )
    }

    #[must_use]
    pub fn screen_to_world(self, rect: Rect, screen: Pos2) -> [f32; 2] {
        let mid = rect.center();
        [
            (screen.x - mid.x) / self.zoom + self.center[0],
            (screen.y - mid.y) / self.zoom + self.center[1],
        ]
    }

    pub fn fit_bounds(&mut self, bounds: Option<([f32; 2], [f32; 2])>, rect: Rect) {
        let Some((min, max)) = bounds else {
            *self = Self::default();
            return;
        };
        self.center = [0.5 * (min[0] + max[0]), 0.5 * (min[1] + max[1])];
        let w = (max[0] - min[0]).max(80.0);
        let h = (max[1] - min[1]).max(80.0);
        let zx = (rect.width() * 0.80) / w;
        let zy = (rect.height() * 0.80) / h;
        self.zoom = zx.min(zy).clamp(0.05, 5.0);
    }

    pub fn apply_pan_zoom(
        &mut self,
        response: &Response,
        rect: Rect,
        ui: &Ui,
        allow_primary_pan: bool,
    ) {
        if response.hovered() {
            let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll_y.abs() > 0.01 {
                let factor = (scroll_y * 0.002).exp();
                let before = ui
                    .input(|i| i.pointer.hover_pos())
                    .map(|p| (p, self.screen_to_world(rect, p)));
                self.zoom = (self.zoom * factor).clamp(0.05, 8.0);
                if let Some((cursor, world_before)) = before {
                    let world_after = self.screen_to_world(rect, cursor);
                    self.center[0] += world_before[0] - world_after[0];
                    self.center[1] += world_before[1] - world_after[1];
                }
            }
        }
        let drag_middle = response.dragged_by(egui::PointerButton::Middle);
        let drag_right = response.dragged_by(egui::PointerButton::Secondary);
        let drag_primary = allow_primary_pan && response.dragged_by(egui::PointerButton::Primary);
        if drag_middle || drag_right || drag_primary {
            let delta = response.drag_delta();
            self.center[0] -= delta.x / self.zoom;
            self.center[1] -= delta.y / self.zoom;
        }
    }
}

/// User interactions returned from a graph canvas frame.
#[derive(Debug, Default)]
pub struct GraphCanvasAction {
    pub clicked_edge: Option<EdgeId>,
    pub clicked_edge_source: Option<UniverseSource>,
    pub hovered_edge: Option<EdgeId>,
}

/// Render options passed read-only from `ObserverSession` to graph canvases.
#[derive(Debug, Clone)]
pub struct GraphRenderOptions<'a> {
    pub in_fork_mode: bool,
    pub show_edge_ids: bool,
    pub show_provenance_colors: bool,
    pub selected_edge: Option<EdgeId>,
    pub selected_edge_source: Option<UniverseSource>,
    pub highlight_edges: &'a BTreeSet<EdgeId>,
    pub highlight_nodes: &'a BTreeSet<NodeId>,
    pub defect_nodes: &'a BTreeSet<NodeId>,
    pub defects_source: Option<UniverseSource>,
    pub sync_side_by_side: bool,
}

const BG_COLOR: Color32 = Color32::from_rgb(18, 22, 28);
const GRID_COLOR: Color32 = Color32::from_rgb(30, 36, 46);
const DOCK_RING_COLOR: Color32 = Color32::from_rgb(66, 80, 98);
const NODE_ACTIVE_COLOR: Color32 = Color32::from_rgb(122, 185, 245);
const NODE_ISOLATED_COLOR: Color32 = Color32::from_rgb(155, 165, 180);
const NODE_PINNED_RING: Color32 = Color32::from_rgb(245, 200, 90);
const NODE_HIGHLIGHT_RING: Color32 = Color32::from_rgb(255, 224, 102);
const NODE_DEFECT_RING: Color32 = Color32::from_rgb(255, 122, 92);
const NODE_BASELINE_NEW: Color32 = Color32::from_rgb(76, 175, 255);
const NODE_PERTURBED_NEW: Color32 = Color32::from_rgb(255, 118, 186);
const NODE_BOUNDARY_RING: Color32 = Color32::from_rgb(255, 184, 72);

const EDGE_SEED_COLOR: Color32 = Color32::from_rgb(106, 198, 132);
const EDGE_EVENT_COLOR: Color32 = Color32::from_rgb(112, 164, 228);
const EDGE_PERTURB_COLOR: Color32 = Color32::from_rgb(240, 88, 190);
const EDGE_TRUNC_COLOR: Color32 = Color32::from_rgb(218, 164, 82);
const EDGE_UNIFORM_COLOR: Color32 = Color32::from_rgb(138, 152, 172);
const EDGE_DIFF_SHARED_COMMON: Color32 = Color32::from_rgb(78, 92, 112);
const EDGE_DIFF_BASELINE_ONLY: Color32 = Color32::from_rgb(68, 182, 255);
const EDGE_DIFF_PERTURBED_ONLY: Color32 = Color32::from_rgb(255, 122, 86);
const EDGE_BASELINE_POST: Color32 = Color32::from_rgb(64, 140, 210);
const EDGE_PERTURBED_POST: Color32 = Color32::from_rgb(228, 96, 176);
const EDGE_HIGHLIGHT_COLOR: Color32 = Color32::from_rgb(255, 226, 98);

struct GroupedEdge {
    id: EdgeId,
    from: NodeId,
    to: NodeId,
    provenance: EdgeProvenance,
}

/// Renders the main read-only 2D graph viewport.
pub fn show_single_graph(
    ui: &mut Ui,
    view: UniverseView<'_>,
    layout: &mut LayoutEngine2D,
    camera: &mut Camera2D,
    opts: &GraphRenderOptions<'_>,
    dragging_node: &mut Option<NodeId>,
    pane_title: Option<&str>,
) -> GraphCanvasAction {
    let available = ui.available_size();
    let size = Vec2::new(available.x.max(120.0), available.y.max(120.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 0.0, BG_COLOR);
    draw_subtle_grid(&painter, rect, *camera);

    let dock_screen_r = layout.dock_radius() * camera.zoom;
    let origin = camera.world_to_screen(rect, [0.0, 0.0]);
    draw_dashed_circle(&painter, origin, dock_screen_r, DOCK_RING_COLOR);
    painter.text(
        Pos2::new(origin.x, origin.y - dock_screen_r - 8.0),
        Align2::CENTER_BOTTOM,
        "Isolated Node Docking Ring (INV-06)",
        FontId::proportional(10.0),
        Color32::from_rgb(122, 138, 158),
    );

    // Optional read-only node drag/pinning strictly inside LayoutEngine2D.
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(pos) = response.interact_pointer_pos()
    {
        *dragging_node = hit_test_node(view, layout, *camera, rect, pos, 11.0);
    }
    if let Some(nid) = *dragging_node {
        if response.dragged_by(egui::PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            let world = camera.screen_to_world(rect, pos);
            layout.pin_node(nid, world);
        } else {
            *dragging_node = None;
        }
    }
    camera.apply_pan_zoom(&response, rect, ui, dragging_node.is_none());

    let throttled = layout.is_throttled();
    let hover_pos = response.hover_pos();
    let mut best_edge: Option<(EdgeId, f32)> = None;

    // Group edges by unordered endpoint pair so parallel/antiparallel edges curve cleanly.
    let mut pair_groups: BTreeMap<(NodeId, NodeId), Vec<GroupedEdge>> = BTreeMap::new();
    for edge in view.alive_edges() {
        let [u, v] = edge.endpoints;
        let key = if u <= v { (u, v) } else { (v, u) };
        pair_groups.entry(key).or_default().push(GroupedEdge {
            id: edge.id,
            from: u,
            to: v,
            provenance: edge.provenance,
        });
    }

    for ((ka, kb), group) in &pair_groups {
        let is_self_loop = ka == kb;
        let Some(pa) = layout.position(*ka) else {
            continue;
        };
        let Some(pb) = layout.position(*kb) else {
            continue;
        };
        let sa = camera.world_to_screen(rect, pa);
        let sb = camera.world_to_screen(rect, pb);

        let mult = group.len();
        let collapse_dense = throttled || mult > 6;

        if is_self_loop {
            for (slot, edge) in group.iter().enumerate() {
                let eid = edge.id;
                let prov = edge.provenance;
                if collapse_dense && slot >= 2 {
                    break;
                }
                let base_color =
                    if opts.highlight_edges.contains(&eid) || opts.selected_edge == Some(eid) {
                        EDGE_HIGHLIGHT_COLOR
                    } else if opts.show_provenance_colors {
                        provenance_color(view.resolve_edge_provenance(eid), prov)
                    } else {
                        EDGE_UNIFORM_COLOR
                    };
                let pts = self_loop_points(sa, slot, camera.zoom.clamp(0.4, 2.0));
                let stroke_w =
                    if opts.selected_edge == Some(eid) || opts.highlight_edges.contains(&eid) {
                        2.6
                    } else {
                        1.5
                    };
                painter.add(egui::Shape::line(
                    pts.clone(),
                    Stroke::new(stroke_w, base_color),
                ));
                draw_arrowhead(
                    &painter,
                    pts[pts.len() - 2],
                    pts[pts.len() - 1],
                    base_color,
                    6.0,
                );
                if let Some(hp) = hover_pos {
                    let dist = dist_to_polyline(hp, &pts);
                    if dist < 9.0 && best_edge.is_none_or(|(_, d)| dist < d) {
                        best_edge = Some((eid, dist));
                    }
                }
                if slot == 0 && (opts.show_edge_ids || (collapse_dense && mult > 1)) {
                    let label = if collapse_dense && mult > 1 {
                        format!("loop x{mult}")
                    } else {
                        format!("e{eid}")
                    };
                    painter.text(
                        pts[pts.len() / 2],
                        Align2::CENTER_BOTTOM,
                        label,
                        FontId::monospace(9.5),
                        base_color,
                    );
                }
            }
            continue;
        }

        let draw_count = if collapse_dense { 1 } else { mult };
        for (slot, edge) in group.iter().take(draw_count).enumerate() {
            let eid = edge.id;
            let u = edge.from;
            let v = edge.to;
            let prov = edge.provenance;
            let (p_from, p_to) = if u == *ka && v == *kb {
                (sa, sb)
            } else {
                (sb, sa)
            };
            let is_hl = opts.selected_edge == Some(eid) || opts.highlight_edges.contains(&eid);
            let color = if is_hl {
                EDGE_HIGHLIGHT_COLOR
            } else if opts.show_provenance_colors {
                provenance_color(view.resolve_edge_provenance(eid), prov)
            } else {
                EDGE_UNIFORM_COLOR
            };
            let width = if is_hl { 2.6 } else { 1.4 };

            let offset_idx = if draw_count == 1 {
                0.0
            } else {
                (slot as f32) - 0.5 * ((draw_count - 1) as f32)
            };
            // Stable perpendicular normal derived from canonical endpoint ordering (ka, kb).
            let dir_vec = sb - sa;
            let len = dir_vec.length().max(1.0);
            let normal = Vec2::new(-dir_vec.y / len, dir_vec.x / len);
            let curve_offset = offset_idx * 18.0 * camera.zoom.clamp(0.45, 1.5);
            let pts = edge_curve_points(p_from, p_to, normal, curve_offset);
            let mid = pts[pts.len() / 2];

            painter.add(egui::Shape::line(pts.clone(), Stroke::new(width, color)));
            if pts.len() >= 2 {
                let tail = pts[pts.len() - 2];
                let head = pts[pts.len() - 1];
                let tip = shorten_end(tail, head, 6.5 * camera.zoom.clamp(0.6, 1.4));
                draw_arrowhead(
                    &painter,
                    tail,
                    tip,
                    color,
                    6.0 * camera.zoom.clamp(0.6, 1.2),
                );
            }

            if let Some(hp) = hover_pos {
                let dist = dist_to_polyline(hp, &pts);
                if dist < 8.5 && best_edge.is_none_or(|(_, d)| dist < d) {
                    best_edge = Some((eid, dist));
                }
            }

            if collapse_dense && mult > 1 {
                painter.text(
                    mid + Vec2::new(0.0, -4.0),
                    Align2::CENTER_BOTTOM,
                    format!("x{mult}"),
                    FontId::monospace(10.0),
                    Color32::from_rgb(235, 240, 248),
                );
            } else if opts.show_edge_ids {
                painter.text(
                    mid + Vec2::new(0.0, -3.0),
                    Align2::CENTER_BOTTOM,
                    format!("e{eid}"),
                    FontId::monospace(9.0),
                    color,
                );
            }
        }
    }

    // Draw nodes on top of edges so labels & pins stay crisp.
    let node_r = (5.0 * camera.zoom.sqrt()).clamp(3.2, 9.0);
    for nid in view.node_ids() {
        let Some(p) = layout.position(nid) else {
            continue;
        };
        let sp = camera.world_to_screen(rect, p);
        if !rect.expand(24.0).contains(sp) {
            continue;
        }
        let is_isolated = view.total_degree(nid) == 0;
        let fill = if is_isolated {
            NODE_ISOLATED_COLOR
        } else {
            NODE_ACTIVE_COLOR
        };
        painter.circle_filled(sp, node_r, fill);

        if opts.defect_nodes.contains(&nid) {
            painter.circle_stroke(sp, node_r + 3.5, Stroke::new(1.8, NODE_DEFECT_RING));
        }
        if opts.highlight_nodes.contains(&nid) {
            painter.circle_stroke(sp, node_r + 2.5, Stroke::new(1.8, NODE_HIGHLIGHT_RING));
        }
        if layout.is_pinned(nid) {
            painter.circle_stroke(sp, node_r + 1.8, Stroke::new(1.4, NODE_PINNED_RING));
        }

        if view.total_node_count() <= 120 || is_isolated {
            painter.text(
                sp + Vec2::new(node_r + 3.0, 0.0),
                Align2::LEFT_CENTER,
                format!("n{nid}"),
                FontId::monospace(9.5),
                if is_isolated {
                    NODE_ISOLATED_COLOR
                } else {
                    Color32::from_rgb(198, 210, 224)
                },
            );
        }
    }

    if let Some(title) = pane_title {
        draw_badge(
            &painter,
            Pos2::new(rect.left() + 10.0, rect.top() + 10.0),
            title,
            Color32::from_rgb(38, 48, 62),
            Color32::from_rgb(220, 232, 245),
        );
    }

    if throttled {
        draw_badge(
            &painter,
            Pos2::new(rect.left() + 10.0, rect.bottom() - 28.0),
            "Visual Throttle Active (>5,000 edges — read-only)",
            Color32::from_rgb(112, 74, 24),
            Color32::from_rgb(255, 220, 150),
        );
    }

    let hovered_edge = best_edge.map(|(eid, _)| eid);
    if let Some(eid) = hovered_edge
        && let Some(rec) = view.edge(eid)
    {
        let prov = view.resolve_edge_provenance(eid);
        let hint = if rec.endpoints[0] == rec.endpoints[1] {
            "Self-loop: flip is a no-op"
        } else if opts.in_fork_mode {
            "Click to inspect edge"
        } else {
            "Click to Fork & Flip"
        };
        response.clone().on_hover_text(format!(
            "Edge e{eid}: n{} -> n{}\ndepth={} | {:?}\n{hint}",
            rec.endpoints[0], rec.endpoints[1], rec.birth_depth, prov
        ));
    }

    let clicked_edge = if response.clicked() && !response.dragged() {
        hovered_edge
    } else {
        None
    };

    GraphCanvasAction {
        clicked_edge,
        clicked_edge_source: None,
        hovered_edge,
    }
}

/// Renders the active Fork & Flip sandbox using the strictly isolation-safe view mode.
pub fn show_fork_canvas(
    ui: &mut Ui,
    fork: &mut ForkSandbox,
    main_camera: &mut Camera2D,
    secondary_camera: &mut Camera2D,
    opts: &GraphRenderOptions<'_>,
    dragging_baseline: &mut Option<NodeId>,
    dragging_perturbed: &mut Option<NodeId>,
) -> GraphCanvasAction {
    let model = fork.visual_model();
    match model.effective_view_mode {
        ForkViewMode::SideBySide => {
            let empty_edges: BTreeSet<EdgeId> = BTreeSet::new();
            let empty_nodes: BTreeSet<NodeId> = BTreeSet::new();
            let baseline_opts = GraphRenderOptions {
                in_fork_mode: true,
                show_edge_ids: opts.show_edge_ids,
                show_provenance_colors: opts.show_provenance_colors,
                selected_edge: if opts.selected_edge_source == Some(UniverseSource::ForkBaseline) {
                    opts.selected_edge
                } else {
                    None
                },
                selected_edge_source: Some(UniverseSource::ForkBaseline),
                highlight_edges: &empty_edges,
                highlight_nodes: &empty_nodes,
                defect_nodes: if opts.defects_source == Some(UniverseSource::ForkBaseline) {
                    opts.defect_nodes
                } else {
                    &empty_nodes
                },
                defects_source: opts.defects_source,
                sync_side_by_side: opts.sync_side_by_side,
            };
            let perturbed_opts = GraphRenderOptions {
                in_fork_mode: true,
                show_edge_ids: opts.show_edge_ids,
                show_provenance_colors: opts.show_provenance_colors,
                selected_edge: if opts.selected_edge_source == Some(UniverseSource::ForkPerturbed) {
                    opts.selected_edge
                } else {
                    None
                },
                selected_edge_source: Some(UniverseSource::ForkPerturbed),
                highlight_edges: opts.highlight_edges,
                highlight_nodes: opts.highlight_nodes,
                defect_nodes: if opts.defects_source == Some(UniverseSource::ForkPerturbed) {
                    opts.defect_nodes
                } else {
                    &empty_nodes
                },
                defects_source: opts.defects_source,
                sync_side_by_side: opts.sync_side_by_side,
            };

            let mut action = GraphCanvasAction::default();
            let avail = ui.available_size();
            let half_w = ((avail.x - 6.0) * 0.5).max(120.0);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(half_w, avail.y.max(120.0)),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let a = show_single_graph(
                            ui,
                            fork.baseline.view(),
                            &mut fork.baseline_layout,
                            main_camera,
                            &baseline_opts,
                            dragging_baseline,
                            Some(&format!(
                                "Baseline | {:?} | edges {}",
                                fork.baseline.view().last_status(),
                                fork.baseline.view().alive_edge_count()
                            )),
                        );
                        if a.clicked_edge.is_some() {
                            action.clicked_edge = a.clicked_edge;
                            action.clicked_edge_source = Some(UniverseSource::ForkBaseline);
                        }
                    },
                );
                if opts.sync_side_by_side {
                    *secondary_camera = *main_camera;
                }
                ui.separator();
                ui.allocate_ui_with_layout(
                    Vec2::new(half_w, avail.y.max(120.0)),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        let a = show_single_graph(
                            ui,
                            fork.perturbed.view(),
                            &mut fork.perturbed_layout,
                            secondary_camera,
                            &perturbed_opts,
                            dragging_perturbed,
                            Some(&format!(
                                "Perturbed (e{} flipped) | {:?} | edges {}",
                                fork.flipped_edge_id,
                                fork.perturbed.view().last_status(),
                                fork.perturbed.view().alive_edge_count()
                            )),
                        );
                        if a.clicked_edge.is_some() {
                            action.clicked_edge = a.clicked_edge;
                            action.clicked_edge_source = Some(UniverseSource::ForkPerturbed);
                        }
                    },
                );
                if opts.sync_side_by_side {
                    *main_camera = *secondary_camera;
                }
            });
            action
        }
        ForkViewMode::ConservativeOverlay | ForkViewMode::ExpandingSharedHighlight => {
            show_isolated_diff_canvas(ui, fork, &model, main_camera, opts)
        }
    }
}

fn show_isolated_diff_canvas(
    ui: &mut Ui,
    fork: &mut ForkSandbox,
    model: &ForkDiffVisualModel,
    camera: &mut Camera2D,
    _opts: &GraphRenderOptions<'_>,
) -> GraphCanvasAction {
    let available = ui.available_size();
    let size = Vec2::new(available.x.max(120.0), available.y.max(120.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 0.0, BG_COLOR);
    draw_subtle_grid(&painter, rect, *camera);
    camera.apply_pan_zoom(&response, rect, ui, true);

    let dock_r = fork
        .baseline_layout
        .dock_radius()
        .max(fork.perturbed_layout.dock_radius());
    draw_dashed_circle(
        &painter,
        camera.world_to_screen(rect, [0.0, 0.0]),
        dock_r * camera.zoom,
        DOCK_RING_COLOR,
    );

    // 1. Draw V_shared x V_shared edges strictly over shared coordinates.
    for diff in &model.shared_edge_diffs {
        let Some(p_from) = fork.baseline_layout.position(diff.from) else {
            continue;
        };
        let Some(p_to) = fork.baseline_layout.position(diff.to) else {
            continue;
        };
        let sf = camera.world_to_screen(rect, p_from);
        let st = camera.world_to_screen(rect, p_to);

        if diff.from == diff.to {
            let pts = self_loop_points(sf, 0, camera.zoom.clamp(0.4, 2.0));
            let color = if diff.baseline_only_count > 0 || diff.perturbed_only_count > 0 {
                EDGE_DIFF_PERTURBED_ONLY
            } else {
                EDGE_DIFF_SHARED_COMMON
            };
            painter.add(egui::Shape::line(pts, Stroke::new(1.5, color)));
            continue;
        }

        let dir_vec = st - sf;
        let len = dir_vec.length().max(1.0);
        let normal = Vec2::new(-dir_vec.y / len, dir_vec.x / len);

        if diff.common_count > 0 {
            let pts = edge_curve_points(sf, st, normal, 0.0);
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.1, EDGE_DIFF_SHARED_COMMON),
            ));
        }
        if diff.baseline_only_count > 0 {
            let pts = edge_curve_points(sf, st, normal, -12.0 * camera.zoom.clamp(0.5, 1.5));
            painter.add(egui::Shape::line(
                pts.clone(),
                Stroke::new(2.2, EDGE_DIFF_BASELINE_ONLY),
            ));
            let tip = shorten_end(pts[pts.len() - 2], pts[pts.len() - 1], 6.0);
            draw_arrowhead(
                &painter,
                pts[pts.len() - 2],
                tip,
                EDGE_DIFF_BASELINE_ONLY,
                6.0,
            );
        }
        if diff.perturbed_only_count > 0 {
            let color = if diff.includes_perturbation_origin {
                EDGE_PERTURB_COLOR
            } else {
                EDGE_DIFF_PERTURBED_ONLY
            };
            let pts = edge_curve_points(sf, st, normal, 12.0 * camera.zoom.clamp(0.5, 1.5));
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.4, color)));
            let tip = shorten_end(pts[pts.len() - 2], pts[pts.len() - 1], 6.0);
            draw_arrowhead(&painter, pts[pts.len() - 2], tip, color, 6.0);
        }
    }

    // 2. For ExpandingSharedHighlight: draw post-fork new nodes & edges in strictly separated
    //    replica positions (BaselineNew shifted left-wing, PerturbedNew shifted right-wing) so
    //    identical raw NodeIds from divergent replicas can NEVER collide visually!
    if model.effective_view_mode == ForkViewMode::ExpandingSharedHighlight {
        let wing_offset = (dock_r * 0.65).max(110.0);
        draw_replica_post_fork_layer(
            &painter,
            rect,
            *camera,
            fork.baseline.view(),
            &fork.baseline_layout,
            &model.v_shared_nodes,
            [-wing_offset, 0.0],
            NODE_BASELINE_NEW,
            EDGE_BASELINE_POST,
            "B+",
        );
        draw_replica_post_fork_layer(
            &painter,
            rect,
            *camera,
            fork.perturbed.view(),
            &fork.perturbed_layout,
            &model.v_shared_nodes,
            [wing_offset, 0.0],
            NODE_PERTURBED_NEW,
            EDGE_PERTURBED_POST,
            "P+",
        );
    }

    // 3. Draw V_shared nodes on top (with amber halo where post-fork boundary degree diverges).
    let node_r = (5.0 * camera.zoom.sqrt()).clamp(3.2, 9.0);
    for &nid in &model.v_shared_nodes {
        let Some(p) = fork.baseline_layout.position(nid) else {
            continue;
        };
        let sp = camera.world_to_screen(rect, p);
        painter.circle_filled(sp, node_r, NODE_ACTIVE_COLOR);
        if model.boundary_diverged_shared_nodes.contains_key(&nid) {
            painter.circle_stroke(sp, node_r + 3.5, Stroke::new(2.0, NODE_BOUNDARY_RING));
        }
        if model.v_shared_nodes.len() <= 120 {
            painter.text(
                sp + Vec2::new(node_r + 3.0, 0.0),
                Align2::LEFT_CENTER,
                format!("n{nid}"),
                FontId::monospace(9.5),
                Color32::from_rgb(200, 212, 224),
            );
        }
    }

    // Header & legend badges.
    let mode_label = model.effective_view_mode.label();
    draw_badge(
        &painter,
        Pos2::new(rect.left() + 10.0, rect.top() + 10.0),
        &format!(
            "Fork {mode_label} | Blue: Baseline-only | Orange: Perturbed-only | Magenta: ExternalPerturbation"
        ),
        Color32::from_rgb(38, 48, 62),
        Color32::from_rgb(228, 236, 246),
    );
    if let Some(ref warn) = model.warning_banner {
        draw_badge(
            &painter,
            Pos2::new(rect.left() + 10.0, rect.top() + 36.0),
            warn,
            Color32::from_rgb(96, 48, 68),
            Color32::from_rgb(255, 206, 228),
        );
    }

    GraphCanvasAction::default()
}

#[allow(clippy::too_many_arguments)]
fn draw_replica_post_fork_layer(
    painter: &Painter,
    rect: Rect,
    camera: Camera2D,
    view: UniverseView<'_>,
    layout: &LayoutEngine2D,
    v_shared: &BTreeSet<NodeId>,
    new_node_offset: [f32; 2],
    node_color: Color32,
    edge_color: Color32,
    prefix: &str,
) {
    let pos_for = |nid: NodeId| -> Option<Pos2> {
        let p = layout.position(nid)?;
        let world = if v_shared.contains(&nid) {
            p
        } else {
            [p[0] + new_node_offset[0], p[1] + new_node_offset[1]]
        };
        Some(camera.world_to_screen(rect, world))
    };

    for edge in view.alive_edges() {
        let [u, v] = edge.endpoints;
        if v_shared.contains(&u) && v_shared.contains(&v) {
            continue;
        }
        let (Some(su), Some(sv)) = (pos_for(u), pos_for(v)) else {
            continue;
        };
        painter.line_segment([su, sv], Stroke::new(1.1, edge_color.linear_multiply(0.75)));
    }

    let r = (4.4 * camera.zoom.sqrt()).clamp(2.8, 7.5);
    for nid in view.node_ids() {
        if v_shared.contains(&nid) {
            continue;
        }
        let Some(sp) = pos_for(nid) else {
            continue;
        };
        painter.circle_filled(sp, r, node_color);
        painter.circle_stroke(sp, r + 1.5, Stroke::new(1.0, Color32::WHITE));
        if view.total_node_count() <= 140 {
            painter.text(
                sp + Vec2::new(r + 2.5, 0.0),
                Align2::LEFT_CENTER,
                format!("{prefix}:{nid}"),
                FontId::monospace(8.5),
                node_color,
            );
        }
    }
}

fn provenance_color(resolved: Option<ResolvedProvenance>, raw: EdgeProvenance) -> Color32 {
    match resolved {
        Some(ResolvedProvenance::Seed) => EDGE_SEED_COLOR,
        Some(ResolvedProvenance::Event(_)) => EDGE_EVENT_COLOR,
        Some(ResolvedProvenance::ExternalPerturbation) => EDGE_PERTURB_COLOR,
        Some(ResolvedProvenance::TruncatedAncestor) => EDGE_TRUNC_COLOR,
        None => match raw {
            EdgeProvenance::Seed => EDGE_SEED_COLOR,
            EdgeProvenance::Event(_) => EDGE_EVENT_COLOR,
            EdgeProvenance::ExternalPerturbation => EDGE_PERTURB_COLOR,
        },
    }
}

fn hit_test_node(
    view: UniverseView<'_>,
    layout: &LayoutEngine2D,
    camera: Camera2D,
    rect: Rect,
    pointer: Pos2,
    radius: f32,
) -> Option<NodeId> {
    let mut best: Option<(NodeId, f32)> = None;
    for nid in view.node_ids() {
        let Some(p) = layout.position(nid) else {
            continue;
        };
        let sp = camera.world_to_screen(rect, p);
        let d = sp.distance(pointer);
        if d <= radius && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((nid, d));
        }
    }
    best.map(|(nid, _)| nid)
}

fn edge_curve_points(from: Pos2, to: Pos2, normal: Vec2, offset: f32) -> Vec<Pos2> {
    if offset.abs() < 0.5 {
        return vec![from, to];
    }
    let mid = Pos2::new(0.5 * (from.x + to.x), 0.5 * (from.y + to.y)) + normal * offset;
    let segs = 12_usize;
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let t = (i as f32) / (segs as f32);
        let it = 1.0 - t;
        pts.push(Pos2::new(
            it * it * from.x + 2.0 * it * t * mid.x + t * t * to.x,
            it * it * from.y + 2.0 * it * t * mid.y + t * t * to.y,
        ));
    }
    pts
}

fn self_loop_points(center: Pos2, slot: usize, scale: f32) -> Vec<Pos2> {
    let base_angle = -PI * 0.5 + (slot as f32) * 0.7;
    let loop_r = (14.0 + (slot as f32) * 5.0) * scale;
    let loop_center = Pos2::new(
        center.x + loop_r * base_angle.cos(),
        center.y + loop_r * base_angle.sin(),
    );
    let segs = 14_usize;
    let mut pts = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let a = base_angle + PI + TAU * (i as f32) / (segs as f32);
        pts.push(Pos2::new(
            loop_center.x + loop_r * a.cos(),
            loop_center.y + loop_r * a.sin(),
        ));
    }
    pts
}

fn draw_arrowhead(painter: &Painter, from: Pos2, tip: Pos2, color: Color32, size: f32) {
    let d = tip - from;
    let len = d.length();
    if len < 1.0e-3 {
        return;
    }
    let dir = d / len;
    let perp = Vec2::new(-dir.y, dir.x);
    let p1 = tip - dir * size + perp * (size * 0.45);
    let p2 = tip - dir * size - perp * (size * 0.45);
    painter.add(egui::Shape::convex_polygon(
        vec![tip, p1, p2],
        color,
        Stroke::NONE,
    ));
}

fn shorten_end(from: Pos2, to: Pos2, amount: f32) -> Pos2 {
    let d = to - from;
    let len = d.length();
    if len <= amount + 1.0 {
        to
    } else {
        to - (d / len) * amount
    }
}

fn dist_to_polyline(p: Pos2, pts: &[Pos2]) -> f32 {
    let mut best = f32::INFINITY;
    for pair in pts.windows(2) {
        let d = dist_to_segment(p, pair[0], pair[1]);
        if d < best {
            best = d;
        }
    }
    best
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1.0e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    p.distance(proj)
}

fn draw_subtle_grid(painter: &Painter, rect: Rect, camera: Camera2D) {
    let step_world = 80.0_f32;
    let min_w = camera.screen_to_world(rect, rect.left_top());
    let max_w = camera.screen_to_world(rect, rect.right_bottom());
    let start_x = (min_w[0] / step_world).floor() * step_world;
    let start_y = (min_w[1] / step_world).floor() * step_world;

    let mut x = start_x;
    let mut guard = 0;
    while x <= max_w[0] && guard < 120 {
        let sx = camera.world_to_screen(rect, [x, 0.0]).x;
        painter.line_segment(
            [Pos2::new(sx, rect.top()), Pos2::new(sx, rect.bottom())],
            Stroke::new(0.6, GRID_COLOR),
        );
        x += step_world;
        guard += 1;
    }

    let mut y = start_y;
    guard = 0;
    while y <= max_w[1] && guard < 120 {
        let sy = camera.world_to_screen(rect, [0.0, y]).y;
        painter.line_segment(
            [Pos2::new(rect.left(), sy), Pos2::new(rect.right(), sy)],
            Stroke::new(0.6, GRID_COLOR),
        );
        y += step_world;
        guard += 1;
    }
}

fn draw_dashed_circle(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    if radius <= 2.0 {
        return;
    }
    let segs = 48_usize;
    for i in (0..segs).step_by(2) {
        let a0 = TAU * (i as f32) / (segs as f32);
        let a1 = TAU * ((i + 1) as f32) / (segs as f32);
        let p0 = Pos2::new(center.x + radius * a0.cos(), center.y + radius * a0.sin());
        let p1 = Pos2::new(center.x + radius * a1.cos(), center.y + radius * a1.sin());
        painter.line_segment([p0, p1], Stroke::new(1.0, color));
    }
}

fn draw_badge(painter: &Painter, top_left: Pos2, text: &str, bg: Color32, fg: Color32) {
    let font = FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(text.to_owned(), font, fg);
    let pad = Vec2::new(6.0, 3.0);
    let r = Rect::from_min_size(top_left, galley.size() + pad * 2.0);
    painter.rect_filled(r, 4.0, bg);
    painter.rect_stroke(
        r,
        4.0,
        Stroke::new(0.8, fg.linear_multiply(0.35)),
        StrokeKind::Outside,
    );
    painter.galley(top_left + pad, galley, fg);
}
