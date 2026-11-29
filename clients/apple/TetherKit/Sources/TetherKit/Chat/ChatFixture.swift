#if DEBUG
import Foundation
import SwiftUI

/// A recorded-shape agent turn replayed over a fake stream, so the chat screen can be driven
/// without a host: `TETHER_DEBUG_CHAT_FIXTURE=1` shows the finished turn, `=permission` stops at
/// the question, `=stream` drips a long reply over several seconds, `=send` types a draft and sends it into a long transcript (agent silent for `TETHER_DEBUG_REPLY_AFTER` seconds, default 8, then a long reply), `=subagents` and `=subagents-open` show a foreground and a background subagent (`=subagents-chat` opens the running one's chat, `=subagents-chat-done` the finished one's), `=list` shows the chat list, `=question`, `=question-multi`, `=question-other` and `=question-answered` show an agent question (single choice, two questions with a multi-select and Other, Other open with the keyboard, and the resolved row), `=plan` shows a plan approval with five options, `=plan-more` with the disclosure open, `=plan-sheet` with the full plan sheet, `=queue`, `=clear` and `=signedout` show a queued message, a cleared context and the sign-in row, `=controls`, `=controls-sheet`, `=slash` and `=attach` show the options, commands and image paths, `=mention` and `=mention-all` the `@file` palette for a typed word and a bare `@`, `=codex` a Codex chat, `=tasks` two background commands with notices and a compaction (`=tasks-drawer` the drawer tags), `=workflows` a background Workflow still running (`=workflows-sheet` with its sheet open, `=workflows-ended` the sheet of one that was killed), `=images` a Read of a large image, an inline agent image and two attached thumbnails, `=image-viewer` the full-screen viewer open, `=branch-fork` the branch sheet forking at the last prompt, `=ended` an ended chat that can resume, `=new-chat-access` the New chat sheet with extra folders and MCP servers, `=continue-delete` the delete confirmation of an earlier conversation, `=mcp-add` the Add MCP server form, `=agent-update` the New chat sheet offering an adapter update, `=agent-host-old` the same on a host whose tether predates managed agents.
enum ChatFixture {
  @MainActor
  static func cardModel(_ kind: String) -> ChatSessionModel {
    let files = ChatLocalFiles(directory: FileManager.default.temporaryDirectory.appendingPathComponent("chat-card-fixture-\(UUID().uuidString)"))
    let store = files.images("fixture")
    let payload: [String: Any]
    switch kind {
    case "weather":
      payload = ["location": "Montréal, QC", "timeZone": "America/Toronto", "unit": "C", "temperature": 4, "feelsLike": 1, "conditions": "Light rain",
                 "hourly": [["time": "2026-11-01T09:00:00-05:00", "temperature": 5, "conditions": "Cloudy", "precipitation": 20],
                            ["time": "2026-11-01T10:00:00-05:00", "temperature": 7, "conditions": "Partly cloudy", "precipitation": 10]]]
    case "docker":
      payload = ["host": "homelab · preview", "total": 3, "containers": [
        ["id": "a123", "name": "jellyfin", "state": "running", "health": "healthy", "cpuPercent": 2.3, "memoryBytes": 268435456],
        ["id": "b456", "name": "immich-machine-learning", "state": "running", "health": "unhealthy", "detail": "Worker latency · preview observation"],
        ["id": "c789", "name": "caddy", "state": "running"],
      ]]
    default: payload = ["alt": "A sample image for previewing zoom, save, and share."]
    }
    let card: [String: Any] = ["version": 1, "id": "preview-\(kind)", "revision": 1, "kind": kind,
                              "title": kind == "docker" ? "Homelab containers" : kind == "weather" ? "Montréal weather" : "Image preview",
                              "fallback": "Preview data", "source": "Preview data · not live observations", "fetchedAt": "2026-11-01T08:00:00-05:00", "payload": payload]
    var body: [String: Any] = ["sessionUpdate": "tool_call_update", "toolCallId": "publish", "title": "Publish card", "status": "completed", "_meta": ["tether": ["card": true]],
                              "rawOutput": ChatCard.marker + json(card)]
    if kind == "image" {
      body["content"] = [["type": "content", "content": ["type": "image", "mimeType": "image/png",
                         "data": syntheticImage(width: 1200, height: 800, hue: 0.58).pngData()!.base64EncodedString()]]]
    }
    let log = Data((update(body) + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    return ChatSessionModel(chatName: "fixture", cwd: "/work/project", readOnly: false,
                            store: InMemoryChatJournalStore(journal), images: store) { _, _ in FixtureByteStream(log: log) }
  }
  static var autoEarlier: Bool { ProcessInfo.processInfo.environment["TETHER_DEBUG_AUTO_EARLIER"] != nil }
  static let promptText = "Add a retry with backoff to fetchJSON and cover it with a test."
  static let permissionRequestId = 7
  static let sendDraft = "Thanks. Now do the same for the other helpers,\nthen run the whole suite\nand summarise anything that fails."


  private static func json(_ object: [String: Any]) -> String {
    let data = try! JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes])
    return String(decoding: data, as: UTF8.self)
  }

  private static func update(_ body: [String: Any]) -> String {
    json([
      "jsonrpc": "2.0", "method": "session/update",
      "params": ["sessionId": "sess-1", "update": body],
    ])
  }

  private static func message(_ text: String) -> String {
    update([
      "sessionUpdate": "agent_message_chunk", "messageId": "msg_1",
      "content": ["type": "text", "text": text],
    ])
  }

  /// A subagent's own prose or reasoning, as the adapter forwards it with `forwardSubagentText`.
  private static func subagentChunk(_ text: String, parent: String, id: String? = nil, thought: Bool = false) -> String {
    var body: [String: Any] = [
      "sessionUpdate": thought ? "agent_thought_chunk" : "agent_message_chunk",
      "content": ["type": "text", "text": text], "_meta": ["claudeCode": ["parentToolUseId": parent]],
    ]
    if let id { body["messageId"] = id }
    return update(body)
  }

  private static func tool(
    _ id: String, _ title: String, kind: String, status: String, text: String? = nil, diff: [String: Any]? = nil,
    update isUpdate: Bool = false, parent: String? = nil, toolName: String? = nil, input: [String: Any]? = nil
  ) -> [String: Any] {
    var content: [[String: Any]] = []
    if let text { content.append(["type": "content", "content": ["type": "text", "text": text]]) }
    if let diff { content.append(diff) }
    var frame: [String: Any] = [
      "sessionUpdate": isUpdate ? "tool_call_update" : "tool_call", "toolCallId": id, "title": title,
      "kind": kind, "status": status, "content": content,
    ]
    var claude: [String: Any] = [:]
    if let parent { claude["parentToolUseId"] = parent }
    if let toolName { claude["toolName"] = toolName }
    if !claude.isEmpty { frame["_meta"] = ["claudeCode": claude] }
    if let input { frame["rawInput"] = input }
    return frame
  }

  static let questionRequestId = 8
  /// Set by the debug root so the question card opens its Other field with text typed in.
  nonisolated(unsafe) static var openQuestionOther = false

  private static func choice(_ value: String, _ description: String) -> [String: Any] {
    ["const": value, "title": value, "description": description]
  }

  /// The recorded single-select question, as the adapter sent it.
  private static let colourProperties: [String: Any] = [
    "question_0": [
      "type": "string", "title": "Colour",
      "oneOf": [choice("red", "Red"), choice("green", "Green"), choice("blue", "Blue")],
    ],
    "question_0_custom": [
      "type": "string", "title": "Other",
      "description": "Type your own answer, or add a note to the option you chose above (optional).",
    ],
  ]

  private static let runnerProperties: [String: Any] = [
    "question_0": [
      "type": "string", "title": "Test runner",
      "oneOf": [
        choice("vitest", "Fast, Vite-native, watch mode"),
        choice("jest", "The long-standing default, with the widest plugin ecosystem and snapshot support built in"),
        choice("bun", "Built in, no extra dependency"),
      ],
    ],
    "question_1": [
      "type": "array", "title": "Checks to run in CI",
      "items": [
        "anyOf": [
          choice("lint", "Biome lint and format check"),
          choice("types", "tsc --noEmit"),
          choice("unit", "The whole unit suite"),
          choice("e2e", "Simulator UI tests, slower"),
        ],
      ],
    ],
    "question_1_custom": [
      "type": "string", "title": "Other",
      "description": "Type your own answer, or add a note to the option you chose above (optional).",
    ],
  ]

