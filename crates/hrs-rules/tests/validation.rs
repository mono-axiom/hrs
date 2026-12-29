use hrs_rules::{
    EdgeId, EventId, NodeId, RuleError, RuleSpec, SCHEMA_VERSION, SeedGraphSpec, VarId,
    format_hex_u64, parse_hex_u64,
};

fn base_2to4_rule(injective: bool) -> RuleSpec {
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
}

#[test]
fn accepts_valid_binary_rule_and_preserves_declaration_order() {
    let spec = base_2to4_rule(true);
    let json = spec.to_pretty_json_lf().expect("serialize");
    assert!(json.ends_with('\n'));
    assert!(!json.contains('\r'));

    let reparsed = RuleSpec::from_json_str(&json).expect("deserialize");
    let compiled = reparsed.validate().expect("valid rule");
    assert_eq!(compiled.lhs_edges(), &[[0, 1], [0, 2]]);
    assert_eq!(compiled.new_var_count(), 1);
    assert_eq!(compiled.rhs_edges().len(), 4);
    assert!(compiled.injective());
}

#[test]
fn rejects_incompatible_schema_major_and_malformed_semver() {
    let mut bad_major = base_2to4_rule(true);
    bad_major.schema_version = "2.0.0".to_owned();
    assert_eq!(
        bad_major.validate().unwrap_err(),
        RuleError::IncompatibleSchemaMajor {
            found: 2,
            expected: 1
        }
    );

    let mut bad_semver = base_2to4_rule(true);
    bad_semver.schema_version = "1.0".to_owned();
    assert!(matches!(
        bad_semver.validate().unwrap_err(),
        RuleError::InvalidSchemaVersion(_)
    ));

    let mut bad_leading_zero = base_2to4_rule(true);
    bad_leading_zero.schema_version = "01.0.0".to_owned();
    assert!(matches!(
        bad_leading_zero.validate().unwrap_err(),
        RuleError::InvalidSchemaVersion(_)
    ));
}

#[test]
fn rejects_non_binary_arity_and_edge_lengths() {
    let mut ternary = base_2to4_rule(true);
    ternary.arity = 3;
    assert_eq!(
        ternary.validate().unwrap_err(),
        RuleError::UnsupportedArity {
            found: 3,
            expected: 2
        }
    );

    let mut bad_lhs_len = base_2to4_rule(true);
    bad_lhs_len.lhs[0] = vec![VarId(0), VarId(1), VarId(2)];
    assert!(matches!(
        bad_lhs_len.validate().unwrap_err(),
        RuleError::InvalidEdgeLength { section: "lhs", .. }
    ));

    let mut bad_rhs_len = base_2to4_rule(true);
    bad_rhs_len.rhs[0] = vec![VarId(0)];
    assert!(matches!(
        bad_rhs_len.validate().unwrap_err(),
        RuleError::InvalidEdgeLength { section: "rhs", .. }
    ));
}

#[test]
fn requires_explicit_injective_field_and_rejects_unknown_fields() {
    let missing_injective = r#"{
        "schema_version": "1.0.0",
        "arity": 2,
        "lhs_var_count": 2,
        "new_vars": [],
        "lhs": [[0, 1]],
        "rhs": [[1, 0]]
    }"#;
    assert!(matches!(
        RuleSpec::from_json_str(missing_injective).unwrap_err(),
        RuleError::Json(_)
    ));

    let unknown_field = r#"{
        "schema_version": "1.0.0",
        "arity": 2,
        "injective": true,
        "lhs_var_count": 2,
        "new_vars": [],
        "lhs": [[0, 1]],
        "rhs": [[1, 0]],
        "extra": 123
    }"#;
    assert!(matches!(
        RuleSpec::from_json_str(unknown_field).unwrap_err(),
        RuleError::Json(_)
    ));
}

