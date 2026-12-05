use super::body::SwiftBodyWalker;
use super::index::SwiftTypeIndex;
use super::{SwiftConventions, SwiftNode, args, expr, syntax};
use crate::ast::item::{
    ExportBinding, FunctionDecl, FunctionRole, MemberKind, ParamAccess, ParamDecl, TypeKind,
    TypeRef, Visibility,
};
use crate::ast::{FileRole, SyntaxTree};
use crate::lang::common::FunctionHeader;

#[derive(Clone, Copy)]
pub(super) struct MemberContext<'a> {
    pub(super) owner_name: &'a str,
    pub(super) owner_kind: Option<TypeKind>,
    pub(super) is_interface_impl: bool,
    pub(super) default_vis: Visibility,
    pub(super) in_test_context: bool,
    pub(super) has_main_attr: bool,
    pub(super) constrained_types: &'a [TypeRef],
}

/// Pass-2 construction of Swift [`FunctionDecl`] items backed by a [`SwiftTypeIndex`].
pub(super) struct SwiftMemberBuilder<'a, 'idx> {
    tree: &'a SyntaxTree,
    conventions: &'a SwiftConventions,
    index: &'idx SwiftTypeIndex<'a>,
}

impl<'a, 'idx> SwiftMemberBuilder<'a, 'idx> {
    pub(super) fn new(
        tree: &'a SyntaxTree,
        conventions: &'a SwiftConventions,
        index: &'idx SwiftTypeIndex<'a>,
    ) -> Self {
        Self {
            tree,
            conventions,
            index,
        }
    }

    pub(super) fn build_computed_property(
        &self,
        node: &SwiftNode<'a>,
        binding: &syntax::SwiftPropertyBinding<'a>,
        ctx: MemberContext<'_>,
        visibility: Visibility,
    ) -> Vec<FunctionDecl> {
        let Some(computed) = binding.computed_value.clone() else {
            return Vec::new();
        };
        let mut accessors = Vec::new();
        for child in computed.children() {
            match child.kind().as_ref() {
                "computed_getter" => {
                    if let Some(decl) = self.build_property_accessor(
                        node,
                        binding,
                        child,
                        ctx,
                        (visibility, false, Some(ParamAccess::SharedRef)),
                    ) {
                        accessors.push(decl.with_member_kind(MemberKind::PropertyAccessor));
                    }
                }
                "computed_setter" => {
                    if let Some(decl) = self.build_property_accessor(
                        node,
                        binding,
                        child,
                        ctx,
                        (visibility, false, Some(ParamAccess::MutableRef)),
                    ) {
                        accessors.push(decl.with_member_kind(MemberKind::PropertyAccessor));
                    }
                }
                _ => {}
            }
        }
        if accessors.is_empty()
            && let Some(decl) = self.build_property_accessor(
                node,
                binding,
                computed,
                ctx,
                (visibility, false, Some(ParamAccess::SharedRef)),
            )
        {
            accessors.push(decl.with_member_kind(MemberKind::PropertyAccessor));
        }
        accessors
    }

    pub(super) fn build_property_observer(
        &self,
        node: &SwiftNode<'a>,
        binding: &syntax::SwiftPropertyBinding<'a>,
        ctx: MemberContext<'_>,
        visibility: Visibility,
        is_static: bool,
    ) -> Option<FunctionDecl> {
        let observer = binding.observer_block.clone()?;
        let self_recv = (!is_static).then_some(ParamAccess::MutableRef);
        self.build_property_accessor(
            node,
            binding,
            observer,
            ctx,
            (visibility, is_static, self_recv),
        )
    }

    fn build_property_accessor(
        &self,
        node: &SwiftNode<'a>,
        binding: &syntax::SwiftPropertyBinding<'a>,
        body_node: SwiftNode<'a>,
        ctx: MemberContext<'_>,
        access: (Visibility, bool, Option<ParamAccess>),
    ) -> Option<FunctionDecl> {
        let (visibility, is_static, self_receiver) = access;
        let name = expr::extract_pattern_name(&binding.pattern)?;
        let prop_type = binding
            .type_annotation
            .as_ref()
            .and_then(|t| syntax::extract_type_ref(t, &self.conventions.transparent_type_wrappers));
        let body = SwiftBodyWalker::new(
            self.tree,
            self.index
                .body_context(Some(ctx.owner_name), is_static, &[]),
        )
        .extract(Some(body_node));
        let decl = body
            .into_function_decl(
                FunctionHeader {
                    name,
                    owner_type: Some(ctx.owner_name.to_string()),
                    is_interface_impl: ctx.is_interface_impl,
                    interface_name: None,
                    self_receiver,
                    visibility,
                    explicit_visibility: syntax::extract_visibility_explicit(node, ctx.default_vis)
                        .1,
                    export_binding: ExportBinding::Standard,
                    is_lifecycle: false,
                    role: member_role(ctx.in_test_context),
                    params: Vec::new(),
                    return_type: prop_type,
                },
                self.tree.node_span(node),
            )
            .with_extension_constrained_types(ctx.constrained_types.to_vec());
        Some(decl)
    }

