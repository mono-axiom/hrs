#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types, clippy::disallowed_methods)]

//! Strictly read-only graph metrics, 3-round 1-WL structural hashing, FR-08
//! snapshot diffing, and stress Experiments A–D for `mono-axiom/hrs`.
//!
//! All measurements operate exclusively on [`hrs_core::UniverseView`] or
//! independent cloned copies (`INV-05`), never consume the core PRNG, forbid
//! non-deterministic containers, use fixed `f64` summation order, and remain
//! `wasm32-unknown-unknown` clean.

pub mod config;
pub mod diff;
pub mod error;
pub mod experiment_a;
pub mod experiment_b;
pub mod experiment_c;
pub mod experiment_d;
pub mod graph;
pub mod hex_u64_vec;
pub mod scoring;
pub mod suite;
pub mod wl;

pub use config::{
    CausalDriftConfig, ExperimentAConfig, ExperimentBConfig, ExperimentCConfig, ExperimentDConfig,
    MetricsConfig, ScoringConfig, TrackKind,
};
pub use diff::{
    DegreeDelta, DegreeDistributionDiff, EdgeIdDiff, EdgeMultisetDiff, EndpointMultDelta,
    SnapshotDiffReport, SnapshotSummaryMeta, diff_snapshots, diff_views,
};
pub use error::{MetricsError, ensure_finite, ensure_opt_finite};
pub use experiment_a::{BallGrowthPoint, ExperimentAReport, run_experiment_a};
pub use experiment_b::{
    ExperimentBReport, LightConeDistanceBasis, LightConeStepPoint, run_experiment_b,
    run_experiment_b_from_universe,
};
pub use experiment_c::{
    DefectCluster, DefectTrackSummary, DefectTracker, ExperimentCReport, detect_defect_clusters,
};
pub use experiment_d::{
    CausalDriftReport, CausalDriftSeedResult, ExperimentDReport, ExponentialBlowupReport,
    TerminationClass, analyze_exponential_blowup, run_causal_drift_test, run_experiment_d,
};
pub use graph::{
    DegreeDistribution, GraphMetricsSummary, GraphProjection, basic_graph_metrics,
    compute_degree_tvd, sample_nodes_deterministic, undirected_bfs_distances,
};
pub use scoring::{
    Stage2Scores, compute_stage2_scores, is_causal_logic_candidate, score_active_balance,
    score_causal_stability_bonus, score_defect_persistence, score_light_cone_locality,
    score_manifold_geometry_bonus, trapezoid,
};
pub use suite::{ExperimentSuiteReport, HardGateSummary, run_experiment_suite};
pub use wl::{ShortCycleDetector, ShortCycleHit, compute_wl_hash};
