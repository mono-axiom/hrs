use std::collections::BTreeMap;

use hrs_core::RetentionMode;
use hrs_metrics::{
    ScoringConfig, Stage2Scores, TrackKind, run_experiment_suite, score_active_balance,
    score_causal_stability_bonus, trapezoid,
};
use hrs_rules::{RuleSpec, SeedGraphSpec};
use serde::{Deserialize, Serialize};

use crate::config::{MultiSeedGatePolicy, PoolStage, SearchConfig};
use crate::error::{SearchError, ensure_finite, ensure_opt_finite, norm_zero};
use crate::parallel::map_deterministic;
use crate::seeds::{ReverseClosureKind, StandardSeed};
use crate::stage1::{Stage1RuleVerdict, Stage1SeedOutcome};

/// Fixed-order aggregate summary (`mean`, `min`, `median`) across passing applicable seeds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AggregateStats {
    pub mean: f64,
    pub min: f64,
    pub median: f64,
}

/// Fixed-order aggregate summary for optional metrics (Experiment A `d_eff`, `r_squared`).
///
/// Never skips serialization of `None` so JSON emits literal `null` when `< 3` valid
/// radii were observed (`verification-thresholds-scoring`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AggregateOptStats {
    pub valid_count: u64,
    pub mean: Option<f64>,
    pub min: Option<f64>,
    pub median: Option<f64>,
}

/// Normalized Stage 2 sub-score aggregates (`[0.0, 1.0]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SubScoreAggregates {
    pub active_balance: AggregateStats,
    pub defect_persistence: AggregateStats,
    pub light_cone_locality: AggregateStats,
    pub manifold_geometry_bonus: AggregateStats,
    pub causal_stability_bonus: AggregateStats,
}

/// Raw metric snapshot recorded for one Stage 2 seed evaluation (supports exact offline re-ranking).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SeedRawMetrics {
    pub mean_active_saturation: f64,
    pub longest_defect_life: u64,
    pub stable_defect_count: u64,
    pub exp_b_executed: bool,
    pub exp_b_passed_hard_gate: bool,
    pub delta_e_end: u64,
    pub r_front_end: u64,
    pub covered_ratio_end: f64,
    pub mean_front_speed: f64,
    /// Explicit JSON `null` when Experiment A had `< min_valid_points`.
    pub d_eff: Option<f64>,
    /// Explicit JSON `null` when Experiment A had `< min_valid_points`.
    pub r_squared: Option<f64>,
    pub lcc_ratio: f64,
    pub tvd_mean: f64,
    pub final_active_node_ratio: f64,
    pub min_active_node_ratio: f64,
}

/// Aggregated raw metric statistics across hard-gate-passing applicable seeds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RawMetricAggregates {
    pub mean_active_saturation: AggregateStats,
    pub longest_defect_life: AggregateStats,
    pub stable_defect_count: AggregateStats,
    pub covered_ratio_end: AggregateStats,
    pub mean_front_speed: AggregateStats,
    pub delta_e_end: AggregateStats,
    pub r_front_end: AggregateStats,
    pub d_eff: AggregateOptStats,
    pub r_squared: AggregateOptStats,
    pub lcc_ratio: AggregateStats,
    pub tvd_mean: AggregateStats,
    pub final_active_node_ratio: AggregateStats,
    pub min_active_node_ratio: AggregateStats,
}

/// Per-seed record retained for ALL applicable seeds (including Stage 1/2 failures under
/// `AnyApplicable`, with explicit `failure_reason`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeedEvalSummary {
    pub seed_name: String,
    pub reverse_closure: ReverseClosureKind,
    pub stage1_passed: bool,
    pub stage2_executed: bool,
    pub passed_hard_gate: bool,
    pub experiment_b_passed: bool,
    pub experiment_d_passed: bool,
    pub failure_reason: Option<String>,
    pub scores: Option<Stage2Scores>,
    pub raw_metrics: Option<SeedRawMetrics>,
    pub causal_logic_candidate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_state_hash_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_wl_hash_hex: Option<String>,
}

