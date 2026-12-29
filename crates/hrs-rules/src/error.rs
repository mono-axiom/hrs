use core::fmt;

/// Structured errors returned when parsing or validating rules and seed graphs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleError {
    Json(String),
    InvalidSchemaVersion(String),
    IncompatibleSchemaMajor {
        found: u32,
        expected: u32,
    },
    UnsupportedArity {
        found: u32,
        expected: u32,
    },
    InvalidEdgeLength {
        section: &'static str,
        edge_index: u32,
        found: u64,
        expected: u32,
    },
    EmptyLhs,
    ZeroLhsVars,
    LhsVarOutOfBounds {
        edge_index: u32,
        var: u32,
        lhs_var_count: u32,
    },
    UnusedLhsVar {
        var: u32,
    },
    LhsNotWeaklyConnected,
    NewVarCollidesWithLhs {
        var: u32,
        lhs_var_count: u32,
    },
    DuplicateNewVar {
        var: u32,
    },
    UndeclaredRhsVar {
        edge_index: u32,
        var: u32,
    },
    DuplicateSeedNode {
        node: u64,
    },
    UnknownSeedEdgeEndpoint {
        edge_index: u64,
        node: u64,
    },
    SeedIdOverflow(&'static str),
}

impl fmt::Display for RuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(msg) => write!(f, "JSON error: {msg}"),
            Self::InvalidSchemaVersion(v) => write!(f, "invalid SemVer schema_version: {v:?}"),
            Self::IncompatibleSchemaMajor { found, expected } => write!(
                f,
                "incompatible schema_version major {found} (expected {expected})"
            ),
            Self::UnsupportedArity { found, expected } => {
                write!(f, "unsupported arity {found} (v0.1 requires {expected})")
            }
            Self::InvalidEdgeLength {
                section,
                edge_index,
                found,
                expected,
            } => write!(
                f,
                "{section}[{edge_index}] has {found} endpoints (expected {expected})"
            ),
            Self::EmptyLhs => f.write_str("rule LHS must contain at least one edge"),
            Self::ZeroLhsVars => f.write_str("rule lhs_var_count must be greater than zero"),
            Self::LhsVarOutOfBounds {
                edge_index,
                var,
                lhs_var_count,
            } => write!(
                f,
                "lhs[{edge_index}] references var {var} >= lhs_var_count {lhs_var_count}"
            ),
            Self::UnusedLhsVar { var } => {
                write!(f, "LHS variable {var} does not appear in any LHS edge")
            }
            Self::LhsNotWeaklyConnected => {
                f.write_str("rule LHS must be weakly connected (INV-03)")
            }
            Self::NewVarCollidesWithLhs { var, lhs_var_count } => {
                write!(f, "new_vars contains {var} < lhs_var_count {lhs_var_count}")
            }
            Self::DuplicateNewVar { var } => {
                write!(f, "new_vars contains duplicate variable {var}")
            }
            Self::UndeclaredRhsVar { edge_index, var } => {
                write!(f, "rhs[{edge_index}] references undeclared variable {var}")
            }
            Self::DuplicateSeedNode { node } => {
                write!(f, "seed graph declares duplicate node {node}")
            }
            Self::UnknownSeedEdgeEndpoint { edge_index, node } => write!(
                f,
                "seed edge {edge_index} references node {node} missing from explicit nodes list"
            ),
            Self::SeedIdOverflow(kind) => write!(f, "seed {kind} cursor overflowed u64"),
        }
    }
}

impl std::error::Error for RuleError {}
