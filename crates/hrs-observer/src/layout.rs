use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::TAU;

use hrs_core::UniverseView;
use hrs_metrics::GraphProjection;
use hrs_rules::{EdgeId, EventId, NodeId};

/// Domain-separated salt keeping observer hashes structurally distinct from core PRNG streams.
const OBSERVER_JITTER_DOMAIN_TAG: u64 = 0x51A7_E0B5_E27E_2D01;
const SPLITMIX_MUL_1: u64 = 0xBF58_476D_1CE4_E5B9;
const SPLITMIX_MUL_2: u64 = 0x94D0_49BB_1331_11EB;

const BARNES_HUT_THETA: f32 = 0.7;
const BARNES_HUT_MAX_DEPTH: usize = 16;
const REPULSION_K: f32 = 2_400.0;
const SPRING_K: f32 = 0.055;
const SPRING_REST_LEN: f32 = 64.0;
const GRAVITY_LCC: f32 = 0.016;
const GRAVITY_SECONDARY: f32 = 0.022;
const DAMPING: f32 = 0.82;
const MAX_STEP_DISPLACEMENT: f32 = 18.0;
const MIN_DIST: f32 = 1.0e-3;
const DOCK_PADDING: f32 = 84.0;
const MIN_DOCK_RADIUS: f32 = 155.0;
pub const VISUAL_THROTTLE_EDGE_THRESHOLD: u64 = 5_000;

/// Observer-private deterministic 64-bit hash over `NodeId` (`INV-04`, `INV-05`).
///
/// Never reads or advances the `hrs-core` PRNG state.
#[must_use]
pub const fn observer_node_hash(node_id: NodeId, salt: u64) -> u64 {
    let mut z = (node_id.0 ^ OBSERVER_JITTER_DOMAIN_TAG)
        .wrapping_add(salt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(SPLITMIX_MUL_1);
    z = (z ^ (z >> 27)).wrapping_mul(SPLITMIX_MUL_2);
    z ^ (z >> 31)
}

/// Returns deterministic 2D jitter in `[-magnitude, magnitude]^2` keyed solely by `NodeId`.
#[must_use]
pub fn private_node_jitter(node_id: NodeId, magnitude: f32) -> [f32; 2] {
    let hx = observer_node_hash(node_id, 0x0001);
    let hy = observer_node_hash(node_id, 0x0002);
    let ux = ((hx >> 40) as f32) / ((1_u32 << 24) as f32);
    let uy = ((hy >> 40) as f32) / ((1_u32 << 24) as f32);
    [(ux * 2.0 - 1.0) * magnitude, (uy * 2.0 - 1.0) * magnitude]
}

/// Records which initialization rule placed a node into the 2D layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementSource {
    ColdComponentInit,
    ConsumedEdgeCentroid,
    AliveNeighborCentroid,
    OuterDockingZone,
}

/// Read-only layout iteration budget (`NFR-04`, `INV-05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrottleMode {
    Normal { iterations_per_frame: u32 },
    Throttled { cadence_frames: u64 },
}

impl ThrottleMode {
    #[must_use]
    pub const fn for_edge_count(alive_edges: u64) -> Self {
        if alive_edges <= 1_000 {
            Self::Normal {
                iterations_per_frame: 8,
            }
        } else if alive_edges <= 2_000 {
            Self::Normal {
                iterations_per_frame: 4,
            }
        } else if alive_edges <= VISUAL_THROTTLE_EDGE_THRESHOLD {
            Self::Normal {
                iterations_per_frame: 2,
            }
        } else {
            Self::Throttled { cadence_frames: 4 }
        }
    }

    #[must_use]
    pub const fn is_throttled(self) -> bool {
        matches!(self, Self::Throttled { .. })
    }
}

/// Pure read-only 2D warm-start incremental force-directed layout engine (`INV-05`).
#[derive(Debug, Clone)]
pub struct LayoutEngine2D {
    positions: BTreeMap<NodeId, [f32; 2]>,
    velocities: BTreeMap<NodeId, [f32; 2]>,
    pinned: BTreeSet<NodeId>,
    placement_sources: BTreeMap<NodeId, PlacementSource>,
    prev_edge_endpoints: BTreeMap<EdgeId, [NodeId; 2]>,
    last_seen_next_event_id: EventId,
    dock_radius: f32,
    pub paused: bool,
    frame_counter: u64,
    throttle_mode: ThrottleMode,
}

