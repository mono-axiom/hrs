use hrs_metrics::TrackKind;
use hrs_rules::{NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

use crate::atlas::{RuleAtlasDocument, RuleAtlasEntry};

/// Built-in validated rule + seed preset selectable in one click.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObserverPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub track: TrackKind,
    pub rule: RuleSpec,
    pub seed: SeedGraphSpec,
}

/// Returns all built-in presets for Phase 1.2b debugging and demos.
#[must_use]
pub fn builtin_presets() -> Vec<ObserverPreset> {
    vec![
        benchmark_2to4_preset(),
        conservative_3to3_preset(),
        conservative_2to2_isolated_preset(),
        non_injective_loops_multiedges_preset(),
    ]
}

/// Looks up a built-in preset by its stable `id`.
#[must_use]
pub fn find_preset(id: &str) -> Option<ObserverPreset> {
    builtin_presets().into_iter().find(|p| p.id == id)
}

/// Default preset loaded at startup (`2->4` benchmark).
#[must_use]
pub fn default_preset() -> ObserverPreset {
    benchmark_2to4_preset()
}

/// Canonical `2->4` manifold benchmark (`injective = true`) on out-fork seed.
#[must_use]
pub fn benchmark_2to4_preset() -> ObserverPreset {
    let rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("wolfram-2to4-injective".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
        rhs: vec![
            vec![VarId(0), VarId(2)],
            vec![VarId(0), VarId(3)],
            vec![VarId(1), VarId(3)],
            vec![VarId(2), VarId(3)],
        ],
    };
    let seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("out-fork-2".to_owned()),
        arity: 2,
        nodes: None,
        edges: vec![vec![NodeId(0), NodeId(1)], vec![NodeId(0), NodeId(2)]],
    };
    ObserverPreset {
        id: "benchmark-2to4",
        label: "2->4 Benchmark",
        description: "Canonical injective 2->4 expanding rule on minimal out-fork seed (demonstrates expanding-track fork isolation).",
        track: TrackKind::BoundedExpanding,
        rule,
        seed,
    }
}

/// Conservative `3->3` path-rerouting example on a 24-node chorded directed ring (48 edges).
#[must_use]
pub fn conservative_3to3_preset() -> ObserverPreset {
    let rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("conservative-3to3-reroute".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 4,
        new_vars: vec![],
        lhs: vec![
            vec![VarId(0), VarId(1)],
            vec![VarId(1), VarId(2)],
            vec![VarId(2), VarId(3)],
        ],
        rhs: vec![
            vec![VarId(0), VarId(2)],
            vec![VarId(2), VarId(1)],
            vec![VarId(1), VarId(3)],
        ],
    };
    let n = 24_u64;
    let mut edges = Vec::with_capacity((n * 2) as usize);
    for i in 0..n {
        edges.push(vec![NodeId(i), NodeId((i + 1) % n)]);
    }
    for i in 0..n {
        edges.push(vec![NodeId(i), NodeId((i + 5) % n)]);
    }
    let seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("chorded-ring-24x2".to_owned()),
        arity: 2,
        nodes: None,
        edges,
    };
    ObserverPreset {
        id: "conservative-3to3",
        label: "3->3 Conservative",
        description: "Conservative 3->3 path-rerouting rule on a 24-node chorded ring (48 edges). Supports overlay Fork & Flip.",
        track: TrackKind::Conservative,
        rule,
        seed,
    }
}

/// Conservative `2->2` rule that leaves degree-0 isolated nodes visible in the outer docking ring (`INV-06`).
#[must_use]
pub fn conservative_2to2_isolated_preset() -> ObserverPreset {
    let rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("conservative-2to2-isolate".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(0)]],
    };
    let seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("multi-component-isolate".to_owned()),
        arity: 2,
        nodes: Some((0..9).map(NodeId).collect()),
        edges: vec![
            vec![NodeId(0), NodeId(1)],
            vec![NodeId(1), NodeId(2)],
            vec![NodeId(0), NodeId(3)],
            vec![NodeId(4), NodeId(5)],
            vec![NodeId(5), NodeId(6)],
            vec![NodeId(7), NodeId(8)],
        ],
    };
    ObserverPreset {
        id: "conservative-2to2-isolated",
        label: "2->2 Isolation (INV-06)",
        description: "Multi-component conservative rule that creates degree-0 isolated nodes parked in the outer docking ring.",
        track: TrackKind::Conservative,
        rule,
        seed,
    }
}

/// Non-injective control preset demonstrating curved parallel multiedges, self-loops, and no-op flip guard.
#[must_use]
pub fn non_injective_loops_multiedges_preset() -> ObserverPreset {
    let rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("wolfram-2to4-non-injective".to_owned()),
        arity: 2,
        injective: false,
        lhs_var_count: 3,
        new_vars: vec![VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
        rhs: vec![
            vec![VarId(0), VarId(2)],
            vec![VarId(0), VarId(3)],
            vec![VarId(1), VarId(3)],
            vec![VarId(2), VarId(3)],
        ],
    };
    let seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("multiedge-self-loop-seed".to_owned()),
        arity: 2,
        nodes: Some((0..5).map(NodeId).collect()),
        edges: vec![
            vec![NodeId(0), NodeId(1)],
            vec![NodeId(0), NodeId(1)],
            vec![NodeId(0), NodeId(0)],
            vec![NodeId(1), NodeId(2)],
            vec![NodeId(3), NodeId(4)],
        ],
    };
    ObserverPreset {
        id: "non-injective-loops-multiedges",
        label: "Non-Inj Loops/Multi",
        description: "Secondary injective=false control with parallel multiedges, self-loop (0,0), and two components.",
        track: TrackKind::BoundedExpanding,
        rule,
        seed,
    }
}

/// Built-in sample Rule Atlas demonstrating Atlas browsing and `R^rev` re-initialization.
#[must_use]
pub fn builtin_sample_atlas() -> RuleAtlasDocument {
    let entries = builtin_presets()
        .into_iter()
        .map(|preset| RuleAtlasEntry {
            id: preset.id.to_owned(),
            name: Some(preset.label.to_owned()),
            track: preset.track,
            rule: preset.rule,
            covers_reverse_dual: true,
            causal_logic_candidate: false,
            total_score: None,
            recommended_seed: Some(preset.seed),
            notes: Some(preset.description.to_owned()),
        })
        .collect();

    RuleAtlasDocument {
        schema_version: SCHEMA_VERSION.to_owned(),
        generated_by: Some("hrs-observer-builtin".to_owned()),
        notes: Some(
            "Sample built-in Rule Atlas for Phase 1.2b debugging (not a Phase 1.3 search output)."
                .to_owned(),
        ),
        entries,
    }
}
