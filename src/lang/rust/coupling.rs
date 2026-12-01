use super::TsNode;
use super::macro_tokens::split_token_tree_args;
use crate::ast::SyntaxTree;
use crate::ast::item::{CallReceiver, ReprAssertion, TestHookSite};
use std::collections::HashMap;

pub(super) fn detect_cfg_test_hook(
    tree: &SyntaxTree,
    macro_node: &TsNode<'_>,
) -> Option<TestHookSite> {
    let macro_name = macro_node.field("macro")?.text();
    let trimmed = macro_name.trim();
    if trimmed != "cfg" && !trimmed.ends_with("::cfg") {
        return None;
    }
    let tt = macro_node.children().find(|c| c.kind() == "token_tree")?;
    if !token_tree_contains_ident(&tt, "test") {
        return None;
    }
    Some(TestHookSite {
        label: macro_node.text().trim().to_string(),
        span: tree.node_span(macro_node),
    })
}

fn token_tree_contains_ident(node: &TsNode<'_>, target: &str) -> bool {
    for child in node.children() {
        if child.kind() == "identifier" && child.text() == target {
            return true;
        }
        if child.kind() == "token_tree" && token_tree_contains_ident(&child, target) {
            return true;
        }
    }
    false
}

pub(super) fn detect_debug_repr_assertions(
    tree: &SyntaxTree,
    macro_node: &TsNode<'_>,
) -> Vec<ReprAssertion> {
    DebugReprScanner { tree }.scan(macro_node)
}

struct DebugReprScanner<'a> {
    tree: &'a SyntaxTree,
}

impl DebugReprScanner<'_> {
    fn scan(&self, macro_node: &TsNode<'_>) -> Vec<ReprAssertion> {
        let Some(macro_name) = macro_node.field("macro").map(|n| n.text()) else {
            return Vec::new();
        };
        let base = macro_name.trim().rsplit("::").next().unwrap_or("");
        if !matches!(base, "assert_eq" | "debug_assert_eq") {
            return Vec::new();
        }
        let Some(root_tt) = macro_node.children().find(|c| c.kind() == "token_tree") else {
            return Vec::new();
        };
        let (root_tokens, root_args) = split_token_tree_args(&root_tt);
        if root_args.len() < 2 {
            return Vec::new();
        }
        let lhs_fmt = standalone_format_token_tree(&root_tokens[root_args[0].0..root_args[0].1]);
        let rhs_fmt = standalone_format_token_tree(&root_tokens[root_args[1].0..root_args[1].1]);
        let ((Some(fmt_tt), None) | (None, Some(fmt_tt))) = (lhs_fmt, rhs_fmt) else {
            return Vec::new();
        };
        self.scan_format_tree(macro_node, &fmt_tt)
    }

    fn scan_format_tree(&self, macro_node: &TsNode<'_>, fmt_tt: &TsNode<'_>) -> Vec<ReprAssertion> {
        let (fmt_tokens, fmt_args) = split_token_tree_args(fmt_tt);
        let Some(&(f_start, f_end)) = fmt_args.first() else {
            return Vec::new();
        };
        if f_end != f_start + 1
            || !matches!(
                fmt_tokens[f_start].kind().as_ref(),
                "string_literal" | "raw_string_literal"
            )
        {
            return Vec::new();
        }
        let mut named_args: HashMap<String, (usize, usize)> = HashMap::new();
        for &(start, end) in fmt_args.iter().skip(1) {
            if end >= start + 3
                && fmt_tokens[start].kind() == "identifier"
                && fmt_tokens[start + 1].text() == "="
            {
                named_args.insert(fmt_tokens[start].text().into_owned(), (start + 2, end));
            }
        }

        let fmt_text = fmt_tokens[f_start].text();
        let bytes = fmt_text.as_bytes();
        let span = self.tree.node_span(macro_node);
        let mut out = Vec::new();
        let mut pos = 0usize;
        let mut next_pos = 0usize;

        while pos < bytes.len() {
            if bytes[pos] != b'{' {
                pos += 1;
                continue;
            }
            if bytes.get(pos + 1) == Some(&b'{') {
                pos += 2;
                continue;
            }
            let Some(rel_close) = fmt_text[pos + 1..].find('}') else {
                break;
            };
            let spec = &fmt_text[pos + 1..pos + 1 + rel_close];
            pos = pos + 2 + rel_close;

            let (arg_part, fmt_spec) = spec.split_once(':').unwrap_or((spec, ""));
            let is_debug = fmt_spec.ends_with('?');
            let receiver = if arg_part.is_empty() {
                let idx = next_pos;
                next_pos += 1;
                is_debug
                    .then(|| {
                        fmt_args
                            .get(1 + idx)
                            .and_then(|&(s, e)| extract_bare_receiver(&fmt_tokens[s..e]))
                    })
                    .flatten()
            } else if !is_debug {
                None
            } else if arg_part.bytes().all(|b| b.is_ascii_digit()) {
                arg_part
                    .parse::<usize>()
                    .ok()
                    .and_then(|idx| fmt_args.get(1 + idx))
                    .and_then(|&(s, e)| extract_bare_receiver(&fmt_tokens[s..e]))
            } else if arg_part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                named_args.get(arg_part).map_or_else(
                    || Some(CallReceiver::Named(arg_part.to_string())),
                    |&(s, e)| extract_bare_receiver(&fmt_tokens[s..e]),
                )
            } else {
                None
            };
            if let Some(target_receiver) = receiver {
                out.push(ReprAssertion {
                    target_receiver: Some(target_receiver),
                    span: span.clone(),
                });
            }
        }
        out
    }
}

fn standalone_format_token_tree<'a>(slice: &[TsNode<'a>]) -> Option<TsNode<'a>> {
    let mut idx = 0usize;
    while idx < slice.len() && matches!(slice[idx].text().as_ref(), "&" | "mut" | "*") {
        idx += 1;
    }
    if slice.len() < idx + 3 {
        return None;
    }
    let last_idx = slice.len() - 1;
    if slice[last_idx].kind() != "token_tree" || slice[last_idx - 1].text() != "!" {
        return None;
    }
    let name_idx = last_idx - 2;
    if slice[name_idx].kind() != "identifier" || slice[name_idx].text() != "format" {
        return None;
    }
    if slice[idx..name_idx]
        .iter()
        .any(|t| t.kind() != "identifier" && t.text() != "::")
    {
        return None;
    }
    Some(slice[last_idx].clone())
}

fn extract_bare_receiver(slice: &[TsNode<'_>]) -> Option<CallReceiver> {
    let mut idx = 0usize;
    while idx < slice.len() && matches!(slice[idx].text().as_ref(), "&" | "mut" | "*") {
        idx += 1;
    }
    if slice.len() != idx + 1 {
        return None;
    }
    match slice[idx].kind().as_ref() {
        "self" => Some(CallReceiver::SelfInstance),
        "identifier" => Some(CallReceiver::Named(slice[idx].text().into_owned())),
        _ => None,
    }
}
