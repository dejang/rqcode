use super::body::BodyWalker;
use super::imports::RustImportExtractor;
use super::manifest::is_cfg_test_attr;
use super::syntax;
use super::{RustConventions, TsNode};
use crate::ast::item::{
    ConditionalGuard, ExportBinding, ExportDecl, FieldDecl, FunctionDecl, FunctionRole, ImportDecl,
    InterfaceImpl, ModuleDecl, ParamAccess, SubclassPolicy, TypeDecl, TypeKind, TypeRef, TypeShape,
    Visibility,
};
use crate::ast::{BarrelKind, FileAst, FileRole, ModulePath, SyntaxTree};
use crate::lang::common::{FunctionHeader, is_comment_kind};
use std::collections::HashSet;

pub(super) struct RustExtractor<'a> {
    tree: &'a SyntaxTree,
    conventions: &'a RustConventions,
    module_path: ModulePath,
    has_opaque_surface: bool,
    module_decls: Vec<ModuleDecl>,
    external_modules: HashSet<String>,
    inline_mods: Vec<String>,
    imports: Vec<ImportDecl>,
    exports: Vec<ExportDecl>,
    types: Vec<TypeDecl>,
    interface_impls: Vec<InterfaceImpl>,
    functions: Vec<FunctionDecl>,
    top_level_idents: Vec<String>,
}

impl<'a> RustExtractor<'a> {
    pub(super) fn new(
        tree: &'a SyntaxTree,
        module_path: ModulePath,
        conventions: &'a RustConventions,
    ) -> Self {
        Self {
            tree,
            conventions,
            module_path,
            has_opaque_surface: false,
            module_decls: Vec::new(),
            external_modules: HashSet::new(),
            inline_mods: Vec::new(),
            imports: Vec::new(),
            exports: Vec::new(),
            types: Vec::new(),
            interface_impls: Vec::new(),
            functions: Vec::new(),
            top_level_idents: Vec::new(),
        }
    }

    pub(super) fn extract_file(mut self, role: FileRole) -> FileAst {
        let root = self.tree.root();
        let (module_decls, external_mods) =
            syntax::collect_top_level_mods(self.tree, &root, self.conventions);
        self.external_modules = external_mods;
        self.module_decls = module_decls;
        self.walk_item_list(&root, false);
        self.top_level_idents.sort_unstable();
        self.top_level_idents.dedup();

        FileAst {
            path: self.tree.path().to_path_buf(),
            relative_path: self.tree.relative_path().to_path_buf(),
            module_path: self.module_path,
            implicit_scope_root: None,
            language: self.tree.semantic_language_id(),
            member_separator: self.tree.language().member_separator(),
            role,
            barrel_kind: BarrelKind::None,
            has_opaque_surface: self.has_opaque_surface,
            module_decls: self.module_decls,
            imports: self.imports,
            exports: self.exports,
            types: self.types,
            interface_impls: self.interface_impls,
            functions: self.functions,
            top_level_idents: self.top_level_idents,
            test_hooks: Vec::new(),
            module_mocks: Vec::new(),
            suppressions: self.tree.extract_suppressions(),
        }
    }

