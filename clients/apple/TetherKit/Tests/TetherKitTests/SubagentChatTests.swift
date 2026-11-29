import XCTest
@testable import TetherKit

final class SubagentChatTests: XCTestCase {
  private func child(_ id: String, _ title: String, parent: String, status: ACPToolStatus = .inProgress) -> ACPUpdate {
    var fields = ACPToolFields(id: id)
    fields.title = title
    fields.status = status
    fields.parentId = parent
    return .toolCall(fields)
  }

  private func reduce(_ events: [ACPUpdate], from state: ChatState = ChatState()) -> ChatState {
    events.reduce(state) { ChatReducer.reduce($0, .message(.update($1))) }
  }

  private func launch(_ id: String = "a", background: Bool = false, status: ACPToolStatus = .inProgress) -> [ACPUpdate] {
    var input = ["description": "Read the notes", "prompt": "Read a.txt and b.txt", "model": "haiku"]
    if background { input["run_in_background"] = "true" }
    return [.toolCall(ACPToolFields(id: id, title: "Agent", kind: .think, status: status, toolName: "Agent", input: input))]
  }

  private func call(_ state: ChatState, _ index: Int = 0) -> ChatToolCall? {
    let calls = state.items.compactMap { if case let .tool(call) = $0.kind { call } else { nil } }
    return index < calls.count ? calls[index] : nil
  }

  func test_a_subagent_chunk_from_the_adapter_decodes_with_its_launch() {
    let line = #"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"I'll read the two files."},"_meta":{"claudeCode":{"parentToolUseId":"toolu_launch"}},"messageId":"msg_1"}}}"#
    guard case let .scopedUpdate(update, _) = ACPDecoder.decode(Data(line.utf8)) else { return XCTFail("not an update") }
    XCTAssertEqual(update, .subagentMessage(text: "I'll read the two files.", messageId: "msg_1", parentId: "toolu_launch"))
    let thought = #"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hmm"},"_meta":{"claudeCode":{"parentToolUseId":"toolu_launch"}}}}}"#
    guard case let .scopedUpdate(decoded, _) = ACPDecoder.decode(Data(thought.utf8)) else { return XCTFail("not an update") }
    XCTAssertEqual(decoded, .subagentThought(text: "hmm", parentId: "toolu_launch"))
  }

  func test_subagent_prose_goes_to_its_row_in_order_with_its_tool_calls_and_never_to_the_transcript() {
    let state = reduce(launch() + [
      .subagentMessage(text: "I'll read ", messageId: "m1", parentId: "a"),
      .subagentMessage(text: "both files.", messageId: "m1", parentId: "a"),
      .subagentThought(text: "a first, ", parentId: "a"),
      .subagentThought(text: "then b", parentId: "a"),
      child("r1", "Read a.txt", parent: "a"),
      child("r2", "Read b.txt", parent: "a"),
      .subagentMessage(text: "alpha beta", messageId: "m2", parentId: "a"),
    ])
    XCTAssertEqual(state.items.count, 1, "nothing but the launch row in the transcript")
    XCTAssertEqual(call(state)?.log, [
      .message(text: "I'll read both files.", messageId: "m1"),
      .thought(text: "a first, then b"),
      .tool(id: "r1"),
      .tool(id: "r2"),
      .message(text: "alpha beta", messageId: "m2"),
    ])
  }

  func test_a_nested_subagents_prose_joins_the_top_level_row() {
    var inner = ACPToolFields(id: "inner", title: "Agent", status: .inProgress, toolName: "Agent")
    inner.parentId = "a"
    let state = reduce(launch() + [.toolCall(inner), .subagentMessage(text: "deep", messageId: "m", parentId: "inner")])
    XCTAssertEqual(call(state)?.log, [.tool(id: "inner"), .message(text: "deep", messageId: "m")])
  }

  func test_a_background_subagents_text_after_the_turn_marks_the_agent_at_work() {
    // The cost report ends a turn the agent started on its own.
    let turnEnd = ACPUpdate.usage(used: 1, size: 10, cost: ChatCost(amount: 0.01, currency: "USD"), modelId: nil)
    var session = ACPResult()
    session.sessionId = "s1"
    let live = ChatReducer.reduce(ChatState(), .message(.response(id: .int(1), result: session)))
    var state = reduce(launch(background: true, status: .completed) + [turnEnd], from: live)
    XCTAssertEqual(state.turn, .idle)
    state = reduce([.subagentMessage(text: "still going", messageId: "m", parentId: "a")], from: state)
    XCTAssertEqual(state.turn, .working)
    state = reduce([turnEnd, .subagentMessage(text: "stray", messageId: "x", parentId: "missing")], from: state)
    XCTAssertEqual(state.turn, .idle, "dropped text changes nothing")
  }

  func test_prose_for_an_unknown_launch_is_dropped() {
    let state = reduce([.subagentMessage(text: "stray", messageId: "m", parentId: "missing")])
    XCTAssertTrue(state.items.isEmpty)
  }

