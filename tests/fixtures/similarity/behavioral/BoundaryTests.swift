import XCTest

final class BoundaryTests: XCTestCase {
    func testEmptyStringBoundary() {
        let raw = ""
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 25
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testWhitespaceStringBoundary() {
        let raw = "   "
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 25
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testSwappedBooleanBoundary() {
        let raw = "alice"
        let enabled = false
        let secondary = true
        let fallback: String? = nil
        let limit = 25
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testZeroLimitBoundaryAlpha() {
        let raw = "alice"
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 0
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testZeroLimitBoundaryBeta() {
        let raw = "bob"
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 0
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [30, 40], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 45)
        XCTAssertTrue(summary.valid)
    }

    func testNegativeLimitBoundary() {
        let raw = "alice"
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = -5
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testEmptyCollectionBoundary() {
        let raw = "alice"
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 25
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testNonNilFallbackBoundary() {
        let raw = "alice"
        let enabled = true
        let secondary = false
        let fallback: String? = "default"
        let limit = 25
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 25)
        XCTAssertTrue(summary.valid)
    }

    func testInteriorAlpha() {
        let raw = "alice"
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 100
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [10, 20], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 100)
        XCTAssertTrue(summary.valid)
    }

    func testInteriorBeta() {
        let raw = "bob"
        let enabled = true
        let secondary = false
        let fallback: String? = nil
        let limit = 250
        let tag = formatTag(raw, enabled)
        let ctx = buildContext(tag, secondary, fallback)
        let entry = normalizeEntry(raw, ctx, limit)
        let score = evaluateBatch([entry], [30, 40], ctx)
        let summary = summarizeScore(score, ctx)
        XCTAssertEqual(summary.total, 250)
        XCTAssertTrue(summary.valid)
    }
}
