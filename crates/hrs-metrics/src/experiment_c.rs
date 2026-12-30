use std::collections::{BTreeMap, BTreeSet, VecDeque};

use hrs_core::UniverseView;
use hrs_rules::{EdgeId, NodeId};
use serde::{Deserialize, Serialize};

use crate::config::ExperimentCConfig;

/// One rare high-density local connected cluster detected in a single batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefectCluster {
    pub nodes: BTreeSet<NodeId>,
    pub incident_edges: BTreeSet<EdgeId>,
    pub min_node_id: NodeId,
}

/// Summary of a tracked topological defect cluster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefectTrackSummary {
    pub track_id: u64,
    pub start_batch: u64,
    pub last_batch: u64,
    pub lifespan_batches: u64,
    pub has_rewrite_interaction: bool,
    pub interaction_batches: u64,
    pub peak_node_count: u64,
}

/// Report for Experiment C (topological defect persistence, 100% `MetricsOnly` compatible).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExperimentCReport {
    pub observed_batches: u64,
    pub total_tracks: u64,
    pub stable_defect_count: u64,
    /// Maximum lifespan among stable defects (`lifespan >= L && has_rewrite_interaction`).
    pub longest_defect_life: u64,
    /// Maximum lifespan among all tracks exhibiting at least one rewrite interaction.
    pub longest_interacting_life: u64,
    /// Count of clusters surviving `>= min_stable_lifespan` without any incident `EdgeId` change.
    pub static_long_lived_count: u64,
    pub stable_defects: Vec<DefectTrackSummary>,
}

#[derive(Debug, Clone)]
struct InternalCluster {
    nodes: Vec<NodeId>,
    incident_edges: Vec<EdgeId>,
    min_node_id: NodeId,
}

#[derive(Debug, Clone, Default)]
struct DefectScratch {
    nodes: Vec<NodeId>,
    dense_table: Vec<usize>,
    total_degrees: Vec<u64>,
    adj_counts: Vec<usize>,
    non_self_edges: Vec<(usize, usize)>,
    active_node_indices: Vec<usize>,
    active_degrees: Vec<u64>,
    sorted_deg: Vec<u64>,
    raw_offsets: Vec<usize>,
    raw_adj: Vec<usize>,
    cursor: Vec<usize>,
    adj_offsets: Vec<usize>,
    adj_data: Vec<usize>,
    simple_deg: Vec<usize>,
    oriented_counts: Vec<usize>,
    oriented_offsets: Vec<usize>,
    oriented_data: Vec<usize>,
    in_triangle: Vec<bool>,
    qualified: Vec<bool>,
    visited: Vec<bool>,
    queue: VecDeque<usize>,
    comp: Vec<usize>,
    candidates: Vec<(usize, usize, u64, u64, u64, NodeId)>,
    matched_track: Vec<bool>,
    matched_cluster: Vec<bool>,
    assignments: Vec<Option<usize>>,
}

enum FastNodeIndex<'a> {
    Dense(&'a [usize]),
    Sparse(BTreeMap<NodeId, usize>),
}

impl<'a> FastNodeIndex<'a> {
    fn from_sorted_nodes(nodes: &[NodeId], dense_table: &'a mut Vec<usize>) -> Self {
        let n = nodes.len();
        if let Some(last) = nodes.last()
            && last.0 <= (n as u64).saturating_mul(2).saturating_add(64)
            && last.0 < (1 << 24)
            && let Ok(max_idx) = usize::try_from(last.0)
        {
            let needed = max_idx + 1;
            if dense_table.len() < needed {
                dense_table.resize(needed, usize::MAX);
            }
            dense_table[..needed].fill(usize::MAX);
            for (idx, &node_id) in nodes.iter().enumerate() {
                if let Ok(slot) = usize::try_from(node_id.0) {
                    dense_table[slot] = idx;
                }
            }
            Self::Dense(&dense_table[..needed])
        } else {
            let mut map = BTreeMap::new();
            for (idx, &node_id) in nodes.iter().enumerate() {
                map.insert(node_id, idx);
            }
            Self::Sparse(map)
        }
    }

    #[inline]
    fn get(&self, node_id: NodeId) -> usize {
        match self {
            Self::Dense(table) => {
                let slot = usize::try_from(node_id.0).expect("dense node index fits usize");
                let idx = table[slot];
                debug_assert_ne!(idx, usize::MAX);
                idx
            }
            Self::Sparse(map) => map[&node_id],
        }
    }
}

