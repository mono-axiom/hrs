use core::fmt;

use crate::error::RuleError;

/// Current SemVer schema version emitted by `mono-axiom/hrs` v0.1 JSON files.
pub const SCHEMA_VERSION: &str = "1.0.0";

/// Supported SemVer major version. Incompatible majors are rejected outright (`INV-06`).
pub const SUPPORTED_SCHEMA_MAJOR: u32 = 1;

/// Mandatory hyperedge arity enforced by the v0.1 validator (`single-rule-binary-arity`).
pub const REQUIRED_BINARY_ARITY: u32 = 2;

/// Parsed `MAJOR.MINOR.PATCH` SemVer value (strict ASCII digits, no suffixes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SchemaVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl SchemaVersion {
    /// Strictly parses `MAJOR.MINOR.PATCH` where each component is non-empty ASCII digits.
    pub fn parse(raw: &str) -> Result<Self, RuleError> {
        let mut parts = raw.split('.');
        let major_s = parts
            .next()
            .ok_or_else(|| RuleError::InvalidSchemaVersion(raw.to_owned()))?;
        let minor_s = parts
            .next()
            .ok_or_else(|| RuleError::InvalidSchemaVersion(raw.to_owned()))?;
        let patch_s = parts
            .next()
            .ok_or_else(|| RuleError::InvalidSchemaVersion(raw.to_owned()))?;
        if parts.next().is_some() {
            return Err(RuleError::InvalidSchemaVersion(raw.to_owned()));
        }

        let major = parse_component(major_s, raw)?;
        let minor = parse_component(minor_s, raw)?;
        let patch = parse_component(patch_s, raw)?;
        Ok(Self {
            major,
            minor,
            patch,
        })
    }
}

fn parse_component(part: &str, full: &str) -> Result<u32, RuleError> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(RuleError::InvalidSchemaVersion(full.to_owned()));
    }
    if part.len() > 1 && part.starts_with('0') {
        return Err(RuleError::InvalidSchemaVersion(full.to_owned()));
    }
    part.parse::<u32>()
        .map_err(|_| RuleError::InvalidSchemaVersion(full.to_owned()))
}

impl fmt::Display for SchemaVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Parses and checks that `raw` has a compatible SemVer major version.
pub fn validate_schema_version(raw: &str) -> Result<SchemaVersion, RuleError> {
    let version = SchemaVersion::parse(raw)?;
    if version.major != SUPPORTED_SCHEMA_MAJOR {
        return Err(RuleError::IncompatibleSchemaMajor {
            found: version.major,
            expected: SUPPORTED_SCHEMA_MAJOR,
        });
    }
    Ok(version)
}
