use std::collections::{BTreeMap, BTreeSet};

use hrs_rules::{CompiledRule, EdgeId, NodeId};

use crate::config::MatchBudgetReason;
use crate::state::GraphState;
use crate::view::UniverseView;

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

/// Incremental local candidate matcher keyed by [`MatchKey`].
///
/// Only touches the neighborhood of newly added edges (next step) and removes
/// matches linked to consumed edges via the inverted index `edge_to_matches`.
#[derive(Debug, Clone)]
pub(crate) struct IncrementalMatcher {
    anchor_plans: Vec<AnchorPlan>,
    candidates: BTreeMap<MatchKey, CandidateMatch>,
    edge_to_matches: BTreeMap<EdgeId, BTreeSet<MatchKey>>,
}

impl IncrementalMatcher {
    pub fn new(rule: &CompiledRule) -> Self {
        let anchor_plans = build_anchor_plans(rule.lhs_edges());
        Self {
            anchor_plans,
            candidates: BTreeMap::new(),
            edge_to_matches: BTreeMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.candidates.clear();
        self.edge_to_matches.clear();
    }

    pub fn candidates(&self) -> &BTreeMap<MatchKey, CandidateMatch> {
        &self.candidates
    }

    /// Removes all candidate matches referencing `edge_id`.
    pub fn remove_edge(&mut self, edge_id: EdgeId) {
        let Some(keys) = self.edge_to_matches.remove(&edge_id) else {
            return;
        };
        for key in keys {
            if let Some(removed) = self.candidates.remove(&key) {
                for &other_edge in &removed.key.sorted_consumed_edges {
                    if other_edge == edge_id {
                        continue;
                    }
                    if let Some(set) = self.edge_to_matches.get_mut(&other_edge) {
                        set.remove(&removed.key);
                        if set.is_empty() {
                            self.edge_to_matches.remove(&other_edge);
                        }
                    }
                }
            }
        }
    }

    /// Incrementally discovers all matches containing at least one edge from
    /// `added_edges`. Commits atomically only on `Ok(())` so budget errors
    /// never leave partial candidates behind.
    pub fn add_edges_incremental(
        &mut self,
        state: &GraphState,
        rule: &CompiledRule,
        added_edges: &[EdgeId],
        max_backtrack_steps: u64,
        max_candidates: u64,
    ) -> Result<(), MatchBudgetReason> {
        if added_edges.is_empty() {
            return Ok(());
        }

        let mut sorted_added = added_edges.to_vec();
        sorted_added.sort();
        sorted_added.dedup();

        let k = rule.lhs_edges().len();
        let var_count = rule.lhs_var_count() as usize;
        let injective = rule.injective();
        let existing_count = self.candidates.len() as u64;

        let mut backtrack_steps: u64 = 0;
        let mut forbidden: BTreeSet<EdgeId> = BTreeSet::new();
        let mut newly_found: Vec<CandidateMatch> = Vec::new();
        let mut matched_edges: Vec<EdgeId> = vec![EdgeId(0); k];
        let mut var_bindings: Vec<Option<NodeId>> = vec![None; var_count];

        for &edge_id in &sorted_added {
            let Some(record) = state.edge(edge_id) else {
                continue;
            };
            let [eu, ev] = record.endpoints;

            for plan in &self.anchor_plans {
                charge_backtrack(&mut backtrack_steps, max_backtrack_steps)?;

                if plan.anchor_u == plan.anchor_v {
                    if eu != ev {
                        continue;
                    }
                } else if injective && eu == ev {
                    continue;
                }

                var_bindings[plan.anchor_u as usize] = Some(eu);
                var_bindings[plan.anchor_v as usize] = Some(ev);
                matched_edges[plan.anchor_lhs_idx] = edge_id;

                let mut ctx = SearchCtx {
                    state,
                    injective,
                    forbidden: &forbidden,
                    max_backtrack_steps,
                    max_candidates,
                    existing_count,
                    backtrack_steps: &mut backtrack_steps,
                    matched_edges: &mut matched_edges,
                    var_bindings: &mut var_bindings,
                    newly_found: &mut newly_found,
                };
                expand_plan(&mut ctx, &plan.steps, 0, edge_id)?;

                var_bindings[plan.anchor_u as usize] = None;
                var_bindings[plan.anchor_v as usize] = None;
            }

            // Prune subsequent anchors from rediscovering any match using `edge_id`.
            forbidden.insert(edge_id);
        }

        for cand in newly_found {
            let key = cand.key.clone();
            if self.candidates.insert(key.clone(), cand).is_none() {
                for &edge_id in &key.sorted_consumed_edges {
                    self.edge_to_matches
                        .entry(edge_id)
                        .or_default()
                        .insert(key.clone());
                }
            }
        }

        Ok(())
    }
}

struct SearchCtx<'a> {
    state: &'a GraphState,
    injective: bool,
    forbidden: &'a BTreeSet<EdgeId>,
    max_backtrack_steps: u64,
    max_candidates: u64,
    existing_count: u64,
    backtrack_steps: &'a mut u64,
    matched_edges: &'a mut [EdgeId],
    var_bindings: &'a mut [Option<NodeId>],
    newly_found: &'a mut Vec<CandidateMatch>,
}

