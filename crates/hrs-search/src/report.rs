use hrs_core::SafetyLimits;
use hrs_metrics::{MetricsConfig, ScoringConfig, TrackKind};
use hrs_rules::schema::validate_schema_version;
use hrs_rules::{CompiledRule, CompiledSeedGraph, RuleSpec, SCHEMA_VERSION, SeedGraphSpec};
use serde::{Deserialize, Serialize};

use crate::config::{PoolStage, SearchConfig};
use crate::error::{SearchError, ensure_finite, norm_zero};
use crate::seeds::SeedMetadata;
use crate::stage1::PoolStage1Summary;
use crate::stage2::{
    PoolStage2Summary, RankedRuleResult, RawMetricAggregates, SeedEvalSummary, SubScoreAggregates,
    recompute_ranked_rule_scores, sort_and_assign_ranks,
};

/// Complete Stage 0–2 diagnostic summary for one signature pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolDiagnosticReport {
    pub seed_suite_label: String,
    pub stage0: crate::enumerate::PoolStage0Summary,
    pub stage1: PoolStage1Summary,
    pub stage2: PoolStage2Summary,
}

/// Complete diagnostic report and ranked candidates for a single evaluation track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackSearchReport {
    pub track: TrackKind,
    pub seed_suites: Vec<SeedSuiteReport>,
    pub pools_executed: Vec<PoolDiagnosticReport>,
    pub ran_fallback1: bool,
    pub ran_fallback2: bool,
    pub discovery_passing_count: u64,
    pub control_passing_count: u64,
    pub total_passing_count: u64,
    pub causal_logic_candidate_count: u64,
    /// Strictly sorted by `(total_score_stats.mean desc, canonical_rule_key asc)`.
    pub ranked_candidates: Vec<RankedRuleResult>,
}

/// Seed suite metadata echoed into reports for reverse-closure auditability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedSuiteReport {
    pub label: String,
    pub seeds: Vec<SeedMetadata>,
}

/// Phase 1.3 exit-gate and exhaustion summary (`verification-thresholds-scoring` §7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitGateSummary {
    pub min_exit_candidates: u64,
    pub conservative_discovery_passing_count: u64,
    pub bounded_expanding_discovery_passing_count: u64,
    pub combined_discovery_passing_count: u64,
    pub conservative_total_passing_count: u64,
    pub bounded_expanding_total_passing_count: u64,
    pub combined_total_passing_count: u64,
    pub gate_met: bool,
    pub exhausted_all_pools: bool,
    pub exhaustion_notice: Option<String>,
}

/// Complete auditable JSON search report (`NFR-05`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchReport {
    pub schema_version: String,
    pub generated_by: String,
    #[serde(serialize_with = "serialize_config_without_worker_threads")]
    pub config: SearchConfig,
    pub conservative: Option<TrackSearchReport>,
    pub bounded_expanding: Option<TrackSearchReport>,
    pub exit_gate: ExitGateSummary,
}

fn serialize_config_without_worker_threads<S>(
    config: &SearchConfig,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    let mut value = serde_json::to_value(config).map_err(serde::ser::Error::custom)?;
    if let Some(obj) = value.as_object_mut() {
        obj.remove("worker_threads");
    }
    value.serialize(serializer)
}

impl SearchReport {
    /// Parses a saved `SearchReport` JSON and verifies SemVer major compatibility.
    pub fn from_json_str(json: &str) -> Result<Self, SearchError> {
        let report: Self =
            serde_json::from_str(json).map_err(|e| SearchError::Json(e.to_string()))?;
        validate_schema_version(&report.schema_version)?;
        Ok(report)
    }

    /// Serializes this report as pretty UTF-8 JSON with trailing LF.
    pub fn to_pretty_json_lf(&self) -> Result<String, SearchError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|e| SearchError::Json(e.to_string()))?;
        out.push('\n');
        Ok(out)
    }
}

/// Rule Atlas entry strictly compatible with `hrs_observer::RuleAtlasEntry` while
/// embedding full Phase 1.3 auditable scoring/raw metrics for offline re-ranking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchRuleAtlasEntry {
    pub id: String,
    pub name: Option<String>,
    pub track: TrackKind,
    pub rule: RuleSpec,
    pub covers_reverse_dual: bool,
    pub causal_logic_candidate: bool,
    pub total_score: Option<f64>,
    pub recommended_seed: Option<SeedGraphSpec>,
    pub notes: Option<String>,

    // Additive Phase 1.3 audit metadata (safely ignored by hrs-observer).
    pub rank: u64,
    pub pool_stage: PoolStage,
    pub pool_label: String,
    pub lhs_shape_id: String,
    pub canonical_rule_key: String,
    pub applicable_seed_count: u64,
    pub passed_seed_count: u64,
    pub no_initial_match_seed_count: u64,
    pub causal_logic_seed_count: u64,
    pub causal_logic_seeds: Vec<String>,
    pub total_score_stats: crate::stage2::AggregateStats,
    pub sub_scores: SubScoreAggregates,
    pub raw_metrics: RawMetricAggregates,
    pub per_seed_summaries: Vec<SeedEvalSummary>,
}

