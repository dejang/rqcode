use super::index::{SwiftTypeIndex, qualify_name};
use super::members::{MemberContext, SwiftMemberBuilder, subscript_body_node};
use super::{SwiftConventions, SwiftNode, args, coupling, expr, syntax};
use crate::ast::item::{
    ConditionalGuard, ExportBinding, ExportDecl, FieldDecl, FunctionDecl, ImportDecl,
    InterfaceImpl, SubclassPolicy, TypeDecl, TypeKind, TypeShape, Visibility,
};
use crate::ast::{BarrelKind, FileAst, FileRole, ModulePath, SyntaxTree};

#[derive(Clone, Copy)]
struct TypeDeclCtx<'b> {
    parent_path: Option<&'b str>,
    default_vis: Visibility,
    in_test_context: bool,
    guard: ConditionalGuard,
}

#[derive(Default)]
struct ExtractedItems {
    has_opaque_surface: bool,
    imports: Vec<ImportDecl>,
    exports: Vec<ExportDecl>,
    types: Vec<TypeDecl>,
    interface_impls: Vec<InterfaceImpl>,
    functions: Vec<FunctionDecl>,
    top_level_idents: Vec<String>,
}

pub(super) struct SwiftExtractor<'a> {
    tree: &'a SyntaxTree,
    module_path: ModulePath,
    file_role: FileRole,
    conventions: &'a SwiftConventions,
    index: SwiftTypeIndex<'a>,
    out: ExtractedItems,
}

impl<'a> SwiftExtractor<'a> {
    pub(super) fn new(
        tree: &'a SyntaxTree,
        module_path: ModulePath,
        file_role: FileRole,
        conventions: &'a SwiftConventions,
    ) -> Self {
        Self {
            tree,
            module_path,
            file_role,
            conventions,
            index: SwiftTypeIndex::new(conventions),
            out: ExtractedItems::default(),
        }
    }

    fn members(&self) -> SwiftMemberBuilder<'a, '_> {
        SwiftMemberBuilder::new(self.tree, self.conventions, &self.index)
    }

    pub(super) fn extract_file(mut self) -> FileAst {
        let in_test_file = self.file_role.is_test_file();
        let root = self.tree.root();

        for child in root.children() {
            match child.kind().as_ref() {
                "import_declaration" => {
                    if let Some(parsed) =
                        syntax::parse_import_declaration(&child, self.tree, in_test_file)
                    {
                        self.out.imports.push(parsed.import);
                        if let Some(reexport) = parsed.reexport {
                            self.out.exports.push(reexport);
                        }
                    }
                }
                "class_declaration" => self.index.index_type_members(&child, None, in_test_file),
                "protocol_declaration" => self.index.index_protocol_members(&child, None),
                _ => {}
            }
        }

        let mut debug_guards = coupling::DebugGuardStack::default();
        for child in root.children() {
            if debug_guards.update(&child) {
                continue;
            }
            if child.kind() != "import_declaration" {
                let guard = debug_guards.current(ConditionalGuard::None);
                self.walk_top_level(&child, in_test_file, guard);
            }
        }

        self.out.top_level_idents.sort_unstable();
        self.out.top_level_idents.dedup();

        let implicit_scope_root = (!self.file_role.is_test_file())
            .then(|| {
                self.module_path
                    .segments()
                    .first()
                    .map(|s| ModulePath::new(vec![s.clone()]))
            })
            .flatten();

        FileAst {
            path: self.tree.path().to_path_buf(),
            relative_path: self.tree.relative_path().to_path_buf(),
            module_path: self.module_path,
            implicit_scope_root,
            language: self.tree.semantic_language_id(),
            member_separator: self.tree.language().member_separator(),
            role: self.file_role,
            barrel_kind: BarrelKind::None,
            has_opaque_surface: self.out.has_opaque_surface,
            module_decls: Vec::new(),
            imports: self.out.imports,
            exports: self.out.exports,
            types: self.out.types,
            interface_impls: self.out.interface_impls,
            functions: self.out.functions,
            top_level_idents: self.out.top_level_idents,
            test_hooks: Vec::new(),
            module_mocks: Vec::new(),
            suppressions: self.tree.extract_suppressions(),
        }
    }

