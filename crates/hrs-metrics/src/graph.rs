use std::collections::{BTreeMap, VecDeque};

use hrs_core::{SplitMix64, UniverseView};
use hrs_rules::NodeId;
use serde::{Deserialize, Serialize};

use crate::wl::compute_wl_hash;

/// Read-only indexed snapshot of a [`UniverseView`] with deterministic ascending
/// `NodeId` ordering, weakly connected components over active nodes, and simple
/// undirected adjacency (excluding self-loops and deduplicating parallel edges).
#[derive(Debug, Clone)]
pub struct GraphProjection {
    pub nodes: Vec<NodeId>,
    pub node_index: BTreeMap<NodeId, usize>,
    pub out_degrees: Vec<u64>,
    pub in_degrees: Vec<u64>,
    pub total_degrees: Vec<u64>,
    pub self_loop_counts: Vec<u64>,
    pub alive_edge_count: u64,
    pub max_total_degree: u64,
    pub active_node_indices: Vec<usize>,
    pub active_nodes: Vec<NodeId>,
    pub undirected_simple_adj: Vec<Vec<usize>>,
    /// Active weakly connected components sorted by `(len desc, min NodeId asc)`.
    pub active_components: Vec<Vec<usize>>,
    /// Largest active component node indices sorted ascending by `NodeId`.
    pub lcc_indices: Vec<usize>,
    /// Largest active component node IDs sorted ascending.
    pub lcc_nodes: Vec<NodeId>,
    /// Number of alive edges (including parallel edges and self-loops) with both endpoints in `V_lcc`.
    pub lcc_edge_count: u64,
}

impl GraphProjection {
    /// Builds a read-only projection strictly from [`UniverseView`] (`INV-05`).
    #[must_use]
    pub fn from_view(view: UniverseView<'_>) -> Self {
        let nodes: Vec<NodeId> = view.node_ids().collect();
        let n = nodes.len();
        let mut node_index = BTreeMap::new();
        for (idx, &node_id) in nodes.iter().enumerate() {
            node_index.insert(node_id, idx);
        }

        let mut out_degrees = vec![0_u64; n];
        let mut in_degrees = vec![0_u64; n];
        let mut total_degrees = vec![0_u64; n];
        let mut self_loop_counts = vec![0_u64; n];
        let mut undirected_simple_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut alive_edge_count = 0_u64;

        for edge in view.alive_edges() {
            alive_edge_count = alive_edge_count.saturating_add(1);
            let u = *node_index
                .get(&edge.endpoints[0])
                .expect("edge source exists in node_ids");
            let v = *node_index
                .get(&edge.endpoints[1])
                .expect("edge target exists in node_ids");
            out_degrees[u] = out_degrees[u].saturating_add(1);
            in_degrees[v] = in_degrees[v].saturating_add(1);
            if u == v {
                self_loop_counts[u] = self_loop_counts[u].saturating_add(1);
                total_degrees[u] = total_degrees[u].saturating_add(2);
            } else {
                total_degrees[u] = total_degrees[u].saturating_add(1);
                total_degrees[v] = total_degrees[v].saturating_add(1);
                undirected_simple_adj[u].push(v);
                undirected_simple_adj[v].push(u);
            }
        }

        for adj in &mut undirected_simple_adj {
            adj.sort_unstable();
            adj.dedup();
        }

        let mut active_node_indices = Vec::new();
        let mut active_nodes = Vec::new();
        let mut max_total_degree = 0_u64;
        for (idx, &deg) in total_degrees.iter().enumerate() {
            if deg > 0 {
                active_node_indices.push(idx);
                active_nodes.push(nodes[idx]);
                if deg > max_total_degree {
                    max_total_degree = deg;
                }
            }
        }

        // Compute weakly connected components strictly over V_active so V_lcc ⊆ V_active.
        let mut visited = vec![false; n];
        let mut active_components: Vec<Vec<usize>> = Vec::new();
        let mut queue = VecDeque::new();
        for &start in &active_node_indices {
            if visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back(start);
            let mut comp = Vec::new();
            while let Some(cur) = queue.pop_front() {
                comp.push(cur);
                for &next in &undirected_simple_adj[cur] {
                    if !visited[next] {
                        visited[next] = true;
                        queue.push_back(next);
                    }
                }
            }
            comp.sort_unstable();
            active_components.push(comp);
        }

        active_components.sort_by(|a, b| {
            b.len()
                .cmp(&a.len())
                .then_with(|| a.first().cmp(&b.first()))
        });

        let lcc_indices = active_components.first().cloned().unwrap_or_default();
        let lcc_nodes: Vec<NodeId> = lcc_indices.iter().map(|&idx| nodes[idx]).collect();
        let mut in_lcc = vec![false; n];
        for &idx in &lcc_indices {
            in_lcc[idx] = true;
        }
        let mut lcc_edge_count = 0_u64;
        for edge in view.alive_edges() {
            let u = node_index[&edge.endpoints[0]];
            let v = node_index[&edge.endpoints[1]];
            if in_lcc[u] && in_lcc[v] {
                lcc_edge_count = lcc_edge_count.saturating_add(1);
            }
        }

        Self {
            nodes,
            node_index,
            out_degrees,
            in_degrees,
            total_degrees,
            self_loop_counts,
            alive_edge_count,
            max_total_degree,
            active_node_indices,
            active_nodes,
            undirected_simple_adj,
            active_components,
            lcc_indices,
            lcc_nodes,
            lcc_edge_count,
        }
    }

