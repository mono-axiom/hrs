use std::collections::BTreeMap;

use hrs_rules::{EdgeId, EventId, NodeId};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

const ABSENT_SLOT: u32 = u32::MAX;
const SMALL_DEGREE_CAP: usize = 4096;

/// Three-state edge provenance metadata (`causal-history-retention`, `INV-02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "event_id", rename_all = "snake_case")]
pub enum EdgeProvenance {
    Seed,
    Event(EventId),
    ExternalPerturbation,
}

/// Directed binary edge record stored in the alive multiset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EdgeRecord {
    pub id: EdgeId,
    pub endpoints: [NodeId; 2],
    pub birth_depth: u64,
    pub provenance: EdgeProvenance,
}

/// Cache-compact 16-byte adjacency entry parallel to sorted `EdgeId` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdjEntry {
    pub edge_id: EdgeId,
    pub edge_slot: u32,
    pub other_slot: u32,
}

/// Slot-indexed edge record carrying pre-resolved endpoint node slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EdgeSlotRecord {
    pub record: EdgeRecord,
    pub u_slot: u32,
    pub v_slot: u32,
}

/// Sorted ascending incident edge lists for a single node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NodeAdjacency {
    pub out_edges: Vec<EdgeId>,
    pub in_edges: Vec<EdgeId>,
    pub out_adj: Vec<AdjEntry>,
    pub in_adj: Vec<AdjEntry>,
}

impl NodeAdjacency {
    pub fn total_degree(&self) -> u64 {
        (self.out_edges.len() as u64).saturating_add(self.in_edges.len() as u64)
    }
}

/// Core mutable directed-multiset graph state with real dead-edge reclamation
/// and strict isolated-node retention (`INV-06`).
#[derive(Debug, Clone)]
pub(crate) struct GraphState {
    node_slots: Vec<NodeAdjacency>,
    nodes_ordered: BTreeMap<NodeId, u32>,
    /// Read-through dense lookup table for compact `NodeId` ranges (`ABSENT_SLOT` = miss).
    dense_node_slots: Vec<u32>,
    edge_slots: Vec<Option<EdgeSlotRecord>>,
    free_edge_slots: Vec<u32>,
    /// Keeps strictly ascending `EdgeId` iteration and arbitrary `u64` snapshot ID support.
    alive_edge_map: BTreeMap<EdgeId, u32>,
    /// Flat histogram for degrees `0..=SMALL_DEGREE_CAP` with `BTreeMap` overflow.
    degree_hist_small: Vec<u64>,
    degree_hist_large: BTreeMap<u64, u64>,
    max_degree: u64,
    active_node_count: u64,
    next_node_id: NodeId,
    next_edge_id: EdgeId,
    next_event_id: EventId,
}

impl GraphState {
    pub fn new(next_node_id: NodeId, next_edge_id: EdgeId, next_event_id: EventId) -> Self {
        Self {
            node_slots: Vec::new(),
            nodes_ordered: BTreeMap::new(),
            dense_node_slots: Vec::new(),
            edge_slots: Vec::new(),
            free_edge_slots: Vec::new(),
            alive_edge_map: BTreeMap::new(),
            degree_hist_small: Vec::new(),
            degree_hist_large: BTreeMap::new(),
            max_degree: 0,
            active_node_count: 0,
            next_node_id,
            next_edge_id,
            next_event_id,
        }
    }

    pub fn node_count(&self) -> u64 {
        self.nodes_ordered.len() as u64
    }

    pub fn active_node_count(&self) -> u64 {
        self.active_node_count
    }

    pub fn alive_edge_count(&self) -> u64 {
        self.alive_edge_map.len() as u64
    }

    pub fn max_total_degree(&self) -> u64 {
        self.max_degree
    }

    pub fn next_node_id(&self) -> NodeId {
        self.next_node_id
    }

    pub fn next_edge_id(&self) -> EdgeId {
        self.next_edge_id
    }

    pub fn next_event_id(&self) -> EventId {
        self.next_event_id
    }

    pub fn edge_slot_capacity(&self) -> usize {
        self.edge_slots.len()
    }

