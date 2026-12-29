use hrs_core::SafetyLimits;
use hrs_rules::SCHEMA_VERSION;
use hrs_rules::schema::validate_schema_version;
use serde::{Deserialize, Serialize};

use crate::error::MetricsError;

/// Evaluation track distinguishing conservative and bounded-expanding rules
/// (`dual-track-cardinality`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Conservative,
    BoundedExpanding,
}

/// Configurable parameters for Experiment A (manifold dimension emergence).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentAConfig {
    pub max_samples: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub sample_seed: u64,
    pub min_radius: u64,
    pub max_volume_fraction: f64,
    pub min_valid_points: u64,
    pub conservative_eval_batch: u64,
}

impl Default for ExperimentAConfig {
    fn default() -> Self {
        Self {
            max_samples: 64,
            sample_seed: 0x0000_0000_0000_00a1,
            min_radius: 2,
            max_volume_fraction: 0.5,
            min_valid_points: 3,
            conservative_eval_batch: 200,
        }
    }
}

/// Configurable parameters for Experiment B (light cone & local perturbation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentBConfig {
    pub conservative_warmup_batches: u64,
    pub expanding_warmup_max_batches: u64,
    pub expanding_window_batches: u64,
    pub conservative_min_window: u64,
    pub conservative_max_window: u64,
    pub conservative_diameter_factor: f64,
    pub exact_diameter_max_nodes: u64,
    pub diameter_sample_nodes: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub diameter_sample_seed: u64,
    pub early_checkpoint_batches: u64,
    pub max_covered_ratio: f64,
    pub max_early_front_speed: f64,
}

impl Default for ExperimentBConfig {
    fn default() -> Self {
        Self {
            conservative_warmup_batches: 100,
            expanding_warmup_max_batches: 200,
            expanding_window_batches: 20,
            conservative_min_window: 5,
            conservative_max_window: 20,
            conservative_diameter_factor: 0.6,
            exact_diameter_max_nodes: 512,
            diameter_sample_nodes: 64,
            diameter_sample_seed: 0x0000_0000_0000_00b1,
            early_checkpoint_batches: 5,
            max_covered_ratio: 0.80,
            max_early_front_speed: 3.0,
        }
    }
}

/// Configurable parameters for Experiment C (topological defect persistence).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentCConfig {
    pub degree_sigma_multiplier: f64,
    pub max_cluster_active_ratio: f64,
    pub min_jaccard: f64,
    pub min_stable_lifespan: u64,
}

impl Default for ExperimentCConfig {
    fn default() -> Self {
        Self {
            degree_sigma_multiplier: 2.0,
            max_cluster_active_ratio: 0.15,
            min_jaccard: 0.30,
            min_stable_lifespan: 10,
        }
    }
}

/// Configurable parameters for Experiment D (hub, blowup, and short-cycle endurance).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExperimentDConfig {
    pub conservative_batches: u64,
    pub expanding_max_batches: u64,
    pub saturation_min_edges: u64,
    pub blowup_min_edges: u64,
    pub blowup_consecutive_batches: u64,
    pub blowup_ratio_fraction: f64,
    pub blowup_r2_margin: f64,
}

impl Default for ExperimentDConfig {
    fn default() -> Self {
        Self {
            conservative_batches: 1_000,
            expanding_max_batches: 500,
            saturation_min_edges: 100,
            blowup_min_edges: 100,
            blowup_consecutive_batches: 5,
            blowup_ratio_fraction: 0.70,
            blowup_r2_margin: 0.05,
        }
    }
}

/// Configurable parameters for `causal_drift_test` (TVD order sensitivity).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CausalDriftConfig {
    #[serde(with = "crate::hex_u64_vec")]
    pub control_seeds: Vec<u64>,
    pub conservative_target_batch: u64,
    pub expanding_warmup_max_batches: u64,
}

impl Default for CausalDriftConfig {
    fn default() -> Self {
        Self {
            control_seeds: vec![
                0x0000_0000_0000_0001,
                0x0000_0000_0000_0002,
                0x0000_0000_0000_0003,
            ],
            conservative_target_batch: 200,
            expanding_warmup_max_batches: 200,
        }
    }
}

