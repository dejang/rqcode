use crate::{
    expected_set, find_diag, flagged_symbols, overtesting_config, overtesting_diagnostics,
};
use rqcode::Analyzer;
use rqcode::config::Config;
use rqcode::diagnostic::Severity;
use std::path::Path;

#[test]
fn assertion_free_test_detects_rust_cases_and_transitive_helpers() {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");
    let files = [(
        "src/pricing.rs",
        include_str!("../fixtures/overtesting/assertion_free/rust_cases.rs"),
    )];

    let expected = expected_set(&[
        "smoke_discards_result",
        "calls_helper_without_assertion",
        "calls_misleading_assert_helper",
        "cyclic_helpers_without_assertion",
        "result_test_without_assertion",
        "harness_method_without_assertion",
    ]);

    let diags = overtesting_diagnostics(&analyzer, &files, &cfg, "assertion-free-test");
    assert_eq!(
        flagged_symbols(&diags, Severity::Error, false),
        expected,
        "Rust assertion-free-test diagnostics mismatch: {diags:?}"
    );

    // Primary spans must anchor on the test declaration (never on helpers or production asserts).
    let direct = find_diag(&diags, "smoke_discards_result");
    assert_eq!(direct.span().file(), Path::new("src/pricing.rs"));
    assert_eq!(direct.span().start_line(), 84);

    let transitive = find_diag(&diags, "calls_helper_without_assertion");
    assert_eq!(transitive.span().file(), Path::new("src/pricing.rs"));
    assert_eq!(transitive.span().start_line(), 90);

    let misleading = find_diag(&diags, "calls_misleading_assert_helper");
    assert_eq!(misleading.span().file(), Path::new("src/pricing.rs"));
    assert_eq!(misleading.span().start_line(), 96);

    let method = find_diag(&diags, "harness_method_without_assertion");
    assert_eq!(method.span().file(), Path::new("src/pricing.rs"));
    assert_eq!(method.span().start_line(), 115);

    // Verify default Config enables assertion-free-test out of the box.
    let default_diags =
        overtesting_diagnostics(&analyzer, &files, &Config::default(), "assertion-free-test");
    assert_eq!(
        flagged_symbols(&default_diags, Severity::Error, false),
        expected
    );
}

#[test]
fn assertion_free_test_detects_typescript_and_swift_polyglot() {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");

    let ts_files = [
        (
            "src/pricing.ts",
            include_str!("../fixtures/overtesting/assertion_free/ts_pricing.ts"),
        ),
        (
            "src/__tests__/helpers.ts",
            include_str!("../fixtures/overtesting/assertion_free/ts_helpers.ts"),
        ),
        (
            "src/pricing.test.ts",
            include_str!("../fixtures/overtesting/assertion_free/ts_pricing.test.ts"),
        ),
    ];
    let ts_diags = overtesting_diagnostics(&analyzer, &ts_files, &cfg, "assertion-free-test");
    assert_eq!(
        flagged_symbols(&ts_diags, Severity::Error, false),
        expected_set(&[
            "smoke call without expect",
            "calls helper with no assertion",
            "calls misleadingly named helper with no assertion",
            "cyclic helpers with no assertion",
            "bare expect without matcher",
            "non-terminal chai chain",
        ]),
        "TypeScript assertion-free-test diagnostics mismatch: {ts_diags:?}"
    );
    let ts_direct = find_diag(&ts_diags, "smoke call without expect");
    assert_eq!(ts_direct.span().file(), Path::new("src/pricing.test.ts"));
    assert_eq!(ts_direct.span().start_line(), 14);
    let ts_trans = find_diag(&ts_diags, "calls helper with no assertion");
    assert_eq!(ts_trans.span().file(), Path::new("src/pricing.test.ts"));
    assert_eq!(ts_trans.span().start_line(), 18);

    let swift_files = [
        (
            "Sources/App/Pricing.swift",
            include_str!("../fixtures/overtesting/assertion_free/swift_pricing.swift"),
        ),
        (
            "Tests/AppTests/PricingTests.swift",
            include_str!("../fixtures/overtesting/assertion_free/swift_pricing_tests.swift"),
        ),
    ];
    let swift_diags = overtesting_diagnostics(&analyzer, &swift_files, &cfg, "assertion-free-test");
    assert_eq!(
        flagged_symbols(&swift_diags, Severity::Error, false),
        expected_set(&[
            "testSmokeNoAssertion",
            "testHelperWithoutAssertion",
            "testMisleadingVerifyHelper",
            "swiftTestingSmokeNoAssertion",
        ]),
        "Swift assertion-free-test diagnostics mismatch: {swift_diags:?}"
    );
    let swift_direct = find_diag(&swift_diags, "testSmokeNoAssertion");
    assert_eq!(
        swift_direct.span().file(),
        Path::new("Tests/AppTests/PricingTests.swift")
    );
    assert_eq!(swift_direct.span().start_line(), 20);
    let swift_trans = find_diag(&swift_diags, "testHelperWithoutAssertion");
    assert_eq!(
        swift_trans.span().file(),
        Path::new("Tests/AppTests/PricingTests.swift")
    );
    assert_eq!(swift_trans.span().start_line(), 24);
    let swift_macro = find_diag(&swift_diags, "swiftTestingSmokeNoAssertion");
    assert_eq!(
        swift_macro.span().file(),
        Path::new("Tests/AppTests/PricingTests.swift")
    );
    assert_eq!(swift_macro.span().start_line(), 68);
}

