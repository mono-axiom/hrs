use hrs_core::{
    CoreError, DEFAULT_SLIDING_WINDOW_CAPACITY, EdgeProvenance, EngineConfig, ExecutionMode,
    ResolvedProvenance, RetentionMode, SafetyLimits, SplitMix64, StepStatus, Universe,
    UniverseSnapshot, UpdatePolicy, find_all_matches_bruteforce,
};
use hrs_rules::{EdgeId, EventId, NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

fn rule_2to4(injective: bool) -> hrs_rules::CompiledRule {
    RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("wolfram-2to4".to_owned()),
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
    .expect("valid rule")
}

fn seed(edges: Vec<[u64; 2]>) -> hrs_rules::CompiledSeedGraph {
    SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("test-seed".to_owned()),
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

fn assert_incremental_equals_bruteforce(universe: &mut Universe, steps: u64) {
    for step_idx in 0..steps {
        let inc = universe
            .sync_and_list_incremental_matches()
            .expect("incremental sync within budget");
        let brute = find_all_matches_bruteforce(universe.view());
        assert_eq!(
            inc, brute,
            "incremental matcher diverged from brute-force oracle before step {step_idx}"
        );
        let outcome = universe.step();
        if outcome.status != StepStatus::Active {
            break;
        }
    }
    let inc = universe
        .sync_and_list_incremental_matches()
        .expect("final sync within budget");
    let brute = find_all_matches_bruteforce(universe.view());
    assert_eq!(inc, brute, "final matcher state diverged from brute-force");
}

#[test]
fn splitmix64_matches_known_reference_sequence() {
    let mut rng = SplitMix64::new(0);
    assert_eq!(rng.next_u64(), 0xE220_A839_7B1D_CDAF);
    assert_eq!(rng.next_u64(), 0x6E78_9E6A_A1B9_65F4);
    assert_eq!(rng.next_u64(), 0x06C4_5D18_8009_454F);
}

#[test]
fn incremental_matches_bruteforce_across_complex_topologies_and_modes() {
    // 1. Symmetric LHS with parallel edges and self-loops (injective = true & false).
    let complex_seed = seed(vec![[0, 1], [0, 1], [0, 2], [0, 0], [1, 2], [2, 0], [1, 1]]);
    for injective in [true, false] {
        for mode in [
            ExecutionMode::MaximalDisjointBatch,
            ExecutionMode::SingleEvent,
        ] {
            for policy in [
                UpdatePolicy::OldestFirst,
                UpdatePolicy::SeededRandom {
                    seed: 0x0000_0000_0000_0002,
                },
            ] {
                let mut u = Universe::new(
                    rule_2to4(injective),
                    &complex_seed,
                    EngineConfig {
                        execution_mode: mode,
                        update_policy: policy,
                        retention_mode: RetentionMode::Full,
                        limits: SafetyLimits {
                            e_hard: 400,
                            ..SafetyLimits::default()
                        },
                    },
                )
                .expect("create universe");
                assert_incremental_equals_bruteforce(&mut u, 6);
            }
        }
    }

    // 2. Duplicate LHS template edges (must bind distinct EdgeIds).
    let dup_lhs_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("dup-lhs".to_owned()),
        arity: 2,
        injective: false,
        lhs_var_count: 2,
        new_vars: vec![VarId(2)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(1)]],
        rhs: vec![
            vec![VarId(0), VarId(2)],
            vec![VarId(2), VarId(1)],
            vec![VarId(0), VarId(1)],
        ],
    }
    .validate()
    .expect("valid dup-lhs rule");
    let dup_seed = seed(vec![[0, 1], [0, 1], [0, 1], [1, 1], [1, 1]]);
    let mut u = Universe::new(dup_lhs_rule, &dup_seed, EngineConfig::default()).expect("create");
    assert_incremental_equals_bruteforce(&mut u, 5);

    // 3. Controlled fork_with_edge_flip keeps matcher consistent with brute-force.
    let mut base = Universe::new(
        rule_2to4(true),
        &seed(vec![[0, 1], [0, 2], [0, 3]]),
        EngineConfig::default(),
    )
    .expect("create base");
    let _ = base.sync_and_list_incremental_matches().unwrap();
    let _ = base.step();
    let base_hash_before = base.view().state_hash();
    let non_loop_edge = base
        .view()
        .alive_edges()
        .find(|e| e.endpoints[0] != e.endpoints[1])
        .expect("non-loop edge")
        .id;
    let orig_depth = base.view().edge(non_loop_edge).unwrap().birth_depth;
    let orig_events = base.view().causal_stats().total_events;
    let orig_causal_edges = base.view().causal_stats().total_causal_edges;

    let mut forked = base.fork_with_edge_flip(non_loop_edge).expect("fork");
    assert_eq!(base.view().state_hash(), base_hash_before);
    assert_eq!(forked.view().causal_stats().total_events, orig_events);
    assert_eq!(
        forked.view().causal_stats().total_causal_edges,
        orig_causal_edges
    );
    let flipped = forked
        .view()
        .alive_edges()
        .find(|e| e.provenance == EdgeProvenance::ExternalPerturbation)
        .expect("perturbed edge");
    assert_eq!(flipped.birth_depth, orig_depth);
    assert_eq!(
        forked.view().resolve_edge_provenance(flipped.id),
        Some(ResolvedProvenance::ExternalPerturbation)
    );
    assert_incremental_equals_bruteforce(&mut forked, 5);
}

