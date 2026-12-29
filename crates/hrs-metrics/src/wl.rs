use std::collections::{BTreeMap, VecDeque};

use hrs_core::UniverseView;
use hrs_core::hash::CanonicalHasher;
use serde::{Deserialize, Serialize};

const WL_INIT_DOMAIN: &[u8] = b"hrs-metrics-wl-init-v1";
const WL_ROUND_DOMAIN: &[u8] = b"hrs-metrics-wl-round-v1";
const WL_FINAL_DOMAIN: &[u8] = b"hrs-metrics-wl-final-v1";
const WL_ROUNDS: u64 = 3;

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
    let nodes: Vec<_> = view.node_ids().collect();
    let n = nodes.len();
    let mut node_index = BTreeMap::new();
    for (idx, &node_id) in nodes.iter().enumerate() {
        node_index.insert(node_id, idx);
    }

    let mut out_degrees = vec![0_u64; n];
    let mut in_degrees = vec![0_u64; n];
    let mut self_loops = vec![0_u64; n];
    let mut out_mult: Vec<BTreeMap<usize, u64>> = vec![BTreeMap::new(); n];
    let mut in_mult: Vec<BTreeMap<usize, u64>> = vec![BTreeMap::new(); n];
    let mut alive_edges = 0_u64;
    let mut active_nodes = 0_u64;

    for edge in view.alive_edges() {
        alive_edges = alive_edges.saturating_add(1);
        let u = node_index[&edge.endpoints[0]];
        let v = node_index[&edge.endpoints[1]];
        out_degrees[u] = out_degrees[u].saturating_add(1);
        in_degrees[v] = in_degrees[v].saturating_add(1);
        if u == v {
            self_loops[u] = self_loops[u].saturating_add(1);
        } else {
            let out_entry = out_mult[u].entry(v).or_insert(0);
            *out_entry = out_entry.saturating_add(1);
            let in_entry = in_mult[v].entry(u).or_insert(0);
            *in_entry = in_entry.saturating_add(1);
        }
    }

    // Round 0: initialize node colors from directed degree signature and self-loop count.
    let mut colors = Vec::with_capacity(n);
    for i in 0..n {
        if out_degrees[i] > 0 || in_degrees[i] > 0 {
            active_nodes = active_nodes.saturating_add(1);
        }
        let mut h = CanonicalHasher::new();
        h.write_bytes(WL_INIT_DOMAIN);
        h.write_u64(out_degrees[i]);
        h.write_u64(in_degrees[i]);
        h.write_u64(self_loops[i]);
        colors.push(h.finish());
    }

    // Rounds 1..=3: refine using sorted `(neighbor_color, multiplicity)` pairs per distinct neighbor.
    let mut next_colors = vec![0_u64; n];
    let mut out_pairs: Vec<(u64, u64)> = Vec::new();
    let mut in_pairs: Vec<(u64, u64)> = Vec::new();

    for round in 1..=WL_ROUNDS {
        for i in 0..n {
            out_pairs.clear();
            for (&w, &mult) in &out_mult[i] {
                out_pairs.push((colors[w], mult));
            }
            out_pairs.sort_unstable();

            in_pairs.clear();
            for (&u, &mult) in &in_mult[i] {
                in_pairs.push((colors[u], mult));
            }
            in_pairs.sort_unstable();

            let mut h = CanonicalHasher::new();
            h.write_bytes(WL_ROUND_DOMAIN);
            h.write_u64(round);
            h.write_u64(colors[i]);
            h.write_u64(self_loops[i]);
            h.write_u64(out_pairs.len() as u64);
            for &(c, mult) in &out_pairs {
                h.write_u64(c);
                h.write_u64(mult);
            }
            h.write_u64(in_pairs.len() as u64);
            for &(c, mult) in &in_pairs {
                h.write_u64(c);
                h.write_u64(mult);
            }
            next_colors[i] = h.finish();
        }
        core::mem::swap(&mut colors, &mut next_colors);
    }

    colors.sort_unstable();
    let mut final_hasher = CanonicalHasher::new();
    final_hasher.write_bytes(WL_FINAL_DOMAIN);
    final_hasher.write_u64(n as u64);
    final_hasher.write_u64(active_nodes);
    final_hasher.write_u64(alive_edges);
    for color in colors {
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
