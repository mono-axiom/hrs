use std::collections::{BTreeMap, BTreeSet};

use hrs_core::{CausalDagStats, RetentionMode, Universe, UniverseSnapshot, UniverseView};
use hrs_rules::{EdgeId, NodeId, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};

use crate::error::{MetricsError, ensure_finite};
use crate::graph::{GraphProjection, compute_degree_tvd};
use crate::wl::compute_wl_hash;

/// High-level metadata for one side of a snapshot comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSummaryMeta {
    pub step_count: u64,
    pub alive_edges: u64,
    pub total_nodes: u64,
    pub active_nodes: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub state_hash: u64,
    #[serde(with = "hrs_rules::hex_u64")]
    pub wl_hash: u64,
    pub causal_stats: CausalDagStats,
}

/// Multiplicity delta for a single directed endpoint pair `(from, to)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointMultDelta {
    pub from: NodeId,
    pub to: NodeId,
    pub delta: u64,
}

/// Directed endpoint multiset symmetric difference summary (`FR-08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeMultisetDiff {
    pub symmetric_diff_count: u64,
    pub added_count: u64,
    pub removed_count: u64,
    pub common_count: u64,
    pub added_endpoints: Vec<EndpointMultDelta>,
    pub removed_endpoints: Vec<EndpointMultDelta>,
}

/// Exact `EdgeId` set difference summary between two snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeIdDiff {
    pub common_edge_ids: u64,
    pub only_in_a_edge_ids: u64,
    pub only_in_b_edge_ids: u64,
}

/// Per-degree count comparison (`count_b - count_a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DegreeDelta {
    pub count_a: u64,
    pub count_b: u64,
    pub delta: i64,
}

/// Degree distribution comparison summary including TVD (`FR-08`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DegreeDistributionDiff {
    pub tvd: f64,
    pub max_degree_a: u64,
    pub max_degree_b: u64,
    pub mean_degree_a: f64,
    pub mean_degree_b: f64,
    pub degree_deltas: BTreeMap<u64, DegreeDelta>,
}

/// Structured FR-08 snapshot comparison report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDiffReport {
    pub schema_version: String,
    pub snapshot_a: SnapshotSummaryMeta,
    pub snapshot_b: SnapshotSummaryMeta,
    pub edge_multiset_diff: EdgeMultisetDiff,
    pub edge_id_diff: EdgeIdDiff,
    pub degree_distribution_diff: DegreeDistributionDiff,
}

impl SnapshotDiffReport {
    /// Serializes this report as deterministic pretty UTF-8 JSON with LF trailing newline.
    pub fn to_pretty_json_lf(&self) -> Result<String, MetricsError> {
        ensure_finite(self.degree_distribution_diff.tvd, "diff.tvd")?;
        ensure_finite(
            self.degree_distribution_diff.mean_degree_a,
            "diff.mean_degree_a",
        )?;
        ensure_finite(
            self.degree_distribution_diff.mean_degree_b,
            "diff.mean_degree_b",
        )?;
        let mut out = serde_json::to_string_pretty(self)
            .map_err(|err| MetricsError::Json(err.to_string()))?;
        out.push('\n');
        Ok(out)
    }
}

/// Validates two [`UniverseSnapshot`] values (schema major version, `arity == 2`,
/// endpoints, and `state_hash`) and computes their FR-08 diff report.
pub fn diff_snapshots(
    a: &UniverseSnapshot,
    b: &UniverseSnapshot,
) -> Result<SnapshotDiffReport, MetricsError> {
    let u_a = Universe::from_snapshot_with_retention(a.clone(), RetentionMode::MetricsOnly)?;
    let u_b = Universe::from_snapshot_with_retention(b.clone(), RetentionMode::MetricsOnly)?;
    let report = diff_views(u_a.view(), u_b.view());
    ensure_finite(report.degree_distribution_diff.tvd, "diff.tvd")?;
    ensure_finite(
        report.degree_distribution_diff.mean_degree_a,
        "diff.mean_degree_a",
    )?;
    ensure_finite(
        report.degree_distribution_diff.mean_degree_b,
        "diff.mean_degree_b",
    )?;
    Ok(report)
}

