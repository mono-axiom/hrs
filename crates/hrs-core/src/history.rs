use std::collections::VecDeque;

use hrs_rules::{EdgeId, EventId, NodeId};
use serde::{Deserialize, Serialize};

use crate::config::RetentionMode;
use crate::error::CoreError;
use crate::snapshot::SnapshotHistory;
use crate::state::EdgeProvenance;

/// `O(1)` causal DAG summary counters maintained identically across all three
/// retention modes (`causal-history-retention`).
///
/// `total_causal_edges` counts deduplicated directed event-to-event edges
/// `(parent_event_id -> event_id)` where parent provenance is `EdgeProvenance::Event`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CausalDagStats {
    pub max_causal_depth: u64,
    pub total_events: u64,
    pub total_causal_edges: u64,
}

impl CausalDagStats {
    /// Updates counters after committing a single rewrite event with deduplicated
    /// `parent_event_count` and computed `event_birth_depth`.
    pub fn record_event(
        &mut self,
        event_birth_depth: u64,
        parent_event_count: u64,
    ) -> Result<(), CoreError> {
        self.max_causal_depth = self.max_causal_depth.max(event_birth_depth);
        self.total_events = self
            .total_events
            .checked_add(1)
            .ok_or(CoreError::Overflow("total_events"))?;
        self.total_causal_edges = self
            .total_causal_edges
            .checked_add(parent_event_count)
            .ok_or(CoreError::Overflow("total_causal_edges"))?;
        Ok(())
    }
}

/// Recorded rewrite event entry stored by `SlidingWindow` and `Full` retention.
///
/// `parent_events` is sorted ascending and deduplicated to match
/// `CausalDagStats::total_causal_edges` 1:1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CausalEventRecord {
    pub id: EventId,
    pub step_index: u64,
    pub consumed_edges: Vec<EdgeId>,
    pub created_edges: Vec<EdgeId>,
    pub created_nodes: Vec<NodeId>,
    pub parent_events: Vec<EventId>,
    pub birth_depth: u64,
}

/// Resolved provenance of an alive edge after accounting for history retention.
///
/// Upstream event IDs older than the retained window resolve to
/// [`ResolvedProvenance::TruncatedAncestor`] — never `Seed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedProvenance {
    Seed,
    Event(EventId),
    ExternalPerturbation,
    TruncatedAncestor,
}

/// Resolved parent event reference for an event in the causal DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CausalParent {
    Event(EventId),
    TruncatedAncestor,
}

/// Internal three-tier causal event storage.
#[derive(Debug, Clone)]
pub(crate) enum CausalHistory {
    MetricsOnly,
    SlidingWindow {
        capacity: u64,
        events: VecDeque<CausalEventRecord>,
        window_floor: Option<EventId>,
    },
    Full {
        events: Vec<CausalEventRecord>,
        window_floor: Option<EventId>,
        complete: bool,
    },
}

impl CausalHistory {
    pub fn new(mode: RetentionMode) -> Self {
        match mode {
            RetentionMode::MetricsOnly => Self::MetricsOnly,
            RetentionMode::SlidingWindow { capacity } => Self::SlidingWindow {
                capacity,
                events: VecDeque::new(),
                window_floor: None,
            },
            RetentionMode::Full => Self::Full {
                events: Vec::new(),
                window_floor: None,
                complete: true,
            },
        }
    }

    pub fn from_snapshot_history(
        history: Option<&SnapshotHistory>,
        target_mode: RetentionMode,
        next_event_id: EventId,
    ) -> Self {
        match target_mode {
            RetentionMode::MetricsOnly => Self::MetricsOnly,
            RetentionMode::SlidingWindow { capacity } => match history {
                Some(sh) => {
                    let mut events = VecDeque::new();
                    let mut window_floor = sh.window_floor;
                    if capacity == 0 {
                        if next_event_id.0 > 0 {
                            window_floor = Some(next_event_id);
                        }
                    } else {
                        let cap_len = sh.events.len() as u64;
                        let skip = cap_len.saturating_sub(capacity) as usize;
                        for rec in sh.events.iter().skip(skip) {
                            events.push_back(rec.clone());
                        }
                        if skip > 0 {
                            window_floor = events.front().map(|e| e.id);
                        }
                    }
                    Self::SlidingWindow {
                        capacity,
                        events,
                        window_floor,
                    }
                }
                None => Self::SlidingWindow {
                    capacity,
                    events: VecDeque::new(),
                    window_floor: (next_event_id.0 > 0).then_some(next_event_id),
                },
            },
            RetentionMode::Full => match history {
                Some(sh) => Self::Full {
                    events: sh.events.clone(),
                    window_floor: sh.window_floor,
                    complete: sh.complete,
                },
                None => Self::Full {
                    events: Vec::new(),
                    window_floor: (next_event_id.0 > 0).then_some(next_event_id),
                    complete: next_event_id.0 == 0,
                },
            },
        }
    }