#[inline]
fn sort_small<T: Ord>(s: &mut [T]) {
    match s.len() {
        0 | 1 => {}
        2 => {
            if s[0] > s[1] {
                s.swap(0, 1);
            }
        }
        3 => {
            if s[0] > s[1] {
                s.swap(0, 1);
            }
            if s[1] > s[2] {
                s.swap(1, 2);
                if s[0] > s[1] {
                    s.swap(0, 1);
                }
            }
        }
        _ => s.sort_unstable(),
    }
}

#[inline]
fn sorted_intersection_len(a: &[NodeId], b: &[NodeId]) -> u64 {
    let mut i = 0_usize;
    let mut j = 0_usize;
    let mut count = 0_u64;
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            core::cmp::Ordering::Less => i += 1,
            core::cmp::Ordering::Greater => j += 1,
            core::cmp::Ordering::Equal => {
                count += 1;
                i += 1;
                j += 1;
            }
        }
    }
    count
}

/// Detects rare high-density local clusters on `view` (100% `MetricsOnly` compatible).
///
/// A node qualifies if it participates in an undirected simple 3-cycle OR its total degree
/// is strictly greater than `median + degree_sigma_multiplier * sigma` (falling back strictly
/// to 3-cycle membership when `sigma == 0`). Each connected component of qualifying nodes is
/// retained individually only when `|C| / |V_active| < max_cluster_active_ratio`.
#[must_use]
pub fn detect_defect_clusters(
    view: UniverseView<'_>,
    cfg: &ExperimentCConfig,
) -> Vec<DefectCluster> {
    let mut scratch = DefectScratch::default();
    detect_internal_clusters(view, cfg, &mut scratch)
        .into_iter()
        .map(|c| DefectCluster {
            nodes: c.nodes.into_iter().collect(),
            incident_edges: c.incident_edges.into_iter().collect(),
            min_node_id: c.min_node_id,
        })
        .collect()
}

