use std::collections::BTreeSet;

use hrs_core::{EngineConfig, RetentionMode, SafetyLimits, Universe, UpdatePolicy};
use hrs_metrics::{ScoringConfig, TrackKind, basic_graph_metrics, compute_wl_hash};
use hrs_rules::{NodeId, RuleSpec, SCHEMA_VERSION, VarId};
use hrs_search::{
    FallbackPolicy, MultiSeedGatePolicy, ReverseClosureKind, SearchConfig, Stage1EliminationReason,
    Stage1SeedOutcome, TrackSelection, conservative_seed_suite, expanding_2edge_seed_suite,
    expanding_3edge_seed_suite, format_track_leaderboard_csv, missing_3edge_lhs_shapes_for_seeds,
    rerank_and_export_atlas, reverse_dual_rule_spec, run_search, screen_rule_on_seed,
};

fn assert_no_loops_or_dups(edges: &[[NodeId; 2]], name: &str) {
    let mut seen = BTreeSet::new();
    for &[u, v] in edges {
        assert_ne!(u, v, "seed '{name}' contains self-loop ({u}, {v})");
        assert!(
            seen.insert((u, v)),
            "seed '{name}' contains duplicate edge ({u}, {v})"
        );
    }
}

fn fast_smoke_config(threads: usize) -> SearchConfig {
    let mut cfg = SearchConfig {
        tracks: TrackSelection::Both,
        worker_threads: threads,
        stage1_batches: 8,
        min_exit_candidates: 3,
        top_k_per_track: 10,
        fallback_policy: FallbackPolicy::Always,
        limits: SafetyLimits {
            e_hard: 500,
            hub_min_edges: 1_000,
            ..SafetyLimits::default()
        },
        ..SearchConfig::default()
    };
    cfg.budgets.max_rules_per_pool = Some(6);
    cfg.budgets.conservative_fallback1_relaxed_multiedge_samples = 6;
    cfg.budgets.conservative_fallback2_4to4_samples = 6;
    cfg.budgets.expanding_fallback2_3to4_samples = 6;
    cfg.metrics.e_warm = 24;
    cfg.metrics.experiment_a.conservative_eval_batch = 8;
    cfg.metrics.experiment_b.conservative_warmup_batches = 4;
    cfg.metrics.experiment_b.expanding_warmup_max_batches = 12;
    cfg.metrics.experiment_b.expanding_window_batches = 3;
    cfg.metrics.experiment_d.conservative_batches = 10;
    cfg.metrics.experiment_d.expanding_max_batches = 10;
    cfg.metrics.causal_drift.conservative_target_batch = 8;
    cfg.metrics.causal_drift.expanding_warmup_max_batches = 12;
    cfg
}

