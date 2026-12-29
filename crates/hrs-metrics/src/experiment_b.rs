use std::collections::{BTreeMap, BTreeSet};

use hrs_core::{
    EngineConfig, ExecutionMode, RetentionMode, SafetyLimits, StepStatus, Universe, UpdatePolicy,
};
use hrs_rules::{CompiledRule, CompiledSeedGraph, EdgeId, NodeId};
use serde::{Deserialize, Serialize};

use crate::config::{ExperimentBConfig, TrackKind};
use crate::error::MetricsError;
use crate::graph::{GraphProjection, sample_nodes_deterministic, undirected_bfs_distances};

/// Explicitly declares the graph snapshot on which `R_front(t)` hop distances are computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LightConeDistanceBasis {
    /// Undirected unweighted BFS hop distance on the pre-fork baseline `B_0`
    /// restricted to the shared node space `V_shared`, seeded from `{u*, v*}`.
    PreForkBaselineB0Shared,
}

/// Per-step light-cone measurement strictly inside the pre-fork shared node space `V_shared`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightConeStepPoint {
    pub step: u64,
    pub delta_e_shared: u64,
    pub shared_edges_baseline: u64,
    pub shared_edges_perturbed: u64,
    /// `true` when both `B_t` and `P_t` have zero alive edges inside `V_shared × V_shared`.
    pub shared_edges_depleted: bool,
    pub covered_ratio: f64,
    /// Maximum finite hop distance `dist_0(x)` among connected differing edges in `V_shared`.
    pub r_front: u64,
    /// Count (with multiplicity) of differing edges inside `V_shared` with at least one
    /// endpoint disconnected from `{u*, v*}` in `B_0`; excluded from `r_front`.
    pub disconnected_diff_edges: u64,
    pub wavefront_speed: f64,
    pub new_nodes_baseline: u64,
    pub new_nodes_perturbed: u64,
    pub post_fork_edges_baseline: u64,
    pub post_fork_edges_perturbed: u64,
    pub v_shared_boundary_degree_diff: u64,
    pub baseline_status: StepStatus,
    pub perturbed_status: StepStatus,
}

/// Report for Experiment B (light cone & single-edge `ExternalPerturbation`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentBReport {
    pub executed: bool,
    pub skip_reason: Option<String>,
    pub track: TrackKind,
    pub distance_basis: LightConeDistanceBasis,
    pub warmup_reached: bool,
    pub warmup_batches: u64,
    pub warmup_status: StepStatus,
    pub d_lcc: u64,
    pub d_lcc_estimated: bool,
    pub k_eff: u64,
    pub actual_steps: u64,
    pub halted_early: bool,
    pub t_early: u64,
    pub perturbation_center_node: Option<NodeId>,
    pub perturbation_edge_id: Option<EdgeId>,
    pub perturbation_endpoints: Option<[NodeId; 2]>,
    pub shared_node_count: u64,
    pub delta_e_end: u64,
    pub r_front_end: u64,
    pub covered_ratio_end: f64,
    pub max_covered_ratio: f64,
    /// Equals `early_front_speed` (`R_front(t_early) / t_early`), used by Stage 2 scoring.
    pub mean_front_speed: f64,
    pub early_front_speed: f64,
    pub end_front_speed: f64,
    pub total_disconnected_diff_edges: u64,
    pub shared_edges_depleted_end: bool,
    pub new_nodes_baseline_end: u64,
    pub new_nodes_perturbed_end: u64,
    pub post_fork_edges_baseline_end: u64,
    pub post_fork_edges_perturbed_end: u64,
    pub v_shared_boundary_degree_diff_end: u64,
    /// `true` if either replica allocated post-fork `NodeId`s outside `V_shared`.
    pub id_offset_impact_present: bool,
    /// `true` if post-fork node/edge counts or `V_shared` boundary degrees diverged.
    pub post_fork_divergence_present: bool,
    pub exceeded_coverage_limit: bool,
    pub exceeded_early_speed_limit: bool,
    pub passed_hard_gate: bool,
    pub curve: Vec<LightConeStepPoint>,
}

