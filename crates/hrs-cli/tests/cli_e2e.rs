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
