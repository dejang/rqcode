// Should be FLAGGED: 9 focused tests for 1 branch (effective complexity 2, budget 4).
pub fn apply_flat_fee(amount: i64) -> i64 {
    if amount > 0 { amount + 5 } else { 0 }
}

pub struct Tag {
    value: i64,
}

impl Tag {
    // Should be FLAGGED: 9 focused tests exclusively targeting this clamping constructor.
    pub fn new(value: i64) -> Self {
        let clamped = if value > 0 { value } else { 0 };
        Self { value: clamped }
    }

    pub fn value(&self) -> i64 {
        self.value
    }
}

// Should be SPARED: 6 decision points (effective complexity 7, budget 14 >= 9 tests).
pub fn classify_tier(score: i64, vip: bool, promo: bool) -> &'static str {
    if score < 0 {
        return "invalid";
    }
    if vip && promo {
        return "platinum";
    }
    match score {
        0..=9 => "starter",
        10..=49 => "silver",
        50..=99 => "gold",
        _ => "diamond",
    }
}

fn base_tier_discount(tier: u8) -> i64 {
    match tier {
        0 => 0,
        1 => 5,
        2 => 10,
        _ => 15,
    }
}

fn rush_surcharge(amount: i64, rush: bool) -> i64 {
    if rush && amount < 100 {
        return 12;
    }
    if rush {
        return 6;
    }
    0
}

// Should be SPARED: clean public facade whose private helpers provide 6 branches (complexity 7).
pub fn evaluate_order(amount: i64, tier: u8, rush: bool) -> i64 {
    amount - base_tier_discount(tier) + rush_surcharge(amount, rush)
}

// Should be SPARED: table-driven loop test counts as 1 test.
pub fn clamp_percent(value: i64) -> i64 {
    if value < 0 {
        0
    } else if value > 100 {
        100
    } else {
        value
    }
}

pub struct Cart {
    total: i64,
}

impl Cart {
    // Should be SPARED: same non-trivial clamp branch as Tag::new, but used as fixture setup
    // across tests of 3 other methods rather than tested exclusively.
    pub fn new(total: i64) -> Self {
        let clamped = if total > 0 { total } else { 0 };
        Self { total: clamped }
    }

    // Should be SPARED: trivial getter used to inspect results.
    pub fn total(&self) -> i64 {
        self.total
    }

    pub fn add_item(&mut self, price: i64) {
        if price > 0 {
            self.total += price;
        }
    }

    pub fn apply_coupon(&mut self, discount: i64) {
        if discount > 0 && discount <= self.total {
            self.total -= discount;
        }
    }

    pub fn finalize(&mut self, tax_pct: i64) {
        if tax_pct > 0 {
            self.total += self.total * tax_pct / 100;
        }
    }
}

// Should be SPARED: only 6 focused tests (< min_excessive_tests = 8).
pub fn double_positive(x: i64) -> i64 {
    if x > 0 { x * 2 } else { 0 }
}

