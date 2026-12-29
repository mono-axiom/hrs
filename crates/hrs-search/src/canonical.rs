use std::collections::{BTreeSet, VecDeque};

use hrs_rules::{CompiledRule, RhsEndpoint, RuleSpec, SCHEMA_VERSION, VarId};

use crate::config::CandidateFilterConfig;
use crate::error::SearchError;

/// Canonical-form-ready representation of a binary directed rewrite rule.
///
/// Edge lists are stored as `Vec<[u32; 2]>` to preserve exact multiset multiplicity
/// (required for conservative Fallback1 rules with duplicate template edges).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryRuleTemplate {
    pub injective: bool,
    pub lhs_var_count: u32,
    pub new_var_count: u32,
    pub lhs: Vec<[u32; 2]>,
    pub rhs: Vec<[u32; 2]>,
}

/// Bijective canonical ASCII rule key encoding `injective`, variable counts,
/// canonical sorted LHS edges, and canonical sorted RHS edges.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CanonicalRuleKey(pub String);

impl CanonicalRuleKey {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Result of synchronous `(LHS, RHS)` canonicalization and reverse-dual dedup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalRule {
    pub key: CanonicalRuleKey,
    pub template: BinaryRuleTemplate,
    pub reversed_from_input: bool,
}

/// Explicit reason a candidate template was rejected by the search filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FilterRejection {
    StrictNoOp,
    LhsDisconnectedOrInvalid,
    SelfLoopInLhs,
    SelfLoopInRhs,
    DuplicateLhsEdge,
    DuplicateRhsEdge,
    EmptyRhs,
    UnusedNewVar,
    RhsDisconnected,
    RhsDetachedFromLhs,
}

impl FilterRejection {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StrictNoOp => "strict_no_op",
            Self::LhsDisconnectedOrInvalid => "lhs_disconnected_or_invalid",
            Self::SelfLoopInLhs => "self_loop_in_lhs",
            Self::SelfLoopInRhs => "self_loop_in_rhs",
            Self::DuplicateLhsEdge => "duplicate_lhs_edge",
            Self::DuplicateRhsEdge => "duplicate_rhs_edge",
            Self::EmptyRhs => "empty_rhs",
            Self::UnusedNewVar => "unused_new_var",
            Self::RhsDisconnected => "rhs_disconnected",
            Self::RhsDetachedFromLhs => "rhs_detached_from_lhs",
        }
    }
}

/// Returns `true` strictly iff `new_var_count == 0` AND under the SAME variable
/// labeling (identity permutation, no edge reversal), the sorted edge multiset of
/// `lhs` equals the sorted edge multiset of `rhs` (`canonical-rule-dedup` Contract 1).
///
/// Path reversal `[(0,1),(1,2)] -> [(2,1),(1,0)]` returns `false` and is retained.
#[must_use]
pub fn is_strict_noop(tpl: &BinaryRuleTemplate) -> bool {
    if tpl.new_var_count != 0 || tpl.lhs.len() != tpl.rhs.len() {
        return false;
    }
    let mut lhs_sorted = tpl.lhs.clone();
    let mut rhs_sorted = tpl.rhs.clone();
    lhs_sorted.sort_unstable();
    rhs_sorted.sort_unstable();
    lhs_sorted == rhs_sorted
}

