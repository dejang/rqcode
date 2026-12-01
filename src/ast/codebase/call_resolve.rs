use super::model::{FileId, FuncId, IndexedFunc, IndexedType, TypeId};
use crate::ast::item::{
    CallKind, CallReceiver, ExportDecl, ExportOrigin, ImportDecl, ImportKind, ImportOrigin,
    ImportTargetScope, LocalBinding, ModuleDecl, Visibility,
};
use crate::ast::{FileAst, LanguageId, ModulePath};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum VisitKey {
    Named(ModulePath, String),
    Subtree(ModulePath, String),
    Default(ModulePath),
}

struct LookupCtx<'s> {
    lang: LanguageId,
    allow_test: bool,
    caller_mod: &'s ModulePath,
    seen: &'s mut HashSet<VisitKey>,
}

impl LookupCtx<'_> {
    fn branch(&self, f: impl FnOnce(&mut LookupCtx<'_>) -> Option<FuncId>) -> Option<FuncId> {
        let mut seen = self.seen.clone();
        f(&mut LookupCtx {
            seen: &mut seen,
            ..*self
        })
    }

    fn resolve_unique(
        &mut self,
        imps: &[&ImportDecl],
        mut f: impl FnMut(&ImportDecl, &mut LookupCtx<'_>) -> Option<FuncId>,
    ) -> Option<FuncId> {
        let (&first_imp, rest) = imps.split_first()?;
        if rest.is_empty() {
            return f(first_imp, self);
        }
        let first = self.branch(|b| f(first_imp, b))?;
        rest.iter()
            .all(|&imp| self.branch(|b| f(imp, b)) == Some(first))
            .then_some(first)
    }
}

struct FuncMeta {
    lang: LanguageId,
    module_path: ModulePath,
    visibility: Visibility,
    is_test: bool,
}

#[derive(Default)]
struct Layer<'a> {
    known_modules: HashSet<(LanguageId, ModulePath)>,
    free_file: HashMap<(FileId, ModulePath, String), FuncId>,
    free_mod: HashMap<(LanguageId, ModulePath, String), FuncId>,
    free_name: HashMap<(LanguageId, String), Vec<FuncId>>,
    default_by_mod: HashMap<(LanguageId, ModulePath), FuncId>,
    method_by_owner: HashMap<TypeId, HashMap<String, FuncId>>,
    named_imports: HashMap<(FileId, &'a str), Vec<&'a ImportDecl>>,
    imports_by_mod: HashMap<(LanguageId, ModulePath, &'a str), Vec<&'a ImportDecl>>,
    wildcard_imports: HashMap<FileId, Vec<&'a ImportDecl>>,
    exports_by_mod: BTreeMap<(LanguageId, ModulePath), Vec<&'a ExportDecl>>,
}

impl Layer<'_> {
    /// `Ok(Some(fid))` = unique match, `Ok(None)` = no match, `Err(())` = ambiguous.
    fn find_unique(
        &self,
        lang: LanguageId,
        sym: &str,
        mut pred: impl FnMut(FuncId) -> bool,
    ) -> Result<Option<FuncId>, ()> {
        let mut hit = None;
        if let Some(cands) = self.free_name.get(&(lang, sym.to_string())) {
            for &fid in cands {
                if pred(fid) && hit.replace(fid).is_some() {
                    return Err(());
                }
            }
        }
        Ok(hit)
    }
}

pub(super) struct FuncIndex<'a> {
    files: &'a [FileAst],
    types: &'a [IndexedType],
    funcs: Vec<FuncMeta>,
    mod_decls: HashMap<(FileId, &'a str), &'a ModuleDecl>,
    prod: Layer<'a>,
    test: Layer<'a>,
}

impl<'a> FuncIndex<'a> {
    pub(super) fn build(
        files: &'a [FileAst],
        types: &'a [IndexedType],
        functions: &[IndexedFunc],
    ) -> Self {
        let mut idx = Self {
            files,
            types,
            funcs: Vec::with_capacity(functions.len()),
            mod_decls: HashMap::new(),
            prod: Layer::default(),
            test: Layer::default(),
        };
        for (i, func) in functions.iter().enumerate() {
            assert_eq!(func.id.0, i, "indexed function id must match its position");
            let file = &files[func.file_id.0];
            let (lang, mp) = (file.language, func.module_path.clone());
            let is_test = func.decl.role.is_test_code() || file.is_test_file();
            idx.funcs.push(FuncMeta {
                lang,
                module_path: mp.clone(),
                visibility: func.decl.visibility,
                is_test,
            });
            let l = if is_test {
                &mut idx.test
            } else {
                &mut idx.prod
            };
            l.known_modules.insert((lang, mp.clone()));
            let (fid, n, id) = (func.file_id, &func.decl.name, func.id);
            if func.decl.is_free_function() {
                l.free_file.insert((fid, mp.clone(), n.clone()), id);
                l.free_mod.insert((lang, mp.clone(), n.clone()), id);
                l.free_name.entry((lang, n.clone())).or_default().push(id);
                if func.decl.export_binding.is_default() {
                    l.default_by_mod.insert((lang, mp), id);
                }
            } else if let Some(owner) = func.resolved_owner {
                l.method_by_owner
                    .entry(owner)
                    .or_default()
                    .insert(n.clone(), id);
            }
        }
        for (file_idx, file) in files.iter().enumerate() {
            let (fid, is_test) = (FileId(file_idx), file.is_test_file());
            for decl in &file.module_decls {
                idx.mod_decls.insert((fid, decl.name.as_str()), decl);
            }
            let mkey = (file.language, file.module_path.clone());
            let fl = if is_test {
                &mut idx.test
            } else {
                &mut idx.prod
            };
            fl.known_modules.insert(mkey.clone());
            if !file.exports.is_empty() {
                let dst = fl.exports_by_mod.entry(mkey).or_default();
                for exp in &file.exports {
                    if !exp.origin.is_external_or_unresolved() {
                        dst.push(exp);
                    }
                }
            }
            for imp in &file.imports {
                let is_t = imp.in_test_module || is_test;
                let l = if is_t { &mut idx.test } else { &mut idx.prod };
                if imp.kind == ImportKind::Wildcard {
                    l.wildcard_imports.entry(fid).or_default().push(imp);
                } else {
                    let name = imp.local_name();
                    l.named_imports.entry((fid, name)).or_default().push(imp);
                    if !imp.in_test_module {
                        let ikey = (file.language, file.module_path.clone(), name);
                        l.imports_by_mod.entry(ikey).or_default().push(imp);
                    }
                }
            }
        }
        idx
    }

    fn layers(&self, allow_test: bool, test_first: bool) -> impl Iterator<Item = &Layer<'a>> {
        let pair = match (allow_test, test_first) {
            (true, true) => [Some(&self.test), Some(&self.prod)],
            (true, false) => [Some(&self.prod), Some(&self.test)],
            (false, _) => [Some(&self.prod), None],
        };
        pair.into_iter().flatten()
    }

    fn resolve_mod_import(
        &self,
        m: &ModulePath,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let key = (ctx.lang, m.clone(), name);
        let imps = self
            .layers(ctx.allow_test, false)
            .find_map(|l| l.imports_by_mod.get(&key).map(Vec::as_slice))?;
        self.resolve_named_imports(imps, ctx)
    }

    fn make_ctx<'s>(
        &self,
        caller: &'s IndexedFunc,
        seen: &'s mut HashSet<VisitKey>,
    ) -> LookupCtx<'s> {
        seen.clear();
        let meta = &self.funcs[caller.id.0];
        LookupCtx {
            lang: meta.lang,
            allow_test: meta.is_test,
            caller_mod: &caller.module_path,
            seen,
        }
    }

    fn resolve_same_module(
        &self,
        caller: &IndexedFunc,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let key = (caller.file_id, caller.module_path.clone(), name.to_string());
        self.layers(ctx.allow_test, true)
            .find_map(|l| l.free_file.get(&key).copied())
            .or_else(|| {
                let imps = self.prod.named_imports.get(&(caller.file_id, name))?;
                self.resolve_named_imports(imps, ctx)
            })
            .or_else(|| self.resolve_in_module(&caller.module_path, name, ctx))
    }

    pub(super) fn resolve_binding_init(
        &self,
        caller: &IndexedFunc,
        owner_tid: Option<TypeId>,
        binding: &LocalBinding,
        seen: &mut HashSet<VisitKey>,
    ) -> Option<FuncId> {
        let init_name = binding.init_callee.as_deref()?;
        let mut ctx = self.make_ctx(caller, seen);
        if let Some(tid) = owner_tid {
            return self.resolve_method(tid, init_name, &ctx);
        }
        match binding.init_receiver.as_ref() {
            None if binding.init_call_kind == Some(CallKind::SameModule) => {
                self.resolve_same_module(caller, init_name, &mut ctx)
            }
            None if matches!(binding.init_call_kind, None | Some(CallKind::Free)) => {
                self.resolve_free(caller, init_name, &mut ctx)
            }
            Some(CallReceiver::Module(m)) => {
                self.resolve_target(m, ImportTargetScope::ExactModule, init_name, &mut ctx)
            }
            Some(CallReceiver::Named(ns)) if binding.init_call_kind == Some(CallKind::Scoped) => {
                self.resolve_scoped_namespace(caller, ns, init_name, &mut ctx)
            }
            _ => None,
        }
    }

    pub(super) fn resolve_all_callees(&self, functions: &mut [IndexedFunc]) {
        let mut seen = HashSet::new();
        for func in functions.iter_mut() {
            func.resolved_callees.clear();
            func.resolved_callees.reserve(func.decl.calls.len());
            for call_idx in 0..func.decl.calls.len() {
                let call = &func.decl.calls[call_idx];
                let mut ctx = self.make_ctx(func, &mut seen);
                let rtid = func.resolved_call_receivers.get(call_idx).and_then(|&t| t);
                func.resolved_callees.push(match call.kind {
                    CallKind::Method => {
                        rtid.and_then(|t| self.resolve_method(t, &call.callee, &ctx))
                    }
                    CallKind::Scoped => match (rtid, call.receiver.as_ref()) {
                        (Some(t), _) => self.resolve_method(t, &call.callee, &ctx),
                        (None, Some(CallReceiver::Module(m))) => {
                            let scope = ImportTargetScope::ExactModule;
                            self.resolve_target(m, scope, &call.callee, &mut ctx)
                        }
                        (None, Some(CallReceiver::Named(ns))) => {
                            self.resolve_scoped_namespace(func, ns, &call.callee, &mut ctx)
                        }
                        _ => None,
                    },
                    CallKind::SameModule => self.resolve_same_module(func, &call.callee, &mut ctx),
                    CallKind::Free => self.resolve_free(func, &call.callee, &mut ctx),
                });
            }
        }
    }

    fn wildcards<'b>(
        &'b self,
        fid: FileId,
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ImportDecl> + use<'a, 'b> {
        self.layers(allow_test, true)
            .filter_map(move |l| l.wildcard_imports.get(&fid))
            .flatten()
            .copied()
            .filter(|imp| imp.origin == ImportOrigin::Project)
    }

    fn module_exports<'b>(
        &'b self,
        key: (LanguageId, ModulePath),
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ExportDecl> + use<'a, 'b> {
        self.layers(allow_test, false)
            .filter_map(move |l| l.exports_by_mod.get(&key))
            .flatten()
            .copied()
    }

    fn resolve_method(&self, owner: TypeId, name: &str, ctx: &LookupCtx<'_>) -> Option<FuncId> {
        let (mut visited, mut stack) = (HashSet::new(), vec![owner]);
        while let Some(tid) = stack.pop() {
            let ty = &self.types[tid.0];
            if !visited.insert(tid) || self.files[ty.file_id.0].language != ctx.lang {
                continue;
            }
            if let Some(hit) = self.layers(ctx.allow_test, false).find_map(|l| {
                let &id = l.method_by_owner.get(&tid)?.get(name)?;
                (self.funcs[id.0].lang == ctx.lang).then_some(id)
            }) {
                return Some(hit);
            }
            stack.extend(ty.resolved_base_types.iter().rev().copied());
        }
        None
    }

    fn resolve_target(
        &self,
        target: &ModulePath,
        scope: ImportTargetScope,
        sym: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        self.resolve_in_module(target, sym, ctx)
            .or_else(|| (sym == "default").then(|| self.resolve_default_in_module(target, ctx))?)
            .or_else(|| {
                (scope == ImportTargetScope::ModuleTree)
                    .then(|| self.resolve_in_subtree(target, sym, ctx))?
            })
    }

    fn resolve_named_imports(
        &self,
        imps: &[&ImportDecl],
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        ctx.resolve_unique(imps, |imp, bctx| {
            let m = (imp.origin == ImportOrigin::Project)
                .then_some(imp.resolved_module.as_ref())
                .flatten()?;
            match imp.kind {
                ImportKind::Default => self.resolve_default_in_module(m, bctx),
                ImportKind::Named => self.resolve_target(m, imp.target_scope, &imp.symbol, bctx),
                ImportKind::Namespace | ImportKind::Wildcard => None,
            }
        })
    }

    fn resolve_in_module(
        &self,
        m: &ModulePath,
        sym: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        if !ctx.seen.insert(VisitKey::Named(m.clone(), sym.to_string())) {
            return None;
        }
        let fkey = (ctx.lang, m.clone(), sym.to_string());
        if let Some(&fid) = self
            .layers(ctx.allow_test, false)
            .find_map(|l| l.free_mod.get(&fkey))
        {
            return Some(fid);
        }
        self.module_exports((ctx.lang, m.clone()), ctx.allow_test)
            .find_map(|exp| {
                if exp.is_wildcard && exp.exported_name.is_empty() {
                    self.resolve_target(exp.source_module.as_ref()?, exp.target_scope, sym, ctx)
                } else if !exp.is_default && exp.exported_name == sym {
                    let tgt = if exp.symbol.is_empty() {
                        sym
                    } else {
                        &exp.symbol
                    };
                    if let Some(src) = exp.source_module.as_ref() {
                        self.resolve_target(src, exp.target_scope, tgt, ctx)
                    } else if exp.origin == ExportOrigin::ImportedBinding {
                        self.resolve_mod_import(m, tgt, ctx)
                    } else {
                        self.resolve_in_module(m, tgt, ctx)
                    }
                } else {
                    None
                }
            })
            .or_else(|| {
                (ctx.caller_mod != m && ctx.caller_mod.is_same_or_child_of(m))
                    .then(|| self.resolve_mod_import(m, sym, ctx))?
            })
    }

    fn resolve_default_in_module(&self, m: &ModulePath, ctx: &mut LookupCtx<'_>) -> Option<FuncId> {
        if !ctx.seen.insert(VisitKey::Default(m.clone())) {
            return None;
        }
        let key = (ctx.lang, m.clone());
        if let Some(&fid) = self
            .layers(ctx.allow_test, false)
            .find_map(|l| l.default_by_mod.get(&key))
        {
            return Some(fid);
        }
        self.module_exports(key, ctx.allow_test)
            .filter(|e| e.is_default)
            .find_map(
                |exp| match (exp.source_module.as_ref(), exp.symbol.as_str()) {
                    (Some(src), "" | "default") => self.resolve_default_in_module(src, ctx),
                    (Some(src), sym) => self.resolve_in_module(src, sym, ctx),
                    (None, sym)
                        if !sym.is_empty() && exp.origin == ExportOrigin::ImportedBinding =>
                    {
                        self.resolve_mod_import(m, sym, ctx)
                    }
                    (None, sym) if !sym.is_empty() => self.resolve_in_module(m, sym, ctx),
                    (None, _) => None,
                },
            )
    }

    fn resolve_in_subtree(
        &self,
        root: &ModulePath,
        sym: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        if !ctx
            .seen
            .insert(VisitKey::Subtree(root.clone(), sym.to_string()))
        {
            return None;
        }
        let in_root = |fid: FuncId| {
            let meta = &self.funcs[fid.0];
            meta.module_path.is_same_or_child_of(root)
                && (meta.visibility != Visibility::Private
                    || ctx.caller_mod.is_same_or_child_of(&meta.module_path))
        };
        for layer in self.layers(ctx.allow_test, false) {
            match layer.find_unique(ctx.lang, sym, in_root) {
                Ok(Some(fid)) => return Some(fid),
                Err(()) => return None,
                Ok(None) => {}
            }
        }
        let mut matched = None;
        for l in self.layers(ctx.allow_test, false) {
            for (_, exp_mod) in l
                .exports_by_mod
                .keys()
                .filter(|(el, em)| *el == ctx.lang && em.is_same_or_child_of(root))
            {
                if let Some(fid) = ctx.branch(|b| self.resolve_in_module(exp_mod, sym, b)) {
                    if matched.is_some_and(|prev| prev != fid) {
                        return None;
                    }
                    matched = Some(fid);
                }
            }
        }
        matched
    }

    fn resolve_free(
        &self,
        caller: &IndexedFunc,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let key = (caller.file_id, caller.module_path.clone(), name.to_string());
        for layer in self.layers(ctx.allow_test, true) {
            if let Some(&fid) = layer.free_file.get(&key) {
                return Some(fid);
            }
            if let Some(imps) = layer.named_imports.get(&(caller.file_id, name)) {
                return self.resolve_named_imports(imps, ctx);
            }
        }
        let file = &self.files[caller.file_id.0];
        if !file.is_test_file()
            && let Some(fid) = self.resolve_in_module(&caller.module_path, name, ctx)
        {
            return Some(fid);
        }
        if let Some(root) = file.implicit_scope_root.as_ref() {
            ctx.seen.clear();
            if let Some(fid) = self.resolve_in_subtree(root, name, ctx) {
                return Some(fid);
            }
        }
        self.wildcards(caller.file_id, ctx.allow_test)
            .find_map(|imp| {
                let m = imp.resolved_module.as_ref()?;
                ctx.seen.clear();
                if imp.target_scope == ImportTargetScope::ModuleTree {
                    self.resolve_in_subtree(m, name, ctx)
                } else {
                    self.resolve_in_module(m, name, ctx)
                }
            })
    }

    fn resolve_scoped_namespace(
        &self,
        caller: &IndexedFunc,
        ns: &str,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        (!ns.is_empty()).then_some(())?;
        let file = &self.files[caller.file_id.0];
        let sep = if ns.contains("::") {
            "::"
        } else {
            file.member_separator
        };
        let segs: Vec<String> = if sep.is_empty() {
            vec![ns.to_string()]
        } else {
            ns.split(sep)
                .filter(|p| !p.is_empty())
                .map(str::to_string)
                .collect()
        };
        let first = segs.first()?;
        let named = self.layers(ctx.allow_test, true).find_map(|l| {
            l.named_imports
                .get(&(caller.file_id, first.as_str()))
                .map(Vec::as_slice)
        });
        if let Some(imps) = named {
            return ctx.resolve_unique(imps, |imp, bctx| {
                let base = (imp.origin == ImportOrigin::Project)
                    .then_some(imp.resolved_module.as_ref())
                    .flatten()?;
                let start = match imp.kind {
                    ImportKind::Namespace => base.clone(),
                    ImportKind::Named => base.push(&imp.symbol),
                    ImportKind::Default | ImportKind::Wildcard => return None,
                };
                let tgt = start.extend_segments(&segs[1..]);
                self.resolve_target(&tgt, imp.target_scope, name, bctx)
            });
        }
        if let Some(decl) = self.mod_decls.get(&(caller.file_id, first.as_str())) {
            let base = decl
                .resolved_module
                .clone()
                .unwrap_or_else(|| caller.module_path.push(&decl.name));
            ctx.seen.clear();
            return self.resolve_in_module(&base.extend_segments(&segs[1..]), name, ctx);
        }
        let rel = caller.module_path.extend_segments(&segs);
        let abs = ModulePath::new(segs);
        for cand in [&rel, &abs] {
            let key = (ctx.lang, cand.clone());
            if self
                .layers(ctx.allow_test, false)
                .any(|l| l.known_modules.contains(&key))
            {
                ctx.seen.clear();
                return self.resolve_in_module(cand, name, ctx);
            }
        }
        let in_tree = file
            .implicit_scope_root
            .as_ref()
            .is_some_and(|r| abs.is_same_or_child_of(r))
            || self.wildcards(caller.file_id, ctx.allow_test).any(|i| {
                i.target_scope == ImportTargetScope::ModuleTree
                    && i.resolved_module
                        .as_ref()
                        .is_some_and(|m| abs.is_same_or_child_of(m))
            });
        in_tree.then(|| {
            ctx.seen.clear();
            self.resolve_in_subtree(&abs, name, ctx)
        })?
    }
}