    pub fn node_slot(&self, node_id: NodeId) -> Option<u32> {
        if let Ok(idx) = usize::try_from(node_id.0)
            && let Some(&slot) = self.dense_node_slots.get(idx)
            && slot != ABSENT_SLOT
        {
            return Some(slot);
        }
        self.nodes_ordered.get(&node_id).copied()
    }

    pub fn contains_node(&self, node_id: NodeId) -> bool {
        self.node_slot(node_id).is_some()
    }

    pub fn edge_slot_record(&self, slot: u32) -> Option<&EdgeSlotRecord> {
        self.edge_slots.get(slot as usize).and_then(Option::as_ref)
    }

    pub fn edge_by_slot(&self, slot: u32) -> &EdgeRecord {
        &self.edge_slots[slot as usize]
            .as_ref()
            .expect("live edge slot must be occupied")
            .record
    }

    pub fn edge(&self, edge_id: EdgeId) -> Option<&EdgeRecord> {
        let &slot = self.alive_edge_map.get(&edge_id)?;
        self.edge_slots[slot as usize].as_ref().map(|r| &r.record)
    }

    pub fn adjacency(&self, node_id: NodeId) -> Option<&NodeAdjacency> {
        let slot = self.node_slot(node_id)?;
        self.node_slots.get(slot as usize)
    }

