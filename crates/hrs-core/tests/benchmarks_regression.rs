use hrs_core::{
    EngineConfig, ExecutionMode, RetentionMode, SafetyLimits, StepStatus, Universe,
    UniverseSnapshot, UpdatePolicy, find_all_matches_bruteforce,
};
use hrs_rules::{NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

/// Canonical `2->4` manifold benchmark rule from `single-rule-binary-arity` /
/// `graph-matching-semantics`: `{{x,y},{x,z}} -> {{x,z},{x,w},{y,w},{z,w}}`.
fn wolfram_2to4_rule(injective: bool) -> hrs_rules::CompiledRule {
    RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some(if injective {
            "wolfram-2to4-injective".to_owned()
        } else {
            "wolfram-2to4-non-injective".to_owned()
        }),
        arity: 2,
        injective,
        lhs_var_count: 3,
        new_vars: vec![VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
        rhs: vec![
            vec![VarId(0), VarId(2)],
            vec![VarId(0), VarId(3)],
            vec![VarId(1), VarId(3)],
            vec![VarId(2), VarId(3)],
        ],
    }
    .validate()
    .expect("valid 2->4 rule")
}

fn make_seed(edges: Vec<[u64; 2]>) -> hrs_rules::CompiledSeedGraph {
    SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("benchmark-seed".to_owned()),
        arity: 2,
        nodes: None,
        edges: edges
            .into_iter()
            .map(|[u, v]| vec![NodeId(u), NodeId(v)])
            .collect(),
    }
    .validate()
    .expect("valid seed")
}

#[test]
fn primary_2to4_injective_benchmark_cross_mode_and_resume_regression() {
    let out_fork = make_seed(vec![[0, 1], [0, 2]]);
    let limits = SafetyLimits {
        e_hard: 500,
        hub_min_edges: 1_000,
        ..SafetyLimits::default()
    };

    let mut u_metrics = Universe::new(
        wolfram_2to4_rule(true),
        &out_fork,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::MetricsOnly,
            limits,
        },
    )
    .expect("metrics");
    let mut u_window = Universe::new(
        wolfram_2to4_rule(true),
        &out_fork,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::SlidingWindow { capacity: 10_000 },
            limits,
        },
    )
    .expect("window");
    let mut u_full = Universe::new(
        wolfram_2to4_rule(true),
        &out_fork,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::Full,
            limits,
        },
    )
    .expect("full");

    // Step-by-step incremental vs brute-force equivalence for 6 batches.
    for _ in 0..6 {
        let inc = u_full.sync_and_list_incremental_matches().unwrap();
        let brute = find_all_matches_bruteforce(u_full.view());
        assert_eq!(inc, brute);
        assert_eq!(u_full.step().status, StepStatus::Active);
    }
    u_metrics.run_steps(6);
    u_window.run_steps(6);

    assert_eq!(u_metrics.view().state_hash(), u_full.view().state_hash());
    assert_eq!(u_window.view().state_hash(), u_full.view().state_hash());
    assert_eq!(
        u_metrics.view().causal_stats(),
        u_full.view().causal_stats()
    );
    assert!(u_full.view().alive_edge_count() > 2);
    assert_eq!(u_full.view().causal_stats().max_causal_depth, 6);

    // Snapshot round-trip resume at batch 3 matches batch 6 bit-for-bit.
    let mut u_split = Universe::new(
        wolfram_2to4_rule(true),
        &out_fork,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::Full,
            limits,
        },
    )
    .unwrap();
    u_split.run_steps(3);
    let snap_json = u_split.view().snapshot(true).to_pretty_json_lf().unwrap();
    let mut u_resumed =
        Universe::from_snapshot(UniverseSnapshot::from_json_str(&snap_json).unwrap()).unwrap();
    u_resumed.run_steps(3);
    assert_eq!(u_resumed.view().state_hash(), u_full.view().state_hash());

    // Full DAG edge count matches CausalDagStats::total_causal_edges 1:1.
    let full_events = u_full.view().history().events();
    let dag_edges: u64 = full_events
        .iter()
        .map(|e| e.parent_events.len() as u64)
        .sum();
    assert_eq!(dag_edges, u_full.view().causal_stats().total_causal_edges);
}