    fn walk_top_level(
        &mut self,
        node: &SwiftNode<'a>,
        in_test_context: bool,
        guard: ConditionalGuard,
    ) {
        let decl_ctx = TypeDeclCtx {
            parent_path: None,
            default_vis: Visibility::Internal,
            in_test_context,
            guard,
        };
        match node.kind().as_ref() {
            "class_declaration" => self.extract_class_like(node, decl_ctx),
            "protocol_declaration" => self.extract_protocol(node, decl_ctx),
            "function_declaration" => {
                if let Some(func) = self.members().build_free_function(
                    node,
                    in_test_context,
                    self.file_role,
                ) {
                    self.out.functions.push(func.with_conditional_guard(guard));
                }
            }
            "property_declaration" if !in_test_context => self.collect_property_expr_idents(node),
            "macro_invocation" if !in_test_context => {
                let is_diag = node
                    .children()
                    .find(|c| c.kind() == "simple_identifier")
                    .is_some_and(|id| matches!(id.text().trim(), "warning" | "error"));
                if !is_diag {
                    self.out.has_opaque_surface = true;
                }
                syntax::collect_leaf_idents(node, &mut self.out.top_level_idents);
            }
            "comment" | "multiline_comment" | "typealias_declaration" | "property_declaration" => {}
            _ if !in_test_context => {
                syntax::collect_leaf_idents(node, &mut self.out.top_level_idents);
            }
            _ => {}
        }
    }

    fn extract_class_like(&mut self, node: &SwiftNode<'a>, ctx: TypeDeclCtx<'_>) {
        let Some(kind_node) = node.field("declaration_kind") else {
            return;
        };
        let kind = match kind_node.text().as_ref() {
            "extension" => {
                self.extract_extension(node, ctx.in_test_context, ctx.guard);
                return;
            }
            "struct" => TypeKind::Struct,
            "class" | "actor" => TypeKind::Class,
            "enum" => TypeKind::Enum,
            _ => return,
        };
        self.extract_nominal_type(node, kind, ctx);
    }

    fn extract_nominal_type(
        &mut self,
        node: &SwiftNode<'a>,
        kind: TypeKind,
        decl: TypeDeclCtx<'_>,
    ) {
        let Some(raw_name) = node.field("name").map(|n| n.text().into_owned()) else {
            return;
        };
        let name = qualify_name(decl.parent_path, &raw_name);
        let body = node.field("body");
        if let Some(allow_prefix) = self.index.classify_test_container(
            node,
            &name,
            kind == TypeKind::Class,
            decl.in_test_context,
        ) {
            if let Some(body_node) = body {
                self.extract_test_container_members(&body_node, &name, allow_prefix);
            }
            return;
        }

        let mut annotations = Vec::new();
        syntax::collect_attributes(node, &mut annotations);
        let has_implicit_field_readers = syntax::inherits_any(
            node,
            &[
                String::from("Codable"),
                String::from("Encodable"),
                String::from("Decodable"),
                String::from("Equatable"),
                String::from("Hashable"),
            ],
        );
        let (visibility, _) = syntax::extract_visibility_explicit(node, decl.default_vis);
        if !decl.in_test_context
            && annotations.iter().any(|a| {
                matches!(
                    a.as_str(),
                    "main" | "UIApplicationMain" | "NSApplicationMain"
                )
            })
        {
            self.file_role = FileRole::BinaryEntrypoint;
        }
        let member_default_vis = if visibility == Visibility::Private {
            Visibility::Private
        } else {
            Visibility::Internal
        };
        let ctx = MemberContext {
            owner_name: &name,
            owner_kind: Some(kind),
            is_interface_impl: false,
            default_vis: member_default_vis,
            in_test_context: decl.in_test_context,
            has_main_attr: annotations.iter().any(|a| a == "main"),
            constrained_types: &[],
        };

        let mut fields = Vec::new();
        let has_enum_cases = kind == TypeKind::Enum
            && body
                .as_ref()
                .is_some_and(|b| b.children().any(|c| c.kind() == "enum_entry"));
        if let Some(body_node) = body {
            self.extract_body_members(&body_node, ctx, decl.guard, Some(&mut fields));
        }

        let (base_types, custom_impls) =
            coupling::extract_inheritance(node, &name, decl.in_test_context, false, self.tree);
        self.out.interface_impls.extend(custom_impls);
        let subclass_policy = if kind == TypeKind::Class {
            coupling::extract_subclass_policy(node)
        } else {
            SubclassPolicy::Closed
        };
        let shape = if kind == TypeKind::Enum && !has_enum_cases && fields.is_empty() {
            TypeShape::UninhabitedNamespace
        } else {
            TypeShape::Standard
        };
        self.out.types.push(TypeDecl {
            name,
            kind,
            visibility,
            in_test_module: decl.in_test_context,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers,
            is_immutable_record: false,
            shape,
            subclass_policy,
            base_types,
            fields,
            annotations,
            span: self.tree.node_span(node),
        });
    }