/// Validates a template against the configurable `hrs-search` candidate filter
/// (never performs static termination or blowup pre-pruning).
pub fn check_candidate_filter(
    tpl: &BinaryRuleTemplate,
    filter: &CandidateFilterConfig,
) -> Result<(), FilterRejection> {
    if !is_lhs_valid_and_weakly_connected(tpl.lhs_var_count, &tpl.lhs) {
        return Err(FilterRejection::LhsDisconnectedOrInvalid);
    }

    if is_strict_noop(tpl) {
        return Err(FilterRejection::StrictNoOp);
    }

    let total_vars = match tpl.lhs_var_count.checked_add(tpl.new_var_count) {
        Some(v) => v,
        None => return Err(FilterRejection::LhsDisconnectedOrInvalid),
    };
    if tpl
        .rhs
        .iter()
        .any(|&[u, v]| u >= total_vars || v >= total_vars)
    {
        return Err(FilterRejection::LhsDisconnectedOrInvalid);
    }

    if !filter.allow_self_loops {
        if tpl.lhs.iter().any(|&[u, v]| u == v) {
            return Err(FilterRejection::SelfLoopInLhs);
        }
        if tpl.rhs.iter().any(|&[u, v]| u == v) {
            return Err(FilterRejection::SelfLoopInRhs);
        }
    }

    if !filter.allow_duplicate_lhs_edges && has_duplicate_edge(&tpl.lhs) {
        return Err(FilterRejection::DuplicateLhsEdge);
    }
    if !filter.allow_duplicate_rhs_edges && has_duplicate_edge(&tpl.rhs) {
        return Err(FilterRejection::DuplicateRhsEdge);
    }

    if filter.require_all_new_vars_used && tpl.new_var_count > 0 {
        let mut used_new = vec![false; tpl.new_var_count as usize];
        for &[u, v] in &tpl.rhs {
            if u >= tpl.lhs_var_count {
                used_new[(u - tpl.lhs_var_count) as usize] = true;
            }
            if v >= tpl.lhs_var_count {
                used_new[(v - tpl.lhs_var_count) as usize] = true;
            }
        }
        if used_new.iter().any(|&used| !used) {
            return Err(FilterRejection::UnusedNewVar);
        }
    }

    if filter.require_rhs_weakly_connected {
        if tpl.rhs.is_empty() {
            return Err(FilterRejection::EmptyRhs);
        }
        let mut v_rhs = BTreeSet::new();
        let mut has_lhs_anchor = false;
        for &[u, v] in &tpl.rhs {
            v_rhs.insert(u);
            v_rhs.insert(v);
            if u < tpl.lhs_var_count || v < tpl.lhs_var_count {
                has_lhs_anchor = true;
            }
        }
        if !has_lhs_anchor {
            return Err(FilterRejection::RhsDetachedFromLhs);
        }
        if !is_edge_subgraph_weakly_connected(&tpl.rhs, &v_rhs) {
            return Err(FilterRejection::RhsDisconnected);
        }
    }

    Ok(())
}

/// Checks whether a sorted multiset `edges` contains at least one repeated `[u, v]`.
#[must_use]
pub fn has_duplicate_edge(edges: &[[u32; 2]]) -> bool {
    if edges.len() < 2 {
        return false;
    }
    let mut sorted = edges.to_vec();
    sorted.sort_unstable();
    sorted.windows(2).any(|w| w[0] == w[1])
}

/// Checks whether `lhs` uses every variable in `0..lhs_var_count` and is weakly connected.
#[must_use]
pub fn is_lhs_valid_and_weakly_connected(lhs_var_count: u32, lhs: &[[u32; 2]]) -> bool {
    if lhs_var_count == 0 || lhs.is_empty() {
        return false;
    }
    let mut present = BTreeSet::new();
    for &[u, v] in lhs {
        if u >= lhs_var_count || v >= lhs_var_count {
            return false;
        }
        present.insert(u);
        present.insert(v);
    }
    if present.len() as u64 != u64::from(lhs_var_count) {
        return false;
    }
    is_edge_subgraph_weakly_connected(lhs, &present)
}

fn is_edge_subgraph_weakly_connected(edges: &[[u32; 2]], vertices: &BTreeSet<u32>) -> bool {
    let Some(&start) = vertices.first() else {
        return false;
    };
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);
    while let Some(cur) = queue.pop_front() {
        for &[u, v] in edges {
            if u == cur && visited.insert(v) {
                queue.push_back(v);
            } else if v == cur && visited.insert(u) {
                queue.push_back(u);
            }
        }
    }
    visited.len() == vertices.len()
}

