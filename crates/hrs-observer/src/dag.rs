use std::collections::{BTreeMap, BTreeSet, VecDeque};

use hrs_core::{CausalEventRecord, CausalParent, ResolvedProvenance, UniverseView};
use hrs_rules::{EdgeId, EventId, NodeId};

pub const MIN_DAG_FOCUS_EVENTS: usize = 50;
pub const MAX_DAG_FOCUS_EVENTS: usize = 500;
pub const DEFAULT_DAG_FOCUS_EVENTS: usize = 250;
pub const DEFAULT_NEIGHBORHOOD_HOPS: u32 = 4;

/// Optional external perturbation edge marker (supplied in Fork & Flip mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalPerturbationHint {
    pub edge_id: EdgeId,
    pub birth_depth: u64,
    pub endpoints: [NodeId; 2],
}

/// Configuration for building the bounded causal DAG focus slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DagFocusConfig {
    pub max_events: usize,
    pub selected_event: Option<EventId>,
    pub use_neighborhood: bool,
    pub neighborhood_hops: u32,
    pub external_perturbation: Option<ExternalPerturbationHint>,
}

impl Default for DagFocusConfig {
    fn default() -> Self {
        Self {
            max_events: DEFAULT_DAG_FOCUS_EVENTS,
            selected_event: None,
            use_neighborhood: false,
            neighborhood_hops: DEFAULT_NEIGHBORHOOD_HOPS,
            external_perturbation: None,
        }
    }
}

/// Stable identifier for a node in the causal DAG focus view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DagNodeId {
    SeedRoot,
    Event(EventId),
    ExternalPerturbation(EdgeId),
    TruncatedAncestor(EventId),
}

/// Explicit 4-state causal provenance taxonomy rendered in the DAG view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DagNodeKind {
    Seed,
    Event(CausalEventRecord),
    ExternalPerturbation { edge_id: EdgeId, birth_depth: u64 },
    TruncatedAncestor { missing_parent_id: EventId },
}

/// One positioned node inside [`DagFocusModel`].
#[derive(Debug, Clone, PartialEq)]
pub struct DagNode {
    pub id: DagNodeId,
    pub kind: DagNodeKind,
    pub layer: u64,
    pub lane: u32,
    pub outside_focus_parents: u64,
    pub is_selected: bool,
}

/// Directed causal edge between two nodes inside [`DagFocusModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DagEdge {
    pub from: DagNodeId,
    pub to: DagNodeId,
}

/// Counts of alive graph edges grouped by resolved provenance (`causal-history-retention`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveProvenanceCounts {
    pub seed: u64,
    pub event: u64,
    pub external_perturbation: u64,
    pub truncated_ancestor: u64,
}

/// Bounded read-only causal DAG focus model (`INV-05`, `observer-projection-sandbox`).
#[derive(Debug, Clone, PartialEq)]
pub struct DagFocusModel {
    pub nodes: Vec<DagNode>,
    pub edges: Vec<DagEdge>,
    pub layers: Vec<u64>,
    pub retained_events: u64,
    pub focused_events: usize,
    pub window_floor: Option<EventId>,
    pub is_complete: bool,
    pub live_provenance: LiveProvenanceCounts,
    pub has_seed_node: bool,
    pub has_perturbation_node: bool,
    pub has_truncated_ancestor: bool,
}

