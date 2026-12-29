use std::collections::BTreeSet;

use hrs_metrics::TrackKind;
use hrs_rules::SCHEMA_VERSION;

use crate::config::{FallbackPolicy, SearchConfig};
use crate::enumerate::{
    PoolEnumerationOutput, build_expanding_benchmark_2to4, enumerate_conservative_baseline_2to2,
    enumerate_conservative_fallback1a_non_injective,
    enumerate_conservative_fallback1b_rhs_multiedge, enumerate_conservative_fallback2_4to4,
    enumerate_conservative_primary_3to3, enumerate_expanding_fallback1_2to4,
    enumerate_expanding_fallback2_3to4, enumerate_expanding_primary_2to3,
};
use crate::error::SearchError;
use crate::report::{
    ExitGateSummary, PoolDiagnosticReport, SearchOutput, SearchReport, SeedSuiteReport,
    TrackSearchReport, build_rule_atlas, format_track_leaderboard_csv,
};
use crate::seeds::{
    StandardSeed, conservative_seed_suite, expanding_2edge_seed_suite, expanding_3edge_seed_suite,
};
use crate::stage1::run_stage1_pool;
use crate::stage2::{RankedRuleResult, run_stage2_pool, sort_and_assign_ranks};

/// Pure in-memory progress notification emitted between pipeline stages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchProgressEvent {
    PoolEnumerated {
        track: TrackKind,
        pool_label: String,
        unique_candidates: u64,
    },
    PoolStage1Done {
        track: TrackKind,
        pool_label: String,
        advanced_to_stage2: u64,
        seed_jobs_for_stage2: u64,
    },
    PoolStage2Done {
        track: TrackKind,
        pool_label: String,
        passed_hard_gates: u64,
        causal_logic_candidates: u64,
    },
}

struct TrackState {
    track: TrackKind,
    seen_keys: BTreeSet<String>,
    seed_suites: Vec<SeedSuiteReport>,
    pools_executed: Vec<PoolDiagnosticReport>,
    ranked_candidates: Vec<RankedRuleResult>,
    ran_fallback1: bool,
    ran_fallback2: bool,
}

impl TrackState {
    fn new(track: TrackKind) -> Self {
        Self {
            track,
            seen_keys: BTreeSet::new(),
            seed_suites: Vec::new(),
            pools_executed: Vec::new(),
            ranked_candidates: Vec::new(),
            ran_fallback1: false,
            ran_fallback2: false,
        }
    }

    fn discovery_passing_count(&self) -> u64 {
        self.ranked_candidates
            .iter()
            .filter(|r| r.pool_stage.is_discovery_pool())
            .count() as u64
    }

    fn execute_pool<F>(
        &mut self,
        seed_suite_label: &str,
        seeds: &[StandardSeed],
        enum_out: PoolEnumerationOutput,
        config: &SearchConfig,
        on_progress: &mut F,
    ) -> Result<(), SearchError>
    where
        F: FnMut(&SearchProgressEvent),
    {
        let pool_label = enum_out.summary.pool_label.clone();
        on_progress(&SearchProgressEvent::PoolEnumerated {
            track: self.track,
            pool_label: pool_label.clone(),
            unique_candidates: enum_out.summary.unique_emitted,
        });

        let (stage1, verdicts) = run_stage1_pool(&enum_out.candidates, seeds, self.track, config)?;
        let seed_jobs_for_stage2: u64 = verdicts
            .iter()
            .filter(|v| v.advances_to_stage2)
            .map(|v| v.passed_seeds)
            .sum();
        on_progress(&SearchProgressEvent::PoolStage1Done {
            track: self.track,
            pool_label: pool_label.clone(),
            advanced_to_stage2: stage1.rules_advanced_to_stage2,
            seed_jobs_for_stage2,
        });

        let (stage2, mut passed) = run_stage2_pool(&verdicts, seeds, self.track, config)?;
        on_progress(&SearchProgressEvent::PoolStage2Done {
            track: self.track,
            pool_label,
            passed_hard_gates: stage2.rules_passed_hard_gates,
            causal_logic_candidates: stage2.causal_logic_candidates,
        });

        self.ranked_candidates.append(&mut passed);
        sort_and_assign_ranks(&mut self.ranked_candidates);
        self.pools_executed.push(PoolDiagnosticReport {
            seed_suite_label: seed_suite_label.to_owned(),
            stage0: enum_out.summary,
            stage1,
            stage2,
        });
        Ok(())
    }

    fn finalize(mut self) -> TrackSearchReport {
        sort_and_assign_ranks(&mut self.ranked_candidates);
        let discovery_passing_count = self.discovery_passing_count();
        let control_passing_count = self
            .ranked_candidates
            .iter()
            .filter(|r| !r.pool_stage.is_discovery_pool())
            .count() as u64;
        let total_passing_count = self.ranked_candidates.len() as u64;
        let causal_logic_candidate_count = self
            .ranked_candidates
            .iter()
            .filter(|r| r.causal_logic_candidate)
            .count() as u64;

        TrackSearchReport {
            track: self.track,
            seed_suites: self.seed_suites,
            pools_executed: self.pools_executed,
            ran_fallback1: self.ran_fallback1,
            ran_fallback2: self.ran_fallback2,
            discovery_passing_count,
            control_passing_count,
            total_passing_count,
            causal_logic_candidate_count,
            ranked_candidates: self.ranked_candidates,
        }
    }
}

