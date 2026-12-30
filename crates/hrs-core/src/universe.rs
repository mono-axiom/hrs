use std::collections::BTreeSet;

use hrs_rules::schema::validate_schema_version;
use hrs_rules::{
    CompiledRule, CompiledSeedGraph, EdgeId, EventId, NodeId, REQUIRED_BINARY_ARITY, RhsEndpoint,
    format_hex_u64,
};

use crate::config::{
    EngineConfig, ExecutionMode, MatchBudgetReason, RetentionMode, RunSummary, StepOutcome,
    StepStatus, UpdatePolicy,
};
use crate::error::CoreError;
use crate::hash::compute_state_hash;
use crate::history::{CausalDagStats, CausalEventRecord, CausalHistory};
use crate::matcher::{
    AdmittedMatch, CandidateMatch, GeneralSortedEntry, IncrementalMatcher, LiveEntries, SortedEntry,
};
use crate::prng::SplitMix64;
use crate::snapshot::UniverseSnapshot;
use crate::state::{EdgeProvenance, EdgeRecord, GraphState};
use crate::view::UniverseView;

/// Mutable headless rewriting engine (`hrs-core`).
///
/// Use [`Universe::view`] to obtain a strictly read-only [`UniverseView`] for
/// observers, metrics, snapshots, and assertions (`INV-05`).
#[derive(Debug, Clone)]
pub struct Universe {
    rule: CompiledRule,
    config: EngineConfig,
    prng: SplitMix64,
    step_count: u64,
    last_status: StepStatus,
    state: GraphState,
    causal_stats: CausalDagStats,
    history: CausalHistory,
    matcher: IncrementalMatcher,
    pending_added_edges: Vec<(EdgeId, u32)>,
    admitted_buf: Vec<AdmittedMatch>,
    claimed_stamp: Vec<u32>,
    claim_epoch: u32,
    shuffle_indices: Vec<u32>,
    needs_full_index_build: bool,
    cold_snapshot_rebuild: bool,
}

impl Universe {
    /// Constructs a new universe from a validated binary rule, validated seed
    /// graph, and engine configuration.
    pub fn new(
        rule: CompiledRule,
        seed: &CompiledSeedGraph,
        config: EngineConfig,
    ) -> Result<Self, CoreError> {
        config.validate()?;

        let mut state =
            GraphState::new(seed.next_node_id(), EdgeId(seed.next_edge_id()), EventId(0));
        for &node_id in seed.nodes() {
            state.ensure_node(node_id);
        }

        let mut pending_added_edges = Vec::with_capacity(seed.edges().len());
        for (idx, &endpoints) in seed.edges().iter().enumerate() {
            let edge_id = EdgeId(idx as u64);
            let slot = state.insert_edge_record(EdgeRecord {
                id: edge_id,
                endpoints,
                birth_depth: 0,
                provenance: EdgeProvenance::Seed,
            });
            pending_added_edges.push((edge_id, slot));
        }

        let prng_seed = match config.update_policy {
            UpdatePolicy::OldestFirst => 0,
            UpdatePolicy::SeededRandom { seed } => seed,
        };
        let matcher = IncrementalMatcher::new(&rule);
        let history = CausalHistory::new(config.retention_mode);

        Ok(Self {
            rule,
            config,
            prng: SplitMix64::new(prng_seed),
            step_count: 0,
            last_status: StepStatus::Active,
            state,
            causal_stats: CausalDagStats::default(),
            history,
            matcher,
            pending_added_edges,
            admitted_buf: Vec::new(),
            claimed_stamp: Vec::new(),
            claim_epoch: 0,
            shuffle_indices: Vec::new(),
            needs_full_index_build: false,
            cold_snapshot_rebuild: false,
        })
    }

    /// Restores a universe from a [`UniverseSnapshot`] preserving its recorded retention mode.
    pub fn from_snapshot(snapshot: UniverseSnapshot) -> Result<Self, CoreError> {
        let retention = snapshot.retention_mode;
        Self::from_snapshot_with_retention(snapshot, retention)
    }