    fn extract_extension(
        &mut self,
        node: &SwiftNode<'a>,
        in_test_context: bool,
        guard: ConditionalGuard,
    ) {
        let Some(owner_name) = syntax::extract_extension_target_name(node) else {
            return;
        };
        if let Some(allow_prefix) = self
            .index
            .test_container_prefix(&owner_name, in_test_context)
        {
            if let Some(body_node) = node.field("body") {
                self.extract_test_container_members(&body_node, &owner_name, allow_prefix);
            }
            return;
        }
        let (_, ext_impls) =
            coupling::extract_inheritance(node, &owner_name, in_test_context, true, self.tree);
        self.out.interface_impls.extend(ext_impls);
        let constrained_types = syntax::extract_extension_constrained_types(node);
        let ctx = MemberContext {
            owner_name: &owner_name,
            owner_kind: None,
            is_interface_impl: syntax::has_inheritance_specifier(node),
            default_vis: syntax::extract_visibility(node, Visibility::Internal),
            in_test_context,
            has_main_attr: false,
            constrained_types: &constrained_types,
        };
        if let Some(body_node) = node.field("body") {
            self.extract_body_members(&body_node, ctx, guard, None);
        }
    }

    fn extract_body_members(
        &mut self,
        body: &SwiftNode<'a>,
        ctx: MemberContext<'_>,
        inherited_guard: ConditionalGuard,
        mut owner_fields: Option<&mut Vec<FieldDecl>>,
    ) {
        let mut debug_guards = coupling::DebugGuardStack::default();
        for member in body.children() {
            if debug_guards.update(&member) {
                continue;
            }
            let guard = debug_guards.current(inherited_guard);
            let nested_ctx = TypeDeclCtx {
                parent_path: Some(ctx.owner_name),
                default_vis: ctx.default_vis,
                in_test_context: ctx.in_test_context,
                guard,
            };
            match member.kind().as_ref() {
                "property_declaration" => {
                    self.extract_member_property(&member, ctx, guard, owner_fields.as_deref_mut());
                }
                "function_declaration" => {
                    if let Some(func) = self.members().build_method(&member, ctx) {
                        self.out.functions.push(func.with_conditional_guard(guard));
                    }
                }
                "init_declaration" | "deinit_declaration" => {
                    let is_init = member.kind() == "init_declaration";
                    let func = self
                        .members()
                        .build_lifecycle_method(&member, ctx, is_init)
                        .with_conditional_guard(guard);
                    self.out.functions.push(func);
                }
                "subscript_declaration" => {
                    let func = self
                        .members()
                        .build_subscript(&member, ctx)
                        .with_conditional_guard(guard);
                    self.out.functions.push(func);
                }
                "class_declaration" => self.extract_class_like(&member, nested_ctx),
                "protocol_declaration" => self.extract_protocol(&member, nested_ctx),
                _ => {}
            }
        }
    }

    fn extract_member_property(
        &mut self,
        node: &SwiftNode<'a>,
        ctx: MemberContext<'_>,
        guard: ConditionalGuard,
        mut owner_fields: Option<&mut Vec<FieldDecl>>,
    ) {
        let is_static = syntax::is_static_or_class_member(node);
        let (visibility, explicit_visibility) =
            syntax::extract_visibility_explicit(node, ctx.default_vis);

        for binding in syntax::extract_property_bindings(node) {
            if let Some(computed) = &binding.computed_value {
                if is_static {
                    if !ctx.in_test_context {
                        syntax::collect_leaf_idents(computed, &mut self.out.top_level_idents);
                    }
                } else {
                    for func in self
                        .members()
                        .build_computed_property(node, &binding, ctx, visibility)
                    {
                        self.out.functions.push(func.with_conditional_guard(guard));
                    }
                }
                continue;
            }

            if binding.observer_block.is_some()
                && let Some(func) = self
                    .members()
                    .build_property_observer(node, &binding, ctx, visibility, is_static)
            {
                self.out.functions.push(func.with_conditional_guard(guard));
            }

            if !ctx.in_test_context
                && let Some(val) = binding.value
            {
                syntax::collect_leaf_idents(&val, &mut self.out.top_level_idents);
            }
            if !is_static
                && let Some(fields) = owner_fields.as_deref_mut()
                && let Some(field_name) = expr::extract_pattern_name(&binding.pattern)
            {
                let prop_type = binding.type_annotation.as_ref().and_then(|t| {
                    syntax::extract_type_ref(t, &self.conventions.transparent_type_wrappers)
                });
                fields.push(FieldDecl {
                    name: field_name,
                    type_name: prop_type,
                    visibility,
                    explicit_visibility,
                    is_mut_ref: false,
                    conditional_guard: guard,
                    span: self.tree.node_span(&binding.pattern),
                });
            }
        }
    }

