use hrs_core::{
    DEFAULT_SLIDING_WINDOW_CAPACITY, EngineConfig, ExecutionMode, RetentionMode, SafetyLimits,
    StepStatus, Universe, UniverseSnapshot, UniverseView, UpdatePolicy,
};
use hrs_metrics::{
    DefectCluster, ExperimentAConfig, ExperimentAReport, ExperimentCConfig, GraphMetricsSummary,
    TrackKind, basic_graph_metrics, detect_defect_clusters, run_experiment_a,
};
use hrs_rules::{CompiledRule, CompiledSeedGraph, EdgeId, EventId, RuleSpec, SeedGraphSpec};

use crate::atlas::{
    RuleAtlasDocument, infer_track_from_rule, reverse_dual_rule, reverse_dual_seed,
};
use crate::dag::{DagFocusConfig, DagFocusModel, ExternalPerturbationHint};
use crate::fork::{ForkEntryError, ForkSandbox, ForkViewMode};
use crate::layout::LayoutEngine2D;
use crate::presets::{builtin_sample_atlas, default_preset, find_preset};

/// Severity classification for UI status banners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
    Info,
    Warning,
    Error,
}

/// Visible feedback banner surfaced to the user (never silently swallows actions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBanner {
    pub kind: BannerKind,
    pub message: String,
}

/// Identifies which universe replica a panel, probe result, or selection refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UniverseSource {
    Main,
    PreForkMain,
    ForkBaseline,
    ForkPerturbed,
}

impl UniverseSource {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Main => "Main",
            Self::PreForkMain => "Pre-fork Main",
            Self::ForkBaseline => "Fork Baseline",
            Self::ForkPerturbed => "Fork Perturbed",
        }
    }
}

/// Provenance metadata recording which universe replica and step an on-demand probe measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeOrigin {
    pub source: UniverseSource,
    pub step: u64,
    pub fork_step: Option<u64>,
}

impl ProbeOrigin {
    #[must_use]
    pub fn badge(self) -> String {
        match self.fork_step {
            Some(fs) => format!(
                "{}, step {} (fork step {fs})",
                self.source.label(),
                self.step
            ),
            None => format!("{}, step {}", self.source.label(), self.step),
        }
    }
}

/// Explicit JSON import target override.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonImportKind {
    Auto,
    Rule,
    Seed,
    Snapshot,
    Atlas,
}

/// Headless controller owning the observer universe, fork sandbox, layouts, and playback state.
///
/// Layout, DAG, and metrics read strictly through [`hrs_core::UniverseView`] (`INV-05`).
pub struct ObserverSession {
    pub universe: Universe,
    pub rule_spec: RuleSpec,
    pub seed_spec: Option<SeedGraphSpec>,
    pub track: TrackKind,
    pub active_preset_id: Option<String>,
    pub execution_mode: ExecutionMode,
    pub update_policy: UpdatePolicy,
    pub retention_mode: RetentionMode,
    pub limits: SafetyLimits,
    pub playing: bool,
    pub steps_per_sec: f32,
    step_accumulator: f64,
    pub layout: LayoutEngine2D,
    pub fork: Option<ForkSandbox>,
    pub atlas: RuleAtlasDocument,
    pub metrics_cache: GraphMetricsSummary,
    pub last_exp_a: Option<ExperimentAReport>,
    pub last_exp_a_origin: Option<ProbeOrigin>,
    pub last_defects: Vec<DefectCluster>,
    pub last_defects_origin: Option<ProbeOrigin>,
    pub show_defects: bool,
    pub show_edge_ids: bool,
    pub show_provenance_colors: bool,
    pub sync_side_by_side_cameras: bool,
    pub selected_edge: Option<EdgeId>,
    pub selected_edge_source: Option<UniverseSource>,
    pub selected_event: Option<EventId>,
    pub status_banner: Option<StatusBanner>,
    pub dag_config: DagFocusConfig,
    metrics_cache_step: u64,
    metrics_dirty: bool,
    metrics_frame_counter: u64,
}

impl Default for ObserverSession {
    fn default() -> Self {
        Self::new()
    }
}

