use super::TsNode;
use crate::ast::item::{AssertionOutcome, FunctionBehaviorFacts, NumericValue};
use crate::lang::common::{
    is_comment_kind, parse_numeric_literal, unquote_string_literal, unwrap_parenthesized,
};

/// Returns `true` if `macro_base` is a Rust assertion macro (`assert`, `assert_eq`, `assert_*`, etc.).
pub(super) fn is_assert_macro(macro_base: &str) -> bool {
    matches!(macro_base, "assert" | "debug_assert")
        || macro_base.starts_with("assert_")
        || macro_base.starts_with("debug_assert_")
}

/// Returns `true` if `callee` is an assertion-only predicate method inside an assertion macro.
pub(super) fn is_assert_predicate_method(callee: &str) -> bool {
    matches!(callee, "is_ok" | "is_err" | "is_some" | "is_none")
}

/// Parse a Rust numeric literal (with Rust integer/float suffixes) into a [`NumericValue`].
pub(super) fn parse_rust_numeric(raw: &str, negated: bool) -> Option<NumericValue> {
    parse_numeric_literal(
        raw,
        negated,
        &[
            "usize", "isize", "u128", "i128", "u64", "i64", "u32", "i32", "u16", "i16", "u8", "i8",
        ],
        &["f64", "f32"],
    )
}

/// Strip Rust byte (`b`) and C-string (`c`) prefixes before unquoting a string or char literal.
pub(super) fn unquote_rust_string(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("br")
        .map(|rest| format!("r{rest}"))
        .or_else(|| trimmed.strip_prefix("cr").map(|rest| format!("r{rest}")))
        .or_else(|| {
            trimmed
                .strip_prefix('b')
                .or_else(|| trimmed.strip_prefix('c'))
                .filter(|rest| rest.starts_with('"') || rest.starts_with('\''))
                .map(str::to_string)
        });
    match stripped.as_deref() {
        Some(s) => unquote_string_literal(s),
        None => unquote_string_literal(trimmed),
    }
}

pub(super) struct RustBehavior<'a> {
    facts: &'a mut FunctionBehaviorFacts,
}

impl<'a> RustBehavior<'a> {
    pub(super) const fn new(facts: &'a mut FunctionBehaviorFacts) -> Self {
        Self { facts }
    }

    /// Extract `AssertionOutcome::Throws(...)` from Rust `#[should_panic]` attributes.
    pub(super) fn extract_should_panic_outcomes(&mut self, attrs: &[String]) {
        for attr in attrs {
            let trimmed = attr.trim();
            let Some(inner) = trimmed
                .strip_prefix("#![")
                .or_else(|| trimmed.strip_prefix("#["))
                .and_then(|s| s.strip_suffix(']'))
                .map(str::trim)
            else {
                continue;
            };
            if let Some(outcome) = parse_should_panic_meta(inner) {
                self.facts.record_assertion(outcome);
            }
        }
    }