  private static func elicitation(message: String, properties: [String: Any]) -> String {
    json([
      "jsonrpc": "2.0", "id": questionRequestId, "method": "elicitation/create",
      "params": [
        "mode": "form", "sessionId": "sess-1", "toolCallId": "toolu_question", "message": message,
        "requestedSchema": ["type": "object", "properties": properties],
      ],
    ])
  }

  private static func askTool() -> [String] {
    [
      update(tool("toolu_question", "Asking for your input", kind: "other", status: "pending", toolName: "AskUserQuestion", input: [:])),
    ]
  }

  /// An agent question left open (`answered: false`) or answered with red.
  @MainActor
  static func questionModel(multi: Bool = false, answered: Bool = false) -> ChatSessionModel {
    var lines: [String] = [
      update(["sessionUpdate": "session_info_update", "title": multi ? "CI setup" : "Colour preference"]),
      message(multi
        ? "I can set up CI for the app, but two choices change what I build."
        : "Before I pick a theme I need one preference."),
    ]
    lines += askTool()
    let request = multi
      ? elicitation(message: "Two quick questions before I set up CI", properties: runnerProperties)
      : elicitation(message: "Which colour do you prefer?", properties: colourProperties)
    lines.append(request)
    let offset = lines.reduce(0) { $0 + $1.utf8.count + 1 }
    if answered {
      lines.append(message("Red it is. I'll use it for the accent colour."))
      lines.append(json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]))
    }
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: multi ? "Set up CI for this app." : "Pick a theme for the app.")]
    if answered {
      journal.entries.append(
        .init(kind: .questionAnswer, offset: offset, requestId: .int(questionRequestId), optionId: "accept",
          content: ["question_0": .text("red")]))
    }
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false,
      store: InMemoryChatJournalStore(journal)
    ) { _, _ in FixtureByteStream(log: log) }
  }

  /// Set by the debug root: `plan-more` opens the disclosure, `plan-sheet` the full plan.
  nonisolated(unsafe) static var planMode = ""

  static let planMarkdown = """
  ## Plan: retry with backoff in fetchJSON

  **Context.** `fetchJSON` fails on the first 5xx, which makes the nightly sync flaky.

  1. Add an `attempts` parameter, default 3
  2. Retry only on `5xx`; keep `4xx` fatal
  3. Back off `2^attempt * 100` ms between tries
  4. Cover it in `src/fetch.test.ts`: a 503 then success, and a 404 that does not retry

  ### Files

  - `src/fetch.ts`
  - `src/fetch.test.ts`

  ### Verification

  Run `bun test src/fetch.test.ts`, then the whole suite.
  """

  /// The plan-mode approval as the adapter sends it: one `switch_mode` request with five options.
  @MainActor
  static func planModel() -> ChatSessionModel {
    let request = json([
      "jsonrpc": "2.0", "id": permissionRequestId, "method": "session/request_permission",
      "params": [
        "sessionId": "sess-1",
        "toolCall": [
          "toolCallId": "toolu_plan", "title": "Approve Plan", "kind": "switch_mode", "status": "pending",
          "content": [["type": "content", "content": ["type": "text", "text": planMarkdown]]],
        ],
        "options": [
          ["optionId": "default", "name": "Yes, manually approve edits", "kind": "allow_once"],
          ["optionId": "acceptEdits", "name": "Yes, clear context (31% used) and use auto mode", "kind": "allow_always"],
          ["optionId": "auto", "name": "Yes, and use auto mode", "kind": "allow_always"],
          ["optionId": "bypassPermissions", "name": "Yes, and bypass permissions", "kind": "allow_always"],
          ["optionId": "plan", "name": "No, keep planning", "kind": "reject_once"],
        ],
      ],
    ])
    let lines = [
      update(["sessionUpdate": "session_info_update", "title": "Retry for fetchJSON"]),
      message("I've read the helper and its callers. The plan is ready for your approval."),
      update(["sessionUpdate": "usage_update", "used": 41_250, "size": 1_000_000]),
      request,
    ]
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: promptText)]
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false, store: InMemoryChatJournalStore(journal)
    ) { _, _ in FixtureByteStream(log: log) }
  }

  /// A turn still running with a message typed ahead (`queued`), a finished `/clear`, or a signed-out agent.
  @MainActor
  static func contextModel(_ kind: String) -> ChatSessionModel {
    var lines = [update(["sessionUpdate": "session_info_update", "title": "Retry for fetchJSON"])]
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 6
    switch kind {
    case "queue":
      lines += [
        message("Working through the helpers. `fetchJSON` is done; moving on to `fetchText`."),
        update(tool("t1", "Edit src/text.ts", kind: "edit", status: "in_progress")),
      ]
      journal.entries = [
        .init(kind: .prompt, offset: 0, text: promptText, requestId: .int(3)),
      ]
    case "clear":
      lines += [
        message("Done. `fetchJSON` retries 5xx responses up to three times."),
        json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]),
        json(["jsonrpc": "2.0", "id": 4, "result": ["stopReason": "end_turn"]]),
      ]
      let first = lines.prefix(2).reduce(0) { $0 + $1.utf8.count + 1 }
      journal.entries = [
        .init(kind: .prompt, offset: 0, text: promptText, requestId: .int(3)),
        .init(kind: .prompt, offset: first + lines[2].utf8.count + 1, text: "/clear", requestId: .int(4)),
      ]
    default:
      lines += [
        json([
          "jsonrpc": "2.0", "method": "_auth/status_update",
          "params": ["authStatus": ["kind": "none", "label": "Not logged in"]],
        ]),
        json(["jsonrpc": "2.0", "id": 3, "error": ["code": -32000, "message": "Authentication required"]]),
      ]
      journal.entries = [.init(kind: .prompt, offset: 0, text: promptText, requestId: .int(3))]
    }
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    let model = ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false, store: InMemoryChatJournalStore(journal),
      hostLabel: "devbox"
    ) { _, _ in FixtureByteStream(log: log) }
    if kind == "queue" {
      Task { @MainActor in
        for _ in 0..<100 where !model.canSend { try? await Task.sleep(for: .milliseconds(100)) }
        _ = model.send("After that, update the README too.")
        _ = model.send("Add a test for the timeout case as well.")
      }
    }
    return model
  }

  private static func backgroundCommand(_ id: String, _ command: String) -> [String] {
    var start = tool(id, "Terminal", kind: "execute", status: "pending", toolName: "Bash", input: [:])
    start["_meta"] = ["claudeCode": ["toolName": "Bash"], "terminal_info": ["terminal_id": id]]
    return [
      update(start),
      update(tool(id, command, kind: "execute", status: "pending", update: true, toolName: "Bash", input: ["command": command, "run_in_background": true])),
      update([
        "sessionUpdate": "tool_call_update", "toolCallId": id,
        "_meta": ["claudeCode": ["toolName": "Bash", "toolResponse": ["backgroundTaskId": "task-\(id)"]]],
      ]),
      update([
        "sessionUpdate": "tool_call_update", "toolCallId": id,
        "_meta": ["terminal_output": ["terminal_id": id, "data": "Command running in background with ID: task-\(id)."]],
      ]),
      update(tool(id, command, kind: "execute", status: "completed", update: true, toolName: "Bash")),
    ]
  }

  /// Two background commands running, a warning and an info notice, and a finished compaction with its summary.
  @MainActor
  static func tasksModel() -> ChatSessionModel {
    var lines = [update(["sessionUpdate": "session_info_update", "title": "Dev server and log tail"])]
    lines += backgroundCommand("bg1", "npm run dev -- --port 5173")
    lines += backgroundCommand("bg2", "tail -f logs/app.log")
    lines += [
      message("Both are running in the background. I'll tell you if either one stops."),
      json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]),
      update(["sessionUpdate": "notice", "severity": "warning", "title": "Rate limit close", "description": "80% of the five hour window is used"]),
      update(["sessionUpdate": "notice", "severity": "info", "title": "Model switched", "description": "now using the faster model"]),
      update(["sessionUpdate": "compaction_update", "compactionId": "c1", "status": "in_progress"]),
      update([
        "sessionUpdate": "compaction_update", "compactionId": "c1", "status": "completed",
        "summary": [["type": "text", "text": "1. Primary Request and Intent:\n   Start the dev server and tail the application log.\n\n2. Current Work:\n   Both commands run in the background; nothing else is pending."]],
      ]),
      update(["sessionUpdate": "usage_update", "used": 12_000, "size": 1_000_000]),
    ]
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: "Start the dev server and tail the log, both in the background.", requestId: .int(3))]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false, store: InMemoryChatJournalStore(journal)
    ) { _, _ in FixtureByteStream(log: log) }
  }

  nonisolated(unsafe) static var openWorkflowSheet = false

  /// A Workflow launch that ACP already reported done, and the host's answer: one run in its
  /// second phase with one agent finished and one running.
  @MainActor
  static func workflowsModel(ended: Bool = false) -> ChatSessionModel {
    let call = "toolu_workflow"
    var lines = [
      json(["jsonrpc": "2.0", "id": 1, "result": ["sessionId": "sess-1"]]),
      update(["sessionUpdate": "session_info_update", "title": "Review the retry helper"]),
    ]
    lines += [
      update(tool(call, "Workflow", kind: "other", status: "pending", toolName: "Workflow", input: [:])),
      update(tool(call, "Workflow", kind: "other", status: "completed", text: "Workflow launched in background.", update: true, toolName: "Workflow")),
      message("The review is running in the background. I'll report when it finishes."),
      json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]),
      update(["sessionUpdate": "usage_update", "used": 18_000, "size": 1_000_000]),
    ]
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: "Review the retry helper with a workflow.", requestId: .int(3))]
    let answer: ChatSessionModel.Workflows = { _ in
      let now = Date().timeIntervalSince1970
      var run: [String: Any] = [
        "toolCallId": call, "runId": "wf_demo", "title": "review-helper",
        "description": "Review the helper from several angles, then merge the findings", "status": "running",
        "startedAt": now - 205, "lastActivityAt": now - 4, "agents": ["total": 4, "running": 2, "done": 2],
        "phases": [
          ["title": "Scan", "agents": [
            ["label": "callers", "state": "done", "startedAt": now - 200, "endedAt": now - 130],
            ["label": "tests", "state": "done", "startedAt": now - 200, "endedAt": now - 95],
          ]],
          ["title": "Review", "agents": [
            ["label": "error handling", "state": "running", "startedAt": now - 90, "activity": "Read: src/fetch.ts"],
            ["label": "backoff maths", "state": "running", "startedAt": now - 88, "activity": "Bash: bun test src/fetch.test.ts"],
          ]],
          ["title": "Merge", "agents": []],
        ],
      ]
      if ended {
        run["status"] = "killed"
        run["endedAt"] = now - 20
        run["summary"] = "Workflow stopped before the Review phase finished"
        run["phases"] = [
          ["title": "Scan", "agents": [
            ["label": "callers", "state": "done", "startedAt": now - 200, "endedAt": now - 130],
            ["label": "tests", "state": "done", "startedAt": now - 200, "endedAt": now - 95],
          ]],
          ["title": "Review", "agents": [
            ["label": "error handling", "state": "stopped", "startedAt": now - 90, "endedAt": now - 20],
            ["label": "backoff maths", "state": "stopped", "startedAt": now - 88, "endedAt": now - 20],
          ]],
          ["title": "Merge", "agents": []],
        ]
      }
      let data = try! JSONSerialization.data(withJSONObject: run, options: [.sortedKeys])
      return String(decoding: data, as: UTF8.self) + "\n"
    }
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false, store: InMemoryChatJournalStore(journal),
      workflows: answer
    ) { _, _ in FixtureByteStream(log: log) }
  }

  /// Set by the debug root so the Read of an image opens already expanded.
  nonisolated(unsafe) static var openImages = false

  /// A bitmap drawn in code: a diagonal gradient with a few shapes, so no asset or real data is involved.
  static func syntheticImage(width: Int, height: Int, hue: CGFloat) -> UIImage {
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    format.opaque = true
    return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image { context in
      let cg = context.cgContext
      let colors = [
        UIColor(hue: hue, saturation: 0.55, brightness: 0.95, alpha: 1).cgColor,
        UIColor(hue: (hue + 0.12).truncatingRemainder(dividingBy: 1), saturation: 0.7, brightness: 0.55, alpha: 1).cgColor,
      ]
      if let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors as CFArray, locations: [0, 1]) {
        cg.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: width, y: height), options: [])
      }
      let unit = CGFloat(min(width, height))
      UIColor.white.withAlphaComponent(0.85).setFill()
      cg.fillEllipse(in: CGRect(x: unit * 0.18, y: unit * 0.18, width: unit * 0.28, height: unit * 0.28))
      UIColor.black.withAlphaComponent(0.35).setFill()
      cg.fill(CGRect(x: CGFloat(width) * 0.45, y: CGFloat(height) * 0.5, width: unit * 0.4, height: unit * 0.22))
      UIColor.white.setStroke()
      cg.setLineWidth(unit * 0.012)
      cg.stroke(CGRect(x: unit * 0.06, y: unit * 0.06, width: CGFloat(width) - unit * 0.12, height: CGFloat(height) - unit * 0.12))
    }
  }

  /// The images fixture: a Read of a large JPEG with the adapter's real result shape (content, raw output and
  /// metadata all carrying the picture), an agent message with an inline PNG, and a user message with two attachments.
  @MainActor
  static func imagesModel() -> ChatSessionModel {
    openImages = true
    let files = ChatLocalFiles(
      directory: FileManager.default.temporaryDirectory.appendingPathComponent("chat-images-fixture-\(UUID().uuidString)"))
    let store = files.images("fixture")
    let large = syntheticImage(width: 4000, height: 3000, hue: 0.58).jpegData(compressionQuality: 0.7)!.base64EncodedString()
    let inline = syntheticImage(width: 1200, height: 800, hue: 0.08).pngData()!.base64EncodedString()
    let first = ChatImageAttachment(
      mimeType: "image/jpeg",
      data: syntheticImage(width: 900, height: 1600, hue: 0.33).jpegData(compressionQuality: 0.8)!.base64EncodedString())
    let second = ChatImageAttachment(
      mimeType: "image/png", data: syntheticImage(width: 1200, height: 800, hue: 0.85).pngData()!.base64EncodedString())
    let sent = [first, second].compactMap { store.put($0) }
    let call = tool("t1", "Read assets/hero.jpg", kind: "read", status: "pending")
    var done = tool("t1", "Read assets/hero.jpg", kind: "read", status: "completed", update: true)
    done["content"] = [["type": "content", "content": ["type": "image", "data": large, "mimeType": "image/jpeg"]]]
    done["rawOutput"] = [["type": "image", "source": ["type": "base64", "data": large, "media_type": "image/jpeg"]]]
    var meta = done["_meta"] as? [String: Any] ?? [:]
    meta["claudeCode"] = [
      "toolName": "Read",
      "toolResponse": ["type": "image", "file": ["base64": large, "type": "image/jpeg", "originalSize": 400_000]],
    ]
    done["_meta"] = meta
    let head = [
      update(["sessionUpdate": "session_info_update", "title": "Hero image"]),
    ]
    let body = [
      message("I opened the hero image. The gradient is smooth and the circle sits top left."),
      update(call), update(done),
      message("Here is the same scene as a flat PNG for comparison:"),
      update([
        "sessionUpdate": "agent_message_chunk", "messageId": "msg_1",
        "content": ["type": "image", "data": inline, "mimeType": "image/png"],
      ]),
      message("Both render at the same size."),
      json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]),
    ]
    let log = Data(((head + body).joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [
      .init(
        kind: .prompt, offset: head.reduce(0) { $0 + $1.utf8.count + 1 }, text: "Open the hero image and compare it with these two.",
        requestId: .int(3), imageCount: 2, images: sent)
    ]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false, store: InMemoryChatJournalStore(journal),
      images: store
    ) { _, _ in FixtureByteStream(log: log) }
  }

  /// Set by the debug root so the subagent rows open already expanded.
  nonisolated(unsafe) static var openSubagents = false
  /// Set by the debug root so the chat opens onto this subagent's own chat.
  nonisolated(unsafe) static var openSubagentChat: String?
  nonisolated(unsafe) static var openTasks = false

  private static let subagentBrief = """
  Check that the migration is safe to run twice.

  - read `db/migrate.ts` and list every statement that is not idempotent
  - run the migration test suite and report failures
  - do not edit any file outside `db/`

  Reply with a short report: what you checked, what failed, what you changed.
  """

  /// A foreground and a background subagent between ordinary tool rows. The background one is still
  /// running when the log ends.
  @MainActor
  static func subagentsModel() -> ChatSessionModel {
    var lines: [String] = [
      update(["sessionUpdate": "session_info_update", "title": "Migration check"]),
      update(tool("m1", "Read db/migrate.ts", kind: "read", status: "completed", text: "export async function migrate() {}")),
      update(tool("a1", "Task", kind: "think", status: "pending", toolName: "Agent", input: [:])),
      update(tool("a1", "run the migration check", kind: "think", status: "in_progress", update: true, toolName: "Agent", input: ["description": "run the migration check"])),
      update(tool("a1", "run the migration check", kind: "think", status: "in_progress", update: true, toolName: "Agent", input: ["description": "run the migration check", "model": "sonnet"])),
      update(tool("a1", "run the migration check", kind: "think", status: "in_progress", update: true, toolName: "Agent", input: ["description": "run the migration check", "model": "sonnet", "prompt": subagentBrief])),
      subagentChunk("I'll start with the migration file, then run its tests.", parent: "a1", id: "sa1"),
      update(tool("c1", "Read db/migrate.ts", kind: "read", status: "completed", text: "export async function migrate() {}", parent: "a1")),
      update(tool("c2", "bun test db/migrate.test.ts", kind: "execute", status: "completed",
        text: "```console\n✓ creates the tables\n✗ runs twice without error\n\n 1 pass, 1 fail\n```", parent: "a1")),
      subagentChunk("The second run fails: one `CREATE TABLE` has no `IF NOT EXISTS`.", parent: "a1", id: "sa2"),
      update(tool("c3", "Edit src/fetch.ts", kind: "edit", status: "completed", diff: editDiff, parent: "a1")),
      update(tool("c4", "WebSearch: sql create table if not exists", kind: "fetch", status: "completed", text: "3 results", parent: "a1")),
      update(tool("a1", "run the migration check", kind: "think", status: "completed",
        text: "The migration was **not** safe to run twice: one `CREATE TABLE` lacked `IF NOT EXISTS`.\n\n- fixed in `db/migrate.ts`\n- the suite now passes (2 of 2)", update: true, toolName: "Agent")),
      message("The check found one non-idempotent statement and fixed it. I'll also have a background agent audit the seed scripts."),
      update(tool("m2", "bun test", kind: "execute", status: "completed", text: "```console\n 2 pass, 0 fail\n```")),
      update(tool("b1", "Task", kind: "think", status: "pending", toolName: "Agent", input: [:])),
      update(tool("b1", "audit the seed scripts", kind: "think", status: "completed",
        text: "Async agent launched successfully. (This tool result is internal metadata for the host.)\nagentId: agent-b1", update: true, toolName: "Agent",
        input: ["description": "audit the seed scripts", "model": "haiku", "run_in_background": true, "prompt": "List the seed scripts that insert without a conflict clause."])),
      subagentChunk("Seed scripts live in db/. ", parent: "b1", thought: true),
      subagentChunk("Each insert needs a conflict clause or it fails on the second run.", parent: "b1", thought: true),
      subagentChunk("Reading the seed scripts first.", parent: "b1", id: "sb1"),
      update(tool("d1", "Read db/seed.ts", kind: "read", status: "completed", text: "export const seed = []", parent: "b1")),
      update(tool("d2", "grep -n insert db/seed.ts", kind: "execute", status: "completed", text: "12: insert into users", parent: "b1")),
      subagentChunk("`db/seed.ts` line 12 inserts users with no `ON CONFLICT`. Checking the users seed next.", parent: "b1", id: "sb2"),
      update(tool("d3", "Read db/seed-users.ts", kind: "read", status: "in_progress", parent: "b1")),
    ]
    lines.append(update(["sessionUpdate": "usage_update", "used": 30_000, "size": 1_000_000]))
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: "Check that the migration is safe to run twice.")]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false,
      store: InMemoryChatJournalStore(journal)
    ) { _, _ in FixtureByteStream(log: log) }
  }

  private static let editDiff: [String: Any] = [
    "type": "diff", "path": "/work/project/src/fetch.ts",
    "oldText": """
    export async function fetchJSON(url: string) {
      const response = await fetch(url)
      if (!response.ok) throw new Error(`HTTP ${response.status}`)
      return response.json()
    }

    export const DEFAULT_TIMEOUT = 5000
    export const USER_AGENT = "tether-demo"
    export const MAX_BODY = 1_000_000
    """,
    "newText": """
    const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

    export async function fetchJSON(url: string, attempts = 3) {
      for (let attempt = 1; ; attempt++) {
        const response = await fetch(url)
        if (response.ok) return response.json()
        if (attempt >= attempts || response.status < 500) throw new Error(`HTTP ${response.status}`)
        await sleep(2 ** attempt * 100)
      }
    }

    export const DEFAULT_TIMEOUT = 5000
    export const USER_AGENT = "tether-demo"
    export const MAX_BODY = 1_000_000
    """,
  ]

  private static let permission = json([
    "jsonrpc": "2.0", "id": permissionRequestId, "method": "session/request_permission",
    "params": [
      "sessionId": "sess-1",
      "toolCall": tool("tool_edit", "Edit src/fetch.ts", kind: "edit", status: "pending", diff: editDiff),
      "options": [
        ["optionId": "allow-once", "name": "Yes", "kind": "allow_once"],
        ["optionId": "allow-always", "name": "Yes, allow all edits this session", "kind": "allow_always"],
        ["optionId": "reject", "name": "No", "kind": "reject_once"],
      ],
    ],
  ])

  private static let beforePermission: [String] = [
    update(["sessionUpdate": "session_info_update", "title": "Retry for fetchJSON"]),
    update(["sessionUpdate": "agent_thought_chunk", "content": ["type": "text", "text": "The helper has no retry. I should keep 4xx errors fatal and back off only on 5xx."]]),
    update([
      "sessionUpdate": "plan",
      "entries": [
        ["content": "Read the fetch helper", "status": "completed", "priority": "high"],
        ["content": "Add retry with backoff", "status": "in_progress", "priority": "high"],
        ["content": "Write a test and run the suite", "status": "pending", "priority": "medium"],
      ],
    ]),
    update(tool("tool_read", "Read src/fetch.ts", kind: "read", status: "pending")),
    update(tool("tool_read", "Read src/fetch.ts", kind: "read", status: "completed",
      text: "export async function fetchJSON(url: string) {\n  const response = await fetch(url)\n  …", update: true)),
    update(tool("tool_grep", "Search fetchJSON in src", kind: "search", status: "completed", text: "src/api.ts:12\nsrc/fetch.ts:1", update: false)),
    message("I'll add **bounded retries** to `fetchJSON`:\n\n- retry only on `5xx` responses\n- exponential backoff starting at 200 ms\n- give up after three attempts\n\nHere is the change I'm about to make:\n\n```ts\nfor (let attempt = 1; ; attempt++) { … }\n```"),
    update([
      "sessionUpdate": "usage_update", "used": 41_250, "size": 1_000_000,
    ]),
    update(tool("tool_edit", "Edit src/fetch.ts", kind: "edit", status: "pending", diff: editDiff)),
    permission,
  ]

  private static let afterPermission: [String] = [
    update(tool("tool_edit", "Edit src/fetch.ts", kind: "edit", status: "completed", update: true)),
    update(tool("tool_test", "bun test src/fetch.test.ts", kind: "execute", status: "completed",
      text: "```console\n✓ retries a 503 then succeeds\n✓ does not retry a 404\n\n 2 pass, 0 fail\n```", update: false)),
    update(["sessionUpdate": "usage_update", "used": 48_900, "size": 1_000_000]),
    message("\n\nDone. `fetchJSON` now retries **5xx** responses up to three times with backoff, and the two new tests pass. A `404` still fails immediately."),
    json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]),
  ]

  /// Agent lines in log order; the permission request is the last of the first group.
  static func lines(pendingPermission: Bool) -> [String] {
    pendingPermission ? beforePermission : beforePermission + afterPermission
  }

  static func log(pendingPermission: Bool) -> Data {
    Data((lines(pendingPermission: pendingPermission).joined(separator: "\n") + "\n").utf8)
  }

  /// A long reply that overflows the screen, delivered a chunk at a time.
  static let dripChunks: [String] = dripChunks(requestId: 3)

  static func dripChunks(requestId: Int) -> [String] {
    var chunks = [update([
      "sessionUpdate": "agent_message_chunk", "messageId": "msg_stream",
      "content": ["type": "text", "text": "Here is the full walkthrough, one step at a time.\n\n"],
    ])]
    for step in 1...36 {
      chunks.append(update([
        "sessionUpdate": "agent_message_chunk", "messageId": "msg_stream",
        "content": ["type": "text", "text": "Step \(step): the helper keeps its state small, retries only on server errors and waits a little longer each time.\n\n"],
      ]))
    }
    chunks.append(update([
      "sessionUpdate": "agent_message_chunk", "messageId": "msg_stream",
      "content": ["type": "text", "text": "END OF REPLY"],
    ]))
    chunks.append(json(["jsonrpc": "2.0", "id": requestId, "result": ["stopReason": "end_turn"]]))
    return chunks
  }

  /// A long finished turn, rendered whole: grouped tool rows and plenty of prose.
  @MainActor
  static func longModel(steps: Int = 6, replyAfter: Double? = nil) -> ChatSessionModel {
    var lines: [String] = [
      update(["sessionUpdate": "session_info_update", "title": "Chat feature"]),
      update(tool("t1", "Edit apps/tether/README.md", kind: "edit", status: "completed")),
      update(tool("t2", "ls -la /work/project/.codegraph", kind: "execute", status: "completed", text: "total 8")),
      update(tool("t3", "Read src/fetch.ts", kind: "read", status: "completed", text: "export async function fetchJSON")),
      update(["sessionUpdate": "usage_update", "used": 41_250, "size": 1_000_000]),
      message("Edited `apps/tether/README.md` line 3: \"the v5 SSH host\" is now \"the SSH host\". It's uncommitted. Revert with `git checkout apps/tether/README.md`.\n\nThe `ship:scout` subagent is exploring the repo in the background. I'll relay its report when it finishes."),
      message("\n\n## Entry points\n\n- iOS and Mac Catalyst: `clients/apple/TetherIOS` is the app target, with `TetherKit` holding the SSH transport and every screen\n- Windows and Linux: `clients/desktop/` is one Rust workspace with a Slint UI\n- Host side: `apps/tether/` is a small Go tool for encrypted push\n\n"),
    ]
    for step in 1...steps {
      lines.append(message("Step \(step): the helper keeps its state small, retries only on `5xx` server errors and waits a little longer each time, so a flaky upstream does not hammer the host.\n\n"))
    }
    lines.append(message("```ts\nfor (let attempt = 1; ; attempt++) { await sleep(2 ** attempt * 100) }\n```\n\nDone."))
    lines.append(json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]))
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: "What does this repo do?")]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/tether", readOnly: false,
      store: InMemoryChatJournalStore(journal)
    ) { _, _ in
      guard let replyAfter else { return FixtureByteStream(log: log) }
      return AnswerOnPromptStream(log: log, chunks: dripChunks(requestId: 4), after: replyAfter)
    }
  }

  /// A long transcript with the composer focused; `ChatView` types a draft and sends it, and the
  /// agent stays silent for `replyAfter` seconds before streaming a long reply.
  @MainActor
  static func sendModel() -> ChatSessionModel {
    let after = Double(ProcessInfo.processInfo.environment["TETHER_DEBUG_REPLY_AFTER"] ?? "") ?? 8
    return longModel(steps: 14, replyAfter: after)
  }


  /// 250+ items with strongly varying heights: prose of every length, nested lists, headings, code,
  /// tool groups, a subagent and the user's own messages. The agent answers a prompt with a short reply.
  @MainActor
  static func sendLongModel(replayOver: Double? = nil) -> ChatSessionModel {
    let after = Double(ProcessInfo.processInfo.environment["TETHER_DEBUG_REPLY_AFTER"] ?? "") ?? 4
    let sentence = "The helper keeps its state small, retries only on server errors and waits a little longer each time, so a flaky upstream never hammers the host. "
    let scale = Int(ProcessInfo.processInfo.environment["TETHER_DEBUG_LONG_SCALE"] ?? "") ?? 1
    func prose(_ n: Int) -> String { String(repeating: sentence, count: n * scale) }
    var lines: [String] = [update(["sessionUpdate": "session_info_update", "title": "Long chat"])]
    var entries: [ChatJournal.Entry] = []
    func offset() -> Int { lines.reduce(0) { $0 + $1.utf8.count + 1 } }
    for cycle in 0..<(32 * scale) {
      let k = "c\(cycle)"
      entries.append(.init(kind: .prompt, offset: offset(), text: cycle % 3 == 0 ? "Please look into part \(cycle) of the plan,\nthen report back with what you find." : "Continue with part \(cycle).", requestId: .int(100 + cycle)))
      lines.append(message(id: "\(k)a", prose(1 + (cycle * 5) % 13)))
      lines.append(message(id: "\(k)b", "## Findings for part \(cycle)\n\n1. **First point.** \(prose(2))\n   - nested detail one\n   - nested detail two with a longer explanation that wraps onto a second line on a phone screen\n     - a third level that is deeper still\n2. **Second point.** \(prose(1))\n   - another nested detail\n\nIf you want, I can fix both in a small change."))
      lines.append(update(tool("\(k)t1", "Read src/part\(cycle).ts", kind: "read", status: "completed", text: "export const part = \(cycle)")))
      lines.append(update(tool("\(k)t2", "bun test part\(cycle)", kind: "execute", status: "completed", text: "```console\n 3 pass, 0 fail\n```")))
      lines.append(update(tool("\(k)t3", "Edit src/part\(cycle).ts", kind: "edit", status: "completed", diff: editDiff)))
      lines.append(message(id: "\(k)c", "```ts\n" + (1...(3 + cycle % 9)).map { "const line\($0) = await retry(() => fetchJSON(url\($0)))" }.joined(separator: "\n") + "\n```"))
      if cycle % 4 == 1 {
        lines.append(update(tool("\(k)a1", "Task", kind: "think", status: "pending", toolName: "Agent", input: [:])))
        lines.append(update(tool("\(k)a1", "audit part \(cycle)", kind: "think", status: "completed", text: "Audit done: nothing else to change.", update: true, toolName: "Agent", input: ["description": "audit part \(cycle)", "model": "sonnet", "prompt": prose(2)])))
        lines.append(update(tool("\(k)s1", "Read src/audit.ts", kind: "read", status: "completed", text: "x", parent: "\(k)a1")))
      }
      lines.append(message(id: "\(k)d", cycle % 2 == 0 ? "Done." : prose(5 + cycle % 7) + "\n\n- one\n- two\n- three"))
      lines.append(json(["jsonrpc": "2.0", "id": 100 + cycle, "result": ["stopReason": "end_turn"]]))
    }
    lines.append(update(["sessionUpdate": "usage_update", "used": 41_250, "size": 1_000_000]))
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 200
    journal.entries = entries
    let reply = [
      update(["sessionUpdate": "agent_message_chunk", "messageId": "msg_reply", "content": ["type": "text", "text": "Understood. I'll start with the first helper now."]]),
      json(["jsonrpc": "2.0", "id": 200, "result": ["stopReason": "end_turn"]]),
    ]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/tether", readOnly: false,
      store: InMemoryChatJournalStore(journal)
    ) { _, _ in
      guard let replayOver else { return AnswerOnPromptStream(log: log, chunks: reply, after: after) }
      return ChunkedLogStream(log: log, chunks: 40, over: replayOver)
    }
  }

  private static func message(id: String, _ text: String) -> String {
    update([
      "sessionUpdate": "agent_message_chunk", "messageId": id,
      "content": ["type": "text", "text": text],
    ])
  }

  private static func option(
    _ id: String, _ name: String, _ description: String, current: String, _ choices: [(String, String, String)]
  ) -> [String: Any] {
    [
      "id": id, "name": name, "description": description, "category": id, "type": "select",
      "currentValue": current,
      "options": choices.map { ["value": $0.0, "name": $0.1, "description": $0.2] },
    ]
  }

  private static let controlOptions: [[String: Any]] = [
    option("mode", "Mode", "Session permission mode", current: "plan", [
      ("default", "Manual", "Always ask before making changes"),
      ("acceptEdits", "Accept edits", "Automatically accept all file edits"),
      ("plan", "Plan", "Create a plan before making changes"),
      ("auto", "Auto", "The agent handles permission decisions"),
      ("bypassPermissions", "Bypass permissions", "Accepts all permissions"),
    ]),
    option("model", "Model", "The model for this session", current: "sonnet", [
      ("opus", "Opus 5", "Most capable, slower"),
      ("sonnet", "Sonnet 5.5", "Everyday coding"),
      ("haiku", "Haiku 5.5", "Fastest, lightest"),
    ]),
    option("effort", "Effort", "How hard the agent thinks", current: "medium", [
      ("low", "Low", "Quick answers"),
      ("medium", "Medium", "Balanced"),
      ("high", "High", "Thorough reasoning"),
    ]),
    option("agent", "Agent", "Which agent profile runs", current: "main", [
      ("main", "Main", "The default agent"),
      ("reviewer", "Reviewer", "Read-only code review"),
    ]),
  ]

  private static let controlCommands: [[String: Any]] = [
    ("compact", "Summarise the conversation to free context", "<instructions>"),
    ("context", "Show what is using the context window", nil),
    ("review", "Review the pending changes", nil),
    ("effort", "Set how hard the agent thinks", "<level>"),
    ("model", "Switch the model for this session", "<name>"),
    ("plan", "Draft a plan before editing anything", nil),
    ("init", "Create a project guide file", nil),
    ("cost", "Show what this session has cost", nil),
    ("clear", "Start over with an empty conversation", nil),
    ("config", "Open the agent settings", nil),
    ("doctor", "Check the agent installation", nil),
    ("memory", "Edit the saved project notes", nil),
    ("status", "Show version, model and account", nil),
    ("resume", "Pick an earlier conversation", "<id>"),
    ("security-review", "Look for security problems in the diff", nil),
  ].map { name, description, hint in
    var command: [String: Any] = ["name": name, "description": description]
    command["input"] = hint.map { ["hint": $0] } ?? NSNull()
    return command
  }

  /// A finished turn with the agent's options, commands, usage with a cost, and an image prompt.
  @MainActor
  static func controlsModel() -> ChatSessionModel {
    let head: [String] = [
      update(["sessionUpdate": "session_info_update", "title": "Retry for fetchJSON"]),
      update(["sessionUpdate": "config_option_update", "configOptions": controlOptions]),
      update(["sessionUpdate": "available_commands_update", "availableCommands": controlCommands]),
      update(tool("t1", "Read src/fetch.ts", kind: "read", status: "completed", text: "export async function fetchJSON")),
      message("`fetchJSON` has no retry. I'll keep `4xx` errors fatal and back off only on `5xx`."),
      json(["jsonrpc": "2.0", "id": 3, "result": ["stopReason": "end_turn"]]),
    ]
    let tail: [String] = [
      update(tool("t2", "Edit src/fetch.ts", kind: "edit", status: "completed")),
      message("Done. The helper now retries up to three times."),
      update([
        "sessionUpdate": "usage_update", "used": 20_000, "size": 1_000_000,
        "cost": ["amount": 0.157, "currency": "USD"], "_meta": ["_claude/model": "claude-sonnet-5-5"],
      ]),
      json(["jsonrpc": "2.0", "id": 4, "result": ["stopReason": "end_turn"]]),
    ]
    let log = Data(((head + tail).joined(separator: "\n") + "\n").utf8)
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 5
    journal.entries = [
      .init(kind: .prompt, offset: 0, text: promptText),
      .init(
        kind: .prompt, offset: head.reduce(0) { $0 + $1.utf8.count + 1 },
        text: "Here are the two failing screens.", imageCount: 2),
    ]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false,
      store: InMemoryChatJournalStore(journal),
      listFiles: {
        [
          "README.md", "Package.swift", "src/fetch.ts", "src/fetch.test.ts", "src/main.ts", "src/retry/backoff.ts",
          "src/retry/policy.ts", "docs/guide/main-loop.md", "scripts/make-release.sh", "assets/images/logo-main.png",
        ].joined(separator: "\n")
      }
    ) { _, _ in FixtureByteStream(log: log) }
  }

  /// A Codex chat: its options, a finished search, a message and a command waiting on the user.
  @MainActor
  static func codexModel() -> ChatSessionModel {
    let options: [[String: Any]] = [
      option("model", "Model", "The model for this session", current: "gpt-6-sol", [
        ("gpt-6-sol", "gpt-6-sol", "Most capable"), ("gpt-6-mini", "gpt-6-mini", "Fast and light"),
      ]),
      option("reasoning_effort", "Reasoning effort", "How hard the agent thinks", current: "high", [
        ("low", "Low", ""), ("medium", "Medium", ""), ("high", "High", ""),
      ]),
      option("mode", "Mode", "What the agent may do", current: "agent", [
        ("read-only", "Read only", ""), ("agent", "Agent", ""), ("agent-full-access", "Full access", ""),
      ]),
    ]
    let lines: [String] = [
      update(["sessionUpdate": "session_info_update", "title": "Fix the season-pack cleanup"]),
      update(["sessionUpdate": "config_option_update", "configOptions": options]),
      update(tool("t1", "rg -n \"unlink\" apps/api/src/post-process", kind: "execute", status: "completed", text: "post-process/single.ts:41")),
      message("The single-file path already removes the old file after an upgrade; the season-pack path doesn't. I'll mirror it per episode."),
      json([
        "jsonrpc": "2.0", "id": permissionRequestId, "method": "session/request_permission",
        "params": [
          "sessionId": "sess-1",
          "toolCall": tool("t2", "bun test post-process", kind: "execute", status: "pending"),
          "options": [
            ["optionId": "allow-once", "name": "Allow", "kind": "allow_once"],
            ["optionId": "allow-always", "name": "Always", "kind": "allow_always"],
            ["optionId": "reject", "name": "Deny", "kind": "reject_once"],
          ],
        ],
      ]),
    ]
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: "Clean up the old files when a season pack upgrade lands at new paths.")]
    let log = Data((lines.joined(separator: "\n") + "\n").utf8)
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/api", readOnly: false, store: InMemoryChatJournalStore(journal),
      agent: ChatAgents.codex
    ) { _, _ in FixtureByteStream(log: log) }
  }

  @MainActor
  static func streamModel() -> ChatSessionModel {
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: promptText)]
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false,
      store: InMemoryChatJournalStore(journal)
    ) { _, _ in DripByteStream(chunks: dripChunks) }
  }

  static func journal(pendingPermission: Bool) -> ChatJournal {
    var journal = ChatJournal()
    journal.sessionId = "sess-1"
    journal.nextRequestId = 4
    journal.entries = [.init(kind: .prompt, offset: 0, text: promptText)]
    if !pendingPermission {
      let answerOffset = beforePermission.reduce(0) { $0 + $1.utf8.count + 1 }
      journal.entries.append(
        .init(kind: .answer, offset: answerOffset, requestId: .int(permissionRequestId), optionId: "allow-once"))
    }
    return journal
  }

  /// The finished turn, then the host says the agent ended (idle): the bar offers Resume.
  @MainActor
  static func endedModel() -> ChatSessionModel {
    let log = log(pendingPermission: false)
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false,
      store: InMemoryChatJournalStore(journal(pendingPermission: false)),
      inspect: {
        ACPChatSummary(name: "fixture", isRunning: false, logBytes: log.count, cwd: "/work/project", created: Date(), spawn: ChatAgents.claude.spawn)
      }
    ) { _, _ in EndingLogStream(log: log) }
  }

  /// The finished turn and a second prompt with its reply, so a branch at the second prompt can fork.
  @MainActor
  static func twoTurnModel() -> ChatSessionModel {
    let first = log(pendingPermission: false)
    let second = [
      message(id: "msg_2", "Two tests cover it: one for a 503 that recovers, one for a 404 that fails at once."),
      json(["jsonrpc": "2.0", "id": 4, "result": ["stopReason": "end_turn"]]),
    ]
    var journal = journal(pendingPermission: false)
    journal.entries.append(.init(kind: .prompt, offset: first.count, text: "Which tests cover the retry?", requestId: .int(4)))
    journal.nextRequestId = 5
    let log = first + Data((second.joined(separator: "\n") + "\n").utf8)
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false, store: InMemoryChatJournalStore(journal)
    ) { _, _ in FixtureByteStream(log: log) }
  }

  final class FixtureSecrets: SSHSecretStore {
    private var values: [String: String] = [:]
    func setSecret(_ value: String?, forKey key: String) { values[key] = value }
    func secret(forKey key: String) -> String? { values[key] }
  }

  @MainActor
  static func newChatSheet(_ mode: String) -> some View {
    let store = ChatMCPServerStore(scope: "fixture", secrets: FixtureSecrets())
    store.servers = [
      ChatMCPServer(name: "linear", url: "https://mcp.linear.app/mcp", headers: [.init(name: "Authorization", value: "Bearer x")]),
      ChatMCPServer(name: "grafana", url: "http://192.0.2.10:8000/mcp"),
    ]
    let now = Date()
    return NewChatSheet(
      initialFolder: "~/src/api-server", hostName: "devbox", initialMode: mode == "continue-delete" ? .resume : .new,
      checkFolder: { path, _ in ChatFolder(status: "ready", path: path.replacingOccurrences(of: "~", with: "/home/dev")) },
      onStart: { _, _ in nil },
      loadSessions: { _, _ in
        .loaded([
          ACPSavedSession(sessionId: "s1", title: "Add retries to fetchJSON", updatedAt: now.addingTimeInterval(-7200), cwd: "/home/dev/src/api-server"),
          ACPSavedSession(sessionId: "s2", title: "Migrate the cache to Redis", updatedAt: now.addingTimeInterval(-86400 * 3), cwd: "/home/dev/src/api-server"),
        ])
      },
      onContinue: { _, _, _ in nil },
      onDeleteSession: { _, _, _ in nil },
      mcpStore: store, initiallyOpenAccess: mode == "new-chat-access",
      initialExtraFolders: ["~/src/shared-types"], initialMCPPicks: ["linear"],
      loadVersions: mode.hasPrefix("agent-") ? { mode == "agent-host-old" ? .unsupported : .supported([
        "adapter:claude": ACPAgentVersion(
          agent: "claude", version: "0.95.0", managed: false, engine: "Claude Code 2.1.309", previous: "", latest: "0.109.0",
          updateAvailable: true, error: ""),
        "cli:claude": ACPAgentVersion(
          kind: .cli, agent: "claude", version: "2.1.327", managed: false, engine: "", previous: "", latest: "2.1.329",
          updateAvailable: true, error: "", command: "claude update", runnable: true),
      ]) } : nil,
      onUpdateAgent: { _ in nil },
      managedStore: ChatManagedAgentsStore(scope: "fixture-\(UUID().uuidString)"),
      onCancel: {})
  }

  @MainActor
  static func model(pendingPermission: Bool) -> ChatSessionModel {
    let log = log(pendingPermission: pendingPermission)
    return ChatSessionModel(
      chatName: "fixture", cwd: "/work/project", readOnly: false,
      store: InMemoryChatJournalStore(journal(pendingPermission: pendingPermission))
    ) { _, _ in FixtureByteStream(log: log) }
  }
}

