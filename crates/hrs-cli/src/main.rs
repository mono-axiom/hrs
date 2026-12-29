#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types)]

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use hrs_core::{
    DEFAULT_SLIDING_WINDOW_CAPACITY, EngineConfig, ExecutionMode, RatioU64, RetentionMode,
    RunSummary, SafetyLimits, Universe, UniverseSnapshot, UpdatePolicy,
};
use hrs_metrics::{MetricsConfig, TrackKind, diff_snapshots, run_experiment_suite};
use hrs_rules::{CompiledRule, CompiledSeedGraph, RuleSpec, SeedGraphSpec, parse_hex_u64};
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(name = "hrs-cli", version, about = "Headless CLI for mono-axiom/hrs")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate rule, seed graph, and/or universe snapshot JSON files.
    Validate(ValidateArgs),
    /// Initialize a universe from rule and seed JSON and run for a bounded number of steps.
    Run(RunArgs),
    /// Resume a universe from a saved snapshot JSON for additional steps.
    Resume(ResumeArgs),
    /// Run Experiments A-D, causal_drift_test, and Stage 2 scoring, emitting structured JSON.
    #[command(visible_alias = "experiments")]
    Probe(ProbeArgs),
    /// Compare two universe snapshots (FR-08 edge multiset symmetric diff and degree TVD).
    Diff(DiffArgs),
}

