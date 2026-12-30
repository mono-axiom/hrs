use hrs_core::{
    CausalDagStats, EngineConfig, ExecutionMode, RetentionMode, SafetyLimits, StepStatus, Universe,
    UpdatePolicy,
};
use hrs_rules::{CompiledRule, CompiledSeedGraph};
use serde::{Deserialize, Serialize};

use crate::config::{CausalDriftConfig, ExperimentDConfig, TrackKind};
use crate::error::{MetricsError, ensure_finite, ensure_opt_finite};
use crate::experiment_a::linear_ols_fixed_order;
use crate::graph::{DegreeDistribution, GraphProjection, compute_degree_tvd};
use crate::wl::{ShortCycleDetector, ShortCycleHit, WlScratch, compute_wl_hash_with_scratch};

/// Track-aware neutral classification of how an Experiment D run terminated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminationClass {
    Completed,
    NoInitialMatch,
    FrozenEarly,
    EdgeLimitReached,
    HubBlowup,
    MatchBudgetExceeded,
    EventLogLimitReached,
    ShortCycleDetected,
}

/// Parametric exponential-vs-polynomial blowup diagnostic (`verification-thresholds-scoring` §2).
///
/// Automatically disabled when `|RHS| <= |LHS|` (`r_max <= 1.0`) to prevent `log2(r_max)`
/// division by zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExponentialBlowupReport {
    pub enabled: bool,
    pub r_max: f64,
    pub ratio_threshold: Option<f64>,
    pub sample_count_above_min_edges: u64,
    pub max_consecutive_ratio_run: u64,
    pub consecutive_ratio_triggered: bool,
    pub r2_exp: Option<f64>,
    pub r2_poly: Option<f64>,
    pub exp_growth_rate: Option<f64>,
    pub doubling_batches: Option<f64>,
    pub doubling_threshold_batches: Option<f64>,
    pub fit_triggered: bool,
    pub detected: bool,
}

