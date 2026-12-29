use core::fmt;

use hrs_core::CoreError;
use hrs_rules::RuleError;

/// Structured errors returned by `hrs-metrics` configuration, diff, and experiment runners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricsError {
    Core(CoreError),
    Rule(RuleError),
    InvalidConfig(String),
    InvalidSnapshot(String),
    Json(String),
    NonFiniteMetric(&'static str),
}

impl From<CoreError> for MetricsError {
    fn from(err: CoreError) -> Self {
        Self::Core(err)
    }
}

impl From<RuleError> for MetricsError {
    fn from(err: RuleError) -> Self {
        Self::Rule(err)
    }
}

impl fmt::Display for MetricsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(err) => write!(f, "{err}"),
            Self::Rule(err) => write!(f, "{err}"),
            Self::InvalidConfig(msg) => write!(f, "invalid metrics config: {msg}"),
            Self::InvalidSnapshot(msg) => write!(f, "invalid snapshot: {msg}"),
            Self::Json(msg) => write!(f, "JSON error: {msg}"),
            Self::NonFiniteMetric(label) => {
                write!(f, "non-finite floating-point metric computed for {label}")
            }
        }
    }
}

impl std::error::Error for MetricsError {}

/// Ensures a floating-point value emitted into reports is strictly finite (no `NaN` / `±Inf`).
pub fn ensure_finite(value: f64, label: &'static str) -> Result<f64, MetricsError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(MetricsError::NonFiniteMetric(label))
    }
}

/// Ensures an optional floating-point value is finite when present.
pub fn ensure_opt_finite(value: Option<f64>, label: &'static str) -> Result<(), MetricsError> {
    if let Some(v) = value {
        ensure_finite(v, label)?;
    }
    Ok(())
}
