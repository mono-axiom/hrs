use std::collections::{BTreeSet, VecDeque};

use hrs_core::UniverseView;
use hrs_rules::{EdgeId, NodeId};
use serde::{Deserialize, Serialize};

use crate::config::ExperimentCConfig;
use crate::graph::GraphProjection;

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
    let proj = GraphProjection::from_view(view);
    let active_count = proj.active_node_count();
    if active_count == 0 {
        return Vec::new();
    }

    let dist = proj.degree_distribution();
    let use_degree_criterion = dist.active_degree_std_dev > 0.0;
    let degree_threshold =
        dist.median_active_degree + cfg.degree_sigma_multiplier * dist.active_degree_std_dev;

    // Chiba-Nishizeki undirected simple triangle membership (ignores self-loops and parallel edges).
    let n = proj.nodes.len();
    let mut oriented: Vec<Vec<usize>> = vec![Vec::new(); n];
    for &u in &proj.active_node_indices {
        let deg_u = proj.undirected_simple_adj[u].len();
        for &v in &proj.undirected_simple_adj[u] {
            let deg_v = proj.undirected_simple_adj[v].len();
            if (deg_u, u) < (deg_v, v) {
                oriented[u].push(v);
            }
        }
        oriented[u].sort_unstable_by_key(|&v| (proj.undirected_simple_adj[v].len(), v));
    }

    let mut in_triangle = vec![false; n];
    for &u in &proj.active_node_indices {
        let out_u = &oriented[u];
        for &v in out_u {
            let out_v = &oriented[v];
            let mut iu = 0;
            let mut iv = 0;
            while iu < out_u.len() && iv < out_v.len() {
                let wu = out_u[iu];
                let wv = out_v[iv];
                let ku = (proj.undirected_simple_adj[wu].len(), wu);
                let kv = (proj.undirected_simple_adj[wv].len(), wv);
                match ku.cmp(&kv) {
                    core::cmp::Ordering::Less => iu += 1,
                    core::cmp::Ordering::Greater => iv += 1,
                    core::cmp::Ordering::Equal => {
                        in_triangle[u] = true;
                        in_triangle[v] = true;
                        in_triangle[wu] = true;
                        iu += 1;
                        iv += 1;
                    }
                }
            }
        }
    }

    let mut qualified = vec![false; n];
    for &u in &proj.active_node_indices {
        let by_deg = use_degree_criterion && (proj.total_degrees[u] as f64) > degree_threshold;
        if in_triangle[u] || by_deg {
            qualified[u] = true;
        }
    }

    // Extract connected components of the induced subgraph G[D].
    let mut visited = vec![false; n];
    let mut queue = VecDeque::new();
    let mut clusters = Vec::new();
    let active_f = active_count as f64;

    for &start in &proj.active_node_indices {
        if !qualified[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut comp = Vec::new();
        while let Some(cur) = queue.pop_front() {
            comp.push(cur);
            for &next in &proj.undirected_simple_adj[cur] {
                if qualified[next] && !visited[next] {
                    visited[next] = true;
                    queue.push_back(next);
                }
            }
        }

        // Filter each individual cluster strictly `< max_cluster_active_ratio * |V_active|`.
        if (comp.len() as f64 / active_f) >= cfg.max_cluster_active_ratio {
            continue;
        }

        let mut nodes = BTreeSet::new();
        let mut incident_edges = BTreeSet::new();
        for idx in comp {
            let nid = proj.nodes[idx];
            nodes.insert(nid);
            incident_edges.extend(view.out_edges(nid).iter().copied());
            incident_edges.extend(view.in_edges(nid).iter().copied());
        }
        if let Some(&min_node_id) = nodes.first() {
            clusters.push(DefectCluster {
                nodes,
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
    nodes: BTreeSet<NodeId>,
    incident_edges: BTreeSet<EdgeId>,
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
        }
    }

    /// Observes a batch snapshot strictly through read-only [`UniverseView`] (`INV-05`).
    pub fn observe(&mut self, batch_index: u64, view: UniverseView<'_>) {
        let clusters = detect_defect_clusters(view, &self.config);
        self.observe_clusters(batch_index, clusters);
    }

    /// Observes precomputed clusters for deterministic unit testing and tracker reuse.
    pub fn observe_clusters(&mut self, batch_index: u64, clusters: Vec<DefectCluster>) {
        self.observed_batches = self.observed_batches.saturating_add(1);

        let mut candidates: Vec<(usize, usize, u64, u64, u64, NodeId)> = Vec::new();
        for (t_idx, track) in self.active_tracks.iter().enumerate() {
            for (c_idx, cluster) in clusters.iter().enumerate() {
                let inter = track.nodes.intersection(&cluster.nodes).count() as u64;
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
                    candidates.push((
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
        candidates.sort_by(|a, b| {
            let lhs = u128::from(b.2) * u128::from(a.3);
            let rhs = u128::from(a.2) * u128::from(b.3);
            lhs.cmp(&rhs)
                .then_with(|| a.4.cmp(&b.4))
                .then_with(|| a.5.cmp(&b.5))
        });

        let mut matched_track = vec![false; self.active_tracks.len()];
        let mut matched_cluster = vec![false; clusters.len()];
        let mut assignments: Vec<Option<usize>> = vec![None; self.active_tracks.len()];

        for (t_idx, c_idx, _, _, _, _) in candidates {
            if matched_track[t_idx] || matched_cluster[c_idx] {
                continue;
            }
            matched_track[t_idx] = true;
            matched_cluster[c_idx] = true;
            assignments[t_idx] = Some(c_idx);
        }

        let prev_tracks = core::mem::take(&mut self.active_tracks);
        let mut next_active = Vec::new();
        for (t_idx, mut track) in prev_tracks.into_iter().enumerate() {
            if let Some(c_idx) = assignments[t_idx] {
                let cluster = &clusters[c_idx];
                track.lifespan_batches = track.lifespan_batches.saturating_add(1);
                track.last_batch = batch_index;
                if track.incident_edges != cluster.incident_edges {
                    track.has_rewrite_interaction = true;
                    track.interaction_batches = track.interaction_batches.saturating_add(1);
                }
                track.peak_node_count = track.peak_node_count.max(cluster.nodes.len() as u64);
                track.nodes = cluster.nodes.clone();
                track.incident_edges = cluster.incident_edges.clone();
                next_active.push(track);
            } else {
                self.completed_tracks.push(track.to_summary());
            }
        }

        for (c_idx, cluster) in clusters.into_iter().enumerate() {
            if matched_cluster[c_idx] {
                continue;
            }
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