#[test]
fn three_tier_retention_is_bit_exact_and_full_dag_matches_stats_one_to_one() {
    // Also tests Decision B deduplication: consuming 2 edges produced by the SAME
    // parent EventId counts as 1 causal edge both in Full event records and in stats.
    let same_parent_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("multi-from-same-parent".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
        rhs: vec![
            vec![VarId(3), VarId(1)],
            vec![VarId(3), VarId(2)],
            vec![VarId(1), VarId(2)],
        ],
    }
    .validate()
    .expect("valid rule");
    let s = seed(vec![[0, 1], [0, 2], [0, 3], [0, 4], [0, 5], [0, 6]]);

    let modes = [
        RetentionMode::MetricsOnly,
        RetentionMode::SlidingWindow {
            capacity: DEFAULT_SLIDING_WINDOW_CAPACITY,
        },
        RetentionMode::SlidingWindow { capacity: 2 },
        RetentionMode::Full,
    ];

    let mut snapshots = Vec::new();
    for retention_mode in modes {
        let mut u = Universe::new(
            same_parent_rule.clone(),
            &s,
            EngineConfig {
                execution_mode: ExecutionMode::MaximalDisjointBatch,
                update_policy: UpdatePolicy::OldestFirst,
                retention_mode,
                limits: SafetyLimits::default(),
            },
        )
        .expect("create");
        let summary = u.run_steps(6);
        assert_eq!(summary.status, StepStatus::Active);
        snapshots.push((retention_mode, u));
    }

    let baseline_hash = snapshots[0].1.view().state_hash();
    let baseline_stats = *snapshots[0].1.view().causal_stats();
    let baseline_edges: Vec<_> = snapshots[0].1.view().alive_edges().copied().collect();

    for (mode, u) in &snapshots {
        let v = u.view();
        assert_eq!(v.state_hash(), baseline_hash, "hash mismatch for {mode:?}");
        assert_eq!(
            *v.causal_stats(),
            baseline_stats,
            "stats mismatch for {mode:?}"
        );
        let edges: Vec<_> = v.alive_edges().copied().collect();
        assert_eq!(edges, baseline_edges, "edges mismatch for {mode:?}");
    }

    // MetricsOnly stores zero events and resolves Event(_) to TruncatedAncestor (never Seed).
    let metrics_view = snapshots[0].1.view();
    assert_eq!(metrics_view.history().retained_len(), 0);
    let any_event_edge = metrics_view
        .alive_edges()
        .find(|e| matches!(e.provenance, EdgeProvenance::Event(_)))
        .expect("event-born edge");
    assert_eq!(
        metrics_view.resolve_edge_provenance(any_event_edge.id),
        Some(ResolvedProvenance::TruncatedAncestor)
    );

    // SlidingWindow(2) handles single-batch overflow (> capacity) and truncates old ancestors.
    let win2_view = snapshots[2].1.view();
    assert_eq!(win2_view.history().retained_len(), 2);
    assert_eq!(
        win2_view.history().resolve_event_ref(EventId(0)),
        hrs_core::CausalParent::TruncatedAncestor
    );
    let floor = win2_view.history().window_floor().expect("floor set");
    assert!(floor.0 > 0);
    assert_eq!(
        win2_view.history().resolve_event_ref(floor),
        hrs_core::CausalParent::Event(floor)
    );

    // Full mode: Decision B 1:1 edge-count identity + verify at least one dedup event occurred.
    let full_events = snapshots[3].1.view().history().events();
    assert_eq!(full_events.len() as u64, baseline_stats.total_events);
    let full_dag_edge_count: u64 = full_events
        .iter()
        .map(|e| e.parent_events.len() as u64)
        .sum();
    assert_eq!(full_dag_edge_count, baseline_stats.total_causal_edges);

    let saw_same_parent_dedup = full_events.iter().any(|ev| {
        let mut raw_parents = Vec::new();
        for &cid in &ev.consumed_edges {
            if let Some(producer) = full_events
                .iter()
                .find(|prev| prev.created_edges.contains(&cid))
            {
                raw_parents.push(producer.id);
            }
        }
        raw_parents.len() > ev.parent_events.len()
    });
    assert!(
        saw_same_parent_dedup,
        "expected at least one event consuming two edges from the same parent event"
    );
}