fn detect_internal_clusters(
    view: UniverseView<'_>,
    cfg: &ExperimentCConfig,
    scratch: &mut DefectScratch,
) -> Vec<InternalCluster> {
    scratch.nodes.clear();
    scratch.nodes.extend(view.node_ids());
    let n = scratch.nodes.len();
    if n == 0 {
        return Vec::new();
    }
    let node_index = FastNodeIndex::from_sorted_nodes(&scratch.nodes, &mut scratch.dense_table);

    scratch.total_degrees.clear();
    scratch.total_degrees.resize(n, 0);
    scratch.adj_counts.clear();
    scratch.adj_counts.resize(n, 0);
    scratch.non_self_edges.clear();
    scratch
        .non_self_edges
        .reserve(usize::try_from(view.alive_edge_count()).unwrap_or(0));

    for edge in view.alive_edges() {
        let u = node_index.get(edge.endpoints[0]);
        let v = node_index.get(edge.endpoints[1]);
        if u == v {
            scratch.total_degrees[u] = scratch.total_degrees[u].saturating_add(2);
        } else {
            scratch.total_degrees[u] = scratch.total_degrees[u].saturating_add(1);
            scratch.total_degrees[v] = scratch.total_degrees[v].saturating_add(1);
            scratch.adj_counts[u] += 1;
            scratch.adj_counts[v] += 1;
            scratch.non_self_edges.push((u, v));
        }
    }

    // Collect active nodes and exact ascending-NodeId degree stats matching GraphProjection.
    scratch.active_node_indices.clear();
    scratch.active_degrees.clear();
    let mut sum_active = 0_u128;
    let mut min_active = u64::MAX;
    let mut max_active = 0_u64;
    for (idx, &deg) in scratch.total_degrees.iter().enumerate() {
        if deg > 0 {
            scratch.active_node_indices.push(idx);
            scratch.active_degrees.push(deg);
            sum_active = sum_active.saturating_add(u128::from(deg));
            if deg < min_active {
                min_active = deg;
            }
            if deg > max_active {
                max_active = deg;
            }
        }
    }

    let active_count = scratch.active_node_indices.len() as u64;
    if active_count == 0 {
        return Vec::new();
    }

    scratch.sorted_deg.clear();
    scratch
        .sorted_deg
        .extend_from_slice(&scratch.active_degrees);
    scratch.sorted_deg.sort_unstable();
    let mid = scratch.sorted_deg.len() / 2;
    let median_active_degree = if scratch.sorted_deg.len().is_multiple_of(2) {
        (scratch.sorted_deg[mid - 1] as f64 + scratch.sorted_deg[mid] as f64) * 0.5
    } else {
        scratch.sorted_deg[mid] as f64
    };
    let active_degree_std_dev = if min_active == max_active {
        0.0
    } else {
        let mean_active = sum_active as f64 / active_count as f64;
        let mut sq_sum = 0.0_f64;
        for &deg in &scratch.active_degrees {
            let diff = deg as f64 - mean_active;
            sq_sum += diff * diff;
        }
        (sq_sum / active_count as f64).max(0.0).sqrt()
    };

    let use_degree_criterion = active_degree_std_dev > 0.0;
    let degree_threshold =
        median_active_degree + cfg.degree_sigma_multiplier * active_degree_std_dev;

    // Build flat sorted/deduped simple undirected CSR adjacency (skips WCC/LCC work).
    scratch.raw_offsets.clear();
    scratch.raw_offsets.resize(n + 1, 0);
    for i in 0..n {
        scratch.raw_offsets[i + 1] = scratch.raw_offsets[i] + scratch.adj_counts[i];
    }
    let raw_total = scratch.raw_offsets[n];
    scratch.raw_adj.clear();
    scratch.raw_adj.resize(raw_total, 0);
    scratch.cursor.clear();
    scratch.cursor.extend_from_slice(&scratch.raw_offsets[..n]);
    for &(u, v) in &scratch.non_self_edges {
        let pu = scratch.cursor[u];
        scratch.raw_adj[pu] = v;
        scratch.cursor[u] = pu + 1;
        let pv = scratch.cursor[v];
        scratch.raw_adj[pv] = u;
        scratch.cursor[v] = pv + 1;
    }

    scratch.adj_offsets.clear();
    scratch.adj_offsets.resize(n + 1, 0);
    scratch.adj_data.clear();
    scratch.adj_data.reserve(raw_total);
    scratch.simple_deg.clear();
    scratch.simple_deg.resize(n, 0);
    for i in 0..n {
        let slice = &mut scratch.raw_adj[scratch.raw_offsets[i]..scratch.raw_offsets[i + 1]];
        if !slice.is_empty() {
            sort_small(slice);
            let mut prev = slice[0];
            scratch.adj_data.push(prev);
            for &v in &slice[1..] {
                if v != prev {
                    scratch.adj_data.push(v);
                    prev = v;
                }
            }
        }
        scratch.simple_deg[i] = scratch.adj_data.len() - scratch.adj_offsets[i];
        scratch.adj_offsets[i + 1] = scratch.adj_data.len();
    }

    // Chiba-Nishizeki undirected simple triangle membership on flat CSR.
    scratch.oriented_counts.clear();
    scratch.oriented_counts.resize(n, 0);
    for &u in &scratch.active_node_indices {
        let deg_u = scratch.simple_deg[u];
        let mut count = 0_usize;
        for &v in &scratch.adj_data[scratch.adj_offsets[u]..scratch.adj_offsets[u + 1]] {
            if (deg_u, u) < (scratch.simple_deg[v], v) {
                count += 1;
            }
        }
        scratch.oriented_counts[u] = count;
    }

    scratch.oriented_offsets.clear();
    scratch.oriented_offsets.resize(n + 1, 0);
    for i in 0..n {
        scratch.oriented_offsets[i + 1] = scratch.oriented_offsets[i] + scratch.oriented_counts[i];
    }
    let oriented_total = scratch.oriented_offsets[n];
    scratch.oriented_data.clear();
    scratch.oriented_data.resize(oriented_total, 0);
    for &u in &scratch.active_node_indices {
        let deg_u = scratch.simple_deg[u];
        let start = scratch.oriented_offsets[u];
        let mut pos = start;
        for &v in &scratch.adj_data[scratch.adj_offsets[u]..scratch.adj_offsets[u + 1]] {
            if (deg_u, u) < (scratch.simple_deg[v], v) {
                scratch.oriented_data[pos] = v;
                pos += 1;
            }
        }
        let slice = &mut scratch.oriented_data[start..pos];
        if slice.len() == 2 {
            let k0 = (scratch.simple_deg[slice[0]], slice[0]);
            let k1 = (scratch.simple_deg[slice[1]], slice[1]);
            if k0 > k1 {
                slice.swap(0, 1);
            }
        } else if slice.len() > 2 {
            let simple_deg = &scratch.simple_deg;
            slice.sort_unstable_by_key(|&v| (simple_deg[v], v));
        }
    }

    scratch.in_triangle.clear();
    scratch.in_triangle.resize(n, false);
    for &u in &scratch.active_node_indices {
        let out_u =
            &scratch.oriented_data[scratch.oriented_offsets[u]..scratch.oriented_offsets[u + 1]];
        for &v in out_u {
            let out_v = &scratch.oriented_data
                [scratch.oriented_offsets[v]..scratch.oriented_offsets[v + 1]];
            let mut iu = 0;
            let mut iv = 0;
            while iu < out_u.len() && iv < out_v.len() {
                let wu = out_u[iu];
                let wv = out_v[iv];
                let ku = (scratch.simple_deg[wu], wu);
                let kv = (scratch.simple_deg[wv], wv);
                match ku.cmp(&kv) {
                    core::cmp::Ordering::Less => iu += 1,
                    core::cmp::Ordering::Greater => iv += 1,
                    core::cmp::Ordering::Equal => {
                        scratch.in_triangle[u] = true;
                        scratch.in_triangle[v] = true;
                        scratch.in_triangle[wu] = true;
                        iu += 1;
                        iv += 1;
                    }
                }
            }
        }
    }

    scratch.qualified.clear();
    scratch.qualified.resize(n, false);
    for &u in &scratch.active_node_indices {
        let by_deg = use_degree_criterion && (scratch.total_degrees[u] as f64) > degree_threshold;
        if scratch.in_triangle[u] || by_deg {
            scratch.qualified[u] = true;
        }
    }

    // Extract connected components of the induced subgraph G[D].
    scratch.visited.clear();
    scratch.visited.resize(n, false);
    scratch.queue.clear();
    let mut clusters = Vec::new();
    let active_f = active_count as f64;

    for &start in &scratch.active_node_indices {
        if !scratch.qualified[start] || scratch.visited[start] {
            continue;
        }
        scratch.visited[start] = true;
        scratch.queue.push_back(start);
        scratch.comp.clear();
        while let Some(cur) = scratch.queue.pop_front() {
            scratch.comp.push(cur);
            for &next in &scratch.adj_data[scratch.adj_offsets[cur]..scratch.adj_offsets[cur + 1]] {
                if scratch.qualified[next] && !scratch.visited[next] {
                    scratch.visited[next] = true;
                    scratch.queue.push_back(next);
                }
            }
        }

        // Filter each individual cluster strictly `< max_cluster_active_ratio * |V_active|`.
        if (scratch.comp.len() as f64 / active_f) >= cfg.max_cluster_active_ratio {
            continue;
        }

        let mut cluster_nodes = Vec::with_capacity(scratch.comp.len());
        let mut incident_edges = Vec::new();
        for &idx in &scratch.comp {
            let nid = scratch.nodes[idx];
            cluster_nodes.push(nid);
            incident_edges.extend_from_slice(view.out_edges(nid));
            incident_edges.extend_from_slice(view.in_edges(nid));
        }
        cluster_nodes.sort_unstable();
        incident_edges.sort_unstable();
        incident_edges.dedup();
        if let Some(&min_node_id) = cluster_nodes.first() {
            clusters.push(InternalCluster {
                nodes: cluster_nodes,
                incident_edges,
                min_node_id,
            });
        }
    }

    clusters.sort_by_key(|c| c.min_node_id);
    clusters
}

