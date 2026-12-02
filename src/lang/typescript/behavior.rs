use super::TsNode;
use crate::ast::item::{AssertionOutcome, FunctionBehaviorFacts};
use crate::lang::common::{
    is_comment_kind, parse_numeric_literal, unquote_string_literal, unwrap_parenthesized,
};

pub(super) struct TsBehavior<'a> {
    facts: &'a mut FunctionBehaviorFacts,
}

impl<'a> TsBehavior<'a> {
    pub(super) const fn new(facts: &'a mut FunctionBehaviorFacts) -> Self {
        Self { facts }
    }

    /// Record behavioral facts for a TypeScript/TSX CST body node.
    /// Returns `true` when the caller should skip recursing into the node's children.
    pub(super) fn inspect_body_node(&mut self, node: &TsNode<'_>) -> bool {
        match node.kind().as_ref() {
            "for_statement" | "for_in_statement" | "while_statement" | "do_statement" => {
                self.facts.mark_loop();
                false
            }
            "unary_expression" => {
                let is_minus = node
                    .field("operator")
                    .or_else(|| node.children().find(|c| !c.is_named()))
                    .is_some_and(|op| op.text().trim() == "-");
                if is_minus
                    && let Some(arg) = node
                        .field("argument")
                        .map(|n| unwrap_parenthesized(n, "parenthesized_expression"))
                    && arg.kind() == "number"
                {
                    if let Some(nv) = parse_numeric_literal(&arg.text(), true, &["n"], &[]) {
                        self.facts.record_numeric(nv);
                    }
                    return true;
                }
                false
            }
            "number" => {
                if let Some(nv) = parse_numeric_literal(&node.text(), false, &["n"], &[]) {
                    self.facts.record_numeric(nv);
                }
                true
            }
            "string" => {
                if !is_non_value_string(node) {
                    self.facts
                        .record_string(unquote_string_literal(&node.text()));
                }
                true
            }
            "template_string" => {
                let has_interp = node.children().any(|c| c.kind() == "template_substitution");
                if !has_interp {
                    if !is_non_value_string(node) {
                        self.facts
                            .record_string(unquote_string_literal(&node.text()));
                    }
                    return true;
                }
                false
            }
            "true" => {
                self.facts.record_bool(true);
                true
            }
            "false" => {
                self.facts.record_bool(false);
                true
            }
            "null" | "undefined" => {
                self.facts.record_null();
                true
            }
            "array" => {
                let has_elem = node
                    .children()
                    .any(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()));
                self.facts.record_collection(!has_elem);
                false
            }
            _ => false,
        }
    }

    pub(super) fn maybe_record_domain_symbol(&mut self, raw_obj: &TsNode<'_>, field_name: &str) {
        if raw_obj.kind() != "identifier" {
            return;
        }
        let obj_text = raw_obj.text();
        let obj = obj_text.trim();
        if obj.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && !concat!(
                "Math Number Object Array JSON Date String Boolean Promise Symbol ",
                "Error TypeError RangeError SyntaxError ReferenceError AggregateError ",
                "EvalError URIError DOMException RegExp Map Set React Reflect Proxy ",
                "Intl BigInt WeakMap WeakSet WeakRef FinalizationRegistry URL ",
                "URLSearchParams Buffer Function Node Atomics SharedArrayBuffer ",
                "ArrayBuffer DataView Int8Array Uint8Array Uint8ClampedArray Int16Array ",
                "Uint16Array Int32Array Uint32Array Float32Array Float64Array ",
                "BigInt64Array BigUint64Array Headers Request Response AbortController ",
                "AbortSignal Event CustomEvent TextEncoder TextDecoder",
            )
            .split(' ')
            .any(|b| b == obj)
        {
            self.facts
                .record_domain_symbol(format!("{obj}::{field_name}"));
        }
    }

    /// Inspect an outermost TypeScript `member_expression` for property-terminal Chai assertions
    /// (e.g. `expect(x).to.be.true`, `expect(x).to.be.null`, `expect(x).not.to.exist`).
    pub(super) fn inspect_member_assertion(&mut self, member_node: &TsNode<'_>) {
        if let Some(parent) = member_node.parent() {
            if parent.kind() == "member_expression" {
                return;
            }
            if parent.kind() == "call_expression"
                && parent
                    .field("function")
                    .is_some_and(|f| f.range() == member_node.range())
            {
                return;
            }
        }
        let Some(prop) = member_node.field("property") else {
            return;
        };
        let Some(obj) = member_node.field("object") else {
            return;
        };
        let Some((negated, is_rejects)) = trace_expect_chain(obj) else {
            return;
        };
        let matcher = prop.text();
        let outcome = if is_rejects && !negated {
            AssertionOutcome::Throws(None)
        } else {
            match matcher.trim() {
                "true" | "ok" => {
                    polarity(negated, AssertionOutcome::Truthy, AssertionOutcome::Falsy)
                }
                "false" => polarity(negated, AssertionOutcome::Falsy, AssertionOutcome::Truthy),
                "null" | "undefined" => polarity(
                    negated,
                    AssertionOutcome::NullCheck,
                    AssertionOutcome::NonNullCheck,
                ),
                "exist" => polarity(
                    negated,
                    AssertionOutcome::NonNullCheck,
                    AssertionOutcome::NullCheck,
                ),
                "empty" | "NaN" | "finite" | "sealed" | "frozen" | "extensible" | "arguments" => {
                    AssertionOutcome::Other
                }
                _ => return,
            }
        };
        self.facts.record_assertion(outcome);
    }

    /// Inspect a TypeScript `call_expression` for test assertions (`expect(...).to*`, `assert.*`).
    /// Returns `true` if the call itself is an assertion-framework call.
    pub(super) fn inspect_ts_call(&mut self, call_node: &TsNode<'_>) -> bool {
        let Some(func) = call_node.field("function") else {
            return false;
        };
        if is_expect_callee(&func) {
            return true;
        }
        if is_assert_root(&func) {
            self.facts.record_assertion(AssertionOutcome::Truthy);
            return true;
        }
        if func.kind() != "member_expression" {
            return false;
        }
        let Some(prop) = func.field("property") else {
            return false;
        };
        let matcher = prop.text();
        let matcher = matcher.trim();
        let Some(obj) = func.field("object") else {
            return false;
        };

        if is_expect_callee(&obj) && matches!(matcher, "assertions" | "hasAssertions") {
            self.facts.record_assertion(AssertionOutcome::Other);
            return true;
        }

        if is_assert_root(&obj) {
            let outcome = match matcher {
                "equal" | "strictEqual" | "deepEqual" | "deepStrictEqual" | "sameMembers"
                | "sameDeepMembers" => AssertionOutcome::Equality,
                "notEqual" | "notStrictEqual" | "notDeepEqual" | "notDeepStrictEqual" => {
                    AssertionOutcome::Inequality
                }
                "throws" | "rejects" => {
                    AssertionOutcome::Throws(extract_throw_arg_at(call_node, 1))
                }
                "doesNotThrow" | "doesNotReject" => AssertionOutcome::NoThrow,
                "ok" | "isOk" | "isTrue" => AssertionOutcome::Truthy,
                "isFalse" | "isNotOk" | "notOk" => AssertionOutcome::Falsy,
                "isNull" | "isUndefined" => AssertionOutcome::NullCheck,
                "isNotNull" | "isDefined" | "exists" => AssertionOutcome::NonNullCheck,
                "include" | "deepInclude" | "match" => AssertionOutcome::Contains,
                "notInclude" | "notDeepInclude" | "notMatch" => AssertionOutcome::NotContains,
                "isAbove" | "isBelow" | "isAtLeast" | "isAtMost" => AssertionOutcome::Comparison,
                _ => AssertionOutcome::Other,
            };
            self.facts.record_assertion(outcome);
            return true;
        }

        let Some((negated, is_rejects)) = trace_expect_chain(obj) else {
            return false;
        };
        self.record_expect_matcher(call_node, matcher, negated, is_rejects);
        true
    }

    fn record_expect_matcher(
        &mut self,
        call_node: &TsNode<'_>,
        matcher: &str,
        negated: bool,
        is_rejects: bool,
    ) {
        if is_rejects && !negated {
            let arg = if matches!(
                matcher,
                "toThrow" | "toThrowError" | "toMatch" | "throw" | "throws" | "Throw"
            ) {
                extract_throw_arg_at(call_node, 0)
            } else {
                None
            };
            self.facts.record_assertion(AssertionOutcome::Throws(arg));
            return;
        }
        let outcome = match matcher {
            "toBe" | "toEqual" | "toStrictEqual" | "toMatchObject" | "equal" | "equals" | "eq"
            | "eql" | "eqls" => polarity(
                negated,
                AssertionOutcome::Equality,
                AssertionOutcome::Inequality,
            ),
            "toBeTruthy" => polarity(negated, AssertionOutcome::Truthy, AssertionOutcome::Falsy),
            "toBeFalsy" => polarity(negated, AssertionOutcome::Falsy, AssertionOutcome::Truthy),
            "toBeNull" | "toBeUndefined" | "toBeNil" => polarity(
                negated,
                AssertionOutcome::NullCheck,
                AssertionOutcome::NonNullCheck,
            ),
            "toBeDefined" => polarity(
                negated,
                AssertionOutcome::NonNullCheck,
                AssertionOutcome::NullCheck,
            ),
            "toThrow" | "toThrowError" | "throw" | "throws" | "Throw" => {
                if negated {
                    AssertionOutcome::NoThrow
                } else {
                    AssertionOutcome::Throws(extract_throw_arg_at(call_node, 0))
                }
            }
            "toBeGreaterThan"
            | "toBeGreaterThanOrEqual"
            | "toBeLessThan"
            | "toBeLessThanOrEqual"
            | "above"
            | "gt"
            | "greaterThan"
            | "below"
            | "lt"
            | "lessThan"
            | "least"
            | "gte"
            | "most"
            | "lte"
            | "within" => AssertionOutcome::Comparison,
            "toContain" | "toContainEqual" | "toMatch" | "include" | "includes" | "contain"
            | "contains" | "match" => polarity(
                negated,
                AssertionOutcome::Contains,
                AssertionOutcome::NotContains,
            ),
            _ => AssertionOutcome::Other,
        };
        self.facts.record_assertion(outcome);
    }
}

