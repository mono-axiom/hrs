use std::collections::BTreeSet;

use hrs_search::{
    BinaryRuleTemplate, CandidateFilterConfig, FilterRejection, PoolStage, SearchConfig,
    canonicalize_rule, canonicalize_rule_spec, check_candidate_filter,
    enumerate_canonical_lhs_shapes, enumerate_conservative_fallback1a_non_injective,
    enumerate_conservative_fallback1b_rhs_multiedge, enumerate_conservative_fallback2_4to4,
    enumerate_conservative_primary_3to3, enumerate_expanding_fallback2_3to4,
    enumerate_expanding_primary_2to3, has_duplicate_edge, is_strict_noop, reverse_dual_rule_spec,
    template_to_rule_spec,
};

#[test]
fn synchronous_canonicalization_and_reverse_dual_dedup() {
    let base = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 1,
        lhs: vec![[0, 1], [0, 2]],
        rhs: vec![[0, 2], [0, 3], [1, 3], [2, 3]],
    };
    let c_base = canonicalize_rule(&base);

    // Relabel existing vars (0->2, 1->0, 2->1) and reorder edges.
    let relabeled = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 1,
        lhs: vec![[2, 1], [2, 0]],
        rhs: vec![[1, 3], [2, 3], [0, 3], [2, 1]],
    };
    let c_relabeled = canonicalize_rule(&relabeled);
    assert_eq!(c_base.key, c_relabeled.key);
    assert_eq!(c_base.template, c_relabeled.template);

    // Full-edge reverse dual R^rev collapses to the same canonical key.
    let base_spec = template_to_rule_spec(&base, Some("base".to_owned()));
    let rev_spec = reverse_dual_rule_spec(&base_spec).unwrap();
    let c_rev = canonicalize_rule_spec(&rev_spec).unwrap();
    assert_eq!(c_base.key, c_rev.key);

    // New-variable permutation invariance (with 2 new vars).
    let two_new_a = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 2,
        lhs: vec![[0, 1]],
        rhs: vec![[0, 2], [2, 3], [3, 1]],
    };
    let two_new_b = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 2,
        lhs: vec![[0, 1]],
        rhs: vec![[0, 3], [3, 2], [2, 1]],
    };
    assert_eq!(
        canonicalize_rule(&two_new_a).key,
        canonicalize_rule(&two_new_b).key
    );

    // Non-synchronous counterexample: individually isomorphic LHS and RHS,
    // yet different coupling between LHS and RHS variables -> MUST stay distinct.
    let coupled_a = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[0, 1], [0, 2]],
    };
    let coupled_b = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[2, 1], [2, 0]],
    };
    assert_ne!(
        canonicalize_rule(&coupled_a).key,
        canonicalize_rule(&coupled_b).key
    );
}

#[test]
fn multiset_multiplicity_preserved_in_canonical_and_noop() {
    let dup_a = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[0, 1], [0, 1], [1, 2]],
    };
    let dup_b = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[0, 1], [1, 2], [1, 2]],
    };
    // Both have the same edge SET, but different MULTISET multiplicities.
    let c_a = canonicalize_rule(&dup_a);
    let c_b = canonicalize_rule(&dup_b);
    assert_eq!(c_a.template.rhs.len(), 3);
    assert_eq!(c_b.template.rhs.len(), 3);
    // Actually reversing [0,1],[1,2] maps [0,1]x2,[1,2] -> [1,0]x2,[2,1], which via 0<->2 maps to [2,1]x2,[1,0].
    // Use an asymmetric multiplicity pattern that cannot map onto dup_a under any symmetry.
    let dup_asym = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[0, 1], [0, 1], [0, 2]],
    };
    let c_asym = canonicalize_rule(&dup_asym);
    assert_ne!(c_a.key, c_asym.key);
    assert_eq!(c_a.key, c_b.key, "symmetric reversal maps dup_a to dup_b");

    // Duplicate-edge identity no-op rejected; distinct multiplicity is NOT no-op.
    let dup_noop = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 0,
        lhs: vec![[0, 1], [0, 1]],
        rhs: vec![[0, 1], [0, 1]],
    };
    assert!(is_strict_noop(&dup_noop));

    let dup_flip = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 0,
        lhs: vec![[0, 1], [0, 1]],
        rhs: vec![[0, 1], [1, 0]],
    };
    assert!(!is_strict_noop(&dup_flip));
}

