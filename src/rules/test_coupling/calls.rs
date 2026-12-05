use super::{TestCouplingIndex, imports};
use crate::ast::codebase::{FuncId, IndexedFunc, TypeId};
use crate::ast::item::{CallArg, CallKind, CallReceiver, Visibility, filter_overload_candidates};
use std::collections::HashSet;

/// Resolves production call targets for test-coupling reachability and surface checks,
/// combining import resolution with overload and inheritance matching.
pub(super) struct ProdCallResolver<'a> {
    index: &'a TestCouplingIndex<'a>,
}

impl<'a> ProdCallResolver<'a> {
    pub(super) fn new(index: &'a TestCouplingIndex<'a>) -> Self {
        Self { index }
    }

    pub(super) fn resolve(&self, caller: &'a IndexedFunc, call_idx: usize) -> Vec<FuncId> {
        let lang = self.index.codebase().file(caller.file_id).language;
        let call = &caller.decl.calls[call_idx];
        let receiver_ty = caller
            .resolved_call_receivers
            .get(call_idx)
            .copied()
            .flatten();

        match call.kind {
            CallKind::Free => {
                if self.index.is_test_func(caller)
                    && self
                        .index
                        .has_test_free_in_file(caller.file_id, call.callee.as_str())
                {
                    return Vec::new();
                }
                imports::ImportResolver::new(self.index, lang).resolve_free_in_scope(
                    caller.file_id,
                    self.index.is_test_func(caller),
                    &caller.module_path,
                    call.callee.as_str(),
                )
            }
            CallKind::SameModule => self
                .index
                .prod_free_in_mod(lang, &caller.module_path, call.callee.as_str())
                .to_vec(),
            CallKind::Method => receiver_ty.map_or_else(Vec::new, |owner_id| {
                self.resolve_owner_methods(
                    caller,
                    owner_id,
                    call.callee.as_str(),
                    call.args.as_deref(),
                )
            }),
            CallKind::Scoped => {
                if let Some(owner_id) = receiver_ty {
                    return self.resolve_owner_methods(
                        caller,
                        owner_id,
                        call.callee.as_str(),
                        call.args.as_deref(),
                    );
                }
                let resolver = imports::ImportResolver::new(self.index, lang);
                match call.receiver.as_ref() {
                    Some(CallReceiver::Module(target_mod)) => resolver.resolve_module_free_call(
                        target_mod,
                        call.callee.as_str(),
                        (!self.index.is_test_func(caller)).then_some(&caller.module_path),
                    ),
                    Some(CallReceiver::Named(path)) => resolver.resolve_scoped_free_call(
                        caller,
                        path.as_str(),
                        call.callee.as_str(),
                    ),
                    _ => Vec::new(),
                }
            }
        }
    }

    fn resolve_owner_methods(
        &self,
        caller: &IndexedFunc,
        owner_id: TypeId,
        callee_name: &'a str,
        call_args: Option<&[CallArg]>,
    ) -> Vec<FuncId> {
        let codebase = self.index.codebase();
        let lang = codebase.file(caller.file_id).language;
        let mut visited = HashSet::new();
        let mut stack = vec![owner_id];
        while let Some(tid) = stack.pop() {
            let ty = codebase.ty(tid);
            if !visited.insert(tid) || codebase.file(ty.file_id).language != lang {
                continue;
            }
            let raw = self.index.prod_methods_on_owner(tid, callee_name);
            if !raw.is_empty() {
                let matched = filter_overload_candidates(
                    raw,
                    call_args,
                    |id| &codebase.func(id).decl.params,
                    |id| {
                        let target = codebase.func(id);
                        target.decl.visibility != Visibility::Private
                            || target.file_id == caller.file_id
                            || caller.module_path.is_same_or_child_of(&target.module_path)
                    },
                    Some(caller.id),
                );
                if !matched.is_empty() {
                    return matched;
                }
            }
            stack.extend(ty.resolved_base_types.iter().rev().copied());
        }
        Vec::new()
    }
}
