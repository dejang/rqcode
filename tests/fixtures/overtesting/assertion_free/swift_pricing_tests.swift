import XCTest
import Testing
@testable import App

final class PricingTests: XCTestCase {
    // Neutrally named helper that DOES assert.
    private func exerciseTotal(price: Int, qty: Int, expected: Int) {
        XCTAssertEqual(computeTotal(price: price, qty: qty), expected)
    }

    // Misleadingly named helper with NO assertion.
    private func verifyWithoutCheck() {
        _ = computeTotal(price: 10, qty: 2)
    }

    private func runWithoutChecking() {
        _ = computeTotal(price: 10, qty: 2)
    }

    func testSmokeNoAssertion() {
        _ = computeTotal(price: 100, qty: 2)
    }

    func testHelperWithoutAssertion() {
        runWithoutChecking()
    }

    func testMisleadingVerifyHelper() {
        verifyWithoutCheck()
    }

    func testXCTAssertEqual() {
        XCTAssertEqual(computeTotal(price: 100, qty: 2), 200)
    }

    func testXCTFailInBranch() {
        if computeTotal(price: 10, qty: 2) != 20 {
            XCTFail("unexpected total")
        }
    }

    func testXCTUnwrap() throws {
        _ = try XCTUnwrap(findItem(id: 1))
    }

    func testXCTAssertThrowsError() {
        XCTAssertThrowsError(try strictParse("bad"))
    }

    func testTransitiveHelper() {
        exerciseTotal(price: 10, qty: 3, expected: 30)
    }

    // rqcode:allow(assertion-free-test)
    func testSuppressedSmoke() {
        _ = computeTotal(price: 10, qty: 2)
    }
}

@Test func swiftTestingExpect() {
    #expect(computeTotal(price: 10, qty: 2) == 20)
}

@Test func swiftTestingRequire() throws {
    _ = try #require(findItem(id: 1))
}

@Test func swiftTestingSmokeNoAssertion() {
    _ = computeTotal(price: 10, qty: 2)
}