// Should be SPARED: inline suppression on the target function.
// rqcode:allow(excessive-tests-for-target)
pub fn suppressed_fee(amount: i64) -> i64 {
    if amount > 0 { amount + 3 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::{
        Cart, Tag, apply_flat_fee, clamp_percent, classify_tier, double_positive, evaluate_order,
        suppressed_fee,
    };

    // 9 focused tests on apply_flat_fee
    #[test]
    fn flat_fee_case_1() {
        assert_eq!(apply_flat_fee(-10), 0);
    }
    #[test]
    fn flat_fee_case_2() {
        assert_eq!(apply_flat_fee(0), 0);
    }
    #[test]
    fn flat_fee_case_3() {
        assert_eq!(apply_flat_fee(1), 6);
    }
    #[test]
    fn flat_fee_case_4() {
        assert_eq!(apply_flat_fee(5), 10);
    }
    #[test]
    fn flat_fee_case_5() {
        assert_eq!(apply_flat_fee(10), 15);
    }
    #[test]
    fn flat_fee_case_6() {
        assert_eq!(apply_flat_fee(25), 30);
    }
    #[test]
    fn flat_fee_case_7() {
        assert_eq!(apply_flat_fee(50), 55);
    }
    #[test]
    fn flat_fee_case_8() {
        assert_eq!(apply_flat_fee(100), 105);
    }
    #[test]
    fn flat_fee_case_9() {
        assert_eq!(apply_flat_fee(250), 255);
    }

    // 9 focused tests exclusively targeting Tag::new
    #[test]
    fn tag_new_case_1() {
        assert_eq!(Tag::new(-5).value(), 0);
    }
    #[test]
    fn tag_new_case_2() {
        assert_eq!(Tag::new(0).value(), 0);
    }
    #[test]
    fn tag_new_case_3() {
        assert_eq!(Tag::new(1).value(), 1);
    }
    #[test]
    fn tag_new_case_4() {
        assert_eq!(Tag::new(2).value(), 2);
    }
    #[test]
    fn tag_new_case_5() {
        assert_eq!(Tag::new(5).value(), 5);
    }
    #[test]
    fn tag_new_case_6() {
        assert_eq!(Tag::new(10).value(), 10);
    }
    #[test]
    fn tag_new_case_7() {
        assert_eq!(Tag::new(20).value(), 20);
    }
    #[test]
    fn tag_new_case_8() {
        assert_eq!(Tag::new(50).value(), 50);
    }
    #[test]
    fn tag_new_case_9() {
        assert_eq!(Tag::new(99).value(), 99);
    }

    // 9 focused tests on branch-heavy classify_tier
    #[test]
    fn tier_case_1() {
        assert_eq!(classify_tier(-1, false, false), "invalid");
    }
    #[test]
    fn tier_case_2() {
        assert_eq!(classify_tier(5, true, true), "platinum");
    }
    #[test]
    fn tier_case_3() {
        assert_eq!(classify_tier(0, false, false), "starter");
    }
    #[test]
    fn tier_case_4() {
        assert_eq!(classify_tier(9, true, false), "starter");
    }
    #[test]
    fn tier_case_5() {
        assert_eq!(classify_tier(10, false, true), "silver");
    }
    #[test]
    fn tier_case_6() {
        assert_eq!(classify_tier(49, false, false), "silver");
    }
    #[test]
    fn tier_case_7() {
        assert_eq!(classify_tier(50, false, false), "gold");
    }
    #[test]
    fn tier_case_8() {
        assert_eq!(classify_tier(99, false, false), "gold");
    }
    #[test]
    fn tier_case_9() {
        assert_eq!(classify_tier(100, false, false), "diamond");
    }

    // 9 focused tests on facade evaluate_order (backed by private helpers)
    #[test]
    fn order_case_1() {
        assert_eq!(evaluate_order(50, 0, false), 50);
    }
    #[test]
    fn order_case_2() {
        assert_eq!(evaluate_order(50, 1, false), 45);
    }
    #[test]
    fn order_case_3() {
        assert_eq!(evaluate_order(50, 2, false), 40);
    }
    #[test]
    fn order_case_4() {
        assert_eq!(evaluate_order(50, 3, false), 35);
    }
    #[test]
    fn order_case_5() {
        assert_eq!(evaluate_order(50, 0, true), 62);
    }
    #[test]
    fn order_case_6() {
        assert_eq!(evaluate_order(100, 0, true), 106);
    }
    #[test]
    fn order_case_7() {
        assert_eq!(evaluate_order(100, 1, true), 101);
    }
    #[test]
    fn order_case_8() {
        assert_eq!(evaluate_order(100, 2, true), 96);
    }
    #[test]
    fn order_case_9() {
        assert_eq!(evaluate_order(200, 3, true), 191);
    }

    // 1 table-driven loop test on clamp_percent
    #[test]
    fn clamp_percent_table() {
        for (input, expected) in [
            (-50, 0),
            (-1, 0),
            (0, 0),
            (1, 1),
            (25, 25),
            (50, 50),
            (75, 75),
            (99, 99),
            (100, 100),
            (101, 100),
            (200, 100),
            (999, 100),
        ] {
            assert_eq!(clamp_percent(input), expected);
        }
    }

    // 9 tests across 3 Cart methods all sharing non-trivial Cart::new and trivial cart.total()
    #[test]
    fn cart_add_1() {
        let mut c = Cart::new(10);
        c.add_item(5);
        assert_eq!(c.total(), 15);
    }
    #[test]
    fn cart_add_2() {
        let mut c = Cart::new(10);
        c.add_item(0);
        assert_eq!(c.total(), 10);
    }
    #[test]
    fn cart_add_3() {
        let mut c = Cart::new(10);
        c.add_item(-4);
        assert_eq!(c.total(), 10);
    }
    #[test]
    fn cart_coupon_1() {
        let mut c = Cart::new(50);
        c.apply_coupon(10);
        assert_eq!(c.total(), 40);
    }
    #[test]
    fn cart_coupon_2() {
        let mut c = Cart::new(50);
        c.apply_coupon(0);
        assert_eq!(c.total(), 50);
    }
    #[test]
    fn cart_coupon_3() {
        let mut c = Cart::new(50);
        c.apply_coupon(90);
        assert_eq!(c.total(), 50);
    }
    #[test]
    fn cart_finalize_1() {
        let mut c = Cart::new(100);
        c.finalize(10);
        assert_eq!(c.total(), 110);
    }
    #[test]
    fn cart_finalize_2() {
        let mut c = Cart::new(100);
        c.finalize(0);
        assert_eq!(c.total(), 100);
    }
    #[test]
    fn cart_finalize_3() {
        let mut c = Cart::new(200);
        c.finalize(5);
        assert_eq!(c.total(), 210);
    }

    // 6 tests on double_positive (< min_excessive_tests = 8, == 6 boundary)
    #[test]
    fn double_case_1() {
        assert_eq!(double_positive(-2), 0);
    }
    #[test]
    fn double_case_2() {
        assert_eq!(double_positive(0), 0);
    }
    #[test]
    fn double_case_3() {
        assert_eq!(double_positive(1), 2);
    }
    #[test]
    fn double_case_4() {
        assert_eq!(double_positive(4), 8);
    }
    #[test]
    fn double_case_5() {
        assert_eq!(double_positive(10), 20);
    }
    #[test]
    fn double_case_6() {
        assert_eq!(double_positive(50), 100);
    }

    // 9 tests on suppressed_fee
    #[test]
    fn suppressed_case_1() {
        assert_eq!(suppressed_fee(-1), 0);
    }
    #[test]
    fn suppressed_case_2() {
        assert_eq!(suppressed_fee(0), 0);
    }
    #[test]
    fn suppressed_case_3() {
        assert_eq!(suppressed_fee(1), 4);
    }
    #[test]
    fn suppressed_case_4() {
        assert_eq!(suppressed_fee(2), 5);
    }
    #[test]
    fn suppressed_case_5() {
        assert_eq!(suppressed_fee(5), 8);
    }
    #[test]
    fn suppressed_case_6() {
        assert_eq!(suppressed_fee(10), 13);
    }
    #[test]
    fn suppressed_case_7() {
        assert_eq!(suppressed_fee(20), 23);
    }
    #[test]
    fn suppressed_case_8() {
        assert_eq!(suppressed_fee(50), 53);
    }
    #[test]
    fn suppressed_case_9() {
        assert_eq!(suppressed_fee(100), 103);
    }
}
