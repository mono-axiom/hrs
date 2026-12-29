use core::fmt;

use hrs_core::CoreError;
use hrs_metrics::MetricsError;
use hrs_rules::RuleError;

/// Structured errors returned by `hrs-search`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchError {
    InvalidConfig(String),
    Rule(RuleError),
    Core(CoreError),
    Metrics(MetricsError),
    Json(String),
    NonFiniteFloat { field: String, value_repr: String },
    InvalidAtlas(String),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid search configuration: {msg}"),
            Self::Rule(err) => write!(f, "rule error: {err}"),
            Self::Core(err) => write!(f, "core error: {err}"),
            Self::Metrics(err) => write!(f, "metrics error: {err}"),
            Self::Json(msg) => write!(f, "JSON error: {msg}"),
            Self::NonFiniteFloat { field, value_repr } => {
                write!(f, "non-finite float in '{field}': {value_repr}")
            }
            Self::InvalidAtlas(msg) => write!(f, "invalid rule atlas: {msg}"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<RuleError> for SearchError {
    fn from(value: RuleError) -> Self {
        Self::Rule(value)
    }
}

impl From<CoreError> for SearchError {
    fn from(value: CoreError) -> Self {
        Self::Core(value)
    }
}

impl From<MetricsError> for SearchError {
    fn from(value: MetricsError) -> Self {
        Self::Metrics(value)
    }
}

/// Normalizes IEEE-754 `-0.0` to `+0.0` for deterministic serialization.
#[must_use]
pub fn norm_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

/// Ensures `value` is finite (`!NaN && !inf`) and normalizes `-0.0` to `+0.0`.
pub fn ensure_finite(value: f64, field: &str) -> Result<f64, SearchError> {
    if value.is_finite() {
        Ok(norm_zero(value))
    } else {
        Err(SearchError::NonFiniteFloat {
            field: field.to_owned(),
            value_repr: format!("{value}"),
        })
    }
}

/// Ensures an optional float is finite when `Some`.
pub fn ensure_opt_finite(value: Option<f64>, field: &str) -> Result<Option<f64>, SearchError> {
    match value {
        Some(v) => ensure_finite(v, field).map(Some),
        None => Ok(None),
    }
}