#[derive(Debug, Clone)]
struct ActiveTrack {
    track_id: u64,
    start_batch: u64,
    last_batch: u64,
    lifespan_batches: u64,
    has_rewrite_interaction: bool,
    interaction_batches: u64,
    peak_node_count: u64,
    nodes: Vec<NodeId>,
    incident_edges: Vec<EdgeId>,
}

impl ActiveTrack {
    fn to_summary(&self) -> DefectTrackSummary {
        DefectTrackSummary {
            track_id: self.track_id,
            start_batch: self.start_batch,
            last_batch: self.last_batch,
            lifespan_batches: self.lifespan_batches,
            has_rewrite_interaction: self.has_rewrite_interaction,
            interaction_batches: self.interaction_batches,
            peak_node_count: self.peak_node_count,
        }
    }
}

/// Cross-batch deterministic defect tracker using exact `u128` Jaccard matching
/// and incident `EdgeId` change detection (100% `MetricsOnly` compatible).
#[derive(Debug, Clone)]
pub struct DefectTracker {
    config: ExperimentCConfig,
    next_track_id: u64,
    observed_batches: u64,
    active_tracks: Vec<ActiveTrack>,
    completed_tracks: Vec<DefectTrackSummary>,
    scratch: DefectScratch,
}

impl DefectTracker {
    /// Creates a new tracker configured by `config`.
    #[must_use]
    pub fn new(config: ExperimentCConfig) -> Self {
        Self {
            config,
            next_track_id: 0,
            observed_batches: 0,
            active_tracks: Vec::new(),
            completed_tracks: Vec::new(),
            scratch: DefectScratch::default(),
        }
    }

