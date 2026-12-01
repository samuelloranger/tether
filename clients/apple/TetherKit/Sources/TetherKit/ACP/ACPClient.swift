import Foundation

enum ACPClientError: Error, Equatable {
  case connectionLost
  case noSession
  case agent(code: Int, message: String)
}

extension ACPClientError: LocalizedError {
  var errorDescription: String? {
    switch self {
    case .connectionLost: "The connection to the agent was lost."
    case .noSession: "The agent stopped before the chat started."
    case let .agent(code, message): message.isEmpty ? "The agent reported an error (code \(code))." : message
    }
  }

  /// What a failed dial or start shows: an agent that ended is not a reachability problem.
  /// `started` is true once the agent's stream was open: a close then means the agent stopped.
  static func hostFailureText(_ error: Error, started: Bool = false) -> String {
    switch error as? ACPClientError {
    case .noSession?, .agent?: return error.localizedDescription
    case .connectionLost? where started: return ACPClientError.noSession.localizedDescription
    default: break
    }
    return "Couldn't reach the host: \(error.localizedDescription)"
  }
}

/// Drives one ACP stream. On a resume the holder replays its whole log, and that replay flows
/// through the same read loop as live traffic; only responses to requests this client is waiting
/// on complete anything, so replayed old responses just feed the transcript.
actor ACPClient {
  private struct Pending {
    var continuation: CheckedContinuation<ACPResult, Error>?
  }

  private let stream: any TerminalByteStream
  private let store: any ChatJournalStore
  private var journal: ChatJournal
  private var builder: ChatTranscriptBuilder
  private var pending: [ACPID: Pending] = [:]
  private var readTask: Task<Void, Never>?
  private var ended = false
  private var stopped = false
  private var subscribers: [UUID: AsyncStream<ChatState>.Continuation] = [:]
  private let snapshotStore: (any ChatSnapshotStore)?
  private let images: ChatImageStore?
  /// Advertise the ACP subagent RFD in `initialize`. Codex uses it when the client asks; Claude
  /// keeps its `_meta.claudeCode` path, so this stays off unless the chat's agent needs it.
  private let subagents: Bool
  private let mcpServers: [ChatMCPServer]
  private var snapshotIdentity: Int?
  private let snapshotInterval: Duration
  private var lastSnapshot: ContinuousClock.Instant?
  private var wasWorking = false
  private var feedFailed = false
  /// Joined a chat another client started: the session id comes from the log.
  private var joining = false
  private var branchSeedSending = false

  /// `resume` must already be checked against the journal with `ChatSnapshot.isConsistent`; the
  /// stream is then expected to start at its offset.
  init(
    stream: any TerminalByteStream, store: any ChatJournalStore = InMemoryChatJournalStore(),
    resume: ChatSnapshot? = nil, snapshots: (any ChatSnapshotStore)? = nil, snapshotInterval: Duration = .seconds(3),
    images: ChatImageStore? = nil, subagents: Bool = false, mcpServers: [ChatMCPServer] = []
  ) {
    self.mcpServers = mcpServers
    self.images = images
    self.subagents = subagents
    self.stream = stream
    self.store = store
    self.snapshotStore = snapshots
    self.snapshotIdentity = resume?.identity
    self.snapshotInterval = snapshotInterval
    let journal = store.load()
    self.journal = journal
    if let resume {
      self.builder = ChatTranscriptBuilder(journal: journal, resuming: resume, images: images)
    } else {
      self.builder = ChatTranscriptBuilder(journal: journal, images: images)
    }
  }

  var state: ChatState { builder.state }
  var sessionId: String? { journal.sessionId }
  var receivedBytes: Int { builder.receivedBytes }
  var replayProgress: ChatReplayProgress { builder.replayProgress }
  /// True when the agent's output could not be decoded; a resumed client then replays from zero.
  var failedDecoding: Bool { feedFailed }

  /// Current snapshot first, then one per change.
  func updates() -> AsyncStream<ChatState> {
    let id = UUID()
    let (stream, continuation) = AsyncStream.makeStream(of: ChatState.self, bufferingPolicy: .bufferingNewest(1))
    continuation.yield(builder.state)
    subscribers[id] = continuation
    continuation.onTermination = { [weak self] _ in
      Task { await self?.removeSubscriber(id) }
    }
    return stream
  }

  private func removeSubscriber(_ id: UUID) { subscribers[id] = nil }

  /// Starts reading. With a persisted session id the handshake is skipped entirely, unless `resuming`
  /// an ended chat whose agent the host just restarted: then `session/resume` reattaches it without a
  /// replay. Otherwise runs `initialize` and `session/new`, `session/fork` for a branch, or
  /// `session/load` when continuing an earlier conversation.
  /// Returns true when this call created or loaded the session; a fork keeps the source's options.
  @discardableResult
  func start(cwd: String, loadSessionId: String? = nil, resuming: Bool = false) async throws -> Bool {
    startReading()
    if resuming, let id = journal.sessionId {
      _ = try await initialize()
      _ = try await request("session/resume", sessionParams(cwd: cwd, ["sessionId": id]))
      return false
    }
    guard journal.sessionId == nil else { return false }
    let capabilities = try await initialize().capabilities
    if let id = loadSessionId ?? journal.loadedSessionId {
      _ = try await loadSession(id, cwd: cwd)
      return true
    }
    if let fork = journal.fork, capabilities?.fork == true, (try? await forkSession(fork, cwd: cwd)) != nil { return false }
    _ = try await newSession(cwd: cwd)
    return true
  }

  func startReading() {
    guard readTask == nil else { return }
    readTask = Task { await self.readLoop() }
  }

  /// For a chat another client started on a holder that takes several: no handshake of its own,
  /// the session comes from the other client's `session/new` answer or prompts in the log.
  func startJoining() {
    joining = true
    startReading()
  }

  func initialize() async throws -> ACPResult {
    var capabilities: [String: Any] = [
      "fs": ["readTextFile": false, "writeTextFile": false], "terminal": false,
      // Without this the adapter leaves AskUserQuestion out; a chat started before it has none until recreated.
      "elicitation": ["form": [String: Any]()],
      "session": ["notices": [String: Any](), "compaction": [String: Any]()],
      "_meta": ["terminal_output": true],
    ]
    // The draft ACP subagent RFD needs both sides: without this codex-acp keeps a subagent to an
    // ordinary tool call and never streams the child session.
    if subagents { capabilities["subagents"] = [String: Any]() }
    let result = try await request(
      "initialize",
      [
        "protocolVersion": 1,
        "clientCapabilities": capabilities,
      ])
    if let found = result.capabilities, found != journal.capabilities {
      journal.capabilities = found
      store.save(journal)
    }
    return result
  }

  var capabilities: ACPAgentCapabilities? { journal.capabilities }

  /// MCP servers and extra folders go only to an agent that said it takes them.
  private func sessionParams(cwd: String, _ extra: [String: Any] = [:]) -> [String: Any] {
    let capabilities = journal.capabilities ?? ACPAgentCapabilities()
    var params: [String: Any] = ["cwd": cwd, "mcpServers": capabilities.mcpHttp ? mcpServers.map(\.json) : []]
    // Claude's adapter keeps a subagent's own prose to itself unless asked; other agents ignore it.
    var meta: [String: Any] = ["claudeCode": ["options": ["forwardSubagentText": true]]]
    if let own = extra["_meta"] as? [String: Any] { meta.merge(own) { $1 } }
    params["_meta"] = meta
    if capabilities.additionalDirectories, let extra = journal.extraDirectories, !extra.isEmpty {
      params["additionalDirectories"] = extra
    }
    return params.merging(extra.filter { $0.key != "_meta" }) { $1 }
  }

  /// The copy seed is dropped only once the agent answered: a refused fork falls back to it.
  @discardableResult
  func forkSession(_ fork: ChatForkSource, cwd: String) async throws -> String {
    let result = try await request("session/fork", sessionParams(cwd: cwd, fork.params), silent: true)
    guard let id = result.sessionId else { throw ACPClientError.noSession }
    journal.sessionId = id
    journal.branchSeed = nil
    store.save(journal)
    return id
  }

  @discardableResult
  func newSession(cwd: String) async throws -> String {
    let result = try await request("session/new", sessionParams(cwd: cwd))
    guard let id = result.sessionId else { throw ACPClientError.noSession }
    journal.sessionId = id
    store.save(journal)
    return id
  }

  /// The agent replays the conversation as `session/update` notifications before it answers, so
  /// the history arrives through the same read loop as live output.
  @discardableResult
  func loadSession(_ id: String, cwd: String) async throws -> String {
    journal.loadedSessionId = id
    store.save(journal)
    builder.apply(.loadRequested)
    publish()
    let result = try await request("session/load", sessionParams(cwd: cwd, ["sessionId": id]))
    let loaded = result.sessionId ?? id
    journal.sessionId = loaded
    store.save(journal)
    return loaded
  }

  /// The only writer of the draft: the actor owns the journal, so the model asks it instead of saving itself.
  func saveBranchDraft(_ text: String) {
    guard journal.branch != nil, journal.branchDraft != text,
      !journal.entries.contains(where: { $0.kind == .prompt })
    else { return }
    journal.branchDraft = text
    store.save(journal)
  }

  func prompt(text: String, images: [ChatImageAttachment] = []) async throws {
    guard let sessionId = journal.sessionId else { throw ACPClientError.noSession }
    guard !ended else { throw ACPClientError.connectionLost }
    guard !branchSeedSending else {
      throw ACPClientError.agent(code: -32001, message: "Wait for the first branch message to finish sending, then retry.")
    }
    let offset = builder.consumedOffset
    let count = images.count
    let refs = images.compactMap { self.images?.put($0) }
    let requestId = allocateId()
    let hasEarlierPrompt = builder.state.items.contains { if case .user = $0.kind { return true }; return false }
    let branchSeed = hasEarlierPrompt ? nil : journal.branchSeed
    branchSeedSending = branchSeed != nil
    defer { branchSeedSending = false }
    journal.entries.append(
      .init(kind: .prompt, offset: offset, text: text, requestId: requestId, imageCount: count, images: refs))
    builder.apply(.userPrompt(text: text, imageCount: count, atOffset: offset, requestId: requestId, images: refs))
    publish()
    store.save(journal)
    var blocks: [[String: Any]] = images.map { ["type": "image", "mimeType": $0.mimeType, "data": $0.data] }
    if let branchSeed, !branchSeed.isEmpty { blocks.append(["type": "text", "text": branchSeed, "_meta": ["tether/branchContext": true]]) }
    if !text.isEmpty { blocks.append(["type": "text", "text": text]) }
    do {
      try await send(method: "session/prompt", id: requestId, params: ["sessionId": sessionId, "prompt": blocks])
      if journal.branchSeed != nil || journal.branchDraft != nil {
        journal.branchSeed = nil
        journal.branchDraft = nil
        store.save(journal)
      }
    } catch {
      if let index = journal.entries.lastIndex(where: {
        $0.kind == .prompt && $0.requestId == requestId
      }) {
        journal.entries.remove(at: index)
      }
      if journal.branch != nil { journal.branchDraft = text }
      store.save(journal)
      builder.apply(.promptUndelivered(text: text, imageCount: count, atOffset: offset, requestId: requestId, images: refs))
      publish()
      throw error
    }
  }

  /// Sends a message into the running turn, or a turn the agent began for it. False when no turn was
  /// running any more: nothing went in and the caller sends it as a prompt. An agent without
  /// steering answers with an error.
  func steer(text: String, images: [ChatImageAttachment] = []) async throws -> Bool {
    guard let sessionId = journal.sessionId else { throw ACPClientError.noSession }
    guard !ended else { throw ACPClientError.connectionLost }
    let offset = builder.consumedOffset
    let count = images.count
    let refs = images.compactMap { self.images?.put($0) }
    let requestId = allocateId()
    journal.entries.append(
      .init(kind: .steer, offset: offset, text: text, requestId: requestId, imageCount: count, images: refs))
    builder.apply(.userSteered(text: text, imageCount: count, atOffset: offset, requestId: requestId, images: refs))
    publish()
    store.save(journal)
    var blocks: [[String: Any]] = images.map { ["type": "image", "mimeType": $0.mimeType, "data": $0.data] }
    if !text.isEmpty { blocks.append(["type": "text", "text": text]) }
    let params: [String: Any] = [
      "sessionId": sessionId, "prompt": blocks, "_meta": ["steering": ["idleBehavior": "promptRequired"]],
    ]
    do {
      return try await request("_session/steering", params, id: requestId).steerDelivered
    } catch {
      // The agent answered, so the log holds the outcome and the transcript already dropped the row.
      if case ACPClientError.agent = error { throw error }
      // Taken back so the caller can queue it again; one that did reach the agent then goes twice.
      journal.entries.removeAll { $0.kind == .steer && $0.requestId == requestId }
      store.save(journal)
      builder.apply(.steerUndelivered(requestId: requestId))
      publish()
      throw error
    }
  }

  /// Returns once the agent confirmed; the new value reaches `state` through the result's options.
  func setConfigOption(id: String, value: String) async throws {
    guard let sessionId = journal.sessionId else { throw ACPClientError.noSession }
    guard !ended else { throw ACPClientError.connectionLost }
    _ = try await request(
      "session/set_config_option", ["sessionId": sessionId, "configId": id, "value": value], silent: true)
  }

  /// Returns what was waiting when the cancel landed, read in the same step that withdraws it,
  /// for the caller to send again. Only a cancel that never reached the agent throws: an answer
  /// to a pending card that fails afterwards reopens that card instead.
  @discardableResult
  func cancel() async throws -> (text: String, images: Int) {
    guard let sessionId = journal.sessionId else { throw ACPClientError.noSession }
    try await write(["jsonrpc": "2.0", "method": "session/cancel", "params": ["sessionId": sessionId]])
    let waiting = builder.state.queuedResend
    journal.entries.append(.init(kind: .cancel, offset: builder.consumedOffset))
    builder.apply(.cancelRequested)
    publish()
    store.save(journal)
    for permission in builder.state.pendingPermissions {
      try? await respond(to: permission.requestId, outcome: ["outcome": "cancelled"], optionId: "cancelled")
    }
    for question in builder.state.pendingQuestions {
      try? await answerQuestion(requestId: question.requestId, action: .cancel)
    }
    return waiting
  }

  /// Journaled and shown before the write, and taken back if it fails, like a permission answer.
  /// `content` is only sent with an accept.
  func answerQuestion(
    requestId: ACPID, action: ChatQuestionAction, content: [String: ChatQuestionValue] = [:]
  ) async throws {
    guard builder.state.pendingQuestions.contains(where: { $0.requestId == requestId }) else { return }
    let sent = action == .accept ? content : [:]
    journal.entries.append(
      .init(kind: .questionAnswer, offset: builder.consumedOffset, requestId: requestId, optionId: action.rawValue,
        content: action == .accept ? sent : nil))
    builder.apply(.questionAnswered(requestId: requestId, action: action, content: sent))
    publish()
    store.save(journal)
    var result: [String: Any] = ["action": action.rawValue]
    if action == .accept { result["content"] = sent.mapValues(\.json) }
    do {
      try await write(["jsonrpc": "2.0", "id": requestId.json, "result": result])
    } catch {
      if let index = journal.entries.lastIndex(where: {
        $0.kind == .questionAnswer && $0.requestId == requestId && $0.optionId == action.rawValue
      }) {
        journal.entries.remove(at: index)
      }
      store.save(journal)
      builder.apply(.questionAnswerUndelivered(requestId: requestId, action: action, content: sent))
      publish()
      throw error
    }
  }

  func answerPermission(requestId: ACPID, optionId: String) async throws {
    guard builder.state.pendingPermissions.contains(where: { $0.requestId == requestId }) else { return }
    try await respond(
      to: requestId, outcome: ["outcome": "selected", "optionId": optionId], optionId: optionId)
  }

  /// Answers the host recorded for requests this client never answered. The journal keeps them
  /// so a replay from zero resolves the same cards.
  func adoptHostAnswers(_ answers: [ACPID: String]) {
    let known = journal.answeredRequestIds
    let fresh = answers.filter { !known.contains($0.key) }.sorted { "\($0.key)" < "\($1.key)" }
    guard !fresh.isEmpty else { return }
    for (id, optionId) in fresh {
      journal.entries.append(.init(kind: .hostAnswer, offset: 0, requestId: id, optionId: optionId))
      builder.apply(.hostAnswered(requestId: id, optionId: optionId))
    }
    store.save(journal)
    publish()
  }

  /// Snapshots are only written once the host session's identity is known. It can arrive after
  /// the whole log was read, when no further bytes would trigger a save, so save at once.
  func setSnapshotIdentity(_ identity: Int) {
    snapshotIdentity = identity
    saveSnapshot()
  }

  /// Writes the resume snapshot now. A state that lost its connection or failed is never saved:
  /// it holds events the log does not.
  func saveSnapshot() {
    guard let snapshotStore, let snapshotIdentity, builder.state.connection == .live, !feedFailed else { return }
    let consumed = builder.consumedOffset
    guard consumed > 0 else { return }
    lastSnapshot = .now
    snapshotStore.save(
      ChatSnapshot(identity: snapshotIdentity, offset: consumed, journal: journal, state: builder.state))
  }

  private func snapshotIfDue() {
    let working = builder.state.turn == .working
    let turnEnded = wasWorking && !working
    wasWorking = working
    if turnEnded || lastSnapshot.map({ ContinuousClock.now - $0 >= snapshotInterval }) ?? true { saveSnapshot() }
  }

  func stop() async {
    guard !stopped else { return }
    stopped = true
    if !ended { saveSnapshot() }
    readTask?.cancel()
    await stream.close()
  }

  /// The answer is journaled and shown before the write so a replay resolves the card, and taken
  /// back if the write fails: a card the agent never heard from must ask again.
  private func respond(to id: ACPID, outcome: [String: Any], optionId: String) async throws {
    journal.entries.append(.init(kind: .answer, offset: builder.consumedOffset, requestId: id, optionId: optionId))
    builder.apply(.permissionAnswered(requestId: id, optionId: optionId))
    publish()
    store.save(journal)
    do {
      try await write(["jsonrpc": "2.0", "id": id.json, "result": ["outcome": outcome]])
    } catch {
      if let index = journal.entries.lastIndex(where: {
        $0.kind == .answer && $0.requestId == id && $0.optionId == optionId
      }) {
        journal.entries.remove(at: index)
      }
      store.save(journal)
      builder.apply(.permissionAnswerUndelivered(requestId: id, optionId: optionId))
      publish()
      throw error
    }
  }

  /// A client named to a holder that takes several prefixes its ids with its name, so two clients
  /// writing to one agent never send the same id.
  private func allocateId() -> ACPID {
    let number = journal.nextRequestId
    let id = journal.clientId.map { ACPID.string("\($0)-\(number)") } ?? .int(number)
    journal.nextRequestId += 1
    store.save(journal)
    return id
  }

  private func request(
    _ method: String, _ params: [String: Any], silent: Bool = false, id: ACPID? = nil
  ) async throws -> ACPResult {
    let id = id ?? allocateId()
    if silent {
      journal.entries.append(.init(kind: .silentRequest, offset: builder.consumedOffset, requestId: id))
      builder.apply(.silentRequest(requestId: id))
      store.save(journal)
    }
    let data = try encode(["jsonrpc": "2.0", "id": id.json, "method": method, "params": params])
    return try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<ACPResult, Error>) in
      if ended {
        continuation.resume(throwing: ACPClientError.connectionLost)
        return
      }
      pending[id] = Pending(continuation: continuation)
      Task {
        do { try await self.stream.write(data) } catch { self.failPending(id, error) }
      }
    }
  }

  private func failPending(_ id: ACPID, _ error: Error) {
    pending.removeValue(forKey: id)?.continuation?.resume(throwing: error)
  }

  private func send(method: String, id: ACPID, params: [String: Any]) async throws {
    pending[id] = Pending(continuation: nil)
    do {
      try await write(["jsonrpc": "2.0", "id": id.json, "method": method, "params": params])
    } catch {
      pending[id] = nil
      throw error
    }
  }

  private func encode(_ message: [String: Any]) throws -> Data {
    var data = try JSONSerialization.data(withJSONObject: message, options: [.sortedKeys, .withoutEscapingSlashes])
    data.append(0x0A)
    return data
  }

  private func write(_ message: [String: Any]) async throws {
    try await stream.write(try encode(message))
  }

  private func publish() {
    for continuation in subscribers.values { continuation.yield(builder.state) }
  }

  private func readLoop() async {
    do {
      while let data = try await stream.read() {
        do {
          route(try builder.feed(data))
        } catch {
          feedFailed = true
          builder.apply(.failure("Agent output was not valid: \(error)"))
          finishLoop()
          await stream.close()
          return
        }
        publish()
        snapshotIfDue()
      }
    } catch {}
    saveSnapshot()
    builder.apply(.connectionLost)
    finishLoop()
  }

  private func route(_ messages: [ACPInbound]) {
    for message in messages {
      switch message {
      case let .response(id, result):
        if case let .int(number) = id, number >= journal.nextRequestId {
          journal.nextRequestId = number + 1
          store.save(journal)
        }
        adoptSession(result.sessionId)
        pending.removeValue(forKey: id)?.continuation?.resume(returning: result)
      case let .clientEcho(_, .prompt(_, _, _, sessionId)), let .clientEcho(_, .load(sessionId)):
        adoptSession(sessionId)
      case let .errorResponse(id?, code, text):
        pending.removeValue(forKey: id)?.continuation?.resume(
          throwing: ACPClientError.agent(code: code, message: text))
      default:
        break
      }
    }
  }

  private func adoptSession(_ id: String?) {
    guard joining, journal.sessionId == nil, let id else { return }
    journal.sessionId = id
    store.save(journal)
  }

  private func finishLoop() {
    ended = true
    publish()
    let waiting = pending
    pending = [:]
    for entry in waiting.values { entry.continuation?.resume(throwing: ACPClientError.connectionLost) }
    for continuation in subscribers.values { continuation.finish() }
    subscribers = [:]
  }
}
