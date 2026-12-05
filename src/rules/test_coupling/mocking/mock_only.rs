use super::super::TestCouplingIndex;
use super::super::TestCouplingRuleId;
use crate::ast::codebase::{
    EffectiveVisibility, FileId, IndexedType, ResolvedInterfaceImpl, TypeId,
};
use crate::ast::item::TypeKind;
use crate::config::{PublicApiScope, TestCouplingConfig};
use crate::diagnostic::Diagnostic;
use std::collections::{HashMap, HashSet, VecDeque};

/// Scratch state for scanning production implementations of an interface,
/// deduplicating resolved targets and transitively discovered subclasses.
#[derive(Default)]
struct ProdImplScratch<'b> {
    seen_targets: HashSet<TypeId>,
    seen_unresolved: HashSet<&'b str>,
    subclass_queue: VecDeque<TypeId>,
}

impl<'b> ProdImplScratch<'b> {
    fn reset(&mut self) {
        self.seen_targets.clear();
        self.seen_unresolved.clear();
        self.subclass_queue.clear();
    }

    /// Records a production implementation candidate. Returns `true` when this
    /// impl is the first of its target (or unresolved type name) to be seen,
    /// also enqueuing any subclasses of a resolved target for deduplication.
    fn observe(
        &mut self,
        target_id: Option<TypeId>,
        target_type_name: &'b str,
        subclasses_by_base: &HashMap<TypeId, Vec<TypeId>>,
    ) -> bool {
        let Some(tid) = target_id else {
            return self.seen_unresolved.insert(target_type_name);
        };
        if !self.seen_targets.insert(tid) {
            return false;
        }
        self.subclass_queue.push_back(tid);
        while let Some(cur) = self.subclass_queue.pop_front() {
            if let Some(subs) = subclasses_by_base.get(&cur) {
                for &sub_id in subs {
                    if self.seen_targets.insert(sub_id) {
                        self.subclass_queue.push_back(sub_id);
                    }
                }
            }
        }
        true
    }

    /// Total number of distinct production implementations observed.
    fn candidate_count(&self) -> usize {
        self.seen_targets.len() + self.seen_unresolved.len()
    }
}

/// Detects interfaces whose only production implementation exists to be
/// mocked in tests (`mock-only-abstraction`).
pub(super) struct MockOnlyAbstractionChecker<'a, 'b> {
    index: &'a TestCouplingIndex<'a>,
    cfg: &'a TestCouplingConfig,
    external_boundary_files: &'b HashSet<FileId>,
}

impl<'a, 'b> MockOnlyAbstractionChecker<'a, 'b> {
    pub(super) fn new(
        index: &'a TestCouplingIndex<'a>,
        cfg: &'a TestCouplingConfig,
        external_boundary_files: &'b HashSet<FileId>,
    ) -> Self {
        Self {
            index,
            cfg,
            external_boundary_files,
        }
    }

    pub(super) fn check(self) -> Vec<Diagnostic> {
        let codebase = self.index.codebase();
        let surface = codebase.public_surface();
        let check_public =
            self.cfg.public_api_scope == PublicApiScope::All || codebase.is_binary_only_package();
        let subclasses_by_base = self.build_prod_subclasses();

        let mut prod_impls_by_iface: HashMap<TypeId, Vec<&ResolvedInterfaceImpl>> = HashMap::new();
        let mut test_impls_by_iface: HashMap<TypeId, Vec<&ResolvedInterfaceImpl>> = HashMap::new();
        for imp in codebase.interface_impls() {
            let Some(iface_id) = imp.interface_id else {
                continue;
            };
            let is_test = imp.in_test_module
                || codebase.file(imp.file_id).is_test_file()
                || imp
                    .target_id
                    .is_some_and(|tid| self.index.is_test_type(codebase.ty(tid)));
            if is_test {
                test_impls_by_iface.entry(iface_id).or_default().push(imp);
            } else {
                prod_impls_by_iface.entry(iface_id).or_default().push(imp);
            }
        }

        let mut scratch = ProdImplScratch::default();
        let mut diagnostics = Vec::new();
        for ty in codebase.types() {
            if ty.decl.kind != TypeKind::Interface || self.index.is_test_type(ty) {
                continue;
            }
            let ty_eff = surface.effective_type_visibility(ty);
            if !check_public && ty_eff == EffectiveVisibility::Public {
                continue;
            }
            let (Some(prod_impls), Some(test_impls)) = (
                prod_impls_by_iface.get(&ty.id),
                test_impls_by_iface.get(&ty.id).filter(|v| !v.is_empty()),
            ) else {
                continue;
            };
            if self.is_sealed_interface(ty, ty_eff) {
                continue;
            }
            let Some(sole_prod) =
                self.find_sole_internal_prod_impl(prod_impls, &subclasses_by_base, &mut scratch)
            else {
                continue;
            };
            diagnostics.push(self.mock_only_diag(ty, sole_prod, test_impls));
        }
        diagnostics
    }

