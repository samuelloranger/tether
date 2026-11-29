import Foundation

/// A subagent launch, as the adapter's `Agent` tool (older `Task`) describes it.
struct ChatSubagent: Codable, Equatable, Sendable {
  var description: String?
  var model: String?
  var subagentType: String?
  var prompt: String?
  /// Set by `run_in_background` or by the launch result; a background run reports back as assistant text.
  var background = false

  static let launchToolNames: Set<String> = ["Agent", "Task"]
  static let asyncLaunchPrefix = "Async agent launched successfully"

  mutating func merge(_ input: [String: String]) {
    if let value = input["description"] { description = value }
    if let value = input["model"] { model = value }
    if let value = input["subagent_type"] { subagentType = value }
    if let value = input["prompt"] { prompt = value }
    if input["run_in_background"] == "true" { background = true }
  }
}

/// One step of a subagent's own chat, in arrival order: its prose, its reasoning, and its tool
/// calls (by id; the calls themselves live in `ChatToolCall.children`).
enum ChatSubagentEntry: Codable, Equatable, Sendable {
  case message(text: String, messageId: String?)
  case thought(text: String)
  case tool(id: String)
}

struct ChatToolCall: Codable, Equatable, Sendable {
  var id: String
  var title: String
  var kind: ACPToolKind
  var status: ACPToolStatus
  var diff: ACPDiff?
  var text: String?
  var rawOutput: String?
  /// The pictures the result carried; the files live in the chat's image store.
  var images: [ChatImageRef] = []
  var parentId: String?
  /// The OpenCode child session this call belongs to, when the adapter names one.
  var childSessionId: String?
  /// The OpenCode child session this call launched (its task tool's rawOutput metadata).
  var launchedSessionId: String?
  var subagent: ChatSubagent?
  /// A launch row's own tool calls, in arrival order.
  var children: [ChatToolCall] = []
  /// Set when the adapter runs the call in a terminal; optional so snapshots from before decode.
  var terminalId: String?
  var backgroundTaskId: String?
  var terminalEnded: Bool?
  /// The terminal's output as the adapter sent it; `text` is its fenced form.
  var terminalData: String?
  /// A `Workflow` launch: its end is only known from the host (see `ChatWorkflowTracker`).
  var isWorkflow: Bool?
  /// A launch row's own chat; nil on rows from before subagent text was forwarded.
  var log: [ChatSubagentEntry]?

  init(_ fields: ACPToolFields) {
    id = fields.id
    title = fields.title ?? "Tool"
    kind = fields.kind ?? .other
    status = fields.status ?? .pending
    diff = fields.diff
    parentId = fields.parentId
    childSessionId = fields.childSessionId
    launchedSessionId = fields.launchedSessionId
    if let name = fields.toolName, ChatSubagent.launchToolNames.contains(name) { subagent = ChatSubagent() }
    if fields.launchedSessionId != nil { subagent = subagent ?? ChatSubagent() }
    merge(fields)
  }

  mutating func merge(_ fields: ACPToolFields) {
    if let value = fields.title { title = value }
    if let childTitle = fields.childTitle, let value = fields.title, value.hasPrefix(childTitle + ": ") {
      title = String(value.dropFirst(childTitle.count + 2))
    }
    if let value = fields.kind { kind = value }
    if let value = fields.status { status = value }
    if let value = fields.diff { diff = value }
    if let value = fields.parentId { parentId = value }
    if let value = fields.childSessionId { childSessionId = value }
    if let value = fields.launchedSessionId { launchedSessionId = value }
    if subagent == nil, fields.launchedSessionId != nil { subagent = ChatSubagent() }
    if let value = fields.rawOutput { rawOutput = value }
    if let value = fields.terminalId { terminalId = value }
    if let value = fields.backgroundTaskId { backgroundTaskId = value }
    if fields.toolName == ChatWorkflowTracker.toolName { isWorkflow = true }
    if fields.terminalExited == true { terminalEnded = true }
    if let value = fields.terminalOutput {
      terminalData = value
    } else if let value = fields.terminalDelta {
      terminalData = (terminalData ?? "") + value
    }
    if let data = terminalData, !data.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      fields.terminalOutput != nil || fields.terminalDelta != nil
    {
      text = "```console\n" + data.trimmingTrailingWhitespace() + "\n```"
    }
    if let value = fields.images, !value.isEmpty { images = value }
    if subagent != nil {
      if let input = fields.input { subagent?.merge(input) }
      if let value = fields.text, value.hasPrefix(ChatSubagent.asyncLaunchPrefix) {
        subagent?.background = true
      } else if let value = fields.text {
        text = value
      }
    } else if let value = fields.text {
      text = value
    }
  }

  var isRunning: Bool { status == .pending || status == .inProgress }

  /// A command that went to the background and whose terminal has not ended. A chat whose agent
  /// predates terminal output sends the task id but never the terminal, and so never shows one.
  var isBackgroundRunning: Bool { backgroundTaskId != nil && terminalId != nil && terminalEnded != true }

  /// Whether the row should show a spinner: its own call, or a background run still making calls.
  var isActive: Bool {
    isRunning || (subagent?.background == true && children.contains { $0.isRunning })
  }

  static let writingCommand = "Writing command…"

  /// The adapter announces a command as `Terminal` before the model has written it; the
  /// update that carries the command replaces the title.
  var displayTitle: String {
    kind == .execute && status == .pending && title == "Terminal" && (terminalData ?? "").isEmpty
      ? Self.writingCommand : title
  }