fn polarity(negated: bool, pos: AssertionOutcome, neg: AssertionOutcome) -> AssertionOutcome {
    if negated { neg } else { pos }
}

fn is_non_value_string(node: &TsNode<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind().as_ref() {
        "pair" => parent
            .field("key")
            .is_some_and(|k| k.range() == node.range()),
        "property_signature" | "public_field_definition" | "method_definition" => parent
            .field("name")
            .is_some_and(|n| n.range() == node.range()),
        "expression_statement" => {
            parent
                .children()
                .filter(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()))
                .count()
                == 1
        }
        "arguments" => parent.parent().is_some_and(|call| {
            call.kind() == "call_expression"
                && call.field("function").is_some_and(|f| {
                    f.kind() == "import"
                        || (f.kind() == "identifier" && f.text().trim() == "require")
                })
        }),
        _ => false,
    }
}

fn is_expect_callee(func: &TsNode<'_>) -> bool {
    match func.kind().as_ref() {
        "identifier" => func.text().trim() == "expect",
        "member_expression" => {
            let Some(obj) = func.field("object") else {
                return false;
            };
            let Some(prop) = func.field("property") else {
                return false;
            };
            let prop_txt = prop.text();
            let prop_name = prop_txt.trim();
            if obj.kind() == "identifier" {
                let obj_txt = obj.text();
                let obj_name = obj_txt.trim();
                (obj_name == "expect" && prop_name == "soft")
                    || (obj_name == "chai" && prop_name == "expect")
            } else if prop_name == "soft" && obj.kind() == "member_expression" {
                obj.field("object")
                    .is_some_and(|o| o.kind() == "identifier" && o.text().trim() == "chai")
                    && obj
                        .field("property")
                        .is_some_and(|p| p.text().trim() == "expect")
            } else {
                false
            }
        }
        _ => false,
    }
}