/// Ranked candidate rule that passed both Stage 1 and Stage 2 hard gates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedRuleResult {
    pub rank: u64,
    pub rule_id: String,
    pub name: String,
    pub track: TrackKind,
    pub pool_stage: PoolStage,
    pub pool_label: String,
    pub lhs_shape_id: String,
    pub canonical_rule_key: String,
    pub covers_reverse_dual: bool,
    pub rule: RuleSpec,
    pub recommended_seed_name: String,
    pub recommended_seed: SeedGraphSpec,
    pub applicable_seed_count: u64,
    pub passed_seed_count: u64,
    pub no_initial_match_seed_count: u64,
    pub causal_logic_candidate: bool,
    pub causal_logic_seed_count: u64,
    pub causal_logic_seeds: Vec<String>,
    pub total_score_stats: AggregateStats,
    pub sub_scores: SubScoreAggregates,
    pub raw_metrics: RawMetricAggregates,
    /// Retains ALL applicable seeds (including failed seeds and their failure reasons).
    pub per_seed_summaries: Vec<SeedEvalSummary>,
}

/// Serializable Stage 2 evaluation summary for one pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolStage2Summary {
    pub rules_entered: u64,
    pub rules_passed_hard_gates: u64,
    pub rules_failed_hard_gates: u64,
    pub causal_logic_candidates: u64,
    pub rule_failure_distribution: BTreeMap<String, u64>,
}

/// Evaluates all Stage 1 surviving rules through Experiments A–D and 3-seed `causal_drift_test`
/// using deterministic flattened `(survivor, seed)` parallelism.
pub fn run_stage2_pool(
    verdicts: &[Stage1RuleVerdict],
    seeds: &[StandardSeed],
    track: TrackKind,
    config: &SearchConfig,
) -> Result<(PoolStage2Summary, Vec<RankedRuleResult>), SearchError> {
    let survivors: Vec<&Stage1RuleVerdict> =
        verdicts.iter().filter(|v| v.advances_to_stage2).collect();

    let mut work_items: Vec<(usize, usize)> = Vec::new();
    for (sv_idx, verdict) in survivors.iter().enumerate() {
        for (s_idx, (_, s1_outcome)) in verdict.per_seed.iter().enumerate() {
            if matches!(s1_outcome, Stage1SeedOutcome::Passed { .. }) {
                work_items.push((sv_idx, s_idx));
            }
        }
    }

    let dispatch_order: Vec<usize> = (0..work_items.len()).rev().collect();
    let mut flat_reports: Vec<Result<hrs_metrics::ExperimentSuiteReport, SearchError>> =
        map_deterministic(&dispatch_order, config.worker_threads, |&item_idx| {
            let (sv_idx, s_idx) = work_items[item_idx];
            let report = run_experiment_suite(
                &survivors[sv_idx].candidate.compiled_rule,
                &seeds[s_idx].compiled,
                track,
                config.limits,
                RetentionMode::MetricsOnly,
                &config.metrics,
            )?;
            Ok(report)
        });
    flat_reports.reverse();

    let mut report_map: BTreeMap<(usize, usize), hrs_metrics::ExperimentSuiteReport> =
        BTreeMap::new();
    for (&key, res) in work_items.iter().zip(flat_reports) {
        report_map.insert(key, res?);
    }

    let mut passed_rules = Vec::new();
    let mut failure_dist: BTreeMap<String, u64> = BTreeMap::new();
    let mut failed_count = 0_u64;
    let mut clc_count = 0_u64;

    for (sv_idx, verdict) in survivors.iter().enumerate() {
        match evaluate_single_rule(sv_idx, verdict, seeds, track, config, &mut report_map)? {
            Stage2RuleOutcome::Passed(ranked) => {
                if ranked.causal_logic_candidate {
                    clc_count = clc_count.saturating_add(1);
                }
                passed_rules.push(*ranked);
            }
            Stage2RuleOutcome::Failed { failure_key } => {
                failed_count = failed_count.saturating_add(1);
                *failure_dist.entry(failure_key.to_owned()).or_insert(0) += 1;
            }
        }
    }

    sort_and_assign_ranks(&mut passed_rules);

    let summary = PoolStage2Summary {
        rules_entered: survivors.len() as u64,
        rules_passed_hard_gates: passed_rules.len() as u64,
        rules_failed_hard_gates: failed_count,
        causal_logic_candidates: clc_count,
        rule_failure_distribution: failure_dist,
    };

    Ok((summary, passed_rules))
}