/// Runs standalone Experiment B from a rule and seed graph, warming up first according to `track`.
pub fn run_experiment_b(
    rule: &CompiledRule,
    seed: &CompiledSeedGraph,
    track: TrackKind,
    limits: SafetyLimits,
    retention: RetentionMode,
    e_warm: u64,
    cfg: &ExperimentBConfig,
) -> Result<ExperimentBReport, MetricsError> {
    limits.validate()?;
    let config = EngineConfig {
        execution_mode: ExecutionMode::MaximalDisjointBatch,
        update_policy: UpdatePolicy::OldestFirst,
        retention_mode: retention,
        limits,
    };
    let mut universe = Universe::new(rule.clone(), seed, config)?;
    let (warmup_reached, warmup_batches, warmup_status) = match track {
        TrackKind::Conservative => {
            let mut executed = 0_u64;
            let mut status = universe.view().last_status();
            for _ in 0..cfg.conservative_warmup_batches {
                let outcome = universe.step_batch();
                status = outcome.status;
                if outcome.events_applied > 0 {
                    executed = executed.saturating_add(1);
                }
                if status != StepStatus::Active {
                    break;
                }
            }
            let reached =
                executed == cfg.conservative_warmup_batches && status == StepStatus::Active;
            (reached, executed, status)
        }
        TrackKind::BoundedExpanding => {
            let mut executed = 0_u64;
            let mut status = universe.view().last_status();
            let mut reached = false;
            if universe.view().alive_edge_count() >= e_warm
                && universe.view().alive_edge_count() <= limits.e_hard
            {
                reached = true;
            } else {
                for _ in 0..cfg.expanding_warmup_max_batches {
                    let outcome = universe.step_batch();
                    status = outcome.status;
                    if outcome.events_applied > 0 {
                        executed = executed.saturating_add(1);
                    }
                    if status == StepStatus::Active
                        && !outcome.truncated_batch
                        && outcome.alive_edges_after >= e_warm
                        && outcome.alive_edges_after <= limits.e_hard
                    {
                        reached = true;
                        break;
                    }
                    if status != StepStatus::Active {
                        break;
                    }
                }
            }
            (reached, executed, status)
        }
    };

    if !warmup_reached {
        return Ok(skipped_report(
            track,
            false,
            warmup_batches,
            warmup_status,
            format!("warmup target not reached (status={warmup_status:?})"),
        ));
    }

    run_experiment_b_from_universe(&universe, track, warmup_batches, cfg)
}

