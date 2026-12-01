use crate::{
    expected_set, find_diag, flagged_symbols, overtesting_config, overtesting_diagnostics,
};
use rqcode::Analyzer;
use rqcode::config::Config;
use rqcode::diagnostic::Severity;
use std::path::Path;

#[test]
fn excessive_tests_detects_rust_targets_and_respects_complexity_and_scaffolding() {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");
    let files = [(
        "src/fees.rs",
        include_str!("../fixtures/overtesting/excessive_tests/rust_cases.rs"),
    )];

    let diags = overtesting_diagnostics(&analyzer, &files, &cfg, "excessive-tests-for-target");
    assert_eq!(
        flagged_symbols(&diags, Severity::Warning, true),
        expected_set(&["apply_flat_fee", "Tag::new"]),
        "Rust excessive-tests-for-target diagnostics mismatch: {diags:?}"
    );

    let fee_diag = find_diag(&diags, "apply_flat_fee");
    assert_eq!(fee_diag.span().file(), Path::new("src/fees.rs"));
    assert_eq!(fee_diag.span().start_line(), 2);
    assert!(
        fee_diag.message().contains("9 focused test"),
        "expected focused test count token in message: {}",
        fee_diag.message()
    );
    assert_eq!(fee_diag.related().len(), 9);
    assert!(
        fee_diag.related().iter().all(|r| {
            r.span().file() == Path::new("src/fees.rs")
                && (129..=162).contains(&r.span().start_line())
        }),
        "all related spans must point to apply_flat_fee tests (lines 129-162): {fee_diag:?}"
    );

    let tag_diag = find_diag(&diags, "Tag::new");
    assert_eq!(tag_diag.span().file(), Path::new("src/fees.rs"));
    assert_eq!(tag_diag.span().start_line(), 12);
    assert_eq!(tag_diag.related().len(), 9);
    assert!(
        tag_diag.related().iter().all(|r| {
            r.span().file() == Path::new("src/fees.rs")
                && (167..=200).contains(&r.span().start_line())
        }),
        "all related spans must point to Tag::new tests (lines 167-200): {tag_diag:?}"
    );

    // Default Config enables excessive-tests-for-target with Warning severity.
    let default_diags = overtesting_diagnostics(
        &analyzer,
        &files,
        &Config::default(),
        "excessive-tests-for-target",
    );
    assert_eq!(
        flagged_symbols(&default_diags, Severity::Warning, true),
        expected_set(&["apply_flat_fee", "Tag::new"])
    );
}

#[test]
fn excessive_tests_detects_typescript_and_swift_polyglot() {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");

    let ts_files = [
        (
            "src/fees.ts",
            include_str!("../fixtures/overtesting/excessive_tests/ts_fees.ts"),
        ),
        (
            "src/fees.test.ts",
            include_str!("../fixtures/overtesting/excessive_tests/ts_fees.test.ts"),
        ),
    ];
    let ts_diags =
        overtesting_diagnostics(&analyzer, &ts_files, &cfg, "excessive-tests-for-target");
    assert_eq!(
        flagged_symbols(&ts_diags, Severity::Warning, true),
        expected_set(&["computeShipping"]),
        "TypeScript excessive-tests-for-target diagnostics mismatch: {ts_diags:?}"
    );
    assert_eq!(ts_diags[0].span().file(), Path::new("src/fees.ts"));
    assert_eq!(ts_diags[0].span().start_line(), 1);
    assert_eq!(ts_diags[0].related().len(), 9);
    assert!(
        ts_diags[0]
            .related()
            .iter()
            .all(|r| r.span().file() == Path::new("src/fees.test.ts")),
        "all TS related spans must point to test file: {:?}",
        ts_diags[0]
    );

    let swift_files = [
        (
            "Sources/App/Billing.swift",
            include_str!("../fixtures/overtesting/excessive_tests/swift_billing.swift"),
        ),
        (
            "Tests/AppTests/BillingTests.swift",
            include_str!("../fixtures/overtesting/excessive_tests/swift_billing_tests.swift"),
        ),
    ];
    let swift_diags =
        overtesting_diagnostics(&analyzer, &swift_files, &cfg, "excessive-tests-for-target");
    assert_eq!(
        flagged_symbols(&swift_diags, Severity::Warning, true),
        expected_set(&["calcFee"]),
        "Swift excessive-tests-for-target diagnostics mismatch: {swift_diags:?}"
    );
    assert_eq!(
        swift_diags[0].span().file(),
        Path::new("Sources/App/Billing.swift")
    );
    assert_eq!(swift_diags[0].span().start_line(), 1);
    assert_eq!(swift_diags[0].related().len(), 9);
    assert!(
        swift_diags[0]
            .related()
            .iter()
            .all(|r| r.span().file() == Path::new("Tests/AppTests/BillingTests.swift")),
        "all Swift related spans must point to test file: {:?}",
        swift_diags[0]
    );
}