    /// Inspect a Rust body CST node for literals, loops, and negation.
    /// Returns `true` if the node was completely consumed (no child recursion needed).
    pub(super) fn inspect_body_node(&mut self, node: &TsNode<'_>) -> bool {
        match node.kind().as_ref() {
            "for_expression" | "while_expression" | "loop_expression" => {
                self.facts.mark_loop();
                false
            }
            "negative_literal" => {
                if let Some(val) = node
                    .children()
                    .find(|c| matches!(c.kind().as_ref(), "integer_literal" | "float_literal"))
                {
                    if let Some(nv) = parse_rust_numeric(&val.text(), true) {
                        self.facts.record_numeric(nv);
                    }
                    return true;
                }
                false
            }
            "unary_expression" => {
                let is_neg = node
                    .field("operator")
                    .or_else(|| node.children().find(|c| !c.is_named()))
                    .is_some_and(|op| op.text().trim() == "-");
                let operand = node
                    .field("value")
                    .or_else(|| {
                        node.children()
                            .find(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()))
                    })
                    .map(|n| unwrap_parenthesized(n, "parenthesized_expression"));
                if is_neg
                    && let Some(val) = operand
                    && matches!(val.kind().as_ref(), "integer_literal" | "float_literal")
                {
                    if let Some(nv) = parse_rust_numeric(&val.text(), true) {
                        self.facts.record_numeric(nv);
                    }
                    return true;
                }
                false
            }
            "integer_literal" | "float_literal" => {
                if let Some(nv) = parse_rust_numeric(&node.text(), false) {
                    self.facts.record_numeric(nv);
                }
                true
            }
            "string_literal" | "raw_string_literal" | "char_literal" => {
                self.facts.record_string(unquote_rust_string(&node.text()));
                true
            }
            "boolean_literal" => {
                self.facts.record_bool(node.text().trim() == "true");
                true
            }
            "array_expression" => {
                let is_empty = !node
                    .children()
                    .any(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()));
                self.facts.record_collection(is_empty);
                false
            }
            "identifier"
                if node.text().trim() == "None"
                    && node
                        .parent()
                        .is_none_or(|p| p.kind() != "scoped_identifier") =>
            {
                self.facts.record_null();
                false
            }
            _ => false,
        }
    }

    /// Classify a Rust macro invocation (`assert!`, `assert_eq!`, `assert_*!`, `panic!`, `vec!`)
    /// into behavioral facts.
    pub(super) fn classify_macro(&mut self, base: &str, tt: &TsNode<'_>, allow_abort: bool) {
        match base {
            "assert_eq" | "debug_assert_eq" => {
                self.facts.record_assertion(AssertionOutcome::Equality);
            }
            "assert_ne" | "debug_assert_ne" => {
                self.facts.record_assertion(AssertionOutcome::Inequality);
            }
            "assert" | "debug_assert" => self.record_assert_token_tree(tt),
            b if b.starts_with("assert_") || b.starts_with("debug_assert_") => {
                self.facts.record_assertion(AssertionOutcome::Other);
            }
            "panic" | "unreachable" => {
                if allow_abort {
                    self.facts.record_assertion(AssertionOutcome::Other);
                }
            }
            "vec" => {
                let inner_has_tokens = tt.children().any(|c| {
                    !is_comment_kind(c.kind().as_ref())
                        && !matches!(c.kind().as_ref(), "(" | ")" | "[" | "]" | "{" | "}")
                });
                self.facts.record_collection(!inner_has_tokens);
            }
            "format" | "format_args" | "println" | "eprintln" | "print" | "eprint" | "write"
            | "writeln" | "dbg" | "concat" | "stringify" | "include_str" | "include_bytes"
            | "include" | "env" | "option_env" | "file" | "line" | "column" | "module_path"
            | "cfg" | "matches" | "todo" | "unimplemented" | "compile_error" | "pin"
            | "thread_local" | "bytes" | "bstr" | "" => {}
            _ => self.facts.mark_opaque_assertion_site(),
        }
    }

    fn record_assert_token_tree(&mut self, tt: &TsNode<'_>) {
        let tokens = drop_turbofish(&strip_delimiters(tt));
        let cond = match tokens.iter().position(|t| t.text() == ",") {
            Some(idx) => &tokens[..idx],
            None => &tokens[..],
        };
        if cond.is_empty() {
            self.facts.record_assertion(AssertionOutcome::Other);
            return;
        }
        let matches_tt = if cond.len() == 3
            && cond[0].kind() == "identifier"
            && cond[0].text() == "matches"
            && cond[1].text() == "!"
            && cond[2].kind() == "token_tree"
        {
            Some(&cond[2])
        } else if cond.len() >= 5
            && cond[cond.len() - 1].kind() == "token_tree"
            && cond[cond.len() - 2].text() == "!"
            && cond[cond.len() - 3].kind() == "identifier"
            && cond[cond.len() - 3].text() == "matches"
        {
            let prefix = &cond[..cond.len() - 3];
            let trimmed = if prefix.first().is_some_and(|t| t.text() == "::") {
                &prefix[1..]
            } else {
                prefix
            };
            (!trimmed.is_empty()
                && trimmed.len() % 2 == 0
                && trimmed
                    .chunks_exact(2)
                    .all(|pair| pair[0].kind() == "identifier" && pair[1].text() == "::"))
            .then(|| &cond[cond.len() - 1])
        } else {
            None
        };
        if let Some(tt_node) = matches_tt {
            self.record_matches_pattern(tt_node);
            return;
        }
        for tok in cond {
            let outcome = match tok.text().as_ref() {
                "==" => Some(AssertionOutcome::Equality),
                "!=" => Some(AssertionOutcome::Inequality),
                "<" | "<=" | ">" | ">=" => Some(AssertionOutcome::Comparison),
                _ => None,
            };
            if let Some(o) = outcome {
                self.facts.record_assertion(o);
                return;
            }
        }
        if cond[0].text() == "!" {
            self.facts.record_assertion(AssertionOutcome::Falsy);
            return;
        }
        if cond.len() >= 3
            && cond[cond.len() - 1].kind() == "token_tree"
            && cond[cond.len() - 3].text() == "."
        {
            let matched = match cond[cond.len() - 2].text().as_ref() {
                "is_ok" => Some(AssertionOutcome::OkResult),
                "is_err" => Some(AssertionOutcome::ErrResult),
                "is_some" => Some(AssertionOutcome::NonNullCheck),
                "is_none" => Some(AssertionOutcome::NullCheck),
                "contains" => Some(AssertionOutcome::Contains),
                _ => None,
            };
            if let Some(outcome) = matched {
                self.facts.record_assertion(outcome);
                return;
            }
        }
        self.facts.record_assertion(AssertionOutcome::Truthy);
    }

    fn record_matches_pattern(&mut self, tt: &TsNode<'_>) {
        let tokens = drop_turbofish(&strip_delimiters(tt));
        let Some(comma_idx) = tokens.iter().position(|t| t.text() == ",") else {
            self.facts.record_assertion(AssertionOutcome::Other);
            return;
        };
        let pat = &tokens[comma_idx + 1..];
        if pat.iter().any(|t| t.text() == "|") {
            self.facts.record_assertion(AssertionOutcome::Other);
            return;
        }
        let mut segments: Vec<String> = Vec::new();
        let mut idx = 0;
        while idx < pat.len()
            && matches!(pat[idx].text().as_ref(), "&" | "&&" | "mut" | "ref" | "::")
        {
            idx += 1;
        }
        while idx < pat.len() {
            if pat[idx].kind() == "identifier" {
                segments.push(pat[idx].text().into_owned());
                if pat.get(idx + 1).is_some_and(|t| t.text() == "::") {
                    idx += 2;
                    continue;
                }
            }
            break;
        }
        let outcome = match segments.as_slice() {
            [v] => match v.as_str() {
                "Ok" => AssertionOutcome::OkResult,
                "Err" => AssertionOutcome::ErrResult,
                "Some" => AssertionOutcome::NonNullCheck,
                "None" => AssertionOutcome::NullCheck,
                _ => AssertionOutcome::Other,
            },
            [.., owner, variant] => match (owner.as_str(), variant.as_str()) {
                ("Result", "Ok") => AssertionOutcome::OkResult,
                ("Result", "Err") => AssertionOutcome::ErrResult,
                ("Option", "Some") => AssertionOutcome::NonNullCheck,
                ("Option", "None") => AssertionOutcome::NullCheck,
                _ => AssertionOutcome::Other,
            },
            [] => AssertionOutcome::Other,
        };
        self.facts.record_assertion(outcome);
    }
}

