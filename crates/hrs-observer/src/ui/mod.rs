pub mod dag_canvas;
pub mod graph_canvas;

use std::collections::BTreeSet;

use egui::{Color32, RichText, ScrollArea, Slider, Ui};
use hrs_core::{
    DEFAULT_SLIDING_WINDOW_CAPACITY, ExecutionMode, RetentionMode, StepStatus, UpdatePolicy,
};
use hrs_metrics::TrackKind;
use hrs_rules::{EdgeId, NodeId, format_hex_u64, parse_hex_u64};

use crate::dag::{MAX_DAG_FOCUS_EVENTS, MIN_DAG_FOCUS_EVENTS};
use crate::fork::ForkViewMode;
use crate::platform::{
    PlatformEvent, PlatformMailbox, export_json, ingest_dropped_files, monotonic_seconds,
    trigger_import_dialog,
};
use crate::presets::builtin_presets;
use crate::session::{BannerKind, JsonImportKind, ObserverSession};

use dag_canvas::{DagCamera, show_dag_canvas};
use graph_canvas::{Camera2D, GraphRenderOptions, show_fork_canvas, show_single_graph};

/// Cross-platform `eframe` application implementing the HRS Phase 1.2b 2D debugger.
pub struct ObserverApp {
    pub session: ObserverSession,
    mailbox: PlatformMailbox,
    main_camera: Camera2D,
    secondary_camera: Camera2D,
    dag_camera: DagCamera,
    dag_expanded: bool,
    last_frame_sec: Option<f64>,
    dragging_main: Option<NodeId>,
    dragging_baseline: Option<NodeId>,
    dragging_perturbed: Option<NodeId>,
    pending_fit: bool,
    rng_seed_text: String,
    retention_choice: u8,
    window_cap_text: String,
    e_hard_text: String,
    include_export_history: bool,
    show_json_modal: bool,
    json_modal_kind: JsonImportKind,
    json_modal_text: String,
}

impl ObserverApp {
    /// Initializes visual theme and constructs a fresh [`ObserverApp`] at step 0.
    #[must_use]
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = Color32::from_rgb(24, 29, 36);
        visuals.panel_fill = Color32::from_rgb(20, 24, 30);
        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
        cc.egui_ctx.set_visuals_of(egui::Theme::Dark, visuals);