    fn walk_item_list(&mut self, container: &TsNode<'a>, in_test_module: bool) {
        let mut pending_attrs: Vec<String> = Vec::new();
        let mut pending_has_cfg_test = false;

        for child in container.children() {
            let kind = child.kind();
            let item_in_test = in_test_module || pending_has_cfg_test;
            match kind.as_ref() {
                "attribute_item" => {
                    let text = child.text();
                    if is_cfg_test_attr(&text) {
                        pending_has_cfg_test = true;
                    }
                    pending_attrs.push(text.into_owned());
                    continue;
                }
                "line_comment" | "block_comment" => continue,
                "use_declaration" => {
                    let (imports, exports) =
                        RustImportExtractor::new(self.tree, self.module_scope())
                            .extract_use(&child, item_in_test);
                    self.imports.extend(imports);
                    self.exports.extend(exports);
                }
                "struct_item" => {
                    if let Some(ty) = self.extract_struct(&child, &pending_attrs, item_in_test) {
                        self.types.push(ty);
                    }
                }
                "enum_item" => {
                    if let Some(ty) = self.extract_enum(&child, &pending_attrs, item_in_test) {
                        self.types.push(ty);
                    }
                }
                "trait_item" => self.extract_trait(&child, &pending_attrs, item_in_test),
                "impl_item" => self.extract_impl(&child, item_in_test),
                "function_item" => {
                    if let Some(func) =
                        self.extract_function(&child, &pending_attrs, None, None, item_in_test)
                    {
                        self.functions.push(func);
                    }
                }
                "const_item" | "static_item" => {
                    if !item_in_test && let Some(val) = child.field("value") {
                        syntax::collect_leaf_idents(&val, &mut self.top_level_idents);
                    }
                }
                "macro_invocation" => {
                    if !item_in_test
                        && child
                            .children()
                            .find(|c| c.kind() == "token_tree")
                            .is_some_and(|tt| token_tree_declares_surface(&tt))
                    {
                        self.has_opaque_surface = true;
                    }
                }
                "mod_item" => {
                    let mod_name = child
                        .field("name")
                        .map(|n| n.text().into_owned())
                        .unwrap_or_default();
                    let child_is_test = item_in_test || mod_name == "tests";
                    if let Some(body) = child.field("body") {
                        self.inline_mods.push(mod_name);
                        self.walk_item_list(&body, child_is_test);
                        self.inline_mods.pop();
                    }
                }
                _ => {}
            }
            pending_attrs.clear();
            pending_has_cfg_test = false;
        }
    }

    fn extract_struct(
        &self,
        node: &TsNode<'a>,
        attrs: &[String],
        in_test_module: bool,
    ) -> Option<TypeDecl> {
        let name = node.field("name")?.text().into_owned();
        let visibility = syntax::extract_visibility(node);
        let annotations = syntax::extract_derives(attrs);
        let has_implicit_field_readers = syntax::has_implicit_field_readers(&annotations);
        let mut fields = Vec::new();

        if let Some(body) = node.field("body") {
            match body.kind().as_ref() {
                "field_declaration_list" => self.extract_named_fields(&body, &mut fields),
                "ordered_field_declaration_list" => self.extract_tuple_fields(&body, &mut fields),
                _ => {}
            }
        }

        Some(TypeDecl {
            name,
            kind: TypeKind::Struct,
            visibility,
            in_test_module,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers,
            is_immutable_record: false,
            shape: TypeShape::Standard,
            subclass_policy: SubclassPolicy::Closed,
            base_types: Vec::new(),
            fields,
            annotations,
            span: self.tree.node_span(node),
        })
    }

    fn extract_named_fields(&self, body: &TsNode<'a>, fields: &mut Vec<FieldDecl>) {
        let scope = self.module_scope();
        for child in body.children() {
            if child.kind() != "field_declaration" {
                continue;
            }
            let Some(field_name) = child.field("name").map(|n| n.text().into_owned()) else {
                continue;
            };
            let (field_type, field_access) =
                child
                    .field("type")
                    .map_or((None, ParamAccess::Unknown), |t| {
                        let (ty, access) = syntax::extract_base_type(&t);
                        (ty.map(|tr| scope.normalize_type_ref(tr)), access)
                    });
            fields.push(FieldDecl {
                name: field_name,
                type_name: field_type,
                visibility: syntax::extract_visibility(&child),
                explicit_visibility: syntax::has_explicit_visibility(&child),
                is_mut_ref: field_access.is_mutable(),
                conditional_guard: ConditionalGuard::None,
                span: self.tree.node_span(&child),
            });
        }
    }