/// Runs Experiment B from an immutable reference to a warmed-up [`Universe`].
///
/// Never mutates `universe` (`INV-05`): forks two independent clones and flips a single
/// deterministically chosen central non-self-loop edge via [`Universe::fork_with_edge_flip`].
/// All `R_front(t)` hop distances are computed on the pre-fork baseline `B_0` restricted
/// to `V_shared` (`LightConeDistanceBasis::PreForkBaselineB0Shared`).
pub fn run_experiment_b_from_universe(
    universe: &Universe,
    track: TrackKind,
    warmup_batches: u64,
    cfg: &ExperimentBConfig,
) -> Result<ExperimentBReport, MetricsError> {
    let view = universe.view();
    let warmup_status = view.last_status();
    let proj = GraphProjection::from_view(view);
    let lcc_len = proj.lcc_nodes.len() as u64;

    if lcc_len == 0 {
        return Ok(skipped_report(
            track,
            true,
            warmup_batches,
            warmup_status,
            "V_lcc is empty".to_owned(),
        ));
    }

    let (sample_roots, d_lcc_estimated) = if lcc_len <= cfg.exact_diameter_max_nodes {
        (proj.lcc_nodes.clone(), false)
    } else {
        (
            sample_nodes_deterministic(
                &proj.lcc_nodes,
                cfg.diameter_sample_nodes,
                cfg.diameter_sample_seed,
            ),
            true,
        )
    };

    let n = proj.nodes.len();
    let mut node_ecc = vec![0_u64; n];
    let mut node_dist_sum = vec![0_u64; n];
    let mut d_lcc = 0_u64;

    for root_id in &sample_roots {
        let root_idx = proj.node_index[root_id];
        let dists = undirected_bfs_distances(&proj.undirected_simple_adj, &[root_idx]);
        let mut ecc = 0_u64;
        for &lcc_idx in &proj.lcc_indices {
            if let Some(d) = dists[lcc_idx] {
                if d > ecc {
                    ecc = d;
                }
                if d > node_ecc[lcc_idx] {
                    node_ecc[lcc_idx] = d;
                }
                node_dist_sum[lcc_idx] = node_dist_sum[lcc_idx].saturating_add(d);
            }
        }
        if ecc > d_lcc {
            d_lcc = ecc;
        }
    }

    // Coordinate-free deterministic central non-self-loop edge selection inside V_lcc:
    // minimize `(sample_ecc, sample_dist_sum, min_non_self_loop_edge_id, node_id)`.
    let mut best_choice: Option<(u64, u64, EdgeId, NodeId, [NodeId; 2])> = None;
    for &lcc_idx in &proj.lcc_indices {
        let node_id = proj.nodes[lcc_idx];
        let mut min_edge: Option<(EdgeId, [NodeId; 2])> = None;
        for &eid in view.out_edges(node_id).iter().chain(view.in_edges(node_id)) {
            if let Some(rec) = view.edge(eid)
                && rec.endpoints[0] != rec.endpoints[1]
            {
                match min_edge {
                    Some((cur_id, _)) if eid >= cur_id => {}
                    _ => min_edge = Some((eid, rec.endpoints)),
                }
            }
        }
        if let Some((eid, endpoints)) = min_edge {
            let candidate = (node_ecc[lcc_idx], node_dist_sum[lcc_idx], eid, node_id);
            match best_choice {
                Some((ecc, dsum, best_eid, best_nid, _))
                    if candidate >= (ecc, dsum, best_eid, best_nid) => {}
                _ => best_choice = Some((candidate.0, candidate.1, eid, node_id, endpoints)),
            }
        }
    }

    let Some((_, _, target_edge, center_node, endpoints)) = best_choice else {
        return Ok(skipped_report(
            track,
            true,
            warmup_batches,
            warmup_status,
            "no non-self-loop edge found in V_lcc".to_owned(),
        ));
    };

    let k_eff = match track {
        TrackKind::BoundedExpanding => cfg.expanding_window_batches,
        TrackKind::Conservative => {
            let scaled = (cfg.conservative_diameter_factor * (d_lcc as f64)).floor();
            let raw = if scaled.is_finite() && scaled >= 0.0 {
                scaled as u64
            } else {
                cfg.conservative_min_window
            };
            raw.clamp(cfg.conservative_min_window, cfg.conservative_max_window)
        }
    };

    // Pre-fork shared node space V_shared and undirected hop distances dist_0 on B_0 restricted to V_shared.
    let v_shared: BTreeSet<NodeId> = view.node_ids().collect();
    let shared_node_count = v_shared.len() as u64;
    let start_indices = [
        proj.node_index[&endpoints[0]],
        proj.node_index[&endpoints[1]],
    ];
    let dist_0_vec = undirected_bfs_distances(&proj.undirected_simple_adj, &start_indices);
    let mut dist_0: BTreeMap<NodeId, u64> = BTreeMap::new();
    for (idx, &nid) in proj.nodes.iter().enumerate() {
        if let Some(d) = dist_0_vec[idx] {
            dist_0.insert(nid, d);
        }
    }

    // Independent forked clones (original `universe` is never modified).
    let mut baseline = universe.clone();
    let mut perturbed = baseline.fork_with_edge_flip(target_edge)?;

    let mut curve = Vec::with_capacity((k_eff as usize) + 1);
    let initial_point = measure_shared_step(
        0,
        baseline.view(),
        perturbed.view(),
        &v_shared,
        &dist_0,
        baseline.view().last_status(),
        perturbed.view().last_status(),
    );
    curve.push(initial_point);

    let mut actual_steps = 0_u64;
    let mut halted_early = false;
    for t in 1..=k_eff {
        let b_out = baseline.step_batch();
        let p_out = perturbed.step_batch();
        let point = measure_shared_step(
            t,
            baseline.view(),
            perturbed.view(),
            &v_shared,
            &dist_0,
            b_out.status,
            p_out.status,
        );
        curve.push(point);
        actual_steps = t;
        if b_out.status != StepStatus::Active || p_out.status != StepStatus::Active {
            halted_early = true;
            break;
        }
    }

    let t_early = if actual_steps == 0 {
        0
    } else {
        cfg.early_checkpoint_batches
            .min(k_eff)
            .min(actual_steps)
            .max(1)
    };
    let early_front_speed = if t_early == 0 {
        0.0
    } else {
        curve[t_early as usize].r_front as f64 / t_early as f64
    };
    let end = &curve[actual_steps as usize];
    let end_front_speed = if actual_steps == 0 {
        0.0
    } else {
        end.r_front as f64 / actual_steps as f64
    };
    let mean_front_speed = early_front_speed;

    let mut max_covered_ratio = 0.0_f64;
    let mut total_disconnected_diff_edges = 0_u64;
    for point in curve.iter().skip(1) {
        if point.covered_ratio > max_covered_ratio {
            max_covered_ratio = point.covered_ratio;
        }
        total_disconnected_diff_edges =
            total_disconnected_diff_edges.saturating_add(point.disconnected_diff_edges);
    }

    let exceeded_coverage_limit = max_covered_ratio >= cfg.max_covered_ratio;
    let exceeded_early_speed_limit = early_front_speed > cfg.max_early_front_speed;
    let passed_hard_gate = !exceeded_coverage_limit && !exceeded_early_speed_limit;

    let id_offset_impact_present = end.new_nodes_baseline > 0 || end.new_nodes_perturbed > 0;
    let post_fork_divergence_present = end.new_nodes_baseline != end.new_nodes_perturbed
        || end.post_fork_edges_baseline != end.post_fork_edges_perturbed
        || end.v_shared_boundary_degree_diff > 0;

    Ok(ExperimentBReport {
        executed: true,
        skip_reason: None,
        track,
        distance_basis: LightConeDistanceBasis::PreForkBaselineB0Shared,
        warmup_reached: true,
        warmup_batches,
        warmup_status,
        d_lcc,
        d_lcc_estimated,
        k_eff,
        actual_steps,
        halted_early,
        t_early,
        perturbation_center_node: Some(center_node),
        perturbation_edge_id: Some(target_edge),
        perturbation_endpoints: Some(endpoints),
        shared_node_count,
        delta_e_end: end.delta_e_shared,
        r_front_end: end.r_front,
        covered_ratio_end: end.covered_ratio,
        max_covered_ratio,
        mean_front_speed,
        early_front_speed,
        end_front_speed,
        total_disconnected_diff_edges,
        shared_edges_depleted_end: end.shared_edges_depleted,
        new_nodes_baseline_end: end.new_nodes_baseline,
        new_nodes_perturbed_end: end.new_nodes_perturbed,
        post_fork_edges_baseline_end: end.post_fork_edges_baseline,
        post_fork_edges_perturbed_end: end.post_fork_edges_perturbed,
        v_shared_boundary_degree_diff_end: end.v_shared_boundary_degree_diff,
        id_offset_impact_present,
        post_fork_divergence_present,
        exceeded_coverage_limit,
        exceeded_early_speed_limit,
        passed_hard_gate,
        curve,
    })
}