#[test]
fn rejects_disconnected_lhs_and_variable_bound_errors() {
    let disconnected = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: None,
        arity: 2,
        injective: true,
        lhs_var_count: 4,
        new_vars: vec![],
        lhs: vec![vec![VarId(0), VarId(1)], vec![VarId(2), VarId(3)]],
        rhs: vec![vec![VarId(0), VarId(2)], vec![VarId(1), VarId(3)]],
    };
    assert_eq!(
        disconnected.validate().unwrap_err(),
        RuleError::LhsNotWeaklyConnected
    );

    let mut unused_var = base_2to4_rule(true);
    unused_var.lhs_var_count = 4;
    unused_var.new_vars = vec![VarId(4)];
    unused_var.rhs[1] = vec![VarId(0), VarId(4)];
    unused_var.rhs[2] = vec![VarId(1), VarId(4)];
    unused_var.rhs[3] = vec![VarId(2), VarId(4)];
    assert_eq!(
        unused_var.validate().unwrap_err(),
        RuleError::UnusedLhsVar { var: 3 }
    );

    let mut bad_lhs_var = base_2to4_rule(true);
    bad_lhs_var.lhs[1] = vec![VarId(0), VarId(9)];
    assert!(matches!(
        bad_lhs_var.validate().unwrap_err(),
        RuleError::LhsVarOutOfBounds { var: 9, .. }
    ));

    let mut collides = base_2to4_rule(true);
    collides.new_vars = vec![VarId(2)];
    assert!(matches!(
        collides.validate().unwrap_err(),
        RuleError::NewVarCollidesWithLhs { var: 2, .. }
    ));

    let mut dup_new = base_2to4_rule(true);
    dup_new.new_vars = vec![VarId(3), VarId(3)];
    assert_eq!(
        dup_new.validate().unwrap_err(),
        RuleError::DuplicateNewVar { var: 3 }
    );

    let mut undeclared_rhs = base_2to4_rule(true);
    undeclared_rhs.rhs[0] = vec![VarId(0), VarId(99)];
    assert!(matches!(
        undeclared_rhs.validate().unwrap_err(),
        RuleError::UndeclaredRhsVar { var: 99, .. }
    ));

    let empty_lhs = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: None,
        arity: 2,
        injective: true,
        lhs_var_count: 1,
        new_vars: vec![],
        lhs: vec![],
        rhs: vec![],
    };
    assert_eq!(empty_lhs.validate().unwrap_err(), RuleError::EmptyLhs);
}

#[test]
fn core_validator_allows_permissive_non_search_rules() {
    // Must allow injective=false, self-loops, duplicate template edges, disconnected RHS,
    // and unmentioned LHS variables (producing isolated nodes).
    let permissive = RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("permissive".to_owned()),
        arity: 2,
        injective: false,
        lhs_var_count: 3,
        new_vars: vec![VarId(3), VarId(4)],
        lhs: vec![
            vec![VarId(0), VarId(0)],
            vec![VarId(0), VarId(1)],
            vec![VarId(0), VarId(1)],
            vec![VarId(1), VarId(2)],
        ],
        rhs: vec![
            vec![VarId(0), VarId(0)],
            vec![VarId(0), VarId(0)],
            vec![VarId(3), VarId(4)],
        ],
    };
    permissive
        .validate()
        .expect("hrs-rules must not embed hrs-search filters");
}

#[test]
fn validates_seed_graphs_with_multiedges_self_loops_and_isolated_nodes() {
    let seed = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: Some("multiedge-isolated".to_owned()),
        arity: 2,
        nodes: Some(vec![NodeId(0), NodeId(1), NodeId(5)]),
        edges: vec![
            vec![NodeId(0), NodeId(0)],
            vec![NodeId(0), NodeId(1)],
            vec![NodeId(0), NodeId(1)],
        ],
    };
    let compiled = seed.validate().expect("valid seed");
    assert_eq!(compiled.nodes(), &[NodeId(0), NodeId(1), NodeId(5)]);
    assert_eq!(compiled.edges().len(), 3);
    assert_eq!(compiled.next_node_id(), NodeId(6));
    assert_eq!(compiled.next_edge_id(), 3);

    let dup_node = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: None,
        arity: 2,
        nodes: Some(vec![NodeId(0), NodeId(0)]),
        edges: vec![],
    };
    assert_eq!(
        dup_node.validate().unwrap_err(),
        RuleError::DuplicateSeedNode { node: 0 }
    );

    let missing_endpoint = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: None,
        arity: 2,
        nodes: Some(vec![NodeId(0)]),
        edges: vec![vec![NodeId(0), NodeId(1)]],
    };
    assert_eq!(
        missing_endpoint.validate().unwrap_err(),
        RuleError::UnknownSeedEdgeEndpoint {
            edge_index: 0,
            node: 1
        }
    );

    let overflow_node = SeedGraphSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name: None,
        arity: 2,
        nodes: Some(vec![NodeId(u64::MAX)]),
        edges: vec![],
    };
    assert_eq!(
        overflow_node.validate().unwrap_err(),
        RuleError::SeedIdOverflow("node")
    );

    assert_eq!(EdgeId(u64::MAX).next_checked(), None);
    assert_eq!(EventId(u64::MAX).next_checked(), None);
}

#[test]
fn hex_u64_round_trips_full_64_bit_range() {
    for value in [
        0u64,
        1,
        0x0000_0000_0000_0003,
        (1u64 << 53) + 7,
        0xDEAD_BEEF_CAFE_BABE,
        u64::MAX,
    ] {
        let formatted = format_hex_u64(value);
        assert_eq!(formatted.len(), 18);
        assert!(formatted.starts_with("0x"));
        assert_eq!(parse_hex_u64(&formatted).unwrap(), value);
    }
    assert_eq!(parse_hex_u64("0xFF").unwrap(), 255);
    assert!(parse_hex_u64("1234").is_err());
    assert!(parse_hex_u64("0x").is_err());
    assert!(parse_hex_u64("0x10000000000000000").is_err());
}
