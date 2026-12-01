import XCTest
@testable import App

final class AccountTests: XCTestCase {
    func testGetLabelOnly() {
        let account = Account(id: 1, label: "primary")
        XCTAssertEqual(account.getLabel(), "primary")
    }

    func testSetAndGetLabel() {
        var account = Account(id: 1, label: "primary")
        account.setLabel("secondary")
        XCTAssertEqual(account.getLabel(), "secondary")
    }

    func testIsHighPriority() {
        let account = Account(id: 250, label: "vip")
        XCTAssertTrue(account.isHighPriority())
    }

    func testStrictTokenInitWithGetter() {
        let token = StrictToken(raw: "abc-123", strict: false)
        XCTAssertEqual(token.value(), "abc-123")
    }

    // rqcode:allow(trivial-test-target)
    func testSuppressedTrivial() {
        let account = Account(id: 1, label: "primary")
        XCTAssertEqual(account.getLabel(), "primary")
    }
}