/// Strictly sorts rules by `(total_score_stats.mean desc, canonical_rule_key asc)`
/// using deterministic IEEE-754 `total_cmp` and assigns 1-based ranks.
pub fn sort_and_assign_ranks(rules: &mut [RankedRuleResult]) {
    rules.sort_by(|a, b| {
        b.total_score_stats
            .mean
            .total_cmp(&a.total_score_stats.mean)
            .then_with(|| a.canonical_rule_key.cmp(&b.canonical_rule_key))
    });
    for (idx, rule) in rules.iter_mut().enumerate() {
        rule.rank = (idx as u64).saturating_add(1);
    }
}

/// Recomputes scores and `causal_logic_candidate` for a single ranked rule from its
/// saved `per_seed_summaries` raw metrics under an arbitrary [`ScoringConfig`].
pub fn recompute_ranked_rule_scores(
    original: &RankedRuleResult,
    scoring: &ScoringConfig,
) -> Result<RankedRuleResult, SearchError> {
    let mut updated_seeds = Vec::with_capacity(original.per_seed_summaries.len());
    let mut passing_indices = Vec::new();
    let mut clc_seeds = Vec::new();

    for (idx, seed_sum) in original.per_seed_summaries.iter().enumerate() {
        let mut cloned = seed_sum.clone();
        if cloned.stage2_executed
            && let Some(raw) = cloned.raw_metrics
        {
            let scores = recompute_seed_scores(raw, scoring)?;
            let clc = recompute_seed_clc(raw, scoring);
            cloned.scores = Some(scores);
            cloned.causal_logic_candidate = clc;
            if cloned.passed_hard_gate {
                passing_indices.push(idx);
                if clc {
                    clc_seeds.push(cloned.seed_name.clone());
                }
            }
        }
        updated_seeds.push(cloned);
    }

    if passing_indices.is_empty() {
        return Ok(original.clone());
    }

    let (total_score_stats, sub_scores, raw_metrics, best_seed_name) =
        aggregate_passing_seeds(&updated_seeds, &passing_indices)?;
    let _ = best_seed_name;

    Ok(RankedRuleResult {
        rank: original.rank,
        rule_id: original.rule_id.clone(),
        name: original.name.clone(),
        track: original.track,
        pool_stage: original.pool_stage,
        pool_label: original.pool_label.clone(),
        lhs_shape_id: original.lhs_shape_id.clone(),
        canonical_rule_key: original.canonical_rule_key.clone(),
        covers_reverse_dual: original.covers_reverse_dual,
        rule: original.rule.clone(),
        recommended_seed_name: original.recommended_seed_name.clone(),
        recommended_seed: original.recommended_seed.clone(),
        applicable_seed_count: original.applicable_seed_count,
        passed_seed_count: original.passed_seed_count,
        no_initial_match_seed_count: original.no_initial_match_seed_count,
        causal_logic_candidate: !clc_seeds.is_empty(),
        causal_logic_seed_count: clc_seeds.len() as u64,
        causal_logic_seeds: clc_seeds,
        total_score_stats,
        sub_scores,
        raw_metrics,
        per_seed_summaries: updated_seeds,
    })
}