    /// Restores a universe from a [`UniverseSnapshot`] using an explicit target retention mode.
    ///
    /// Performs strict schema, invariant, and `state_hash` verification. Uses lazy
    /// matcher index rebuilding so halted or budget-exceeded snapshots can still
    /// be loaded for read-only inspection. For resumed snapshots with
    /// `step_count > 0`, the single cold rebuild uses
    /// `max(max_backtrack_steps, alive_edges.saturating_mul(64))` and never
    /// widens subsequent incremental steps or `step_count == 0` initial runs.
    pub fn from_snapshot_with_retention(
        snapshot: UniverseSnapshot,
        retention_mode: RetentionMode,
    ) -> Result<Self, CoreError> {
        validate_schema_version(&snapshot.schema_version)?;
        if snapshot.arity != REQUIRED_BINARY_ARITY {
            return Err(CoreError::InvalidSnapshot(format!(
                "unsupported snapshot arity {} (expected {REQUIRED_BINARY_ARITY})",
                snapshot.arity
            )));
        }
        snapshot.limits.validate()?;

        let rule = CompiledRule::try_from(snapshot.rule)?;

        let mut state = GraphState::new(
            snapshot.next_node_id,
            snapshot.next_edge_id,
            snapshot.next_event_id,
        );

        let mut seen_nodes = BTreeSet::new();
        for &node_id in &snapshot.nodes {
            if node_id >= snapshot.next_node_id {
                return Err(CoreError::InvalidSnapshot(format!(
                    "node {node_id} >= next_node_id {}",
                    snapshot.next_node_id
                )));
            }
            if !seen_nodes.insert(node_id) {
                return Err(CoreError::InvalidSnapshot(format!(
                    "duplicate node {node_id}"
                )));
            }
            state.ensure_node(node_id);
        }

        let mut seen_edges = BTreeSet::new();
        for edge in &snapshot.alive_edges {
            if edge.id >= snapshot.next_edge_id {
                return Err(CoreError::InvalidSnapshot(format!(
                    "edge {} >= next_edge_id {}",
                    edge.id, snapshot.next_edge_id
                )));
            }
            if !seen_edges.insert(edge.id) {
                return Err(CoreError::InvalidSnapshot(format!(
                    "duplicate edge {}",
                    edge.id
                )));
            }
            if edge.nodes.len() != REQUIRED_BINARY_ARITY as usize {
                return Err(CoreError::InvalidSnapshot(format!(
                    "edge {} has {} endpoints (expected {REQUIRED_BINARY_ARITY})",
                    edge.id,
                    edge.nodes.len()
                )));
            }
            let u = edge.nodes[0];
            let v = edge.nodes[1];
            if !seen_nodes.contains(&u) || !seen_nodes.contains(&v) {
                return Err(CoreError::InvalidSnapshot(format!(
                    "edge {} references endpoint missing from snapshot nodes",
                    edge.id
                )));
            }
            if let EdgeProvenance::Event(event_id) = edge.provenance
                && event_id >= snapshot.next_event_id
            {
                return Err(CoreError::InvalidSnapshot(format!(
                    "edge {} references provenance event {event_id} >= next_event_id {}",
                    edge.id, snapshot.next_event_id
                )));
            }
            let _ = state.insert_edge_record(EdgeRecord {
                id: edge.id,
                endpoints: [u, v],
                birth_depth: edge.birth_depth,
                provenance: edge.provenance,
            });
        }

        if let Some(ref hist) = snapshot.history {
            let mut prev_id: Option<EventId> = None;
            for rec in &hist.events {
                if rec.id >= snapshot.next_event_id {
                    return Err(CoreError::InvalidSnapshot(format!(
                        "history event {} >= next_event_id {}",
                        rec.id, snapshot.next_event_id
                    )));
                }
                if let Some(prev) = prev_id
                    && rec.id <= prev
                {
                    return Err(CoreError::InvalidSnapshot(
                        "history events must be strictly ascending by EventId".to_owned(),
                    ));
                }
                prev_id = Some(rec.id);
            }
            if let Some(floor) = hist.window_floor {
                if floor > snapshot.next_event_id {
                    return Err(CoreError::InvalidSnapshot(format!(
                        "history window_floor {floor} > next_event_id {}",
                        snapshot.next_event_id
                    )));
                }
                if let Some(first) = hist.events.first()
                    && floor > first.id
                {
                    return Err(CoreError::InvalidSnapshot(format!(
                        "history window_floor {floor} > first retained event {}",
                        first.id
                    )));
                }
            }
        }

        let computed_hash = compute_state_hash(&state, snapshot.step_count, &snapshot.causal_stats);
        if computed_hash != snapshot.state_hash {
            return Err(CoreError::SnapshotHashMismatch {
                expected: format_hex_u64(snapshot.state_hash),
                actual: format_hex_u64(computed_hash),
            });
        }

        let config = EngineConfig {
            execution_mode: snapshot.execution_mode,
            update_policy: snapshot.update_policy,
            retention_mode,
            limits: snapshot.limits,
        };
        let history = CausalHistory::from_snapshot_history(
            snapshot.history.as_ref(),
            retention_mode,
            snapshot.next_event_id,
        );
        let mut matcher = IncrementalMatcher::new(&rule);
        // Mark uninitialized until the lazy cold rebuild runs so `remove_edge_slot` is a safe no-op.
        matcher.mark_uninitialized();

        Ok(Self {
            rule,
            config,
            prng: SplitMix64::new(snapshot.prng_state),
            step_count: snapshot.step_count,
            last_status: snapshot.last_status,
            state,
            causal_stats: snapshot.causal_stats,
            history,
            matcher,
            pending_added_edges: Vec::new(),
            admitted_buf: Vec::new(),
            claimed_stamp: Vec::new(),
            claim_epoch: 0,
            shuffle_indices: Vec::new(),
            needs_full_index_build: true,
            cold_snapshot_rebuild: snapshot.step_count > 0,
        })
    }