fn is_assert_root(obj: &TsNode<'_>) -> bool {
    match obj.kind().as_ref() {
        "identifier" => obj.text().trim() == "assert",
        "member_expression" => {
            let Some(inner) = obj.field("object") else {
                return false;
            };
            let Some(prop) = obj.field("property") else {
                return false;
            };
            if inner.kind() != "identifier" {
                return false;
            }
            let inner_txt = inner.text();
            let prop_txt = prop.text();
            matches!(
                (inner_txt.trim(), prop_txt.trim()),
                ("chai", "assert") | ("assert", "strict")
            )
        }
        _ => false,
    }
}

fn trace_expect_chain(mut cur: TsNode<'_>) -> Option<(bool, bool)> {
    let mut negated = false;
    let mut is_rejects = false;
    loop {
        match cur.kind().as_ref() {
            "call_expression" => {
                return cur
                    .field("function")
                    .is_some_and(|f| is_expect_callee(&f))
                    .then_some((negated, is_rejects));
            }
            "member_expression" => {
                let prop = cur.field("property")?;
                match prop.text().trim() {
                    "not" => negated = !negated,
                    "rejects" => is_rejects = true,
                    _ => {}
                }
                cur = cur.field("object")?;
            }
            _ => return None,
        }
    }
}

fn extract_throw_arg_at(call_node: &TsNode<'_>, index: usize) -> Option<String> {
    let arg = call_node.field("arguments").and_then(|args| {
        args.children()
            .filter(|c| c.is_named() && !is_comment_kind(c.kind().as_ref()))
            .nth(index)
    })?;
    match arg.kind().as_ref() {
        "string" => Some(unquote_string_literal(&arg.text())),
        "template_string" if !arg.children().any(|c| c.kind() == "template_substitution") => {
            Some(unquote_string_literal(&arg.text()))
        }
        "regex" | "identifier" | "member_expression" => Some(arg.text().trim().to_string()),
        "new_expression" => arg
            .field("constructor")
            .map(|c| c.text().trim().to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::SyntaxTree;
    use crate::lang::LanguageFrontend;
    use crate::lang::typescript::TypeScriptFrontend;
    use std::path::Path;

    fn parse_ts_test_facts(src: &str) -> FunctionBehaviorFacts {
        let frontend = TypeScriptFrontend::new();
        let tree = SyntaxTree::parse(
            "src/demo.test.ts",
            "src/demo.test.ts",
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
    fn handles_chai_assertions_assert_aliases_and_rejects() {
        let chai = parse_ts_test_facts(
            r#"
            it("chai assertions", async () => {
                chai.expect(result).to.have.deep.own.equal(1);
                expect(run).to.not.throw();
                expect(flag).to.be.true;
                expect(val).to.be.null;
                expect(val).not.to.be.undefined;
                expect(item).to.exist;
                expect(count).not.toBeGreaterThan(5);
                await expect(pending()).rejects.toBe(42);
                await expect(pending()).rejects.toThrow("boom");
                chai.assert.isFalse(flag);
                assert.strict.equal(a, b);
            });
            "#,
        );
        for expected in [
            AssertionOutcome::Equality,
            AssertionOutcome::NoThrow,
            AssertionOutcome::Truthy,
            AssertionOutcome::Falsy,
            AssertionOutcome::NullCheck,
            AssertionOutcome::NonNullCheck,
            AssertionOutcome::Comparison,
            AssertionOutcome::Throws(None),
            AssertionOutcome::Throws(Some("boom".to_string())),
        ] {
            assert!(
                chai.assertion_outcomes.contains(&expected),
                "missing {expected:?} in {:?}",
                chai.assertion_outcomes
            );
        }
        assert!(
            !chai
                .assertion_outcomes
                .contains(&AssertionOutcome::Throws(Some("42".to_string())))
        );
    }

    #[test]
    fn excludes_type_context_non_value_strings_and_prod_expect_calls() {
        let test_facts = parse_ts_test_facts(
            r#"
            it("noise filtering", () => {
                "use strict";
                const mod = require("./dep");
                const obj = { "keyOnly": "realVal" };
                function helper<T extends typeof Foo.bar = typeof Baz.qux>(x: T) { return x; }
                const v = raw as typeof Alpha.beta;
                const w = raw satisfies typeof Gamma.delta;
                expect(helper(v)).toBe(obj["keyOnly"] || mod || w);
            });
            "#,
        );
        assert!(
            test_facts.domain_symbols.is_empty(),
            "type context symbols leaked: {:?}",
            test_facts.domain_symbols
        );
        assert!(test_facts.string_literals.contains(&"realVal".to_string()));
        for noise in ["use strict", "./dep", "keyOnly"] {
            assert!(
                !test_facts.string_literals.contains(&noise.to_string()),
                "non-value string leaked: {noise} in {:?}",
                test_facts.string_literals
            );
        }

        let frontend = TypeScriptFrontend::new();
        let prod_src = r"
            export function parseExpr() {
                expect(Token.RParen);
                assert(ready);
            }
        ";
        let tree = SyntaxTree::parse(
            "src/parser.ts",
            "src/parser.ts",
            frontend.grammar(),
            prod_src,
        );
        let file = frontend.extract(&tree, Path::new("."));
        let parse_fn = file
            .functions
            .iter()
            .find(|f| f.name == "parseExpr")
            .expect("parseExpr");
        assert_eq!(parse_fn.behavior.assertion_outcomes, Vec::new());
        assert!(parse_fn.calls.iter().all(|c| !c.is_assertion));
    }
}