#[derive(Debug, Args)]
struct ValidateArgs {
    #[arg(long)]
    rule: Option<PathBuf>,
    #[arg(long)]
    seed: Option<PathBuf>,
    #[arg(long)]
    snapshot: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ModeArg {
    Batch,
    Single,
}

impl From<ModeArg> for ExecutionMode {
    fn from(value: ModeArg) -> Self {
        match value {
            ModeArg::Batch => Self::MaximalDisjointBatch,
            ModeArg::Single => Self::SingleEvent,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PolicyArg {
    OldestFirst,
    SeededRandom,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RetentionArg {
    MetricsOnly,
    SlidingWindow,
    Full,
}

#[derive(Debug, Args)]
struct RunArgs {
    #[arg(long)]
    rule: PathBuf,
    #[arg(long)]
    seed: PathBuf,
    #[arg(long, default_value_t = 0)]
    steps: u64,
    #[arg(long, value_enum, default_value_t = ModeArg::Batch)]
    mode: ModeArg,
    #[arg(long, value_enum, default_value_t = PolicyArg::OldestFirst)]
    policy: PolicyArg,
    #[arg(long, default_value = "0x0000000000000001")]
    rng_seed: String,
    #[arg(long, value_enum, default_value_t = RetentionArg::SlidingWindow)]
    retention: RetentionArg,
    #[arg(long, default_value_t = DEFAULT_SLIDING_WINDOW_CAPACITY)]
    window_size: u64,
    #[arg(long)]
    e_hard: Option<u64>,
    #[arg(long)]
    hub_min_edges: Option<u64>,
    #[arg(long)]
    max_hub_ratio_num: Option<u64>,
    #[arg(long)]
    max_hub_ratio_den: Option<u64>,
    #[arg(long)]
    max_backtrack_steps: Option<u64>,
    #[arg(long)]
    max_candidates: Option<u64>,
    #[arg(long)]
    max_full_event_log: Option<u64>,
    #[arg(long)]
    snapshot_out: Option<PathBuf>,
    #[arg(long)]
    include_history: bool,
    #[arg(long)]
    summary_json: bool,
}

#[derive(Debug, Args)]
struct ResumeArgs {
    #[arg(long)]
    snapshot: PathBuf,
    #[arg(long, default_value_t = 0)]
    steps: u64,
    #[arg(long, value_enum)]
    retention: Option<RetentionArg>,
    #[arg(long, default_value_t = DEFAULT_SLIDING_WINDOW_CAPACITY)]
    window_size: u64,
    #[arg(long)]
    snapshot_out: Option<PathBuf>,
    #[arg(long)]
    include_history: bool,
    #[arg(long)]
    summary_json: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TrackArg {
    Conservative,
    BoundedExpanding,
}

impl From<TrackArg> for TrackKind {
    fn from(value: TrackArg) -> Self {
        match value {
            TrackArg::Conservative => Self::Conservative,
            TrackArg::BoundedExpanding => Self::BoundedExpanding,
        }
    }
}

#[derive(Debug, Args)]
struct ProbeArgs {
    #[arg(long)]
    rule: PathBuf,
    #[arg(long)]
    seed: PathBuf,
    #[arg(long, value_enum)]
    track: TrackArg,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = RetentionArg::MetricsOnly)]
    retention: RetentionArg,
    #[arg(long, default_value_t = DEFAULT_SLIDING_WINDOW_CAPACITY)]
    window_size: u64,
    #[arg(long)]
    e_warm: Option<u64>,
    #[arg(long)]
    e_hard: Option<u64>,
    #[arg(long)]
    hub_min_edges: Option<u64>,
    #[arg(long)]
    max_hub_ratio_num: Option<u64>,
    #[arg(long)]
    max_hub_ratio_den: Option<u64>,
    #[arg(long)]
    max_backtrack_steps: Option<u64>,
    #[arg(long)]
    max_candidates: Option<u64>,
    #[arg(long)]
    max_full_event_log: Option<u64>,
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct DiffArgs {
    #[arg(long, alias = "a")]
    base: PathBuf,
    #[arg(long, alias = "b")]
    target: PathBuf,
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
struct ValidationOutput {
    valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed_edges: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed_nodes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_state_hash: Option<String>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match execute(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<(), String> {
    match cli.command {
        Commands::Validate(args) => cmd_validate(args),
        Commands::Run(args) => cmd_run(args),
        Commands::Resume(args) => cmd_resume(args),
        Commands::Probe(args) => cmd_probe(args),
        Commands::Diff(args) => cmd_diff(args),
    }
}

fn cmd_validate(args: ValidateArgs) -> Result<(), String> {
    if args.rule.is_none() && args.seed.is_none() && args.snapshot.is_none() {
        return Err("provide at least one of --rule, --seed, or --snapshot".to_owned());
    }

    let mut out = ValidationOutput {
        valid: true,
        rule_name: None,
        seed_edges: None,
        seed_nodes: None,
        snapshot_state_hash: None,
    };

    if let Some(path) = args.rule {
        let rule = load_rule(&path)?;
        out.rule_name = rule.spec().name.clone();
    }
    if let Some(path) = args.seed {
        let seed = load_seed(&path)?;
        out.seed_edges = Some(seed.edges().len() as u64);
        out.seed_nodes = Some(seed.nodes().len() as u64);
    }
    if let Some(path) = args.snapshot {
        let universe = load_snapshot_universe(&path, None)?;
        out.snapshot_state_hash = Some(hrs_rules::format_hex_u64(universe.view().state_hash()));
    }

    let text = to_pretty_json_lf(&out)?;
    print!("{text}");
    Ok(())
}

fn cmd_run(args: RunArgs) -> Result<(), String> {
    let rule = load_rule(&args.rule)?;
    let seed = load_seed(&args.seed)?;

    let update_policy = match args.policy {
        PolicyArg::OldestFirst => UpdatePolicy::OldestFirst,
        PolicyArg::SeededRandom => {
            let parsed_seed = parse_seed_u64(&args.rng_seed)?;
            UpdatePolicy::SeededRandom { seed: parsed_seed }
        }
    };

    let retention_mode = build_retention(args.retention, args.window_size);
    let limits = build_limits(
        args.e_hard,
        args.hub_min_edges,
        args.max_hub_ratio_num,
        args.max_hub_ratio_den,
        args.max_backtrack_steps,
        args.max_candidates,
        args.max_full_event_log,
    )?;

    let config = EngineConfig {
        execution_mode: args.mode.into(),
        update_policy,
        retention_mode,
        limits,
    };

    let mut universe = Universe::new(rule, &seed, config).map_err(|e| e.to_string())?;
    let summary = universe.run_steps(args.steps);
    finish_run(
        &universe,
        &summary,
        args.snapshot_out,
        args.include_history,
        args.summary_json,
    )
}

fn cmd_resume(args: ResumeArgs) -> Result<(), String> {
    let target_retention = args.retention.map(|r| build_retention(r, args.window_size));
    let mut universe = load_snapshot_universe(&args.snapshot, target_retention)?;
    let summary = universe.run_steps(args.steps);
    finish_run(
        &universe,
        &summary,
        args.snapshot_out,
        args.include_history,
        args.summary_json,
    )
}

fn cmd_probe(args: ProbeArgs) -> Result<(), String> {
    let rule = load_rule(&args.rule)?;
    let seed = load_seed(&args.seed)?;
    let track: TrackKind = args.track.into();
    let retention_mode = build_retention(args.retention, args.window_size);
    let limits = build_limits(
        args.e_hard,
        args.hub_min_edges,
        args.max_hub_ratio_num,
        args.max_hub_ratio_den,
        args.max_backtrack_steps,
        args.max_candidates,
        args.max_full_event_log,
    )?;
    let mut config = match args.config {
        Some(path) => load_metrics_config(&path)?,
        None => MetricsConfig::default(),
    };
    if let Some(e_warm) = args.e_warm {
        config.e_warm = e_warm;
    }

    let report = run_experiment_suite(&rule, &seed, track, limits, retention_mode, &config)
        .map_err(|e| e.to_string())?;
    let json = report.to_pretty_json_lf().map_err(|e| e.to_string())?;
    emit_json_lf(&json, args.out)
}

fn cmd_diff(args: DiffArgs) -> Result<(), String> {
    let base = load_snapshot(&args.base)?;
    let target = load_snapshot(&args.target)?;
    let report = diff_snapshots(&base, &target).map_err(|e| e.to_string())?;
    let json = report.to_pretty_json_lf().map_err(|e| e.to_string())?;
    emit_json_lf(&json, args.out)
}

fn finish_run(
    universe: &Universe,
    summary: &RunSummary,
    snapshot_out: Option<PathBuf>,
    include_history: bool,
    summary_json: bool,
) -> Result<(), String> {
    if let Some(path) = snapshot_out {
        let snapshot = universe.view().snapshot(include_history);
        let json = snapshot.to_pretty_json_lf().map_err(|e| e.to_string())?;
        fs::write(&path, json).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    }

    if summary_json {
        let json = to_pretty_json_lf(summary)?;
        print!("{json}");
    } else {
        println!(
            "status={:?} steps={}/{} events={} alive_edges={} nodes={}/{} max_deg={} max_depth={} total_events={} total_causal_edges={} state_hash={}",
            summary.status,
            summary.steps_executed,
            summary.steps_requested,
            summary.total_events_applied,
            summary.alive_edges,
            summary.active_nodes,
            summary.total_nodes,
            summary.max_total_degree,
            summary.causal_stats.max_causal_depth,
            summary.causal_stats.total_events,
            summary.causal_stats.total_causal_edges,
            hrs_rules::format_hex_u64(summary.state_hash),
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_limits(
    e_hard: Option<u64>,
    hub_min_edges: Option<u64>,
    max_hub_ratio_num: Option<u64>,
    max_hub_ratio_den: Option<u64>,
    max_backtrack_steps: Option<u64>,
    max_candidates: Option<u64>,
    max_full_event_log: Option<u64>,
) -> Result<SafetyLimits, String> {
    let mut limits = SafetyLimits::default();
    if let Some(v) = e_hard {
        limits.e_hard = v;
    }
    if let Some(v) = hub_min_edges {
        limits.hub_min_edges = v;
    }
    match (max_hub_ratio_num, max_hub_ratio_den) {
        (Some(num), Some(den)) => {
            limits.max_hub_ratio = RatioU64::new(num, den).map_err(|e| e.to_string())?;
        }
        (None, None) => {}
        _ => {
            return Err(
                "specify both --max-hub-ratio-num and --max-hub-ratio-den together".to_owned(),
            );
        }
    }
    if let Some(v) = max_backtrack_steps {
        limits.max_backtrack_steps = v;
    }
    if let Some(v) = max_candidates {
        limits.max_candidates_per_step = v;
    }
    if let Some(v) = max_full_event_log {
        limits.max_full_event_log = v;
    }
    Ok(limits)
}

fn build_retention(arg: RetentionArg, window_size: u64) -> RetentionMode {
    match arg {
        RetentionArg::MetricsOnly => RetentionMode::MetricsOnly,
        RetentionArg::SlidingWindow => RetentionMode::SlidingWindow {
            capacity: window_size,
        },
        RetentionArg::Full => RetentionMode::Full,
    }
}

fn parse_seed_u64(raw: &str) -> Result<u64, String> {
    if raw.starts_with("0x") || raw.starts_with("0X") {
        parse_hex_u64(raw)
    } else {
        raw.parse::<u64>()
            .map_err(|e| format!("invalid --rng-seed {raw:?}: {e}"))
    }
}

fn load_rule(path: &PathBuf) -> Result<CompiledRule, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    RuleSpec::from_json_str(&raw)
        .and_then(RuleSpec::validate)
        .map_err(|e| format!("invalid rule {}: {e}", path.display()))
}

fn load_seed(path: &PathBuf) -> Result<CompiledSeedGraph, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    SeedGraphSpec::from_json_str(&raw)
        .and_then(SeedGraphSpec::validate)
        .map_err(|e| format!("invalid seed {}: {e}", path.display()))
}

fn load_metrics_config(path: &PathBuf) -> Result<MetricsConfig, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    MetricsConfig::from_json_str(&raw)
        .map_err(|e| format!("invalid metrics config {}: {e}", path.display()))
}

fn load_snapshot(path: &PathBuf) -> Result<UniverseSnapshot, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    UniverseSnapshot::from_json_str(&raw)
        .map_err(|e| format!("invalid snapshot {}: {e}", path.display()))
}

fn load_snapshot_universe(
    path: &PathBuf,
    retention_override: Option<RetentionMode>,
) -> Result<Universe, String> {
    let snapshot = load_snapshot(path)?;
    match retention_override {
        Some(mode) => Universe::from_snapshot_with_retention(snapshot, mode),
        None => Universe::from_snapshot(snapshot),
    }
    .map_err(|e| format!("failed to load snapshot {}: {e}", path.display()))
}

fn emit_json_lf(json: &str, out_path: Option<PathBuf>) -> Result<(), String> {
    if let Some(path) = out_path {
        fs::write(&path, json).map_err(|e| format!("failed to write {}: {e}", path.display()))
    } else {
        print!("{json}");
        Ok(())
    }
}

fn to_pretty_json_lf<T: Serialize>(value: &T) -> Result<String, String> {
    let mut out = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}
