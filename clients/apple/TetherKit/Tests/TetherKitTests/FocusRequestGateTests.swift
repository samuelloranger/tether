import XCTest
@testable import TetherKit

final class FocusRequestGateTests: XCTestCase {
  func testEachBumpIsAnsweredOnce() {
    var handled = 0
    XCTAssertFalse(FocusRequestGate.consume(0, handled: &handled))
    XCTAssertTrue(FocusRequestGate.consume(1, handled: &handled))
    XCTAssertFalse(FocusRequestGate.consume(1, handled: &handled))
    XCTAssertTrue(FocusRequestGate.consume(2, handled: &handled))
  }
}
