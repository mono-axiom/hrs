use std::collections::{BTreeMap, VecDeque};

use hrs_core::UniverseView;
use hrs_core::hash::CanonicalHasher;
use hrs_rules::NodeId;
use serde::{Deserialize, Serialize};

const WL_INIT_DOMAIN: &[u8] = b"hrs-metrics-wl-init-v1";
const WL_ROUND_DOMAIN: &[u8] = b"hrs-metrics-wl-round-v1";
const WL_FINAL_DOMAIN: &[u8] = b"hrs-metrics-wl-final-v1";
const WL_ROUNDS: u64 = 3;

#[derive(Debug, Clone, Default)]
pub(crate) struct WlScratch {
    nodes: Vec<NodeId>,
    dense_table: Vec<usize>,
    out_degrees: Vec<u64>,
    in_degrees: Vec<u64>,
    self_loops: Vec<u64>,
    out_non_self: Vec<usize>,
    in_non_self: Vec<usize>,
    non_self_edges: Vec<(usize, usize)>,
    csr_offsets: Vec<usize>,
    csr_raw: Vec<usize>,
    csr_cursor: Vec<usize>,
    out_offsets: Vec<usize>,
    out_rle: Vec<(usize, u64)>,
    in_offsets: Vec<usize>,
    in_rle: Vec<(usize, u64)>,
    colors: Vec<u64>,
    next_colors: Vec<u64>,
    out_pairs: Vec<(u64, u64)>,
    in_pairs: Vec<(u64, u64)>,
}

enum NodeIndexMap<'a> {
    Dense(&'a [usize]),
    Sparse(BTreeMap<NodeId, usize>),
}

