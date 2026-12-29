use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use hrs_core::{
    CoreError, EdgeProvenance, ExecutionMode, StepStatus, Universe, UniverseSnapshot, UniverseView,
    UpdatePolicy,
};
use hrs_metrics::{
    GraphProjection, SnapshotDiffReport, TrackKind, diff_views, undirected_bfs_distances,
};
use hrs_rules::{EdgeId, NodeId, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};

use crate::layout::LayoutEngine2D;

/// Errors returned when refusing to enter Fork & Flip Edge mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForkEntryError {
    NotPaused,
    EdgeNotFound(EdgeId),
    SelfLoopNoOp { edge_id: EdgeId, node: NodeId },
    Core(String),
}

impl fmt::Display for ForkEntryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPaused => {
                write!(f, "Pause simulation before Fork & Flip Edge.")
            }
            Self::EdgeNotFound(eid) => {
                write!(f, "Edge e{eid} is not alive in the current universe.")
            }
            Self::SelfLoopNoOp { edge_id, node } => {
                write!(
                    f,
                    "Self-loop e{edge_id} ({node} -> {node}): flip is a no-op."
                )
            }
            Self::Core(msg) => write!(f, "Fork error: {msg}"),
        }
    }
}

impl std::error::Error for ForkEntryError {}

/// Visual rendering mode for Fork & Flip comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForkViewMode {
    /// Allowed ONLY on conservative runs with zero post-fork allocated nodes.
    ConservativeOverlay,
    /// Shared `V_shared` coordinate diff highlight + segregated new-node warning markers.
    ExpandingSharedHighlight,
    /// Side-by-side dual canvas with independent layouts for Baseline and Perturbed.
    SideBySide,
}

impl ForkViewMode {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ConservativeOverlay => "Overlay (Conservative)",
            Self::ExpandingSharedHighlight => "Shared Highlight (Isolated)",
            Self::SideBySide => "Side-by-Side",
        }
    }
}

/// Disjoint node namespace preventing blind raw-`NodeId` overlay of post-fork nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReplicaNodeRef {
    Shared(NodeId),
    BaselineNew(NodeId),
    PerturbedNew(NodeId),
}

/// Edge classification for fork diff rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForkEdgeVisualClass {
    SharedUnchanged,
    SharedBaselineOnly,
    SharedPerturbedOnly,
    PerturbationOrigin,
    BaselinePostFork,
    PerturbedPostFork,
}

/// Endpoint pair multiset difference inside the pre-fork shared space `V_shared × V_shared`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedPairDiff {
    pub from: NodeId,
    pub to: NodeId,
    pub baseline_count: u64,
    pub perturbed_count: u64,
    pub common_count: u64,
    pub baseline_only_count: u64,
    pub perturbed_only_count: u64,
    pub includes_perturbation_origin: bool,
}

/// Per-step light-cone metrics computed strictly in `V_shared` (`PreForkBaselineB0Shared`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForkStepMetrics {
    pub fork_step: u64,
    pub delta_e_shared: u64,
    pub shared_edges_baseline: u64,
    pub shared_edges_perturbed: u64,
    pub covered_ratio: f64,
    pub r_front: u64,
    pub disconnected_diff_edges: u64,
    pub new_nodes_baseline: u64,
    pub new_nodes_perturbed: u64,
    pub post_fork_edges_baseline: u64,
    pub post_fork_edges_perturbed: u64,
    pub v_shared_boundary_degree_diff: u64,
    pub baseline_status: StepStatus,
    pub perturbed_status: StepStatus,
}

/// Read-only visual isolation data model built from Baseline and Perturbed views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkDiffVisualModel {
    pub track: TrackKind,
    pub allows_raw_node_id_overlay: bool,
    pub effective_view_mode: ForkViewMode,
    pub v_shared_nodes: BTreeSet<NodeId>,
    pub boundary_diverged_shared_nodes: BTreeMap<NodeId, u64>,
    pub baseline_new_nodes: BTreeSet<NodeId>,
    pub perturbed_new_nodes: BTreeSet<NodeId>,
    pub isolated_nodes: Vec<ReplicaNodeRef>,
    pub shared_edge_diffs: Vec<SharedPairDiff>,
    pub warning_banner: Option<String>,
}