/// Hands over its log once, then ends like the holder of an agent that is gone.
final class EndingLogStream: TerminalByteStream, @unchecked Sendable {
  private let lock = NSLock()
  private var log: Data?

  init(log: Data) { self.log = log }

  func read() async throws -> Data? {
    lock.lock()
    defer { lock.unlock() }
    let next = log
    log = nil
    return next
  }

  func write(_ bytes: Data) async throws {}
  func close() async {}
}

/// Hands over its log once, then stays open and silent like a quiet host.
final class FixtureByteStream: TerminalByteStream, @unchecked Sendable {
  private let lock = NSLock()
  private var log: Data?
  private var waiter: CheckedContinuation<Data?, Never>?
  private var closed = false

  init(log: Data) { self.log = log }

  func read() async throws -> Data? {
    await withCheckedContinuation { continuation in
      lock.lock()
      if let log {
        self.log = nil
        lock.unlock()
        continuation.resume(returning: log)
      } else if closed {
        lock.unlock()
        continuation.resume(returning: nil)
      } else {
        waiter = continuation
        lock.unlock()
      }
    }
  }

  func write(_ bytes: Data) async throws {}

  func close() async {
    lock.lock()
    closed = true
    let pending = waiter
    waiter = nil
    lock.unlock()
    pending?.resume(returning: nil)
  }
}