impl Default for LayoutEngine2D {
    fn default() -> Self {
        Self::new()
    }
}

impl LayoutEngine2D {
    /// Creates an empty layout state ready for cold-start initialization on first view sync.
    #[must_use]
    pub fn new() -> Self {
        Self {
            positions: BTreeMap::new(),
            velocities: BTreeMap::new(),
            pinned: BTreeSet::new(),
            placement_sources: BTreeMap::new(),
            prev_edge_endpoints: BTreeMap::new(),
            last_seen_next_event_id: EventId(0),
            dock_radius: MIN_DOCK_RADIUS,
            paused: false,
            frame_counter: 0,
            throttle_mode: ThrottleMode::Normal {
                iterations_per_frame: 8,
            },
        }
    }

    /// Resets all stored positions, pins, and cached edge endpoints.
    pub fn reset(&mut self) {
        self.positions.clear();
        self.velocities.clear();
        self.pinned.clear();
        self.placement_sources.clear();
        self.prev_edge_endpoints.clear();
        self.last_seen_next_event_id = EventId(0);
        self.dock_radius = MIN_DOCK_RADIUS;
        self.frame_counter = 0;
        self.throttle_mode = ThrottleMode::Normal {
            iterations_per_frame: 8,
        };
    }

    #[must_use]
    pub fn position(&self, node_id: NodeId) -> Option<[f32; 2]> {
        self.positions.get(&node_id).copied()
    }

    #[must_use]
    pub fn positions(&self) -> &BTreeMap<NodeId, [f32; 2]> {
        &self.positions
    }

    #[must_use]
    pub fn placement_source(&self, node_id: NodeId) -> Option<PlacementSource> {
        self.placement_sources.get(&node_id).copied()
    }

    #[must_use]
    pub fn is_pinned(&self, node_id: NodeId) -> bool {
        self.pinned.contains(&node_id)
    }

    #[must_use]
    pub fn pinned_count(&self) -> usize {
        self.pinned.len()
    }

    #[must_use]
    pub const fn dock_radius(&self) -> f32 {
        self.dock_radius
    }

    #[must_use]
    pub const fn throttle_mode(&self) -> ThrottleMode {
        self.throttle_mode
    }

    #[must_use]
    pub const fn is_throttled(&self) -> bool {
        self.throttle_mode.is_throttled()
    }

    #[must_use]
    pub const fn frame_counter(&self) -> u64 {
        self.frame_counter
    }

    /// Pins a node at a visual coordinate (read-only observer state; never touches core).
    pub fn pin_node(&mut self, node_id: NodeId, pos: [f32; 2]) {
        if pos[0].is_finite() && pos[1].is_finite() {
            self.positions.insert(node_id, pos);
            self.velocities.insert(node_id, [0.0, 0.0]);
            self.pinned.insert(node_id);
        }
    }

    /// Releases a previously pinned node back to force relaxation.
    pub fn unpin_node(&mut self, node_id: NodeId) {
        self.pinned.remove(&node_id);
    }

    /// Releases all pinned nodes.
    pub fn clear_pins(&mut self) {
        self.pinned.clear();
    }

    /// Returns the bounding box `(min, max)` over all positioned nodes, if non-empty.
    #[must_use]
    pub fn bounds(&self) -> Option<([f32; 2], [f32; 2])> {
        let mut iter = self.positions.values();
        let first = *iter.next()?;
        let mut min = first;
        let mut max = first;
        for &p in iter {
            min[0] = min[0].min(p[0]);
            min[1] = min[1].min(p[1]);
            max[0] = max[0].max(p[0]);
            max[1] = max[1].max(p[1]);
        }
        Some((min, max))
    }

