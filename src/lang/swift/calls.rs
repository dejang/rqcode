use super::SwiftNode;
use super::behavior;
use super::expr;
use super::syntax;
use crate::ast::SyntaxTree;
use crate::ast::item::{CallKind, CallReceiver, CallSite, TypeRef};
use crate::diagnostic::Span;
use crate::lang::common::BodyAccumulator;
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) struct SwiftBodyContext<'b> {
    pub(super) owner_methods: Option<&'b HashSet<String>>,
    pub(super) owner_properties: Option<&'b HashSet<String>>,
    pub(super) transparent_wrappers: &'b [String],
    pub(super) is_static_method: bool,
    pub(super) param_names: &'b [String],
}

pub(super) fn is_implicit_self_property(
    is_static_method: bool,
    owner_properties: Option<&HashSet<String>>,
    shadowed: &HashSet<String>,
    name: &str,
) -> bool {
    !is_static_method
        && owner_properties.is_some_and(|p| p.contains(name))
        && !shadowed.contains(name)
}

pub(super) struct SwiftCallRecorder<'a, 'b> {
    tree: &'a SyntaxTree,
    ctx: SwiftBodyContext<'b>,
    shadowed: &'b HashSet<String>,
    acc: &'b mut BodyAccumulator,
}

impl<'a, 'b> SwiftCallRecorder<'a, 'b> {
    pub(super) const fn new(
        tree: &'a SyntaxTree,
        ctx: SwiftBodyContext<'b>,
        shadowed: &'b HashSet<String>,
        acc: &'b mut BodyAccumulator,
    ) -> Self {
        Self {
            tree,
            ctx,
            shadowed,
            acc,
        }
    }

    pub(super) fn record_call(&mut self, call_node: &SwiftNode<'a>, raw_callee: &SwiftNode<'a>) {
        let callee = expr::unwrap_transparent_callee(raw_callee);
        let span = self.tree.node_span(call_node);
        let kind = callee.kind();
        if let Some(ty) = syntax::shorthand_collection_type(kind.as_ref()) {
            self.acc
                .push_constructed_type(TypeRef::Named(String::from(ty)));
            return;
        }
        match kind.as_ref() {
            "simple_identifier" => self.record_simple_call(&callee, span),
            "navigation_expression" => {
                if let Some(member) = syntax::extract_navigation_member(&callee)
                    && let Some(raw_target) = callee.field("target")
                {
                    self.record_navigation_call(&raw_target, member, span);
                }
            }
            _ => {}
        }
    }

    fn record_simple_call(&mut self, ident: &SwiftNode<'a>, span: Span) {
        let name = ident.text().into_owned();
        if behavior::is_swift_assertion_name(&name) {
            self.acc.push_call(CallSite {
                kind: CallKind::Free,
                callee: name,
                receiver: None,
                arg_receivers: Vec::new(),
                is_assertion: true,
                span,
            });
        } else if name == "Self" {
            self.acc.record_scoped_type_call(
                CallReceiver::SelfType,
                Some(TypeRef::SelfType),
                String::from("init"),
                Vec::new(),
                span,
            );
        } else if syntax::is_uppercase_ident(&name) {
            self.acc.record_scoped_type_call(
                CallReceiver::Named(name.clone()),
                Some(TypeRef::Named(name)),
                String::from("init"),
                Vec::new(),
                span,
            );
        } else if (!self.shadowed.contains(name.as_str())
            && self
                .ctx
                .owner_methods
                .is_some_and(|m| m.contains(name.as_str())))
            || is_implicit_self_property(
                self.ctx.is_static_method,
                self.ctx.owner_properties,
                self.shadowed,
                name.as_str(),
            )
        {
            let receiver = if self.ctx.is_static_method {
                CallReceiver::SelfType
            } else {
                CallReceiver::SelfInstance
            };
            self.acc.push_call(CallSite {
                kind: CallKind::Method,
                callee: name,
                receiver: Some(receiver),
                arg_receivers: Vec::new(),
                is_assertion: false,
                span,
            });
        } else {
            self.acc.push_call(CallSite {
                kind: CallKind::Free,
                callee: name,
                receiver: None,
                arg_receivers: Vec::new(),
                is_assertion: false,
                span,
            });
        }
    }