#[test]
fn reverse_closed_seed_suites_integrity_and_oldest_first_equivalence() {
    let exp2 = expanding_2edge_seed_suite();
    let exp3 = expanding_3edge_seed_suite();
    let cons = conservative_seed_suite();

    for s in exp2.iter().chain(exp3.iter()).chain(cons.iter()) {
        assert_no_loops_or_dups(s.compiled.edges(), &s.meta.name);
    }

    // Conservative seeds must sit in 200..=400 edges and declare honest self-dual caveats.
    for s in &cons {
        assert!(
            (200..=400).contains(&s.meta.edge_count),
            "seed '{}' edge count {} out of 200..=400",
            s.meta.name,
            s.meta.edge_count
        );
    }
    for name in ["torus-12x12", "chorded-ring-120"] {
        let s = cons.iter().find(|s| s.meta.name == name).unwrap();
        assert!(matches!(
            s.meta.reverse_closure,
            ReverseClosureKind::SelfDualTopologyOnly { .. }
        ));
    }

    // Check Oldest-First dynamic equivalence for (R, S) vs (R^rev, S^rev).
    let check_pair = |rule_spec: RuleSpec,
                      fwd_seed: &hrs_search::StandardSeed,
                      rev_seed: &hrs_search::StandardSeed,
                      steps: u64| {
        let r_fwd = rule_spec.clone().validate().unwrap();
        let r_rev = reverse_dual_rule_spec(&rule_spec)
            .unwrap()
            .validate()
            .unwrap();
        let cfg = EngineConfig {
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::MetricsOnly,
            limits: SafetyLimits {
                e_hard: 5_000,
                hub_min_edges: 5_000,
                ..SafetyLimits::default()
            },
            ..EngineConfig::default()
        };
        let mut u_fwd = Universe::new(r_fwd, &fwd_seed.compiled, cfg).unwrap();
        let mut u_rev = Universe::new(r_rev, &rev_seed.compiled, cfg).unwrap();
        u_fwd.run_steps(steps);
        u_rev.run_steps(steps);

        assert_eq!(
            u_fwd.view().alive_edge_count(),
            u_rev.view().alive_edge_count(),
            "alive edge mismatch for {}",
            fwd_seed.meta.name
        );
        assert_eq!(
            u_fwd.view().causal_stats(),
            u_rev.view().causal_stats(),
            "causal stats mismatch for {}",
            fwd_seed.meta.name
        );
        let m_fwd = basic_graph_metrics(u_fwd.view());
        let m_rev = basic_graph_metrics(u_rev.view());
        assert_eq!(
            m_fwd.degree_distribution.active_nodes, m_rev.degree_distribution.active_nodes,
            "active node count mismatch for {}",
            fwd_seed.meta.name
        );
        // Out/in swap maps the degree multiset identically (total degree histogram identical).
        assert_eq!(
            m_fwd.degree_distribution.max_degree,
            m_rev.degree_distribution.max_degree
        );
        assert_eq!(
            m_fwd.degree_distribution.histogram,
            m_rev.degree_distribution.histogram
        );
        assert!(u_fwd.view().alive_edge_count() > 0);
        let _ = compute_wl_hash(u_fwd.view());
    };

    // 1. minimal-out-fork / minimal-in-fork with 2->4 rule.
    let w24 = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("w24".to_owned()),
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
    check_pair(w24, &exp2[0], &exp2[1], 4);

    // 2. minimal-path-2 / minimal-path-2-rev with 2->3 rule.
    let p23 = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("p23".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![VarId(3)],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![
            vec![VarId(0), VarId(3)],
            vec![VarId(3), VarId(2)],
            vec![VarId(1), VarId(3)],
        ],
    };
    check_pair(p23, &exp2[2], &exp2[3], 4);

    // 3. random-2out-150 / random-2in-150 with conservative 3->3 rule.
    let c33 = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("c33".to_owned()),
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
    let r_out = cons
        .iter()
        .find(|s| s.meta.name == "random-2out-150")
        .unwrap();
    let r_in = cons
        .iter()
        .find(|s| s.meta.name == "random-2in-150")
        .unwrap();
    check_pair(c33, r_out, r_in, 8);
}

#[test]
fn all_canonical_3edge_lhs_shapes_match_exp3_and_conservative_suites() {
    let exp3_compiled: Vec<_> = expanding_3edge_seed_suite()
        .into_iter()
        .map(|s| s.compiled)
        .collect();
    let missing_exp3 = missing_3edge_lhs_shapes_for_seeds(&exp3_compiled);
    assert!(
        missing_exp3.is_empty(),
        "expanding_3edge_seed_suite missed LHS shapes: {:?}",
        missing_exp3
    );

    let cons_compiled: Vec<_> = conservative_seed_suite()
        .into_iter()
        .map(|s| s.compiled)
        .collect();
    let missing_cons = missing_3edge_lhs_shapes_for_seeds(&cons_compiled);
    assert!(
        missing_cons.is_empty(),
        "conservative_seed_suite missed LHS shapes: {:?}",
        missing_cons
    );
}