impl ObserverSession {
    /// Creates a new observer session initialized with the built-in `2->4` benchmark preset
    /// and default `SlidingWindow(10,000)` causal retention.
    #[must_use]
    pub fn new() -> Self {
        let preset = default_preset();
        let compiled_rule = preset
            .rule
            .clone()
            .validate()
            .expect("built-in default rule must be valid");
        let compiled_seed = preset
            .seed
            .clone()
            .validate()
            .expect("built-in default seed must be valid");

        let config = EngineConfig {
            execution_mode: ExecutionMode::MaximalDisjointBatch,
            update_policy: UpdatePolicy::OldestFirst,
            retention_mode: RetentionMode::SlidingWindow {
                capacity: DEFAULT_SLIDING_WINDOW_CAPACITY,
            },
            limits: SafetyLimits::default(),
        };
        let universe =
            Universe::new(compiled_rule, &compiled_seed, config).expect("valid default universe");
        let metrics_cache_step = universe.view().step_count();
        let metrics_cache = basic_graph_metrics(universe.view());
        let mut layout = LayoutEngine2D::new();
        layout.sync_from_view(universe.view());

        Self {
            universe,
            rule_spec: preset.rule,
            seed_spec: Some(preset.seed),
            track: preset.track,
            active_preset_id: Some(preset.id.to_owned()),
            execution_mode: config.execution_mode,
            update_policy: config.update_policy,
            retention_mode: config.retention_mode,
            limits: config.limits,
            playing: false,
            steps_per_sec: 4.0,
            step_accumulator: 0.0,
            layout,
            fork: None,
            atlas: builtin_sample_atlas(),
            metrics_cache,
            last_exp_a: None,
            last_exp_a_origin: None,
            last_defects: Vec::new(),
            last_defects_origin: None,
            show_defects: false,
            show_edge_ids: false,
            show_provenance_colors: true,
            sync_side_by_side_cameras: true,
            selected_edge: None,
            selected_edge_source: None,
            selected_event: None,
            status_banner: Some(StatusBanner {
                kind: BannerKind::Info,
                message: "Loaded 2->4 Benchmark. Press Play/Step, or pause & click any edge to Fork & Flip.".to_owned(),
            }),
            dag_config: DagFocusConfig::default(),
            metrics_cache_step,
            metrics_dirty: false,
            metrics_frame_counter: 0,
        }
    }

