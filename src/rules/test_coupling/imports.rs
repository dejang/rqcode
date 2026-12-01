use super::TestCouplingIndex;
use crate::ast::codebase::{FileId, FuncId, IndexedFunc};
use crate::ast::item::{ExportOrigin, ImportDecl, ImportKind, ImportOrigin, ImportTargetScope};
use crate::ast::{LanguageId, ModulePath};
use std::collections::HashSet;

#[derive(Default)]
struct ExportWalk<'c> {
    prod_caller_mod: Option<&'c ModulePath>,
    visited: HashSet<(ModulePath, String, bool)>,
    visited_subtrees: HashSet<(ModulePath, String)>,
    out: Vec<FuncId>,
}

impl<'c> ExportWalk<'c> {
    fn new(prod_caller_mod: Option<&'c ModulePath>) -> Self {
        Self {
            prod_caller_mod,
            ..Self::default()
        }
    }

    fn finish(mut self) -> Vec<FuncId> {
        self.out.sort_unstable();
        self.out.dedup();
        self.out
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportLayer {
    TestOnly,
    ParentOnly,
    AllInFile,
}

impl ImportLayer {
    const fn admits(self, in_test_module: bool) -> bool {
        match self {
            Self::TestOnly => in_test_module,
            Self::ParentOnly => !in_test_module,
            Self::AllInFile => true,
        }
    }
}

#[derive(Clone, Copy)]
struct CallerScope<'c> {
    file_id: FileId,
    is_test: bool,
    module_path: &'c ModulePath,
}

impl<'c> CallerScope<'c> {
    const fn prod_mod(self) -> Option<&'c ModulePath> {
        if self.is_test {
            None
        } else {
            Some(self.module_path)
        }
    }
}

/// Resolves free-function calls, scoped namespace calls, default exports, and barrel re-exports
/// against a [`TestCouplingIndex`].
pub(super) struct ImportResolver<'r, 'a> {
    index: &'r TestCouplingIndex<'a>,
    lang: LanguageId,
}

impl<'r, 'a> ImportResolver<'r, 'a> {
    pub(super) fn new(index: &'r TestCouplingIndex<'a>, lang: LanguageId) -> Self {
        Self { index, lang }
    }

    fn filter_callable(&self, funcs: Vec<FuncId>, caller_mod: &ModulePath) -> Vec<FuncId> {
        funcs
            .into_iter()
            .filter(|&fid| {
                self.index
                    .is_callable_from(self.index.codebase().func(fid), caller_mod)
            })
            .collect()
    }

    fn push_callable_prod_named(
        &self,
        symbol: &str,
        caller_mod: &ModulePath,
        targets: &mut Vec<FuncId>,
    ) {
        for &fid in self.index.prod_free_named(self.lang, symbol) {
            if self
                .index
                .is_callable_from(self.index.codebase().func(fid), caller_mod)
            {
                targets.push(fid);
            }
        }
    }

    fn walk_project_import(&self, imp: &ImportDecl, depth: usize, walk: &mut ExportWalk<'_>) {
        let Some(ref target_mod) = imp.resolved_module else {
            if let Some(caller_mod) = walk.prod_caller_mod {
                let sym = match imp.kind {
                    ImportKind::Named => Some(imp.symbol.as_str()),
                    ImportKind::Default => Some(imp.local_name()),
                    ImportKind::Namespace | ImportKind::Wildcard => None,
                };
                if let Some(sym) = sym {
                    self.push_callable_prod_named(sym, caller_mod, &mut walk.out);
                }
            }
            return;
        };
        match imp.kind {
            ImportKind::Default => {
                self.resolve_module_export_recursive(target_mod, "default", true, depth, walk);
            }
            ImportKind::Named if imp.target_scope == ImportTargetScope::ModuleTree => {
                self.resolve_subtree_export_recursive(target_mod, imp.symbol.as_str(), depth, walk);
            }
            ImportKind::Named => {
                self.resolve_module_export_recursive(
                    target_mod,
                    imp.symbol.as_str(),
                    false,
                    depth,
                    walk,
                );
            }
            ImportKind::Namespace | ImportKind::Wildcard => {}
        }
    }

    fn resolve_explicit_layer(
        &self,
        caller: CallerScope<'_>,
        layer: ImportLayer,
        local_name: &str,
    ) -> Option<Vec<FuncId>> {
        let candidates = self.index.explicit_imports_for(caller.file_id, local_name);
        if candidates.is_empty() {
            return None;
        }
        let mut matched_any = false;
        let mut walk = ExportWalk::new(caller.prod_mod());
        for &imp in candidates {
            if !layer.admits(imp.in_test_module) {
                continue;
            }
            matched_any = true;
            if imp.origin == ImportOrigin::Project {
                self.walk_project_import(imp, 0, &mut walk);
            }
        }
        matched_any.then(|| walk.finish())
    }