/// Builds a skipped report when warmup fails or no eligible perturbation edge exists.
#[must_use]
pub fn skipped_report(
    track: TrackKind,
    warmup_reached: bool,
    warmup_batches: u64,
    warmup_status: StepStatus,
    reason: String,
) -> ExperimentBReport {
    ExperimentBReport {
        executed: false,
        skip_reason: Some(reason),
        track,
        distance_basis: LightConeDistanceBasis::PreForkBaselineB0Shared,
        warmup_reached,
        warmup_batches,
        warmup_status,
        d_lcc: 0,
        d_lcc_estimated: false,
        k_eff: 0,
        actual_steps: 0,
        halted_early: false,
        t_early: 0,
        perturbation_center_node: None,
        perturbation_edge_id: None,
        perturbation_endpoints: None,
        shared_node_count: 0,
        delta_e_end: 0,
        r_front_end: 0,
        covered_ratio_end: 0.0,
        max_covered_ratio: 0.0,
        mean_front_speed: 0.0,
        early_front_speed: 0.0,
        end_front_speed: 0.0,
        total_disconnected_diff_edges: 0,
        shared_edges_depleted_end: false,
        new_nodes_baseline_end: 0,
        new_nodes_perturbed_end: 0,
        post_fork_edges_baseline_end: 0,
        post_fork_edges_perturbed_end: 0,
        v_shared_boundary_degree_diff_end: 0,
        id_offset_impact_present: false,
        post_fork_divergence_present: false,
        exceeded_coverage_limit: false,
        exceeded_early_speed_limit: false,
        passed_hard_gate: false,
        curve: Vec::new(),
    }
}

