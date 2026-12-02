use super::{OvertestingIndex, OvertestingRuleId};
use crate::ast::codebase::FuncId;
use crate::ast::item::CallKind;
use crate::config::OvertestingConfig;
use crate::diagnostic::Diagnostic;
use std::collections::{HashMap, HashSet, VecDeque};

/// Detect executable tests that perform zero assertions directly or through reachable
/// same-language test-code helpers.
pub(super) fn check(index: &OvertestingIndex<'_>, cfg: &OvertestingConfig) -> Vec<Diagnostic> {
    let codebase = index.codebase();
    let mut test_callers: HashMap<FuncId, Vec<FuncId>> = HashMap::new();
    let mut reaches_assertion = HashSet::new();
    let mut queue = VecDeque::new();

    for func in codebase.functions() {
        if !index.is_test_code(func) {
            continue;
        }
        let has_unresolved_assertion = func.decl.calls.iter().enumerate().any(|(idx, call)| {
            func.resolved_callees.get(idx).copied().flatten().is_none()
                && matches!(
                    call.kind,
                    CallKind::Free | CallKind::Scoped | CallKind::SameModule
                )
                && (call.callee.starts_with("assert_")
                    || call.callee.starts_with("debug_assert_")
                    || call
                        .callee
                        .strip_prefix("assert")
                        .or_else(|| call.callee.strip_prefix("expect"))
                        .is_some_and(|rest| {
                            rest.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                        }))
        });
        if (func.has_any_assertion()
            || func.decl.behavior.has_opaque_assertion_site
            || has_unresolved_assertion)
            && reaches_assertion.insert(func.id)
        {
            queue.push_back(func.id);
        }

        let caller_lang = codebase.file(func.file_id).language;
        for &callee_id in func.resolved_callees.iter().flatten() {
            let callee = codebase.func(callee_id);
            if index.is_test_code(callee) && codebase.file(callee.file_id).language == caller_lang {
                test_callers.entry(callee_id).or_default().push(func.id);
            }
        }
    }

    // Reverse BFS over the test-code call graph handles helper cycles and diamond DAGs
    // without recursion-order memoization hazards.
    while let Some(asserting_id) = queue.pop_front() {
        if let Some(callers) = test_callers.get(&asserting_id) {
            for &caller_id in callers {
                if reaches_assertion.insert(caller_id) {
                    queue.push_back(caller_id);
                }
            }
        }
    }

    let rule_id = OvertestingRuleId::AssertionFreeTest.as_str();
    let mut diagnostics = Vec::new();
    for func in codebase.functions() {
        if !func.decl.role.is_test() || reaches_assertion.contains(&func.id) {
            continue;
        }
        if codebase.is_suppressed(rule_id, &func.decl.span) {
            continue;
        }
        let name = func.display_name();
        diagnostics.push(
            Diagnostic::new(
                rule_id,
                cfg.severity,
                func.decl.span.clone(),
                format!("test `{name}` performs no assertions (directly or via test helpers)"),
            )
            .with_suggestion(
                "add an explicit assertion verifying observable behavior, or remove this smoke test",
            ),
        );
    }
    diagnostics
}
