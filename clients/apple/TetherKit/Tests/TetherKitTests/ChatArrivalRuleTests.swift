import XCTest
@testable import TetherKit

final class ChatArrivalRuleTests: XCTestCase {
  func test_no_floor_until_the_chat_is_live() {
    for phase: ChatLinkTracker.Phase in [.connecting, .catchingUp, .lost, .ended] {
      XCTAssertNil(ChatArrivalRule.floor(phase: phase, lastID: 12))
    }
  }

  func test_a_live_chat_floors_at_its_last_row() {
    XCTAssertEqual(ChatArrivalRule.floor(phase: .live, lastID: 12), 12)
  }

  func test_an_empty_live_chat_animates_its_first_row() {
    let floor = ChatArrivalRule.floor(phase: .live, lastID: nil)
    XCTAssertTrue(ChatArrivalRule.arrives(id: 0, floor: floor))
  }

  func test_only_rows_past_the_floor_arrive() {
    XCTAssertFalse(ChatArrivalRule.arrives(id: 12, floor: 12))
    XCTAssertTrue(ChatArrivalRule.arrives(id: 13, floor: 12))
  }

  func test_a_floor_taken_when_a_turn_ends_settles_its_rows_and_admits_the_next_prompt() {
    let floor = ChatArrivalRule.floor(phase: .live, lastID: 30)
    XCTAssertFalse(ChatArrivalRule.arrives(id: 30, floor: floor))
    XCTAssertFalse(ChatArrivalRule.arrives(id: 22, floor: floor))
    XCTAssertTrue(ChatArrivalRule.arrives(id: 31, floor: floor))
  }

  func test_replayed_rows_never_arrive() {
    XCTAssertFalse(ChatArrivalRule.arrives(id: 40, floor: nil))
  }
}