/// Evaluates the parametric exponential blowup detector on a `(batch, alive_edges)` series.
#[must_use]
pub fn analyze_exponential_blowup(
    rule: &CompiledRule,
    edge_series: &[(u64, u64)],
    cfg: &ExperimentDConfig,
) -> ExponentialBlowupReport {
    let lhs_len = rule.lhs_edges().len();
    let rhs_len = rule.rhs_edges().len();
    let r_max = if lhs_len == 0 {
        0.0
    } else {
        rhs_len as f64 / lhs_len as f64
    };

    // Disable automatically for conservative or shrinking rules (r_max <= 1.0) so log2(r_max) never divides by zero.
    if rhs_len <= lhs_len || !r_max.is_finite() || r_max <= 1.0 {
        return ExponentialBlowupReport {
            enabled: false,
            r_max: if r_max.is_finite() { r_max } else { 0.0 },
            ratio_threshold: None,
            sample_count_above_min_edges: 0,
            max_consecutive_ratio_run: 0,
            consecutive_ratio_triggered: false,
            r2_exp: None,
            r2_poly: None,
            exp_growth_rate: None,
            doubling_batches: None,
            doubling_threshold_batches: None,
            fit_triggered: false,
            detected: false,
        };
    }

    let ratio_threshold = 1.0 + cfg.blowup_ratio_fraction * (r_max - 1.0);
    let filtered: Vec<(u64, u64)> = edge_series
        .iter()
        .copied()
        .filter(|&(_, edges)| edges >= cfg.blowup_min_edges && edges > 0)
        .collect();

    let mut current_run = 0_u64;
    let mut max_run = 0_u64;
    for pair in filtered.windows(2) {
        let (b0, e0) = pair[0];
        let (b1, e1) = pair[1];
        if b1 == b0.saturating_add(1) && e0 > 0 {
            let ratio = e1 as f64 / e0 as f64;
            if ratio.is_finite() && ratio > ratio_threshold {
                current_run = current_run.saturating_add(1);
                if current_run > max_run {
                    max_run = current_run;
                }
            } else {
                current_run = 0;
            }
        } else {
            current_run = 0;
        }
    }
    let consecutive_ratio_triggered = max_run >= cfg.blowup_consecutive_batches;

    // Fit ln(E) vs t (exponential) and ln(E) vs ln(t) (polynomial) for batch >= 1.
    let exp_points: Vec<(f64, f64)> = filtered
        .iter()
        .filter(|&&(b, e)| b >= 1 && e > 0)
        .map(|&(b, e)| (b as f64, (e as f64).ln()))
        .collect();
    let poly_points: Vec<(f64, f64)> = filtered
        .iter()
        .filter(|&&(b, e)| b >= 1 && e > 0)
        .map(|&(b, e)| ((b as f64).ln(), (e as f64).ln()))
        .collect();

    let log2_r = r_max.log2();
    let doubling_threshold_batches = if log2_r.is_finite() && log2_r > 0.0 {
        let val = (2.0 / log2_r).ceil();
        val.is_finite().then_some(val)
    } else {
        None
    };

    let (exp_growth_rate, r2_exp, r2_poly, doubling_batches, fit_triggered) =
        if exp_points.len() >= 3 && poly_points.len() >= 3 {
            let (slope_exp, r2_e) = linear_ols_fixed_order(&exp_points);
            let (_, r2_p) = linear_ols_fixed_order(&poly_points);
            match (slope_exp, r2_e, r2_p, doubling_threshold_batches) {
                (Some(a_exp), Some(re), Some(rp), Some(thresh))
                    if a_exp.is_finite() && re.is_finite() && rp.is_finite() =>
                {
                    let doubling = if a_exp > 0.0 {
                        let d = core::f64::consts::LN_2 / a_exp;
                        d.is_finite().then_some(d)
                    } else {
                        None
                    };
                    let triggered = a_exp > 0.0
                        && re > rp + cfg.blowup_r2_margin
                        && doubling.is_some_and(|d| d < thresh);
                    (Some(a_exp), Some(re), Some(rp), doubling, triggered)
                }
                _ => (None, r2_e, r2_p, None, false),
            }
        } else {
            (None, None, None, None, false)
        };

    ExponentialBlowupReport {
        enabled: true,
        r_max,
        ratio_threshold: Some(ratio_threshold),
        sample_count_above_min_edges: filtered.len() as u64,
        max_consecutive_ratio_run: max_run,
        consecutive_ratio_triggered,
        r2_exp,
        r2_poly,
        exp_growth_rate,
        doubling_batches,
        doubling_threshold_batches,
        fit_triggered,
        detected: consecutive_ratio_triggered || fit_triggered,
    }
}

/// Report for Experiment D (hub blowup, edge cap, and short-cycle endurance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentDReport {
    pub track: TrackKind,
    pub max_batches: u64,
    pub batches_executed: u64,
    pub total_events_applied: u64,
    pub truncated_batches: u64,
    pub final_status: StepStatus,
    pub termination: TerminationClass,
    pub short_cycle: Option<ShortCycleHit>,
    pub initial_alive_edges: u64,
    pub final_alive_edges: u64,
    pub peak_alive_edges: u64,
    pub final_total_nodes: u64,
    pub final_active_nodes: u64,
    pub final_active_node_ratio: f64,
    pub min_active_node_ratio: f64,
    pub max_total_degree: u64,
    pub max_hub_ratio_observed: f64,
    pub saturation_samples: u64,
    pub mean_active_saturation: f64,
    pub causal_stats: CausalDagStats,
    #[serde(with = "hrs_rules::hex_u64")]
    pub final_state_hash: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub final_wl_hash: u64,
    pub exponential_blowup: ExponentialBlowupReport,
    pub passed_hard_gate: bool,
}