impl DagFocusModel {
    /// Builds a bounded causal DAG focus slice strictly from [`UniverseView`] (`INV-05`).
    #[must_use]
    pub fn build(view: UniverseView<'_>, cfg: &DagFocusConfig) -> Self {
        let mut live_provenance = LiveProvenanceCounts::default();
        let mut alive_perturbation_edges: Vec<(EdgeId, u64)> = Vec::new();
        for edge in view.alive_edges() {
            match view.resolve_edge_provenance(edge.id) {
                Some(ResolvedProvenance::Seed) => {
                    live_provenance.seed = live_provenance.seed.saturating_add(1);
                }
                Some(ResolvedProvenance::Event(_)) => {
                    live_provenance.event = live_provenance.event.saturating_add(1);
                }
                Some(ResolvedProvenance::ExternalPerturbation) => {
                    live_provenance.external_perturbation =
                        live_provenance.external_perturbation.saturating_add(1);
                    alive_perturbation_edges.push((edge.id, edge.birth_depth));
                }
                Some(ResolvedProvenance::TruncatedAncestor) => {
                    live_provenance.truncated_ancestor =
                        live_provenance.truncated_ancestor.saturating_add(1);
                }
                None => {}
            }
        }

        let history = view.history();
        let retained_events = history.retained_len();
        let window_floor = history.window_floor();
        let is_complete = history.is_complete();
        let all_events = history.events();
        let max_events = cfg
            .max_events
            .clamp(MIN_DAG_FOCUS_EVENTS, MAX_DAG_FOCUS_EVENTS);

        let focus_records = select_focus_events(&all_events, cfg, max_events);
        let focus_ids: BTreeSet<EventId> = focus_records.iter().map(|r| r.id).collect();
        let focused_events = focus_records.len();

        let mut nodes_map: BTreeMap<DagNodeId, DagNode> = BTreeMap::new();
        let mut edges_set: BTreeSet<DagEdge> = BTreeSet::new();

        // Insert any alive ExternalPerturbation edges even before they are consumed by an event.
        for (edge_id, birth_depth) in alive_perturbation_edges {
            let id = DagNodeId::ExternalPerturbation(edge_id);
            nodes_map.entry(id).or_insert(DagNode {
                id,
                kind: DagNodeKind::ExternalPerturbation {
                    edge_id,
                    birth_depth,
                },
                layer: birth_depth,
                lane: 0,
                outside_focus_parents: 0,
                is_selected: false,
            });
        }

        let ext_hint = cfg.external_perturbation;
        for rec in &focus_records {
            let ev_node_id = DagNodeId::Event(rec.id);
            let mut outside_focus_parents = 0_u64;
            let mut consumed_perturbation = false;

            if let Some(hint) = ext_hint
                && rec.consumed_edges.contains(&hint.edge_id)
            {
                let p_id = DagNodeId::ExternalPerturbation(hint.edge_id);
                nodes_map.entry(p_id).or_insert(DagNode {
                    id: p_id,
                    kind: DagNodeKind::ExternalPerturbation {
                        edge_id: hint.edge_id,
                        birth_depth: hint.birth_depth,
                    },
                    layer: hint.birth_depth,
                    lane: 0,
                    outside_focus_parents: 0,
                    is_selected: false,
                });
                edges_set.insert(DagEdge {
                    from: p_id,
                    to: ev_node_id,
                });
                consumed_perturbation = true;
            }

            for &pid in &rec.parent_events {
                if focus_ids.contains(&pid) {
                    edges_set.insert(DagEdge {
                        from: DagNodeId::Event(pid),
                        to: ev_node_id,
                    });
                } else {
                    match history.resolve_event_ref(pid) {
                        CausalParent::TruncatedAncestor => {
                            let trunc_id = DagNodeId::TruncatedAncestor(pid);
                            nodes_map.entry(trunc_id).or_insert(DagNode {
                                id: trunc_id,
                                kind: DagNodeKind::TruncatedAncestor {
                                    missing_parent_id: pid,
                                },
                                layer: rec.birth_depth.saturating_sub(1),
                                lane: 0,
                                outside_focus_parents: 0,
                                is_selected: false,
                            });
                            edges_set.insert(DagEdge {
                                from: trunc_id,
                                to: ev_node_id,
                            });
                        }
                        CausalParent::Event(_) => {
                            outside_focus_parents = outside_focus_parents.saturating_add(1);
                        }
                    }
                }
            }

            // Connect initial seed-fed events to SeedRoot (never conflate truncated ancestors).
            let consumed_only_perturbation = consumed_perturbation
                && ext_hint.is_some_and(|h| rec.consumed_edges.iter().all(|&e| e == h.edge_id));
            if rec.birth_depth == 1 && rec.parent_events.is_empty() && !consumed_only_perturbation {
                let seed_id = DagNodeId::SeedRoot;
                nodes_map.entry(seed_id).or_insert(DagNode {
                    id: seed_id,
                    kind: DagNodeKind::Seed,
                    layer: 0,
                    lane: 0,
                    outside_focus_parents: 0,
                    is_selected: false,
                });
                edges_set.insert(DagEdge {
                    from: seed_id,
                    to: ev_node_id,
                });
            }

            nodes_map.insert(
                ev_node_id,
                DagNode {
                    id: ev_node_id,
                    kind: DagNodeKind::Event(rec.clone()),
                    layer: rec.birth_depth,
                    lane: 0,
                    outside_focus_parents,
                    is_selected: cfg.selected_event == Some(rec.id),
                },
            );
        }

        // Surface SeedRoot even at step 0 when alive seed edges exist.
        if nodes_map.is_empty() && live_provenance.seed > 0 {
            nodes_map.insert(
                DagNodeId::SeedRoot,
                DagNode {
                    id: DagNodeId::SeedRoot,
                    kind: DagNodeKind::Seed,
                    layer: 0,
                    lane: 0,
                    outside_focus_parents: 0,
                    is_selected: false,
                },
            );
        }

        // Also attach SeedRoot if alive edges include Seed provenance alongside non-seed nodes.
        if live_provenance.seed > 0
            && !nodes_map.contains_key(&DagNodeId::SeedRoot)
            && focus_records.is_empty()
        {
            nodes_map.insert(
                DagNodeId::SeedRoot,
                DagNode {
                    id: DagNodeId::SeedRoot,
                    kind: DagNodeKind::Seed,
                    layer: 0,
                    lane: 0,
                    outside_focus_parents: 0,
                    is_selected: false,
                },
            );
        }

        // Group by layer deterministically and assign horizontal lanes.
        let mut by_layer: BTreeMap<u64, Vec<DagNodeId>> = BTreeMap::new();
        let mut has_seed_node = false;
        let mut has_perturbation_node = false;
        let mut has_truncated_ancestor = false;

        for node in nodes_map.values() {
            match node.kind {
                DagNodeKind::Seed => has_seed_node = true,
                DagNodeKind::ExternalPerturbation { .. } => has_perturbation_node = true,
                DagNodeKind::TruncatedAncestor { .. } => has_truncated_ancestor = true,
                DagNodeKind::Event(_) => {}
            }
            by_layer.entry(node.layer).or_default().push(node.id);
        }

        let layers: Vec<u64> = by_layer.keys().copied().collect();
        for ids in by_layer.values() {
            for (lane_idx, nid) in ids.iter().enumerate() {
                if let Some(node) = nodes_map.get_mut(nid) {
                    node.lane = u32::try_from(lane_idx).unwrap_or(u32::MAX);
                }
            }
        }

        Self {
            nodes: nodes_map.into_values().collect(),
            edges: edges_set.into_iter().collect(),
            layers,
            retained_events,
            focused_events,
            window_floor,
            is_complete,
            live_provenance,
            has_seed_node,
            has_perturbation_node,
            has_truncated_ancestor,
        }
    }
}