impl<'a> NodeIndexMap<'a> {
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

/// Builds sorted `(neighbor_idx, multiplicity)` CSR arrays from raw directed pairs,
/// reusing scratch vectors.
#[allow(clippy::too_many_arguments)]
fn build_rle_csr_into(
    n: usize,
    degrees: &[usize],
    edges: &[(usize, usize)],
    use_source: bool,
    offsets: &mut Vec<usize>,
    raw: &mut Vec<usize>,
    cursor: &mut Vec<usize>,
    rle_offsets: &mut Vec<usize>,
    rle_data: &mut Vec<(usize, u64)>,
) {
    offsets.clear();
    offsets.resize(n + 1, 0);
    for i in 0..n {
        offsets[i + 1] = offsets[i] + degrees[i];
    }
    let total = offsets[n];
    raw.clear();
    raw.resize(total, 0);
    cursor.clear();
    cursor.extend_from_slice(&offsets[..n]);
    for &(u, v) in edges {
        let (owner, neighbor) = if use_source { (u, v) } else { (v, u) };
        let pos = cursor[owner];
        raw[pos] = neighbor;
        cursor[owner] = pos + 1;
    }

    rle_offsets.clear();
    rle_offsets.resize(n + 1, 0);
    rle_data.clear();
    rle_data.reserve(total);
    for i in 0..n {
        let slice = &mut raw[offsets[i]..offsets[i + 1]];
        if !slice.is_empty() {
            sort_small(slice);
            let mut cur_neighbor = slice[0];
            let mut mult = 1_u64;
            for &neighbor in &slice[1..] {
                if neighbor == cur_neighbor {
                    mult = mult.saturating_add(1);
                } else {
                    rle_data.push((cur_neighbor, mult));
                    cur_neighbor = neighbor;
                    mult = 1;
                }
            }
            rle_data.push((cur_neighbor, mult));
        }
        rle_offsets[i + 1] = rle_data.len();
    }
}

/// Computes a deterministic 3-round 1-WL unlabeled structural hash over `view`.
///
/// Properties:
/// - Invariant to `NodeId` relabeling and `EdgeId` permutation.
/// - Counts parallel multiedge multiplicity explicitly via `(neighbor_color, multiplicity)` pairs.
/// - Distinguishes edge direction (separate outgoing and incoming neighbor multisets).
/// - Accounts for self-loops and isolated degree-0 nodes.
/// - Pure integer little-endian hashing (`CanonicalHasher`, zero `usize`).
#[must_use]
pub fn compute_wl_hash(view: UniverseView<'_>) -> u64 {
    let mut scratch = WlScratch::default();
    compute_wl_hash_with_scratch(view, &mut scratch)
}

pub(crate) fn compute_wl_hash_with_scratch(view: UniverseView<'_>, scratch: &mut WlScratch) -> u64 {
    scratch.nodes.clear();
    scratch.nodes.extend(view.node_ids());
    let n = scratch.nodes.len();
    let node_index = NodeIndexMap::from_sorted_nodes(&scratch.nodes, &mut scratch.dense_table);

    scratch.out_degrees.clear();
    scratch.out_degrees.resize(n, 0);
    scratch.in_degrees.clear();
    scratch.in_degrees.resize(n, 0);
    scratch.self_loops.clear();
    scratch.self_loops.resize(n, 0);
    scratch.out_non_self.clear();
    scratch.out_non_self.resize(n, 0);
    scratch.in_non_self.clear();
    scratch.in_non_self.resize(n, 0);
    scratch.non_self_edges.clear();
    scratch
        .non_self_edges
        .reserve(usize::try_from(view.alive_edge_count()).unwrap_or(0));

    let mut alive_edges = 0_u64;
    let mut active_nodes = 0_u64;

    for edge in view.alive_edges() {
        alive_edges = alive_edges.saturating_add(1);
        let u = node_index.get(edge.endpoints[0]);
        let v = node_index.get(edge.endpoints[1]);
        scratch.out_degrees[u] = scratch.out_degrees[u].saturating_add(1);
        scratch.in_degrees[v] = scratch.in_degrees[v].saturating_add(1);
        if u == v {
            scratch.self_loops[u] = scratch.self_loops[u].saturating_add(1);
        } else {
            scratch.out_non_self[u] += 1;
            scratch.in_non_self[v] += 1;
            scratch.non_self_edges.push((u, v));
        }
    }

    build_rle_csr_into(
        n,
        &scratch.out_non_self,
        &scratch.non_self_edges,
        true,
        &mut scratch.csr_offsets,
        &mut scratch.csr_raw,
        &mut scratch.csr_cursor,
        &mut scratch.out_offsets,
        &mut scratch.out_rle,
    );
    build_rle_csr_into(
        n,
        &scratch.in_non_self,
        &scratch.non_self_edges,
        false,
        &mut scratch.csr_offsets,
        &mut scratch.csr_raw,
        &mut scratch.csr_cursor,
        &mut scratch.in_offsets,
        &mut scratch.in_rle,
    );

    // Precompute constant domain tag states once instead of per-node.
    let mut init_base = CanonicalHasher::new();
    init_base.write_bytes(WL_INIT_DOMAIN);
    let isolated_c0 = {
        let mut h = init_base;
        h.write_u64(0);
        h.write_u64(0);
        h.write_u64(0);
        h.finish()
    };

    // Round 0: initialize node colors from directed degree signature and self-loop count.
    scratch.colors.clear();
    scratch.colors.reserve(n);
    for i in 0..n {
        let out_d = scratch.out_degrees[i];
        let in_d = scratch.in_degrees[i];
        if out_d == 0 && in_d == 0 {
            scratch.colors.push(isolated_c0);
        } else {
            active_nodes = active_nodes.saturating_add(1);
            let mut h = init_base;
            h.write_u64(out_d);
            h.write_u64(in_d);
            h.write_u64(scratch.self_loops[i]);
            scratch.colors.push(h.finish());
        }
    }

    // Rounds 1..=3: refine using sorted `(neighbor_color, multiplicity)` pairs per distinct neighbor.
    scratch.next_colors.clear();
    scratch.next_colors.resize(n, 0);
    let mut cur_isolated = isolated_c0;
    let mut round_domain_base = CanonicalHasher::new();
    round_domain_base.write_bytes(WL_ROUND_DOMAIN);

    for round in 1..=WL_ROUNDS {
        let mut round_base = round_domain_base;
        round_base.write_u64(round);
        let next_isolated = {
            let mut h = round_base;
            h.write_u64(cur_isolated);
            h.write_u64(0);
            h.write_u64(0);
            h.write_u64(0);
            h.finish()
        };

        for i in 0..n {
            if scratch.out_degrees[i] == 0 && scratch.in_degrees[i] == 0 {
                scratch.next_colors[i] = next_isolated;
                continue;
            }
            scratch.out_pairs.clear();
            for &(w, mult) in &scratch.out_rle[scratch.out_offsets[i]..scratch.out_offsets[i + 1]] {
                scratch.out_pairs.push((scratch.colors[w], mult));
            }
            sort_small(&mut scratch.out_pairs);

            scratch.in_pairs.clear();
            for &(u, mult) in &scratch.in_rle[scratch.in_offsets[i]..scratch.in_offsets[i + 1]] {
                scratch.in_pairs.push((scratch.colors[u], mult));
            }
            sort_small(&mut scratch.in_pairs);

            let mut h = round_base;
            h.write_u64(scratch.colors[i]);
            h.write_u64(scratch.self_loops[i]);
            h.write_u64(scratch.out_pairs.len() as u64);
            for &(c, mult) in &scratch.out_pairs {
                h.write_u64(c);
                h.write_u64(mult);
            }
            h.write_u64(scratch.in_pairs.len() as u64);
            for &(c, mult) in &scratch.in_pairs {
                h.write_u64(c);
                h.write_u64(mult);
            }
            scratch.next_colors[i] = h.finish();
        }
        cur_isolated = next_isolated;
        core::mem::swap(&mut scratch.colors, &mut scratch.next_colors);
    }

    scratch.colors.sort_unstable();
    let mut final_hasher = CanonicalHasher::new();
    final_hasher.write_bytes(WL_FINAL_DOMAIN);
    final_hasher.write_u64(n as u64);
    final_hasher.write_u64(active_nodes);
    final_hasher.write_u64(alive_edges);
    for &color in &scratch.colors {
        final_hasher.write_u64(color);
    }
    final_hasher.finish()
}

/// Recorded match when a 3-round 1-WL hash repeats within the sliding window `W`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortCycleHit {
    #[serde(with = "hrs_rules::hex_u64")]
    pub wl_hash: u64,
    pub first_seen_batch: u64,
    pub repeated_at_batch: u64,
    pub period: u64,
}