/// Stage 2 weights, normalization breakpoints, and `causal-logic-candidate` thresholds
/// (`verification-thresholds-scoring` §4–§5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScoringConfig {
    pub weight_active_balance: f64,
    pub weight_defect_persistence: f64,
    pub weight_light_cone_locality: f64,
    pub weight_manifold_geometry_bonus: f64,
    pub weight_causal_stability_bonus: f64,

    pub active_zero_low: f64,
    pub active_plateau_low: f64,
    pub active_plateau_high: f64,
    pub active_zero_high: f64,

    pub defect_life_cap: f64,
    pub defect_count_cap: f64,

    pub light_cone_covered_cap: f64,
    pub light_cone_speed_knee: f64,
    pub light_cone_speed_span: f64,
    pub light_cone_speed_floor: f64,

    pub manifold_dim_zero_low: f64,
    pub manifold_dim_plateau_low: f64,
    pub manifold_dim_plateau_high: f64,
    pub manifold_dim_zero_high: f64,
    pub manifold_r2_floor: f64,
    pub manifold_r2_span: f64,

    pub causal_stability_tvd_cap: f64,

    pub causal_logic_max_tvd: f64,
    pub causal_logic_max_covered_ratio: f64,
    pub causal_logic_min_stable_defects: u64,
}

impl Default for ScoringConfig {
    fn default() -> Self {
        Self {
            weight_active_balance: 0.25,
            weight_defect_persistence: 0.25,
            weight_light_cone_locality: 0.20,
            weight_manifold_geometry_bonus: 0.15,
            weight_causal_stability_bonus: 0.15,

            active_zero_low: 0.0,
            active_plateau_low: 0.10,
            active_plateau_high: 0.25,
            active_zero_high: 0.50,

            defect_life_cap: 50.0,
            defect_count_cap: 5.0,

            light_cone_covered_cap: 0.80,
            light_cone_speed_knee: 1.5,
            light_cone_speed_span: 2.5,
            light_cone_speed_floor: 0.2,

            manifold_dim_zero_low: 0.5,
            manifold_dim_plateau_low: 1.5,
            manifold_dim_plateau_high: 3.5,
            manifold_dim_zero_high: 4.5,
            manifold_r2_floor: 0.50,
            manifold_r2_span: 0.35,

            causal_stability_tvd_cap: 0.50,

            causal_logic_max_tvd: 0.10,
            causal_logic_max_covered_ratio: 0.60,
            causal_logic_min_stable_defects: 1,
        }
    }
}

/// Complete externalizable configuration profile for `hrs-metrics`.
///
/// Defaults match the Standard Balanced Profile in `verification-thresholds-scoring`.
/// Every report echoes this configuration back into JSON for full auditability.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricsConfig {
    pub schema_version: String,
    pub e_warm: u64,
    pub short_cycle_window: u64,
    pub experiment_a: ExperimentAConfig,
    pub experiment_b: ExperimentBConfig,
    pub experiment_c: ExperimentCConfig,
    pub experiment_d: ExperimentDConfig,
    pub causal_drift: CausalDriftConfig,
    pub scoring: ScoringConfig,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION.to_owned(),
            e_warm: 2_000,
            short_cycle_window: 32,
            experiment_a: ExperimentAConfig::default(),
            experiment_b: ExperimentBConfig::default(),
            experiment_c: ExperimentCConfig::default(),
            experiment_d: ExperimentDConfig::default(),
            causal_drift: CausalDriftConfig::default(),
            scoring: ScoringConfig::default(),
        }
    }
}

impl MetricsConfig {
    /// Parses a `MetricsConfig` from JSON text without silently ignoring unknown fields.
    pub fn from_json_str(json: &str) -> Result<Self, MetricsError> {
        serde_json::from_str(json).map_err(|err| MetricsError::Json(err.to_string()))
    }

    /// Serializes this config as deterministic pretty UTF-8 JSON with LF trailing newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, MetricsError> {
        let mut out = serde_json::to_string_pretty(self)
            .map_err(|err| MetricsError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }

