use std::collections::{BTreeMap, BTreeSet};

use hrs_core::SplitMix64;
use hrs_rules::{CompiledRule, RuleSpec, SCHEMA_VERSION, VarId};
use serde::{Deserialize, Serialize};

use crate::canonical::{
    BinaryRuleTemplate, canonicalize_lhs, canonicalize_rule, canonicalize_rule_spec,
    check_candidate_filter, format_lhs_shape_id, has_duplicate_edge,
    is_lhs_valid_and_weakly_connected, template_to_rule_spec,
};
use crate::config::{CandidateFilterConfig, PoolStage, SearchConfig};
use crate::error::SearchError;

/// Canonical weakly connected LHS topology shape produced by parameterized enumeration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalLhsShape {
    pub shape_id: String,
    pub var_count: u32,
    pub edges: Vec<[u32; 2]>,
}

/// One deduplicated candidate rule emitted by a signature pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumeratedCandidate {
    pub canonical_key: String,
    pub rule_spec: RuleSpec,
    pub compiled_rule: CompiledRule,
    pub pool_stage: PoolStage,
    pub pool_label: String,
    pub lhs_shape_id: String,
}

/// Stage 0 enumeration and deduplication summary for one pool (serializable).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolStage0Summary {
    pub pool_stage: PoolStage,
    pub pool_label: String,
    pub filter_used: CandidateFilterConfig,
    pub lhs_shape_count: u64,
    pub raw_generated: u64,
    pub filtered_out: BTreeMap<String, u64>,
    pub dedup_eliminated: u64,
    pub unique_emitted: u64,
    pub capped_by_max_rules_per_pool: bool,
}

/// Full output of enumerating one pool.
#[derive(Debug, Clone)]
pub struct PoolEnumerationOutput {
    pub summary: PoolStage0Summary,
    pub candidates: Vec<EnumeratedCandidate>,
}

/// Parameterically enumerates all canonical weakly connected directed LHS shapes
/// with exactly `edge_count` binary edges (`S_n × Z_2` deduplicated, multiset-preserving).
#[must_use]
pub fn enumerate_canonical_lhs_shapes(
    edge_count: usize,
    allow_self_loops: bool,
    allow_dup_edges: bool,
) -> Vec<CanonicalLhsShape> {
    if edge_count == 0 {
        return Vec::new();
    }
    let min_v: u32 = if allow_self_loops { 1 } else { 2 };
    let max_v: u32 = (edge_count as u32).saturating_add(1);
    let mut seen: BTreeSet<(u32, Vec<[u32; 2]>)> = BTreeSet::new();
    let mut cur = Vec::with_capacity(edge_count);

    for n in min_v..=max_v {
        let domain = build_edge_domain(n, allow_self_loops);
        if !allow_dup_edges && domain.len() < edge_count {
            continue;
        }
        cur.clear();
        enumerate_lhs_combos(
            &domain,
            edge_count,
            0,
            allow_dup_edges,
            n,
            &mut cur,
            &mut seen,
        );
    }

    seen.into_iter()
        .map(|(var_count, edges)| CanonicalLhsShape {
            shape_id: format_lhs_shape_id(var_count, &edges),
            var_count,
            edges,
        })
        .collect()
}

fn enumerate_lhs_combos(
    domain: &[[u32; 2]],
    target: usize,
    start: usize,
    allow_dup: bool,
    n: u32,
    cur: &mut Vec<[u32; 2]>,
    seen: &mut BTreeSet<(u32, Vec<[u32; 2]>)>,
) {
    if cur.len() == target {
        if is_lhs_valid_and_weakly_connected(n, cur) {
            let canon = canonicalize_lhs(n, cur);
            seen.insert((n, canon));
        }
        return;
    }
    let remaining = target - cur.len();
    for idx in start..domain.len() {
        if !allow_dup && domain.len() - idx < remaining {
            break;
        }
        cur.push(domain[idx]);
        let next_start = if allow_dup { idx } else { idx + 1 };
        enumerate_lhs_combos(domain, target, next_start, allow_dup, n, cur, seen);
        cur.pop();
    }
}