/// Serializable FR-08 / Phase 1.2b fork diff summary JSON (`NFR-05`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ForkDiffExport {
    pub schema_version: String,
    pub track: TrackKind,
    pub target_edge_id: EdgeId,
    pub flipped_edge_id: EdgeId,
    pub original_endpoints: [NodeId; 2],
    pub flipped_endpoints: [NodeId; 2],
    pub inherited_birth_depth: u64,
    pub locked_execution_mode: ExecutionMode,
    pub locked_update_policy: UpdatePolicy,
    #[serde(with = "hrs_rules::hex_u64")]
    pub locked_initial_prng_state: u64,
    pub allows_raw_node_id_overlay: bool,
    pub halted: bool,
    pub halt_summary: Option<String>,
    pub shared_node_count: u64,
    pub curve: Vec<ForkStepMetrics>,
    pub snapshot_diff: SnapshotDiffReport,
}

impl ForkDiffExport {
    /// Serializes this export report as deterministic pretty UTF-8 JSON with LF newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, String> {
        let mut out = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        out.push('\n');
        Ok(out)
    }
}

/// Non-polluting dual-replica Fork & Flip Edge sandbox (`observer-projection-sandbox`).
#[derive(Debug, Clone)]
pub struct ForkSandbox {
    frozen_snapshot: UniverseSnapshot,
    pre_fork_layout: LayoutEngine2D,
    pub baseline: Universe,
    pub perturbed: Universe,
    pub baseline_layout: LayoutEngine2D,
    pub perturbed_layout: LayoutEngine2D,
    pub track: TrackKind,
    pub target_edge_id: EdgeId,
    pub flipped_edge_id: EdgeId,
    pub original_endpoints: [NodeId; 2],
    pub flipped_endpoints: [NodeId; 2],
    pub inherited_birth_depth: u64,
    pub locked_execution_mode: ExecutionMode,
    pub locked_update_policy: UpdatePolicy,
    pub locked_prng_state: u64,
    pub v_shared: BTreeSet<NodeId>,
    pub dist_0: BTreeMap<NodeId, u64>,
    pub requested_view_mode: ForkViewMode,
    pub curve: Vec<ForkStepMetrics>,
    pub halted: bool,
    pub halt_summary: Option<String>,
}