    /// Returns a strictly read-only [`UniverseView`] (`INV-05`).
    #[must_use]
    pub fn view(&self) -> UniverseView<'_> {
        UniverseView {
            rule: &self.rule,
            config: &self.config,
            prng_state: self.prng.state(),
            step_count: self.step_count,
            last_status: self.last_status,
            state: &self.state,
            causal_stats: &self.causal_stats,
            history: &self.history,
        }
    }

    /// Advances the universe according to the configured [`ExecutionMode`].
    pub fn step(&mut self) -> StepOutcome {
        match self.config.execution_mode {
            ExecutionMode::MaximalDisjointBatch => self.step_batch(),
            ExecutionMode::SingleEvent => self.step_single_event(),
        }
    }

    /// Executes a single maximal edge-disjoint batch step with intra-batch sync
    /// isolation and deterministic `E_hard` prefix truncation.
    pub fn step_batch(&mut self) -> StepOutcome {
        self.execute_step(false)
    }

    /// Executes a single rewrite event step.
    pub fn step_single_event(&mut self) -> StepOutcome {
        self.execute_step(true)
    }

    /// Runs up to `max_steps` steps, stopping early if any non-`Active` status is returned.
    pub fn run_steps(&mut self, max_steps: u64) -> RunSummary {
        let mut steps_executed: u64 = 0;
        let mut total_events_applied: u64 = 0;
        let mut status = self.last_status;

        if max_steps == 0 {
            return self.build_summary(status, max_steps, 0, 0);
        }

        for _ in 0..max_steps {
            let outcome = self.step();
            status = outcome.status;
            total_events_applied = total_events_applied.saturating_add(outcome.events_applied);
            if outcome.events_applied > 0 {
                steps_executed = steps_executed.saturating_add(1);
            }
            if status != StepStatus::Active {
                break;
            }
        }

        self.build_summary(status, max_steps, steps_executed, total_events_applied)
    }

    /// Synchronizes any pending incremental edges and returns all live candidate
    /// matches sorted by `Oldest-First` [`crate::MatchKey`].
    ///
    /// Intended for tests verifying equivalence against
    /// [`crate::find_all_matches_bruteforce`].
    pub fn sync_and_list_incremental_matches(
        &mut self,
    ) -> Result<Vec<CandidateMatch>, MatchBudgetReason> {
        self.sync_matcher()?;
        Ok(self
            .matcher
            .materialize_all_candidates(&self.state, &self.rule))
    }

    /// Creates an independent perturbed copy with a single non-self-loop edge
    /// flipped `(u, v) -> (v, u)` (`ExternalPerturbation`, `INV-06` controlled exception).
    ///
    /// Inherits the original edge's `birth_depth`, does not increment
    /// `total_events` or `total_causal_edges`, and never modifies `self`.
    pub fn fork_with_edge_flip(&self, target_edge: EdgeId) -> Result<Self, CoreError> {
        let original = self
            .state
            .edge(target_edge)
            .copied()
            .ok_or(CoreError::EdgeNotFound(target_edge))?;
        let [u, v] = original.endpoints;
        if u == v {
            return Err(CoreError::CannotFlipSelfLoop(target_edge));
        }

        let mut forked = self.clone();
        if let Some((_removed, slot)) = forked.state.remove_edge(target_edge) {
            forked.matcher.remove_edge_slot(slot);
            debug_assert!(forked.matcher.is_edge_slot_empty(slot));
        }
        forked
            .pending_added_edges
            .retain(|&(id, _)| id != target_edge);

        let (flipped_id, flipped_slot) = forked.state.allocate_edge_with_slot(
            [v, u],
            original.birth_depth,
            EdgeProvenance::ExternalPerturbation,
        )?;
        forked.pending_added_edges.push((flipped_id, flipped_slot));
        Ok(forked)
    }

    fn execute_step(&mut self, single_event: bool) -> StepOutcome {
        let alive_before = self.state.alive_edge_count();
        let next_step_index = self.step_count;

        // Pre-step hard resource safety checks.
        if alive_before > self.config.limits.e_hard {
            self.last_status = StepStatus::EdgeLimitReached;
            return StepOutcome {
                status: self.last_status,
                step_index: next_step_index,
                events_applied: 0,
                truncated_batch: false,
                alive_edges_before: alive_before,
                alive_edges_after: alive_before,
            };
        }
        if self.is_hub_blowup(alive_before) {
            self.last_status = StepStatus::HubBlowup;
            return StepOutcome {
                status: self.last_status,
                step_index: next_step_index,
                events_applied: 0,
                truncated_batch: false,
                alive_edges_before: alive_before,
                alive_edges_after: alive_before,
            };
        }

        if let Err(reason) = self.sync_matcher() {
            self.last_status = StepStatus::MatchBudgetExceeded(reason);
            return StepOutcome {
                status: self.last_status,
                step_index: next_step_index,
                events_applied: 0,
                truncated_batch: false,
                alive_edges_before: alive_before,
                alive_edges_after: alive_before,
            };
        }

        if self.matcher.is_empty() {
            self.last_status = StepStatus::Frozen;
            return StepOutcome {
                status: self.last_status,
                step_index: next_step_index,
                events_applied: 0,
                truncated_batch: false,
                alive_edges_before: alive_before,
                alive_edges_after: alive_before,
            };
        }

        let lhs_len = self.rule.lhs_edges().len() as u64;
        let rhs_len = self.rule.rhs_edges().len() as u64;
        let is_full = self.config.retention_mode == RetentionMode::Full;
        let max_full_events = self.config.limits.max_full_event_log;
        let e_hard = self.config.limits.e_hard;
        let mut projected_full_events = self.history.full_len();
        let mut edge_limit_hit = false;
        let mut event_log_limit_hit = false;
        let mut admitted = core::mem::take(&mut self.admitted_buf);
        admitted.clear();
        let live_len = self.matcher.live_count();

        if single_event {
            let chosen_idx = match self.config.update_policy {
                UpdatePolicy::OldestFirst => 0,
                UpdatePolicy::SeededRandom { .. } => {
                    self.prng.next_bounded_u64(live_len as u64) as usize
                }
            };
            if is_full && projected_full_events >= max_full_events {
                event_log_limit_hit = true;
            } else {
                let next_alive = alive_before.saturating_sub(lhs_len).saturating_add(rhs_len);
                if next_alive > e_hard {
                    edge_limit_hit = true;
                } else {
                    admitted.push(admitted_at_index(self.matcher.live_entries(), chosen_idx));
                }
            }
        } else {
            let slot_cap = self.state.edge_slot_capacity();
            if self.claimed_stamp.len() < slot_cap {
                self.claimed_stamp.resize(slot_cap, 0);
            }
            self.claim_epoch = self.claim_epoch.wrapping_add(1);
            if self.claim_epoch == 0 {
                self.claimed_stamp.fill(0);
                self.claim_epoch = 1;
            }
            let epoch = self.claim_epoch;
            let mut ctx = SelectionCtx {
                claimed_stamp: &mut self.claimed_stamp,
                epoch,
                lhs_len,
                rhs_len,
                alive_before,
                e_hard,
                is_full,
                max_full_events,
                projected_alive: alive_before,
                projected_full_events: &mut projected_full_events,
                claimed_count: 0,
                edge_limit_hit: &mut edge_limit_hit,
                event_log_limit_hit: &mut event_log_limit_hit,
                admitted: &mut admitted,
            };

            match self.config.update_policy {
                UpdatePolicy::OldestFirst => match self.matcher.live_entries() {
                    LiveEntries::K1(entries) => select_disjoint_inline(entries, &mut ctx),
                    LiveEntries::K2(entries) => select_disjoint_inline(entries, &mut ctx),
                    LiveEntries::K3(entries) => select_disjoint_inline(entries, &mut ctx),
                    LiveEntries::K4(entries) => select_disjoint_inline(entries, &mut ctx),
                    LiveEntries::General(entries) => select_disjoint_general(entries, &mut ctx),
                },
                UpdatePolicy::SeededRandom { .. } => {
                    let count_u32 = u32::try_from(live_len).expect("candidate count u32 overflow");
                    self.shuffle_indices.clear();
                    self.shuffle_indices.extend(0..count_u32);
                    // Must shuffle the full canonical Oldest-First index slice (INV-04).
                    self.prng.shuffle(&mut self.shuffle_indices);
                    match self.matcher.live_entries() {
                        LiveEntries::K1(entries) => {
                            select_disjoint_indexed_inline(entries, &self.shuffle_indices, &mut ctx)
                        }
                        LiveEntries::K2(entries) => {
                            select_disjoint_indexed_inline(entries, &self.shuffle_indices, &mut ctx)
                        }
                        LiveEntries::K3(entries) => {
                            select_disjoint_indexed_inline(entries, &self.shuffle_indices, &mut ctx)
                        }
                        LiveEntries::K4(entries) => {
                            select_disjoint_indexed_inline(entries, &self.shuffle_indices, &mut ctx)
                        }
                        LiveEntries::General(entries) => select_disjoint_indexed_general(
                            entries,
                            &self.shuffle_indices,
                            &mut ctx,
                        ),
                    }
                    self.shuffle_indices.clear();
                }
            }
        }

        let truncated_batch = edge_limit_hit || event_log_limit_hit;
        let mut events_applied: u64 = 0;

        for cand in &admitted {
            self.apply_match(cand, next_step_index)
                .expect("checked ID/counter bounds");
            events_applied = events_applied.saturating_add(1);
        }
        admitted.clear();
        self.admitted_buf = admitted;

        if events_applied > 0 {
            self.step_count = self.step_count.saturating_add(1);
        }

        let alive_after = self.state.alive_edge_count();
        let hub_blowup = self.is_hub_blowup(alive_after);

        // Status precedence: EventLogLimitReached > EdgeLimitReached > HubBlowup > Active.
        let status = if event_log_limit_hit {
            StepStatus::EventLogLimitReached
        } else if edge_limit_hit {
            StepStatus::EdgeLimitReached
        } else if hub_blowup {
            StepStatus::HubBlowup
        } else {
            StepStatus::Active
        };
        self.last_status = status;

        StepOutcome {
            status,
            step_index: next_step_index,
            events_applied,
            truncated_batch,
            alive_edges_before: alive_before,
            alive_edges_after: alive_after,
        }
    }

    fn apply_match(&mut self, admitted: &AdmittedMatch, step_index: u64) -> Result<(), CoreError> {
        let ordered_slots = admitted.ordered_edge_slots();
        let lhs_edges = self.rule.lhs_edges();
        let k = lhs_edges.len();
        let var_count = self.rule.lhs_var_count() as usize;
        let metrics_only = self.history.is_metrics_only();

        let mut bindings_stack = [NodeId(0); 8];
        let mut bindings_heap = Vec::new();
        let var_bindings: &mut [NodeId] = if var_count <= bindings_stack.len() {
            &mut bindings_stack[..var_count]
        } else {
            bindings_heap.resize(var_count, NodeId(0));
            bindings_heap.as_mut_slice()
        };

        let mut consumed_stack = [EdgeId(0); 4];
        let mut consumed_heap = Vec::new();
        let consumed_ids: &mut [EdgeId] = if k <= consumed_stack.len() {
            &mut consumed_stack[..k]
        } else {
            consumed_heap.resize(k, EdgeId(0));
            consumed_heap.as_mut_slice()
        };

        let mut max_parent_depth: u64 = 0;
        let mut parent_stack = [EventId(0); 4];
        let mut parent_stack_len = 0_usize;
        let mut parent_set_heap: Option<BTreeSet<EventId>> = if k > parent_stack.len() {
            Some(BTreeSet::new())
        } else {
            None
        };

        // Read all consumed edge records strictly in `ordered_lhs_edges` order before mutating.
        for (lhs_idx, &[u_var, v_var]) in lhs_edges.iter().enumerate() {
            let rec = *self.state.edge_by_slot(ordered_slots[lhs_idx]);
            consumed_ids[lhs_idx] = rec.id;
            var_bindings[u_var as usize] = rec.endpoints[0];
            var_bindings[v_var as usize] = rec.endpoints[1];

            if rec.birth_depth > max_parent_depth {
                max_parent_depth = rec.birth_depth;
            }
            if let EdgeProvenance::Event(parent_id) = rec.provenance {
                if let Some(ref mut set) = parent_set_heap {
                    set.insert(parent_id);
                } else if !parent_stack[..parent_stack_len].contains(&parent_id) {
                    parent_stack[parent_stack_len] = parent_id;
                    parent_stack_len += 1;
                }
            }
        }

        let new_birth_depth = max_parent_depth
            .checked_add(1)
            .ok_or(CoreError::Overflow("birth_depth"))?;
        let event_id = self.state.allocate_event_id()?;

        // Consume ALL LHS edges and clear their matcher indices BEFORE allocating any RHS edge
        // so freed EdgeSlots are always empty before reuse.
        for &edge_id in &*consumed_ids {
            let (_rec, slot) = self
                .state
                .remove_edge(edge_id)
                .expect("admitted consumed edge must be alive");
            self.matcher.remove_edge_slot(slot);
            debug_assert!(self.matcher.is_edge_slot_empty(slot));
        }

        // Allocate new nodes strictly in `new_vars` declaration order (INV-04).
        let new_var_count = self.rule.new_var_count() as usize;
        let mut created_nodes_stack = [NodeId(0); 4];
        let mut created_nodes_vec = if !metrics_only || new_var_count > created_nodes_stack.len() {
            Vec::with_capacity(new_var_count)
        } else {
            Vec::new()
        };
        let use_node_stack = metrics_only && new_var_count <= created_nodes_stack.len();
        let created_nodes_slice: &[NodeId] = if use_node_stack {
            for slot in created_nodes_stack.iter_mut().take(new_var_count) {
                *slot = self.state.allocate_node()?;
            }
            &created_nodes_stack[..new_var_count]
        } else {
            for _ in 0..new_var_count {
                created_nodes_vec.push(self.state.allocate_node()?);
            }
            created_nodes_vec.as_slice()
        };

        // Allocate new edges strictly in `rhs` declaration order (INV-04).
        // Defer entering them into the matcher until the next step (batch sync isolation).
        let rhs_edges = self.rule.rhs_edges();
        let mut created_edges = if metrics_only {
            Vec::new()
        } else {
            Vec::with_capacity(rhs_edges.len())
        };
        for &[u_ep, v_ep] in rhs_edges {
            let u = resolve_endpoint(u_ep, var_bindings, created_nodes_slice);
            let v = resolve_endpoint(v_ep, var_bindings, created_nodes_slice);
            let (new_edge_id, new_edge_slot) = self.state.allocate_edge_with_slot(
                [u, v],
                new_birth_depth,
                EdgeProvenance::Event(event_id),
            )?;
            if !metrics_only {
                created_edges.push(new_edge_id);
            }
            self.pending_added_edges.push((new_edge_id, new_edge_slot));
        }

        // Decision B: deduplicated (parent_id -> event_id) count matches Full DAG 1:1.
        let parent_count = match parent_set_heap {
            Some(ref set) => set.len() as u64,
            None => parent_stack_len as u64,
        };
        self.causal_stats
            .record_event(new_birth_depth, parent_count)?;

        if !metrics_only {
            let parent_events: Vec<EventId> = match parent_set_heap {
                Some(set) => set.into_iter().collect(),
                None => {
                    let slice = &mut parent_stack[..parent_stack_len];
                    slice.sort_unstable();
                    slice.to_vec()
                }
            };
            self.history.push_event(CausalEventRecord {
                id: event_id,
                step_index,
                consumed_edges: consumed_ids.to_vec(),
                created_edges,
                created_nodes: created_nodes_vec,
                parent_events,
                birth_depth: new_birth_depth,
            });
        }

        Ok(())
    }

    fn sync_matcher(&mut self) -> Result<(), MatchBudgetReason> {
        if self.needs_full_index_build {
            let all_edges: Vec<(EdgeId, u32)> = self.state.iter_alive_edge_entries().collect();
            let backtrack_budget = if self.cold_snapshot_rebuild {
                self.config
                    .limits
                    .max_backtrack_steps
                    .max(self.state.alive_edge_count().saturating_mul(64))
            } else {
                self.config.limits.max_backtrack_steps
            };

            self.matcher.clear();
            self.matcher.add_edges_incremental(
                &self.state,
                &self.rule,
                &all_edges,
                backtrack_budget,
                self.config.limits.max_candidates_per_step,
            )?;
            self.needs_full_index_build = false;
            self.cold_snapshot_rebuild = false;
            self.pending_added_edges.clear();
            return Ok(());
        }

        if self.pending_added_edges.is_empty() {
            self.matcher.compact_dead_if_needed();
            return Ok(());
        }

        self.matcher.add_edges_incremental(
            &self.state,
            &self.rule,
            &self.pending_added_edges,
            self.config.limits.max_backtrack_steps,
            self.config.limits.max_candidates_per_step,
        )?;
        self.pending_added_edges.clear();
        Ok(())
    }

    fn is_hub_blowup(&self, alive_edges: u64) -> bool {
        alive_edges >= self.config.limits.hub_min_edges
            && self
                .config
                .limits
                .max_hub_ratio
                .exceeds(self.state.max_total_degree(), alive_edges)
    }

    fn build_summary(
        &self,
        status: StepStatus,
        steps_requested: u64,
        steps_executed: u64,
        total_events_applied: u64,
    ) -> RunSummary {
        let view = self.view();
        RunSummary {
            status,
            steps_requested,
            steps_executed,
            total_events_applied,
            alive_edges: view.alive_edge_count(),
            total_nodes: view.total_node_count(),
            active_nodes: view.active_node_count(),
            max_total_degree: view.max_total_degree(),
            causal_stats: *view.causal_stats(),
            state_hash: view.state_hash(),
        }
    }
}