    #[must_use]
    pub fn total_node_count(&self) -> u64 {
        self.nodes.len() as u64
    }

    #[must_use]
    pub fn active_node_count(&self) -> u64 {
        self.active_nodes.len() as u64
    }

    #[must_use]
    pub fn isolated_node_count(&self) -> u64 {
        self.total_node_count()
            .saturating_sub(self.active_node_count())
    }

    #[must_use]
    pub fn active_node_ratio(&self) -> f64 {
        let total = self.total_node_count();
        if total == 0 {
            0.0
        } else {
            (self.active_node_count() as f64 / total as f64).clamp(0.0, 1.0)
        }
    }

    #[must_use]
    pub fn lcc_ratio(&self) -> f64 {
        let active = self.active_node_count();
        if active == 0 {
            0.0
        } else {
            (self.lcc_nodes.len() as f64 / active as f64).clamp(0.0, 1.0)
        }
    }

    #[must_use]
    pub fn max_hub_ratio(&self) -> f64 {
        if self.alive_edge_count == 0 {
            0.0
        } else {
            self.max_total_degree as f64 / self.alive_edge_count as f64
        }
    }

    /// Computes the total-degree distribution across all nodes (`V_total`), including
    /// degree-0 isolated nodes, parallel multiedge multiplicity, and self-loops (`+2`).
    #[must_use]
    pub fn degree_distribution(&self) -> DegreeDistribution {
        let mut histogram: BTreeMap<u64, u64> = BTreeMap::new();
        let mut sum_all = 0_u128;
        let mut sum_active = 0_u128;
        let mut active_degrees: Vec<u64> = Vec::with_capacity(self.active_node_indices.len());
        let mut min_active = u64::MAX;
        let mut max_active = 0_u64;

        // Iterate strictly in ascending NodeId order for deterministic floating-point sums.
        for &deg in &self.total_degrees {
            let entry = histogram.entry(deg).or_insert(0);
            *entry = entry.saturating_add(1);
            sum_all = sum_all.saturating_add(u128::from(deg));
            if deg > 0 {
                sum_active = sum_active.saturating_add(u128::from(deg));
                active_degrees.push(deg);
                if deg < min_active {
                    min_active = deg;
                }
                if deg > max_active {
                    max_active = deg;
                }
            }
        }

        let total_nodes = self.total_node_count();
        let active_nodes = active_degrees.len() as u64;
        let mean_degree = if total_nodes == 0 {
            0.0
        } else {
            sum_all as f64 / total_nodes as f64
        };

        let (median_active_degree, active_degree_std_dev) = if active_degrees.is_empty() {
            (0.0, 0.0)
        } else {
            let mut sorted = active_degrees.clone();
            sorted.sort_unstable();
            let mid = sorted.len() / 2;
            let median = if sorted.len().is_multiple_of(2) {
                (sorted[mid - 1] as f64 + sorted[mid] as f64) * 0.5
            } else {
                sorted[mid] as f64
            };
            // Pure integer equality check avoids floating-point jitter when all active degrees match.
            let std_dev = if min_active == max_active {
                0.0
            } else {
                let mean_active = sum_active as f64 / active_nodes as f64;
                let mut sq_sum = 0.0_f64;
                for &deg in &active_degrees {
                    let diff = deg as f64 - mean_active;
                    sq_sum += diff * diff;
                }
                (sq_sum / active_nodes as f64).max(0.0).sqrt()
            };
            (median, std_dev)
        };

        DegreeDistribution {
            histogram,
            total_nodes,
            active_nodes,
            max_degree: self.max_total_degree,
            mean_degree,
            median_active_degree,
            active_degree_std_dev,
        }
    }
}

/// Total-degree distribution summary over `V_total` (counting multiedge multiplicity;
/// self-loop adds `+2` to its endpoint's total degree matching `hrs-core`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DegreeDistribution {
    pub histogram: BTreeMap<u64, u64>,
    pub total_nodes: u64,
    pub active_nodes: u64,
    pub max_degree: u64,
    pub mean_degree: f64,
    pub median_active_degree: f64,
    pub active_degree_std_dev: f64,
}

