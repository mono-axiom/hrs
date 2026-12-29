use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::history::CausalDagStats;

/// Default sliding-window event retention capacity (`causal-history-retention`).
pub const DEFAULT_SLIDING_WINDOW_CAPACITY: u64 = 10_000;

/// Simulation stepping mode (`batch-oldest-first-policy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Maximal edge-disjoint batch with intra-batch sync isolation (default).
    #[default]
    MaximalDisjointBatch,
    /// Single rewrite event per step (debugging / fine-grained causal tracing).
    SingleEvent,
}

/// Deterministic conflict-resolution policy (`batch-oldest-first-policy`).
///
/// v0.1 deliberately omits `Earliest-Ready (FIFO)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdatePolicy {
    /// Total-order key `(sorted_asc(consumed_EdgeIds), ordered_LHS_EdgeIds)`.
    #[default]
    OldestFirst,
    /// Canonical `Oldest-First` sort followed by zero-dependency `SplitMix64` shuffle.
    SeededRandom {
        #[serde(with = "hrs_rules::hex_u64")]
        seed: u64,
    },
}

/// Three-tier causal history retention policy (`causal-history-retention`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RetentionMode {
    /// Dead edges reclaimed, zero event records stored; `O(|E_alive|)` memory.
    MetricsOnly,
    /// Ring buffer holding at most the newest `capacity` events; `O(|E_alive| + N)`.
    SlidingWindow { capacity: u64 },
    /// Complete causal DAG bounded strictly by `SafetyLimits::max_full_event_log`.
    Full,
}

impl Default for RetentionMode {
    fn default() -> Self {
        Self::SlidingWindow {
            capacity: DEFAULT_SLIDING_WINDOW_CAPACITY,
        }
    }
}

/// Exact integer rational threshold (`numerator / denominator`) used in place of
/// floating-point ratios inside `hrs-core` (`INV-04`, `NFR-01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RatioU64 {
    pub numerator: u64,
    pub denominator: u64,
}

impl RatioU64 {
    /// Constructs a validated ratio (`denominator > 0`).
    pub fn new(numerator: u64, denominator: u64) -> Result<Self, CoreError> {
        if denominator == 0 {
            return Err(CoreError::InvalidConfig(
                "max_hub_ratio denominator must be > 0".to_owned(),
            ));
        }
        Ok(Self {
            numerator,
            denominator,
        })
    }

    /// Validates that `denominator > 0`.
    pub fn validate(self) -> Result<(), CoreError> {
        if self.denominator == 0 {
            return Err(CoreError::InvalidConfig(
                "max_hub_ratio denominator must be > 0".to_owned(),
            ));
        }
        Ok(())
    }

    /// Returns `true` strictly iff `count / total > numerator / denominator`,
    /// computed via exact `u128` cross-multiplication (`total > 0` assumed).
    #[must_use]
    pub const fn exceeds(self, count: u64, total: u64) -> bool {
        if total == 0 || self.denominator == 0 {
            return false;
        }
        let lhs = (count as u128) * (self.denominator as u128);
        let rhs = (total as u128) * (self.numerator as u128);
        lhs > rhs
    }
}

/// Configurable resource safety brakes (Standard Balanced Profile defaults from
/// `verification-thresholds-scoring`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafetyLimits {
    /// Global hard alive-edge cap (`E_hard`, default `20_000`).
    pub e_hard: u64,
    /// Maximum total-degree share (`in_deg + out_deg`) / `alive_edges` (default `20/100`).
    pub max_hub_ratio: RatioU64,
    /// Minimum alive edge count before `HubBlowup` activates (default `100`).
    pub hub_min_edges: u64,
    /// Single-step backtracking expansion budget (default `50_000`).
    pub max_backtrack_steps: u64,
    /// Single-step candidate match storage budget (default `50_000`).
    pub max_candidates_per_step: u64,
    /// Event log hard cap in `RetentionMode::Full` (default `200_000`).
    pub max_full_event_log: u64,
}

impl Default for SafetyLimits {
    fn default() -> Self {
        Self {
            e_hard: 20_000,
            max_hub_ratio: RatioU64 {
                numerator: 20,
                denominator: 100,
            },
            hub_min_edges: 100,
            max_backtrack_steps: 50_000,
            max_candidates_per_step: 50_000,
            max_full_event_log: 200_000,
        }
    }
}

impl SafetyLimits {
    /// Validates safety limits prior to constructing or resuming a [`crate::Universe`].
    pub fn validate(&self) -> Result<(), CoreError> {
        self.max_hub_ratio.validate()?;
        Ok(())
    }
}

/// Complete engine configuration passed to [`crate::Universe::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineConfig {
    pub execution_mode: ExecutionMode,
    pub update_policy: UpdatePolicy,
    pub retention_mode: RetentionMode,
    pub limits: SafetyLimits,
}

impl EngineConfig {
    /// Validates all nested configuration fields.
    pub fn validate(&self) -> Result<(), CoreError> {
        self.limits.validate()
    }
}

/// Diagnostic sub-reason for [`StepStatus::MatchBudgetExceeded`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchBudgetReason {
    BacktrackStepsExceeded,
    CandidateCapExceeded,
}

/// Neutral structured status returned by `hrs-core` after each step (`FR-07`, `INV-06`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum StepStatus {
    Active,
    Frozen,
    EdgeLimitReached,
    HubBlowup,
    MatchBudgetExceeded(MatchBudgetReason),
    EventLogLimitReached,
}

/// Result of a single batch or single-event step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepOutcome {
    pub status: StepStatus,
    pub step_index: u64,
    pub events_applied: u64,
    pub truncated_batch: bool,
    pub alive_edges_before: u64,
    pub alive_edges_after: u64,
}

/// Summary returned by [`crate::Universe::run_steps`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub status: StepStatus,
    pub steps_requested: u64,
    pub steps_executed: u64,
    pub total_events_applied: u64,
    pub alive_edges: u64,
    pub total_nodes: u64,
    pub active_nodes: u64,
    pub max_total_degree: u64,
    pub causal_stats: CausalDagStats,
    #[serde(with = "hrs_rules::hex_u64")]
    pub state_hash: u64,
}
