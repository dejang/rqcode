use super::SwiftNode;
use super::expr;
use super::syntax;
use crate::ast::item::{AssertionOutcome, FunctionBehaviorFacts};
use crate::lang::common::{is_comment_kind, parse_numeric_literal, unquote_string_literal};

pub(super) fn is_swift_assertion_name(name: &str) -> bool {
    name.starts_with("XCTAssert")
        || matches!(
            name,
            "XCTFail" | "XCTUnwrap" | "XCTExpectFailure" | "withKnownIssue" | "confirmation"
        )
}

pub(super) fn is_swift_scoped_assertion(prefix: &str, member: &str) -> bool {
    let tail = prefix.rsplit("::").next().unwrap_or(prefix);
    (tail == "Issue" && member == "record")
        || (tail == "Testing" && matches!(member, "withKnownIssue" | "confirmation"))
}

pub(super) struct SwiftBehavior<'a> {
    facts: &'a mut FunctionBehaviorFacts,
}

impl<'a> SwiftBehavior<'a> {
    pub(super) const fn new(facts: &'a mut FunctionBehaviorFacts) -> Self {
        Self { facts }
    }

    /// Record behavioral facts for a Swift CST body node.
    /// Returns `true` when the caller should skip recursing into the node's children.
    pub(super) fn inspect_body_node(&mut self, node: &SwiftNode<'_>) -> bool {
        match node.kind().as_ref() {
            "for_statement" | "while_statement" | "repeat_while_statement" => {
                self.facts.mark_loop();
                false
            }
            "prefix_expression" => {
                let op = node.field("operation").map(|o| o.text());
                if let Some(raw_target) = node.field("target") {
                    if op.as_deref().is_some_and(|s| s.trim() == ".")
                        && raw_target.kind() == "simple_identifier"
                    {
                        let name = raw_target.text();
                        let trimmed = name.trim();
                        if trimmed == "none" {
                            self.facts.record_null();
                        } else if !trimmed.is_empty() {
                            self.facts.record_domain_symbol(format!(".{trimmed}"));
                        }
                        return true;
                    }
                    if op.as_deref().is_some_and(|s| s.trim() == "-")
                        && self.try_record_negated_numeric(raw_target)
                    {
                        return true;
                    }
                }
                false
            }
            "integer_literal" | "real_literal" | "hex_literal" | "oct_literal" | "bin_literal" => {
                if let Some(nv) = parse_numeric_literal(&node.text(), false, &[], &[]) {
                    self.facts.record_numeric(nv);
                }
                true
            }
            "line_string_literal" | "multi_line_string_literal" | "raw_string_literal" => {
                let interp = if node.kind() == "raw_string_literal" {
                    "raw_str_interpolation"
                } else {
                    "interpolated_expression"
                };
                if !node.children().any(|c| c.kind() == interp) {
                    self.facts
                        .record_string(unquote_string_literal(&node.text()));
                    return true;
                }
                false
            }
            "boolean_literal" => {
                self.facts.record_bool(node.text().trim() == "true");
                true
            }
            "nil_literal" => {
                self.facts.record_null();
                true
            }
            "nil" if !node.is_named() => {
                self.facts.record_null();
                true
            }
            "array_literal" | "dictionary_literal" => {
                let has_elem = node
                    .children()
                    .any(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()));
                self.facts.record_collection(!has_elem);
                false
            }
            "macro_invocation" => {
                let macro_name = node
                    .children()
                    .find(|c| c.kind() == "simple_identifier")
                    .map(|id| id.text().trim().to_string());
                match macro_name.as_deref() {
                    Some("expect" | "require") => self.inspect_swift_testing_assertion(
                        node,
                        macro_name.as_deref() == Some("require"),
                    ),
                    Some(
                        "file" | "fileID" | "filePath" | "line" | "column" | "function"
                        | "dsohandle" | "selector" | "keyPath" | "available" | "unavailable"
                        | "warning" | "error" | "colorLiteral" | "imageLiteral" | "fileLiteral",
                    )
                    | None => {}
                    Some(_) => self.facts.mark_opaque_assertion_site(),
                }
                false
            }
            _ => false,
        }
    }

    fn try_record_negated_numeric(&mut self, mut target: SwiftNode<'_>) -> bool {
        while let Some(inner) = syntax::unwrap_parenthesized_tuple(&target) {
            target = inner;
        }
        if matches!(
            target.kind().as_ref(),
            "integer_literal" | "real_literal" | "hex_literal" | "oct_literal" | "bin_literal"
        ) {
            if let Some(nv) = parse_numeric_literal(&target.text(), true, &[], &[]) {
                self.facts.record_numeric(nv);
            }
            return true;
        }
        false
    }

    pub(super) fn maybe_record_nav_domain_symbol(&mut self, node: &SwiftNode<'_>) {
        let Some(target) = node.field("target") else {
            return;
        };
        if target.kind() != "simple_identifier" {
            return;
        }
        let obj = target.text();
        let obj = obj.trim();
        if syntax::is_uppercase_ident(obj)
            && !concat!(
                "Self Error Swift Issue MainActor Int Int64 Int32 Int16 Int8 ",
                "UInt UInt64 UInt32 UInt16 UInt8 Double Float CGFloat Decimal ",
                "Duration String Character Bool Array Set Dictionary Optional ",
                "Result Date URL URLSession Data UUID Bundle Calendar Locale ",
                "TimeZone ProcessInfo DispatchQueue FileManager Task ",
                "NotificationCenter UserDefaults",
            )
            .split(' ')
            .any(|b| b == obj)
            && let Some(member) = syntax::extract_navigation_member(node)
            && member != "self"
        {
            self.facts.record_domain_symbol(format!("{obj}.{member}"));
        }
    }

    /// Inspect a Swift `call_expression` for `-(literal)` or `XCTAssert*`/`XCTFail`/`XCTUnwrap`.
    /// Returns `true` when the entire call was consumed (parenthesized negated numeric literal).
    pub(super) fn inspect_swift_call(&mut self, call_node: &SwiftNode<'_>) -> bool {
        if call_node
            .children()
            .next()
            .is_some_and(|first| !first.is_named() && first.text().trim() == "-")
            && let Some(args) = find_value_arguments(call_node)
        {
            let mut val_args = args.children().filter(|c| c.kind() == "value_argument");
            if let Some(first_arg) = val_args.next()
                && val_args.next().is_none()
                && let Some(expr) = extract_value_arg_expr(&first_arg)
                && self.try_record_negated_numeric(expr)
            {
                return true;
            }
        }
        let Some(callee) = call_node.children().find(SwiftNode::is_named) else {
            return false;
        };
        if callee.kind() == "navigation_expression"
            && let Some(member) = syntax::extract_navigation_member(&callee)
            && let Some(raw_target) = callee.field("target")
        {
            let target = expr::unwrap_transparent_callee(&raw_target);
            let prefix = if target.kind() == "simple_identifier" {
                Some(target.text().into_owned())
            } else if target.kind() == "navigation_expression" {
                expr::extract_qualified_type_path(&target)
            } else {
                None
            };
            if let Some(p) = prefix
                && is_swift_scoped_assertion(&p, &member)
            {
                self.facts.record_assertion(AssertionOutcome::Other);
                return false;
            }
        }
        let callee_text = callee.text();
        let name = callee_text.trim();
        if !is_swift_assertion_name(name) {
            return false;
        }
        let outcome = match name {
            "XCTAssertEqual" | "XCTAssertIdentical" => {
                if compares_nil_in_first_two_args(call_node) {
                    AssertionOutcome::NullCheck
                } else {
                    AssertionOutcome::Equality
                }
            }
            "XCTAssertNotEqual" | "XCTAssertNotIdentical" => {
                if compares_nil_in_first_two_args(call_node) {
                    AssertionOutcome::NonNullCheck
                } else {
                    AssertionOutcome::Inequality
                }
            }
            "XCTAssertNil" => AssertionOutcome::NullCheck,
            "XCTAssertNotNil" | "XCTUnwrap" => AssertionOutcome::NonNullCheck,
            "XCTAssertGreaterThan"
            | "XCTAssertGreaterThanOrEqual"
            | "XCTAssertLessThan"
            | "XCTAssertLessThanOrEqual" => AssertionOutcome::Comparison,
            "XCTAssertThrowsError" => AssertionOutcome::Throws(None),
            "XCTAssertNoThrow" => AssertionOutcome::NoThrow,
            "XCTAssertTrue" | "XCTAssert" => nth_call_arg_expr(call_node, 0)
                .map_or(AssertionOutcome::Truthy, |expr| {
                    classify_bool_expr(&expr, false)
                }),
            "XCTAssertFalse" => nth_call_arg_expr(call_node, 0)
                .map_or(AssertionOutcome::Falsy, |expr| {
                    classify_bool_expr(&expr, true)
                }),
            _ => AssertionOutcome::Other,
        };
        self.facts.record_assertion(outcome);
        false
    }

    fn inspect_swift_testing_assertion(&mut self, node: &SwiftNode<'_>, is_require: bool) {
        if let Some(args) = find_value_arguments(node) {
            for arg in args.children().filter(|c| c.kind() == "value_argument") {
                let is_throws = arg
                    .children()
                    .find(|c| c.kind() == "value_argument_label")
                    .is_some_and(|l| l.text().trim() == "throws");
                if is_throws {
                    let val_node = extract_value_arg_expr(&arg);
                    let outcome = match val_node.filter(|v| v.kind() != "lambda_literal") {
                        Some(v) => {
                            let raw = v.text();
                            let mut compact = String::with_capacity(raw.len());
                            for word in raw.split_whitespace() {
                                if !compact.is_empty() {
                                    compact.push(' ');
                                }
                                compact.push_str(word);
                            }
                            let stripped = compact.strip_suffix(".self").unwrap_or(&compact).trim();
                            let unwrapped = stripped
                                .strip_prefix('(')
                                .and_then(|s| s.strip_suffix(')'))
                                .map_or(stripped, str::trim);
                            match unwrapped {
                                "Never" => AssertionOutcome::NoThrow,
                                "Error" | "Swift.Error" | "any Error" | "any Swift.Error" | "" => {
                                    AssertionOutcome::Throws(None)
                                }
                                specific => AssertionOutcome::Throws(Some(specific.to_string())),
                            }
                        }
                        None => AssertionOutcome::Throws(None),
                    };
                    self.facts.record_assertion(outcome);
                    return;
                }
            }
        }
        if let Some(suffix) = node.children().find(|c| c.kind() == "call_suffix") {
            let mut stage = 0u8;
            for child in suffix
                .children()
                .filter(|c| !is_comment_kind(c.kind().as_ref()))
            {
                if stage == 2 && child.kind() == "lambda_literal" {
                    self.facts.record_assertion(AssertionOutcome::Throws(None));
                    return;
                }
                if stage == 1 && !child.is_named() && child.text().trim() == ":" {
                    stage = 2;
                } else if matches!(
                    child.kind().as_ref(),
                    "simple_identifier" | "value_argument_label"
                ) && child.text().trim() == "throws"
                {
                    stage = 1;
                } else {
                    stage = 0;
                }
            }
        }
        if is_require {
            let mut cur = node.parent();
            let mut consumed = false;
            while let Some(parent) = cur {
                match parent.kind().as_ref() {
                    "try_expression" | "await_expression" => {
                        cur = parent.parent();
                    }
                    "tuple_expression" if syntax::unwrap_parenthesized_tuple(&parent).is_some() => {
                        cur = parent.parent();
                    }
                    "statements" | "function_body" | "lambda_literal" | "switch_entry"
                    | "source_file" => break,
                    _ => {
                        consumed = true;
                        break;
                    }
                }
            }
            if consumed {
                self.facts.record_assertion(AssertionOutcome::NonNullCheck);
                return;
            }
        }
        if let Some(expr) = nth_call_arg_expr(node, 0) {
            self.facts
                .record_assertion(classify_bool_expr(&expr, false));
        } else {
            self.facts.record_assertion(AssertionOutcome::Other);
        }
    }
}