    fn resolve_scoped_layer(
        &self,
        caller: CallerScope<'_>,
        layer: ImportLayer,
        segs: &[String],
        symbol: &str,
    ) -> Option<Vec<FuncId>> {
        let candidates = self
            .index
            .explicit_imports_for(caller.file_id, segs[0].as_str());
        if candidates.is_empty() {
            return None;
        }
        let prod_mod = caller.prod_mod();
        let mut matched_any = false;
        let mut targets = Vec::new();
        for &imp in candidates {
            if !layer.admits(imp.in_test_module) {
                continue;
            }
            matched_any = true;
            if imp.origin != ImportOrigin::Project {
                continue;
            }
            let Some(ref base) = imp.resolved_module else {
                if let Some(caller_mod) = prod_mod
                    && matches!(imp.kind, ImportKind::Namespace | ImportKind::Named)
                {
                    self.push_callable_prod_named(symbol, caller_mod, &mut targets);
                }
                continue;
            };
            let target_mod = match imp.kind {
                ImportKind::Namespace => base.extend_segments(&segs[1..]),
                ImportKind::Named => base.push(&imp.symbol).extend_segments(&segs[1..]),
                ImportKind::Default | ImportKind::Wildcard => continue,
            };
            if symbol == "default" {
                let def = self.resolve_module_export(&target_mod, "default", true, prod_mod);
                if !def.is_empty() {
                    targets.extend(def);
                    continue;
                }
            }
            if imp.target_scope == ImportTargetScope::ModuleTree {
                targets.extend(self.resolve_subtree_export(&target_mod, symbol, prod_mod));
            } else {
                targets.extend(self.resolve_module_export(&target_mod, symbol, false, prod_mod));
            }
        }
        if !matched_any {
            return None;
        }
        targets.sort_unstable();
        targets.dedup();
        Some(targets)
    }

    /// Resolve a direct frontend-resolved canonical module call (`CallReceiver::Module`).
    pub(super) fn resolve_module_free_call(
        &self,
        target_mod: &ModulePath,
        symbol: &str,
        prod_caller: Option<&ModulePath>,
    ) -> Vec<FuncId> {
        if symbol == "default" {
            let def = self.resolve_module_export(target_mod, "default", true, prod_caller);
            if !def.is_empty() {
                return def;
            }
        }
        self.resolve_module_export(target_mod, symbol, false, prod_caller)
    }

    /// Resolve a free-function call or bare identifier using strict lexical and module-graph
    /// scoping (explicit imports shadow outer scopes; no global name-only fallback for tests).
    pub(super) fn resolve_free_in_scope(
        &self,
        file_id: FileId,
        caller_is_test: bool,
        module_path: &ModulePath,
        local_name: &str,
    ) -> Vec<FuncId> {
        let caller = CallerScope {
            file_id,
            is_test: caller_is_test,
            module_path,
        };
        let file = self.index.codebase().file(file_id);
        if file.is_test_file() {
            if let Some(funcs) =
                self.resolve_explicit_layer(caller, ImportLayer::AllInFile, local_name)
            {
                return funcs;
            }
        } else {
            if caller_is_test
                && let Some(funcs) =
                    self.resolve_explicit_layer(caller, ImportLayer::TestOnly, local_name)
            {
                return funcs;
            }
            let in_mod = self
                .index
                .prod_free_in_mod(self.lang, module_path, local_name);
            if !in_mod.is_empty() {
                return in_mod.to_vec();
            }
            if let Some(funcs) =
                self.resolve_explicit_layer(caller, ImportLayer::ParentOnly, local_name)
            {
                return funcs;
            }
        }
        if let Some(ref root) = file.implicit_scope_root {
            let subtree = self.filter_callable(
                self.resolve_subtree_export(root, local_name, caller.prod_mod()),
                module_path,
            );
            if !subtree.is_empty() {
                return subtree;
            }
        }
        self.resolve_wildcard_free_funcs(caller, local_name)
    }

