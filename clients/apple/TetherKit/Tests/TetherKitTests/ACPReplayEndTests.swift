import XCTest
@testable import TetherKit

final class ACPReplayEndTests: XCTestCase {
  private let header = "{\"_tether\":{\"replayEnd\":42}}\n"

  func test_the_header_is_taken_out_and_names_the_size() {
    var scan = ACPReplayEndScan()
    XCTAssertEqual(scan.strip(Data((header + "abc\n").utf8)), Data("abc\n".utf8))
    XCTAssertEqual(scan.end, 42)
    XCTAssertEqual(scan.strip(Data("def".utf8)), Data("def".utf8))
  }

  func test_a_header_cut_at_any_byte_is_still_found() {
    let whole = Data((header + "tail").utf8)
    for cut in 1..<header.utf8.count {
      var scan = ACPReplayEndScan()
      let got = scan.strip(whole.prefix(cut)) + scan.strip(whole.dropFirst(cut))
      XCTAssertEqual(got, Data("tail".utf8), "cut at \(cut)")
      XCTAssertEqual(scan.end, 42)
    }
  }

  func test_a_stream_without_one_passes_through_untouched() {
    var scan = ACPReplayEndScan()
    let line = Data("{\"jsonrpc\":\"2.0\"}\n".utf8)
    XCTAssertEqual(scan.strip(line), line)
    XCTAssertNil(scan.end)
  }

  func test_a_first_chunk_that_only_starts_like_the_header_is_released_when_it_diverges() {
    var scan = ACPReplayEndScan()
    XCTAssertTrue(scan.strip(Data("{\"_tether\":".utf8)).isEmpty)
    XCTAssertEqual(scan.strip(Data("{\"x\":1}\n".utf8)), Data("{\"_tether\":{\"x\":1}\n".utf8))
    XCTAssertNil(scan.end)
  }

  func test_a_malformed_size_is_not_a_header() {
    var scan = ACPReplayEndScan()
    let line = Data("{\"_tether\":{\"replayEnd\":x}}\n".utf8)
    XCTAssertEqual(scan.strip(line), line)
    XCTAssertNil(scan.end)
  }

  func test_the_header_is_not_counted_and_the_replay_is_reached_at_the_named_size() throws {
    let line = Data("{\"jsonrpc\":\"2.0\",\"method\":\"x\",\"params\":{}}\n".utf8)
    var builder = ChatTranscriptBuilder()
    XCTAssertEqual(builder.replayProgress, .unannounced)
    try builder.feed(Data("{\"_tether\":{\"replayEnd\":\(line.count * 2)}}\n".utf8))
    XCTAssertEqual(builder.receivedBytes, 0)
    XCTAssertEqual(builder.replayProgress, .announced)
    try builder.feed(line)
    XCTAssertEqual(builder.replayProgress, .announced)
    try builder.feed(line)
    XCTAssertEqual(builder.receivedBytes, line.count * 2)
    XCTAssertEqual(builder.replayProgress, .reached)
  }

  func test_a_replay_with_nothing_to_send_is_reached_by_the_header_alone() throws {
    var builder = ChatTranscriptBuilder()
    try builder.feed(Data("{\"_tether\":{\"replayEnd\":0}}\n".utf8))
    XCTAssertEqual(builder.replayProgress, .reached)
  }
}
