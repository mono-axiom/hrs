use hrs_rules::{CompiledRule, EdgeId, EventId, NodeId, REQUIRED_BINARY_ARITY, SCHEMA_VERSION};

use crate::config::{EngineConfig, StepStatus};
use crate::hash::compute_state_hash;
use crate::history::{
    CausalDagStats, CausalEventRecord, CausalHistory, CausalParent, ResolvedProvenance,
};
use crate::snapshot::{SnapshotEdge, UniverseSnapshot};
use crate::state::{EdgeProvenance, EdgeRecord, GraphState};

/// Strictly read-only handle over causal event history (`INV-05`).
#[derive(Debug, Clone, Copy)]
pub struct CausalHistoryView<'a> {
    history: &'a CausalHistory,
}

impl<'a> CausalHistoryView<'a> {
    pub(crate) const fn new(history: &'a CausalHistory) -> Self {
        Self { history }
    }

    /// Returns the active retention mode.
    #[must_use]
    pub fn retention_mode(&self) -> crate::config::RetentionMode {
        self.history.mode()
    }

    /// Number of event records currently retained in memory.
    #[must_use]
    pub fn retained_len(&self) -> u64 {
        self.history.retained_len()
    }

    /// Oldest retained event boundary (if any).
    #[must_use]
    pub fn window_floor(&self) -> Option<EventId> {
        self.history.window_floor()
    }

    /// Whether the retained log is a complete history from event `0`.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.history.is_complete()
    }

    /// Looks up a retained event record by `EventId`.
    #[must_use]
    pub fn event(&self, event_id: EventId) -> Option<&'a CausalEventRecord> {
        self.history.get_event(event_id)
    }

    /// Returns all currently retained events in ascending `EventId` order.
    #[must_use]
    pub fn events(&self) -> Vec<CausalEventRecord> {
        self.history.events_vec()
    }

    /// Resolves an edge provenance tag without confusing truncated ancestors with `Seed`.
    #[must_use]
    pub fn resolve_provenance(&self, provenance: EdgeProvenance) -> ResolvedProvenance {
        self.history.resolve_provenance(provenance)
    }

    /// Resolves an upstream event reference, returning `TruncatedAncestor` when evicted.
    #[must_use]
    pub fn resolve_event_ref(&self, event_id: EventId) -> CausalParent {
        self.history.resolve_event_ref(event_id)
    }
}

/// Strictly read-only handle over a [`crate::Universe`] (`INV-05`).
///
/// Exposes zero mutating methods and zero access to advance the core PRNG.
#[derive(Debug, Clone, Copy)]
pub struct UniverseView<'a> {
    pub(crate) rule: &'a CompiledRule,
    pub(crate) config: &'a EngineConfig,
    pub(crate) prng_state: u64,
    pub(crate) step_count: u64,
    pub(crate) last_status: StepStatus,
    pub(crate) state: &'a GraphState,
    pub(crate) causal_stats: &'a CausalDagStats,
    pub(crate) history: &'a CausalHistory,
}

