use super::CohesionRuleId;
use crate::ast::LanguageId;
use crate::ast::codebase::{Codebase, FileId, FuncId, IndexedFunc};
use crate::ast::item::Visibility;
use crate::config::CohesionConfig;
use crate::diagnostic::Diagnostic;
use std::collections::{HashMap, HashSet};

#[derive(Default, Clone, Copy)]
struct CallStats {
    total_calls: usize,
    last_caller: Option<FuncId>,
    called_by_self: bool,
}

#[derive(Default, Clone, Copy)]
struct IdentUsers {
    count: usize,
    first: Option<FuncId>,
    second: Option<FuncId>,
}

impl IdentUsers {
    fn record(&mut self, func_id: FuncId) {
        if self.first == Some(func_id) || self.second == Some(func_id) {
            return;
        }
        self.count += 1;
        if self.first.is_none() {
            self.first = Some(func_id);
        } else if self.second.is_none() {
            self.second = Some(func_id);
        }
    }

    fn has_other_than(self, a: FuncId, b: FuncId) -> bool {
        if self.count >= 3 {
            return true;
        }
        self.first.is_some_and(|id| id != a && id != b)
            || self.second.is_some_and(|id| id != a && id != b)
    }
}

struct SingleUseIndex<'a> {
    file_has_unresolved_child_mod: Vec<bool>,
    file_top_level_idents: HashSet<(FileId, &'a str)>,
    child_mod_top_level_idents: HashSet<(LanguageId, &'a [String], &'a str)>,
    free_fn_name_counts: HashMap<(FileId, &'a [String], &'a str), usize>,
    call_stats: Vec<CallStats>,
    same_file_ident_refs: HashMap<(FileId, &'a str), IdentUsers>,
    child_mod_ident_refs: HashMap<(LanguageId, &'a [String], &'a str), IdentUsers>,
}

impl<'a> SingleUseIndex<'a> {
    fn build(codebase: &'a Codebase) -> Self {
        let mut idx = Self {
            file_has_unresolved_child_mod: Vec::with_capacity(codebase.files().len()),
            file_top_level_idents: HashSet::new(),
            child_mod_top_level_idents: HashSet::new(),
            free_fn_name_counts: HashMap::new(),
            call_stats: vec![CallStats::default(); codebase.functions().len()],
            same_file_ident_refs: HashMap::new(),
            child_mod_ident_refs: HashMap::new(),
        };
        idx.index_files(codebase);
        idx.index_functions(codebase);
        idx
    }

    fn index_files(&mut self, codebase: &'a Codebase) {
        let files = codebase.files();
        let loaded_modules: HashSet<(LanguageId, &[String])> = files
            .iter()
            .map(|f| (f.language, f.module_path.segments()))
            .collect();
        let mut child_segs_buf: Vec<String> = Vec::new();

        for (file_idx, file) in files.iter().enumerate() {
            let file_id = FileId(file_idx);
            let mut unresolved = false;
            for decl in &file.module_decls {
                let target_loaded = if let Some(ref target) = decl.resolved_module {
                    loaded_modules.contains(&(file.language, target.segments()))
                } else {
                    child_segs_buf.clear();
                    child_segs_buf.extend_from_slice(file.module_path.segments());
                    child_segs_buf.push(decl.name.clone());
                    loaded_modules.contains(&(file.language, child_segs_buf.as_slice()))
                };
                if !target_loaded {
                    unresolved = true;
                    break;
                }
            }
            self.file_has_unresolved_child_mod.push(unresolved);

            for ident in &file.top_level_idents {
                self.file_top_level_idents.insert((file_id, ident.as_str()));
            }
            for exp in &file.exports {
                if !exp.origin.is_external_or_unresolved() {
                    if !exp.symbol.is_empty() {
                        self.file_top_level_idents
                            .insert((file_id, exp.symbol.as_str()));
                    }
                    if !exp.exported_name.is_empty() {
                        self.file_top_level_idents
                            .insert((file_id, exp.exported_name.as_str()));
                    }
                }
            }
            let segs = file.module_path.segments();
            for anc_len in 1..segs.len() {
                let anc = &segs[..anc_len];
                for ident in &file.top_level_idents {
                    self.child_mod_top_level_idents
                        .insert((file.language, anc, ident.as_str()));
                }
            }
        }
    }

    fn index_functions(&mut self, codebase: &'a Codebase) {
        let mut seen_idents: HashSet<&'a str> = HashSet::new();

        for func in codebase.functions() {
            if func.decl.is_free_function() {
                *self
                    .free_fn_name_counts
                    .entry((
                        func.file_id,
                        func.module_path.segments(),
                        func.decl.name.as_str(),
                    ))
                    .or_default() += 1;
            }
            for &callee_id in func.resolved_callees.iter().flatten() {
                let stats = &mut self.call_stats[callee_id.0];
                stats.total_calls += 1;
                stats.last_caller = Some(func.id);
                if callee_id == func.id {
                    stats.called_by_self = true;
                }
            }

            seen_idents.clear();
            for ident in &func.decl.referenced_idents {
                seen_idents.insert(ident.as_str());
            }
            for scoped in &func.decl.scoped_ident_refs {
                let tail = scoped
                    .rsplit("::")
                    .next()
                    .and_then(|part| part.rsplit('.').next())
                    .unwrap_or(scoped.as_str());
                if !tail.is_empty() {
                    seen_idents.insert(tail);
                }
            }

            let lang = codebase.file(func.file_id).language;
            let segs = func.module_path.segments();
            for &ident in &seen_idents {
                self.same_file_ident_refs
                    .entry((func.file_id, ident))
                    .or_default()
                    .record(func.id);
                for anc_len in 1..segs.len() {
                    self.child_mod_ident_refs
                        .entry((lang, &segs[..anc_len], ident))
                        .or_default()
                        .record(func.id);
                }
            }
        }
    }

    fn single_prod_caller(
        &self,
        codebase: &'a Codebase,
        func: &IndexedFunc,
    ) -> Option<&'a IndexedFunc> {
        if !func.decl.is_free_function()
            || func.decl.visibility != Visibility::Private
            || func.decl.role.is_test_code()
            || func.decl.role.is_entrypoint()
            || func.decl.is_extern_abi()
            || func.decl.is_lifecycle
            || func.decl.name == "main"
        {
            return None;
        }
        let file = codebase.file(func.file_id);
        if file.is_test_file()
            || file.has_opaque_surface
            || self.file_has_unresolved_child_mod[func.file_id.0]
        {
            return None;
        }
        let name = func.decl.name.as_str();
        if self
            .free_fn_name_counts
            .get(&(func.file_id, func.module_path.segments(), name))
            .copied()
            .unwrap_or(0)
            > 1
        {
            return None;
        }
        if self.file_top_level_idents.contains(&(func.file_id, name))
            || self.child_mod_top_level_idents.contains(&(
                file.language,
                func.module_path.segments(),
                name,
            ))
        {
            return None;
        }
        let stats = self.call_stats[func.id.0];
        if stats.total_calls != 1 || stats.called_by_self {
            return None;
        }
        let caller_id = stats.last_caller?;
        if func
            .decl
            .referenced_idents
            .binary_search_by(|s| s.as_str().cmp(name))
            .is_ok()
        {
            return None;
        }
        let caller = codebase.func(caller_id);
        if caller.decl.role.is_test_code() || codebase.file(caller.file_id).is_test_file() {
            return None;
        }
        if caller
            .decl
            .repeated_referenced_idents
            .binary_search_by(|s| s.as_str().cmp(name))
            .is_ok()
        {
            return None;
        }
        if self
            .same_file_ident_refs
            .get(&(func.file_id, name))
            .is_some_and(|users| users.has_other_than(func.id, caller_id))
        {
            return None;
        }
        if self
            .child_mod_ident_refs
            .get(&(file.language, func.module_path.segments(), name))
            .is_some_and(|users| users.has_other_than(func.id, caller_id))
        {
            return None;
        }
        Some(caller)
    }
}

pub(super) fn check_single_use_private_helpers(
    codebase: &Codebase,
    cfg: &CohesionConfig,
) -> Vec<Diagnostic> {
    let rule_id = CohesionRuleId::SingleUsePrivateHelper.as_str();
    let index = SingleUseIndex::build(codebase);
    let mut diagnostics = Vec::new();

    for func in codebase.functions() {
        let Some(caller) = index.single_prod_caller(codebase, func) else {
            continue;
        };
        if codebase.is_suppressed(rule_id, &func.decl.span) {
            continue;
        }
        let caller_name = caller.display_name();
        diagnostics.push(
            Diagnostic::new(
                rule_id,
                cfg.severity,
                func.decl.span.clone(),
                format!(
                    "Private helper `{}` has one call site (in `{caller_name}`). Inline its body into its caller instead of adding a single-use free function.",
                    func.decl.name
                ),
            )
            .with_related(
                caller.decl.span.clone(),
                format!("only call site in `{caller_name}`"),
            )
            .with_suggestion(format!(
                "Inline `{}` into `{caller_name}`.",
                func.decl.name
            )),
        );
    }

    diagnostics
}
