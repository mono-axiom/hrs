use hrs_rules::{EdgeId, EventId, NodeId, RuleSpec};
use serde::{Deserialize, Serialize};

use crate::config::{ExecutionMode, RetentionMode, SafetyLimits, StepStatus, UpdatePolicy};
use crate::error::CoreError;
use crate::history::{CausalDagStats, CausalEventRecord};
use crate::state::EdgeProvenance;

/// Serializable alive directed edge inside a [`UniverseSnapshot`].
///
/// Uses an ordered `nodes` array paired with the snapshot's top-level `arity`
/// field to preserve Phase 2 hyperedge compatibility (`NFR-06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotEdge {
    pub id: EdgeId,
    pub nodes: Vec<NodeId>,
    pub birth_depth: u64,
    pub provenance: EdgeProvenance,
}

/// Optional causal history payload attached to a [`UniverseSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotHistory {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_floor: Option<EventId>,
    pub complete: bool,
    pub events: Vec<CausalEventRecord>,
}

/// Complete deterministic universe snapshot (`FR-08`, `NFR-05`).
///
/// Always includes `schema_version`, `arity`, rule reference, alive edges with
/// `birth_depth` and `EdgeProvenance`, ID cursors, `CausalDagStats`, `prng_state`
/// (hex string), `state_hash` (hex string), and policy configuration. History
/// records are optional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniverseSnapshot {
    pub schema_version: String,
    pub arity: u32,
    pub rule: RuleSpec,
    pub execution_mode: ExecutionMode,
    pub update_policy: UpdatePolicy,
    pub retention_mode: RetentionMode,
    pub limits: SafetyLimits,
    #[serde(with = "hrs_rules::hex_u64")]
    pub prng_state: u64,
    pub step_count: u64,
    pub last_status: StepStatus,
    pub next_node_id: NodeId,
    pub next_edge_id: EdgeId,
    pub next_event_id: EventId,
    pub causal_stats: CausalDagStats,
    pub nodes: Vec<NodeId>,
    pub alive_edges: Vec<SnapshotEdge>,
    #[serde(with = "hrs_rules::hex_u64")]
    pub state_hash: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<SnapshotHistory>,
}

impl UniverseSnapshot {
    /// Parses a snapshot from JSON text without silently ignoring unknown fields.
    pub fn from_json_str(json: &str) -> Result<Self, CoreError> {
        serde_json::from_str(json).map_err(|err| CoreError::Json(err.to_string()))
    }

    /// Serializes this snapshot as deterministic pretty UTF-8 JSON with LF trailing newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, CoreError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|err| CoreError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }
}
