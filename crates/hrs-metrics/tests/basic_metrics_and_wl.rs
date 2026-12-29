use hrs_core::{EngineConfig, RetentionMode, SafetyLimits, Universe, UniverseSnapshot};
use hrs_metrics::{
    ShortCycleDetector, basic_graph_metrics, compute_degree_tvd, compute_wl_hash, diff_snapshots,
    diff_views,
};
use hrs_rules::{NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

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
    .expect("valid passive rule")
}

fn make_universe(nodes: Option<Vec<u64>>, edges: Vec<[u64; 2]>) -> Universe {
    let seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("test-seed".to_owned()),
        arity: 2,
        nodes: nodes.map(|ns| ns.into_iter().map(NodeId).collect()),
        edges: edges
            .into_iter()
            .map(|[u, v]| vec![NodeId(u), NodeId(v)])
            .collect(),
    }
    .validate()
    .expect("valid seed");
    Universe::new(
        passive_rule(),
        &seed,
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits::default(),
            ..EngineConfig::default()
        },
    )
    .expect("valid universe")
}

#[test]
fn basic_metrics_handle_empty_isolated_multiedges_self_loops_and_components() {
    // Empty universe
    let u_empty = make_universe(Some(vec![]), vec![]);
    let m_empty = basic_graph_metrics(u_empty.view());
    assert_eq!(m_empty.total_nodes, 0);
    assert_eq!(m_empty.active_nodes, 0);
    assert_eq!(m_empty.alive_edges, 0);
    assert_eq!(m_empty.active_node_ratio, 0.0);
    assert_eq!(m_empty.lcc_ratio, 0.0);
    assert_eq!(m_empty.active_component_count, 0);
    assert_eq!(m_empty.total_component_count, 0);

    // Two isolated nodes (2, 9), component A {0, 1} with parallel edge + self-loop, component B {3, 4}
    let u = make_universe(
        Some(vec![0, 1, 2, 3, 4, 9]),
        vec![[0, 1], [0, 1], [0, 0], [3, 4]],
    );
    let m = basic_graph_metrics(u.view());
    assert_eq!(m.total_nodes, 6);
    assert_eq!(m.active_nodes, 4);
    assert_eq!(m.isolated_nodes, 2);
    assert_eq!(m.alive_edges, 4);
    assert!((m.active_node_ratio - (4.0 / 6.0)).abs() < 1e-12);
    assert_eq!(m.active_component_count, 2);
    assert_eq!(m.total_component_count, 4);
    // Tie between {0, 1} and {3, 4}: smallest min NodeId wins -> {0, 1} (3 alive edges).
    assert_eq!(m.lcc_node_count, 2);
    assert_eq!(m.lcc_edge_count, 3);
    assert!((m.lcc_ratio - 0.5).abs() < 1e-12);
    // Node 0: 2 out to 1 + self-loop (+2) = total degree 4.
    assert_eq!(m.max_total_degree, 4);
    assert!((m.max_hub_ratio - 1.0).abs() < 1e-12);
    assert_eq!(m.degree_distribution.histogram.get(&0), Some(&2));
    assert_eq!(m.degree_distribution.histogram.get(&4), Some(&1));

    let json = serde_json::to_string(&m).expect("serialize");
    let v: serde_json::Value = serde_json::from_str(&json).expect("parse");
    let wl = v["wl_hash"].as_str().expect("wl_hash string");
    assert!(wl.starts_with("0x") && wl.len() == 18);
}

#[test]
fn degree_tvd_exact_bounds_and_value() {
    let empty_a = basic_graph_metrics(make_universe(Some(vec![]), vec![]).view());
    let empty_b = basic_graph_metrics(make_universe(Some(vec![]), vec![]).view());
    assert_eq!(
        compute_degree_tvd(&empty_a.degree_distribution, &empty_b.degree_distribution),
        0.0
    );

    let g1 = basic_graph_metrics(make_universe(None, vec![[0, 1], [1, 0]]).view());
    assert_eq!(
        compute_degree_tvd(&empty_a.degree_distribution, &g1.degree_distribution),
        1.0
    );
    assert_eq!(
        compute_degree_tvd(&g1.degree_distribution, &g1.degree_distribution),
        0.0
    );

    // g1: 2 nodes of deg 2 -> {2: 1.0}
    // g2: path 0->1->2 -> deg {1: 2/3, 2: 1/3}
    // TVD = 0.5 * (|0 - 2/3| + |1 - 1/3|) = 2/3
    let g2 = basic_graph_metrics(make_universe(None, vec![[0, 1], [1, 2]]).view());
    let tvd = compute_degree_tvd(&g1.degree_distribution, &g2.degree_distribution);
    assert!((tvd - (2.0 / 3.0)).abs() < 1e-12);
}

