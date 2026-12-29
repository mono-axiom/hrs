use std::collections::BTreeMap;

use hrs_rules::{EdgeId, EventId, NodeId};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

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

/// Sorted ascending incident edge lists for a single node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NodeAdjacency {
    pub out_edges: Vec<EdgeId>,
    pub in_edges: Vec<EdgeId>,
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
    nodes: BTreeMap<NodeId, NodeAdjacency>,
    alive_edges: BTreeMap<EdgeId, EdgeRecord>,
    /// Tracks count of nodes with positive total degree `d > 0` for `O(1)`/`O(log D)` max degree.
    degree_histogram: BTreeMap<u64, u64>,
    active_node_count: u64,
    next_node_id: NodeId,
    next_edge_id: EdgeId,
    next_event_id: EventId,
}

impl GraphState {
    pub fn new(next_node_id: NodeId, next_edge_id: EdgeId, next_event_id: EventId) -> Self {
        Self {
            nodes: BTreeMap::new(),
            alive_edges: BTreeMap::new(),
            degree_histogram: BTreeMap::new(),
            active_node_count: 0,
            next_node_id,
            next_edge_id,
            next_event_id,
        }
    }

    pub fn node_count(&self) -> u64 {
        self.nodes.len() as u64
    }

    pub fn active_node_count(&self) -> u64 {
        self.active_node_count
    }

    pub fn alive_edge_count(&self) -> u64 {
        self.alive_edges.len() as u64
    }

    pub fn max_total_degree(&self) -> u64 {
        self.degree_histogram
            .last_key_value()
            .map_or(0, |(&deg, _)| deg)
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

    pub fn contains_node(&self, node_id: NodeId) -> bool {
        self.nodes.contains_key(&node_id)
    }

    pub fn edge(&self, edge_id: EdgeId) -> Option<&EdgeRecord> {
        self.alive_edges.get(&edge_id)
    }

    pub fn adjacency(&self, node_id: NodeId) -> Option<&NodeAdjacency> {
        self.nodes.get(&node_id)
    }

    pub fn iter_node_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.keys().copied()
    }

    pub fn iter_alive_edges(&self) -> impl Iterator<Item = &EdgeRecord> + '_ {
        self.alive_edges.values()
    }

    pub fn iter_alive_edge_ids(&self) -> impl Iterator<Item = EdgeId> + '_ {
        self.alive_edges.keys().copied()
    }

    pub fn out_edges(&self, node_id: NodeId) -> &[EdgeId] {
        self.nodes
            .get(&node_id)
            .map_or(&[], |adj| adj.out_edges.as_slice())
    }

    pub fn in_edges(&self, node_id: NodeId) -> &[EdgeId] {
        self.nodes
            .get(&node_id)
            .map_or(&[], |adj| adj.in_edges.as_slice())
    }

    /// Ensures a node exists in the universe (initially isolated with degree 0).
    pub fn ensure_node(&mut self, node_id: NodeId) {
        self.nodes.entry(node_id).or_default();
    }

    /// Allocates the next strictly monotonic `NodeId`, inserts it as an isolated
    /// node, and returns its identifier.
    pub fn allocate_node(&mut self) -> Result<NodeId, CoreError> {
        let id = self.next_node_id;
        let next = id
            .next_checked()
            .ok_or(CoreError::Overflow("next_node_id"))?;
        self.next_node_id = next;
        self.nodes.entry(id).or_default();
        Ok(id)
    }

    /// Allocates the next strictly monotonic `EdgeId` and inserts the edge record.
    pub fn allocate_edge(
        &mut self,
        endpoints: [NodeId; 2],
        birth_depth: u64,
        provenance: EdgeProvenance,
    ) -> Result<EdgeId, CoreError> {
        let id = self.next_edge_id;
        let next = id
            .next_checked()
            .ok_or(CoreError::Overflow("next_edge_id"))?;
        self.next_edge_id = next;
        self.insert_edge_record(EdgeRecord {
            id,
            endpoints,
            birth_depth,
            provenance,
        });
        Ok(id)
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

    /// Inserts an explicit edge record (used during seed initialization and snapshot load).
    pub fn insert_edge_record(&mut self, record: EdgeRecord) {
        let [u, v] = record.endpoints;
        self.ensure_node(u);
        self.ensure_node(v);

        if u == v {
            let (old_deg, new_deg) = {
                let adj = self.nodes.get_mut(&u).expect("node inserted");
                let old_deg = adj.total_degree();
                insert_sorted(&mut adj.out_edges, record.id);
                insert_sorted(&mut adj.in_edges, record.id);
                (old_deg, adj.total_degree())
            };
            self.update_degree_stats(old_deg, new_deg);
        } else {
            let (old_u, new_u) = {
                let adj = self.nodes.get_mut(&u).expect("source node inserted");
                let old = adj.total_degree();
                insert_sorted(&mut adj.out_edges, record.id);
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_u, new_u);

            let (old_v, new_v) = {
                let adj = self.nodes.get_mut(&v).expect("target node inserted");
                let old = adj.total_degree();
                insert_sorted(&mut adj.in_edges, record.id);
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_v, new_v);
        }

        self.alive_edges.insert(record.id, record);
    }

    /// Physically removes a dead edge from `alive_edges` and incident adjacency
    /// lists, while ALWAYS retaining its endpoint nodes even at degree 0 (`INV-06`).
    pub fn remove_edge(&mut self, edge_id: EdgeId) -> Option<EdgeRecord> {
        let record = self.alive_edges.remove(&edge_id)?;
        let [u, v] = record.endpoints;

        if u == v {
            let (old_deg, new_deg) = {
                let adj = self.nodes.get_mut(&u).expect("edge endpoint exists");
                let old_deg = adj.total_degree();
                remove_sorted(&mut adj.out_edges, edge_id);
                remove_sorted(&mut adj.in_edges, edge_id);
                (old_deg, adj.total_degree())
            };
            self.update_degree_stats(old_deg, new_deg);
        } else {
            let (old_u, new_u) = {
                let adj = self.nodes.get_mut(&u).expect("source endpoint exists");
                let old = adj.total_degree();
                remove_sorted(&mut adj.out_edges, edge_id);
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_u, new_u);

            let (old_v, new_v) = {
                let adj = self.nodes.get_mut(&v).expect("target endpoint exists");
                let old = adj.total_degree();
                remove_sorted(&mut adj.in_edges, edge_id);
                (old, adj.total_degree())
            };
            self.update_degree_stats(old_v, new_v);
        }

        Some(record)
    }

    fn update_degree_stats(&mut self, old_deg: u64, new_deg: u64) {
        if old_deg == new_deg {
            return;
        }
        if old_deg > 0 {
            if let Some(count) = self.degree_histogram.get_mut(&old_deg) {
                *count -= 1;
                if *count == 0 {
                    self.degree_histogram.remove(&old_deg);
                }
            }
        } else {
            self.active_node_count = self.active_node_count.saturating_add(1);
        }

        if new_deg > 0 {
            let entry = self.degree_histogram.entry(new_deg).or_insert(0);
            *entry = entry.saturating_add(1);
        } else {
            self.active_node_count = self.active_node_count.saturating_sub(1);
        }
    }
}

fn insert_sorted(vec: &mut Vec<EdgeId>, edge_id: EdgeId) {
    match vec.binary_search(&edge_id) {
        Ok(_) => {}
        Err(pos) => vec.insert(pos, edge_id),
    }
}

fn remove_sorted(vec: &mut Vec<EdgeId>, edge_id: EdgeId) {
    if let Ok(pos) = vec.binary_search(&edge_id) {
        vec.remove(pos);
    }
}
