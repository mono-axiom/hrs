#![forbid(unsafe_code)]
#![deny(clippy::disallowed_types)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Args, Parser, Subcommand, ValueEnum};
use hrs_core::{
    DEFAULT_SLIDING_WINDOW_CAPACITY, EngineConfig, ExecutionMode, RatioU64, RetentionMode,
    RunSummary, SafetyLimits, Universe, UniverseSnapshot, UpdatePolicy,
};
use hrs_metrics::{MetricsConfig, ScoringConfig, TrackKind, diff_snapshots, run_experiment_suite};
use hrs_rules::{CompiledRule, CompiledSeedGraph, RuleSpec, SeedGraphSpec, parse_hex_u64};
use hrs_search::{
    FallbackPolicy, MultiSeedGatePolicy, SearchConfig, SearchProgressEvent, SearchReport,
    TrackSelection, rerank_and_export_atlas, run_search_with_progress, validate_rule_atlas_json,
};
use serde::Serialize;

#[derive(Debug, Parser)]
#[command(name = "hrs-cli", version, about = "Headless CLI for mono-axiom/hrs")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Validate rule, seed graph, universe snapshot, and/or Rule Atlas JSON files.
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
    /// Run Phase 1.3 dual-track automated rule search funnel and export CSV, report JSON, and Rule Atlas JSON.
    Search(SearchArgs),
    /// Re-rank a saved SearchReport offline and export an hrs-observer-compatible Rule Atlas (and optional CSVs).
    ExportAtlas(ExportAtlasArgs),
}