/// Rule Atlas JSON document strictly compatible with `hrs_observer::RuleAtlasDocument`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchRuleAtlas {
    pub schema_version: String,
    pub generated_by: Option<String>,
    pub notes: Option<String>,
    pub scoring_config: ScoringConfig,
    pub metrics_config: MetricsConfig,
    pub limits: SafetyLimits,
    pub entries: Vec<SearchRuleAtlasEntry>,
}

impl SearchRuleAtlas {
    /// Serializes this atlas as pretty UTF-8 JSON with trailing LF.
    pub fn to_pretty_json_lf(&self) -> Result<String, SearchError> {
        let mut out =
            serde_json::to_string_pretty(self).map_err(|e| SearchError::Json(e.to_string()))?;
        out.push('\n');
        Ok(out)
    }
}

/// Minimal validator view accepting both `hrs-observer` minimal atlases and `hrs-search` atlases.
#[derive(Debug, Clone, Deserialize)]
struct GenericAtlasDocument {
    schema_version: String,
    entries: Vec<GenericAtlasEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct GenericAtlasEntry {
    id: String,
    rule: RuleSpec,
    #[serde(default)]
    total_score: Option<f64>,
    #[serde(default)]
    recommended_seed: Option<SeedGraphSpec>,
}

/// Summary returned by [`validate_rule_atlas_json`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlasValidationSummary {
    pub entry_count: u64,
    pub empty_for_observer: bool,
}

/// Strictly validates any Rule Atlas JSON (checking SemVer major == 1, every embedded
/// rule, every optional recommended seed, and finiteness of `total_score`).
pub fn validate_rule_atlas_json(json: &str) -> Result<AtlasValidationSummary, SearchError> {
    let doc: GenericAtlasDocument =
        serde_json::from_str(json).map_err(|e| SearchError::Json(e.to_string()))?;
    validate_schema_version(&doc.schema_version)?;

    for entry in &doc.entries {
        CompiledRule::try_from(entry.rule.clone()).map_err(|e| {
            SearchError::InvalidAtlas(format!("entry '{}' invalid rule: {e}", entry.id))
        })?;
        if let Some(ref seed) = entry.recommended_seed {
            CompiledSeedGraph::try_from(seed.clone()).map_err(|e| {
                SearchError::InvalidAtlas(format!("entry '{}' invalid seed: {e}", entry.id))
            })?;
        }
        if let Some(score) = entry.total_score {
            let _ = ensure_finite(score, &format!("entries[{}].total_score", entry.id))?;
        }
    }

    Ok(AtlasValidationSummary {
        entry_count: doc.entries.len() as u64,
        empty_for_observer: doc.entries.is_empty(),
    })
}

/// Combined outputs produced by [`crate::run_search`].
#[derive(Debug, Clone)]
pub struct SearchOutput {
    pub report: SearchReport,
    pub atlas: SearchRuleAtlas,
    pub conservative_csv: Option<String>,
    pub bounded_expanding_csv: Option<String>,
}

/// Combined outputs produced by offline [`rerank_and_export_atlas`].
#[derive(Debug, Clone)]
pub struct OfflineExportOutput {
    pub atlas: SearchRuleAtlas,
    pub conservative_csv: Option<String>,
    pub bounded_expanding_csv: Option<String>,
}

const CSV_HEADER: &str = "rank,track,rule_id,canonical_rule_key,pool_stage,covers_reverse_dual,injective,lhs_edges,rhs_edges,new_vars,applicable_seeds,passed_seeds,total_score_mean,total_score_min,total_score_median,active_balance_score,defect_persistence_score,light_cone_locality_score,manifold_geometry_bonus,causal_stability_bonus,raw_active_saturation_mean,raw_longest_defect_life_mean,raw_stable_defect_count_mean,raw_covered_ratio_end_mean,raw_mean_front_speed_mean,raw_d_eff_mean,raw_r_squared_mean,raw_lcc_ratio_mean,raw_tvd_mean,raw_active_node_ratio_mean,causal_logic_candidate,recommended_seed";

