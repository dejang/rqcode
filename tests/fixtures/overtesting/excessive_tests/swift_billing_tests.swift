import XCTest
@testable import App

final class BillingTests: XCTestCase {
    func testCalcFeeCase1() { XCTAssertEqual(calcFee(amount: -5), 0) }
    func testCalcFeeCase2() { XCTAssertEqual(calcFee(amount: 0), 0) }
    func testCalcFeeCase3() { XCTAssertEqual(calcFee(amount: 1), 5) }
    func testCalcFeeCase4() { XCTAssertEqual(calcFee(amount: 3), 7) }
    func testCalcFeeCase5() { XCTAssertEqual(calcFee(amount: 10), 14) }
    func testCalcFeeCase6() { XCTAssertEqual(calcFee(amount: 20), 24) }
    func testCalcFeeCase7() { XCTAssertEqual(calcFee(amount: 40), 44) }
    func testCalcFeeCase8() { XCTAssertEqual(calcFee(amount: 80), 84) }
    func testCalcFeeCase9() { XCTAssertEqual(calcFee(amount: 100), 104) }

    func testRouteTier1() { XCTAssertEqual(routeTier(score: -1, active: false, priority: 0), "invalid") }
    func testRouteTier2() { XCTAssertEqual(routeTier(score: 10, active: true, priority: 8), "expedited") }
    func testRouteTier3() { XCTAssertEqual(routeTier(score: 10, active: false, priority: 0), "low") }
    func testRouteTier4() { XCTAssertEqual(routeTier(score: 20, active: true, priority: 0), "low") }
    func testRouteTier5() { XCTAssertEqual(routeTier(score: 10, active: false, priority: 1), "medium") }
    func testRouteTier6() { XCTAssertEqual(routeTier(score: 20, active: true, priority: 1), "medium") }
    func testRouteTier7() { XCTAssertEqual(routeTier(score: 10, active: false, priority: 2), "high") }
    func testRouteTier8() { XCTAssertEqual(routeTier(score: 20, active: false, priority: 3), "standard") }
    func testRouteTier9() { XCTAssertEqual(routeTier(score: 30, active: false, priority: 4), "standard") }
}
