use super::metrics::{TrivialityAnalyzer, effective_complexity};
use super::{OvertestingIndex, OvertestingRuleId, TestTargetSummary};
use crate::ast::codebase::FuncId;
use crate::config::OvertestingConfig;
use crate::diagnostic::Diagnostic;
use std::collections::HashMap;

/// Detect production targets covered by disproportionately many focused tests relative to their
/// effective cyclomatic complexity.
pub(super) fn check(
    index: &OvertestingIndex<'_>,
    summaries: &HashMap<FuncId, TestTargetSummary>,
    triviality: &mut TrivialityAnalyzer<'_>,
    cfg: &OvertestingConfig,
) -> Vec<Diagnostic> {
    if !cfg.has_valid_ratio() {
        return Vec::new();
    }
    let codebase = index.codebase();
    let mut focused_by_target: HashMap<FuncId, Vec<FuncId>> = HashMap::new();
    let mut non_ctors = Vec::new();
    let mut ctors = Vec::new();

    for func in codebase.functions() {
        if !func.decl.role.is_test() {
            continue;
        }
        let Some(summary) = summaries.get(&func.id) else {
            continue;
        };
        non_ctors.clear();
        ctors.clear();

        for &target_id in &summary.prod_targets {
            if triviality.is_trivial(target_id) {
                continue;
            }
            let target = codebase.func(target_id);
            let is_ctor_or_factory = target.is_lifecycle_constructor()
                || (!target.decl.has_self_receiver() && target.returns_owner_type());
            if is_ctor_or_factory {
                ctors.push(target_id);
            } else {
                non_ctors.push(target_id);
            }
        }

        // Shared setup constructors/factories are excluded when the test exercises another
        // non-trivial target, but kept when the test exclusively targets the constructor.
        let primary = if non_ctors.is_empty() {
            &ctors
        } else {
            &non_ctors
        };
        if primary.len() == 1 {
            focused_by_target
                .entry(primary[0])
                .or_default()
                .push(func.id);
        }
    }

    let mut targets: Vec<(FuncId, Vec<FuncId>)> = focused_by_target.into_iter().collect();
    targets.sort_by(|(a, _), (b, _)| {
        let fa = codebase.func(*a);
        let fb = codebase.func(*b);
        fa.decl.span.cmp(&fb.decl.span).then_with(|| a.cmp(b))
    });

    let rule_id = OvertestingRuleId::ExcessiveTestsForTarget.as_str();
    let mut diagnostics = Vec::new();
    for (target_id, mut test_ids) in targets {
        let count = test_ids.len();
        if count < cfg.min_excessive_tests {
            continue;
        }
        let complexity = effective_complexity(index, target_id, cfg.max_helper_depth);
        let complexity_f64 = f64::from(u32::try_from(complexity).unwrap_or(u32::MAX));
        let count_f64 = f64::from(u32::try_from(count).unwrap_or(u32::MAX));
        if count_f64 / complexity_f64 <= cfg.max_tests_per_branch {
            continue;
        }
        let budget = complexity_f64 * cfg.max_tests_per_branch;

        let target = codebase.func(target_id);
        if codebase.is_suppressed(rule_id, &target.decl.span) {
            continue;
        }

        test_ids.sort_by(|&a, &b| {
            let fa = codebase.func(a);
            let fb = codebase.func(b);
            fa.decl.span.cmp(&fb.decl.span).then_with(|| a.cmp(&b))
        });

        let target_name = target.display_name();
        let mut diag = Diagnostic::new(
            rule_id,
            cfg.advisory_severity,
            target.decl.span.clone(),
            format!(
                "function `{target_name}` has {count} focused tests for effective complexity {complexity} (budget {budget:.1})"
            ),
        )
        .with_suggestion(
            "consolidate repetitive input-variant tests into a single table-driven or parameterized test",
        );
        for test_id in test_ids {
            let test_fn = codebase.func(test_id);
            diag = diag.with_related(
                test_fn.decl.span.clone(),
                format!("focused test `{}`", test_fn.display_name()),
            );
        }
        diagnostics.push(diag);
    }

    diagnostics
}
