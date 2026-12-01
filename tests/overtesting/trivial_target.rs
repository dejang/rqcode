use crate::{
    expected_set, find_diag, flagged_symbols, overtesting_config, overtesting_diagnostics,
};
use rqcode::Analyzer;
use rqcode::config::Config;
use rqcode::diagnostic::Severity;
use std::collections::BTreeSet;
use std::path::Path;

#[test]
fn trivial_test_target_detects_rust_accessors_constructors_and_passthroughs() {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");
    let files = [(
        "src/user.rs",
        include_str!("../fixtures/overtesting/trivial_target/rust_cases.rs"),
    )];

    let expected = expected_set(&[
        "tests_getter_only",
        "tests_setter_and_getter",
        "tests_identity_function",
        "tests_constant_function",
        "tests_trivial_passthrough_wrapper",
        "tests_trivial_via_helper",
    ]);

    let diags = overtesting_diagnostics(&analyzer, &files, &cfg, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&diags, Severity::Warning, true),
        expected,
        "Rust trivial-test-target diagnostics mismatch: {diags:?}"
    );

    // Primary span anchors on the test fn; related spans anchor on the trivial target definitions.
    let getter_diag = find_diag(&diags, "tests_getter_only");
    assert_eq!(getter_diag.span().file(), Path::new("src/user.rs"));
    assert_eq!(getter_diag.span().start_line(), 130);
    assert_eq!(getter_diag.related().len(), 2);
    let related_lines: BTreeSet<usize> = getter_diag
        .related()
        .iter()
        .map(|r| {
            assert_eq!(r.span().file(), Path::new("src/user.rs"));
            r.span().start_line()
        })
        .collect();
    assert_eq!(
        related_lines,
        BTreeSet::from([9, 22]),
        "expected related spans on User::new (line 9) and User::name (line 22): {getter_diag:?}"
    );

    // Default Config enables trivial-test-target out of the box with Warning severity.
    let default_diags =
        overtesting_diagnostics(&analyzer, &files, &Config::default(), "trivial-test-target");
    assert_eq!(
        flagged_symbols(&default_diags, Severity::Warning, true),
        expected
    );
}

#[test]
fn trivial_test_target_detects_typescript_and_swift_polyglot() {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");

    let ts_files = [
        (
            "src/model.ts",
            include_str!("../fixtures/overtesting/trivial_target/ts_model.ts"),
        ),
        (
            "src/model.test.ts",
            include_str!("../fixtures/overtesting/trivial_target/ts_model.test.ts"),
        ),
        (
            "src/vitest.test.ts",
            include_str!("../fixtures/overtesting/trivial_target/ts_vitest.test.ts"),
        ),
    ];
    let ts_diags = overtesting_diagnostics(&analyzer, &ts_files, &cfg, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&ts_diags, Severity::Warning, true),
        expected_set(&[
            "reads profile getter",
            "updates profile via setter",
            "vitest trivial getter must still be flagged",
        ]),
        "TypeScript trivial-test-target diagnostics mismatch: {ts_diags:?}"
    );
    assert_eq!(
        find_diag(&ts_diags, "reads profile getter").span().file(),
        Path::new("src/model.test.ts")
    );
    assert_eq!(
        find_diag(&ts_diags, "updates profile via setter")
            .span()
            .file(),
        Path::new("src/model.test.ts")
    );
    assert_eq!(
        find_diag(&ts_diags, "vitest trivial getter must still be flagged")
            .span()
            .file(),
        Path::new("src/vitest.test.ts")
    );
    for diag in &ts_diags {
        assert!(
            diag.related()
                .iter()
                .all(|r| r.span().file() == Path::new("src/model.ts")),
            "all related spans must point to production file: {diag:?}"
        );
    }

    let swift_files = [
        (
            "Sources/App/Account.swift",
            include_str!("../fixtures/overtesting/trivial_target/swift_account.swift"),
        ),
        (
            "Tests/AppTests/AccountTests.swift",
            include_str!("../fixtures/overtesting/trivial_target/swift_account_tests.swift"),
        ),
    ];
    let swift_diags = overtesting_diagnostics(&analyzer, &swift_files, &cfg, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&swift_diags, Severity::Warning, true),
        expected_set(&["testGetLabelOnly", "testSetAndGetLabel"]),
        "Swift trivial-test-target diagnostics mismatch: {swift_diags:?}"
    );
    for diag in &swift_diags {
        assert_eq!(
            diag.span().file(),
            Path::new("Tests/AppTests/AccountTests.swift")
        );
        assert!(
            diag.related()
                .iter()
                .all(|r| r.span().file() == Path::new("Sources/App/Account.swift")),
            "all related spans must point to Swift production file: {diag:?}"
        );
    }
}

#[test]
fn trivial_test_target_respects_config_toggles_node_budget_and_severity() {
    let analyzer = Analyzer::default();
    let files = [(
        "src/user.rs",
        include_str!("../fixtures/overtesting/trivial_target/rust_cases.rs"),
    )];

    let flag_off = overtesting_config("flag_trivial_test_target = false");
    let flag_off_diags =
        overtesting_diagnostics(&analyzer, &files, &flag_off, "trivial-test-target");
    assert_eq!(
        flag_off_diags.len(),
        0,
        "unexpected diagnostics when flag_trivial_test_target = false: {flag_off_diags:?}"
    );

    let all_off = overtesting_config("enabled = false");
    let all_off_diags = overtesting_diagnostics(&analyzer, &files, &all_off, "trivial-test-target");
    assert_eq!(
        all_off_diags.len(),
        0,
        "unexpected diagnostics when [overtesting] enabled = false: {all_off_diags:?}"
    );

    // Body-only NormalizedTree node count is 2 for `identity(x) { x }` and `default_timeout() { 30 }`
    // (Block + leaf). N = 2 flags only those two; N - 1 = 1 flags nothing (pinning `<=`).
    let budget_two = overtesting_config("max_trivial_nodes = 2");
    let budget_two_diags =
        overtesting_diagnostics(&analyzer, &files, &budget_two, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&budget_two_diags, Severity::Warning, true),
        expected_set(&["tests_identity_function", "tests_constant_function"]),
        "max_trivial_nodes = 2 should match only 2-node body functions: {budget_two_diags:?}"
    );

    let budget_one = overtesting_config("max_trivial_nodes = 1");
    let budget_one_diags =
        overtesting_diagnostics(&analyzer, &files, &budget_one, "trivial-test-target");
    assert_eq!(
        budget_one_diags.len(),
        0,
        "max_trivial_nodes = 1 must spare 2-node functions: {budget_one_diags:?}"
    );

    let err_cfg = overtesting_config("advisory_severity = \"error\"");
    let err_diags = overtesting_diagnostics(&analyzer, &files, &err_cfg, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&err_diags, Severity::Error, true),
        expected_set(&[
            "tests_getter_only",
            "tests_setter_and_getter",
            "tests_identity_function",
            "tests_constant_function",
            "tests_trivial_passthrough_wrapper",
            "tests_trivial_via_helper",
        ])
    );
}
