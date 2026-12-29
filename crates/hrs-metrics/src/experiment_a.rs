use hrs_core::UniverseView;
use serde::{Deserialize, Serialize};

use crate::config::ExperimentAConfig;
use crate::graph::{GraphProjection, sample_nodes_deterministic, undirected_bfs_distances};

/// One radius point of the sampled undirected BFS ball-volume curve `N(r)`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BallGrowthPoint {
    pub radius: u64,
    pub mean_volume: f64,
    pub included_in_fit: bool,
}

/// Report for Experiment A (manifold geometry emergence).
///
/// `d_eff` and `r_squared` intentionally do NOT skip serialization when `None`:
/// when fewer than `min_valid_points` unsaturated radii exist, JSON MUST emit
/// explicit `"d_eff": null` and `"r_squared": null` (`verification-thresholds-scoring`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExperimentAReport {
    pub measured_at_batch: u64,
    pub lcc_node_count: u64,
    pub active_node_count: u64,
    pub lcc_ratio: f64,
    pub sampled_roots: u64,
    pub valid_radii_count: u64,
    pub insufficient_points: bool,
    pub d_eff: Option<f64>,
    pub r_squared: Option<f64>,
    /// Informational soft-bonus band flag (`d_eff ∈ [1.5, 3.5] && R² >= 0.85`); never a hard gate.
    pub in_healthy_band: bool,
    pub ball_growth_curve: Vec<BallGrowthPoint>,
}

/// Runs Experiment A strictly read-only on `view` (`INV-05`).
#[must_use]
pub fn run_experiment_a(view: UniverseView<'_>, cfg: &ExperimentAConfig) -> ExperimentAReport {
    let proj = GraphProjection::from_view(view);
    let lcc_len = proj.lcc_nodes.len() as u64;
    let active_len = proj.active_node_count();
    let lcc_ratio = proj.lcc_ratio();
    let measured_at_batch = view.step_count();

    if lcc_len == 0 {
        return ExperimentAReport {
            measured_at_batch,
            lcc_node_count: 0,
            active_node_count: active_len,
            lcc_ratio,
            sampled_roots: 0,
            valid_radii_count: 0,
            insufficient_points: true,
            d_eff: None,
            r_squared: None,
            in_healthy_band: false,
            ball_growth_curve: Vec::new(),
        };
    }

    let sampled_roots =
        sample_nodes_deterministic(&proj.lcc_nodes, cfg.max_samples, cfg.sample_seed);
    let sample_count = sampled_roots.len();

    // Run unweighted undirected BFS per sampled root (ascending NodeId) inside V_lcc.
    let mut histograms: Vec<Vec<u64>> = Vec::with_capacity(sample_count);
    let mut max_ecc: usize = 0;

    for root_id in &sampled_roots {
        let root_idx = proj.node_index[root_id];
        let dists = undirected_bfs_distances(&proj.undirected_simple_adj, &[root_idx]);
        let mut ecc: usize = 0;
        for &lcc_idx in &proj.lcc_indices {
            if let Some(d) = dists[lcc_idx] {
                ecc = ecc.max(d as usize);
            }
        }
        let mut hist = vec![0_u64; ecc + 1];
        for &lcc_idx in &proj.lcc_indices {
            if let Some(d) = dists[lcc_idx] {
                hist[d as usize] = hist[d as usize].saturating_add(1);
            }
        }
        // Convert distance histogram to cumulative ball volume N_s(r).
        let mut running = 0_u64;
        for count in &mut hist {
            running = running.saturating_add(*count);
            *count = running;
        }
        max_ecc = max_ecc.max(ecc);
        histograms.push(hist);
    }

    // Average N(r) in fixed ascending root order for deterministic IEEE-754 summation.
    let volume_cap = cfg.max_volume_fraction * (lcc_len as f64);
    let mut ball_growth_curve = Vec::with_capacity(max_ecc + 1);
    let mut fit_points: Vec<(f64, f64)> = Vec::new();

    for r in 0..=max_ecc {
        let mut sum_vol = 0.0_f64;
        for hist in &histograms {
            let vol = hist.get(r).copied().unwrap_or(lcc_len);
            sum_vol += vol as f64;
        }
        let mean_volume = sum_vol / (sample_count as f64);
        let radius_u64 = r as u64;
        let included_in_fit = radius_u64 >= cfg.min_radius
            && radius_u64 >= 1
            && mean_volume <= volume_cap
            && mean_volume > 0.0;
        if included_in_fit {
            fit_points.push(((radius_u64 as f64).ln(), mean_volume.ln()));
        }
        ball_growth_curve.push(BallGrowthPoint {
            radius: radius_u64,
            mean_volume,
            included_in_fit,
        });
    }

    let valid_radii_count = fit_points.len() as u64;
    if valid_radii_count < cfg.min_valid_points {
        return ExperimentAReport {
            measured_at_batch,
            lcc_node_count: lcc_len,
            active_node_count: active_len,
            lcc_ratio,
            sampled_roots: sample_count as u64,
            valid_radii_count,
            insufficient_points: true,
            d_eff: None,
            r_squared: None,
            in_healthy_band: false,
            ball_growth_curve,
        };
    }

    let (d_eff, r_squared) = linear_ols_fixed_order(&fit_points);
    let (d_eff_opt, r2_opt, insufficient_points) = match (d_eff, r_squared) {
        (Some(d), Some(r2)) if d.is_finite() && r2.is_finite() => (Some(d), Some(r2), false),
        _ => (None, None, true),
    };
    let in_healthy_band = match (d_eff_opt, r2_opt) {
        (Some(d), Some(r2)) => (1.5..=3.5).contains(&d) && r2 >= 0.85,
        _ => false,
    };

    ExperimentAReport {
        measured_at_batch,
        lcc_node_count: lcc_len,
        active_node_count: active_len,
        lcc_ratio,
        sampled_roots: sample_count as u64,
        valid_radii_count,
        insufficient_points,
        d_eff: d_eff_opt,
        r_squared: r2_opt,
        in_healthy_band,
        ball_growth_curve,
    }
}

