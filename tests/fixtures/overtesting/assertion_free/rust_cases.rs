pub fn compute_price(base: i64, qty: i64) -> i64 {
    assert!(qty >= 0);
    debug_assert!(base >= 0);
    base * qty
}

pub fn parse_positive(input: &str) -> Result<i64, &'static str> {
    let parsed: i64 = input.parse().map_err(|_| "not a number")?;
    if parsed > 0 {
        Ok(parsed)
    } else {
        Err("must be positive")
    }
}

pub fn divide(a: i64, b: i64) -> i64 {
    if b == 0 {
        panic!("division by zero");
    }
    a / b
}

#[cfg(test)]
mod tests {
    use super::{compute_price, divide, parse_positive};

    fn verify_price(base: i64, qty: i64, expected: i64) {
        assert_eq!(compute_price(base, qty), expected);
    }

    fn run_scenario(base: i64, qty: i64, expected: i64) {
        verify_price(base, qty, expected);
    }

    fn helper_without_assertion(base: i64, qty: i64) -> i64 {
        compute_price(base, qty)
    }

    // Misleadingly named helper with ZERO assertions (defeats name-prefix heuristics).
    fn assert_nothing(base: i64, qty: i64) -> i64 {
        compute_price(base, qty)
    }

    fn cycle_no_assert_a(n: i64) -> i64 {
        if n > 0 {
            cycle_no_assert_b(n - 1)
        } else {
            compute_price(10, 1)
        }
    }

    fn cycle_no_assert_b(n: i64) -> i64 {
        cycle_no_assert_a(n)
    }

    // Cycle-memoization trap: assertion lives in A, while B only calls A.
    // Tests calling A and tests calling B must BOTH be spared.
    fn cycle_memo_a(n: i64) {
        if n > 0 {
            cycle_memo_b(n - 1);
        } else {
            verify_price(10, 2, 20);
        }
    }

    fn cycle_memo_b(n: i64) {
        cycle_memo_a(n);
    }

    struct PriceHarness;

    impl PriceHarness {
        fn exercise(&self, base: i64, qty: i64, expected: i64) {
            assert_eq!(compute_price(base, qty), expected);
        }

        fn warm_up(&self, base: i64, qty: i64) -> i64 {
            compute_price(base, qty)
        }
    }

    // Should be FLAGGED: production assert! inside compute_price does NOT count as a test assertion.
    #[test]
    fn smoke_discards_result() {
        let _ = compute_price(10, 2);
    }

    // Should be FLAGGED: helper performs no assertion.
    #[test]
    fn calls_helper_without_assertion() {
        let _ = helper_without_assertion(10, 3);
    }

    // Should be FLAGGED: helper named assert_* still has no assertion.
    #[test]
    fn calls_misleading_assert_helper() {
        let _ = assert_nothing(10, 3);
    }

    // Should be FLAGGED: helper cycle terminates cleanly and has no assertion.
    #[test]
    fn cyclic_helpers_without_assertion() {
        let _ = cycle_no_assert_a(2);
    }

    // Should be FLAGGED: Result-returning test with no assertion.
    #[test]
    fn result_test_without_assertion() -> Result<(), &'static str> {
        let _ = compute_price(5, 2);
        Ok(())
    }

    // Should be FLAGGED: method call on test helper struct with no assertion.
    #[test]
    fn harness_method_without_assertion() {
        let harness = PriceHarness;
        let _ = harness.warm_up(10, 5);
    }

    // Should be SPARED: direct assert_eq!.
    #[test]
    fn direct_assert_eq() {
        assert_eq!(compute_price(10, 2), 20);
    }

    // Should be SPARED: explicit panic! on unexpected branch.
    #[test]
    fn direct_panic_on_err() {
        match parse_positive("42") {
            Ok(v) if v == 42 => {}
            other => panic!("unexpected parse result: {other:?}"),
        }
    }

    // Should be SPARED: #[should_panic] expectation.
    #[test]
    #[should_panic]
    fn should_panic_division_by_zero() {
        let _ = divide(10, 0);
    }

    // Should be SPARED: #[cfg_attr(test, should_panic(...))] expectation.
    #[test]
    #[cfg_attr(test, should_panic(expected = "zero"))]
    fn cfg_attr_should_panic_division() {
        let _ = divide(10, 0);
    }

    // Should be SPARED: 1-hop helper with assertion.
    #[test]
    fn one_hop_helper_asserts() {
        verify_price(10, 3, 30);
    }

    // Should be SPARED: 2-hop transitive helper with assertion.
    #[test]
    fn two_hop_helper_asserts() {
        run_scenario(10, 4, 40);
    }

    // Should be SPARED: cyclic helper entry A reaches assertion.
    #[test]
    fn cyclic_memo_from_a() {
        cycle_memo_a(2);
    }

    // Should be SPARED: cyclic helper entry B reaches assertion through A.
    #[test]
    fn cyclic_memo_from_b() {
        cycle_memo_b(2);
    }

    // Should be SPARED: neutrally named test helper struct method with assertion.
    #[test]
    fn harness_method_helper_asserts() {
        let harness = PriceHarness;
        harness.exercise(10, 5, 50);
    }

    // Should be SPARED: inline suppression directly above `fn`.
    #[test]
    // rqcode:allow(assertion-free-test)
    fn suppressed_smoke_test() {
        let _ = compute_price(10, 2);
    }
}