impl ForkSandbox {
    /// Creates an isolated Fork & Flip sandbox from a paused universe and its current layout.
    ///
    /// Rejects self-loops `(u, u)` explicitly with [`ForkEntryError::SelfLoopNoOp`] and
    /// never mutates `universe`.
    pub fn enter(
        universe: &Universe,
        pre_fork_layout: &LayoutEngine2D,
        target_edge: EdgeId,
        locked_execution_mode: ExecutionMode,
        track: TrackKind,
    ) -> Result<Self, ForkEntryError> {
        let view = universe.view();
        let rec = view
            .edge(target_edge)
            .copied()
            .ok_or(ForkEntryError::EdgeNotFound(target_edge))?;
        let [u, v] = rec.endpoints;
        if u == v {
            return Err(ForkEntryError::SelfLoopNoOp {
                edge_id: target_edge,
                node: u,
            });
        }

        let frozen_snapshot = view.snapshot(true);
        let locked_update_policy = view.config().update_policy;
        let locked_prng_state = view.prng_state();
        let v_shared: BTreeSet<NodeId> = view.node_ids().collect();

        // Compute pre-fork baseline B_0 undirected hop distances from {u, v}.
        let proj = GraphProjection::from_view(view);
        let start_indices = [proj.node_index[&u], proj.node_index[&v]];
        let dist_vec = undirected_bfs_distances(&proj.undirected_simple_adj, &start_indices);
        let mut dist_0 = BTreeMap::new();
        for (idx, &nid) in proj.nodes.iter().enumerate() {
            if let Some(d) = dist_vec[idx] {
                dist_0.insert(nid, d);
            }
        }

        let expected_flipped_id = view.next_edge_id();
        let baseline = universe.clone();
        let perturbed = baseline
            .fork_with_edge_flip(target_edge)
            .map_err(|err| ForkEntryError::Core(err.to_string()))?;

        // Verify the newly allocated perturbation edge id from the perturbed view.
        let flipped_edge_id = if perturbed
            .view()
            .edge(expected_flipped_id)
            .is_some_and(|e| e.provenance == EdgeProvenance::ExternalPerturbation)
        {
            expected_flipped_id
        } else {
            perturbed
                .view()
                .alive_edges()
                .find(|e| e.provenance == EdgeProvenance::ExternalPerturbation)
                .map_or(expected_flipped_id, |e| e.id)
        };

        let mut baseline_layout = pre_fork_layout.clone();
        let mut perturbed_layout = pre_fork_layout.clone();
        baseline_layout.sync_from_view(baseline.view());
        perturbed_layout.sync_from_view(perturbed.view());

        let requested_view_mode = match track {
            TrackKind::Conservative => ForkViewMode::ConservativeOverlay,
            TrackKind::BoundedExpanding => ForkViewMode::ExpandingSharedHighlight,
        };

        let mut sandbox = Self {
            frozen_snapshot,
            pre_fork_layout: pre_fork_layout.clone(),
            baseline,
            perturbed,
            baseline_layout,
            perturbed_layout,
            track,
            target_edge_id: target_edge,
            flipped_edge_id,
            original_endpoints: [u, v],
            flipped_endpoints: [v, u],
            inherited_birth_depth: rec.birth_depth,
            locked_execution_mode,
            locked_update_policy,
            locked_prng_state,
            v_shared,
            dist_0,
            requested_view_mode,
            curve: Vec::new(),
            halted: false,
            halt_summary: None,
        };

        let step0 = sandbox.measure_step(
            0,
            sandbox.baseline.view().last_status(),
            sandbox.perturbed.view().last_status(),
        );
        sandbox.curve.push(step0);
        if sandbox.baseline.view().last_status() != StepStatus::Active
            || sandbox.perturbed.view().last_status() != StepStatus::Active
        {
            sandbox.halted = true;
            sandbox.halt_summary = Some(format!(
                "Halted at fork entry: baseline={:?}, perturbed={:?}",
                sandbox.baseline.view().last_status(),
                sandbox.perturbed.view().last_status()
            ));
        }

        Ok(sandbox)
    }

    /// Current fork step count (`curve.len() - 1`).
    #[must_use]
    pub fn fork_step(&self) -> u64 {
        self.curve.last().map_or(0, |m| m.fork_step)
    }

    /// Returns whether raw-`NodeId` overlay is permitted right now.
    ///
    /// Strictly `false` on `BoundedExpanding` OR whenever either replica has
    /// allocated post-fork nodes outside `V_shared`.
    #[must_use]
    pub fn allows_raw_node_id_overlay(&self) -> bool {
        if self.track == TrackKind::BoundedExpanding {
            return false;
        }
        let b_new = self
            .baseline
            .view()
            .total_node_count()
            .saturating_sub(self.v_shared.len() as u64);
        let p_new = self
            .perturbed
            .view()
            .total_node_count()
            .saturating_sub(self.v_shared.len() as u64);
        b_new == 0 && p_new == 0
    }

    /// Updates the requested view mode, refusing `ConservativeOverlay` when
    /// raw-`NodeId` overlay is forbidden.
    pub fn set_view_mode(&mut self, requested: ForkViewMode) -> ForkViewMode {
        self.requested_view_mode = if requested == ForkViewMode::ConservativeOverlay
            && !self.allows_raw_node_id_overlay()
        {
            ForkViewMode::ExpandingSharedHighlight
        } else {
            requested
        };
        self.requested_view_mode
    }

    /// Returns the currently effective (isolation-safe) view mode.
    #[must_use]
    pub fn effective_view_mode(&self) -> ForkViewMode {
        if self.requested_view_mode == ForkViewMode::ConservativeOverlay
            && !self.allows_raw_node_id_overlay()
        {
            ForkViewMode::ExpandingSharedHighlight
        } else {
            self.requested_view_mode
        }
    }

