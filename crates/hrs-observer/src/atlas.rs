use std::fmt;

use hrs_metrics::TrackKind;
use hrs_rules::schema::validate_schema_version;
use hrs_rules::{CompiledRule, CompiledSeedGraph, RuleError, RuleSpec, SeedGraphSpec};
use serde::{Deserialize, Serialize};

const REV_RULE_SUFFIX: &str = " [R^rev]";
const REV_SEED_SUFFIX: &str = " [S^rev]";

/// Errors returned when loading or validating a Rule Atlas JSON document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtlasError {
    Json(String),
    Rule { entry_id: String, error: RuleError },
    Seed { entry_id: String, error: RuleError },
    Schema(RuleError),
    EmptyAtlas,
}

impl fmt::Display for AtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(msg) => write!(f, "atlas JSON error: {msg}"),
            Self::Rule { entry_id, error } => {
                write!(f, "atlas entry '{entry_id}' invalid rule: {error}")
            }
            Self::Seed { entry_id, error } => {
                write!(f, "atlas entry '{entry_id}' invalid seed: {error}")
            }
            Self::Schema(err) => write!(f, "atlas schema error: {err}"),
            Self::EmptyAtlas => write!(f, "atlas document contains no entries"),
        }
    }
}

impl std::error::Error for AtlasError {}

/// Read-only Rule Atlas wrapper loaded strictly via JSON (never via `hrs-search`).
///
/// Outer wrapper fields deliberately permit additive future Phase 1.3 metadata
/// while strictly enforcing `schema_version` SemVer major == 1 (`INV-06`).
/// Embedded `RuleSpec` and `SeedGraphSpec` values remain strictly validated by
/// `hrs-rules` (with `deny_unknown_fields`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleAtlasDocument {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub entries: Vec<RuleAtlasEntry>,
}

/// One candidate entry in a [`RuleAtlasDocument`].
///
/// Deliberately omits `deny_unknown_fields` on the outer wrapper so future
/// Phase 1.3 scoring/ranking fields remain forward-compatible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleAtlasEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub track: TrackKind,
    pub rule: RuleSpec,
    #[serde(default = "default_true")]
    pub covers_reverse_dual: bool,
    #[serde(default)]
    pub causal_logic_candidate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_seed: Option<SeedGraphSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

const fn default_true() -> bool {
    true
}

impl RuleAtlasDocument {
    /// Parses and strictly validates a Rule Atlas JSON document.
    pub fn from_json_str(json: &str) -> Result<Self, AtlasError> {
        let doc: Self = serde_json::from_str(json).map_err(|e| AtlasError::Json(e.to_string()))?;
        doc.validate()?;
        Ok(doc)
    }

    /// Validates `schema_version` major compatibility and every embedded rule/seed.
    pub fn validate(&self) -> Result<(), AtlasError> {
        validate_schema_version(&self.schema_version).map_err(AtlasError::Schema)?;
        if self.entries.is_empty() {
            return Err(AtlasError::EmptyAtlas);
        }
        for entry in &self.entries {
            CompiledRule::try_from(entry.rule.clone()).map_err(|error| AtlasError::Rule {
                entry_id: entry.id.clone(),
                error,
            })?;
            if let Some(ref seed) = entry.recommended_seed {
                CompiledSeedGraph::try_from(seed.clone()).map_err(|error| AtlasError::Seed {
                    entry_id: entry.id.clone(),
                    error,
                })?;
            }
        }
        Ok(())
    }

    /// Serializes this document as pretty UTF-8 JSON with trailing LF.
    pub fn to_pretty_json_lf(&self) -> Result<String, AtlasError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|e| AtlasError::Json(e.to_string()))?;
        out.push('\n');
        Ok(out)
    }
}

/// Constructs the reverse-dual rule `R^rev` by reversing every binary edge
/// `[u, v] -> [v, u]` in both LHS and RHS while preserving exact declared order.
///
/// Applying `reverse_dual_rule` twice recovers the exact original rule
/// (including `name`).
pub fn reverse_dual_rule(spec: &RuleSpec) -> Result<RuleSpec, RuleError> {
    spec.clone().validate()?;

    let lhs = spec.lhs.iter().map(|edge| vec![edge[1], edge[0]]).collect();
    let rhs = spec.rhs.iter().map(|edge| vec![edge[1], edge[0]]).collect();
    let name = toggle_suffix(spec.name.as_deref(), REV_RULE_SUFFIX);

    let reversed = RuleSpec {
        schema_version: spec.schema_version.clone(),
        name,
        arity: spec.arity,
        injective: spec.injective,
        lhs_var_count: spec.lhs_var_count,
        new_vars: spec.new_vars.clone(),
        lhs,
        rhs,
    };
    reversed.clone().validate()?;
    Ok(reversed)
}

/// Constructs the reverse-dual seed graph `S^rev` by reversing every binary edge
/// `[u, v] -> [v, u]` while preserving exact `EdgeId` declaration order
/// (`canonical-rule-dedup` Contract 3) and any explicitly declared isolated nodes.
pub fn reverse_dual_seed(spec: &SeedGraphSpec) -> Result<SeedGraphSpec, RuleError> {
    spec.clone().validate()?;

    let edges = spec
        .edges
        .iter()
        .map(|edge| vec![edge[1], edge[0]])
        .collect();
    let name = toggle_suffix(spec.name.as_deref(), REV_SEED_SUFFIX);

    let reversed = SeedGraphSpec {
        schema_version: spec.schema_version.clone(),
        name,
        arity: spec.arity,
        nodes: spec.nodes.clone(),
        edges,
    };
    reversed.clone().validate()?;
    Ok(reversed)
}

/// Infers conservative vs. bounded-expanding track semantics from a compiled rule.
#[must_use]
pub fn infer_track_from_rule(rule: &CompiledRule) -> TrackKind {
    if rule.new_var_count() > 0 || rule.rhs_edges().len() > rule.lhs_edges().len() {
        TrackKind::BoundedExpanding
    } else {
        TrackKind::Conservative
    }
}

fn toggle_suffix(name: Option<&str>, suffix: &str) -> Option<String> {
    match name {
        Some(raw) => {
            if let Some(stripped) = raw.strip_suffix(suffix) {
                if stripped.is_empty() {
                    None
                } else {
                    Some(stripped.to_owned())
                }
            } else {
                Some(format!("{raw}{suffix}"))
            }
        }
        None => None,
    }
}