struct SelectionCtx<'a> {
    claimed_stamp: &'a mut [u32],
    epoch: u32,
    lhs_len: u64,
    rhs_len: u64,
    alive_before: u64,
    e_hard: u64,
    is_full: bool,
    max_full_events: u64,
    projected_alive: u64,
    projected_full_events: &'a mut u64,
    claimed_count: u64,
    edge_limit_hit: &'a mut bool,
    event_log_limit_hit: &'a mut bool,
    admitted: &'a mut Vec<AdmittedMatch>,
}

#[inline]
fn admitted_at_index(live: LiveEntries<'_>, idx: usize) -> AdmittedMatch {
    match live {
        LiveEntries::K1(entries) => AdmittedMatch::from_inline(entries[idx].ordered_edge_slots),
        LiveEntries::K2(entries) => AdmittedMatch::from_inline(entries[idx].ordered_edge_slots),
        LiveEntries::K3(entries) => AdmittedMatch::from_inline(entries[idx].ordered_edge_slots),
        LiveEntries::K4(entries) => AdmittedMatch::from_inline(entries[idx].ordered_edge_slots),
        LiveEntries::General(entries) => AdmittedMatch::General {
            ordered_edge_slots: entries[idx].ordered_edge_slots.clone(),
        },
    }
}

