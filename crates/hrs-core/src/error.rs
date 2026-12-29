use core::fmt;

use hrs_rules::{EdgeId, RuleError};

/// Structured errors returned by `hrs-core` constructors, snapshots, and controlled forks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    Rule(RuleError),
    InvalidConfig(String),
    Overflow(&'static str),
    Json(String),
    InvalidSnapshot(String),
    SnapshotHashMismatch { expected: String, actual: String },
    EdgeNotFound(EdgeId),
    CannotFlipSelfLoop(EdgeId),
}

impl From<RuleError> for CoreError {
    fn from(err: RuleError) -> Self {
        Self::Rule(err)
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rule(err) => write!(f, "{err}"),
            Self::InvalidConfig(msg) => write!(f, "invalid engine config: {msg}"),
            Self::Overflow(kind) => write!(f, "integer overflow in {kind}"),
            Self::Json(msg) => write!(f, "JSON error: {msg}"),
            Self::InvalidSnapshot(msg) => write!(f, "invalid snapshot: {msg}"),
            Self::SnapshotHashMismatch { expected, actual } => write!(
                f,
                "snapshot state_hash mismatch: expected {expected}, computed {actual}"
            ),
            Self::EdgeNotFound(id) => write!(f, "edge {id} not found among alive edges"),
            Self::CannotFlipSelfLoop(id) => {
                write!(f, "cannot flip self-loop edge {id} (u == v)")
            }
        }
    }
}

impl std::error::Error for CoreError {}