#[test]
fn snapshot_round_trip_and_resume_match_continuous_run() {
    let s = seed(vec![[0, 1], [0, 2], [0, 3]]);
    for mode in [
        ExecutionMode::MaximalDisjointBatch,
        ExecutionMode::SingleEvent,
    ] {
        for policy in [
            UpdatePolicy::OldestFirst,
            UpdatePolicy::SeededRandom {
                seed: 0x0000_0000_0000_0001,
            },
        ] {
            for include_history in [false, true] {
                let config = EngineConfig {
                    execution_mode: mode,
                    update_policy: policy,
                    retention_mode: RetentionMode::Full,
                    limits: SafetyLimits::default(),
                };
                let mut continuous = Universe::new(rule_2to4(true), &s, config).expect("create");
                continuous.run_steps(6);

                let mut split = Universe::new(rule_2to4(true), &s, config).expect("create split");
                split.run_steps(3);
                let snap_json = split
                    .view()
                    .snapshot(include_history)
                    .to_pretty_json_lf()
                    .expect("serialize snapshot");
                let snap = UniverseSnapshot::from_json_str(&snap_json).expect("parse snapshot");
                let mut resumed = Universe::from_snapshot(snap).expect("restore snapshot");
                resumed.run_steps(3);

                assert_eq!(resumed.view().state_hash(), continuous.view().state_hash());
                assert_eq!(
                    resumed.view().causal_stats(),
                    continuous.view().causal_stats()
                );
                assert_eq!(
                    resumed.view().next_edge_id(),
                    continuous.view().next_edge_id()
                );
                assert_eq!(
                    resumed.view().next_node_id(),
                    continuous.view().next_node_id()
                );
                assert_eq!(
                    resumed.view().next_event_id(),
                    continuous.view().next_event_id()
                );
                if !include_history {
                    assert!(!resumed.view().history().is_complete());
                    assert_eq!(
                        resumed.view().history().resolve_event_ref(EventId(0)),
                        hrs_core::CausalParent::TruncatedAncestor
                    );
                } else {
                    assert!(resumed.view().history().is_complete());
                }
            }
        }
    }

    // Reject tampered state_hash and incompatible schema major.
    let mut u = Universe::new(rule_2to4(true), &s, EngineConfig::default()).expect("create");
    u.run_steps(2);
    let mut bad_hash = u.view().snapshot(false);
    bad_hash.state_hash ^= 1;
    assert!(matches!(
        Universe::from_snapshot(bad_hash).unwrap_err(),
        CoreError::SnapshotHashMismatch { .. }
    ));

    let mut bad_major = u.view().snapshot(false);
    bad_major.schema_version = "2.0.0".to_owned();
    assert!(matches!(
        Universe::from_snapshot(bad_major).unwrap_err(),
        CoreError::Rule(_)
    ));

    // Reject flipping a self-loop edge.
    let loop_seed = seed(vec![[0, 0]]);
    let loop_u =
        Universe::new(rule_2to4(false), &loop_seed, EngineConfig::default()).expect("create");
    assert_eq!(
        loop_u.fork_with_edge_flip(EdgeId(0)).unwrap_err(),
        CoreError::CannotFlipSelfLoop(EdgeId(0))
    );
}
