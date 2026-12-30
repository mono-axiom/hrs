use hrs_core::{
    CausalDagStats, EdgeProvenance, EngineConfig, ExecutionMode, MatchBudgetReason, RetentionMode,
    SafetyLimits, SnapshotEdge, StepStatus, Universe, UniverseSnapshot, UpdatePolicy,
    find_all_matches_bruteforce,
};
use hrs_rules::{EdgeId, EventId, NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

fn make_rule(
    name: &str,
    injective: bool,
    lhs_var_count: u32,
    new_vars: Vec<u32>,
    lhs: Vec<[u32; 2]>,
    rhs: Vec<[u32; 2]>,
) -> hrs_rules::CompiledRule {
    RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some(name.to_owned()),
        arity: 2,
        injective,
        lhs_var_count,
        new_vars: new_vars.into_iter().map(VarId).collect(),
        lhs: lhs
            .into_iter()
            .map(|[u, v]| vec![VarId(u), VarId(v)])
            .collect(),
        rhs: rhs
            .into_iter()
            .map(|[u, v]| vec![VarId(u), VarId(v)])
            .collect(),
    }
    .validate()
    .expect("valid rule")
}

fn make_seed(edges: Vec<[u64; 2]>) -> hrs_rules::CompiledSeedGraph {
    SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("opt-test-seed".to_owned()),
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

fn torus_seed(side: u64) -> hrs_rules::CompiledSeedGraph {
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
    make_seed(edges)
}

fn assert_step_eq_bruteforce(u: &mut Universe, steps: u64) {
    for step_idx in 0..steps {
        let inc = u
            .sync_and_list_incremental_matches()
            .expect("sync within budget");
        let brute = find_all_matches_bruteforce(u.view());
        assert_eq!(
            inc, brute,
            "incremental matcher diverged from brute-force at step {step_idx}"
        );
        let outcome = u.step();
        if outcome.status != StepStatus::Active {
            break;
        }
    }
    let inc = u
        .sync_and_list_incremental_matches()
        .expect("final sync within budget");
    let brute = find_all_matches_bruteforce(u.view());
    assert_eq!(inc, brute, "final matcher state diverged from brute-force");
}

#[test]
fn general_storage_k5_matches_bruteforce_across_modes() {
    // 5-edge weakly connected LHS forces the GeneralStorage fallback (k >= 5).
    let rule_inj = make_rule(
        "k5-chain-inj",
        true,
        6,
        vec![],
        vec![[0, 1], [1, 2], [2, 3], [3, 4], [4, 5]],
        vec![[0, 2], [2, 1], [1, 4], [4, 3], [3, 5]],
    );
    let rule_non_inj = make_rule(
        "k5-chain-non-inj",
        false,
        6,
        vec![],
        vec![[0, 1], [1, 2], [2, 3], [3, 4], [4, 5]],
        vec![[0, 2], [2, 1], [1, 4], [4, 3], [3, 5]],
    );

    let s = make_seed(vec![
        [0, 1],
        [1, 2],
        [2, 3],
        [3, 4],
        [4, 5],
        [5, 0],
        [1, 3],
        [3, 5],
        [0, 1],
    ]);

    for rule in [rule_inj, rule_non_inj] {
        for mode in [
            ExecutionMode::MaximalDisjointBatch,
            ExecutionMode::SingleEvent,
        ] {
            for policy in [
                UpdatePolicy::OldestFirst,
                UpdatePolicy::SeededRandom { seed: 42 },
            ] {
                let mut u = Universe::new(
                    rule.clone(),
                    &s,
                    EngineConfig {
                        execution_mode: mode,
                        update_policy: policy,
                        retention_mode: RetentionMode::Full,
                        limits: SafetyLimits::default(),
                    },
                )
                .expect("create k5 universe");
                assert_step_eq_bruteforce(&mut u, 5);
            }
        }
    }
}

#[test]
fn sparse_high_ids_snapshot_and_fork_before_and_after_sync() {
    let rule = make_rule(
        "sparse-2to2",
        true,
        3,
        vec![],
        vec![[0, 1], [0, 2]],
        vec![[0, 2], [1, 2]],
    );
    let base_nodes = vec![NodeId(10), NodeId(1_000_000_000), NodeId(1_000_000_001)];
    let edge_a = EdgeId(500_000_000);
    let edge_b = EdgeId(500_000_001);
    let edge_c = EdgeId(500_000_002);

    // Build a base universe hash using a temporary valid snapshot.
    let mut dummy = UniverseSnapshot {
        schema_version: SCHEMA_VERSION.to_owned(),
        arity: 2,
        rule: rule.spec().clone(),
        execution_mode: ExecutionMode::MaximalDisjointBatch,
        update_policy: UpdatePolicy::OldestFirst,
        retention_mode: RetentionMode::MetricsOnly,
        limits: SafetyLimits::default(),
        prng_state: 0,
        step_count: 1,
        last_status: StepStatus::Active,
        next_node_id: NodeId(1_000_000_002),
        next_edge_id: EdgeId(500_000_003),
        next_event_id: EventId(1),
        causal_stats: CausalDagStats {
            max_causal_depth: 1,
            total_events: 1,
            total_causal_edges: 0,
        },
        nodes: base_nodes,
        alive_edges: vec![
            SnapshotEdge {
                id: edge_a,
                nodes: vec![NodeId(10), NodeId(1_000_000_000)],
                birth_depth: 0,
                provenance: EdgeProvenance::Seed,
            },
            SnapshotEdge {
                id: edge_b,
                nodes: vec![NodeId(10), NodeId(1_000_000_001)],
                birth_depth: 0,
                provenance: EdgeProvenance::Seed,
            },
            SnapshotEdge {
                id: edge_c,
                nodes: vec![NodeId(1_000_000_000), NodeId(1_000_000_001)],
                birth_depth: 1,
                provenance: EdgeProvenance::Event(EventId(0)),
            },
        ],
        state_hash: 0,
        history: None,
    };
    let expected_hash = {
        let mut h = hrs_core::hash::CanonicalHasher::new();
        h.write_bytes(b"hrs-core-state-v1");
        h.write_u64(dummy.next_node_id.0);
        h.write_u64(dummy.next_edge_id.0);
        h.write_u64(dummy.next_event_id.0);
        h.write_u64(dummy.step_count);
        h.write_u64(dummy.causal_stats.max_causal_depth);
        h.write_u64(dummy.causal_stats.total_events);
        h.write_u64(dummy.causal_stats.total_causal_edges);
        h.write_u64(dummy.nodes.len() as u64);
        for &n in &dummy.nodes {
            h.write_u64(n.0);
        }
        h.write_u64(dummy.alive_edges.len() as u64);
        for e in &dummy.alive_edges {
            h.write_u64(e.id.0);
            h.write_u64(e.nodes[0].0);
            h.write_u64(e.nodes[1].0);
            h.write_u64(e.birth_depth);
            match e.provenance {
                EdgeProvenance::Seed => h.write_u8(0),
                EdgeProvenance::Event(eid) => {
                    h.write_u8(1);
                    h.write_u64(eid.0);
                }
                EdgeProvenance::ExternalPerturbation => h.write_u8(2),
            }
        }
        h.finish()
    };
    dummy.state_hash = expected_hash;

    // 1. Fork BEFORE sync_matcher (matcher is uninitialized after cold snapshot load).
    let restored_cold = Universe::from_snapshot(dummy.clone()).expect("restore sparse snapshot");
    let mut forked_before_sync = restored_cold
        .fork_with_edge_flip(edge_a)
        .expect("fork before sync must be safe no-op for matcher remove");
    assert_step_eq_bruteforce(&mut forked_before_sync, 4);

    // 2. Fork AFTER sync_matcher (matcher is initialized with live matches).
    let mut restored_warm = Universe::from_snapshot(dummy).expect("restore sparse snapshot");
    let _ = restored_warm
        .sync_and_list_incremental_matches()
        .expect("warm sync");
    let mut forked_after_sync = restored_warm
        .fork_with_edge_flip(edge_a)
        .expect("fork after sync");
    assert_step_eq_bruteforce(&mut forked_after_sync, 4);
}

#[test]
fn high_candidate_v4_rules_equivalence_retention_and_budget_boundaries() {
    let r388 = make_rule(
        "r388",
        true,
        4,
        vec![],
        vec![[0, 1], [0, 2], [3, 1]],
        vec![[0, 1], [0, 2], [0, 3]],
    );
    let r115 = make_rule(
        "r115",
        true,
        4,
        vec![],
        vec![[0, 1], [0, 2], [1, 3]],
        vec![[0, 1], [2, 0], [3, 2]],
    );
    let r587 = make_rule(
        "r587",
        true,
        4,
        vec![],
        vec![[0, 1], [1, 2], [2, 3]],
        vec![[0, 3], [2, 0], [2, 1]],
    );

    // Step-by-step incremental vs brute-force equivalence on a 4x4 torus (32 edges).
    let small_torus = torus_seed(4);
    for rule in [&r388, &r115, &r587] {
        for policy in [
            UpdatePolicy::OldestFirst,
            UpdatePolicy::SeededRandom { seed: 7 },
        ] {
            let mut u = Universe::new(
                rule.clone(),
                &small_torus,
                EngineConfig {
                    execution_mode: ExecutionMode::MaximalDisjointBatch,
                    update_policy: policy,
                    retention_mode: RetentionMode::Full,
                    limits: SafetyLimits::default(),
                },
            )
            .expect("create v4 universe");
            assert_step_eq_bruteforce(&mut u, 8);
        }
    }

    // Three-tier retention + SeededRandom PRNG determinism on r587 / 6x6 torus.
    let mid_torus = torus_seed(6);
    for policy in [
        UpdatePolicy::OldestFirst,
        UpdatePolicy::SeededRandom { seed: 12345 },
    ] {
        let run = |retention_mode| {
            let mut u = Universe::new(
                r587.clone(),
                &mid_torus,
                EngineConfig {
                    execution_mode: ExecutionMode::MaximalDisjointBatch,
                    update_policy: policy,
                    retention_mode,
                    limits: SafetyLimits::default(),
                },
            )
            .expect("create");
            let summary = u.run_steps(25);
            (
                summary.state_hash,
                summary.causal_stats,
                u.view().prng_state(),
                summary.status,
            )
        };
        let m = run(RetentionMode::MetricsOnly);
        let w = run(RetentionMode::SlidingWindow { capacity: 16 });
        let f = run(RetentionMode::Full);
        assert_eq!(m, w, "MetricsOnly vs SlidingWindow diverged for {policy:?}");
        assert_eq!(m, f, "MetricsOnly vs Full diverged for {policy:?}");
    }

    // Exact BacktrackStepsExceeded boundary for r115 on torus-12x12 (batch 194).
    let torus12 = torus_seed(12);
    let mut u115 = Universe::new(
        r115.clone(),
        &torus12,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits::default(),
        },
    )
    .expect("create r115");
    let sum115 = u115.run_steps(200);
    assert_eq!(
        sum115.status,
        StepStatus::MatchBudgetExceeded(MatchBudgetReason::BacktrackStepsExceeded)
    );
    assert_eq!(sum115.steps_executed, 194);

    // Exact CandidateCapExceeded boundary: single star with 4 out-edges and injective 2->3 rule
    // produces 4 * 3 = 12 ordered matches. Cap 12 succeeds; cap 11 fails atomically.
    let star = make_seed(vec![[0, 1], [0, 2], [0, 3], [0, 4]]);
    let fork_rule = make_rule(
        "fork-cap",
        true,
        3,
        vec![],
        vec![[0, 1], [0, 2]],
        vec![[0, 2], [1, 2]],
    );
    let mut u_ok = Universe::new(
        fork_rule.clone(),
        &star,
        EngineConfig {
            limits: SafetyLimits {
                max_candidates_per_step: 12,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create ok");
    assert_eq!(u_ok.step().status, StepStatus::Active);

    let mut u_cap = Universe::new(
        fork_rule,
        &star,
        EngineConfig {
            limits: SafetyLimits {
                max_candidates_per_step: 11,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create cap");
    let out_cap = u_cap.step();
    assert_eq!(
        out_cap.status,
        StepStatus::MatchBudgetExceeded(MatchBudgetReason::CandidateCapExceeded)
    );
    assert_eq!(out_cap.events_applied, 0);
}

#[test]
fn high_churn_arena_compaction_and_fork_match_bruteforce() {
    // High-candidate v4+0 rule on 12x12 torus triggers multiple lazy-tombstone
    // rebuild_compact_arena cycles (COMPACT_MIN_SLACK = 4096) and bucket sorts.
    let r388 = make_rule(
        "r388-compact",
        true,
        4,
        vec![],
        vec![[0, 1], [0, 2], [3, 1]],
        vec![[0, 1], [0, 2], [0, 3]],
    );
    let torus12 = torus_seed(12);
    let mut u = Universe::new(
        r388,
        &torus12,
        EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits::default(),
        },
    )
    .expect("create r388");

    for batch in 1..=60_u64 {
        let out = u.step_batch();
        assert_eq!(out.status, StepStatus::Active, "unexpected halt at {batch}");
        if batch == 1 || batch == 15 || batch == 30 || batch == 60 {
            let inc = u
                .sync_and_list_incremental_matches()
                .expect("sync within budget");
            let brute = find_all_matches_bruteforce(u.view());
            assert_eq!(inc, brute, "mismatch after compaction at batch {batch}");
        }
    }

    // Also verify fork_with_edge_flip after heavy arena churn.
    let flip_target = u
        .view()
        .alive_edges()
        .find(|e| e.endpoints[0] != e.endpoints[1])
        .expect("non-self-loop edge")
        .id;
    let mut forked = u.fork_with_edge_flip(flip_target).expect("fork");
    for step_idx in 0..5 {
        let inc = forked
            .sync_and_list_incremental_matches()
            .expect("fork sync within budget");
        let brute = find_all_matches_bruteforce(forked.view());
        assert_eq!(inc, brute, "fork mismatch at step {step_idx}");
        let out = forked.step_batch();
        assert_eq!(out.status, StepStatus::Active);
    }
}