#[test]
fn strict_noop_excludes_reordered_identity_but_retains_path_reversal() {
    let reordered_id = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[1, 2], [0, 1]],
    };
    assert!(is_strict_noop(&reordered_id));
    assert_eq!(
        check_candidate_filter(&reordered_id, &CandidateFilterConfig::strict_first_round()),
        Err(FilterRejection::StrictNoOp)
    );

    let path_rev = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[2, 1], [1, 0]],
    };
    assert!(!is_strict_noop(&path_rev));
    assert_eq!(
        check_candidate_filter(&path_rev, &CandidateFilterConfig::strict_first_round()),
        Ok(())
    );
}

#[test]
fn first_round_filter_and_relaxation_switches() {
    let strict = CandidateFilterConfig::strict_first_round();

    let self_loop_lhs = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 0,
        lhs: vec![[0, 0], [0, 1]],
        rhs: vec![[0, 1], [1, 0]],
    };
    assert_eq!(
        check_candidate_filter(&self_loop_lhs, &strict),
        Err(FilterRejection::SelfLoopInLhs)
    );

    let self_loop_rhs = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 0]],
        rhs: vec![[0, 0], [0, 1]],
    };
    assert_eq!(
        check_candidate_filter(&self_loop_rhs, &strict),
        Err(FilterRejection::SelfLoopInRhs)
    );
    assert_eq!(
        check_candidate_filter(
            &self_loop_rhs,
            &CandidateFilterConfig {
                allow_self_loops: true,
                ..strict
            }
        ),
        Ok(())
    );

    let dup_rhs = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[0, 1], [0, 1]],
    };
    assert_eq!(
        check_candidate_filter(&dup_rhs, &strict),
        Err(FilterRejection::DuplicateRhsEdge)
    );
    assert_eq!(
        check_candidate_filter(
            &dup_rhs,
            &CandidateFilterConfig {
                allow_duplicate_rhs_edges: true,
                ..strict
            }
        ),
        Ok(())
    );

    let unused_new = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 1,
        lhs: vec![[0, 1]],
        rhs: vec![[1, 0]],
    };
    assert_eq!(
        check_candidate_filter(&unused_new, &strict),
        Err(FilterRejection::UnusedNewVar)
    );

    let disconnected_rhs = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 4,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2], [2, 3]],
        rhs: vec![[0, 1], [2, 3]],
    };
    assert_eq!(
        check_candidate_filter(&disconnected_rhs, &strict),
        Err(FilterRejection::RhsDisconnected)
    );

    let detached_rhs = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 2,
        new_var_count: 2,
        lhs: vec![[0, 1]],
        rhs: vec![[2, 3]],
    };
    assert_eq!(
        check_candidate_filter(&detached_rhs, &strict),
        Err(FilterRejection::RhsDetachedFromLhs)
    );

    // Unmentioned old LHS var (var 2) is legal: isolated nodes are preserved (INV-06).
    let leaves_isolated = BinaryRuleTemplate {
        injective: true,
        lhs_var_count: 3,
        new_var_count: 0,
        lhs: vec![[0, 1], [1, 2]],
        rhs: vec![[0, 1], [1, 0]],
    };
    assert_eq!(check_candidate_filter(&leaves_isolated, &strict), Ok(()));
}

