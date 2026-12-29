#![forbid(unsafe_code)]
#![deny(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::float_arithmetic
)]

//! Pure integer, zero-I/O, WASM-clean headless rewriting core for
//! `mono-axiom/hrs`.
//!
//! Write access is confined to [`Universe`]. Read-only observers and tests
//! receive [`UniverseView`] and [`CausalHistoryView`], which cannot mutate
//! state or consume the core PRNG (`INV-05`).

pub mod config;
pub mod error;
pub mod hash;
pub mod history;
pub mod matcher;
pub mod prng;
pub mod snapshot;
pub mod state;
pub mod universe;
pub mod view;

pub use config::{
    DEFAULT_SLIDING_WINDOW_CAPACITY, EngineConfig, ExecutionMode, MatchBudgetReason, RatioU64,
    RetentionMode, RunSummary, SafetyLimits, StepOutcome, StepStatus, UpdatePolicy,
};
pub use error::CoreError;
pub use history::{CausalDagStats, CausalEventRecord, CausalParent, ResolvedProvenance};
pub use matcher::{CandidateMatch, MatchKey, find_all_matches_bruteforce};
pub use prng::SplitMix64;
pub use snapshot::{SnapshotEdge, SnapshotHistory, UniverseSnapshot};
pub use state::{EdgeProvenance, EdgeRecord};
pub use universe::Universe;
pub use view::{CausalHistoryView, UniverseView};