  /// Appends a step to a launch row's chat; a chunk of the same message or reasoning extends the last one.
  mutating func appendLog(_ entry: ChatSubagentEntry) {
    var entries = log ?? []
    switch (entries.last, entry) {
    case let (.message(existing, existingId)?, .message(text, messageId)) where existingId == messageId:
      entries[entries.count - 1] = .message(text: existing + text, messageId: messageId)
    case let (.thought(existing)?, .thought(text)):
      entries[entries.count - 1] = .thought(text: existing + text)
    default:
      entries.append(entry)
    }
    log = entries
  }

  var subagentTitle: String {
    if let description = subagent?.description, !description.isEmpty { return description }
    return title == "Task" || title == "Agent" ? "Subagent" : title
  }
}

struct ChatPermission: Codable, Equatable, Sendable {
  var requestId: ACPID
  var toolCallId: String
  var title: String
  var kind: ACPToolKind
  var diff: ACPDiff?
  var text: String?
  var options: [ACPPermissionOption]
  /// The option the user picked, or "cancelled"; nil while the agent is still waiting.
  var resolvedOptionId: String?
}

struct ChatAgentNotice: Codable, Equatable, Sendable {
  enum Severity: String, Codable, Equatable, Sendable { case info, warning, error }
  var severity: Severity?
  var title: String
  var detail: String?
}

struct ChatCompaction: Codable, Equatable, Sendable {
  enum Status: String, Codable, Equatable, Sendable { case inProgress, completed, failed, cancelled }
  var id: String
  var status: Status
  var summary: String?
  var error: String?
}

extension String {
  fileprivate func trimmingTrailingWhitespace() -> String {
    var end = endIndex
    while end > startIndex, self[index(before: end)].isWhitespace { end = index(before: end) }
    return String(self[..<end])
  }
}

struct ChatItem: Codable, Equatable, Identifiable, Sendable {
  enum Kind: Codable, Equatable, Sendable {
    case user(text: String, imageCount: Int = 0, offset: Int, images: [ChatImageRef] = [])
    case assistant(text: String, messageId: String?)
    /// Pictures the agent sent in its message, in order with the text around them.
    case images([ChatImageRef], messageId: String?)
    case card(ChatCard)
    case thought(text: String)
    case tool(ChatToolCall)
    case permission(ChatPermission)
    case question(ChatQuestion)
    case plan([ACPPlanEntry])
    case notice(String)
    /// A notice the agent sent (`notice` update): shown as its own row, never as assistant text.
    case agentNotice(ChatAgentNotice)
    case compaction(ChatCompaction)
    case error(String)
    /// A quiet rule in the transcript, such as where the agent's context was cleared.
    case divider(String)
    /// The agent refused for lack of a login on its host; the view names the host.
    case signedOut
  }

  var id: Int
  var kind: Kind
}

struct ChatState: Codable, Equatable, Sendable {
  enum Turn: String, Codable, Equatable, Sendable { case idle, working }
  enum Connection: String, Codable, Equatable, Sendable { case live, lost }

  var items: [ChatItem] = []
  var turn: Turn = .idle
  var connection: Connection = .live
  var sessionId: String?
  var title: String?
  var modeId: String?
  var configOptions: [ACPConfigOption] = []
  var commands: [ACPCommand] = []
  var cost: ChatCost?
  var modelId: String?
  var contextUsed: Int?
  var contextSize: Int?
  var lastStopReason: String?
  var loadSession: Bool?
  /// User messages sent while an earlier prompt was still running, until the agent starts them.
  fileprivate(set) var queuedItemIds: [Int] = []
  fileprivate var inFlight: [InFlightPrompt] = []
  /// A prompt just ended while others wait: the next agent output or echoed message starts the oldest.
  fileprivate var startPending = false
  fileprivate var nextItemId = 0
  /// Requests whose failure belongs to the caller, not the transcript.
  fileprivate var silentRequestIds: Set<ACPID> = []
  /// Answers the host took while no client was attached, so a replayed request shows resolved.
  fileprivate var hostAnswers: [ACPID: String] = [:]
  /// The question tool's own calls: the question row stands for them.
  fileprivate var questionToolIds: Set<String> = []
  /// Calls their adapter named as the card tool; a card in any other call's output is ignored.
  fileprivate var cardToolIds: Set<String> = []
  /// The id of the replayed user message the last user row came from, so two messages in a row stay two rows.
  fileprivate var lastUserMessageId: String?
  /// The turn was started by the agent itself (a finished background command), not by a prompt.
  fileprivate(set) var agentStarted = false
  /// Until the answer to `session/new` or `session/load`, agent output is replayed history, not a
  /// live turn. A snapshot from before this field was taken after that answer, so it decodes false.
  fileprivate(set) var loading = true
  /// Bumped each time a top-level tool call of the running turn ends with no other still running:
  /// the point where a waiting message can go into the turn (see `_session/steering`).
  fileprivate(set) var toolBoundaries = 0
  /// Messages sent into the running turn, by request id, until the agent says whether it took them.
  fileprivate var steerItemIds: [ACPID: Int] = [:]

  struct InFlightPrompt: Codable, Equatable, Sendable {
    var itemId: Int
    /// Nil for a prompt journaled before ids were recorded; such a response matches the oldest.
    var requestId: ACPID?
  }

  func isQueued(_ itemId: Int) -> Bool { queuedItemIds.contains(itemId) }

  func cardActionPending(_ id: String) -> Bool {
    guard let card = items.compactMap({ if case let .card(card) = $0.kind, card.id == id { return card }; return nil }).first else { return false }
    let requests = Set(card.actionRequests)
    let pending = Set(inFlight.map(\.itemId))
    return items.contains {
      guard pending.contains($0.id), case let .user(text, _, _, _) = $0.kind else { return false }
      return requests.contains(text)
    }
  }

