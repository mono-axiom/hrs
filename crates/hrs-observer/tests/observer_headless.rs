use std::collections::BTreeSet;

use hrs_core::{
    DEFAULT_SLIDING_WINDOW_CAPACITY, EngineConfig, ExecutionMode, RetentionMode, SafetyLimits,
    StepStatus, Universe, UniverseSnapshot, UpdatePolicy,
};
use hrs_metrics::{
    ExperimentAConfig, ExperimentCConfig, TrackKind, basic_graph_metrics, detect_defect_clusters,
    diff_snapshots, run_experiment_a,
};
use hrs_observer::{
    DagFocusConfig, DagFocusModel, DagNodeKind, ForkDiffExport, ForkEntryError, ForkSandbox,
    ForkViewMode, JsonImportKind, LayoutEngine2D, ObserverSession, PlacementSource, ReplicaNodeRef,
    RuleAtlasDocument, ThrottleMode, UniverseSource, VISUAL_THROTTLE_EDGE_THRESHOLD,
    builtin_presets, observer_node_hash, private_node_jitter, reverse_dual_rule, reverse_dual_seed,
};
use hrs_rules::{EdgeId, NodeId, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId};

fn expanding_2to4_rule() -> RuleSpec {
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
}

fn out_fork_seed() -> SeedGraphSpec {
    SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("out-fork-2".to_owned()),
        arity: 2,
        nodes: None,
        edges: vec![vec![NodeId(0), NodeId(1)], vec![NodeId(0), NodeId(2)]],
    }
}