/// Computes the exact synchronous canonical representative of `(LHS, RHS)` under
/// `S_n × S_k × Z_2` (existing var relabeling, new var relabeling, and simultaneous
/// full-edge reversal `(u, v) <-> (v, u)`).
///
/// Preserves exact edge multiset multiplicity using sorted `Vec<[u32; 2]>`.
#[must_use]
pub fn canonicalize_rule(tpl: &BinaryRuleTemplate) -> CanonicalRule {
    let n = tpl.lhs_var_count as usize;
    let k = tpl.new_var_count as usize;

    let mut best_lhs: Option<Vec<[u32; 2]>> = None;
    let mut best_rhs: Vec<[u32; 2]> = Vec::new();
    let mut best_rev = false;

    let mut lhs_perm: Vec<u32> = (0..n as u32).collect();
    let mut new_perm: Vec<u32> = (0..k as u32).collect();
    let mut lhs_buf = Vec::with_capacity(tpl.lhs.len());
    let mut rhs_buf = Vec::with_capacity(tpl.rhs.len());

    let mut lhs_perms = Vec::new();
    collect_permutations(&mut lhs_perm, 0, &mut lhs_perms);
    let mut new_perms = Vec::new();
    collect_permutations(&mut new_perm, 0, &mut new_perms);

    for rev in [false, true] {
        for pi_lhs in &lhs_perms {
            lhs_buf.clear();
            for &[u, v] in &tpl.lhs {
                let mu = pi_lhs[u as usize];
                let mv = pi_lhs[v as usize];
                if rev {
                    lhs_buf.push([mv, mu]);
                } else {
                    lhs_buf.push([mu, mv]);
                }
            }
            lhs_buf.sort_unstable();

            if let Some(ref cur_best_lhs) = best_lhs
                && lhs_buf > *cur_best_lhs
            {
                continue;
            }

            for pi_new in &new_perms {
                rhs_buf.clear();
                for &[u, v] in &tpl.rhs {
                    let mu = map_var(u, tpl.lhs_var_count, pi_lhs, pi_new);
                    let mv = map_var(v, tpl.lhs_var_count, pi_lhs, pi_new);
                    if rev {
                        rhs_buf.push([mv, mu]);
                    } else {
                        rhs_buf.push([mu, mv]);
                    }
                }
                rhs_buf.sort_unstable();

                let replace = match &best_lhs {
                    None => true,
                    Some(cur_best_lhs) => {
                        lhs_buf < *cur_best_lhs || (lhs_buf == *cur_best_lhs && rhs_buf < best_rhs)
                    }
                };

                if replace {
                    best_lhs = Some(lhs_buf.clone());
                    best_rhs.clone_from(&rhs_buf);
                    best_rev = rev;
                }
            }
        }
    }

    let canonical_lhs = best_lhs.unwrap_or_default();
    let canonical = BinaryRuleTemplate {
        injective: tpl.injective,
        lhs_var_count: tpl.lhs_var_count,
        new_var_count: tpl.new_var_count,
        lhs: canonical_lhs,
        rhs: best_rhs,
    };
    let key = format_canonical_key(&canonical);

    CanonicalRule {
        key,
        template: canonical,
        reversed_from_input: best_rev,
    }
}

/// Computes the exact canonical LHS shape under `S_n × Z_2` (simultaneous relabeling
/// and full-edge reversal), preserving edge multiset multiplicity.
#[must_use]
pub fn canonicalize_lhs(lhs_var_count: u32, lhs: &[[u32; 2]]) -> Vec<[u32; 2]> {
    let n = lhs_var_count as usize;
    let mut perm: Vec<u32> = (0..n as u32).collect();
    let mut perms = Vec::new();
    collect_permutations(&mut perm, 0, &mut perms);

    let mut best: Option<Vec<[u32; 2]>> = None;
    let mut buf = Vec::with_capacity(lhs.len());

    for rev in [false, true] {
        for pi in &perms {
            buf.clear();
            for &[u, v] in lhs {
                let mu = pi[u as usize];
                let mv = pi[v as usize];
                if rev {
                    buf.push([mv, mu]);
                } else {
                    buf.push([mu, mv]);
                }
            }
            buf.sort_unstable();
            if best.as_ref().is_none_or(|b| buf < *b) {
                best = Some(buf.clone());
            }
        }
    }
    best.unwrap_or_default()
}

/// Formats a bijective deterministic ASCII key for a canonicalized template.
#[must_use]
pub fn format_canonical_key(tpl: &BinaryRuleTemplate) -> CanonicalRuleKey {
    let mut out = format!(
        "inj{}|v{}+{}|",
        u8::from(tpl.injective),
        tpl.lhs_var_count,
        tpl.new_var_count
    );
    write_edge_list(&mut out, &tpl.lhs);
    out.push_str("=>");
    write_edge_list(&mut out, &tpl.rhs);
    CanonicalRuleKey(out)
}