  /// What a Stop sends again: the waiting messages' text as one prompt. Their pictures are not
  /// kept for it, so they are only counted, for the notice that says so.
  var queuedResend: (text: String, images: Int) {
    let images = queuedItemIds.reduce(0) { total, id in
      guard case let .user(_, count, _, _)? = items.first(where: { $0.id == id })?.kind else { return total }
      return total + count
    }
    return (queuedTexts.joined(separator: "\n\n"), images)
  }

  /// The text of each message waiting for the running turn, oldest first.
  var queuedTexts: [String] {
    queuedItemIds.compactMap { id in
      guard case let .user(text, _, _, _)? = items.first(where: { $0.id == id })?.kind,
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
      else { return nil }
      return text
    }
  }

  func option(id: String) -> ACPConfigOption? { configOptions.first { $0.id == id } }

  /// The human name of the option's current choice, for a chip.
  func currentChoice(of id: String) -> String? {
    guard let option = option(id: id) else { return nil }
    return option.choices.first { $0.value == option.currentValue }?.name ?? option.currentValue
  }

  /// What a running subagent is doing now, for the working indicator.
  var subagentActivity: String? {
    for item in items.reversed() {
      guard case let .tool(call) = item.kind, call.subagent != nil, call.isActive else { continue }
      guard let latest = call.children.last(where: { $0.isRunning }) ?? call.children.last else {
        return call.subagentTitle
      }
      return "\(call.subagentTitle) \u{00B7} \(latest.displayTitle)"
    }
    return nil
  }

  /// Subagents still at work, oldest first. Pass the host-corrected items (`ChatSessionModel.displayItems`):
  /// a background launch completes at once, and only the host knows when its run ends.
  static func activeSubagents(in items: [ChatItem]) -> [ChatToolCall] {
    items.compactMap {
      guard case let .tool(call) = $0.kind, call.subagent != nil, call.isActive else { return nil }
      return call
    }
  }

  /// Background commands still running, oldest first, including a subagent's.
  var backgroundCommands: [ChatToolCall] {
    var found: [ChatToolCall] = []
    for item in items {
      guard case let .tool(call) = item.kind else { continue }
      if call.isBackgroundRunning { found.append(call) }
      found.append(contentsOf: call.children.filter(\.isBackgroundRunning))
    }
    return found
  }

  var pendingPermissions: [ChatPermission] {
    items.compactMap {
      if case let .permission(permission) = $0.kind, permission.resolvedOptionId == nil { return permission }
      return nil
    }
  }
}

extension ChatState {
  /// Snapshots written before the agent-started fields decode as they were.
  init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: CodingKeys.self)
    items = try c.decode([ChatItem].self, forKey: .items)
    turn = try c.decode(Turn.self, forKey: .turn)
    connection = try c.decode(Connection.self, forKey: .connection)
    sessionId = try c.decodeIfPresent(String.self, forKey: .sessionId)
    title = try c.decodeIfPresent(String.self, forKey: .title)
    modeId = try c.decodeIfPresent(String.self, forKey: .modeId)
    configOptions = try c.decode([ACPConfigOption].self, forKey: .configOptions)
    commands = try c.decode([ACPCommand].self, forKey: .commands)
    cost = try c.decodeIfPresent(ChatCost.self, forKey: .cost)
    modelId = try c.decodeIfPresent(String.self, forKey: .modelId)
    contextUsed = try c.decodeIfPresent(Int.self, forKey: .contextUsed)
    contextSize = try c.decodeIfPresent(Int.self, forKey: .contextSize)
    lastStopReason = try c.decodeIfPresent(String.self, forKey: .lastStopReason)
    loadSession = try c.decodeIfPresent(Bool.self, forKey: .loadSession)
    queuedItemIds = try c.decode([Int].self, forKey: .queuedItemIds)
    inFlight = try c.decode([InFlightPrompt].self, forKey: .inFlight)
    startPending = try c.decode(Bool.self, forKey: .startPending)
    nextItemId = try c.decode(Int.self, forKey: .nextItemId)
    silentRequestIds = try c.decode(Set<ACPID>.self, forKey: .silentRequestIds)
    hostAnswers = try c.decode([ACPID: String].self, forKey: .hostAnswers)
    questionToolIds = try c.decode(Set<String>.self, forKey: .questionToolIds)
    cardToolIds = try c.decodeIfPresent(Set<String>.self, forKey: .cardToolIds) ?? []
    lastUserMessageId = try c.decodeIfPresent(String.self, forKey: .lastUserMessageId)
    agentStarted = try c.decodeIfPresent(Bool.self, forKey: .agentStarted) ?? false
    loading = try c.decodeIfPresent(Bool.self, forKey: .loading) ?? false
    toolBoundaries = try c.decodeIfPresent(Int.self, forKey: .toolBoundaries) ?? 0
    steerItemIds = try c.decodeIfPresent([ACPID: Int].self, forKey: .steerItemIds) ?? [:]
  }

  var pendingQuestions: [ChatQuestion] {
    items.compactMap {
      if case let .question(question) = $0.kind, question.isPending { return question }
      return nil
    }
  }
}

