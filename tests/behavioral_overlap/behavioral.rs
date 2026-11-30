use crate::{expected_pairs, overlap_diagnostics, pair_set, sim_config};
use ast_grep_core::language::Language;
use ast_grep_core::tree_sitter::{LanguageExt, TSLanguage};
use rqcode::Analyzer;
use rqcode::ast::{
    CommentStyle, FileAst, FileRole, LanguageGrammar, LanguageId, LanguageSpec, ModulePath,
    SyntaxTree,
};
use rqcode::lang::typescript::{TypeScriptFrontend, typescript_language_spec};
use rqcode::lang::{LanguageFrontend, LanguageRegistry};
use rqcode::rules::RuleRegistry;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

#[test]
fn behavioral_overlap_detects_rust_cluster_and_cyclic_helper() {
    let analyzer = Analyzer::default();
    let default_cfg = sim_config("");
    let disabled_cfg = sim_config("behavioral_test_overlap = false");
    let rs_files = [(
        "src/billing.rs",
        include_str!("../fixtures/similarity/behavioral/redundant_rust.rs"),
    )];

    assert_eq!(
        overlap_diagnostics(&analyzer, &rs_files, &disabled_cfg).len(),
        0,
        "Rust fixture must produce 0 AST-only overlaps when behavioral_test_overlap = false"
    );
    let rs_diags = overlap_diagnostics(&analyzer, &rs_files, &default_cfg);
    let rs_pairs = pair_set(&rs_diags, &default_cfg);
    assert_eq!(rs_diags.len(), 3, "expected 3 Rust overlaps: {rs_pairs:?}");

    let discount_pair = (
        "discount_inline_check".to_string(),
        "discount_via_helper".to_string(),
    );
    assert!(
        rs_pairs.contains(&discount_pair),
        "expected cyclic helper vs inline discount overlap, got {rs_pairs:?}"
    );
    let expected_cluster: BTreeSet<String> = [
        "parses_standard_email",
        "parses_company_email",
        "parses_personal_email",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cluster_edges = 0usize;
    for (a, b) in rs_pairs.into_iter().filter(|pair| pair != &discount_pair) {
        assert!(expected_cluster.contains(&a) && expected_cluster.contains(&b));
        adj.entry(a.clone()).or_default().push(b.clone());
        adj.entry(b).or_default().push(a);
        cluster_edges += 1;
    }
    assert_eq!(
        cluster_edges, 2,
        "3-test cluster must emit 2 spanning edges"
    );
    let mut visited = BTreeSet::new();
    let mut stack = vec!["parses_standard_email".to_string()];
    while let Some(node) = stack.pop() {
        if visited.insert(node.clone())
            && let Some(neighbors) = adj.get(&node)
        {
            stack.extend(neighbors.iter().cloned());
        }
    }
    assert_eq!(
        visited, expected_cluster,
        "cluster edges must connect all 3 tests"
    );
}

#[test]
fn behavioral_overlap_detects_ts_cross_file_and_swift_testing() {
    let analyzer = Analyzer::default();
    let default_cfg = sim_config("");
    let disabled_cfg = sim_config("behavioral_test_overlap = false");

    let ts_files = [
        (
            "src/billing.ts",
            include_str!("../fixtures/similarity/behavioral/redundant_ts.ts"),
        ),
        (
            "src/billing.test.ts",
            include_str!("../fixtures/similarity/behavioral/redundant_ts.test.ts"),
        ),
        (
            "src/billing_extra.test.ts",
            include_str!("../fixtures/similarity/behavioral/redundant_ts_extra.test.ts"),
        ),
    ];
    assert_eq!(
        overlap_diagnostics(&analyzer, &ts_files, &disabled_cfg).len(),
        0,
        "TS fixture must produce 0 AST-only overlaps when behavioral_test_overlap = false"
    );
    let ts_diags = overlap_diagnostics(&analyzer, &ts_files, &default_cfg);
    assert_eq!(
        pair_set(&ts_diags, &default_cfg),
        expected_pairs(&[
            ("slug style one", "slug style cross file"),
            ("discount helper style", "discount inline style"),
        ])
    );
    assert!(
        ts_diags
            .iter()
            .any(|d| d.span().file() != d.related()[0].span().file()),
        "expected cross-file TS behavioral overlap"
    );

    let swift_files = [
        (
            "Sources/Shop/Billing.swift",
            include_str!("../fixtures/similarity/behavioral/RedundantSwift.swift"),
        ),
        (
            "Tests/ShopTests/BillingTests.swift",
            include_str!("../fixtures/similarity/behavioral/RedundantSwiftTests.swift"),
        ),
    ];
    assert_eq!(
        overlap_diagnostics(&analyzer, &swift_files, &disabled_cfg).len(),
        0,
        "Swift fixture must produce 0 AST-only overlaps when behavioral_test_overlap = false"
    );
    let swift_diags = overlap_diagnostics(&analyzer, &swift_files, &default_cfg);
    assert_eq!(
        pair_set(&swift_diags, &default_cfg),
        expected_pairs(&[
            ("testDiscountHelperStyle", "testDiscountInlineStyle"),
            ("slugStyleOne", "slugStyleTwo"),
        ])
    );
}

#[test]
fn behavioral_overlap_respects_semantic_negative_controls_polyglot() {
    let analyzer = Analyzer::default();
    let cfg = sim_config("");

    let rs_diags = overlap_diagnostics(
        &analyzer,
        &[(
            "src/controls.rs",
            include_str!("../fixtures/similarity/behavioral/negative_controls.rs"),
        )],
        &cfg,
    );
    assert_eq!(
        pair_set(&rs_diags, &cfg),
        expected_pairs(&[("role_default_one", "role_default_two")]),
        "Rust negative controls must flag only the default-branch redundant pair"
    );

    let ts_diags = overlap_diagnostics(
        &analyzer,
        &[
            (
                "src/controls.ts",
                include_str!("../fixtures/similarity/behavioral/negative_controls_ts.ts"),
            ),
            (
                "src/controls.test.ts",
                include_str!("../fixtures/similarity/behavioral/negative_controls_ts.test.ts"),
            ),
        ],
        &cfg,
    );
    assert_eq!(
        pair_set(&ts_diags, &cfg),
        expected_pairs(&[("role default one", "role default two")]),
        "TS negative controls must flag only the default-branch redundant pair"
    );

    let swift_diags = overlap_diagnostics(
        &analyzer,
        &[
            (
                "Sources/Shop/Controls.swift",
                include_str!("../fixtures/similarity/behavioral/NegativeControlsSwift.swift"),
            ),
            (
                "Tests/ShopTests/ControlsTests.swift",
                include_str!("../fixtures/similarity/behavioral/NegativeControlsSwiftTests.swift"),
            ),
        ],
        &cfg,
    );
    assert_eq!(
        pair_set(&swift_diags, &cfg),
        expected_pairs(&[("testRoleDefaultOne", "testRoleDefaultTwo")]),
        "Swift negative controls must flag only the default-branch redundant pair"
    );
}

#[test]
fn ast_and_behavioral_passes_deduplicate_same_pair() {
    let src = r"
pub fn apply_cap(value: i32, ceiling: i32) -> i32 {
    let clamped = value.min(ceiling);
    clamped + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_case_alpha() {
        let base = 40;
        let bonus = 12;
        let scaled = base + bonus;
        let ceiling = 500;
        let adjusted = scaled * 2;
        let result = apply_cap(adjusted, ceiling);
        let final_total = result + bonus;
        assert_eq!(final_total, 117);
    }

    #[test]
    fn cap_case_beta() {
        let base = 60;
        let bonus = 15;
        let scaled = base + bonus;
        let ceiling = 500;
        let adjusted = scaled * 2;
        let result = apply_cap(adjusted, ceiling);
        let final_total = result + bonus;
        assert_eq!(final_total, 166);
    }
}
";
    let analyzer = Analyzer::default();
    let files = [("src/cap.rs", src)];
    let expected = expected_pairs(&[("cap_case_alpha", "cap_case_beta")]);

    let ast_only = sim_config("behavioral_test_overlap = false");
    assert_eq!(
        pair_set(
            &overlap_diagnostics(&analyzer, &files, &ast_only),
            &ast_only
        ),
        expected,
        "AST-only pass must flag the long duplicate test pair"
    );

    let suppressed = sim_config("min_tokens = 200\nbehavioral_test_overlap = false");
    assert_eq!(
        overlap_diagnostics(&analyzer, &files, &suppressed).len(),
        0,
        "min_tokens = 200 with behavioral disabled must suppress the AST pass"
    );

    let behavioral_only = sim_config("min_tokens = 200\nbehavioral_test_overlap = true");
    assert_eq!(
        pair_set(
            &overlap_diagnostics(&analyzer, &files, &behavioral_only),
            &behavioral_only,
        ),
        expected,
        "behavioral-only pass (with AST suppressed) must also flag the same pair"
    );

    let both = sim_config("");
    let combined = overlap_diagnostics(&analyzer, &files, &both);
    assert_eq!(
        combined.len(),
        1,
        "combining AST and behavioral passes must deduplicate to 1: {combined:?}"
    );
    assert_eq!(pair_set(&combined, &both), expected);
}

struct CsxGrammar {
    base: LanguageSpec,
}

impl LanguageGrammar for CsxGrammar {
    fn id(&self) -> LanguageId {
        LanguageId::new("customscript")
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["customscript", "csx"]
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["csx"]
    }
    fn comment_style(&self) -> CommentStyle {
        self.base.comment_style()
    }
    fn member_separator(&self) -> &'static str {
        self.base.member_separator()
    }
    fn ts_language(&self) -> TSLanguage {
        self.base.get_ts_language()
    }
    fn kind_to_id(&self, kind: &str) -> u16 {
        self.base.kind_to_id(kind)
    }
    fn field_to_id(&self, field: &str) -> Option<u16> {
        self.base.field_to_id(field)
    }
    fn expando_char(&self) -> char {
        self.base.expando_char()
    }
    fn pre_process_pattern<'q>(&self, query: &'q str) -> Cow<'q, str> {
        self.base.pre_process_pattern(query)
    }
}