    /// Synchronizes layout membership, places new nodes via 3-tier fallback, and updates
    /// the outer docking ring for isolated degree-0 nodes (`INV-06`).
    pub fn sync_from_view(&mut self, view: UniverseView<'_>) {
        let proj = GraphProjection::from_view(view);
        self.throttle_mode = ThrottleMode::for_edge_count(view.alive_edge_count());

        if self.positions.is_empty() {
            self.cold_init(&proj);
        } else {
            self.warm_place_new_nodes(view);
        }

        // Remove coordinates for any nodes no longer present (e.g. after switching preset).
        let live_nodes: BTreeSet<NodeId> = proj.nodes.iter().copied().collect();
        self.positions.retain(|nid, _| live_nodes.contains(nid));
        self.velocities.retain(|nid, _| live_nodes.contains(nid));
        self.pinned.retain(|nid| live_nodes.contains(nid));
        self.placement_sources
            .retain(|nid, _| live_nodes.contains(nid));

        // Refresh docking radius based on active node span and dock all isolated degree-0 nodes.
        self.update_docking_ring(&proj);

        // Cache current live edge endpoints strictly for the next incremental frame's Tier-1 lookup.
        self.prev_edge_endpoints.clear();
        for edge in view.alive_edges() {
            self.prev_edge_endpoints.insert(edge.id, edge.endpoints);
        }
        self.last_seen_next_event_id = view.next_event_id();
    }

    /// Syncs membership and runs up to the per-frame force-relaxation iteration budget.
    pub fn relax_step(&mut self, view: UniverseView<'_>) {
        let proj = GraphProjection::from_view(view);
        self.throttle_mode = ThrottleMode::for_edge_count(view.alive_edge_count());

        if self.positions.is_empty() {
            self.cold_init(&proj);
        } else {
            self.warm_place_new_nodes(view);
        }

        let live_nodes: BTreeSet<NodeId> = proj.nodes.iter().copied().collect();
        self.positions.retain(|nid, _| live_nodes.contains(nid));
        self.velocities.retain(|nid, _| live_nodes.contains(nid));
        self.pinned.retain(|nid| live_nodes.contains(nid));
        self.placement_sources
            .retain(|nid, _| live_nodes.contains(nid));

        self.frame_counter = self.frame_counter.saturating_add(1);
        let iterations = if self.paused {
            0
        } else {
            match self.throttle_mode {
                ThrottleMode::Normal {
                    iterations_per_frame,
                } => iterations_per_frame,
                ThrottleMode::Throttled { cadence_frames } => {
                    if cadence_frames > 0 && self.frame_counter.is_multiple_of(cadence_frames) {
                        1
                    } else {
                        0
                    }
                }
            }
        };

        if iterations > 0 && !proj.active_node_indices.is_empty() {
            let pairs = collect_unique_undirected_pairs(view, &proj.node_index);
            let anchors = component_anchors(&proj.active_components);
            for _ in 0..iterations {
                self.relax_one_iteration(&proj, &pairs, &anchors);
            }
        }

        self.update_docking_ring(&proj);

        self.prev_edge_endpoints.clear();
        for edge in view.alive_edges() {
            self.prev_edge_endpoints.insert(edge.id, edge.endpoints);
        }
        self.last_seen_next_event_id = view.next_event_id();
    }

    fn cold_init(&mut self, proj: &GraphProjection) {
        let anchors = component_anchors(&proj.active_components);
        for (comp_idx, comp) in proj.active_components.iter().enumerate() {
            let anchor = anchors[comp_idx];
            let count = comp.len();
            let radius = if count <= 1 {
                0.0
            } else {
                (SPRING_REST_LEN * (count as f32) / TAU).clamp(48.0, 260.0)
            };
            for (slot, &node_idx) in comp.iter().enumerate() {
                let nid = proj.nodes[node_idx];
                let angle = TAU * (slot as f32) / (count.max(1) as f32);
                let jitter = private_node_jitter(nid, 5.0);
                let pos = [
                    anchor[0] + radius * angle.cos() + jitter[0],
                    anchor[1] + radius * angle.sin() + jitter[1],
                ];
                self.positions.insert(nid, pos);
                self.velocities.insert(nid, [0.0, 0.0]);
                self.placement_sources
                    .insert(nid, PlacementSource::ColdComponentInit);
            }
        }

        for (idx, &nid) in proj.nodes.iter().enumerate() {
            if proj.total_degrees[idx] == 0 {
                let pos = docking_slot_by_hash(nid, MIN_DOCK_RADIUS);
                self.positions.insert(nid, pos);
                self.velocities.insert(nid, [0.0, 0.0]);
                self.placement_sources
                    .insert(nid, PlacementSource::OuterDockingZone);
            }
        }
    }