#[derive(Debug, Args)]
struct ValidateArgs {
    #[arg(long)]
    rule: Option<PathBuf>,
    #[arg(long)]
    seed: Option<PathBuf>,
    #[arg(long)]
    snapshot: Option<PathBuf>,
    #[arg(long)]
    atlas: Option<PathBuf>,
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SearchTrackArg {
    Both,
    Conservative,
    BoundedExpanding,
}

impl From<SearchTrackArg> for TrackSelection {
    fn from(value: SearchTrackArg) -> Self {
        match value {
            SearchTrackArg::Both => Self::Both,
            SearchTrackArg::Conservative => Self::Conservative,
            SearchTrackArg::BoundedExpanding => Self::BoundedExpanding,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FallbackPolicyArg {
    Auto,
    GlobalDeficitOnly,
    Always,
    Never,
}

impl From<FallbackPolicyArg> for FallbackPolicy {
    fn from(value: FallbackPolicyArg) -> Self {
        match value {
            FallbackPolicyArg::Auto => Self::Auto,
            FallbackPolicyArg::GlobalDeficitOnly => Self::GlobalDeficitOnly,
            FallbackPolicyArg::Always => Self::Always,
            FallbackPolicyArg::Never => Self::Never,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum MultiSeedGateArg {
    AnyApplicable,
    AllApplicable,
}

impl From<MultiSeedGateArg> for MultiSeedGatePolicy {
    fn from(value: MultiSeedGateArg) -> Self {
        match value {
            MultiSeedGateArg::AnyApplicable => Self::AnyApplicable,
            MultiSeedGateArg::AllApplicable => Self::AllApplicable,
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

#[derive(Debug, Args)]
struct SearchArgs {
    #[arg(long, value_enum, default_value_t = SearchTrackArg::Both)]
    track: SearchTrackArg,
    #[arg(long)]
    out_dir: PathBuf,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    metrics_config: Option<PathBuf>,
    #[arg(long)]
    threads: Option<usize>,
    #[arg(long)]
    top_k: Option<u64>,
    #[arg(long)]
    stage1_batches: Option<u64>,
    #[arg(long, value_enum)]
    fallback_policy: Option<FallbackPolicyArg>,
    #[arg(long, value_enum)]
    multi_seed_gate: Option<MultiSeedGateArg>,
    #[arg(long)]
    no_benchmarks: bool,
    #[arg(long)]
    max_rules_per_pool: Option<u64>,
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
    summary_json: bool,
}

#[derive(Debug, Args)]
struct ExportAtlasArgs {
    #[arg(long)]
    report: PathBuf,
    #[arg(long)]
    out: PathBuf,
    #[arg(long)]
    csv_dir: Option<PathBuf>,
    #[arg(long)]
    scoring_config: Option<PathBuf>,
    #[arg(long, default_value_t = 20)]
    top_k: u64,
    #[arg(long)]
    only_clc: bool,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    atlas_entries: Option<u64>,
}

#[derive(Debug, Serialize)]
struct SearchCliSummary {
    gate_met: bool,
    exhausted_all_pools: bool,
    combined_discovery_passing_count: u64,
    combined_total_passing_count: u64,
    conservative_discovery_passing_count: u64,
    bounded_expanding_discovery_passing_count: u64,
    atlas_entries: u64,
    threads: usize,
    out_dir: String,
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
        Commands::Search(args) => cmd_search(args),
        Commands::ExportAtlas(args) => cmd_export_atlas(args),
    }
}

fn cmd_validate(args: ValidateArgs) -> Result<(), String> {
    if args.rule.is_none() && args.seed.is_none() && args.snapshot.is_none() && args.atlas.is_none()
    {
        return Err("provide at least one of --rule, --seed, --snapshot, or --atlas".to_owned());
    }

    let mut out = ValidationOutput {
        valid: true,
        rule_name: None,
        seed_edges: None,
        seed_nodes: None,
        snapshot_state_hash: None,
        atlas_entries: None,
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
    if let Some(path) = args.atlas {
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        let summary = validate_rule_atlas_json(&raw)
            .map_err(|e| format!("invalid atlas {}: {e}", path.display()))?;
        if summary.empty_for_observer {
            return Err(format!(
                "atlas {} contains 0 entries (hrs-observer rejects empty atlases)",
                path.display()
            ));
        }
        out.atlas_entries = Some(summary.entry_count);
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
        SafetyLimits::default(),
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
        SafetyLimits::default(),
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

fn cmd_search(args: SearchArgs) -> Result<(), String> {
    let started = Instant::now();
    let mut config = match args.config {
        Some(path) => load_search_config(&path)?,
        None => SearchConfig::default(),
    };
    config.tracks = args.track.into();
    if let Some(path) = args.metrics_config {
        config.metrics = load_metrics_config(&path)?;
    }

    // Resolve default parallelism strictly inside hrs-cli; hrs-search takes explicit >= 1.
    let explicit_threads = match args.threads {
        Some(n) => n,
        None => std::thread::available_parallelism()
            .map(std::num::NonZeroUsize::get)
            .unwrap_or(1),
    };
    config.worker_threads = explicit_threads;

    if let Some(top_k) = args.top_k {
        config.top_k_per_track = top_k;
    }
    if let Some(batches) = args.stage1_batches {
        config.stage1_batches = batches;
    }
    if let Some(policy) = args.fallback_policy {
        config.fallback_policy = policy.into();
    }
    if let Some(gate) = args.multi_seed_gate {
        config.multi_seed_gate = gate.into();
    }
    if args.no_benchmarks {
        config.budgets.include_benchmarks = false;
    }
    if let Some(cap) = args.max_rules_per_pool {
        config.budgets.max_rules_per_pool = Some(cap);
    }
    if let Some(e_warm) = args.e_warm {
        config.metrics.e_warm = e_warm;
    }
    config.limits = build_limits(
        config.limits,
        args.e_hard,
        args.hub_min_edges,
        args.max_hub_ratio_num,
        args.max_hub_ratio_den,
        args.max_backtrack_steps,
        args.max_candidates,
        args.max_full_event_log,
    )?;

    let output = run_search_with_progress(&config, |ev| {
        let secs = started.elapsed().as_secs_f64();
        match ev {
            SearchProgressEvent::PoolEnumerated {
                track,
                pool_label,
                unique_candidates,
            } => eprintln!(
                "[{secs:7.2}s] [{track:?}] {pool_label}: enumerated {unique_candidates} unique candidates"
            ),
            SearchProgressEvent::PoolStage1Done {
                track,
                pool_label,
                advanced_to_stage2,
                seed_jobs_for_stage2,
            } => eprintln!(
                "[{secs:7.2}s] [{track:?}] {pool_label}: stage1 done ({advanced_to_stage2} rules, {seed_jobs_for_stage2} seed jobs -> stage2)"
            ),
            SearchProgressEvent::PoolStage2Done {
                track,
                pool_label,
                passed_hard_gates,
                causal_logic_candidates,
            } => eprintln!(
                "[{secs:7.2}s] [{track:?}] {pool_label}: stage2 done ({passed_hard_gates} passed, {causal_logic_candidates} CLC)"
            ),
        }
    })
    .map_err(|e| e.to_string())?;
    let elapsed = started.elapsed();

    fs::create_dir_all(&args.out_dir)
        .map_err(|e| format!("failed to create {}: {e}", args.out_dir.display()))?;

    let report_path = args.out_dir.join("search_report.json");
    let atlas_path = args.out_dir.join("rule_atlas.json");
    write_text_lf(
        &report_path,
        &output
            .report
            .to_pretty_json_lf()
            .map_err(|e| e.to_string())?,
    )?;
    write_text_lf(
        &atlas_path,
        &output
            .atlas
            .to_pretty_json_lf()
            .map_err(|e| e.to_string())?,
    )?;
    if let Some(ref csv) = output.conservative_csv {
        write_text_lf(&args.out_dir.join("leaderboard_conservative.csv"), csv)?;
    }
    if let Some(ref csv) = output.bounded_expanding_csv {
        write_text_lf(&args.out_dir.join("leaderboard_bounded_expanding.csv"), csv)?;
    }

    // Wall-clock timing is emitted strictly to stderr so deterministic output files stay pure.
    eprintln!(
        "hrs-cli search finished in {:.3}s (threads={}, gate_met={}, exhausted_all_pools={}, discovery_passing={}, total_passing={}, atlas_entries={})",
        elapsed.as_secs_f64(),
        config.worker_threads,
        output.report.exit_gate.gate_met,
        output.report.exit_gate.exhausted_all_pools,
        output.report.exit_gate.combined_discovery_passing_count,
        output.report.exit_gate.combined_total_passing_count,
        output.atlas.entries.len(),
    );

    if args.summary_json {
        let summary = SearchCliSummary {
            gate_met: output.report.exit_gate.gate_met,
            exhausted_all_pools: output.report.exit_gate.exhausted_all_pools,
            combined_discovery_passing_count: output
                .report
                .exit_gate
                .combined_discovery_passing_count,
            combined_total_passing_count: output.report.exit_gate.combined_total_passing_count,
            conservative_discovery_passing_count: output
                .report
                .exit_gate
                .conservative_discovery_passing_count,
            bounded_expanding_discovery_passing_count: output
                .report
                .exit_gate
                .bounded_expanding_discovery_passing_count,
            atlas_entries: output.atlas.entries.len() as u64,
            threads: config.worker_threads,
            out_dir: args.out_dir.display().to_string(),
        };
        print!("{}", to_pretty_json_lf(&summary)?);
    } else {
        println!(
            "gate_met={} exhausted={} discovery={}/{} total={} atlas_entries={} out_dir={}",
            output.report.exit_gate.gate_met,
            output.report.exit_gate.exhausted_all_pools,
            output.report.exit_gate.combined_discovery_passing_count,
            output.report.exit_gate.min_exit_candidates,
            output.report.exit_gate.combined_total_passing_count,
            output.atlas.entries.len(),
            args.out_dir.display(),
        );
    }

    Ok(())
}

fn cmd_export_atlas(args: ExportAtlasArgs) -> Result<(), String> {
    let raw_report = fs::read_to_string(&args.report)
        .map_err(|e| format!("failed to read {}: {e}", args.report.display()))?;
    let report = SearchReport::from_json_str(&raw_report)
        .map_err(|e| format!("invalid search report {}: {e}", args.report.display()))?;

    let scoring_override = match args.scoring_config {
        Some(path) => Some(load_scoring_config(&path)?),
        None => None,
    };

    let exported = rerank_and_export_atlas(
        &report,
        scoring_override.as_ref(),
        args.top_k,
        args.only_clc,
    )
    .map_err(|e| e.to_string())?;

    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    write_text_lf(
        &args.out,
        &exported
            .atlas
            .to_pretty_json_lf()
            .map_err(|e| e.to_string())?,
    )?;

    if let Some(csv_dir) = args.csv_dir {
        fs::create_dir_all(&csv_dir)
            .map_err(|e| format!("failed to create {}: {e}", csv_dir.display()))?;
        if let Some(ref csv) = exported.conservative_csv {
            write_text_lf(&csv_dir.join("leaderboard_conservative.csv"), csv)?;
        }
        if let Some(ref csv) = exported.bounded_expanding_csv {
            write_text_lf(&csv_dir.join("leaderboard_bounded_expanding.csv"), csv)?;
        }
    }

    println!(
        "exported {} atlas entries to {}",
        exported.atlas.entries.len(),
        args.out.display()
    );
    Ok(())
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
        write_text_lf(&path, &json)?;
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
    mut limits: SafetyLimits,
    e_hard: Option<u64>,
    hub_min_edges: Option<u64>,
    max_hub_ratio_num: Option<u64>,
    max_hub_ratio_den: Option<u64>,
    max_backtrack_steps: Option<u64>,
    max_candidates: Option<u64>,
    max_full_event_log: Option<u64>,
) -> Result<SafetyLimits, String> {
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

fn load_rule(path: &Path) -> Result<CompiledRule, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    RuleSpec::from_json_str(&raw)
        .and_then(RuleSpec::validate)
        .map_err(|e| format!("invalid rule {}: {e}", path.display()))
}

fn load_seed(path: &Path) -> Result<CompiledSeedGraph, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    SeedGraphSpec::from_json_str(&raw)
        .and_then(SeedGraphSpec::validate)
        .map_err(|e| format!("invalid seed {}: {e}", path.display()))
}

fn load_metrics_config(path: &Path) -> Result<MetricsConfig, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    MetricsConfig::from_json_str(&raw)
        .map_err(|e| format!("invalid metrics config {}: {e}", path.display()))
}

fn load_scoring_config(path: &Path) -> Result<ScoringConfig, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("invalid scoring config {}: {e}", path.display()))
}

fn load_search_config(path: &Path) -> Result<SearchConfig, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    SearchConfig::from_json_str(&raw)
        .map_err(|e| format!("invalid search config {}: {e}", path.display()))
}

fn load_snapshot(path: &Path) -> Result<UniverseSnapshot, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    UniverseSnapshot::from_json_str(&raw)
        .map_err(|e| format!("invalid snapshot {}: {e}", path.display()))
}

fn load_snapshot_universe(
    path: &Path,
    retention_override: Option<RetentionMode>,
) -> Result<Universe, String> {
    let snapshot = load_snapshot(path)?;
    match retention_override {
        Some(mode) => Universe::from_snapshot_with_retention(snapshot, mode),
        None => Universe::from_snapshot(snapshot),
    }
    .map_err(|e| format!("failed to load snapshot {}: {e}", path.display()))
}

fn write_text_lf(path: &Path, content: &str) -> Result<(), String> {
    fs::write(path, content).map_err(|e| format!("failed to write {}: {e}", path.display()))
}

fn emit_json_lf(json: &str, out_path: Option<PathBuf>) -> Result<(), String> {
    if let Some(path) = out_path {
        write_text_lf(&path, json)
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