struct CsxFrontend;

impl LanguageFrontend for CsxFrontend {
    fn grammar(&self) -> LanguageSpec {
        LanguageSpec::new(Arc::new(CsxGrammar {
            base: typescript_language_spec(),
        }))
    }
    fn module_path(&self, root: &Path, relative_path: &Path) -> ModulePath {
        TypeScriptFrontend::new().module_path(root, &relative_path.with_extension("ts"))
    }
    fn file_role(&self, relative_path: &Path) -> FileRole {
        TypeScriptFrontend::new().file_role(&relative_path.with_extension("ts"))
    }
    fn extract_module(
        &self,
        tree: &SyntaxTree,
        module_path: ModulePath,
        role: FileRole,
    ) -> FileAst {
        TypeScriptFrontend::new().extract_module(tree, module_path, role)
    }
}

#[test]
fn behavioral_overlap_isolates_languages_and_custom_frontends() {
    let cfg = sim_config("");
    let rs_src = r"
pub fn compute_fee(amount: i32) -> i32 { amount + 5 }
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fee_check() { assert_eq!(compute_fee(20), 25); }
}
";
    let ts_prod = "export function compute_fee(amount: number): number { return amount + 5; }\n";
    let ts_test = "import { compute_fee } from './fee';\n        test('fee_check', () => { expect(compute_fee(40)).toBe(45); });\n";
    let csx_test = "import { compute_fee } from './fee_custom';\n        test('fee_check', () => { expect(compute_fee(40)).toBe(45); });\n        test('fee_check_clone', () => { const out = compute_fee(60); expect(out).toEqual(65); });\n";

    let mut languages = LanguageRegistry::with_defaults();
    languages.register(Box::new(CsxFrontend));
    let analyzer = Analyzer::new(languages, RuleRegistry::with_defaults());

    let diags = overlap_diagnostics(
        &analyzer,
        &[
            ("src/fee.rs", rs_src),
            ("src/fee.ts", ts_prod),
            ("src/fee.test.ts", ts_test),
            ("src/fee_custom.csx", ts_prod),
            ("src/fee_custom.test.csx", csx_test),
        ],
        &cfg,
    );
    assert_eq!(
        diags.len(),
        1,
        "expected exactly 1 same-language .csx overlap: {diags:?}"
    );
    assert_eq!(
        pair_set(&diags, &cfg),
        expected_pairs(&[("fee_check", "fee_check_clone")]),
        "behavioral overlap must partition strictly by LanguageId across Rust, TS, and custom .csx"
    );
    assert_eq!(
        diags[0].span().file().extension().and_then(|e| e.to_str()),
        Some("csx")
    );
    assert_eq!(
        diags[0].related()[0]
            .span()
            .file()
            .extension()
            .and_then(|e| e.to_str()),
        Some("csx")
    );
}
