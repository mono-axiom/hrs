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
