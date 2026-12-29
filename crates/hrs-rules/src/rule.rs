use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::error::RuleError;
use crate::ids::VarId;
use crate::schema::{REQUIRED_BINARY_ARITY, validate_schema_version};

/// Serializable single-rule rewrite specification (UTF-8 JSON with explicit `arity`).
///
/// `injective` is intentionally mandatory (no default) so callers explicitly declare
/// matching semantics (`graph-matching-semantics`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub arity: u32,
    pub injective: bool,
    pub lhs_var_count: u32,
    pub new_vars: Vec<VarId>,
    pub lhs: Vec<Vec<VarId>>,
    pub rhs: Vec<Vec<VarId>>,
}

impl RuleSpec {
    /// Parses a `RuleSpec` from JSON text without silently ignoring unknown fields.
    pub fn from_json_str(json: &str) -> Result<Self, RuleError> {
        serde_json::from_str(json).map_err(|err| RuleError::Json(err.to_string()))
    }

    /// Serializes this `RuleSpec` as deterministic pretty UTF-8 JSON with LF trailing newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, RuleError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|err| RuleError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }

    /// Validates core rule invariants and produces a binary-specialized [`CompiledRule`].
    pub fn validate(self) -> Result<CompiledRule, RuleError> {
        CompiledRule::try_from(self)
    }
}

/// Pre-resolved RHS edge endpoint referencing either a bound LHS variable slot or
/// a newly allocated node slot (indexed by declaration order in `new_vars`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RhsEndpoint {
    LhsVar(u32),
    NewVar(u32),
}

/// Validated, binary-specialized (`arity == 2`) rewrite rule preserving the exact
/// declared ordering of `lhs`, `new_vars`, and `rhs`.
///
/// Can only be constructed through [`RuleSpec::validate`] / [`TryFrom<RuleSpec>`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRule {
    spec: RuleSpec,
    lhs_edges: Vec<[u32; 2]>,
    rhs_edges: Vec<[RhsEndpoint; 2]>,
    new_var_count: u32,
}

impl CompiledRule {
    /// Returns the original validated specification.
    #[must_use]
    pub fn spec(&self) -> &RuleSpec {
        &self.spec
    }

    /// Whether distinct LHS variables must bind to distinct nodes.
    #[must_use]
    pub fn injective(&self) -> bool {
        self.spec.injective
    }

    /// Number of LHS variables (`0..lhs_var_count`).
    #[must_use]
    pub fn lhs_var_count(&self) -> u32 {
        self.spec.lhs_var_count
    }

    /// Number of newly allocated node variables per rewrite event.
    #[must_use]
    pub fn new_var_count(&self) -> u32 {
        self.new_var_count
    }

    /// Binary LHS edges in exact declared order.
    #[must_use]
    pub fn lhs_edges(&self) -> &[[u32; 2]] {
        &self.lhs_edges
    }

    /// Binary RHS edges in exact declared order.
    #[must_use]
    pub fn rhs_edges(&self) -> &[[RhsEndpoint; 2]] {
        &self.rhs_edges
    }
}

impl TryFrom<RuleSpec> for CompiledRule {
    type Error = RuleError;

