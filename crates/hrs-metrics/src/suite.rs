use hrs_core::{
    EngineConfig, ExecutionMode, RetentionMode, SafetyLimits, StepStatus, Universe, UpdatePolicy,
};
use hrs_rules::{CompiledRule, CompiledSeedGraph, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};

use crate::config::{MetricsConfig, TrackKind};
use crate::error::{MetricsError, ensure_finite, ensure_opt_finite};
use crate::experiment_a::{ExperimentAReport, run_experiment_a};
use crate::experiment_b::{ExperimentBReport, run_experiment_b_from_universe, skipped_report};
use crate::experiment_c::{DefectTracker, ExperimentCReport};
use crate::experiment_d::{
    BaselineCrossSection, CausalDriftReport, ExperimentDAccumulator, ExperimentDReport,
    run_causal_drift_from_baseline,
};
use crate::graph::{GraphMetricsSummary, GraphProjection, basic_graph_metrics};
use crate::scoring::{Stage2Scores, compute_stage2_scores, is_causal_logic_candidate};

/// Hard-gate outcome summary.
///
/// Soft bonus metrics (`d_eff`, `r_squared`, `tvd_mean`) are strictly excluded here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardGateSummary {
    pub experiment_b_passed: bool,
    pub experiment_d_passed: bool,
    pub passed_all: bool,
}

/// Complete structured Phase 1.2a report covering basic metrics, Experiments A–D,
/// `causal_drift_test`, Stage 2 sub-scores, hard gates, and `causal-logic-candidate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentSuiteReport {
    pub schema_version: String,
    pub rule_name: Option<String>,
    pub seed_name: Option<String>,
    pub track: TrackKind,
    pub retention_mode: RetentionMode,
    pub limits: SafetyLimits,
    pub config: MetricsConfig,
    pub initial_metrics: GraphMetricsSummary,
    pub experiment_a: ExperimentAReport,
    pub experiment_b: ExperimentBReport,
    pub experiment_c: ExperimentCReport,
    pub experiment_d: ExperimentDReport,
    pub causal_drift: CausalDriftReport,
    pub scores: Stage2Scores,
    pub hard_gates: HardGateSummary,
    pub causal_logic_candidate: bool,
}

impl ExperimentSuiteReport {
    /// Verifies that every floating-point value in the report is strictly finite.
    pub fn ensure_finite(&self) -> Result<(), MetricsError> {
        ensure_finite(
            self.initial_metrics.active_node_ratio,
            "initial_metrics.active_node_ratio",
        )?;
        ensure_finite(self.initial_metrics.lcc_ratio, "initial_metrics.lcc_ratio")?;
        ensure_finite(
            self.initial_metrics.max_hub_ratio,
            "initial_metrics.max_hub_ratio",
        )?;
        ensure_finite(
            self.initial_metrics.degree_distribution.mean_degree,
            "initial_metrics.degree_distribution.mean_degree",
        )?;
        ensure_finite(
            self.initial_metrics
                .degree_distribution
                .median_active_degree,
            "initial_metrics.degree_distribution.median_active_degree",
        )?;
        ensure_finite(
            self.initial_metrics
                .degree_distribution
                .active_degree_std_dev,
            "initial_metrics.degree_distribution.active_degree_std_dev",
        )?;

        ensure_finite(self.experiment_a.lcc_ratio, "experiment_a.lcc_ratio")?;
        ensure_opt_finite(self.experiment_a.d_eff, "experiment_a.d_eff")?;
        ensure_opt_finite(self.experiment_a.r_squared, "experiment_a.r_squared")?;
        for p in &self.experiment_a.ball_growth_curve {
            ensure_finite(p.mean_volume, "experiment_a.ball_growth_curve.mean_volume")?;
        }

        ensure_finite(
            self.experiment_b.covered_ratio_end,
            "experiment_b.covered_ratio_end",
        )?;
        ensure_finite(
            self.experiment_b.max_covered_ratio,
            "experiment_b.max_covered_ratio",
        )?;
        ensure_finite(
            self.experiment_b.mean_front_speed,
            "experiment_b.mean_front_speed",
        )?;
        ensure_finite(
            self.experiment_b.early_front_speed,
            "experiment_b.early_front_speed",
        )?;
        ensure_finite(
            self.experiment_b.end_front_speed,
            "experiment_b.end_front_speed",
        )?;
        for p in &self.experiment_b.curve {
            ensure_finite(p.covered_ratio, "experiment_b.curve.covered_ratio")?;
            ensure_finite(p.wavefront_speed, "experiment_b.curve.wavefront_speed")?;
        }

        self.experiment_d.ensure_finite()?;
        self.causal_drift.ensure_finite()?;
        self.scores.ensure_finite()?;
        Ok(())
    }