    /// Resolve a namespace- or module-qualified free-function call (`ns::fn` / `ns.fn`) strictly
    /// through in-scope imports, exact module paths, or in-scope module trees.
    pub(super) fn resolve_scoped_free_call(
        &self,
        caller: &IndexedFunc,
        path: &str,
        symbol: &str,
    ) -> Vec<FuncId> {
        if path.is_empty() {
            return Vec::new();
        }
        let file = self.index.codebase().file(caller.file_id);
        let sep = if path.contains("::") {
            "::"
        } else {
            file.member_separator
        };
        let segs: Vec<String> = if !sep.is_empty() && path.contains(sep) {
            path.split(sep)
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect()
        } else {
            vec![path.to_string()]
        };
        if segs.is_empty() {
            return Vec::new();
        }
        let caller_is_test = self.index.is_test_func(caller);
        let scope = CallerScope {
            file_id: caller.file_id,
            is_test: caller_is_test,
            module_path: &caller.module_path,
        };
        let prod_mod = scope.prod_mod();
        let layers: &[ImportLayer] = if file.is_test_file() {
            &[ImportLayer::AllInFile]
        } else if caller_is_test {
            &[ImportLayer::TestOnly, ImportLayer::ParentOnly]
        } else {
            &[ImportLayer::ParentOnly]
        };
        for &layer in layers {
            if let Some(funcs) = self.resolve_scoped_layer(scope, layer, &segs, symbol) {
                return funcs;
            }
        }
        if let Some(decl) = file.module_decls.iter().find(|d| d.name == segs[0]) {
            let target = decl
                .resolved_module
                .clone()
                .unwrap_or_else(|| caller.module_path.push(&decl.name))
                .extend_segments(&segs[1..]);
            return self.resolve_module_free_call(&target, symbol, prod_mod);
        }
        let child_mod = caller.module_path.extend_segments(&segs);
        if self.index.has_prod_module(self.lang, &child_mod) {
            return self.resolve_module_free_call(&child_mod, symbol, prod_mod);
        }
        let target_mod = ModulePath::new(segs);
        if self.index.has_prod_module(self.lang, &target_mod) {
            return self.resolve_module_free_call(&target_mod, symbol, prod_mod);
        }
        let include_test = file.is_test_file() || caller_is_test;
        let tree_in_scope = file
            .implicit_scope_root
            .as_ref()
            .is_some_and(|root| target_mod.is_same_or_child_of(root))
            || self
                .index
                .wildcard_imports_for(caller.file_id)
                .iter()
                .any(|imp| {
                    imp.origin == ImportOrigin::Project
                        && imp.target_scope == ImportTargetScope::ModuleTree
                        && (include_test || !imp.in_test_module)
                        && imp
                            .resolved_module
                            .as_ref()
                            .is_some_and(|m| target_mod.is_same_or_child_of(m))
                });
        if tree_in_scope {
            return self.filter_callable(
                self.resolve_subtree_export(&target_mod, symbol, prod_mod),
                &caller.module_path,
            );
        }
        Vec::new()
    }

    /// Resolve free-function calls brought into scope by project wildcard imports.
    fn resolve_wildcard_free_funcs(
        &self,
        caller: CallerScope<'_>,
        local_name: &str,
    ) -> Vec<FuncId> {
        let wildcards = self.index.wildcard_imports_for(caller.file_id);
        if wildcards.is_empty() {
            return Vec::new();
        }
        let include_test =
            self.index.codebase().file(caller.file_id).is_test_file() || caller.is_test;
        let prod_mod = caller.prod_mod();
        let mut targets = Vec::new();
        for &imp in wildcards {
            if imp.origin != ImportOrigin::Project || (!include_test && imp.in_test_module) {
                continue;
            }
            let Some(ref target_mod) = imp.resolved_module else {
                if let Some(caller_mod) = prod_mod {
                    self.push_callable_prod_named(local_name, caller_mod, &mut targets);
                }
                continue;
            };
            let found = if imp.target_scope == ImportTargetScope::ModuleTree {
                self.resolve_subtree_export(target_mod, local_name, prod_mod)
            } else {
                self.resolve_module_export(target_mod, local_name, false, prod_mod)
            };
            targets.extend(self.filter_callable(found, caller.module_path));
        }
        targets.sort_unstable();
        targets.dedup();
        targets
    }

    /// Resolve a symbol (or default export) exported by `module`, following up to
    /// `self.index.max_reexport_depth()` barrel hops across direct hits, renamed local exports,
    /// named/wildcard re-exports, and two-step `ImportedBinding` exports.
    fn resolve_module_export(
        &self,
        module: &ModulePath,
        symbol: &str,
        is_default: bool,
        prod_caller_mod: Option<&ModulePath>,
    ) -> Vec<FuncId> {
        let mut walk = ExportWalk::new(prod_caller_mod);
        self.resolve_module_export_recursive(module, symbol, is_default, 0, &mut walk);
        walk.finish()
    }

    fn resolve_subtree_export(
        &self,
        prefix: &ModulePath,
        symbol: &str,
        prod_caller_mod: Option<&ModulePath>,
    ) -> Vec<FuncId> {
        let mut walk = ExportWalk::new(prod_caller_mod);
        self.resolve_subtree_export_recursive(prefix, symbol, 0, &mut walk);
        walk.finish()
    }

