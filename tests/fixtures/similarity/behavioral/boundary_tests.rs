#[test]
fn checks_empty_string_boundary() {
    let mut bag = Vec::new();
    let raw = "";
    let flag = true;
    let secondary = false;
    let limit = 25;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 25);
    assert!(summary.is_valid());
}

#[test]
fn checks_whitespace_string_boundary() {
    let mut bag = Vec::new();
    let raw = "   ";
    let flag = true;
    let secondary = false;
    let limit = 25;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 25);
    assert!(summary.is_valid());
}

#[test]
fn checks_normal_string_interior_a() {
    let mut bag = Vec::new();
    let raw = "alice";
    let flag = true;
    let secondary = false;
    let limit = 100;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 100);
    assert!(summary.is_valid());
}

#[test]
fn checks_normal_string_interior_b() {
    let mut bag = Vec::new();
    let raw = "bob";
    let flag = true;
    let secondary = false;
    let limit = 250;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[30, 40], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 250);
    assert!(summary.is_valid());
}

#[test]
fn checks_zero_limit_boundary_a() {
    let mut bag = Vec::new();
    let raw = "alice";
    let flag = true;
    let secondary = false;
    let limit = 0;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 25);
    assert!(summary.is_valid());
}

#[test]
fn checks_zero_limit_boundary_b() {
    let mut bag = Vec::new();
    let raw = "bob";
    let flag = true;
    let secondary = false;
    let limit = 0;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[30, 40], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 45);
    assert!(summary.is_valid());
}

#[test]
fn checks_negative_limit_boundary() {
    let mut bag = Vec::new();
    let raw = "alice";
    let flag = true;
    let secondary = false;
    let limit = -5;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 25);
    assert!(summary.is_valid());
}

#[test]
fn checks_swapped_boolean_boundary() {
    let mut bag = Vec::new();
    let raw = "alice";
    let flag = false;
    let secondary = true;
    let limit = 100;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[10, 20], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 100);
    assert!(summary.is_valid());
}

#[test]
fn checks_empty_collection_boundary() {
    let mut bag = Vec::new();
    let raw = "alice";
    let flag = true;
    let secondary = false;
    let limit = 100;
    let tag = format_tag(raw, flag);
    let ctx = build_context(&tag, secondary, limit);
    let cleaned = normalize_entry(raw, &ctx, limit);
    bag.push(cleaned);
    let score = evaluate_batch(&bag, &[], &ctx);
    let summary = summarize_score(&score, &ctx);
    assert_eq!(summary.total(), 100);
    assert!(summary.is_valid());
}
