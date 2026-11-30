test("empty string boundary", () => {
    const raw = "";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 25;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("whitespace string boundary", () => {
    const raw = "   ";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 25;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("null vs non-null boundary", () => {
    const raw = "alice";
    const enabled = true;
    const secondary = false;
    const fallback = "default";
    const limit = 25;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("swapped boolean boundary", () => {
    const raw = "alice";
    const enabled = false;
    const secondary = true;
    const fallback = null;
    const limit = 25;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("zero limit boundary alpha", () => {
    const raw = "alice";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 0;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("zero limit boundary beta", () => {
    const raw = "bob";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 0;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [30, 40], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(45);
    expect(summary.valid).toBe(true);
});

test("negative limit boundary", () => {
    const raw = "alice";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = -5;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("empty collection boundary", () => {
    const raw = "alice";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 25;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(25);
    expect(summary.valid).toBe(true);
});

test("interior case alpha", () => {
    const raw = "alice";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 100;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [10, 20], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(100);
    expect(summary.valid).toBe(true);
});

test("interior case beta", () => {
    const raw = "bob";
    const enabled = true;
    const secondary = false;
    const fallback = null;
    const limit = 250;
    const tag = formatTag(raw, enabled);
    const ctx = buildContext(tag, secondary, fallback);
    const entry = normalizeEntry(raw, ctx, limit);
    const score = evaluateBatch([entry], [30, 40], ctx);
    const summary = summarizeScore(score, ctx);
    expect(summary.total).toBe(250);
    expect(summary.valid).toBe(true);
});