#[test]
fn assertion_free_test_respects_config_toggles_and_severity() {
    let analyzer = Analyzer::default();
    let files = [(
        "src/pricing.rs",
        include_str!("../fixtures/overtesting/assertion_free/rust_cases.rs"),
    )];

    // Baseline + toggle isolation: Rules 1 and 2 fire independently on `no_assert`, and
    // disabling flag_assertion_free_test silences Rule 1 while keeping Rule 2 active.
    let combined_src = "\
pub fn identity(x: i32) -> i32 { x }
#[cfg(test)] mod tests {
    use super::identity;
    #[test] fn no_assert() { let _ = identity(1); }
    #[test] fn trivial_only() { assert_eq!(identity(1), 1); }
}
";
    let combined = [("src/combined.rs", combined_src)];
    let base_cfg = overtesting_config("");
    let base_af = overtesting_diagnostics(&analyzer, &combined, &base_cfg, "assertion-free-test");
    assert_eq!(
        flagged_symbols(&base_af, Severity::Error, false),
        expected_set(&["no_assert"])
    );
    let base_triv = overtesting_diagnostics(&analyzer, &combined, &base_cfg, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&base_triv, Severity::Warning, true),
        expected_set(&["no_assert", "trivial_only"])
    );

    let flag_off = overtesting_config("flag_assertion_free_test = false");
    let flag_off_af =
        overtesting_diagnostics(&analyzer, &combined, &flag_off, "assertion-free-test");
    assert_eq!(
        flag_off_af.len(),
        0,
        "unexpected diagnostics: {flag_off_af:?}"
    );
    let flag_off_triv =
        overtesting_diagnostics(&analyzer, &combined, &flag_off, "trivial-test-target");
    assert_eq!(
        flagged_symbols(&flag_off_triv, Severity::Warning, true),
        expected_set(&["no_assert", "trivial_only"]),
        "disabling assertion-free-test must leave trivial-test-target active"
    );

    let all_off = overtesting_config("enabled = false");
    let all_off_diags = overtesting_diagnostics(&analyzer, &files, &all_off, "assertion-free-test");
    assert_eq!(
        all_off_diags.len(),
        0,
        "unexpected diagnostics when disabled: {all_off_diags:?}"
    );

    let warn_cfg = overtesting_config("severity = \"warning\"");
    let warn_diags = overtesting_diagnostics(&analyzer, &files, &warn_cfg, "assertion-free-test");
    assert_eq!(
        flagged_symbols(&warn_diags, Severity::Warning, false),
        expected_set(&[
            "smoke_discards_result",
            "calls_helper_without_assertion",
            "calls_misleading_assert_helper",
            "cyclic_helpers_without_assertion",
            "result_test_without_assertion",
            "harness_method_without_assertion",
        ])
    );
}
