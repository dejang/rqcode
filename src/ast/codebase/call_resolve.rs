use super::model::{FileId, FuncId, IndexedFunc, IndexedType, TypeId};
use crate::ast::item::{
    CallKind, CallReceiver, ExportDecl, ExportOrigin, ImportDecl, ImportKind, ImportOrigin,
    ImportTargetScope,
};
use crate::ast::{FileAst, LanguageId, ModulePath};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

#[derive(Clone, PartialEq, Eq, Hash)]
enum VisitKey {
    Named(ModulePath, String),
    Subtree(ModulePath, String),
    Default(ModulePath),
}

struct LookupCtx<'s> {
    lang: LanguageId,
    allow_test: bool,
    seen: &'s mut HashSet<VisitKey>,
}

struct FuncMeta {
    file_id: FileId,
    module_path: ModulePath,
    is_test: bool,
}

struct ProdTestMap<K, V> {
    prod: HashMap<K, V>,
    test: HashMap<K, V>,
}

impl<K: Eq + Hash, V> ProdTestMap<K, V> {
    fn new() -> Self {
        Self {
            prod: HashMap::new(),
            test: HashMap::new(),
        }
    }

    fn map_mut(&mut self, is_test: bool) -> &mut HashMap<K, V> {
        if is_test {
            &mut self.test
        } else {
            &mut self.prod
        }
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
        let (m, n, id) = (&func.module_path, &func.decl.name, func.id);
        self.file_mod
            .entry((func.file_id, m.clone()))
            .or_default()
            .insert(n.clone(), id);
        self.module
            .entry((lang, m.clone()))
            .or_default()
            .insert(n.clone(), id);
        self.lang_name
            .entry((lang, n.clone()))
            .or_default()
            .push(id);
    }

    /// `Ok(Some(fid))` = unique match, `Ok(None)` = no match, `Err(())` = ambiguous.
    fn find_unique(
        &self,
        lang: LanguageId,
        symbol: &str,
        mut pred: impl FnMut(FuncId) -> bool,
    ) -> Result<Option<FuncId>, ()> {
        let Some(candidates) = self.lang_name.get(&(lang, symbol.to_string())) else {
            return Ok(None);
        };
        let mut matched = None;
        for &fid in candidates {
            if pred(fid) {
                if matched.is_some() {
                    return Err(());
                }
                matched = Some(fid);
            }
        }
        Ok(matched)
    }
}

