use std::cmp::Ordering;
use std::collections::BTreeSet;

use hrs_rules::{CompiledRule, EdgeId, NodeId};

use crate::config::MatchBudgetReason;
use crate::state::GraphState;
use crate::view::UniverseView;

const ABSENT_NODE_SLOT: u32 = u32::MAX;
const MAX_INLINE_MID: usize = 1 << 30;

/// Canonical `Oldest-First` total-order key and unique match identifier
/// (`batch-oldest-first-policy`): `(sorted_asc(consumed_EdgeIds), ordered_LHS_EdgeIds)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MatchKey {
    pub sorted_consumed_edges: Vec<EdgeId>,
    pub ordered_lhs_edges: Vec<EdgeId>,
}

impl MatchKey {
    /// Constructs a `MatchKey` from LHS edges in rule declaration order.
    #[must_use]
    pub fn from_ordered_lhs(ordered_lhs_edges: Vec<EdgeId>) -> Self {
        let mut sorted_consumed_edges = ordered_lhs_edges.clone();
        sorted_consumed_edges.sort();
        Self {
            sorted_consumed_edges,
            ordered_lhs_edges,
        }
    }
}

/// Complete validated rule match with its canonical key and variable bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateMatch {
    pub key: MatchKey,
    pub var_bindings: Vec<NodeId>,
}

/// Zero-allocation canonical `Oldest-First` key for `1 <= K <= 4` distinct LHS edges.
///
/// Because every match consumes `K` strictly distinct `EdgeId`s, `sorted` is strictly
/// ascending. For identical `sorted`, packing each LHS position's sorted rank `p_i`
/// (2 bits each, MSB-first, trailing bits zero) into `perm` preserves exact
/// lexicographical order against `ordered_lhs_edges`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InlineKey<const K: usize> {
    pub sorted: [EdgeId; K],
    pub perm: u8,
}

impl<const K: usize> PartialOrd for InlineKey<K> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<const K: usize> Ord for InlineKey<K> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        let mut i = 0;
        while i < K {
            let a = self.sorted[i].0;
            let b = other.sorted[i].0;
            if a != b {
                return a.cmp(&b);
            }
            i += 1;
        }
        self.perm.cmp(&other.perm)
    }
}

impl<const K: usize> InlineKey<K> {
    #[inline]
    pub fn from_ordered_lhs(ordered: &[EdgeId; K]) -> Self {
        let mut pairs = [(EdgeId(0), 0_u8); K];
        let mut i = 0;
        while i < K {
            pairs[i] = (ordered[i], i as u8);
            i += 1;
        }

        // Optimal branchless-friendly sorting networks for K = 1..=4.
        match K {
            1 => {}
            2 => {
                cmp_swap(&mut pairs, 0, 1);
            }
            3 => {
                cmp_swap(&mut pairs, 0, 1);
                cmp_swap(&mut pairs, 1, 2);
                cmp_swap(&mut pairs, 0, 1);
            }
            4 => {
                cmp_swap(&mut pairs, 0, 1);
                cmp_swap(&mut pairs, 2, 3);
                cmp_swap(&mut pairs, 0, 2);
                cmp_swap(&mut pairs, 1, 3);
                cmp_swap(&mut pairs, 1, 2);
            }
            _ => unreachable!("InlineKey supports strictly K in 1..=4"),
        }

        let mut sorted = [EdgeId(0); K];
        let mut inv = [0_u8; K];
        let mut sorted_pos = 0;
        while sorted_pos < K {
            let (eid, orig_idx) = pairs[sorted_pos];
            sorted[sorted_pos] = eid;
            inv[orig_idx as usize] = sorted_pos as u8;
            sorted_pos += 1;
        }

        let mut perm = 0_u8;
        let mut idx = 0;
        while idx < K {
            perm |= inv[idx] << (6 - 2 * idx);
            idx += 1;
        }

        Self { sorted, perm }
    }

    #[inline]
    pub fn to_ordered_lhs(self) -> [EdgeId; K] {
        let mut out = [EdgeId(0); K];
        let mut idx = 0;
        while idx < K {
            let rank = (self.perm >> (6 - 2 * idx)) & 3;
            out[idx] = self.sorted[rank as usize];
            idx += 1;
        }
        out
    }

    pub fn to_match_key(self) -> MatchKey {
        MatchKey {
            sorted_consumed_edges: self.sorted.to_vec(),
            ordered_lhs_edges: self.to_ordered_lhs().to_vec(),
        }
    }
}

#[inline]
fn cmp_swap<const K: usize>(pairs: &mut [(EdgeId, u8); K], a: usize, b: usize) {
    if pairs[a].0 > pairs[b].0 {
        pairs.swap(a, b);
    }
}

/// Slot-ordered match handle passed from `Universe::execute_step` to `apply_match`.
///
/// `ordered_edge_slots` is ALWAYS in `ordered_lhs_edges` declaration order (never `key.sorted`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AdmittedMatch {
    Inline {
        len: u8,
        ordered_edge_slots: [u32; 4],
    },
    General {
        ordered_edge_slots: Vec<u32>,
    },
}

impl AdmittedMatch {
    #[inline]
    pub fn from_inline<const K: usize>(slots: [u32; K]) -> Self {
        let mut buf = [0_u32; 4];
        let mut i = 0;
        while i < K {
            buf[i] = slots[i];
            i += 1;
        }
        Self::Inline {
            len: K as u8,
            ordered_edge_slots: buf,
        }
    }