    fn warm_place_new_nodes(&mut self, view: UniverseView<'_>) {
        // Snapshot existing positioned nodes before adding newly arrived ones so new
        // siblings from the same batch fall back deterministically.
        let existing_positions: BTreeMap<NodeId, [f32; 2]> = self.positions.clone();

        // Map newly created nodes to consumed edges from events emitted since last frame.
        let mut created_node_consumed: BTreeMap<NodeId, Vec<EdgeId>> = BTreeMap::new();
        let history = view.history();
        if history.retained_len() > 0 {
            for ev in history.events() {
                if ev.id >= self.last_seen_next_event_id {
                    for &nid in &ev.created_nodes {
                        created_node_consumed
                            .entry(nid)
                            .or_default()
                            .extend(ev.consumed_edges.iter().copied());
                    }
                }
            }
        }

        let mut new_nodes: Vec<NodeId> = Vec::new();
        for nid in view.node_ids() {
            if !self.positions.contains_key(&nid) {
                new_nodes.push(nid);
            }
        }

        for nid in new_nodes {
            // Tier 1: Centroid of consumed-edge endpoints from the prior frame + private jitter.
            let tier1_pos = created_node_consumed.get(&nid).and_then(|consumed| {
                let mut endpoints = BTreeSet::new();
                for eid in consumed {
                    if let Some(&[u, v]) = self.prev_edge_endpoints.get(eid) {
                        if existing_positions.contains_key(&u) {
                            endpoints.insert(u);
                        }
                        if existing_positions.contains_key(&v) {
                            endpoints.insert(v);
                        }
                    }
                }
                centroid_of_nodes(&endpoints, &existing_positions)
            });

            if let Some(center) = tier1_pos {
                let jitter = private_node_jitter(nid, 6.0);
                self.positions
                    .insert(nid, [center[0] + jitter[0], center[1] + jitter[1]]);
                self.velocities.insert(nid, [0.0, 0.0]);
                self.placement_sources
                    .insert(nid, PlacementSource::ConsumedEdgeCentroid);
                continue;
            }

            // Tier 2: Centroid of currently alive, already-positioned neighbors + private jitter.
            let mut alive_neighbors = BTreeSet::new();
            for &eid in view.out_edges(nid).iter().chain(view.in_edges(nid)) {
                if let Some(rec) = view.edge(eid) {
                    let [u, v] = rec.endpoints;
                    if u != nid && existing_positions.contains_key(&u) {
                        alive_neighbors.insert(u);
                    }
                    if v != nid && existing_positions.contains_key(&v) {
                        alive_neighbors.insert(v);
                    }
                }
            }
            if let Some(center) = centroid_of_nodes(&alive_neighbors, &existing_positions) {
                let jitter = private_node_jitter(nid, 8.0);
                self.positions
                    .insert(nid, [center[0] + jitter[0], center[1] + jitter[1]]);
                self.velocities.insert(nid, [0.0, 0.0]);
                self.placement_sources
                    .insert(nid, PlacementSource::AliveNeighborCentroid);
                continue;
            }

            // Tier 3: Outer docking zone keyed by observer-private NodeId hash.
            let pos = docking_slot_by_hash(nid, self.dock_radius.max(MIN_DOCK_RADIUS));
            self.positions.insert(nid, pos);
            self.velocities.insert(nid, [0.0, 0.0]);
            self.placement_sources
                .insert(nid, PlacementSource::OuterDockingZone);
        }
    }