#[test]
fn excessive_tests_respects_thresholds_toggles_and_severity() {
    let analyzer = Analyzer::default();
    let files = [(
        "src/fees.rs",
        include_str!("../fixtures/overtesting/excessive_tests/rust_cases.rs"),
    )];

    // Table-driven config matrix:
    // - flag disable & master disable -> 0 diagnostics
    // - min_excessive_tests = 6 pins `>=` (double_positive has exactly 6 tests)
    // - max_tests_per_branch = 4.5 pins strict `>` (complexity 2 * 4.5 = 9.0 vs 9 tests -> 0)
    // - advisory_severity = "error" escalates severity cleanly
    let cases: [(&str, Severity, &[&str]); 5] = [
        (
            "flag_excessive_tests_for_target = false",
            Severity::Warning,
            &[],
        ),
        ("enabled = false", Severity::Warning, &[]),
        (
            "min_excessive_tests = 6",
            Severity::Warning,
            &["apply_flat_fee", "Tag::new", "double_positive"],
        ),
        ("max_tests_per_branch = 4.5", Severity::Warning, &[]),
        (
            "advisory_severity = \"error\"",
            Severity::Error,
            &["apply_flat_fee", "Tag::new"],
        ),
    ];

    for (extra_toml, severity, expected) in cases {
        let cfg = overtesting_config(extra_toml);
        let diags = overtesting_diagnostics(&analyzer, &files, &cfg, "excessive-tests-for-target");
        assert_eq!(
            flagged_symbols(&diags, severity, true),
            expected_set(expected),
            "config `{extra_toml}` mismatch: {diags:?}"
        );
    }
}

#[test]
fn excessive_tests_isolates_same_named_targets_across_modules()
-> Result<(), Box<dyn std::error::Error>> {
    let analyzer = Analyzer::default();
    let cfg = overtesting_config("");

    // Positive + negative control: 9 tests on alpha::compute and 1 on beta::compute must flag
    // ONLY src/alpha.rs with 9 related spans (never 10).
    let mod_alpha = "\
pub fn compute(x: i64) -> i64 { if x > 0 { x + 1 } else { 0 } }
#[cfg(test)] mod tests {
    use super::compute;
    #[test] fn a1() { assert_eq!(compute(-1), 0); }
    #[test] fn a2() { assert_eq!(compute(0), 0); }
    #[test] fn a3() { assert_eq!(compute(1), 2); }
    #[test] fn a4() { assert_eq!(compute(2), 3); }
    #[test] fn a5() { assert_eq!(compute(3), 4); }
    #[test] fn a6() { assert_eq!(compute(4), 5); }
    #[test] fn a7() { assert_eq!(compute(5), 6); }
    #[test] fn a8() { assert_eq!(compute(6), 7); }
    #[test] fn a9() { assert_eq!(compute(7), 8); }
}
";
    let mod_beta = "\
pub fn compute(x: i64) -> i64 { if x > 0 { x * 3 } else { 0 } }
#[cfg(test)] mod tests {
    use super::compute;
    #[test] fn b1() { assert_eq!(compute(1), 3); }
}
";
    let split_diags = overtesting_diagnostics(
        &analyzer,
        &[("src/alpha.rs", mod_alpha), ("src/beta.rs", mod_beta)],
        &cfg,
        "excessive-tests-for-target",
    );
    assert_eq!(
        flagged_symbols(&split_diags, Severity::Warning, true),
        expected_set(&["compute"])
    );
    assert_eq!(split_diags[0].span().file(), Path::new("src/alpha.rs"));
    assert_eq!(split_diags[0].related().len(), 9);

    // Asymmetric qualified calls from an integration test targeting demo::alpha::compute (9) and
    // demo::beta::compute (5): proves scoped calls resolve AND do not merge (must flag ONLY
    // src/alpha.rs with 9 related spans, never 14 and never 0).
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::create_dir_all(root.join("tests"))?;
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )?;
    std::fs::write(root.join("src/lib.rs"), "pub mod alpha;\npub mod beta;\n")?;
    std::fs::write(
        root.join("src/alpha.rs"),
        "pub fn compute(x: i64) -> i64 { if x > 0 { x + 1 } else { 0 } }\n",
    )?;
    std::fs::write(
        root.join("src/beta.rs"),
        "pub fn compute(x: i64) -> i64 { if x > 0 { x * 3 } else { 0 } }\n",
    )?;
    let qual_tests = "\
use demo::alpha;
use demo::beta;
#[test] fn a1() { assert_eq!(alpha::compute(-1), 0); }
#[test] fn a2() { assert_eq!(alpha::compute(0), 0); }
#[test] fn a3() { assert_eq!(alpha::compute(1), 2); }
#[test] fn a4() { assert_eq!(alpha::compute(2), 3); }
#[test] fn a5() { assert_eq!(alpha::compute(3), 4); }
#[test] fn a6() { assert_eq!(alpha::compute(4), 5); }
#[test] fn a7() { assert_eq!(alpha::compute(5), 6); }
#[test] fn a8() { assert_eq!(alpha::compute(6), 7); }
#[test] fn a9() { assert_eq!(alpha::compute(7), 8); }
#[test] fn b1() { assert_eq!(beta::compute(-1), 0); }
#[test] fn b2() { assert_eq!(beta::compute(0), 0); }
#[test] fn b3() { assert_eq!(beta::compute(1), 3); }
#[test] fn b4() { assert_eq!(beta::compute(2), 6); }
#[test] fn b5() { assert_eq!(beta::compute(3), 9); }
";
    std::fs::write(root.join("tests/qual.rs"), qual_tests)?;
    let report = analyzer.check_path(root, &cfg)?;
    let qual_diags: Vec<_> = report
        .diagnostics()
        .iter()
        .filter(|d| d.rule_id() == "excessive-tests-for-target")
        .cloned()
        .collect();
    assert_eq!(
        flagged_symbols(&qual_diags, Severity::Warning, true),
        expected_set(&["compute"]),
        "qualified calls must resolve and isolate modules: {qual_diags:?}"
    );
    assert_eq!(qual_diags[0].span().file(), Path::new("src/alpha.rs"));
    assert_eq!(qual_diags[0].related().len(), 9);
    assert!(
        qual_diags[0]
            .related()
            .iter()
            .all(|r| r.span().file() == Path::new("tests/qual.rs")),
        "all qualified related spans must point to tests/qual.rs: {:?}",
        qual_diags[0]
    );
    Ok(())
}
