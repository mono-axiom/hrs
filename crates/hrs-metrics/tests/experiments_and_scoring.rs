use hrs_core::{EngineConfig, RetentionMode, SafetyLimits, Universe};
use hrs_metrics::{
    CausalDriftConfig, DefectCluster, DefectTracker, ExperimentAConfig, ExperimentBConfig,
    ExperimentCConfig, ExperimentDConfig, LightConeDistanceBasis, MetricsConfig, ScoringConfig,
    TerminationClass, TrackKind, analyze_exponential_blowup, detect_defect_clusters,
    run_causal_drift_test, run_experiment_a, run_experiment_b_from_universe, run_experiment_d,
    run_experiment_suite, score_manifold_geometry_bonus,
};
use hrs_rules::{EdgeId, NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};
use std::collections::BTreeSet;

fn make_seed(
    name: &str,
    nodes: Option<Vec<u64>>,
    edges: Vec<[u64; 2]>,
) -> hrs_rules::CompiledSeedGraph {
    SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some(name.to_owned()),
        arity: 2,
        nodes: nodes.map(|ns| ns.into_iter().map(NodeId).collect()),
        edges: edges
            .into_iter()
            .map(|[u, v]| vec![NodeId(u), NodeId(v)])
            .collect(),
    }
    .validate()
    .expect("valid seed")
}

