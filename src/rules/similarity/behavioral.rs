use super::{SimilarityRuleId, boundaries_compatible, boundary_projection, ordered_pair};
use crate::ast::LanguageId;
use crate::ast::codebase::{Codebase, FuncId, IndexedFunc, TypeId};
use crate::ast::item::{AssertionOutcome, BoundaryClass, CallKind, CallReceiver, NumericValue};
use crate::config::SimilarityConfig;
use crate::diagnostic::{Diagnostic, Severity};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

#[repr(u8)]
enum CharClassBit {
    Digit = 1 << 0,
    Lower = 1 << 1,
    Upper = 1 << 2,
    Space = 1 << 3,
    NonAscii = 1 << 4,
}

#[repr(u8)]
enum OrderingBit {
    Less = 1 << 0,
    Equal = 1 << 1,
    Greater = 1 << 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
struct CharClassFlags(u8);

impl CharClassFlags {
    fn observe(&mut self, ch: char) {
        if ch.is_ascii_digit() {
            self.0 |= CharClassBit::Digit as u8;
        } else if ch.is_ascii_lowercase() {
            self.0 |= CharClassBit::Lower as u8;
        } else if ch.is_ascii_uppercase() {
            self.0 |= CharClassBit::Upper as u8;
        } else if ch.is_whitespace() {
            self.0 |= CharClassBit::Space as u8;
        } else if !ch.is_ascii() {
            self.0 |= CharClassBit::NonAscii as u8;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum StringLenClass {
    Empty,
    Single,
    Many,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum StringSig {
    Exact(String),
    PunctShape {
        classes: CharClassFlags,
        len_class: StringLenClass,
        len_bucket: Option<(usize, bool)>,
        len_rel_numerics: u8,
        punct: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum NumericSig {
    Empty,
    Thresholds(Vec<(usize, bool, Ordering)>),
    RankOrder(Vec<(usize, Ordering)>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct BehavioralSignature {
    target_funcs: BTreeSet<FuncId>,
    target_types: BTreeSet<TypeId>,
    unresolved_callees: BTreeSet<String>,
    accessed_fields: BTreeSet<(TypeId, String)>,
    domain_symbols: BTreeSet<String>,
    assertion_outcomes: Vec<AssertionOutcome>,
    boundary_profile: Vec<BoundaryClass>,
    numeric_sig: NumericSig,
    string_sigs: BTreeSet<StringSig>,
}

/// Pair dispositions produced by the AST similarity pass so behavioral clustering
/// skips already-reported pairs and respects boundary-gate vetoes.
#[derive(Default)]
pub(super) struct AstPairDisposition {
    reported: HashSet<(FuncId, FuncId)>,
    vetoed: HashSet<(FuncId, FuncId)>,
}

impl AstPairDisposition {
    pub(super) fn mark_reported(&mut self, pair: (FuncId, FuncId)) {
        self.reported.insert(pair);
    }

    pub(super) fn mark_vetoed(&mut self, pair: (FuncId, FuncId)) {
        self.vetoed.insert(pair);
    }

    fn contains(&self, pair: &(FuncId, FuncId)) -> bool {
        self.reported.contains(pair) || self.vetoed.contains(pair)
    }

    pub(super) fn check_behavioral_overlaps(
        &self,
        codebase: &Codebase,
        cfg: &SimilarityConfig,
        test_targets: &HashMap<FuncId, ReachableTargets>,
    ) -> Vec<Diagnostic> {
        BehavioralOverlapPass::new(
            codebase,
            cfg.boundary_aware_tests,
            cfg.behavioral_string_shape_max_len,
            cfg.behavioral_sut_depth,
        )
        .run(cfg.severity, test_targets, self)
    }
}

pub(super) struct ReachableTargets {
    pub(super) target_funcs: BTreeSet<FuncId>,
    pub(super) target_types: BTreeSet<TypeId>,
    pub(super) unresolved_callees: BTreeSet<String>,
    pub(super) accessed_fields: BTreeSet<(TypeId, String)>,
    pub(super) domain_symbols: BTreeSet<String>,
    pub(super) boundary_literals: Vec<BoundaryClass>,
    pub(super) numeric_literals: Vec<NumericValue>,
    pub(super) numeric_sequence: Vec<NumericValue>,
    pub(super) string_literals: Vec<String>,
    pub(super) assertion_outcomes: Vec<AssertionOutcome>,
    pub(super) has_loop: bool,
}

impl ReachableTargets {
    fn collect(codebase: &Codebase, root: &IndexedFunc, test_lang: LanguageId) -> Self {
        let mut out = Self {
            target_funcs: BTreeSet::new(),
            target_types: BTreeSet::new(),
            unresolved_callees: BTreeSet::new(),
            accessed_fields: BTreeSet::new(),
            domain_symbols: BTreeSet::new(),
            boundary_literals: Vec::new(),
            numeric_literals: Vec::new(),
            numeric_sequence: Vec::new(),
            string_literals: Vec::new(),
            assertion_outcomes: Vec::new(),
            has_loop: false,
        };
        let mut visited: HashSet<FuncId> = HashSet::new();
        let mut worklist = VecDeque::from([root.id]);

        while let Some(fid) = worklist.pop_front() {
            if !visited.insert(fid) {
                continue;
            }
            let func = codebase.func(fid);
            let beh = &func.decl.behavior;
            out.has_loop |= beh.has_loop;
            out.boundary_literals
                .extend_from_slice(&beh.boundary_literals);
            out.numeric_literals
                .extend_from_slice(&beh.numeric_literals);
            out.numeric_sequence
                .extend_from_slice(&beh.numeric_sequence);
            out.string_literals
                .extend(beh.string_literals.iter().cloned());
            out.assertion_outcomes
                .extend(beh.assertion_outcomes.iter().cloned());
            for sym in &beh.domain_symbols {
                out.domain_symbols.insert(sym.clone());
            }
            for &tid in &func.resolved_constructions {
                if is_production_type(codebase, tid, test_lang) {
                    out.target_types.insert(tid);
                }
            }
            for (access, resolved_ty) in func
                .decl
                .field_accesses
                .iter()
                .zip(&func.resolved_field_accesses)
            {
                if let Some(tid) = *resolved_ty
                    && is_production_type(codebase, tid, test_lang)
                {
                    out.accessed_fields.insert((tid, access.field_name.clone()));
                }
            }
            for (idx, call) in func.decl.calls.iter().enumerate() {
                if let Some(callee_id) = func.resolved_callees.get(idx).copied().flatten() {
                    let callee = codebase.func(callee_id);
                    let callee_file = codebase.file(callee.file_id);
                    if callee_file.language != test_lang {
                        continue;
                    }
                    if callee.decl.role.is_test_code() || callee_file.is_test_file() {
                        worklist.push_back(callee_id);
                    } else {
                        out.target_funcs.insert(callee_id);
                        if let Some(owner_tid) = callee.resolved_owner
                            && is_production_type(codebase, owner_tid, test_lang)
                        {
                            out.target_types.insert(owner_tid);
                        }
                    }
                } else if !call.is_assertion {
                    match (call.kind, call.receiver.as_ref()) {
                        (CallKind::Scoped, Some(CallReceiver::Named(ns))) => {
                            out.unresolved_callees
                                .insert(format!("{ns}::{}", call.callee));
                        }
                        (CallKind::Scoped, Some(CallReceiver::Module(m))) => {
                            out.unresolved_callees
                                .insert(format!("{m}::{}", call.callee));
                        }
                        _ => {
                            out.unresolved_callees.insert(call.callee.clone());
                        }
                    }
                }
            }
        }

        out.numeric_literals.sort_unstable();
        out.numeric_literals.dedup();
        out.assertion_outcomes.sort();
        out.assertion_outcomes.dedup();
        out
    }
}

pub(super) fn collect_all_test_targets(codebase: &Codebase) -> HashMap<FuncId, ReachableTargets> {
    let mut map = HashMap::new();
    for func in codebase.functions() {
        if !func.decl.role.is_test() {
            continue;
        }
        let lang = codebase.file(func.file_id).language;
        map.insert(func.id, ReachableTargets::collect(codebase, func, lang));
    }
    map
}

fn is_production_type(codebase: &Codebase, tid: TypeId, test_lang: LanguageId) -> bool {
    let ty = codebase.ty(tid);
    let file = codebase.file(ty.file_id);
    file.language == test_lang && !ty.decl.in_test_module && !file.is_test_file()
}

struct BehavioralOverlapPass<'a> {
    codebase: &'a Codebase,
    boundary_aware: bool,
    string_shape_max_len: usize,
    sut_depth: usize,
    sut_thresholds: Vec<NumericValue>,
    sut_strings: HashSet<&'a str>,
    punct_buf: Vec<char>,
    group_of: Vec<usize>,
}

impl<'a> BehavioralOverlapPass<'a> {
    fn new(
        codebase: &'a Codebase,
        boundary_aware: bool,
        string_shape_max_len: usize,
        sut_depth: usize,
    ) -> Self {
        Self {
            codebase,
            boundary_aware,
            string_shape_max_len,
            sut_depth,
            sut_thresholds: Vec::new(),
            sut_strings: HashSet::new(),
            punct_buf: Vec::new(),
            group_of: Vec::new(),
        }
    }

    fn run(
        &mut self,
        severity: Severity,
        test_targets: &HashMap<FuncId, ReachableTargets>,
        ast_pairs: &AstPairDisposition,
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        let mut clusters: BTreeMap<(LanguageId, BehavioralSignature), Vec<FuncId>> =
            BTreeMap::new();

        for func in self.codebase.functions() {
            if !func.decl.role.is_test() {
                continue;
            }
            let Some(targets) = test_targets.get(&func.id) else {
                continue;
            };
            let lang = self.codebase.file(func.file_id).language;
            let Some(sig) = self.build_signature(targets, lang) else {
                continue;
            };
            clusters.entry((lang, sig)).or_default().push(func.id);
        }

        for (_, mut members) in clusters {
            if members.len() < 2 {
                continue;
            }
            members.sort_by(|&a, &b| {
                let fa = self.codebase.func(a);
                let fb = self.codebase.func(b);
                (
                    fa.decl.span.file(),
                    fa.decl.span.start_line(),
                    fa.decl.span.start_col(),
                    a,
                )
                    .cmp(&(
                        fb.decl.span.file(),
                        fb.decl.span.start_line(),
                        fb.decl.span.start_col(),
                        b,
                    ))
            });
            self.emit_cluster(
                &members,
                severity,
                test_targets,
                ast_pairs,
                &mut diagnostics,
            );
        }
        diagnostics
    }

    fn emit_cluster(
        &mut self,
        members: &[FuncId],
        severity: Severity,
        test_targets: &HashMap<FuncId, ReachableTargets>,
        ast_pairs: &AstPairDisposition,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        // Partition into mutually boundary-compatible, non-vetoed subgroups so a vetoed
        // anchor pair never hides a valid overlap between two other peers in the cluster.
        self.group_of.clear();
        let mut num_groups = 0usize;
        for (idx, &id) in members.iter().enumerate() {
            let mut assigned = None;
            for g in 0..num_groups {
                let mut fits = true;
                for prev in 0..idx {
                    if self.group_of[prev] != g {
                        continue;
                    }
                    let existing = members[prev];
                    let pair = ordered_pair(existing, id);
                    if ast_pairs.vetoed.contains(&pair)
                        || (self.boundary_aware
                            && !boundaries_compatible(
                                &test_targets[&existing].boundary_literals,
                                &test_targets[&id].boundary_literals,
                            ))
                    {
                        fits = false;
                        break;
                    }
                }
                if fits {
                    assigned = Some(g);
                    break;
                }
            }
            let group_id = assigned.unwrap_or_else(|| {
                let next = num_groups;
                num_groups += 1;
                next
            });
            self.group_of.push(group_id);
        }

        for g in 0..num_groups {
            let mut anchor: Option<&IndexedFunc> = None;
            for (idx, &id) in members.iter().enumerate() {
                if self.group_of[idx] != g {
                    continue;
                }
                let Some(first) = anchor else {
                    anchor = Some(self.codebase.func(id));
                    continue;
                };
                let pair = ordered_pair(first.id, id);
                if ast_pairs.contains(&pair) {
                    continue;
                }
                let peer = self.codebase.func(id);
                diagnostics.push(
                    Diagnostic::new(
                        SimilarityRuleId::OverlappingTests.as_str(),
                        severity,
                        first.decl.span.clone(),
                        format!(
                            "test `{}` has an equivalent behavioral signature to test `{}`",
                            first.display_name(),
                            peer.display_name()
                        ),
                    )
                    .with_related(
                        peer.decl.span.clone(),
                        format!("overlapping test `{}`", peer.display_name()),
                    )
                    .with_suggestion(
                        "Remove the redundant test or consolidate both into one parameterized/table-driven test covering distinct behaviors.",
                    ),
                );
            }
        }
    }

    fn build_signature(
        &mut self,
        targets: &ReachableTargets,
        test_lang: LanguageId,
    ) -> Option<BehavioralSignature> {
        if targets.has_loop || targets.assertion_outcomes.is_empty() {
            return None;
        }
        if targets.target_funcs.is_empty() && targets.target_types.is_empty() {
            return None;
        }

        self.collect_sut_context(&targets.target_funcs, test_lang);
        let numeric_sig = self.compute_numeric_sig(targets);

        let mut string_sigs = BTreeSet::new();
        for s in &targets.string_literals {
            string_sigs.insert(self.classify_string(s, &targets.numeric_literals));
        }

        let boundary_profile = boundary_projection(&targets.boundary_literals);

        Some(BehavioralSignature {
            target_funcs: targets.target_funcs.clone(),
            target_types: targets.target_types.clone(),
            unresolved_callees: targets.unresolved_callees.clone(),
            accessed_fields: targets.accessed_fields.clone(),
            domain_symbols: targets.domain_symbols.clone(),
            assertion_outcomes: targets.assertion_outcomes.clone(),
            boundary_profile,
            numeric_sig,
            string_sigs,
        })
    }

    fn collect_sut_context(&mut self, root_targets: &BTreeSet<FuncId>, test_lang: LanguageId) {
        self.sut_thresholds.clear();
        self.sut_strings.clear();
        let mut visited: HashSet<FuncId> = HashSet::new();
        let mut queue: VecDeque<(FuncId, usize)> =
            root_targets.iter().copied().map(|id| (id, 0)).collect();
        while let Some((fid, depth)) = queue.pop_front() {
            if !visited.insert(fid) {
                continue;
            }
            let target = self.codebase.func(fid);
            let file = self.codebase.file(target.file_id);
            if file.language != test_lang || file.is_test_file() || target.decl.role.is_test_code()
            {
                continue;
            }
            self.sut_thresholds
                .extend_from_slice(&target.decl.behavior.numeric_literals);
            for s in &target.decl.behavior.string_literals {
                self.sut_strings.insert(s.as_str());
            }
            if depth < self.sut_depth {
                for callee_id in target.resolved_callees.iter().flatten().copied() {
                    queue.push_back((callee_id, depth + 1));
                }
            }
        }
        self.sut_thresholds.sort_unstable();
        self.sut_thresholds.dedup();
    }

    fn compute_numeric_sig(&self, targets: &ReachableTargets) -> NumericSig {
        let zero = NumericValue::from_int(0);
        if !self.sut_thresholds.is_empty() {
            let mut buckets: Vec<(usize, bool, Ordering)> = targets
                .numeric_sequence
                .iter()
                .map(|&n| {
                    let pos = self.sut_thresholds.partition_point(|&t| t < n);
                    let exact = self.sut_thresholds.get(pos) == Some(&n);
                    (pos, exact, n.cmp(&zero))
                })
                .collect();
            buckets.dedup();
            return NumericSig::Thresholds(buckets);
        }
        if targets.numeric_sequence.is_empty() {
            return NumericSig::Empty;
        }
        let mut sorted = targets.numeric_sequence.clone();
        sorted.sort_unstable();
        sorted.dedup();
        let ranks = targets
            .numeric_sequence
            .iter()
            .map(|n| (sorted.partition_point(|t| t < n), n.cmp(&zero)))
            .collect();
        NumericSig::RankOrder(ranks)
    }

    fn classify_string(&mut self, value: &str, test_numerics: &[NumericValue]) -> StringSig {
        let char_len = value.chars().count();
        if char_len > self.string_shape_max_len
            || value.contains('\n')
            || self.sut_strings.contains(value)
        {
            return StringSig::Exact(value.to_string());
        }
        let mut classes = CharClassFlags::default();
        self.punct_buf.clear();
        for ch in value.chars() {
            classes.observe(ch);
            if !ch.is_alphanumeric() {
                self.punct_buf.push(ch);
            }
        }
        self.punct_buf.sort_unstable();
        self.punct_buf.dedup();
        let len_class = match char_len {
            0 => StringLenClass::Empty,
            1 => StringLenClass::Single,
            _ => StringLenClass::Many,
        };
        let len_nv = NumericValue::from_int(i128::try_from(char_len).unwrap_or(i128::MAX));
        let len_bucket = if self.sut_thresholds.is_empty() {
            None
        } else {
            let pos = self.sut_thresholds.partition_point(|&t| t < len_nv);
            let exact = self.sut_thresholds.get(pos) == Some(&len_nv);
            Some((pos, exact))
        };
        let mut len_rel_numerics = 0u8;
        for &n in test_numerics {
            let bit = match len_nv.cmp(&n) {
                Ordering::Less => OrderingBit::Less as u8,
                Ordering::Equal => OrderingBit::Equal as u8,
                Ordering::Greater => OrderingBit::Greater as u8,
            };
            len_rel_numerics |= bit;
        }
        StringSig::PunctShape {
            classes,
            len_class,
            len_bucket,
            len_rel_numerics,
            punct: self.punct_buf.iter().copied().collect(),
        }
    }
}
