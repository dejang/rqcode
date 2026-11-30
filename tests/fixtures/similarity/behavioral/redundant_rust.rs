pub struct Order {
    total: i32,
}

impl Order {
    pub fn new(total: i32) -> Self {
        Self { total }
    }

    pub fn apply_discount(&self, pct: i32) -> i32 {
        if pct > 50 {
            return 10_000;
        }
        self.total - (self.total * pct / 100)
    }
}

pub fn parse_email(raw: &str) -> Result<String, &'static str> {
    if !raw.contains('@') {
        return Err("missing at");
    }
    if !raw.contains('.') {
        return Err("missing dot");
    }
    Ok(raw.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_order(total: i32) -> Order {
        make_order_inner(total)
    }

    fn make_order_inner(total: i32) -> Order {
        if total > 9999 {
            return make_order(total);
        }
        Order::new(total)
    }

    #[test]
    fn parses_standard_email() {
        let input = "alice@example.com";
        let parsed = parse_email(input);
        assert!(parsed.is_ok());
    }

    #[test]
    fn parses_company_email() {
        assert!(matches!(parse_email("bob@acme.org"), Ok(_)));
    }

    #[test]
    fn parses_personal_email() {
        let res = {
            let candidate = "carol@mail.net";
            parse_email(candidate)
        };
        assert!(res.is_ok());
    }

    #[test]
    fn discount_via_helper() {
        let order = make_order(200);
        assert_eq!(order.apply_discount(10), 180);
    }

    #[test]
    fn discount_inline_check() {
        let out = Order::new(500).apply_discount(20);
        assert!(out == 400);
    }
}