impl ExperimentDReport {
    /// Validates every floating-point field in this report is finite.
    pub fn ensure_finite(&self) -> Result<(), MetricsError> {
        ensure_finite(
            self.final_active_node_ratio,
            "experiment_d.final_active_node_ratio",
        )?;
        ensure_finite(
            self.min_active_node_ratio,
            "experiment_d.min_active_node_ratio",
        )?;
        ensure_finite(
            self.max_hub_ratio_observed,
            "experiment_d.max_hub_ratio_observed",
        )?;
        ensure_finite(
            self.mean_active_saturation,
            "experiment_d.mean_active_saturation",
        )?;
        ensure_finite(
            self.exponential_blowup.r_max,
            "experiment_d.exponential_blowup.r_max",
        )?;
        ensure_opt_finite(
            self.exponential_blowup.ratio_threshold,
            "experiment_d.exponential_blowup.ratio_threshold",
        )?;
        ensure_opt_finite(
            self.exponential_blowup.r2_exp,
            "experiment_d.exponential_blowup.r2_exp",
        )?;
        ensure_opt_finite(
            self.exponential_blowup.r2_poly,
            "experiment_d.exponential_blowup.r2_poly",
        )?;
        ensure_opt_finite(
            self.exponential_blowup.exp_growth_rate,
            "experiment_d.exponential_blowup.exp_growth_rate",
        )?;
        ensure_opt_finite(
            self.exponential_blowup.doubling_batches,
            "experiment_d.exponential_blowup.doubling_batches",
        )?;
        ensure_opt_finite(
            self.exponential_blowup.doubling_threshold_batches,
            "experiment_d.exponential_blowup.doubling_threshold_batches",
        )?;
        Ok(())
    }
}

/// Result of one `SeededRandom` control seed in `causal_drift_test`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CausalDriftSeedResult {
    #[serde(with = "hrs_rules::hex_u64")]
    pub seed: u64,
    pub actual_batch: u64,
    pub status: StepStatus,
    pub alive_edges: u64,
    pub total_nodes: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub state_hash: u64,
    pub tvd: f64,
}

/// Report for `causal_drift_test` comparing `OldestFirst` against fixed control seeds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CausalDriftReport {
    pub track: TrackKind,
    pub requested_batch: u64,
    pub actual_batch: u64,
    pub early_terminated: bool,
    pub reached_e_warm: Option<bool>,
    pub baseline_status: StepStatus,
    pub baseline_alive_edges: u64,
    pub baseline_total_nodes: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub baseline_state_hash: u64,
    pub seed_results: Vec<CausalDriftSeedResult>,
    pub tvd_mean: f64,
}

impl CausalDriftReport {
    /// Validates every floating-point field in this report is finite.
    pub fn ensure_finite(&self) -> Result<(), MetricsError> {
        for r in &self.seed_results {
            ensure_finite(r.tvd, "causal_drift.seed_result.tvd")?;
        }
        ensure_finite(self.tvd_mean, "causal_drift.tvd_mean")?;
        Ok(())
    }
}

/// Internal accumulator feeding Experiment D cleanly during a single simulation pass.
pub(crate) struct ExperimentDAccumulator<'a> {
    rule: &'a CompiledRule,
    track: TrackKind,
    limits: SafetyLimits,
    max_batches: u64,
    cfg: &'a ExperimentDConfig,
    detector: ShortCycleDetector,
    wl_scratch: WlScratch,
    last_wl_hash: u64,
    edge_series: Vec<(u64, u64)>,
    initial_alive_edges: u64,
    peak_alive_edges: u64,
    min_active_node_ratio: f64,
    max_hub_ratio_observed: f64,
    saturation_sum: f64,
    saturation_samples: u64,
    total_events_applied: u64,
    truncated_batches: u64,
    short_cycle: Option<ShortCycleHit>,
    termination: TerminationClass,
}