enum Stage2RuleOutcome {
    Passed(Box<RankedRuleResult>),
    Failed { failure_key: &'static str },
}

fn evaluate_single_rule(
    sv_idx: usize,
    verdict: &Stage1RuleVerdict,
    seeds: &[StandardSeed],
    track: TrackKind,
    config: &SearchConfig,
    report_map: &mut BTreeMap<(usize, usize), hrs_metrics::ExperimentSuiteReport>,
) -> Result<Stage2RuleOutcome, SearchError> {
    let mut per_seed_summaries = Vec::new();
    let mut passing_indices = Vec::new();
    let mut passing_seed_specs: BTreeMap<String, SeedGraphSpec> = BTreeMap::new();
    let mut clc_seeds = Vec::new();
    let mut first_failure_key: Option<&'static str> = None;

    for (s_idx, (seed, (_, s1_outcome))) in seeds.iter().zip(verdict.per_seed.iter()).enumerate() {
        match *s1_outcome {
            Stage1SeedOutcome::NoInitialMatch => {
                // Excluded from applicable seeds and never penalized.
            }
            Stage1SeedOutcome::Eliminated { reason, .. } => {
                if first_failure_key.is_none() {
                    first_failure_key = Some(reason.category_key());
                }
                per_seed_summaries.push(SeedEvalSummary {
                    seed_name: seed.meta.name.clone(),
                    reverse_closure: seed.meta.reverse_closure.clone(),
                    stage1_passed: false,
                    stage2_executed: false,
                    passed_hard_gate: false,
                    experiment_b_passed: false,
                    experiment_d_passed: false,
                    failure_reason: Some(format!("stage1: {}", reason.category_key())),
                    scores: None,
                    raw_metrics: None,
                    causal_logic_candidate: false,
                    final_state_hash_hex: None,
                    final_wl_hash_hex: None,
                });
            }
            Stage1SeedOutcome::Passed { .. } => {
                let report = report_map.remove(&(sv_idx, s_idx)).ok_or_else(|| {
                    SearchError::InvalidConfig(format!(
                        "missing Stage 2 report for survivor {sv_idx}, seed {s_idx}"
                    ))
                })?;
                let b_ok = report.hard_gates.experiment_b_passed;
                let d_ok = report.hard_gates.experiment_d_passed;
                let passed_all = report.hard_gates.passed_all;

                let failure_reason = if passed_all {
                    None
                } else {
                    let key = match (b_ok, d_ok) {
                        (false, true) => "stage2_experiment_b_failed",
                        (true, false) => "stage2_experiment_d_failed",
                        (false, false) => "stage2_experiment_b_and_d_failed",
                        (true, true) => "stage2_unknown_failure",
                    };
                    if first_failure_key.is_none() {
                        first_failure_key = Some(key);
                    }
                    let mut parts = Vec::new();
                    if !b_ok {
                        if !report.experiment_b.executed {
                            parts.push("exp_b_not_executed".to_owned());
                        } else if report.experiment_b.exceeded_coverage_limit {
                            parts.push("exp_b_coverage_limit".to_owned());
                        } else if report.experiment_b.exceeded_early_speed_limit {
                            parts.push("exp_b_early_speed_limit".to_owned());
                        } else {
                            parts.push("exp_b_failed".to_owned());
                        }
                    }
                    if !d_ok {
                        if report.experiment_d.exponential_blowup.detected {
                            parts.push("exp_d_exponential_blowup".to_owned());
                        } else {
                            parts.push(format!("exp_d_{:?}", report.experiment_d.termination));
                        }
                    }
                    Some(format!("stage2: {}", parts.join("+")))
                };

                let raw = SeedRawMetrics {
                    mean_active_saturation: ensure_finite(
                        report.experiment_d.mean_active_saturation,
                        "raw.mean_active_saturation",
                    )?,
                    longest_defect_life: report.experiment_c.longest_defect_life,
                    stable_defect_count: report.experiment_c.stable_defect_count,
                    exp_b_executed: report.experiment_b.executed,
                    exp_b_passed_hard_gate: report.experiment_b.passed_hard_gate,
                    delta_e_end: report.experiment_b.delta_e_end,
                    r_front_end: report.experiment_b.r_front_end,
                    covered_ratio_end: ensure_finite(
                        report.experiment_b.covered_ratio_end,
                        "raw.covered_ratio_end",
                    )?,
                    mean_front_speed: ensure_finite(
                        report.experiment_b.mean_front_speed,
                        "raw.mean_front_speed",
                    )?,
                    d_eff: ensure_opt_finite(report.experiment_a.d_eff, "raw.d_eff")?,
                    r_squared: ensure_opt_finite(report.experiment_a.r_squared, "raw.r_squared")?,
                    lcc_ratio: ensure_finite(report.experiment_a.lcc_ratio, "raw.lcc_ratio")?,
                    tvd_mean: ensure_finite(report.causal_drift.tvd_mean, "raw.tvd_mean")?,
                    final_active_node_ratio: ensure_finite(
                        report.experiment_d.final_active_node_ratio,
                        "raw.final_active_node_ratio",
                    )?,
                    min_active_node_ratio: ensure_finite(
                        report.experiment_d.min_active_node_ratio,
                        "raw.min_active_node_ratio",
                    )?,
                };

                let mut scores = report.scores;
                scores.active_balance =
                    ensure_finite(scores.active_balance, "scores.active_balance")?;
                scores.defect_persistence =
                    ensure_finite(scores.defect_persistence, "scores.defect_persistence")?;
                scores.light_cone_locality =
                    ensure_finite(scores.light_cone_locality, "scores.light_cone_locality")?;
                scores.manifold_geometry_bonus = ensure_finite(
                    scores.manifold_geometry_bonus,
                    "scores.manifold_geometry_bonus",
                )?;
                scores.causal_stability_bonus = ensure_finite(
                    scores.causal_stability_bonus,
                    "scores.causal_stability_bonus",
                )?;
                scores.total_score = ensure_finite(scores.total_score, "scores.total_score")?;

                let idx = per_seed_summaries.len();
                if passed_all {
                    passing_indices.push(idx);
                    passing_seed_specs.insert(seed.meta.name.clone(), seed.spec.clone());
                    if report.causal_logic_candidate {
                        clc_seeds.push(seed.meta.name.clone());
                    }
                }

                per_seed_summaries.push(SeedEvalSummary {
                    seed_name: seed.meta.name.clone(),
                    reverse_closure: seed.meta.reverse_closure.clone(),
                    stage1_passed: true,
                    stage2_executed: true,
                    passed_hard_gate: passed_all,
                    experiment_b_passed: b_ok,
                    experiment_d_passed: d_ok,
                    failure_reason,
                    scores: Some(scores),
                    raw_metrics: Some(raw),
                    causal_logic_candidate: report.causal_logic_candidate,
                    final_state_hash_hex: Some(hrs_rules::format_hex_u64(
                        report.experiment_d.final_state_hash,
                    )),
                    final_wl_hash_hex: Some(hrs_rules::format_hex_u64(
                        report.experiment_d.final_wl_hash,
                    )),
                });
            }
        }
    }

    let applicable = verdict.applicable_seeds;
    let passed = passing_indices.len() as u64;
    let rule_passed = match config.multi_seed_gate {
        MultiSeedGatePolicy::AnyApplicable => passed >= 1,
        MultiSeedGatePolicy::AllApplicable => applicable >= 1 && passed == applicable,
    };

    if !rule_passed {
        return Ok(Stage2RuleOutcome::Failed {
            failure_key: first_failure_key.unwrap_or("stage2_failed"),
        });
    }

    let (total_score_stats, sub_scores, raw_metrics, best_seed_name) =
        aggregate_passing_seeds(&per_seed_summaries, &passing_indices)?;
    let recommended_seed = passing_seed_specs
        .get(&best_seed_name)
        .cloned()
        .ok_or_else(|| {
            SearchError::InvalidConfig(format!("missing recommended seed '{best_seed_name}'"))
        })?;

    let rule_name = verdict
        .candidate
        .rule_spec
        .name
        .clone()
        .unwrap_or_else(|| verdict.candidate.canonical_key.clone());

    Ok(Stage2RuleOutcome::Passed(Box::new(RankedRuleResult {
        rank: 0,
        rule_id: verdict.candidate.canonical_key.clone(),
        name: rule_name,
        track,
        pool_stage: verdict.candidate.pool_stage,
        pool_label: verdict.candidate.pool_label.clone(),
        lhs_shape_id: verdict.candidate.lhs_shape_id.clone(),
        canonical_rule_key: verdict.candidate.canonical_key.clone(),
        covers_reverse_dual: true,
        rule: verdict.candidate.rule_spec.clone(),
        recommended_seed_name: best_seed_name,
        recommended_seed,
        applicable_seed_count: applicable,
        passed_seed_count: passed,
        no_initial_match_seed_count: verdict.no_initial_match_seeds,
        causal_logic_candidate: !clc_seeds.is_empty(),
        causal_logic_seed_count: clc_seeds.len() as u64,
        causal_logic_seeds: clc_seeds,
        total_score_stats,
        sub_scores,
        raw_metrics,
        per_seed_summaries,
    })))
}

fn aggregate_passing_seeds(
    per_seed: &[SeedEvalSummary],
    passing_indices: &[usize],
) -> Result<
    (
        AggregateStats,
        SubScoreAggregates,
        RawMetricAggregates,
        String,
    ),
    SearchError,
> {
    let mut totals = Vec::with_capacity(passing_indices.len());
    let mut sub_ab = Vec::with_capacity(passing_indices.len());
    let mut sub_dp = Vec::with_capacity(passing_indices.len());
    let mut sub_lc = Vec::with_capacity(passing_indices.len());
    let mut sub_mg = Vec::with_capacity(passing_indices.len());
    let mut sub_cs = Vec::with_capacity(passing_indices.len());

    let mut raw_sat = Vec::with_capacity(passing_indices.len());
    let mut raw_life = Vec::with_capacity(passing_indices.len());
    let mut raw_defects = Vec::with_capacity(passing_indices.len());
    let mut raw_cov = Vec::with_capacity(passing_indices.len());
    let mut raw_spd = Vec::with_capacity(passing_indices.len());
    let mut raw_de = Vec::with_capacity(passing_indices.len());
    let mut raw_rf = Vec::with_capacity(passing_indices.len());
    let mut raw_deff = Vec::new();
    let mut raw_r2 = Vec::new();
    let mut raw_lcc = Vec::with_capacity(passing_indices.len());
    let mut raw_tvd = Vec::with_capacity(passing_indices.len());
    let mut raw_ar_final = Vec::with_capacity(passing_indices.len());
    let mut raw_ar_min = Vec::with_capacity(passing_indices.len());

    let mut best_score = f64::NEG_INFINITY;
    let mut best_seed_name = String::new();

    for &idx in passing_indices {
        let entry = &per_seed[idx];
        let scores = entry.scores.as_ref().ok_or_else(|| {
            SearchError::InvalidConfig("passing seed missing Stage2Scores".to_owned())
        })?;
        let raw = entry.raw_metrics.as_ref().ok_or_else(|| {
            SearchError::InvalidConfig("passing seed missing SeedRawMetrics".to_owned())
        })?;

        if best_seed_name.is_empty()
            || scores.total_score.total_cmp(&best_score) == core::cmp::Ordering::Greater
        {
            best_score = scores.total_score;
            best_seed_name.clone_from(&entry.seed_name);
        }

        totals.push(scores.total_score);
        sub_ab.push(scores.active_balance);
        sub_dp.push(scores.defect_persistence);
        sub_lc.push(scores.light_cone_locality);
        sub_mg.push(scores.manifold_geometry_bonus);
        sub_cs.push(scores.causal_stability_bonus);

        raw_sat.push(raw.mean_active_saturation);
        raw_life.push(raw.longest_defect_life as f64);
        raw_defects.push(raw.stable_defect_count as f64);
        raw_cov.push(raw.covered_ratio_end);
        raw_spd.push(raw.mean_front_speed);
        raw_de.push(raw.delta_e_end as f64);
        raw_rf.push(raw.r_front_end as f64);
        if let Some(d) = raw.d_eff {
            raw_deff.push(d);
        }
        if let Some(r2) = raw.r_squared {
            raw_r2.push(r2);
        }
        raw_lcc.push(raw.lcc_ratio);
        raw_tvd.push(raw.tvd_mean);
        raw_ar_final.push(raw.final_active_node_ratio);
        raw_ar_min.push(raw.min_active_node_ratio);
    }

    let total_score_stats = compute_stats(&totals, "total_score")?;
    let sub_scores = SubScoreAggregates {
        active_balance: compute_stats(&sub_ab, "sub_scores.active_balance")?,
        defect_persistence: compute_stats(&sub_dp, "sub_scores.defect_persistence")?,
        light_cone_locality: compute_stats(&sub_lc, "sub_scores.light_cone_locality")?,
        manifold_geometry_bonus: compute_stats(&sub_mg, "sub_scores.manifold_geometry_bonus")?,
        causal_stability_bonus: compute_stats(&sub_cs, "sub_scores.causal_stability_bonus")?,
    };
    let raw_metrics = RawMetricAggregates {
        mean_active_saturation: compute_stats(&raw_sat, "raw.mean_active_saturation")?,
        longest_defect_life: compute_stats(&raw_life, "raw.longest_defect_life")?,
        stable_defect_count: compute_stats(&raw_defects, "raw.stable_defect_count")?,
        covered_ratio_end: compute_stats(&raw_cov, "raw.covered_ratio_end")?,
        mean_front_speed: compute_stats(&raw_spd, "raw.mean_front_speed")?,
        delta_e_end: compute_stats(&raw_de, "raw.delta_e_end")?,
        r_front_end: compute_stats(&raw_rf, "raw.r_front_end")?,
        d_eff: compute_opt_stats(&raw_deff, "raw.d_eff")?,
        r_squared: compute_opt_stats(&raw_r2, "raw.r_squared")?,
        lcc_ratio: compute_stats(&raw_lcc, "raw.lcc_ratio")?,
        tvd_mean: compute_stats(&raw_tvd, "raw.tvd_mean")?,
        final_active_node_ratio: compute_stats(&raw_ar_final, "raw.final_active_node_ratio")?,
        min_active_node_ratio: compute_stats(&raw_ar_min, "raw.min_active_node_ratio")?,
    };

    Ok((total_score_stats, sub_scores, raw_metrics, best_seed_name))
}

fn compute_stats(values: &[f64], field: &str) -> Result<AggregateStats, SearchError> {
    if values.is_empty() {
        return Err(SearchError::InvalidConfig(format!(
            "cannot aggregate empty slice for '{field}'"
        )));
    }
    let mut sum = 0.0_f64;
    for &v in values {
        sum += ensure_finite(v, field)?;
    }
    let mean = ensure_finite(sum / (values.len() as f64), field)?;
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let min = norm_zero(sorted[0]);
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        norm_zero(sorted[mid])
    } else {
        norm_zero((sorted[mid - 1] + sorted[mid]) * 0.5)
    };
    Ok(AggregateStats { mean, min, median })
}