/// Hands over its log in `chunks` pieces spread over `over` seconds, like a replay from byte zero, then stays silent.
final class ChunkedLogStream: TerminalByteStream, @unchecked Sendable {
  private let lock = NSLock()
  private var pieces: [Data]
  private var closed = false
  private let gap: UInt64

  init(log: Data, chunks: Int, over: Double) {
    let size = max(1, log.count / chunks + 1)
    pieces = stride(from: 0, to: log.count, by: size).map { log.subdata(in: $0..<min(log.count, $0 + size)) }
    gap = UInt64(over / Double(chunks) * 1_000_000_000)
  }

  func read() async throws -> Data? {
    while true {
      lock.lock()
      if closed { lock.unlock(); return nil }
      if !pieces.isEmpty {
        let next = pieces.removeFirst()
        lock.unlock()
        try await Task.sleep(nanoseconds: gap)
        return next
      }
      lock.unlock()
      try await Task.sleep(nanoseconds: 100_000_000)
    }
  }

  func write(_ bytes: Data) async throws {}

  func close() async {
    lock.lock()
    closed = true
    lock.unlock()
  }
}

/// Hands over one line per tick, like a streaming agent, then stays open and silent.
final class DripByteStream: TerminalByteStream, @unchecked Sendable {
  private let lock = NSLock()
  private var chunks: [String]
  private var closed = false
  private let interval: UInt64

