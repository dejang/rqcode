use super::Codebase;
use super::model::{
    ExternalFuncUsage, FuncId, IndexedFunc, IndexedType, TypeId, TypeTestProfile,
};
use crate::ast::FileAst;
use crate::ast::item::ParamAccess;
use std::collections::{HashMap, HashSet};

pub(super) fn type_conforms_to(
    types: &[IndexedType],
    interfaces_by_type: &HashMap<TypeId, Vec<TypeId>>,
    candidate: TypeId,
    target: TypeId,
) -> bool {
    if candidate == target {
        return true;
    }
    let mut visited = HashSet::new();
    let mut stack = vec![candidate];
    while let Some(tid) = stack.pop() {
        if !visited.insert(tid) {
            continue;
        }
        for &base_id in &types[tid.0].resolved_base_types {
            if base_id == target {
                return true;
            }
            stack.push(base_id);
        }
        if let Some(ifaces) = interfaces_by_type.get(&tid) {
            for &iface_id in ifaces {
                if iface_id == target {
                    return true;
                }
                stack.push(iface_id);
            }
        }
    }
    false
}

pub(super) fn external_free_functions_for<'a>(
    files: &[FileAst],
    types: &[IndexedType],
    functions: &'a [IndexedFunc],
    type_id: TypeId,
) -> Vec<ExternalFuncUsage<'a>> {
    let ty = &types[type_id.0];
    let declared_fields: HashSet<&str> = ty.decl.fields.iter().map(|f| f.name.as_str()).collect();
    let mut usages = Vec::new();
    let mut other_project_types: HashSet<TypeId> = HashSet::new();
    let mut reads_seen: HashSet<&str> = HashSet::new();
    let mut writes_seen: HashSet<&str> = HashSet::new();
    let mut reads = Vec::new();
    let mut writes = Vec::new();

    for func in functions {
        if !func.decl.is_free_function()
            || func.decl.role.is_test_code()
            || files[func.file_id.0].is_test_file()
            || func.module_path == ty.module_path
        {
            continue;
        }

        other_project_types.clear();
        let mut has_target_param = false;
        let mut takes_mut_ref = false;

        for param in &func.resolved_params {
            match param.resolved_type {
                Some(tid) if tid == type_id => {
                    has_target_param = true;
                    if param.decl.access == ParamAccess::MutableRef {
                        takes_mut_ref = true;
                    }
                }
                Some(tid) => {
                    other_project_types.insert(tid);
                }
                None => {}
            }
        }

        reads_seen.clear();
        writes_seen.clear();
        reads.clear();
        writes.clear();
        for (access, &resolved) in func
            .decl
            .field_accesses
            .iter()
            .zip(&func.resolved_field_accesses)
        {
            let Some(tid) = resolved else {
                continue;
            };
            if tid != type_id {
                other_project_types.insert(tid);
                continue;
            }
            if !declared_fields.contains(access.field_name.as_str()) {
                continue;
            }
            if access.is_write {
                if writes_seen.insert(access.field_name.as_str()) {
                    writes.push(access.field_name.clone());
                }
            } else if reads_seen.insert(access.field_name.as_str()) {
                reads.push(access.field_name.clone());
            }
        }

        if !has_target_param && reads.is_empty() && writes.is_empty() {
            continue;
        }

        usages.push(ExternalFuncUsage {
            func,
            takes_mut_ref,
            direct_field_reads: std::mem::take(&mut reads),
            direct_field_writes: std::mem::take(&mut writes),
            other_project_types: other_project_types.len(),
        });
    }

    usages
}

pub(super) fn tests_for<'a>(
    cb: &'a Codebase,
    type_id: TypeId,
    func_param_types: &[HashSet<TypeId>],
) -> TypeTestProfile<'a> {
    let ty = cb.ty(type_id);
    let ty_scope_root = cb.file(ty.file_id).implicit_scope_root.as_ref();
    let ty_leaf = ty.module_path.segments().last().map(String::as_str);
    let type_helpers: HashSet<FuncId> = cb
        .functions()
        .iter()
        .filter(|f| {
            f.decl.is_free_function()
                && !f.decl.role.is_test_code()
                && !cb.file(f.file_id).is_test_file()
                && func_param_types[f.id.0].contains(&type_id)
        })
        .map(|f| f.id)
        .collect();
    let mut in_defining_module = Vec::new();
    let mut scattered_unit_tests = Vec::new();
    let mut integration_tests = Vec::new();

    for func in cb.functions() {
        if !func.decl.role.is_test() {
            continue;
        }
        let constructs_type = func.resolved_constructions.contains(&type_id);
        let calls_type_helper = !type_helpers.is_empty()
            && func
                .resolved_callees
                .iter()
                .flatten()
                .any(|cid| type_helpers.contains(cid));
        let calls_type_method = func
            .decl
            .calls
            .iter()
            .zip(&func.resolved_call_receivers)
            .any(|(call, recv)| {
                *recv == Some(type_id)
                    && !matches!(call.callee.as_str(), "init" | "new" | "default")
            });
        let only_prod_subject = constructs_type
            && !func.resolved_constructions.iter().any(|&other| {
                other != type_id
                    && !cb.ty(other).decl.in_test_module
                    && !cb.file(cb.ty(other).file_id).is_test_file()
            })
            && !func
                .resolved_call_receivers
                .iter()
                .flatten()
                .any(|&other| {
                    other != type_id
                        && !cb.ty(other).decl.in_test_module
                        && !cb.file(cb.ty(other).file_id).is_test_file()
                });
        if !calls_type_helper && !calls_type_method && !only_prod_subject {
            continue;
        }
        let matches_dedicated_suite = func
            .decl
            .test_container
            .as_deref()
            .map(|c| c.rsplit("::").next().unwrap_or(c))
            .is_some_and(|suite| suite.starts_with(ty.decl.name.as_str()));
        let same_target_stem = ty_scope_root.is_some_and(|root| {
            func.module_path.is_same_or_child_of(root)
                && (matches_dedicated_suite
                    || func
                        .module_path
                        .segments()
                        .last()
                        .map(String::as_str)
                        .is_some_and(|leaf| Some(leaf) == ty_leaf || leaf == ty.decl.name))
        });
        if cb.file(func.file_id).is_integration_test_file() {
            integration_tests.push(func);
        } else if func.module_path == ty.module_path || same_target_stem {
            in_defining_module.push(func);
        } else {
            scattered_unit_tests.push(func);
        }
    }

    TypeTestProfile {
        in_defining_module,
        scattered_unit_tests,
        integration_tests,
    }
}