    fn update_docking_ring(&mut self, proj: &GraphProjection) {
        let mut max_active_r = 0.0_f32;
        for &idx in &proj.active_node_indices {
            let nid = proj.nodes[idx];
            if let Some(&p) = self.positions.get(&nid) {
                let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
                if r.is_finite() && r > max_active_r {
                    max_active_r = r;
                }
            }
        }
        self.dock_radius = (max_active_r + DOCK_PADDING).max(MIN_DOCK_RADIUS);

        let isolated: Vec<NodeId> = proj
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(idx, &nid)| (proj.total_degrees[idx] == 0).then_some(nid))
            .collect();
        let count = isolated.len();
        if count == 0 {
            return;
        }
        for (slot, nid) in isolated.into_iter().enumerate() {
            if self.pinned.contains(&nid) {
                continue;
            }
            let angle = TAU * (slot as f32) / (count as f32);
            self.positions.insert(
                nid,
                [
                    self.dock_radius * angle.cos(),
                    self.dock_radius * angle.sin(),
                ],
            );
            self.velocities.insert(nid, [0.0, 0.0]);
        }
    }

    fn relax_one_iteration(
        &mut self,
        proj: &GraphProjection,
        pairs: &[(usize, usize, u64)],
        anchors: &[[f32; 2]],
    ) {
        let n = proj.nodes.len();
        let mut forces = vec![[0.0_f32, 0.0_f32]; n];
        let mut pos_vec = vec![[0.0_f32, 0.0_f32]; n];

        let mut bodies: Vec<BhBody> = Vec::with_capacity(proj.active_node_indices.len());
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for &idx in &proj.active_node_indices {
            let nid = proj.nodes[idx];
            let p = self.positions.get(&nid).copied().unwrap_or([0.0, 0.0]);
            pos_vec[idx] = p;
            min_x = min_x.min(p[0]);
            max_x = max_x.max(p[0]);
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            bodies.push(BhBody {
                node_idx: idx,
                pos: p,
                hash_salt: nid.0,
            });
        }

        // 1. Repulsive forces via 2D Barnes-Hut quadtree.
        if bodies.len() > 1 {
            let cx = 0.5 * (min_x + max_x);
            let cy = 0.5 * (min_y + max_y);
            let span = (max_x - min_x).max(max_y - min_y).max(2.0);
            let half_size = span * 0.55 + 1.0;

            let mut tree = QuadTree::new(cx, cy, half_size, bodies.len());
            for body in &bodies {
                tree.insert(0, *body, 0);
            }
            for body in &bodies {
                let f = tree.compute_repulsion(0, *body, BARNES_HUT_THETA, REPULSION_K);
                forces[body.node_idx][0] += f[0];
                forces[body.node_idx][1] += f[1];
            }
        }

        // 2. Spring attraction on unique undirected pairs (self-loops excluded).
        for &(u, v, mult) in pairs {
            if u == v {
                continue;
            }
            let dx = pos_vec[v][0] - pos_vec[u][0];
            let dy = pos_vec[v][1] - pos_vec[u][1];
            let dist = (dx * dx + dy * dy).sqrt().max(MIN_DIST);
            let weight = 1.0 + 0.25 * (mult.max(1) as f32).ln();
            let mag = SPRING_K * weight * (dist - SPRING_REST_LEN);
            let fx = mag * (dx / dist);
            let fy = mag * (dy / dist);
            forces[u][0] += fx;
            forces[u][1] += fy;
            forces[v][0] -= fx;
            forces[v][1] -= fy;
        }

        // 3. Weak centripetal gravity per connected component (prevents drifting off-screen).
        for (comp_idx, comp) in proj.active_components.iter().enumerate() {
            let anchor = anchors[comp_idx];
            let k_g = if comp_idx == 0 {
                GRAVITY_LCC
            } else {
                GRAVITY_SECONDARY
            };
            for &idx in comp {
                forces[idx][0] += k_g * (anchor[0] - pos_vec[idx][0]);
                forces[idx][1] += k_g * (anchor[1] - pos_vec[idx][1]);
            }
        }

        // 4. Damped velocity integration with finite guard and per-step displacement clamp.
        for &idx in &proj.active_node_indices {
            let nid = proj.nodes[idx];
            if self.pinned.contains(&nid) {
                self.velocities.insert(nid, [0.0, 0.0]);
                continue;
            }
            let vel = self.velocities.get(&nid).copied().unwrap_or([0.0, 0.0]);
            let mut vx = (vel[0] + forces[idx][0]) * DAMPING;
            let mut vy = (vel[1] + forces[idx][1]) * DAMPING;
            if !vx.is_finite() || !vy.is_finite() {
                vx = 0.0;
                vy = 0.0;
            }
            let speed = (vx * vx + vy * vy).sqrt();
            if speed > MAX_STEP_DISPLACEMENT {
                let scale = MAX_STEP_DISPLACEMENT / speed;
                vx *= scale;
                vy *= scale;
            }
            let mut nx = pos_vec[idx][0] + vx;
            let mut ny = pos_vec[idx][1] + vy;
            if !nx.is_finite() || !ny.is_finite() {
                nx = pos_vec[idx][0];
                ny = pos_vec[idx][1];
                vx = 0.0;
                vy = 0.0;
            }
            self.positions.insert(nid, [nx, ny]);
            self.velocities.insert(nid, [vx, vy]);
        }
    }
}