    pub fn iter_node_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes_ordered.keys().copied()
    }

    pub fn iter_alive_edges(&self) -> impl Iterator<Item = &EdgeRecord> + '_ {
        self.alive_edge_map.values().map(|&slot| {
            &self.edge_slots[slot as usize]
                .as_ref()
                .expect("alive_edge_map references occupied edge slot")
                .record
        })
    }

    pub fn iter_alive_edge_entries(&self) -> impl Iterator<Item = (EdgeId, u32)> + '_ {
        self.alive_edge_map.iter().map(|(&id, &slot)| (id, slot))
    }

    pub fn out_edges(&self, node_id: NodeId) -> &[EdgeId] {
        self.node_slot(node_id).map_or(&[], |slot| {
            self.node_slots[slot as usize].out_edges.as_slice()
        })
    }

    pub fn in_edges(&self, node_id: NodeId) -> &[EdgeId] {
        self.node_slot(node_id).map_or(&[], |slot| {
            self.node_slots[slot as usize].in_edges.as_slice()
        })
    }

    pub fn out_adj_by_slot(&self, node_slot: u32) -> &[AdjEntry] {
        self.node_slots[node_slot as usize].out_adj.as_slice()
    }

    pub fn in_adj_by_slot(&self, node_slot: u32) -> &[AdjEntry] {
        self.node_slots[node_slot as usize].in_adj.as_slice()
    }

    /// Ensures a node exists in the universe (initially isolated with degree 0).
    pub fn ensure_node(&mut self, node_id: NodeId) {
        let _ = self.ensure_node_slot(node_id);
    }

    fn ensure_node_slot(&mut self, node_id: NodeId) -> u32 {
        if let Some(slot) = self.node_slot(node_id) {
            return slot;
        }
        let slot = u32::try_from(self.node_slots.len()).expect("node slot u32 overflow");
        self.node_slots.push(NodeAdjacency::default());
        self.nodes_ordered.insert(node_id, slot);
        // Guard dense cache growth so crafted sparse snapshot IDs never over-allocate.
        let dense_limit = (self.node_slots.len() as u64)
            .saturating_mul(2)
            .saturating_add(64);
        if node_id.0 <= dense_limit
            && let Ok(idx) = usize::try_from(node_id.0)
            && idx < (1 << 24)
        {
            if idx >= self.dense_node_slots.len() {
                self.dense_node_slots.resize(idx + 1, ABSENT_SLOT);
            }
            self.dense_node_slots[idx] = slot;
        }
        slot
    }

    /// Allocates the next strictly monotonic `NodeId`, inserts it as an isolated
    /// node, and returns its identifier.
    pub fn allocate_node(&mut self) -> Result<NodeId, CoreError> {
        let id = self.next_node_id;
        let next = id
            .next_checked()
            .ok_or(CoreError::Overflow("next_node_id"))?;
        self.next_node_id = next;
        let _ = self.ensure_node_slot(id);
        Ok(id)
    }

    /// Allocates the next strictly monotonic `EdgeId`, inserts the edge record,
    /// and returns `(edge_id, edge_slot)`.
    pub fn allocate_edge_with_slot(
        &mut self,
        endpoints: [NodeId; 2],
        birth_depth: u64,
        provenance: EdgeProvenance,
    ) -> Result<(EdgeId, u32), CoreError> {
        let id = self.next_edge_id;
        let next = id
            .next_checked()
            .ok_or(CoreError::Overflow("next_edge_id"))?;
        self.next_edge_id = next;
        let slot = self.insert_edge_record(EdgeRecord {
            id,
            endpoints,
            birth_depth,
            provenance,
        });
        Ok((id, slot))
    }

    /// Allocates the next strictly monotonic `EventId`.
    pub fn allocate_event_id(&mut self) -> Result<EventId, CoreError> {
        let id = self.next_event_id;
        let next = id
            .next_checked()
            .ok_or(CoreError::Overflow("next_event_id"))?;
        self.next_event_id = next;
        Ok(id)
    }

    /// Inserts an explicit edge record (used during seed initialization, snapshot load,
    /// and edge allocation) and returns its assigned `edge_slot`.
    pub fn insert_edge_record(&mut self, record: EdgeRecord) -> u32 {
        debug_assert!(!self.alive_edge_map.contains_key(&record.id));
        let [u, v] = record.endpoints;
        let u_slot = self.ensure_node_slot(u);
        let v_slot = if u == v {
            u_slot
        } else {
            self.ensure_node_slot(v)
        };

        let edge_slot = if let Some(slot) = self.free_edge_slots.pop() {
            debug_assert!(self.edge_slots[slot as usize].is_none());
            self.edge_slots[slot as usize] = Some(EdgeSlotRecord {
                record,
                u_slot,
                v_slot,
            });
            slot
        } else {
            let slot = u32::try_from(self.edge_slots.len()).expect("edge slot u32 overflow");
            self.edge_slots.push(Some(EdgeSlotRecord {
                record,
                u_slot,
                v_slot,
            }));
            slot
        };

        if u == v {
            let adj = &mut self.node_slots[u_slot as usize];
            let old_deg = adj.total_degree();
            let entry = AdjEntry {
                edge_id: record.id,
                edge_slot,
                other_slot: u_slot,
            };
            insert_sorted_adj(&mut adj.out_edges, &mut adj.out_adj, entry);
            insert_sorted_adj(&mut adj.in_edges, &mut adj.in_adj, entry);
            let new_deg = adj.total_degree();
            self.update_degree_stats(old_deg, new_deg);
        } else {
            let (old_u, new_u) = {
                let adj = &mut self.node_slots[u_slot as usize];
                let old = adj.total_degree();
                insert_sorted_adj(
                    &mut adj.out_edges,
                    &mut adj.out_adj,
                    AdjEntry {
                        edge_id: record.id,
                        edge_slot,
                        other_slot: v_slot,
                    },
                );
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_u, new_u);

            let (old_v, new_v) = {
                let adj = &mut self.node_slots[v_slot as usize];
                let old = adj.total_degree();
                insert_sorted_adj(
                    &mut adj.in_edges,
                    &mut adj.in_adj,
                    AdjEntry {
                        edge_id: record.id,
                        edge_slot,
                        other_slot: u_slot,
                    },
                );
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_v, new_v);
        }

        self.alive_edge_map.insert(record.id, edge_slot);
        edge_slot
    }

    /// Physically removes a dead edge from `alive_edge_map`, `edge_slots`, and
    /// incident adjacency lists, returning `(record, freed_edge_slot)` while
    /// ALWAYS retaining its endpoint nodes even at degree 0 (`INV-06`).
    pub fn remove_edge(&mut self, edge_id: EdgeId) -> Option<(EdgeRecord, u32)> {
        let slot = self.alive_edge_map.remove(&edge_id)?;
        let slot_rec = self.edge_slots[slot as usize]
            .take()
            .expect("alive_edge_map points to occupied edge slot");
        if (slot as usize) + 1 == self.edge_slots.len() {
            self.edge_slots.pop();
        } else {
            self.free_edge_slots.push(slot);
        }

        let u_slot = slot_rec.u_slot;
        let v_slot = slot_rec.v_slot;

        if u_slot == v_slot {
            let adj = &mut self.node_slots[u_slot as usize];
            let old_deg = adj.total_degree();
            remove_sorted_adj(&mut adj.out_edges, &mut adj.out_adj, edge_id);
            remove_sorted_adj(&mut adj.in_edges, &mut adj.in_adj, edge_id);
            let new_deg = adj.total_degree();
            self.update_degree_stats(old_deg, new_deg);
        } else {
            let (old_u, new_u) = {
                let adj = &mut self.node_slots[u_slot as usize];
                let old = adj.total_degree();
                remove_sorted_adj(&mut adj.out_edges, &mut adj.out_adj, edge_id);
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_u, new_u);

            let (old_v, new_v) = {
                let adj = &mut self.node_slots[v_slot as usize];
                let old = adj.total_degree();
                remove_sorted_adj(&mut adj.in_edges, &mut adj.in_adj, edge_id);
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_v, new_v);
        }

        Some((slot_rec.record, slot))
    }

    fn update_degree_stats(&mut self, old_deg: u64, new_deg: u64) {
        if old_deg == new_deg {
            return;
        }
        let mut hit_zero_at_max = false;
        if old_deg > 0 {
            let hit_zero = if let Ok(idx) = usize::try_from(old_deg)
                && idx <= SMALL_DEGREE_CAP
            {
                debug_assert!(idx < self.degree_hist_small.len());
                self.degree_hist_small[idx] -= 1;
                self.degree_hist_small[idx] == 0
            } else if let Some(count) = self.degree_hist_large.get_mut(&old_deg) {
                *count -= 1;
                if *count == 0 {
                    self.degree_hist_large.remove(&old_deg);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            hit_zero_at_max = hit_zero && old_deg == self.max_degree;
        } else {
            self.active_node_count = self.active_node_count.saturating_add(1);
        }

        if new_deg > 0 {
            if let Ok(idx) = usize::try_from(new_deg)
                && idx <= SMALL_DEGREE_CAP
            {
                if idx >= self.degree_hist_small.len() {
                    self.degree_hist_small.resize(idx + 1, 0);
                }
                self.degree_hist_small[idx] = self.degree_hist_small[idx].saturating_add(1);
            } else {
                let entry = self.degree_hist_large.entry(new_deg).or_insert(0);
                *entry = entry.saturating_add(1);
            }
            if new_deg > self.max_degree {
                self.max_degree = new_deg;
                return;
            }
        } else {
            self.active_node_count = self.active_node_count.saturating_sub(1);
        }

        if hit_zero_at_max && new_deg < old_deg {
            self.recompute_max_degree_below(old_deg);
        }
    }

    fn recompute_max_degree_below(&mut self, old_deg: u64) {
        if let Some((&deg, _)) = self.degree_hist_large.last_key_value() {
            self.max_degree = deg;
            return;
        }
        let upper = usize::try_from(old_deg)
            .unwrap_or(self.degree_hist_small.len())
            .min(self.degree_hist_small.len());
        for deg in (1..upper).rev() {
            if self.degree_hist_small[deg] > 0 {
                self.max_degree = deg as u64;
                return;
            }
        }
        self.max_degree = 0;
    }
}

fn insert_sorted_adj(edges: &mut Vec<EdgeId>, adj: &mut Vec<AdjEntry>, entry: AdjEntry) {
    if edges.last().is_none_or(|&last| entry.edge_id > last) {
        edges.push(entry.edge_id);
        adj.push(entry);
        return;
    }
    match edges.binary_search(&entry.edge_id) {
        Ok(_) => {}
        Err(pos) => {
            edges.insert(pos, entry.edge_id);
            adj.insert(pos, entry);
        }
    }
}

fn remove_sorted_adj(edges: &mut Vec<EdgeId>, adj: &mut Vec<AdjEntry>, edge_id: EdgeId) {
    let found = if edges.len() <= 16 {
        edges.iter().position(|&id| id == edge_id)
    } else {
        edges.binary_search(&edge_id).ok()
    };
    if let Some(pos) = found {
        edges.remove(pos);
        adj.remove(pos);
    }
}
