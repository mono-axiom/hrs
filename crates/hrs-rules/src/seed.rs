use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::RuleError;
use crate::ids::NodeId;
use crate::schema::{REQUIRED_BINARY_ARITY, validate_schema_version};

/// Serializable initial seed graph specification (UTF-8 JSON with explicit `arity`).
///
/// `edges` preserves exact declaration order as initial `EdgeId = 0, 1, ...`.
/// Optional `nodes` allows declaring isolated degree-0 nodes (`INV-06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedGraphSpec {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub arity: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Vec<NodeId>>,
    pub edges: Vec<Vec<NodeId>>,
}

impl SeedGraphSpec {
    /// Parses a `SeedGraphSpec` from JSON text without silently ignoring unknown fields.
    pub fn from_json_str(json: &str) -> Result<Self, RuleError> {
        serde_json::from_str(json).map_err(|err| RuleError::Json(err.to_string()))
    }

    /// Serializes this `SeedGraphSpec` as deterministic pretty UTF-8 JSON with LF trailing newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, RuleError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|err| RuleError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }

    /// Validates this seed graph specification and returns a [`CompiledSeedGraph`].
    pub fn validate(self) -> Result<CompiledSeedGraph, RuleError> {
        CompiledSeedGraph::try_from(self)
    }
}

/// Validated binary seed graph permitting parallel multiedges, self-loops,
/// disconnected components, and isolated nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledSeedGraph {
    spec: SeedGraphSpec,
    nodes: Vec<NodeId>,
    edges: Vec<[NodeId; 2]>,
    next_node_id: NodeId,
    next_edge_id: u64,
}

impl CompiledSeedGraph {
    /// Returns the original validated specification.
    #[must_use]
    pub fn spec(&self) -> &SeedGraphSpec {
        &self.spec
    }

    /// Sorted unique node identifiers (including explicitly declared isolated nodes).
    #[must_use]
    pub fn nodes(&self) -> &[NodeId] {
        &self.nodes
    }

    /// Binary directed edges in exact declaration order (`EdgeId = 0..edges.len()`).
    #[must_use]
    pub fn edges(&self) -> &[[NodeId; 2]] {
        &self.edges
    }

    /// Initial monotonic `NodeId` allocation cursor (`max(node) + 1`, or `0` if empty).
    #[must_use]
    pub fn next_node_id(&self) -> NodeId {
        self.next_node_id
    }

    /// Initial monotonic `EdgeId` allocation cursor (`edges.len() as u64`).
    #[must_use]
    pub fn next_edge_id(&self) -> u64 {
        self.next_edge_id
    }
}

impl TryFrom<SeedGraphSpec> for CompiledSeedGraph {
    type Error = RuleError;

    fn try_from(spec: SeedGraphSpec) -> Result<Self, Self::Error> {
        validate_schema_version(&spec.schema_version)?;

        if spec.arity != REQUIRED_BINARY_ARITY {
            return Err(RuleError::UnsupportedArity {
                found: spec.arity,
                expected: REQUIRED_BINARY_ARITY,
            });
        }

        let explicit_nodes = if let Some(ref raw_nodes) = spec.nodes {
            let mut set = BTreeSet::new();
            for &node in raw_nodes {
                if !set.insert(node) {
                    return Err(RuleError::DuplicateSeedNode { node: node.0 });
                }
            }
            Some(set)
        } else {
            None
        };

        let mut inferred_nodes = BTreeSet::new();
        let mut edges = Vec::with_capacity(spec.edges.len());

        for (idx, edge) in spec.edges.iter().enumerate() {
            let edge_index_u64 = idx as u64;
            let edge_index_u32 = u32::try_from(idx).unwrap_or(u32::MAX);
            if edge.len() != REQUIRED_BINARY_ARITY as usize {
                return Err(RuleError::InvalidEdgeLength {
                    section: "edges",
                    edge_index: edge_index_u32,
                    found: edge.len() as u64,
                    expected: REQUIRED_BINARY_ARITY,
                });
            }
            let u = edge[0];
            let v = edge[1];
            if let Some(ref declared) = explicit_nodes {
                if !declared.contains(&u) {
                    return Err(RuleError::UnknownSeedEdgeEndpoint {
                        edge_index: edge_index_u64,
                        node: u.0,
                    });
                }
                if !declared.contains(&v) {
                    return Err(RuleError::UnknownSeedEdgeEndpoint {
                        edge_index: edge_index_u64,
                        node: v.0,
                    });
                }
            } else {
                inferred_nodes.insert(u);
                inferred_nodes.insert(v);
            }
            edges.push([u, v]);
        }

        let node_set = explicit_nodes.unwrap_or(inferred_nodes);
        let next_node_id = match node_set.last().copied() {
            Some(max_id) => max_id
                .next_checked()
                .ok_or(RuleError::SeedIdOverflow("node"))?,
            None => NodeId(0),
        };
        let next_edge_id =
            u64::try_from(edges.len()).map_err(|_| RuleError::SeedIdOverflow("edge"))?;
        let nodes = node_set.into_iter().collect();

        Ok(Self {
            spec,
            nodes,
            edges,
            next_node_id,
            next_edge_id,
        })
    }
}