    pub fn mode(&self) -> RetentionMode {
        match self {
            Self::MetricsOnly => RetentionMode::MetricsOnly,
            Self::SlidingWindow { capacity, .. } => RetentionMode::SlidingWindow {
                capacity: *capacity,
            },
            Self::Full { .. } => RetentionMode::Full,
        }
    }

    pub fn is_metrics_only(&self) -> bool {
        matches!(self, Self::MetricsOnly)
    }

    pub fn full_len(&self) -> u64 {
        match self {
            Self::Full { events, .. } => events.len() as u64,
            _ => 0,
        }
    }

    pub fn window_floor(&self) -> Option<EventId> {
        match self {
            Self::MetricsOnly => None,
            Self::SlidingWindow { window_floor, .. } => *window_floor,
            Self::Full { window_floor, .. } => *window_floor,
        }
    }

    pub fn retained_len(&self) -> u64 {
        match self {
            Self::MetricsOnly => 0,
            Self::SlidingWindow { events, .. } => events.len() as u64,
            Self::Full { events, .. } => events.len() as u64,
        }
    }

    pub fn is_complete(&self) -> bool {
        match self {
            Self::Full { complete, .. } => *complete,
            _ => false,
        }
    }

    /// Records a newly committed rewrite event into the active retention tier.
    pub fn push_event(&mut self, record: CausalEventRecord) {
        match self {
            Self::MetricsOnly => {}
            Self::SlidingWindow {
                capacity,
                events,
                window_floor,
            } => {
                if *capacity == 0 {
                    *window_floor = record.id.next_checked().or(Some(record.id));
                    return;
                }
                while events.len() as u64 >= *capacity {
                    events.pop_front();
                }
                events.push_back(record);
                // Keep window_floor pinned to the oldest retained event ID when truncating.
                if let Some(front) = events.front() {
                    *window_floor = match *window_floor {
                        Some(existing) if existing > front.id => Some(existing),
                        _ => Some(front.id),
                    };
                }
            }
            Self::Full { events, .. } => {
                events.push(record);
            }
        }
    }

    pub fn get_event(&self, event_id: EventId) -> Option<&CausalEventRecord> {
        match self {
            Self::MetricsOnly => None,
            Self::SlidingWindow { events, .. } => {
                let (head, tail) = events.as_slices();
                if let Ok(idx) = head.binary_search_by_key(&event_id, |r| r.id) {
                    Some(&head[idx])
                } else if let Ok(idx) = tail.binary_search_by_key(&event_id, |r| r.id) {
                    Some(&tail[idx])
                } else {
                    None
                }
            }
            Self::Full { events, .. } => events
                .binary_search_by_key(&event_id, |r| r.id)
                .ok()
                .map(|idx| &events[idx]),
        }
    }

    pub fn resolve_provenance(&self, provenance: EdgeProvenance) -> ResolvedProvenance {
        match provenance {
            EdgeProvenance::Seed => ResolvedProvenance::Seed,
            EdgeProvenance::ExternalPerturbation => ResolvedProvenance::ExternalPerturbation,
            EdgeProvenance::Event(event_id) => match self.resolve_event_ref(event_id) {
                CausalParent::Event(id) => ResolvedProvenance::Event(id),
                CausalParent::TruncatedAncestor => ResolvedProvenance::TruncatedAncestor,
            },
        }
    }

    pub fn resolve_event_ref(&self, event_id: EventId) -> CausalParent {
        match self {
            Self::MetricsOnly => CausalParent::TruncatedAncestor,
            Self::SlidingWindow {
                capacity,
                window_floor,
                ..
            } => {
                if *capacity == 0 {
                    return CausalParent::TruncatedAncestor;
                }
                if let Some(floor) = *window_floor
                    && event_id < floor
                {
                    return CausalParent::TruncatedAncestor;
                }
                if self.get_event(event_id).is_some() {
                    CausalParent::Event(event_id)
                } else {
                    CausalParent::TruncatedAncestor
                }
            }
            Self::Full { window_floor, .. } => {
                if let Some(floor) = *window_floor
                    && event_id < floor
                {
                    return CausalParent::TruncatedAncestor;
                }
                if self.get_event(event_id).is_some() {
                    CausalParent::Event(event_id)
                } else {
                    CausalParent::TruncatedAncestor
                }
            }
        }
    }

    pub fn events_vec(&self) -> Vec<CausalEventRecord> {
        match self {
            Self::MetricsOnly => Vec::new(),
            Self::SlidingWindow { events, .. } => events.iter().cloned().collect(),
            Self::Full { events, .. } => events.clone(),
        }
    }

    pub fn to_snapshot_history(&self) -> Option<SnapshotHistory> {
        match self {
            Self::MetricsOnly => None,
            Self::SlidingWindow {
                events,
                window_floor,
                ..
            } => Some(SnapshotHistory {
                window_floor: *window_floor,
                complete: false,
                events: events.iter().cloned().collect(),
            }),
            Self::Full {
                events,
                window_floor,
                complete,
            } => Some(SnapshotHistory {
                window_floor: *window_floor,
                complete: *complete,
                events: events.clone(),
            }),
        }
    }
}