/// Formats a compact ASCII identifier for a canonical LHS shape.
#[must_use]
pub fn format_lhs_shape_id(lhs_var_count: u32, canonical_lhs: &[[u32; 2]]) -> String {
    let mut out = format!("v{lhs_var_count}|");
    write_edge_list(&mut out, canonical_lhs);
    out
}

/// Converts a [`BinaryRuleTemplate`] into a validated-ready [`RuleSpec`] preserving
/// exact edge ordering and sequential new variable identifiers (`lhs_var_count..`).
#[must_use]
pub fn template_to_rule_spec(tpl: &BinaryRuleTemplate, name: Option<String>) -> RuleSpec {
    let new_vars = (0..tpl.new_var_count)
        .map(|slot| VarId(tpl.lhs_var_count + slot))
        .collect();
    let lhs = tpl
        .lhs
        .iter()
        .map(|&[u, v]| vec![VarId(u), VarId(v)])
        .collect();
    let rhs = tpl
        .rhs
        .iter()
        .map(|&[u, v]| vec![VarId(u), VarId(v)])
        .collect();

    RuleSpec {
        schema_version: SCHEMA_VERSION.to_owned(),
        name,
        arity: 2,
        injective: tpl.injective,
        lhs_var_count: tpl.lhs_var_count,
        new_vars,
        lhs,
        rhs,
    }
}

/// Validates and canonicalizes an arbitrary [`RuleSpec`] (normalizing any arbitrary
/// `new_vars` IDs onto contiguous slot indices `lhs_var_count..`).
pub fn canonicalize_rule_spec(spec: &RuleSpec) -> Result<CanonicalRule, SearchError> {
    let compiled = CompiledRule::try_from(spec.clone())?;
    let lhs_var_count = compiled.lhs_var_count();
    let lhs = compiled.lhs_edges().to_vec();
    let rhs = compiled
        .rhs_edges()
        .iter()
        .map(|&[u, v]| {
            let mu = match u {
                RhsEndpoint::LhsVar(idx) => idx,
                RhsEndpoint::NewVar(slot) => lhs_var_count + slot,
            };
            let mv = match v {
                RhsEndpoint::LhsVar(idx) => idx,
                RhsEndpoint::NewVar(slot) => lhs_var_count + slot,
            };
            [mu, mv]
        })
        .collect();

    let tpl = BinaryRuleTemplate {
        injective: compiled.injective(),
        lhs_var_count,
        new_var_count: compiled.new_var_count(),
        lhs,
        rhs,
    };
    Ok(canonicalize_rule(&tpl))
}

/// Constructs the exact reverse-dual `RuleSpec` (`[u, v] -> [v, u]`) preserving
/// exact declared LHS/RHS edge order and `new_vars`.
pub fn reverse_dual_rule_spec(spec: &RuleSpec) -> Result<RuleSpec, SearchError> {
    let _ = CompiledRule::try_from(spec.clone())?;
    let lhs = spec.lhs.iter().map(|e| vec![e[1], e[0]]).collect();
    let rhs = spec.rhs.iter().map(|e| vec![e[1], e[0]]).collect();
    let name = spec.name.as_ref().map(|s| format!("{s} [R^rev]"));

    let rev = RuleSpec {
        schema_version: spec.schema_version.clone(),
        name,
        arity: spec.arity,
        injective: spec.injective,
        lhs_var_count: spec.lhs_var_count,
        new_vars: spec.new_vars.clone(),
        lhs,
        rhs,
    };
    let _ = CompiledRule::try_from(rev.clone())?;
    Ok(rev)
}

fn map_var(var: u32, lhs_var_count: u32, pi_lhs: &[u32], pi_new: &[u32]) -> u32 {
    if var < lhs_var_count {
        pi_lhs[var as usize]
    } else {
        lhs_var_count + pi_new[(var - lhs_var_count) as usize]
    }
}

fn collect_permutations(cur: &mut [u32], start: usize, out: &mut Vec<Vec<u32>>) {
    if start == cur.len() {
        out.push(cur.to_vec());
        return;
    }
    for i in start..cur.len() {
        cur.swap(start, i);
        collect_permutations(cur, start + 1, out);
        cur.swap(start, i);
    }
}

fn write_edge_list(out: &mut String, edges: &[[u32; 2]]) {
    use core::fmt::Write as _;
    for (idx, &[u, v]) in edges.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{u}>{v}");
    }
}