    /// Advances both replicas synchronously by one step under `locked_execution_mode`.
    ///
    /// Returns `None` without modifying either replica if `self.halted` is already `true`.
    pub fn step_both(&mut self) -> Option<&ForkStepMetrics> {
        if self.halted {
            return None;
        }
        let b_out = match self.locked_execution_mode {
            ExecutionMode::MaximalDisjointBatch => self.baseline.step_batch(),
            ExecutionMode::SingleEvent => self.baseline.step_single_event(),
        };
        let p_out = match self.locked_execution_mode {
            ExecutionMode::MaximalDisjointBatch => self.perturbed.step_batch(),
            ExecutionMode::SingleEvent => self.perturbed.step_single_event(),
        };

        let next_step = self.fork_step().saturating_add(1);
        let metrics = self.measure_step(next_step, b_out.status, p_out.status);
        self.curve.push(metrics);

        if b_out.status != StepStatus::Active || p_out.status != StepStatus::Active {
            self.halted = true;
            self.halt_summary = Some(format!(
                "Fork stopped at step {next_step}: baseline={:?}, perturbed={:?}",
                b_out.status, p_out.status
            ));
        }

        // If a conservative rule ever allocated new nodes unexpectedly, leave overlay mode immediately.
        if !self.allows_raw_node_id_overlay()
            && self.requested_view_mode == ForkViewMode::ConservativeOverlay
        {
            self.requested_view_mode = ForkViewMode::ExpandingSharedHighlight;
        }

        self.curve.last()
    }

    /// Advances both independent observer layouts read-only (`INV-05`).
    pub fn relax_layouts(&mut self) {
        self.baseline_layout.relax_step(self.baseline.view());
        self.perturbed_layout.relax_step(self.perturbed.view());
    }

    /// Builds the read-only visual isolation data model for rendering and assertions.
    #[must_use]
    pub fn visual_model(&self) -> ForkDiffVisualModel {
        let b_view = self.baseline.view();
        let p_view = self.perturbed.view();
        let b_shared = collect_shared_snapshot(b_view, &self.v_shared);
        let p_shared = collect_shared_snapshot(p_view, &self.v_shared);

        let mut baseline_new_nodes = BTreeSet::new();
        for nid in b_view.node_ids() {
            if !self.v_shared.contains(&nid) {
                baseline_new_nodes.insert(nid);
            }
        }
        let mut perturbed_new_nodes = BTreeSet::new();
        for nid in p_view.node_ids() {
            if !self.v_shared.contains(&nid) {
                perturbed_new_nodes.insert(nid);
            }
        }

        let allows_raw_node_id_overlay = self.track != TrackKind::BoundedExpanding
            && baseline_new_nodes.is_empty()
            && perturbed_new_nodes.is_empty();

        let effective_view_mode = if self.requested_view_mode == ForkViewMode::ConservativeOverlay
            && !allows_raw_node_id_overlay
        {
            ForkViewMode::ExpandingSharedHighlight
        } else {
            self.requested_view_mode
        };

        let mut boundary_diverged_shared_nodes = BTreeMap::new();
        let mut boundary_keys = BTreeSet::new();
        boundary_keys.extend(b_shared.boundary_deg.keys().copied());
        boundary_keys.extend(p_shared.boundary_deg.keys().copied());
        for nid in boundary_keys {
            let db = b_shared.boundary_deg.get(&nid).copied().unwrap_or(0);
            let dp = p_shared.boundary_deg.get(&nid).copied().unwrap_or(0);
            let diff = db.abs_diff(dp);
            if diff > 0 {
                boundary_diverged_shared_nodes.insert(nid, diff);
            }
        }

        let mut isolated_nodes = Vec::new();
        for nid in &self.v_shared {
            if b_view.total_degree(*nid) == 0 && p_view.total_degree(*nid) == 0 {
                isolated_nodes.push(ReplicaNodeRef::Shared(*nid));
            }
        }
        for nid in &baseline_new_nodes {
            isolated_nodes.push(ReplicaNodeRef::BaselineNew(*nid));
        }
        for nid in &perturbed_new_nodes {
            isolated_nodes.push(ReplicaNodeRef::PerturbedNew(*nid));
        }

        let flipped_alive_endpoints = p_view
            .edge(self.flipped_edge_id)
            .filter(|e| e.provenance == EdgeProvenance::ExternalPerturbation)
            .map(|e| (e.endpoints[0], e.endpoints[1]));

        let mut pair_keys = BTreeSet::new();
        pair_keys.extend(b_shared.shared.keys().copied());
        pair_keys.extend(p_shared.shared.keys().copied());

        let mut shared_edge_diffs = Vec::with_capacity(pair_keys.len());
        for (from, to) in pair_keys {
            let bc = b_shared.shared.get(&(from, to)).copied().unwrap_or(0);
            let pc = p_shared.shared.get(&(from, to)).copied().unwrap_or(0);
            let common = bc.min(pc);
            shared_edge_diffs.push(SharedPairDiff {
                from,
                to,
                baseline_count: bc,
                perturbed_count: pc,
                common_count: common,
                baseline_only_count: bc.saturating_sub(common),
                perturbed_only_count: pc.saturating_sub(common),
                includes_perturbation_origin: flipped_alive_endpoints == Some((from, to)),
            });
        }

        let warning_banner = if !allows_raw_node_id_overlay {
            Some(
                "Expanding-track isolation active: raw NodeId overlay is disabled. New post-fork nodes are tracked separately by replica (Baseline vs Perturbed)."
                    .to_owned(),
            )
        } else {
            None
        };

        ForkDiffVisualModel {
            track: self.track,
            allows_raw_node_id_overlay,
            effective_view_mode,
            v_shared_nodes: self.v_shared.clone(),
            boundary_diverged_shared_nodes,
            baseline_new_nodes,
            perturbed_new_nodes,
            isolated_nodes,
            shared_edge_diffs,
            warning_banner,
        }
    }

