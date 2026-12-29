use hrs_core::{
    EdgeProvenance, EngineConfig, ExecutionMode, MatchBudgetReason, RatioU64, RetentionMode,
    SafetyLimits, StepStatus, Universe, UniverseSnapshot, UpdatePolicy,
};
use hrs_rules::{EdgeId, NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

fn rule_2to4() -> hrs_rules::CompiledRule {
    RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("wolfram-2to4".to_owned()),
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
    }
    .validate()
    .expect("valid rule")
}

fn seed(edges: Vec<[u64; 2]>) -> hrs_rules::CompiledSeedGraph {
    SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("safety-seed".to_owned()),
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
fn frozen_status_and_isolated_node_retention() {
    // Rule consumes [0, 1] and [1, 2], emits only [0, 1], leaving node 2 isolated (INV-06).
    let isolate_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("leave-isolated".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![vec![VarId(0), VarId(1)]],
    }
    .validate()
    .expect("valid rule");
    let mut u = Universe::new(
        isolate_rule,
        &seed(vec![[0, 1], [1, 2]]),
        EngineConfig::default(),
    )
    .expect("create");

    let first = u.step();
    assert_eq!(first.status, StepStatus::Active);
    assert_eq!(first.events_applied, 1);
    assert_eq!(u.view().total_node_count(), 3);
    assert_eq!(u.view().active_node_count(), 2);
    assert!(u.view().contains_node(NodeId(2)));
    assert_eq!(u.view().total_degree(NodeId(2)), 0);

    let second = u.step();
    assert_eq!(second.status, StepStatus::Frozen);
    assert_eq!(second.events_applied, 0);
    assert_eq!(u.view().step_count(), 1);
}

#[test]
fn edge_limit_reached_commits_deterministic_prefix() {
    // 2 disjoint forks => each 2->4 event adds +2 net edges.
    // Start with 4 edges, set e_hard = 6: admits exactly 1 match (4 -> 6) and truncates the 2nd.
    let s = seed(vec![[0, 1], [0, 2], [10, 11], [10, 12]]);
    let mut u = Universe::new(
        rule_2to4(),
        &s,
        EngineConfig {
            limits: SafetyLimits {
                e_hard: 6,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create");

    let outcome = u.step_batch();
    assert_eq!(outcome.status, StepStatus::EdgeLimitReached);
    assert_eq!(outcome.events_applied, 1);
    assert!(outcome.truncated_batch);
    assert_eq!(outcome.alive_edges_before, 4);
    assert_eq!(outcome.alive_edges_after, 6);
    assert_eq!(u.view().next_event_id().0, 1);
}

#[test]
fn hub_blowup_respects_min_edges_and_exact_rational_boundary() {
    // Build a 100-edge star graph: center 0 has degree 20 -> 20/100 == 0.20 (NOT blowup).
    let mut edges_20: Vec<[u64; 2]> = (1..=20).map(|i| [0, i]).collect();
    for i in 100..180 {
        edges_20.push([i * 2, i * 2 + 1]);
    }
    assert_eq!(edges_20.len(), 100);

    let passive_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("passive".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 2,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)]],
        rhs: vec![vec![VarId(0), VarId(1)]],
    }
    .validate()
    .expect("valid");

    let mut u_exact = Universe::new(
        passive_rule.clone(),
        &seed(edges_20),
        EngineConfig {
            limits: SafetyLimits {
                max_hub_ratio: RatioU64::new(20, 100).unwrap(),
                hub_min_edges: 100,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create");
    assert_eq!(u_exact.step().status, StepStatus::Active);

    // Center 0 has degree 21 -> 21/100 > 0.20 (HubBlowup).
    let mut edges_21: Vec<[u64; 2]> = (1..=21).map(|i| [0, i]).collect();
    for i in 100..179 {
        edges_21.push([i * 2, i * 2 + 1]);
    }
    assert_eq!(edges_21.len(), 100);
    let mut u_over = Universe::new(
        passive_rule.clone(),
        &seed(edges_21),
        EngineConfig::default(),
    )
    .expect("create");
    let over_outcome = u_over.step();
    assert_eq!(over_outcome.status, StepStatus::HubBlowup);
    assert_eq!(over_outcome.events_applied, 0);

    // Below hub_min_edges (99 edges with huge hub) must NOT trigger HubBlowup.
    let small_star: Vec<[u64; 2]> = (1..=99).map(|i| [0, i]).collect();
    let mut u_small = Universe::new(passive_rule, &seed(small_star), EngineConfig::default())
        .expect("create small");
    assert_eq!(u_small.step().status, StepStatus::Active);
}

#[test]
fn match_budget_exceeded_reports_both_sub_reasons() {
    let s = seed(vec![[0, 1], [0, 2], [0, 3], [0, 4]]);
    let mut u_backtrack = Universe::new(
        rule_2to4(),
        &s,
        EngineConfig {
            limits: SafetyLimits {
                max_backtrack_steps: 2,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create");
    let out_bt = u_backtrack.step();
    assert_eq!(
        out_bt.status,
        StepStatus::MatchBudgetExceeded(MatchBudgetReason::BacktrackStepsExceeded)
    );
    assert_eq!(out_bt.events_applied, 0);

    let mut u_cand = Universe::new(
        rule_2to4(),
        &s,
        EngineConfig {
            limits: SafetyLimits {
                max_candidates_per_step: 1,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create");
    let out_cand = u_cand.step();
    assert_eq!(
        out_cand.status,
        StepStatus::MatchBudgetExceeded(MatchBudgetReason::CandidateCapExceeded)
    );
    assert_eq!(out_cand.events_applied, 0);
}

#[test]
fn full_event_log_limit_reached_stops_without_silent_drop() {
    let s = seed(vec![[0, 1], [0, 2], [10, 11], [10, 12], [20, 21], [20, 22]]);
    let mut u = Universe::new(
        rule_2to4(),
        &s,
        EngineConfig {
            retention_mode: RetentionMode::Full,
            limits: SafetyLimits {
                max_full_event_log: 2,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .expect("create");

    let out = u.step_batch();
    assert_eq!(out.status, StepStatus::EventLogLimitReached);
    assert_eq!(out.events_applied, 2);
    assert!(out.truncated_batch);
    assert_eq!(u.view().history().retained_len(), 2);
    assert_eq!(u.view().causal_stats().total_events, 2);

    let out2 = u.step_batch();
    assert_eq!(out2.status, StepStatus::EventLogLimitReached);
    assert_eq!(out2.events_applied, 0);
}

#[test]
fn batch_sync_isolation_and_declaration_order_id_allocation() {
    // 2->3 rule with 2 new vars declared in reverse numeric order [VarId(4), VarId(3)].
    // Verify new NodeIds follow `new_vars` declaration order and RHS EdgeIds follow `rhs` order.
    let order_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("decl-order".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 2,
        new_vars: vec![VarId(4), VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)]],
        rhs: vec![
            vec![VarId(0), VarId(3)], // uses 2nd new var (NodeId(3))
            vec![VarId(4), VarId(1)], // uses 1st new var (NodeId(2))
        ],
    }
    .validate()
    .expect("valid rule");

    let mut u = Universe::new(
        order_rule,
        &seed(vec![[0, 1]]),
        EngineConfig {
            execution_mode: ExecutionMode::SingleEvent,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::Full,
            limits: SafetyLimits::default(),
        },
    )
    .expect("create");

    let out = u.step();
    assert_eq!(out.status, StepStatus::Active);
    assert_eq!(out.events_applied, 1);

    // Seed used NodeIds 0, 1 and EdgeId 0. New nodes: 2 (VarId 4), 3 (VarId 3).
    // New edges: EdgeId(1) = [0, 3], EdgeId(2) = [2, 1].
    let e1 = u.view().edge(EdgeId(1)).expect("edge 1");
    let e2 = u.view().edge(EdgeId(2)).expect("edge 2");
    assert_eq!(e1.endpoints, [NodeId(0), NodeId(3)]);
    assert_eq!(e2.endpoints, [NodeId(2), NodeId(1)]);
    assert_eq!(e1.birth_depth, 1);
    assert_eq!(e2.birth_depth, 1);
    assert_eq!(e1.provenance, EdgeProvenance::Event(hrs_rules::EventId(0)));

    // Batch sync isolation: in a 1-step chain rule [0,1]->[1,2], newly born edges in
    // batch 0 MUST NOT fire within batch 0.
    let chain_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("chain".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 2,
        new_vars: vec![VarId(2)],
        lhs: vec![vec![VarId(0), VarId(1)]],
        rhs: vec![vec![VarId(1), VarId(2)]],
    }
    .validate()
    .expect("valid chain");
    let mut ub = Universe::new(chain_rule, &seed(vec![[0, 1]]), EngineConfig::default()).unwrap();
    let b0 = ub.step_batch();
    assert_eq!(b0.events_applied, 1);
    assert_eq!(b0.alive_edges_after, 1);
    let b1 = ub.step_batch();
    assert_eq!(b1.events_applied, 1);
    assert_eq!(ub.view().causal_stats().max_causal_depth, 2);
}

#[test]
fn decision_d_cold_rebuild_budget_only_applies_to_resumed_positive_step_snapshot() {
    // 1. Build a healthy snapshot with step_count > 0 and 10 edges.
    let s = seed(vec![[0, 1], [0, 2], [0, 3]]);
    let mut u = Universe::new(
        rule_2to4(),
        &s,
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits::default(),
            ..EngineConfig::default()
        },
    )
    .expect("create");
    u.run_steps(2);
    assert!(u.view().step_count() > 0);
    let mut snap = u.view().snapshot(false);
    // Lower max_backtrack_steps far below what a full cold rebuild needs,
    // while keeping step_count > 0.
    snap.limits.max_backtrack_steps = 4;
    let snap_json = snap.to_pretty_json_lf().expect("serialize");

    // 2. step_count == 0 snapshot MUST strictly enforce max_backtrack_steps = 4.
    let mut fresh_snap = Universe::new(
        rule_2to4(),
        &s,
        EngineConfig {
            limits: SafetyLimits {
                max_backtrack_steps: 4,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .unwrap()
    .view()
    .snapshot(false);
    fresh_snap.step_count = 0;
    fresh_snap.state_hash = Universe::new(rule_2to4(), &s, EngineConfig::default())
        .unwrap()
        .view()
        .state_hash();
    let mut fresh_resumed = Universe::from_snapshot(fresh_snap).expect("load fresh");
    assert_eq!(
        fresh_resumed.step().status,
        StepStatus::MatchBudgetExceeded(MatchBudgetReason::BacktrackStepsExceeded)
    );

    // 3. step_count > 0 resumed snapshot gets ONE cold rebuild with alive_edges.saturating_mul(64),
    //    then reverts strictly to max_backtrack_steps = 4 on the subsequent incremental step.
    let mut resumed = Universe::from_snapshot(UniverseSnapshot::from_json_str(&snap_json).unwrap())
        .expect("load resumed");
    let first_after_resume = resumed.step();
    assert_eq!(first_after_resume.status, StepStatus::Active);
    assert!(first_after_resume.events_applied > 0);

    let second_after_resume = resumed.step();
    assert_eq!(
        second_after_resume.status,
        StepStatus::MatchBudgetExceeded(MatchBudgetReason::BacktrackStepsExceeded)
    );
}