enum ChatEvent: Equatable, Sendable {
  case message(ACPInbound)
  case userPrompt(text: String, imageCount: Int = 0, atOffset: Int, requestId: ACPID? = nil, images: [ChatImageRef] = [])
  /// The user pressed Stop: messages still waiting to start are no longer shown as queued.
  case cancelRequested
  /// `session/load` was sent: the history that follows is replayed, not live.
  case loadRequested
  /// A request whose error response must not surface as a transcript row.
  case silentRequest(requestId: ACPID)
  case permissionAnswered(requestId: ACPID, optionId: String)
  /// The answer never reached the agent: the card asks again, unless something else resolved it since.
  case permissionAnswerUndelivered(requestId: ACPID, optionId: String)
  /// The host answered this request itself; the card resolves now or when the request arrives.
  case hostAnswered(requestId: ACPID, optionId: String)
  /// The user answered, declined or cancelled a question; `content` is only meaningful for an accept.
  case questionAnswered(requestId: ACPID, action: ChatQuestionAction, content: [String: ChatQuestionValue])
  /// The answer never reached the agent: the question asks again, unless something else resolved it since.
  case questionAnswerUndelivered(requestId: ACPID, action: ChatQuestionAction, content: [String: ChatQuestionValue])
  /// The prompt never reached the agent: drop it from the transcript and end the turn it opened.
  case promptUndelivered(text: String, imageCount: Int = 0, atOffset: Int, requestId: ACPID? = nil, images: [ChatImageRef] = [])
  /// A message sent into the running turn: a user row that opens no turn of its own. The agent's
  /// answer to `requestId` keeps it or, when the agent did not take it, removes it.
  case userSteered(text: String, imageCount: Int = 0, atOffset: Int, requestId: ACPID, images: [ChatImageRef] = [])
  /// The steer never reached the agent.
  case steerUndelivered(requestId: ACPID)
  case connectionLost
  case failure(String)
}

enum ChatReducer {
  static func reduce(_ state: ChatState, _ event: ChatEvent) -> ChatState {
    var next = state
    switch event {
    case let .message(message):
      apply(message, to: &next)
    case let .userPrompt(text, imageCount, offset, requestId, images):
      let itemId = next.nextItemId
      append(.user(text: text, imageCount: imageCount, offset: offset, images: images), to: &next)
      if !next.inFlight.isEmpty {
        next.queuedItemIds.append(itemId)
        moveToEnd(itemId, in: &next)
      }
      next.inFlight.append(.init(itemId: itemId, requestId: requestId))
      next.agentStarted = false
      next.turn = .working
    case .cancelRequested:
      // The agent drops every prompt that has not started, so they leave the transcript; the
      // client that pressed Stop sends their text again as one new prompt.
      let queued = Set(next.queuedItemIds)
      next.queuedItemIds = []
      next.items.removeAll { queued.contains($0.id) }
      next.inFlight.removeAll { queued.contains($0.itemId) }
      next.startPending = false
      if next.turn == .working { append(.notice("Stopped"), to: &next) }
      if next.agentStarted {
        next.agentStarted = false
        if next.inFlight.isEmpty { next.turn = .idle }
      }
    case .loadRequested:
      next.loading = true
    case let .silentRequest(requestId):
      next.silentRequestIds.insert(requestId)
    case let .permissionAnswered(requestId, optionId):
      resolve(requestId, optionId, in: &next)
    case let .permissionAnswerUndelivered(requestId, optionId):
      reopen(requestId, optionId, in: &next)
    case let .questionAnswered(requestId, action, content):
      resolveQuestion(requestId, .init(action: action, content: content), in: &next)
    case let .questionAnswerUndelivered(requestId, action, content):
      reopenQuestion(requestId, .init(action: action, content: content), in: &next)
    case let .hostAnswered(requestId, optionId):
      next.hostAnswers[requestId] = optionId
      resolve(requestId, optionId, in: &next)
      resolveQuestion(requestId, hostValue: optionId, in: &next)
    case let .promptUndelivered(text, imageCount, offset, _, images):
      if let index = next.items.lastIndex(where: {
        $0.kind == .user(text: text, imageCount: imageCount, offset: offset, images: images)
      }) {
        let itemId = next.items[index].id
        next.items.remove(at: index)
        next.inFlight.removeAll { $0.itemId == itemId }
        next.queuedItemIds.removeAll { $0 == itemId }
        if next.queuedItemIds.isEmpty { next.startPending = false }
      }
      next.turn = next.inFlight.isEmpty ? .idle : .working
    case let .userSteered(text, imageCount, offset, requestId, images):
      next.steerItemIds[requestId] = next.nextItemId
      append(.user(text: text, imageCount: imageCount, offset: offset, images: images), to: &next)
    case let .steerUndelivered(requestId):
      dropSteer(requestId, in: &next)
    case .connectionLost:
      next.connection = .lost
    case let .failure(message):
      append(.error(message), to: &next)
      next.connection = .lost
    }
    return next
  }

  /// Queued messages wait at the end of `items` in the order they were sent; everything else goes
  /// in before them, so the running turn keeps streaming into its own rows.
  private static func openEnd(_ state: ChatState) -> Int {
    var end = state.items.count
    while end > 0, state.queuedItemIds.contains(state.items[end - 1].id) { end -= 1 }
    return end
  }

  /// The index of the last item that is not waiting in the queue.
  private static func lastOpen(_ state: ChatState) -> Int? {
    let end = openEnd(state)
    return end > 0 ? end - 1 : nil
  }

  private static func append(_ kind: ChatItem.Kind, to state: inout ChatState) {
    state.items.insert(ChatItem(id: state.nextItemId, kind: kind), at: openEnd(state))
    state.nextItemId += 1
  }

  private static func moveToEnd(_ itemId: Int, in state: inout ChatState) {
    guard let index = state.items.firstIndex(where: { $0.id == itemId }) else { return }
    state.items.append(state.items.remove(at: index))
  }

  /// A queued message that starts joins the transcript below what came before it, ahead of the
  /// messages still waiting.
  private static func unqueue(_ itemId: Int, in state: inout ChatState) {
    state.queuedItemIds.removeAll { $0 == itemId }
    guard let index = state.items.firstIndex(where: { $0.id == itemId }) else { return }
    let item = state.items.remove(at: index)
    state.items.insert(item, at: openEnd(state))
  }

