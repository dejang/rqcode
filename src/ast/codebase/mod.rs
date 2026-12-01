mod bind;
mod call_resolve;
mod model;
mod queries;
mod resolve;
mod surface;
mod surface_build;

pub use self::model::{
    ExternalFuncUsage, FileId, FuncId, IndexedFunc, IndexedType, ResolvedFieldInit,
    ResolvedInterfaceImpl, ResolvedParam, TypeId, TypeTestProfile,
};
pub use self::surface::{EffectiveVisibility, PublicSurface};

use self::bind::FunctionBinder;
use self::surface_build::SurfaceBuilder;
use crate::ast::item::ImportKind;
use crate::ast::{FileAst, FileRole, ModulePath, SyntaxTree};
use crate::diagnostic::Span;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Language-agnostic resolved codebase graph combining semantic AST facts and raw CSTs.
pub struct Codebase {
    trees: Vec<SyntaxTree>,
    files: Vec<FileAst>,
    types: Vec<IndexedType>,
    functions: Vec<IndexedFunc>,
    file_by_rel_path: HashMap<std::path::PathBuf, FileId>,
    free_funcs_by_name: HashMap<String, Vec<FuncId>>,
    func_param_types: Vec<HashSet<TypeId>>,
    file_imports_by_local_name: Vec<HashSet<String>>,
    file_visibility_bypass_modules: Vec<Vec<ModulePath>>,
    is_binary_only_package: bool,
    interface_impls: Vec<ResolvedInterfaceImpl>,
    public_surface: PublicSurface,
}

impl Codebase {
    #[must_use]
    pub fn build(trees: Vec<SyntaxTree>, mut files: Vec<FileAst>) -> Self {
        let mut file_by_rel_path = HashMap::with_capacity(files.len());
        let mut types = Vec::new();
        let mut has_binary_entry = false;
        let mut has_lib_root = false;

        for (file_idx, file) in files.iter_mut().enumerate() {
            let file_id = FileId(file_idx);
            file_by_rel_path.insert(file.relative_path.clone(), file_id);
            match file.role {
                FileRole::BinaryEntrypoint => has_binary_entry = true,
                FileRole::LibraryRoot => has_lib_root = true,
                FileRole::Module | FileRole::UnitTest | FileRole::IntegrationTest => {}
            }
            for decl in &mut file.functions {
                decl.behavior.finish();
            }
            for decl in &file.types {
                let id = TypeId(types.len());
                types.push(IndexedType {
                    id,
                    file_id,
                    module_path: file.module_path.clone(),
                    decl: decl.clone(),
                    resolved_base_types: Vec::new(),
                });
            }
        }

        self::bind::attach_type_bases(&files, &mut types);
        let binder = FunctionBinder::new(&files, &types);
        let interface_impls = binder.resolve_interface_impls(&files, &types);
        let mut functions = Vec::new();
        let mut free_funcs_by_name: HashMap<String, Vec<FuncId>> = HashMap::new();

        for (file_idx, file) in files.iter().enumerate() {
            let file_id = FileId(file_idx);
            let is_test_file = file.is_test_file();
            for decl in &file.functions {
                let id = FuncId(functions.len());
                if !is_test_file && !decl.role.is_test_code() {
                    if decl.role.is_entrypoint() {
                        has_binary_entry = true;
                    }
                    if decl.is_free_function() {
                        free_funcs_by_name
                            .entry(decl.name.clone())
                            .or_default()
                            .push(id);
                    }
                }
                functions.push(binder.bind_func(id, file_id, file, decl));
            }
        }
        binder.finalize_functions(&mut functions);
        drop(binder);
        self::call_resolve::resolve_callees(&files, &types, &mut functions);

        let func_param_types = functions
            .iter()
            .map(|f| {
                f.resolved_params
                    .iter()
                    .filter_map(|p| p.resolved_type)
                    .collect()
            })
            .collect();
        let file_imports_by_local_name = files
            .iter()
            .map(|f| {
                f.imports
                    .iter()
                    .filter(|imp| imp.kind != ImportKind::Wildcard)
                    .map(|imp| imp.local_name().to_string())
                    .collect()
            })
            .collect();
        let file_visibility_bypass_modules = files
            .iter()
            .map(|f| {
                f.imports
                    .iter()
                    .filter(|imp| imp.bypasses_visibility)
                    .filter_map(|imp| imp.resolved_module.clone())
                    .collect()
            })
            .collect();

        let is_binary_only_package = has_binary_entry && !has_lib_root;
        let public_surface =
            SurfaceBuilder::new(&files, &types, &functions, is_binary_only_package).build();

        Self {
            trees,
            files,
            types,
            functions,
            file_by_rel_path,
            free_funcs_by_name,
            func_param_types,
            file_imports_by_local_name,
            file_visibility_bypass_modules,
            is_binary_only_package,
            interface_impls,
            public_surface,
        }
    }