    fn build_prod_subclasses(&self) -> HashMap<TypeId, Vec<TypeId>> {
        let codebase = self.index.codebase();
        let mut subclasses_by_base: HashMap<TypeId, Vec<TypeId>> = HashMap::new();
        for ty in codebase.types() {
            if self.index.is_test_type(ty) || ty.decl.kind != TypeKind::Class {
                continue;
            }
            for &base_id in &ty.resolved_base_types {
                let base_ty = codebase.ty(base_id);
                if !self.index.is_test_type(base_ty) && base_ty.decl.kind == TypeKind::Class {
                    subclasses_by_base.entry(base_id).or_default().push(ty.id);
                }
            }
        }
        subclasses_by_base
    }

    fn is_sealed_interface(&self, ty: &IndexedType, ty_eff: EffectiveVisibility) -> bool {
        let codebase = self.index.codebase();
        let surface = codebase.public_surface();
        for &base_id in &ty.resolved_base_types {
            if surface.effective_type_visibility(codebase.ty(base_id)) < ty_eff {
                return true;
            }
        }
        false
    }

    fn find_sole_internal_prod_impl<'c>(
        &self,
        prod_impls: &[&'c ResolvedInterfaceImpl],
        subclasses_by_base: &HashMap<TypeId, Vec<TypeId>>,
        scratch: &mut ProdImplScratch<'c>,
    ) -> Option<&'c ResolvedInterfaceImpl> {
        scratch.reset();
        let mut sole: Option<&'c ResolvedInterfaceImpl> = None;
        for &imp in prod_impls {
            if scratch.observe(
                imp.target_id,
                imp.target_type_name.as_str(),
                subclasses_by_base,
            ) {
                sole = Some(imp);
            }
        }
        if scratch.candidate_count() != 1 {
            return None;
        }
        let sole = sole?;
        let sole_tid = sole.target_id?;
        let codebase = self.index.codebase();
        if self.external_boundary_files.contains(&sole.file_id)
            || self
                .external_boundary_files
                .contains(&codebase.ty(sole_tid).file_id)
        {
            return None;
        }
        Some(sole)
    }

    fn mock_only_diag(
        &self,
        ty: &IndexedType,
        sole_prod: &ResolvedInterfaceImpl,
        test_impls: &[&ResolvedInterfaceImpl],
    ) -> Diagnostic {
        let mut diag = Diagnostic::new(
            TestCouplingRuleId::MockOnlyAbstraction.as_str(),
            self.cfg.severity,
            ty.decl.span.clone(),
            format!(
                "interface `{}` has only 1 production implementation and {} test implementation(s), suggesting a mock-only abstraction",
                ty.decl.name,
                test_impls.len()
            ),
        )
        .with_related(
            sole_prod.span.clone(),
            format!("sole production implementation of `{}`", ty.decl.name),
        )
        .with_suggestion(
            "Remove single-implementation abstractions created solely for mocking, or reserve abstractions for external I/O boundaries.",
        );
        for test_imp in test_impls {
            diag = diag.with_related(
                test_imp.span.clone(),
                format!("test implementation of `{}`", ty.decl.name),
            );
        }
        diag
    }
}