/// Sliding-window short-cycle detector over 3-round 1-WL signatures (default `W = 32`).
#[derive(Debug, Clone)]
pub struct ShortCycleDetector {
    window_size: usize,
    history: VecDeque<(u64, u64)>,
    counts: BTreeMap<u64, u64>,
}

impl ShortCycleDetector {
    /// Creates a detector holding the previous `window_size` observed batches.
    #[must_use]
    pub fn new(window_size: u64) -> Self {
        Self {
            window_size: window_size.max(1) as usize,
            history: VecDeque::new(),
            counts: BTreeMap::new(),
        }
    }

    /// Returns the configured sliding window width `W`.
    #[must_use]
    pub fn window_size(&self) -> u64 {
        self.window_size as u64
    }

    /// Observes `(batch, wl_hash)` and returns `Some(ShortCycleHit)` if `wl_hash` already
    /// appeared in the preceding `W` observed batches (`1 <= period <= W`).
    pub fn observe(&mut self, batch: u64, wl_hash: u64) -> Option<ShortCycleHit> {
        let hit = if self.counts.contains_key(&wl_hash) {
            self.history
                .iter()
                .rev()
                .find(|&&(_, prev_hash)| prev_hash == wl_hash)
                .map(|&(prev_batch, _)| ShortCycleHit {
                    wl_hash,
                    first_seen_batch: prev_batch,
                    repeated_at_batch: batch,
                    period: batch.saturating_sub(prev_batch),
                })
        } else {
            None
        };

        self.history.push_back((batch, wl_hash));
        let entry = self.counts.entry(wl_hash).or_insert(0);
        *entry = entry.saturating_add(1);

        while self.history.len() > self.window_size {
            if let Some((_, evicted_hash)) = self.history.pop_front()
                && let Some(count) = self.counts.get_mut(&evicted_hash)
            {
                *count -= 1;
                if *count == 0 {
                    self.counts.remove(&evicted_hash);
                }
            }
        }

        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hrs_core::{
        CausalDagStats, EdgeProvenance, EngineConfig, ExecutionMode, RetentionMode, SafetyLimits,
        SnapshotEdge, StepStatus, Universe, UniverseSnapshot, UpdatePolicy,
    };
    use hrs_rules::{EdgeId, EventId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

    fn make_passive_rule() -> hrs_rules::CompiledRule {
        RuleSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("passive".to_owned()),
            arity: 2,
            injective: true,
            lhs_var_count: 2,
            new_vars: vec![],
            lhs: vec![vec![VarId(0), VarId(1)]],
            rhs: vec![vec![VarId(0), VarId(1)]],
        }
        .validate()
        .unwrap()
    }

    #[test]
    fn wl_scratch_reuse_matches_fresh_across_varied_graphs() {
        let rule = make_passive_rule();
        let seed_isolated_self_multi = SeedGraphSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("mixed".to_owned()),
            arity: 2,
            nodes: Some(vec![NodeId(0), NodeId(1), NodeId(2), NodeId(3), NodeId(4)]),
            edges: vec![
                vec![NodeId(0), NodeId(1)],
                vec![NodeId(0), NodeId(1)],
                vec![NodeId(1), NodeId(2)],
                vec![NodeId(2), NodeId(2)],
            ],
        }
        .validate()
        .unwrap();
        let u1 = Universe::new(
            rule.clone(),
            &seed_isolated_self_multi,
            EngineConfig::default(),
        )
        .unwrap();

        let seed_dense_chain = SeedGraphSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("chain".to_owned()),
            arity: 2,
            nodes: None,
            edges: vec![
                vec![NodeId(0), NodeId(1)],
                vec![NodeId(1), NodeId(2)],
                vec![NodeId(2), NodeId(3)],
                vec![NodeId(3), NodeId(0)],
                vec![NodeId(0), NodeId(2)],
            ],
        }
        .validate()
        .unwrap();
        let u2 = Universe::new(rule.clone(), &seed_dense_chain, EngineConfig::default()).unwrap();

