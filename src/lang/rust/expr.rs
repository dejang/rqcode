use super::TsNode;
use super::syntax;
use crate::ast::item::{CallKind, CallReceiver, TypeRef};
use crate::lang::common::ExprOrigin;

pub(super) fn is_same_module_prefix(prefix: &[String], inline_depth: usize) -> bool {
    (prefix.len() == 1 && prefix[0] == "self")
        || (!prefix.is_empty()
            && prefix.len() <= inline_depth
            && prefix.iter().all(|s| s == "super"))
}

pub(super) fn resolve_scoped_prefix(
    prefix: &[String],
    scope: &syntax::RustModuleScope<'_>,
) -> String {
    if matches!(prefix.first().map(String::as_str), Some("self" | "super"))
        && let Some(resolved) = scope.resolve_import_module(prefix)
    {
        return resolved.segments().join("::");
    }
    prefix.join("::")
}

pub(super) fn strip_turbofish(raw: &str) -> &str {
    raw.split("::<").next().unwrap_or(raw).trim()
}

pub(super) fn extract_expr_receiver(
    node: &TsNode<'_>,
    scope: &syntax::RustModuleScope<'_>,
) -> Option<CallReceiver> {
    match node.kind().as_ref() {
        "reference_expression" => node
            .field("value")
            .and_then(|v| extract_expr_receiver(&v, scope)),
        "parenthesized_expression" | "try_expression" | "await_expression" => node
            .children()
            .find(TsNode::is_named)
            .and_then(|c| extract_expr_receiver(&c, scope)),
        "self" => Some(CallReceiver::SelfInstance),
        "identifier" => Some(CallReceiver::Named(node.text().into_owned())),
        "field_expression" => {
            let mut fields = Vec::new();
            let mut cur = node.clone();
            while cur.kind() == "field_expression" {
                let field = cur.field("field")?;
                let val = cur.field("value")?;
                fields.push(field.text().into_owned());
                cur = val;
            }
            fields.reverse();
            let base = extract_expr_receiver(&cur, scope)?;
            Some(CallReceiver::field_path(base, fields))
        }
        _ => match infer_expr_origin(node, scope).into_type() {
            Some(TypeRef::SelfType) => Some(CallReceiver::SelfType),
            Some(TypeRef::Named(name)) => Some(CallReceiver::Named(name)),
            None => None,
        },
    }
}

pub(super) fn infer_expr_origin(
    node: &TsNode<'_>,
    scope: &syntax::RustModuleScope<'_>,
) -> ExprOrigin {
    match node.kind().as_ref() {
        "reference_expression" => node
            .field("value")
            .map_or_else(ExprOrigin::default, |v| infer_expr_origin(&v, scope)),
        "try_expression" | "parenthesized_expression" | "await_expression" => node
            .children()
            .find(TsNode::is_named)
            .map_or_else(ExprOrigin::default, |c| infer_expr_origin(&c, scope)),
        "identifier" => {
            let text = node.text();
            if text.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                ExprOrigin::of_type(Some(syntax::rust_type_ref(text.into_owned())))
            } else {
                ExprOrigin::default()
            }
        }
        "scoped_identifier" => {
            if let Some((prefix, name)) = syntax::split_scoped_path(node)
                && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            {
                let resolved = resolve_scoped_prefix(&prefix, scope);
                let full = if resolved.is_empty() {
                    name
                } else {
                    format!("{resolved}::{name}")
                };
                return ExprOrigin::of_type(Some(syntax::rust_type_ref(full)));
            }
            ExprOrigin::default()
        }
        "struct_expression" => {
            ExprOrigin::of_type(node.field("name").map(|n| {
                scope.normalize_type_ref(syntax::rust_type_ref(strip_turbofish(&n.text())))
            }))
        }
        "call_expression" => {
            let Some(raw_func) = node.field("function") else {
                return ExprOrigin::default();
            };
            let func_node = if raw_func.kind() == "generic_function" {
                let Some(inner) = raw_func.field("function") else {
                    return ExprOrigin::default();
                };
                inner
            } else {
                raw_func
            };
            match func_node.kind().as_ref() {
                "identifier" => {
                    ExprOrigin::of_call(None, func_node.text().into_owned(), CallKind::Free)
                }
                "field_expression" => {
                    let method = func_node
                        .field("field")
                        .map(|f| f.text().into_owned())
                        .unwrap_or_default();
                    if let Some(recv) = func_node.field("value") {
                        if syntax::is_transparent_chain_method(method.as_str()) {
                            return infer_expr_origin(&recv, scope);
                        }
                        if !method.is_empty()
                            && let Some(call_recv) = extract_expr_receiver(&recv, scope)
                        {
                            return ExprOrigin::of_call(Some(call_recv), method, CallKind::Method);
                        }
                    }
                    ExprOrigin::default()
                }
                "scoped_identifier" => {
                    let Some((prefix, callee)) = syntax::split_scoped_path(&func_node) else {
                        return ExprOrigin::default();
                    };
                    if let Some(owner) = prefix.last()
                        && owner.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    {
                        if matches!(
                            owner.as_str(),
                            "Box" | "Arc" | "Rc" | "Mutex" | "RwLock" | "RefCell"
                        ) && callee == "new"
                            && let Some(args) = node.field("arguments")
                            && let Some(first_arg) = args.children().find(TsNode::is_named)
                        {
                            return infer_expr_origin(&first_arg, scope);
                        }
                        let resolved = resolve_scoped_prefix(&prefix, scope);
                        return ExprOrigin::of_type(Some(syntax::rust_type_ref(resolved)));
                    }
                    if is_same_module_prefix(&prefix, scope.inline_depth()) {
                        return ExprOrigin::of_call(None, callee, CallKind::SameModule);
                    }
                    let recv = syntax::rust_scoped_receiver(resolve_scoped_prefix(&prefix, scope));
                    ExprOrigin::of_call(recv, callee, CallKind::Scoped)
                }
                _ => ExprOrigin::default(),
            }
        }
        _ => ExprOrigin::default(),
    }
}
