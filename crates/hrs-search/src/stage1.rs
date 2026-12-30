use std::collections::BTreeMap;

use hrs_core::{
    EngineConfig, ExecutionMode, MatchBudgetReason, RetentionMode, StepStatus, Universe,
    UpdatePolicy,
};
use hrs_metrics::{ShortCycleDetector, TrackKind, analyze_exponential_blowup, compute_wl_hash};
use hrs_rules::{CompiledRule, CompiledSeedGraph};
use serde::{Deserialize, Serialize};

use crate::config::{MultiSeedGatePolicy, SearchConfig};
use crate::enumerate::EnumeratedCandidate;
use crate::error::SearchError;
use crate::parallel::map_deterministic;
use crate::seeds::StandardSeed;

/// Explicit Stage 1 elimination reason (strictly separates `FrozenEarly` from `NoInitialMatch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stage1EliminationReason {
    FrozenEarly,
    HubBlowup,
    MatchBudgetExceeded { reason: MatchBudgetReason },
    EdgeLimitReached,
    ShortCycleDetected { period: u64 },
    ExponentialBlowup,
    WarmupNotReached,
}

impl Stage1EliminationReason {
    /// Stable histogram key used in Stage 1 diagnostic reports.
    #[must_use]
    pub const fn category_key(self) -> &'static str {
        match self {
            Self::FrozenEarly => "frozen_early",
            Self::HubBlowup => "hub_blowup",
            Self::MatchBudgetExceeded {
                reason: MatchBudgetReason::BacktrackStepsExceeded,
            } => "match_budget_backtrack_steps",
            Self::MatchBudgetExceeded {
                reason: MatchBudgetReason::CandidateCapExceeded,
            } => "match_budget_candidate_cap",
            Self::EdgeLimitReached => "edge_limit_reached",
            Self::ShortCycleDetected { .. } => "short_cycle_detected",
            Self::ExponentialBlowup => "exponential_blowup",
            Self::WarmupNotReached => "warmup_not_reached",
        }
    }
}

/// Outcome of Stage 1 fast screening for one `(rule, seed)` pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Stage1SeedOutcome {
    /// Zero initial matches at batch 0 (`canonical-rule-dedup` Contract 2: NOT penalized).
    NoInitialMatch,
    Passed {
        batches_executed: u64,
        final_alive_edges: u64,
        reached_e_warm: bool,
    },
    Eliminated {
        reason: Stage1EliminationReason,
        batches_executed: u64,
        final_alive_edges: u64,
    },
}

/// Aggregated Stage 1 screening verdict for one candidate rule across a seed suite.
#[derive(Debug, Clone)]
pub struct Stage1RuleVerdict {
    pub candidate: EnumeratedCandidate,
    pub per_seed: Vec<(String, Stage1SeedOutcome)>,
    pub applicable_seeds: u64,
    pub no_initial_match_seeds: u64,
    pub passed_seeds: u64,
    pub eliminated_seeds: u64,
    pub advances_to_stage2: bool,
    pub rule_elimination_key: Option<&'static str>,
}

/// Serializable Stage 1 summary for one signature pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolStage1Summary {
    pub candidates_entered: u64,
    pub rules_advanced_to_stage2: u64,
    pub rules_all_no_initial_match: u64,
    pub rules_eliminated_total: u64,
    pub rule_elimination_distribution: BTreeMap<String, u64>,
    pub seed_outcome_distribution: BTreeMap<String, u64>,
}