  private static func apply(_ message: ACPInbound, to state: inout ChatState) {
    switch message {
    case let .response(responseId, result):
      if state.steerItemIds[responseId] != nil {
        if result.steerDelivered {
          state.steerItemIds[responseId] = nil
        } else {
          dropSteer(responseId, in: &state)
        }
        return
      }
      if let id = result.sessionId {
        state.sessionId = id
        endSession(in: &state)
      }
      if let load = result.loadSession { state.loadSession = load }
      if let options = result.configOptions { setConfigOptions(options, in: &state) }
      if let reason = result.stopReason {
        let finished = finishPrompt(responseId, in: &state)
        state.lastStopReason = reason
        if let finished { markEnd(of: finished, reason: reason, in: &state) }
        endPendingQuestions(in: &state)
      }
    case let .errorResponse(id, code, text):
      // The sender keeps an unaccepted steer queued or sends it as a prompt; it is no error row.
      if let id, state.steerItemIds[id] != nil {
        dropSteer(id, in: &state)
        return
      }
      // A failed session/load is the session answer too: what follows is live, not history.
      if let id, !state.inFlight.contains(where: { $0.requestId == id }) { state.loading = false }
      if let id, state.silentRequestIds.contains(id) { return }
      if let id { finishPrompt(id, in: &state) } else { state.turn = state.inFlight.isEmpty ? .idle : .working }
      if ChatAuthError.matches(code: code, message: text) {
        markSignedOut(in: &state)
      } else {
        append(.error(text.isEmpty ? "Agent error \(code)" : text), to: &state)
      }
      endPendingQuestions(in: &state)
    case let .permissionRequest(id, request):
      startQueued(in: &state)
      mergeTool(request.tool, creating: false, into: &state)
      append(
        .permission(ChatPermission(
          requestId: id,
          toolCallId: request.tool.id,
          title: request.tool.title ?? "Permission requested",
          kind: request.tool.kind ?? .other,
          diff: request.tool.diff,
          text: request.tool.text,
          options: request.options,
          resolvedOptionId: nil)),
        to: &state)
      if let optionId = state.hostAnswers[id] { resolve(id, optionId, in: &state) }
    case let .elicitation(id, request):
      startQueued(in: &state)
      if let toolId = request.toolCallId { state.questionToolIds.insert(toolId) }
      append(
        .question(ChatQuestion(
          requestId: id, toolCallId: request.toolCallId, message: request.message, fields: request.fields)),
        to: &state)
      if let value = state.hostAnswers[id] { resolveQuestion(id, hostValue: value, in: &state) }
    case let .update(update):
      apply(update, to: &state)
    case let .scopedUpdate(update, sessionId):
      applyScoped(update, sessionId: sessionId, to: &state)
    case let .authStatus(signedIn):
      startQueued(in: &state)
      if signedIn {
        state.items.removeAll { $0.kind == .signedOut }
      } else {
        markSignedOut(in: &state)
      }
    // Translated by the transcript builder, which knows which client this is.
    case .clientEcho, .unknown:
      break
    }
  }

  private static func apply(_ update: ACPUpdate, to state: inout ChatState) {
    switch update {
    case let .agentMessage(text, messageId):
      startQueued(in: &state)
      startAgentTurn(in: &state)
      if let last = lastOpen(state),
        case let .assistant(existing, existingId) = state.items[last].kind, existingId == messageId
      {
        state.items[last].kind = .assistant(text: existing + text, messageId: messageId)
      } else {
        append(.assistant(text: text, messageId: messageId), to: &state)
      }
    case let .agentImage(ref, messageId):
      startQueued(in: &state)
      if let last = lastOpen(state),
        case let .images(existing, existingId) = state.items[last].kind, existingId == messageId
      {
        state.items[last].kind = .images(existing + [ref], messageId: messageId)
      } else {
        append(.images([ref], messageId: messageId), to: &state)
      }
    case let .agentThought(text):
      startQueued(in: &state)
      startAgentTurn(in: &state)
      if let last = lastOpen(state), case let .thought(existing) = state.items[last].kind {
        state.items[last].kind = .thought(text: existing + text)
      } else {
        append(.thought(text: text), to: &state)
      }
    case let .subagentMessage(text, messageId, parentId):
      appendLog(.message(text: text, messageId: messageId), toLaunch: launchIndex(for: parentId, in: state), in: &state)
    case let .subagentThought(text, parentId):
      appendLog(.thought(text: text), toLaunch: launchIndex(for: parentId, in: state), in: &state)
    case let .subagentSpawned(sessionId, name, task, spawnState):
      startQueued(in: &state)
      startAgentTurn(in: &state)
      spawnSubagent(sessionId: sessionId, name: name, task: task, state: spawnState, in: &state)
    case let .subagentState(sessionId, reported):
      setSubagentState(sessionId: sessionId, state: reported, in: &state)
    case let .userMessage(text, messageId):
      if let first = state.queuedItemIds.first {
        unqueue(first, in: &state)
        state.startPending = false
        if let index = state.items.firstIndex(where: { $0.id == first }),
          case let .user(echoed, _, _, _) = state.items[index].kind, echoed == text
        {
          return
        }
      }
      if let last = lastOpen(state), case let .user(existing, count, offset, refs) = state.items[last].kind,
        messageId == nil || state.lastUserMessageId == nil || messageId == state.lastUserMessageId
      {
        state.items[last].kind = .user(text: existing + text, imageCount: count, offset: offset, images: refs)
      } else {
        append(.user(text: text, offset: 0), to: &state)
      }
      state.lastUserMessageId = messageId
    case let .toolCall(fields):
      startQueued(in: &state)
      applyCard(fields, in: &state)
      if fields.toolName == ChatQuestion.toolName { state.questionToolIds.insert(fields.id) }
      if state.questionToolIds.contains(fields.id) { return }
      startAgentTurn(in: &state)
      mergeTool(fields, creating: true, into: &state)
    case let .toolCallUpdate(fields):
      startQueued(in: &state)
      applyCard(fields, in: &state)
      if fields.toolName == ChatQuestion.toolName { state.questionToolIds.insert(fields.id) }
      if state.questionToolIds.contains(fields.id) { return }
      mergeTool(fields, creating: true, into: &state)
    case let .notice(severity, title, detail):
      append(
        .agentNotice(ChatAgentNotice(
          severity: severity.flatMap(ChatAgentNotice.Severity.init(rawValue:)), title: title, detail: detail)),
        to: &state)
    case let .compactionUpdate(id, status, summary, error):
      let mapped: ChatCompaction.Status
      switch status {
      case "in_progress": mapped = .inProgress
      case "completed": mapped = .completed
      case "failed": mapped = .failed
      case "cancelled": mapped = .cancelled
      default: return
      }
      updateCompaction(id, in: &state) { compaction in
        compaction.status = mapped
        if let summary, !summary.isEmpty { compaction.summary = summary }
        if let error { compaction.error = error }
      }
    case let .compactionSummaryChunk(id, text):
      updateCompaction(id, in: &state) { $0.summary = ($0.summary ?? "") + text }
    case let .plan(entries):
      startQueued(in: &state)
      var replaced = false
      for index in state.items.indices.prefix(openEnd(state)).reversed() {
        if case .user = state.items[index].kind { break }
        if case .plan = state.items[index].kind {
          state.items[index].kind = .plan(entries)
          replaced = true
          break
        }
      }
      if !replaced { append(.plan(entries), to: &state) }
    case let .currentMode(mode):
      state.modeId = mode
      if let index = state.configOptions.firstIndex(where: { $0.id == "mode" }) {
        state.configOptions[index].currentValue = mode
      }
    case let .configOptions(options):
      setConfigOptions(options, in: &state)
    case let .commands(commands):
      state.commands = commands
    case let .sessionInfo(title):
      if let title { state.title = title }
    case let .usage(used, size, cost, modelId):
      state.contextUsed = used
      state.contextSize = size
      if let cost {
        state.cost = cost
        if state.agentStarted, state.inFlight.isEmpty {
          state.agentStarted = false
          state.turn = .idle
        }
      }
      if let modelId { state.modelId = modelId }
    case .unknown:
      break
    }
  }

