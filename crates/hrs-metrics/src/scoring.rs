use serde::{Deserialize, Serialize};

use crate::config::ScoringConfig;
use crate::error::{MetricsError, ensure_finite};
use crate::experiment_a::ExperimentAReport;
use crate::experiment_b::ExperimentBReport;
use crate::experiment_c::ExperimentCReport;
use crate::experiment_d::CausalDriftReport;

/// Normalized Stage 2 sub-scores (`[0.0, 1.0]`) and weighted `total_score` (`0..=100`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stage2Scores {
    pub active_balance: f64,
    pub defect_persistence: f64,
    pub light_cone_locality: f64,
    pub manifold_geometry_bonus: f64,
    pub causal_stability_bonus: f64,
    pub total_score: f64,
}

impl Stage2Scores {
    /// Ensures every score field is strictly finite.
    pub fn ensure_finite(&self) -> Result<(), MetricsError> {
        ensure_finite(self.active_balance, "scores.active_balance")?;
        ensure_finite(self.defect_persistence, "scores.defect_persistence")?;
        ensure_finite(self.light_cone_locality, "scores.light_cone_locality")?;
        ensure_finite(
            self.manifold_geometry_bonus,
            "scores.manifold_geometry_bonus",
        )?;
        ensure_finite(self.causal_stability_bonus, "scores.causal_stability_bonus")?;
        ensure_finite(self.total_score, "scores.total_score")?;
        Ok(())
    }
}

/// Trapezoidal mapping onto `[0.0, 1.0]`: `0` outside `[zero_low, zero_high]`,
/// `1` on `[plateau_low, plateau_high]`, linear ramps in between.
#[must_use]
pub fn trapezoid(
    x: f64,
    zero_low: f64,
    plateau_low: f64,
    plateau_high: f64,
    zero_high: f64,
) -> f64 {
    if !x.is_finite() || x <= zero_low || x >= zero_high {
        return 0.0;
    }
    if x >= plateau_low && x <= plateau_high {
        return 1.0;
    }
    if x < plateau_low {
        let span = plateau_low - zero_low;
        if span <= 0.0 {
            1.0
        } else {
            ((x - zero_low) / span).clamp(0.0, 1.0)
        }
    } else {
        let span = zero_high - plateau_high;
        if span <= 0.0 {
            1.0
        } else {
            ((zero_high - x) / span).clamp(0.0, 1.0)
        }
    }
}

/// Normalized `active_balance` sub-score (`verification-thresholds-scoring` §4).
#[must_use]
pub fn score_active_balance(mean_active_saturation: f64, cfg: &ScoringConfig) -> f64 {
    trapezoid(
        mean_active_saturation,
        cfg.active_zero_low,
        cfg.active_plateau_low,
        cfg.active_plateau_high,
        cfg.active_zero_high,
    )
}

/// Normalized `defect_persistence` sub-score capped against fragmentation inflation.
#[must_use]
pub fn score_defect_persistence(exp_c: &ExperimentCReport, cfg: &ScoringConfig) -> f64 {
    let life_part = (exp_c.longest_defect_life as f64 / cfg.defect_life_cap).clamp(0.0, 1.0);
    let count_part = (exp_c.stable_defect_count as f64 / cfg.defect_count_cap).clamp(0.0, 1.0);
    (0.5 * life_part + 0.5 * count_part).clamp(0.0, 1.0)
}

/// Normalized `light_cone_locality` sub-score (`0.0` when `|ΔE| == 0` or not executed).
#[must_use]
pub fn score_light_cone_locality(exp_b: &ExperimentBReport, cfg: &ScoringConfig) -> f64 {
    if !exp_b.executed || exp_b.delta_e_end == 0 {
        return 0.0;
    }
    let cov_term = (1.0 - exp_b.covered_ratio_end / cfg.light_cone_covered_cap).clamp(0.0, 1.0);
    let speed_excess = (exp_b.mean_front_speed - cfg.light_cone_speed_knee).max(0.0);
    let speed_term =
        (1.0 - speed_excess / cfg.light_cone_speed_span).clamp(cfg.light_cone_speed_floor, 1.0);
    (cov_term * speed_term).clamp(0.0, 1.0)
}