/// Fixed-order OLS linear regression returning `(slope, r_squared)`.
pub(crate) fn linear_ols_fixed_order(points: &[(f64, f64)]) -> (Option<f64>, Option<f64>) {
    if points.len() < 2 {
        return (None, None);
    }
    let n = points.len() as f64;
    let mut sum_x = 0.0_f64;
    let mut sum_y = 0.0_f64;
    for &(x, y) in points {
        if !x.is_finite() || !y.is_finite() {
            return (None, None);
        }
        sum_x += x;
        sum_y += y;
    }
    let mean_x = sum_x / n;
    let mean_y = sum_y / n;

    let mut s_xx = 0.0_f64;
    let mut s_xy = 0.0_f64;
    let mut s_yy = 0.0_f64;
    for &(x, y) in points {
        let dx = x - mean_x;
        let dy = y - mean_y;
        s_xx += dx * dx;
        s_xy += dx * dy;
        s_yy += dy * dy;
    }

    if s_xx <= 0.0 || !s_xx.is_finite() || !s_xy.is_finite() || !s_yy.is_finite() {
        return (None, None);
    }

    let slope = s_xy / s_xx;
    let intercept = mean_y - slope * mean_x;
    if !slope.is_finite() || !intercept.is_finite() {
        return (None, None);
    }

    let r_squared = if s_yy <= 0.0 {
        0.0
    } else {
        let mut ss_res = 0.0_f64;
        for &(x, y) in points {
            let err = y - (slope * x + intercept);
            ss_res += err * err;
        }
        (1.0 - ss_res / s_yy).clamp(0.0, 1.0)
    };

    if r_squared.is_finite() {
        (Some(slope), Some(r_squared))
    } else {
        (None, None)
    }
}