/// Renders a single track's leaderboard as deterministic UTF-8 LF CSV.
///
/// Tracks are ALWAYS exported to separate files (never mixed). When Experiment A had
/// `< 3` valid radii (`None`), `raw_d_eff_mean` and `raw_r_squared_mean` emit empty
/// fields `""` (never `0.0` or `NaN`).
pub fn format_track_leaderboard_csv(rules: &[RankedRuleResult]) -> Result<String, SearchError> {
    let mut out = String::from(CSV_HEADER);
    out.push('\n');

    for r in rules {
        let track_str = match r.track {
            TrackKind::Conservative => "conservative",
            TrackKind::BoundedExpanding => "bounded_expanding",
        };
        let fields = [
            r.rank.to_string(),
            track_str.to_owned(),
            r.rule_id.clone(),
            r.canonical_rule_key.clone(),
            r.pool_stage.as_str().to_owned(),
            r.covers_reverse_dual.to_string(),
            r.rule.injective.to_string(),
            r.rule.lhs.len().to_string(),
            r.rule.rhs.len().to_string(),
            r.rule.new_vars.len().to_string(),
            r.applicable_seed_count.to_string(),
            r.passed_seed_count.to_string(),
            fmt_f64(r.total_score_stats.mean, "csv.total_score_mean")?,
            fmt_f64(r.total_score_stats.min, "csv.total_score_min")?,
            fmt_f64(r.total_score_stats.median, "csv.total_score_median")?,
            fmt_f64(r.sub_scores.active_balance.mean, "csv.active_balance_score")?,
            fmt_f64(
                r.sub_scores.defect_persistence.mean,
                "csv.defect_persistence_score",
            )?,
            fmt_f64(
                r.sub_scores.light_cone_locality.mean,
                "csv.light_cone_locality_score",
            )?,
            fmt_f64(
                r.sub_scores.manifold_geometry_bonus.mean,
                "csv.manifold_geometry_bonus",
            )?,
            fmt_f64(
                r.sub_scores.causal_stability_bonus.mean,
                "csv.causal_stability_bonus",
            )?,
            fmt_f64(
                r.raw_metrics.mean_active_saturation.mean,
                "csv.raw_active_saturation_mean",
            )?,
            fmt_f64(
                r.raw_metrics.longest_defect_life.mean,
                "csv.raw_longest_defect_life_mean",
            )?,
            fmt_f64(
                r.raw_metrics.stable_defect_count.mean,
                "csv.raw_stable_defect_count_mean",
            )?,
            fmt_f64(
                r.raw_metrics.covered_ratio_end.mean,
                "csv.raw_covered_ratio_end_mean",
            )?,
            fmt_f64(
                r.raw_metrics.mean_front_speed.mean,
                "csv.raw_mean_front_speed_mean",
            )?,
            fmt_opt_f64(r.raw_metrics.d_eff.mean, "csv.raw_d_eff_mean")?,
            fmt_opt_f64(r.raw_metrics.r_squared.mean, "csv.raw_r_squared_mean")?,
            fmt_f64(r.raw_metrics.lcc_ratio.mean, "csv.raw_lcc_ratio_mean")?,
            fmt_f64(r.raw_metrics.tvd_mean.mean, "csv.raw_tvd_mean")?,
            fmt_f64(
                r.raw_metrics.final_active_node_ratio.mean,
                "csv.raw_active_node_ratio_mean",
            )?,
            r.causal_logic_candidate.to_string(),
            r.recommended_seed_name.clone(),
        ];

        for (idx, field) in fields.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape(field));
        }
        out.push('\n');
    }

    Ok(out)
}

/// Builds a `SearchRuleAtlas` selecting up to `top_k_per_track` rules from each track
/// (conservative first, then bounded-expanding, never mixed inside a track ranking).
#[must_use]
pub fn build_rule_atlas(
    report: &SearchReport,
    conservative_rules: &[RankedRuleResult],
    expanding_rules: &[RankedRuleResult],
    top_k_per_track: u64,
    only_clc: bool,
    scoring_override: Option<&ScoringConfig>,
) -> SearchRuleAtlas {
    let mut entries = Vec::new();
    let limit = top_k_per_track as usize;

    for r in conservative_rules
        .iter()
        .filter(|r| !only_clc || r.causal_logic_candidate)
        .take(limit)
    {
        entries.push(to_atlas_entry(r));
    }
    for r in expanding_rules
        .iter()
        .filter(|r| !only_clc || r.causal_logic_candidate)
        .take(limit)
    {
        entries.push(to_atlas_entry(r));
    }

    let scoring_config = scoring_override
        .cloned()
        .unwrap_or_else(|| report.config.metrics.scoring.clone());

    SearchRuleAtlas {
        schema_version: SCHEMA_VERSION.to_owned(),
        generated_by: Some("hrs-search v0.1.0".to_owned()),
        notes: Some(
            "Each representative entry covers its full-edge reverse dual R^rev (covers_reverse_dual=true). Self-dual conservative seeds (torus-12x12, chorded-ring-120) guarantee topological coverage only under Oldest-First, not bit-exact EdgeId-order equivalence."
                .to_owned(),
        ),
        scoring_config,
        metrics_config: report.config.metrics.clone(),
        limits: report.config.limits,
        entries,
    }
}

