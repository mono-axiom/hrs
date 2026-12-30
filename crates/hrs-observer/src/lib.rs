#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types)]

//! Read-only 2D incremental debugger, causal DAG focus view, and Fork & Flip Edge
//! sandbox for `mono-axiom/hrs` (`native desktop` + `wasm32-unknown-unknown`).
//!
//! Architectural boundaries:
//! - Depends strictly on `hrs-rules`, `hrs-core`, and `hrs-metrics` (never `hrs-search`).
//! - Layout, DAG, and rendering modules accept only read-only [`hrs_core::UniverseView`]
//!   handles or immutable snapshots (`INV-05`).
//! - Node placement jitter uses an observer-private deterministic hash over `NodeId`,
//!   never reading or advancing the core PRNG (`INV-04`, `INV-05`).
//! - Native filesystem / clock I/O and browser Web File API / frame timing are strictly
//!   isolated inside [`platform`].

pub mod atlas;
pub mod dag;
pub mod fork;
pub mod layout;
pub mod platform;
pub mod presets;
pub mod session;
pub mod ui;

pub use atlas::{
    AtlasError, RuleAtlasDocument, RuleAtlasEntry, infer_track_from_rule, reverse_dual_rule,
    reverse_dual_seed,
};
pub use dag::{
    DEFAULT_DAG_FOCUS_EVENTS, DagFocusConfig, DagFocusModel, DagNode, DagNodeId, DagNodeKind,
    LiveProvenanceCounts, MAX_DAG_FOCUS_EVENTS, MIN_DAG_FOCUS_EVENTS,
};
pub use fork::{
    ForkDiffExport, ForkDiffVisualModel, ForkEdgeVisualClass, ForkEntryError, ForkSandbox,
    ForkStepMetrics, ForkViewMode, ReplicaNodeRef, SharedPairDiff,
};
pub use layout::{
    LayoutEngine2D, PlacementSource, ThrottleMode, VISUAL_THROTTLE_EDGE_THRESHOLD,
    observer_node_hash, private_node_jitter,
};
pub use presets::{ObserverPreset, builtin_presets, builtin_sample_atlas, default_preset};
pub use session::{
    BannerKind, JsonImportKind, ObserverSession, ProbeOrigin, StatusBanner, UniverseSource,
};
pub use ui::ObserverApp;