fn measure_shared_step(
    step: u64,
    baseline: hrs_core::UniverseView<'_>,
    perturbed: hrs_core::UniverseView<'_>,
    v_shared: &BTreeSet<NodeId>,
    dist_0: &BTreeMap<NodeId, u64>,
    baseline_status: StepStatus,
    perturbed_status: StepStatus,
) -> LightConeStepPoint {
    let SharedEdgeSnapshot {
        shared: shared_b,
        shared_count: shared_count_b,
        post_edges: post_edges_b,
        boundary_deg: boundary_b,
    } = collect_shared_edges(baseline, v_shared);
    let SharedEdgeSnapshot {
        shared: shared_p,
        shared_count: shared_count_p,
        post_edges: post_edges_p,
        boundary_deg: boundary_p,
    } = collect_shared_edges(perturbed, v_shared);

    let new_nodes_baseline = baseline
        .total_node_count()
        .saturating_sub(v_shared.len() as u64);
    let new_nodes_perturbed = perturbed
        .total_node_count()
        .saturating_sub(v_shared.len() as u64);

    let mut delta_e_shared = 0_u64;
    let mut r_front = 0_u64;
    let mut disconnected_diff_edges = 0_u64;

    let mut iter_b = shared_b.iter().peekable();
    let mut iter_p = shared_p.iter().peekable();
    loop {
        let diff_pair = match (iter_b.peek(), iter_p.peek()) {
            (Some(&(&(ub, vb), &cb)), Some(&(&(up, vp), &cp))) => match (ub, vb).cmp(&(up, vp)) {
                core::cmp::Ordering::Less => {
                    iter_b.next();
                    Some(((ub, vb), cb))
                }
                core::cmp::Ordering::Greater => {
                    iter_p.next();
                    Some(((up, vp), cp))
                }
                core::cmp::Ordering::Equal => {
                    iter_b.next();
                    iter_p.next();
                    let diff = cb.abs_diff(cp);
                    (diff > 0).then_some(((ub, vb), diff))
                }
            },
            (Some(&(&(ub, vb), &cb)), None) => {
                iter_b.next();
                Some(((ub, vb), cb))
            }
            (None, Some(&(&(up, vp), &cp))) => {
                iter_p.next();
                Some(((up, vp), cp))
            }
            (None, None) => None,
        };

        if let Some(((a, b), delta)) = diff_pair {
            delta_e_shared = delta_e_shared.saturating_add(delta);
            match (dist_0.get(&a), dist_0.get(&b)) {
                (Some(&da), Some(&db)) => {
                    let farthest = da.max(db);
                    if farthest > r_front {
                        r_front = farthest;
                    }
                }
                // Count edges with any endpoint disconnected from `{u*, v*}` in `B_0`
                // separately and exclude them from `r_front` to avoid `inf` / `NaN`.
                _ => {
                    disconnected_diff_edges = disconnected_diff_edges.saturating_add(delta);
                }
            }
        } else if iter_b.peek().is_none() && iter_p.peek().is_none() {
            break;
        }
    }

    let denom = shared_count_b.saturating_add(shared_count_p);
    let shared_edges_depleted = denom == 0;
    let covered_ratio = if denom == 0 {
        0.0
    } else {
        (delta_e_shared as f64 / denom as f64).clamp(0.0, 1.0)
    };
    let wavefront_speed = if step == 0 {
        0.0
    } else {
        r_front as f64 / step as f64
    };

    let mut v_shared_boundary_degree_diff = 0_u64;
    let mut ib = boundary_b.iter().peekable();
    let mut ip = boundary_p.iter().peekable();
    loop {
        match (ib.peek(), ip.peek()) {
            (Some(&(nb, cb)), Some(&(np, cp))) => match nb.cmp(np) {
                core::cmp::Ordering::Less => {
                    v_shared_boundary_degree_diff =
                        v_shared_boundary_degree_diff.saturating_add(*cb);
                    ib.next();
                }
                core::cmp::Ordering::Greater => {
                    v_shared_boundary_degree_diff =
                        v_shared_boundary_degree_diff.saturating_add(*cp);
                    ip.next();
                }
                core::cmp::Ordering::Equal => {
                    v_shared_boundary_degree_diff =
                        v_shared_boundary_degree_diff.saturating_add(cb.abs_diff(*cp));
                    ib.next();
                    ip.next();
                }
            },
            (Some(&(_, cb)), None) => {
                v_shared_boundary_degree_diff = v_shared_boundary_degree_diff.saturating_add(*cb);
                ib.next();
            }
            (None, Some(&(_, cp))) => {
                v_shared_boundary_degree_diff = v_shared_boundary_degree_diff.saturating_add(*cp);
                ip.next();
            }
            (None, None) => break,
        }
    }

    LightConeStepPoint {
        step,
        delta_e_shared,
        shared_edges_baseline: shared_count_b,
        shared_edges_perturbed: shared_count_p,
        shared_edges_depleted,
        covered_ratio,
        r_front,
        disconnected_diff_edges,
        wavefront_speed,
        new_nodes_baseline,
        new_nodes_perturbed,
        post_fork_edges_baseline: post_edges_b,
        post_fork_edges_perturbed: post_edges_p,
        v_shared_boundary_degree_diff,
        baseline_status,
        perturbed_status,
    }
}

