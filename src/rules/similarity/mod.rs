mod behavioral;
mod signatures;

use crate::ast::LanguageId;
use crate::ast::codebase::{Codebase, FuncId, IndexedFunc};
use crate::ast::item::BoundaryClass;
use crate::ast::similarity::SimilarityCorpus;
use crate::config::{Config, SimilarityConfig};
use crate::diagnostic::Diagnostic;
use crate::rules::Rule;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

/// Diagnostic IDs emitted by [`SimilarityRule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimilarityRuleId {
    DuplicateFunction,
    OverlappingTests,
}

impl SimilarityRuleId {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DuplicateFunction => "duplicate-function",
            Self::OverlappingTests => "overlapping-tests",
        }
    }
}

/// Detects duplicate production functions and overlapping/redundant tests using the 4-stage
/// structural AST similarity pipeline, sharpened with boundary-literal awareness and
/// behavioral test signature clustering.
///
/// Functions and tests are partitioned by opaque [`LanguageId`] so cross-language polyglot
/// repositories never produce unactionable cross-language duplication errors.
pub struct SimilarityRule;

impl Rule for SimilarityRule {
    fn id(&self) -> &'static str {
        "similarity"
    }

    fn description(&self) -> &'static str {
        "Detects duplicate functions and overlapping tests via structural AST similarity"
    }

    fn check(&self, codebase: &Codebase, config: &Config) -> Vec<Diagnostic> {
        if !config.similarity.enabled {
            return Vec::new();
        }
        SimilarityPass::new(codebase, &config.similarity).run()
    }
}

struct SimilarityPass<'a> {
    codebase: &'a Codebase,
    cfg: &'a SimilarityConfig,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> SimilarityPass<'a> {
    const fn new(codebase: &'a Codebase, cfg: &'a SimilarityConfig) -> Self {
        Self {
            codebase,
            cfg,
            diagnostics: Vec::new(),
        }
    }

    fn run(mut self) -> Vec<Diagnostic> {
        let params = self.cfg.to_params();
        let mut prod_corpora: BTreeMap<LanguageId, SimilarityCorpus> = BTreeMap::new();
        let mut test_corpora: BTreeMap<LanguageId, SimilarityCorpus> = BTreeMap::new();
        for func in self.codebase.functions() {
            let file = self.codebase.file(func.file_id);
            let target = if func.decl.role.is_test() {
                Some(&mut test_corpora)
            } else if !func.decl.role.is_test_code() && !file.is_test_file() {
                Some(&mut prod_corpora)
            } else {
                None
            };
            if let Some(corpora) = target {
                corpora
                    .entry(file.language)
                    .or_insert_with(|| SimilarityCorpus::with_params(params))
                    .add_unit(func.id.0, &func.decl.body_tree);
            }
        }

        self.check_prod_duplicates(&prod_corpora);
        self.check_test_overlaps(&test_corpora);
        self.diagnostics
    }

    fn check_prod_duplicates(&mut self, prod_corpora: &BTreeMap<LanguageId, SimilarityCorpus>) {
        let severity = self.cfg.severity;
        let codebase = self.codebase;
        let diagnostics = &mut self.diagnostics;
        for_each_match(
            prod_corpora,
            self.cfg.function_threshold,
            codebase,
            |left, right, pct, qualifier| {
                diagnostics.push(
                    Diagnostic::new(
                        SimilarityRuleId::DuplicateFunction.as_str(),
                        severity,
                        left.decl.span.clone(),
                        format!(
                            "function `{}` has {pct}% structural AST similarity{qualifier} with `{}`",
                            left.display_name(),
                            right.display_name()
                        ),
                    )
                    .with_related(
                        right.decl.span.clone(),
                        format!("overlapping implementation `{}`", right.display_name()),
                    )
                    .with_suggestion(
                        "Extract the shared logic into a single reusable function or method and parameterize the differing inputs.",
                    ),
                );
            },
        );
    }

    fn check_test_overlaps(&mut self, test_corpora: &BTreeMap<LanguageId, SimilarityCorpus>) {
        let severity = self.cfg.severity;
        let boundary_aware = self.cfg.boundary_aware_tests;
        let codebase = self.codebase;
        let test_targets = if boundary_aware || self.cfg.behavioral_test_overlap {
            behavioral::collect_all_test_targets(codebase)
        } else {
            HashMap::new()
        };
        let diagnostics = &mut self.diagnostics;
        let mut ast_pairs = behavioral::AstPairDisposition::default();
        let mut right_callees: HashSet<&str> = HashSet::new();
        let mut detail = String::new();
        for_each_match(
            test_corpora,
            self.cfg.test_threshold,
            codebase,
            |left, right, pct, qualifier| {
                let pair = ordered_pair(left.id, right.id);
                if boundary_aware {
                    let left_targets = test_targets.get(&left.id);
                    let right_targets = test_targets.get(&right.id);
                    let left_bounds = left_targets
                        .map_or(left.decl.behavior.boundary_literals.as_slice(), |t| {
                            t.boundary_literals.as_slice()
                        });
                    let right_bounds = right_targets
                        .map_or(right.decl.behavior.boundary_literals.as_slice(), |t| {
                            t.boundary_literals.as_slice()
                        });
                    let behavior_ok = match (left_targets, right_targets) {
                        (Some(lt), Some(rt)) => lt.is_behaviorally_compatible_with(
                            rt,
                            codebase,
                            self.cfg,
                            codebase.file(left.file_id).language,
                        ),
                        _ => true,
                    };
                    if !boundaries_compatible(left_bounds, right_bounds) || !behavior_ok {
                        ast_pairs.mark_vetoed(pair);
                        return;
                    }
                }
                ast_pairs.mark_reported(pair);
                right_callees.clear();
                right_callees.extend(right.decl.distinct_callees());
                detail.clear();
                for callee in left.decl.distinct_callees() {
                    if right_callees.contains(callee) {
                        let sep = if detail.is_empty() {
                            " (both exercise: "
                        } else {
                            ", "
                        };
                        let _ = write!(detail, "{sep}{callee}");
                    }
                }
                if !detail.is_empty() {
                    detail.push(')');
                }
                diagnostics.push(
                    Diagnostic::new(
                        SimilarityRuleId::OverlappingTests.as_str(),
                        severity,
                        left.decl.span.clone(),
                        format!(
                            "test `{}` overlaps {pct}%{qualifier} with test `{}`{detail}",
                            left.display_name(),
                            right.display_name()
                        ),
                    )
                    .with_related(
                        right.decl.span.clone(),
                        format!("overlapping test `{}`", right.display_name()),
                    )
                    .with_suggestion(
                        "Remove the redundant test or consolidate both into one parameterized/table-driven test covering distinct behaviors.",
                    ),
                );
            },
        );

        if self.cfg.behavioral_test_overlap {
            let behavioral_diags =
                ast_pairs.check_behavioral_overlaps(self.codebase, self.cfg, &test_targets);
            self.diagnostics.extend(behavioral_diags);
        }
    }
}

