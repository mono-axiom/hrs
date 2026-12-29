use hrs_core::SplitMix64;
use hrs_metrics::TrackKind;
use hrs_rules::{CompiledSeedGraph, NodeId, SCHEMA_VERSION, SeedGraphSpec};
use serde::{Deserialize, Serialize};

/// Reverse-closure guarantee documented per standard seed (`canonical-rule-dedup` Contract 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReverseClosureKind {
    /// Paired `(S, S^rev)` where `S^rev` preserves exact `EdgeId` declaration order.
    PairedOrderPreserving { pair_name: String },
    /// Single seed that is exactly self-dual under node relabeling AND `EdgeId` order.
    ExactOrderSelfDual,
    /// Single graph-theoretically self-dual seed; under `Oldest-First`, guarantees
    /// topological coverage only, NOT bit-exact `EdgeId`-order equivalence.
    SelfDualTopologyOnly { caveat: String },
}

/// Auditable metadata for one standard seed graph in a search suite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedMetadata {
    pub name: String,
    pub track: TrackKind,
    pub node_count: u64,
    pub edge_count: u64,
    pub reverse_closure: ReverseClosureKind,
}

/// Validated standard seed graph paired with reverse-closure metadata.
#[derive(Debug, Clone)]
pub struct StandardSeed {
    pub meta: SeedMetadata,
    pub spec: SeedGraphSpec,
    pub compiled: CompiledSeedGraph,
}

const SELF_DUAL_CAVEAT: &str = "Graph-theoretically self-dual; under Oldest-First, guarantees topological coverage only, not bit-exact EdgeId-order equivalence.";
const RANDOM_2OUT_SEED: u64 = 0x0000_0000_0000_2027;
const RANDOM_2OUT_NODES: u64 = 150;

/// Reverses every directed edge `[u, v] -> [v, u]` while strictly preserving
/// original `EdgeId` declaration order (`canonical-rule-dedup` Contract 3).
#[must_use]
pub fn reverse_seed_preserving_edge_order(spec: &SeedGraphSpec, new_name: &str) -> SeedGraphSpec {
    let edges = spec
        .edges
        .iter()
        .map(|edge| vec![edge[1], edge[0]])
        .collect();
    SeedGraphSpec {
        schema_version: spec.schema_version.clone(),
        name: Some(new_name.to_owned()),
        arity: spec.arity,
        nodes: spec.nodes.clone(),
        edges,
    }
}

/// Minimal reverse-closed seed suite for bounded-expanding 2-edge-LHS rules (`2->3`, `2->4`).
#[must_use]
pub fn expanding_2edge_seed_suite() -> Vec<StandardSeed> {
    let mut seeds = Vec::with_capacity(5);
    push_paired(
        &mut seeds,
        TrackKind::BoundedExpanding,
        "minimal-out-fork",
        "minimal-in-fork",
        &[[0, 1], [0, 2]],
    );
    push_paired(
        &mut seeds,
        TrackKind::BoundedExpanding,
        "minimal-path-2",
        "minimal-path-2-rev",
        &[[0, 1], [1, 2]],
    );
    seeds.push(make_seed(
        TrackKind::BoundedExpanding,
        "minimal-2-cycle",
        &[[0, 1], [1, 0]],
        ReverseClosureKind::ExactOrderSelfDual,
    ));
    seeds
}

/// Minimal reverse-closed 3-edge seed suite for bounded-expanding Fallback2 (`3->4`),
/// containing paired `(S, S^rev)` graphs for all 8 canonical 3-edge weakly connected
/// loopless simple directed LHS shapes.
#[must_use]
pub fn expanding_3edge_seed_suite() -> Vec<StandardSeed> {
    let mut seeds = Vec::with_capacity(16);
    let pairs: &[(&str, &str, &[[u64; 2]])] = &[
        (
            "minimal-3cycle",
            "minimal-3cycle-rev",
            &[[0, 1], [1, 2], [2, 0]],
        ),
        (
            "minimal-trans-tri",
            "minimal-trans-tri-rev",
            &[[0, 1], [1, 2], [0, 2]],
        ),
        (
            "minimal-2cycle-out",
            "minimal-2cycle-in",
            &[[0, 1], [1, 0], [0, 2]],
        ),
        (
            "minimal-3star-out",
            "minimal-3star-in",
            &[[0, 1], [0, 2], [0, 3]],
        ),
        (
            "minimal-3star-2out1in",
            "minimal-3star-1out2in",
            &[[0, 1], [0, 2], [3, 0]],
        ),
        (
            "minimal-3path-fff",
            "minimal-3path-fff-rev",
            &[[0, 1], [1, 2], [2, 3]],
        ),
        (
            "minimal-3path-ffb",
            "minimal-3path-ffb-rev",
            &[[0, 1], [1, 2], [3, 2]],
        ),
        (
            "minimal-3path-alt",
            "minimal-3path-alt-rev",
            &[[0, 1], [2, 1], [2, 3]],
        ),
    ];
    for &(name, rev_name, edges) in pairs {
        push_paired(
            &mut seeds,
            TrackKind::BoundedExpanding,
            name,
            rev_name,
            edges,
        );
    }
    seeds
}