  init(chunks: [String], intervalMs: UInt64 = 250) {
    self.chunks = chunks
    interval = intervalMs * 1_000_000
  }

  func read() async throws -> Data? {
    while true {
      try await Task.sleep(nanoseconds: interval)
      lock.lock()
      if closed { lock.unlock(); return nil }
      if !chunks.isEmpty {
        let next = chunks.removeFirst()
        lock.unlock()
        return Data((next + "\n").utf8)
      }
      lock.unlock()
    }
  }

  func write(_ bytes: Data) async throws {}

  func close() async {
    lock.lock()
    closed = true
    lock.unlock()
  }
}

/// Hands over its log, then stays silent until a prompt is written, waits `after` seconds and drips `chunks`.
final class AnswerOnPromptStream: TerminalByteStream, @unchecked Sendable {
  private let log: FixtureByteStream
  private let drip: DripByteStream
  private let after: UInt64
  private let lock = NSLock()
  private var prompted = false
  private var logDone = false
  private var answering = false

  init(log: Data, chunks: [String], after: Double) {
    self.log = FixtureByteStream(log: log)
    drip = DripByteStream(chunks: chunks)
    self.after = UInt64(after * 1_000_000_000)
  }

  func read() async throws -> Data? {
    lock.lock()
    let first = !logDone
    logDone = true
    lock.unlock()
    if first { return try await log.read() }
    while true {
      lock.lock()
      let ready = prompted
      lock.unlock()
      if ready { break }
      try await Task.sleep(nanoseconds: 50_000_000)
    }
    lock.lock()
    let wait = !answering
    answering = true
    lock.unlock()
    if wait { try await Task.sleep(nanoseconds: after) }
    return try await drip.read()
  }