pub(super) fn ordered_pair(a: FuncId, b: FuncId) -> (FuncId, FuncId) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Shared source-ordered boundary projection used by both the AST boundary gate and
/// behavioral signature clustering so the two passes share identical boundary semantics.
pub(super) fn boundary_projection(literals: &[BoundaryClass]) -> Vec<BoundaryClass> {
    literals
        .iter()
        .copied()
        .filter(|c| c.is_boundary())
        .collect()
}

pub(super) fn boundaries_compatible(left: &[BoundaryClass], right: &[BoundaryClass]) -> bool {
    if boundary_projection(left) != boundary_projection(right) {
        return false;
    }
    if left.len() == right.len() {
        return left
            .iter()
            .zip(right)
            .all(|(a, b)| (!a.is_boundary() && !b.is_boundary()) || a == b);
    }
    true
}

fn for_each_match<'a, F>(
    corpora: &BTreeMap<LanguageId, SimilarityCorpus>,
    threshold: f64,
    codebase: &'a Codebase,
    mut emit: F,
) where
    F: FnMut(&'a IndexedFunc, &'a IndexedFunc, String, &'static str),
{
    for corpus in corpora.values() {
        for m in corpus.similar_pairs(threshold) {
            let score = m.score();
            if !score.is_finite() {
                continue;
            }
            let left = codebase.func(FuncId(m.left_id()));
            let right = codebase.func(FuncId(m.right_id()));
            let pct = format!("{:.0}", (score * 100.0).clamp(0.0, 100.0));
            let qualifier = if m.tsed().is_some() {
                ""
            } else {
                " (Merkle subtree estimate)"
            };
            emit(left, right, pct, qualifier);
        }
    }
}