    fn extract_tuple_fields(&self, body: &TsNode<'a>, fields: &mut Vec<FieldDecl>) {
        let scope = self.module_scope();
        let mut pending_vis = Visibility::Private;
        let mut idx = 0usize;
        for child in body.children() {
            match child.kind().as_ref() {
                "visibility_modifier" => pending_vis = syntax::parse_visibility_modifier(&child),
                "attribute_item" | "line_comment" | "block_comment" => {}
                _ if !child.is_named() => {
                    if child.text() == "," {
                        pending_vis = Visibility::Private;
                    }
                }
                _ => {
                    let (raw_type, field_access) = syntax::extract_base_type(&child);
                    let field_type = raw_type.map(|tr| scope.normalize_type_ref(tr));
                    fields.push(FieldDecl {
                        name: idx.to_string(),
                        type_name: field_type,
                        visibility: pending_vis,
                        explicit_visibility: pending_vis != Visibility::Private,
                        is_mut_ref: field_access.is_mutable(),
                        conditional_guard: ConditionalGuard::None,
                        span: self.tree.node_span(&child),
                    });
                    idx += 1;
                    pending_vis = Visibility::Private;
                }
            }
        }
    }

    fn extract_enum(
        &self,
        node: &TsNode<'a>,
        attrs: &[String],
        in_test_module: bool,
    ) -> Option<TypeDecl> {
        let name = node.field("name")?.text().into_owned();
        let annotations = syntax::extract_derives(attrs);
        let has_implicit_field_readers = syntax::has_implicit_field_readers(&annotations);
        let has_variants = node
            .field("body")
            .is_some_and(|b| b.children().any(|c| c.kind() == "enum_variant"));
        Some(TypeDecl {
            name,
            kind: TypeKind::Enum,
            visibility: syntax::extract_visibility(node),
            in_test_module,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers,
            is_immutable_record: false,
            shape: if has_variants {
                TypeShape::Standard
            } else {
                TypeShape::UninhabitedNamespace
            },
            subclass_policy: SubclassPolicy::Closed,
            base_types: Vec::new(),
            fields: Vec::new(),
            annotations,
            span: self.tree.node_span(node),
        })
    }

    fn extract_trait(&mut self, node: &TsNode<'a>, attrs: &[String], in_test_module: bool) {
        let Some(name_node) = node.field("name") else {
            return;
        };
        let name = name_node.text().into_owned();
        let visibility = syntax::extract_visibility(node);
        self.types.push(TypeDecl {
            name: name.clone(),
            kind: TypeKind::Interface,
            visibility,
            in_test_module,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers: false,
            is_immutable_record: false,
            shape: TypeShape::Standard,
            subclass_policy: SubclassPolicy::Closed,
            base_types: {
                let scope = self.module_scope();
                syntax::extract_trait_supertraits(node)
                    .into_iter()
                    .map(|tr| scope.normalize_type_ref(tr))
                    .collect()
            },
            fields: Vec::new(),
            annotations: syntax::extract_derives(attrs),
            span: self.tree.node_span(node),
        });
        if let Some(body) = node.field("body") {
            let trait_ref = TypeRef::Named(name.clone());
            for child in body.children() {
                if child.kind() == "function_item"
                    && let Some(mut func) = self.extract_function(
                        &child,
                        &[],
                        Some(name.clone()),
                        Some(trait_ref.clone()),
                        in_test_module,
                    )
                {
                    func.visibility = visibility;
                    self.functions.push(func);
                }
            }
        }
    }