struct SharedEdgeSnapshot {
    shared: BTreeMap<(NodeId, NodeId), u64>,
    shared_count: u64,
    post_edges: u64,
    boundary_deg: BTreeMap<NodeId, u64>,
}

fn collect_shared_edges(
    view: hrs_core::UniverseView<'_>,
    v_shared: &BTreeSet<NodeId>,
) -> SharedEdgeSnapshot {
    let mut shared: BTreeMap<(NodeId, NodeId), u64> = BTreeMap::new();
    let mut shared_count = 0_u64;
    let mut post_edges = 0_u64;
    let mut boundary_deg: BTreeMap<NodeId, u64> = BTreeMap::new();

    for edge in view.alive_edges() {
        let [u, v] = edge.endpoints;
        let u_in = v_shared.contains(&u);
        let v_in = v_shared.contains(&v);
        if u_in && v_in {
            let entry = shared.entry((u, v)).or_insert(0);
            *entry = entry.saturating_add(1);
            shared_count = shared_count.saturating_add(1);
        } else {
            post_edges = post_edges.saturating_add(1);
            if u_in {
                let entry = boundary_deg.entry(u).or_insert(0);
                *entry = entry.saturating_add(1);
            }
            if v_in && v != u {
                let entry = boundary_deg.entry(v).or_insert(0);
                *entry = entry.saturating_add(1);
            }
        }
    }

    SharedEdgeSnapshot {
        shared,
        shared_count,
        post_edges,
        boundary_deg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hrs_rules::{RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

    #[test]
    fn disconnected_diff_edges_are_counted_separately_without_polluting_r_front() {
        let rule = RuleSpec {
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
        .unwrap();
        let seed_b = SeedGraphSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("b".to_owned()),
            arity: 2,
            nodes: Some(vec![NodeId(0), NodeId(1), NodeId(2), NodeId(3)]),
            edges: vec![vec![NodeId(0), NodeId(1)], vec![NodeId(2), NodeId(3)]],
        }
        .validate()
        .unwrap();
        let seed_p = SeedGraphSpec {
            schema_version: SCHEMA_VERSION.to_owned(),
            name: Some("p".to_owned()),
            arity: 2,
            nodes: Some(vec![NodeId(0), NodeId(1), NodeId(2), NodeId(3)]),
            edges: vec![vec![NodeId(0), NodeId(1)], vec![NodeId(3), NodeId(2)]],
        }
        .validate()
        .unwrap();

        let u_b = Universe::new(rule.clone(), &seed_b, EngineConfig::default()).unwrap();
        let u_p = Universe::new(rule, &seed_p, EngineConfig::default()).unwrap();
        let v_shared: BTreeSet<NodeId> = [0, 1, 2, 3].into_iter().map(NodeId).collect();
        // Only nodes 0 and 1 are reachable from perturbation origin in B_0; 2 and 3 are disconnected.
        let dist_0: BTreeMap<NodeId, u64> = [(NodeId(0), 0), (NodeId(1), 0)].into_iter().collect();

        let pt = measure_shared_step(
            1,
            u_b.view(),
            u_p.view(),
            &v_shared,
            &dist_0,
            StepStatus::Active,
            StepStatus::Active,
        );
        assert_eq!(pt.delta_e_shared, 2);
        assert_eq!(pt.disconnected_diff_edges, 2);
        assert_eq!(pt.r_front, 0);
        assert!(pt.covered_ratio.is_finite());
        assert!(pt.wavefront_speed.is_finite());
    }
}
