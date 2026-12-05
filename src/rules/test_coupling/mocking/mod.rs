mod mock_only;

use super::{TestCouplingIndex, TestCouplingRuleId};
use crate::ast::ModulePath;
use crate::ast::codebase::{FileId, FuncId, IndexedFunc, IndexedType, TypeId};
use crate::ast::item::{
    CallKind, CallReceiver, ExportOrigin, ImportDecl, ImportOrigin, ModuleMock, SpySite, Visibility,
};
use crate::config::TestCouplingConfig;
use crate::diagnostic::{Diagnostic, Span};
use mock_only::MockOnlyAbstractionChecker;
use std::collections::{HashMap, HashSet, VecDeque};

struct SpyReachability<'a> {
    owner_self_calls: HashMap<(TypeId, &'a str), Vec<&'a str>>,
    bfs: BfsScratch<&'a str>,
}

struct BfsScratch<T> {
    visited: HashSet<T>,
    queue: VecDeque<T>,
}

impl<T> Default for BfsScratch<T> {
    fn default() -> Self {
        Self {
            visited: HashSet::new(),
            queue: VecDeque::new(),
        }
    }
}

pub(super) struct MockingChecker<'a> {
    index: &'a TestCouplingIndex<'a>,
    cfg: &'a TestCouplingConfig,
    external_boundary_files: HashSet<FileId>,
    external_prod_modules: HashSet<&'a ModulePath>,
    prod_files_by_module: HashMap<&'a ModulePath, Vec<FileId>>,
    files_with_internal_mocks: HashSet<FileId>,
    files_with_external_mocks: HashSet<FileId>,
    funcs_with_sut_spy: HashSet<FuncId>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> MockingChecker<'a> {
    pub(super) fn new(index: &'a TestCouplingIndex<'a>, cfg: &'a TestCouplingConfig) -> Self {
        let codebase = index.codebase();
        let mut external_boundary_files = HashSet::new();
        let mut external_prod_modules = HashSet::new();
        let mut prod_files_by_module: HashMap<&'a ModulePath, Vec<FileId>> = HashMap::new();

        for (file_idx, file) in codebase.files().iter().enumerate() {
            if file.is_test_file() {
                continue;
            }
            let file_id = FileId(file_idx);
            prod_files_by_module
                .entry(&file.module_path)
                .or_default()
                .push(file_id);
            for imp in &file.imports {
                if !imp.in_test_module && imp.origin == ImportOrigin::ExternalBoundary {
                    external_boundary_files.insert(file_id);
                    external_prod_modules.insert(&file.module_path);
                    break;
                }
            }
        }
        for func in codebase.functions() {
            if !index.is_test_func(func) && func.decl.coupling.has_ambient_io {
                external_boundary_files.insert(func.file_id);
                external_prod_modules.insert(&codebase.file(func.file_id).module_path);
            }
        }
        let imported_targets: Vec<HashMap<&str, &ModulePath>> = codebase
            .files()
            .iter()
            .map(|f| {
                f.imports
                    .iter()
                    .filter(|i| !i.in_test_module)
                    .filter_map(|i| {
                        i.resolved_module
                            .as_ref()
                            .map(|m| (ImportDecl::local_name(i), m))
                    })
                    .collect()
            })
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (file_idx, file) in codebase.files().iter().enumerate() {
                let file_id = FileId(file_idx);
                if file.is_test_file()
                    || external_boundary_files.contains(&file_id)
                    || !(file.is_barrel() || (file.types.is_empty() && file.functions.is_empty()))
                {
                    continue;
                }
                let mut reexports_external = false;
                for exp in &file.exports {
                    let target = exp.source_module.as_ref().or_else(|| {
                        (exp.origin == ExportOrigin::ImportedBinding)
                            .then(|| imported_targets[file_idx].get(exp.symbol.as_str()).copied())
                            .flatten()
                    });
                    if target.is_some_and(|src| external_prod_modules.contains(src)) {
                        reexports_external = true;
                        break;
                    }
                }
                if reexports_external {
                    external_boundary_files.insert(file_id);
                    external_prod_modules.insert(&file.module_path);
                    changed = true;
                }
            }
        }

        Self {
            index,
            cfg,
            external_boundary_files,
            external_prod_modules,
            prod_files_by_module,
            files_with_internal_mocks: HashSet::new(),
            files_with_external_mocks: HashSet::new(),
            funcs_with_sut_spy: HashSet::new(),
            diagnostics: Vec::new(),
        }
    }

    pub(super) fn check(mut self) -> Vec<Diagnostic> {
        if self.cfg.mocking.flag_test_mocks_internal_collaborator
            || self.cfg.mocking.flag_interaction_only_test
        {
            self.check_module_mocks();
        }
        if self.cfg.mocking.flag_test_spies_on_sut || self.cfg.mocking.flag_interaction_only_test {
            self.check_spy_sites();
        }
        if self.cfg.mocking.flag_interaction_only_test {
            self.check_interaction_only_tests();
        }
        if self.cfg.abstractions.flag_mock_only_abstraction {
            self.diagnostics.extend(
                MockOnlyAbstractionChecker::new(
                    self.index,
                    self.cfg,
                    &self.external_boundary_files,
                )
                .check(),
            );
        }
        self.diagnostics
    }

    fn check_module_mocks(&mut self) {
        let codebase = self.index.codebase();
        for (file_idx, file) in codebase.files().iter().enumerate() {
            let file_id = FileId(file_idx);
            let is_test_file = file.is_test_file();
            for mock in &file.module_mocks {
                if is_test_file || mock.in_test_context {
                    self.record_module_mock(file_id, mock);
                }
            }
        }
        for func in codebase.functions() {
            if !self.index.is_test_func(func) {
                continue;
            }
            for mock in &func.decl.coupling.module_mocks {
                self.record_module_mock(func.file_id, mock);
            }
        }
    }

    fn record_module_mock(&mut self, file_id: FileId, mock: &ModuleMock) {
        let Some(target_mod) = mock.resolved_module.as_ref() else {
            if mock.origin == ImportOrigin::ExternalBoundary {
                self.files_with_external_mocks.insert(file_id);
            }
            return;
        };
        let Some(prod_files) = self.prod_files_by_module.get(target_mod) else {
            return;
        };
        if self.external_prod_modules.contains(target_mod) {
            self.files_with_external_mocks.insert(file_id);
            return;
        }
        self.files_with_internal_mocks.insert(file_id);
        if !self.cfg.mocking.flag_test_mocks_internal_collaborator {
            return;
        }

        let codebase = self.index.codebase();
        let mut diag = Diagnostic::new(
            TestCouplingRuleId::TestMocksInternalCollaborator.as_str(),
            self.cfg.severity,
            mock.span.clone(),
            format!(
                "test mocks internal production module `{}` instead of an external boundary",
                mock.raw_specifier
            ),
        )
        .with_suggestion(
            "Mock only external I/O boundaries and exercise internal collaborators directly.",
        );
        for &prod_fid in prod_files {
            let target_file = codebase.file(prod_fid);
            let rel_span = target_file
                .types
                .first()
                .map(|t| t.span.clone())
                .or_else(|| target_file.functions.first().map(|f| f.span.clone()))
                .unwrap_or_else(|| {
                    Span::new(target_file.relative_path.display().to_string(), 1, 1, 1, 1)
                });
            diag = diag.with_related(
                rel_span,
                format!("internal module `{target_mod}` defined here"),
            );
        }
        self.diagnostics.push(diag);
    }

    fn check_spy_sites(&mut self) {
        let codebase = self.index.codebase();
        let mut reach = SpyReachability {
            owner_self_calls: self.build_owner_self_calls(),
            bfs: BfsScratch::default(),
        };

        for func in codebase.functions() {
            if !self.index.is_test_func(func) || func.decl.coupling.spy_sites.is_empty() {
                continue;
            }
            for (idx, spy) in func.decl.coupling.spy_sites.iter().enumerate() {
                let Some(tid) = func.resolved_spy_targets.get(idx).copied().flatten() else {
                    continue;
                };
                if !self.is_sut_spy_site(func, spy, tid, &mut reach) {
                    continue;
                }
                self.funcs_with_sut_spy.insert(func.id);
                if self.cfg.mocking.flag_test_spies_on_sut {
                    self.emit_sut_spy_diag(func, spy, codebase.ty(tid));
                }
            }
        }
    }

    fn build_owner_self_calls(&self) -> HashMap<(TypeId, &'a str), Vec<&'a str>> {
        let mut owner_self_calls: HashMap<(TypeId, &'a str), Vec<&'a str>> = HashMap::new();
        for func in self.index.codebase().functions() {
            if self.index.is_test_func(func) || !func.decl.is_inherent_method() {
                continue;
            }
            let Some(owner_id) = func.resolved_owner else {
                continue;
            };
            for call in &func.decl.calls {
                if call.kind == CallKind::Method && call.targets_self_owner() {
                    owner_self_calls
                        .entry((owner_id, func.decl.name.as_str()))
                        .or_default()
                        .push(call.callee.as_str());
                }
            }
        }
        owner_self_calls
    }

    fn is_sut_spy_site(
        &self,
        func: &'a IndexedFunc,
        spy: &'a SpySite,
        tid: TypeId,
        reach: &mut SpyReachability<'a>,
    ) -> bool {
        let codebase = self.index.codebase();
        let ty = codebase.ty(tid);
        if self.index.is_test_type(ty) || self.external_boundary_files.contains(&ty.file_id) {
            return false;
        }
        let mut spied_non_public = false;
        for &mid in self
            .index
            .prod_methods_on_owner(tid, spy.method_name.as_str())
        {
            if codebase.func(mid).decl.visibility != Visibility::Public {
                spied_non_public = true;
                break;
            }
        }
        let match_exact_recv = matches!(
            spy.target_receiver.as_ref(),
            Some(CallReceiver::Named(name)) if name != &ty.decl.name
        );
        for (call_idx, call) in func.decl.calls.iter().enumerate() {
            if func
                .resolved_call_receivers
                .get(call_idx)
                .copied()
                .flatten()
                != Some(tid)
                || call.callee == spy.method_name
                || (match_exact_recv && call.receiver != spy.target_receiver)
            {
                continue;
            }
            if spied_non_public {
                return true;
            }
            reach.bfs.visited.clear();
            reach.bfs.queue.clear();
            reach.bfs.visited.insert(call.callee.as_str());
            reach.bfs.queue.push_back(call.callee.as_str());
            while let Some(cur) = reach.bfs.queue.pop_front() {
                if let Some(callees) = reach.owner_self_calls.get(&(tid, cur)) {
                    for &next in callees {
                        if next == spy.method_name {
                            return true;
                        }
                        if reach.bfs.visited.insert(next) {
                            reach.bfs.queue.push_back(next);
                        }
                    }
                }
            }
        }
        false
    }

    fn emit_sut_spy_diag(&mut self, func: &IndexedFunc, spy: &SpySite, ty: &IndexedType) {
        let codebase = self.index.codebase();
        let related_span = self
            .index
            .prod_methods_on_owner(ty.id, spy.method_name.as_str())
            .first()
            .map_or_else(
                || ty.decl.span.clone(),
                |&mid| codebase.func(mid).decl.span.clone(),
            );
        self.diagnostics.push(
            Diagnostic::new(
                TestCouplingRuleId::TestSpiesOnSut.as_str(),
                self.cfg.severity,
                spy.span.clone(),
                format!(
                    "test `{}` spies on method `{}` of system-under-test `{}`",
                    func.display_name(),
                    spy.method_name,
                    ty.decl.name
                ),
            )
            .with_related(
                related_span,
                format!("method `{}` on `{}` declared here", spy.method_name, ty.decl.name),
            )
            .with_suggestion(
                "Assert on observable return values or state transitions instead of spying on the system under test's own methods.",
            ),
        );
    }

    fn check_interaction_only_tests(&mut self) {
        let codebase = self.index.codebase();
        let mut helpers_by_file_name: HashMap<(FileId, &'a str), Vec<FuncId>> = HashMap::new();
        for func in codebase.functions() {
            if self.index.is_test_func(func)
                && !func.decl.role.is_test()
                && func.decl.is_free_function()
            {
                helpers_by_file_name
                    .entry((func.file_id, func.decl.name.as_str()))
                    .or_default()
                    .push(func.id);
            }
        }

        let mut scratch: BfsScratch<FuncId> = BfsScratch::default();
        for func in codebase.functions() {
            if !func.decl.role.is_test() {
                continue;
            }
            let assertions = func.decl.coupling.assertions;
            if assertions.interaction_count == 0
                || assertions.behavioral_count > 0
                || self.helper_has_behavioral_assertion(func, &helpers_by_file_name, &mut scratch)
            {
                continue;
            }
            let coupled_signal = self.funcs_with_sut_spy.contains(&func.id)
                || self.files_with_internal_mocks.contains(&func.file_id);
            if !coupled_signal {
                continue;
            }
            self.diagnostics.push(
                Diagnostic::new(
                    TestCouplingRuleId::InteractionOnlyTest.as_str(),
                    self.cfg.severity,
                    func.decl.span.clone(),
                    format!(
                        "test `{}` only asserts mock/spy interactions ({} interaction assertion(s), 0 behavioral assertions)",
                        func.display_name(),
                        assertions.interaction_count
                    ),
                )
                .with_suggestion(
                    "Assert on observable outputs, return values, or state changes rather than only verifying call interactions.",
                ),
            );
        }
    }

    fn helper_has_behavioral_assertion(
        &self,
        root: &IndexedFunc,
        helpers_by_file_name: &HashMap<(FileId, &'a str), Vec<FuncId>>,
        scratch: &mut BfsScratch<FuncId>,
    ) -> bool {
        let codebase = self.index.codebase();
        scratch.visited.clear();
        scratch.queue.clear();
        scratch.visited.insert(root.id);
        scratch.queue.push_back(root.id);
        while let Some(fid) = scratch.queue.pop_front() {
            let cur = codebase.func(fid);
            for call in &cur.decl.calls {
                if !matches!(call.kind, CallKind::Free | CallKind::SameModule) {
                    continue;
                }
                if let Some(cands) = helpers_by_file_name.get(&(cur.file_id, call.callee.as_str()))
                {
                    for &hid in cands {
                        if codebase.func(hid).decl.coupling.assertions.behavioral_count > 0 {
                            return true;
                        }
                        if scratch.visited.insert(hid) {
                            scratch.queue.push_back(hid);
                        }
                    }
                }
            }
        }
        false
    }
}