fn compute_opt_stats(values: &[f64], field: &str) -> Result<AggregateOptStats, SearchError> {
    if values.is_empty() {
        return Ok(AggregateOptStats {
            valid_count: 0,
            mean: None,
            min: None,
            median: None,
        });
    }
    let stats = compute_stats(values, field)?;
    Ok(AggregateOptStats {
        valid_count: values.len() as u64,
        mean: Some(stats.mean),
        min: Some(stats.min),
        median: Some(stats.median),
    })
}

fn recompute_seed_scores(
    raw: SeedRawMetrics,
    cfg: &ScoringConfig,
) -> Result<Stage2Scores, SearchError> {
    let active_balance = score_active_balance(raw.mean_active_saturation, cfg);
    let life_part = (raw.longest_defect_life as f64 / cfg.defect_life_cap).clamp(0.0, 1.0);
    let count_part = (raw.stable_defect_count as f64 / cfg.defect_count_cap).clamp(0.0, 1.0);
    let defect_persistence = (0.5 * life_part + 0.5 * count_part).clamp(0.0, 1.0);

    let light_cone_locality = if !raw.exp_b_executed || raw.delta_e_end == 0 {
        0.0
    } else {
        let cov_term = (1.0 - raw.covered_ratio_end / cfg.light_cone_covered_cap).clamp(0.0, 1.0);
        let speed_excess = (raw.mean_front_speed - cfg.light_cone_speed_knee).max(0.0);
        let speed_term =
            (1.0 - speed_excess / cfg.light_cone_speed_span).clamp(cfg.light_cone_speed_floor, 1.0);
        (cov_term * speed_term).clamp(0.0, 1.0)
    };

    let manifold_geometry_bonus = match (raw.d_eff, raw.r_squared) {
        (Some(d_eff), Some(r2))
            if d_eff.is_finite() && r2.is_finite() && raw.lcc_ratio.is_finite() =>
        {
            let dim_score = trapezoid(
                d_eff,
                cfg.manifold_dim_zero_low,
                cfg.manifold_dim_plateau_low,
                cfg.manifold_dim_plateau_high,
                cfg.manifold_dim_zero_high,
            );
            let r2_score = ((r2 - cfg.manifold_r2_floor) / cfg.manifold_r2_span).clamp(0.0, 1.0);
            (dim_score * r2_score * raw.lcc_ratio.clamp(0.0, 1.0)).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };

    let causal_stability_bonus = score_causal_stability_bonus(raw.tvd_mean, cfg);
    let total_01 = active_balance * cfg.weight_active_balance
        + defect_persistence * cfg.weight_defect_persistence
        + light_cone_locality * cfg.weight_light_cone_locality
        + manifold_geometry_bonus * cfg.weight_manifold_geometry_bonus
        + causal_stability_bonus * cfg.weight_causal_stability_bonus;
    let total_score = (total_01 * 100.0).clamp(0.0, 100.0);

    Ok(Stage2Scores {
        active_balance: ensure_finite(active_balance, "recompute.active_balance")?,
        defect_persistence: ensure_finite(defect_persistence, "recompute.defect_persistence")?,
        light_cone_locality: ensure_finite(light_cone_locality, "recompute.light_cone_locality")?,
        manifold_geometry_bonus: ensure_finite(
            manifold_geometry_bonus,
            "recompute.manifold_geometry_bonus",
        )?,
        causal_stability_bonus: ensure_finite(
            causal_stability_bonus,
            "recompute.causal_stability_bonus",
        )?,
        total_score: ensure_finite(total_score, "recompute.total_score")?,
    })
}

fn recompute_seed_clc(raw: SeedRawMetrics, cfg: &ScoringConfig) -> bool {
    let low_tvd = raw.tvd_mean.is_finite() && raw.tvd_mean <= cfg.causal_logic_max_tvd;
    let local_light_cone = raw.exp_b_executed
        && raw.exp_b_passed_hard_gate
        && raw.delta_e_end > 0
        && raw.r_front_end > 0
        && raw.covered_ratio_end.is_finite()
        && raw.covered_ratio_end < cfg.causal_logic_max_covered_ratio;
    let has_defect = raw.stable_defect_count >= cfg.causal_logic_min_stable_defects;
    low_tvd && local_light_cone && has_defect
}