    /// Observes a batch snapshot strictly through read-only [`UniverseView`] (`INV-05`).
    pub fn observe(&mut self, batch_index: u64, view: UniverseView<'_>) {
        let mut scratch = core::mem::take(&mut self.scratch);
        let clusters = detect_internal_clusters(view, &self.config, &mut scratch);
        self.scratch = scratch;
        self.observe_internal_clusters(batch_index, clusters);
    }

    /// Observes precomputed clusters for deterministic unit testing and tracker reuse.
    pub fn observe_clusters(&mut self, batch_index: u64, clusters: Vec<DefectCluster>) {
        let internal: Vec<InternalCluster> = clusters
            .into_iter()
            .map(|c| InternalCluster {
                nodes: c.nodes.into_iter().collect(),
                incident_edges: c.incident_edges.into_iter().collect(),
                min_node_id: c.min_node_id,
            })
            .collect();
        self.observe_internal_clusters(batch_index, internal);
    }

    fn observe_internal_clusters(&mut self, batch_index: u64, clusters: Vec<InternalCluster>) {
        self.observed_batches = self.observed_batches.saturating_add(1);

        self.scratch.candidates.clear();
        for (t_idx, track) in self.active_tracks.iter().enumerate() {
            for (c_idx, cluster) in clusters.iter().enumerate() {
                let inter = sorted_intersection_len(&track.nodes, &cluster.nodes);
                if inter == 0 {
                    continue;
                }
                let union = (track.nodes.len() as u64)
                    .saturating_add(cluster.nodes.len() as u64)
                    .saturating_sub(inter);
                if union == 0 {
                    continue;
                }
                let jaccard = inter as f64 / union as f64;
                if jaccard >= self.config.min_jaccard {
                    self.scratch.candidates.push((
                        t_idx,
                        c_idx,
                        inter,
                        union,
                        track.track_id,
                        cluster.min_node_id,
                    ));
                }
            }
        }

        // Fixed deterministic tie-break: (Jaccard desc via exact u128, prev_track_id asc, curr_min_node_id asc).
        self.scratch.candidates.sort_by(|a, b| {
            let lhs = u128::from(b.2) * u128::from(a.3);
            let rhs = u128::from(a.2) * u128::from(b.3);
            lhs.cmp(&rhs)
                .then_with(|| a.4.cmp(&b.4))
                .then_with(|| a.5.cmp(&b.5))
        });

        let track_len = self.active_tracks.len();
        let cluster_len = clusters.len();
        self.scratch.matched_track.clear();
        self.scratch.matched_track.resize(track_len, false);
        self.scratch.matched_cluster.clear();
        self.scratch.matched_cluster.resize(cluster_len, false);
        self.scratch.assignments.clear();
        self.scratch.assignments.resize(track_len, None);

        for &(t_idx, c_idx, _, _, _, _) in &self.scratch.candidates {
            if self.scratch.matched_track[t_idx] || self.scratch.matched_cluster[c_idx] {
                continue;
            }
            self.scratch.matched_track[t_idx] = true;
            self.scratch.matched_cluster[c_idx] = true;
            self.scratch.assignments[t_idx] = Some(c_idx);
        }

        let mut cluster_slots: Vec<Option<InternalCluster>> =
            clusters.into_iter().map(Some).collect();
        let prev_tracks = core::mem::take(&mut self.active_tracks);
        let mut next_active = Vec::with_capacity(track_len.max(cluster_len));
        for (t_idx, mut track) in prev_tracks.into_iter().enumerate() {
            if let Some(c_idx) = self.scratch.assignments[t_idx] {
                let cluster = cluster_slots[c_idx].take().expect("unmatched cluster");
                track.lifespan_batches = track.lifespan_batches.saturating_add(1);
                track.last_batch = batch_index;
                if track.incident_edges != cluster.incident_edges {
                    track.has_rewrite_interaction = true;
                    track.interaction_batches = track.interaction_batches.saturating_add(1);
                }
                track.peak_node_count = track.peak_node_count.max(cluster.nodes.len() as u64);
                track.nodes = cluster.nodes;
                track.incident_edges = cluster.incident_edges;
                next_active.push(track);
            } else {
                self.completed_tracks.push(track.to_summary());
            }
        }

        for (c_idx, slot) in cluster_slots.into_iter().enumerate() {
            if self.scratch.matched_cluster[c_idx] {
                continue;
            }
            let cluster = slot.expect("unmatched cluster");
            let track_id = self.next_track_id;
            self.next_track_id = self.next_track_id.saturating_add(1);
            next_active.push(ActiveTrack {
                track_id,
                start_batch: batch_index,
                last_batch: batch_index,
                lifespan_batches: 1,
                has_rewrite_interaction: false,
                interaction_batches: 0,
                peak_node_count: cluster.nodes.len() as u64,
                nodes: cluster.nodes,
                incident_edges: cluster.incident_edges,
            });
        }

        next_active.sort_by_key(|t| t.track_id);
        self.active_tracks = next_active;
    }