    fn module_scope(&self) -> syntax::RustModuleScope<'_> {
        syntax::RustModuleScope::new(
            self.tree.relative_path(),
            self.conventions,
            &self.module_path,
            &self.module_decls,
            &self.external_modules,
        )
        .with_inline_mods(&self.inline_mods)
    }

    fn extract_impl(&mut self, node: &TsNode<'a>, in_test_module: bool) {
        let scope = self.module_scope();
        let interface_name = node
            .field("trait")
            .and_then(|t| syntax::extract_base_type(&t).0)
            .map(|tr| scope.normalize_type_ref(tr));
        let is_interface_impl = node.field("trait").is_some();
        let owner_type = node
            .field("type")
            .and_then(|t| syntax::extract_base_type(&t).0)
            .and_then(|tr| match scope.normalize_type_ref(tr) {
                TypeRef::Named(name) => Some(name),
                TypeRef::SelfType => None,
            });
        let impl_target = node
            .field("type")
            .and_then(|t| syntax::extract_impl_target_type(&t))
            .map(|tr| scope.normalize_type_ref(tr));

        if let (Some(iface), Some(target_type)) = (&interface_name, impl_target) {
            self.interface_impls.push(InterfaceImpl {
                interface_name: iface.clone(),
                target_type,
                module_path: None,
                in_test_module,
                role: syntax::classify_interface_impl_role(iface),
                span: self.tree.node_span(node),
            });
        }

        let Some(body) = node.field("body") else {
            return;
        };

        let mut pending_attrs = Vec::new();
        let mut pending_has_cfg_test = false;
        for child in body.children() {
            match child.kind().as_ref() {
                "attribute_item" => {
                    let text = child.text();
                    if is_cfg_test_attr(&text) {
                        pending_has_cfg_test = true;
                    }
                    pending_attrs.push(text.into_owned());
                }
                "line_comment" | "block_comment" => {}
                "function_item" => {
                    let iface = is_interface_impl.then(|| {
                        interface_name
                            .clone()
                            .unwrap_or_else(|| TypeRef::Named(String::new()))
                    });
                    if let Some(func) = self.extract_function(
                        &child,
                        &pending_attrs,
                        owner_type.clone(),
                        iface,
                        in_test_module || pending_has_cfg_test,
                    ) {
                        self.functions.push(func);
                    }
                    pending_attrs.clear();
                    pending_has_cfg_test = false;
                }
                _ => {
                    pending_attrs.clear();
                    pending_has_cfg_test = false;
                }
            }
        }
    }

    fn extract_function(
        &self,
        node: &TsNode<'a>,
        attrs: &[String],
        owner_type: Option<String>,
        interface_name: Option<TypeRef>,
        in_test_module: bool,
    ) -> Option<FunctionDecl> {
        let name = node.field("name")?.text().into_owned();
        let visibility = syntax::extract_visibility(node);
        let is_interface_impl = interface_name.is_some();
        let interface_name =
            interface_name.filter(|r| !matches!(r, TypeRef::Named(s) if s.is_empty()));
        let is_extern_abi = node.children().any(|c| {
            c.kind() == "function_modifiers" && c.children().any(|m| m.kind() == "extern_modifier")
        });

        let role = if syntax::has_test_attr(attrs) {
            FunctionRole::Test
        } else if in_test_module {
            FunctionRole::TestHelper
        } else if owner_type.is_none() && name == "main" {
            FunctionRole::Entrypoint
        } else {
            FunctionRole::Production
        };

        let scope = self.module_scope();
        let (self_receiver, mut params) = syntax::extract_function_params(node);
        for param in &mut params {
            if let Some(tr) = param.type_name.take() {
                param.type_name = Some(scope.normalize_type_ref(tr));
            }
        }
        let return_type = node
            .field("return_type")
            .and_then(|t| syntax::extract_base_type(&t).0)
            .map(|tr| scope.normalize_type_ref(tr));

        let body = BodyWalker::new(self.tree, scope).extract(node.field("body"), attrs);
        Some(
            body.into_function_decl(
                FunctionHeader {
                    name,
                    owner_type,
                    is_interface_impl,
                    interface_name,
                    self_receiver,
                    visibility,
                    explicit_visibility: syntax::has_explicit_visibility(node),
                    export_binding: ExportBinding::Standard,
                    is_lifecycle: false,
                    role,
                    params,
                    return_type,
                },
                self.tree.node_span(node),
            )
            .with_extern_abi(is_extern_abi),
        )
    }
}

fn token_tree_declares_surface(node: &TsNode<'_>) -> bool {
    let kind = node.kind();
    if is_comment_kind(kind.as_ref())
        || matches!(
            kind.as_ref(),
            "string_literal" | "raw_string_literal" | "char_literal"
        )
    {
        return false;
    }
    if node.is_leaf() {
        return matches!(node.text().as_ref(), "mod" | "use");
    }
    node.children().any(|c| token_tree_declares_surface(&c))
}
