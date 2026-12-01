use super::TsNode;
use super::syntax;
use crate::ast::item::{CallReceiver, TypeRef};

pub(super) fn strip_turbofish(raw: &str) -> &str {
    raw.split("::<").next().unwrap_or(raw).trim()
}

pub(super) fn extract_expr_receiver(node: &TsNode<'_>) -> Option<CallReceiver> {
    match node.kind().as_ref() {
        "reference_expression" => node.field("value").and_then(|v| extract_expr_receiver(&v)),
        "parenthesized_expression" | "try_expression" | "await_expression" => node
            .children()
            .find(TsNode::is_named)
            .and_then(|c| extract_expr_receiver(&c)),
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
            let base = extract_expr_receiver(&cur)?;
            Some(CallReceiver::field_path(base, fields))
        }
        _ => match infer_expr_origin(node).0 {
            Some(TypeRef::SelfType) => Some(CallReceiver::SelfType),
            Some(TypeRef::Named(name)) => Some(CallReceiver::Named(name)),
            None => None,
        },
    }
}

pub(super) fn infer_expr_origin(
    node: &TsNode<'_>,
) -> (Option<TypeRef>, Option<CallReceiver>, Option<String>) {
    match node.kind().as_ref() {
        "reference_expression" => node
            .field("value")
            .map_or((None, None, None), |v| infer_expr_origin(&v)),
        "try_expression" | "parenthesized_expression" | "await_expression" => node
            .children()
            .find(TsNode::is_named)
            .map_or((None, None, None), |c| infer_expr_origin(&c)),
        "identifier" => {
            let text = node.text();
            if text.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                (Some(syntax::rust_type_ref(text.into_owned())), None, None)
            } else {
                (None, None, None)
            }
        }
        "scoped_identifier" => {
            if let Some((prefix, name)) = syntax::split_scoped_path(node)
                && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            {
                let mut full = prefix;
                full.push(name);
                return (Some(syntax::rust_type_ref(full.join("::"))), None, None);
            }
            (None, None, None)
        }
        "struct_expression" => {
            let ty = node
                .field("name")
                .map(|n| syntax::rust_type_ref(strip_turbofish(&n.text())));
            (ty, None, None)
        }
        "call_expression" => {
            let Some(raw_func) = node.field("function") else {
                return (None, None, None);
            };
            let func_node = if raw_func.kind() == "generic_function" {
                let Some(inner) = raw_func.field("function") else {
                    return (None, None, None);
                };
                inner
            } else {
                raw_func
            };
            match func_node.kind().as_ref() {
                "identifier" => (None, None, Some(func_node.text().into_owned())),
                "field_expression" => {
                    let method = func_node
                        .field("field")
                        .map(|f| f.text().into_owned())
                        .unwrap_or_default();
                    if let Some(recv) = func_node.field("value") {
                        if syntax::is_transparent_chain_method(method.as_str()) {
                            return infer_expr_origin(&recv);
                        }
                        if !method.is_empty()
                            && let Some(call_recv) = extract_expr_receiver(&recv)
                        {
                            return (None, Some(call_recv), Some(method));
                        }
                    }
                    (None, None, None)
                }
                "scoped_identifier" => {
                    let Some((prefix, callee)) = syntax::split_scoped_path(&func_node) else {
                        return (None, None, None);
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
                            return infer_expr_origin(&first_arg);
                        }
                        return (Some(syntax::rust_type_ref(prefix.join("::"))), None, None);
                    }
                    (None, None, Some(callee))
                }
                _ => (None, None, None),
            }
        }
        _ => (None, None, None),
    }
}