        // Sparse high NodeId graph forces NodeIndexMap::Sparse path.
        let mut snap = UniverseSnapshot {
            schema_version: SCHEMA_VERSION.to_owned(),
            arity: 2,
            rule: rule.spec().clone(),
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits::default(),
            prng_state: 0,
            step_count: 0,
            last_status: StepStatus::Active,
            next_node_id: NodeId(50_000_002),
            next_edge_id: EdgeId(2),
            next_event_id: EventId(0),
            causal_stats: CausalDagStats::default(),
            nodes: vec![NodeId(5), NodeId(50_000_000), NodeId(50_000_001)],
            alive_edges: vec![
                SnapshotEdge {
                    id: EdgeId(0),
                    nodes: vec![NodeId(5), NodeId(50_000_000)],
                    birth_depth: 0,
                    provenance: EdgeProvenance::Seed,
                },
                SnapshotEdge {
                    id: EdgeId(1),
                    nodes: vec![NodeId(50_000_000), NodeId(50_000_000)],
                    birth_depth: 0,
                    provenance: EdgeProvenance::Seed,
                },
            ],
            state_hash: 0,
            history: None,
        };
        let tmp_u = Universe::new(
            rule,
            &SeedGraphSpec {
                schema_version: SCHEMA_VERSION.to_owned(),
                name: None,
                arity: 2,
                nodes: Some(snap.nodes.clone()),
                edges: vec![
                    vec![NodeId(5), NodeId(50_000_000)],
                    vec![NodeId(50_000_000), NodeId(50_000_000)],
                ],
            }
            .validate()
            .unwrap(),
            EngineConfig::default(),
        )
        .unwrap();
        snap.state_hash = tmp_u.view().state_hash();
        let u3 = Universe::from_snapshot(snap).unwrap();

        let mut scratch = WlScratch::default();
        for u in [&u1, &u2, &u3, &u1, &u3, &u2] {
            let reused = compute_wl_hash_with_scratch(u.view(), &mut scratch);
            let fresh = compute_wl_hash(u.view());
            assert_eq!(reused, fresh);
        }
    }
}