fn strip_delimiters<'a>(tt: &TsNode<'a>) -> Vec<TsNode<'a>> {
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
    tokens
}

fn drop_turbofish<'a>(tokens: &[TsNode<'a>]) -> Vec<TsNode<'a>> {
    let mut out: Vec<TsNode<'_>> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].text() == "<" {
            let is_turbofish = out.last().is_some_and(|prev| prev.text() == "::");
            let mut depth = 1usize;
            let mut j = i + 1;
            let mut valid_qual = !is_turbofish;
            while j < tokens.len() && depth > 0 {
                match tokens[j].text().as_ref() {
                    "<" => depth += 1,
                    ">" => depth -= 1,
                    ">>" => depth = depth.saturating_sub(2),
                    "&&" | "||" | "==" | "!=" | ";" => {
                        valid_qual = false;
                        if !is_turbofish {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let is_qualified_path =
                valid_qual && depth == 0 && tokens.get(j).is_some_and(|t| t.text() == "::");
            if is_turbofish || is_qualified_path {
                if is_turbofish {
                    out.pop();
                }
                i = j;
                continue;
            }
        }
        out.push(tokens[i].clone());
        i += 1;
    }
    out
}

fn parse_should_panic_meta(meta: &str) -> Option<AssertionOutcome> {
    let split_idx = meta
        .find(|c: char| c.is_whitespace() || matches!(c, '(' | '='))
        .unwrap_or(meta.len());
    let path = meta[..split_idx].trim();
    let rest = meta[split_idx..].trim();

    if path.rsplit("::").next() == Some("cfg_attr") {
        let args = rest.strip_prefix('(')?.strip_suffix(')')?;
        let mut depth = 0usize;
        let mut in_str = false;
        let mut escaped = false;
        let mut commas = Vec::new();
        for (idx, ch) in args.char_indices() {
            if in_str {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_str = false;
                }
                continue;
            }
            match ch {
                '"' => in_str = true,
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => commas.push(idx),
                _ => {}
            }
        }
        for (i, &start_comma) in commas.iter().enumerate() {
            let end = commas.get(i + 1).copied().unwrap_or(args.len());
            let item = args[start_comma + 1..end].trim();
            if !item.is_empty()
                && let Some(outcome) = parse_should_panic_meta(item)
            {
                return Some(outcome);
            }
        }
        return None;
    }

    if path.rsplit("::").next() != Some("should_panic") {
        return None;
    }
    if let Some(after_eq) = rest.strip_prefix('=') {
        return Some(AssertionOutcome::Throws(
            extract_rust_string_literal(after_eq.trim()).map(unquote_rust_string),
        ));
    }
    if let Some(inner) = rest.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
        && let Some(after_key) = inner.trim().strip_prefix("expected")
        && after_key
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '=')
        && let Some(after_eq) = after_key.trim_start().strip_prefix('=')
    {
        return Some(AssertionOutcome::Throws(
            extract_rust_string_literal(after_eq.trim()).map(unquote_rust_string),
        ));
    }
    Some(AssertionOutcome::Throws(None))
}

