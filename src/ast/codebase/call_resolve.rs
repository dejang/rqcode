use super::call_layer::{CallLayer, FuncMeta, LookupCtx, VisitKey};
use super::model::{FileId, FuncId, IndexedFunc, IndexedType, TypeId};
use crate::ast::item::{
    CallArg, CallKind, CallReceiver, ExportDecl, ExportOrigin, ImportDecl, ImportKind,
    ImportOrigin, ImportTargetScope, ModuleDecl, Visibility, filter_overload_candidates,
};
use crate::ast::{FileAst, LanguageId, ModulePath};
use std::collections::{HashMap, HashSet};

pub(super) struct CallTargetQuery<'a> {
    pub(super) caller: &'a IndexedFunc,
    pub(super) owner_tid: Option<TypeId>,
    pub(super) receiver: Option<&'a CallReceiver>,
    pub(super) target_name: &'a str,
    pub(super) call_kind: Option<CallKind>,
    pub(super) call_args: Option<&'a [CallArg]>,
}

pub(super) struct FuncIndex<'a> {
    files: &'a [FileAst],
    types: &'a [IndexedType],
    funcs: Vec<FuncMeta>,
    mod_decls: HashMap<(FileId, &'a str), &'a ModuleDecl>,
    prod: CallLayer<'a>,
    test: CallLayer<'a>,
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
            prod: CallLayer::default(),
            test: CallLayer::default(),
        };
        for (i, func) in functions.iter().enumerate() {
            assert_eq!(func.id.0, i, "indexed function id must match its position");
            let file = &files[func.file_id.0];
            let meta = FuncMeta::from_indexed(func, file);
            let is_test = meta.is_test();
            let lang = meta.lang();
            idx.funcs.push(meta);
            let layer = if is_test {
                &mut idx.test
            } else {
                &mut idx.prod
            };
            layer.record_function(func, lang);
        }
        for (file_idx, file) in files.iter().enumerate() {
            let (fid, is_test) = (FileId(file_idx), file.is_test_file());
            for decl in &file.module_decls {
                idx.mod_decls.insert((fid, decl.name.as_str()), decl);
            }
            let fl = if is_test {
                &mut idx.test
            } else {
                &mut idx.prod
            };
            fl.record_file(file);
            for imp in &file.imports {
                let layer = if imp.in_test_module || is_test {
                    &mut idx.test
                } else {
                    &mut idx.prod
                };
                layer.record_import(fid, file, imp);
            }
        }
        idx
    }

    fn layers(&self, allow_test: bool, test_first: bool) -> impl Iterator<Item = &CallLayer<'a>> {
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
        let imps = self
            .layers(ctx.allow_test(), false)
            .find_map(|l| l.mod_imports_for(ctx.lang(), m, name))?;
        self.resolve_named_imports(imps, ctx)
    }

    fn make_ctx<'s>(
        &self,
        caller: &'s IndexedFunc,
        seen: &'s mut HashSet<VisitKey>,
    ) -> LookupCtx<'s> {
        let meta = &self.funcs[caller.id.0];
        LookupCtx::new(meta.lang(), meta.is_test(), &caller.module_path, seen)
    }

    fn resolve_same_module(
        &self,
        caller: &IndexedFunc,
        name: &str,
        ctx: &mut LookupCtx<'_>,
    ) -> Option<FuncId> {
        let key = (caller.file_id, caller.module_path.clone(), name.to_string());
        self.layers(ctx.allow_test(), true)
            .find_map(|l| l.free_in_file(&key))
            .or_else(|| {
                let imps = self.prod.named_imports_for(caller.file_id, name)?;
                self.resolve_named_imports(imps, ctx)
            })
            .or_else(|| self.resolve_in_module(&caller.module_path, name, ctx))
    }

    pub(super) fn resolve_call_return_type(
        &self,
        query: &CallTargetQuery<'_>,
        ret_types: &[Option<TypeId>],
    ) -> Option<TypeId> {
        let mut seen = HashSet::new();
        let mut ctx = self.make_ctx(query.caller, &mut seen);
        let candidates: Vec<FuncId> = if let Some(tid) = query.owner_tid {
            self.resolve_method_candidates(
                tid,
                query.target_name,
                query.call_args,
                query.caller,
                &ctx,
            )
        } else {
            let single = match query.receiver {
                None if query.call_kind == Some(CallKind::SameModule) => {
                    self.resolve_same_module(query.caller, query.target_name, &mut ctx)
                }
                None if matches!(query.call_kind, None | Some(CallKind::Free)) => {
                    self.resolve_free(query.caller, query.target_name, &mut ctx)
                }
                Some(CallReceiver::Module(m)) => self.resolve_target(
                    m,
                    ImportTargetScope::ExactModule,
                    query.target_name,
                    &mut ctx,
                ),
                Some(CallReceiver::Named(ns)) if query.call_kind == Some(CallKind::Scoped) => {
                    self.resolve_scoped_namespace(query.caller, ns, query.target_name, &mut ctx)
                }
                _ => None,
            };
            single.into_iter().collect()
        };
        let first = ret_types.get(candidates.first()?.0).copied().flatten()?;
        candidates
            .iter()
            .all(|fid| ret_types.get(fid.0).copied().flatten() == Some(first))
            .then_some(first)
    }

    pub(super) fn resolve_all_callees(&self, functions: &mut [IndexedFunc]) {
        let mut seen = HashSet::new();
        for func in functions.iter_mut() {
            func.resolved_callees.clear();
            func.ambiguous_callees.clear();
            func.resolved_callees.reserve(func.decl.calls.len());
            for call_idx in 0..func.decl.calls.len() {
                let mut ctx = self.make_ctx(func, &mut seen);
                let rtid = func.resolved_call_receivers.get(call_idx).and_then(|&t| t);
                let (resolved, ambiguous) = {
                    let call = &func.decl.calls[call_idx];
                    let call_args = call.args.as_deref();
                    let resolve_method = |owner_tid: TypeId| {
                        let cands = self.resolve_method_candidates(
                            owner_tid,
                            &call.callee,
                            call_args,
                            func,
                            &ctx,
                        );
                        match cands.len() {
                            0 => (None, None),
                            1 => (Some(cands[0]), None),
                            _ => (None, Some(cands)),
                        }
                    };
                    match call.kind {
                        CallKind::Method => rtid.map_or((None, None), resolve_method),
                        CallKind::Scoped => match (rtid, call.receiver.as_ref()) {
                            (Some(t), _) => resolve_method(t),
                            (None, Some(CallReceiver::Module(m))) => {
                                let scope = ImportTargetScope::ExactModule;
                                (
                                    self.resolve_target(m, scope, &call.callee, &mut ctx),
                                    None,
                                )
                            }
                            (None, Some(CallReceiver::Named(ns))) => (
                                self.resolve_scoped_namespace(func, ns, &call.callee, &mut ctx),
                                None,
                            ),
                            _ => (None, None),
                        },
                        CallKind::SameModule => (
                            self.resolve_same_module(func, &call.callee, &mut ctx),
                            None,
                        ),
                        CallKind::Free => (self.resolve_free(func, &call.callee, &mut ctx), None),
                    }
                };
                if let Some(cands) = ambiguous {
                    func.ambiguous_callees.insert(call_idx, cands);
                }
                func.resolved_callees.push(resolved);
            }
        }
    }

    fn wildcards<'b>(
        &'b self,
        fid: FileId,
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ImportDecl> + use<'a, 'b> {
        self.layers(allow_test, true)
            .flat_map(move |l| l.wildcard_imports_for(fid).iter().copied())
            .filter(|imp| imp.origin == ImportOrigin::Project)
    }

    fn module_exports<'b>(
        &'b self,
        key: (LanguageId, ModulePath),
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ExportDecl> + use<'a, 'b> {
        self.layers(allow_test, false)
            .flat_map(move |l| l.exports_for(&key).iter().copied())
    }

    fn resolve_method_candidates(
        &self,
        owner: TypeId,
        name: &str,
        call_args: Option<&[CallArg]>,
        caller: &IndexedFunc,
        ctx: &LookupCtx<'_>,
    ) -> Vec<FuncId> {
        let (mut visited, mut stack) = (HashSet::new(), vec![owner]);
        let mut raw = Vec::new();
        while let Some(tid) = stack.pop() {
            let ty = &self.types[tid.0];
            if !visited.insert(tid) || self.files[ty.file_id.0].language != ctx.lang() {
                continue;
            }
            raw.clear();
            for l in self.layers(ctx.allow_test(), false) {
                for &id in l.methods_on(tid, name) {
                    if self.funcs[id.0].lang() == ctx.lang() {
                        raw.push(id);
                    }
                }
            }
            let matched = filter_overload_candidates(
                &raw,
                call_args,
                |id| self.funcs[id.0].params(),
                |id| {
                    let meta = &self.funcs[id.0];
                    meta.visibility() != Visibility::Private
                        || meta.file_id() == caller.file_id
                        || caller.module_path.is_same_or_child_of(meta.module_path())
                },
                Some(caller.id),
            );
            if !matched.is_empty() {
                return matched;
            }
            stack.extend(ty.resolved_base_types.iter().rev().copied());
        }
        Vec::new()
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
        if !ctx.mark_visited(VisitKey::Named(m.clone(), sym.to_string())) {
            return None;
        }
        let fkey = (ctx.lang(), m.clone(), sym.to_string());
        if let Some(fid) = self
            .layers(ctx.allow_test(), false)
            .find_map(|l| l.free_in_mod(&fkey))
        {
            return Some(fid);
        }
        self.module_exports((ctx.lang(), m.clone()), ctx.allow_test())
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
                (ctx.caller_mod() != m && ctx.caller_mod().is_same_or_child_of(m))
                    .then(|| self.resolve_mod_import(m, sym, ctx))?
            })
    }

    fn resolve_default_in_module(&self, m: &ModulePath, ctx: &mut LookupCtx<'_>) -> Option<FuncId> {
        if !ctx.mark_visited(VisitKey::Default(m.clone())) {
            return None;
        }
        let key = (ctx.lang(), m.clone());
        if let Some(fid) = self
            .layers(ctx.allow_test(), false)
            .find_map(|l| l.default_in_mod(&key))
        {
            return Some(fid);
        }
        self.module_exports(key, ctx.allow_test())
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
        if !ctx.mark_visited(VisitKey::Subtree(root.clone(), sym.to_string())) {
            return None;
        }
        let in_root = |fid: FuncId| {
            let meta = &self.funcs[fid.0];
            meta.module_path().is_same_or_child_of(root)
                && (meta.visibility() != Visibility::Private
                    || ctx.caller_mod().is_same_or_child_of(meta.module_path()))
        };
        for layer in self.layers(ctx.allow_test(), false) {
            match layer.find_unique(ctx.lang(), sym, in_root) {
                Ok(Some(fid)) => return Some(fid),
                Err(()) => return None,
                Ok(None) => {}
            }
        }
        let mut matched = None;
        for l in self.layers(ctx.allow_test(), false) {
            for exp_mod in l.export_modules_under(ctx.lang(), root) {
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
        for layer in self.layers(ctx.allow_test(), true) {
            if let Some(fid) = layer.free_in_file(&key) {
                return Some(fid);
            }
            if let Some(imps) = layer.named_imports_for(caller.file_id, name) {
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
            ctx.clear_visited();
            if let Some(fid) = self.resolve_in_subtree(root, name, ctx) {
                return Some(fid);
            }
        }
        self.wildcards(caller.file_id, ctx.allow_test())
            .find_map(|imp| {
                let m = imp.resolved_module.as_ref()?;
                ctx.clear_visited();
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
        let named = self
            .layers(ctx.allow_test(), true)
            .find_map(|l| l.named_imports_for(caller.file_id, first.as_str()));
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
            ctx.clear_visited();
            return self.resolve_in_module(&base.extend_segments(&segs[1..]), name, ctx);
        }
        let rel = caller.module_path.extend_segments(&segs);
        let abs = ModulePath::new(segs);
        for cand in [&rel, &abs] {
            let key = (ctx.lang(), cand.clone());
            if self
                .layers(ctx.allow_test(), false)
                .any(|l| l.has_module(&key))
            {
                ctx.clear_visited();
                return self.resolve_in_module(cand, name, ctx);
            }
        }
        let in_tree = file
            .implicit_scope_root
            .as_ref()
            .is_some_and(|r| abs.is_same_or_child_of(r))
            || self.wildcards(caller.file_id, ctx.allow_test()).any(|i| {
                i.target_scope == ImportTargetScope::ModuleTree
                    && i.resolved_module
                        .as_ref()
                        .is_some_and(|m| abs.is_same_or_child_of(m))
            });
        in_tree.then(|| {
            ctx.clear_visited();
            self.resolve_in_subtree(&abs, name, ctx)
        })?
    }
}