    /// Validates schema version, numeric bounds, and compatibility with `limits` and `track`.
    pub fn validate(&self, limits: &SafetyLimits, track: TrackKind) -> Result<(), MetricsError> {
        validate_schema_version(&self.schema_version)?;

        if self.short_cycle_window == 0 {
            return Err(MetricsError::InvalidConfig(
                "short_cycle_window must be >= 1".to_owned(),
            ));
        }
        if track == TrackKind::BoundedExpanding && (self.e_warm == 0 || self.e_warm > limits.e_hard)
        {
            return Err(MetricsError::InvalidConfig(format!(
                "e_warm ({}) must satisfy 1 <= e_warm <= e_hard ({})",
                self.e_warm, limits.e_hard
            )));
        }

        self.validate_experiment_a()?;
        self.validate_experiment_b()?;
        self.validate_experiment_c()?;
        self.validate_experiment_d()?;
        self.validate_causal_drift()?;
        self.validate_scoring()?;
        Ok(())
    }

    fn validate_experiment_a(&self) -> Result<(), MetricsError> {
        let a = &self.experiment_a;
        if a.max_samples == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_a.max_samples must be >= 1".to_owned(),
            ));
        }
        if a.min_radius == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_a.min_radius must be >= 1".to_owned(),
            ));
        }
        if a.min_valid_points < 2 {
            return Err(MetricsError::InvalidConfig(
                "experiment_a.min_valid_points must be >= 2".to_owned(),
            ));
        }
        if !a.max_volume_fraction.is_finite()
            || a.max_volume_fraction <= 0.0
            || a.max_volume_fraction > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "experiment_a.max_volume_fraction must be in (0.0, 1.0]".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_experiment_b(&self) -> Result<(), MetricsError> {
        let b = &self.experiment_b;
        if b.expanding_window_batches == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_b.expanding_window_batches must be >= 1".to_owned(),
            ));
        }
        if b.conservative_min_window == 0 || b.conservative_min_window > b.conservative_max_window {
            return Err(MetricsError::InvalidConfig(
                "experiment_b conservative window must satisfy 1 <= min <= max".to_owned(),
            ));
        }
        if !b.conservative_diameter_factor.is_finite() || b.conservative_diameter_factor <= 0.0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_b.conservative_diameter_factor must be finite and > 0.0".to_owned(),
            ));
        }
        if b.diameter_sample_nodes == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_b.diameter_sample_nodes must be >= 1".to_owned(),
            ));
        }
        if b.early_checkpoint_batches == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_b.early_checkpoint_batches must be >= 1".to_owned(),
            ));
        }
        if !b.max_covered_ratio.is_finite()
            || b.max_covered_ratio <= 0.0
            || b.max_covered_ratio > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "experiment_b.max_covered_ratio must be in (0.0, 1.0]".to_owned(),
            ));
        }
        if !b.max_early_front_speed.is_finite() || b.max_early_front_speed <= 0.0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_b.max_early_front_speed must be finite and > 0.0".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_experiment_c(&self) -> Result<(), MetricsError> {
        let c = &self.experiment_c;
        if !c.degree_sigma_multiplier.is_finite() || c.degree_sigma_multiplier < 0.0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_c.degree_sigma_multiplier must be finite and >= 0.0".to_owned(),
            ));
        }
        if !c.max_cluster_active_ratio.is_finite()
            || c.max_cluster_active_ratio <= 0.0
            || c.max_cluster_active_ratio > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "experiment_c.max_cluster_active_ratio must be in (0.0, 1.0]".to_owned(),
            ));
        }
        if !c.min_jaccard.is_finite() || c.min_jaccard <= 0.0 || c.min_jaccard > 1.0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_c.min_jaccard must be in (0.0, 1.0]".to_owned(),
            ));
        }
        if c.min_stable_lifespan == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_c.min_stable_lifespan must be >= 1".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_experiment_d(&self) -> Result<(), MetricsError> {
        let d = &self.experiment_d;
        if d.blowup_consecutive_batches == 0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_d.blowup_consecutive_batches must be >= 1".to_owned(),
            ));
        }
        if !d.blowup_ratio_fraction.is_finite()
            || d.blowup_ratio_fraction <= 0.0
            || d.blowup_ratio_fraction > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "experiment_d.blowup_ratio_fraction must be in (0.0, 1.0]".to_owned(),
            ));
        }
        if !d.blowup_r2_margin.is_finite() || d.blowup_r2_margin < 0.0 {
            return Err(MetricsError::InvalidConfig(
                "experiment_d.blowup_r2_margin must be finite and >= 0.0".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_causal_drift(&self) -> Result<(), MetricsError> {
        if self.causal_drift.control_seeds.is_empty() {
            return Err(MetricsError::InvalidConfig(
                "causal_drift.control_seeds must be non-empty".to_owned(),
            ));
        }
        Ok(())
    }

    fn validate_scoring(&self) -> Result<(), MetricsError> {
        let s = &self.scoring;
        let weights = [
            s.weight_active_balance,
            s.weight_defect_persistence,
            s.weight_light_cone_locality,
            s.weight_manifold_geometry_bonus,
            s.weight_causal_stability_bonus,
        ];
        let mut weight_sum = 0.0_f64;
        for w in weights {
            if !w.is_finite() || w < 0.0 {
                return Err(MetricsError::InvalidConfig(
                    "scoring weights must be finite and >= 0.0".to_owned(),
                ));
            }
            weight_sum += w;
        }
        if weight_sum <= 0.0 {
            return Err(MetricsError::InvalidConfig(
                "sum of scoring weights must be > 0.0".to_owned(),
            ));
        }

        validate_trapezoid(
            "scoring.active_*",
            s.active_zero_low,
            s.active_plateau_low,
            s.active_plateau_high,
            s.active_zero_high,
        )?;
        validate_trapezoid(
            "scoring.manifold_dim_*",
            s.manifold_dim_zero_low,
            s.manifold_dim_plateau_low,
            s.manifold_dim_plateau_high,
            s.manifold_dim_zero_high,
        )?;

        let positive_finite = [
            ("scoring.defect_life_cap", s.defect_life_cap),
            ("scoring.defect_count_cap", s.defect_count_cap),
            ("scoring.light_cone_covered_cap", s.light_cone_covered_cap),
            ("scoring.light_cone_speed_span", s.light_cone_speed_span),
            ("scoring.manifold_r2_span", s.manifold_r2_span),
            (
                "scoring.causal_stability_tvd_cap",
                s.causal_stability_tvd_cap,
            ),
        ];
        for (name, val) in positive_finite {
            if !val.is_finite() || val <= 0.0 {
                return Err(MetricsError::InvalidConfig(format!(
                    "{name} must be finite and > 0.0"
                )));
            }
        }
        if !s.light_cone_speed_knee.is_finite() || s.light_cone_speed_knee < 0.0 {
            return Err(MetricsError::InvalidConfig(
                "scoring.light_cone_speed_knee must be finite and >= 0.0".to_owned(),
            ));
        }
        if !s.light_cone_speed_floor.is_finite()
            || s.light_cone_speed_floor < 0.0
            || s.light_cone_speed_floor > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "scoring.light_cone_speed_floor must be in [0.0, 1.0]".to_owned(),
            ));
        }
        if !s.manifold_r2_floor.is_finite()
            || s.manifold_r2_floor < 0.0
            || s.manifold_r2_floor >= 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "scoring.manifold_r2_floor must be in [0.0, 1.0)".to_owned(),
            ));
        }
        if !s.causal_logic_max_tvd.is_finite()
            || s.causal_logic_max_tvd < 0.0
            || s.causal_logic_max_tvd > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "scoring.causal_logic_max_tvd must be in [0.0, 1.0]".to_owned(),
            ));
        }
        if !s.causal_logic_max_covered_ratio.is_finite()
            || s.causal_logic_max_covered_ratio <= 0.0
            || s.causal_logic_max_covered_ratio > 1.0
        {
            return Err(MetricsError::InvalidConfig(
                "scoring.causal_logic_max_covered_ratio must be in (0.0, 1.0]".to_owned(),
            ));
        }
        Ok(())
    }
}

fn validate_trapezoid(
    label: &str,
    zero_low: f64,
    plateau_low: f64,
    plateau_high: f64,
    zero_high: f64,
) -> Result<(), MetricsError> {
    if !zero_low.is_finite()
        || !plateau_low.is_finite()
        || !plateau_high.is_finite()
        || !zero_high.is_finite()
    {
        return Err(MetricsError::InvalidConfig(format!(
            "{label} breakpoints must be finite"
        )));
    }
    if !(zero_low <= plateau_low && plateau_low <= plateau_high && plateau_high <= zero_high) {
        return Err(MetricsError::InvalidConfig(format!(
            "{label} breakpoints must be non-decreasing"
        )));
    }
    Ok(())
}
