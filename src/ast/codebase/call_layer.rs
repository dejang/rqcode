use super::model::{FileId, FuncId, IndexedFunc, TypeId};
use crate::ast::item::{ExportDecl, ImportDecl, ImportKind, ParamDecl, Visibility};
use crate::ast::{FileAst, LanguageId, ModulePath};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum VisitKey {
    Named(ModulePath, String),
    Subtree(ModulePath, String),
    Default(ModulePath),
}

pub(super) struct LookupCtx<'s> {
    lang: LanguageId,
    allow_test: bool,
    caller_mod: &'s ModulePath,
    seen: &'s mut HashSet<VisitKey>,
}

impl<'s> LookupCtx<'s> {
    pub(super) fn new(
        lang: LanguageId,
        allow_test: bool,
        caller_mod: &'s ModulePath,
        seen: &'s mut HashSet<VisitKey>,
    ) -> Self {
        seen.clear();
        Self {
            lang,
            allow_test,
            caller_mod,
            seen,
        }
    }

    pub(super) const fn lang(&self) -> LanguageId {
        self.lang
    }

    pub(super) const fn allow_test(&self) -> bool {
        self.allow_test
    }

    pub(super) const fn caller_mod(&self) -> &'s ModulePath {
        self.caller_mod
    }

    pub(super) fn mark_visited(&mut self, key: VisitKey) -> bool {
        self.seen.insert(key)
    }

    pub(super) fn clear_visited(&mut self) {
        self.seen.clear();
    }

    pub(super) fn branch(
        &self,
        f: impl FnOnce(&mut LookupCtx<'_>) -> Option<FuncId>,
    ) -> Option<FuncId> {
        let mut seen = self.seen.clone();
        f(&mut LookupCtx {
            seen: &mut seen,
            ..*self
        })
    }

    pub(super) fn resolve_unique(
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

pub(super) struct FuncMeta {
    file_id: FileId,
    lang: LanguageId,
    module_path: ModulePath,
    visibility: Visibility,
    is_test: bool,
    params: Vec<ParamDecl>,
}

impl FuncMeta {
    pub(super) fn from_indexed(func: &IndexedFunc, file: &FileAst) -> Self {
        Self {
            file_id: func.file_id,
            lang: file.language,
            module_path: func.module_path.clone(),
            visibility: func.decl.visibility,
            is_test: func.decl.role.is_test_code() || file.is_test_file(),
            params: func.decl.params.clone(),
        }
    }

    pub(super) const fn file_id(&self) -> FileId {
        self.file_id
    }

    pub(super) const fn lang(&self) -> LanguageId {
        self.lang
    }

    pub(super) fn module_path(&self) -> &ModulePath {
        &self.module_path
    }

    pub(super) const fn visibility(&self) -> Visibility {
        self.visibility
    }

    pub(super) const fn is_test(&self) -> bool {
        self.is_test
    }

    pub(super) fn params(&self) -> &[ParamDecl] {
        &self.params
    }
}

#[derive(Default)]
pub(super) struct CallLayer<'a> {
    known_modules: HashSet<(LanguageId, ModulePath)>,
    free_file: HashMap<(FileId, ModulePath, String), FuncId>,
    free_mod: HashMap<(LanguageId, ModulePath, String), FuncId>,
    free_name: HashMap<(LanguageId, String), Vec<FuncId>>,
    default_by_mod: HashMap<(LanguageId, ModulePath), FuncId>,
    method_by_owner: HashMap<TypeId, HashMap<String, Vec<FuncId>>>,
    named_imports: HashMap<FileId, HashMap<&'a str, Vec<&'a ImportDecl>>>,
    imports_by_mod: HashMap<(LanguageId, ModulePath), HashMap<&'a str, Vec<&'a ImportDecl>>>,
    wildcard_imports: HashMap<FileId, Vec<&'a ImportDecl>>,
    exports_by_mod: BTreeMap<(LanguageId, ModulePath), Vec<&'a ExportDecl>>,
}

impl<'a> CallLayer<'a> {
    pub(super) fn record_function(&mut self, func: &IndexedFunc, lang: LanguageId) {
        let mp = func.module_path.clone();
        self.known_modules.insert((lang, mp.clone()));
        let (fid, n, id) = (func.file_id, &func.decl.name, func.id);
        if func.decl.is_free_function() {
            self.free_file.insert((fid, mp.clone(), n.clone()), id);
            self.free_mod.insert((lang, mp.clone(), n.clone()), id);
            self.free_name
                .entry((lang, n.clone()))
                .or_default()
                .push(id);
            if func.decl.export_binding.is_default() {
                self.default_by_mod.insert((lang, mp), id);
            }
        } else if let Some(owner) = func.resolved_owner {
            self.method_by_owner
                .entry(owner)
                .or_default()
                .entry(n.clone())
                .or_default()
                .push(id);
        }
    }

    pub(super) fn record_file(&mut self, file: &'a FileAst) {
        let mkey = (file.language, file.module_path.clone());
        self.known_modules.insert(mkey.clone());
        if !file.exports.is_empty() {
            let dst = self.exports_by_mod.entry(mkey).or_default();
            for exp in &file.exports {
                if !exp.origin.is_external_or_unresolved() {
                    dst.push(exp);
                }
            }
        }
    }

    pub(super) fn record_import(&mut self, fid: FileId, file: &FileAst, imp: &'a ImportDecl) {
        if imp.kind == ImportKind::Wildcard {
            self.wildcard_imports.entry(fid).or_default().push(imp);
        } else {
            let name = imp.local_name();
            self.named_imports
                .entry(fid)
                .or_default()
                .entry(name)
                .or_default()
                .push(imp);
            if !imp.in_test_module {
                let ikey = (file.language, file.module_path.clone());
                self.imports_by_mod
                    .entry(ikey)
                    .or_default()
                    .entry(name)
                    .or_default()
                    .push(imp);
            }
        }
    }

    pub(super) fn has_module(&self, key: &(LanguageId, ModulePath)) -> bool {
        self.known_modules.contains(key)
    }

    pub(super) fn free_in_file(&self, key: &(FileId, ModulePath, String)) -> Option<FuncId> {
        self.free_file.get(key).copied()
    }

    pub(super) fn free_in_mod(&self, key: &(LanguageId, ModulePath, String)) -> Option<FuncId> {
        self.free_mod.get(key).copied()
    }

    pub(super) fn default_in_mod(&self, key: &(LanguageId, ModulePath)) -> Option<FuncId> {
        self.default_by_mod.get(key).copied()
    }

    pub(super) fn methods_on(&self, owner: TypeId, name: &str) -> &[FuncId] {
        self.method_by_owner
            .get(&owner)
            .and_then(|m| m.get(name))
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn named_imports_for(&self, fid: FileId, name: &str) -> Option<&[&'a ImportDecl]> {
        self.named_imports
            .get(&fid)
            .and_then(|by_name| by_name.get(name))
            .map(Vec::as_slice)
    }

    pub(super) fn mod_imports_for(
        &self,
        lang: LanguageId,
        module_path: &ModulePath,
        name: &str,
    ) -> Option<&[&'a ImportDecl]> {
        self.imports_by_mod
            .get(&(lang, module_path.clone()))
            .and_then(|by_name| by_name.get(name))
            .map(Vec::as_slice)
    }

    pub(super) fn wildcard_imports_for(&self, fid: FileId) -> &[&'a ImportDecl] {
        self.wildcard_imports.get(&fid).map_or(&[], Vec::as_slice)
    }

    pub(super) fn exports_for(&self, key: &(LanguageId, ModulePath)) -> &[&'a ExportDecl] {
        self.exports_by_mod.get(key).map_or(&[], Vec::as_slice)
    }

    pub(super) fn export_modules_under<'b>(
        &'b self,
        lang: LanguageId,
        root: &'b ModulePath,
    ) -> impl Iterator<Item = &'b ModulePath> {
        self.exports_by_mod
            .keys()
            .filter(move |(el, em)| *el == lang && em.is_same_or_child_of(root))
            .map(|(_, em)| em)
    }

    /// `Ok(Some(fid))` = unique match, `Ok(None)` = no match, `Err(())` = ambiguous.
    pub(super) fn find_unique(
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