        let session = ObserverSession::new();
        let e_hard_text = session.limits.e_hard.to_string();
        let window_cap_text = DEFAULT_SLIDING_WINDOW_CAPACITY.to_string();
        Self {
            session,
            mailbox: PlatformMailbox::new(),
            main_camera: Camera2D::default(),
            secondary_camera: Camera2D::default(),
            dag_camera: DagCamera::default(),
            dag_expanded: true,
            last_frame_sec: None,
            dragging_main: None,
            dragging_baseline: None,
            dragging_perturbed: None,
            pending_fit: true,
            rng_seed_text: "0x0000000000000001".to_owned(),
            retention_choice: 1,
            window_cap_text,
            e_hard_text,
            include_export_history: true,
            show_json_modal: false,
            json_modal_kind: JsonImportKind::Auto,
            json_modal_text: String::new(),
        }
    }

    fn drain_platform_events(&mut self) {
        for event in self.mailbox.drain() {
            match event {
                PlatformEvent::ImportedFile {
                    kind,
                    name,
                    contents,
                } => {
                    if let Err(err) = self.session.import_json(kind, &name, &contents) {
                        self.session.set_banner(BannerKind::Error, err);
                    } else {
                        self.sync_init_fields();
                        self.pending_fit = true;
                    }
                }
                PlatformEvent::ImportError(msg) => {
                    self.session.set_banner(BannerKind::Error, msg);
                }
                PlatformEvent::ExportStatus(msg) => {
                    self.session.set_banner(BannerKind::Info, msg);
                }
            }
        }
    }

    fn sync_init_fields(&mut self) {
        self.e_hard_text = self.session.limits.e_hard.to_string();
        match self.session.retention_mode {
            RetentionMode::MetricsOnly => self.retention_choice = 0,
            RetentionMode::SlidingWindow { capacity } => {
                self.retention_choice = 1;
                self.window_cap_text = capacity.to_string();
            }
            RetentionMode::Full => self.retention_choice = 2,
        }
        if let UpdatePolicy::SeededRandom { seed } = self.session.update_policy {
            self.rng_seed_text = format_hex_u64(seed);
        }
    }

    fn apply_init_settings(&mut self) -> Result<(), String> {
        let e_hard = self
            .e_hard_text
            .trim()
            .parse::<u64>()
            .map_err(|e| format!("Invalid E_hard: {e}"))?;
        if e_hard == 0 {
            return Err("E_hard must be > 0.".to_owned());
        }
        self.session.limits.e_hard = e_hard;
        self.session.retention_mode = match self.retention_choice {
            0 => RetentionMode::MetricsOnly,
            2 => RetentionMode::Full,
            _ => {
                let cap = self
                    .window_cap_text
                    .trim()
                    .parse::<u64>()
                    .map_err(|e| format!("Invalid window size: {e}"))?;
                RetentionMode::SlidingWindow { capacity: cap }
            }
        };
        if let UpdatePolicy::SeededRandom { .. } = self.session.update_policy {
            let parsed = parse_hex_u64(self.rng_seed_text.trim())
                .map_err(|e| format!("Invalid hex PRNG seed: {e}"))?;
            self.session.update_policy = UpdatePolicy::SeededRandom { seed: parsed };
        }
        Ok(())
    }

    fn trigger_export(&mut self, filename: &str, res: Result<String, String>) {
        match res {
            Ok(json) => match export_json(filename, &json) {
                Ok(msg) => self.session.set_banner(BannerKind::Info, msg),
                Err(err) => self.session.set_banner(BannerKind::Error, err),
            },
            Err(err) => self.session.set_banner(BannerKind::Error, err),
        }
    }

    fn render_top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("HRS Observer").strong().size(14.0));
            ui.separator();

            let is_forked = self.session.fork.is_some();
            let fork_halted = self.session.fork.as_ref().is_some_and(|f| f.halted);
            let main_halted = self.session.universe.view().last_status() != StepStatus::Active;
            let halted = if is_forked { fork_halted } else { main_halted };

            let play_label = if self.session.playing {
                "Pause"
            } else {
                "Play"
            };
            if ui
                .add_enabled(
                    !halted || self.session.playing,
                    egui::Button::new(play_label),
                )
                .clicked()
            {
                self.session.set_playing(!self.session.playing);
            }
            if ui
                .add_enabled(!halted, egui::Button::new("Step +1"))
                .clicked()
            {
                self.session.playing = false;
                self.session.step_once();
            }
            if ui
                .add_enabled(!halted, egui::Button::new("Step +10"))
                .clicked()
            {
                self.session.playing = false;
                self.session.step_n(10);
            }
            if ui.button("Reset").clicked() {
                let _ = self.apply_init_settings();
                if self.session.reset().is_ok() {
                    self.pending_fit = true;
                }
            }

            ui.separator();
            ui.label("Speed");
            ui.add(Slider::new(&mut self.session.steps_per_sec, 0.5..=60.0).suffix(" s/s"));

            ui.separator();
            ui.add_enabled_ui(!is_forked, |ui| {
                let mut mode = self.session.execution_mode;
                if ui
                    .selectable_value(&mut mode, ExecutionMode::MaximalDisjointBatch, "Batch")
                    .clicked()
                {
                    let _ = self.session.set_execution_mode(mode);
                }
                if ui
                    .selectable_value(&mut mode, ExecutionMode::SingleEvent, "Single-Event")
                    .clicked()
                {
                    let _ = self.session.set_execution_mode(mode);
                }
            });
            if is_forked {
                ui.label(
                    RichText::new("[Locked]")
                        .small()
                        .color(Color32::from_rgb(245, 200, 96)),
                );
            }

            ui.separator();
            let track_str = match self.session.track {
                TrackKind::Conservative => "Conservative",
                TrackKind::BoundedExpanding => "Expanding",
            };
            ui.label(RichText::new(track_str).color(Color32::from_rgb(132, 200, 250)));

            let status_text = if let Some(fork) = self.session.fork.as_ref() {
                format!(
                    "FORK step {} | B:{:?} P:{:?}",
                    fork.fork_step(),
                    fork.baseline.view().last_status(),
                    fork.perturbed.view().last_status()
                )
            } else {
                format!(
                    "step {} | {:?}",
                    self.session.universe.view().step_count(),
                    self.session.universe.view().last_status()
                )
            };
            let status_color = if halted {
                Color32::from_rgb(255, 138, 118)
            } else if is_forked {
                Color32::from_rgb(248, 130, 212)
            } else {
                Color32::from_rgb(122, 218, 152)
            };
            ui.label(RichText::new(status_text).monospace().color(status_color));

            if is_forked {
                ui.separator();
                if ui
                    .button(
                        RichText::new("Exit Fork (Restore)")
                            .color(Color32::from_rgb(255, 216, 128)),
                    )
                    .clicked()
                {
                    let _ = self.session.exit_fork();
                    self.pending_fit = true;
                }
            }
        });

        if let Some(banner) = self.session.status_banner.clone() {
            let color = match banner.kind {
                BannerKind::Info => Color32::from_rgb(154, 194, 232),
                BannerKind::Warning => Color32::from_rgb(252, 206, 108),
                BannerKind::Error => Color32::from_rgb(255, 126, 118),
            };
            ui.label(RichText::new(banner.message).small().color(color));
        }
    }

    fn render_left_panel(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Controls");
            ui.separator();

            // Built-in Presets
            ui.label(RichText::new("Presets").strong());
            for preset in builtin_presets() {
                let selected = self.session.active_preset_id.as_deref() == Some(preset.id);
                if ui
                    .selectable_label(selected, preset.label)
                    .on_hover_text(preset.description)
                    .clicked()
                {
                    let _ = self.apply_init_settings();
                    if self.session.load_preset(preset.id).is_ok() {
                        self.pending_fit = true;
                    }
                }
            }

            ui.separator();
            ui.label(RichText::new("JSON I/O").strong());
            ui.horizontal_wrapped(|ui| {
                if ui.button("Import JSON...").clicked() {
                    trigger_import_dialog(
                        JsonImportKind::Auto,
                        self.mailbox.clone(),
                        ui.ctx().clone(),
                    );
                }
                if ui.button("Paste JSON...").clicked() {
                    self.show_json_modal = true;
                }
            });
            ui.checkbox(
                &mut self.include_export_history,
                "Include history on export",
            );
            let export_main_label = if self.session.fork.is_some() {
                "Export Pre-fork Main Snapshot"
            } else {
                "Export Snapshot JSON"
            };
            if ui.button(export_main_label).clicked() {
                let res = self
                    .session
                    .export_main_snapshot_json(self.include_export_history);
                self.trigger_export("hrs_snapshot.json", res);
            }
            if self.session.fork.is_some() {
                if ui.button("Export Fork Diff JSON").clicked() {
                    let res = self.session.export_fork_diff_json();
                    self.trigger_export("hrs_fork_diff.json", res);
                }
                if ui.button("Export Baseline Snapshot").clicked() {
                    let res = self
                        .session
                        .export_fork_baseline_snapshot_json(self.include_export_history);
                    self.trigger_export("hrs_fork_baseline_snapshot.json", res);
                }
                if ui.button("Export Perturbed Snapshot").clicked() {
                    let res = self
                        .session
                        .export_fork_perturbed_snapshot_json(self.include_export_history);
                    self.trigger_export("hrs_fork_perturbed_snapshot.json", res);
                }
            }
            ui.label(
                RichText::new("Tip: drop any Rule/Seed/Snapshot/Atlas .json onto window.")
                    .small()
                    .color(Color32::from_rgb(138, 152, 168)),
            );

            ui.separator();
            ui.label(RichText::new("Active Rule & R^rev").strong());
            let rule = &self.session.rule_spec;
            ui.label(
                RichText::new(format!(
                    "{}\narity={} injective={} new_vars={}",
                    rule.name.as_deref().unwrap_or("(unnamed)"),
                    rule.arity,
                    rule.injective,
                    rule.new_vars.len()
                ))
                .monospace()
                .small(),
            );
            ui.label(
                RichText::new(format!("LHS: {:?}\nRHS: {:?}", rule.lhs, rule.rhs))
                    .monospace()
                    .small()
                    .color(Color32::from_rgb(174, 188, 204)),
            );
            if ui.button("Re-init with R^rev (keep seed)").clicked()
                && self.session.reinit_with_reverse_dual(false).is_ok()
            {
                self.pending_fit = true;
            }
            if ui.button("Re-init with R^rev + S^rev").clicked()
                && self.session.reinit_with_reverse_dual(true).is_ok()
            {
                self.pending_fit = true;
            }
            ui.label(
                RichText::new("Always starts fresh at step 0 (no live hot-swap).")
                    .small()
                    .color(Color32::from_rgb(138, 152, 168)),
            );

            ui.separator();
            ui.label(
                RichText::new(format!(
                    "Rule Atlas ({} entries)",
                    self.session.atlas.entries.len()
                ))
                .strong(),
            );
            let entries: Vec<_> = self
                .session
                .atlas
                .entries
                .iter()
                .enumerate()
                .map(|(idx, e)| {
                    (
                        idx,
                        e.id.clone(),
                        e.name.clone(),
                        e.track,
                        e.covers_reverse_dual,
                        e.causal_logic_candidate,
                        e.total_score,
                    )
                })
                .collect();
            for (idx, id, name, track, covers_rev, clc, score) in entries {
                ui.group(|ui| {
                    let title = name.unwrap_or_else(|| id.clone());
                    ui.label(RichText::new(title).small().strong());
                    let mut meta = format!("{track:?}");
                    if covers_rev {
                        meta.push_str(" | R^rev");
                    }
                    if clc {
                        meta.push_str(" | CLC");
                    }
                    if let Some(s) = score {
                        meta.push_str(&format!(" | {s:.1}"));
                    }
                    ui.label(RichText::new(meta).small().monospace());
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("Init R").clicked() {
                            let _ = self.apply_init_settings();
                            if self.session.load_atlas_entry(idx, false, false).is_ok() {
                                self.pending_fit = true;
                            }
                        }
                        if ui.small_button("R^rev").clicked() {
                            let _ = self.apply_init_settings();
                            if self.session.load_atlas_entry(idx, true, false).is_ok() {
                                self.pending_fit = true;
                            }
                        }
                        if ui.small_button("R^rev+S^rev").clicked() {
                            let _ = self.apply_init_settings();
                            if self.session.load_atlas_entry(idx, true, true).is_ok() {
                                self.pending_fit = true;
                            }
                        }
                    });
                });
            }

            ui.separator();
            ui.label(RichText::new("Init Settings (on Reset)").strong());
            let mut is_random = matches!(
                self.session.update_policy,
                UpdatePolicy::SeededRandom { .. }
            );
            ui.horizontal(|ui| {
                if ui.selectable_label(!is_random, "OldestFirst").clicked() {
                    is_random = false;
                    self.session.update_policy = UpdatePolicy::OldestFirst;
                }
                if ui.selectable_label(is_random, "SeededRandom").clicked() {
                    is_random = true;
                    let seed = parse_hex_u64(self.rng_seed_text.trim()).unwrap_or(1);
                    self.session.update_policy = UpdatePolicy::SeededRandom { seed };
                }
            });
            if is_random {
                ui.horizontal(|ui| {
                    ui.label("Seed:");
                    ui.text_edit_singleline(&mut self.rng_seed_text);
                });
            }

            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.retention_choice, 0, "Metrics");
                ui.selectable_value(&mut self.retention_choice, 1, "Window");
                ui.selectable_value(&mut self.retention_choice, 2, "Full");
            });
            if self.retention_choice == 1 {
                ui.horizontal(|ui| {
                    ui.label("Window N:");
                    ui.text_edit_singleline(&mut self.window_cap_text);
                });
            }
            ui.horizontal(|ui| {
                ui.label("E_hard:");
                ui.text_edit_singleline(&mut self.e_hard_text);
            });
            if ui.button("Apply & Reset").clicked() {
                match self.apply_init_settings() {
                    Ok(()) => {
                        if self.session.reset().is_ok() {
                            self.pending_fit = true;
                        }
                    }
                    Err(err) => self.session.set_banner(BannerKind::Error, err),
                }
            }

            ui.separator();
            ui.label(RichText::new("Layout & View").strong());
            let layout_paused = match self.session.fork.as_mut() {
                Some(f) => {
                    let mut p = f.baseline_layout.paused;
                    if ui.checkbox(&mut p, "Pause layout relaxation").changed() {
                        f.baseline_layout.paused = p;
                        f.perturbed_layout.paused = p;
                    }
                    p
                }
                None => {
                    ui.checkbox(&mut self.session.layout.paused, "Pause layout relaxation");
                    self.session.layout.paused
                }
            };
            let _ = layout_paused;
            ui.checkbox(&mut self.session.show_edge_ids, "Show edge IDs");
            ui.checkbox(
                &mut self.session.show_provenance_colors,
                "Color edges by provenance",
            );
            let defect_label = if self.session.fork.is_some() {
                "Highlight defects (Exp C — Fork Baseline)"
            } else {
                "Highlight defects (Exp C)"
            };
            ui.checkbox(&mut self.session.show_defects, defect_label);
            if self.session.fork.is_some() {
                ui.checkbox(
                    &mut self.session.sync_side_by_side_cameras,
                    "Sync Side-by-Side cameras",
                );
            }
            ui.horizontal(|ui| {
                if ui.button("Fit View").clicked() {
                    self.pending_fit = true;
                }
                if ui.button("Clear Pins").clicked() {
                    if let Some(f) = self.session.fork.as_mut() {
                        f.baseline_layout.clear_pins();
                        f.perturbed_layout.clear_pins();
                    } else {
                        self.session.layout.clear_pins();
                    }
                }
            });
        });
    }

    fn render_right_panel(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().show(ui, |ui| {
            ui.heading("Inspector");
            ui.separator();

            if self.session.fork.is_some() {
                let mut requested_mode = None;
                if let Some(fork) = self.session.fork.as_ref() {
                    let model = fork.visual_model();
                    ui.label(RichText::new("Fork & Flip Sandbox").strong().color(Color32::from_rgb(248, 130, 212)));
                    ui.label(
                        RichText::new(format!(
                            "Target: e{} ({} -> {})\nFlipped: e{} ({} -> {}, depth {})",
                            fork.target_edge_id,
                            fork.original_endpoints[0],
                            fork.original_endpoints[1],
                            fork.flipped_edge_id,
                            fork.flipped_endpoints[0],
                            fork.flipped_endpoints[1],
                            fork.inherited_birth_depth
                        ))
                        .monospace()
                        .small(),
                    );
                    if let Some(ref halt) = fork.halt_summary {
                        ui.label(
                            RichText::new(halt)
                                .small()
                                .color(Color32::from_rgb(255, 138, 118)),
                        );
                    }

                    ui.label(RichText::new("View Mode").strong());
                    let cur = model.effective_view_mode;
                    if ui
                        .add_enabled(
                            model.allows_raw_node_id_overlay,
                            egui::Button::new(format!(
                                "{}Overlay (Conservative)",
                                if cur == ForkViewMode::ConservativeOverlay {
                                    "* "
                                } else {
                                    ""
                                }
                            )),
                        )
                        .on_disabled_hover_text(
                            "Forbidden on expanding track or once post-fork nodes exist (prevents raw NodeId collisions).",
                        )
                        .clicked()
                    {
                        requested_mode = Some(ForkViewMode::ConservativeOverlay);
                    }
                    if ui
                        .selectable_label(
                            cur == ForkViewMode::ExpandingSharedHighlight,
                            "Shared Highlight (Isolated)",
                        )
                        .clicked()
                    {
                        requested_mode = Some(ForkViewMode::ExpandingSharedHighlight);
                    }
                    if ui
                        .selectable_label(cur == ForkViewMode::SideBySide, "Side-by-Side")
                        .clicked()
                    {
                        requested_mode = Some(ForkViewMode::SideBySide);
                    }
                    if let Some(ref warn) = model.warning_banner {
                        ui.label(
                            RichText::new(warn)
                                .small()
                                .color(Color32::from_rgb(255, 198, 222)),
                        );
                    }

                    if let Some(last) = fork.curve.last() {
                        ui.separator();
                        ui.label(RichText::new("Light-Cone (V_shared)").strong());
                        ui.label(
                            RichText::new(format!(
                                "V_shared nodes: {}\n|Delta E_shared|: {}\nR_front (hops): {}\ncovered_ratio: {:.4}\ndisconnected_diff: {}\nnew_nodes (B/P): {} / {}\nboundary_deg_diff: {}\nB status: {:?}\nP status: {:?}",
                                fork.v_shared.len(),
                                last.delta_e_shared,
                                last.r_front,
                                last.covered_ratio,
                                last.disconnected_diff_edges,
                                last.new_nodes_baseline,
                                last.new_nodes_perturbed,
                                last.v_shared_boundary_degree_diff,
                                last.baseline_status,
                                last.perturbed_status
                            ))
                            .monospace()
                            .small(),
                        );
                    }
                }
                if let Some(mode) = requested_mode {
                    self.session.set_fork_view_mode(mode);
                    self.pending_fit = true;
                }
                ui.separator();
            }

            {
                let view = self.session.telemetry_view();
                let stats = view.causal_stats();
                let m = &self.session.metrics_cache;
                let mean_fan_in = if stats.total_events == 0 {
                    0.0
                } else {
                    stats.total_causal_edges as f64 / stats.total_events as f64
                };

                ui.label(RichText::new(self.session.telemetry_panel_title()).strong());
                if self.session.fork.is_some() {
                    ui.label(
                        RichText::new(format!(
                            "Pre-fork Main frozen at step {}",
                            self.session.universe.view().step_count()
                        ))
                        .small()
                        .color(Color32::from_rgb(138, 152, 168)),
                    );
                }
                if self.session.metrics_is_stale() {
                    ui.label(
                        RichText::new(format!(
                            "Metrics throttled (cached at step {})",
                            self.session.metrics_cache_step()
                        ))
                        .small()
                        .color(Color32::from_rgb(245, 200, 96)),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "Step: {}\nStatus: {:?}\nAlive Edges: {}\nNodes (active/total): {} / {}\nIsolated (INV-06): {}\nActive Ratio: {:.3}\nComponents: {} (active {})\nLCC Ratio: {:.3}\nMax Degree: {} (hub {:.3})\nMax Depth: {}\nTotal Events: {}\nMean Fan-in: {:.3}\nState Hash: {}\nPRNG (ro): {}\n1-WL Hash: {}",
                        view.step_count(),
                        view.last_status(),
                        m.alive_edges,
                        m.active_nodes,
                        m.total_nodes,
                        m.isolated_nodes,
                        m.active_node_ratio,
                        m.total_component_count,
                        m.active_component_count,
                        m.lcc_ratio,
                        m.max_total_degree,
                        m.max_hub_ratio,
                        stats.max_causal_depth,
                        stats.total_events,
                        mean_fan_in,
                        format_hex_u64(view.state_hash()),
                        format_hex_u64(view.prng_state()),
                        format_hex_u64(m.wl_hash),
                    ))
                    .monospace()
                    .small(),
                );
            }

            ui.separator();
            let probes_title = if self.session.fork.is_some() {
                "On-Demand Probes — Fork Baseline"
            } else {
                "On-Demand Probes"
            };
            ui.label(RichText::new(probes_title).strong());
            ui.horizontal_wrapped(|ui| {
                if ui.button("Run Exp A (d_eff)").clicked() {
                    self.session.run_experiment_a_now();
                }
                if ui.button("Detect Defects (C)").clicked() {
                    self.session.run_defect_detection_now();
                }
            });
            if let Some(ref exp_a) = self.session.last_exp_a {
                let origin_badge = self
                    .session
                    .last_exp_a_origin
                    .map_or_else(|| "Main".to_owned(), |o| o.badge());
                let d_str = exp_a
                    .d_eff
                    .map_or_else(|| "null".to_owned(), |v| format!("{v:.3}"));
                let r2_str = exp_a
                    .r_squared
                    .map_or_else(|| "null".to_owned(), |v| format!("{v:.3}"));
                ui.label(
                    RichText::new(format!(
                        "Exp A [{origin_badge}]: d_eff={d_str}, R^2={r2_str}, valid_r={}",
                        exp_a.valid_radii_count
                    ))
                    .monospace()
                    .small(),
                );
            }
            if let Some(origin) = self.session.last_defects_origin {
                let count = self.session.last_defects.len();
                let color = if count > 0 {
                    Color32::from_rgb(255, 146, 118)
                } else {
                    Color32::from_rgb(138, 152, 168)
                };
                ui.label(
                    RichText::new(format!(
                        "Exp C [{}]: {count} cluster(s) highlighted",
                        origin.badge()
                    ))
                    .small()
                    .color(color),
                );
            }

            if let Some(eid) = self.session.selected_edge {
                let (source, view) = self.session.selected_edge_view();
                let heading = if self.session.fork.is_some() {
                    format!("Selected Edge — {}", source.label())
                } else {
                    "Selected Edge".to_owned()
                };
                ui.separator();
                ui.label(RichText::new(heading).strong());
                if let Some(rec) = view.edge(eid) {
                    let prov = view.resolve_edge_provenance(eid);
                    ui.label(
                        RichText::new(format!(
                            "e{eid}: n{} -> n{}\nbirth_depth: {}\nprovenance: {:?}",
                            rec.endpoints[0], rec.endpoints[1], rec.birth_depth, prov
                        ))
                        .monospace()
                        .small(),
                    );
                } else {
                    ui.label(
                        RichText::new(format!("e{eid} (not alive in {})", source.label())).small(),
                    );
                }
            }

            if let Some(ev_id) = self.session.selected_event {
                let dag_source = self.session.dag_source();
                let heading = if self.session.fork.is_some() {
                    format!("Selected Event — {}", dag_source.label())
                } else {
                    "Selected Event".to_owned()
                };
                ui.separator();
                ui.label(RichText::new(heading).strong());
                let hist = self.session.dag_view().history();
                if let Some(rec) = hist.event(ev_id) {
                    ui.label(
                        RichText::new(format!(
                            "e{} (step {}, depth {})\nconsumed: {:?}\ncreated_e: {:?}\ncreated_n: {:?}\nparents: {:?}",
                            rec.id,
                            rec.step_index,
                            rec.birth_depth,
                            rec.consumed_edges,
                            rec.created_edges,
                            rec.created_nodes,
                            rec.parent_events
                        ))
                        .monospace()
                        .small(),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "e{ev_id} (not in retained history of {})",
                            dag_source.label()
                        ))
                        .small(),
                    );
                }
                if ui.small_button("Clear selection").clicked() {
                    self.session.selected_event = None;
                    self.session.dag_config.use_neighborhood = false;
                }
            }
        });
    }

    fn render_dag_panel(&mut self, ui: &mut Ui) {
        let model = self.session.build_dag_model();
        ui.horizontal_wrapped(|ui| {
            let dag_title = if self.session.fork.is_some() {
                "Causal DAG Focus — Fork Perturbed"
            } else {
                "Causal DAG Focus"
            };
            ui.label(RichText::new(dag_title).strong());
            ui.separator();
            ui.label("Window:");
            ui.add(Slider::new(
                &mut self.session.dag_config.max_events,
                MIN_DAG_FOCUS_EVENTS..=MAX_DAG_FOCUS_EVENTS,
            ));
            ui.checkbox(
                &mut self.session.dag_config.use_neighborhood,
                "Selected neighborhood",
            );
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "shown {}/{} | retained {} | floor {:?}",
                    model.focused_events,
                    self.session.dag_config.max_events,
                    model.retained_events,
                    model.window_floor.map(|e| e.0)
                ))
                .monospace()
                .small(),
            );
            ui.separator();
            ui.label(
                RichText::new(format!("[Seed]:{}", model.live_provenance.seed))
                    .small()
                    .color(Color32::from_rgb(98, 198, 130)),
            );
            ui.label(
                RichText::new(format!("[Event]:{}", model.live_provenance.event))
                    .small()
                    .color(Color32::from_rgb(98, 158, 232)),
            );
            ui.label(
                RichText::new(format!(
                    "[Pert]:{}",
                    model.live_provenance.external_perturbation
                ))
                .small()
                .color(Color32::from_rgb(240, 88, 190)),
            );
            ui.label(
                RichText::new(format!(
                    "[Trunc]:{}",
                    model.live_provenance.truncated_ancestor
                ))
                .small()
                .color(Color32::from_rgb(220, 166, 78)),
            );
        });

        if let Some(clicked_ev) = show_dag_canvas(ui, &model, &mut self.dag_camera) {
            if self.session.selected_event == Some(clicked_ev) {
                self.session.selected_event = None;
            } else {
                self.session.selected_event = Some(clicked_ev);
            }
        }
    }

    fn render_json_modal(&mut self, ctx: &egui::Context) {
        if !self.show_json_modal {
            return;
        }
        let mut open = self.show_json_modal;
        let mut load_clicked = false;
        egui::Window::new("Paste / Import JSON")
            .open(&mut open)
            .default_width(560.0)
            .default_height(380.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Format:");
                    ui.selectable_value(&mut self.json_modal_kind, JsonImportKind::Auto, "Auto");
                    ui.selectable_value(&mut self.json_modal_kind, JsonImportKind::Rule, "Rule");
                    ui.selectable_value(&mut self.json_modal_kind, JsonImportKind::Seed, "Seed");
                    ui.selectable_value(
                        &mut self.json_modal_kind,
                        JsonImportKind::Snapshot,
                        "Snapshot",
                    );
                    ui.selectable_value(&mut self.json_modal_kind, JsonImportKind::Atlas, "Atlas");
                });
                ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.json_modal_text)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(12),
                    );
                });
                ui.horizontal(|ui| {
                    if ui.button("Load JSON").clicked() {
                        load_clicked = true;
                    }
                    let copy_label = if self.session.fork.is_some() {
                        "Copy Pre-fork Main Snapshot JSON"
                    } else {
                        "Copy Current Snapshot JSON"
                    };
                    if ui.button(copy_label).clicked()
                        && let Ok(json) = self
                            .session
                            .export_main_snapshot_json(self.include_export_history)
                    {
                        self.json_modal_text = json;
                    }
                });
            });
        if load_clicked {
            match self.session.import_json(
                self.json_modal_kind,
                "pasted.json",
                &self.json_modal_text,
            ) {
                Ok(()) => {
                    self.sync_init_fields();
                    self.pending_fit = true;
                    open = false;
                }
                Err(err) => {
                    self.session.set_banner(BannerKind::Error, err);
                }
            }
        }
        self.show_json_modal = open;
    }
}

