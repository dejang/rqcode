import XCTest
import Testing
@testable import Shop

final class NegativeControlsTests: XCTestCase {
    func testEnumActive() {
        XCTAssertEqual(accountCode(.active), 10)
    }

    func testEnumInactive() {
        XCTAssertEqual(accountCode(.inactive), 20)
    }

    func testDiscountBelow() {
        XCTAssertEqual(discountRate(20), 10)
    }

    func testDiscountAbove() {
        XCTAssertEqual(discountRate(75), 30)
    }

    func testRoleAdmin() {
        XCTAssertEqual(routeRole("admin"), 30)
    }

    func testRoleGuest() {
        XCTAssertEqual(routeRole("guest"), 20)
    }

    func testRoleDefaultOne() {
        XCTAssertEqual(routeRole("member"), 10)
    }

    func testRoleDefaultTwo() {
        let code = routeRole("viewer")
        XCTAssertTrue(code == 10)
    }

    func testStepEqual() {
        XCTAssertEqual(computeStep(4), 9)
    }

    func testStepNotEqual() {
        XCTAssertNotEqual(computeStep(6), 99)
    }

    func testEvenTrue() {
        XCTAssertTrue(isEven(4))
    }

    func testEvenFalse() {
        XCTAssertFalse(isEven(7))
    }

    func testLookupNotNil() {
        XCTAssertNotNil(lookupEven(4))
    }

    func testLookupNil() {
        XCTAssertNil(lookupEven(7))
    }

    func testRiskyThrows() {
        XCTAssertThrowsError(try riskyStep(4))
    }

    func testRiskyNoThrow() {
        XCTAssertNoThrow(try riskyStep(7))
    }
}

@Suite struct NegativeControlsSuite {
    @Test func expectThrowsError() {
        #expect(throws: Error.self) {
            try riskyParse(4)
        }
    }

    @Test func expectValue() throws {
        let value = try riskyParse(7)
        #expect(value == 28)
    }
}