    #[must_use]
    pub fn trees(&self) -> &[SyntaxTree] {
        &self.trees
    }

    #[must_use]
    pub fn files(&self) -> &[FileAst] {
        &self.files
    }

    #[must_use]
    pub fn file(&self, id: FileId) -> &FileAst {
        &self.files[id.0]
    }

    #[must_use]
    pub fn field_init_noun(&self, id: FileId) -> &'static str {
        self.trees.get(id.0).map_or("field initializer", |tree| {
            tree.language().field_init_noun()
        })
    }

    #[must_use]
    pub fn types(&self) -> &[IndexedType] {
        &self.types
    }

    #[must_use]
    pub fn ty(&self, id: TypeId) -> &IndexedType {
        &self.types[id.0]
    }

    #[must_use]
    pub fn functions(&self) -> &[IndexedFunc] {
        &self.functions
    }

    #[must_use]
    pub fn func(&self, id: FuncId) -> &IndexedFunc {
        &self.functions[id.0]
    }

    #[must_use]
    pub fn is_binary_only_package(&self) -> bool {
        self.is_binary_only_package
    }

    #[must_use]
    pub fn interface_impls(&self) -> &[ResolvedInterfaceImpl] {
        &self.interface_impls
    }

    #[must_use]
    pub fn public_surface(&self) -> &PublicSurface {
        &self.public_surface
    }

    #[must_use]
    pub fn file_imports(&self, file_id: FileId) -> &HashSet<String> {
        &self.file_imports_by_local_name[file_id.0]
    }

    #[must_use]
    pub fn inherent_methods_for(&self, type_id: TypeId) -> Vec<&IndexedFunc> {
        self.functions
            .iter()
            .filter(|f| f.decl.is_inherent_method() && f.resolved_owner == Some(type_id))
            .collect()
    }

    #[must_use]
    pub fn split_impl_methods_for(&self, type_id: TypeId) -> Vec<&IndexedFunc> {
        let ty = &self.types[type_id.0];
        self.inherent_methods_for(type_id)
            .into_iter()
            .filter(|f| f.module_path != ty.module_path)
            .collect()
    }

    /// Return `true` when `file_id` imports `target_module` via a visibility-bypassing import
    /// (such as Swift's `@testable import`).
    #[must_use]
    pub fn file_bypasses_visibility_for(
        &self,
        file_id: FileId,
        target_module: &ModulePath,
    ) -> bool {
        self.file_visibility_bypass_modules
            .get(file_id.0)
            .is_some_and(|mods| mods.iter().any(|m| target_module.is_same_or_child_of(m)))
    }

    /// Return all non-test free functions outside `type_id`'s defining module that take `type_id`
    /// as a parameter or directly access its declared fields.
    #[must_use]
    pub fn external_free_functions_for(&self, type_id: TypeId) -> Vec<ExternalFuncUsage<'_>> {
        self::queries::external_free_functions_for(
            &self.files,
            &self.types,
            &self.functions,
            type_id,
        )
    }

    /// Analyze where unit and integration tests exercising `type_id` are located.
    #[must_use]
    pub fn tests_for(&self, type_id: TypeId) -> TypeTestProfile<'_> {
        self::queries::tests_for(
            self,
            type_id,
            &self.free_funcs_by_name,
            &self.func_param_types,
            &self.file_imports_by_local_name,
        )
    }

    #[must_use]
    pub fn is_line_in_test_code(&self, file_id: FileId, line: usize) -> bool {
        let file = &self.files[file_id.0];
        if file.is_test_file() {
            return true;
        }
        self.functions.iter().any(|f| {
            f.file_id == file_id
                && f.decl.role.is_test_code()
                && line >= f.decl.span.start_line()
                && line <= f.decl.span.end_line()
        })
    }

    #[must_use]
    pub fn is_suppressed(&self, rule_id: &str, span: &Span) -> bool {
        let Some(&file_id) = self.file_by_rel_path.get(span.file()) else {
            return false;
        };
        self.files[file_id.0]
            .suppressions
            .iter()
            .any(|s| s.matches(rule_id, span.start_line()))
    }

    #[must_use]
    pub fn file_id_for_path(&self, rel_path: &Path) -> Option<FileId> {
        self.file_by_rel_path.get(rel_path).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::ModulePath;
    use crate::ast::item::{
        CallKind, CallReceiver, CallSite, ConditionalGuard, ExportBinding, ExportDecl,
        ExportOrigin, FieldAccess, FieldDecl, FunctionBehaviorFacts, FunctionCouplingFacts,
        FunctionDecl, FunctionRole, ImportDecl, ImportKind, ImportOrigin, ParamAccess, ParamDecl,
        SubclassPolicy, TypeDecl, TypeKind, TypeRef, Visibility,
    };
    use crate::ast::similarity::NormalizedTree;
    use crate::lang::rust::rust_language_spec;

    fn make_file(
        rel: &str,
        module: &[&str],
        types: Vec<TypeDecl>,
        functions: Vec<FunctionDecl>,
        imports: Vec<ImportDecl>,
    ) -> (SyntaxTree, FileAst) {
        let rust = rust_language_spec();
        let tree = SyntaxTree::parse(rel, rel, rust.clone(), "");
        let ast = FileAst {
            path: rel.into(),
            relative_path: rel.into(),
            module_path: ModulePath::new(module.iter().map(|s| (*s).to_string()).collect()),
            language: rust.id(),
            member_separator: rust.member_separator(),
            role: FileRole::Module,
            barrel_kind: crate::ast::BarrelKind::None,
            module_decls: Vec::new(),
            imports,
            exports: Vec::new(),
            types,
            interface_impls: Vec::new(),
            functions,
            top_level_idents: Vec::new(),
            test_hooks: Vec::new(),
            module_mocks: Vec::new(),
            suppressions: Vec::new(),
        };
        (tree, ast)
    }

    fn stub_fn(name: &str, owner: Option<&str>, role: FunctionRole, span: Span) -> FunctionDecl {
        FunctionDecl {
            name: name.to_string(),
            owner_type: owner.map(str::to_string),
            is_interface_impl: false,
            interface_name: None,
            self_receiver: None,
            visibility: Visibility::Private,
            explicit_visibility: false,
            export_binding: ExportBinding::Standard,
            is_lifecycle: false,
            role,
            conditional_guard: ConditionalGuard::None,
            params: Vec::new(),
            return_type: None,
            body_tree: NormalizedTree::default(),
            field_accesses: Vec::new(),
            calls: Vec::new(),
            constructed_types: Vec::new(),
            local_bindings: Vec::new(),
            field_inits: Vec::new(),
            referenced_idents: Vec::new(),
            scoped_ident_refs: Vec::new(),
            coupling: FunctionCouplingFacts::default(),
            behavior: FunctionBehaviorFacts::default(),
            span,
        }
    }

    #[test]
    fn resolves_external_free_functions_and_field_mutations_across_modules() {
        let order_type = TypeDecl {
            name: "Order".into(),
            kind: TypeKind::Struct,
            visibility: Visibility::Public,
            in_test_module: false,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers: false,
            is_immutable_record: false,
            subclass_policy: SubclassPolicy::Closed,
            base_types: Vec::new(),
            fields: vec![FieldDecl {
                name: "total".into(),
                type_name: Some(TypeRef::Named("u64".into())),
                visibility: Visibility::Public,
                explicit_visibility: false,
                is_mut_ref: false,
                conditional_guard: ConditionalGuard::None,
                span: Span::new("src/order.rs", 2, 5, 2, 20),
            }],
            annotations: Vec::new(),
            span: Span::new("src/order.rs", 1, 1, 3, 2),
        };
        let mut helper = stub_fn(
            "apply_discount",
            None,
            FunctionRole::Production,
            Span::new("src/pricing.rs", 4, 1, 6, 2),
        );
        helper.visibility = Visibility::Public;
        helper.params.push(ParamDecl {
            name: "order".into(),
            type_name: Some(TypeRef::Named("Ord".into())),
            access: ParamAccess::MutableRef,
        });
        helper.field_accesses.push(FieldAccess {
            receiver_param: "order".into(),
            receiver_type: None,
            receiver_is_self: false,
            field_name: "total".into(),
            is_write: true,
            is_read: false,
            span: Span::new("src/pricing.rs", 5, 5, 5, 20),
        });

        let (t1, f1) = make_file(
            "src/order.rs",
            &["crate", "order"],
            vec![order_type],
            vec![],
            vec![],
        );
        let (t2, f2) = make_file(
            "src/pricing.rs",
            &["crate", "pricing"],
            vec![],
            vec![helper],
            vec![ImportDecl {
                resolved_module: Some(ModulePath::new(vec!["crate".into(), "order".into()])),
                module_segments: vec!["crate".into(), "order".into()],
                kind: ImportKind::Named,
                symbol: "Order".into(),
                alias: Some("Ord".into()),
                in_test_module: false,
                bypasses_visibility: false,
                origin: ImportOrigin::Project,
                span: Span::new("src/pricing.rs", 1, 1, 1, 35),
            }],
        );

        let codebase = Codebase::build(vec![t1, t2], vec![f1, f2]);
        let usages = codebase.external_free_functions_for(codebase.types()[0].id);
        assert_eq!(usages.len(), 1);
        assert!(usages[0].takes_mut_ref);
        assert!(usages[0].mutates_fields());
        assert_eq!(usages[0].direct_field_writes, vec!["total"]);
    }

    #[test]
    fn tests_for_does_not_conflate_same_named_methods_across_unrelated_types() {
        let ty_a = TypeDecl {
            name: "Alpha".into(),
            kind: TypeKind::Struct,
            visibility: Visibility::Private,
            in_test_module: false,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers: false,
            is_immutable_record: false,
            subclass_policy: SubclassPolicy::Closed,
            base_types: Vec::new(),
            fields: vec![],
            annotations: vec![],
            span: Span::new("src/a.rs", 1, 1, 1, 15),
        };
        let alpha_new = stub_fn(
            "new",
            Some("Alpha"),
            FunctionRole::Production,
            Span::new("src/a.rs", 2, 1, 2, 15),
        );
        let mut unrelated_test = stub_fn(
            "tests_beta",
            None,
            FunctionRole::Test,
            Span::new("src/b.rs", 4, 1, 6, 2),
        );
        unrelated_test.calls.push(CallSite {
            kind: CallKind::Scoped,
            callee: "new".to_string(),
            receiver: Some(CallReceiver::Named("Beta".to_string())),
            arg_receivers: Vec::new(),
            is_assertion: false,
            span: Span::new("src/b.rs", 5, 5, 5, 16),
        });
        unrelated_test
            .constructed_types
            .push(TypeRef::Named("Beta".to_string()));

        let (t1, f1) = make_file(
            "src/a.rs",
            &["crate", "a"],
            vec![ty_a],
            vec![alpha_new],
            vec![],
        );
        let (t2, f2) = make_file(
            "src/b.rs",
            &["crate", "b"],
            vec![],
            vec![unrelated_test],
            vec![],
        );
        let codebase = Codebase::build(vec![t1, t2], vec![f1, f2]);
        assert!(
            codebase
                .tests_for(codebase.types()[0].id)
                .scattered_unit_tests
                .is_empty()
        );
    }

    #[test]
    fn call_resolve_terminates_default_named_cycles_and_preserves_named_default() {
        let mp = |segs: &[&str]| ModulePath::new(segs.iter().map(|s| (*s).into()).collect());
        let sp = Span::new("src/a.rs", 1, 1, 1, 10);
        let exp = |src, sym: &str, out: &str, is_default| ExportDecl {
            source_module: Some(mp(src)),
            symbol: sym.into(),
            exported_name: out.into(),
            is_wildcard: false,
            is_default,
            visibility: Visibility::Public,
            origin: ExportOrigin::DirectInternal,
            span: sp.clone(),
        };
        let (t_a, mut f_a) = make_file("src/a.rs", &["crate", "a"], vec![], vec![], vec![]);
        f_a.exports.push(exp(&["crate", "b"], "x", "default", true));
        let (t_b, mut f_b) = make_file("src/b.rs", &["crate", "b"], vec![], vec![], vec![]);
        f_b.exports
            .push(exp(&["crate", "a"], "default", "x", false));
        let mut cfg = stub_fn("default", None, FunctionRole::Production, sp.clone());
        cfg.visibility = Visibility::Public;
        let (t_c, mut f_c) = make_file("src/c.rs", &["crate", "c"], vec![], vec![cfg], vec![]);
        f_c.exports
            .push(exp(&["crate", "c"], "default", "default", false));
        let mut dfn = stub_fn("real_def", None, FunctionRole::Production, sp.clone());
        dfn.export_binding = ExportBinding::Default;
        let (t_d, f_d) = make_file("src/d.rs", &["crate", "d"], vec![], vec![dfn], vec![]);
        let mut ufn = stub_fn("use_all", None, FunctionRole::Test, sp.clone());
        for callee in ["cyc", "c_def", "d_def"] {
            ufn.calls.push(CallSite {
                kind: CallKind::Free,
                callee: callee.into(),
                receiver: None,
                arg_receivers: vec![],
                is_assertion: false,
                span: sp.clone(),
            });
        }
        let imp = |src: &[&str], kind, alias: &str| ImportDecl {
            resolved_module: Some(mp(src)),
            module_segments: src.iter().map(|s| (*s).into()).collect(),
            kind,
            symbol: "default".into(),
            alias: Some(alias.into()),
            in_test_module: false,
            bypasses_visibility: false,
            origin: ImportOrigin::Project,
            span: sp.clone(),
        };
        let (t_u, f_u) = make_file(
            "src/u.rs",
            &["crate", "u"],
            vec![],
            vec![ufn],
            vec![
                imp(&["crate", "a"], ImportKind::Default, "cyc"),
                imp(&["crate", "c"], ImportKind::Named, "c_def"),
                imp(&["crate", "d"], ImportKind::Named, "d_def"),
            ],
        );
        let cb = Codebase::build(vec![t_a, t_b, t_c, t_d, t_u], vec![f_a, f_b, f_c, f_d, f_u]);
        let u = cb
            .functions()
            .iter()
            .find(|f| f.decl.name == "use_all")
            .expect("caller");
        assert_eq!(u.resolved_callees[0], None);
        assert_eq!(
            cb.functions()[u.resolved_callees[1].expect("c_def").0]
                .decl
                .name,
            "default"
        );
        assert_eq!(
            cb.functions()[u.resolved_callees[2].expect("d_def").0]
                .decl
                .name,
            "real_def"
        );
    }
}