/// Generates the fixed `wolfram-2to4-injective` benchmark control rule while preserving
/// its exact Phase 1.1/1.2 declaration order and registering its canonical key in `seen_keys`.
pub fn build_expanding_benchmark_2to4(
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let spec = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("wolfram-2to4-injective".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
        rhs: vec![
            vec![VarId(0), VarId(2)],
            vec![VarId(0), VarId(3)],
            vec![VarId(1), VarId(3)],
            vec![VarId(2), VarId(3)],
        ],
    };
    let compiled = CompiledRule::try_from(spec.clone())?;
    let canon = canonicalize_rule_spec(&spec)?;
    let lhs_shape_id = format_lhs_shape_id(canon.template.lhs_var_count, &canon.template.lhs);
    let key = canon.key.0;
    let is_new = seen_keys.insert(key.clone());

    let mut candidates = Vec::new();
    let dedup_eliminated = if is_new {
        candidates.push(EnumeratedCandidate {
            canonical_key: key,
            rule_spec: spec,
            compiled_rule: compiled,
            pool_stage: PoolStage::BenchmarkControl,
            pool_label: "expanding_benchmark_2to4".to_owned(),
            lhs_shape_id,
        });
        0
    } else {
        1
    };

    Ok(PoolEnumerationOutput {
        summary: PoolStage0Summary {
            pool_stage: PoolStage::BenchmarkControl,
            pool_label: "expanding_benchmark_2to4".to_owned(),
            filter_used: CandidateFilterConfig::strict_first_round(),
            lhs_shape_count: 1,
            raw_generated: 1,
            filtered_out: BTreeMap::new(),
            dedup_eliminated,
            unique_emitted: candidates.len() as u64,
            capped_by_max_rules_per_pool: false,
        },
        candidates,
    })
}

