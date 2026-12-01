import Foundation

/// One chat as the terminal screen's drawer lists it.
struct DrawerChatRow: Equatable, Identifiable {
  var name: String
  var title: String
  var subtitle: String
  var state: DrawerChatState
  var cwd: String
  var multiClient = false
  var replayEnd = false
  var pinned = false
  var archived = false
  var projectRoot: String?
  var customTitle: String?
  var parent: ChatParent?
  /// The resolved agent's key; nil for an agent this app does not know.
  var agentKey: String? = ChatAgents.claude.key

  var agent: ChatAgentProfile? { ChatAgents.profile(forKey: agentKey) }
  /// Only a chat that is not Claude's names its agent: Claude rows look as they always did.
  var agentLabel: String? { agentKey == ChatAgents.claude.key ? nil : ChatAgents.label(of: agent) }

  var id: String { name }
  var isRunning: Bool { state != .ended }
  var stateLabel: String { state.label }

  func route(journal: ChatJournal) -> ChatRoute {
    var route = ChatRoute(existing: name, cwd: cwd, journal: journal, multiClient: multiClient, agentKey: agentKey)
    route.replayEnd = replayEnd
    route.parent = parent
    route.customTitle = customTitle
    return route
  }
}

enum DrawerChatRows {
  /// The host's title, else the stored agent title, else the folder name. The subtitle is the folder,
  /// or the path above it when the folder is already the title.
  /// `agents` holds the keys this device recorded for the chats it started; the host's spawn command covers the rest.
  /// A chat of a retired agent (see `ChatAgents.isRetired`) is left out.
  static func rows(chats: [ACPChatSummary], titles: [String: String], agents: [String: String] = [:]) -> [DrawerChatRow] {
    chats.filter { !ChatAgents.isRetired(localKey: agents[$0.name], statusSpawn: $0.spawn) }.map { chat in
      let agentKey = ChatAgents.resolve(localKey: agents[chat.name], statusSpawn: chat.spawn)?.key
      let folder = ChatFormat.folderName(chat.cwd)
      let stored = titles[chat.name].flatMap { $0.isEmpty ? nil : $0 }
      let title = chat.customTitle ?? chat.hostTitle ?? stored ?? folder
      let subtitle = title == folder ? (ChatFormat.parentPath(chat.cwd).map(DrawerLayout.homeRelative) ?? chat.cwd) : folder
      return DrawerChatRow(
        name: chat.name, title: title, subtitle: subtitle, state: DrawerChatState(chat), cwd: chat.cwd,
        multiClient: chat.multiClient, replayEnd: chat.replayEnd, pinned: chat.pinned, archived: chat.archived, projectRoot: chat.projectRoot, customTitle: chat.customTitle, parent: chat.parent,
        agentKey: agentKey)
    }
  }
}

extension DrawerChatRows {
  /// A chat other than the open one is waiting on an answer; the drawer button says so because its
  /// banner would sit in the terminal stack, out of sight behind the open chat.
  static func othersWaiting(chats: [ACPChatSummary], open: String?) -> Bool {
    chats.contains { $0.isRunning && $0.hasStatus && $0.turn == .waiting && $0.name != open }
  }
}

/// What the terminal screen's main area shows: the terminal, or one chat swapped in over it.
struct DrawerContent: Equatable {
  private(set) var chat: ChatRoute?
  /// Counts chats started here: a restarted chat keeps its name, and its view must still be rebuilt.
  private(set) var fresh = 0

  var showsChat: Bool { chat != nil }
  var viewID: String { "\(chat?.name ?? "")#\(fresh)" }

  func isSelected(chat name: String) -> Bool { chat?.name == name }

  mutating func open(_ route: ChatRoute) {
    if route.startedHere { fresh += 1 }
    chat = route
  }
  mutating func showTerminal() { chat = nil }

  mutating func chatKilled(_ name: String) {
    if chat?.name == name { chat = nil }
  }
}

extension ChatRoute {
  /// A chat a push or link names. The folder only matters to a chat that has to be spawned,
  /// which one this phone has no session for never is: that one is joined or read.
  static func opening(
    name: String, chats: [ACPChatSummary], journal: ChatJournal, localAgent: String? = nil
  ) -> ChatRoute {
    let chat = chats.first { $0.name == name }
    var route = ChatRoute(
      existing: name, cwd: chat?.cwd ?? "", journal: journal, multiClient: chat?.multiClient ?? false,
      agentKey: ChatAgents.resolve(localKey: localAgent, statusSpawn: chat?.spawn)?.key)
    route.parent = chat?.parent
    route.customTitle = chat?.customTitle
    return route
  }

  /// A fresh chat in `cwdText`; `~` needs the host's home, so a host that cannot report it gives nil.
  static func fresh(cwdText: String, exec: (String) async throws -> String) async -> ChatRoute? {
    var home = ""
    if ACPCwd.needsHome(cwdText) {
      guard let found = try? await exec(ACPHostCommand.home), found.hasPrefix("/") else { return nil }
      home = found.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    return ChatRoute(name: newName(), cwd: ACPCwd.expand(cwdText, home: home), readOnly: false)
  }
}