    fn record_type_member_call(&mut self, prefix: String, member: String, span: Span) {
        let (ty_name, callee) = if syntax::is_uppercase_ident(&member) {
            (format!("{prefix}::{member}"), String::from("init"))
        } else {
            (prefix, member)
        };
        self.acc.record_scoped_type_call(
            CallReceiver::Named(ty_name.clone()),
            Some(TypeRef::Named(ty_name)),
            callee,
            Vec::new(),
            span,
        );
    }

    fn record_navigation_call(&mut self, raw_target: &SwiftNode<'a>, member: String, span: Span) {
        let mut target = expr::unwrap_transparent_callee(raw_target);
        while target.kind() == "as_expression"
            && target
                .field("type")
                .and_then(|t| syntax::extract_type_ref(&t, self.ctx.transparent_wrappers))
                .is_none()
        {
            let Some(inner) = expr::unwrap_expr_child(&target) else {
                break;
            };
            target = expr::unwrap_transparent_callee(&inner);
        }

        let receiver = match target.kind().as_ref() {
            "key_path_expression" => return,
            "self_expression" => CallReceiver::SelfInstance,
            "simple_identifier" => {
                let obj_name = target.text().into_owned();
                if obj_name == "Self" {
                    self.acc.record_scoped_type_call(
                        CallReceiver::SelfType,
                        Some(TypeRef::SelfType),
                        member,
                        Vec::new(),
                        span,
                    );
                    return;
                }
                if syntax::is_uppercase_ident(&obj_name) {
                    self.record_type_member_call(obj_name, member, span);
                    return;
                }
                if is_implicit_self_property(
                    self.ctx.is_static_method,
                    self.ctx.owner_properties,
                    self.shadowed,
                    &obj_name,
                ) {
                    CallReceiver::field_path(CallReceiver::SelfInstance, vec![obj_name])
                } else {
                    CallReceiver::Named(obj_name)
                }
            }
            "navigation_expression" => {
                if let Some(qualified) = expr::extract_qualified_type_path(&target) {
                    self.record_type_member_call(qualified, member, span);
                    return;
                }
                self.extract_navigation_receiver(&target)
            }
            _ => self.fallback_receiver(&target),
        };
        self.acc.push_call(CallSite {
            kind: CallKind::Method,
            callee: member,
            receiver: Some(receiver),
            arg_receivers: Vec::new(),
            is_assertion: false,
            span,
        });
    }

    fn extract_navigation_receiver(&self, target: &SwiftNode<'a>) -> CallReceiver {
        let mut fields = Vec::new();
        let mut cur = target.clone();
        while cur.kind() == "navigation_expression" {
            let Some(field) = syntax::extract_navigation_member(&cur) else {
                fields.clear();
                break;
            };
            let Some(next) = cur.field("target") else {
                fields.clear();
                break;
            };
            fields.push(field);
            cur = expr::unwrap_transparent_callee(&next);
        }
        if fields.is_empty() {
            return CallReceiver::Named(target.text().into_owned());
        }
        let base = match cur.kind().as_ref() {
            "self_expression" => CallReceiver::SelfInstance,
            "simple_identifier" => {
                let root = cur.text().into_owned();
                if is_implicit_self_property(
                    self.ctx.is_static_method,
                    self.ctx.owner_properties,
                    self.shadowed,
                    &root,
                ) {
                    fields.push(root);
                    CallReceiver::SelfInstance
                } else {
                    CallReceiver::Named(root)
                }
            }
            _ => match expr::infer_expr_origin(&cur, self.ctx.transparent_wrappers).0 {
                Some(TypeRef::SelfType) => CallReceiver::SelfType,
                Some(TypeRef::Named(ty_name)) => CallReceiver::Named(ty_name),
                None => return CallReceiver::Named(target.text().into_owned()),
            },
        };
        fields.reverse();
        CallReceiver::field_path(base, fields)
    }

    fn fallback_receiver(&self, node: &SwiftNode<'a>) -> CallReceiver {
        match expr::infer_expr_origin(node, self.ctx.transparent_wrappers) {
            (Some(TypeRef::SelfType), _) => CallReceiver::SelfType,
            (Some(TypeRef::Named(ty_name)), _) => CallReceiver::Named(ty_name),
            _ => CallReceiver::Named(node.text().into_owned()),
        }
    }
}