#[test]
fn secondary_2to4_non_injective_control_handles_multiedges_and_diverges_from_injective() {
    // Per graph-matching-semantics Contract 1:
    // `injective = false` is a secondary control verifying non-injective bindings,
    // parallel multiedges, and self-loops; trajectories may diverge from `injective = true`
    // and standard Wolfram non-injective reference rules when parallel edges appear.
    let parallel_seed = make_seed(vec![[0, 1], [0, 1]]);
    let limits = SafetyLimits {
        e_hard: 200,
        hub_min_edges: 1_000,
        ..SafetyLimits::default()
    };

    let mut u_inj = Universe::new(
        wolfram_2to4_rule(true),
        &parallel_seed,
        EngineConfig {
            limits,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let mut u_non_inj = Universe::new(
        wolfram_2to4_rule(false),
        &parallel_seed,
        EngineConfig {
            limits,
            retention_mode: RetentionMode::Full,
            ..EngineConfig::default()
        },
    )
    .unwrap();

    // On two parallel edges [0,1] and [0,1]: injective=true cannot bind y=z=1 so it freezes;
    // injective=false binds y=z=1 and rewrites (diverging immediately!).
    let inj_out = u_inj.step();
    assert_eq!(inj_out.status, StepStatus::Frozen);

    for _ in 0..4 {
        let inc = u_non_inj.sync_and_list_incremental_matches().unwrap();
        let brute = find_all_matches_bruteforce(u_non_inj.view());
        assert_eq!(inc, brute);
        let out = u_non_inj.step();
        if out.status != StepStatus::Active {
            break;
        }
    }
    assert!(u_non_inj.view().causal_stats().total_events > 0);
    assert_ne!(u_inj.view().state_hash(), u_non_inj.view().state_hash());

    // Self-loop seed under injective = false also stays equivalent to brute-force.
    let loop_seed = make_seed(vec![[0, 0], [0, 0]]);
    let mut u_loop = Universe::new(
        wolfram_2to4_rule(false),
        &loop_seed,
        EngineConfig {
            limits,
            retention_mode: RetentionMode::MetricsOnly,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    for _ in 0..3 {
        assert_eq!(
            u_loop.sync_and_list_incremental_matches().unwrap(),
            find_all_matches_bruteforce(u_loop.view())
        );
        if u_loop.step().status != StepStatus::Active {
            break;
        }
    }
    assert!(u_loop.view().causal_stats().total_events > 0);
}

#[test]
fn conservative_3to3_and_2to2_examples_conserve_counts_and_retain_isolated_nodes() {
    // 2->2 conservative example with 0 new nodes that leaves node 2 isolated on rewrite.
    let rule_2to2 = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("conservative-2to2-isolate".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(0)]],
    }
    .validate()
    .expect("valid 2->2");
    let seed_2to2 = make_seed(vec![[0, 1], [1, 2], [0, 3]]);
    let mut u2 = Universe::new(
        rule_2to2.clone(),
        &seed_2to2,
        EngineConfig {
            retention_mode: RetentionMode::Full,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let initial_edges = u2.view().alive_edge_count();
    let initial_nodes = u2.view().total_node_count();
    for _ in 0..5 {
        assert_eq!(
            u2.sync_and_list_incremental_matches().unwrap(),
            find_all_matches_bruteforce(u2.view())
        );
        if u2.step().status != StepStatus::Active {
            break;
        }
    }
    assert_eq!(u2.view().alive_edge_count(), initial_edges);
    assert_eq!(u2.view().total_node_count(), initial_nodes);
    assert!(u2.view().active_node_count() < u2.view().total_node_count());

    // 3->3 conservative path-rerouting example (4-node, 3-edge LHS, 0 new nodes).
    let rule_3to3 = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("conservative-3to3".to_owned()),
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
    }
    .validate()
    .expect("valid 3->3");
    let mut ring_edges = Vec::new();
    for i in 0..12u64 {
        ring_edges.push([i, (i + 1) % 12]);
    }
    let seed_3to3 = make_seed(ring_edges);

    let mut u3_metrics = Universe::new(
        rule_3to3.clone(),
        &seed_3to3,
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let mut u3_full = Universe::new(
        rule_3to3.clone(),
        &seed_3to3,
        EngineConfig {
            retention_mode: RetentionMode::Full,
            ..EngineConfig::default()
        },
    )
    .unwrap();

    for _ in 0..8 {
        assert_eq!(
            u3_full.sync_and_list_incremental_matches().unwrap(),
            find_all_matches_bruteforce(u3_full.view())
        );
        u3_full.step();
        u3_metrics.step();
    }
    assert_eq!(u3_full.view().alive_edge_count(), 12);
    assert_eq!(u3_full.view().total_node_count(), 12);
    assert_eq!(u3_metrics.view().state_hash(), u3_full.view().state_hash());

    // Snapshot resume check for 3->3.
    let mut u3_split = Universe::new(
        rule_3to3,
        &seed_3to3,
        EngineConfig {
            retention_mode: RetentionMode::Full,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    u3_split.run_steps(4);
    let snap = u3_split.view().snapshot(false);
    let mut u3_resumed = Universe::from_snapshot(snap).unwrap();
    u3_resumed.run_steps(4);
    assert_eq!(u3_resumed.view().state_hash(), u3_full.view().state_hash());
}