    /// Exports the structured Fork Diff Summary JSON payload.
    #[must_use]
    pub fn export_diff_report(&self) -> ForkDiffExport {
        let snapshot_diff = diff_views(self.baseline.view(), self.perturbed.view());
        ForkDiffExport {
            schema_version: SCHEMA_VERSION.to_owned(),
            track: self.track,
            target_edge_id: self.target_edge_id,
            flipped_edge_id: self.flipped_edge_id,
            original_endpoints: self.original_endpoints,
            flipped_endpoints: self.flipped_endpoints,
            inherited_birth_depth: self.inherited_birth_depth,
            locked_execution_mode: self.locked_execution_mode,
            locked_update_policy: self.locked_update_policy,
            locked_initial_prng_state: self.locked_prng_state,
            allows_raw_node_id_overlay: self.allows_raw_node_id_overlay(),
            halted: self.halted,
            halt_summary: self.halt_summary.clone(),
            shared_node_count: self.v_shared.len() as u64,
            curve: self.curve.clone(),
            snapshot_diff,
        }
    }

    /// Exports a full snapshot of the Baseline replica (compatible with `hrs-cli diff`).
    #[must_use]
    pub fn export_baseline_snapshot(&self, include_history: bool) -> UniverseSnapshot {
        self.baseline.view().snapshot(include_history)
    }

    /// Exports a full snapshot of the Perturbed replica (compatible with `hrs-cli diff`).
    #[must_use]
    pub fn export_perturbed_snapshot(&self, include_history: bool) -> UniverseSnapshot {
        self.perturbed.view().snapshot(include_history)
    }

    /// Destroys the sandbox and restores the exact pre-fork frozen universe snapshot and layout.
    pub fn exit_and_restore(self) -> Result<(Universe, LayoutEngine2D), CoreError> {
        let restored = Universe::from_snapshot(self.frozen_snapshot)?;
        Ok((restored, self.pre_fork_layout))
    }