impl<'a> UniverseView<'a> {
    /// Returns the compiled rewrite rule.
    #[must_use]
    pub const fn rule(&self) -> &'a CompiledRule {
        self.rule
    }

    /// Returns the active engine configuration.
    #[must_use]
    pub const fn config(&self) -> &'a EngineConfig {
        self.config
    }

    /// Returns the current PRNG state value (read-only).
    #[must_use]
    pub const fn prng_state(&self) -> u64 {
        self.prng_state
    }

    /// Returns the number of committed non-empty steps executed so far.
    #[must_use]
    pub const fn step_count(&self) -> u64 {
        self.step_count
    }

    /// Returns the most recent neutral [`StepStatus`].
    #[must_use]
    pub const fn last_status(&self) -> StepStatus {
        self.last_status
    }

    /// Returns total node count including isolated degree-0 nodes (`INV-06`).
    #[must_use]
    pub fn total_node_count(&self) -> u64 {
        self.state.node_count()
    }

    /// Returns count of nodes with positive total degree (`in_deg + out_deg > 0`).
    #[must_use]
    pub fn active_node_count(&self) -> u64 {
        self.state.active_node_count()
    }

    /// Returns alive edge count.
    #[must_use]
    pub fn alive_edge_count(&self) -> u64 {
        self.state.alive_edge_count()
    }

    /// Returns maximum node total degree (`in_deg + out_deg`).
    #[must_use]
    pub fn max_total_degree(&self) -> u64 {
        self.state.max_total_degree()
    }

    /// Returns the next monotonic `NodeId` allocation cursor.
    #[must_use]
    pub fn next_node_id(&self) -> NodeId {
        self.state.next_node_id()
    }

    /// Returns the next monotonic `EdgeId` allocation cursor.
    #[must_use]
    pub fn next_edge_id(&self) -> EdgeId {
        self.state.next_edge_id()
    }

    /// Returns the next monotonic `EventId` allocation cursor.
    #[must_use]
    pub fn next_event_id(&self) -> EventId {
        self.state.next_event_id()
    }

    /// Returns `true` if `node_id` exists in the universe (including isolated nodes).
    #[must_use]
    pub fn contains_node(&self, node_id: NodeId) -> bool {
        self.state.contains_node(node_id)
    }

    /// Iterates over all node IDs in strictly ascending order.
    pub fn node_ids(&self) -> impl Iterator<Item = NodeId> + 'a {
        self.state.iter_node_ids()
    }

    /// Looks up a live edge by `EdgeId`.
    #[must_use]
    pub fn edge(&self, edge_id: EdgeId) -> Option<&'a EdgeRecord> {
        self.state.edge(edge_id)
    }

    /// Iterates over all live edge records in strictly ascending `EdgeId` order.
    pub fn alive_edges(&self) -> impl Iterator<Item = &'a EdgeRecord> + 'a {
        self.state.iter_alive_edges()
    }

    /// Returns sorted outgoing `EdgeId`s incident to `node_id`.
    #[must_use]
    pub fn out_edges(&self, node_id: NodeId) -> &'a [EdgeId] {
        self.state.out_edges(node_id)
    }

    /// Returns sorted incoming `EdgeId`s incident to `node_id`.
    #[must_use]
    pub fn in_edges(&self, node_id: NodeId) -> &'a [EdgeId] {
        self.state.in_edges(node_id)
    }

    /// Returns total degree (`in_deg + out_deg`) of `node_id`.
    #[must_use]
    pub fn total_degree(&self, node_id: NodeId) -> u64 {
        self.state
            .adjacency(node_id)
            .map_or(0, |adj| adj.total_degree())
    }

    /// Returns `O(1)` causal DAG summary statistics.
    #[must_use]
    pub const fn causal_stats(&self) -> &'a CausalDagStats {
        self.causal_stats
    }

    /// Returns a strictly read-only handle over retained causal history.
    #[must_use]
    pub const fn history(&self) -> CausalHistoryView<'a> {
        CausalHistoryView::new(self.history)
    }

    /// Resolves an alive edge's provenance accounting for retention truncation.
    #[must_use]
    pub fn resolve_edge_provenance(&self, edge_id: EdgeId) -> Option<ResolvedProvenance> {
        self.state
            .edge(edge_id)
            .map(|e| self.history.resolve_provenance(e.provenance))
    }

    /// Computes the canonical, retention-independent 64-bit state hash.
    #[must_use]
    pub fn state_hash(&self) -> u64 {
        compute_state_hash(self.state, self.step_count, self.causal_stats)
    }

    /// Builds a deterministic [`UniverseSnapshot`].
    #[must_use]
    pub fn snapshot(&self, include_history: bool) -> UniverseSnapshot {
        let nodes = self.state.iter_node_ids().collect();
        let alive_edges = self
            .state
            .iter_alive_edges()
            .map(|edge| SnapshotEdge {
                id: edge.id,
                nodes: vec![edge.endpoints[0], edge.endpoints[1]],
                birth_depth: edge.birth_depth,
                provenance: edge.provenance,
            })
            .collect();
        let history = if include_history {
            self.history.to_snapshot_history()
        } else {
            None
        };

        UniverseSnapshot {
            schema_version: SCHEMA_VERSION.to_owned(),
            arity: REQUIRED_BINARY_ARITY,
            rule: self.rule.spec().clone(),
            execution_mode: self.config.execution_mode,
            update_policy: self.config.update_policy,
            retention_mode: self.config.retention_mode,
            limits: self.config.limits,
            prng_state: self.prng_state,
            step_count: self.step_count,
            last_status: self.last_status,
            next_node_id: self.state.next_node_id(),
            next_edge_id: self.state.next_edge_id(),
            next_event_id: self.state.next_event_id(),
            causal_stats: *self.causal_stats,
            nodes,
            alive_edges,
            state_hash: self.state_hash(),
            history,
        }
    }
}