/// Re-ranks a saved [`SearchReport`] offline (optionally with overridden [`ScoringConfig`])
/// and re-exports an `hrs-observer`-compatible Rule Atlas plus separate track CSVs.
pub fn rerank_and_export_atlas(
    report: &SearchReport,
    scoring_override: Option<&ScoringConfig>,
    top_k_per_track: u64,
    only_clc: bool,
) -> Result<OfflineExportOutput, SearchError> {
    validate_schema_version(&report.schema_version)?;
    if top_k_per_track == 0 {
        return Err(SearchError::InvalidConfig(
            "top_k_per_track must be >= 1".to_owned(),
        ));
    }
    if let Some(scoring) = scoring_override {
        let mut temp_metrics = report.config.metrics.clone();
        temp_metrics.scoring = scoring.clone();
        temp_metrics.validate(&report.config.limits, TrackKind::Conservative)?;
    }

    let cons_rules = match report.conservative.as_ref() {
        Some(track) => {
            let mut list = Vec::with_capacity(track.ranked_candidates.len());
            for r in &track.ranked_candidates {
                let updated = match scoring_override {
                    Some(cfg) => recompute_ranked_rule_scores(r, cfg)?,
                    None => r.clone(),
                };
                list.push(updated);
            }
            sort_and_assign_ranks(&mut list);
            Some(list)
        }
        None => None,
    };

    let exp_rules = match report.bounded_expanding.as_ref() {
        Some(track) => {
            let mut list = Vec::with_capacity(track.ranked_candidates.len());
            for r in &track.ranked_candidates {
                let updated = match scoring_override {
                    Some(cfg) => recompute_ranked_rule_scores(r, cfg)?,
                    None => r.clone(),
                };
                list.push(updated);
            }
            sort_and_assign_ranks(&mut list);
            Some(list)
        }
        None => None,
    };

    let atlas = build_rule_atlas(
        report,
        cons_rules.as_deref().unwrap_or(&[]),
        exp_rules.as_deref().unwrap_or(&[]),
        top_k_per_track,
        only_clc,
        scoring_override,
    );
    let conservative_csv = match cons_rules.as_deref() {
        Some(rules) => Some(format_track_leaderboard_csv(rules)?),
        None => None,
    };
    let bounded_expanding_csv = match exp_rules.as_deref() {
        Some(rules) => Some(format_track_leaderboard_csv(rules)?),
        None => None,
    };

    Ok(OfflineExportOutput {
        atlas,
        conservative_csv,
        bounded_expanding_csv,
    })
}

fn to_atlas_entry(r: &RankedRuleResult) -> SearchRuleAtlasEntry {
    let notes = format!(
        "pool={} ({}) | passed={}/{} applicable | covers R^rev | recommended_seed={}",
        r.pool_label,
        r.pool_stage.as_str(),
        r.passed_seed_count,
        r.applicable_seed_count,
        r.recommended_seed_name
    );
    let track_tag = match r.track {
        TrackKind::Conservative => "cons",
        TrackKind::BoundedExpanding => "exp",
    };
    let entry_id = format!("{track_tag}-{:03}-{}", r.rank, r.pool_stage.as_str());

    SearchRuleAtlasEntry {
        id: entry_id,
        name: Some(r.name.clone()),
        track: r.track,
        rule: r.rule.clone(),
        covers_reverse_dual: true,
        causal_logic_candidate: r.causal_logic_candidate,
        total_score: Some(r.total_score_stats.mean),
        recommended_seed: Some(r.recommended_seed.clone()),
        notes: Some(notes),
        rank: r.rank,
        pool_stage: r.pool_stage,
        pool_label: r.pool_label.clone(),
        lhs_shape_id: r.lhs_shape_id.clone(),
        canonical_rule_key: r.canonical_rule_key.clone(),
        applicable_seed_count: r.applicable_seed_count,
        passed_seed_count: r.passed_seed_count,
        no_initial_match_seed_count: r.no_initial_match_seed_count,
        causal_logic_seed_count: r.causal_logic_seed_count,
        causal_logic_seeds: r.causal_logic_seeds.clone(),
        total_score_stats: r.total_score_stats,
        sub_scores: r.sub_scores,
        raw_metrics: r.raw_metrics,
        per_seed_summaries: r.per_seed_summaries.clone(),
    }
}

fn fmt_f64(value: f64, field: &str) -> Result<String, SearchError> {
    let finite = ensure_finite(value, field)?;
    Ok(format!("{:.6}", norm_zero(finite)))
}

fn fmt_opt_f64(value: Option<f64>, field: &str) -> Result<String, SearchError> {
    match value {
        Some(v) => fmt_f64(v, field),
        None => Ok(String::new()),
    }
}

fn csv_escape(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_owned()
    }
}