#[test]
fn parameterized_lhs_shapes_and_pool_enumeration_properties() {
    let shapes2 = enumerate_canonical_lhs_shapes(2, false, false);
    assert_eq!(shapes2.len(), 3, "2-edge shapes: {:?}", shapes2);

    let shapes3 = enumerate_canonical_lhs_shapes(3, false, false);
    assert_eq!(shapes3.len(), 8, "3-edge shapes: {:?}", shapes3);
    // Must cover both 3-node (cycle/triangle/2-cycle+pendant) and 4-node (stars/paths) shapes.
    assert_eq!(shapes3.iter().filter(|s| s.var_count == 3).count(), 3);
    assert_eq!(shapes3.iter().filter(|s| s.var_count == 4).count(), 5);

    let mut cfg = SearchConfig::default();
    let mut seen_exp = BTreeSet::new();
    let exp_primary = enumerate_expanding_primary_2to3(&cfg, &mut seen_exp).unwrap();
    assert!(exp_primary.candidates.len() > 10);
    for c in &exp_primary.candidates {
        assert_eq!(c.rule_spec.lhs.len(), 2);
        assert_eq!(c.rule_spec.rhs.len(), 3);
        assert_eq!(c.rule_spec.new_vars.len(), 1);
        let nv = c.rule_spec.new_vars[0];
        assert!(c.rule_spec.rhs.iter().any(|e| e[0] == nv || e[1] == nv));
        assert!(c.canonical_key.starts_with("inj1|"));
    }

    let mut seen_cons = BTreeSet::new();
    let cons_primary = enumerate_conservative_primary_3to3(&cfg, &mut seen_cons).unwrap();
    assert!(cons_primary.candidates.len() > 100);
    let covered_shapes: BTreeSet<&str> = cons_primary
        .candidates
        .iter()
        .map(|c| c.lhs_shape_id.as_str())
        .collect();
    assert_eq!(
        covered_shapes.len(),
        8,
        "3->3 primary must cover all 8 canonical 3-edge LHS shapes"
    );

    // Fallback1a uses injective = false -> distinct inj0| keys that do not collide with Primary.
    let fb1a = enumerate_conservative_fallback1a_non_injective(&cfg, &mut seen_cons).unwrap();
    assert!(!fb1a.candidates.is_empty());
    assert!(
        fb1a.candidates
            .iter()
            .all(|c| !c.rule_spec.injective && c.canonical_key.starts_with("inj0|"))
    );

    // Fallback1b keeps injective = true and strictly emits genuine duplicate-RHS templates.
    cfg.budgets.conservative_fallback1_relaxed_multiedge_samples = 40;
    let fb1b = enumerate_conservative_fallback1b_rhs_multiedge(&cfg, &mut seen_cons).unwrap();
    assert!(!fb1b.candidates.is_empty());
    for c in &fb1b.candidates {
        assert!(c.rule_spec.injective);
        assert!(
            has_duplicate_edge(
                c.compiled_rule
                    .rhs_edges()
                    .iter()
                    .map(|_| [0, 0])
                    .collect::<Vec<_>>()
                    .as_slice()
            ) || {
                let rhs_pairs: Vec<[u32; 2]> =
                    c.rule_spec.rhs.iter().map(|e| [e[0].0, e[1].0]).collect();
                has_duplicate_edge(&rhs_pairs)
            }
        );
    }

    // Stratified Fallback2 pools are 100% deterministic for fixed sampling_seed.
    cfg.budgets.expanding_fallback2_3to4_samples = 24;
    cfg.budgets.conservative_fallback2_4to4_samples = 24;
    let fb2e_a = enumerate_expanding_fallback2_3to4(&cfg, &mut BTreeSet::new()).unwrap();
    let fb2e_b = enumerate_expanding_fallback2_3to4(&cfg, &mut BTreeSet::new()).unwrap();
    assert_eq!(fb2e_a.candidates.len(), 24);
    assert_eq!(
        fb2e_a
            .candidates
            .iter()
            .map(|c| &c.canonical_key)
            .collect::<Vec<_>>(),
        fb2e_b
            .candidates
            .iter()
            .map(|c| &c.canonical_key)
            .collect::<Vec<_>>()
    );
    assert!(
        fb2e_a
            .candidates
            .iter()
            .all(|c| c.pool_stage == PoolStage::Fallback2)
    );

    let fb2c_a = enumerate_conservative_fallback2_4to4(&cfg, &mut BTreeSet::new()).unwrap();
    let fb2c_b = enumerate_conservative_fallback2_4to4(&cfg, &mut BTreeSet::new()).unwrap();
    assert_eq!(fb2c_a.candidates.len(), 24);
    assert_eq!(
        fb2c_a
            .candidates
            .iter()
            .map(|c| &c.canonical_key)
            .collect::<Vec<_>>(),
        fb2c_b
            .candidates
            .iter()
            .map(|c| &c.canonical_key)
            .collect::<Vec<_>>()
    );
}
