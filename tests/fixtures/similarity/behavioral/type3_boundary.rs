#[test]
fn type3_base() {
    let mut bag = Vec::new();
    let raw = "alice";
    let flag = true;
    let limit = 100;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 100);
    assert!(summary.is_valid());
}

#[test]
fn type3_extra_interior_statement() {
    let mut bag = Vec::new();
    let raw = "bob";
    let flag = true;
    let limit = 250;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    bag.push(normalize_entry("carol", &ctx, limit));
    let score = evaluate_batch(&bag, &[30, 40], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 250);
    assert!(summary.is_valid());
}

#[test]
fn type3_extra_boundary_statement() {
    let mut bag = Vec::new();
    let raw = "bob";
    let flag = true;
    let limit = 250;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    bag.push(normalize_entry("", &ctx, limit));
    let score = evaluate_batch(&bag, &[30, 40], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 250);
    assert!(summary.is_valid());
}