fn centroid_of_nodes(
    nodes: &BTreeSet<NodeId>,
    positions: &BTreeMap<NodeId, [f32; 2]>,
) -> Option<[f32; 2]> {
    if nodes.is_empty() {
        return None;
    }
    let mut sx = 0.0_f64;
    let mut sy = 0.0_f64;
    let mut count = 0_u64;
    for nid in nodes {
        if let Some(&p) = positions.get(nid) {
            sx += f64::from(p[0]);
            sy += f64::from(p[1]);
            count += 1;
        }
    }
    if count == 0 {
        None
    } else {
        Some([(sx / count as f64) as f32, (sy / count as f64) as f32])
    }
}

fn docking_slot_by_hash(node_id: NodeId, radius: f32) -> [f32; 2] {
    let h = observer_node_hash(node_id, 0x0003);
    let frac = ((h >> 40) as f32) / ((1_u32 << 24) as f32);
    let angle = frac * TAU;
    [radius * angle.cos(), radius * angle.sin()]
}

fn component_anchors(components: &[Vec<usize>]) -> Vec<[f32; 2]> {
    let mut anchors = Vec::with_capacity(components.len());
    if components.is_empty() {
        return anchors;
    }
    // Keep LCC centered at origin.
    anchors.push([0.0, 0.0]);
    let secondary = components.len() - 1;
    if secondary > 0 {
        let orbit = 210.0 + (secondary as f32 * 18.0).min(180.0);
        for k in 0..secondary {
            let angle = TAU * (k as f32) / (secondary as f32) + 0.4;
            anchors.push([orbit * angle.cos(), orbit * angle.sin()]);
        }
    }
    anchors
}