  private static func applyCard(_ fields: ACPToolFields, in state: inout ChatState) {
    if fields.cardPublisher { state.cardToolIds.insert(fields.id) }
    if let card = fields.card, state.cardToolIds.contains(fields.id) { updateCard(card, in: &state) }
  }

  private static func updateCard(_ card: ChatCard, in state: inout ChatState) {
    if let index = state.items.firstIndex(where: { if case let .card(old) = $0.kind { return old.id == card.id }; return false }) {
      if case let .card(old) = state.items[index].kind, card.revision > old.revision { state.items[index].kind = .card(card) }
    } else {
      append(.card(card), to: &state)
    }
  }

  /// Output with no prompt in flight is the agent's own turn, such as the one a finished background command starts.
  private static func startAgentTurn(in state: inout ChatState) {
    guard state.inFlight.isEmpty, !state.loading, state.turn == .idle else { return }
    state.agentStarted = true
    state.turn = .working
  }

  /// A `session/new` or `session/load` answer: nothing of an earlier conversation still runs.
  private static func endSession(in state: inout ChatState) {
    state.loading = false
    state.agentStarted = false
    if state.inFlight.isEmpty { state.turn = .idle }
    func end(_ call: inout ChatToolCall) {
      if call.isBackgroundRunning { call.terminalEnded = true }
    }
    for index in state.items.indices {
      guard case var .tool(call) = state.items[index].kind else { continue }
      end(&call)
      for child in call.children.indices { end(&call.children[child]) }
      state.items[index].kind = .tool(call)
    }
  }

  private static func updateCompaction(_ id: String, in state: inout ChatState, _ change: (inout ChatCompaction) -> Void) {
    for index in state.items.indices.reversed() {
      if case var .compaction(compaction) = state.items[index].kind, compaction.id == id {
        change(&compaction)
        state.items[index].kind = .compaction(compaction)
        return
      }
    }
    var compaction = ChatCompaction(id: id, status: .inProgress)
    change(&compaction)
    append(.compaction(compaction), to: &state)
  }

  private static func markSignedOut(in state: inout ChatState) {
    if let last = lastOpen(state), case .signedOut = state.items[last].kind { return }
    append(.signedOut, to: &state)
  }

  /// Agent output after a prompt ended is what tells the next waiting message has begun.
  private static func startQueued(in state: inout ChatState) {
    guard state.startPending, let first = state.queuedItemIds.first else { return }
    unqueue(first, in: &state)
    state.startPending = false
  }

  private struct FinishedPrompt {
    var itemId: Int
  }

  /// Takes the prompt a response answers out of the in-flight list; the turn stays working until the last one is answered.
  @discardableResult
  private static func finishPrompt(_ id: ACPID, in state: inout ChatState) -> FinishedPrompt? {
    let index = state.inFlight.firstIndex { $0.requestId == id } ?? state.inFlight.firstIndex { $0.requestId == nil }
    var finished: FinishedPrompt?
    if let index {
      let prompt = state.inFlight.remove(at: index)
      if state.queuedItemIds.contains(prompt.itemId) { unqueue(prompt.itemId, in: &state) }
      finished = FinishedPrompt(itemId: prompt.itemId)
      state.startPending = !state.queuedItemIds.isEmpty
    }
    state.turn = state.inFlight.isEmpty ? .idle : .working
    return finished
  }