    pub(super) fn build_subscript(
        &self,
        node: &SwiftNode<'a>,
        ctx: MemberContext<'_>,
    ) -> FunctionDecl {
        let is_static = syntax::is_static_or_class_member(node);
        let params = args::extract_parameters(node, &self.conventions.transparent_type_wrappers);
        let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let return_type = syntax::return_type_node(node).and_then(|t| {
            syntax::extract_type_ref(&t, &self.conventions.transparent_type_wrappers)
        });
        let body_node = subscript_body_node(node);
        let has_setter = body_node
            .as_ref()
            .is_some_and(|b| b.children().any(|c| c.kind() == "computed_setter"));
        let self_receiver = if is_static {
            None
        } else if has_setter || ctx.owner_kind == Some(TypeKind::Class) {
            Some(ParamAccess::MutableRef)
        } else {
            Some(ParamAccess::SharedRef)
        };
        let body = SwiftBodyWalker::new(
            self.tree,
            self.index
                .body_context(Some(ctx.owner_name), is_static, &param_names),
        )
        .extract(body_node);
        body.into_function_decl(
            FunctionHeader {
                name: String::from("subscript"),
                owner_type: Some(ctx.owner_name.to_string()),
                is_interface_impl: ctx.is_interface_impl,
                interface_name: None,
                self_receiver,
                visibility: syntax::extract_visibility(node, ctx.default_vis),
                explicit_visibility: syntax::extract_visibility_explicit(node, ctx.default_vis).1,
                export_binding: ExportBinding::Standard,
                is_lifecycle: false,
                role: member_role(ctx.in_test_context),
                params,
                return_type,
            },
            self.tree.node_span(node),
        )
        .with_extension_constrained_types(ctx.constrained_types.to_vec())
    }

    pub(super) fn build_method(
        &self,
        node: &SwiftNode<'a>,
        ctx: MemberContext<'_>,
    ) -> Option<FunctionDecl> {
        let name = node.field("name")?.text().into_owned();
        let is_static = syntax::is_static_or_class_member(node);
        let self_receiver = if is_static {
            None
        } else if syntax::is_mutating(node) || ctx.owner_kind == Some(TypeKind::Class) {
            Some(ParamAccess::MutableRef)
        } else {
            Some(ParamAccess::SharedRef)
        };
        let return_type = syntax::return_type_node(node).and_then(|t| {
            syntax::extract_type_ref(&t, &self.conventions.transparent_type_wrappers)
        });
        let params = args::extract_parameters(node, &self.conventions.transparent_type_wrappers);
        let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let role = if syntax::has_any_attribute(node, &self.conventions.test_method_attributes) {
            FunctionRole::Test
        } else if ctx.in_test_context {
            FunctionRole::TestHelper
        } else if ctx.has_main_attr && is_static && name == "main" {
            FunctionRole::Entrypoint
        } else {
            FunctionRole::Production
        };

        let body = SwiftBodyWalker::new(
            self.tree,
            self.index
                .body_context(Some(ctx.owner_name), is_static, &param_names),
        )
        .extract(node.field("body"));

        let member_kind = if is_static
            && !name.is_empty()
            && !name.chars().any(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            MemberKind::StaticOperator
        } else {
            MemberKind::Regular
        };
        let decl = body
            .into_function_decl(
                FunctionHeader {
                    name,
                    owner_type: Some(ctx.owner_name.to_string()),
                    is_interface_impl: ctx.is_interface_impl,
                    interface_name: None,
                    self_receiver,
                    visibility: syntax::extract_visibility(node, ctx.default_vis),
                    explicit_visibility: syntax::extract_visibility_explicit(node, ctx.default_vis)
                        .1,
                    export_binding: ExportBinding::Standard,
                    is_lifecycle: false,
                    role,
                    params,
                    return_type,
                },
                self.tree.node_span(node),
            )
            .with_member_kind(member_kind)
            .with_extension_constrained_types(ctx.constrained_types.to_vec());
        Some(decl)
    }

    pub(super) fn build_lifecycle_method(
        &self,
        node: &SwiftNode<'a>,
        ctx: MemberContext<'_>,
        is_init: bool,
    ) -> FunctionDecl {
        let (name, self_receiver, visibility, params, return_type) = if is_init {
            (
                String::from("init"),
                None,
                syntax::extract_visibility(node, ctx.default_vis),
                args::extract_parameters(node, &self.conventions.transparent_type_wrappers),
                Some(TypeRef::SelfType),
            )
        } else {
            (
                String::from("deinit"),
                Some(ParamAccess::MutableRef),
                ctx.default_vis,
                Vec::new(),
                None,
            )
        };
        let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let body = SwiftBodyWalker::new(
            self.tree,
            self.index
                .body_context(Some(ctx.owner_name), false, &param_names),
        )
        .extract(node.field("body"));

        body.into_function_decl(
            FunctionHeader {
                name,
                owner_type: Some(ctx.owner_name.to_string()),
                is_interface_impl: ctx.is_interface_impl,
                interface_name: None,
                self_receiver,
                visibility,
                explicit_visibility: is_init
                    && syntax::extract_visibility_explicit(node, ctx.default_vis).1,
                export_binding: ExportBinding::Standard,
                is_lifecycle: true,
                role: member_role(ctx.in_test_context),
                params,
                return_type,
            },
            self.tree.node_span(node),
        )
    }