  func test_a_codex_child_sessions_narration_goes_to_its_row() {
    var state = reduce([.subagentSpawned(sessionId: "sub-1", name: "Explore", task: "Look around", state: "running")])
    state = ChatReducer.reduce(state, .message(.scopedUpdate(.agentMessage(text: "Looking.", messageId: "x"), sessionId: "sub-1")))
    state = ChatReducer.reduce(state, .message(.scopedUpdate(.agentThought(text: "where"), sessionId: "sub-1")))
    XCTAssertEqual(state.items.count, 1)
    XCTAssertEqual(call(state)?.log, [.message(text: "Looking.", messageId: "x"), .thought(text: "where")])
  }

  func test_a_row_from_before_the_log_decodes() throws {
    let state = reduce(launch() + [child("r1", "Read a.txt", parent: "a")])
    func strip(_ value: Any) -> Any {
      if let dict = value as? [String: Any] {
        return dict.filter { $0.key != "log" }.mapValues(strip)
      }
      if let list = value as? [Any] { return list.map(strip) }
      return value
    }
    let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(state))
    XCTAssertTrue(String(decoding: try JSONEncoder().encode(state), as: UTF8.self).contains("\"log\""))
    let old = try JSONSerialization.data(withJSONObject: strip(encoded))
    let decoded = try JSONDecoder().decode(ChatState.self, from: old)
    XCTAssertNil(call(decoded)?.log)
    XCTAssertEqual(call(decoded)?.children.map(\.id), ["r1"])
  }

  func test_active_subagents_are_the_running_launches_oldest_first() {
    var done = ACPToolFields(id: "b")
    done.status = .completed
    let state = reduce(launch("a") + launch("b") + [.toolCallUpdate(done)] + launch("c") + launch("bg", background: true, status: .completed))
    XCTAssertEqual(ChatState.activeSubagents(in: state.items).map(\.id), ["a", "c"])
    let working = reduce([child("w", "Bash", parent: "bg")], from: state)
    XCTAssertEqual(ChatState.activeSubagents(in: working.items).map(\.id), ["a", "c", "bg"])
  }

  func test_the_subagent_chat_opens_with_the_brief_then_its_steps_in_order() throws {
    let state = reduce(launch() + [
      .subagentMessage(text: "On it.", messageId: "m1", parentId: "a"),
      child("r1", "Read a.txt", parent: "a"),
      .subagentMessage(text: "alpha", messageId: "m2", parentId: "a"),
    ])
    let items = SubagentTranscript.items(for: try XCTUnwrap(call(state)))
    XCTAssertEqual(items.map(\.id), [0, 1, 2, 3])
    guard case let .user(brief, _, _, _) = items[0].kind else { return XCTFail("brief first") }
    XCTAssertEqual(brief, "Read a.txt and b.txt")
    XCTAssertEqual(items[1].kind, .assistant(text: "On it.", messageId: "m1"))
    guard case let .tool(read) = items[2].kind else { return XCTFail("tool second") }
    XCTAssertEqual(read.id, "r1")
    XCTAssertEqual(items[3].kind, .assistant(text: "alpha", messageId: "m2"))
  }

  func test_an_older_row_shows_its_tool_calls_and_its_report() throws {
    var finished = ACPToolFields(id: "a")
    finished.status = .completed
    finished.text = "The report."
    var state = reduce(launch() + [child("r1", "Read a.txt", parent: "a"), .toolCallUpdate(finished)])
    if case var .tool(row) = state.items[0].kind {
      row.log = nil
      state.items[0].kind = .tool(row)
    }
    let kinds = SubagentTranscript.items(for: try XCTUnwrap(call(state))).map(\.kind)
    XCTAssertEqual(kinds.count, 3)
    guard case let .tool(read) = kinds[1] else { return XCTFail("the child") }
    XCTAssertEqual(read.id, "r1")
    XCTAssertEqual(kinds[2], .assistant(text: "The report.", messageId: nil))
  }

  func test_the_report_is_not_repeated_when_the_subagent_said_it() throws {
    var finished = ACPToolFields(id: "a")
    finished.status = .completed
    finished.text = "alpha beta"
    let state = reduce(launch() + [.subagentMessage(text: "alpha beta\n", messageId: "m", parentId: "a"), .toolCallUpdate(finished)])
    let kinds = SubagentTranscript.items(for: try XCTUnwrap(call(state))).map(\.kind)
    XCTAssertEqual(kinds.filter { if case .assistant = $0 { true } else { false } }.count, 1)
  }

  func test_a_report_no_message_carried_still_ends_the_chat() throws {
    var finished = ACPToolFields(id: "a")
    finished.status = .completed
    finished.text = "The report."
    let state = reduce(launch() + [.subagentMessage(text: "On it.", messageId: "m", parentId: "a"), .toolCallUpdate(finished)])
    let kinds = SubagentTranscript.items(for: try XCTUnwrap(call(state))).map(\.kind)
    XCTAssertEqual(kinds.last, .assistant(text: "The report.", messageId: nil))
  }
}