#[inline]
fn try_admit_inline<const K: usize>(
    ordered_edge_slots: [u32; K],
    ctx: &mut SelectionCtx<'_>,
) -> bool {
    let mut i = 0;
    while i < K {
        if ctx.claimed_stamp[ordered_edge_slots[i] as usize] == ctx.epoch {
            return true;
        }
        i += 1;
    }

    if ctx.is_full && *ctx.projected_full_events >= ctx.max_full_events {
        *ctx.event_log_limit_hit = true;
        return false;
    }

    let next_alive = ctx
        .projected_alive
        .saturating_sub(ctx.lhs_len)
        .saturating_add(ctx.rhs_len);
    if next_alive > ctx.e_hard {
        *ctx.edge_limit_hit = true;
        return false;
    }

    let mut j = 0;
    while j < K {
        ctx.claimed_stamp[ordered_edge_slots[j] as usize] = ctx.epoch;
        j += 1;
    }
    ctx.claimed_count = ctx.claimed_count.saturating_add(ctx.lhs_len);
    ctx.projected_alive = next_alive;
    if ctx.is_full {
        *ctx.projected_full_events = ctx.projected_full_events.saturating_add(1);
    }
    ctx.admitted
        .push(AdmittedMatch::from_inline(ordered_edge_slots));

    // Stop early once fewer than `lhs_len` unclaimed edges remain.
    ctx.alive_before.saturating_sub(ctx.claimed_count) >= ctx.lhs_len
}