/// Computes the Total Variation Distance (TVD) between two total-degree distributions
/// using strictly ascending degree summation order (`[0.0, 1.0]`).
#[must_use]
pub fn compute_degree_tvd(a: &DegreeDistribution, b: &DegreeDistribution) -> f64 {
    if a.total_nodes == 0 && b.total_nodes == 0 {
        return 0.0;
    }
    if a.total_nodes == 0 || b.total_nodes == 0 {
        return 1.0;
    }

    let total_a = a.total_nodes as f64;
    let total_b = b.total_nodes as f64;
    let mut iter_a = a.histogram.iter().peekable();
    let mut iter_b = b.histogram.iter().peekable();
    let mut abs_sum = 0.0_f64;

    loop {
        match (iter_a.peek(), iter_b.peek()) {
            (Some(&(deg_a, count_a)), Some(&(deg_b, count_b))) => match deg_a.cmp(deg_b) {
                core::cmp::Ordering::Less => {
                    let p = *count_a as f64 / total_a;
                    abs_sum += p;
                    iter_a.next();
                }
                core::cmp::Ordering::Greater => {
                    let q = *count_b as f64 / total_b;
                    abs_sum += q;
                    iter_b.next();
                }
                core::cmp::Ordering::Equal => {
                    let p = *count_a as f64 / total_a;
                    let q = *count_b as f64 / total_b;
                    abs_sum += (p - q).abs();
                    iter_a.next();
                    iter_b.next();
                }
            },
            (Some(&(_, count_a)), None) => {
                abs_sum += *count_a as f64 / total_a;
                iter_a.next();
            }
            (None, Some(&(_, count_b))) => {
                abs_sum += *count_b as f64 / total_b;
                iter_b.next();
            }
            (None, None) => break,
        }
    }

    (0.5 * abs_sum).clamp(0.0, 1.0)
}

/// Basic graph metrics summary emitted by `hrs-metrics`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphMetricsSummary {
    pub total_nodes: u64,
    pub active_nodes: u64,
    pub isolated_nodes: u64,
    pub alive_edges: u64,
    pub active_node_ratio: f64,
    pub active_component_count: u64,
    pub total_component_count: u64,
    pub lcc_node_count: u64,
    pub lcc_edge_count: u64,
    pub lcc_ratio: f64,
    pub max_total_degree: u64,
    pub max_hub_ratio: f64,
    pub degree_distribution: DegreeDistribution,
    #[serde(with = "hrs_rules::hex_u64")]
    pub wl_hash: u64,
}

/// Computes all basic read-only graph metrics on `view` (`INV-05`).
#[must_use]
pub fn basic_graph_metrics(view: UniverseView<'_>) -> GraphMetricsSummary {
    let proj = GraphProjection::from_view(view);
    let degree_distribution = proj.degree_distribution();
    let active_component_count = proj.active_components.len() as u64;
    let isolated_nodes = proj.isolated_node_count();
    let total_component_count = active_component_count.saturating_add(isolated_nodes);
    let wl_hash = compute_wl_hash(view);

    GraphMetricsSummary {
        total_nodes: proj.total_node_count(),
        active_nodes: proj.active_node_count(),
        isolated_nodes,
        alive_edges: proj.alive_edge_count,
        active_node_ratio: proj.active_node_ratio(),
        active_component_count,
        total_component_count,
        lcc_node_count: proj.lcc_nodes.len() as u64,
        lcc_edge_count: proj.lcc_edge_count,
        lcc_ratio: proj.lcc_ratio(),
        max_total_degree: proj.max_total_degree,
        max_hub_ratio: proj.max_hub_ratio(),
        degree_distribution,
        wl_hash,
    }
}

/// Deterministically samples `min(max_samples, sorted_nodes.len())` nodes using an
/// independent [`SplitMix64`] instance (strictly `u64` bounds, zero `usize` RNG calls).
/// Returned nodes are sorted ascending by `NodeId` to enforce fixed summation order.
#[must_use]
pub fn sample_nodes_deterministic(
    sorted_nodes: &[NodeId],
    max_samples: u64,
    seed: u64,
) -> Vec<NodeId> {
    let len = sorted_nodes.len() as u64;
    if len <= max_samples {
        return sorted_nodes.to_vec();
    }
    let mut pool = sorted_nodes.to_vec();
    let mut rng = SplitMix64::new(seed);
    let k = max_samples;
    let mut i = 0_u64;
    while i < k {
        let remaining = len - i;
        let j = i + rng.next_bounded_u64(remaining);
        pool.swap(i as usize, j as usize);
        i += 1;
    }
    pool.truncate(k as usize);
    pool.sort_unstable();
    pool
}

/// Runs an unweighted undirected BFS from one or more source node indices over `adj`.
#[must_use]
pub fn undirected_bfs_distances(adj: &[Vec<usize>], start_indices: &[usize]) -> Vec<Option<u64>> {
    let mut dist: Vec<Option<u64>> = vec![None; adj.len()];
    let mut queue = VecDeque::new();
    for &start in start_indices {
        if start < adj.len() && dist[start].is_none() {
            dist[start] = Some(0);
            queue.push_back(start);
        }
    }
    while let Some(cur) = queue.pop_front() {
        let next_d = dist[cur]
            .expect("queued node has distance")
            .saturating_add(1);
        for &neighbor in &adj[cur] {
            if dist[neighbor].is_none() {
                dist[neighbor] = Some(next_d);
                queue.push_back(neighbor);
            }
        }
    }
    dist
}
