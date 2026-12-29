#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types, clippy::disallowed_methods)]

//! Dual-track rule enumeration, synchronous canonical/reverse-dual deduplication,
//! three-layer filtering funnel, deterministic parallel evaluation, and Rule Atlas /
//! CSV reporting for `mono-axiom/hrs` (`FR-02`, `FR-10`, `NFR-01`, `NFR-05`).
//!
//! Strictly pure in-memory crate: forbids `std::fs`, `std::time`, `std::env`,
//! `HashMap`, `HashSet`, `RandomState`, and `unsafe`. Callers (such as `hrs-cli`)
//! own all I/O and explicit `worker_threads` selection.

pub mod canonical;
pub mod config;
pub mod enumerate;
pub mod error;
pub mod parallel;
pub mod pipeline;
pub mod report;
pub mod seeds;
pub mod stage1;
pub mod stage2;

pub use canonical::{
    BinaryRuleTemplate, CanonicalRule, CanonicalRuleKey, FilterRejection, canonicalize_lhs,
    canonicalize_rule, canonicalize_rule_spec, check_candidate_filter, format_canonical_key,
    format_lhs_shape_id, has_duplicate_edge, is_lhs_valid_and_weakly_connected, is_strict_noop,
    reverse_dual_rule_spec, template_to_rule_spec,
};
pub use config::{
    CandidateFilterConfig, FallbackPolicy, MultiSeedGatePolicy, PoolBudgetConfig, PoolStage,
    SearchConfig, TrackSelection,
};
pub use enumerate::{
    CanonicalLhsShape, EnumeratedCandidate, PoolEnumerationOutput, PoolStage0Summary,
    build_expanding_benchmark_2to4, enumerate_canonical_lhs_shapes,
    enumerate_conservative_baseline_2to2, enumerate_conservative_fallback1a_non_injective,
    enumerate_conservative_fallback1b_rhs_multiedge, enumerate_conservative_fallback2_4to4,
    enumerate_conservative_primary_3to3, enumerate_expanding_fallback1_2to4,
    enumerate_expanding_fallback2_3to4, enumerate_expanding_primary_2to3,
    missing_3edge_lhs_shapes_for_seeds,
};
pub use error::{SearchError, ensure_finite, ensure_opt_finite, norm_zero};
pub use parallel::map_deterministic;
pub use pipeline::{SearchProgressEvent, run_search, run_search_with_progress};
pub use report::{
    AtlasValidationSummary, ExitGateSummary, OfflineExportOutput, PoolDiagnosticReport,
    SearchOutput, SearchReport, SearchRuleAtlas, SearchRuleAtlasEntry, SeedSuiteReport,
    TrackSearchReport, build_rule_atlas, format_track_leaderboard_csv, rerank_and_export_atlas,
    validate_rule_atlas_json,
};
pub use seeds::{
    ReverseClosureKind, SeedMetadata, StandardSeed, conservative_seed_suite,
    expanding_2edge_seed_suite, expanding_3edge_seed_suite, reverse_seed_preserving_edge_order,
};
pub use stage1::{
    PoolStage1Summary, Stage1EliminationReason, Stage1RuleVerdict, Stage1SeedOutcome,
    run_stage1_pool, screen_rule_on_seed,
};
pub use stage2::{
    AggregateOptStats, AggregateStats, PoolStage2Summary, RankedRuleResult, RawMetricAggregates,
    SeedEvalSummary, SeedRawMetrics, SubScoreAggregates, recompute_ranked_rule_scores,
    run_stage2_pool, sort_and_assign_ranks,
};