fn passive_rule() -> hrs_rules::CompiledRule {
    RuleSpec {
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
    .unwrap()
}

fn wolfram_2to4_rule() -> hrs_rules::CompiledRule {
    RuleSpec {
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
    }
    .validate()
    .unwrap()
}

fn conservative_3to3_rule() -> hrs_rules::CompiledRule {
    RuleSpec {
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
    .unwrap()
}

fn ring_edges(n: u64) -> Vec<[u64; 2]> {
    (0..n).map(|i| [i, (i + 1) % n]).collect()
}

fn torus_edges(side: u64) -> Vec<[u64; 2]> {
    let mut edges = Vec::new();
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

fn assert_all_numbers_finite(value: &serde_json::Value) {
    match value {
        serde_json::Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                assert!(f.is_finite(), "non-finite float in JSON: {n}");
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                assert_all_numbers_finite(item);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                assert_all_numbers_finite(item);
            }
        }
        _ => {}
    }
}

#[test]
fn experiment_a_measures_ring_torus_multiedge_invariance_and_null_when_insufficient() {
    let cfg = ExperimentAConfig::default();

    // 1D ring of 64 nodes: N(r) = 2r + 1 for r in 2..=15 -> exact OLS slope ≈ 0.913906707256199.
    let u_ring = Universe::new(
        passive_rule(),
        &make_seed("ring-64", None, ring_edges(64)),
        EngineConfig::default(),
    )
    .unwrap();
    let r_ring = run_experiment_a(u_ring.view(), &cfg);
    let d_ring = r_ring.d_eff.expect("ring d_eff");
    let r2_ring = r_ring.r_squared.expect("ring r2");
    assert!(
        (d_ring - 0.913_906_707_256_199).abs() < 1e-12,
        "d_ring={d_ring}"
    );
    assert!((d_ring - 1.0).abs() < 0.10, "d_ring={d_ring}");
    assert!(r2_ring > 0.99, "r2_ring={r2_ring}");

    // Adding parallel edges and self-loops must NOT change hop-based d_eff / R².
    let mut ring_multi = ring_edges(64);
    ring_multi.push([0, 1]);
    ring_multi.push([5, 5]);
    let u_ring_multi = Universe::new(
        passive_rule(),
        &make_seed("ring-64-multi", None, ring_multi),
        EngineConfig::default(),
    )
    .unwrap();
    let r_multi = run_experiment_a(u_ring_multi.view(), &cfg);
    assert_eq!(r_multi.d_eff, r_ring.d_eff);
    assert_eq!(r_multi.r_squared, r_ring.r_squared);

    // 2D torus 16x16 -> d_eff near 2.0, R² > 0.99.
    let u_torus = Universe::new(
        passive_rule(),
        &make_seed("torus-16", None, torus_edges(16)),
        EngineConfig::default(),
    )
    .unwrap();
    let r_torus = run_experiment_a(u_torus.view(), &cfg);
    let d_torus = r_torus.d_eff.expect("torus d_eff");
    let r2_torus = r_torus.r_squared.expect("torus r2");
    assert!((1.6..=2.2).contains(&d_torus), "d_torus={d_torus}");
    assert!(r2_torus > 0.99, "r2_torus={r2_torus}");

    // Tiny graph (< 3 valid radii) MUST emit literal JSON null and score 0.0.
    let u_tiny = Universe::new(
        passive_rule(),
        &make_seed("tiny", None, vec![[0, 1], [1, 2], [2, 3]]),
        EngineConfig::default(),
    )
    .unwrap();
    let r_tiny = run_experiment_a(u_tiny.view(), &cfg);
    assert!(r_tiny.insufficient_points);
    assert!(r_tiny.d_eff.is_none() && r_tiny.r_squared.is_none());
    let json = serde_json::to_string(&r_tiny).unwrap();
    assert!(json.contains("\"d_eff\":null"));
    assert!(json.contains("\"r_squared\":null"));
    assert_eq!(
        score_manifold_geometry_bonus(&r_tiny, &ScoringConfig::default()),
        0.0
    );

    // Wolfram 2->4 calibration (small warmup for fast test).
    let mut u_w = Universe::new(
        wolfram_2to4_rule(),
        &make_seed("out-fork", None, vec![[0, 1], [0, 2]]),
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits {
                e_hard: 5_000,
                hub_min_edges: 10_000,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .unwrap();
    u_w.run_steps(8);
    let r_w = run_experiment_a(u_w.view(), &cfg);
    assert_eq!(r_w.lcc_ratio, 1.0);
    assert!(r_w.sampled_roots > 0);
}

#[test]
fn experiment_b_enforces_shared_space_distance_basis_diameter_mode_and_gates() {
    // 1. Exact diameter (|V_lcc| <= 512) and self-loop exclusion on central edge selection.
    let mut edges_with_loops = ring_edges(30);
    for i in 0..30 {
        edges_with_loops.push([i, i]);
    }
    let u_cons = Universe::new(
        conservative_3to3_rule(),
        &make_seed("ring-loops", None, edges_with_loops),
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let hash_before = u_cons.view().state_hash();
    let b_cfg = ExperimentBConfig::default();
    let rep_cons =
        run_experiment_b_from_universe(&u_cons, TrackKind::Conservative, 0, &b_cfg).expect("exp b");
    // Caller universe MUST be untouched (INV-05).
    assert_eq!(u_cons.view().state_hash(), hash_before);
    assert!(rep_cons.executed);
    assert!(!rep_cons.d_lcc_estimated);
    assert_eq!(
        rep_cons.distance_basis,
        LightConeDistanceBasis::PreForkBaselineB0Shared
    );
    let [eu, ev] = rep_cons.perturbation_endpoints.expect("endpoints");
    assert_ne!(eu, ev, "self-loop must be excluded");
    assert!(rep_cons.k_eff >= 5 && rep_cons.k_eff <= 20);

    // 2. Estimated diameter (|V_lcc| > 512).
    let u_big = Universe::new(
        passive_rule(),
        &make_seed("ring-520", None, ring_edges(520)),
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let rep_big = run_experiment_b_from_universe(&u_big, TrackKind::Conservative, 0, &b_cfg)
        .expect("exp b big");
    assert!(rep_big.executed);
    assert!(rep_big.d_lcc_estimated);
    assert!(rep_big.d_lcc >= 200);

    // 3. Expanding track post-fork divergence tracks new nodes separately without wormholes.
    let mut u_exp = Universe::new(
        wolfram_2to4_rule(),
        &make_seed("out-fork", None, vec![[0, 1], [0, 2]]),
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits {
                e_hard: 5_000,
                hub_min_edges: 10_000,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .unwrap();
    u_exp.run_steps(4);
    let exp_b_cfg = ExperimentBConfig {
        expanding_window_batches: 3,
        ..ExperimentBConfig::default()
    };
    let rep_exp =
        run_experiment_b_from_universe(&u_exp, TrackKind::BoundedExpanding, 4, &exp_b_cfg)
            .expect("exp b expanding");
    assert!(rep_exp.executed);
    assert!(rep_exp.id_offset_impact_present);
    assert!(rep_exp.r_front_end <= rep_exp.d_lcc);

    // 4. Disconnected diff edge is counted separately and excluded from r_front.
    // Rule flips any edge [x,y] -> [y,x] on two disjoint components: {0,1} and {2,3} initially;
    // actually, a 2-edge rule linking [x,y],[z,w] would violate INV-03, so test with a chain
    // where a rewrite removes all shared edges on step 1 -> shared_edges_depleted == true, covered_ratio == 0.0!
    let grow_drop_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("grow-drop".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 2,
        new_vars: vec![VarId(2)],
        lhs: vec![vec![VarId(0), VarId(1)]],
        rhs: vec![vec![VarId(0), VarId(2)], vec![VarId(2), VarId(1)]],
    }
    .validate()
    .unwrap();
    let u_dep = Universe::new(
        grow_drop_rule,
        &make_seed("single-edge", None, vec![[0, 1]]),
        EngineConfig::default(),
    )
    .unwrap();
    let rep_dep = run_experiment_b_from_universe(
        &u_dep,
        TrackKind::BoundedExpanding,
        0,
        &ExperimentBConfig {
            expanding_window_batches: 1,
            ..ExperimentBConfig::default()
        },
    )
    .unwrap();
    assert!(rep_dep.shared_edges_depleted_end);
    assert_eq!(rep_dep.covered_ratio_end, 0.0);
    assert!(rep_dep.new_nodes_baseline_end > 0);
    assert!(
        rep_dep.v_shared_boundary_degree_diff_end == 0 || rep_dep.post_fork_edges_baseline_end > 0
    );

    // 5. Hard coverage threshold (>= 0.80) fails hard gate.
    let u_cov = Universe::new(
        passive_rule(),
        &make_seed("single-edge-passive", None, vec![[0, 1]]),
        EngineConfig::default(),
    )
    .unwrap();
    let rep_cov = run_experiment_b_from_universe(
        &u_cov,
        TrackKind::Conservative,
        0,
        &ExperimentBConfig {
            max_covered_ratio: 0.80,
            ..ExperimentBConfig::default()
        },
    )
    .unwrap();
    assert!(rep_cov.executed);
    assert!(rep_cov.exceeded_coverage_limit);
    assert!(!rep_cov.passed_hard_gate);

    // 6. Hard early speed threshold (> 3.0) fails hard gate when configured tightly.
    let mut ring_swap_edges = ring_edges(40);
    ring_swap_edges.sort();
    let u_spd = Universe::new(
        conservative_3to3_rule(),
        &make_seed("ring-40", None, ring_swap_edges),
        EngineConfig::default(),
    )
    .unwrap();
    let rep_spd = run_experiment_b_from_universe(
        &u_spd,
        TrackKind::Conservative,
        0,
        &ExperimentBConfig {
            max_early_front_speed: 0.0001,
            ..ExperimentBConfig::default()
        },
    )
    .unwrap();
    if rep_spd.early_front_speed > 0.0001 {
        assert!(rep_spd.exceeded_early_speed_limit);
        assert!(!rep_spd.passed_hard_gate);
    }
}

#[test]
fn experiment_c_handles_sigma_zero_cluster_cap_tiebreak_and_retention_equivalence() {
    let cfg = ExperimentCConfig::default();

    // Regular graph (all degrees == 2, sigma == 0.0) without triangles -> zero clusters.
    let u_reg = Universe::new(
        passive_rule(),
        &make_seed("ring-30", None, ring_edges(30)),
        EngineConfig::default(),
    )
    .unwrap();
    assert!(detect_defect_clusters(u_reg.view(), &cfg).is_empty());

    // Add one triangle attached to a 30-node ring: cluster size 3 / 30 = 0.10 < 0.15 -> detected.
    let mut tri_edges = ring_edges(30);
    tri_edges.push([0, 2]);
    let u_tri = Universe::new(
        passive_rule(),
        &make_seed("ring-tri", None, tri_edges),
        EngineConfig::default(),
    )
    .unwrap();
    let clusters = detect_defect_clusters(u_tri.view(), &cfg);
    assert_eq!(clusters.len(), 1);
    assert!(clusters[0].nodes.contains(&NodeId(0)));
    assert!(clusters[0].nodes.contains(&NodeId(1)));
    assert!(clusters[0].nodes.contains(&NodeId(2)));

    // Single cluster >= 15% of |V_active| must be excluded (triangle of 3 / 10 = 0.30).
    let mut big_tri = ring_edges(10);
    big_tri.push([0, 2]);
    let u_big_tri = Universe::new(
        passive_rule(),
        &make_seed("small-ring-tri", None, big_tri),
        EngineConfig::default(),
    )
    .unwrap();
    assert!(detect_defect_clusters(u_big_tri.view(), &cfg).is_empty());

    // Static untouched triangle surviving 12 batches is NOT a stable defect (zero EdgeId change).
    let mut static_tracker = DefectTracker::new(cfg.clone());
    for b in 0..12 {
        static_tracker.observe(b, u_tri.view());
    }
    let static_rep = static_tracker.finalize();
    assert_eq!(static_rep.stable_defect_count, 0);
    assert_eq!(static_rep.static_long_lived_count, 1);

    // Dynamic interacting triangle (EdgeId changes across batches) IS counted as a stable defect.
    let mut dyn_tracker = DefectTracker::new(cfg.clone());
    for b in 0..12_u64 {
        let mut nodes = BTreeSet::new();
        nodes.insert(NodeId(0));
        nodes.insert(NodeId(1));
        nodes.insert(NodeId(2));
        let mut incident = BTreeSet::new();
        incident.insert(EdgeId(b));
        incident.insert(EdgeId(100));
        dyn_tracker.observe_clusters(
            b,
            vec![DefectCluster {
                nodes,
                incident_edges: incident,
                min_node_id: NodeId(0),
            }],
        );
    }
    let dyn_rep = dyn_tracker.finalize();
    assert_eq!(dyn_rep.stable_defect_count, 1);
    assert_eq!(dyn_rep.longest_defect_life, 12);

    // Deterministic tie-break test: two tracks tied at exact Jaccard 1/3 match by prev_track_id asc.
    let mut tie_tracker = DefectTracker::new(ExperimentCConfig {
        min_jaccard: 0.30,
        min_stable_lifespan: 2,
        ..cfg.clone()
    });
    let mk_cluster = |ns: &[u64], e: u64| DefectCluster {
        nodes: ns.iter().copied().map(NodeId).collect(),
        incident_edges: BTreeSet::from([EdgeId(e)]),
        min_node_id: NodeId(ns[0]),
    };
    tie_tracker.observe_clusters(0, vec![mk_cluster(&[0, 1], 10), mk_cluster(&[2, 3], 20)]);
    // New cluster {1, 2} has Jaccard 1/3 with both {0, 1} (track 0) and {2, 3} (track 1).
    tie_tracker.observe_clusters(1, vec![mk_cluster(&[1, 2], 30)]);
    let tie_rep = tie_tracker.finalize();
    assert_eq!(tie_rep.stable_defect_count, 1);
    assert_eq!(tie_rep.stable_defects[0].track_id, 0);

    // Equivalence across MetricsOnly, SlidingWindow, and Full.
    let run_mode = |mode: RetentionMode| {
        let mut u = Universe::new(
            conservative_3to3_rule(),
            &make_seed("ring-30-c", None, ring_edges(30)),
            EngineConfig {
                retention_mode: mode,
                ..EngineConfig::default()
            },
        )
        .unwrap();
        let mut tr = DefectTracker::new(cfg.clone());
        tr.observe(0, u.view());
        for b in 1..=20 {
            if u.step_batch().events_applied > 0 {
                tr.observe(b, u.view());
            }
        }
        tr.finalize()
    };
    let r_m = run_mode(RetentionMode::MetricsOnly);
    let r_w = run_mode(RetentionMode::SlidingWindow { capacity: 16 });
    let r_f = run_mode(RetentionMode::Full);
    assert_eq!(r_m, r_w);
    assert_eq!(r_m, r_f);
}

#[test]
fn experiment_d_blowup_guard_terminations_and_causal_drift_test() {
    let d_cfg = ExperimentDConfig::default();

    // Conservative rule (r_max == 1.0) disables exponential blowup check safely (zero NaN/Inf).
    let cons_blowup = analyze_exponential_blowup(
        &conservative_3to3_rule(),
        &[(0, 200), (1, 200), (2, 200), (3, 200)],
        &d_cfg,
    );
    assert!(!cons_blowup.enabled);
    assert!(!cons_blowup.detected);
    assert!(cons_blowup.r_max.is_finite() && cons_blowup.r_max == 1.0);
    assert!(cons_blowup.doubling_threshold_batches.is_none());

    // Exponential 2->4 series (> 1.70x consecutive) triggers blowup detection.
    let exp_series: Vec<(u64, u64)> = (0..7).map(|t| (t, 100 * (1_u64 << t))).collect();
    let exp_blowup = analyze_exponential_blowup(&wolfram_2to4_rule(), &exp_series, &d_cfg);
    assert!(exp_blowup.enabled);
    assert!(exp_blowup.consecutive_ratio_triggered);
    assert!(exp_blowup.detected);

    // NoInitialMatch vs FrozenEarly.
    let d_no_match = run_experiment_d(
        &conservative_3to3_rule(),
        &make_seed("single", None, vec![[0, 1]]),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        32,
        &ExperimentDConfig {
            conservative_batches: 20,
            ..d_cfg.clone()
        },
    )
    .unwrap();
    assert_eq!(d_no_match.termination, TerminationClass::NoInitialMatch);
    assert!(!d_no_match.passed_hard_gate);

    let shrink_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("shrink".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![vec![VarId(0), VarId(1)]],
    }
    .validate()
    .unwrap();
    let d_frozen = run_experiment_d(
        &shrink_rule,
        &make_seed("path2", None, vec![[0, 1], [1, 2]]),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        32,
        &ExperimentDConfig {
            conservative_batches: 20,
            ..d_cfg.clone()
        },
    )
    .unwrap();
    assert_eq!(d_frozen.termination, TerminationClass::FrozenEarly);

    // Short cycle detection on a flip rule (unlabeled 1-WL hash matches batch 0 -> period 1).
    let flip_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("flip".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 2,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)]],
        rhs: vec![vec![VarId(1), VarId(0)]],
    }
    .validate()
    .unwrap();
    let d_cycle = run_experiment_d(
        &flip_rule,
        &make_seed("edge", None, vec![[0, 1]]),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        32,
        &ExperimentDConfig {
            conservative_batches: 20,
            ..d_cfg.clone()
        },
    )
    .unwrap();
    assert_eq!(d_cycle.termination, TerminationClass::ShortCycleDetected);
    assert_eq!(d_cycle.short_cycle.unwrap().period, 1);

    // Expanding EdgeLimitReached is neutral normal stop (passed_hard_gate only fails on blowup/freeze/hub/cycle).
    let d_exp_cap = run_experiment_d(
        &wolfram_2to4_rule(),
        &make_seed("out-fork", None, vec![[0, 1], [0, 2]]),
        TrackKind::BoundedExpanding,
        SafetyLimits {
            e_hard: 40,
            hub_min_edges: 1_000,
            ..SafetyLimits::default()
        },
        RetentionMode::MetricsOnly,
        32,
        &ExperimentDConfig {
            expanding_max_batches: 50,
            ..d_cfg
        },
    )
    .unwrap();
    assert_eq!(d_exp_cap.termination, TerminationClass::EdgeLimitReached);
    assert!(d_exp_cap.passed_hard_gate);

    // HubBlowup detection.
    let mut star: Vec<[u64; 2]> = (1..=30).map(|i| [0, i]).collect();
    for i in 100..170 {
        star.push([i * 2, i * 2 + 1]);
    }
    let d_hub = run_experiment_d(
        &passive_rule(),
        &make_seed("hub", None, star),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        32,
        &ExperimentDConfig {
            conservative_batches: 10,
            ..ExperimentDConfig::default()
        },
    )
    .unwrap();
    assert_eq!(d_hub.termination, TerminationClass::HubBlowup);
    assert!(!d_hub.passed_hard_gate);

    // causal_drift_test: confluent rule -> TVD == 0.0, early termination disclosed.
    let drift_conf = run_causal_drift_test(
        &flip_rule,
        &make_seed("disjoint-edges", None, vec![[0, 1], [2, 3], [4, 5]]),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        2_000,
        &CausalDriftConfig {
            conservative_target_batch: 6,
            ..CausalDriftConfig::default()
        },
    )
    .unwrap();
    assert_eq!(drift_conf.tvd_mean, 0.0);
    assert_eq!(drift_conf.seed_results.len(), 3);
    assert!(!drift_conf.early_terminated);

    let drift_early = run_causal_drift_test(
        &shrink_rule,
        &make_seed("path2", None, vec![[0, 1], [1, 2]]),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        2_000,
        &CausalDriftConfig {
            conservative_target_batch: 20,
            ..CausalDriftConfig::default()
        },
    )
    .unwrap();
    assert!(drift_early.early_terminated);
    assert_eq!(drift_early.requested_batch, 20);
    assert!(drift_early.actual_batch < 20);

    // Degree-changing order-sensitive rule on overlapping ring produces TVD > 0.0.
    let order_sensitive_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("order-sensitive-2to2".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
    }
    .validate()
    .unwrap();
    let drift_sens = run_causal_drift_test(
        &order_sensitive_rule,
        &make_seed("ring-24", None, ring_edges(24)),
        TrackKind::Conservative,
        SafetyLimits::default(),
        RetentionMode::MetricsOnly,
        2_000,
        &CausalDriftConfig {
            conservative_target_batch: 15,
            ..CausalDriftConfig::default()
        },
    )
    .unwrap();
    assert!(drift_sens.tvd_mean.is_finite());
    assert!(
        drift_sens.tvd_mean > 0.0,
        "expected TVD > 0.0, got {} (results={:?})",
        drift_sens.tvd_mean,
        drift_sens.seed_results
    );
}

#[test]
fn experiment_suite_is_deterministic_finite_lf_json_and_soft_metrics_do_not_gate() {
    let mut cfg = MetricsConfig::default();
    cfg.experiment_b.conservative_warmup_batches = 5;
    cfg.experiment_a.conservative_eval_batch = 10;
    cfg.causal_drift.conservative_target_batch = 10;
    cfg.experiment_d.conservative_batches = 25;
    // Set impossibly strict soft thresholds? Even if d_eff is null and TVD is high,
    // hard gates must depend ONLY on B and D.
    cfg.scoring.causal_logic_max_tvd = 0.0;

    let rule = conservative_3to3_rule();
    let seed = make_seed("ring-24", None, ring_edges(24));
    let limits = SafetyLimits::default();

    let r1 = run_experiment_suite(
        &rule,
        &seed,
        TrackKind::Conservative,
        limits,
        RetentionMode::MetricsOnly,
        &cfg,
    )
    .expect("suite 1");
    let r2 = run_experiment_suite(
        &rule,
        &seed,
        TrackKind::Conservative,
        limits,
        RetentionMode::MetricsOnly,
        &cfg,
    )
    .expect("suite 2");

    let j1 = r1.to_pretty_json_lf().unwrap();
    let j2 = r2.to_pretty_json_lf().unwrap();
    assert_eq!(j1, j2);
    assert!(j1.ends_with('\n') && !j1.contains('\r'));

    let val: serde_json::Value = serde_json::from_str(&j1).unwrap();
    assert_all_numbers_finite(&val);
    assert_eq!(val["schema_version"].as_str(), Some(SCHEMA_VERSION));
    assert_eq!(val["config"]["short_cycle_window"].as_u64(), Some(32));
    assert_eq!(
        val["causal_drift"]["seed_results"][0]["seed"].as_str(),
        Some("0x0000000000000001")
    );
    assert_eq!(
        val["experiment_b"]["distance_basis"].as_str(),
        Some("pre_fork_baseline_b0_shared")
    );
    assert_eq!(
        r1.hard_gates.passed_all,
        r1.experiment_b.executed
            && r1.experiment_b.passed_hard_gate
            && r1.experiment_d.passed_hard_gate
    );

    // Ensure caller invariants: MetricsConfig rejects unknown fields and bad major version.
    assert!(MetricsConfig::from_json_str(r#"{"schema_version":"2.0.0"}"#).is_err());
    assert!(
        MetricsConfig::from_json_str(&j1.replace(
            "\"short_cycle_window\": 32,",
            "\"unknown\": 1, \"short_cycle_window\": 32,"
        ))
        .is_err()
    );
}
