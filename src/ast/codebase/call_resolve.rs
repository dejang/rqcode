use super::model::{FileId, FuncId, IndexedFunc, IndexedType, TypeId};
use crate::ast::item::{
    CallKind, CallReceiver, ExportDecl, ExportOrigin, ImportDecl, ImportKind, ImportOrigin,
};
use crate::ast::{FileAst, LanguageId, ModulePath};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

#[derive(Clone, Copy, PartialEq, Eq)]
enum LookupOutcome {
    Found(FuncId),
    Ambiguous,
    Missing,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum VisitKey {
    Named(ModulePath, String),
    Default(ModulePath),
}

struct ProdTestMap<K, V> {
    prod: HashMap<K, V>,
    test: HashMap<K, V>,
}

impl<K, V> Default for ProdTestMap<K, V> {
    fn default() -> Self {
        Self {
            prod: HashMap::new(),
            test: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash, V> ProdTestMap<K, V> {
    fn map_mut(&mut self, is_test: bool) -> &mut HashMap<K, V> {
        if is_test {
            &mut self.test
        } else {
            &mut self.prod
        }
    }

    fn get(&self, key: &K, allow_test: bool) -> Option<&V> {
        self.prod
            .get(key)
            .or_else(|| allow_test.then(|| self.test.get(key)).flatten())
    }

    fn get_test_first(&self, key: &K, allow_test: bool) -> Option<&V> {
        allow_test
            .then(|| self.test.get(key))
            .flatten()
            .or_else(|| self.prod.get(key))
    }
}

#[derive(Default)]
struct FreeFnIndex {
    file_mod: HashMap<(FileId, ModulePath), HashMap<String, FuncId>>,
    module: HashMap<(LanguageId, ModulePath), HashMap<String, FuncId>>,
    lang_name: HashMap<(LanguageId, String), Vec<FuncId>>,
}

impl FreeFnIndex {
    fn insert(&mut self, func: &IndexedFunc, lang: LanguageId) {
        self.file_mod
            .entry((func.file_id, func.module_path.clone()))
            .or_default()
            .insert(func.decl.name.clone(), func.id);
        self.module
            .entry((lang, func.module_path.clone()))
            .or_default()
            .insert(func.decl.name.clone(), func.id);
        self.lang_name
            .entry((lang, func.decl.name.clone()))
            .or_default()
            .push(func.id);
    }

    fn find_unique(
        &self,
        lang: LanguageId,
        symbol: &str,
        mut pred: impl FnMut(FuncId) -> bool,
    ) -> LookupOutcome {
        let Some(candidates) = self.lang_name.get(&(lang, symbol.to_string())) else {
            return LookupOutcome::Missing;
        };
        let mut matched = None;
        for &fid in candidates {
            if pred(fid) {
                if matched.is_some() {
                    return LookupOutcome::Ambiguous;
                }
                matched = Some(fid);
            }
        }
        matched.map_or(LookupOutcome::Missing, LookupOutcome::Found)
    }
}

struct FuncIndex<'a> {
    files: &'a [FileAst],
    types: &'a [IndexedType],
    func_files: Vec<FileId>,
    func_modules: Vec<ModulePath>,
    func_is_test: Vec<bool>,
    modules_with_files: HashSet<(LanguageId, ModulePath)>,
    free_prod: FreeFnIndex,
    free_test: FreeFnIndex,
    default_by_mod: ProdTestMap<(LanguageId, ModulePath), FuncId>,
    method_by_owner: ProdTestMap<TypeId, HashMap<String, FuncId>>,
    named_imports: ProdTestMap<(FileId, &'a str), &'a ImportDecl>,
    wildcard_imports: ProdTestMap<FileId, Vec<&'a ImportDecl>>,
    exports_by_mod: ProdTestMap<(LanguageId, ModulePath), Vec<&'a ExportDecl>>,
}

impl<'a> FuncIndex<'a> {
    fn build(files: &'a [FileAst], types: &'a [IndexedType], functions: &[IndexedFunc]) -> Self {
        let mut index = Self {
            files,
            types,
            func_files: Vec::with_capacity(functions.len()),
            func_modules: Vec::with_capacity(functions.len()),
            func_is_test: Vec::with_capacity(functions.len()),
            modules_with_files: HashSet::with_capacity(files.len()),
            free_prod: FreeFnIndex::default(),
            free_test: FreeFnIndex::default(),
            default_by_mod: ProdTestMap::default(),
            method_by_owner: ProdTestMap::default(),
            named_imports: ProdTestMap::default(),
            wildcard_imports: ProdTestMap::default(),
            exports_by_mod: ProdTestMap::default(),
        };
        index.index_functions(functions);
        index.index_files();
        index
    }

    fn index_functions(&mut self, functions: &[IndexedFunc]) {
        for (i, func) in functions.iter().enumerate() {
            assert_eq!(func.id.0, i, "indexed function id must match its position");
            self.func_files.push(func.file_id);
            self.func_modules.push(func.module_path.clone());
            let file = &self.files[func.file_id.0];
            let lang = file.language;
            let is_test = func.decl.role.is_test_code() || file.is_test_file();
            self.func_is_test.push(is_test);

            if func.decl.is_free_function() {
                if is_test {
                    self.free_test.insert(func, lang);
                } else {
                    self.free_prod.insert(func, lang);
                }
                if func.decl.export_binding.is_default() {
                    self.default_by_mod
                        .map_mut(is_test)
                        .insert((lang, func.module_path.clone()), func.id);
                }
            } else if let Some(owner_id) = func.resolved_owner {
                self.method_by_owner
                    .map_mut(is_test)
                    .entry(owner_id)
                    .or_default()
                    .insert(func.decl.name.clone(), func.id);
            }
        }
    }

    fn index_files(&mut self) {
        for (file_idx, file) in self.files.iter().enumerate() {
            let file_id = FileId(file_idx);
            let is_test_file = file.is_test_file();
            self.modules_with_files
                .insert((file.language, file.module_path.clone()));
            for imp in &file.imports {
                let is_test_imp = imp.in_test_module || is_test_file;
                if imp.kind == ImportKind::Wildcard {
                    self.wildcard_imports
                        .map_mut(is_test_imp)
                        .entry(file_id)
                        .or_default()
                        .push(imp);
                } else {
                    self.named_imports
                        .map_mut(is_test_imp)
                        .insert((file_id, imp.local_name()), imp);
                }
            }
            if !file.exports.is_empty() {
                self.exports_by_mod
                    .map_mut(is_test_file)
                    .entry((file.language, file.module_path.clone()))
                    .or_default()
                    .extend(
                        file.exports
                            .iter()
                            .filter(|e| e.origin != ExportOrigin::DirectExternal),
                    );
            }
        }
    }

    fn resolve_method(
        &self,
        owner_tid: TypeId,
        callee: &str,
        lang: LanguageId,
        allow_test: bool,
    ) -> Option<FuncId> {
        let mut visited = HashSet::new();
        let mut stack = vec![owner_tid];
        while let Some(tid) = stack.pop() {
            if !visited.insert(tid) || self.files[self.types[tid.0].file_id.0].language != lang {
                continue;
            }
            let found = self
                .method_by_owner
                .prod
                .get(&tid)
                .and_then(|m| m.get(callee))
                .or_else(|| {
                    allow_test
                        .then(|| {
                            self.method_by_owner
                                .test
                                .get(&tid)
                                .and_then(|m| m.get(callee))
                        })
                        .flatten()
                })
                .copied();
            if let Some(fid) = found
                && self.files[self.func_files[fid.0].0].language == lang
            {
                return Some(fid);
            }
            stack.extend(self.types[tid.0].resolved_base_types.iter().rev().copied());
        }
        None
    }

    fn module_exports(
        &self,
        lang: LanguageId,
        module: &ModulePath,
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ExportDecl> {
        let key = (lang, module.clone());
        let prod = self.exports_by_mod.prod.get(&key);
        let test = allow_test
            .then(|| self.exports_by_mod.test.get(&key))
            .flatten();
        [prod, test].into_iter().flatten().flatten().copied()
    }

    fn resolve_in_module(
        &self,
        lang: LanguageId,
        module: &ModulePath,
        symbol: &str,
        allow_test: bool,
        seen: &mut HashSet<VisitKey>,
    ) -> Option<FuncId> {
        if !seen.insert(VisitKey::Named(module.clone(), symbol.to_string())) {
            return None;
        }
        let key = (lang, module.clone());
        if let Some(&fid) = self.free_prod.module.get(&key).and_then(|m| m.get(symbol)) {
            return Some(fid);
        }
        if allow_test
            && let Some(&fid) = self.free_test.module.get(&key).and_then(|m| m.get(symbol))
        {
            return Some(fid);
        }
        for export in self.module_exports(lang, module, allow_test) {
            if export.is_wildcard && export.exported_name.is_empty() {
                if let Some(src) = export.source_module.as_ref()
                    && let Some(fid) = self.resolve_in_module(lang, src, symbol, allow_test, seen)
                {
                    return Some(fid);
                }
            } else if !export.is_default && export.exported_name == symbol {
                let target = if export.symbol.is_empty() {
                    symbol
                } else {
                    export.symbol.as_str()
                };
                let src = export.source_module.as_ref().unwrap_or(module);
                let resolved = self
                    .resolve_in_module(lang, src, target, allow_test, seen)
                    .or_else(|| {
                        (target == "default")
                            .then(|| self.resolve_default_in_module(lang, src, allow_test, seen))
                            .flatten()
                    });
                if resolved.is_some() {
                    return resolved;
                }
            }
        }
        None
    }

    fn resolve_default_in_module(
        &self,
        lang: LanguageId,
        module: &ModulePath,
        allow_test: bool,
        seen: &mut HashSet<VisitKey>,
    ) -> Option<FuncId> {
        if !seen.insert(VisitKey::Default(module.clone())) {
            return None;
        }
        if let Some(&fid) = self.default_by_mod.get(&(lang, module.clone()), allow_test) {
            return Some(fid);
        }
        for export in self.module_exports(lang, module, allow_test) {
            if !export.is_default {
                continue;
            }
            let resolved = match (export.source_module.as_ref(), export.symbol.as_str()) {
                (Some(src), "" | "default") => {
                    self.resolve_default_in_module(lang, src, allow_test, seen)
                }
                (Some(src), sym) => self.resolve_in_module(lang, src, sym, allow_test, seen),
                (None, sym) if !sym.is_empty() => {
                    self.resolve_in_module(lang, module, sym, allow_test, seen)
                }
                (None, _) => None,
            };
            if resolved.is_some() {
                return resolved;
            }
        }
        None
    }

    fn resolve_unique(
        &self,
        lang: LanguageId,
        symbol: &str,
        allow_test: bool,
        mut pred: impl FnMut(FuncId) -> bool,
    ) -> Option<FuncId> {
        match self.free_prod.find_unique(lang, symbol, &mut pred) {
            LookupOutcome::Found(fid) => Some(fid),
            LookupOutcome::Missing if allow_test => {
                match self.free_test.find_unique(lang, symbol, pred) {
                    LookupOutcome::Found(fid) => Some(fid),
                    LookupOutcome::Ambiguous | LookupOutcome::Missing => None,
                }
            }
            LookupOutcome::Ambiguous | LookupOutcome::Missing => None,
        }
    }

    fn resolve_in_subtree(
        &self,
        lang: LanguageId,
        root: &ModulePath,
        symbol: &str,
        allow_test: bool,
    ) -> Option<FuncId> {
        self.resolve_unique(lang, symbol, allow_test, |fid| {
            self.func_modules[fid.0].is_same_or_child_of(root)
        })
    }

    fn resolve_by_suffix(
        &self,
        lang: LanguageId,
        segs: &[String],
        symbol: &str,
        allow_test: bool,
    ) -> Option<FuncId> {
        if segs.is_empty() {
            return None;
        }
        self.resolve_unique(lang, symbol, allow_test, |fid| {
            self.func_modules[fid.0].matches_suffix(segs.iter().rev().map(String::as_str))
        })
    }

    fn resolve_local(
        &self,
        caller: &IndexedFunc,
        lang: LanguageId,
        name: &str,
        is_test: bool,
    ) -> Option<FuncId> {
        let key = (caller.file_id, caller.module_path.clone());
        if is_test && let Some(&fid) = self.free_test.file_mod.get(&key).and_then(|m| m.get(name)) {
            return Some(fid);
        }
        if let Some(&fid) = self.free_prod.file_mod.get(&key).and_then(|m| m.get(name)) {
            return Some(fid);
        }
        self.resolve_in_module(
            lang,
            &caller.module_path,
            name,
            is_test,
            &mut HashSet::new(),
        )
    }

    fn resolve_free(&self, caller: &IndexedFunc, name: &str) -> Option<FuncId> {
        let lang = self.files[caller.file_id.0].language;
        let is_test = self.func_is_test[caller.id.0];
        if let Some(fid) = self.resolve_local(caller, lang, name, is_test) {
            return Some(fid);
        }
        if let Some(&imp) = self
            .named_imports
            .get_test_first(&(caller.file_id, name), is_test)
        {
            let mut seen = HashSet::new();
            return match imp.kind {
                ImportKind::Default => {
                    let m = imp.resolved_module.as_ref()?;
                    self.resolve_default_in_module(lang, m, is_test, &mut seen)
                }
                ImportKind::Named => {
                    if let Some(m) = imp.resolved_module.as_ref() {
                        self.resolve_in_module(lang, m, &imp.symbol, is_test, &mut seen)
                            .or_else(|| {
                                (imp.symbol == "default")
                                    .then(|| {
                                        self.resolve_default_in_module(lang, m, is_test, &mut seen)
                                    })
                                    .flatten()
                            })
                    } else if imp.origin == ImportOrigin::Project {
                        self.resolve_by_suffix(lang, &imp.module_segments, &imp.symbol, is_test)
                    } else {
                        None
                    }
                }
                ImportKind::Namespace | ImportKind::Wildcard => None,
            };
        }
        let wildcards = [
            is_test
                .then(|| self.wildcard_imports.test.get(&caller.file_id))
                .flatten(),
            self.wildcard_imports.prod.get(&caller.file_id),
        ];
        // Pass 1: exact module matches across all wildcards before any package-subtree fallback.
        let mut seen = HashSet::new();
        for imp in wildcards.into_iter().flatten().flatten().copied() {
            if let Some(m) = imp.resolved_module.as_ref() {
                seen.clear();
                if let Some(fid) = self.resolve_in_module(lang, m, name, is_test, &mut seen) {
                    return Some(fid);
                }
            }
        }
        // Pass 2: subtree fallback only for project package-root wildcards without a direct file.
        for imp in wildcards.into_iter().flatten().flatten().copied() {
            if imp.origin == ImportOrigin::Project
                && let Some(m) = imp.resolved_module.as_ref()
                && !self.modules_with_files.contains(&(lang, m.clone()))
                && let Some(fid) = self.resolve_in_subtree(lang, m, name, is_test)
            {
                return Some(fid);
            }
        }
        None
    }

    fn resolve_scoped_namespace(
        &self,
        caller: &IndexedFunc,
        ns: &str,
        name: &str,
    ) -> Option<FuncId> {
        let file = &self.files[caller.file_id.0];
        let lang = file.language;
        let is_test = self.func_is_test[caller.id.0];
        let sep = if ns.contains("::") {
            "::"
        } else if !file.member_separator.is_empty() && ns.contains(file.member_separator) {
            file.member_separator
        } else {
            ""
        };
        let segs: Vec<String> = if sep.is_empty() {
            (!ns.is_empty())
                .then(|| ns.to_string())
                .into_iter()
                .collect()
        } else {
            ns.split(sep)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        };
        if segs.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        if let Some(&imp) = self
            .named_imports
            .get_test_first(&(caller.file_id, segs[0].as_str()), is_test)
        {
            let push_sym = match imp.kind {
                ImportKind::Namespace => false,
                ImportKind::Named => true,
                ImportKind::Default | ImportKind::Wildcard => return None,
            };
            let tail = &segs[1..];
            return if let Some(base) = imp.resolved_module.as_ref() {
                let start = if push_sym {
                    base.push(&imp.symbol)
                } else {
                    base.clone()
                };
                let target_mod = extend_module_path(&start, tail);
                self.resolve_in_module(lang, &target_mod, name, is_test, &mut seen)
            } else if imp.origin == ImportOrigin::Project {
                let mut full = imp.module_segments.clone();
                if push_sym {
                    full.push(imp.symbol.clone());
                }
                full.extend(tail.iter().cloned());
                self.resolve_by_suffix(lang, &full, name, is_test)
            } else {
                None
            };
        }
        let child_mod = extend_module_path(&caller.module_path, &segs);
        if let Some(fid) = self.resolve_in_module(lang, &child_mod, name, is_test, &mut seen) {
            return Some(fid);
        }
        let mod_path = ModulePath::new(segs.clone());
        seen.clear();
        if let Some(fid) = self.resolve_in_module(lang, &mod_path, name, is_test, &mut seen) {
            return Some(fid);
        }
        if !self.modules_with_files.contains(&(lang, mod_path.clone()))
            && let Some(fid) = self.resolve_in_subtree(lang, &mod_path, name, is_test)
        {
            return Some(fid);
        }
        self.resolve_by_suffix(lang, &segs, name, is_test)
    }

    fn resolve_call(&self, caller: &IndexedFunc, call_idx: usize) -> Option<FuncId> {
        let call = &caller.decl.calls[call_idx];
        let lang = self.files[caller.file_id.0].language;
        let is_test = self.func_is_test[caller.id.0];
        let receiver_tid = caller
            .resolved_call_receivers
            .get(call_idx)
            .copied()
            .flatten();
        match call.kind {
            CallKind::Method => self.resolve_method(receiver_tid?, &call.callee, lang, is_test),
            CallKind::Scoped => {
                if let Some(tid) = receiver_tid {
                    return self.resolve_method(tid, &call.callee, lang, is_test);
                }
                if let Some(CallReceiver::Named(ns)) = call.receiver.as_ref() {
                    return self.resolve_scoped_namespace(caller, ns, &call.callee);
                }
                None
            }
            CallKind::SameModule => self.resolve_local(caller, lang, &call.callee, is_test),
            CallKind::Free => self.resolve_free(caller, &call.callee),
        }
    }
}

fn extend_module_path(base: &ModulePath, tail: &[String]) -> ModulePath {
    let mut segs: Vec<String> = base.segments().to_vec();
    segs.extend(tail.iter().cloned());
    ModulePath::new(segs)
}

pub(super) fn resolve_callees(
    files: &[FileAst],
    types: &[IndexedType],
    functions: &mut [IndexedFunc],
) {
    let index = FuncIndex::build(files, types, functions);
    for func in functions.iter_mut() {
        func.resolved_callees.clear();
        func.resolved_callees.reserve(func.decl.calls.len());
        for idx in 0..func.decl.calls.len() {
            func.resolved_callees.push(index.resolve_call(func, idx));
        }
    }
}