fn find_value_arguments<'a>(node: &SwiftNode<'a>) -> Option<SwiftNode<'a>> {
    for child in node.children() {
        if child.kind() == "value_arguments" {
            return Some(child);
        }
        if matches!(child.kind().as_ref(), "call_suffix" | "constructor_suffix")
            && let Some(args) = child.children().find(|c| c.kind() == "value_arguments")
        {
            return Some(args);
        }
    }
    None
}

fn extract_value_arg_expr<'a>(arg: &SwiftNode<'a>) -> Option<SwiftNode<'a>> {
    arg.field("value").or_else(|| {
        arg.children().find(|c| {
            c.is_named()
                && c.kind() != "value_argument_label"
                && !is_comment_kind(c.kind().as_ref())
        })
    })
}

fn nth_call_arg_expr<'a>(node: &SwiftNode<'a>, index: usize) -> Option<SwiftNode<'a>> {
    let args = find_value_arguments(node)?;
    let arg = args
        .children()
        .filter(|c| c.kind() == "value_argument")
        .nth(index)?;
    extract_value_arg_expr(&arg)
}

fn is_nil_expr(node: &SwiftNode<'_>) -> bool {
    if let Some(inner) = syntax::unwrap_parenthesized_tuple(node) {
        return is_nil_expr(&inner);
    }
    if matches!(node.kind().as_ref(), "try_expression" | "await_expression")
        && let Some(inner) = expr::unwrap_expr_child(node)
    {
        return is_nil_expr(&inner);
    }
    node.kind() == "nil_literal" || (!node.is_named() && node.kind() == "nil")
}

