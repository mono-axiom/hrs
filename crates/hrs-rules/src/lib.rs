#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types, clippy::disallowed_methods)]

//! Rule and seed graph models, schema version validation, and core binary
//! rewrite validator for `mono-axiom/hrs`.
//!
//! This crate enforces only the core structural contract (`arity == 2`, weakly
//! connected LHS, variable bounds, and explicit `injective` declaration). It
//! intentionally does not encode `hrs-search` candidate filters such as
//! self-loop bans, duplicate template edge bans, or RHS connectivity.

pub mod error;
pub mod hex_u64;
pub mod ids;
pub mod rule;
pub mod schema;
pub mod seed;

pub use error::RuleError;
pub use hex_u64::{format_hex_u64, parse_hex_u64};
pub use ids::{EdgeId, EventId, NodeId, VarId};
pub use rule::{CompiledRule, RhsEndpoint, RuleSpec};
pub use schema::{REQUIRED_BINARY_ARITY, SCHEMA_VERSION, SUPPORTED_SCHEMA_MAJOR, SchemaVersion};
pub use seed::{CompiledSeedGraph, SeedGraphSpec};