/// Standard reverse-closed conservative seed suite (200–400 edges, loopless, simple).
#[must_use]
pub fn conservative_seed_suite() -> Vec<StandardSeed> {
    let torus = torus_edges(12);
    let chorded = chorded_ring_edges(120, 7);
    let random_2out = random_2out_edges(RANDOM_2OUT_NODES, RANDOM_2OUT_SEED);

    let mut seeds = Vec::with_capacity(4);
    seeds.push(make_seed(
        TrackKind::Conservative,
        "torus-12x12",
        &torus,
        ReverseClosureKind::SelfDualTopologyOnly {
            caveat: SELF_DUAL_CAVEAT.to_owned(),
        },
    ));
    seeds.push(make_seed(
        TrackKind::Conservative,
        "chorded-ring-120",
        &chorded,
        ReverseClosureKind::SelfDualTopologyOnly {
            caveat: SELF_DUAL_CAVEAT.to_owned(),
        },
    ));
    push_paired(
        &mut seeds,
        TrackKind::Conservative,
        "random-2out-150",
        "random-2in-150",
        &random_2out,
    );
    seeds
}

fn push_paired(
    out: &mut Vec<StandardSeed>,
    track: TrackKind,
    name: &str,
    rev_name: &str,
    edges: &[[u64; 2]],
) {
    let forward = make_seed(
        track,
        name,
        edges,
        ReverseClosureKind::PairedOrderPreserving {
            pair_name: rev_name.to_owned(),
        },
    );
    let rev_spec = reverse_seed_preserving_edge_order(&forward.spec, rev_name);
    let rev_compiled = rev_spec
        .clone()
        .validate()
        .expect("built-in reverse seed must validate");
    let rev_meta = SeedMetadata {
        name: rev_name.to_owned(),
        track,
        node_count: rev_compiled.nodes().len() as u64,
        edge_count: rev_compiled.edges().len() as u64,
        reverse_closure: ReverseClosureKind::PairedOrderPreserving {
            pair_name: name.to_owned(),
        },
    };
    out.push(forward);
    out.push(StandardSeed {
        meta: rev_meta,
        spec: rev_spec,
        compiled: rev_compiled,
    });
}

fn make_seed(
    track: TrackKind,
    name: &str,
    edges: &[[u64; 2]],
    reverse_closure: ReverseClosureKind,
) -> StandardSeed {
    let spec = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some(name.to_owned()),
        arity: 2,
        nodes: None,
        edges: edges
            .iter()
            .map(|&[u, v]| vec![NodeId(u), NodeId(v)])
            .collect(),
    };
    let compiled = spec
        .clone()
        .validate()
        .expect("built-in seed must validate");
    let meta = SeedMetadata {
        name: name.to_owned(),
        track,
        node_count: compiled.nodes().len() as u64,
        edge_count: compiled.edges().len() as u64,
        reverse_closure,
    };
    StandardSeed {
        meta,
        spec,
        compiled,
    }
}

fn torus_edges(side: u64) -> Vec<[u64; 2]> {
    let mut edges = Vec::with_capacity((side * side * 2) as usize);
    for y in 0..side {
        for x in 0..side {
            let u = y * side + x;
            let right = y * side + (x + 1) % side;
            let down = ((y + 1) % side) * side + x;
            edges.push([u, right]);
            edges.push([u, down]);
        }
    }
    edges
}

fn chorded_ring_edges(nodes: u64, chord_step: u64) -> Vec<[u64; 2]> {
    let mut edges = Vec::with_capacity((nodes * 2) as usize);
    for i in 0..nodes {
        edges.push([i, (i + 1) % nodes]);
    }
    for i in 0..nodes {
        edges.push([i, (i + chord_step) % nodes]);
    }
    edges
}

fn random_2out_edges(nodes: u64, seed: u64) -> Vec<[u64; 2]> {
    let mut rng = SplitMix64::new(seed);
    let mut edges = Vec::with_capacity((nodes * 2) as usize);
    for u in 0..nodes {
        let mut first = rng.next_bounded_u64(nodes - 1);
        if first >= u {
            first += 1;
        }
        let mut second = rng.next_bounded_u64(nodes - 2);
        let lo = u.min(first);
        let hi = u.max(first);
        if second >= lo {
            second += 1;
        }
        if second >= hi {
            second += 1;
        }
        edges.push([u, first]);
        edges.push([u, second]);
    }
    edges
}