  /// `/clear` and `/compact` end silently; a rule marks where the agent's context changed.
  private static func markEnd(of prompt: FinishedPrompt, reason: String, in state: inout ChatState) {
    guard reason == "end_turn", let start = state.items.firstIndex(where: { $0.id == prompt.itemId }),
      case let .user(text, _, _, _) = state.items[start].kind
    else { return }
    let label: String
    switch text.trimmingCharacters(in: .whitespacesAndNewlines) {
    case "/clear": label = "Context cleared"
    case "/compact":
      let compacted = state.items[(start + 1)...].contains {
        if case .compaction = $0.kind { return true }
        return false
      }
      guard !compacted else { return }
      let announced = state.items[(start + 1)...].contains {
        if case let .assistant(reply, _) = $0.kind { return reply.lowercased().contains("compact") }
        return false
      }
      guard !announced else { return }
      label = "Context compacted"
    default: return
    }
    let later = state.items.indices.first { index in
      index > start && state.inFlight.contains { $0.itemId == state.items[index].id }
    }
    let item = ChatItem(id: state.nextItemId, kind: .divider(label))
    state.nextItemId += 1
    state.items.insert(item, at: later ?? state.items.endIndex)
  }

  private static func setConfigOptions(_ options: [ACPConfigOption], in state: inout ChatState) {
    state.configOptions = options
    if let mode = options.first(where: { $0.id == "mode" }) { state.modeId = mode.currentValue }
  }

  private static func dropSteer(_ requestId: ACPID, in state: inout ChatState) {
    guard let itemId = state.steerItemIds.removeValue(forKey: requestId) else { return }
    state.items.removeAll { $0.id == itemId }
  }

  /// A top-level call of this turn that stops running, with none of the turn's others still running.
  private static func noteToolEnd(at index: Int, wasRunning: Bool, in state: inout ChatState) {
    guard wasRunning, !state.loading, state.turn == .working,
      case let .tool(call) = state.items[index].kind, !call.isRunning
    else { return }
    // The running prompt's row; a steered row inside the turn is no start of one.
    let turnStart = state.inFlight.first.flatMap { prompt in state.items.firstIndex { $0.id == prompt.itemId } }
      ?? (state.items[..<index].lastIndex { if case .user = $0.kind { return true }; return false }) ?? -1
    let othersRunning = state.items[(turnStart + 1)..<openEnd(state)].contains {
      if case let .tool(other) = $0.kind { return other.isRunning }
      return false
    }
    if !othersRunning { state.toolBoundaries += 1 }
  }

  private static func mergeTool(_ fields: ACPToolFields, creating: Bool, into state: inout ChatState) {
    for index in state.items.indices.reversed() {
      guard case var .tool(call) = state.items[index].kind else { continue }
      if call.id == fields.id {
        let wasRunning = call.isRunning
        call.merge(fields)
        state.items[index].kind = .tool(call)
        noteToolEnd(at: index, wasRunning: wasRunning, in: &state)
        if let launched = fields.launchedSessionId { adoptOrphans(of: launched, in: &state) }
        return
      }
      if let child = call.children.firstIndex(where: { $0.id == fields.id }) {
        call.children[child].merge(fields)
        state.items[index].kind = .tool(call)
        if let launched = fields.launchedSessionId { adoptOrphans(of: launched, in: &state) }
        return
      }
    }
    guard creating else { return }
    if let parentId = fields.parentId, let index = launchIndex(for: parentId, in: state) {
      nest(ChatToolCall(fields), under: index, in: &state)
    } else if let session = fields.childSessionId, let index = launchIndex(forChildSession: session, in: state) {
      nest(ChatToolCall(fields), under: index, in: &state)
    } else if let parentSession = fields.childParentSessionId,
      let index = launchIndex(forChildSession: parentSession, in: state)
    {
      nest(ChatToolCall(fields), under: index, in: &state)
    } else {
      append(.tool(ChatToolCall(fields)), to: &state)
    }
    if let launched = fields.launchedSessionId { adoptOrphans(of: launched, in: &state) }
  }

  private static func nest(_ child: ChatToolCall, under index: Int, in state: inout ChatState) {
    guard case var .tool(call) = state.items[index].kind else { return }
    call.children.append(child)
    call.appendLog(.tool(id: child.id))
    state.items[index].kind = .tool(call)
  }

  /// A subagent's prose without a known launch row is dropped: it never reads as the main agent's.
  private static func appendLog(_ entry: ChatSubagentEntry, toLaunch index: Int?, in state: inout ChatState) {
    guard let index, case .tool = state.items[index].kind else { return }
    let row = state.items[index].id
    startQueued(in: &state)
    startAgentTurn(in: &state)
    guard let at = state.items.firstIndex(where: { $0.id == row }), case var .tool(call) = state.items[at].kind else { return }
    call.appendLog(entry)
    state.items[at].kind = .tool(call)
  }

  /// OpenCode names a child session instead of a parent call; the task that launched it carries that
  /// session in its rawOutput metadata. A child of a child resolves to the same top-level row, as a
  /// Claude nested launch does.
  private static func launchIndex(forChildSession id: String, in state: ChatState) -> Int? {
    state.items.indices.reversed().first { index in
      guard case let .tool(call) = state.items[index].kind else { return false }
      return call.launchedSessionId == id || call.children.contains { $0.launchedSessionId == id }
    }
  }