    fn extract_test_container_members(
        &mut self,
        body: &SwiftNode<'a>,
        container_name: &str,
        allow_xctest_prefix: bool,
    ) {
        let mut param_names = Vec::new();
        let nested_ctx = TypeDeclCtx {
            parent_path: Some(container_name),
            default_vis: Visibility::Private,
            in_test_context: true,
            guard: ConditionalGuard::None,
        };
        for member in body.children() {
            match member.kind().as_ref() {
                "function_declaration" => {
                    if let Some(func) = self.members().build_test_function(
                        &member,
                        allow_xctest_prefix,
                        &mut param_names,
                    ) {
                        self.out
                            .functions
                            .push(func.with_test_container(container_name.to_string()));
                    }
                }
                "init_declaration" | "deinit_declaration" | "subscript_declaration" => {
                    let (name, params, body_node) = match member.kind().as_ref() {
                        "init_declaration" => (
                            String::from("init"),
                            args::extract_parameters(
                                &member,
                                &self.conventions.transparent_type_wrappers,
                            ),
                            member.field("body"),
                        ),
                        "deinit_declaration" => {
                            (String::from("deinit"), Vec::new(), member.field("body"))
                        }
                        _ => (
                            String::from("subscript"),
                            args::extract_parameters(
                                &member,
                                &self.conventions.transparent_type_wrappers,
                            ),
                            subscript_body_node(&member),
                        ),
                    };
                    let func = self
                        .members()
                        .build_test_helper_body(&member, name, params, body_node);
                    self.out.functions.push(func);
                }
                "property_declaration" => {
                    for binding in syntax::extract_property_bindings(&member) {
                        let name = expr::extract_pattern_name(&binding.pattern)
                            .unwrap_or_else(|| String::from("_"));
                        for body_node in [
                            binding.value,
                            binding.computed_value,
                            binding.observer_block,
                        ]
                        .into_iter()
                        .flatten()
                        {
                            self.out
                                .functions
                                .push(self.members().build_test_helper_body(
                                    &member,
                                    name.clone(),
                                    Vec::new(),
                                    Some(body_node),
                                ));
                        }
                    }
                }
                "class_declaration" => self.extract_class_like(&member, nested_ctx),
                "protocol_declaration" => self.extract_protocol(&member, nested_ctx),
                _ => {}
            }
        }
    }

    fn extract_protocol(&mut self, node: &SwiftNode<'a>, decl: TypeDeclCtx<'_>) {
        let Some(raw_name) = node.field("name").map(|n| n.text().into_owned()) else {
            return;
        };
        let name = qualify_name(decl.parent_path, &raw_name);
        let mut annotations = Vec::new();
        syntax::collect_attributes(node, &mut annotations);
        let (visibility, _) = syntax::extract_visibility_explicit(node, decl.default_vis);

        let fields = node
            .field("body")
            .map(|body| {
                body.children()
                    .filter(|m| m.kind() == "protocol_property_declaration")
                    .filter_map(|m| {
                        let field_name = expr::extract_pattern_name(&m.field("name")?)?;
                        let prop_type = m
                            .children()
                            .find(|c| c.kind() == "type_annotation")
                            .and_then(|t| {
                                syntax::extract_type_ref(
                                    &t,
                                    &self.conventions.transparent_type_wrappers,
                                )
                            });
                        Some(FieldDecl {
                            name: field_name,
                            type_name: prop_type,
                            visibility,
                            explicit_visibility: false,
                            is_mut_ref: false,
                            conditional_guard: ConditionalGuard::None,
                            span: self.tree.node_span(&m),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let (base_types, _) =
            coupling::extract_inheritance(node, &name, decl.in_test_context, false, self.tree);
        self.out.types.push(TypeDecl {
            name,
            kind: TypeKind::Interface,
            visibility,
            in_test_module: decl.in_test_context,
            export_binding: ExportBinding::Standard,
            has_implicit_field_readers: false,
            is_immutable_record: false,
            shape: TypeShape::Standard,
            subclass_policy: SubclassPolicy::Closed,
            base_types,
            fields,
            annotations,
            span: self.tree.node_span(node),
        });
    }

    fn collect_property_expr_idents(&mut self, prop: &SwiftNode<'a>) {
        for binding in syntax::extract_property_bindings(prop) {
            for expr_node in [
                binding.value,
                binding.computed_value,
                binding.observer_block,
            ]
            .into_iter()
            .flatten()
            {
                syntax::collect_leaf_idents(&expr_node, &mut self.out.top_level_idents);
            }
        }
    }
}