struct FuncIndex<'a> {
    files: &'a [FileAst],
    types: &'a [IndexedType],
    funcs: Vec<FuncMeta>,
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
        let mut idx = Self {
            files,
            types,
            funcs: Vec::with_capacity(functions.len()),
            modules_with_files: HashSet::with_capacity(files.len()),
            free_prod: FreeFnIndex::default(),
            free_test: FreeFnIndex::default(),
            default_by_mod: ProdTestMap::new(),
            method_by_owner: ProdTestMap::new(),
            named_imports: ProdTestMap::new(),
            wildcard_imports: ProdTestMap::new(),
            exports_by_mod: ProdTestMap::new(),
        };
        for (i, func) in functions.iter().enumerate() {
            assert_eq!(func.id.0, i, "indexed function id must match its position");
            let file = &files[func.file_id.0];
            let lang = file.language;
            let is_test = func.decl.role.is_test_code() || file.is_test_file();
            idx.funcs.push(FuncMeta {
                file_id: func.file_id,
                module_path: func.module_path.clone(),
                is_test,
            });
            if func.decl.is_free_function() {
                let free = if is_test {
                    &mut idx.free_test
                } else {
                    &mut idx.free_prod
                };
                free.insert(func, lang);
                if func.decl.export_binding.is_default() {
                    let key = (lang, func.module_path.clone());
                    idx.default_by_mod.map_mut(is_test).insert(key, func.id);
                }
            } else if let Some(owner_id) = func.resolved_owner {
                let owners = idx.method_by_owner.map_mut(is_test);
                owners
                    .entry(owner_id)
                    .or_default()
                    .insert(func.decl.name.clone(), func.id);
            }
        }
        for (file_idx, file) in files.iter().enumerate() {
            let file_id = FileId(file_idx);
            let is_test_file = file.is_test_file();
            let mod_key = (file.language, file.module_path.clone());
            idx.modules_with_files.insert(mod_key.clone());
            for imp in &file.imports {
                let is_test_imp = imp.in_test_module || is_test_file;
                if imp.kind == ImportKind::Wildcard {
                    let w = idx.wildcard_imports.map_mut(is_test_imp);
                    w.entry(file_id).or_default().push(imp);
                } else {
                    let n = idx.named_imports.map_mut(is_test_imp);
                    n.insert((file_id, imp.local_name()), imp);
                }
            }
            if !file.exports.is_empty() {
                let dst = idx.exports_by_mod.map_mut(is_test_file).entry(mod_key);
                let exps = file
                    .exports
                    .iter()
                    .filter(|e| e.origin != ExportOrigin::DirectExternal);
                dst.or_default().extend(exps);
            }
        }
        idx
    }

    fn resolve_method(
        &self,
        owner_tid: TypeId,
        callee: &str,
        ctx: &LookupCtx<'_>,
    ) -> Option<FuncId> {
        let mut visited = HashSet::new();
        let mut stack = vec![owner_tid];
        while let Some(tid) = stack.pop() {
            let ty = &self.types[tid.0];
            if !visited.insert(tid) || self.files[ty.file_id.0].language != ctx.lang {
                continue;
            }
            let map = &self.method_by_owner;
            let prod = map.prod.get(&tid).and_then(|m| m.get(callee));
            let test = ctx
                .allow_test
                .then(|| map.test.get(&tid)?.get(callee))
                .flatten();
            if let Some(&fid) = prod.or(test)
                && self.files[self.funcs[fid.0].file_id.0].language == ctx.lang
            {
                return Some(fid);
            }
            stack.extend(ty.resolved_base_types.iter().rev().copied());
        }
        None
    }

    fn module_exports<'b>(
        &'b self,
        module: &ModulePath,
        lang: LanguageId,
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ExportDecl> + use<'a, 'b> {
        let key = (lang, module.clone());
        let prod = self.exports_by_mod.prod.get(&key);
        let test = allow_test
            .then(|| self.exports_by_mod.test.get(&key))
            .flatten();
        [prod, test].into_iter().flatten().flatten().copied()
    }

    fn resolve_in_scope(
        &self,
        target: &ModulePath,
        scope: ImportTargetScope,
        symbol: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        if scope == ImportTargetScope::ModuleTree {
            self.resolve_in_subtree(target, symbol, ctx)
        } else {
            self.resolve_in_module(target, symbol, ctx)
        }
    }

    fn resolve_in_module(
        &self,
        module: &ModulePath,
        symbol: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let visit = VisitKey::Named(module.clone(), symbol.to_string());
        if !ctx.seen.insert(visit) {
            return None;
        }
        let key = (ctx.lang, module.clone());
        let prod = self.free_prod.module.get(&key).and_then(|m| m.get(symbol));
        let fm = &self.free_test.module;
        let test = ctx.allow_test.then(|| fm.get(&key)?.get(symbol)).flatten();
        if let Some(&fid) = prod.or(test) {
            return Some(fid);
        }
        for exp in self.module_exports(module, ctx.lang, ctx.allow_test) {
            if exp.is_wildcard && exp.exported_name.is_empty() {
                if let Some(src) = exp.source_module.as_ref()
                    && let Some(fid) = self.resolve_in_scope(src, exp.target_scope, symbol, ctx)
                {
                    return Some(fid);
                }
            } else if !exp.is_default && exp.exported_name == symbol {
                let target = if exp.symbol.is_empty() {
                    symbol
                } else {
                    &exp.symbol
                };
                let (src, scope) = match exp.source_module.as_ref() {
                    Some(s) => (s, exp.target_scope),
                    None => (module, ImportTargetScope::ExactModule),
                };
                if let Some(fid) = self.resolve_in_scope(src, scope, target, ctx) {
                    return Some(fid);
                }
                if target == "default"
                    && let Some(fid) = self.resolve_default_in_module(src, ctx)
                {
                    return Some(fid);
                }
            }
        }
        None
    }

    fn resolve_default_in_module(
        &self,
        module: &ModulePath,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        if !ctx.seen.insert(VisitKey::Default(module.clone())) {
            return None;
        }
        let key = (ctx.lang, module.clone());
        let map = &self.default_by_mod;
        let test = ctx.allow_test.then(|| map.test.get(&key)).flatten();
        if let Some(&fid) = map.prod.get(&key).or(test) {
            return Some(fid);
        }
        for exp in self
            .module_exports(module, ctx.lang, ctx.allow_test)
            .filter(|e| e.is_default)
        {
            let hit = match (exp.source_module.as_ref(), exp.symbol.as_str()) {
                (Some(src), "" | "default") => self.resolve_default_in_module(src, ctx),
                (Some(src), sym) => self.resolve_in_module(src, sym, ctx),
                (None, sym) if !sym.is_empty() => self.resolve_in_module(module, sym, ctx),
                (None, _) => None,
            };
            if hit.is_some() {
                return hit;
            }
        }
        None
    }

    fn resolve_unique(
        &self,
        ctx: &LookupCtx<'_>,
        symbol: &str,
        mut pred: impl FnMut(FuncId) -> bool,
    ) -> Result<Option<FuncId>, ()> {
        match self.free_prod.find_unique(ctx.lang, symbol, &mut pred) {
            Ok(Some(fid)) => Ok(Some(fid)),
            Ok(None) if ctx.allow_test => self.free_test.find_unique(ctx.lang, symbol, pred),
            other => other,
        }
    }

    fn resolve_in_subtree(
        &self,
        root: &ModulePath,
        symbol: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let visit = VisitKey::Subtree(root.clone(), symbol.to_string());
        if !ctx.seen.insert(visit) {
            return None;
        }
        match self.resolve_unique(ctx, symbol, |fid| {
            self.funcs[fid.0].module_path.is_same_or_child_of(root)
        }) {
            Ok(Some(fid)) => return Some(fid),
            Err(()) => return None,
            Ok(None) => {}
        }
        let mut matched = None;
        let maps = [
            Some(&self.exports_by_mod.prod),
            ctx.allow_test.then_some(&self.exports_by_mod.test),
        ];
        for (exp_lang, exp_mod) in maps.into_iter().flatten().flat_map(HashMap::keys) {
            if *exp_lang == ctx.lang
                && exp_mod.is_same_or_child_of(root)
                && let Some(fid) = self.resolve_in_module(exp_mod, symbol, ctx)
            {
                if matched.is_some_and(|prev| prev != fid) {
                    return None;
                }
                matched = Some(fid);
            }
        }
        matched
    }

    fn resolve_by_suffix(
        &self,
        ctx: &LookupCtx<'_>,
        segs: &[String],
        symbol: &str,
    ) -> Option<FuncId> {
        if segs.is_empty() {
            return None;
        }
        self.resolve_unique(ctx, symbol, |fid| {
            self.funcs[fid.0]
                .module_path
                .matches_suffix(segs.iter().rev().map(String::as_str))
        })
        .ok()
        .flatten()
    }

    fn resolve_local(
        &self,
        caller: &IndexedFunc,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let key = (caller.file_id, caller.module_path.clone());
        let ft = &self.free_test.file_mod;
        let test = ctx.allow_test.then(|| ft.get(&key)?.get(name)).flatten();
        let prod = self.free_prod.file_mod.get(&key).and_then(|m| m.get(name));
        if let Some(&fid) = test.or(prod) {
            return Some(fid);
        }
        self.resolve_in_module(&caller.module_path, name, ctx)
    }

    fn resolve_free(
        &self,
        caller: &IndexedFunc,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        if let Some(fid) = self.resolve_local(caller, name, ctx) {
            return Some(fid);
        }
        ctx.seen.clear();
        let named = self
            .named_imports
            .get_test_first(&(caller.file_id, name), ctx.allow_test);
        if let Some(&imp) = named {
            return match imp.kind {
                ImportKind::Default => {
                    self.resolve_default_in_module(imp.resolved_module.as_ref()?, ctx)
                }
                ImportKind::Named => {
                    let Some(m) = imp.resolved_module.as_ref() else {
                        return (imp.origin == ImportOrigin::Project)
                            .then(|| self.resolve_by_suffix(ctx, &imp.module_segments, &imp.symbol))
                            .flatten();
                    };
                    if let Some(fid) = self.resolve_in_module(m, &imp.symbol, ctx) {
                        return Some(fid);
                    }
                    if imp.symbol == "default"
                        && let Some(fid) = self.resolve_default_in_module(m, ctx)
                    {
                        return Some(fid);
                    }
                    (imp.target_scope == ImportTargetScope::ModuleTree)
                        .then(|| self.resolve_in_subtree(m, &imp.symbol, ctx))
                        .flatten()
                }
                ImportKind::Namespace | ImportKind::Wildcard => None,
            };
        }
        let wt = &self.wildcard_imports.test;
        let w_test = ctx.allow_test.then(|| wt.get(&caller.file_id)).flatten();
        let wildcards = [w_test, self.wildcard_imports.prod.get(&caller.file_id)];
        for imp in wildcards.into_iter().flatten().flatten().copied() {
            if imp.origin == ImportOrigin::Project
                && let Some(m) = imp.resolved_module.as_ref()
            {
                ctx.seen.clear();
                if let Some(fid) = self.resolve_in_module(m, name, ctx) {
                    return Some(fid);
                }
            }
        }
        for imp in wildcards.into_iter().flatten().flatten().copied() {
            if imp.origin == ImportOrigin::Project
                && let Some(m) = imp.resolved_module.as_ref()
                && (imp.target_scope == ImportTargetScope::ModuleTree
                    || !self.modules_with_files.contains(&(ctx.lang, m.clone())))
            {
                ctx.seen.clear();
                if let Some(fid) = self.resolve_in_subtree(m, name, ctx) {
                    return Some(fid);
                }
            }
        }
        None
    }

    fn resolve_scoped_namespace(
        &self,
        caller: &IndexedFunc,
        ns: &str,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        if ns.is_empty() {
            return None;
        }
        let msep = self.files[caller.file_id.0].member_separator;
        let sep = if ns.contains("::") { "::" } else { msep };
        let segs: Vec<String> = if !sep.is_empty() && ns.contains(sep) {
            ns.split(sep)
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect()
        } else {
            vec![ns.to_string()]
        };
        if segs.is_empty() {
            return None;
        }
        let key = (caller.file_id, segs[0].as_str());
        if let Some(&imp) = self.named_imports.get_test_first(&key, ctx.allow_test) {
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
                self.resolve_in_module(&start.extend_segments(tail), name, ctx)
            } else if imp.origin == ImportOrigin::Project {
                let mut full = imp.module_segments.clone();
                if push_sym {
                    full.push(imp.symbol.clone());
                }
                full.extend(tail.iter().cloned());
                self.resolve_by_suffix(ctx, &full, name)
            } else {
                None
            };
        }
        let child_mod = caller.module_path.extend_segments(&segs);
        if let Some(fid) = self.resolve_in_module(&child_mod, name, ctx) {
            return Some(fid);
        }
        let mod_path = ModulePath::new(segs.clone());
        ctx.seen.clear();
        if let Some(fid) = self.resolve_in_module(&mod_path, name, ctx) {
            return Some(fid);
        }
        if !self
            .modules_with_files
            .contains(&(ctx.lang, mod_path.clone()))
        {
            ctx.seen.clear();
            if let Some(fid) = self.resolve_in_subtree(&mod_path, name, ctx) {
                return Some(fid);
            }
        }
        self.resolve_by_suffix(ctx, &segs, name)
    }

    fn resolve_call(
        &self,
        caller: &IndexedFunc,
        call_idx: usize,
        seen: &mut HashSet<VisitKey>,
    ) -> Option<FuncId> {
        let call = &caller.decl.calls[call_idx];
        seen.clear();
        let mut ctx = LookupCtx {
            lang: self.files[caller.file_id.0].language,
            allow_test: self.funcs[caller.id.0].is_test,
            seen,
        };
        let receiver_tid = caller
            .resolved_call_receivers
            .get(call_idx)
            .copied()
            .flatten();
        match call.kind {
            CallKind::Method => self.resolve_method(receiver_tid?, &call.callee, &ctx),
            CallKind::Scoped => {
                if let Some(tid) = receiver_tid {
                    return self.resolve_method(tid, &call.callee, &ctx);
                }
                let Some(CallReceiver::Named(ns)) = call.receiver.as_ref() else {
                    return None;
                };
                self.resolve_scoped_namespace(caller, ns, &call.callee, &mut ctx)
            }
            CallKind::SameModule => self.resolve_local(caller, &call.callee, &mut ctx),
            CallKind::Free => self.resolve_free(caller, &call.callee, &mut ctx),
        }
    }
}

pub(super) fn resolve_callees(
    files: &[FileAst],
    types: &[IndexedType],
    functions: &mut [IndexedFunc],
) {
    let index = FuncIndex::build(files, types, functions);
    let mut seen = HashSet::new();
    for func in functions.iter_mut() {
        func.resolved_callees.clear();
        func.resolved_callees.reserve(func.decl.calls.len());
        for idx in 0..func.decl.calls.len() {
            func.resolved_callees
                .push(index.resolve_call(func, idx, &mut seen));
        }
    }
}