    fn try_from(spec: RuleSpec) -> Result<Self, Self::Error> {
        validate_schema_version(&spec.schema_version)?;

        if spec.arity != REQUIRED_BINARY_ARITY {
            return Err(RuleError::UnsupportedArity {
                found: spec.arity,
                expected: REQUIRED_BINARY_ARITY,
            });
        }
        if spec.lhs.is_empty() {
            return Err(RuleError::EmptyLhs);
        }
        if spec.lhs_var_count == 0 {
            return Err(RuleError::ZeroLhsVars);
        }

        let mut lhs_edges = Vec::with_capacity(spec.lhs.len());
        let mut lhs_seen = BTreeSet::new();
        let mut adj: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

        for (idx, edge) in spec.lhs.iter().enumerate() {
            let edge_index = u32::try_from(idx).unwrap_or(u32::MAX);
            if edge.len() != REQUIRED_BINARY_ARITY as usize {
                return Err(RuleError::InvalidEdgeLength {
                    section: "lhs",
                    edge_index,
                    found: edge.len() as u64,
                    expected: REQUIRED_BINARY_ARITY,
                });
            }
            let u = edge[0].0;
            let v = edge[1].0;
            if u >= spec.lhs_var_count {
                return Err(RuleError::LhsVarOutOfBounds {
                    edge_index,
                    var: u,
                    lhs_var_count: spec.lhs_var_count,
                });
            }
            if v >= spec.lhs_var_count {
                return Err(RuleError::LhsVarOutOfBounds {
                    edge_index,
                    var: v,
                    lhs_var_count: spec.lhs_var_count,
                });
            }
            lhs_seen.insert(u);
            lhs_seen.insert(v);
            adj.entry(u).or_default().push(v);
            adj.entry(v).or_default().push(u);
            lhs_edges.push([u, v]);
        }

        for var in 0..spec.lhs_var_count {
            if !lhs_seen.contains(&var) {
                return Err(RuleError::UnusedLhsVar { var });
            }
        }

        // Check weak connectivity across all LHS variables (INV-03).
        let mut visited = BTreeSet::new();
        let mut queue = VecDeque::new();
        visited.insert(0u32);
        queue.push_back(0u32);
        while let Some(cur) = queue.pop_front() {
            if let Some(neighbors) = adj.get(&cur) {
                for &next in neighbors {
                    if visited.insert(next) {
                        queue.push_back(next);
                    }
                }
            }
        }
        if visited.len() as u64 != u64::from(spec.lhs_var_count) {
            return Err(RuleError::LhsNotWeaklyConnected);
        }

        // Validate new_vars: strictly >= lhs_var_count, no duplicates, preserve declaration order.
        let mut new_var_slots: BTreeMap<u32, u32> = BTreeMap::new();
        for (slot_idx, var) in spec.new_vars.iter().enumerate() {
            if var.0 < spec.lhs_var_count {
                return Err(RuleError::NewVarCollidesWithLhs {
                    var: var.0,
                    lhs_var_count: spec.lhs_var_count,
                });
            }
            let slot =
                u32::try_from(slot_idx).map_err(|_| RuleError::DuplicateNewVar { var: var.0 })?;
            if new_var_slots.insert(var.0, slot).is_some() {
                return Err(RuleError::DuplicateNewVar { var: var.0 });
            }
        }

        // Validate RHS edge bounds while preserving exact declared edge ordering.
        // Deliberately permits self-loops, duplicate edges, disconnected RHS, empty RHS,
        // and unmentioned LHS vars (isolated nodes are retained per INV-06).
        let mut rhs_edges = Vec::with_capacity(spec.rhs.len());
        for (idx, edge) in spec.rhs.iter().enumerate() {
            let edge_index = u32::try_from(idx).unwrap_or(u32::MAX);
            if edge.len() != REQUIRED_BINARY_ARITY as usize {
                return Err(RuleError::InvalidEdgeLength {
                    section: "rhs",
                    edge_index,
                    found: edge.len() as u64,
                    expected: REQUIRED_BINARY_ARITY,
                });
            }
            let u =
                resolve_rhs_endpoint(edge[0].0, spec.lhs_var_count, &new_var_slots, edge_index)?;
            let v =
                resolve_rhs_endpoint(edge[1].0, spec.lhs_var_count, &new_var_slots, edge_index)?;
            rhs_edges.push([u, v]);
        }

        let new_var_count = u32::try_from(spec.new_vars.len()).unwrap_or(u32::MAX);
        Ok(Self {
            spec,
            lhs_edges,
            rhs_edges,
            new_var_count,
        })
    }
}

fn resolve_rhs_endpoint(
    var: u32,
    lhs_var_count: u32,
    new_var_slots: &BTreeMap<u32, u32>,
    edge_index: u32,
) -> Result<RhsEndpoint, RuleError> {
    if var < lhs_var_count {
        Ok(RhsEndpoint::LhsVar(var))
    } else if let Some(&slot) = new_var_slots.get(&var) {
        Ok(RhsEndpoint::NewVar(slot))
    } else {
        Err(RuleError::UndeclaredRhsVar { edge_index, var })
    }
}
