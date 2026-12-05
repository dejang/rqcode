use super::{SwiftNode, syntax};
use crate::ast::item::{CallArg, ParamAccess, ParamDecl};
use crate::lang::common;

/// Extract Swift parameter declarations including external argument labels, default values,
/// variadic markers, and callable/function-type flags.
pub(super) fn extract_parameters(
    func_node: &SwiftNode<'_>,
    transparent_wrappers: &[String],
) -> Vec<ParamDecl> {
    let default_unlabeled = func_node.kind() == "subscript_declaration";
    let children: Vec<SwiftNode<'_>> = func_node.children().collect();
    let mut params = Vec::new();
    for (idx, param) in children.iter().enumerate() {
        if param.kind() != "parameter" {
            continue;
        }
        let Some(name_node) = param.field("name") else {
            continue;
        };
        let name = name_node.text().into_owned();
        let label = if let Some(ext) = param.field("external_name") {
            let txt = ext.text();
            let trimmed = txt.trim();
            (trimmed != "_" && !trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            let mut explicit_underscore = false;
            for child in param.children() {
                if !child.is_named() && child.text().trim() == ":" {
                    break;
                }
                if child.text().trim() == "_" {
                    explicit_underscore = true;
                    break;
                }
            }
            if explicit_underscore || default_unlabeled {
                None
            } else {
                Some(name.clone())
            }
        };
        let type_node = param.field("type");
        let type_name = type_node
            .as_ref()
            .and_then(|t| syntax::extract_type_ref(t, transparent_wrappers));
        let is_callable = type_node.as_ref().is_some_and(is_callable_type_node);
        let mut access = ParamAccess::Owned;
        let mut has_default = false;
        let mut is_variadic = false;
        for child in param.children() {
            let kind = child.kind();
            if kind == "parameter_modifiers" {
                for m in child.children() {
                    if m.kind() == "parameter_modifier" {
                        match m.text().trim() {
                            "inout" => access = ParamAccess::MutableRef,
                            "borrowing" => access = ParamAccess::SharedRef,
                            "consuming" => access = ParamAccess::Owned,
                            _ => {}
                        }
                    }
                }
            } else if (!child.is_named() && child.text().trim() == "=") || kind == "default_value" {
                has_default = true;
            } else if child.text().trim() == "..." || kind == "three_dot_operator" {
                is_variadic = true;
            }
        }
        for sib in children.iter().skip(idx + 1) {
            if common::is_comment_kind(sib.kind().as_ref()) {
                continue;
            }
            let txt = sib.text();
            let trimmed = txt.trim();
            if !sib.is_named() && trimmed == "=" {
                has_default = true;
            } else if trimmed == "..." || sib.kind() == "three_dot_operator" {
                is_variadic = true;
            } else if matches!(trimmed, "," | ")" | "->") || sib.kind() == "parameter" {
                break;
            }
        }
        params.push(ParamDecl {
            name,
            label,
            type_name,
            access,
            has_default,
            is_variadic,
            is_callable,
        });
    }
    params
}

/// Extract ordered call-site argument labels and trailing closures from a Swift call expression.
pub(super) fn extract_call_args(call_node: &SwiftNode<'_>) -> Option<Vec<CallArg>> {
    let suffix = call_node
        .children()
        .find(|c| matches!(c.kind().as_ref(), "call_suffix" | "constructor_suffix"))?;
    let mut args = Vec::new();
    let children: Vec<SwiftNode<'_>> = suffix
        .children()
        .filter(|c| !common::is_comment_kind(c.kind().as_ref()))
        .collect();
    let mut i = 0;
    while i < children.len() {
        let child = &children[i];
        match child.kind().as_ref() {
            "value_arguments" => {
                for arg in child.children() {
                    if arg.kind() != "value_argument" {
                        continue;
                    }
                    let mut label: Option<String> = None;
                    let mut first_ident: Option<String> = None;
                    let mut idx = 0usize;
                    for piece in arg.children() {
                        if common::is_comment_kind(piece.kind().as_ref()) {
                            continue;
                        }
                        if piece.kind() == "value_argument_label" {
                            let trimmed = piece.text();
                            let trimmed = trimmed.trim();
                            if !trimmed.is_empty() {
                                label = Some(trimmed.to_string());
                                break;
                            }
                        }
                        if idx == 0 && piece.kind() == "simple_identifier" {
                            first_ident = Some(piece.text().trim().to_string());
                        } else if idx == 1 && !piece.is_named() && piece.text().trim() == ":" {
                            label = first_ident.take();
                            break;
                        }
                        idx += 1;
                    }
                    if let Some(lbl) = label {
                        args.push(CallArg::Labeled(lbl));
                    } else {
                        args.push(CallArg::Positional);
                    }
                }
            }
            "lambda_literal" => {
                args.push(CallArg::TrailingClosure);
            }
            "simple_identifier" | "value_argument_label"
                if children
                    .get(i + 1)
                    .is_some_and(|n| !n.is_named() && n.text().trim() == ":")
                    && children
                        .get(i + 2)
                        .is_some_and(|n| n.kind() == "lambda_literal") =>
            {
                args.push(CallArg::Labeled(child.text().trim().to_string()));
                i += 2;
            }
            _ => {}
        }
        i += 1;
    }
    Some(args)
}

fn is_callable_type_node(node: &SwiftNode<'_>) -> bool {
    match node.kind().as_ref() {
        "function_type" => true,
        "type_annotation" => node
            .field("type")
            .is_some_and(|t| is_callable_type_node(&t)),
        "optional_type" => node
            .field("wrapped")
            .is_some_and(|t| is_callable_type_node(&t)),
        "tuple_type" | "tuple_type_item" | "implicitly_unwrapped_optional" => {
            let mut named = node
                .children()
                .filter(|c| c.is_named() && !common::is_comment_kind(c.kind().as_ref()));
            named
                .next()
                .is_some_and(|first| named.next().is_none() && is_callable_type_node(&first))
        }
        _ => node.children().any(|c| c.kind() == "function_type"),
    }
}
