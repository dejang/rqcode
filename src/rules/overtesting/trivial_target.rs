use super::metrics::TrivialityAnalyzer;
use super::{OvertestingIndex, OvertestingRuleId, TestTargetSummary};
use crate::ast::codebase::FuncId;
use crate::config::OvertestingConfig;
use crate::diagnostic::Diagnostic;
use std::collections::HashMap;

/// Detect executable tests whose reachable production targets are all structurally trivial
/// (bare getters, setters, constructors, identity/constant functions, or trivial passthroughs).
pub(super) fn check(
    index: &OvertestingIndex<'_>,
    summaries: &HashMap<FuncId, TestTargetSummary>,
    triviality: &mut TrivialityAnalyzer<'_>,
    cfg: &OvertestingConfig,
) -> Vec<Diagnostic> {
    let codebase = index.codebase();
    let rule_id = OvertestingRuleId::TrivialTestTarget.as_str();
    let mut diagnostics = Vec::new();
    let mut target_ids = Vec::new();
    let mut names = Vec::new();
    let mut related = Vec::new();

    for func in codebase.functions() {
        if !func.decl.role.is_test() {
            continue;
        }
        let Some(summary) = summaries.get(&func.id) else {
            continue;
        };
        if summary.prod_targets.is_empty() || summary.has_external_imported_call {
            continue;
        }
        let mut all_trivial = true;
        for &target_id in &summary.prod_targets {
            if !triviality.is_trivial(target_id) {
                all_trivial = false;
                break;
            }
        }
        if !all_trivial || codebase.is_suppressed(rule_id, &func.decl.span) {
            continue;
        }

        target_ids.clear();
        target_ids.extend(summary.prod_targets.iter().copied());
        target_ids.sort_by(|&a, &b| {
            let fa = codebase.func(a);
            let fb = codebase.func(b);
            fa.decl.span.cmp(&fb.decl.span).then_with(|| a.cmp(&b))
        });

        names.clear();
        related.clear();
        for &target_id in &target_ids {
            let target = codebase.func(target_id);
            let target_name = target.display_name();
            related.push((
                target.decl.span.clone(),
                format!("trivial target `{target_name}`"),
            ));
            names.push(format!("`{target_name}`"));
        }

        let test_name = func.display_name();
        let mut diag = Diagnostic::new(
            rule_id,
            cfg.advisory_severity,
            func.decl.span.clone(),
            format!(
                "test `{test_name}` only exercises trivial production code ({})",
                names.join(", ")
            ),
        )
        .with_suggestion(
            "test meaningful business logic or edge cases instead of bare accessors or passthroughs",
        );
        for (span, label) in related.drain(..) {
            diag = diag.with_related(span, label);
        }
        diagnostics.push(diag);
    }

    diagnostics
}
