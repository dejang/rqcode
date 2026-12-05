use super::model::{FileId, IndexedType, TypeId};
use crate::ast::item::{
    ExportDecl, ImportDecl, ImportKind, ImportOrigin, ImportTargetScope, TypeRef, Visibility,
};
use crate::ast::{FileAst, LanguageId, ModulePath, QualifiedPath};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Lexical context for resolving a type reference inside a file.
#[derive(Clone, Copy)]
pub(super) struct TypeLookupCtx<'a> {
    pub(super) file_id: FileId,
    pub(super) module_path: &'a ModulePath,
    pub(super) in_test: bool,
}

type ModExportMap<'a> = HashMap<LanguageId, BTreeMap<&'a ModulePath, Vec<&'a ExportDecl>>>;
type ModImportMap<'a> =
    HashMap<(LanguageId, &'a ModulePath), HashMap<&'a str, Vec<&'a ImportDecl>>>;

fn resolve_unique<'a, T: Eq>(
    imps: &[&'a ImportDecl],
    mut f: impl FnMut(&'a ImportDecl) -> Option<T>,
) -> Option<T> {
    let first = f(*imps.first()?)?;
    imps[1..]
        .iter()
        .all(|&imp| f(imp).as_ref() == Some(&first))
        .then_some(first)
}

#[derive(Default)]
struct TypeLayer<'a> {
    by_file: HashMap<(FileId, &'a ModulePath, &'a str), TypeId>,
    by_mod: HashMap<(LanguageId, &'a ModulePath, &'a str), TypeId>,
    modules: HashSet<(LanguageId, &'a ModulePath)>,
    imports_by_file: Vec<HashMap<&'a str, Vec<&'a ImportDecl>>>,
    wildcards_by_file: Vec<Vec<&'a ImportDecl>>,
    exports_by_mod: ModExportMap<'a>,
    default_by_mod: BTreeMap<(LanguageId, &'a ModulePath), TypeId>,
}

/// Pre-indexed lookup table for resolving type references across files, imports, and re-exports.
pub(super) struct TypeResolver<'a> {
    files: &'a [FileAst],
    types: &'a [IndexedType],
    types_by_lang_name: HashMap<(LanguageId, &'a str), Vec<TypeId>>,
    imports_by_module: ModImportMap<'a>,
    prod: TypeLayer<'a>,
    test: TypeLayer<'a>,
}

impl<'a> TypeResolver<'a> {
    pub(super) fn new(files: &'a [FileAst], types: &'a [IndexedType]) -> Self {
        let mut types_by_lang_name: HashMap<(LanguageId, &'a str), Vec<TypeId>> = HashMap::new();
        let mut imports_by_module: ModImportMap<'a> = HashMap::new();
        let (mut prod, mut test) = (TypeLayer::default(), TypeLayer::default());
        let mut single_prod_by_mod: HashMap<(LanguageId, &'a ModulePath), Option<TypeId>> =
            HashMap::new();

        for ty in types {
            let file = &files[ty.file_id.0];
            let (lang, name) = (file.language, ty.decl.name.as_str());
            let is_test = ty.decl.in_test_module || file.is_test_file();
            types_by_lang_name
                .entry((lang, name))
                .or_default()
                .push(ty.id);
            let layer = if is_test { &mut test } else { &mut prod };
            layer.modules.insert((lang, &ty.module_path));
            layer
                .by_file
                .insert((ty.file_id, &ty.module_path, name), ty.id);
            layer.by_mod.insert((lang, &ty.module_path, name), ty.id);
            if ty.decl.export_binding.is_default() {
                layer.default_by_mod.insert((lang, &ty.module_path), ty.id);
            }
            if !is_test {
                single_prod_by_mod
                    .entry((lang, &ty.module_path))
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(ty.id));
            }
        }
        for (mod_key, maybe_tid) in single_prod_by_mod {
            if let Some(tid) = maybe_tid {
                prod.default_by_mod.entry(mod_key).or_insert(tid);
            }
        }

        for file in files {
            let (is_test_file, lang) = (file.is_test_file(), file.language);
            let file_layer = if is_test_file { &mut test } else { &mut prod };
            file_layer.modules.insert((lang, &file.module_path));
            let mut prod_named: HashMap<&'a str, Vec<&'a ImportDecl>> = HashMap::new();
            let mut test_named: HashMap<&'a str, Vec<&'a ImportDecl>> = HashMap::new();
            let (mut prod_wild, mut test_wild) = (Vec::new(), Vec::new());
            for imp in &file.imports {
                let is_test_imp = imp.in_test_module || is_test_file;
                if imp.kind == ImportKind::Wildcard {
                    if is_test_imp {
                        test_wild.push(imp);
                    } else {
                        prod_wild.push(imp);
                    }
                } else if is_test_imp {
                    test_named.entry(imp.local_name()).or_default().push(imp);
                } else {
                    let name = imp.local_name();
                    prod_named.entry(name).or_default().push(imp);
                    let by_mod = imports_by_module
                        .entry((lang, &file.module_path))
                        .or_default();
                    by_mod.entry(name).or_default().push(imp);
                }
            }
            if !file.exports.is_empty() {
                let exps = file
                    .exports
                    .iter()
                    .filter(|e| !e.origin.is_external_or_unresolved());
                let by_mod = file_layer.exports_by_mod.entry(lang).or_default();
                by_mod.entry(&file.module_path).or_default().extend(exps);
            }
            prod.imports_by_file.push(prod_named);
            test.imports_by_file.push(test_named);
            prod.wildcards_by_file.push(prod_wild);
            test.wildcards_by_file.push(test_wild);
        }

        Self {
            files,
            types,
            types_by_lang_name,
            imports_by_module,
            prod,
            test,
        }
    }

    pub(super) fn resolve_type_ref(
        &self,
        ctx: TypeLookupCtx<'_>,
        owner: Option<TypeId>,
        ty_ref: &TypeRef,
    ) -> Option<TypeId> {
        match ty_ref {
            TypeRef::SelfType => owner,
            TypeRef::Named(name) => self.resolve(ctx, name),
        }
    }

    pub(super) fn resolve(&self, ctx: TypeLookupCtx<'_>, raw_name: &str) -> Option<TypeId> {
        let cleaned = raw_name.trim();
        if cleaned.is_empty() {
            return None;
        }
        if let Some(qualified) = QualifiedPath::parse(cleaned)
            && let Some(tid) = self.resolve_qualified(ctx, qualified)
        {
            return Some(tid);
        }
        let file = &self.files[ctx.file_id.0];
        let key = (ctx.file_id, ctx.module_path, cleaned);

        if ctx.in_test {
            if let Some(&tid) = self.test.by_file.get(&key) {
                return Some(tid);
            }
            if let Some(imports) = self.test.imports_by_file[ctx.file_id.0].get(cleaned) {
                return resolve_unique(imports, |imp| self.resolve_import_at_depth(ctx, imp, 0));
            }
        }
        if let Some(&tid) = self.prod.by_file.get(&key) {
            return Some(tid);
        }
        if let Some(imports) = self.prod.imports_by_file[ctx.file_id.0].get(cleaned) {
            return resolve_unique(imports, |imp| self.resolve_import_at_depth(ctx, imp, 0));
        }
        if !file.is_test_file()
            && let Some(tid) = self.resolve_in_module(ctx, ctx.module_path, cleaned, 0)
        {
            return Some(tid);
        }
        if let Some(ref root) = file.implicit_scope_root
            && let Some(tid) = self.resolve_in_subtree(ctx, root, cleaned, 0)
        {
            return Some(tid);
        }

        self.file_wildcards(ctx).find_map(|imp| {
            self.resolve_scoped(
                ctx,
                imp.resolved_module.as_ref()?,
                imp.target_scope,
                cleaned,
                0,
            )
        })
    }

    fn resolve_scoped(
        &self,
        ctx: TypeLookupCtx<'_>,
        target: &ModulePath,
        scope: ImportTargetScope,
        symbol: &str,
        depth: usize,
    ) -> Option<TypeId> {
        if scope == ImportTargetScope::ModuleTree {
            self.resolve_in_subtree(ctx, target, symbol, depth)
        } else {
            self.resolve_in_module(ctx, target, symbol, depth)
        }
    }

    fn resolve_mod_import(
        &self,
        ctx: TypeLookupCtx<'_>,
        module: &ModulePath,
        name: &str,
        depth: usize,
    ) -> Option<TypeId> {
        let lang = self.files[ctx.file_id.0].language;
        self.imports_by_module
            .get(&(lang, module))
            .and_then(|m| m.get(name))
            .and_then(|imps| {
                resolve_unique(imps, |imp| self.resolve_import_at_depth(ctx, imp, depth))
            })
    }

    fn lookup_type_in_mod(
        &self,
        lang: LanguageId,
        module: &ModulePath,
        symbol: &str,
        allow_test: bool,
    ) -> Option<TypeId> {
        self.prod
            .by_mod
            .get(&(lang, module, symbol))
            .copied()
            .or_else(|| {
                allow_test
                    .then(|| self.test.by_mod.get(&(lang, module, symbol)).copied())
                    .flatten()
            })
    }

    fn file_wildcards<'b>(
        &'b self,
        ctx: TypeLookupCtx<'_>,
    ) -> impl Iterator<Item = &'a ImportDecl> + use<'a, 'b> {
        let test = ctx
            .in_test
            .then(|| self.test.wildcards_by_file[ctx.file_id.0].as_slice());
        let prod = Some(self.prod.wildcards_by_file[ctx.file_id.0].as_slice());
        [test, prod]
            .into_iter()
            .flatten()
            .flatten()
            .copied()
            .filter(|imp| imp.origin == ImportOrigin::Project)
    }

    fn module_exports<'b>(
        &'b self,
        lang: LanguageId,
        module: &ModulePath,
        allow_test: bool,
    ) -> impl Iterator<Item = &'a ExportDecl> + use<'a, 'b> {
        let prod = self
            .prod
            .exports_by_mod
            .get(&lang)
            .and_then(|m| m.get(module))
            .map(Vec::as_slice);
        let test = allow_test
            .then(|| {
                self.test
                    .exports_by_mod
                    .get(&lang)?
                    .get(module)
                    .map(Vec::as_slice)
            })
            .flatten();
        [prod, test].into_iter().flatten().flatten().copied()
    }

    fn resolve_qualified(
        &self,
        ctx: TypeLookupCtx<'_>,
        qualified: QualifiedPath<'_>,
    ) -> Option<TypeId> {
        let file = &self.files[ctx.file_id.0];
        let lang = file.language;
        let sep = if qualified.prefix().contains("::") {
            "::"
        } else {
            file.member_separator
        };
        let segs: Vec<String> = if sep.is_empty() {
            vec![qualified.prefix().to_string()]
        } else {
            qualified
                .prefix()
                .split(sep)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        };
        let first = segs.first()?;

        let file_imports = ctx
            .in_test
            .then(|| self.test.imports_by_file[ctx.file_id.0].get(first.as_str()))
            .flatten()
            .or_else(|| self.prod.imports_by_file[ctx.file_id.0].get(first.as_str()));
        if let Some(imports) = file_imports {
            return resolve_unique(imports, |import| {
                if import.origin != ImportOrigin::Project {
                    return None;
                }
                let base = import.resolved_module.as_ref()?;
                let mut cur_mod = match import.kind {
                    ImportKind::Namespace => base.clone(),
                    ImportKind::Named => self
                        .resolve_namespace_in_module(ctx, base, &import.symbol, 0)
                        .cloned()
                        .unwrap_or_else(|| base.push(&import.symbol)),
                    ImportKind::Default | ImportKind::Wildcard => return None,
                };
                for seg in &segs[1..] {
                    cur_mod = self
                        .resolve_namespace_in_module(ctx, &cur_mod, seg.as_str(), 0)
                        .cloned()
                        .unwrap_or_else(|| cur_mod.push(seg.as_str()));
                }
                self.resolve_scoped(ctx, &cur_mod, import.target_scope, qualified.member(), 0)
            });
        }

        if let Some(decl) = file
            .module_decls
            .iter()
            .find(|d| d.name == *first && (ctx.in_test || !d.in_test_module))
        {
            let target = decl
                .resolved_module
                .clone()
                .unwrap_or_else(|| ctx.module_path.push(&decl.name))
                .extend_segments(&segs[1..]);
            return self.resolve_in_module(ctx, &target, qualified.member(), 0);
        }

        let child_mod = ctx.module_path.extend_segments(&segs);
        let exact_mod = ModulePath::new(segs);
        for cand in [&child_mod, &exact_mod] {
            if self.prod.modules.contains(&(lang, cand))
                || (ctx.in_test && self.test.modules.contains(&(lang, cand)))
            {
                return self.resolve_in_module(ctx, cand, qualified.member(), 0);
            }
        }
        let in_tree = file
            .implicit_scope_root
            .as_ref()
            .is_some_and(|root| exact_mod.is_same_or_child_of(root))
            || self.file_wildcards(ctx).any(|imp| {
                imp.target_scope == ImportTargetScope::ModuleTree
                    && imp
                        .resolved_module
                        .as_ref()
                        .is_some_and(|m| exact_mod.is_same_or_child_of(m))
            });
        if in_tree {
            return self.resolve_in_subtree(ctx, &exact_mod, qualified.member(), 0);
        }
        None
    }

    fn resolve_import_at_depth(
        &self,
        ctx: TypeLookupCtx<'_>,
        import: &ImportDecl,
        depth: usize,
    ) -> Option<TypeId> {
        if depth >= 8 || import.origin != ImportOrigin::Project {
            return None;
        }
        let resolved_mod = import.resolved_module.as_ref()?;
        match import.kind {
            ImportKind::Default => self.resolve_default_in_module(ctx, resolved_mod, depth + 1),
            ImportKind::Named => self.resolve_scoped(
                ctx,
                resolved_mod,
                import.target_scope,
                &import.symbol,
                depth + 1,
            ),
            ImportKind::Namespace | ImportKind::Wildcard => None,
        }
    }

    fn resolve_in_subtree(
        &self,
        ctx: TypeLookupCtx<'_>,
        root: &ModulePath,
        symbol: &str,
        depth: usize,
    ) -> Option<TypeId> {
        if depth >= 8 {
            return None;
        }
        let lang = self.files[ctx.file_id.0].language;
        if let Some(candidates) = self.types_by_lang_name.get(&(lang, symbol)) {
            let mut slots: [(Option<TypeId>, bool); 2] = [(None, false); 2];
            for &tid in candidates {
                let ty = &self.types[tid.0];
                if !ty.module_path.is_same_or_child_of(root)
                    || (ty.decl.visibility == Visibility::Private
                        && !ctx.module_path.is_same_or_child_of(&ty.module_path))
                {
                    continue;
                }
                let is_test = ty.decl.in_test_module || self.files[ty.file_id.0].is_test_file();
                if is_test && !ctx.in_test {
                    continue;
                }
                let (slot, ambig) = &mut slots[usize::from(is_test)];
                if slot.is_some() {
                    *ambig = true;
                } else {
                    *slot = Some(tid);
                }
            }
            for (hit, ambig) in slots {
                if ambig {
                    return None;
                }
                if hit.is_some() {
                    return hit;
                }
            }
        }
        let mut matched: Option<TypeId> = None;
        let export_maps = [
            self.prod.exports_by_mod.get(&lang),
            ctx.in_test
                .then(|| self.test.exports_by_mod.get(&lang))
                .flatten(),
        ];
        for &exp_mod in export_maps.into_iter().flatten().flat_map(BTreeMap::keys) {
            if exp_mod.is_same_or_child_of(root)
                && let Some(tid) = self.resolve_in_module(ctx, exp_mod, symbol, depth + 1)
            {
                if matched.is_some_and(|prev| prev != tid) {
                    return None;
                }
                matched = Some(tid);
            }
        }
        matched
    }

    fn resolve_namespace_in_module(
        &self,
        ctx: TypeLookupCtx<'_>,
        module: &ModulePath,
        name: &str,
        depth: usize,
    ) -> Option<&'a ModulePath> {
        if depth >= 8 {
            return None;
        }
        let lang = self.files[ctx.file_id.0].language;
        self.module_exports(lang, module, ctx.in_test)
            .find_map(|export| {
                if export.is_wildcard && !export.exported_name.is_empty() {
                    (export.exported_name == name)
                        .then_some(export.source_module.as_ref())
                        .flatten()
                } else if export.is_wildcard {
                    export
                        .source_module
                        .as_ref()
                        .and_then(|src| self.resolve_namespace_in_module(ctx, src, name, depth + 1))
                } else if !export.is_default && export.exported_name == name {
                    let target = if export.symbol.is_empty() {
                        name
                    } else {
                        export.symbol.as_str()
                    };
                    if let Some(src) = export.source_module.as_ref() {
                        self.resolve_namespace_in_module(ctx, src, target, depth + 1)
                    } else {
                        let imps = self.imports_by_module.get(&(lang, module))?.get(target)?;
                        resolve_unique(imps, |imp| {
                            if imp.origin != ImportOrigin::Project {
                                return None;
                            }
                            match imp.kind {
                                ImportKind::Namespace => imp.resolved_module.as_ref(),
                                ImportKind::Named => imp.resolved_module.as_ref().and_then(|s| {
                                    self.resolve_namespace_in_module(ctx, s, &imp.symbol, depth + 1)
                                }),
                                ImportKind::Default | ImportKind::Wildcard => None,
                            }
                        })
                    }
                } else {
                    None
                }
            })
    }

    fn resolve_in_module(
        &self,
        ctx: TypeLookupCtx<'_>,
        module: &ModulePath,
        symbol: &str,
        depth: usize,
    ) -> Option<TypeId> {
        if depth >= 8 {
            return None;
        }
        let lang = self.files[ctx.file_id.0].language;
        if let Some(tid) = self.lookup_type_in_mod(lang, module, symbol, ctx.in_test) {
            return Some(tid);
        }
        self.module_exports(lang, module, ctx.in_test)
            .find_map(|export| {
                if export.is_wildcard {
                    let src = export
                        .exported_name
                        .is_empty()
                        .then_some(export.source_module.as_ref())
                        .flatten()?;
                    return self.resolve_scoped(ctx, src, export.target_scope, symbol, depth + 1);
                }
                if export.is_default || export.exported_name != symbol {
                    return None;
                }
                let target = if export.symbol.is_empty() {
                    symbol
                } else {
                    export.symbol.as_str()
                };
                if let Some(src) = export.source_module.as_ref() {
                    return if target == "default" {
                        self.resolve_default_in_module(ctx, src, depth + 1)
                    } else {
                        self.resolve_scoped(ctx, src, export.target_scope, target, depth + 1)
                    };
                }
                if target != symbol
                    && let Some(tid) = self.lookup_type_in_mod(lang, module, target, ctx.in_test)
                {
                    return Some(tid);
                }
                self.resolve_mod_import(ctx, module, target, depth + 1)
            })
    }

    fn resolve_default_in_module(
        &self,
        ctx: TypeLookupCtx<'_>,
        module: &ModulePath,
        depth: usize,
    ) -> Option<TypeId> {
        if depth >= 8 {
            return None;
        }
        let lang = self.files[ctx.file_id.0].language;
        if let Some(&tid) = self.prod.default_by_mod.get(&(lang, module)).or_else(|| {
            ctx.in_test
                .then(|| self.test.default_by_mod.get(&(lang, module)))
                .flatten()
        }) {
            return Some(tid);
        }
        self.module_exports(lang, module, ctx.in_test)
            .filter(|e| e.is_default || e.exported_name == "default")
            .find_map(|export| {
                if let Some(src) = export.source_module.as_ref() {
                    if export.symbol.is_empty() || export.symbol == "default" {
                        self.resolve_default_in_module(ctx, src, depth + 1)
                    } else {
                        self.resolve_in_module(ctx, src, &export.symbol, depth + 1)
                    }
                } else if !export.symbol.is_empty() {
                    self.lookup_type_in_mod(lang, module, export.symbol.as_str(), ctx.in_test)
                        .or_else(|| self.resolve_mod_import(ctx, module, &export.symbol, depth + 1))
                } else {
                    None
                }
            })
    }
}