    fn measure_step(
        &self,
        fork_step: u64,
        baseline_status: StepStatus,
        perturbed_status: StepStatus,
    ) -> ForkStepMetrics {
        let b_view = self.baseline.view();
        let p_view = self.perturbed.view();
        let b_snap = collect_shared_snapshot(b_view, &self.v_shared);
        let p_snap = collect_shared_snapshot(p_view, &self.v_shared);

        let new_nodes_baseline = b_view
            .total_node_count()
            .saturating_sub(self.v_shared.len() as u64);
        let new_nodes_perturbed = p_view
            .total_node_count()
            .saturating_sub(self.v_shared.len() as u64);

        let mut delta_e_shared = 0_u64;
        let mut r_front = 0_u64;
        let mut disconnected_diff_edges = 0_u64;

        let mut pair_keys = BTreeSet::new();
        pair_keys.extend(b_snap.shared.keys().copied());
        pair_keys.extend(p_snap.shared.keys().copied());

        for (a, b) in pair_keys {
            let cb = b_snap.shared.get(&(a, b)).copied().unwrap_or(0);
            let cp = p_snap.shared.get(&(a, b)).copied().unwrap_or(0);
            let delta = cb.abs_diff(cp);
            if delta == 0 {
                continue;
            }
            delta_e_shared = delta_e_shared.saturating_add(delta);
            match (self.dist_0.get(&a), self.dist_0.get(&b)) {
                (Some(&da), Some(&db)) => {
                    r_front = r_front.max(da.max(db));
                }
                _ => {
                    disconnected_diff_edges = disconnected_diff_edges.saturating_add(delta);
                }
            }
        }

        let denom = b_snap.shared_count.saturating_add(p_snap.shared_count);
        let covered_ratio = if denom == 0 {
            0.0
        } else {
            (delta_e_shared as f64 / denom as f64).clamp(0.0, 1.0)
        };

        let mut v_shared_boundary_degree_diff = 0_u64;
        let mut b_keys = BTreeSet::new();
        b_keys.extend(b_snap.boundary_deg.keys().copied());
        b_keys.extend(p_snap.boundary_deg.keys().copied());
        for nid in b_keys {
            let db = b_snap.boundary_deg.get(&nid).copied().unwrap_or(0);
            let dp = p_snap.boundary_deg.get(&nid).copied().unwrap_or(0);
            v_shared_boundary_degree_diff =
                v_shared_boundary_degree_diff.saturating_add(db.abs_diff(dp));
        }

        ForkStepMetrics {
            fork_step,
            delta_e_shared,
            shared_edges_baseline: b_snap.shared_count,
            shared_edges_perturbed: p_snap.shared_count,
            covered_ratio,
            r_front,
            disconnected_diff_edges,
            new_nodes_baseline,
            new_nodes_perturbed,
            post_fork_edges_baseline: b_snap.post_edges,
            post_fork_edges_perturbed: p_snap.post_edges,
            v_shared_boundary_degree_diff,
            baseline_status,
            perturbed_status,
        }
    }
}

struct SharedSnapshot {
    shared: BTreeMap<(NodeId, NodeId), u64>,
    shared_count: u64,
    post_edges: u64,
    boundary_deg: BTreeMap<NodeId, u64>,
}

fn collect_shared_snapshot(view: UniverseView<'_>, v_shared: &BTreeSet<NodeId>) -> SharedSnapshot {
    let mut shared: BTreeMap<(NodeId, NodeId), u64> = BTreeMap::new();
    let mut shared_count = 0_u64;
    let mut post_edges = 0_u64;
    let mut boundary_deg: BTreeMap<NodeId, u64> = BTreeMap::new();

    for edge in view.alive_edges() {
        let [u, v] = edge.endpoints;
        let u_in = v_shared.contains(&u);
        let v_in = v_shared.contains(&v);
        if u_in && v_in {
            let entry = shared.entry((u, v)).or_insert(0);
            *entry = entry.saturating_add(1);
            shared_count = shared_count.saturating_add(1);
        } else {
            post_edges = post_edges.saturating_add(1);
            if u_in {
                let entry = boundary_deg.entry(u).or_insert(0);
                *entry = entry.saturating_add(1);
            }
            if v_in && v != u {
                let entry = boundary_deg.entry(v).or_insert(0);
                *entry = entry.saturating_add(1);
            }
        }
    }

    SharedSnapshot {
        shared,
        shared_count,
        post_edges,
        boundary_deg,
    }
}