#[test]
fn wl_hash_is_relabel_invariant_and_multiedge_direction_self_loop_sensitive() {
    // Relabeling and edge permutation invariance.
    let u_a = make_universe(Some(vec![0, 1, 2, 9]), vec![[0, 1], [0, 1], [1, 2], [2, 2]]);
    let u_b = make_universe(
        Some(vec![10, 20, 30, 99]),
        vec![[30, 30], [20, 30], [10, 20], [10, 20]],
    );
    assert_eq!(compute_wl_hash(u_a.view()), compute_wl_hash(u_b.view()));

    // Direction sensitivity.
    let u_dir1 = make_universe(None, vec![[0, 1], [1, 2]]);
    let u_dir2 = make_universe(None, vec![[1, 0], [2, 1]]);
    // Reversing a path yields an isomorphic directed graph (0<-1<-2 is 2->1->0).
    assert_eq!(
        compute_wl_hash(u_dir1.view()),
        compute_wl_hash(u_dir2.view())
    );
    let u_fork_out = make_universe(None, vec![[0, 1], [0, 2]]);
    let u_fork_in = make_universe(None, vec![[1, 0], [2, 0]]);
    assert_ne!(
        compute_wl_hash(u_fork_out.view()),
        compute_wl_hash(u_fork_in.view())
    );

    // Parallel multiedge multiplicity distinguishes (C, 2) vs two distinct neighbors (C, 1), (C, 1)!
    // Graph 1: two disjoint double-edge pairs 0=>1 and 2=>3 (every node has 1 neighbor with mult 2).
    let u_double = make_universe(None, vec![[0, 1], [0, 1], [2, 3], [2, 3]]);
    // Graph 2: directed 4-cycle? No, bipartite K_{2,2} directed from {0,2} to {1,3}:
    // Every source has out_deg=2 to two distinct targets of mult 1; every target has in_deg=2 from two distinct sources of mult 1.
    let u_simple_bipartite = make_universe(None, vec![[0, 1], [0, 3], [2, 1], [2, 3]]);
    assert_ne!(
        compute_wl_hash(u_double.view()),
        compute_wl_hash(u_simple_bipartite.view())
    );

    // Self-loop and isolated node sensitivity.
    let u_no_iso = make_universe(None, vec![[0, 1]]);
    let u_with_iso = make_universe(Some(vec![0, 1, 2]), vec![[0, 1]]);
    assert_ne!(
        compute_wl_hash(u_no_iso.view()),
        compute_wl_hash(u_with_iso.view())
    );
    let u_loop = make_universe(None, vec![[0, 0], [0, 1]]);
    let u_no_loop = make_universe(None, vec![[0, 1], [0, 1]]);
    assert_ne!(
        compute_wl_hash(u_loop.view()),
        compute_wl_hash(u_no_loop.view())
    );
}

#[test]
fn short_cycle_detector_enforces_exact_window_boundary() {
    for period in [1_u64, 2, 32] {
        let mut det = ShortCycleDetector::new(32);
        assert!(det.observe(0, 0xAAAA).is_none());
        for b in 1..period {
            assert!(det.observe(b, 0x1000 + b).is_none());
        }
        let hit = det.observe(period, 0xAAAA).expect("must detect cycle");
        assert_eq!(hit.period, period);
        assert_eq!(hit.first_seen_batch, 0);
        assert_eq!(hit.repeated_at_batch, period);
    }

    // Period 33 exceeds window W = 32 -> miss!
    let mut det = ShortCycleDetector::new(32);
    assert!(det.observe(0, 0xBBBB).is_none());
    for b in 1..33 {
        assert!(det.observe(b, 0x2000 + b).is_none());
    }
    assert!(det.observe(33, 0xBBBB).is_none());
}

#[test]
fn snapshot_diff_computes_multiset_symmetric_diff_and_rejects_bad_schema_major() {
    // Same endpoint multiset, different EdgeId allocation order (via rewrite / order).
    let u1 = make_universe(None, vec![[0, 1], [0, 1], [1, 2]]);
    let u2_same_ms = make_universe(None, vec![[1, 2], [0, 1], [0, 1]]);
    let d_same = diff_views(u1.view(), u2_same_ms.view());
    assert_eq!(d_same.edge_multiset_diff.symmetric_diff_count, 0);
    assert_eq!(d_same.edge_multiset_diff.common_count, 3);
    assert_eq!(d_same.degree_distribution_diff.tvd, 0.0);

    // Different EdgeIds after flipping one edge via fork_with_edge_flip.
    let flipped = u1.fork_with_edge_flip(hrs_rules::EdgeId(0)).unwrap();
    let d_flip = diff_views(u1.view(), flipped.view());
    assert_eq!(d_flip.edge_multiset_diff.symmetric_diff_count, 2);
    assert_eq!(d_flip.edge_multiset_diff.removed_count, 1);
    assert_eq!(d_flip.edge_multiset_diff.added_count, 1);
    assert_eq!(d_flip.edge_id_diff.common_edge_ids, 2);
    assert_eq!(d_flip.edge_id_diff.only_in_a_edge_ids, 1);
    assert_eq!(d_flip.edge_id_diff.only_in_b_edge_ids, 1);

    let snap_a = u1.view().snapshot(false);
    let snap_b = flipped.view().snapshot(false);
    let report = diff_snapshots(&snap_a, &snap_b).expect("valid diff");
    let json = report.to_pretty_json_lf().expect("json");
    assert!(json.ends_with('\n') && !json.contains('\r'));
    assert_eq!(report.schema_version, SCHEMA_VERSION);

    // Incompatible SemVer major version must be rejected outright (INV-06).
    let mut bad: UniverseSnapshot = snap_b;
    bad.schema_version = "2.0.0".to_owned();
    assert!(diff_snapshots(&snap_a, &bad).is_err());
}
