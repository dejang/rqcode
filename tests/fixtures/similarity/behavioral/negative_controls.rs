pub enum Status {
    Active,
    Inactive,
}

pub fn status_code(status: Status) -> i32 {
    match status {
        Status::Active => 10,
        Status::Inactive => 20,
    }
}

pub struct Rect {
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }
}

pub fn discount_rate(pct: i32) -> i32 {
    if pct > 50 {
        return 30;
    }
    10
}

pub fn route_role(role: &str) -> i32 {
    match role {
        "admin" => 30,
        "guest" => 20,
        _ => 10,
    }
}

pub fn evaluate_gate(n: i32) -> Result<i32, &'static str> {
    if n % 2 == 0 { Ok(n) } else { Err("odd") }
}

pub fn lookup_even(n: i32) -> Option<i32> {
    if n % 2 == 0 { Some(n) } else { None }
}

pub fn is_even(n: i32) -> bool {
    n % 2 == 0
}

pub fn compute_step(n: i32) -> i32 {
    n + 5
}

pub fn trigger_panic(n: i32) -> i32 {
    match n % 3 {
        1 => panic!("alpha"),
        2 => panic!("beta"),
        _ => panic!("gamma"),
    }
}

pub fn format_doc(body: &str) -> usize {
    body.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_active() {
        assert_eq!(status_code(Status::Active), 10);
    }

    #[test]
    fn status_inactive() {
        assert_eq!(status_code(Status::Inactive), 20);
    }

    #[test]
    fn discount_below_threshold() {
        assert_eq!(discount_rate(20), 10);
    }

    #[test]
    fn discount_above_threshold() {
        assert_eq!(discount_rate(75), 30);
    }

    #[test]
    fn role_admin() {
        assert_eq!(route_role("admin"), 30);
    }

    #[test]
    fn role_guest() {
        assert_eq!(route_role("guest"), 20);
    }

    #[test]
    fn role_default_one() {
        assert_eq!(route_role("member"), 10);
    }

    #[test]
    fn role_default_two() {
        let code = route_role("viewer");
        assert!(code == 10);
    }

    #[test]
    fn gate_ok_outcome() {
        assert!(evaluate_gate(4).is_ok());
    }

    #[test]
    fn gate_err_outcome() {
        assert!(evaluate_gate(7).is_err());
    }

    #[test]
    fn lookup_some_outcome() {
        assert!(lookup_even(4).is_some());
    }

    #[test]
    fn lookup_none_outcome() {
        assert!(lookup_even(7).is_none());
    }

    #[test]
    fn even_truthy_outcome() {
        assert!(is_even(4));
    }

    #[test]
    fn even_falsy_outcome() {
        assert!(!is_even(7));
    }

    #[test]
    fn step_equality_outcome() {
        assert_eq!(compute_step(4), 9);
    }

    #[test]
    fn step_inequality_outcome() {
        assert_ne!(compute_step(6), 99);
    }

    #[test]
    #[should_panic(expected = "alpha")]
    fn panics_expected_alpha() {
        trigger_panic(4);
    }

    #[test]
    #[should_panic(expected = "beta")]
    fn panics_expected_beta() {
        trigger_panic(5);
    }

    #[test]
    #[should_panic]
    fn panics_plain() {
        trigger_panic(6);
    }

    #[test]
    fn reads_rect_width() {
        let rect = Rect::new(10, 20);
        assert_eq!(rect.width, 10);
    }

    #[test]
    fn reads_rect_height() {
        let rect = Rect::new(10, 20);
        assert_eq!(rect.height, 20);
    }

    // Parse-only fixture: external_alpha/external_beta exercise unresolved callee separation.
    #[test]
    fn external_callee_alpha() {
        let x = compute_step(10);
        assert_eq!(external_alpha(x), 15);
    }

    #[test]
    fn external_callee_beta() {
        let x = compute_step(12);
        assert_eq!(external_beta(x), 17);
    }

    #[test]
    fn formats_doc_alpha() {
        let doc = "section alpha\nfirst line of distinct structured fixture content for parser test alpha";
        assert_eq!(format_doc(doc), 85);
    }

    #[test]
    fn formats_doc_beta() {
        let doc =
            "section beta\nsecond independent document payload with completely different text body";
        assert_eq!(format_doc(doc), 84);
    }

    #[test]
    fn table_driven_compute_steps() {
        for (input, expected) in [(13, 18), (16, 21), (19, 24)] {
            assert_eq!(compute_step(input), expected);
        }
    }

    // Assertion-free smoke tests are intentionally exempt from behavioral overlapping-tests.
    #[test]
    fn smoke_compute_one() {
        let _ = compute_step(21);
    }

    #[test]
    fn smoke_compute_two() {
        let _ = compute_step(29);
    }
}
