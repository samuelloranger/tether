import XCTest
@testable import TetherKit

final class SessionTabStateTests: XCTestCase {
  private func session(_ name: String, created: Int) -> ZmxSession {
    ZmxSession(name: name, pid: 1, clients: 0, created: created, cwd: "/")
  }

  private func state(_ sessions: [ZmxSession], active: String? = nil) -> SessionTabState {
    var state = SessionTabState()
    _ = state.reconcile(listed: sessions)
    if let active { _ = state.select(active) }
    return state
  }

  func test_tabs_are_ordered_by_creation_oldest_left() {
    let listed = [session("c", created: 30), session("a", created: 10), session("b", created: 20)]
    XCTAssertEqual(SessionTabState.ordered(listed), ["a", "b", "c"])
  }

  func test_first_listing_selects_nothing() {
    var state = SessionTabState()
    _ = state.reconcile(listed: [session("a", created: 1), session("b", created: 2)])
    XCTAssertNil(state.active)
    XCTAssertTrue(state.attached.isEmpty)
    XCTAssertEqual(state.names, ["a", "b"])
  }

  func test_a_session_that_appears_gets_a_tab_at_its_place() {
    var state = state([session("a", created: 1), session("c", created: 3)], active: "a")
    _ = state.reconcile(listed: [session("a", created: 1), session("b", created: 2), session("c", created: 3)])
    XCTAssertEqual(state.names, ["a", "b", "c"])
    XCTAssertEqual(state.active, "a")
  }

  func test_an_active_tab_whose_session_ended_leaves_no_tab_active() {
    var state = state([session("a", created: 1), session("b", created: 2), session("c", created: 3)], active: "b")
    let change = state.reconcile(listed: [session("a", created: 1), session("c", created: 3)])
    XCTAssertEqual(change.removed, ["b"])
    XCTAssertNil(state.active)
    XCTAssertEqual(state.names, ["a", "c"])
  }

  func test_an_empty_listing_leaves_no_tabs_and_no_active() {
    var state = state([session("a", created: 1)], active: "a")
    _ = state.reconcile(listed: [])
    XCTAssertTrue(state.names.isEmpty)
    XCTAssertNil(state.active)
    XCTAssertTrue(state.attached.isEmpty)
  }

  func test_removing_a_background_tab_keeps_the_active_one() {
    var state = state([session("a", created: 1), session("b", created: 2)], active: "a")
    let change = state.reconcile(listed: [session("a", created: 1)])
    XCTAssertEqual(change.removed, ["b"])
    XCTAssertEqual(state.active, "a")
  }

  func test_a_new_tab_survives_listings_that_do_not_show_it_yet() {
    var state = state([session("a", created: 1)], active: "a")
    _ = state.open("fresh")
    state.attachSent("fresh")
    for _ in 0..<SessionTabState.unconfirmedListings {
      _ = state.reconcile(listed: [session("a", created: 1)])
      XCTAssertEqual(state.names, ["a", "fresh"])
    }
    let change = state.reconcile(listed: [session("a", created: 1)])
    XCTAssertEqual(change.removed, ["fresh"])
    XCTAssertNil(state.active)
  }

  func test_a_tab_still_attaching_survives_any_number_of_listings() {
    var state = state([session("a", created: 1)], active: "a")
    _ = state.open("fresh")
    for _ in 0..<(SessionTabState.unconfirmedListings + 2) {
      let change = state.reconcile(listed: [session("a", created: 1)])
      XCTAssertTrue(change.removed.isEmpty)
    }
    XCTAssertEqual(state.names, ["a", "fresh"])
    state.attachSent("fresh")
    for _ in 0..<SessionTabState.unconfirmedListings { _ = state.reconcile(listed: [session("a", created: 1)]) }
    XCTAssertEqual(state.names, ["a", "fresh"], "the grace counts from the attach, not from the listings before it")
    XCTAssertEqual(state.reconcile(listed: [session("a", created: 1)]).removed, ["fresh"])
  }