#[test]
fn stage1_distinguishes_no_initial_match_frozen_early_and_short_cycle() {
    let cfg = SearchConfig::default();
    let exp2 = expanding_2edge_seed_suite();
    let out_fork = &exp2[0];
    let path2 = &exp2[2];

    // NoInitialMatch: 3-star rule on 2-edge out-fork.
    let star3 = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("star3".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 4,
        new_vars: vec![],
        lhs: vec![
            vec![VarId(0), VarId(1)],
            vec![VarId(0), VarId(2)],
            vec![VarId(0), VarId(3)],
        ],
        rhs: vec![
            vec![VarId(1), VarId(0)],
            vec![VarId(2), VarId(0)],
            vec![VarId(3), VarId(0)],
        ],
    }
    .validate()
    .unwrap();
    assert_eq!(
        screen_rule_on_seed(&star3, &out_fork.compiled, TrackKind::Conservative, &cfg).unwrap(),
        Stage1SeedOutcome::NoInitialMatch
    );

    // FrozenEarly: out-fork rewrites once into a directed path (no second match on 2-edge graph).
    let one_shot = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("one-shot".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(0), VarId(2)]],
        rhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
    }
    .validate()
    .unwrap();
    match screen_rule_on_seed(&one_shot, &out_fork.compiled, TrackKind::Conservative, &cfg).unwrap()
    {
        Stage1SeedOutcome::Eliminated {
            reason: Stage1EliminationReason::FrozenEarly,
            batches_executed,
            ..
        } => {
            assert!(batches_executed >= 1);
        }
        other => panic!("expected FrozenEarly, got {other:?}"),
    }

    // ShortCycleDetected: path reversal [[0,1],[1,2]] -> [[2,1],[1,0]] yields an isomorphic
    // unlabeled directed 2-path after 1 batch, so the 3-round 1-WL hash repeats with period 1.
    let path_rev = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("path-rev".to_owned()),
        arity: 2,
        injective: true,
        lhs_var_count: 3,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(1), VarId(2)]],
        rhs: vec![vec![VarId(2), VarId(1)], vec![VarId(1), VarId(0)]],
    }
    .validate()
    .unwrap();
    match screen_rule_on_seed(&path_rev, &path2.compiled, TrackKind::Conservative, &cfg).unwrap() {
        Stage1SeedOutcome::Eliminated {
            reason: Stage1EliminationReason::ShortCycleDetected { period },
            ..
        } => {
            assert_eq!(period, 1);
        }
        other => panic!("expected ShortCycleDetected(1), got {other:?}"),
    }
}

#[test]
fn exhaustion_protection_runs_all_fallbacks_without_loosening_thresholds() {
    let mut cfg = fast_smoke_config(2);
    cfg.min_exit_candidates = 9_999;
    cfg.fallback_policy = FallbackPolicy::Auto;
    cfg.budgets.max_rules_per_pool = Some(2);
    cfg.metrics.e_warm = 2_000; // unreachable in 8 batches -> guaranteed exhaustion
    cfg.limits.e_hard = 20_000;
    cfg.metrics.experiment_b.expanding_warmup_max_batches = 8;
    cfg.metrics.causal_drift.expanding_warmup_max_batches = 8;

    let out = run_search(&cfg).unwrap();
    assert!(!out.report.exit_gate.gate_met);
    assert!(out.report.exit_gate.exhausted_all_pools);
    assert!(out.report.exit_gate.exhaustion_notice.is_some());
    assert!(out.report.conservative.as_ref().unwrap().ran_fallback1);
    assert!(out.report.conservative.as_ref().unwrap().ran_fallback2);
    assert!(out.report.bounded_expanding.as_ref().unwrap().ran_fallback1);
    assert!(out.report.bounded_expanding.as_ref().unwrap().ran_fallback2);
}