impl eframe::App for ObserverApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ingest_dropped_files(&ctx, self.mailbox.clone());
        self.drain_platform_events();

        let now = monotonic_seconds();
        let dt = self
            .last_frame_sec
            .map_or(0.0, |prev| (now - prev).max(0.0));
        self.last_frame_sec = Some(now);

        self.session.tick_playback(dt);
        self.session.tick_visuals();

        let layout_animating = match self.session.fork.as_ref() {
            Some(f) => {
                (!f.baseline_layout.paused && f.baseline.view().alive_edge_count() <= 5_000)
                    || (!f.perturbed_layout.paused
                        && f.perturbed.view().alive_edge_count() <= 5_000)
            }
            None => {
                !self.session.layout.paused
                    && self.session.universe.view().alive_edge_count() <= 5_000
            }
        };
        if self.session.playing || layout_animating {
            ctx.request_repaint();
        }

        egui::Panel::top("top_controls").show(ui, |ui| self.render_top_bar(ui));
        egui::Panel::left("left_panel")
            .resizable(true)
            .default_size(240.0)
            .min_size(190.0)
            .show(ui, |ui| self.render_left_panel(ui));
        egui::Panel::right("right_panel")
            .resizable(true)
            .default_size(255.0)
            .min_size(200.0)
            .show(ui, |ui| self.render_right_panel(ui));

        let mut expanded = self.dag_expanded;
        let mut toggle_dag = false;
        let collapsed = egui::Panel::bottom("dag_collapsed").exact_size(24.0);
        let full_dag = egui::Panel::bottom("dag_expanded")
            .resizable(true)
            .default_size(175.0)
            .min_size(120.0);
        egui::Panel::show_switched(ui, &mut expanded, collapsed, full_dag, |ui, is_open| {
            if is_open {
                ui.horizontal(|ui| {
                    if ui.small_button("Hide DAG").clicked() {
                        toggle_dag = true;
                    }
                });
                self.render_dag_panel(ui);
            } else {
                ui.horizontal(|ui| {
                    if ui.small_button("Show DAG").clicked() {
                        toggle_dag = true;
                    }
                    let collapsed_dag_label = if self.session.fork.is_some() {
                        "Causal DAG Focus (Fork Perturbed)"
                    } else {
                        "Causal DAG Focus"
                    };
                    ui.label(RichText::new(collapsed_dag_label).small());
                });
            }
        });
        if toggle_dag {
            expanded = !expanded;
        }
        self.dag_expanded = expanded;

        // Cross-highlight sets derived strictly read-only from selected DAG event & defects.
        let mut highlight_edges: BTreeSet<EdgeId> = BTreeSet::new();
        let mut highlight_nodes: BTreeSet<NodeId> = BTreeSet::new();
        if let Some(ev_id) = self.session.selected_event {
            let hist = self.session.dag_view().history();
            if let Some(rec) = hist.event(ev_id) {
                highlight_edges.extend(rec.created_edges.iter().copied());
                highlight_nodes.extend(rec.created_nodes.iter().copied());
            }
        }
        let mut defect_nodes: BTreeSet<NodeId> = BTreeSet::new();
        if self.session.show_defects {
            for cluster in &self.session.last_defects {
                defect_nodes.extend(cluster.nodes.iter().copied());
            }
        }

        egui::CentralPanel::no_frame().show(ui, |ui| {
            if self.pending_fit {
                let rect = ui.available_rect_before_wrap();
                if let Some(f) = self
                    .session
                    .fork
                    .as_ref()
                    .filter(|f| f.effective_view_mode() == ForkViewMode::SideBySide)
                {
                    let half_w = ((rect.width() - 6.0) * 0.5).max(120.0);
                    let pane_rect = egui::Rect::from_min_size(
                        rect.min,
                        egui::Vec2::new(half_w, rect.height().max(120.0)),
                    );
                    self.main_camera
                        .fit_bounds(f.baseline_layout.bounds(), pane_rect);
                    if self.session.sync_side_by_side_cameras {
                        self.secondary_camera = self.main_camera;
                    } else {
                        self.secondary_camera
                            .fit_bounds(f.perturbed_layout.bounds(), pane_rect);
                    }
                } else {
                    let bounds = match self.session.fork.as_ref() {
                        Some(f) => f.baseline_layout.bounds(),
                        None => self.session.layout.bounds(),
                    };
                    self.main_camera.fit_bounds(bounds, rect);
                    self.secondary_camera = self.main_camera;
                }
                self.pending_fit = false;
            }

            let opts = GraphRenderOptions {
                in_fork_mode: self.session.fork.is_some(),
                show_edge_ids: self.session.show_edge_ids,
                show_provenance_colors: self.session.show_provenance_colors,
                selected_edge: self.session.selected_edge,
                selected_edge_source: self.session.selected_edge_source,
                highlight_edges: &highlight_edges,
                highlight_nodes: &highlight_nodes,
                defect_nodes: &defect_nodes,
                defects_source: self.session.last_defects_origin.map(|o| o.source),
                sync_side_by_side: self.session.sync_side_by_side_cameras,
            };

            let action = if let Some(fork) = self.session.fork.as_mut() {
                show_fork_canvas(
                    ui,
                    fork,
                    &mut self.main_camera,
                    &mut self.secondary_camera,
                    &opts,
                    &mut self.dragging_baseline,
                    &mut self.dragging_perturbed,
                )
            } else {
                show_single_graph(
                    ui,
                    self.session.universe.view(),
                    &mut self.session.layout,
                    &mut self.main_camera,
                    &opts,
                    &mut self.dragging_main,
                    None,
                )
            };

            if let Some(eid) = action.clicked_edge {
                let source = action
                    .clicked_edge_source
                    .unwrap_or_else(|| self.session.telemetry_source());
                let _ = self.session.handle_edge_click_with_source(eid, source);
            }
        });

        self.render_json_modal(&ctx);
    }
}