    /// Single authoritative read-only telemetry view (`INV-05`).
    ///
    /// Returns `fork.baseline.view()` while inside Fork & Flip mode, and
    /// `self.universe.view()` otherwise.
    #[must_use]
    pub fn telemetry_view(&self) -> UniverseView<'_> {
        match self.fork.as_ref() {
            Some(fork) => fork.baseline.view(),
            None => self.universe.view(),
        }
    }

    /// Identifies which universe replica [`Self::telemetry_view`] currently exposes.
    #[must_use]
    pub fn telemetry_source(&self) -> UniverseSource {
        if self.fork.is_some() {
            UniverseSource::ForkBaseline
        } else {
            UniverseSource::Main
        }
    }

    /// Explicit panel title for the read-only telemetry inspector.
    #[must_use]
    pub fn telemetry_panel_title(&self) -> String {
        match self.fork.as_ref() {
            Some(fork) => format!(
                "Universe Telemetry — Fork Baseline (fork step {})",
                fork.fork_step()
            ),
            None => "Universe Telemetry (Read-Only)".to_owned(),
        }
    }

    /// Step count of the universe state reflected by [`Self::metrics_cache`].
    #[must_use]
    pub fn metrics_cache_step(&self) -> u64 {
        self.metrics_cache_step
    }

    /// Returns `true` when [`Self::metrics_cache`] lags behind [`Self::telemetry_view`].
    #[must_use]
    pub fn metrics_is_stale(&self) -> bool {
        self.metrics_dirty || self.metrics_cache_step != self.telemetry_view().step_count()
    }

    /// Immediately synchronizes [`Self::metrics_cache`] against [`Self::telemetry_view`].
    pub fn sync_metrics_now(&mut self) {
        self.refresh_metrics_if_needed(true);
    }

    /// Updates continuous playback state; pausing immediately flushes throttled metrics.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        if !playing {
            self.step_accumulator = 0.0;
            self.refresh_metrics_if_needed(true);
        }
    }

    /// Identifies which universe replica the causal DAG focus view and selected event refer to.
    #[must_use]
    pub fn dag_source(&self) -> UniverseSource {
        if self.fork.is_some() {
            UniverseSource::ForkPerturbed
        } else {
            UniverseSource::Main
        }
    }

    /// Read-only view backing the causal DAG focus view, selected event, and cross-highlights.
    #[must_use]
    pub fn dag_view(&self) -> UniverseView<'_> {
        match self.fork.as_ref() {
            Some(fork) => fork.perturbed.view(),
            None => self.universe.view(),
        }
    }

    /// Returns the source label and read-only view backing [`Self::selected_edge`].
    #[must_use]
    pub fn selected_edge_view(&self) -> (UniverseSource, UniverseView<'_>) {
        match self.fork.as_ref() {
            Some(fork) => match self.selected_edge_source {
                Some(UniverseSource::ForkPerturbed) => {
                    (UniverseSource::ForkPerturbed, fork.perturbed.view())
                }
                Some(UniverseSource::PreForkMain) => {
                    (UniverseSource::PreForkMain, self.universe.view())
                }
                _ => (UniverseSource::ForkBaseline, fork.baseline.view()),
            },
            None => (UniverseSource::Main, self.universe.view()),
        }
    }

    /// Loads a built-in preset by id, exiting any fork and creating a fresh universe at step 0.
    pub fn load_preset(&mut self, id: &str) -> Result<(), String> {
        let preset = find_preset(id).ok_or_else(|| format!("unknown preset '{id}'"))?;
        self.init_fresh_universe(
            preset.rule,
            preset.seed,
            Some(preset.track),
            Some(preset.id.to_owned()),
            format!("Loaded preset '{}'.", preset.label),
        )
    }

    /// Resets the current rule and seed graph to step 0 (exits any fork).
    ///
    /// If the current session was loaded from a snapshot without an initial seed,
    /// reports an error banner rather than silently fabricating a seed.
    pub fn reset(&mut self) -> Result<(), String> {
        let Some(seed) = self.seed_spec.clone() else {
            let msg = "Loaded from snapshot without original seed graph; import a seed or preset to reset.".to_owned();
            self.set_banner(BannerKind::Warning, msg.clone());
            return Err(msg);
        };
        let rule = self.rule_spec.clone();
        let track = Some(self.track);
        let preset_id = self.active_preset_id.clone();
        self.init_fresh_universe(
            rule,
            seed,
            track,
            preset_id,
            "Reset universe to step 0.".to_owned(),
        )
    }

    /// Re-initializes a **fresh** universe from step 0 using the reverse-dual rule `R^rev`
    /// (and optionally the order-preserving reverse-dual seed `S^rev`).
    ///
    /// Never hot-swaps rules into a running universe (`observer-projection-sandbox`).
    pub fn reinit_with_reverse_dual(&mut self, also_reverse_seed: bool) -> Result<(), String> {
        let seed = self.seed_spec.clone().ok_or_else(|| {
            let msg =
                "Cannot re-init R^rev without an initial seed graph (load a seed or preset first)."
                    .to_owned();
            self.set_banner(BannerKind::Warning, msg.clone());
            msg
        })?;
        let rev_rule = reverse_dual_rule(&self.rule_spec).map_err(|e| {
            let msg = format!("Failed to construct R^rev: {e}");
            self.set_banner(BannerKind::Error, msg.clone());
            msg
        })?;
        let next_seed = if also_reverse_seed {
            reverse_dual_seed(&seed).map_err(|e| {
                let msg = format!("Failed to construct S^rev: {e}");
                self.set_banner(BannerKind::Error, msg.clone());
                msg
            })?
        } else {
            seed
        };

        let label = if also_reverse_seed {
            "Re-initialized fresh universe at step 0 with R^rev + S^rev (order-preserving)."
        } else {
            "Re-initialized fresh universe at step 0 with R^rev (kept current seed)."
        };
        self.init_fresh_universe(
            rev_rule,
            next_seed,
            Some(self.track),
            None,
            label.to_owned(),
        )
    }

    /// Initializes a fresh universe from a Rule Atlas entry (optionally reversing `R` and/or `S`).
    pub fn load_atlas_entry(
        &mut self,
        index: usize,
        reverse_rule: bool,
        reverse_seed: bool,
    ) -> Result<(), String> {
        let entry = self
            .atlas
            .entries
            .get(index)
            .cloned()
            .ok_or_else(|| format!("atlas entry index {index} out of bounds"))?;
        let base_seed = entry
            .recommended_seed
            .or_else(|| self.seed_spec.clone())
            .ok_or_else(|| {
                format!(
                    "atlas entry '{}' has no recommended_seed and no current seed exists",
                    entry.id
                )
            })?;
        let rule = if reverse_rule {
            reverse_dual_rule(&entry.rule).map_err(|e| e.to_string())?
        } else {
            entry.rule
        };
        let seed = if reverse_seed {
            reverse_dual_seed(&base_seed).map_err(|e| e.to_string())?
        } else {
            base_seed
        };

        let suffix = match (reverse_rule, reverse_seed) {
            (false, false) => "R",
            (true, false) => "R^rev",
            (true, true) => "R^rev + S^rev",
            (false, true) => "R + S^rev",
        };
        let msg = format!(
            "Initialized Atlas entry '{}' with {suffix} from step 0.",
            entry.id
        );
        self.init_fresh_universe(rule, seed, Some(entry.track), None, msg)
    }

    /// Imports JSON content using explicit or auto-detected schema kind.
    pub fn import_json(
        &mut self,
        kind: JsonImportKind,
        name: &str,
        json: &str,
    ) -> Result<(), String> {
        let detected = match kind {
            JsonImportKind::Auto => detect_json_kind(json),
            other => other,
        };

        match detected {
            JsonImportKind::Atlas => {
                let doc = RuleAtlasDocument::from_json_str(json).map_err(|e| e.to_string())?;
                let count = doc.entries.len();
                self.atlas = doc;
                self.set_banner(
                    BannerKind::Info,
                    format!(
                        "Loaded Rule Atlas '{name}' ({count} entries). Select an entry to init."
                    ),
                );
                Ok(())
            }
            JsonImportKind::Snapshot => {
                let snap = UniverseSnapshot::from_json_str(json).map_err(|e| e.to_string())?;
                let retention = snap.retention_mode;
                let exec_mode = snap.execution_mode;
                let policy = snap.update_policy;
                let limits = snap.limits;
                let rule_spec = snap.rule.clone();
                let universe = Universe::from_snapshot_with_retention(snap, retention)
                    .map_err(|e| e.to_string())?;
                let inferred_track = infer_track_from_rule(universe.view().rule());

                self.fork = None;
                self.playing = false;
                self.step_accumulator = 0.0;
                self.universe = universe;
                self.rule_spec = rule_spec;
                self.seed_spec = None;
                self.track = inferred_track;
                self.active_preset_id = None;
                self.execution_mode = exec_mode;
                self.update_policy = policy;
                self.retention_mode = retention;
                self.limits = limits;
                self.selected_edge = None;
                self.selected_edge_source = None;
                self.selected_event = None;
                self.dag_config.selected_event = None;
                self.last_exp_a = None;
                self.last_exp_a_origin = None;
                self.last_defects.clear();
                self.last_defects_origin = None;
                self.layout.reset();
                self.layout.sync_from_view(self.universe.view());
                self.refresh_metrics_if_needed(true);
                self.set_banner(
                    BannerKind::Info,
                    format!(
                        "Loaded snapshot '{name}' (step {}, hash {}).",
                        self.universe.view().step_count(),
                        hrs_rules::format_hex_u64(self.universe.view().state_hash())
                    ),
                );
                Ok(())
            }
            JsonImportKind::Rule => {
                let spec = RuleSpec::from_json_str(json).map_err(|e| e.to_string())?;
                let compiled = spec.clone().validate().map_err(|e| e.to_string())?;
                let seed = self.seed_spec.clone().ok_or_else(|| {
                    "No seed graph available; import a seed JSON or preset before loading a standalone rule.".to_owned()
                })?;
                let track = infer_track_from_rule(&compiled);
                self.init_fresh_universe(
                    spec,
                    seed,
                    Some(track),
                    None,
                    format!("Loaded rule '{name}' and initialized fresh universe from step 0."),
                )
            }
            JsonImportKind::Seed => {
                let spec = SeedGraphSpec::from_json_str(json).map_err(|e| e.to_string())?;
                spec.clone().validate().map_err(|e| e.to_string())?;
                let rule = self.rule_spec.clone();
                let track = Some(self.track);
                self.init_fresh_universe(
                    rule,
                    spec,
                    track,
                    None,
                    format!("Loaded seed '{name}' and initialized fresh universe from step 0."),
                )
            }
            JsonImportKind::Auto => Err(format!(
                "Could not identify JSON format for '{name}' (expected Rule, Seed, Snapshot, or Rule Atlas)."
            )),
        }
    }

    /// Changes execution mode (`MaximalDisjointBatch` vs `SingleEvent`).
    ///
    /// Locked while inside Fork & Flip mode so both replicas stay synchronized.
    pub fn set_execution_mode(&mut self, mode: ExecutionMode) -> Result<(), String> {
        if self.fork.is_some() {
            let msg = "Execution mode is locked while in Fork & Flip sandbox.".to_owned();
            self.set_banner(BannerKind::Warning, msg.clone());
            return Err(msg);
        }
        self.execution_mode = mode;
        // Recreate EngineConfig on current universe? No — hrs-core encapsulates config.
        // We apply the chosen stepping method cleanly via step_batch() / step_single_event().
        self.set_banner(BannerKind::Info, format!("Stepping mode set to {mode:?}."));
        Ok(())
    }

    /// Advances either the active Fork Sandbox (both replicas) or the main universe by 1 step
    /// and immediately refreshes cached telemetry metrics.
    pub fn step_once(&mut self) {
        self.advance_one_step();
        self.refresh_metrics_if_needed(true);
        self.refresh_defects_if_enabled();
    }

    /// Advances up to `count` steps, stopping early on any non-`Active` status, then
    /// refreshes cached telemetry metrics once.
    pub fn step_n(&mut self, count: u64) {
        for _ in 0..count {
            if let Some(fork) = self.fork.as_ref() {
                if fork.halted {
                    break;
                }
            } else if self.universe.view().last_status() != StepStatus::Active {
                break;
            }
            if !self.advance_one_step() {
                break;
            }
        }
        self.refresh_metrics_if_needed(true);
        self.refresh_defects_if_enabled();
    }

    /// Advances continuous playback based on frame delta time in seconds.
    pub fn tick_playback(&mut self, dt_seconds: f64) {
        if self.playing && dt_seconds.is_finite() && dt_seconds > 0.0 {
            let clamped_dt = dt_seconds.min(0.25);
            let rate = f64::from(self.steps_per_sec.clamp(0.25, 120.0));
            self.step_accumulator += clamped_dt * rate;
            let mut executed = 0_u32;
            while self.step_accumulator >= 1.0 && executed < 8 && self.playing {
                self.step_accumulator -= 1.0;
                if !self.advance_one_step() {
                    break;
                }
                executed += 1;
            }
            if executed > 0 {
                self.refresh_defects_if_enabled();
            }
            if !self.playing {
                self.step_accumulator = 0.0;
                self.refresh_metrics_if_needed(true);
            }
        }
    }

    /// Runs one frame of read-only observer layout relaxation and throttled metric updates.
    pub fn tick_visuals(&mut self) {
        if let Some(fork) = self.fork.as_mut() {
            fork.relax_layouts();
        } else {
            self.layout.relax_step(self.universe.view());
        }
        self.metrics_frame_counter = self.metrics_frame_counter.saturating_add(1);
        self.refresh_metrics_if_needed(false);
    }

    /// Handles clicking an edge using the current telemetry source.
    pub fn handle_edge_click(&mut self, edge_id: EdgeId) -> Result<(), ForkEntryError> {
        self.handle_edge_click_with_source(edge_id, self.telemetry_source())
    }

    /// Handles clicking an edge originating from the specified `source` replica.
    pub fn handle_edge_click_with_source(
        &mut self,
        edge_id: EdgeId,
        source: UniverseSource,
    ) -> Result<(), ForkEntryError> {
        self.selected_edge = Some(edge_id);
        if self.fork.is_some() {
            let effective_source = match source {
                UniverseSource::ForkPerturbed => UniverseSource::ForkPerturbed,
                UniverseSource::PreForkMain => UniverseSource::PreForkMain,
                UniverseSource::Main | UniverseSource::ForkBaseline => UniverseSource::ForkBaseline,
            };
            self.selected_edge_source = Some(effective_source);
            self.set_banner(
                BannerKind::Info,
                format!(
                    "Selected edge e{edge_id} [{}] while inspecting Fork sandbox.",
                    effective_source.label()
                ),
            );
            return Ok(());
        }
        if self.playing {
            self.selected_edge_source = Some(UniverseSource::Main);
            self.set_banner(
                BannerKind::Warning,
                "Pause simulation before clicking an edge to Fork & Flip.".to_owned(),
            );
            return Err(ForkEntryError::NotPaused);
        }

        match ForkSandbox::enter(
            &self.universe,
            &self.layout,
            edge_id,
            self.execution_mode,
            self.track,
        ) {
            Ok(sandbox) => {
                let msg = format!(
                    "Entered Fork & Flip: flipped e{edge_id} ({} -> {}) to e{} ({} -> {}, depth {}, ExternalPerturbation).",
                    sandbox.original_endpoints[0],
                    sandbox.original_endpoints[1],
                    sandbox.flipped_edge_id,
                    sandbox.flipped_endpoints[0],
                    sandbox.flipped_endpoints[1],
                    sandbox.inherited_birth_depth
                );
                self.selected_edge_source = Some(UniverseSource::ForkBaseline);
                self.fork = Some(sandbox);
                self.playing = false;
                self.step_accumulator = 0.0;
                self.last_exp_a = None;
                self.last_exp_a_origin = None;
                self.last_defects.clear();
                self.last_defects_origin = None;
                self.refresh_metrics_if_needed(true);
                if self.show_defects {
                    self.refresh_defects_if_enabled();
                }
                self.set_banner(BannerKind::Info, msg);
                Ok(())
            }
            Err(err) => {
                self.selected_edge_source = Some(UniverseSource::Main);
                let kind = match err {
                    ForkEntryError::SelfLoopNoOp { .. } | ForkEntryError::NotPaused => {
                        BannerKind::Warning
                    }
                    _ => BannerKind::Error,
                };
                self.set_banner(kind, err.to_string());
                Err(err)
            }
        }
    }

    /// Switches Fork view mode, enforcing expanding-track isolation.
    pub fn set_fork_view_mode(&mut self, requested: ForkViewMode) -> Option<ForkViewMode> {
        let fork = self.fork.as_mut()?;
        let effective = fork.set_view_mode(requested);
        if effective != requested {
            self.set_banner(
                BannerKind::Warning,
                "Raw NodeId overlay is forbidden on expanding/diverged forks; switched to Shared Highlight (Isolated)."
                    .to_owned(),
            );
        }
        Some(effective)
    }

    /// Exits Fork mode and restores the exact pre-fork frozen universe snapshot and layout.
    pub fn exit_fork(&mut self) -> Result<(), String> {
        let Some(sandbox) = self.fork.take() else {
            return Ok(());
        };
        let (restored, restored_layout) = sandbox
            .exit_and_restore()
            .map_err(|e| format!("Failed to restore frozen snapshot: {e}"))?;
        let restored_hash = hrs_rules::format_hex_u64(restored.view().state_hash());
        self.universe = restored;
        self.layout = restored_layout;
        self.playing = false;
        self.step_accumulator = 0.0;
        self.last_exp_a = None;
        self.last_exp_a_origin = None;
        if self.selected_edge_source == Some(UniverseSource::ForkPerturbed)
            || self
                .selected_edge
                .is_some_and(|eid| self.universe.view().edge(eid).is_none())
        {
            self.selected_edge = None;
            self.selected_edge_source = None;
        } else if self.selected_edge.is_some() {
            self.selected_edge_source = Some(UniverseSource::Main);
        } else {
            self.selected_edge_source = None;
        }
        if self
            .selected_event
            .is_some_and(|ev| self.universe.view().history().event(ev).is_none())
        {
            self.selected_event = None;
            self.dag_config.selected_event = None;
            self.dag_config.use_neighborhood = false;
        }
        self.last_defects.clear();
        self.last_defects_origin = None;
        self.refresh_metrics_if_needed(true);
        if self.show_defects {
            self.refresh_defects_if_enabled();
        }
        self.set_banner(
            BannerKind::Info,
            format!("Exited Fork & restored frozen snapshot (hash {restored_hash})."),
        );
        Ok(())
    }

    /// Builds the current causal DAG focus slice strictly read-only (`INV-05`).
    #[must_use]
    pub fn build_dag_model(&self) -> DagFocusModel {
        let mut cfg = self.dag_config.clone();
        cfg.selected_event = self.selected_event;
        if let Some(fork) = self.fork.as_ref() {
            cfg.external_perturbation = Some(ExternalPerturbationHint {
                edge_id: fork.flipped_edge_id,
                birth_depth: fork.inherited_birth_depth,
                endpoints: fork.flipped_endpoints,
            });
        }
        DagFocusModel::build(self.dag_view(), &cfg)
    }

    /// Exports the main universe snapshot JSON.
    pub fn export_main_snapshot_json(&self, include_history: bool) -> Result<String, String> {
        self.universe
            .view()
            .snapshot(include_history)
            .to_pretty_json_lf()
            .map_err(|e| e.to_string())
    }

    /// Exports the active Fork Diff Summary JSON.
    pub fn export_fork_diff_json(&self) -> Result<String, String> {
        let fork = self
            .fork
            .as_ref()
            .ok_or_else(|| "Not currently in Fork & Flip mode.".to_owned())?;
        fork.export_diff_report().to_pretty_json_lf()
    }

    /// Exports the active Fork Baseline replica snapshot JSON (for `hrs-cli diff`).
    pub fn export_fork_baseline_snapshot_json(
        &self,
        include_history: bool,
    ) -> Result<String, String> {
        let fork = self
            .fork
            .as_ref()
            .ok_or_else(|| "Not currently in Fork & Flip mode.".to_owned())?;
        fork.export_baseline_snapshot(include_history)
            .to_pretty_json_lf()
            .map_err(|e| e.to_string())
    }

    /// Exports the active Fork Perturbed replica snapshot JSON (for `hrs-cli diff`).
    pub fn export_fork_perturbed_snapshot_json(
        &self,
        include_history: bool,
    ) -> Result<String, String> {
        let fork = self
            .fork
            .as_ref()
            .ok_or_else(|| "Not currently in Fork & Flip mode.".to_owned())?;
        fork.export_perturbed_snapshot(include_history)
            .to_pretty_json_lf()
            .map_err(|e| e.to_string())
    }

    /// Runs Experiment A (effective dimension) read-only on [`Self::telemetry_view`].
    pub fn run_experiment_a_now(&mut self) {
        let origin = self.telemetry_probe_origin();
        let report = run_experiment_a(self.telemetry_view(), &ExperimentAConfig::default());
        let summary = match (report.d_eff, report.r_squared) {
            (Some(d), Some(r2)) => {
                format!("Exp A [{}]: d_eff={d:.3}, R^2={r2:.3}", origin.badge())
            }
            _ => format!(
                "Exp A [{}]: insufficient radii ({} valid points)",
                origin.badge(),
                report.valid_radii_count
            ),
        };
        self.last_exp_a = Some(report);
        self.last_exp_a_origin = Some(origin);
        self.set_banner(BannerKind::Info, summary);
    }

    /// Runs Experiment C local defect detection read-only on [`Self::telemetry_view`].
    pub fn run_defect_detection_now(&mut self) {
        let origin = self.telemetry_probe_origin();
        let defects = detect_defect_clusters(self.telemetry_view(), &ExperimentCConfig::default());
        let count = defects.len();
        self.last_defects = defects;
        self.last_defects_origin = Some(origin);
        self.show_defects = true;
        self.set_banner(
            BannerKind::Info,
            format!(
                "Exp C [{}]: detected {count} local defect cluster(s).",
                origin.badge()
            ),
        );
    }

    /// Sets a status banner message.
    pub fn set_banner(&mut self, kind: BannerKind, message: String) {
        self.status_banner = Some(StatusBanner { kind, message });
    }

    fn advance_one_step(&mut self) -> bool {
        if let Some(fork) = self.fork.as_mut() {
            if fork.halted {
                self.playing = false;
                if let Some(summary) = fork.halt_summary.clone() {
                    self.set_banner(BannerKind::Warning, summary);
                }
                return false;
            }
            fork.step_both();
            if fork.halted {
                self.playing = false;
                let msg = fork
                    .halt_summary
                    .clone()
                    .unwrap_or_else(|| "Fork replica halted.".to_owned());
                self.set_banner(BannerKind::Warning, msg);
            }
            self.metrics_dirty = true;
            return true;
        }

        if self.universe.view().last_status() != StepStatus::Active {
            self.playing = false;
            return false;
        }

        let outcome = match self.execution_mode {
            ExecutionMode::MaximalDisjointBatch => self.universe.step_batch(),
            ExecutionMode::SingleEvent => self.universe.step_single_event(),
        };
        self.metrics_dirty = true;
        if outcome.status != StepStatus::Active {
            self.playing = false;
            self.set_banner(
                BannerKind::Warning,
                format!(
                    "Universe halted at step {}: status={:?} (truncated={}).",
                    self.universe.view().step_count(),
                    outcome.status,
                    outcome.truncated_batch
                ),
            );
        }
        true
    }

    fn telemetry_probe_origin(&self) -> ProbeOrigin {
        ProbeOrigin {
            source: self.telemetry_source(),
            step: self.telemetry_view().step_count(),
            fork_step: self.fork.as_ref().map(ForkSandbox::fork_step),
        }
    }

    fn refresh_defects_if_enabled(&mut self) {
        if !self.show_defects {
            return;
        }
        let throttled = match self.fork.as_ref() {
            Some(f) => f.baseline_layout.is_throttled(),
            None => self.layout.is_throttled(),
        };
        if throttled {
            return;
        }
        let origin = self.telemetry_probe_origin();
        let defects = detect_defect_clusters(self.telemetry_view(), &ExperimentCConfig::default());
        self.last_defects = defects;
        self.last_defects_origin = Some(origin);
    }

    fn refresh_metrics_if_needed(&mut self, force: bool) {
        let target_step = self.telemetry_view().step_count();
        if !force && !self.metrics_dirty && self.metrics_cache_step == target_step {
            return;
        }
        let throttled = match self.fork.as_ref() {
            Some(f) => f.baseline_layout.is_throttled() || f.perturbed_layout.is_throttled(),
            None => self.layout.is_throttled(),
        };
        let must_sync = force || !self.playing;
        if !must_sync && throttled && !self.metrics_frame_counter.is_multiple_of(8) {
            return;
        }
        let view = self.telemetry_view();
        let step = view.step_count();
        self.metrics_cache = basic_graph_metrics(view);
        self.metrics_cache_step = step;
        self.metrics_dirty = false;
    }

    fn init_fresh_universe(
        &mut self,
        rule_spec: RuleSpec,
        seed_spec: SeedGraphSpec,
        track_override: Option<TrackKind>,
        preset_id: Option<String>,
        banner_msg: String,
    ) -> Result<(), String> {
        let compiled_rule = CompiledRule::try_from(rule_spec.clone()).map_err(|e| e.to_string())?;
        let compiled_seed =
            CompiledSeedGraph::try_from(seed_spec.clone()).map_err(|e| e.to_string())?;
        let config = EngineConfig {
            execution_mode: self.execution_mode,
            update_policy: self.update_policy,
            retention_mode: self.retention_mode,
            limits: self.limits,
        };
        let universe = Universe::new(compiled_rule.clone(), &compiled_seed, config)
            .map_err(|e| e.to_string())?;
        let track = track_override.unwrap_or_else(|| infer_track_from_rule(&compiled_rule));

        self.fork = None;
        self.playing = false;
        self.step_accumulator = 0.0;
        self.universe = universe;
        self.rule_spec = rule_spec;
        self.seed_spec = Some(seed_spec);
        self.track = track;
        self.active_preset_id = preset_id;
        self.selected_edge = None;
        self.selected_edge_source = None;
        self.selected_event = None;
        self.dag_config.selected_event = None;
        self.last_exp_a = None;
        self.last_exp_a_origin = None;
        self.last_defects.clear();
        self.last_defects_origin = None;
        self.layout.reset();
        self.layout.sync_from_view(self.universe.view());
        self.refresh_metrics_if_needed(true);
        self.set_banner(BannerKind::Info, banner_msg);
        Ok(())
    }
}

fn detect_json_kind(json: &str) -> JsonImportKind {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(json) else {
        return JsonImportKind::Auto;
    };
    let Some(obj) = val.as_object() else {
        return JsonImportKind::Auto;
    };
    if obj.contains_key("entries") {
        JsonImportKind::Atlas
    } else if obj.contains_key("alive_edges") && obj.contains_key("state_hash") {
        JsonImportKind::Snapshot
    } else if obj.contains_key("lhs") && obj.contains_key("rhs") {
        JsonImportKind::Rule
    } else if obj.contains_key("edges") {
        JsonImportKind::Seed
    } else {
        JsonImportKind::Auto
    }
}