fn select_disjoint_inline<const K: usize>(entries: &[SortedEntry<K>], ctx: &mut SelectionCtx<'_>) {
    for entry in entries {
        if !try_admit_inline(entry.ordered_edge_slots, ctx) {
            break;
        }
    }
}

fn select_disjoint_indexed_inline<const K: usize>(
    entries: &[SortedEntry<K>],
    indices: &[u32],
    ctx: &mut SelectionCtx<'_>,
) {
    for &idx in indices {
        if !try_admit_inline(entries[idx as usize].ordered_edge_slots, ctx) {
            break;
        }
    }
}

#[inline]
fn try_admit_general(ordered_edge_slots: &[u32], ctx: &mut SelectionCtx<'_>) -> bool {
    if ordered_edge_slots
        .iter()
        .any(|&slot| ctx.claimed_stamp[slot as usize] == ctx.epoch)
    {
        return true;
    }

    if ctx.is_full && *ctx.projected_full_events >= ctx.max_full_events {
        *ctx.event_log_limit_hit = true;
        return false;
    }

    let next_alive = ctx
        .projected_alive
        .saturating_sub(ctx.lhs_len)
        .saturating_add(ctx.rhs_len);
    if next_alive > ctx.e_hard {
        *ctx.edge_limit_hit = true;
        return false;
    }

    for &slot in ordered_edge_slots {
        ctx.claimed_stamp[slot as usize] = ctx.epoch;
    }
    ctx.claimed_count = ctx.claimed_count.saturating_add(ctx.lhs_len);
    ctx.projected_alive = next_alive;
    if ctx.is_full {
        *ctx.projected_full_events = ctx.projected_full_events.saturating_add(1);
    }
    ctx.admitted.push(AdmittedMatch::General {
        ordered_edge_slots: ordered_edge_slots.to_vec(),
    });

    ctx.alive_before.saturating_sub(ctx.claimed_count) >= ctx.lhs_len
}

fn select_disjoint_general(entries: &[GeneralSortedEntry], ctx: &mut SelectionCtx<'_>) {
    for entry in entries {
        if !try_admit_general(&entry.ordered_edge_slots, ctx) {
            break;
        }
    }
}

fn select_disjoint_indexed_general(
    entries: &[GeneralSortedEntry],
    indices: &[u32],
    ctx: &mut SelectionCtx<'_>,
) {
    for &idx in indices {
        if !try_admit_general(&entries[idx as usize].ordered_edge_slots, ctx) {
            break;
        }
    }
}

fn resolve_endpoint(ep: RhsEndpoint, var_bindings: &[NodeId], created_nodes: &[NodeId]) -> NodeId {
    match ep {
        RhsEndpoint::LhsVar(idx) => var_bindings[idx as usize],
        RhsEndpoint::NewVar(slot) => created_nodes[slot as usize],
    }
}