fn collect_unique_undirected_pairs(
    view: UniverseView<'_>,
    node_index: &BTreeMap<NodeId, usize>,
) -> Vec<(usize, usize, u64)> {
    let mut counts: BTreeMap<(usize, usize), u64> = BTreeMap::new();
    for edge in view.alive_edges() {
        let u = node_index[&edge.endpoints[0]];
        let v = node_index[&edge.endpoints[1]];
        if u == v {
            continue;
        }
        let pair = if u < v { (u, v) } else { (v, u) };
        let entry = counts.entry(pair).or_insert(0);
        *entry = entry.saturating_add(1);
    }
    counts
        .into_iter()
        .map(|((u, v), mult)| (u, v, mult))
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct BhBody {
    node_idx: usize,
    pos: [f32; 2],
    hash_salt: u64,
}

#[derive(Debug, Clone)]
struct BhNode {
    cx: f32,
    cy: f32,
    half_size: f32,
    mass: f32,
    com_x: f32,
    com_y: f32,
    body: Option<BhBody>,
    children: Option<[usize; 4]>,
}

impl BhNode {
    fn new(cx: f32, cy: f32, half_size: f32) -> Self {
        Self {
            cx,
            cy,
            half_size,
            mass: 0.0,
            com_x: 0.0,
            com_y: 0.0,
            body: None,
            children: None,
        }
    }

    fn quadrant(&self, pos: [f32; 2]) -> usize {
        let east = usize::from(pos[0] >= self.cx);
        let south = usize::from(pos[1] >= self.cy);
        (south << 1) | east
    }
}

struct QuadTree {
    nodes: Vec<BhNode>,
}

impl QuadTree {
    fn new(cx: f32, cy: f32, half_size: f32, capacity_hint: usize) -> Self {
        let mut nodes = Vec::with_capacity(capacity_hint.saturating_mul(2).max(4));
        nodes.push(BhNode::new(cx, cy, half_size));
        Self { nodes }
    }

    fn subdivide(&mut self, node_idx: usize) -> [usize; 4] {
        let (cx, cy, quarter) = {
            let n = &self.nodes[node_idx];
            (n.cx, n.cy, n.half_size * 0.5)
        };
        let base = self.nodes.len();
        self.nodes
            .push(BhNode::new(cx - quarter, cy - quarter, quarter));
        self.nodes
            .push(BhNode::new(cx + quarter, cy - quarter, quarter));
        self.nodes
            .push(BhNode::new(cx - quarter, cy + quarter, quarter));
        self.nodes
            .push(BhNode::new(cx + quarter, cy + quarter, quarter));
        let children = [base, base + 1, base + 2, base + 3];
        self.nodes[node_idx].children = Some(children);
        children
    }

    fn insert(&mut self, node_idx: usize, body: BhBody, depth: usize) {
        // Increment center of mass monotonically.
        {
            let n = &mut self.nodes[node_idx];
            let new_mass = n.mass + 1.0;
            n.com_x = (n.com_x * n.mass + body.pos[0]) / new_mass;
            n.com_y = (n.com_y * n.mass + body.pos[1]) / new_mass;
            n.mass = new_mass;
        }

        if let Some(children) = self.nodes[node_idx].children {
            let q = self.nodes[node_idx].quadrant(body.pos);
            self.insert(children[q], body, depth + 1);
            return;
        }

        let existing = self.nodes[node_idx].body;
        match existing {
            None => {
                self.nodes[node_idx].body = Some(body);
            }
            Some(prev) => {
                if depth >= BARNES_HUT_MAX_DEPTH {
                    // Coincident nodes remain aggregated in this leaf's COM.
                    return;
                }
                self.nodes[node_idx].body = None;
                let children = self.subdivide(node_idx);
                let q_prev = self.nodes[node_idx].quadrant(prev.pos);
                let q_new = self.nodes[node_idx].quadrant(body.pos);
                self.insert(children[q_prev], prev, depth + 1);
                self.insert(children[q_new], body, depth + 1);
            }
        }
    }

    fn compute_repulsion(
        &self,
        node_idx: usize,
        body: BhBody,
        theta: f32,
        repulsion_k: f32,
    ) -> [f32; 2] {
        let n = &self.nodes[node_idx];
        if n.mass <= 0.0 {
            return [0.0, 0.0];
        }

        // Skip self-interaction on single-body leaves.
        if n.children.is_none()
            && let Some(leaf_body) = n.body
            && leaf_body.node_idx == body.node_idx
        {
            return [0.0, 0.0];
        }

        let mut dx = body.pos[0] - n.com_x;
        let mut dy = body.pos[1] - n.com_y;
        let dist_sq = dx * dx + dy * dy;
        let width = n.half_size * 2.0;

        if n.children.is_none() || (width * width < theta * theta * dist_sq) {
            if dist_sq < 1.0e-4 {
                // Deterministic symmetry-breaking nudge from observer-private node hash.
                let j = private_node_jitter(NodeId(body.hash_salt), 1.0);
                dx = if j[0].abs() < 0.05 { 0.5 } else { j[0] };
                dy = if j[1].abs() < 0.05 { -0.5 } else { j[1] };
            }
            let d2 = (dx * dx + dy * dy).max(16.0);
            let dist = d2.sqrt();
            let f = repulsion_k * n.mass / d2;
            return [f * (dx / dist), f * (dy / dist)];
        }

        let mut fx = 0.0_f32;
        let mut fy = 0.0_f32;
        if let Some(children) = n.children {
            for child in children {
                let cf = self.compute_repulsion(child, body, theta, repulsion_k);
                fx += cf[0];
                fy += cf[1];
            }
        }
        [fx, fy]
    }
}