fn extract_rust_string_literal(s: &str) -> Option<&str> {
    if let Some(rest) = s.strip_prefix('r') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        let body = rest[hashes..].strip_prefix('"')?;
        let needle = format!("\"{}", "#".repeat(hashes));
        let end_rel = body.find(&needle)?;
        return Some(&s[..1 + hashes + 1 + end_rel + needle.len()]);
    }
    let body = s.strip_prefix('"')?;
    let mut escaped = false;
    for (idx, ch) in body.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(&s[..=idx + 1]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{RustBehavior, unquote_rust_string};
    use crate::ast::SyntaxTree;
    use crate::ast::item::{AssertionOutcome, BoundaryClass, FunctionBehaviorFacts, NumericValue};
    use crate::lang::LanguageFrontend;
    use crate::lang::rust::RustFrontend;
    use std::path::Path;

    #[test]
    fn should_panic_parser_handles_variants_and_rejects_lint_attrs() {
        let attrs: Vec<String> = [
            "#[should_panic]",
            "#[should_panic(expected = \"boom\")]",
            "#[should_panic(expected = r#\"raw boom\"#)]",
            "#[should_panic = \"meta value\"]",
            "#[cfg_attr(test, should_panic(expected = \"gated\"))]",
            "#[cfg_attr(test, allow(dead_code), should_panic(expected = \"second\"))]",
            "#[cfg_attr(test, should_panic, allow(dead_code))]",
            "#[allow(clippy::should_panic_without_expect)]",
            "#[doc = \"should_panic example\"]",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let mut facts = FunctionBehaviorFacts::default();
        RustBehavior::new(&mut facts).extract_should_panic_outcomes(&attrs);
        let expected = [
            None,
            Some("boom"),
            Some("raw boom"),
            Some("meta value"),
            Some("gated"),
            Some("second"),
            None,
        ]
        .map(|m| AssertionOutcome::Throws(m.map(str::to_string)));
        assert_eq!(facts.assertion_outcomes, expected);
        assert_eq!(unquote_rust_string("b'x'"), "x");
    }

    fn extract_test(src: &str) -> crate::ast::item::FunctionDecl {
        let frontend = RustFrontend::new();
        let tree = SyntaxTree::parse("src/demo.rs", "src/demo.rs", frontend.grammar(), src);
        frontend
            .extract(&tree, Path::new("."))
            .functions
            .into_iter()
            .find(|f| f.role.is_test())
            .expect("expected test fn")
    }

    #[test]
    fn handles_qualified_macros_casts_guards_and_scoped_none() {
        let b = extract_test(
            r"#[test] fn t() {
                assert!(core::matches!(run(), Err(MyErr::Bad) if check(10)));
                assert!(!core::matches!(run(), Ok(_)));
                assert_eq!(v.len() as i64 - 1, std::vec![].len() as i64);
                let (_a, _b) = (Foo::None, Option::<u8>::None);
            }",
        )
        .behavior;
        assert!(b.assertion_outcomes.contains(&AssertionOutcome::ErrResult));
        assert!(b.assertion_outcomes.contains(&AssertionOutcome::Falsy));
        for sym in ["MyErr::Bad", "Foo::None"] {
            assert!(b.domain_symbols.contains(&sym.into()));
        }
        assert!(b.boundary_literals.contains(&BoundaryClass::Null));
        assert!(
            b.boundary_literals
                .contains(&BoundaryClass::EmptyCollection)
        );
        assert!(b.numeric_literals.contains(&NumericValue::from_int(1)));
        assert!(b.numeric_literals.contains(&NumericValue::from_int(10)));
        assert!(!b.numeric_literals.contains(&NumericValue::from_int(-1)));
    }

    #[test]
    fn handles_matches_variants_function_values_and_qualified_paths() {
        let func = extract_test(
            r"#[test] fn t() {
                if matches!(e, Foo::Bar(_)) {}
                assert!(matches!(x, None));
                assert!(matches!(y, Option::None));
                assert!(matches!(r, &Ok(_)));
                assert!(matches!(r, ::core::result::Result::Ok(_)));
                assert!(matches!(f::<A, B>(), Foo::Turbo));
                assert_eq!(e, MyErr::Bad(1));
                assert_eq!(e, MyErr::MacroStruct { code: 2 });
                let _s = MyErr::StructInit { code: 1 };
                if let MyErr::StructPat { .. } = e {}
                let _m = opt.map(String::from);
                assert_eq!(opt.unwrap_or_else(Vec::new), []);
                assert!(<T as Tr>::ok());
            }",
        );
        assert!(!func.calls.iter().any(|c| c.callee == "Bar"));
        let b = &func.behavior;
        assert!(b.boundary_literals.contains(&BoundaryClass::Null));
        for sym in [
            "Foo::Bar",
            "Foo::Turbo",
            "MyErr::Bad",
            "MyErr::MacroStruct",
            "MyErr::StructInit",
            "MyErr::StructPat",
        ] {
            assert!(b.domain_symbols.contains(&sym.to_string()), "missing {sym}");
        }
        for bad in ["String::from", "Vec::new"] {
            assert!(!b.domain_symbols.contains(&bad.to_string()));
        }
        let outs = &b.assertion_outcomes;
        assert!(
            outs.contains(&AssertionOutcome::OkResult) && outs.contains(&AssertionOutcome::Truthy)
        );
        assert!(!outs.contains(&AssertionOutcome::Comparison));
    }
}