    /// Serializes this report as deterministic pretty UTF-8 JSON with LF trailing newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, MetricsError> {
        self.ensure_finite()?;
        let mut out = serde_json::to_string_pretty(self)
            .map_err(|err| MetricsError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }
}

/// Runs the full Phase 1.2a experiment suite (Experiments A–D + `causal_drift_test` +
/// Stage 2 scoring) in a single primary `OldestFirst` simulation pass.
pub fn run_experiment_suite(
    rule: &CompiledRule,
    seed: &CompiledSeedGraph,
    track: TrackKind,
    limits: SafetyLimits,
    retention: RetentionMode,
    config: &MetricsConfig,
) -> Result<ExperimentSuiteReport, MetricsError> {
    limits.validate()?;
    config.validate(&limits, track)?;

    let mut universe = Universe::new(
        rule.clone(),
        seed,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: retention,
            limits,
        },
    )?;

    let initial_metrics = basic_graph_metrics(universe.view());
    let mut exp_d_acc = ExperimentDAccumulator::new(
        rule,
        track,
        limits,
        config.short_cycle_window,
        &config.experiment_d,
        universe.view(),
    );
    let mut tracker = DefectTracker::new(config.experiment_c.clone());
    tracker.observe(0, universe.view());

    let mut exp_b_warmup: Option<(Universe, u64)> = None;
    let mut exp_a_checkpoint: Option<Universe> = None;
    let mut drift_baseline: Option<BaselineCrossSection> = None;
    let mut expanding_warm_reached = false;

    // Handle batch-0 checkpoints if configured at 0 or seed already meets E_warm.
    match track {
        TrackKind::Conservative => {
            if config.experiment_b.conservative_warmup_batches == 0 {
                exp_b_warmup = Some((universe.clone(), 0));
            }
            if config.experiment_a.conservative_eval_batch == 0 {
                exp_a_checkpoint = Some(universe.clone());
            }
            if config.causal_drift.conservative_target_batch == 0 {
                drift_baseline = Some(capture_baseline_cross_section(
                    universe.view(),
                    0,
                    None,
                    false,
                ));
            }
        }
        TrackKind::BoundedExpanding => {
            let e0 = universe.view().alive_edge_count();
            if e0 >= config.e_warm && e0 <= limits.e_hard {
                expanding_warm_reached = true;
                exp_b_warmup = Some((universe.clone(), 0));
                exp_a_checkpoint = Some(universe.clone());
                drift_baseline = Some(capture_baseline_cross_section(
                    universe.view(),
                    config.causal_drift.expanding_warmup_max_batches,
                    Some(true),
                    false,
                ));
            }
        }
    }

    let max_batches = exp_d_acc.max_batches();
    if track == TrackKind::BoundedExpanding && universe.view().alive_edge_count() >= limits.e_hard {
        let outcome = hrs_core::StepOutcome {
            status: StepStatus::EdgeLimitReached,
            step_index: 0,
            events_applied: 0,
            truncated_batch: false,
            alive_edges_before: universe.view().alive_edge_count(),
            alive_edges_after: universe.view().alive_edge_count(),
        };
        let _ = exp_d_acc.record_step(outcome, universe.view());
    } else {
        for _ in 0..max_batches {
            let outcome = universe.step_batch();
            let step_num = universe.view().step_count();
            if outcome.events_applied > 0 {
                tracker.observe(step_num, universe.view());
            }

            match track {
                TrackKind::Conservative => {
                    if outcome.status == StepStatus::Active
                        && exp_b_warmup.is_none()
                        && step_num == config.experiment_b.conservative_warmup_batches
                    {
                        exp_b_warmup = Some((universe.clone(), step_num));
                    }
                    if exp_a_checkpoint.is_none()
                        && step_num == config.experiment_a.conservative_eval_batch
                    {
                        exp_a_checkpoint = Some(universe.clone());
                    }
                    if drift_baseline.is_none()
                        && step_num == config.causal_drift.conservative_target_batch
                    {
                        drift_baseline = Some(capture_baseline_cross_section(
                            universe.view(),
                            config.causal_drift.conservative_target_batch,
                            None,
                            outcome.status != StepStatus::Active,
                        ));
                    }
                }
                TrackKind::BoundedExpanding => {
                    if !expanding_warm_reached
                        && step_num <= config.experiment_b.expanding_warmup_max_batches
                        && outcome.status == StepStatus::Active
                        && !outcome.truncated_batch
                        && outcome.alive_edges_after >= config.e_warm
                        && outcome.alive_edges_after <= limits.e_hard
                    {
                        expanding_warm_reached = true;
                        exp_b_warmup = Some((universe.clone(), step_num));
                        exp_a_checkpoint = Some(universe.clone());
                        if step_num <= config.causal_drift.expanding_warmup_max_batches {
                            drift_baseline = Some(capture_baseline_cross_section(
                                universe.view(),
                                config.causal_drift.expanding_warmup_max_batches,
                                Some(true),
                                false,
                            ));
                        }
                    } else if drift_baseline.is_none()
                        && step_num == config.causal_drift.expanding_warmup_max_batches
                    {
                        drift_baseline = Some(capture_baseline_cross_section(
                            universe.view(),
                            config.causal_drift.expanding_warmup_max_batches,
                            Some(expanding_warm_reached),
                            !expanding_warm_reached || outcome.status != StepStatus::Active,
                        ));
                    }
                }
            }

            if exp_d_acc.record_step(outcome, universe.view()) {
                break;
            }
        }
    }

    let final_view = universe.view();
    let experiment_d = exp_d_acc.finalize(final_view);
    let experiment_c = tracker.finalize();

    let experiment_a = match exp_a_checkpoint {
        Some(ref snap_u) => run_experiment_a(snap_u.view(), &config.experiment_a),
        None => run_experiment_a(final_view, &config.experiment_a),
    };

    let experiment_b = match exp_b_warmup {
        Some((ref warm_u, warm_batch)) => {
            run_experiment_b_from_universe(warm_u, track, warm_batch, &config.experiment_b)?
        }
        None => skipped_report(
            track,
            false,
            final_view.step_count(),
            final_view.last_status(),
            format!(
                "warmup target not reached (status={:?}, final_batch={})",
                final_view.last_status(),
                final_view.step_count()
            ),
        ),
    };

    let baseline_section = match drift_baseline {
        Some(section) => section,
        None => match track {
            TrackKind::Conservative => capture_baseline_cross_section(
                final_view,
                config.causal_drift.conservative_target_batch,
                None,
                true,
            ),
            TrackKind::BoundedExpanding => capture_baseline_cross_section(
                final_view,
                config.causal_drift.expanding_warmup_max_batches,
                Some(expanding_warm_reached),
                true,
            ),
        },
    };
    let causal_drift = run_causal_drift_from_baseline(
        rule,
        seed,
        track,
        limits,
        retention,
        &config.causal_drift,
        baseline_section,
    )?;

    let scores = compute_stage2_scores(
        experiment_d.mean_active_saturation,
        &experiment_a,
        &experiment_b,
        &experiment_c,
        &causal_drift,
        &config.scoring,
    );

    // Hard gates strictly exclude soft bonus metrics (d_eff, R², TVD).
    let hard_gates = HardGateSummary {
        experiment_b_passed: experiment_b.executed && experiment_b.passed_hard_gate,
        experiment_d_passed: experiment_d.passed_hard_gate,
        passed_all: experiment_b.executed
            && experiment_b.passed_hard_gate
            && experiment_d.passed_hard_gate,
    };

    let causal_logic_candidate =
        is_causal_logic_candidate(&experiment_b, &experiment_c, &causal_drift, &config.scoring);

    let report = ExperimentSuiteReport {
        schema_version: SCHEMA_VERSION.to_owned(),
        rule_name: rule.spec().name.clone(),
        seed_name: seed.spec().name.clone(),
        track,
        retention_mode: retention,
        limits,
        config: config.clone(),
        initial_metrics,
        experiment_a,
        experiment_b,
        experiment_c,
        experiment_d,
        causal_drift,
        scores,
        hard_gates,
        causal_logic_candidate,
    };
    report.ensure_finite()?;
    Ok(report)
}

fn capture_baseline_cross_section(
    view: hrs_core::UniverseView<'_>,
    requested_batch: u64,
    reached_e_warm: Option<bool>,
    early_terminated: bool,
) -> BaselineCrossSection {
    let degree_dist = GraphProjection::from_view(view).degree_distribution();
    BaselineCrossSection {
        requested_batch,
        actual_batch: view.step_count(),
        early_terminated,
        reached_e_warm,
        status: view.last_status(),
        alive_edges: view.alive_edge_count(),
        total_nodes: view.total_node_count(),
        state_hash: view.state_hash(),
        degree_dist,
    }
}