/// Runs the complete dual-track Phase 1.3 three-layer rule discovery funnel
/// with explicit fallback escalation and truthful exhaustion reporting.
pub fn run_search(config: &SearchConfig) -> Result<SearchOutput, SearchError> {
    run_search_with_progress(config, |_| {})
}

/// Runs [`run_search`] while emitting pure stage-boundary [`SearchProgressEvent`] callbacks.
pub fn run_search_with_progress<F>(
    config: &SearchConfig,
    mut on_progress: F,
) -> Result<SearchOutput, SearchError>
where
    F: FnMut(&SearchProgressEvent),
{
    config.validate()?;

    let cons_seeds = conservative_seed_suite();
    let exp_2edge_seeds = expanding_2edge_seed_suite();
    let exp_3edge_seeds = expanding_3edge_seed_suite();

    let mut cons = config.tracks.includes_conservative().then(|| {
        let mut st = TrackState::new(TrackKind::Conservative);
        st.seed_suites.push(SeedSuiteReport {
            label: "conservative_standard".to_owned(),
            seeds: cons_seeds.iter().map(|s| s.meta.clone()).collect(),
        });
        st
    });
    let mut exp = config.tracks.includes_expanding().then(|| {
        let mut st = TrackState::new(TrackKind::BoundedExpanding);
        st.seed_suites.push(SeedSuiteReport {
            label: "expanding_minimal_2edge".to_owned(),
            seeds: exp_2edge_seeds.iter().map(|s| s.meta.clone()).collect(),
        });
        st
    });

    // Phase A: Benchmark/baseline controls + primary pools.
    if let Some(ref mut st) = cons {
        if config.budgets.include_benchmarks {
            let base = enumerate_conservative_baseline_2to2(config, &mut st.seen_keys)?;
            st.execute_pool(
                "conservative_standard",
                &cons_seeds,
                base,
                config,
                &mut on_progress,
            )?;
        }
        let primary = enumerate_conservative_primary_3to3(config, &mut st.seen_keys)?;
        st.execute_pool(
            "conservative_standard",
            &cons_seeds,
            primary,
            config,
            &mut on_progress,
        )?;
    }

    if let Some(ref mut st) = exp {
        if config.budgets.include_benchmarks {
            let bench = build_expanding_benchmark_2to4(&mut st.seen_keys)?;
            st.execute_pool(
                "expanding_minimal_2edge",
                &exp_2edge_seeds,
                bench,
                config,
                &mut on_progress,
            )?;
        }
        let primary = enumerate_expanding_primary_2to3(config, &mut st.seen_keys)?;
        st.execute_pool(
            "expanding_minimal_2edge",
            &exp_2edge_seeds,
            primary,
            config,
            &mut on_progress,
        )?;
    }

    // Phase B: Fallback1 escalation.
    let combined_after_primary = combined_discovery_count(cons.as_ref(), exp.as_ref());
    let run_cons_fb1 = cons.as_ref().is_some_and(|st| {
        should_escalate(
            config.fallback_policy,
            combined_after_primary,
            st.discovery_passing_count(),
            config.min_exit_candidates,
        )
    });
    let run_exp_fb1 = exp.as_ref().is_some_and(|st| {
        should_escalate(
            config.fallback_policy,
            combined_after_primary,
            st.discovery_passing_count(),
            config.min_exit_candidates,
        )
    });

    if run_cons_fb1 && let Some(ref mut st) = cons {
        st.ran_fallback1 = true;
        let fb1a = enumerate_conservative_fallback1a_non_injective(config, &mut st.seen_keys)?;
        st.execute_pool(
            "conservative_standard",
            &cons_seeds,
            fb1a,
            config,
            &mut on_progress,
        )?;
        let fb1b = enumerate_conservative_fallback1b_rhs_multiedge(config, &mut st.seen_keys)?;
        st.execute_pool(
            "conservative_standard",
            &cons_seeds,
            fb1b,
            config,
            &mut on_progress,
        )?;
    }

    if run_exp_fb1 && let Some(ref mut st) = exp {
        st.ran_fallback1 = true;
        let fb1 = enumerate_expanding_fallback1_2to4(config, &mut st.seen_keys)?;
        st.execute_pool(
            "expanding_minimal_2edge",
            &exp_2edge_seeds,
            fb1,
            config,
            &mut on_progress,
        )?;
    }

    // Phase C: Fallback2 escalation.
    let combined_after_fb1 = combined_discovery_count(cons.as_ref(), exp.as_ref());
    let run_cons_fb2 = cons.as_ref().is_some_and(|st| {
        should_escalate(
            config.fallback_policy,
            combined_after_fb1,
            st.discovery_passing_count(),
            config.min_exit_candidates,
        )
    });
    let run_exp_fb2 = exp.as_ref().is_some_and(|st| {
        should_escalate(
            config.fallback_policy,
            combined_after_fb1,
            st.discovery_passing_count(),
            config.min_exit_candidates,
        )
    });

    if run_cons_fb2 && let Some(ref mut st) = cons {
        st.ran_fallback2 = true;
        let fb2 = enumerate_conservative_fallback2_4to4(config, &mut st.seen_keys)?;
        st.execute_pool(
            "conservative_standard",
            &cons_seeds,
            fb2,
            config,
            &mut on_progress,
        )?;
    }

    if run_exp_fb2 && let Some(ref mut st) = exp {
        st.ran_fallback2 = true;
        st.seed_suites.push(SeedSuiteReport {
            label: "expanding_minimal_3edge".to_owned(),
            seeds: exp_3edge_seeds.iter().map(|s| s.meta.clone()).collect(),
        });
        let fb2 = enumerate_expanding_fallback2_3to4(config, &mut st.seen_keys)?;
        st.execute_pool(
            "expanding_minimal_3edge",
            &exp_3edge_seeds,
            fb2,
            config,
            &mut on_progress,
        )?;
    }

    let cons_report = cons.map(TrackState::finalize);
    let exp_report = exp.map(TrackState::finalize);

    let cons_disc = cons_report
        .as_ref()
        .map_or(0, |r| r.discovery_passing_count);
    let exp_disc = exp_report.as_ref().map_or(0, |r| r.discovery_passing_count);
    let combined_disc = cons_disc.saturating_add(exp_disc);

    let cons_total = cons_report.as_ref().map_or(0, |r| r.total_passing_count);
    let exp_total = exp_report.as_ref().map_or(0, |r| r.total_passing_count);
    let combined_total = cons_total.saturating_add(exp_total);

    let all_requested_exhausted = cons_report.as_ref().is_none_or(|r| r.ran_fallback2)
        && exp_report.as_ref().is_none_or(|r| r.ran_fallback2);
    let gate_met = combined_disc >= config.min_exit_candidates;
    let exhausted_all_pools = !gate_met && all_requested_exhausted;
    let exhaustion_notice = if gate_met {
        None
    } else if exhausted_all_pools {
        Some(format!(
            "All primary and fallback pools exhausted with {combined_disc} discovery candidate(s) passing hard gates (< min_exit_candidates={}). Thresholds were NOT loosened; review elimination distributions manually.",
            config.min_exit_candidates
        ))
    } else {
        Some(format!(
            "Search ended with {combined_disc} discovery candidate(s) passing hard gates (< min_exit_candidates={}) under fallback_policy={:?}. Thresholds were NOT loosened.",
            config.min_exit_candidates, config.fallback_policy
        ))
    };

    let exit_gate = ExitGateSummary {
        min_exit_candidates: config.min_exit_candidates,
        conservative_discovery_passing_count: cons_disc,
        bounded_expanding_discovery_passing_count: exp_disc,
        combined_discovery_passing_count: combined_disc,
        conservative_total_passing_count: cons_total,
        bounded_expanding_total_passing_count: exp_total,
        combined_total_passing_count: combined_total,
        gate_met,
        exhausted_all_pools,
        exhaustion_notice,
    };

    let report = SearchReport {
        schema_version: SCHEMA_VERSION.to_owned(),
        generated_by: "hrs-search v0.1.0".to_owned(),
        config: config.clone(),
        conservative: cons_report,
        bounded_expanding: exp_report,
        exit_gate,
    };

    let cons_slice = report
        .conservative
        .as_ref()
        .map(|r| r.ranked_candidates.as_slice());
    let exp_slice = report
        .bounded_expanding
        .as_ref()
        .map(|r| r.ranked_candidates.as_slice());

    let atlas = build_rule_atlas(
        &report,
        cons_slice.unwrap_or(&[]),
        exp_slice.unwrap_or(&[]),
        config.top_k_per_track,
        false,
        None,
    );
    let conservative_csv = match cons_slice {
        Some(rules) => Some(format_track_leaderboard_csv(rules)?),
        None => None,
    };
    let bounded_expanding_csv = match exp_slice {
        Some(rules) => Some(format_track_leaderboard_csv(rules)?),
        None => None,
    };

    Ok(SearchOutput {
        report,
        atlas,
        conservative_csv,
        bounded_expanding_csv,
    })
}

fn combined_discovery_count(cons: Option<&TrackState>, exp: Option<&TrackState>) -> u64 {
    cons.map_or(0, TrackState::discovery_passing_count)
        .saturating_add(exp.map_or(0, TrackState::discovery_passing_count))
}

fn should_escalate(
    policy: FallbackPolicy,
    combined_discovery_passing: u64,
    track_discovery_passing: u64,
    min_exit_candidates: u64,
) -> bool {
    match policy {
        FallbackPolicy::Never => false,
        FallbackPolicy::Always => true,
        FallbackPolicy::GlobalDeficitOnly => combined_discovery_passing < min_exit_candidates,
        FallbackPolicy::Auto => {
            combined_discovery_passing < min_exit_candidates || track_discovery_passing == 0
        }
    }
}