impl<'a> ExperimentDAccumulator<'a> {
    pub(crate) fn new(
        rule: &'a CompiledRule,
        track: TrackKind,
        limits: SafetyLimits,
        short_cycle_window: u64,
        cfg: &'a ExperimentDConfig,
        initial_view: hrs_core::UniverseView<'_>,
    ) -> Self {
        let max_batches = match track {
            TrackKind::Conservative => cfg.conservative_batches,
            TrackKind::BoundedExpanding => cfg.expanding_max_batches,
        };
        let initial_alive_edges = initial_view.alive_edge_count();
        let initial_active_ratio = active_ratio(initial_view);
        let initial_hub_ratio = hub_ratio(initial_view);
        let mut detector = ShortCycleDetector::new(short_cycle_window);
        let mut wl_scratch = WlScratch::default();
        let initial_wl = compute_wl_hash_with_scratch(initial_view, &mut wl_scratch);
        let _ = detector.observe(0, initial_wl);

        Self {
            rule,
            track,
            limits,
            max_batches,
            cfg,
            detector,
            wl_scratch,
            last_wl_hash: initial_wl,
            edge_series: vec![(0, initial_alive_edges)],
            initial_alive_edges,
            peak_alive_edges: initial_alive_edges,
            min_active_node_ratio: initial_active_ratio,
            max_hub_ratio_observed: initial_hub_ratio,
            saturation_sum: 0.0,
            saturation_samples: 0,
            total_events_applied: 0,
            truncated_batches: 0,
            short_cycle: None,
            termination: TerminationClass::Completed,
        }
    }

    pub(crate) fn max_batches(&self) -> u64 {
        self.max_batches
    }

    /// Records the result of a step and returns `true` if Experiment D should stop now.
    pub(crate) fn record_step(
        &mut self,
        outcome: hrs_core::StepOutcome,
        view: hrs_core::UniverseView<'_>,
    ) -> bool {
        if outcome.truncated_batch {
            self.truncated_batches = self.truncated_batches.saturating_add(1);
        }
        self.total_events_applied = self
            .total_events_applied
            .saturating_add(outcome.events_applied);

        if outcome.events_applied > 0 {
            let include_sat = match self.track {
                TrackKind::Conservative => outcome.alive_edges_before > 0,
                TrackKind::BoundedExpanding => {
                    outcome.alive_edges_before >= self.cfg.saturation_min_edges
                        && outcome.alive_edges_before > 0
                }
            };
            if include_sat {
                let sat = outcome.events_applied as f64 / outcome.alive_edges_before as f64;
                if sat.is_finite() {
                    self.saturation_sum += sat;
                    self.saturation_samples = self.saturation_samples.saturating_add(1);
                }
            }

            let step_num = view.step_count();
            self.edge_series.push((step_num, outcome.alive_edges_after));
            if outcome.alive_edges_after > self.peak_alive_edges {
                self.peak_alive_edges = outcome.alive_edges_after;
            }
            let ar = active_ratio(view);
            if ar < self.min_active_node_ratio {
                self.min_active_node_ratio = ar;
            }
            let hr = hub_ratio(view);
            if hr > self.max_hub_ratio_observed {
                self.max_hub_ratio_observed = hr;
            }

            let wl = compute_wl_hash_with_scratch(view, &mut self.wl_scratch);
            self.last_wl_hash = wl;
            if let Some(hit) = self.detector.observe(step_num, wl) {
                self.short_cycle = Some(hit);
                self.termination = TerminationClass::ShortCycleDetected;
                return true;
            }
        }

        match outcome.status {
            StepStatus::Active => {
                if self.track == TrackKind::BoundedExpanding
                    && outcome.alive_edges_after >= self.limits.e_hard
                {
                    self.termination = TerminationClass::EdgeLimitReached;
                    return true;
                }
                false
            }
            StepStatus::Frozen => {
                self.termination = if self.total_events_applied == 0 {
                    TerminationClass::NoInitialMatch
                } else {
                    TerminationClass::FrozenEarly
                };
                true
            }
            StepStatus::EdgeLimitReached => {
                self.termination = TerminationClass::EdgeLimitReached;
                true
            }
            StepStatus::HubBlowup => {
                self.termination = TerminationClass::HubBlowup;
                true
            }
            StepStatus::MatchBudgetExceeded(_) => {
                self.termination = TerminationClass::MatchBudgetExceeded;
                true
            }
            StepStatus::EventLogLimitReached => {
                self.termination = TerminationClass::EventLogLimitReached;
                true
            }
        }
    }