fn expand_plan(
    ctx: &mut SearchCtx<'_>,
    steps: &[PlanStep],
    step_idx: usize,
    anchor_edge: EdgeId,
) -> Result<(), MatchBudgetReason> {
    if step_idx == steps.len() {
        let total_candidates = ctx
            .existing_count
            .saturating_add(ctx.newly_found.len() as u64)
            .saturating_add(1);
        if total_candidates > ctx.max_candidates {
            return Err(MatchBudgetReason::CandidateCapExceeded);
        }
        let bindings = ctx
            .var_bindings
            .iter()
            .map(|b| b.expect("all LHS variables bound by connected plan"))
            .collect();
        ctx.newly_found.push(CandidateMatch {
            key: MatchKey::from_ordered_lhs(ctx.matched_edges.to_vec()),
            var_bindings: bindings,
        });
        return Ok(());
    }

    match steps[step_idx] {
        PlanStep::CheckBoth {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bu = ctx.var_bindings[u_var as usize].expect("u_var bound");
            let bv = ctx.var_bindings[v_var as usize].expect("v_var bound");
            let out_slice = ctx.state.out_edges(bu);
            let in_slice = ctx.state.in_edges(bv);
            let candidates = if out_slice.len() <= in_slice.len() {
                out_slice
            } else {
                in_slice
            };

            for &cand_edge in candidates {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                if cand_edge == anchor_edge || ctx.forbidden.contains(&cand_edge) {
                    continue;
                }
                if is_edge_already_used(ctx.matched_edges, steps, step_idx, cand_edge) {
                    continue;
                }
                let Some(rec) = ctx.state.edge(cand_edge) else {
                    continue;
                };
                if rec.endpoints != [bu, bv] {
                    continue;
                }
                ctx.matched_edges[lhs_idx] = cand_edge;
                expand_plan(ctx, steps, step_idx + 1, anchor_edge)?;
            }
        }
        PlanStep::ExpandOut {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bu = ctx.var_bindings[u_var as usize].expect("u_var bound");
            let out_slice = ctx.state.out_edges(bu);

            for &cand_edge in out_slice {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                if cand_edge == anchor_edge || ctx.forbidden.contains(&cand_edge) {
                    continue;
                }
                if is_edge_already_used(ctx.matched_edges, steps, step_idx, cand_edge) {
                    continue;
                }
                let Some(rec) = ctx.state.edge(cand_edge) else {
                    continue;
                };
                if rec.endpoints[0] != bu {
                    continue;
                }
                let cand_v = rec.endpoints[1];
                if ctx.injective && is_node_bound(ctx.var_bindings, cand_v) {
                    continue;
                }
                ctx.var_bindings[v_var as usize] = Some(cand_v);
                ctx.matched_edges[lhs_idx] = cand_edge;
                let res = expand_plan(ctx, steps, step_idx + 1, anchor_edge);
                ctx.var_bindings[v_var as usize] = None;
                res?;
            }
        }
        PlanStep::ExpandIn {
            lhs_idx,
            u_var,
            v_var,
        } => {
            let bv = ctx.var_bindings[v_var as usize].expect("v_var bound");
            let in_slice = ctx.state.in_edges(bv);

            for &cand_edge in in_slice {
                charge_backtrack(ctx.backtrack_steps, ctx.max_backtrack_steps)?;
                if cand_edge == anchor_edge || ctx.forbidden.contains(&cand_edge) {
                    continue;
                }
                if is_edge_already_used(ctx.matched_edges, steps, step_idx, cand_edge) {
                    continue;
                }
                let Some(rec) = ctx.state.edge(cand_edge) else {
                    continue;
                };
                if rec.endpoints[1] != bv {
                    continue;
                }
                let cand_u = rec.endpoints[0];
                if ctx.injective && is_node_bound(ctx.var_bindings, cand_u) {
                    continue;
                }
                ctx.var_bindings[u_var as usize] = Some(cand_u);
                ctx.matched_edges[lhs_idx] = cand_edge;
                let res = expand_plan(ctx, steps, step_idx + 1, anchor_edge);
                ctx.var_bindings[u_var as usize] = None;
                res?;
            }
        }
    }

    Ok(())
}

fn is_edge_already_used(
    matched_edges: &[EdgeId],
    steps: &[PlanStep],
    upto: usize,
    cand_edge: EdgeId,
) -> bool {
    for step in steps.iter().take(upto) {
        let lhs_idx = match *step {
            PlanStep::CheckBoth { lhs_idx, .. }
            | PlanStep::ExpandOut { lhs_idx, .. }
            | PlanStep::ExpandIn { lhs_idx, .. } => lhs_idx,
        };
        if matched_edges[lhs_idx] == cand_edge {
            return true;
        }
    }
    false
}

fn is_node_bound(var_bindings: &[Option<NodeId>], node: NodeId) -> bool {
    var_bindings.contains(&Some(node))
}

fn charge_backtrack(steps: &mut u64, limit: u64) -> Result<(), MatchBudgetReason> {
    let next = steps.saturating_add(1);
    if next > limit {
        return Err(MatchBudgetReason::BacktrackStepsExceeded);
    }
    *steps = next;
    Ok(())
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