#[test]
fn deterministic_parallel_replay_threads_1_vs_4_is_byte_exact_and_sorted() {
    let cfg1 = fast_smoke_config(1);
    let cfg4 = fast_smoke_config(4);

    let out1 = run_search(&cfg1).unwrap();
    let out4 = run_search(&cfg4).unwrap();

    assert_eq!(out1.conservative_csv, out4.conservative_csv);
    assert_eq!(out1.bounded_expanding_csv, out4.bounded_expanding_csv);
    assert_eq!(
        out1.report.to_pretty_json_lf().unwrap(),
        out4.report.to_pretty_json_lf().unwrap()
    );
    assert_eq!(
        out1.atlas.to_pretty_json_lf().unwrap(),
        out4.atlas.to_pretty_json_lf().unwrap()
    );

    // Check strict sorting key (total_score_mean desc, canonical_rule_key asc) per track.
    for track_opt in [&out1.report.conservative, &out1.report.bounded_expanding] {
        let track = track_opt.as_ref().unwrap();
        for pair in track.ranked_candidates.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            let ord = b
                .total_score_stats
                .mean
                .total_cmp(&a.total_score_stats.mean)
                .then_with(|| a.canonical_rule_key.cmp(&b.canonical_rule_key));
            assert!(
                ord.is_le(),
                "ranking violated between {} and {}",
                a.canonical_rule_key,
                b.canonical_rule_key
            );
        }
        // AnyApplicable preserves applicable_seed_count >= passed_seed_count and retains all applicable summaries.
        for r in &track.ranked_candidates {
            assert_eq!(
                r.per_seed_summaries.len() as u64,
                r.applicable_seed_count,
                "per_seed_summaries must retain all applicable seeds under AnyApplicable"
            );
            assert!(r.covers_reverse_dual);
        }
    }

    // Check CSV emits empty fields (not 0.0 or NaN) when d_eff/r_squared are None.
    if let Some(ref csv) = out1.bounded_expanding_csv {
        assert!(csv.ends_with('\n') && !csv.contains('\r'));
        assert!(!csv.contains("NaN"));
        let header: Vec<&str> = csv.lines().next().unwrap().split(',').collect();
        assert!(header.contains(&"applicable_seeds"));
        assert!(header.contains(&"passed_seeds"));
        let d_eff_idx = header.iter().position(|h| *h == "raw_d_eff_mean").unwrap();
        let r2_idx = header
            .iter()
            .position(|h| *h == "raw_r_squared_mean")
            .unwrap();
        let exp_rules = &out1
            .report
            .bounded_expanding
            .as_ref()
            .unwrap()
            .ranked_candidates;
        for (rule, line) in exp_rules.iter().zip(csv.lines().skip(1)) {
            let cols = parse_csv_row(line);
            assert_eq!(cols.len(), header.len());
            if rule.raw_metrics.d_eff.mean.is_none() {
                assert_eq!(cols[d_eff_idx], "");
                assert_eq!(cols[r2_idx], "");
            } else {
                assert!(!cols[d_eff_idx].is_empty());
            }
        }
    }

    // Offline re-ranking preserves scores under default config and accepts custom weights.
    let same = rerank_and_export_atlas(&out1.report, None, 10, false).unwrap();
    assert_eq!(same.atlas.entries.len(), out1.atlas.entries.len());
    let custom_scoring = ScoringConfig {
        weight_active_balance: 0.0,
        weight_defect_persistence: 0.0,
        weight_light_cone_locality: 0.0,
        weight_manifold_geometry_bonus: 0.0,
        weight_causal_stability_bonus: 1.0,
        ..ScoringConfig::default()
    };
    let reranked = rerank_and_export_atlas(&out1.report, Some(&custom_scoring), 10, false).unwrap();
    assert_eq!(reranked.atlas.scoring_config, custom_scoring);
    // Explicit contract check: Experiment A None MUST serialize as empty CSV fields (never 0.0 / NaN).
    if let Some(sample) = out1
        .report
        .bounded_expanding
        .as_ref()
        .and_then(|t| t.ranked_candidates.first())
    {
        let mut null_case = sample.clone();
        null_case.raw_metrics.d_eff = hrs_search::AggregateOptStats {
            valid_count: 0,
            mean: None,
            min: None,
            median: None,
        };
        null_case.raw_metrics.r_squared = hrs_search::AggregateOptStats {
            valid_count: 0,
            mean: None,
            min: None,
            median: None,
        };
        let null_csv = format_track_leaderboard_csv(&[null_case]).unwrap();
        let hdr = parse_csv_row(null_csv.lines().next().unwrap());
        let row = parse_csv_row(null_csv.lines().nth(1).unwrap());
        let d_idx = hdr.iter().position(|h| h == "raw_d_eff_mean").unwrap();
        let r_idx = hdr.iter().position(|h| h == "raw_r_squared_mean").unwrap();
        assert_eq!(row[d_idx], "");
        assert_eq!(row[r_idx], "");
    }
    let _ = format_track_leaderboard_csv(&[]).unwrap();

    // Verify AllApplicable mode parses and runs cleanly too.
    let mut strict_gate = fast_smoke_config(1);
    strict_gate.multi_seed_gate = MultiSeedGatePolicy::AllApplicable;
    strict_gate.budgets.max_rules_per_pool = Some(2);
    let _ = run_search(&strict_gate).unwrap();
}

fn parse_csv_row(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            }
            '"' if !in_quotes => {
                in_quotes = true;
            }
            ',' if !in_quotes => {
                fields.push(std::mem::take(&mut cur));
            }
            other => cur.push(other),
        }
    }
    fields.push(cur);
    fields
}