/// Runs Stage 1 fast screening (`MetricsOnly`, `OldestFirst`, `W=32` 1-WL, parametric blowup)
/// for a single `(rule, seed)` pair.
pub fn screen_rule_on_seed(
    rule: &CompiledRule,
    seed: &CompiledSeedGraph,
    track: TrackKind,
    config: &SearchConfig,
) -> Result<Stage1SeedOutcome, SearchError> {
    let mut universe = Universe::new(
        rule.clone(),
        seed,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::MetricsOnly,
            limits: config.limits,
        },
    )?;

    let initial_edges = universe.view().alive_edge_count();
    if track == TrackKind::BoundedExpanding {
        if initial_edges >= config.limits.e_hard {
            return Ok(Stage1SeedOutcome::Eliminated {
                reason: Stage1EliminationReason::WarmupNotReached,
                batches_executed: 0,
                final_alive_edges: initial_edges,
            });
        }
        if initial_edges >= config.metrics.e_warm {
            return Ok(Stage1SeedOutcome::Passed {
                batches_executed: 0,
                final_alive_edges: initial_edges,
                reached_e_warm: true,
            });
        }
    }

    let mut detector = ShortCycleDetector::new(config.metrics.short_cycle_window);
    let _ = detector.observe(0, compute_wl_hash(universe.view()));
    let mut edge_series = vec![(0_u64, initial_edges)];
    let mut total_events = 0_u64;

    for _ in 0..config.stage1_batches {
        let outcome = universe.step_batch();
        let step_num = universe.view().step_count();
        total_events = total_events.saturating_add(outcome.events_applied);

        if outcome.events_applied > 0 {
            edge_series.push((step_num, outcome.alive_edges_after));
            let wl = compute_wl_hash(universe.view());
            if let Some(hit) = detector.observe(step_num, wl) {
                return Ok(Stage1SeedOutcome::Eliminated {
                    reason: Stage1EliminationReason::ShortCycleDetected { period: hit.period },
                    batches_executed: step_num,
                    final_alive_edges: outcome.alive_edges_after,
                });
            }
        }

        match outcome.status {
            StepStatus::Frozen => {
                if total_events == 0 {
                    return Ok(Stage1SeedOutcome::NoInitialMatch);
                }
                return Ok(Stage1SeedOutcome::Eliminated {
                    reason: Stage1EliminationReason::FrozenEarly,
                    batches_executed: step_num,
                    final_alive_edges: outcome.alive_edges_after,
                });
            }
            StepStatus::HubBlowup => {
                return Ok(Stage1SeedOutcome::Eliminated {
                    reason: Stage1EliminationReason::HubBlowup,
                    batches_executed: step_num,
                    final_alive_edges: outcome.alive_edges_after,
                });
            }
            StepStatus::MatchBudgetExceeded(reason) => {
                return Ok(Stage1SeedOutcome::Eliminated {
                    reason: Stage1EliminationReason::MatchBudgetExceeded { reason },
                    batches_executed: step_num,
                    final_alive_edges: outcome.alive_edges_after,
                });
            }
            StepStatus::EdgeLimitReached => {
                if track == TrackKind::Conservative {
                    return Ok(Stage1SeedOutcome::Eliminated {
                        reason: Stage1EliminationReason::EdgeLimitReached,
                        batches_executed: step_num,
                        final_alive_edges: outcome.alive_edges_after,
                    });
                }
                let blowup =
                    analyze_exponential_blowup(rule, &edge_series, &config.metrics.experiment_d);
                let reason = if blowup.detected {
                    Stage1EliminationReason::ExponentialBlowup
                } else {
                    Stage1EliminationReason::WarmupNotReached
                };
                return Ok(Stage1SeedOutcome::Eliminated {
                    reason,
                    batches_executed: step_num,
                    final_alive_edges: outcome.alive_edges_after,
                });
            }
            StepStatus::EventLogLimitReached => {
                return Ok(Stage1SeedOutcome::Eliminated {
                    reason: Stage1EliminationReason::WarmupNotReached,
                    batches_executed: step_num,
                    final_alive_edges: outcome.alive_edges_after,
                });
            }
            StepStatus::Active => {
                if track == TrackKind::BoundedExpanding
                    && !outcome.truncated_batch
                    && outcome.alive_edges_after >= config.metrics.e_warm
                    && outcome.alive_edges_after <= config.limits.e_hard
                {
                    let blowup = analyze_exponential_blowup(
                        rule,
                        &edge_series,
                        &config.metrics.experiment_d,
                    );
                    if blowup.detected {
                        return Ok(Stage1SeedOutcome::Eliminated {
                            reason: Stage1EliminationReason::ExponentialBlowup,
                            batches_executed: step_num,
                            final_alive_edges: outcome.alive_edges_after,
                        });
                    }
                    return Ok(Stage1SeedOutcome::Passed {
                        batches_executed: step_num,
                        final_alive_edges: outcome.alive_edges_after,
                        reached_e_warm: true,
                    });
                }
            }
        }
    }

    let final_view = universe.view();
    let final_edges = final_view.alive_edge_count();
    let final_steps = final_view.step_count();
    match track {
        TrackKind::Conservative => Ok(Stage1SeedOutcome::Passed {
            batches_executed: final_steps,
            final_alive_edges: final_edges,
            reached_e_warm: false,
        }),
        TrackKind::BoundedExpanding => {
            let blowup =
                analyze_exponential_blowup(rule, &edge_series, &config.metrics.experiment_d);
            let reason = if blowup.detected {
                Stage1EliminationReason::ExponentialBlowup
            } else {
                Stage1EliminationReason::WarmupNotReached
            };
            Ok(Stage1SeedOutcome::Eliminated {
                reason,
                batches_executed: final_steps,
                final_alive_edges: final_edges,
            })
        }
    }
}

