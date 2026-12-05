mod assertion_free;
mod excessive_tests;
mod metrics;
mod trivial_target;

use self::metrics::TrivialityAnalyzer;
use crate::ast::codebase::{Codebase, FileId, FuncId, IndexedFunc, TypeId};
use crate::ast::item::{CallKind, CallReceiver, ImportKind, ImportOrigin};
use crate::config::Config;
use crate::diagnostic::Diagnostic;
use crate::rules::Rule;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

/// Diagnostic IDs emitted by [`OvertestingRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OvertestingRuleId {
    AssertionFreeTest,
    TrivialTestTarget,
    ExcessiveTestsForTarget,
}

impl OvertestingRuleId {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AssertionFreeTest => "assertion-free-test",
            Self::TrivialTestTarget => "trivial-test-target",
            Self::ExcessiveTestsForTarget => "excessive-tests-for-target",
        }
    }
}

/// Detects overtesting anti-patterns across languages:
/// - executable tests performing no assertions directly or via test helpers (`assertion-free-test`)
/// - tests exercising only trivial getters, setters, constructors, or passthroughs (`trivial-test-target`)
/// - targets covered by disproportionately many focused tests relative to their branch complexity (`excessive-tests-for-target`)
pub struct OvertestingRule;

impl Rule for OvertestingRule {
    fn id(&self) -> &'static str {
        "overtesting"
    }

    fn description(&self) -> &'static str {
        "Detects assertion-free tests, tests targeting only trivial code, and excessive tests per branch"
    }

    fn check(&self, codebase: &Codebase, config: &Config) -> Vec<Diagnostic> {
        let cfg = &config.overtesting;
        if !cfg.enabled {
            return Vec::new();
        }
        let index = OvertestingIndex::build(codebase);
        let mut diagnostics = Vec::new();

        if cfg.flags.flag_assertion_free_test {
            diagnostics.extend(assertion_free::check(&index, cfg));
        }
        if cfg.flags.flag_trivial_test_target || cfg.flags.flag_excessive_tests_for_target {
            let summaries = index.collect_all_test_targets();
            let mut triviality = TrivialityAnalyzer::new(&index, cfg.max_trivial_nodes);
            if cfg.flags.flag_trivial_test_target {
                diagnostics.extend(trivial_target::check(
                    &index,
                    &summaries,
                    &mut triviality,
                    cfg,
                ));
            }
            if cfg.flags.flag_excessive_tests_for_target {
                diagnostics.extend(excessive_tests::check(
                    &index,
                    &summaries,
                    &mut triviality,
                    cfg,
                ));
            }
        }
        diagnostics
    }
}

struct TestTargetSummary {
    prod_targets: BTreeSet<FuncId>,
    has_external_imported_call: bool,
}

struct OvertestingIndex<'a> {
    codebase: &'a Codebase,
    lifecycle_constructors: HashMap<TypeId, Vec<FuncId>>,
    non_project_imports: HashMap<FileId, HashSet<&'a str>>,
}

impl<'a> OvertestingIndex<'a> {
    fn build(codebase: &'a Codebase) -> Self {
        let mut lifecycle_constructors: HashMap<TypeId, Vec<FuncId>> = HashMap::new();
        for func in codebase.functions() {
            if !func.is_lifecycle_constructor() || is_test_code(codebase, func) {
                continue;
            }
            let Some(owner_id) = func.resolved_owner else {
                continue;
            };
            lifecycle_constructors
                .entry(owner_id)
                .or_default()
                .push(func.id);
        }

        let mut non_project_imports: HashMap<FileId, HashSet<&'a str>> = HashMap::new();
        for (idx, file) in codebase.files().iter().enumerate() {
            let file_id = FileId(idx);
            for imp in &file.imports {
                if imp.kind != ImportKind::Wildcard && imp.origin != ImportOrigin::Project {
                    non_project_imports
                        .entry(file_id)
                        .or_default()
                        .insert(imp.local_name());
                }
            }
        }

        Self {
            codebase,
            lifecycle_constructors,
            non_project_imports,
        }
    }

    const fn codebase(&self) -> &'a Codebase {
        self.codebase
    }

    fn is_test_code(&self, func: &IndexedFunc) -> bool {
        is_test_code(self.codebase, func)
    }

    fn lifecycle_constructors_for(&self, type_id: TypeId) -> &[FuncId] {
        self.lifecycle_constructors
            .get(&type_id)
            .map_or(&[], Vec::as_slice)
    }

    /// Collect production targets once per executable test so both advisory rules share the BFS.
    fn collect_all_test_targets(&self) -> HashMap<FuncId, TestTargetSummary> {
        let mut summaries = HashMap::new();
        for func in self.codebase.functions() {
            if func.decl.role.is_test() {
                summaries.insert(func.id, self.collect_test_targets(func.id));
            }
        }
        summaries
    }

    /// Collect all production targets (callees and lifecycle constructors) reachable from `test_id`
    /// through same-language test-code helpers, plus whether any unresolved non-assertion call
    /// references a non-project import.
    fn collect_test_targets(&self, test_id: FuncId) -> TestTargetSummary {
        let mut prod_targets = BTreeSet::new();
        let mut has_external_imported_call = false;
        let mut visited_test = HashSet::new();
        let mut queue = VecDeque::new();
        visited_test.insert(test_id);
        queue.push_back(test_id);

        while let Some(cur_id) = queue.pop_front() {
            let cur = self.codebase.func(cur_id);
            let cur_lang = self.codebase.file(cur.file_id).language;
            let file_ext_imports = self.non_project_imports.get(&cur.file_id);

            debug_assert_eq!(cur.decl.calls.len(), cur.resolved_callees.len());
            for (idx, (call, resolved)) in
                cur.decl.calls.iter().zip(&cur.resolved_callees).enumerate()
            {
                if let Some(callee_id) = *resolved {
                    let callee = self.codebase.func(callee_id);
                    if self.is_test_code(callee) {
                        if self.codebase.file(callee.file_id).language == cur_lang
                            && visited_test.insert(callee_id)
                        {
                            queue.push_back(callee_id);
                        }
                    } else {
                        prod_targets.insert(callee_id);
                    }
                } else if let Some(cands) = cur.ambiguous_callees.get(&idx) {
                    for &callee_id in cands {
                        let callee = self.codebase.func(callee_id);
                        if self.is_test_code(callee) {
                            if self.codebase.file(callee.file_id).language == cur_lang
                                && visited_test.insert(callee_id)
                            {
                                queue.push_back(callee_id);
                            }
                        } else {
                            prod_targets.insert(callee_id);
                        }
                    }
                } else if !call.is_assertion {
                    let Some(imports) = file_ext_imports else {
                        continue;
                    };
                    let targets_external = match call.kind {
                        CallKind::Free => imports.contains(call.callee.as_str()),
                        CallKind::Method | CallKind::Scoped => call
                            .receiver
                            .as_ref()
                            .and_then(CallReceiver::root_named)
                            .is_some_and(|name| imports.contains(name)),
                        CallKind::SameModule => false,
                    };
                    if targets_external {
                        has_external_imported_call = true;
                    }
                }
            }

            for &type_id in &cur.resolved_constructions {
                for &ctor_id in self.lifecycle_constructors_for(type_id) {
                    prod_targets.insert(ctor_id);
                }
            }
        }

        TestTargetSummary {
            prod_targets,
            has_external_imported_call,
        }
    }
}

fn is_test_code(codebase: &Codebase, func: &IndexedFunc) -> bool {
    func.decl.role.is_test_code() || codebase.file(func.file_id).is_test_file()
}