    pub(super) fn build_test_function(
        &self,
        member: &SwiftNode<'a>,
        allow_xctest_prefix: bool,
        param_names: &mut Vec<String>,
    ) -> Option<FunctionDecl> {
        let name = member.field("name")?.text().into_owned();
        let prefix = self.conventions.xctest_method_prefix.as_str();
        let params = args::extract_parameters(member, &self.conventions.transparent_type_wrappers);
        param_names.clear();
        param_names.extend(params.iter().map(|p| p.name.clone()));
        let is_static = syntax::is_static_or_class_member(member);
        let is_test = syntax::has_any_attribute(member, &self.conventions.test_method_attributes)
            || (allow_xctest_prefix
                && !is_static
                && params.is_empty()
                && syntax::is_void_return_type(member)
                && !prefix.is_empty()
                && name.starts_with(prefix)
                && name.len() > prefix.len());
        let role = if is_test {
            FunctionRole::Test
        } else {
            FunctionRole::TestHelper
        };
        let return_type = syntax::return_type_node(member).and_then(|t| {
            syntax::extract_type_ref(&t, &self.conventions.transparent_type_wrappers)
        });
        let extracted =
            SwiftBodyWalker::new(self.tree, self.index.body_context(None, false, param_names))
                .extract(member.field("body"));
        Some(extracted.into_function_decl(
            FunctionHeader {
                name,
                owner_type: None,
                is_interface_impl: false,
                interface_name: None,
                self_receiver: None,
                visibility: Visibility::Private,
                explicit_visibility: false,
                export_binding: ExportBinding::Standard,
                is_lifecycle: false,
                role,
                params,
                return_type,
            },
            self.tree.node_span(member),
        ))
    }

    pub(super) fn build_test_helper_body(
        &self,
        span_node: &SwiftNode<'a>,
        name: String,
        params: Vec<ParamDecl>,
        body_node: Option<SwiftNode<'a>>,
    ) -> FunctionDecl {
        let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let body = SwiftBodyWalker::new(
            self.tree,
            self.index.body_context(None, false, &param_names),
        )
        .extract(body_node);
        body.into_function_decl(
            FunctionHeader {
                name,
                owner_type: None,
                is_interface_impl: false,
                interface_name: None,
                self_receiver: None,
                visibility: Visibility::Private,
                explicit_visibility: false,
                export_binding: ExportBinding::Standard,
                is_lifecycle: false,
                role: FunctionRole::TestHelper,
                params,
                return_type: None,
            },
            self.tree.node_span(span_node),
        )
    }

    pub(super) fn build_free_function(
        &self,
        node: &SwiftNode<'a>,
        in_test_context: bool,
        file_role: FileRole,
    ) -> Option<FunctionDecl> {
        let name = node.field("name")?.text().into_owned();
        let params = args::extract_parameters(node, &self.conventions.transparent_type_wrappers);
        let param_names: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let return_type = syntax::return_type_node(node).and_then(|t| {
            syntax::extract_type_ref(&t, &self.conventions.transparent_type_wrappers)
        });
        let role = if syntax::has_any_attribute(node, &self.conventions.test_method_attributes) {
            FunctionRole::Test
        } else if in_test_context {
            FunctionRole::TestHelper
        } else if file_role == FileRole::BinaryEntrypoint && name == "main" {
            FunctionRole::Entrypoint
        } else {
            FunctionRole::Production
        };
        let (visibility, explicit_visibility) =
            syntax::extract_visibility_explicit(node, Visibility::Internal);
        let body = SwiftBodyWalker::new(
            self.tree,
            self.index.body_context(None, false, &param_names),
        )
        .extract(node.field("body"));
        Some(
            body.into_function_decl(
                FunctionHeader {
                    name,
                    owner_type: None,
                    is_interface_impl: false,
                    interface_name: None,
                    self_receiver: None,
                    visibility,
                    explicit_visibility,
                    export_binding: ExportBinding::Standard,
                    is_lifecycle: false,
                    role,
                    params,
                    return_type,
                },
                self.tree.node_span(node),
            )
            .with_extern_abi(syntax::has_attribute(node, "_cdecl")),
        )
    }
}

pub(super) fn subscript_body_node<'a>(node: &SwiftNode<'a>) -> Option<SwiftNode<'a>> {
    node.field("body").or_else(|| {
        node.children()
            .find(|c| matches!(c.kind().as_ref(), "computed_property" | "statements"))
    })
}

fn member_role(in_test_context: bool) -> FunctionRole {
    if in_test_context {
        FunctionRole::TestHelper
    } else {
        FunctionRole::Production
    }
}
