use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use hrs_core::UniverseSnapshot;

fn temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("hrs_cli_e2e_{label}_{nanos}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn cli_validate_run_and_resume_match_continuous_run() {
    let bin = env!("CARGO_BIN_EXE_hrs-cli");
    let dir = temp_dir("resume");
    let rule_path = dir.join("rule.json");
    let seed_path = dir.join("seed.json");
    let snap3_path = dir.join("snap3.json");
    let snap6_resumed_path = dir.join("snap6_resumed.json");
    let snap6_cont_path = dir.join("snap6_cont.json");

    let rule_json = r#"{
  "schema_version": "1.0.0",
  "name": "wolfram-2to4-injective",
  "arity": 2,
  "injective": true,
  "lhs_var_count": 3,
  "new_vars": [3],
  "lhs": [[0, 1], [0, 2]],
  "rhs": [[0, 2], [0, 3], [1, 3], [2, 3]]
}
"#;
    let seed_json = r#"{
  "schema_version": "1.0.0",
  "name": "out-fork",
  "arity": 2,
  "edges": [[0, 1], [0, 2]]
}
"#;
    fs::write(&rule_path, rule_json).expect("write rule");
    fs::write(&seed_path, seed_json).expect("write seed");

    let validate = Command::new(bin)
        .args([
            "validate",
            "--rule",
            rule_path.to_str().unwrap(),
            "--seed",
            seed_path.to_str().unwrap(),
        ])
        .output()
        .expect("run validate");
    assert!(
        validate.status.success(),
        "validate failed: {}",
        String::from_utf8_lossy(&validate.stderr)
    );

    let cont = Command::new(bin)
        .args([
            "run",
            "--rule",
            rule_path.to_str().unwrap(),
            "--seed",
            seed_path.to_str().unwrap(),
            "--steps",
            "6",
            "--mode",
            "batch",
            "--policy",
            "oldest-first",
            "--retention",
            "full",
            "--include-history",
            "--summary-json",
            "--snapshot-out",
            snap6_cont_path.to_str().unwrap(),
        ])
        .output()
        .expect("run continuous");
    assert!(
        cont.status.success(),
        "cont run failed: {}",
        String::from_utf8_lossy(&cont.stderr)
    );

    let part1 = Command::new(bin)
        .args([
            "run",
            "--rule",
            rule_path.to_str().unwrap(),
            "--seed",
            seed_path.to_str().unwrap(),
            "--steps",
            "3",
            "--mode",
            "batch",
            "--policy",
            "oldest-first",
            "--retention",
            "full",
            "--include-history",
            "--snapshot-out",
            snap3_path.to_str().unwrap(),
        ])
        .output()
        .expect("run part1");
    assert!(part1.status.success());

    let validate_snap = Command::new(bin)
        .args(["validate", "--snapshot", snap3_path.to_str().unwrap()])
        .output()
        .expect("validate snap");
    assert!(validate_snap.status.success());

    let part2 = Command::new(bin)
        .args([
            "resume",
            "--snapshot",
            snap3_path.to_str().unwrap(),
            "--steps",
            "3",
            "--include-history",
            "--snapshot-out",
            snap6_resumed_path.to_str().unwrap(),
        ])
        .output()
        .expect("resume part2");
    assert!(
        part2.status.success(),
        "resume failed: {}",
        String::from_utf8_lossy(&part2.stderr)
    );

    let cont_raw = fs::read_to_string(&snap6_cont_path).expect("read cont snap");
    let resumed_raw = fs::read_to_string(&snap6_resumed_path).expect("read resumed snap");
    assert!(cont_raw.ends_with('\n') && !cont_raw.contains('\r'));
    assert!(resumed_raw.ends_with('\n') && !resumed_raw.contains('\r'));

    let cont_snap = UniverseSnapshot::from_json_str(&cont_raw).expect("parse cont snap");
    let resumed_snap = UniverseSnapshot::from_json_str(&resumed_raw).expect("parse resumed snap");
    assert_eq!(cont_snap.state_hash, resumed_snap.state_hash);
    assert_eq!(cont_snap.causal_stats, resumed_snap.causal_stats);
    assert_eq!(cont_snap.alive_edges, resumed_snap.alive_edges);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_probe_experiments_alias_and_diff_emit_structured_utf8_lf_json() {
    let bin = env!("CARGO_BIN_EXE_hrs-cli");
    let dir = temp_dir("probe_diff");
    let cons_rule_path = dir.join("cons_rule.json");
    let ring_seed_path = dir.join("ring_seed.json");
    let exp_rule_path = dir.join("exp_rule.json");
    let fork_seed_path = dir.join("fork_seed.json");
    let cfg_path = dir.join("metrics_cfg.json");
    let probe_out_path = dir.join("probe_out.json");
    let snap0_path = dir.join("snap0.json");
    let snap3_path = dir.join("snap3.json");

    fs::write(
        &cons_rule_path,
        r#"{
  "schema_version": "1.0.0",
  "name": "cons-3to3",
  "arity": 2,
  "injective": true,
  "lhs_var_count": 4,
  "new_vars": [],
  "lhs": [[0, 1], [1, 2], [2, 3]],
  "rhs": [[0, 2], [2, 1], [1, 3]]
}
"#,
    )
    .unwrap();
    let ring_edges: Vec<String> = (0..24)
        .map(|i| format!("[{i}, {}]", (i + 1) % 24))
        .collect();
    fs::write(
        &ring_seed_path,
        format!(
            "{{\n  \"schema_version\": \"1.0.0\",\n  \"name\": \"ring-24\",\n  \"arity\": 2,\n  \"edges\": [{}]\n}}\n",
            ring_edges.join(", ")
        ),
    )
    .unwrap();
    fs::write(
        &exp_rule_path,
        r#"{
  "schema_version": "1.0.0",
  "name": "wolfram-2to4-injective",
  "arity": 2,
  "injective": true,
  "lhs_var_count": 3,
  "new_vars": [3],
  "lhs": [[0, 1], [0, 2]],
  "rhs": [[0, 2], [0, 3], [1, 3], [2, 3]]
}
"#,
    )
    .unwrap();
    fs::write(
        &fork_seed_path,
        r#"{
  "schema_version": "1.0.0",
  "name": "out-fork",
  "arity": 2,
  "edges": [[0, 1], [0, 2]]
}
"#,
    )
    .unwrap();

    let mut cfg = hrs_metrics::MetricsConfig {
        e_warm: 20,
        ..hrs_metrics::MetricsConfig::default()
    };
    cfg.experiment_b.conservative_warmup_batches = 4;
    cfg.experiment_b.expanding_warmup_max_batches = 20;
    cfg.experiment_b.expanding_window_batches = 3;
    cfg.experiment_a.conservative_eval_batch = 8;
    cfg.experiment_d.conservative_batches = 12;
    cfg.experiment_d.expanding_max_batches = 10;
    cfg.causal_drift.conservative_target_batch = 8;
    cfg.causal_drift.expanding_warmup_max_batches = 20;
    fs::write(&cfg_path, cfg.to_pretty_json_lf().unwrap()).unwrap();

    // 1. `hrs-cli probe` conservative track to file.
    let probe_cons = Command::new(bin)
        .args([
            "probe",
            "--rule",
            cons_rule_path.to_str().unwrap(),
            "--seed",
            ring_seed_path.to_str().unwrap(),
            "--track",
            "conservative",
            "--config",
            cfg_path.to_str().unwrap(),
            "--out",
            probe_out_path.to_str().unwrap(),
        ])
        .output()
        .expect("run probe conservative");
    assert!(
        probe_cons.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&probe_cons.stderr)
    );
    let cons_raw = fs::read_to_string(&probe_out_path).unwrap();
    assert!(cons_raw.ends_with('\n') && !cons_raw.contains('\r'));
    let cons_val: serde_json::Value = serde_json::from_str(&cons_raw).unwrap();
    assert_eq!(cons_val["schema_version"], "1.0.0");
    assert_eq!(cons_val["track"], "conservative");
    assert_eq!(
        cons_val["experiment_b"]["distance_basis"],
        "pre_fork_baseline_b0_shared"
    );
    assert_eq!(
        cons_val["causal_drift"]["seed_results"][0]["seed"],
        "0x0000000000000001"
    );

    // 2. `hrs-cli experiments` alias on bounded-expanding track to stdout.
    let probe_exp = Command::new(bin)
        .args([
            "experiments",
            "--rule",
            exp_rule_path.to_str().unwrap(),
            "--seed",
            fork_seed_path.to_str().unwrap(),
            "--track",
            "bounded-expanding",
            "--config",
            cfg_path.to_str().unwrap(),
            "--e-hard",
            "500",
            "--hub-min-edges",
            "1000",
        ])
        .output()
        .expect("run experiments alias");
    assert!(
        probe_exp.status.success(),
        "experiments failed: {}",
        String::from_utf8_lossy(&probe_exp.stderr)
    );
    let exp_raw = String::from_utf8(probe_exp.stdout).unwrap();
    assert!(exp_raw.ends_with('\n') && !exp_raw.contains('\r'));
    let exp_val: serde_json::Value = serde_json::from_str(&exp_raw).unwrap();
    assert_eq!(exp_val["track"], "bounded_expanding");
    assert!(
        exp_val["experiment_d"]["final_wl_hash"]
            .as_str()
            .unwrap()
            .starts_with("0x")
    );

    // 3. `hrs-cli diff --base ... --target ...`.
    let s0 = Command::new(bin)
        .args([
            "run",
            "--rule",
            exp_rule_path.to_str().unwrap(),
            "--seed",
            fork_seed_path.to_str().unwrap(),
            "--steps",
            "0",
            "--snapshot-out",
            snap0_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(s0.status.success());
    let s3 = Command::new(bin)
        .args([
            "run",
            "--rule",
            exp_rule_path.to_str().unwrap(),
            "--seed",
            fork_seed_path.to_str().unwrap(),
            "--steps",
            "3",
            "--e-hard",
            "500",
            "--hub-min-edges",
            "1000",
            "--snapshot-out",
            snap3_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(s3.status.success());

    let diff = Command::new(bin)
        .args([
            "diff",
            "--base",
            snap0_path.to_str().unwrap(),
            "--target",
            snap3_path.to_str().unwrap(),
        ])
        .output()
        .expect("run diff");
    assert!(
        diff.status.success(),
        "diff failed: {}",
        String::from_utf8_lossy(&diff.stderr)
    );
    let diff_raw = String::from_utf8(diff.stdout).unwrap();
    assert!(diff_raw.ends_with('\n') && !diff_raw.contains('\r'));
    let diff_val: serde_json::Value = serde_json::from_str(&diff_raw).unwrap();
    assert_eq!(diff_val["schema_version"], "1.0.0");
    assert!(
        diff_val["edge_multiset_diff"]["symmetric_diff_count"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(
        diff_val["degree_distribution_diff"]["tvd"]
            .as_f64()
            .unwrap()
            .is_finite()
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_search_export_atlas_validate_and_observer_load_roundtrip() {
    let bin = env!("CARGO_BIN_EXE_hrs-cli");
    let dir = temp_dir("search_atlas");
    let cfg_path = dir.join("search_cfg.json");
    let out1 = dir.join("run1");
    let out4 = dir.join("run4");
    let bad_atlas_path = dir.join("bad_atlas.json");
    let custom_scoring_path = dir.join("custom_scoring.json");
    let reexport_atlas_path = dir.join("reexported_atlas.json");
    let reexport_csv_dir = dir.join("reexported_csvs");

    let mut cfg = hrs_search::SearchConfig {
        tracks: hrs_search::TrackSelection::Both,
        stage1_batches: 8,
        top_k_per_track: 5,
        fallback_policy: hrs_search::FallbackPolicy::Never,
        ..hrs_search::SearchConfig::default()
    };
    cfg.budgets.include_benchmarks = true;
    cfg.budgets.max_rules_per_pool = Some(6);
    cfg.metrics.e_warm = 24;
    cfg.metrics.experiment_a.conservative_eval_batch = 8;
    cfg.metrics.experiment_b.conservative_warmup_batches = 4;
    cfg.metrics.experiment_b.expanding_warmup_max_batches = 12;
    cfg.metrics.experiment_b.expanding_window_batches = 3;
    cfg.metrics.experiment_d.conservative_batches = 10;
    cfg.metrics.experiment_d.expanding_max_batches = 10;
    cfg.metrics.causal_drift.conservative_target_batch = 8;
    cfg.metrics.causal_drift.expanding_warmup_max_batches = 12;
    cfg.limits.e_hard = 500;
    cfg.limits.hub_min_edges = 1_000;
    fs::write(&cfg_path, cfg.to_pretty_json_lf().unwrap()).unwrap();

    // Run search with --threads 1 and --threads 4 and verify byte-for-byte determinism.
    for (threads, out_dir) in [("1", &out1), ("4", &out4)] {
        let status = Command::new(bin)
            .args([
                "search",
                "--track",
                "both",
                "--config",
                cfg_path.to_str().unwrap(),
                "--threads",
                threads,
                "--out-dir",
                out_dir.to_str().unwrap(),
                "--summary-json",
            ])
            .output()
            .expect("run hrs-cli search");
        assert!(
            status.status.success(),
            "hrs-cli search failed (threads={threads}): {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    for file in [
        "search_report.json",
        "rule_atlas.json",
        "leaderboard_conservative.csv",
        "leaderboard_bounded_expanding.csv",
    ] {
        let b1 = fs::read(out1.join(file)).unwrap();
        let b4 = fs::read(out4.join(file)).unwrap();
        assert_eq!(b1, b4, "file '{file}' differed between --threads 1 and 4");
        assert!(
            !b1.starts_with(b"\xef\xbb\xbf"),
            "file '{file}' must not have UTF-8 BOM"
        );
        assert!(
            !b1.contains(&b'\r'),
            "file '{file}' must use LF line endings only"
        );
        assert!(
            b1.ends_with(b"\n"),
            "file '{file}' must end with trailing LF"
        );
    }

    let atlas_raw = fs::read_to_string(out1.join("rule_atlas.json")).unwrap();
    let atlas_val: serde_json::Value = serde_json::from_str(&atlas_raw).unwrap();
    assert_eq!(atlas_val["schema_version"], "1.0.0");
    assert_eq!(
        atlas_val["metrics_config"]["causal_drift"]["control_seeds"][0],
        "0x0000000000000001"
    );

    // Confirm Rule Atlas loads seamlessly into hrs-observer with zero coupling to hrs-search.
    let entries = atlas_val["entries"].as_array().unwrap();
    if !entries.is_empty() {
        let validate_ok = Command::new(bin)
            .args([
                "validate",
                "--atlas",
                out1.join("rule_atlas.json").to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            validate_ok.status.success(),
            "validate --atlas failed: {}",
            String::from_utf8_lossy(&validate_ok.stderr)
        );

        let obs_doc = hrs_observer::RuleAtlasDocument::from_json_str(&atlas_raw)
            .expect("hrs-observer must parse hrs-search Rule Atlas JSON directly");
        assert_eq!(obs_doc.entries.len(), entries.len());
        assert!(obs_doc.entries.iter().all(|e| e.covers_reverse_dual));

        let mut session = hrs_observer::ObserverSession::new();
        session
            .import_json(
                hrs_observer::JsonImportKind::Auto,
                "phase-1.3-atlas",
                &atlas_raw,
            )
            .expect("ObserverSession auto-detect must import Rule Atlas");
        session
            .load_atlas_entry(0, false, false)
            .expect("ObserverSession must init R from entry 0");
        session
            .load_atlas_entry(0, true, true)
            .expect("ObserverSession must init R^rev+S^rev from entry 0");
    }

    // Reject incompatible schema major version in validate --atlas.
    fs::write(
        &bad_atlas_path,
        r#"{ "schema_version": "2.0.0", "entries": [] }"#,
    )
    .unwrap();
    let validate_bad = Command::new(bin)
        .args(["validate", "--atlas", bad_atlas_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!validate_bad.status.success());

    // Offline re-ranking via `hrs-cli export-atlas`.
    let custom_scoring = hrs_metrics::ScoringConfig {
        weight_active_balance: 0.1,
        weight_defect_persistence: 0.1,
        weight_light_cone_locality: 0.2,
        weight_manifold_geometry_bonus: 0.1,
        weight_causal_stability_bonus: 0.5,
        ..hrs_metrics::ScoringConfig::default()
    };
    fs::write(
        &custom_scoring_path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&custom_scoring).unwrap()
        ),
    )
    .unwrap();
    let export_out = Command::new(bin)
        .args([
            "export-atlas",
            "--report",
            out1.join("search_report.json").to_str().unwrap(),
            "--out",
            reexport_atlas_path.to_str().unwrap(),
            "--csv-dir",
            reexport_csv_dir.to_str().unwrap(),
            "--scoring-config",
            custom_scoring_path.to_str().unwrap(),
            "--top-k",
            "5",
        ])
        .output()
        .unwrap();
    assert!(
        export_out.status.success(),
        "export-atlas failed: {}",
        String::from_utf8_lossy(&export_out.stderr)
    );
    let re_raw = fs::read_to_string(&reexport_atlas_path).unwrap();
    assert!(re_raw.ends_with('\n') && !re_raw.contains('\r'));
    let re_val: serde_json::Value = serde_json::from_str(&re_raw).unwrap();
    assert_eq!(
        re_val["scoring_config"]["weight_causal_stability_bonus"],
        0.5
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn curated_v0_1_atlas_validates_and_loads_in_observer_with_reverse_dual() {
    let bin = env!("CARGO_BIN_EXE_hrs-cli");
    let atlas_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("examples/v0.1-curated-atlas.json");

    let bytes = fs::read(&atlas_path).expect("read examples/v0.1-curated-atlas.json");
    assert!(
        !bytes.starts_with(b"\xef\xbb\xbf"),
        "curated atlas must not contain UTF-8 BOM"
    );
    assert!(
        !bytes.contains(&b'\r'),
        "curated atlas must use LF line endings only"
    );
    assert!(
        bytes.ends_with(b"\n"),
        "curated atlas must end with trailing LF"
    );

    let raw = String::from_utf8(bytes).expect("curated atlas must be valid UTF-8");

    let validate = Command::new(bin)
        .args(["validate", "--atlas", atlas_path.to_str().unwrap()])
        .output()
        .expect("run hrs-cli validate --atlas");
    assert!(
        validate.status.success(),
        "validate --atlas failed: {}",
        String::from_utf8_lossy(&validate.stderr)
    );
    let val_out: serde_json::Value =
        serde_json::from_slice(&validate.stdout).expect("parse validate output JSON");
    assert_eq!(val_out["valid"], true);
    assert_eq!(val_out["atlas_entries"], 7);

    let search_atlas: hrs_search::SearchRuleAtlas =
        serde_json::from_str(&raw).expect("parse curated atlas as SearchRuleAtlas");
    assert_eq!(search_atlas.schema_version, "1.0.0");
    let ids: Vec<&str> = search_atlas
        .entries
        .iter()
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "exp-001-primary",
            "exp-002-primary",
            "exp-004-primary",
            "cons-001-primary",
            "cons-003-primary",
            "cons-068-primary",
            "cons-017-primary",
        ]
    );
    for entry in &search_atlas.entries {
        assert!(
            entry.covers_reverse_dual,
            "entry {} must cover R^rev",
            entry.id
        );
        assert_eq!(
            entry.pool_stage,
            hrs_search::PoolStage::Primary,
            "entry {} must come from primary discovery pool",
            entry.id
        );
        assert!(
            entry.recommended_seed.is_some(),
            "entry {} must include recommended_seed",
            entry.id
        );
    }

    let obs_doc = hrs_observer::RuleAtlasDocument::from_json_str(&raw)
        .expect("hrs-observer must parse curated Rule Atlas directly");
    assert_eq!(obs_doc.entries.len(), 7);

    let mut session = hrs_observer::ObserverSession::new();
    session
        .import_json(
            hrs_observer::JsonImportKind::Auto,
            "v0.1-curated-atlas.json",
            &raw,
        )
        .expect("ObserverSession auto-detect must import curated atlas");

    for idx in 0..7 {
        session
            .load_atlas_entry(idx, false, false)
            .expect("ObserverSession must init R from curated entry");
        session.step_once();

        session
            .load_atlas_entry(idx, true, true)
            .expect("ObserverSession must init R^rev+S^rev from curated entry");
        session.step_once();
    }
}