fn compares_nil_in_first_two_args(call_node: &SwiftNode<'_>) -> bool {
    nth_call_arg_expr(call_node, 0).is_some_and(|e| is_nil_expr(&e))
        || nth_call_arg_expr(call_node, 1).is_some_and(|e| is_nil_expr(&e))
}

fn classify_bool_expr(expr: &SwiftNode<'_>, negated: bool) -> AssertionOutcome {
    if let Some(inner) = syntax::unwrap_parenthesized_tuple(expr) {
        return classify_bool_expr(&inner, negated);
    }
    if matches!(expr.kind().as_ref(), "try_expression" | "await_expression")
        && let Some(inner) = expr::unwrap_expr_child(expr)
    {
        return classify_bool_expr(&inner, negated);
    }
    match expr.kind().as_ref() {
        "equality_expression" => {
            let op = expr
                .children()
                .find(|c| !c.is_named() && matches!(c.text().trim(), "==" | "!=" | "===" | "!=="))
                .map(|c| c.text().trim().to_string());
            let is_eq = match op.as_deref() {
                Some("==" | "===") => true,
                Some("!=" | "!==") => false,
                _ => return AssertionOutcome::Other,
            };
            let effective_eq = if negated { !is_eq } else { is_eq };
            let compares_nil = expr.children().any(|c| is_nil_expr(&c));
            match (compares_nil, effective_eq) {
                (true, true) => AssertionOutcome::NullCheck,
                (true, false) => AssertionOutcome::NonNullCheck,
                (false, true) => AssertionOutcome::Equality,
                (false, false) => AssertionOutcome::Inequality,
            }
        }
        "comparison_expression" => AssertionOutcome::Comparison,
        "prefix_expression"
            if expr
                .field("operation")
                .is_some_and(|op| op.text().trim() == "!") =>
        {
            expr.field("target").map_or_else(
                || {
                    if negated {
                        AssertionOutcome::Truthy
                    } else {
                        AssertionOutcome::Falsy
                    }
                },
                |target| classify_bool_expr(&target, !negated),
            )
        }
        _ if negated => AssertionOutcome::Falsy,
        _ => AssertionOutcome::Truthy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::SyntaxTree;
    use crate::ast::item::{BoundaryClass, NumericValue};
    use crate::lang::LanguageFrontend;
    use crate::lang::swift::SwiftFrontend;
    use std::path::Path;

    fn parse_swift_test_facts(src: &str) -> FunctionBehaviorFacts {
        let frontend = SwiftFrontend::new();
        let tree = SyntaxTree::parse(
            "Tests/DemoTests.swift",
            "Tests/DemoTests.swift",
            frontend.grammar(),
            src,
        );
        let file = frontend.extract(&tree, Path::new("."));
        let mut behavior = file
            .functions
            .into_iter()
            .find(|f| f.role.is_test())
            .expect("expected test function")
            .behavior;
        behavior.finish();
        behavior
    }

    #[test]
    fn parses_swift_testing_throws_try_equality_and_require_unwrap() {
        let throws = parse_swift_test_facts(
            r"
            @Test func rejectsBadInput() {
                #expect(throws: MyError.self) { try run() }
                #expect(throws: ( any Error ).self) { try run() }
                #expect(throws: (any Swift.Error).self) { try run() }
            }
            ",
        );
        assert!(
            throws
                .assertion_outcomes
                .contains(&AssertionOutcome::Throws(Some("MyError".into())))
        );
        assert!(
            throws
                .assertion_outcomes
                .contains(&AssertionOutcome::Throws(None))
        );

        let trailing_throws = parse_swift_test_facts(
            r"
            @Test func trailingThrowsClosure() {
                #expect { try run() } throws: { err in err is MyError }
            }
            ",
        );
        assert_eq!(
            trailing_throws.assertion_outcomes,
            vec![AssertionOutcome::Throws(None)]
        );

        let xct = parse_swift_test_facts(
            r"
            final class DemoTests: XCTestCase {
                func testComparisonsAndNil() throws {
                    XCTAssertTrue(try compute() == 42)
                    XCTAssertEqual(findItem(), nil)
                    XCTAssertNotEqual(findItem(), nil)
                    XCTAssertFalse(count < 10)
                }
            }
            ",
        );
        for expected in [
            AssertionOutcome::Equality,
            AssertionOutcome::NullCheck,
            AssertionOutcome::NonNullCheck,
            AssertionOutcome::Comparison,
        ] {
            assert!(
                xct.assertion_outcomes.contains(&expected),
                "missing {expected:?} in {:?}",
                xct.assertion_outcomes
            );
        }

        let require_bindings = parse_swift_test_facts(
            r"
            @Test func unwrapsOptional() throws {
                let v = try #require(findItem())
                guard let g = try #require(findItem()) else { return }
                if let h = try #require(findItem()) {
                    #expect(h > 0)
                }
                #expect(v > 0)
                #expect(g > 0)
            }
            ",
        );
        assert!(
            require_bindings
                .assertion_outcomes
                .contains(&AssertionOutcome::NonNullCheck)
        );
        assert!(
            !require_bindings
                .assertion_outcomes
                .contains(&AssertionOutcome::Truthy)
        );

        let require_bool = parse_swift_test_facts(
            r"
            @Test func checksCondition() throws {
                try #require(isReady())
            }
            ",
        );
        assert!(
            require_bool
                .assertion_outcomes
                .contains(&AssertionOutcome::Truthy)
        );
    }

    #[test]
    fn handles_shorthand_none_negated_literals_and_raw_strings() {
        let b = parse_swift_test_facts(
            r##"
            @Test func literals() {
                let opt: Int? = .none
                let neg = -(42)
                let neg2 = -7
                let raw = #"hello"#
                let multi = """
                    line1
                    line2
                    """
                #expect(opt == nil)
                #expect(neg < neg2)
                #expect(raw == multi)
            }
            "##,
        );
        assert!(b.boundary_literals.contains(&BoundaryClass::Null));
        assert!(!b.domain_symbols.contains(&".none".to_string()));
        assert!(b.numeric_literals.contains(&NumericValue::from_int(-42)));
        assert!(b.numeric_literals.contains(&NumericValue::from_int(-7)));
        assert!(!b.numeric_literals.contains(&NumericValue::from_int(42)));
        assert!(b.string_literals.contains(&"hello".to_string()));
        assert!(b.string_literals.contains(&"line1\nline2".to_string()));
    }
}