    #[inline]
    pub fn ordered_edge_slots(&self) -> &[u32] {
        match self {
            Self::Inline {
                len,
                ordered_edge_slots,
            } => &ordered_edge_slots[..*len as usize],
            Self::General { ordered_edge_slots } => ordered_edge_slots.as_slice(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum PlanStep {
    CheckBoth {
        lhs_idx: usize,
        u_var: u32,
        v_var: u32,
    },
    ExpandOut {
        lhs_idx: usize,
        u_var: u32,
        v_var: u32,
    },
    ExpandIn {
        lhs_idx: usize,
        u_var: u32,
        v_var: u32,
    },
}

#[derive(Debug, Clone)]
struct AnchorPlan {
    anchor_lhs_idx: usize,
    anchor_u: u32,
    anchor_v: u32,
    steps: Vec<PlanStep>,
}

/// Contiguous sorted candidate entry exposed to `Universe::execute_step`.
/// `ordered_edge_slots` strictly follows `ordered_lhs_edges` declaration order.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SortedEntry<const K: usize> {
    pub key: InlineKey<K>,
    pub ordered_edge_slots: [u32; K],
    pub mid: u32,
}

#[derive(Debug, Clone, Copy)]
struct DiscoveredInline<const K: usize> {
    key: InlineKey<K>,
    ordered_edge_slots: [u32; K],
}

const COMPACT_MIN_SLACK: usize = 4096;
const COMPACT_SOFT_CAP: usize = 131_072;
const COMPACT_HARD_CAP: usize = 262_144;
const MAX_PACKED_ALIVE_EDGES: u64 = 65_535;
const BUCKET_SORT_MIN_NEW: usize = 128;
const BUCKET_SORT_MAX_EDGES: usize = 4096;

#[derive(Debug, Clone)]
struct InlineStorage<const K: usize> {
    /// One byte per monotonically allocated match ID (`1` = live, `0` = dead tombstone).
    /// IDs are never reused until `rebuild_compact_arena` clears all `edge_to_matches` lists.
    slot_alive: Vec<u8>,
    sorted_live: Vec<SortedEntry<K>>,
    scratch_sorted: Vec<SortedEntry<K>>,
    newly_found: Vec<DiscoveredInline<K>>,
    newly_found_packed: Vec<u64>,
    slot_to_rank: Vec<u16>,
    rank_to_slot: Vec<u32>,
    rank_to_id: Vec<EdgeId>,
    bucket_counts: Vec<u32>,
    bucket_offsets: Vec<u32>,
    bucket_scratch: Vec<u64>,
    /// Inverted index keyed by `edge_slot`; stores monotonic `mid` values.
    edge_to_matches: Vec<Vec<u32>>,
    live_count: usize,
    has_dead: bool,
}

impl<const K: usize> InlineStorage<K> {
    fn new() -> Self {
        Self {
            slot_alive: Vec::new(),
            sorted_live: Vec::new(),
            scratch_sorted: Vec::new(),
            newly_found: Vec::new(),
            newly_found_packed: Vec::new(),
            slot_to_rank: Vec::new(),
            rank_to_slot: Vec::new(),
            rank_to_id: Vec::new(),
            bucket_counts: Vec::new(),
            bucket_offsets: Vec::new(),
            bucket_scratch: Vec::new(),
            edge_to_matches: Vec::new(),
            live_count: 0,
            has_dead: false,
        }
    }

    fn clear(&mut self) {
        self.slot_alive.clear();
        self.sorted_live.clear();
        self.scratch_sorted.clear();
        self.newly_found.clear();
        self.newly_found_packed.clear();
        self.slot_to_rank.clear();
        self.rank_to_slot.clear();
        self.rank_to_id.clear();
        self.bucket_counts.clear();
        self.bucket_offsets.clear();
        self.bucket_scratch.clear();
        for list in &mut self.edge_to_matches {
            list.clear();
        }
        self.live_count = 0;
        self.has_dead = false;
    }

    fn is_edge_slot_empty(&self, slot: u32) -> bool {
        self.edge_to_matches
            .get(slot as usize)
            .is_none_or(Vec::is_empty)
    }

    fn remove_edge_slot(&mut self, slot: u32) {
        let slot_idx = slot as usize;
        if slot_idx >= self.edge_to_matches.len() {
            return;
        }
        let mut killed = 0_usize;
        let slot_alive = &mut self.slot_alive;
        let list = &mut self.edge_to_matches[slot_idx];
        for &mid in list.iter() {
            let alive = &mut slot_alive[mid as usize];
            if *alive != 0 {
                *alive = 0;
                killed += 1;
            }
        }
        // Clear immediately so a freed EdgeSlot is guaranteed empty before reuse.
        list.clear();
        debug_assert!(self.edge_to_matches[slot_idx].is_empty());

        if killed > 0 {
            self.live_count -= killed;
            self.has_dead = true;
        }
    }

    fn rebuild_compact_arena(&mut self) {
        for list in &mut self.edge_to_matches {
            list.clear();
        }
        self.slot_alive.clear();
        self.slot_alive.resize(self.live_count, 1);
        for (new_mid, entry) in self.sorted_live.iter_mut().enumerate() {
            let mid_u32 = new_mid as u32;
            entry.mid = mid_u32;
            for &edge_slot in &entry.ordered_edge_slots {
                self.edge_to_matches[edge_slot as usize].push(mid_u32);
            }
        }
    }

    fn compact_dead_if_needed(&mut self) {
        if !self.has_dead {
            return;
        }
        let slot_alive = &self.slot_alive;
        self.sorted_live
            .retain(|entry| slot_alive[entry.mid as usize] != 0);
        self.has_dead = false;
        debug_assert_eq!(self.sorted_live.len(), self.live_count);

        if self.live_count == 0 {
            self.slot_alive.clear();
            for list in &mut self.edge_to_matches {
                list.clear();
            }
        } else if self.slot_alive.len()
            >= self
                .live_count
                .saturating_mul(2)
                .saturating_add(COMPACT_MIN_SLACK)
            || self.slot_alive.len() >= COMPACT_SOFT_CAP
        {
            self.rebuild_compact_arena();
        }
    }

    #[inline]
    fn alloc_and_index_slot(&mut self, ordered_edge_slots: [u32; K]) -> u32 {
        let idx = self.slot_alive.len();
        assert!(
            idx < MAX_INLINE_MID,
            "InlineStorage match arena exceeded 2^30 slots"
        );
        self.slot_alive.push(1);
        let mid = idx as u32;
        let mut lhs_idx = 0;
        while lhs_idx < K {
            self.edge_to_matches[ordered_edge_slots[lhs_idx] as usize].push(mid);
            lhs_idx += 1;
        }
        self.live_count += 1;
        mid
    }

    fn commit_newly_found(&mut self, slot_cap: usize) {
        if self.edge_to_matches.len() < slot_cap {
            self.edge_to_matches.resize_with(slot_cap, Vec::new);
        }
        self.compact_dead_if_needed();
        if self.newly_found.is_empty() {
            return;
        }

        self.newly_found.sort_unstable_by_key(|e| e.key);
        self.newly_found.dedup_by_key(|e| e.key);

        let mut existing = core::mem::take(&mut self.sorted_live);
        let mut newly = core::mem::take(&mut self.newly_found);
        if self.slot_alive.len().saturating_add(newly.len()) >= COMPACT_HARD_CAP {
            self.sorted_live = existing;
            self.rebuild_compact_arena();
            existing = core::mem::take(&mut self.sorted_live);
        }
        self.slot_alive.reserve(newly.len());
        self.scratch_sorted.clear();
        self.scratch_sorted
            .reserve(existing.len().saturating_add(newly.len()));

        let mut i = 0;
        let mut j = 0;
        while i < existing.len() && j < newly.len() {
            match existing[i].key.cmp(&newly[j].key) {
                Ordering::Less => {
                    self.scratch_sorted.push(existing[i]);
                    i += 1;
                }
                Ordering::Equal => {
                    // Skip duplicate already present in sorted_live (matches BTreeMap::insert).
                    self.scratch_sorted.push(existing[i]);
                    i += 1;
                    j += 1;
                }
                Ordering::Greater => {
                    let disc = newly[j];
                    let mid = self.alloc_and_index_slot(disc.ordered_edge_slots);
                    self.scratch_sorted.push(SortedEntry {
                        key: disc.key,
                        ordered_edge_slots: disc.ordered_edge_slots,
                        mid,
                    });
                    j += 1;
                }
            }
        }
        while i < existing.len() {
            self.scratch_sorted.push(existing[i]);
            i += 1;
        }
        while j < newly.len() {
            let disc = newly[j];
            let mid = self.alloc_and_index_slot(disc.ordered_edge_slots);
            self.scratch_sorted.push(SortedEntry {
                key: disc.key,
                ordered_edge_slots: disc.ordered_edge_slots,
                mid,
            });
            j += 1;
        }

        existing.clear();
        newly.clear();
        core::mem::swap(&mut self.sorted_live, &mut self.scratch_sorted);
        self.scratch_sorted = existing;
        self.newly_found = newly;
        debug_assert_eq!(self.sorted_live.len(), self.live_count);
    }

    fn build_dense_ranks(&mut self, state: &GraphState, slot_cap: usize) {
        if self.slot_to_rank.len() < slot_cap {
            self.slot_to_rank.resize(slot_cap, u16::MAX);
        }
        #[cfg(debug_assertions)]
        self.slot_to_rank[..slot_cap].fill(u16::MAX);
        self.rank_to_slot.clear();
        self.rank_to_id.clear();
        let alive_cap = usize::try_from(state.alive_edge_count()).unwrap_or(0);
        self.rank_to_slot.reserve(alive_cap);
        self.rank_to_id.reserve(alive_cap);
        for (rank, (edge_id, edge_slot)) in state.iter_alive_edge_entries().enumerate() {
            self.slot_to_rank[edge_slot as usize] = rank as u16;
            self.rank_to_slot.push(edge_slot);
            self.rank_to_id.push(edge_id);
        }
    }

    fn commit_newly_found_packed(&mut self, slot_cap: usize) {
        if self.edge_to_matches.len() < slot_cap {
            self.edge_to_matches.resize_with(slot_cap, Vec::new);
        }
        self.compact_dead_if_needed();
        if self.newly_found_packed.is_empty() {
            return;
        }

        let mut newly = core::mem::take(&mut self.newly_found_packed);
        let m = self.rank_to_id.len();
        if K >= 2 && newly.len() >= BUCKET_SORT_MIN_NEW && m <= BUCKET_SORT_MAX_EDGES {
            let shift = if K == 3 { 48 } else { 24 };
            self.bucket_counts.clear();
            self.bucket_counts.resize(m, 0);
            for &p in &newly {
                self.bucket_counts[(p >> shift) as usize] += 1;
            }
            self.bucket_offsets.clear();
            self.bucket_offsets.resize(m + 1, 0);
            for idx in 0..m {
                self.bucket_offsets[idx + 1] = self.bucket_offsets[idx] + self.bucket_counts[idx];
                self.bucket_counts[idx] = self.bucket_offsets[idx];
            }
            self.bucket_scratch.clear();
            self.bucket_scratch.resize(newly.len(), 0);
            for &p in &newly {
                let b = (p >> shift) as usize;
                let dst = self.bucket_counts[b] as usize;
                self.bucket_scratch[dst] = p;
                self.bucket_counts[b] = (dst + 1) as u32;
            }
            for idx in 0..m {
                let start = self.bucket_offsets[idx] as usize;
                let end = self.bucket_offsets[idx + 1] as usize;
                if end - start > 1 {
                    self.bucket_scratch[start..end].sort_unstable();
                }
            }
            core::mem::swap(&mut newly, &mut self.bucket_scratch);
        } else {
            newly.sort_unstable();
        }
        newly.dedup();

        let mut existing = core::mem::take(&mut self.sorted_live);
        if self.slot_alive.len().saturating_add(newly.len()) >= COMPACT_HARD_CAP {
            self.sorted_live = existing;
            self.rebuild_compact_arena();
            existing = core::mem::take(&mut self.sorted_live);
        }
        self.slot_alive.reserve(newly.len());
        self.scratch_sorted.clear();
        self.scratch_sorted
            .reserve(existing.len().saturating_add(newly.len()));

        let mut i = 0;
        let mut j = 0;
        if !newly.is_empty() {
            let mut cur_packed = newly[0];
            let mut cur_key = decode_packed_key::<K>(cur_packed, &self.rank_to_id);
            while i < existing.len() {
                match existing[i].key.cmp(&cur_key) {
                    Ordering::Less => {
                        self.scratch_sorted.push(existing[i]);
                        i += 1;
                    }
                    Ordering::Equal => {
                        self.scratch_sorted.push(existing[i]);
                        i += 1;
                        j += 1;
                        if j == newly.len() {
                            break;
                        }
                        cur_packed = newly[j];
                        cur_key = decode_packed_key::<K>(cur_packed, &self.rank_to_id);
                    }
                    Ordering::Greater => {
                        let ordered_edge_slots =
                            decode_packed_slots::<K>(cur_packed, &self.rank_to_slot);
                        let mid = self.alloc_and_index_slot(ordered_edge_slots);
                        self.scratch_sorted.push(SortedEntry {
                            key: cur_key,
                            ordered_edge_slots,
                            mid,
                        });
                        j += 1;
                        if j == newly.len() {
                            break;
                        }
                        cur_packed = newly[j];
                        cur_key = decode_packed_key::<K>(cur_packed, &self.rank_to_id);
                    }
                }
            }
            while i < existing.len() {
                self.scratch_sorted.push(existing[i]);
                i += 1;
            }
            while j < newly.len() {
                let p = newly[j];
                let key = decode_packed_key::<K>(p, &self.rank_to_id);
                let ordered_edge_slots = decode_packed_slots::<K>(p, &self.rank_to_slot);
                let mid = self.alloc_and_index_slot(ordered_edge_slots);
                self.scratch_sorted.push(SortedEntry {
                    key,
                    ordered_edge_slots,
                    mid,
                });
                j += 1;
            }
        } else {
            self.scratch_sorted.extend_from_slice(&existing);
        }

        existing.clear();
        newly.clear();
        core::mem::swap(&mut self.sorted_live, &mut self.scratch_sorted);
        self.scratch_sorted = existing;
        self.newly_found_packed = newly;
        debug_assert_eq!(self.sorted_live.len(), self.live_count);
    }

    fn materialize_all(&mut self, state: &GraphState, rule: &CompiledRule) -> Vec<CandidateMatch> {
        self.compact_dead_if_needed();
        let lhs_edges = rule.lhs_edges();
        let var_count = rule.lhs_var_count() as usize;
        let mut out = Vec::with_capacity(self.sorted_live.len());
        for entry in &self.sorted_live {
            let var_bindings =
                reconstruct_var_bindings(state, lhs_edges, var_count, &entry.ordered_edge_slots);
            out.push(CandidateMatch {
                key: entry.key.to_match_key(),
                var_bindings,
            });
        }
        out
    }
}

#[inline]
fn decode_packed_key<const K: usize>(packed: u64, rank_to_id: &[EdgeId]) -> InlineKey<K> {
    let mut sorted = [EdgeId(0); K];
    let perm = match K {
        1 => {
            sorted[0] = rank_to_id[(packed >> 8) as usize];
            0_u8
        }
        2 => {
            sorted[0] = rank_to_id[(packed >> 24) as usize];
            sorted[1] = rank_to_id[((packed >> 8) & 0xFFFF) as usize];
            (packed & 0xFF) as u8
        }
        3 => {
            sorted[0] = rank_to_id[(packed >> 48) as usize];
            sorted[1] = rank_to_id[((packed >> 32) & 0xFFFF) as usize];
            sorted[2] = rank_to_id[((packed >> 16) & 0xFFFF) as usize];
            (packed & 0xFF) as u8
        }
        _ => unreachable!("packed keys support strictly K in 1..=3"),
    };
    InlineKey { sorted, perm }
}

/// Decodes `ordered_edge_slots` strictly in `ordered_lhs_edges` declaration order (never `key.sorted`).
#[inline]
fn decode_packed_slots<const K: usize>(packed: u64, rank_to_slot: &[u32]) -> [u32; K] {
    let mut out = [0_u32; K];
    match K {
        1 => {
            out[0] = rank_to_slot[(packed >> 8) as usize];
        }
        2 => {
            let ranks = [(packed >> 24) as usize, ((packed >> 8) & 0xFFFF) as usize];
            let perm = (packed & 0xFF) as u8;
            out[0] = rank_to_slot[ranks[((perm >> 6) & 3) as usize]];
            out[1] = rank_to_slot[ranks[((perm >> 4) & 3) as usize]];
        }
        3 => {
            let ranks = [
                (packed >> 48) as usize,
                ((packed >> 32) & 0xFFFF) as usize,
                ((packed >> 16) & 0xFFFF) as usize,
            ];
            let perm = (packed & 0xFF) as u8;
            out[0] = rank_to_slot[ranks[((perm >> 6) & 3) as usize]];
            out[1] = rank_to_slot[ranks[((perm >> 4) & 3) as usize]];
            out[2] = rank_to_slot[ranks[((perm >> 2) & 3) as usize]];
        }
        _ => unreachable!("packed keys support strictly K in 1..=3"),
    }
    out
}

/// Arena slot for general fallback rules (`k >= 5`).
#[derive(Debug, Clone)]
struct GeneralMatchSlot {
    ordered_edge_slots: Vec<u32>,
    back_pos: Vec<u32>,
    alive: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct GeneralSortedEntry {
    pub key: MatchKey,
    pub ordered_edge_slots: Vec<u32>,
    pub mid: u32,
}

#[derive(Debug, Clone)]
struct DiscoveredGeneral {
    key: MatchKey,
    ordered_edge_slots: Vec<u32>,
}

#[derive(Debug, Clone)]
struct GeneralStorage {
    slots: Vec<GeneralMatchSlot>,
    free_mids: Vec<u32>,
    pending_free_mids: Vec<u32>,
    sorted_live: Vec<GeneralSortedEntry>,
    scratch_sorted: Vec<GeneralSortedEntry>,
    newly_found: Vec<DiscoveredGeneral>,
    edge_to_matches: Vec<Vec<(u32, u32)>>,
    remove_scratch: Vec<(u32, u32)>,
    live_count: usize,
    has_dead: bool,
}

impl GeneralStorage {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_mids: Vec::new(),
            pending_free_mids: Vec::new(),
            sorted_live: Vec::new(),
            scratch_sorted: Vec::new(),
            newly_found: Vec::new(),
            edge_to_matches: Vec::new(),
            remove_scratch: Vec::new(),
            live_count: 0,
            has_dead: false,
        }
    }

    fn clear(&mut self) {
        self.slots.clear();
        self.free_mids.clear();
        self.pending_free_mids.clear();
        self.sorted_live.clear();
        self.scratch_sorted.clear();
        self.newly_found.clear();
        for list in &mut self.edge_to_matches {
            list.clear();
        }
        self.remove_scratch.clear();
        self.live_count = 0;
        self.has_dead = false;
    }

    fn is_edge_slot_empty(&self, slot: u32) -> bool {
        self.edge_to_matches
            .get(slot as usize)
            .is_none_or(Vec::is_empty)
    }

    fn remove_edge_slot(&mut self, slot: u32) {
        let slot_idx = slot as usize;
        if slot_idx >= self.edge_to_matches.len() {
            return;
        }
        self.remove_scratch.clear();
        core::mem::swap(
            &mut self.remove_scratch,
            &mut self.edge_to_matches[slot_idx],
        );
        debug_assert!(self.edge_to_matches[slot_idx].is_empty());

        for idx in 0..self.remove_scratch.len() {
            let (mid_u32, hit_lhs_u32) = self.remove_scratch[idx];
            let mid = mid_u32 as usize;
            let hit_lhs_idx = hit_lhs_u32 as usize;
            if !self.slots[mid].alive {
                continue;
            }
            self.slots[mid].alive = false;
            self.live_count -= 1;
            self.has_dead = true;
            self.pending_free_mids.push(mid_u32);

            let slot_len = self.slots[mid].ordered_edge_slots.len();
            for lhs_idx in 0..slot_len {
                if lhs_idx == hit_lhs_idx {
                    continue;
                }
                let other_slot = self.slots[mid].ordered_edge_slots[lhs_idx] as usize;
                let pos = self.slots[mid].back_pos[lhs_idx] as usize;
                let list = &mut self.edge_to_matches[other_slot];
                debug_assert_eq!(list[pos].0, mid_u32);
                list.swap_remove(pos);
                if pos < list.len() {
                    let (moved_mid, moved_lhs) = list[pos];
                    self.slots[moved_mid as usize].back_pos[moved_lhs as usize] = pos as u32;
                }
            }
        }
        self.remove_scratch.clear();
    }

    fn compact_dead_if_needed(&mut self) {
        if !self.has_dead {
            return;
        }
        let slots = &self.slots;
        self.sorted_live
            .retain(|entry| slots[entry.mid as usize].alive);
        self.free_mids.append(&mut self.pending_free_mids);
        self.has_dead = false;
        debug_assert_eq!(self.sorted_live.len(), self.live_count);
    }

    fn insert_new_slot(&mut self, disc: DiscoveredGeneral) -> GeneralSortedEntry {
        let mid = if let Some(reused) = self.free_mids.pop() {
            reused
        } else {
            let idx = u32::try_from(self.slots.len()).expect("GeneralStorage match arena overflow");
            self.slots.push(GeneralMatchSlot {
                ordered_edge_slots: Vec::new(),
                back_pos: Vec::new(),
                alive: false,
            });
            idx
        };

        let mut back_pos = Vec::with_capacity(disc.ordered_edge_slots.len());
        for (lhs_idx, &edge_slot) in disc.ordered_edge_slots.iter().enumerate() {
            let list = &mut self.edge_to_matches[edge_slot as usize];
            let pos = u32::try_from(list.len()).expect("edge_to_matches u32 overflow");
            back_pos.push(pos);
            let lhs_u32 = u32::try_from(lhs_idx).expect("lhs_idx u32 overflow");
            list.push((mid, lhs_u32));
        }

        self.slots[mid as usize] = GeneralMatchSlot {
            ordered_edge_slots: disc.ordered_edge_slots.clone(),
            back_pos,
            alive: true,
        };
        self.live_count += 1;

        GeneralSortedEntry {
            key: disc.key,
            ordered_edge_slots: disc.ordered_edge_slots,
            mid,
        }
    }

    fn commit_newly_found(&mut self, slot_cap: usize) {
        if self.edge_to_matches.len() < slot_cap {
            self.edge_to_matches.resize_with(slot_cap, Vec::new);
        }
        self.compact_dead_if_needed();
        if self.newly_found.is_empty() {
            return;
        }

        self.newly_found.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        self.newly_found.dedup_by(|a, b| a.key == b.key);

        let mut existing = core::mem::take(&mut self.sorted_live)
            .into_iter()
            .peekable();
        let mut newly = core::mem::take(&mut self.newly_found)
            .into_iter()
            .peekable();
        self.scratch_sorted.clear();

        loop {
            match (existing.peek(), newly.peek()) {
                (Some(e), Some(n)) => match e.key.cmp(&n.key) {
                    Ordering::Less => {
                        self.scratch_sorted.push(existing.next().expect("peeked"));
                    }
                    Ordering::Equal => {
                        self.scratch_sorted.push(existing.next().expect("peeked"));
                        let _ = newly.next();
                    }
                    Ordering::Greater => {
                        let disc = newly.next().expect("peeked");
                        let entry = self.insert_new_slot(disc);
                        self.scratch_sorted.push(entry);
                    }
                },
                (Some(_), None) => {
                    self.scratch_sorted.extend(existing);
                    break;
                }
                (None, Some(_)) => {
                    for disc in newly {
                        let entry = self.insert_new_slot(disc);
                        self.scratch_sorted.push(entry);
                    }
                    break;
                }
                (None, None) => break,
            }
        }

        core::mem::swap(&mut self.sorted_live, &mut self.scratch_sorted);
        self.scratch_sorted.clear();
        debug_assert_eq!(self.sorted_live.len(), self.live_count);
    }

    fn materialize_all(&mut self, state: &GraphState, rule: &CompiledRule) -> Vec<CandidateMatch> {
        self.compact_dead_if_needed();
        let lhs_edges = rule.lhs_edges();
        let var_count = rule.lhs_var_count() as usize;
        let mut out = Vec::with_capacity(self.sorted_live.len());
        for entry in &self.sorted_live {
            let var_bindings =
                reconstruct_var_bindings(state, lhs_edges, var_count, &entry.ordered_edge_slots);
            out.push(CandidateMatch {
                key: entry.key.clone(),
                var_bindings,
            });
        }
        out
    }
}

#[derive(Debug, Clone)]
enum MatcherBackend {
    K1(InlineStorage<1>),
    K2(InlineStorage<2>),
    K3(InlineStorage<3>),
    K4(InlineStorage<4>),
    General(GeneralStorage),
}

pub(crate) enum LiveEntries<'a> {
    K1(&'a [SortedEntry<1>]),
    K2(&'a [SortedEntry<2>]),
    K3(&'a [SortedEntry<3>]),
    K4(&'a [SortedEntry<4>]),
    General(&'a [GeneralSortedEntry]),
}

/// Incremental local candidate matcher backed by inline canonical keys, an arena
/// with O(1) slot-indexed inverted `edge_to_matches`, and a flat sorted live vector.
#[derive(Debug, Clone)]
pub(crate) struct IncrementalMatcher {
    anchor_plans: Vec<AnchorPlan>,
    initialized: bool,
    forbidden_stamp: Vec<u32>,
    forbidden_epoch: u32,
    sorted_added_buf: Vec<(EdgeId, u32)>,
    backend: MatcherBackend,
}

impl IncrementalMatcher {
    pub fn new(rule: &CompiledRule) -> Self {
        let lhs = rule.lhs_edges();
        let anchor_plans = build_anchor_plans(lhs);
        let backend = match lhs.len() {
            1 => MatcherBackend::K1(InlineStorage::new()),
            2 => MatcherBackend::K2(InlineStorage::new()),
            3 => MatcherBackend::K3(InlineStorage::new()),
            4 => MatcherBackend::K4(InlineStorage::new()),
            _ => MatcherBackend::General(GeneralStorage::new()),
        };
        Self {
            anchor_plans,
            initialized: true,
            forbidden_stamp: Vec::new(),
            forbidden_epoch: 0,
            sorted_added_buf: Vec::new(),
            backend,
        }
    }

    pub fn mark_uninitialized(&mut self) {
        self.initialized = false;
    }

    pub fn clear(&mut self) {
        match &mut self.backend {
            MatcherBackend::K1(s) => s.clear(),
            MatcherBackend::K2(s) => s.clear(),
            MatcherBackend::K3(s) => s.clear(),
            MatcherBackend::K4(s) => s.clear(),
            MatcherBackend::General(s) => s.clear(),
        }
        self.initialized = true;
    }

    pub fn live_count(&self) -> usize {
        match &self.backend {
            MatcherBackend::K1(s) => s.live_count,
            MatcherBackend::K2(s) => s.live_count,
            MatcherBackend::K3(s) => s.live_count,
            MatcherBackend::K4(s) => s.live_count,
            MatcherBackend::General(s) => s.live_count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.live_count() == 0
    }

    pub fn is_edge_slot_empty(&self, slot: u32) -> bool {
        match &self.backend {
            MatcherBackend::K1(s) => s.is_edge_slot_empty(slot),
            MatcherBackend::K2(s) => s.is_edge_slot_empty(slot),
            MatcherBackend::K3(s) => s.is_edge_slot_empty(slot),
            MatcherBackend::K4(s) => s.is_edge_slot_empty(slot),
            MatcherBackend::General(s) => s.is_edge_slot_empty(slot),
        }
    }

    pub fn compact_dead_if_needed(&mut self) {
        match &mut self.backend {
            MatcherBackend::K1(s) => s.compact_dead_if_needed(),
            MatcherBackend::K2(s) => s.compact_dead_if_needed(),
            MatcherBackend::K3(s) => s.compact_dead_if_needed(),
            MatcherBackend::K4(s) => s.compact_dead_if_needed(),
            MatcherBackend::General(s) => s.compact_dead_if_needed(),
        }
    }

    pub fn live_entries(&self) -> LiveEntries<'_> {
        match &self.backend {
            MatcherBackend::K1(s) => LiveEntries::K1(s.sorted_live.as_slice()),
            MatcherBackend::K2(s) => LiveEntries::K2(s.sorted_live.as_slice()),
            MatcherBackend::K3(s) => LiveEntries::K3(s.sorted_live.as_slice()),
            MatcherBackend::K4(s) => LiveEntries::K4(s.sorted_live.as_slice()),
            MatcherBackend::General(s) => LiveEntries::General(s.sorted_live.as_slice()),
        }
    }

    pub fn materialize_all_candidates(
        &mut self,
        state: &GraphState,
        rule: &CompiledRule,
    ) -> Vec<CandidateMatch> {
        match &mut self.backend {
            MatcherBackend::K1(s) => s.materialize_all(state, rule),
            MatcherBackend::K2(s) => s.materialize_all(state, rule),
            MatcherBackend::K3(s) => s.materialize_all(state, rule),
            MatcherBackend::K4(s) => s.materialize_all(state, rule),
            MatcherBackend::General(s) => s.materialize_all(state, rule),
        }
    }

    /// Removes all candidate matches referencing `edge_slot`.
    /// Safe no-op when called before snapshot cold rebuild (`!self.initialized`).
    pub fn remove_edge_slot(&mut self, slot: u32) {
        if !self.initialized {
            return;
        }
        match &mut self.backend {
            MatcherBackend::K1(s) => s.remove_edge_slot(slot),
            MatcherBackend::K2(s) => s.remove_edge_slot(slot),
            MatcherBackend::K3(s) => s.remove_edge_slot(slot),
            MatcherBackend::K4(s) => s.remove_edge_slot(slot),
            MatcherBackend::General(s) => s.remove_edge_slot(slot),
        }
    }

    /// Incrementally discovers all matches containing at least one edge from
    /// `added_edges`. Commits atomically only on `Ok(())` so budget errors
    /// never leave partial candidates behind.
    pub fn add_edges_incremental(
        &mut self,
        state: &GraphState,
        rule: &CompiledRule,
        added_edges: &[(EdgeId, u32)],
        max_backtrack_steps: u64,
        max_candidates: u64,
    ) -> Result<(), MatchBudgetReason> {
        if added_edges.is_empty() {
            self.compact_dead_if_needed();
            return Ok(());
        }

        self.sorted_added_buf.clear();
        self.sorted_added_buf.extend_from_slice(added_edges);
        let needs_sort = self.sorted_added_buf.windows(2).any(|w| w[0].0 >= w[1].0);
        if needs_sort {
            self.sorted_added_buf.sort_unstable_by_key(|&(id, _)| id);
            self.sorted_added_buf.dedup_by_key(|entry| entry.0);
        }

        let slot_cap = state.edge_slot_capacity();
        if self.forbidden_stamp.len() < slot_cap {
            self.forbidden_stamp.resize(slot_cap, 0);
        }
        self.forbidden_epoch = self.forbidden_epoch.wrapping_add(1);
        if self.forbidden_epoch == 0 {
            self.forbidden_stamp.fill(0);
            self.forbidden_epoch = 1;
        }

        #[cfg(debug_assertions)]
        for &(edge_id, slot) in &self.sorted_added_buf {
            if let Some(rec) = state.edge_slot_record(slot)
                && rec.record.id == edge_id
            {
                debug_assert!(
                    self.is_edge_slot_empty(slot),
                    "newly indexed edge_slot {slot} (edge {edge_id}) must have empty edge_to_matches"
                );
            }
        }

        let var_count = rule.lhs_var_count() as usize;
        let injective = rule.injective();
        let existing_count = self.live_count() as u64;
        let forbidden_epoch = self.forbidden_epoch;
        let use_packed = state.alive_edge_count() <= MAX_PACKED_ALIVE_EDGES;

        let res = match &mut self.backend {
            MatcherBackend::K1(storage) => {
                if use_packed {
                    storage.build_dense_ranks(state, slot_cap);
                    let r = run_incremental_k1_packed(
                        state,
                        &self.anchor_plans,
                        &self.sorted_added_buf,
                        injective,
                        existing_count,
                        max_backtrack_steps,
                        max_candidates,
                        &storage.slot_to_rank,
                        &mut storage.newly_found_packed,
                    );
                    if r.is_ok() {
                        storage.commit_newly_found_packed(slot_cap);
                        self.sorted_added_buf.clear();
                        return Ok(());
                    }
                    storage.newly_found_packed.clear();
                    return r;
                }
                run_incremental_inline::<1>(
                    state,
                    &self.anchor_plans,
                    &self.sorted_added_buf,
                    var_count,
                    injective,
                    existing_count,
                    max_backtrack_steps,
                    max_candidates,
                    &mut self.forbidden_stamp,
                    forbidden_epoch,
                    &mut storage.newly_found,
                )
            }
            MatcherBackend::K2(storage) => {
                if use_packed {
                    storage.build_dense_ranks(state, slot_cap);
                    let r = run_incremental_k2_packed(
                        state,
                        &self.anchor_plans,
                        &self.sorted_added_buf,
                        injective,
                        existing_count,
                        max_backtrack_steps,
                        max_candidates,
                        &mut self.forbidden_stamp,
                        forbidden_epoch,
                        &storage.slot_to_rank,
                        &mut storage.newly_found_packed,
                    );
                    if r.is_ok() {
                        storage.commit_newly_found_packed(slot_cap);
                        self.sorted_added_buf.clear();
                        return Ok(());
                    }
                    storage.newly_found_packed.clear();
                    return r;
                }
                run_incremental_inline::<2>(
                    state,
                    &self.anchor_plans,
                    &self.sorted_added_buf,
                    var_count,
                    injective,
                    existing_count,
                    max_backtrack_steps,
                    max_candidates,
                    &mut self.forbidden_stamp,
                    forbidden_epoch,
                    &mut storage.newly_found,
                )
            }
            MatcherBackend::K3(storage) => {
                if use_packed {
                    storage.build_dense_ranks(state, slot_cap);
                    let r = run_incremental_k3_packed(
                        state,
                        &self.anchor_plans,
                        &self.sorted_added_buf,
                        var_count,
                        injective,
                        existing_count,
                        max_backtrack_steps,
                        max_candidates,
                        &mut self.forbidden_stamp,
                        forbidden_epoch,
                        &storage.slot_to_rank,
                        &mut storage.newly_found_packed,
                    );
                    if r.is_ok() {
                        storage.commit_newly_found_packed(slot_cap);
                        self.sorted_added_buf.clear();
                        return Ok(());
                    }
                    storage.newly_found_packed.clear();
                    return r;
                }
                run_incremental_inline::<3>(
                    state,
                    &self.anchor_plans,
                    &self.sorted_added_buf,
                    var_count,
                    injective,
                    existing_count,
                    max_backtrack_steps,
                    max_candidates,
                    &mut self.forbidden_stamp,
                    forbidden_epoch,
                    &mut storage.newly_found,
                )
            }
            MatcherBackend::K4(storage) => run_incremental_inline::<4>(
                state,
                &self.anchor_plans,
                &self.sorted_added_buf,
                var_count,
                injective,
                existing_count,
                max_backtrack_steps,
                max_candidates,
                &mut self.forbidden_stamp,
                forbidden_epoch,
                &mut storage.newly_found,
            ),
            MatcherBackend::General(storage) => run_incremental_general(
                state,
                &self.anchor_plans,
                &self.sorted_added_buf,
                rule.lhs_edges().len(),
                var_count,
                injective,
                existing_count,
                max_backtrack_steps,
                max_candidates,
                &mut self.forbidden_stamp,
                forbidden_epoch,
                &mut storage.newly_found,
            ),
        };

        if let Err(reason) = res {
            match &mut self.backend {
                MatcherBackend::K1(s) => s.newly_found.clear(),
                MatcherBackend::K2(s) => s.newly_found.clear(),
                MatcherBackend::K3(s) => s.newly_found.clear(),
                MatcherBackend::K4(s) => s.newly_found.clear(),
                MatcherBackend::General(s) => s.newly_found.clear(),
            }
            return Err(reason);
        }

        match &mut self.backend {
            MatcherBackend::K1(s) => s.commit_newly_found(slot_cap),
            MatcherBackend::K2(s) => s.commit_newly_found(slot_cap),
            MatcherBackend::K3(s) => s.commit_newly_found(slot_cap),
            MatcherBackend::K4(s) => s.commit_newly_found(slot_cap),
            MatcherBackend::General(s) => s.commit_newly_found(slot_cap),
        }

        self.sorted_added_buf.clear();
        Ok(())
    }
}

#[inline]
fn is_bound3(var_slots: [u32; 3], node_slot: u32) -> bool {
    var_slots[0] == node_slot || var_slots[1] == node_slot || var_slots[2] == node_slot
}

#[inline]
fn is_bound4(var_slots: [u32; 4], node_slot: u32) -> bool {
    var_slots[0] == node_slot
        || var_slots[1] == node_slot
        || var_slots[2] == node_slot
        || var_slots[3] == node_slot
}

#[allow(clippy::too_many_arguments)]
fn run_incremental_k1_packed(
    state: &GraphState,
    anchor_plans: &[AnchorPlan],
    sorted_added: &[(EdgeId, u32)],
    injective: bool,
    existing_count: u64,
    max_backtrack_steps: u64,
    max_candidates: u64,
    slot_to_rank: &[u16],
    newly_found_packed: &mut Vec<u64>,
) -> Result<(), MatchBudgetReason> {
    let mut backtrack_steps: u64 = 0;
    let max_new = max_candidates.saturating_sub(existing_count);

    for &(edge_id, edge_slot) in sorted_added {
        let Some(slot_rec) = state.edge_slot_record(edge_slot) else {
            continue;
        };
        if slot_rec.record.id != edge_id {
            continue;
        }
        let eu_slot = slot_rec.u_slot;
        let ev_slot = slot_rec.v_slot;
        let anchor_rank = u64::from(slot_to_rank[edge_slot as usize]);
        debug_assert_ne!(anchor_rank, u64::from(u16::MAX));

        for plan in anchor_plans {
            if backtrack_steps >= max_backtrack_steps {
                return Err(MatchBudgetReason::BacktrackStepsExceeded);
            }
            backtrack_steps += 1;

            if plan.anchor_u == plan.anchor_v {
                if eu_slot != ev_slot {
                    continue;
                }
            } else if injective && eu_slot == ev_slot {
                continue;
            }
            if (newly_found_packed.len() as u64) >= max_new {
                return Err(MatchBudgetReason::CandidateCapExceeded);
            }
            newly_found_packed.push(anchor_rank << 8);
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_incremental_k2_packed(
    state: &GraphState,
    anchor_plans: &[AnchorPlan],
    sorted_added: &[(EdgeId, u32)],
    injective: bool,
    existing_count: u64,
    max_backtrack_steps: u64,
    max_candidates: u64,
    forbidden_stamp: &mut [u32],
    forbidden_epoch: u32,
    slot_to_rank: &[u16],
    newly_found_packed: &mut Vec<u64>,
) -> Result<(), MatchBudgetReason> {
    let mut backtrack_steps: u64 = 0;
    let max_new = max_candidates.saturating_sub(existing_count);
    let mut var_slots = [ABSENT_NODE_SLOT; 3];

    for &(edge_id, edge_slot) in sorted_added {
        let Some(slot_rec) = state.edge_slot_record(edge_slot) else {
            continue;
        };
        if slot_rec.record.id != edge_id {
            continue;
        }
        let eu_slot = slot_rec.u_slot;
        let ev_slot = slot_rec.v_slot;
        let anchor_rank = u64::from(slot_to_rank[edge_slot as usize]);
        debug_assert_ne!(anchor_rank, u64::from(u16::MAX));

        for plan in anchor_plans {
            if backtrack_steps >= max_backtrack_steps {
                return Err(MatchBudgetReason::BacktrackStepsExceeded);
            }
            backtrack_steps += 1;

            if plan.anchor_u == plan.anchor_v {
                if eu_slot != ev_slot {
                    continue;
                }
            } else if injective && eu_slot == ev_slot {
                continue;
            }

            var_slots[plan.anchor_u as usize] = eu_slot;
            var_slots[plan.anchor_v as usize] = ev_slot;
            let a_i = plan.anchor_lhs_idx;

            match plan.steps[0] {
                PlanStep::CheckBoth {
                    lhs_idx,
                    u_var,
                    v_var,
                } => {
                    let bu = var_slots[u_var as usize];
                    let bv = var_slots[v_var as usize];
                    let out_adj = state.out_adj_by_slot(bu);
                    let in_adj = state.in_adj_by_slot(bv);
                    let (adj, exp_other) = if out_adj.len() <= in_adj.len() {
                        (out_adj, bv)
                    } else {
                        (in_adj, bu)
                    };
                    let perm_lo = 1_u64 << (6 - 2 * lhs_idx);
                    let perm_hi = 1_u64 << (6 - 2 * a_i);
                    for &e0 in adj {
                        if backtrack_steps >= max_backtrack_steps {
                            return Err(MatchBudgetReason::BacktrackStepsExceeded);
                        }
                        backtrack_steps += 1;
                        let s0 = e0.edge_slot;
                        if s0 == edge_slot
                            || e0.other_slot != exp_other
                            || forbidden_stamp[s0 as usize] == forbidden_epoch
                        {
                            continue;
                        }
                        if (newly_found_packed.len() as u64) >= max_new {
                            return Err(MatchBudgetReason::CandidateCapExceeded);
                        }
                        let r0 = u64::from(slot_to_rank[s0 as usize]);
                        let packed = if anchor_rank < r0 {
                            (anchor_rank << 24) | (r0 << 8) | perm_lo
                        } else {
                            (r0 << 24) | (anchor_rank << 8) | perm_hi
                        };
                        newly_found_packed.push(packed);
                    }
                }
                PlanStep::ExpandOut { lhs_idx, u_var, .. } => {
                    let bu = var_slots[u_var as usize];
                    let adj = state.out_adj_by_slot(bu);
                    let perm_lo = 1_u64 << (6 - 2 * lhs_idx);
                    let perm_hi = 1_u64 << (6 - 2 * a_i);
                    for &e0 in adj {
                        if backtrack_steps >= max_backtrack_steps {
                            return Err(MatchBudgetReason::BacktrackStepsExceeded);
                        }
                        backtrack_steps += 1;
                        let s0 = e0.edge_slot;
                        if s0 == edge_slot
                            || (injective && is_bound3(var_slots, e0.other_slot))
                            || forbidden_stamp[s0 as usize] == forbidden_epoch
                        {
                            continue;
                        }
                        if (newly_found_packed.len() as u64) >= max_new {
                            return Err(MatchBudgetReason::CandidateCapExceeded);
                        }
                        let r0 = u64::from(slot_to_rank[s0 as usize]);
                        let packed = if anchor_rank < r0 {
                            (anchor_rank << 24) | (r0 << 8) | perm_lo
                        } else {
                            (r0 << 24) | (anchor_rank << 8) | perm_hi
                        };
                        newly_found_packed.push(packed);
                    }
                }
                PlanStep::ExpandIn { lhs_idx, v_var, .. } => {
                    let bv = var_slots[v_var as usize];
                    let adj = state.in_adj_by_slot(bv);
                    let perm_lo = 1_u64 << (6 - 2 * lhs_idx);
                    let perm_hi = 1_u64 << (6 - 2 * a_i);
                    for &e0 in adj {
                        if backtrack_steps >= max_backtrack_steps {
                            return Err(MatchBudgetReason::BacktrackStepsExceeded);
                        }
                        backtrack_steps += 1;
                        let s0 = e0.edge_slot;
                        if s0 == edge_slot
                            || (injective && is_bound3(var_slots, e0.other_slot))
                            || forbidden_stamp[s0 as usize] == forbidden_epoch
                        {
                            continue;
                        }
                        if (newly_found_packed.len() as u64) >= max_new {
                            return Err(MatchBudgetReason::CandidateCapExceeded);
                        }
                        let r0 = u64::from(slot_to_rank[s0 as usize]);
                        let packed = if anchor_rank < r0 {
                            (anchor_rank << 24) | (r0 << 8) | perm_lo
                        } else {
                            (r0 << 24) | (anchor_rank << 8) | perm_hi
                        };
                        newly_found_packed.push(packed);
                    }
                }
            }

            var_slots[plan.anchor_u as usize] = ABSENT_NODE_SLOT;
            var_slots[plan.anchor_v as usize] = ABSENT_NODE_SLOT;
        }

        forbidden_stamp[edge_slot as usize] = forbidden_epoch;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_incremental_k3_packed(
    state: &GraphState,
    anchor_plans: &[AnchorPlan],
    sorted_added: &[(EdgeId, u32)],
    var_count: usize,
    injective: bool,
    existing_count: u64,
    max_backtrack_steps: u64,
    max_candidates: u64,
    forbidden_stamp: &mut [u32],
    forbidden_epoch: u32,
    slot_to_rank: &[u16],
    newly_found_packed: &mut Vec<u64>,
) -> Result<(), MatchBudgetReason> {
    assert!(
        var_count <= 4,
        "weakly connected K=3 LHS has at most 4 vars"
    );
    let mut backtrack_steps: u64 = 0;
    let max_new = max_candidates.saturating_sub(existing_count);
    let mut var_slots = [ABSENT_NODE_SLOT; 4];

    for &(edge_id, edge_slot) in sorted_added {
        let Some(slot_rec) = state.edge_slot_record(edge_slot) else {
            continue;
        };
        if slot_rec.record.id != edge_id {
            continue;
        }
        let eu_slot = slot_rec.u_slot;
        let ev_slot = slot_rec.v_slot;
        let anchor_rank = u64::from(slot_to_rank[edge_slot as usize]);
        debug_assert_ne!(anchor_rank, u64::from(u16::MAX));

        for plan in anchor_plans {
            if backtrack_steps >= max_backtrack_steps {
                return Err(MatchBudgetReason::BacktrackStepsExceeded);
            }
            backtrack_steps += 1;

            if plan.anchor_u == plan.anchor_v {
                if eu_slot != ev_slot {
                    continue;
                }
            } else if injective && eu_slot == ev_slot {
                continue;
            }

            var_slots[plan.anchor_u as usize] = eu_slot;
            var_slots[plan.anchor_v as usize] = ev_slot;
            let a_i = plan.anchor_lhs_idx;
            let step0 = plan.steps[0];
            let step1 = plan.steps[1];

            let (adj0, s0_i, exp_other0, bind_var0) = match step0 {
                PlanStep::CheckBoth {
                    lhs_idx,
                    u_var,
                    v_var,
                } => {
                    let bu = var_slots[u_var as usize];
                    let bv = var_slots[v_var as usize];
                    let out_adj = state.out_adj_by_slot(bu);
                    let in_adj = state.in_adj_by_slot(bv);
                    if out_adj.len() <= in_adj.len() {
                        (out_adj, lhs_idx, Some(bv), None)
                    } else {
                        (in_adj, lhs_idx, Some(bu), None)
                    }
                }
                PlanStep::ExpandOut {
                    lhs_idx,
                    u_var,
                    v_var,
                } => (
                    state.out_adj_by_slot(var_slots[u_var as usize]),
                    lhs_idx,
                    None,
                    Some(v_var as usize),
                ),
                PlanStep::ExpandIn {
                    lhs_idx,
                    u_var,
                    v_var,
                } => (
                    state.in_adj_by_slot(var_slots[v_var as usize]),
                    lhs_idx,
                    None,
                    Some(u_var as usize),
                ),
            };

            let s1_i = match step1 {
                PlanStep::CheckBoth { lhs_idx, .. }
                | PlanStep::ExpandOut { lhs_idx, .. }
                | PlanStep::ExpandIn { lhs_idx, .. } => lhs_idx,
            };

            for &e0 in adj0 {
                if backtrack_steps >= max_backtrack_steps {
                    return Err(MatchBudgetReason::BacktrackStepsExceeded);
                }
                backtrack_steps += 1;
                let slot1 = e0.edge_slot;
                if slot1 == edge_slot {
                    continue;
                }
                if let Some(exp0) = exp_other0 {
                    if e0.other_slot != exp0 {
                        continue;
                    }
                } else if injective && is_bound4(var_slots, e0.other_slot) {
                    continue;
                }
                if forbidden_stamp[slot1 as usize] == forbidden_epoch {
                    continue;
                }

                if let Some(bvar) = bind_var0 {
                    var_slots[bvar] = e0.other_slot;
                }

                let rank1 = u64::from(slot_to_rank[slot1 as usize]);
                debug_assert_ne!(rank1, u64::from(u16::MAX));
                let (lo_r, lo_i, hi_r, hi_i) = if anchor_rank < rank1 {
                    (anchor_rank, a_i, rank1, s0_i)
                } else {
                    (rank1, s0_i, anchor_rank, a_i)
                };
                let lo_sh = 6 - 2 * lo_i;
                let hi_sh = 6 - 2 * hi_i;
                let s1_sh = 6 - 2 * s1_i;
                let perm_a = (1_u64 << lo_sh) | (2_u64 << hi_sh);
                let perm_b = (1_u64 << s1_sh) | (2_u64 << hi_sh);
                let perm_c = (1_u64 << hi_sh) | (2_u64 << s1_sh);
                let lo_hi_mid = (lo_r << 32) | (hi_r << 16);
                let lo_top = lo_r << 48;
                let hi_bot = hi_r << 16;
                let lo_hi_top = lo_top | (hi_r << 32);

                match step1 {
                    PlanStep::CheckBoth { u_var, v_var, .. } => {
                        let bu = var_slots[u_var as usize];
                        let bv = var_slots[v_var as usize];
                        let out_adj = state.out_adj_by_slot(bu);
                        let in_adj = state.in_adj_by_slot(bv);
                        let (adj1, exp1) = if out_adj.len() <= in_adj.len() {
                            (out_adj, bv)
                        } else {
                            (in_adj, bu)
                        };
                        for &e1 in adj1 {
                            if backtrack_steps >= max_backtrack_steps {
                                return Err(MatchBudgetReason::BacktrackStepsExceeded);
                            }
                            backtrack_steps += 1;
                            let slot2 = e1.edge_slot;
                            if slot2 == edge_slot
                                || slot2 == slot1
                                || e1.other_slot != exp1
                                || forbidden_stamp[slot2 as usize] == forbidden_epoch
                            {
                                continue;
                            }
                            if (newly_found_packed.len() as u64) >= max_new {
                                return Err(MatchBudgetReason::CandidateCapExceeded);
                            }
                            let r2 = u64::from(slot_to_rank[slot2 as usize]);
                            let packed = if r2 < lo_r {
                                (r2 << 48) | lo_hi_mid | perm_a
                            } else if r2 < hi_r {
                                lo_top | (r2 << 32) | hi_bot | perm_b
                            } else {
                                lo_hi_top | (r2 << 16) | perm_c
                            };
                            newly_found_packed.push(packed);
                        }
                    }
                    PlanStep::ExpandOut { u_var, .. } => {
                        let adj1 = state.out_adj_by_slot(var_slots[u_var as usize]);
                        for &e1 in adj1 {
                            if backtrack_steps >= max_backtrack_steps {
                                return Err(MatchBudgetReason::BacktrackStepsExceeded);
                            }
                            backtrack_steps += 1;
                            let slot2 = e1.edge_slot;
                            if slot2 == edge_slot
                                || slot2 == slot1
                                || (injective && is_bound4(var_slots, e1.other_slot))
                                || forbidden_stamp[slot2 as usize] == forbidden_epoch
                            {
                                continue;
                            }
                            if (newly_found_packed.len() as u64) >= max_new {
                                return Err(MatchBudgetReason::CandidateCapExceeded);
                            }
                            let r2 = u64::from(slot_to_rank[slot2 as usize]);
                            let packed = if r2 < lo_r {
                                (r2 << 48) | lo_hi_mid | perm_a
                            } else if r2 < hi_r {
                                lo_top | (r2 << 32) | hi_bot | perm_b
                            } else {
                                lo_hi_top | (r2 << 16) | perm_c
                            };
                            newly_found_packed.push(packed);
                        }
                    }
                    PlanStep::ExpandIn { v_var, .. } => {
                        let adj1 = state.in_adj_by_slot(var_slots[v_var as usize]);
                        for &e1 in adj1 {
                            if backtrack_steps >= max_backtrack_steps {
                                return Err(MatchBudgetReason::BacktrackStepsExceeded);
                            }
                            backtrack_steps += 1;
                            let slot2 = e1.edge_slot;
                            if slot2 == edge_slot
                                || slot2 == slot1
                                || (injective && is_bound4(var_slots, e1.other_slot))
                                || forbidden_stamp[slot2 as usize] == forbidden_epoch
                            {
                                continue;
                            }
                            if (newly_found_packed.len() as u64) >= max_new {
                                return Err(MatchBudgetReason::CandidateCapExceeded);
                            }
                            let r2 = u64::from(slot_to_rank[slot2 as usize]);
                            let packed = if r2 < lo_r {
                                (r2 << 48) | lo_hi_mid | perm_a
                            } else if r2 < hi_r {
                                lo_top | (r2 << 32) | hi_bot | perm_b
                            } else {
                                lo_hi_top | (r2 << 16) | perm_c
                            };
                            newly_found_packed.push(packed);
                        }
                    }
                }

                if let Some(bvar) = bind_var0 {
                    var_slots[bvar] = ABSENT_NODE_SLOT;
                }
            }

            var_slots[plan.anchor_u as usize] = ABSENT_NODE_SLOT;
            var_slots[plan.anchor_v as usize] = ABSENT_NODE_SLOT;
        }

        forbidden_stamp[edge_slot as usize] = forbidden_epoch;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_incremental_inline<const K: usize>(
    state: &GraphState,
    anchor_plans: &[AnchorPlan],
    sorted_added: &[(EdgeId, u32)],
    var_count: usize,
    injective: bool,
    existing_count: u64,
    max_backtrack_steps: u64,
    max_candidates: u64,
    forbidden_stamp: &mut [u32],
    forbidden_epoch: u32,
    newly_found: &mut Vec<DiscoveredInline<K>>,
) -> Result<(), MatchBudgetReason> {
    let mut backtrack_steps: u64 = 0;
    let mut matched_edges = [EdgeId(0); K];
    let mut matched_slots = [0_u32; K];
    let mut used_slots = [0_u32; K];
    let mut var_slots_stack = [ABSENT_NODE_SLOT; 8];
    let mut var_slots_heap = Vec::new();
    let var_slots: &mut [u32] = if var_count <= var_slots_stack.len() {
        &mut var_slots_stack[..var_count]
    } else {
        var_slots_heap.resize(var_count, ABSENT_NODE_SLOT);
        var_slots_heap.as_mut_slice()
    };

    for &(edge_id, edge_slot) in sorted_added {
        let Some(slot_rec) = state.edge_slot_record(edge_slot) else {
            continue;
        };
        if slot_rec.record.id != edge_id {
            continue;
        }
        let eu_slot = slot_rec.u_slot;
        let ev_slot = slot_rec.v_slot;

        for plan in anchor_plans {
            charge_backtrack(&mut backtrack_steps, max_backtrack_steps)?;

            if plan.anchor_u == plan.anchor_v {
                if eu_slot != ev_slot {
                    continue;
                }
            } else if injective && eu_slot == ev_slot {
                continue;
            }

            var_slots[plan.anchor_u as usize] = eu_slot;
            var_slots[plan.anchor_v as usize] = ev_slot;
            matched_edges[plan.anchor_lhs_idx] = edge_id;
            matched_slots[plan.anchor_lhs_idx] = edge_slot;
            used_slots[0] = edge_slot;

            let mut ctx = InlineSearchCtx {
                state,
                injective,
                forbidden_stamp,
                forbidden_epoch,
                max_backtrack_steps,
                max_candidates,
                existing_count,
                backtrack_steps: &mut backtrack_steps,
                matched_edges: &mut matched_edges,
                matched_slots: &mut matched_slots,
                used_slots: &mut used_slots,
                var_slots,
                newly_found,
            };
            expand_plan_inline(&mut ctx, &plan.steps, 0, edge_slot)?;

            var_slots[plan.anchor_u as usize] = ABSENT_NODE_SLOT;
            var_slots[plan.anchor_v as usize] = ABSENT_NODE_SLOT;
        }

        // Prune subsequent anchors from rediscovering any match using `edge_id`.
        forbidden_stamp[edge_slot as usize] = forbidden_epoch;
    }

    Ok(())
}

struct InlineSearchCtx<'a, const K: usize> {
    state: &'a GraphState,
    injective: bool,
    forbidden_stamp: &'a [u32],
    forbidden_epoch: u32,
    max_backtrack_steps: u64,
    max_candidates: u64,
    existing_count: u64,
    backtrack_steps: &'a mut u64,
    matched_edges: &'a mut [EdgeId; K],
    matched_slots: &'a mut [u32; K],
    used_slots: &'a mut [u32; K],
    var_slots: &'a mut [u32],
    newly_found: &'a mut Vec<DiscoveredInline<K>>,
}

fn expand_plan_inline<const K: usize>(
    ctx: &mut InlineSearchCtx<'_, K>,
    steps: &[PlanStep],
    step_idx: usize,
    anchor_slot: u32,
) -> Result<(), MatchBudgetReason> {
    if step_idx == steps.len() {
        let total_candidates = ctx
            .existing_count
            .saturating_add(ctx.newly_found.len() as u64)
            .saturating_add(1);
        if total_candidates > ctx.max_candidates {
            return Err(MatchBudgetReason::CandidateCapExceeded);
        }
        ctx.newly_found.push(DiscoveredInline {
            key: InlineKey::from_ordered_lhs(ctx.matched_edges),
            ordered_edge_slots: *ctx.matched_slots,
        });
        return Ok(());
    }

    match steps[step_idx] {
        PlanStep::CheckBoth {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bu_slot = ctx.var_slots[u_var as usize];
            let bv_slot = ctx.var_slots[v_var as usize];
            debug_assert_ne!(bu_slot, ABSENT_NODE_SLOT);
            debug_assert_ne!(bv_slot, ABSENT_NODE_SLOT);
            let out_adj = ctx.state.out_adj_by_slot(bu_slot);
            let in_adj = ctx.state.in_adj_by_slot(bv_slot);
            let (candidates, expected_other) = if out_adj.len() <= in_adj.len() {
                (out_adj, bv_slot)
            } else {
                (in_adj, bu_slot)
            };

            for &entry in candidates {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                let cand_slot = entry.edge_slot;
                if cand_slot == anchor_slot
                    || ctx.forbidden_stamp[cand_slot as usize] == ctx.forbidden_epoch
                {
                    continue;
                }
                if is_slot_already_used(ctx.used_slots, step_idx, cand_slot) {
                    continue;
                }
                if entry.other_slot != expected_other {
                    continue;
                }
                ctx.matched_edges[lhs_idx] = entry.edge_id;
                ctx.matched_slots[lhs_idx] = cand_slot;
                ctx.used_slots[step_idx + 1] = cand_slot;
                expand_plan_inline(ctx, steps, step_idx + 1, anchor_slot)?;
            }
        }
        PlanStep::ExpandOut {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bu_slot = ctx.var_slots[u_var as usize];
            debug_assert_ne!(bu_slot, ABSENT_NODE_SLOT);
            let out_adj = ctx.state.out_adj_by_slot(bu_slot);

            for &entry in out_adj {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                let cand_slot = entry.edge_slot;
                if cand_slot == anchor_slot
                    || ctx.forbidden_stamp[cand_slot as usize] == ctx.forbidden_epoch
                {
                    continue;
                }
                if is_slot_already_used(ctx.used_slots, step_idx, cand_slot) {
                    continue;
                }
                let cand_v_slot = entry.other_slot;
                if ctx.injective && is_node_slot_bound(ctx.var_slots, cand_v_slot) {
                    continue;
                }
                ctx.var_slots[v_var as usize] = cand_v_slot;
                ctx.matched_edges[lhs_idx] = entry.edge_id;
                ctx.matched_slots[lhs_idx] = cand_slot;
                ctx.used_slots[step_idx + 1] = cand_slot;
                let res = expand_plan_inline(ctx, steps, step_idx + 1, anchor_slot);
                ctx.var_slots[v_var as usize] = ABSENT_NODE_SLOT;
                res?;
            }
        }
        PlanStep::ExpandIn {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bv_slot = ctx.var_slots[v_var as usize];
            debug_assert_ne!(bv_slot, ABSENT_NODE_SLOT);
            let in_adj = ctx.state.in_adj_by_slot(bv_slot);

            for &entry in in_adj {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                let cand_slot = entry.edge_slot;
                if cand_slot == anchor_slot
                    || ctx.forbidden_stamp[cand_slot as usize] == ctx.forbidden_epoch
                {
                    continue;
                }
                if is_slot_already_used(ctx.used_slots, step_idx, cand_slot) {
                    continue;
                }
                let cand_u_slot = entry.other_slot;
                if ctx.injective && is_node_slot_bound(ctx.var_slots, cand_u_slot) {
                    continue;
                }
                ctx.var_slots[u_var as usize] = cand_u_slot;
                ctx.matched_edges[lhs_idx] = entry.edge_id;
                ctx.matched_slots[lhs_idx] = cand_slot;
                ctx.used_slots[step_idx + 1] = cand_slot;
                let res = expand_plan_inline(ctx, steps, step_idx + 1, anchor_slot);
                ctx.var_slots[u_var as usize] = ABSENT_NODE_SLOT;
                res?;
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_incremental_general(
    state: &GraphState,
    anchor_plans: &[AnchorPlan],
    sorted_added: &[(EdgeId, u32)],
    k: usize,
    var_count: usize,
    injective: bool,
    existing_count: u64,
    max_backtrack_steps: u64,
    max_candidates: u64,
    forbidden_stamp: &mut [u32],
    forbidden_epoch: u32,
    newly_found: &mut Vec<DiscoveredGeneral>,
) -> Result<(), MatchBudgetReason> {
    let mut backtrack_steps: u64 = 0;
    let mut matched_edges = vec![EdgeId(0); k];
    let mut matched_slots = vec![0_u32; k];
    let mut used_slots = vec![0_u32; k];
    let mut var_slots = vec![ABSENT_NODE_SLOT; var_count];

    for &(edge_id, edge_slot) in sorted_added {
        let Some(slot_rec) = state.edge_slot_record(edge_slot) else {
            continue;
        };
        if slot_rec.record.id != edge_id {
            continue;
        }
        let eu_slot = slot_rec.u_slot;
        let ev_slot = slot_rec.v_slot;

        for plan in anchor_plans {
            charge_backtrack(&mut backtrack_steps, max_backtrack_steps)?;

            if plan.anchor_u == plan.anchor_v {
                if eu_slot != ev_slot {
                    continue;
                }
            } else if injective && eu_slot == ev_slot {
                continue;
            }

            var_slots[plan.anchor_u as usize] = eu_slot;
            var_slots[plan.anchor_v as usize] = ev_slot;
            matched_edges[plan.anchor_lhs_idx] = edge_id;
            matched_slots[plan.anchor_lhs_idx] = edge_slot;
            used_slots[0] = edge_slot;

            let mut ctx = GeneralSearchCtx {
                state,
                injective,
                forbidden_stamp,
                forbidden_epoch,
                max_backtrack_steps,
                max_candidates,
                existing_count,
                backtrack_steps: &mut backtrack_steps,
                matched_edges: &mut matched_edges,
                matched_slots: &mut matched_slots,
                used_slots: &mut used_slots,
                var_slots: &mut var_slots,
                newly_found,
            };
            expand_plan_general(&mut ctx, &plan.steps, 0, edge_slot)?;

            var_slots[plan.anchor_u as usize] = ABSENT_NODE_SLOT;
            var_slots[plan.anchor_v as usize] = ABSENT_NODE_SLOT;
        }

        forbidden_stamp[edge_slot as usize] = forbidden_epoch;
    }

    Ok(())
}

struct GeneralSearchCtx<'a> {
    state: &'a GraphState,
    injective: bool,
    forbidden_stamp: &'a [u32],
    forbidden_epoch: u32,
    max_backtrack_steps: u64,
    max_candidates: u64,
    existing_count: u64,
    backtrack_steps: &'a mut u64,
    matched_edges: &'a mut [EdgeId],
    matched_slots: &'a mut [u32],
    used_slots: &'a mut [u32],
    var_slots: &'a mut [u32],
    newly_found: &'a mut Vec<DiscoveredGeneral>,
}

fn expand_plan_general(
    ctx: &mut GeneralSearchCtx<'_>,
    steps: &[PlanStep],
    step_idx: usize,
    anchor_slot: u32,
) -> Result<(), MatchBudgetReason> {
    if step_idx == steps.len() {
        let total_candidates = ctx
            .existing_count
            .saturating_add(ctx.newly_found.len() as u64)
            .saturating_add(1);
        if total_candidates > ctx.max_candidates {
            return Err(MatchBudgetReason::CandidateCapExceeded);
        }
        ctx.newly_found.push(DiscoveredGeneral {
            key: MatchKey::from_ordered_lhs(ctx.matched_edges.to_vec()),
            ordered_edge_slots: ctx.matched_slots.to_vec(),
        });
        return Ok(());
    }

    match steps[step_idx] {
        PlanStep::CheckBoth {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bu_slot = ctx.var_slots[u_var as usize];
            let bv_slot = ctx.var_slots[v_var as usize];
            let out_adj = ctx.state.out_adj_by_slot(bu_slot);
            let in_adj = ctx.state.in_adj_by_slot(bv_slot);
            let (candidates, expected_other) = if out_adj.len() <= in_adj.len() {
                (out_adj, bv_slot)
            } else {
                (in_adj, bu_slot)
            };

            for &entry in candidates {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                let cand_slot = entry.edge_slot;
                if cand_slot == anchor_slot
                    || ctx.forbidden_stamp[cand_slot as usize] == ctx.forbidden_epoch
                {
                    continue;
                }
                if is_slot_already_used(ctx.used_slots, step_idx, cand_slot) {
                    continue;
                }
                if entry.other_slot != expected_other {
                    continue;
                }
                ctx.matched_edges[lhs_idx] = entry.edge_id;
                ctx.matched_slots[lhs_idx] = cand_slot;
                ctx.used_slots[step_idx + 1] = cand_slot;
                expand_plan_general(ctx, steps, step_idx + 1, anchor_slot)?;
            }
        }
        PlanStep::ExpandOut {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bu_slot = ctx.var_slots[u_var as usize];
            let out_adj = ctx.state.out_adj_by_slot(bu_slot);

            for &entry in out_adj {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                let cand_slot = entry.edge_slot;
                if cand_slot == anchor_slot
                    || ctx.forbidden_stamp[cand_slot as usize] == ctx.forbidden_epoch
                {
                    continue;
                }
                if is_slot_already_used(ctx.used_slots, step_idx, cand_slot) {
                    continue;
                }
                let cand_v_slot = entry.other_slot;
                if ctx.injective && is_node_slot_bound(ctx.var_slots, cand_v_slot) {
                    continue;
                }
                ctx.var_slots[v_var as usize] = cand_v_slot;
                ctx.matched_edges[lhs_idx] = entry.edge_id;
                ctx.matched_slots[lhs_idx] = cand_slot;
                ctx.used_slots[step_idx + 1] = cand_slot;
                let res = expand_plan_general(ctx, steps, step_idx + 1, anchor_slot);
                ctx.var_slots[v_var as usize] = ABSENT_NODE_SLOT;
                res?;
            }
        }
        PlanStep::ExpandIn {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bv_slot = ctx.var_slots[v_var as usize];
            let in_adj = ctx.state.in_adj_by_slot(bv_slot);

            for &entry in in_adj {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                let cand_slot = entry.edge_slot;
                if cand_slot == anchor_slot
                    || ctx.forbidden_stamp[cand_slot as usize] == ctx.forbidden_epoch
                {
                    continue;
                }
                if is_slot_already_used(ctx.used_slots, step_idx, cand_slot) {
                    continue;
                }
                let cand_u_slot = entry.other_slot;
                if ctx.injective && is_node_slot_bound(ctx.var_slots, cand_u_slot) {
                    continue;
                }
                ctx.var_slots[u_var as usize] = cand_u_slot;
                ctx.matched_edges[lhs_idx] = entry.edge_id;
                ctx.matched_slots[lhs_idx] = cand_slot;
                ctx.used_slots[step_idx + 1] = cand_slot;
                let res = expand_plan_general(ctx, steps, step_idx + 1, anchor_slot);
                ctx.var_slots[u_var as usize] = ABSENT_NODE_SLOT;
                res?;
            }
        }
    }

    Ok(())
}

#[inline]
fn is_slot_already_used(used_slots: &[u32], step_idx: usize, cand_slot: u32) -> bool {
    for &s in &used_slots[1..=step_idx] {
        if s == cand_slot {
            return true;
        }
    }
    false
}

#[inline]
fn is_node_slot_bound(var_slots: &[u32], node_slot: u32) -> bool {
    var_slots.contains(&node_slot)
}

#[inline]
fn charge_backtrack(steps: &mut u64, limit: u64) -> Result<(), MatchBudgetReason> {
    let next = steps.saturating_add(1);
    if next > limit {
        return Err(MatchBudgetReason::BacktrackStepsExceeded);
    }
    *steps = next;
    Ok(())
}

fn reconstruct_var_bindings(
    state: &GraphState,
    lhs_edges: &[[u32; 2]],
    var_count: usize,
    ordered_edge_slots: &[u32],
) -> Vec<NodeId> {
    let mut bindings = vec![NodeId(0); var_count];
    for (lhs_idx, &[u_var, v_var]) in lhs_edges.iter().enumerate() {
        let rec = state.edge_by_slot(ordered_edge_slots[lhs_idx]);
        bindings[u_var as usize] = rec.endpoints[0];
        bindings[v_var as usize] = rec.endpoints[1];
    }
    bindings
}

fn build_anchor_plans(lhs_edges: &[[u32; 2]]) -> Vec<AnchorPlan> {
    let k = lhs_edges.len();
    let mut plans = Vec::with_capacity(k);

    for (anchor_lhs_idx, &[anchor_u, anchor_v]) in lhs_edges.iter().enumerate() {
        let mut bound_vars = BTreeSet::new();
        bound_vars.insert(anchor_u);
        bound_vars.insert(anchor_v);

        let mut remaining: BTreeSet<usize> = (0..k).filter(|&i| i != anchor_lhs_idx).collect();
        let mut steps = Vec::with_capacity(k.saturating_sub(1));

        while !remaining.is_empty() {
            let mut chosen: Option<(usize, PlanStep)> = None;

            for &idx in &remaining {
                let [u, v] = lhs_edges[idx];
                if bound_vars.contains(&u) && bound_vars.contains(&v) {
                    chosen = Some((
                        idx,
                        PlanStep::CheckBoth {
                            lhs_idx: idx,
                            u_var: u,
                            v_var: v,
                        },
                    ));
                    break;
                }
            }

            if chosen.is_none() {
                for &idx in &remaining {
                    let [u, v] = lhs_edges[idx];
                    if bound_vars.contains(&u) {
                        chosen = Some((
                            idx,
                            PlanStep::ExpandOut {
                                lhs_idx: idx,
                                u_var: u,
                                v_var: v,
                            },
                        ));
                        break;
                    }
                    if bound_vars.contains(&v) {
                        chosen = Some((
                            idx,
                            PlanStep::ExpandIn {
                                lhs_idx: idx,
                                u_var: u,
                                v_var: v,
                            },
                        ));
                        break;
                    }
                }
            }

            let (idx, step) = chosen.expect("CompiledRule guarantees weakly connected LHS");
            remaining.remove(&idx);
            let [u, v] = lhs_edges[idx];
            bound_vars.insert(u);
            bound_vars.insert(v);
            steps.push(step);
        }

        plans.push(AnchorPlan {
            anchor_lhs_idx,
            anchor_u,
            anchor_v,
            steps,
        });
    }

    plans
}

/// Independent full-graph brute-force reference oracle for testing equivalence
/// with [`IncrementalMatcher`] (`FR-05`).
///
/// Shares no anchor planner, inverted index, or incremental state with
/// `IncrementalMatcher`; walks LHS edges in raw declaration order `0..k`.
#[must_use]
pub fn find_all_matches_bruteforce(view: UniverseView<'_>) -> Vec<CandidateMatch> {
    let rule = view.rule();
    let lhs = rule.lhs_edges();
    let alive_edges: Vec<_> = view.alive_edges().copied().collect();
    let mut results = Vec::new();
    let mut bindings: Vec<Option<NodeId>> = vec![None; rule.lhs_var_count() as usize];
    let mut chosen_edges: Vec<EdgeId> = vec![EdgeId(0); lhs.len()];

    brute_recurse(
        lhs,
        rule.injective(),
        &alive_edges,
        0,
        &mut bindings,
        &mut chosen_edges,
        &mut results,
    );

    results.sort_by(|a, b| a.key.cmp(&b.key));
    results
}

fn brute_recurse(
    lhs: &[[u32; 2]],
    injective: bool,
    alive_edges: &[crate::state::EdgeRecord],
    lhs_idx: usize,
    bindings: &mut [Option<NodeId>],
    chosen_edges: &mut [EdgeId],
    results: &mut Vec<CandidateMatch>,
) {
    if lhs_idx == lhs.len() {
        let var_bindings = bindings
            .iter()
            .map(|b| b.expect("all LHS variables bound"))
            .collect();
        results.push(CandidateMatch {
            key: MatchKey::from_ordered_lhs(chosen_edges.to_vec()),
            var_bindings,
        });
        return;
    }

    let [u_var, v_var] = lhs[lhs_idx];
    for edge in alive_edges {
        if chosen_edges.iter().take(lhs_idx).any(|&e| e == edge.id) {
            continue;
        }
        let [eu, ev] = edge.endpoints;

        if u_var == v_var && eu != ev {
            continue;
        }

        let u_was = bindings[u_var as usize];
        let v_was = bindings[v_var as usize];

        if let Some(bound_u) = u_was {
            if bound_u != eu {
                continue;
            }
        } else if injective && bindings.contains(&Some(eu)) {
            continue;
        }
        bindings[u_var as usize] = Some(eu);

        if let Some(bound_v) = bindings[v_var as usize] {
            if bound_v != ev {
                bindings[u_var as usize] = u_was;
                continue;
            }
        } else if injective && bindings.contains(&Some(ev)) {
            bindings[u_var as usize] = u_was;
            continue;
        }
        bindings[v_var as usize] = Some(ev);

        chosen_edges[lhs_idx] = edge.id;
        brute_recurse(
            lhs,
            injective,
            alive_edges,
            lhs_idx + 1,
            bindings,
            chosen_edges,
            results,
        );

        bindings[u_var as usize] = u_was;
        bindings[v_var as usize] = v_was;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check_all_permutations<const K: usize>(ids: [EdgeId; K]) {
        let mut perms: Vec<[EdgeId; K]> = Vec::new();
        let mut buf = ids;
        fn permute<const N: usize>(
            arr: &mut [EdgeId; N],
            start: usize,
            out: &mut Vec<[EdgeId; N]>,
        ) {
            if start == N {
                out.push(*arr);
                return;
            }
            for i in start..N {
                arr.swap(start, i);
                permute(arr, start + 1, out);
                arr.swap(start, i);
            }
        }
        permute(&mut buf, 0, &mut perms);

        let pairs: Vec<(InlineKey<K>, MatchKey)> = perms
            .into_iter()
            .map(|ordered| {
                let ik = InlineKey::from_ordered_lhs(&ordered);
                let mk = MatchKey::from_ordered_lhs(ordered.to_vec());
                assert_eq!(ik.to_ordered_lhs(), ordered);
                assert_eq!(ik.to_match_key(), mk);
                (ik, mk)
            })
            .collect();

        for (ia, ma) in &pairs {
            for (ib, mb) in &pairs {
                assert_eq!(
                    ia.cmp(ib),
                    ma.cmp(mb),
                    "order mismatch between {ma:?} and {mb:?}"
                );
            }
        }
    }

    #[test]
    fn inline_key_is_order_isomorphic_to_match_key_for_k1_to_k4() {
        check_all_permutations([EdgeId(u64::MAX)]);
        check_all_permutations([EdgeId(0), EdgeId(u64::MAX)]);
        check_all_permutations([EdgeId(5), EdgeId(u64::MAX - 1), EdgeId(u64::MAX)]);
        check_all_permutations([
            EdgeId(0),
            EdgeId(42),
            EdgeId(u64::MAX - 1),
            EdgeId(u64::MAX),
        ]);
    }

    #[test]
    fn packed_rank_keys_match_inline_key_order_and_declaration_slots() {
        // Ascending rank -> (EdgeId, edge_slot) with non-sequential slots.
        let rank_to_id = [EdgeId(10), EdgeId(50), EdgeId(u64::MAX)];
        let rank_to_slot = [7_u32, 3_u32, 11_u32];

        // K = 1
        let p1 = 2_u64 << 8;
        let k1 = decode_packed_key::<1>(p1, &rank_to_id);
        let s1 = decode_packed_slots::<1>(p1, &rank_to_slot);
        assert_eq!(k1, InlineKey::from_ordered_lhs(&[rank_to_id[2]]));
        assert_eq!(s1, [rank_to_slot[2]]);

        // K = 2: both permutations
        let mut pairs2: Vec<(u64, InlineKey<2>, MatchKey)> = Vec::new();
        for &(a_i, s0_i) in &[(0_usize, 1_usize), (1, 0)] {
            for &(r_a, r_b) in &[(0_u64, 2_u64), (2, 0), (1, 2), (2, 1)] {
                let perm = if r_a < r_b {
                    1_u64 << (6 - 2 * s0_i)
                } else {
                    1_u64 << (6 - 2 * a_i)
                };
                let (lo_r, hi_r) = if r_a < r_b { (r_a, r_b) } else { (r_b, r_a) };
                let packed = (lo_r << 24) | (hi_r << 8) | perm;
                let mut ordered_ids = [EdgeId(0); 2];
                let mut ordered_slots = [0_u32; 2];
                ordered_ids[a_i] = rank_to_id[r_a as usize];
                ordered_ids[s0_i] = rank_to_id[r_b as usize];
                ordered_slots[a_i] = rank_to_slot[r_a as usize];
                ordered_slots[s0_i] = rank_to_slot[r_b as usize];
                let decoded_key = decode_packed_key::<2>(packed, &rank_to_id);
                let decoded_slots = decode_packed_slots::<2>(packed, &rank_to_slot);
                assert_eq!(decoded_key, InlineKey::from_ordered_lhs(&ordered_ids));
                assert_eq!(decoded_slots, ordered_slots);
                pairs2.push((
                    packed,
                    decoded_key,
                    MatchKey::from_ordered_lhs(ordered_ids.to_vec()),
                ));
            }
        }
        for (pa, ia, ma) in &pairs2 {
            for (pb, ib, mb) in &pairs2 {
                assert_eq!(pa.cmp(pb), ma.cmp(mb));
                assert_eq!(ia.cmp(ib), ma.cmp(mb));
            }
        }

        // K = 3: all 6 LHS-index assignments x all 6 rank orderings.
        let perms3 = [
            [0_usize, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        let mut pairs3: Vec<(u64, InlineKey<3>, MatchKey)> = Vec::new();
        for &[a_i, s0_i, s1_i] in &perms3 {
            for &[ra, r1, r2] in &[
                [0_u64, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ] {
                let (lo_r, lo_i, hi_r, hi_i) = if ra < r1 {
                    (ra, a_i, r1, s0_i)
                } else {
                    (r1, s0_i, ra, a_i)
                };
                let lo_sh = 6 - 2 * lo_i;
                let hi_sh = 6 - 2 * hi_i;
                let s1_sh = 6 - 2 * s1_i;
                let perm_a = (1_u64 << lo_sh) | (2_u64 << hi_sh);
                let perm_b = (1_u64 << s1_sh) | (2_u64 << hi_sh);
                let perm_c = (1_u64 << hi_sh) | (2_u64 << s1_sh);
                let lo_hi_mid = (lo_r << 32) | (hi_r << 16);
                let lo_top = lo_r << 48;
                let hi_bot = hi_r << 16;
                let lo_hi_top = lo_top | (hi_r << 32);
                let packed = if r2 < lo_r {
                    (r2 << 48) | lo_hi_mid | perm_a
                } else if r2 < hi_r {
                    lo_top | (r2 << 32) | hi_bot | perm_b
                } else {
                    lo_hi_top | (r2 << 16) | perm_c
                };
                let mut ordered_ids = [EdgeId(0); 3];
                let mut ordered_slots = [0_u32; 3];
                ordered_ids[a_i] = rank_to_id[ra as usize];
                ordered_ids[s0_i] = rank_to_id[r1 as usize];
                ordered_ids[s1_i] = rank_to_id[r2 as usize];
                ordered_slots[a_i] = rank_to_slot[ra as usize];
                ordered_slots[s0_i] = rank_to_slot[r1 as usize];
                ordered_slots[s1_i] = rank_to_slot[r2 as usize];
                let decoded_key = decode_packed_key::<3>(packed, &rank_to_id);
                let decoded_slots = decode_packed_slots::<3>(packed, &rank_to_slot);
                assert_eq!(decoded_key, InlineKey::from_ordered_lhs(&ordered_ids));
                assert_eq!(decoded_slots, ordered_slots);
                pairs3.push((
                    packed,
                    decoded_key,
                    MatchKey::from_ordered_lhs(ordered_ids.to_vec()),
                ));
            }
        }
        for (pa, ia, ma) in &pairs3 {
            for (pb, ib, mb) in &pairs3 {
                assert_eq!(pa.cmp(pb), ma.cmp(mb));
                assert_eq!(ia.cmp(ib), ma.cmp(mb));
            }
        }
    }
}