  func write(_ bytes: Data) async throws {
    if String(decoding: bytes, as: UTF8.self).contains("session/prompt") {
      lock.lock()
      prompted = true
      lock.unlock()
    }
  }

  func close() async {
    await log.close()
    await drip.close()
  }
}

/// The drawer's chat rows for `acp status` lines, one idle chat with background commands among them.
private struct TasksDrawerFixture: View {
  private let rows = DrawerChatRows.rows(
    chats: ACPChatStatusListing.parse([
      #"{"name":"a","state":"running","turn":"working","cwd":"/work/api","created":4,"logBytes":10}"#,
      #"{"name":"b","state":"running","turn":"idle","cwd":"/work/web","created":3,"logBytes":10,"tasks":2}"#,
      #"{"name":"c","state":"running","turn":"idle","cwd":"/work/docs","created":2,"logBytes":10,"tasks":1}"#,
      #"{"name":"d","state":"running","turn":"waiting","cwd":"/work/app","created":1,"logBytes":10,"tasks":1}"#,
    ].joined(separator: "\n")).chats, titles: [:])

  var body: some View {
    VStack(spacing: 0) {
      ForEach(rows) { row in
        HStack {
          Text(row.title).font(.chat(.subheadline)).foregroundStyle(TetherColors.textPrimary)
          Spacer()
          ChatStateTag(state: row.state)
        }
        .padding(.horizontal, 16).frame(minHeight: 48)
      }
      Spacer()
    }
    .padding(.top, 24)
    .background(TetherColors.background.ignoresSafeArea())
  }
}

