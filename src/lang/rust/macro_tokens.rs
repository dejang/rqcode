use super::TsNode;
use super::behavior::{self, RustBehavior};
use super::syntax;
use crate::ast::SyntaxTree;
use crate::ast::item::{CallKind, CallReceiver, CallSite, FieldAccess, FieldInit};
use crate::lang::common::{MacroBodyFragment, is_comment_kind};

/// Scans unexpanded Rust macro `token_tree` arguments (e.g., `assert_eq!(o.field, helper())`)
/// to extract calls, field accesses, scoped references, and struct literal initializers.
pub(super) struct MacroTokenScanner<'a> {
    tree: &'a SyntaxTree,
    in_assert_macro: bool,
    data: MacroBodyFragment,
}

impl<'a> MacroTokenScanner<'a> {
    pub(super) fn new(tree: &'a SyntaxTree, in_assert_macro: bool) -> Self {
        Self {
            tree,
            in_assert_macro,
            data: MacroBodyFragment::default(),
        }
    }

    pub(super) fn scan_token_tree(
        mut self,
        macro_base: &str,
        tree_node: &TsNode<'a>,
    ) -> MacroBodyFragment {
        crate::lang::common::collect_leaf_idents(
            tree_node,
            "identifier",
            &mut self.data.referenced_idents,
        );
        if macro_base == "matches" {
            self.scan_matches_macro(tree_node);
        } else {
            self.scan(tree_node);
        }
        self.data
    }

    fn record_scoped_variant(&mut self, parts: &[String]) {
        if parts.len() < 2 {
            return;
        }
        let owner = &parts[parts.len() - 2];
        let variant = &parts[parts.len() - 1];
        if owner == "Option" && variant == "None" {
            self.data.behavior.record_null();
        } else if starts_ascii_upper(owner)
            && starts_ascii_upper(variant)
            && !matches!(owner.as_str(), "Option" | "Result")
        {
            self.data
                .behavior
                .record_domain_symbol(format!("{owner}::{variant}"));
        }
    }

    fn scan(&mut self, tree_node: &TsNode<'a>) {
        let nodes: Vec<TsNode<'a>> = tree_node
            .children()
            .filter(|c| !is_comment_kind(c.kind().as_ref()))
            .collect();
        self.scan_slice(&nodes);
    }

