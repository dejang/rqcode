import XCTest
import Testing
@testable import Shop

final class BillingTests: XCTestCase {
    private func makeOrder(_ total: Int) -> Order {
        Order(total: total)
    }

    func testDiscountHelperStyle() {
        let order = makeOrder(200)
        XCTAssertEqual(order.applyDiscount(10), 180)
    }

    func testDiscountInlineStyle() {
        let reduced = Order(total: 500).applyDiscount(20)
        XCTAssertTrue(reduced == 400)
    }
}

@Suite struct SlugSuite {
    @Test func slugStyleOne() {
        let slug = normalizeSlug("Hello World")
        #expect(slug == "hello-world")
    }

    @Test func slugStyleTwo() {
        #expect(normalizeSlug("Swift Guide") == "swift-guide")
    }
}
