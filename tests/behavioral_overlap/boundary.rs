use crate::{expected_pairs, overlap_diagnostics, pair_set, sim_config, sorted_pair};
use rqcode::Analyzer;
use rqcode::config::Config;

struct BoundaryCase {
    path: &'static str,
    src: &'static str,
    baseline: &'static str,
    peers: &'static [&'static str],
    expected: &'static [(&'static str, &'static str)],
}

impl BoundaryCase {
    fn assert_raw_ast_collides_with_baseline(&self) {
        let analyzer = Analyzer::default();
        let raw_cfg = sim_config("boundary_aware_tests = false\nbehavioral_test_overlap = false");
        let raw_diags = overlap_diagnostics(&analyzer, &[(self.path, self.src)], &raw_cfg);
        let raw_pairs = pair_set(&raw_diags, &raw_cfg);
        for peer in self.peers {
            let pair = sorted_pair(self.baseline, peer);
            assert!(
                raw_pairs.contains(&pair),
                "{}: raw AST baseline must report {pair:?} before boundary filtering, got {raw_pairs:?}",
                self.path
            );
        }
    }

    fn assert_aware(&self, analyzer: &Analyzer, cfg: &Config) {
        let diags = overlap_diagnostics(analyzer, &[(self.path, self.src)], cfg);
        assert_eq!(
            pair_set(&diags, cfg),
            expected_pairs(self.expected),
            "{}: boundary-aware AST must spare distinct boundaries",
            self.path
        );
    }
}

#[test]
fn boundary_aware_spares_distinct_boundaries_across_polyglot() {
    let rs = BoundaryCase {
        path: "tests/boundary_tests.rs",
        src: include_str!("../fixtures/similarity/behavioral/boundary_tests.rs"),
        baseline: "checks_normal_string_interior_a",
        peers: &[
            "checks_empty_string_boundary",
            "checks_whitespace_string_boundary",
            "checks_normal_string_interior_b",
            "checks_zero_limit_boundary_a",
            "checks_zero_limit_boundary_b",
            "checks_negative_limit_boundary",
            "checks_swapped_boolean_boundary",
            "checks_empty_collection_boundary",
        ],
        expected: &[
            (
                "checks_normal_string_interior_a",
                "checks_normal_string_interior_b",
            ),
            (
                "checks_zero_limit_boundary_a",
                "checks_zero_limit_boundary_b",
            ),
        ],
    };
    let ts = BoundaryCase {
        path: "src/boundary.test.ts",
        src: include_str!("../fixtures/similarity/behavioral/boundary.test.ts"),
        baseline: "interior case alpha",
        peers: &[
            "empty string boundary",
            "whitespace string boundary",
            "null vs non-null boundary",
            "swapped boolean boundary",
            "zero limit boundary alpha",
            "zero limit boundary beta",
            "negative limit boundary",
            "empty collection boundary",
            "interior case beta",
        ],
        expected: &[
            ("interior case alpha", "interior case beta"),
            ("zero limit boundary alpha", "zero limit boundary beta"),
        ],
    };
    let swift = BoundaryCase {
        path: "Tests/ShopTests/BoundaryTests.swift",
        src: include_str!("../fixtures/similarity/behavioral/BoundaryTests.swift"),
        baseline: "testInteriorAlpha",
        peers: &[
            "testEmptyStringBoundary",
            "testWhitespaceStringBoundary",
            "testSwappedBooleanBoundary",
            "testZeroLimitBoundaryAlpha",
            "testZeroLimitBoundaryBeta",
            "testNegativeLimitBoundary",
            "testEmptyCollectionBoundary",
            "testNonNilFallbackBoundary",
            "testInteriorBeta",
        ],
        expected: &[
            ("testInteriorAlpha", "testInteriorBeta"),
            ("testZeroLimitBoundaryAlpha", "testZeroLimitBoundaryBeta"),
        ],
    };

    // Phase 1: prove every boundary test directly collides with the interior baseline in raw AST mode.
    rs.assert_raw_ast_collides_with_baseline();
    ts.assert_raw_ast_collides_with_baseline();
    swift.assert_raw_ast_collides_with_baseline();

    // Phase 2: boundary-aware AST spares distinct boundaries and flags interior/same-boundary pairs.
    let analyzer = Analyzer::default();
    let aware_cfg = sim_config("");
    rs.assert_aware(&analyzer, &aware_cfg);
    ts.assert_aware(&analyzer, &aware_cfg);
    swift.assert_aware(&analyzer, &aware_cfg);
}

#[test]
fn boundary_aware_handles_type3_edits_on_interior_vs_boundary_literals() {
    let case = BoundaryCase {
        path: "tests/type3_boundary.rs",
        src: include_str!("../fixtures/similarity/behavioral/type3_boundary.rs"),
        baseline: "type3_base",
        peers: &[
            "type3_extra_interior_statement",
            "type3_extra_boundary_statement",
        ],
        expected: &[("type3_base", "type3_extra_interior_statement")],
    };
    case.assert_raw_ast_collides_with_baseline();

    let analyzer = Analyzer::default();
    let ast_aware_cfg = sim_config("behavioral_test_overlap = false");
    case.assert_aware(&analyzer, &ast_aware_cfg);
}