/// DEBUG root for screenshots: the chat screen alone, over the fixture.
public struct ChatFixtureRoot: View {
  @State private var model: ChatSessionModel

  private let listMode: Bool
  @State private var listModel = ChatListModel(hostName: "devbox", exec: { _ in
    let now = Int(Date().timeIntervalSince1970)
    return [
      "chat-a\trunning\t48213\t/home/dev/projects/api-server\t\(now - 600)\t\(ChatAgents.claude.spawn)",
      "chat-b\tended\t9120\t/home/dev/projects/mobile-app\t\(now - 86400)\t\(ChatAgents.claude.spawn)",
      "chat-c\tended\t1840\t~\t\(now - 259200)\t\(ChatAgents.codex.spawn)",
    ].joined(separator: "\n")
  })

  private let mode: String
  @State private var viewing: ChatImageRef?

  public init(mode: String) {
    self.mode = mode
    if let theme = ProcessInfo.processInfo.environment["TETHER_DEBUG_THEME"] {
      MainActor.assumeIsolated { ChromeTheme.shared.apply(TerminalTheme.named(theme)) }
    }
    ChatFixture.openQuestionOther = mode == "question-other"
    ChatFixture.planMode = mode
    ChatFixture.openTasks = mode == "tasks-open"
    ChatFixture.openWorkflowSheet = mode == "workflows-sheet" || mode == "workflows-ended"
    listMode = mode == "list"
    let initial: ChatSessionModel
    switch mode {
    case "question", "question-other": initial = ChatFixture.questionModel(multi: mode == "question-other")
    case "question-multi": initial = ChatFixture.questionModel(multi: true)
    case "question-answered": initial = ChatFixture.questionModel(answered: true)
    case "plan", "plan-more", "plan-sheet": initial = ChatFixture.planModel()
    case "queue", "clear", "signedout": initial = ChatFixture.contextModel(mode)
    case "stream": initial = ChatFixture.streamModel()
    case "keyboard", "scrolledup": initial = ChatFixture.longModel()
    case "send": initial = ChatFixture.sendModel()
    case "send-long", "send-long-top", "open-long", "open-long-kb": initial = ChatFixture.sendLongModel()
    case "open-replay", "open-replay-kb": initial = ChatFixture.sendLongModel(replayOver: 1.5)
    case "subagents", "subagents-open", "subagents-open-top", "subagents-chat", "subagents-chat-done":
      ChatFixture.openSubagents = mode.hasPrefix("subagents-open")
      ChatFixture.openSubagentChat = mode == "subagents-chat" ? "b1" : mode == "subagents-chat-done" ? "a1" : nil
      initial = ChatFixture.subagentsModel()
    case "branch-child":
      var journal = ChatJournal()
      journal.sessionId = "sess-branch"
      journal.branch = ChatBranch(parent: .init(name: "chat-source", title: "Retry for fetchJSON"), title: "Retry for fetchJSON · alternative", earlier: #"[{"role":"user","text":"Find the fetch helper"},{"role":"assistant","text":"The helper is in src/fetch.ts."}]"#)
      journal.branchSeed = ChatBranching.seed(journal.branch!.earlier)
      journal.branchDraft = "Retry only GET requests, with jitter and a timeout."
      initial = ChatSessionModel(chatName: "fixture-branch", cwd: "/work/api-server", readOnly: false,
        store: InMemoryChatJournalStore(journal)) { _, _ in FixtureByteStream(log: Data()) }
    case "codex": initial = ChatFixture.codexModel()
    case "branch-fork": initial = ChatFixture.twoTurnModel()
    case "ended": initial = ChatFixture.endedModel()
    case "tasks", "tasks-open", "tasks-drawer": initial = ChatFixture.tasksModel()
    case "workflows", "workflows-sheet": initial = ChatFixture.workflowsModel()
    case "workflows-ended": initial = ChatFixture.workflowsModel(ended: true)
    case "images", "images-top", "image-viewer": initial = ChatFixture.imagesModel()
    case "card-weather": initial = ChatFixture.cardModel("weather")
    case "card-docker": initial = ChatFixture.cardModel("docker")
    case "card-image": initial = ChatFixture.cardModel("image")
    case "controls", "controls-sheet", "slash", "attach", "mention", "mention-all": initial = ChatFixture.controlsModel()
    default: initial = ChatFixture.model(pendingPermission: mode == "permission")
    }
    _model = State(initialValue: initial)
  }

  public var body: some View {
    NavigationStack {
      if mode == "tasks-drawer" {
        TasksDrawerFixture()
      } else if listMode {
        ChatListView(model: listModel, onOpen: { _ in }, onClose: {})
          .task { await listModel.refresh() }
      } else {
        ChatView(
          model: model, focusComposer: mode == "keyboard" || mode == "slash" || mode == "send" || mode == "send-long" || mode.hasSuffix("-kb") || mode.hasPrefix("mention"), startAtTop: mode == "scrolledup" || mode == "images-top" || mode == "send-long-top" || mode == "subagents-open-top",
          initialDraft: mode == "slash" ? "/co" : mode == "mention" ? "Look at @ma" : mode == "mention-all" ? "Compare @" : mode == "attach" ? "Compare these two screenshots" : "",
          openControls: mode == "controls-sheet", onSessions: mode == "controls" ? {} : nil, onShowGit: {}, onUpload: { _, _ in nil}, uploads: nil,
          seedAttachments: mode == "attach",
          sendDraft: mode == "send" || mode == "send-long" ? ChatFixture.sendDraft : nil,
          probeLastRow: mode == "send-long" || mode == "send-long-top" || mode.hasPrefix("open-"))
      }
    }
      .tint(TetherColors.textPrimary)
      .preferredColorScheme(ChromeTheme.shared.isLight ? .light : .dark)
      .sheet(isPresented: .constant(["new-chat-access", "continue-delete", "agent-update", "agent-host-old"].contains(mode))) { ChatFixture.newChatSheet(mode) }
      .sheet(isPresented: .constant(mode == "mcp-add")) {
        ChatMCPServerForm(existing: []) { _ in }
      }
      .fullScreenCover(item: $viewing) { ChatImageViewer(ref: $0, library: model.imageLibrary) }
      .task {
        guard mode == "image-viewer" else { return }
        try? await Task.sleep(nanoseconds: 2_500_000_000)
        for item in model.state.items {
          if case let .tool(call) = item.kind, let ref = call.images.first { viewing = ref }
        }
      }
  }
}
#endif