  /// A child can arrive before the launcher's metadata names its session; when the launcher catches
  /// up, its children move under it.
  private static func adoptOrphans(of sessionId: String, in state: inout ChatState) {
    var kept: [ChatItem] = []
    var orphans: [ChatToolCall] = []
    for item in state.items {
      if case let .tool(call) = item.kind, call.launchedSessionId != sessionId, call.childSessionId == sessionId {
        orphans.append(call)
      } else {
        kept.append(item)
      }
    }
    guard !orphans.isEmpty else { return }
    for index in kept.indices {
      guard case var .tool(call) = kept[index].kind else { continue }
      guard call.launchedSessionId == sessionId || call.children.contains(where: { $0.launchedSessionId == sessionId })
      else { continue }
      for orphan in orphans where !call.children.contains(where: { $0.id == orphan.id }) {
        call.children.append(orphan)
        call.appendLog(.tool(id: orphan.id))
      }
      kept[index].kind = .tool(call)
      state.items = kept
      return
    }
  }

  /// A native subagent (Codex's ACP subagent RFD): one row the child session's updates nest under.
  private static func spawnSubagent(
    sessionId: String, name: String?, task: String?, state: String?, in chat: inout ChatState
  ) {
    let status = subagentStatus(state ?? "running")
    if let index = launchIndex(forChildSession: sessionId, in: chat),
      case var .tool(call) = chat.items[index].kind
    {
      call.status = status
      chat.items[index].kind = .tool(call)
      return
    }
    var fields = ACPToolFields(id: "subagent:\(sessionId)")
    fields.title = name ?? "Subagent"
    fields.kind = .other
    fields.status = status
    fields.launchedSessionId = sessionId
    var input = ["description": name ?? "Subagent"]
    if let task, !task.isEmpty { input["prompt"] = task }
    fields.input = input
    append(.tool(ChatToolCall(fields)), to: &chat)
  }

  private static func setSubagentState(sessionId: String, state: String, in chat: inout ChatState) {
    guard let index = launchIndex(forChildSession: sessionId, in: chat),
      case var .tool(call) = chat.items[index].kind
    else { return }
    call.status = subagentStatus(state)
    chat.items[index].kind = .tool(call)
  }

  private static func subagentStatus(_ state: String) -> ACPToolStatus {
    switch state.lowercased() {
    case "completed", "done", "succeeded", "finished": .completed
    case "failed", "error", "cancelled", "canceled", "interrupted", "stopped", "timeout", "timed_out":
      .failed
    default: .inProgress
    }
  }

  /// An update that names its session. A session the chat knows nothing about is the chat itself
  /// (a load replay against a new id); a spawned child's tools and narration go to its row.
  private static func applyScoped(_ update: ACPUpdate, sessionId: String, to chat: inout ChatState) {
    switch update {
    case .subagentSpawned, .subagentState:
      apply(update, to: &chat)
    default:
      guard let launch = launchIndex(forChildSession: sessionId, in: chat) else {
        apply(update, to: &chat)
        return
      }
      switch update {
      case let .agentMessage(text, messageId):
        appendLog(.message(text: text, messageId: messageId), toLaunch: launch, in: &chat)
      case let .agentThought(text):
        appendLog(.thought(text: text), toLaunch: launch, in: &chat)
      case let .toolCall(fields), let .toolCallUpdate(fields):
        var scoped = fields
        scoped.childSessionId = sessionId
        startQueued(in: &chat)
        startAgentTurn(in: &chat)
        mergeTool(scoped, creating: true, into: &chat)
      default:
        break
      }
    }
  }

  /// The top-level row a child belongs under; a subagent launched by a subagent shares its parent's list.
  private static func launchIndex(for parentId: String, in state: ChatState) -> Int? {
    state.items.indices.reversed().first { index in
      guard case let .tool(call) = state.items[index].kind else { return false }
      return call.id == parentId || call.children.contains { $0.id == parentId }
    }
  }

  private static func setQuestion(_ requestId: ACPID, in state: inout ChatState, _ change: (inout ChatQuestion) -> Bool) {
    for index in state.items.indices.reversed() {
      if case var .question(question) = state.items[index].kind, question.requestId == requestId {
        guard change(&question) else { return }
        state.items[index].kind = .question(question)
        return
      }
    }
  }

  private static func resolveQuestion(_ requestId: ACPID, _ resolution: ChatQuestion.State, in state: inout ChatState) {
    setQuestion(requestId, in: &state) { question in
      guard question.isPending else { return false }
      question.state = resolution
      return true
    }
  }

  private static func resolveQuestion(_ requestId: ACPID, hostValue: String, in state: inout ChatState) {
    setQuestion(requestId, in: &state) { question in
      guard question.isPending else { return false }
      question.state = question.hostState(hostValue)
      return true
    }
  }

  private static func reopenQuestion(_ requestId: ACPID, _ resolution: ChatQuestion.State, in state: inout ChatState) {
    setQuestion(requestId, in: &state) { question in
      guard question.state == resolution else { return false }
      question.state = .pending
      return true
    }
  }

  /// A finished turn leaves nothing to answer: the agent has stopped waiting, as the holder sees it.
  private static func endPendingQuestions(in state: inout ChatState) {
    for index in state.items.indices {
      if case var .question(question) = state.items[index].kind, question.isPending {
        question.state = .cancelled
        state.items[index].kind = .question(question)
      }
    }
  }

  private static func reopen(_ requestId: ACPID, _ optionId: String, in state: inout ChatState) {
    for index in state.items.indices.reversed() {
      if case var .permission(permission) = state.items[index].kind,
        permission.requestId == requestId, permission.resolvedOptionId == optionId
      {
        permission.resolvedOptionId = nil
        state.items[index].kind = .permission(permission)
        return
      }
    }
  }

  private static func resolve(_ requestId: ACPID, _ optionId: String, in state: inout ChatState) {
    for index in state.items.indices.reversed() {
      if case var .permission(permission) = state.items[index].kind,
        permission.requestId == requestId, permission.resolvedOptionId == nil
      {
        permission.resolvedOptionId = optionId
        state.items[index].kind = .permission(permission)
        return
      }
    }
  }
}
