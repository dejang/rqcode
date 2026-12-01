use super::Codebase;
use super::model::{ExternalFuncUsage, FuncId, IndexedFunc, IndexedType, TypeId, TypeTestProfile};
use crate::ast::FileAst;
use crate::ast::item::ParamAccess;
use std::collections::{HashMap, HashSet};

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
    free_funcs_by_name: &HashMap<String, Vec<FuncId>>,
    func_param_types: &[HashSet<TypeId>],
    file_imports_by_local_name: &[HashSet<String>],
) -> TypeTestProfile<'a> {
    let ty = cb.ty(type_id);
    let mut in_defining_module = Vec::new();
    let mut scattered_unit_tests = Vec::new();
    let mut integration_tests = Vec::new();

    for func in cb.functions() {
        if !func.decl.role.is_test() {
            continue;
        }
        let constructs_type = func.resolved_constructions.contains(&type_id);
        let file_imports = &file_imports_by_local_name[func.file_id.0];
        let mut calls_type_helper = false;
        if !constructs_type {
            'calls: for call in &func.decl.calls {
                if call.receiver.is_some() {
                    continue;
                }
                let Some(cands) = free_funcs_by_name.get(&call.callee) else {
                    continue;
                };
                for &cid in cands {
                    if !func_param_types[cid.0].contains(&type_id) {
                        continue;
                    }
                    if cb.func(cid).module_path == func.module_path
                        || file_imports.contains(&call.callee)
                    {
                        calls_type_helper = true;
                        break 'calls;
                    }
                }
            }
        }
        if !constructs_type && !calls_type_helper {
            continue;
        }
        if cb.file(func.file_id).is_integration_test_file() {
            integration_tests.push(func);
        } else if func.module_path == ty.module_path {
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