/// Runs Stage 1 across an entire pool of candidates using deterministic flattened
/// `(rule, seed)` parallelism. Outputs remain identical regardless of worker count.
pub fn run_stage1_pool(
    candidates: &[EnumeratedCandidate],
    seeds: &[StandardSeed],
    track: TrackKind,
    config: &SearchConfig,
) -> Result<(PoolStage1Summary, Vec<Stage1RuleVerdict>), SearchError> {
    let mut pairs: Vec<(usize, usize)> =
        Vec::with_capacity(candidates.len().saturating_mul(seeds.len()));
    for c_idx in 0..candidates.len() {
        for s_idx in 0..seeds.len() {
            pairs.push((c_idx, s_idx));
        }
    }

    let dispatch_order: Vec<usize> = (0..pairs.len()).rev().collect();
    let mut flat_results: Vec<Result<Stage1SeedOutcome, SearchError>> =
        map_deterministic(&dispatch_order, config.worker_threads, |&pair_idx| {
            let (c_idx, s_idx) = pairs[pair_idx];
            screen_rule_on_seed(
                &candidates[c_idx].compiled_rule,
                &seeds[s_idx].compiled,
                track,
                config,
            )
        });
    flat_results.reverse();

    let seed_count = seeds.len();
    let mut per_cand_outcomes: Vec<Vec<(String, Stage1SeedOutcome)>> =
        vec![Vec::with_capacity(seed_count); candidates.len()];
    for (&(c_idx, s_idx), res) in pairs.iter().zip(flat_results) {
        let outcome = res?;
        per_cand_outcomes[c_idx].push((seeds[s_idx].meta.name.clone(), outcome));
    }

    let mut results = Vec::with_capacity(candidates.len());
    for (c_idx, per_seed) in per_cand_outcomes.into_iter().enumerate() {
        let mut applicable = 0_u64;
        let mut no_match = 0_u64;
        let mut passed = 0_u64;
        let mut eliminated = 0_u64;
        let mut first_elim_key: Option<&'static str> = None;

        for (_, outcome) in &per_seed {
            match *outcome {
                Stage1SeedOutcome::NoInitialMatch => {
                    no_match = no_match.saturating_add(1);
                }
                Stage1SeedOutcome::Passed { .. } => {
                    applicable = applicable.saturating_add(1);
                    passed = passed.saturating_add(1);
                }
                Stage1SeedOutcome::Eliminated { reason, .. } => {
                    applicable = applicable.saturating_add(1);
                    eliminated = eliminated.saturating_add(1);
                    if first_elim_key.is_none() {
                        first_elim_key = Some(reason.category_key());
                    }
                }
            }
        }

        let advances_to_stage2 = if applicable == 0 {
            false
        } else {
            match config.multi_seed_gate {
                MultiSeedGatePolicy::AnyApplicable => passed >= 1,
                MultiSeedGatePolicy::AllApplicable => passed == applicable,
            }
        };

        let rule_elimination_key = if advances_to_stage2 {
            None
        } else if applicable == 0 {
            Some("all_seeds_no_initial_match")
        } else {
            first_elim_key.or(Some("eliminated"))
        };

        results.push(Ok::<Stage1RuleVerdict, SearchError>(Stage1RuleVerdict {
            candidate: candidates[c_idx].clone(),
            per_seed,
            applicable_seeds: applicable,
            no_initial_match_seeds: no_match,
            passed_seeds: passed,
            eliminated_seeds: eliminated,
            advances_to_stage2,
            rule_elimination_key,
        }));
    }

    let mut verdicts = Vec::with_capacity(results.len());
    let mut rule_elim_dist: BTreeMap<String, u64> = BTreeMap::new();
    let mut seed_outcome_dist: BTreeMap<String, u64> = BTreeMap::new();
    let mut advanced = 0_u64;
    let mut all_no_match = 0_u64;
    let mut elim_total = 0_u64;

    for res in results {
        let verdict = res?;
        for (_, outcome) in &verdict.per_seed {
            let key = match outcome {
                Stage1SeedOutcome::NoInitialMatch => "no_initial_match",
                Stage1SeedOutcome::Passed { .. } => "passed",
                Stage1SeedOutcome::Eliminated { reason, .. } => reason.category_key(),
            };
            *seed_outcome_dist.entry(key.to_owned()).or_insert(0) += 1;
        }
        if verdict.advances_to_stage2 {
            advanced = advanced.saturating_add(1);
        } else {
            elim_total = elim_total.saturating_add(1);
            if verdict.applicable_seeds == 0 {
                all_no_match = all_no_match.saturating_add(1);
            }
            if let Some(key) = verdict.rule_elimination_key {
                *rule_elim_dist.entry(key.to_owned()).or_insert(0) += 1;
            }
        }
        verdicts.push(verdict);
    }

    let summary = PoolStage1Summary {
        candidates_entered: candidates.len() as u64,
        rules_advanced_to_stage2: advanced,
        rules_all_no_initial_match: all_no_match,
        rules_eliminated_total: elim_total,
        rule_elimination_distribution: rule_elim_dist,
        seed_outcome_distribution: seed_outcome_dist,
    };

    Ok((summary, verdicts))
}