    pub(crate) fn finalize(self, final_view: hrs_core::UniverseView<'_>) -> ExperimentDReport {
        let mean_active_saturation = if self.saturation_samples == 0 {
            0.0
        } else {
            self.saturation_sum / (self.saturation_samples as f64)
        };
        let exponential_blowup = analyze_exponential_blowup(self.rule, &self.edge_series, self.cfg);
        let passed_hard_gate = match self.track {
            TrackKind::Conservative => self.termination == TerminationClass::Completed,
            TrackKind::BoundedExpanding => {
                matches!(
                    self.termination,
                    TerminationClass::Completed | TerminationClass::EdgeLimitReached
                ) && !exponential_blowup.detected
            }
        };
        debug_assert_eq!(self.last_wl_hash, crate::wl::compute_wl_hash(final_view));

        ExperimentDReport {
            track: self.track,
            max_batches: self.max_batches,
            batches_executed: final_view.step_count(),
            total_events_applied: self.total_events_applied,
            truncated_batches: self.truncated_batches,
            final_status: final_view.last_status(),
            termination: self.termination,
            short_cycle: self.short_cycle,
            initial_alive_edges: self.initial_alive_edges,
            final_alive_edges: final_view.alive_edge_count(),
            peak_alive_edges: self.peak_alive_edges,
            final_total_nodes: final_view.total_node_count(),
            final_active_nodes: final_view.active_node_count(),
            final_active_node_ratio: active_ratio(final_view),
            min_active_node_ratio: self.min_active_node_ratio,
            max_total_degree: final_view.max_total_degree(),
            max_hub_ratio_observed: self.max_hub_ratio_observed,
            saturation_samples: self.saturation_samples,
            mean_active_saturation,
            causal_stats: *final_view.causal_stats(),
            final_state_hash: final_view.state_hash(),
            final_wl_hash: self.last_wl_hash,
            exponential_blowup,
            passed_hard_gate,
        }
    }
}

/// Runs standalone Experiment D (`OldestFirst`, maximal disjoint batch).
pub fn run_experiment_d(
    rule: &CompiledRule,
    seed: &CompiledSeedGraph,
    track: TrackKind,
    limits: SafetyLimits,
    retention: RetentionMode,
    short_cycle_window: u64,
    cfg: &ExperimentDConfig,
) -> Result<ExperimentDReport, MetricsError> {
    limits.validate()?;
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

    let mut acc = ExperimentDAccumulator::new(
        rule,
        track,
        limits,
        short_cycle_window,
        cfg,
        universe.view(),
    );
    let max_batches = acc.max_batches();
    if track == TrackKind::BoundedExpanding && universe.view().alive_edge_count() >= limits.e_hard {
        acc.termination = TerminationClass::EdgeLimitReached;
    } else {
        for _ in 0..max_batches {
            let outcome = universe.step_batch();
            if acc.record_step(outcome, universe.view()) {
                break;
            }
        }
    }

    let report = acc.finalize(universe.view());
    report.ensure_finite()?;
    Ok(report)
}