    /// Finalizes tracking and summarizes stable defects (`L >= min_stable_lifespan && interaction`).
    #[must_use]
    pub fn finalize(mut self) -> ExperimentCReport {
        for track in self.active_tracks.drain(..) {
            self.completed_tracks.push(track.to_summary());
        }
        let total_tracks = self.completed_tracks.len() as u64;
        let min_life = self.config.min_stable_lifespan;

        let mut stable_defects = Vec::new();
        let mut longest_defect_life = 0_u64;
        let mut longest_interacting_life = 0_u64;
        let mut static_long_lived_count = 0_u64;

        for summary in self.completed_tracks {
            if summary.has_rewrite_interaction
                && summary.lifespan_batches > longest_interacting_life
            {
                longest_interacting_life = summary.lifespan_batches;
            }
            if summary.lifespan_batches >= min_life {
                if summary.has_rewrite_interaction {
                    if summary.lifespan_batches > longest_defect_life {
                        longest_defect_life = summary.lifespan_batches;
                    }
                    stable_defects.push(summary);
                } else {
                    static_long_lived_count = static_long_lived_count.saturating_add(1);
                }
            }
        }

        stable_defects.sort_by(|a, b| {
            b.lifespan_batches
                .cmp(&a.lifespan_batches)
                .then_with(|| a.track_id.cmp(&b.track_id))
        });

        ExperimentCReport {
            observed_batches: self.observed_batches,
            total_tracks,
            stable_defect_count: stable_defects.len() as u64,
            longest_defect_life,
            longest_interacting_life,
            static_long_lived_count,
            stable_defects,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hrs_core::{EngineConfig, StepStatus, Universe};
    use hrs_rules::{RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

    #[test]
    fn defect_tracker_observe_matches_observe_clusters_across_batches() {
        let rule = RuleSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("tri-rewire".to_owned()),
            arity: 2,
            injective: true,
            lhs_var_count: 3,
            new_vars: vec![],
            lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
            rhs: vec![vec![VarId(0), VarId(2)], vec![VarId(2), VarId(1)]],
        }
        .validate()
        .unwrap();
        let mut edges = Vec::new();
        for i in 0..16_u64 {
            edges.push(vec![NodeId(i), NodeId((i + 1) % 16)]);
        }
        edges.push(vec![NodeId(2), NodeId(0)]);
        edges.push(vec![NodeId(10), NodeId(8)]);
        edges.push(vec![NodeId(0), NodeId(5)]);
        let seed = SeedGraphSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("defect-test-seed".to_owned()),
            arity: 2,
            nodes: None,
            edges,
        }
        .validate()
        .unwrap();

        let cfg = ExperimentCConfig::default();
        let mut u = Universe::new(rule, &seed, EngineConfig::default()).unwrap();
        let mut fast = DefectTracker::new(cfg.clone());
        let mut public = DefectTracker::new(cfg.clone());

        fast.observe(0, u.view());
        public.observe_clusters(0, detect_defect_clusters(u.view(), &cfg));

        for _ in 0..25 {
            let out = u.step_batch();
            if out.events_applied > 0 {
                let step = u.view().step_count();
                fast.observe(step, u.view());
                public.observe_clusters(step, detect_defect_clusters(u.view(), &cfg));
            }
            if out.status != StepStatus::Active {
                break;
            }
        }

        assert_eq!(fast.finalize(), public.finalize());
    }
}
