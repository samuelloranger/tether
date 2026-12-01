import XCTest
@testable import TetherKit

final class ZmxSwitchTests: XCTestCase {
  private let zmx = "~/.local/bin/zmx"

  // A CLI agent never takes the alt-screen, so with a client attached the strategy must not
  // depend on what runs inside the session.
  func test_switching_with_a_session_attached_detaches_first() {
    XCTAssertEqual(
      ZmxSwitch.strategy(connected: true, attached: true),
      .type(.detachThenAttach)
    )
  }

  func test_switching_on_a_host_with_no_session_attaches_at_the_shell() {
    XCTAssertEqual(
      ZmxSwitch.strategy(connected: true, attached: false),
      .type(.attachInPlace)
    )
  }

  func test_switching_while_disconnected_redials() {
    XCTAssertEqual(ZmxSwitch.strategy(connected: false, attached: true), .redial)
    XCTAssertEqual(ZmxSwitch.strategy(connected: false, attached: false), .redial)
  }

  func test_a_detaching_switch_sends_the_detach_key_before_the_command() {
    let writes = ZmxSwitch.writes(typing: .detachThenAttach, zmx: zmx, name: "work")
    // Two elements is the contract that they go out as separate writes: the zmx
    // client discards anything carried in the same read as the detach key.
    XCTAssertEqual(writes.count, 2)
    XCTAssertEqual(writes.first, "\u{1C}")
    XCTAssertEqual(writes.last, "\u{15}\(zmx) attach 'work'\n")
  }

  func test_an_in_place_switch_is_a_single_write_with_no_detach_key() {
    let writes = ZmxSwitch.writes(typing: .attachInPlace, zmx: zmx, name: "work")
    XCTAssertEqual(writes, ["\(zmx) attach 'work'\n"])
  }

  func test_a_session_opened_for_a_command_attaches_with_it() {
    let command = ZmxSwitch.resumeCommand(sessionId: "e89c02fe", cwd: "/home/sam/my app")
    XCTAssertEqual(
      command,
      #"sh -c 'cd "${1:-$HOME}" && claude --resume "$2"; exec "${SHELL:-/bin/sh}" -l' sh '/home/sam/my app' 'e89c02fe'"#)
    let writes = ZmxSwitch.writes(typing: .detachThenAttach, zmx: zmx, name: "claude-e89c02fe", command: command)
    XCTAssertEqual(writes.last, "\u{15}\(zmx) attach 'claude-e89c02fe' \(command)\n")
  }

  func test_the_session_name_is_quoted() {
    let writes = ZmxSwitch.writes(typing: .attachInPlace, zmx: zmx, name: "my project'; rm -rf /")
    XCTAssertEqual(writes, ["\(zmx) attach 'my project'\"'\"'; rm -rf /'\n"])
  }
}

final class ZmxSessionNameTests: XCTestCase {
  func test_ordinary_names_are_valid() {
    for name in ["work", "my session", "a-b", "dév"] { XCTAssertTrue(isValidZmxSessionName(name), name) }
  }

  func test_empty_flag_like_and_control_names_are_refused() {
    for name in ["", "   ", "-h", " --force", "a\nrm -rf ~", "a\n", "a\u{1B}b", "a\u{7F}"] {
      XCTAssertFalse(isValidZmxSessionName(name), name.debugDescription)
    }
  }

  func test_an_invalid_name_types_nothing() {
    XCTAssertNil(ZmxSwitch.attachCommand(zmx: "zmx", name: "a\nid"))
    XCTAssertEqual(ZmxSwitch.writes(typing: .detachThenAttach, zmx: "zmx", name: "-x"), [])
  }
}

final class OutputScanTests: XCTestCase {
  func test_counts_a_pattern_split_across_reads() {
    var scan = OutputScan(pattern: Array("\u{1B}[2J\u{1B}[H".utf8))
    scan.feed(Data("x\u{1B}[2".utf8))
    XCTAssertEqual(scan.count, 0)
    scan.feed(Data("J\u{1B}[Hy\u{1B}[2J\u{1B}[H".utf8))
    XCTAssertEqual(scan.count, 2)
  }

  func test_only_a_possible_start_of_the_pattern_is_carried_to_the_next_read() {
    var scan = OutputScan(pattern: Array("\u{1B}c".utf8))
    scan.feed(Data("x\u{1B}".utf8))
    scan.cut()
    scan.feed(Data("c".utf8))
    XCTAssertEqual(scan.count, 0, "a cut partial match is not completed by the next read")
    scan.feed(Data("plain output, no escape".utf8))
    scan.feed(Data("\u{1B}".utf8))
    scan.feed(Data("c".utf8))
    XCTAssertEqual(scan.count, 1)
  }

  func test_a_match_in_the_kept_tail_is_not_counted_twice() {
    var scan = OutputScan(pattern: Array("\u{1B}c".utf8))
    scan.feed(Data("a\u{1B}c".utf8))
    scan.feed(Data("b".utf8))
    XCTAssertEqual(scan.count, 1)
  }
}