fn select_focus_events(
    all_events: &[CausalEventRecord],
    cfg: &DagFocusConfig,
    max_events: usize,
) -> Vec<CausalEventRecord> {
    if all_events.is_empty() {
        return Vec::new();
    }

    if cfg.use_neighborhood
        && let Some(selected) = cfg.selected_event
        && all_events.binary_search_by_key(&selected, |e| e.id).is_ok()
    {
        let mut children: BTreeMap<EventId, Vec<EventId>> = BTreeMap::new();
        let by_id: BTreeMap<EventId, &CausalEventRecord> =
            all_events.iter().map(|r| (r.id, r)).collect();
        for rec in all_events {
            for &pid in &rec.parent_events {
                if by_id.contains_key(&pid) {
                    children.entry(pid).or_default().push(rec.id);
                }
            }
        }

        let mut picked = BTreeSet::new();
        let mut queue = VecDeque::new();
        picked.insert(selected);
        queue.push_back((selected, 0_u32));

        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= cfg.neighborhood_hops || picked.len() >= max_events {
                continue;
            }
            if let Some(rec) = by_id.get(&cur) {
                for &pid in &rec.parent_events {
                    if picked.len() >= max_events {
                        break;
                    }
                    if by_id.contains_key(&pid) && picked.insert(pid) {
                        queue.push_back((pid, depth + 1));
                    }
                }
            }
            if let Some(kids) = children.get(&cur) {
                for &kid in kids {
                    if picked.len() >= max_events {
                        break;
                    }
                    if picked.insert(kid) {
                        queue.push_back((kid, depth + 1));
                    }
                }
            }
        }

        return picked
            .into_iter()
            .filter_map(|id| by_id.get(&id).copied().cloned())
            .collect();
    }

    // Default: newest `max_events` retained events in ascending EventId order.
    let start = all_events.len().saturating_sub(max_events);
    all_events[start..].to_vec()
}
