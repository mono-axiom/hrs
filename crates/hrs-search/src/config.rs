use hrs_core::SafetyLimits;
use hrs_metrics::{MetricsConfig, TrackKind};
use hrs_rules::SCHEMA_VERSION;
use hrs_rules::schema::validate_schema_version;
use serde::{Deserialize, Serialize};

use crate::error::SearchError;

/// Which evaluation track(s) to run during rule discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackSelection {
    #[default]
    Both,
    Conservative,
    BoundedExpanding,
}

impl TrackSelection {
    #[must_use]
    pub const fn includes_conservative(self) -> bool {
        matches!(self, Self::Both | Self::Conservative)
    }

    #[must_use]
    pub const fn includes_expanding(self) -> bool {
        matches!(self, Self::Both | Self::BoundedExpanding)
    }
}

/// Multi-seed admission policy for Stage 1 -> Stage 2 and Stage 2 hard gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiSeedGatePolicy {
    /// Advance/admit a rule if at least one applicable seed passes.
    /// All applicable seeds remain recorded in `per_seed_summaries`.
    #[default]
    AnyApplicable,
    /// Advance/admit a rule only if every applicable seed passes.
    AllApplicable,
}

/// Policy controlling automatic fallback pool escalation (`single-rule-binary-arity`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackPolicy {
    /// Escalate a track if combined discovery passing count `< min_exit_candidates`
    /// OR that track has `0` discovery passing candidates.
    #[default]
    Auto,
    /// Escalate only while combined discovery passing count `< min_exit_candidates`.
    GlobalDeficitOnly,
    /// Always run Fallback1 and Fallback2 on every requested track.
    Always,
    /// Never escalate past Primary (plus benchmarks/baselines if enabled).
    Never,
}

/// Pool stage tag distinguishing benchmarks/baselines from discovery and fallback pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolStage {
    BaselineControl,
    BenchmarkControl,
    Primary,
    Fallback1,
    Fallback2,
}

impl PoolStage {
    /// Returns `true` for primary and fallback discovery pools (excluded for controls/benchmarks
    /// so exit-gate counting cannot be masked by known reference rules).
    #[must_use]
    pub const fn is_discovery_pool(self) -> bool {
        matches!(self, Self::Primary | Self::Fallback1 | Self::Fallback2)
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BaselineControl => "baseline_control",
            Self::BenchmarkControl => "benchmark_control",
            Self::Primary => "primary",
            Self::Fallback1 => "fallback1",
            Self::Fallback2 => "fallback2",
        }
    }
}

/// Configurable candidate filter rules belonging strictly to `hrs-search`
/// (`graph-matching-semantics` — never hardcoded in `hrs-rules`/`hrs-core`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateFilterConfig {
    pub injective: bool,
    pub allow_self_loops: bool,
    pub allow_duplicate_lhs_edges: bool,
    pub allow_duplicate_rhs_edges: bool,
    pub require_rhs_weakly_connected: bool,
    pub require_all_new_vars_used: bool,
}

impl CandidateFilterConfig {
    /// Strict first-round search filter (`graph-matching-semantics` §3).
    #[must_use]
    pub const fn strict_first_round() -> Self {
        Self {
            injective: true,
            allow_self_loops: false,
            allow_duplicate_lhs_edges: false,
            allow_duplicate_rhs_edges: false,
            require_rhs_weakly_connected: true,
            require_all_new_vars_used: true,
        }
    }
}

impl Default for CandidateFilterConfig {
    fn default() -> Self {
        Self::strict_first_round()
    }
}

/// Pool sizing and sampling budgets for benchmarks and fallback pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolBudgetConfig {
    pub include_benchmarks: bool,
    pub conservative_fallback1_relaxed_multiedge_samples: u64,
    pub conservative_fallback2_4to4_samples: u64,
    pub expanding_fallback2_3to4_samples: u64,
    pub max_rules_per_pool: Option<u64>,
}

impl Default for PoolBudgetConfig {
    fn default() -> Self {
        Self {
            include_benchmarks: true,
            conservative_fallback1_relaxed_multiedge_samples: 400,
            conservative_fallback2_4to4_samples: 500,
            expanding_fallback2_3to4_samples: 500,
            max_rules_per_pool: None,
        }
    }
}

/// Externalizable configuration for `hrs-search` (`NFR-05`, `verification-thresholds-scoring`).
///
/// `worker_threads` is always explicitly supplied by the caller (`hrs-cli` handles
/// `available_parallelism()` detection so `hrs-search` remains strictly pure).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchConfig {
    pub schema_version: String,
    pub tracks: TrackSelection,
    #[serde(default = "default_worker_threads")]
    pub worker_threads: usize,
    pub stage1_batches: u64,
    pub min_exit_candidates: u64,
    pub top_k_per_track: u64,
    pub multi_seed_gate: MultiSeedGatePolicy,
    pub fallback_policy: FallbackPolicy,
    pub filter: CandidateFilterConfig,
    pub budgets: PoolBudgetConfig,
    #[serde(with = "hrs_rules::hex_u64")]
    pub sampling_seed: u64,
    pub limits: SafetyLimits,
    pub metrics: MetricsConfig,
}

const fn default_worker_threads() -> usize {
    1
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION.to_owned(),
            tracks: TrackSelection::Both,
            worker_threads: 1,
            stage1_batches: 200,
            min_exit_candidates: 3,
            top_k_per_track: 20,
            multi_seed_gate: MultiSeedGatePolicy::AnyApplicable,
            fallback_policy: FallbackPolicy::Auto,
            filter: CandidateFilterConfig::strict_first_round(),
            budgets: PoolBudgetConfig::default(),
            sampling_seed: 0x0000_0000_0000_1301,
            limits: SafetyLimits::default(),
            metrics: MetricsConfig::default(),
        }
    }
}

impl SearchConfig {
    /// Parses a `SearchConfig` from JSON without silently ignoring unknown fields.
    pub fn from_json_str(json: &str) -> Result<Self, SearchError> {
        serde_json::from_str(json).map_err(|err| SearchError::Json(err.to_string()))
    }

    /// Serializes this configuration as pretty UTF-8 JSON with trailing LF.
    pub fn to_pretty_json_lf(&self) -> Result<String, SearchError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|err| SearchError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }

    /// Validates schema version, worker bounds, budgets, safety limits, and nested metrics config.
    pub fn validate(&self) -> Result<(), SearchError> {
        validate_schema_version(&self.schema_version)?;

        if self.worker_threads == 0 {
            return Err(SearchError::InvalidConfig(
                "worker_threads must be >= 1".to_owned(),
            ));
        }
        if self.stage1_batches == 0 {
            return Err(SearchError::InvalidConfig(
                "stage1_batches must be >= 1".to_owned(),
            ));
        }
        if self.min_exit_candidates == 0 {
            return Err(SearchError::InvalidConfig(
                "min_exit_candidates must be >= 1".to_owned(),
            ));
        }
        if self.top_k_per_track == 0 {
            return Err(SearchError::InvalidConfig(
                "top_k_per_track must be >= 1".to_owned(),
            ));
        }
        if matches!(self.budgets.max_rules_per_pool, Some(0)) {
            return Err(SearchError::InvalidConfig(
                "budgets.max_rules_per_pool must be >= 1 when specified".to_owned(),
            ));
        }

        self.limits.validate()?;
        if self.tracks.includes_conservative() {
            self.metrics
                .validate(&self.limits, TrackKind::Conservative)?;
        }
        if self.tracks.includes_expanding() {
            self.metrics
                .validate(&self.limits, TrackKind::BoundedExpanding)?;
        }
        Ok(())
    }
}