/// Computes the FR-08 comparison report directly over two read-only [`UniverseView`]s.
#[must_use]
pub fn diff_views(a: UniverseView<'_>, b: UniverseView<'_>) -> SnapshotDiffReport {
    let proj_a = GraphProjection::from_view(a);
    let proj_b = GraphProjection::from_view(b);
    let dist_a = proj_a.degree_distribution();
    let dist_b = proj_b.degree_distribution();

    let snapshot_a = SnapshotSummaryMeta {
        step_count: a.step_count(),
        alive_edges: a.alive_edge_count(),
        total_nodes: a.total_node_count(),
        active_nodes: a.active_node_count(),
        state_hash: a.state_hash(),
        wl_hash: compute_wl_hash(a),
        causal_stats: *a.causal_stats(),
    };
    let snapshot_b = SnapshotSummaryMeta {
        step_count: b.step_count(),
        alive_edges: b.alive_edge_count(),
        total_nodes: b.total_node_count(),
        active_nodes: b.active_node_count(),
        state_hash: b.state_hash(),
        wl_hash: compute_wl_hash(b),
        causal_stats: *b.causal_stats(),
    };

    let mut mult_a: BTreeMap<(NodeId, NodeId), u64> = BTreeMap::new();
    let mut ids_a: BTreeSet<EdgeId> = BTreeSet::new();
    for edge in a.alive_edges() {
        let key = (edge.endpoints[0], edge.endpoints[1]);
        let entry = mult_a.entry(key).or_insert(0);
        *entry = entry.saturating_add(1);
        ids_a.insert(edge.id);
    }

    let mut mult_b: BTreeMap<(NodeId, NodeId), u64> = BTreeMap::new();
    let mut ids_b: BTreeSet<EdgeId> = BTreeSet::new();
    for edge in b.alive_edges() {
        let key = (edge.endpoints[0], edge.endpoints[1]);
        let entry = mult_b.entry(key).or_insert(0);
        *entry = entry.saturating_add(1);
        ids_b.insert(edge.id);
    }

    let mut added_endpoints = Vec::new();
    let mut removed_endpoints = Vec::new();
    let mut added_count = 0_u64;
    let mut removed_count = 0_u64;
    let mut common_count = 0_u64;

    let mut iter_a = mult_a.iter().peekable();
    let mut iter_b = mult_b.iter().peekable();
    loop {
        match (iter_a.peek(), iter_b.peek()) {
            (Some(&(&(u_a, v_a), &c_a)), Some(&(&(u_b, v_b), &c_b))) => {
                match (u_a, v_a).cmp(&(u_b, v_b)) {
                    core::cmp::Ordering::Less => {
                        removed_count = removed_count.saturating_add(c_a);
                        removed_endpoints.push(EndpointMultDelta {
                            from: u_a,
                            to: v_a,
                            delta: c_a,
                        });
                        iter_a.next();
                    }
                    core::cmp::Ordering::Greater => {
                        added_count = added_count.saturating_add(c_b);
                        added_endpoints.push(EndpointMultDelta {
                            from: u_b,
                            to: v_b,
                            delta: c_b,
                        });
                        iter_b.next();
                    }
                    core::cmp::Ordering::Equal => {
                        common_count = common_count.saturating_add(c_a.min(c_b));
                        if c_b > c_a {
                            let d = c_b - c_a;
                            added_count = added_count.saturating_add(d);
                            added_endpoints.push(EndpointMultDelta {
                                from: u_a,
                                to: v_a,
                                delta: d,
                            });
                        } else if c_a > c_b {
                            let d = c_a - c_b;
                            removed_count = removed_count.saturating_add(d);
                            removed_endpoints.push(EndpointMultDelta {
                                from: u_a,
                                to: v_a,
                                delta: d,
                            });
                        }
                        iter_a.next();
                        iter_b.next();
                    }
                }
            }
            (Some(&(&(u_a, v_a), &c_a)), None) => {
                removed_count = removed_count.saturating_add(c_a);
                removed_endpoints.push(EndpointMultDelta {
                    from: u_a,
                    to: v_a,
                    delta: c_a,
                });
                iter_a.next();
            }
            (None, Some(&(&(u_b, v_b), &c_b))) => {
                added_count = added_count.saturating_add(c_b);
                added_endpoints.push(EndpointMultDelta {
                    from: u_b,
                    to: v_b,
                    delta: c_b,
                });
                iter_b.next();
            }
            (None, None) => break,
        }
    }

    let symmetric_diff_count = added_count.saturating_add(removed_count);

    let common_edge_ids = ids_a.intersection(&ids_b).count() as u64;
    let only_in_a_edge_ids = (ids_a.len() as u64).saturating_sub(common_edge_ids);
    let only_in_b_edge_ids = (ids_b.len() as u64).saturating_sub(common_edge_ids);

    let mut degree_deltas: BTreeMap<u64, DegreeDelta> = BTreeMap::new();
    let mut deg_keys: BTreeSet<u64> = BTreeSet::new();
    deg_keys.extend(dist_a.histogram.keys().copied());
    deg_keys.extend(dist_b.histogram.keys().copied());
    for deg in deg_keys {
        let count_a = dist_a.histogram.get(&deg).copied().unwrap_or(0);
        let count_b = dist_b.histogram.get(&deg).copied().unwrap_or(0);
        let delta = i128::from(count_b)
            .saturating_sub(i128::from(count_a))
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        degree_deltas.insert(
            deg,
            DegreeDelta {
                count_a,
                count_b,
                delta,
            },
        );
    }

    let tvd = compute_degree_tvd(&dist_a, &dist_b);

    SnapshotDiffReport {
        schema_version: SCHEMA_VERSION.to_owned(),
        snapshot_a,
        snapshot_b,
        edge_multiset_diff: EdgeMultisetDiff {
            symmetric_diff_count,
            added_count,
            removed_count,
            common_count,
            added_endpoints,
            removed_endpoints,
        },
        edge_id_diff: EdgeIdDiff {
            common_edge_ids,
            only_in_a_edge_ids,
            only_in_b_edge_ids,
        },
        degree_distribution_diff: DegreeDistributionDiff {
            tvd,
            max_degree_a: dist_a.max_degree,
            max_degree_b: dist_b.max_degree,
            mean_degree_a: dist_a.mean_degree,
            mean_degree_b: dist_b.mean_degree,
            degree_deltas,
        },
    }
}