/// Normalized `manifold_geometry_bonus` soft sub-score.
///
/// Strictly returns `0.0` when `d_eff` or `r_squared` is `None` (`< min_valid_points`).
#[must_use]
pub fn score_manifold_geometry_bonus(exp_a: &ExperimentAReport, cfg: &ScoringConfig) -> f64 {
    let (Some(d_eff), Some(r2)) = (exp_a.d_eff, exp_a.r_squared) else {
        return 0.0;
    };
    if !d_eff.is_finite() || !r2.is_finite() || !exp_a.lcc_ratio.is_finite() {
        return 0.0;
    }
    let dim_score = trapezoid(
        d_eff,
        cfg.manifold_dim_zero_low,
        cfg.manifold_dim_plateau_low,
        cfg.manifold_dim_plateau_high,
        cfg.manifold_dim_zero_high,
    );
    let r2_score = ((r2 - cfg.manifold_r2_floor) / cfg.manifold_r2_span).clamp(0.0, 1.0);
    (dim_score * r2_score * exp_a.lcc_ratio.clamp(0.0, 1.0)).clamp(0.0, 1.0)
}

/// Normalized `causal_stability_bonus` soft sub-score based on mean 3-seed TVD.
#[must_use]
pub fn score_causal_stability_bonus(tvd_mean: f64, cfg: &ScoringConfig) -> f64 {
    if !tvd_mean.is_finite() {
        return 0.0;
    }
    (1.0 - tvd_mean / cfg.causal_stability_tvd_cap).clamp(0.0, 1.0)
}

/// Computes all Stage 2 sub-scores and the weighted 0..=100 total score in fixed order.
#[must_use]
pub fn compute_stage2_scores(
    mean_active_saturation: f64,
    exp_a: &ExperimentAReport,
    exp_b: &ExperimentBReport,
    exp_c: &ExperimentCReport,
    drift: &CausalDriftReport,
    cfg: &ScoringConfig,
) -> Stage2Scores {
    let active_balance = score_active_balance(mean_active_saturation, cfg);
    let defect_persistence = score_defect_persistence(exp_c, cfg);
    let light_cone_locality = score_light_cone_locality(exp_b, cfg);
    let manifold_geometry_bonus = score_manifold_geometry_bonus(exp_a, cfg);
    let causal_stability_bonus = score_causal_stability_bonus(drift.tvd_mean, cfg);

    let total_01 = active_balance * cfg.weight_active_balance
        + defect_persistence * cfg.weight_defect_persistence
        + light_cone_locality * cfg.weight_light_cone_locality
        + manifold_geometry_bonus * cfg.weight_manifold_geometry_bonus
        + causal_stability_bonus * cfg.weight_causal_stability_bonus;
    let total_score = (total_01 * 100.0).clamp(0.0, 100.0);

    Stage2Scores {
        active_balance,
        defect_persistence,
        light_cone_locality,
        manifold_geometry_bonus,
        causal_stability_bonus,
        total_score,
    }
}

/// Evaluates the `causal-logic-candidate` tag (`verification-thresholds-scoring` §5).
///
/// Requires all three conditions simultaneously:
/// 1. Fixed 3-seed mean `TVD <= max_tvd` (`0.10`).
/// 2. Experiment B executed, passed hard gate, finite non-zero propagation (`delta_e_end > 0`,
///    `r_front_end > 0`), and `covered_ratio_end < max_covered_ratio` (`0.60`).
/// 3. Experiment C found `>= min_stable_defects` (`1`) dynamically interacting stable defects.
#[must_use]
pub fn is_causal_logic_candidate(
    exp_b: &ExperimentBReport,
    exp_c: &ExperimentCReport,
    drift: &CausalDriftReport,
    cfg: &ScoringConfig,
) -> bool {
    let low_tvd = drift.tvd_mean.is_finite() && drift.tvd_mean <= cfg.causal_logic_max_tvd;
    let local_light_cone = exp_b.executed
        && exp_b.passed_hard_gate
        && exp_b.delta_e_end > 0
        && exp_b.r_front_end > 0
        && exp_b.covered_ratio_end.is_finite()
        && exp_b.covered_ratio_end < cfg.causal_logic_max_covered_ratio;
    let has_defect = exp_c.stable_defect_count >= cfg.causal_logic_min_stable_defects;
    low_tvd && local_light_cone && has_defect
}
