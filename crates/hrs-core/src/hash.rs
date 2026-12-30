use hrs_rules::NodeId;

use crate::history::CausalDagStats;
use crate::prng::SplitMix64;
use crate::state::{EdgeProvenance, EdgeRecord, GraphState};

/// Domain separator tag hashed into every canonical state digest.
const STATE_HASH_DOMAIN: &[u8] = b"hrs-core-state-v1";
const FNV_OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;

/// Pure integer little-endian canonical hasher (zero `usize`, zero `std::hash::Hasher`).
#[derive(Debug, Clone, Copy)]
pub struct CanonicalHasher {
    state: u64,
}

impl Default for CanonicalHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl CanonicalHasher {
    /// Initializes a new hasher with the fixed FNV-1a 64-bit offset basis.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: FNV_OFFSET_BASIS,
        }
    }

    /// Absorbs raw bytes in order.
    #[inline]
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state ^= u64::from(byte);
            self.state = self.state.wrapping_mul(FNV_PRIME);
        }
    }

    /// Absorbs a single byte tag.
    #[inline]
    pub fn write_u8(&mut self, value: u8) {
        self.write_bytes(&[value]);
    }

    /// Absorbs a `u64` in explicit little-endian byte order and applies `SplitMix64::mix64`.
    #[inline]
    pub fn write_u64(&mut self, value: u64) {
        let bytes = value.to_le_bytes();
        let mut s = self.state;
        s = (s ^ u64::from(bytes[0])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[1])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[2])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[3])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[4])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[5])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[6])).wrapping_mul(FNV_PRIME);
        s = (s ^ u64::from(bytes[7])).wrapping_mul(FNV_PRIME);
        self.state = SplitMix64::mix64(s);
    }

    /// Finalizes and returns the 64-bit canonical digest.
    #[inline]
    #[must_use]
    pub const fn finish(self) -> u64 {
        SplitMix64::mix64(self.state)
    }
}

/// Computes the canonical, retention-independent state hash across all three
/// retention modes (`MetricsOnly`, `SlidingWindow`, `Full`).
///
/// Covers: ID cursors, `step_count`, `CausalDagStats`, sorted `nodes`
/// (including isolated nodes), and sorted `alive_edges` (including `EdgeId`,
/// endpoints, `birth_depth`, and `EdgeProvenance`).
pub(crate) fn compute_state_hash(
    state: &GraphState,
    step_count: u64,
    causal_stats: &CausalDagStats,
) -> u64 {
    let mut hasher = CanonicalHasher::new();
    hasher.write_bytes(STATE_HASH_DOMAIN);

    hasher.write_u64(state.next_node_id().0);
    hasher.write_u64(state.next_edge_id().0);
    hasher.write_u64(state.next_event_id().0);
    hasher.write_u64(step_count);

    hasher.write_u64(causal_stats.max_causal_depth);
    hasher.write_u64(causal_stats.total_events);
    hasher.write_u64(causal_stats.total_causal_edges);

    // BTreeMap guarantees strictly ascending NodeId order.
    hasher.write_u64(state.node_count());
    for node_id in state.iter_node_ids() {
        hash_node(&mut hasher, node_id);
    }

    // BTreeMap guarantees strictly ascending EdgeId order.
    hasher.write_u64(state.alive_edge_count());
    for edge in state.iter_alive_edges() {
        hash_edge(&mut hasher, edge);
    }

    hasher.finish()
}

fn hash_node(hasher: &mut CanonicalHasher, node_id: NodeId) {
    hasher.write_u64(node_id.0);
}

fn hash_edge(hasher: &mut CanonicalHasher, edge: &EdgeRecord) {
    hasher.write_u64(edge.id.0);
    hasher.write_u64(edge.endpoints[0].0);
    hasher.write_u64(edge.endpoints[1].0);
    hasher.write_u64(edge.birth_depth);
    match edge.provenance {
        EdgeProvenance::Seed => hasher.write_u8(0),
        EdgeProvenance::Event(event_id) => {
            hasher.write_u8(1);
            hasher.write_u64(event_id.0);
        }
        EdgeProvenance::ExternalPerturbation => hasher.write_u8(2),
    }
}
