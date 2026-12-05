use super::SwiftNode;
use super::expr::{self, SwiftBodyContext};
use super::syntax;
use super::{args, behavior};
use crate::ast::SyntaxTree;
use crate::ast::item::{CallArg, CallKind, CallReceiver, CallSite, TypeRef};
use crate::diagnostic::Span;
use crate::lang::common::BodyAccumulator;
use std::collections::HashSet;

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
        let args = args::extract_call_args(call_node);
        match kind.as_ref() {
            "simple_identifier" => self.record_simple_call(&callee, args, span),
            "navigation_expression" => {
                if let Some(member) = syntax::extract_navigation_member(&callee)
                    && let Some(raw_target) = callee.field("target")
                {
                    self.record_navigation_call(&raw_target, member, args, span);
                }
            }
            _ => {}
        }
    }

    fn record_simple_call(
        &mut self,
        ident: &SwiftNode<'a>,
        args: Option<Vec<CallArg>>,
        span: Span,
    ) {
        let name = ident.text().into_owned();
        if behavior::is_swift_assertion_name(&name) {
            self.acc.push_call(CallSite {
                kind: CallKind::Free,
                callee: name,
                receiver: None,
                arg_receivers: Vec::new(),
                args,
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
            self.acc.set_last_call_args(args);
        } else if syntax::is_uppercase_ident(&name) {
            self.acc.record_scoped_type_call(
                CallReceiver::Named(name.clone()),
                Some(TypeRef::Named(name)),
                String::from("init"),
                Vec::new(),
                span,
            );
            self.acc.set_last_call_args(args);
        } else if let Some(receiver) = self
            .ctx
            .implicit_self_call_receiver(self.shadowed, name.as_str())
        {
            self.acc.push_call(CallSite {
                kind: CallKind::Method,
                callee: name,
                receiver: Some(receiver),
                arg_receivers: Vec::new(),
                args,
                is_assertion: false,
                span,
            });
        } else {
            self.acc.push_call(CallSite {
                kind: CallKind::Free,
                callee: name,
                receiver: None,
                arg_receivers: Vec::new(),
                args,
                is_assertion: false,
                span,
            });
        }
    }

    fn record_type_member_call(
        &mut self,
        prefix: String,
        member: String,
        args: Option<Vec<CallArg>>,
        span: Span,
    ) {
        if behavior::is_swift_scoped_assertion(&prefix, &member) {
            self.acc.push_call(CallSite {
                kind: CallKind::Scoped,
                callee: member,
                receiver: Some(CallReceiver::Named(prefix)),
                arg_receivers: Vec::new(),
                args,
                is_assertion: true,
                span,
            });
            return;
        }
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
        self.acc.set_last_call_args(args);
    }

    fn record_navigation_call(
        &mut self,
        raw_target: &SwiftNode<'a>,
        member: String,
        args: Option<Vec<CallArg>>,
        span: Span,
    ) {
        let mut target = expr::unwrap_transparent_callee(raw_target);
        while target.kind() == "as_expression"
            && target
                .field("type")
                .and_then(|t| syntax::extract_type_ref(&t, self.ctx.transparent_wrappers()))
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
                    self.acc.set_last_call_args(args);
                    return;
                }
                if syntax::is_uppercase_ident(&obj_name) {
                    self.record_type_member_call(obj_name, member, args, span);
                    return;
                }
                self.ctx.named_call_receiver(self.shadowed, obj_name)
            }
            "navigation_expression" => {
                if let Some(qualified) = expr::extract_qualified_type_path(&target) {
                    self.record_type_member_call(qualified, member, args, span);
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
            args,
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
                if self.ctx.is_implicit_self_property(self.shadowed, &root) {
                    fields.push(root);
                    CallReceiver::SelfInstance
                } else {
                    CallReceiver::Named(root)
                }
            }
            _ => match self
                .ctx
                .infer_expr_origin(&cur, self.shadowed)
                .into_call_receiver()
            {
                Some(recv) => recv,
                None => return CallReceiver::Named(target.text().into_owned()),
            },
        };
        fields.reverse();
        CallReceiver::field_path(base, fields)
    }

    fn fallback_receiver(&self, node: &SwiftNode<'a>) -> CallReceiver {
        self.ctx
            .infer_expr_origin(node, self.shadowed)
            .into_call_receiver()
            .unwrap_or_else(|| CallReceiver::Named(node.text().into_owned()))
    }
}