#[test]
fn layout_three_tier_placement_isolated_docking_self_loops_and_throttling() {
    let rule = expanding_2to4_rule().validate().unwrap();
    let seed = out_fork_seed().validate().unwrap();

    // Tier 1: ConsumedEdgeCentroid under SlidingWindow(10_000).
    let mut u_win = Universe::new(
        rule.clone(),
        &seed,
        EngineConfig {
            retention_mode: RetentionMode::SlidingWindow {
                capacity: DEFAULT_SLIDING_WINDOW_CAPACITY,
            },
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let mut layout_win = LayoutEngine2D::new();
    layout_win.sync_from_view(u_win.view());
    assert_eq!(u_win.step_batch().status, StepStatus::Active);
    layout_win.sync_from_view(u_win.view());
    assert_eq!(
        layout_win.placement_source(NodeId(3)),
        Some(PlacementSource::ConsumedEdgeCentroid)
    );
    let p3 = layout_win.position(NodeId(3)).unwrap();
    assert!(p3[0].is_finite() && p3[1].is_finite());

    // Tier 2: AliveNeighborCentroid under MetricsOnly (no event log).
    let mut u_metrics = Universe::new(
        rule.clone(),
        &seed,
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let mut layout_metrics = LayoutEngine2D::new();
    layout_metrics.sync_from_view(u_metrics.view());
    assert_eq!(u_metrics.step_batch().status, StepStatus::Active);
    layout_metrics.sync_from_view(u_metrics.view());
    assert_eq!(
        layout_metrics.placement_source(NodeId(3)),
        Some(PlacementSource::AliveNeighborCentroid)
    );

    // Tier 2 (cold history-less snapshot jump): multi-batch skip falls back safely.
    let mut u_jump = Universe::new(rule, &seed, EngineConfig::default()).unwrap();
    let mut layout_jump = LayoutEngine2D::new();
    layout_jump.sync_from_view(u_jump.view());
    u_jump.run_steps(3);
    let no_hist = u_jump.view().snapshot(false);
    let u_reloaded = Universe::from_snapshot(no_hist).unwrap();
    layout_jump.sync_from_view(u_reloaded.view());
    for nid in [NodeId(3), NodeId(4)] {
        assert_eq!(
            layout_jump.placement_source(nid),
            Some(PlacementSource::AliveNeighborCentroid)
        );
    }

    // Tier 3: OuterDockingZone for brand-new isolated node (INV-06: never hidden).
    let iso_rule = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("spawn-isolated".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 2,
        new_vars: vec![VarId(2)],
        lhs: vec![vec![VarId(0), VarId(1)]],
        rhs: vec![vec![VarId(0), VarId(1)]],
    }
    .validate()
    .unwrap();
    let iso_seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("single-edge".to_owned()),
        arity: 2,
        nodes: Some(vec![NodeId(0), NodeId(1), NodeId(99)]),
        edges: vec![vec![NodeId(0), NodeId(1)]],
    }
    .validate()
    .unwrap();
    let mut u_iso = Universe::new(
        iso_rule,
        &iso_seed,
        EngineConfig {
            retention_mode: RetentionMode::MetricsOnly,
            ..EngineConfig::default()
        },
    )
    .unwrap();
    let mut layout_iso = LayoutEngine2D::new();
    layout_iso.sync_from_view(u_iso.view());
    assert_eq!(
        layout_iso.placement_source(NodeId(99)),
        Some(PlacementSource::OuterDockingZone)
    );
    assert!(layout_iso.position(NodeId(99)).is_some());
    assert_eq!(u_iso.step_batch().status, StepStatus::Active);
    layout_iso.sync_from_view(u_iso.view());
    assert_eq!(
        layout_iso.placement_source(NodeId(100)),
        Some(PlacementSource::OuterDockingZone)
    );
    let p100 = layout_iso.position(NodeId(100)).unwrap();
    let r100 = (p100[0] * p100[0] + p100[1] * p100[1]).sqrt();
    assert!(r100 >= layout_iso.dock_radius() - 1.0);

    // Self-loops, parallel multiedges, and multiple components relax without NaN/panic and stay bounded.
    let mut session = ObserverSession::new();
    session
        .load_preset("non-injective-loops-multiedges")
        .unwrap();
    for _ in 0..16 {
        session.tick_visuals();
    }
    session.step_n(2);
    for _ in 0..16 {
        session.tick_visuals();
    }
    for (&_nid, &pos) in session.layout.positions() {
        assert!(pos[0].is_finite() && pos[1].is_finite());
        assert!(pos[0].hypot(pos[1]) < 2_000.0);
    }

    // Visual throttle activates strictly above 5_000 edges without altering core state.
    assert!(!ThrottleMode::for_edge_count(VISUAL_THROTTLE_EDGE_THRESHOLD).is_throttled());
    assert!(ThrottleMode::for_edge_count(VISUAL_THROTTLE_EDGE_THRESHOLD + 1).is_throttled());
}

#[test]
fn private_node_hash_is_deterministic_and_never_touches_core_prng() {
    let h1 = observer_node_hash(NodeId(42), 1);
    let h2 = observer_node_hash(NodeId(42), 1);
    let h3 = observer_node_hash(NodeId(43), 1);
    assert_eq!(h1, h2);
    assert_ne!(h1, h3);
    assert_eq!(
        private_node_jitter(NodeId(7), 5.0),
        private_node_jitter(NodeId(7), 5.0)
    );

    let rule = expanding_2to4_rule().validate().unwrap();
    let seed = out_fork_seed().validate().unwrap();
    let cfg = EngineConfig {
        execution_mode: ExecutionMode::MaximalDisjointBatch,
        update_policy: UpdatePolicy::SeededRandom {
            seed: 0x0000_0000_0000_CAFE,
        },
        retention_mode: RetentionMode::SlidingWindow {
            capacity: DEFAULT_SLIDING_WINDOW_CAPACITY,
        },
        limits: SafetyLimits {
            e_hard: 5_000,
            hub_min_edges: 5_000,
            ..SafetyLimits::default()
        },
    };

    let mut observed = Universe::new(rule.clone(), &seed, cfg).unwrap();
    let mut control = Universe::new(rule, &seed, cfg).unwrap();
    let mut layout = LayoutEngine2D::new();

    for _ in 0..4 {
        observed.step_batch();
        control.step_batch();
        for _ in 0..5 {
            layout.relax_step(observed.view());
            let _dag = DagFocusModel::build(observed.view(), &DagFocusConfig::default());
            let _metrics = basic_graph_metrics(observed.view());
        }
        assert_eq!(observed.view().prng_state(), control.view().prng_state());
        assert_eq!(observed.view().state_hash(), control.view().state_hash());
    }
}

#[test]
fn dag_focus_window_and_four_provenance_classes() {
    let mut session = ObserverSession::new();
    assert_eq!(
        session.universe.view().history().retention_mode(),
        RetentionMode::SlidingWindow {
            capacity: DEFAULT_SLIDING_WINDOW_CAPACITY
        }
    );
    session.step_n(5);
    let dag = session.build_dag_model();
    assert!(dag.has_seed_node);
    assert!(dag.focused_events > 0);
    assert!(dag.focused_events <= 250);
    assert!(!dag.has_truncated_ancestor);

    // Small sliding window forces real eviction -> TruncatedAncestor must appear and never look like Seed.
    let rule = expanding_2to4_rule().validate().unwrap();
    let seed = out_fork_seed().validate().unwrap();
    let mut u_trunc = Universe::new(
        rule,
        &seed,
        EngineConfig {
            retention_mode: RetentionMode::SlidingWindow { capacity: 3 },
            limits: SafetyLimits {
                e_hard: 5_000,
                hub_min_edges: 5_000,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .unwrap();
    u_trunc.run_steps(4);
    let dag_trunc = DagFocusModel::build(u_trunc.view(), &DagFocusConfig::default());
    assert!(dag_trunc.focused_events <= 3);
    assert!(dag_trunc.has_truncated_ancestor);
    assert!(dag_trunc.live_provenance.truncated_ancestor > 0);
    assert!(!dag_trunc.has_seed_node);

    // ExternalPerturbation node is surfaced explicitly when entering Fork & Flip.
    session.step_n(0);
    let first_edge = session.universe.view().alive_edges().next().unwrap().id;
    session.handle_edge_click(first_edge).unwrap();
    let fork_dag = session.build_dag_model();
    assert!(fork_dag.has_perturbation_node);
    assert!(
        fork_dag
            .nodes
            .iter()
            .any(|n| matches!(n.kind, DagNodeKind::ExternalPerturbation { .. }))
    );

    // Focus window cap clamps to 50..=500.
    let capped = DagFocusModel::build(
        session.universe.view(),
        &DagFocusConfig {
            max_events: 5_000,
            ..DagFocusConfig::default()
        },
    );
    assert!(capped.focused_events <= 500);
}

#[test]
fn expanding_track_fork_isolation_self_loop_guard_and_halt_handling() {
    // 1. Expanding track forbids blind raw-NodeId overlay and separates new nodes by replica.
    let mut session = ObserverSession::new();
    assert_eq!(session.track, TrackKind::BoundedExpanding);
    session.step_n(2);
    let target_edge = session.universe.view().alive_edges().next().unwrap().id;
    session.handle_edge_click(target_edge).unwrap();

    assert_eq!(
        session.set_fork_view_mode(ForkViewMode::ConservativeOverlay),
        Some(ForkViewMode::ExpandingSharedHighlight)
    );
    session.step_n(2);
    let fork = session.fork.as_ref().unwrap();
    let model = fork.visual_model();
    assert!(!model.allows_raw_node_id_overlay);
    assert_eq!(
        model.effective_view_mode,
        ForkViewMode::ExpandingSharedHighlight
    );
    assert!(model.warning_banner.is_some());
    assert!(!model.baseline_new_nodes.is_empty());
    assert!(!model.perturbed_new_nodes.is_empty());

    // Disjoint ReplicaNodeRef namespaces prevent raw NodeId collisions.
    let refs: BTreeSet<ReplicaNodeRef> = model.isolated_nodes.iter().copied().collect();
    assert_eq!(refs.len(), model.isolated_nodes.len());
    for &nid in &model.baseline_new_nodes {
        assert!(refs.contains(&ReplicaNodeRef::BaselineNew(nid)));
    }
    for &nid in &model.perturbed_new_nodes {
        assert!(refs.contains(&ReplicaNodeRef::PerturbedNew(nid)));
    }

    // Switching to SideBySide is explicitly allowed.
    assert_eq!(
        session.set_fork_view_mode(ForkViewMode::SideBySide),
        Some(ForkViewMode::SideBySide)
    );

    // 2. Conservative 3->3 preset stays active and permits ConservativeOverlay.
    session.load_preset("conservative-3to3").unwrap();
    let cons_edge = session.universe.view().alive_edges().next().unwrap().id;
    session.handle_edge_click(cons_edge).unwrap();
    {
        let c_fork = session.fork.as_ref().unwrap();
        let c_model = c_fork.visual_model();
        assert!(c_model.allows_raw_node_id_overlay);
        assert_eq!(
            c_model.effective_view_mode,
            ForkViewMode::ConservativeOverlay
        );
    }
    session.step_n(15);
    assert!(!session.fork.as_ref().unwrap().halted);

    // 3. Self-loop click returns explicit SelfLoopNoOp without entering fork.
    session
        .load_preset("non-injective-loops-multiedges")
        .unwrap();
    let self_loop_id = session
        .universe
        .view()
        .alive_edges()
        .find(|e| e.endpoints[0] == e.endpoints[1])
        .unwrap()
        .id;
    let err = session.handle_edge_click(self_loop_id).unwrap_err();
    assert!(matches!(err, ForkEntryError::SelfLoopNoOp { edge_id, .. } if edge_id == self_loop_id));
    assert!(session.fork.is_none());
    assert!(
        session
            .status_banner
            .as_ref()
            .unwrap()
            .message
            .contains("Self-loop")
    );

    // 4. Halt handling: EdgeLimitReached halts fork and blocks further stepping.
    let rule = expanding_2to4_rule().validate().unwrap();
    let seed = out_fork_seed().validate().unwrap();
    let mut u_limited = Universe::new(
        rule,
        &seed,
        EngineConfig {
            limits: SafetyLimits {
                e_hard: 6,
                hub_min_edges: 1_000,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        },
    )
    .unwrap();
    u_limited.step_batch();
    let mut layout = LayoutEngine2D::new();
    layout.sync_from_view(u_limited.view());
    let eid = u_limited.view().alive_edges().next().unwrap().id;
    let mut limited_fork = ForkSandbox::enter(
        &u_limited,
        &layout,
        eid,
        ExecutionMode::MaximalDisjointBatch,
        TrackKind::BoundedExpanding,
    )
    .unwrap();
    limited_fork.step_both();
    limited_fork.step_both();
    assert!(limited_fork.halted);
    let frozen_step = limited_fork.fork_step();
    assert!(limited_fork.step_both().is_none());
    assert_eq!(limited_fork.fork_step(), frozen_step);
    let summary = limited_fork.halt_summary.as_deref().unwrap_or("");
    assert!(
        summary.contains("EdgeLimitReached") || summary.contains("Frozen"),
        "unexpected halt summary: {summary}"
    );
}

#[test]
fn rule_atlas_loading_schema_guard_and_reverse_dual_reinit() {
    let presets = builtin_presets();
    assert_eq!(presets.len(), 4);

    // Forward-compatible outer fields are accepted while embedded RuleSpec stays strict.
    let atlas_json = r#"{
  "schema_version": "1.2.0",
  "generated_by": "future-hrs-search",
  "future_phase_1_3_field": { "note": "allowed on outer wrapper" },
  "entries": [
    {
      "id": "cand-0",
      "track": "bounded_expanding",
      "covers_reverse_dual": true,
      "causal_logic_candidate": true,
      "total_score": 82.5,
      "future_entry_meta": "allowed",
      "rule": {
        "schema_version": "1.0.0",
        "name": "wolfram-2to4-injective",
        "arity": 2,
        "injective": true,
        "lhs_var_count": 3,
        "new_vars": [3],
        "lhs": [[0, 1], [0, 2]],
        "rhs": [[0, 2], [0, 3], [1, 3], [2, 3]]
      },
      "recommended_seed": {
        "schema_version": "1.0.0",
        "name": "out-fork-2",
        "arity": 2,
        "edges": [[0, 1], [0, 2]]
      }
    }
  ]
}
"#;
    let doc = RuleAtlasDocument::from_json_str(atlas_json).unwrap();
    assert_eq!(doc.entries.len(), 1);
    assert!(doc.entries[0].covers_reverse_dual);
    assert!(doc.entries[0].causal_logic_candidate);

    // Incompatible SemVer major version MUST be rejected (INV-06).
    let bad_major = atlas_json.replace("\"1.2.0\"", "\"2.0.0\"");
    assert!(RuleAtlasDocument::from_json_str(&bad_major).is_err());

    // Unknown field inside embedded RuleSpec MUST still be rejected by hrs-rules.
    let bad_inner = atlas_json.replace(
        "\"injective\": true,",
        "\"injective\": true, \"surprise\": 1,",
    );
    assert!(RuleAtlasDocument::from_json_str(&bad_inner).is_err());

    // R^rev double reversal recovers original rule & seed exactly.
    let orig_rule = expanding_2to4_rule();
    let rev_rule = reverse_dual_rule(&orig_rule).unwrap();
    assert_eq!(
        rev_rule.lhs,
        vec![vec![VarId(1), VarId(0)], vec![VarId(2), VarId(0)]]
    );
    assert_eq!(reverse_dual_rule(&rev_rule).unwrap(), orig_rule);

    let orig_seed = out_fork_seed();
    let rev_seed = reverse_dual_seed(&orig_seed).unwrap();
    assert_eq!(
        rev_seed.edges,
        vec![vec![NodeId(1), NodeId(0)], vec![NodeId(2), NodeId(0)]]
    );
    assert_eq!(reverse_dual_seed(&rev_seed).unwrap(), orig_seed);

    // Re-init with R^rev + S^rev resets to step 0 (never hot-swaps mid-run) and matches counts.
    let mut session = ObserverSession::new();
    session
        .import_json(JsonImportKind::Atlas, "sample.json", atlas_json)
        .unwrap();
    session.step_n(3);
    assert_eq!(session.universe.view().step_count(), 3);
    let orig_edges = session.universe.view().alive_edge_count();
    let orig_nodes = session.universe.view().total_node_count();

    session.load_atlas_entry(0, true, true).unwrap();
    assert_eq!(session.universe.view().step_count(), 0);
    session.step_n(3);
    assert_eq!(session.universe.view().alive_edge_count(), orig_edges);
    assert_eq!(session.universe.view().total_node_count(), orig_nodes);

    // Session reinit_with_reverse_dual also resets to step 0 cleanly.
    session.reinit_with_reverse_dual(true).unwrap();
    assert_eq!(session.universe.view().step_count(), 0);
    assert_eq!(session.rule_spec, orig_rule);
}

#[test]
fn exit_fork_restores_bit_exact_state_for_oldest_first_and_seeded_random() {
    for policy in [
        UpdatePolicy::OldestFirst,
        UpdatePolicy::SeededRandom {
            seed: 0x0000_0000_0000_0042,
        },
    ] {
        let mut session = ObserverSession::new();
        session.update_policy = policy;
        session.limits = SafetyLimits {
            e_hard: 10_000,
            hub_min_edges: 10_000,
            ..SafetyLimits::default()
        };
        session.reset().unwrap();
        session.step_n(2);

        let pre_hash = session.universe.view().state_hash();
        let pre_prng = session.universe.view().prng_state();
        let pre_stats = *session.universe.view().causal_stats();
        let pre_events = session.universe.view().history().events();

        // Keep an unforked twin universe to confirm post-exit stepping matches bit-for-bit.
        let mut control = session.universe.clone();

        let edge_id: EdgeId = session.universe.view().alive_edges().next().unwrap().id;
        session.handle_edge_click(edge_id).unwrap();
        session.step_n(3);

        // Export ForkDiffExport JSON + baseline/perturbed snapshot JSONs compatible with hrs-cli diff.
        let diff_json = session.export_fork_diff_json().unwrap();
        let diff_doc: ForkDiffExport = serde_json::from_str(&diff_json).unwrap();
        assert_eq!(diff_doc.schema_version, SCHEMA_VERSION);
        assert!(diff_json.contains("\"locked_initial_prng_state\": \"0x"));

        let base_json = session.export_fork_baseline_snapshot_json(true).unwrap();
        let pert_json = session.export_fork_perturbed_snapshot_json(true).unwrap();
        let base_snap = UniverseSnapshot::from_json_str(&base_json).unwrap();
        let pert_snap = UniverseSnapshot::from_json_str(&pert_json).unwrap();
        let recomputed_diff = diff_snapshots(&base_snap, &pert_snap).unwrap();
        assert_eq!(
            recomputed_diff.edge_multiset_diff,
            diff_doc.snapshot_diff.edge_multiset_diff
        );
        assert_eq!(
            recomputed_diff.snapshot_a.state_hash,
            diff_doc.snapshot_diff.snapshot_a.state_hash
        );
        assert_eq!(
            recomputed_diff.snapshot_b.state_hash,
            diff_doc.snapshot_diff.snapshot_b.state_hash
        );

        // Exit fork -> exact bit-for-bit restoration.
        session.exit_fork().unwrap();
        assert!(session.fork.is_none());
        assert_eq!(session.universe.view().state_hash(), pre_hash);
        assert_eq!(session.universe.view().prng_state(), pre_prng);
        assert_eq!(*session.universe.view().causal_stats(), pre_stats);
        assert_eq!(session.universe.view().history().events(), pre_events);

        // Continue stepping BOTH restored universe and unforked control universe.
        session.step_n(4);
        control.run_steps(4);
        assert_eq!(
            session.universe.view().state_hash(),
            control.view().state_hash()
        );
        assert_eq!(
            session.universe.view().prng_state(),
            control.view().prng_state()
        );
        assert_eq!(
            session.universe.view().causal_stats(),
            control.view().causal_stats()
        );
    }
}

#[test]
fn fork_telemetry_stays_consistent_across_enter_step_and_exit() {
    let atlas_json = include_str!("../../../examples/v0.1-curated-atlas.json");
    let mut session = ObserverSession::new();
    session
        .import_json(JsonImportKind::Atlas, "v0.1-curated-atlas.json", atlas_json)
        .unwrap();
    let entry_idx = session
        .atlas
        .entries
        .iter()
        .position(|e| e.id == "cons-068-primary")
        .expect("cons-068-primary entry must exist");
    session.load_atlas_entry(entry_idx, false, false).unwrap();

    // Pre-fork step 20.
    session.step_n(20);
    assert_eq!(session.telemetry_view().step_count(), 20);
    assert_eq!(session.telemetry_view().state_hash(), 0x1aba_3c4b_ae3c_af21);
    assert_eq!(session.metrics_cache.wl_hash, 0xa5ee_9ee8_efae_59ee);
    assert_eq!(
        session.metrics_cache,
        basic_graph_metrics(session.telemetry_view())
    );

    // Pause, enter fork on the first non-self-loop edge, and advance 5 fork steps.
    session.playing = false;
    let target_edge = session
        .telemetry_view()
        .alive_edges()
        .find(|e| e.endpoints[0] != e.endpoints[1])
        .expect("non-self-loop edge")
        .id;
    session.handle_edge_click(target_edge).unwrap();
    session.step_n(5);

    let (expected_baseline_hash, fork_step) = {
        let fork = session.fork.as_ref().expect("fork must be active");
        (fork.baseline.view().state_hash(), fork.fork_step())
    };
    assert_eq!(fork_step, 5);
    assert_ne!(expected_baseline_hash, 0x1aba_3c4b_ae3c_af21);

    assert_eq!(session.telemetry_view().step_count(), 25);
    assert_eq!(
        session.telemetry_view().state_hash(),
        expected_baseline_hash
    );
    assert_ne!(session.telemetry_view().state_hash(), 0x1aba_3c4b_ae3c_af21);
    assert_eq!(session.metrics_cache.wl_hash, 0xcbb5_737e_19d9_c63e);
    assert_eq!(
        session.metrics_cache,
        basic_graph_metrics(session.telemetry_view())
    );

    // Frozen pre-fork main universe stays untouched (INV-05).
    assert_eq!(session.universe.view().step_count(), 20);
    assert_eq!(session.universe.view().state_hash(), 0x1aba_3c4b_ae3c_af21);

    // Exiting fork restores exact pre-fork step 20 telemetry.
    session.exit_fork().unwrap();
    assert!(session.fork.is_none());
    assert_eq!(session.telemetry_view().step_count(), 20);
    assert_eq!(session.telemetry_view().state_hash(), 0x1aba_3c4b_ae3c_af21);
    assert_eq!(session.metrics_cache.wl_hash, 0xa5ee_9ee8_efae_59ee);
    assert_eq!(
        session.metrics_cache,
        basic_graph_metrics(session.telemetry_view())
    );
}

#[test]
fn fork_panel_sources_step_once_and_pause_sync() {
    let atlas_json = include_str!("../../../examples/v0.1-curated-atlas.json");
    let mut session = ObserverSession::new();
    session
        .import_json(JsonImportKind::Atlas, "v0.1-curated-atlas.json", atlas_json)
        .unwrap();
    let entry_idx = session
        .atlas
        .entries
        .iter()
        .position(|e| e.id == "cons-068-primary")
        .expect("cons-068-primary entry must exist");
    session.load_atlas_entry(entry_idx, false, false).unwrap();

    // Outside fork: titles, sources, and synchronous step_once refresh.
    assert_eq!(session.telemetry_source(), UniverseSource::Main);
    assert_eq!(session.dag_source(), UniverseSource::Main);
    assert_eq!(
        session.telemetry_panel_title(),
        "Universe Telemetry (Read-Only)"
    );
    session.step_once();
    assert_eq!(session.telemetry_view().step_count(), 1);
    assert!(!session.metrics_is_stale());
    assert_eq!(session.metrics_cache_step(), 1);
    assert_eq!(
        session.metrics_cache,
        basic_graph_metrics(session.telemetry_view())
    );

    // Pause flush after tick_playback (without calling tick_visuals).
    session.steps_per_sec = 4.0;
    session.set_playing(true);
    session.tick_playback(0.25);
    assert_eq!(session.telemetry_view().step_count(), 2);
    assert!(session.metrics_is_stale());
    assert_eq!(session.metrics_cache_step(), 1);
    session.set_playing(false);
    assert!(!session.metrics_is_stale());
    assert_eq!(session.metrics_cache_step(), 2);
    assert_eq!(
        session.metrics_cache,
        basic_graph_metrics(session.telemetry_view())
    );

    // Advance to step 20 and enter fork.
    session.step_n(18);
    let main_prng_pre_fork = session.universe.view().prng_state();
    let target_edge = session
        .telemetry_view()
        .alive_edges()
        .find(|e| e.endpoints[0] != e.endpoints[1])
        .expect("non-self-loop edge")
        .id;
    session.handle_edge_click(target_edge).unwrap();

    assert_eq!(session.telemetry_source(), UniverseSource::ForkBaseline);
    assert_eq!(session.dag_source(), UniverseSource::ForkPerturbed);
    assert_eq!(
        session.telemetry_panel_title(),
        "Universe Telemetry — Fork Baseline (fork step 0)"
    );
    assert!(!session.metrics_is_stale());
    assert_eq!(session.metrics_cache_step(), 20);

    // Step inside fork via step_once: synchronous refresh and updated title.
    session.step_once();
    assert_eq!(session.telemetry_view().step_count(), 21);
    assert_eq!(
        session.telemetry_panel_title(),
        "Universe Telemetry — Fork Baseline (fork step 1)"
    );
    assert!(!session.metrics_is_stale());
    assert_eq!(session.metrics_cache_step(), 21);
    assert_eq!(
        session.metrics_cache,
        basic_graph_metrics(session.telemetry_view())
    );

    // Advance to fork step 5 (step 25) via tick_playback + pause flush.
    session.set_playing(true);
    session.tick_playback(0.25);
    assert!(session.metrics_is_stale());
    session.set_playing(false);
    assert!(!session.metrics_is_stale());
    assert_eq!(session.metrics_cache_step(), 22);
    session.step_n(3);
    assert_eq!(
        session.telemetry_panel_title(),
        "Universe Telemetry — Fork Baseline (fork step 5)"
    );

    // Both Exp A and Exp C unify on Fork Baseline (telemetry_view) without touching PRNGs.
    let baseline_prng_before = session.fork.as_ref().unwrap().baseline.view().prng_state();
    let perturbed_prng_before = session.fork.as_ref().unwrap().perturbed.view().prng_state();

    session.run_experiment_a_now();
    let exp_a_origin = session.last_exp_a_origin.expect("Exp A origin recorded");
    assert_eq!(exp_a_origin.source, UniverseSource::ForkBaseline);
    assert_eq!(exp_a_origin.step, 25);
    assert_eq!(exp_a_origin.fork_step, Some(5));
    assert_eq!(
        session.last_exp_a.as_ref().unwrap(),
        &run_experiment_a(session.telemetry_view(), &ExperimentAConfig::default())
    );
    assert!(
        session
            .status_banner
            .as_ref()
            .unwrap()
            .message
            .contains("Fork Baseline, step 25 (fork step 5)")
    );

    session.run_defect_detection_now();
    let defects_origin = session.last_defects_origin.expect("Exp C origin recorded");
    assert_eq!(defects_origin.source, UniverseSource::ForkBaseline);
    assert_eq!(defects_origin.step, 25);
    assert_eq!(defects_origin.fork_step, Some(5));
    assert_eq!(
        session.last_defects,
        detect_defect_clusters(session.telemetry_view(), &ExperimentCConfig::default())
    );
    assert!(
        session
            .status_banner
            .as_ref()
            .unwrap()
            .message
            .contains("Fork Baseline, step 25 (fork step 5)")
    );

    // INV-05: neither main nor fork replica PRNG states changed.
    assert_eq!(session.universe.view().prng_state(), main_prng_pre_fork);
    assert_eq!(
        session.fork.as_ref().unwrap().baseline.view().prng_state(),
        baseline_prng_before
    );
    assert_eq!(
        session.fork.as_ref().unwrap().perturbed.view().prng_state(),
        perturbed_prng_before
    );

    // Selected edge source distinguishes Baseline vs Perturbed.
    let baseline_edge = session
        .fork
        .as_ref()
        .unwrap()
        .baseline
        .view()
        .alive_edges()
        .next()
        .unwrap()
        .id;
    session
        .handle_edge_click_with_source(baseline_edge, UniverseSource::ForkBaseline)
        .unwrap();
    let (sel_src, sel_view) = session.selected_edge_view();
    assert_eq!(sel_src, UniverseSource::ForkBaseline);
    assert_eq!(sel_view.step_count(), 25);
    assert!(sel_view.edge(baseline_edge).is_some());

    let perturbed_edge = session
        .fork
        .as_ref()
        .unwrap()
        .perturbed
        .view()
        .alive_edges()
        .find(|e| {
            session
                .fork
                .as_ref()
                .unwrap()
                .baseline
                .view()
                .edge(e.id)
                .is_none()
        })
        .map(|e| e.id)
        .unwrap_or(session.fork.as_ref().unwrap().flipped_edge_id);
    session
        .handle_edge_click_with_source(perturbed_edge, UniverseSource::ForkPerturbed)
        .unwrap();
    let (sel_src, sel_view) = session.selected_edge_view();
    assert_eq!(sel_src, UniverseSource::ForkPerturbed);
    assert_eq!(sel_view.step_count(), 25);
    assert!(sel_view.edge(perturbed_edge).is_some());

    // Select a post-fork event from the Perturbed DAG.
    let post_fork_ev = session
        .dag_view()
        .history()
        .events()
        .into_iter()
        .rev()
        .find(|ev| ev.step_index > 20)
        .expect("post-fork event in perturbed history")
        .id;
    session.selected_event = Some(post_fork_ev);
    session.dag_config.use_neighborhood = true;

    // Exiting fork clears Perturbed edge selection, post-fork event selection, and stale Exp A.
    session.exit_fork().unwrap();
    assert!(session.last_exp_a.is_none());
    assert!(session.last_exp_a_origin.is_none());
    assert!(session.selected_edge.is_none());
    assert!(session.selected_edge_source.is_none());
    assert!(session.selected_event.is_none());
    assert!(!session.dag_config.use_neighborhood);
    assert_eq!(
        session.last_defects_origin.map(|o| (o.source, o.step)),
        Some((UniverseSource::Main, 20))
    );
    assert_eq!(
        session.telemetry_panel_title(),
        "Universe Telemetry (Read-Only)"
    );
}