/// Runs standalone `causal_drift_test` comparing `OldestFirst` against the configured
/// fixed control seeds (`SeededRandom`).
pub fn run_causal_drift_test(
    rule: &CompiledRule,
    seed: &CompiledSeedGraph,
    track: TrackKind,
    limits: SafetyLimits,
    retention: RetentionMode,
    e_warm: u64,
    cfg: &CausalDriftConfig,
) -> Result<CausalDriftReport, MetricsError> {
    limits.validate()?;
    if cfg.control_seeds.is_empty() {
        return Err(MetricsError::InvalidConfig(
            "causal_drift.control_seeds must be non-empty".to_owned(),
        ));
    }

    let mut baseline = Universe::new(
        rule.clone(),
        seed,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: retention,
            limits,
        },
    )?;

    let (requested_batch, reached_e_warm, early_terminated) = match track {
        TrackKind::Conservative => {
            let target = cfg.conservative_target_batch;
            let mut status = baseline.view().last_status();
            for _ in 0..target {
                let outcome = baseline.step_batch();
                status = outcome.status;
                if status != StepStatus::Active {
                    break;
                }
            }
            let early = baseline.view().step_count() < target || status != StepStatus::Active;
            (target, None, early)
        }
        TrackKind::BoundedExpanding => {
            let cap = cfg.expanding_warmup_max_batches;
            let mut reached = baseline.view().alive_edge_count() >= e_warm
                && baseline.view().alive_edge_count() <= limits.e_hard;
            let mut status = baseline.view().last_status();
            if !reached {
                for _ in 0..cap {
                    let outcome = baseline.step_batch();
                    status = outcome.status;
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
            let early = !reached || status != StepStatus::Active;
            (cap, Some(reached), early)
        }
    };

    let b_view = baseline.view();
    let baseline_dist = GraphProjection::from_view(b_view).degree_distribution();
    let baseline_meta = BaselineCrossSection {
        requested_batch,
        actual_batch: b_view.step_count(),
        early_terminated,
        reached_e_warm,
        status: b_view.last_status(),
        alive_edges: b_view.alive_edge_count(),
        total_nodes: b_view.total_node_count(),
        state_hash: b_view.state_hash(),
        degree_dist: baseline_dist,
    };

    run_causal_drift_from_baseline(rule, seed, track, limits, retention, cfg, baseline_meta)
}

pub(crate) struct BaselineCrossSection {
    pub requested_batch: u64,
    pub actual_batch: u64,
    pub early_terminated: bool,
    pub reached_e_warm: Option<bool>,
    pub status: StepStatus,
    pub alive_edges: u64,
    pub total_nodes: u64,
    pub state_hash: u64,
    pub degree_dist: DegreeDistribution,
}

pub(crate) fn run_causal_drift_from_baseline(
    rule: &CompiledRule,
    seed: &CompiledSeedGraph,
    track: TrackKind,
    limits: SafetyLimits,
    retention: RetentionMode,
    cfg: &CausalDriftConfig,
    baseline: BaselineCrossSection,
) -> Result<CausalDriftReport, MetricsError> {
    let mut seed_results = Vec::with_capacity(cfg.control_seeds.len());
    let mut tvd_sum = 0.0_f64;

    for &ctrl_seed in &cfg.control_seeds {
        let mut alt = Universe::new(
            rule.clone(),
            seed,
            EngineConfig {
                execution_mode: ExecutionMode::MaximalDisjointBatch,
                update_policy: UpdatePolicy::SeededRandom { seed: ctrl_seed },
                retention_mode: retention,
                limits,
            },
        )?;
        for _ in 0..baseline.actual_batch {
            let outcome = alt.step_batch();
            if outcome.status != StepStatus::Active {
                break;
            }
        }
        let alt_view = alt.view();
        let alt_dist = GraphProjection::from_view(alt_view).degree_distribution();
        let tvd = compute_degree_tvd(&baseline.degree_dist, &alt_dist);
        tvd_sum += tvd;
        seed_results.push(CausalDriftSeedResult {
            seed: ctrl_seed,
            actual_batch: alt_view.step_count(),
            status: alt_view.last_status(),
            alive_edges: alt_view.alive_edge_count(),
            total_nodes: alt_view.total_node_count(),
            state_hash: alt_view.state_hash(),
            tvd,
        });
    }

    let tvd_mean = if seed_results.is_empty() {
        0.0
    } else {
        (tvd_sum / (seed_results.len() as f64)).clamp(0.0, 1.0)
    };

    let report = CausalDriftReport {
        track,
        requested_batch: baseline.requested_batch,
        actual_batch: baseline.actual_batch,
        early_terminated: baseline.early_terminated,
        reached_e_warm: baseline.reached_e_warm,
        baseline_status: baseline.status,
        baseline_alive_edges: baseline.alive_edges,
        baseline_total_nodes: baseline.total_nodes,
        baseline_state_hash: baseline.state_hash,
        seed_results,
        tvd_mean,
    };
    report.ensure_finite()?;
    Ok(report)
}

fn active_ratio(view: hrs_core::UniverseView<'_>) -> f64 {
    let total = view.total_node_count();
    if total == 0 {
        0.0
    } else {
        (view.active_node_count() as f64 / total as f64).clamp(0.0, 1.0)
    }
}

fn hub_ratio(view: hrs_core::UniverseView<'_>) -> f64 {
    let edges = view.alive_edge_count();
    if edges == 0 {
        0.0
    } else {
        view.max_total_degree() as f64 / edges as f64
    }
}