/// Enumerates Bounded-Expanding Primary pool: `2 -> 3` with exactly `1` new node used in `>= 1` RHS edge.
pub fn enumerate_expanding_primary_2to3(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    enumerate_exhaustive_pool(
        PoolStage::Primary,
        "expanding_primary_2to3",
        2,
        3,
        1,
        config.filter,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Bounded-Expanding Fallback1 pool: loopless/no-dup/RHS-connected `2 -> 4` (1 new node).
pub fn enumerate_expanding_fallback1_2to4(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let filter = CandidateFilterConfig {
        injective: config.filter.injective,
        allow_self_loops: false,
        allow_duplicate_lhs_edges: false,
        allow_duplicate_rhs_edges: false,
        require_rhs_weakly_connected: true,
        require_all_new_vars_used: true,
    };
    enumerate_exhaustive_pool(
        PoolStage::Fallback1,
        "expanding_fallback1_2to4",
        2,
        4,
        1,
        filter,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Bounded-Expanding Fallback2 pool: stratified `3 -> 4` (1 new node).
pub fn enumerate_expanding_fallback2_3to4(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let budget = apply_pool_cap(
        config.budgets.expanding_fallback2_3to4_samples,
        config.budgets.max_rules_per_pool,
    );
    let seed = config.sampling_seed ^ 0x0000_0000_0000_3401;
    enumerate_stratified_pool(
        PoolStage::Fallback2,
        "expanding_fallback2_3to4_stratified",
        3,
        4,
        1,
        config.filter,
        budget,
        false,
        seed,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Conservative Baseline Control pool: exhaustive `2 -> 2` (0 new nodes).
pub fn enumerate_conservative_baseline_2to2(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    enumerate_exhaustive_pool(
        PoolStage::BaselineControl,
        "conservative_baseline_2to2",
        2,
        2,
        0,
        config.filter,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Conservative Primary pool: exhaustive `3 -> 3` across all canonical 3-edge LHS shapes.
pub fn enumerate_conservative_primary_3to3(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    enumerate_exhaustive_pool(
        PoolStage::Primary,
        "conservative_primary_3to3",
        3,
        3,
        0,
        config.filter,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Conservative Fallback1a: relaxed `injective = false` `3 -> 3` exhaustive pool.
pub fn enumerate_conservative_fallback1a_non_injective(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let filter = CandidateFilterConfig {
        injective: false,
        ..config.filter
    };
    enumerate_exhaustive_pool(
        PoolStage::Fallback1,
        "conservative_fallback1a_non_injective",
        3,
        3,
        0,
        filter,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Conservative Fallback1b: relaxed `allow_duplicate_rhs_edges = true` `3 -> 3`
/// stratified pool focusing strictly on templates containing genuine duplicate RHS edges.
pub fn enumerate_conservative_fallback1b_rhs_multiedge(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let filter = CandidateFilterConfig {
        allow_duplicate_rhs_edges: true,
        ..config.filter
    };
    let budget = apply_pool_cap(
        config
            .budgets
            .conservative_fallback1_relaxed_multiedge_samples,
        config.budgets.max_rules_per_pool,
    );
    let seed = config.sampling_seed ^ 0x0000_0000_0000_331b;
    enumerate_stratified_pool(
        PoolStage::Fallback1,
        "conservative_fallback1b_rhs_multiedge",
        3,
        3,
        0,
        filter,
        budget,
        true,
        seed,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Enumerates Conservative Fallback2 pool: stratified `4 -> 4` (0 new nodes).
pub fn enumerate_conservative_fallback2_4to4(
    config: &SearchConfig,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let budget = apply_pool_cap(
        config.budgets.conservative_fallback2_4to4_samples,
        config.budgets.max_rules_per_pool,
    );
    let seed = config.sampling_seed ^ 0x0000_0000_0000_4402;
    enumerate_stratified_pool(
        PoolStage::Fallback2,
        "conservative_fallback2_4to4_stratified",
        4,
        4,
        0,
        config.filter,
        budget,
        false,
        seed,
        config.budgets.max_rules_per_pool,
        seen_keys,
    )
}

/// Helper verifying every canonical 3-edge LHS shape matches at least one seed in a slice.
/// Used by unit tests and coverage audits.
#[must_use]
pub fn missing_3edge_lhs_shapes_for_seeds(seeds: &[hrs_rules::CompiledSeedGraph]) -> Vec<String> {
    let shapes = enumerate_canonical_lhs_shapes(3, false, false);
    let mut missing = Vec::new();
    for shape in shapes {
        let rule = template_to_rule_spec(
            &BinaryRuleTemplate {
                injective: true,
                lhs_var_count: shape.var_count,
                new_var_count: 0,
                lhs: shape.edges.clone(),
                rhs: shape.edges.clone(),
            },
            Some("lhs-probe".to_owned()),
        )
        .validate()
        .expect("canonical LHS shape must form a valid rule");
        let matched = seeds.iter().any(|seed| {
            let mut u = match hrs_core::Universe::new(
                rule.clone(),
                seed,
                hrs_core::EngineConfig::default(),
            ) {
                Ok(u) => u,
                Err(_) => return false,
            };
            u.step_batch().events_applied > 0
        });
        if !matched {
            missing.push(shape.shape_id);
        }
    }
    missing
}

#[allow(clippy::too_many_arguments)]
fn enumerate_exhaustive_pool(
    pool_stage: PoolStage,
    pool_label: &str,
    lhs_edge_count: usize,
    rhs_edge_count: usize,
    new_var_count: u32,
    filter: CandidateFilterConfig,
    max_rules_per_pool: Option<u64>,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let lhs_shapes = enumerate_canonical_lhs_shapes(
        lhs_edge_count,
        filter.allow_self_loops,
        filter.allow_duplicate_lhs_edges,
    );
    let mut raw_generated = 0_u64;
    let mut filtered_out: BTreeMap<String, u64> = BTreeMap::new();
    let mut dedup_eliminated = 0_u64;
    let mut collected: BTreeMap<String, EnumeratedCandidate> = BTreeMap::new();
    let mut rhs_cur = Vec::with_capacity(rhs_edge_count);

    for shape in &lhs_shapes {
        let total_vars = shape.var_count.saturating_add(new_var_count);
        let rhs_domain = build_edge_domain(total_vars, filter.allow_self_loops);
        if !filter.allow_duplicate_rhs_edges && rhs_domain.len() < rhs_edge_count {
            continue;
        }
        rhs_cur.clear();
        visit_rhs_combos(
            &rhs_domain,
            rhs_edge_count,
            0,
            filter.allow_duplicate_rhs_edges,
            &mut rhs_cur,
            &mut |rhs_edges| {
                raw_generated = raw_generated.saturating_add(1);
                let tpl = BinaryRuleTemplate {
                    injective: filter.injective,
                    lhs_var_count: shape.var_count,
                    new_var_count,
                    lhs: shape.edges.clone(),
                    rhs: rhs_edges.to_vec(),
                };
                if let Err(reason) = check_candidate_filter(&tpl, &filter) {
                    *filtered_out.entry(reason.as_str().to_owned()).or_insert(0) += 1;
                    return Ok(());
                }
                let canon = canonicalize_rule(&tpl);
                if seen_keys.contains(&canon.key.0) {
                    dedup_eliminated = dedup_eliminated.saturating_add(1);
                    return Ok(());
                }
                seen_keys.insert(canon.key.0.clone());
                let spec = template_to_rule_spec(&canon.template, Some(canon.key.0.clone()));
                let compiled = CompiledRule::try_from(spec.clone())?;
                collected.insert(
                    canon.key.0.clone(),
                    EnumeratedCandidate {
                        canonical_key: canon.key.0,
                        rule_spec: spec,
                        compiled_rule: compiled,
                        pool_stage,
                        pool_label: pool_label.to_owned(),
                        lhs_shape_id: shape.shape_id.clone(),
                    },
                );
                Ok(())
            },
        )?;
    }

    let mut candidates: Vec<EnumeratedCandidate> = collected.into_values().collect();
    let mut capped = false;
    if let Some(cap) = max_rules_per_pool
        && (candidates.len() as u64) > cap
    {
        candidates.truncate(cap as usize);
        capped = true;
    }

    Ok(PoolEnumerationOutput {
        summary: PoolStage0Summary {
            pool_stage,
            pool_label: pool_label.to_owned(),
            filter_used: filter,
            lhs_shape_count: lhs_shapes.len() as u64,
            raw_generated,
            filtered_out,
            dedup_eliminated,
            unique_emitted: candidates.len() as u64,
            capped_by_max_rules_per_pool: capped,
        },
        candidates,
    })
}

#[allow(clippy::too_many_arguments)]
fn enumerate_stratified_pool(
    pool_stage: PoolStage,
    pool_label: &str,
    lhs_edge_count: usize,
    rhs_edge_count: usize,
    new_var_count: u32,
    filter: CandidateFilterConfig,
    budget: u64,
    require_dup_rhs: bool,
    sampling_seed: u64,
    max_rules_per_pool: Option<u64>,
    seen_keys: &mut BTreeSet<String>,
) -> Result<PoolEnumerationOutput, SearchError> {
    let lhs_shapes = enumerate_canonical_lhs_shapes(
        lhs_edge_count,
        filter.allow_self_loops,
        filter.allow_duplicate_lhs_edges,
    );
    let mut raw_generated = 0_u64;
    let mut filtered_out: BTreeMap<String, u64> = BTreeMap::new();
    let mut dedup_eliminated = 0_u64;
    let mut collected: BTreeMap<String, EnumeratedCandidate> = BTreeMap::new();

    if lhs_shapes.is_empty() || budget == 0 {
        return Ok(PoolEnumerationOutput {
            summary: PoolStage0Summary {
                pool_stage,
                pool_label: pool_label.to_owned(),
                filter_used: filter,
                lhs_shape_count: lhs_shapes.len() as u64,
                raw_generated: 0,
                filtered_out,
                dedup_eliminated: 0,
                unique_emitted: 0,
                capped_by_max_rules_per_pool: max_rules_per_pool.is_some(),
            },
            candidates: Vec::new(),
        });
    }

    let mut rng = SplitMix64::new(sampling_seed);
    let n_strata = lhs_shapes.len() as u64;
    let base_quota = budget / n_strata;
    let remainder = budget % n_strata;

    let mut leftovers: Vec<Vec<EnumeratedCandidate>> = Vec::with_capacity(lhs_shapes.len());

    for (stratum_idx, shape) in lhs_shapes.iter().enumerate() {
        let quota = base_quota + u64::from((stratum_idx as u64) < remainder);
        let total_vars = shape.var_count.saturating_add(new_var_count);
        let rhs_domain = build_edge_domain(total_vars, filter.allow_self_loops);
        if !filter.allow_duplicate_rhs_edges && rhs_domain.len() < rhs_edge_count {
            leftovers.push(Vec::new());
            continue;
        }

        let total_combos = count_combinations(
            rhs_domain.len(),
            rhs_edge_count,
            filter.allow_duplicate_rhs_edges,
        );

        let mut stratum_candidates: Vec<EnumeratedCandidate> = Vec::new();
        if total_combos <= 1_000 {
            let mut rhs_cur = Vec::with_capacity(rhs_edge_count);
            let mut local_map: BTreeMap<String, EnumeratedCandidate> = BTreeMap::new();
            visit_rhs_combos(
                &rhs_domain,
                rhs_edge_count,
                0,
                filter.allow_duplicate_rhs_edges,
                &mut rhs_cur,
                &mut |rhs_edges| {
                    raw_generated = raw_generated.saturating_add(1);
                    if require_dup_rhs && !has_duplicate_edge(rhs_edges) {
                        *filtered_out
                            .entry("missing_required_duplicate_rhs".to_owned())
                            .or_insert(0) += 1;
                        return Ok(());
                    }
                    let tpl = BinaryRuleTemplate {
                        injective: filter.injective,
                        lhs_var_count: shape.var_count,
                        new_var_count,
                        lhs: shape.edges.clone(),
                        rhs: rhs_edges.to_vec(),
                    };
                    if let Err(reason) = check_candidate_filter(&tpl, &filter) {
                        *filtered_out.entry(reason.as_str().to_owned()).or_insert(0) += 1;
                        return Ok(());
                    }
                    let canon = canonicalize_rule(&tpl);
                    if seen_keys.contains(&canon.key.0) || local_map.contains_key(&canon.key.0) {
                        dedup_eliminated = dedup_eliminated.saturating_add(1);
                        return Ok(());
                    }
                    let spec = template_to_rule_spec(&canon.template, Some(canon.key.0.clone()));
                    let compiled = CompiledRule::try_from(spec.clone())?;
                    local_map.insert(
                        canon.key.0.clone(),
                        EnumeratedCandidate {
                            canonical_key: canon.key.0,
                            rule_spec: spec,
                            compiled_rule: compiled,
                            pool_stage,
                            pool_label: pool_label.to_owned(),
                            lhs_shape_id: shape.shape_id.clone(),
                        },
                    );
                    Ok(())
                },
            )?;
            let mut pool: Vec<EnumeratedCandidate> = local_map.into_values().collect();
            rng.shuffle(&mut pool);
            let take = (quota as usize).min(pool.len());
            for cand in pool.drain(..take) {
                seen_keys.insert(cand.canonical_key.clone());
                collected.insert(cand.canonical_key.clone(), cand);
            }
            stratum_candidates = pool;
        } else {
            // Deterministic random combination sampling for large strata (e.g. n=5, C(20,4)=4845).
            let target_pool = quota.saturating_add(base_quota.max(4)).min(budget);
            let max_attempts = target_pool.saturating_mul(64).max(2_000);
            let mut local_seen = BTreeSet::new();
            let mut taken_this_stratum = 0_u64;
            let mut picked_indices = Vec::with_capacity(rhs_edge_count);
            let mut rhs_edges = Vec::with_capacity(rhs_edge_count);

            for _ in 0..max_attempts {
                if (local_seen.len() as u64) >= target_pool {
                    break;
                }
                raw_generated = raw_generated.saturating_add(1);
                draw_combo_indices(
                    &mut rng,
                    rhs_domain.len() as u64,
                    rhs_edge_count,
                    filter.allow_duplicate_rhs_edges,
                    &mut picked_indices,
                );
                rhs_edges.clear();
                for &idx in &picked_indices {
                    rhs_edges.push(rhs_domain[idx as usize]);
                }
                if require_dup_rhs && !has_duplicate_edge(&rhs_edges) {
                    *filtered_out
                        .entry("missing_required_duplicate_rhs".to_owned())
                        .or_insert(0) += 1;
                    continue;
                }
                let tpl = BinaryRuleTemplate {
                    injective: filter.injective,
                    lhs_var_count: shape.var_count,
                    new_var_count,
                    lhs: shape.edges.clone(),
                    rhs: rhs_edges.clone(),
                };
                if let Err(reason) = check_candidate_filter(&tpl, &filter) {
                    *filtered_out.entry(reason.as_str().to_owned()).or_insert(0) += 1;
                    continue;
                }
                let canon = canonicalize_rule(&tpl);
                if seen_keys.contains(&canon.key.0) || !local_seen.insert(canon.key.0.clone()) {
                    dedup_eliminated = dedup_eliminated.saturating_add(1);
                    continue;
                }
                let spec = template_to_rule_spec(&canon.template, Some(canon.key.0.clone()));
                let compiled = CompiledRule::try_from(spec.clone())?;
                let cand = EnumeratedCandidate {
                    canonical_key: canon.key.0,
                    rule_spec: spec,
                    compiled_rule: compiled,
                    pool_stage,
                    pool_label: pool_label.to_owned(),
                    lhs_shape_id: shape.shape_id.clone(),
                };
                if taken_this_stratum < quota && !collected.contains_key(&cand.canonical_key) {
                    seen_keys.insert(cand.canonical_key.clone());
                    collected.insert(cand.canonical_key.clone(), cand);
                    taken_this_stratum = taken_this_stratum.saturating_add(1);
                } else {
                    stratum_candidates.push(cand);
                }
            }
            leftovers.push(stratum_candidates);
            continue;
        }
        leftovers.push(stratum_candidates);
    }

    // Deterministic round-robin refill from leftovers if any stratum was smaller than its quota.
    let mut cursor = 0_usize;
    let mut positions = vec![0_usize; leftovers.len()];
    while (collected.len() as u64) < budget {
        let mut progressed = false;
        for _ in 0..leftovers.len() {
            if (collected.len() as u64) >= budget {
                break;
            }
            let idx = cursor % leftovers.len();
            cursor += 1;
            let pos = positions[idx];
            if pos < leftovers[idx].len() {
                positions[idx] = pos + 1;
                let cand = leftovers[idx][pos].clone();
                if seen_keys.insert(cand.canonical_key.clone()) {
                    collected.insert(cand.canonical_key.clone(), cand);
                    progressed = true;
                } else {
                    dedup_eliminated = dedup_eliminated.saturating_add(1);
                }
            }
        }
        if !progressed {
            break;
        }
    }

    let mut candidates: Vec<EnumeratedCandidate> = collected.into_values().collect();
    let capped = max_rules_per_pool.is_some_and(|cap| (candidates.len() as u64) >= cap);
    if let Some(cap) = max_rules_per_pool
        && (candidates.len() as u64) > cap
    {
        candidates.truncate(cap as usize);
    }

    Ok(PoolEnumerationOutput {
        summary: PoolStage0Summary {
            pool_stage,
            pool_label: pool_label.to_owned(),
            filter_used: filter,
            lhs_shape_count: lhs_shapes.len() as u64,
            raw_generated,
            filtered_out,
            dedup_eliminated,
            unique_emitted: candidates.len() as u64,
            capped_by_max_rules_per_pool: capped,
        },
        candidates,
    })
}

fn build_edge_domain(var_count: u32, allow_self_loops: bool) -> Vec<[u32; 2]> {
    let mut domain = Vec::new();
    for u in 0..var_count {
        for v in 0..var_count {
            if !allow_self_loops && u == v {
                continue;
            }
            domain.push([u, v]);
        }
    }
    domain
}

fn visit_rhs_combos<F>(
    domain: &[[u32; 2]],
    target: usize,
    start: usize,
    allow_dup: bool,
    cur: &mut Vec<[u32; 2]>,
    visitor: &mut F,
) -> Result<(), SearchError>
where
    F: FnMut(&[[u32; 2]]) -> Result<(), SearchError>,
{
    if cur.len() == target {
        return visitor(cur);
    }
    let remaining = target - cur.len();
    for idx in start..domain.len() {
        if !allow_dup && domain.len() - idx < remaining {
            break;
        }
        cur.push(domain[idx]);
        let next_start = if allow_dup { idx } else { idx + 1 };
        visit_rhs_combos(domain, target, next_start, allow_dup, cur, visitor)?;
        cur.pop();
    }
    Ok(())
}

fn draw_combo_indices(
    rng: &mut SplitMix64,
    domain_len: u64,
    count: usize,
    allow_dup: bool,
    out: &mut Vec<u64>,
) {
    out.clear();
    if allow_dup {
        for _ in 0..count {
            out.push(rng.next_bounded_u64(domain_len));
        }
        out.sort_unstable();
    } else {
        while out.len() < count {
            let pick = rng.next_bounded_u64(domain_len);
            if !out.contains(&pick) {
                out.push(pick);
            }
        }
        out.sort_unstable();
    }
}

fn count_combinations(n: usize, r: usize, with_replacement: bool) -> u64 {
    if r == 0 {
        return 1;
    }
    if !with_replacement && r > n {
        return 0;
    }
    let eff_n = if with_replacement {
        (n + r - 1) as u128
    } else {
        n as u128
    };
    let eff_r = (r as u128).min(eff_n - (r as u128));
    let mut num = 1_u128;
    for i in 1..=eff_r {
        num = num.saturating_mul(eff_n - eff_r + i) / i;
        if num > u64::MAX as u128 {
            return u64::MAX;
        }
    }
    num as u64
}

fn apply_pool_cap(default_budget: u64, max_rules_per_pool: Option<u64>) -> u64 {
    match max_rules_per_pool {
        Some(cap) => default_budget.min(cap),
        None => default_budget,
    }
}