    fn resolve_subtree_export_recursive(
        &self,
        prefix: &ModulePath,
        symbol: &str,
        depth: usize,
        walk: &mut ExportWalk<'_>,
    ) {
        if depth > self.index.max_reexport_depth()
            || !self.index.has_prod_subtree(self.lang, prefix)
            || !walk
                .visited_subtrees
                .insert((prefix.clone(), symbol.to_string()))
        {
            return;
        }
        for &fid in self.index.prod_free_named(self.lang, symbol) {
            if self
                .index
                .codebase()
                .func(fid)
                .module_path
                .is_same_or_child_of(prefix)
            {
                walk.out.push(fid);
            }
        }
        for &exporting_mod in self.index.subtree_exporting_mods(self.lang, prefix) {
            self.resolve_module_export_recursive(exporting_mod, symbol, false, depth, walk);
        }
    }

    /// Resolve identifier targets for production reachability and caller scopes using strict
    /// lexical and module-graph resolution (no global name-only free-function fallback for tests).
    pub(super) fn ident_targets(
        &self,
        file_id: FileId,
        caller_is_test: bool,
        module_path: &'a ModulePath,
        ident: &'a str,
        include_methods: bool,
    ) -> Vec<FuncId> {
        let mut targets = self.resolve_free_in_scope(file_id, caller_is_test, module_path, ident);
        if include_methods {
            for &fid in self.index.prod_methods_named(self.lang, ident) {
                if self
                    .index
                    .is_callable_from(self.index.codebase().func(fid), module_path)
                {
                    targets.push(fid);
                }
            }
        }
        targets
    }

    fn resolve_module_export_recursive(
        &self,
        module: &ModulePath,
        symbol: &str,
        is_default: bool,
        depth: usize,
        walk: &mut ExportWalk<'_>,
    ) {
        if depth > self.index.max_reexport_depth()
            || !walk
                .visited
                .insert((module.clone(), symbol.to_string(), is_default))
        {
            return;
        }
        if is_default {
            if let Some(fid) = self.index.prod_default_func_in_mod(self.lang, module) {
                walk.out.push(fid);
                return;
            }
        } else {
            let direct = self.index.prod_free_in_mod(self.lang, module, symbol);
            if !direct.is_empty() {
                walk.out.extend_from_slice(direct);
                return;
            }
        }
        for &file_id in self.index.prod_files_in_mod(self.lang, module) {
            let file = self.index.codebase().file(file_id);
            for exp in &file.exports {
                if exp.origin == ExportOrigin::DirectExternal {
                    continue;
                }
                let is_bare_wildcard = exp.is_wildcard && exp.exported_name.is_empty();
                let matches = if is_default {
                    exp.is_default
                } else if exp.is_wildcard {
                    is_bare_wildcard
                } else {
                    exp.exported_name == symbol
                };
                if !matches {
                    continue;
                }
                if let Some(ref src_mod) = exp.source_module {
                    let target_sym = if is_bare_wildcard {
                        symbol
                    } else {
                        exp.symbol.as_str()
                    };
                    let target_default = !is_bare_wildcard && target_sym == "default";
                    if exp.target_scope == ImportTargetScope::ModuleTree && !target_default {
                        self.resolve_subtree_export_recursive(src_mod, target_sym, depth + 1, walk);
                    } else {
                        self.resolve_module_export_recursive(
                            src_mod,
                            target_sym,
                            target_default,
                            depth + 1,
                            walk,
                        );
                    }
                } else if exp.origin == ExportOrigin::DirectUnresolvedProject {
                    if let Some(caller_mod) = walk.prod_caller_mod {
                        let target_sym = if is_bare_wildcard || exp.symbol == "default" {
                            symbol
                        } else {
                            exp.symbol.as_str()
                        };
                        if !target_sym.is_empty() && target_sym != "default" {
                            self.push_callable_prod_named(target_sym, caller_mod, &mut walk.out);
                        }
                    }
                } else if exp.origin == ExportOrigin::ImportedBinding {
                    for &imp in self
                        .index
                        .explicit_imports_for(file_id, exp.symbol.as_str())
                    {
                        if !imp.in_test_module && imp.origin == ImportOrigin::Project {
                            self.walk_project_import(imp, depth + 1, walk);
                        }
                    }
                } else if exp.origin == ExportOrigin::Local {
                    walk.out.extend_from_slice(self.index.prod_free_in_mod(
                        self.lang,
                        module,
                        exp.symbol.as_str(),
                    ));
                }
            }
        }
    }
}