    fn scan_slice(&mut self, nodes: &[TsNode<'a>]) {
        let mut i = 0;
        while i < nodes.len() {
            let kind = nodes[i].kind();
            if kind == "token_tree" {
                let is_collection_pos = i == 0
                    || (!matches!(
                        nodes[i - 1].kind().as_ref(),
                        "identifier" | "self" | "token_tree"
                    ) && !matches!(nodes[i - 1].text().as_ref(), ")" | "]"));
                if is_delimited_tree(&nodes[i], "[") && is_collection_pos {
                    let has_inner = nodes[i].children().any(|c| {
                        !is_comment_kind(c.kind().as_ref())
                            && !matches!(c.text().as_ref(), "[" | "]")
                    });
                    self.data.behavior.record_collection(!has_inner);
                }
                self.scan(&nodes[i]);
                i += 1;
                continue;
            }
            if nodes[i].text() == "-"
                && (i == 0 || !is_value_ending_token(&nodes[i - 1]))
                && i + 1 < nodes.len()
                && matches!(
                    nodes[i + 1].kind().as_ref(),
                    "integer_literal" | "float_literal"
                )
            {
                if let Some(nv) = behavior::parse_rust_numeric(&nodes[i + 1].text(), true) {
                    self.data.behavior.record_numeric(nv);
                }
                i += 2;
                continue;
            }
            match kind.as_ref() {
                "integer_literal" | "float_literal" => {
                    if let Some(nv) = behavior::parse_rust_numeric(&nodes[i].text(), false) {
                        self.data.behavior.record_numeric(nv);
                    }
                    i += 1;
                    continue;
                }
                "string_literal" | "raw_string_literal" | "char_literal" => {
                    self.data
                        .behavior
                        .record_string(behavior::unquote_rust_string(&nodes[i].text()));
                    i += 1;
                    continue;
                }
                "boolean_literal" => {
                    self.data
                        .behavior
                        .record_bool(nodes[i].text().trim() == "true");
                    i += 1;
                    continue;
                }
                _ if matches!(nodes[i].text().as_ref(), "true" | "false") => {
                    self.data.behavior.record_bool(nodes[i].text() == "true");
                    i += 1;
                    continue;
                }
                "identifier" | "self" => {
                    i = self.consume_ident(nodes, i);
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn scan_match_pattern_tree(&mut self, tree_node: &TsNode<'a>) {
        let inner: Vec<TsNode<'a>> = tree_node
            .children()
            .filter(|c| !is_comment_kind(c.kind().as_ref()))
            .collect();
        if is_delimited_tree(tree_node, "[") {
            let has_inner = inner.len() > 2;
            self.data.behavior.record_collection(!has_inner);
        }
        self.scan_match_pattern(&inner);
    }

    /// Scan the pattern argument of `matches!(scrutinee, pattern [if guard])` to capture domain
    /// enum variants and pattern literals without recording pattern constructors as calls, while
    /// scanning any top-level `if` guard as a normal expression slice.
    fn scan_match_pattern(&mut self, nodes: &[TsNode<'a>]) {
        let (pat_nodes, guard_nodes) = match nodes.iter().position(|t| t.text() == "if") {
            Some(pos) => (&nodes[..pos], Some(&nodes[pos + 1..])),
            None => (nodes, None),
        };
        let mut i = 0;
        while i < pat_nodes.len() {
            let kind = pat_nodes[i].kind();
            if kind == "token_tree" {
                self.scan_match_pattern_tree(&pat_nodes[i]);
                i += 1;
                continue;
            }
            if pat_nodes[i].text() == "-"
                && (i == 0 || !is_value_ending_token(&pat_nodes[i - 1]))
                && i + 1 < pat_nodes.len()
                && matches!(
                    pat_nodes[i + 1].kind().as_ref(),
                    "integer_literal" | "float_literal"
                )
            {
                if let Some(nv) = behavior::parse_rust_numeric(&pat_nodes[i + 1].text(), true) {
                    self.data.behavior.record_numeric(nv);
                }
                i += 2;
                continue;
            }
            match kind.as_ref() {
                "integer_literal" | "float_literal" => {
                    if let Some(nv) = behavior::parse_rust_numeric(&pat_nodes[i].text(), false) {
                        self.data.behavior.record_numeric(nv);
                    }
                }
                "string_literal" | "raw_string_literal" | "char_literal" => {
                    self.data
                        .behavior
                        .record_string(behavior::unquote_rust_string(&pat_nodes[i].text()));
                }
                "boolean_literal" => {
                    self.data
                        .behavior
                        .record_bool(pat_nodes[i].text().trim() == "true");
                }
                _ if matches!(pat_nodes[i].text().as_ref(), "true" | "false") => {
                    self.data
                        .behavior
                        .record_bool(pat_nodes[i].text() == "true");
                }
                "identifier"
                    if i + 2 < pat_nodes.len()
                        && pat_nodes[i + 1].text() == "::"
                        && pat_nodes[i + 2].kind() == "identifier" =>
                {
                    let mut parts = vec![pat_nodes[i].text().into_owned()];
                    let mut idx = i + 1;
                    while idx + 1 < pat_nodes.len()
                        && pat_nodes[idx].text() == "::"
                        && pat_nodes[idx + 1].kind() == "identifier"
                    {
                        parts.push(pat_nodes[idx + 1].text().into_owned());
                        idx += 2;
                    }
                    self.record_scoped_variant(&parts);
                    i = idx;
                    continue;
                }
                "identifier" if pat_nodes[i].text() == "None" => {
                    self.data.behavior.record_null();
                }
                _ => {}
            }
            i += 1;
        }
        if let Some(guard) = guard_nodes {
            self.scan_slice(guard);
        }
    }

    fn scan_matches_macro(&mut self, tt: &TsNode<'a>) {
        let (inner, ranges) = split_token_tree_args(tt);
        if let Some(&(s_idx, e_idx)) = ranges.first() {
            self.scan_slice(&inner[s_idx..e_idx]);
        }
        if let Some(&(s_idx, e_idx)) = ranges.get(1) {
            self.scan_match_pattern(&inner[s_idx..e_idx]);
        }
    }

    fn scan_embedded_macro(&mut self, macro_name: &str, tt: &TsNode<'a>) -> bool {
        if macro_name == "matches" {
            self.scan_matches_macro(tt);
            return true;
        }
        if macro_name == "vec" {
            RustBehavior::new(&mut self.data.behavior).classify_macro_invocation("vec", tt);
            self.scan(tt);
            return true;
        }
        false
    }

    fn consume_ident(&mut self, nodes: &[TsNode<'a>], start: usize) -> usize {
        if start + 2 < nodes.len()
            && nodes[start + 1].text() == "::"
            && nodes[start + 2].kind() == "identifier"
        {
            return self.consume_scoped(nodes, start);
        }

        let ident = nodes[start].text().into_owned();
        if start + 2 < nodes.len()
            && nodes[start + 1].text() == "!"
            && nodes[start + 2].kind() == "token_tree"
            && self.scan_embedded_macro(&ident, &nodes[start + 2])
        {
            return start + 3;
        }
        if ident == "None" {
            self.data.behavior.record_null();
        }
        let after_tf = skip_turbofish(nodes, start + 1);

        if after_tf < nodes.len()
            && is_delimited_tree(&nodes[after_tf], "{")
            && starts_ascii_upper(&ident)
        {
            self.record_struct_fields(&ident, &nodes[after_tf]);
            self.scan(&nodes[after_tf]);
            return after_tf + 1;
        }

        if start + 2 < nodes.len()
            && nodes[start + 1].text() == "."
            && is_dot_member_token(&nodes[start + 2])
        {
            return self.consume_dot_chain(nodes, start, start, &ident, false);
        }

        if after_tf < nodes.len() && is_delimited_tree(&nodes[after_tf], "(") {
            self.data.calls.push(CallSite {
                kind: CallKind::Free,
                callee: ident,
                receiver: None,
                arg_receivers: Vec::new(),
                is_assertion: false,
                span: self.tree.nodes_span(&nodes[start], &nodes[after_tf]),
            });
            self.scan(&nodes[after_tf]);
            return after_tf + 1;
        }

        start + 1
    }

    fn consume_scoped(&mut self, nodes: &[TsNode<'a>], start: usize) -> usize {
        let mut parts = vec![nodes[start].text().into_owned()];
        let mut idx = start + 1;
        while idx + 1 < nodes.len()
            && nodes[idx].text() == "::"
            && nodes[idx + 1].kind() == "identifier"
        {
            parts.push(nodes[idx + 1].text().into_owned());
            idx += 2;
        }

        if idx + 1 < nodes.len()
            && nodes[idx].text() == "!"
            && nodes[idx + 1].kind() == "token_tree"
            && let Some(last) = parts.last()
            && self.scan_embedded_macro(last, &nodes[idx + 1])
        {
            return idx + 2;
        }

        let after_tf = skip_turbofish(nodes, idx);
        if after_tf < nodes.len() && is_delimited_tree(&nodes[after_tf], "(") {
            if let Some((callee, prefix)) = parts.split_last() {
                if prefix.len() == 1 && matches!(prefix[0].as_str(), "super" | "self") {
                    self.data.calls.push(CallSite {
                        kind: CallKind::SameModule,
                        callee: callee.clone(),
                        receiver: None,
                        arg_receivers: Vec::new(),
                        is_assertion: false,
                        span: self.tree.nodes_span(&nodes[start], &nodes[after_tf]),
                    });
                    self.scan(&nodes[after_tf]);
                    return after_tf + 1;
                }
                let normalized: Vec<&str> = prefix
                    .iter()
                    .map(String::as_str)
                    .filter(|&s| s != "self" && s != "super")
                    .collect();
                let ty_path = normalized.join("::");
                let is_type_ctor = normalized.last().is_some_and(|s| starts_ascii_upper(s));
                if is_type_ctor {
                    let ty_ref = syntax::rust_type_ref(ty_path.as_str());
                    if !self.data.constructed_types.contains(&ty_ref) {
                        self.data.constructed_types.push(ty_ref);
                    }
                    if starts_ascii_upper(callee)
                        && let Some(&owner) = normalized.last()
                        && !matches!(owner, "Option" | "Result")
                    {
                        self.data
                            .behavior
                            .record_domain_symbol(format!("{owner}::{callee}"));
                    }
                }
                self.data.calls.push(CallSite {
                    kind: CallKind::Scoped,
                    callee: callee.clone(),
                    receiver: syntax::rust_scoped_receiver(ty_path.clone()),
                    arg_receivers: Vec::new(),
                    is_assertion: false,
                    span: self.tree.nodes_span(&nodes[start], &nodes[after_tf]),
                });
                self.scan(&nodes[after_tf]);
                let next = after_tf + 1;
                if is_type_ctor
                    && next + 1 < nodes.len()
                    && nodes[next].text() == "."
                    && is_dot_member_token(&nodes[next + 1])
                {
                    return self.consume_dot_chain(nodes, start, next - 1, &ty_path, true);
                }
                return next;
            }
        } else if after_tf < nodes.len()
            && is_delimited_tree(&nodes[after_tf], "{")
            && parts.last().is_some_and(|s| starts_ascii_upper(s))
        {
            self.record_scoped_variant(&parts);
            let full_path = parts.join("::");
            self.record_struct_fields(&full_path, &nodes[after_tf]);
            self.scan(&nodes[after_tf]);
            return after_tf + 1;
        } else if let Some(last) = parts.last() {
            self.data.scoped_ident_refs.push(last.clone());
            self.record_scoped_variant(&parts);
        }

        idx
    }

    fn consume_dot_chain(
        &mut self,
        nodes: &[TsNode<'a>],
        span_start: usize,
        dot_anchor: usize,
        root_name: &str,
        root_is_type: bool,
    ) -> usize {
        let mut idx = dot_anchor + 1;
        let mut receiver_active = true;

        while idx + 1 < nodes.len()
            && nodes[idx].text() == "."
            && is_dot_member_token(&nodes[idx + 1])
        {
            let member = nodes[idx + 1].text().into_owned();
            let after_tf = skip_turbofish(nodes, idx + 2);
            if after_tf < nodes.len() && is_delimited_tree(&nodes[after_tf], "(") {
                let receiver = receiver_active.then(|| match root_name {
                    "self" => CallReceiver::SelfInstance,
                    "Self" => CallReceiver::SelfType,
                    other => CallReceiver::Named(other.to_string()),
                });
                let preserve_receiver =
                    receiver_active && syntax::is_transparent_chain_method(member.as_str());
                let is_assertion =
                    self.in_assert_macro && behavior::is_assert_predicate_method(member.as_str());
                self.data.calls.push(CallSite {
                    kind: CallKind::Method,
                    callee: member,
                    receiver,
                    arg_receivers: Vec::new(),
                    is_assertion,
                    span: self.tree.nodes_span(&nodes[span_start], &nodes[after_tf]),
                });
                self.scan(&nodes[after_tf]);
                receiver_active = preserve_receiver;
                idx = after_tf + 1;
            } else {
                let (receiver_param, receiver_is_self, receiver_type) = if !receiver_active {
                    (String::new(), false, None)
                } else if root_is_type {
                    (String::new(), false, Some(syntax::rust_type_ref(root_name)))
                } else if root_name == "self" {
                    (String::new(), true, None)
                } else {
                    (root_name.to_string(), false, None)
                };
                self.data.field_accesses.push(FieldAccess {
                    receiver_param,
                    receiver_is_self,
                    receiver_type,
                    field_name: member,
                    is_read: true,
                    is_write: false,
                    span: self.tree.nodes_span(&nodes[span_start], &nodes[idx + 1]),
                });
                receiver_active = false;
                idx += 2;
            }
        }

        idx
    }

    fn record_struct_fields(&mut self, ty_name: &str, brace_tree: &TsNode<'a>) {
        let ty_ref = syntax::rust_type_ref(ty_name);
        if !self.data.constructed_types.contains(&ty_ref) {
            self.data.constructed_types.push(ty_ref.clone());
        }
        let inner: Vec<TsNode<'a>> = brace_tree
            .children()
            .filter(|c| !is_comment_kind(c.kind().as_ref()))
            .collect();
        let mut expect_field = true;
        for (i, tok) in inner.iter().enumerate() {
            let text = tok.text();
            if text == "{" || text == "}" {
                continue;
            }
            if text == "," {
                expect_field = true;
                continue;
            }
            if text == ".." {
                expect_field = false;
                continue;
            }
            if expect_field && tok.kind() == "identifier" {
                let next_text = inner.get(i + 1).map(TsNode::text);
                if matches!(next_text.as_deref(), Some(":" | "," | "}")) {
                    self.data.field_inits.push(FieldInit {
                        type_name: ty_ref.clone(),
                        field_name: text.into_owned(),
                        span: self.tree.node_span(tok),
                    });
                }
                expect_field = false;
            }
        }
    }
}

fn is_value_ending_token(node: &TsNode<'_>) -> bool {
    matches!(
        node.kind().as_ref(),
        "identifier"
            | "self"
            | "primitive_type"
            | "integer_literal"
            | "float_literal"
            | "char_literal"
            | "string_literal"
            | "raw_string_literal"
            | "boolean_literal"
    ) || is_delimited_tree(node, "(")
        || is_delimited_tree(node, "[")
        || matches!(node.text().as_ref(), ")" | "]" | "?" | "await")
}

fn is_dot_member_token(node: &TsNode<'_>) -> bool {
    matches!(node.kind().as_ref(), "identifier" | "integer_literal")
}

pub(super) fn starts_ascii_upper(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

pub(super) fn is_delimited_tree(node: &TsNode<'_>, open: &str) -> bool {
    node.kind() == "token_tree" && node.text().starts_with(open)
}

fn is_angle_run(node: &TsNode<'_>, ch: u8) -> bool {
    let t = node.text();
    !t.is_empty() && t.bytes().all(|b| b == ch)
}

pub(super) fn skip_turbofish(nodes: &[TsNode<'_>], idx: usize) -> usize {
    if idx + 1 >= nodes.len() || nodes[idx].text() != "::" || !is_angle_run(&nodes[idx + 1], b'<') {
        return idx;
    }
    let mut depth = 0usize;
    let mut cur = idx + 1;
    while cur < nodes.len() {
        if is_angle_run(&nodes[cur], b'<') {
            depth += nodes[cur].text().len();
        } else if is_angle_run(&nodes[cur], b'>') {
            depth = depth.saturating_sub(nodes[cur].text().len());
            if depth == 0 {
                return cur + 1;
            }
        }
        cur += 1;
    }
    idx
}

pub(super) fn split_token_tree_args<'a>(tt: &TsNode<'a>) -> (Vec<TsNode<'a>>, Vec<(usize, usize)>) {
    let mut tokens: Vec<TsNode<'a>> = tt
        .children()
        .filter(|c| !is_comment_kind(c.kind().as_ref()))
        .collect();
    if tokens.len() >= 2
        && matches!(
            tokens.first().map(TsNode::text).as_deref(),
            Some("(" | "[" | "{")
        )
        && matches!(
            tokens.last().map(TsNode::text).as_deref(),
            Some(")" | "]" | "}")
        )
    {
        tokens.pop();
        tokens.remove(0);
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut idx = 0usize;
    while idx < tokens.len() {
        let next_tf = skip_turbofish(&tokens, idx);
        if next_tf > idx {
            idx = next_tf;
            continue;
        }
        if tokens[idx].text() == "," {
            if start < idx {
                ranges.push((start, idx));
            }
            start = idx + 1;
        }
        idx += 1;
    }
    if start < tokens.len() {
        ranges.push((start, tokens.len()));
    }
    (tokens, ranges)
}