  func test_a_confirmed_tab_is_dropped_when_it_disappears() {
    var state = state([session("a", created: 1)], active: "a")
    _ = state.open("fresh")
    state.attachSent("fresh")
    _ = state.reconcile(listed: [session("a", created: 1), session("fresh", created: 5)])
    let change = state.reconcile(listed: [session("a", created: 1)])
    XCTAssertEqual(change.removed, ["fresh"])
  }

  func test_the_eleventh_attached_tab_evicts_the_least_recently_viewed() {
    let all = (0..<12).map { session("s\($0)", created: $0) }
    var state = SessionTabState()
    _ = state.reconcile(listed: all)
    var evicted: [String] = []
    for index in 0..<11 { evicted += state.select("s\(index)") }
    XCTAssertEqual(evicted, ["s0"])
    XCTAssertEqual(state.attached.count, SessionTabState.maxAttached)
    XCTAssertFalse(state.attached.contains("s0"))
    XCTAssertTrue(state.attached.contains("s10"))
  }

  func test_viewing_a_tab_again_protects_it_from_eviction() {
    var state = SessionTabState()
    let all = (0..<12).map { session("s\($0)", created: $0) }
    _ = state.reconcile(listed: all)
    for index in 0..<10 { _ = state.select("s\(index)") }
    _ = state.select("s0")
    XCTAssertEqual(state.select("s10"), ["s1"])
  }

  func test_new_session_name_follows_the_ios_rule() {
    XCTAssertEqual(SessionTabState.newSessionName(existing: []), "default")
    XCTAssertEqual(SessionTabState.newSessionName(existing: ["default"]), "session-2")
    XCTAssertEqual(SessionTabState.newSessionName(existing: ["default", "session-3"]), "session-4")
    XCTAssertEqual(SessionTabState.newSessionName(existing: ["a", "session-3", "c"]), "session-4")
  }

  func test_a_bell_marks_only_background_tabs_and_viewing_clears_it() {
    var state = state([session("a", created: 1), session("b", created: 2)], active: "a")
    state.noteBell("a")
    XCTAssertTrue(state.attention.isEmpty)
    state.noteBell("b")
    XCTAssertEqual(state.attention, ["b"])
    _ = state.select("b")
    XCTAssertTrue(state.attention.isEmpty)
    state.noteBell("missing")
    XCTAssertTrue(state.attention.isEmpty)
  }

  func test_neighbour_wraps_in_both_directions() {
    let state = state([session("a", created: 1), session("b", created: 2), session("c", created: 3)], active: "c")
    XCTAssertEqual(state.neighbour(offset: 1), "a")
    XCTAssertEqual(state.neighbour(offset: -1), "b")
    XCTAssertNil(self.state([session("a", created: 1)], active: "a").neighbour(offset: 1))
  }

  func test_name_at_index_is_nil_past_the_end() {
    let state = state([session("a", created: 1)], active: "a")
    XCTAssertEqual(state.name(at: 0), "a")
    XCTAssertNil(state.name(at: 1))
    XCTAssertNil(state.name(at: -1))
  }

  func test_emptying_two_tabs_at_once_selects_nothing() {
    var state = state([session("a", created: 1), session("b", created: 2)], active: "a")
    let change = state.reconcile(listed: [])
    XCTAssertEqual(Set(change.removed), ["a", "b"])
    XCTAssertNil(state.active)
    XCTAssertTrue(state.names.isEmpty)
  }

  func test_a_killed_session_stays_out_until_a_listing_stops_showing_it() {
    var state = state([session("a", created: 1), session("b", created: 2)], active: "a")
    state.markKilled("b")
    _ = state.reconcile(listed: [session("a", created: 1), session("b", created: 2)])
    XCTAssertEqual(state.names, ["a"])
    _ = state.reconcile(listed: [session("a", created: 1)])
    _ = state.reconcile(listed: [session("a", created: 1), session("b", created: 9)])
    XCTAssertEqual(state.names, ["a", "b"], "a new session reusing the name is a real one")
  }
}
