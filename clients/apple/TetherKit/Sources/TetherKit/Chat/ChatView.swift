import PhotosUI
import SwiftUI
import UIKit

/// A document-style transcript: the agent's prose at full width, everything else quiet.
struct ChatView: View {
  @Bindable var model: ChatSessionModel

  @Environment(\.scenePhase) private var scenePhase
  @Environment(\.dismiss) private var dismiss
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  var focusComposer = false
  var startAtTop = false
  var initialDraft = ""
  var openControls = false
  /// Set when the chat sits inside the terminal screen: the header button then opens its drawer.
  var onSessions: (() -> Void)?
  /// Another session or chat is waiting on an answer; the drawer button carries a dot.
  var sessionsNeedYou = false
  /// Set when the chat sits inside the terminal screen: ends the chat and resumes its conversation
  /// (session id, folder) with Claude Code in a new terminal session; returns why it could not.
  var onContinueInTerminal: ((String, String) async -> String?)?
  /// Set when the chat sits inside the terminal screen: opens the Git screen on the chat's folder.
  var onShowGit: (() -> Void)?
  /// Uploads a picked file to the host and returns its remote path, nil when it failed.
  var onUpload: ((Data, String) async -> String?)?
  /// Where finished uploads wait for their chat to be on screen.
  var uploads: ChatUploadInbox?
  var onBranch: ((ChatBranchPoint, String, String) async -> String?)?
  var onOpenParent: ((ChatParent) -> Void)?
  var seedAttachments = false
  /// False for a chat kept connected behind another one: the model belongs to the screen's cache,
  /// not to this view, and disappearing is a switch, not an end.
  var leavesOnDisappear = true
  #if DEBUG
  var sendDraft: String?
  var probeLastRow = false
  @State private var lastRowVisible = false
  @State private var metricsText = ""
  #endif
  @FocusState private var composerFocused: Bool
  @State private var draft = ""
  @State private var expanded: Set<Int> = []
  @State private var userScrolledUp = false
  @State private var bottomEdge: CGFloat = 0
  @State private var viewportHeight: CGFloat = 0
  @State private var atBottom = true
  @State private var windowStart: Int?
  @State private var windowAnchor: Int?
  @State private var sendTick = 0
  @State private var scrolledUnder = false
  @State private var reviewing: ChatPermission?
  @State private var questionTyping = false
  @State private var showingControls = false
  @State private var workflowSheet: ChatWorkflowSelection?
  @State private var attachments = ChatAttachments()
  @State private var pickingPhotos = false
  @State private var pickedPhotos: [PhotosPickerItem] = []
  @State private var pickingFiles = false
  @State private var copiedFolder = false
  @State private var confirmingTerminal = false
  @State private var chipsHeight: CGFloat = 0
  @State private var branching: ChatBranchPoint?
  @State private var earlierBranchOpen = false
  @State private var cursor: Int?
  @State private var caretRequest: Int?
  /// Finished turns' step runs the reader opened; folded by default.
  @State private var openSteps: Set<Int> = []
  @State private var confirmingBypass: String?
  @State private var openSubagent: SubagentSelection?
  /// Rows above this id arrived while the chat was live and animate in; nil while it connects or replays.
  @State private var arrivalFloor: Int?

  private let bottomID = "chat-bottom"
  private static let bypass = "bypassPermissions"
  private static let space = "chat-scroll"

  var body: some View {
    scroller
    .environment(\.chatImages, model.imageLibrary)
    .environment(\.chatImageGallery, { [model] in ChatImageGallery.refs(model.state.items) })
    .environment(\.chatCardActions, ChatCardActions(enabled: model.canSend, pending: { model.cardActionPending($0) }, send: { model.sendCardAction($0, action: $1, container: $2) }))
    .environment(\.chatOpenSubagent, { openSubagent = SubagentSelection(id: $0) })
    .environment(\.chatArrivalFloor, arrivalFloor)
    .onChange(of: model.link.phase, initial: true) { _, phase in
      arrivalFloor = ChatArrivalRule.floor(phase: phase, lastID: model.state.items.last?.id)
    }
    // A finished turn's rows have arrived: folding and reopening them must not replay their entrance.
    // After a beat, so the turn's last row still gets its own.
    .task(id: model.state.turn) {
      guard model.state.turn == .idle, arrivalFloor != nil else { return }
      try? await Task.sleep(nanoseconds: 600_000_000)
      guard !Task.isCancelled else { return }
      arrivalFloor = ChatArrivalRule.floor(phase: model.link.phase, lastID: model.state.items.last?.id)
    }
    .onChange(of: atBottom) { _, near in windowFollowing(near) }
    #if DEBUG
    .coordinateSpace(name: "probe-viewport")
    #endif
    .background(TetherColors.background.ignoresSafeArea())
    .safeAreaInset(edge: .bottom, spacing: 0) {
      bottomBar.overlay(alignment: .top) {
        queuedChips.animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: queuedTexts.map(\.id))
      }
    }
    .navigationBarBackButtonHidden(true)
    #if DEBUG
    .overlay(alignment: .topTrailing) {
      if probeLastRow {
        Text("LAST ROW VISIBLE: \(lastRowVisible ? "yes" : "no")\n\(metricsText)")
          .font(.system(size: 13, weight: .bold, design: .monospaced))
          .foregroundStyle(.white).padding(6)
          .background(lastRowVisible ? Color.green : Color.red)
          .padding(.top, 4)
      }
    }
    #endif
    // A row of our own, not the navigation bar: the bar sizes items to their content and folds the
    // trailing ones into an overflow pill when the title is wide.
    .toolbar(.hidden, for: .navigationBar)
    .safeAreaInset(edge: .top, spacing: 0) {
      VStack(spacing: 0) {
        header
        let subagents = model.activeSubagents
        if !subagents.isEmpty {
          ChatSubagentStrip(calls: subagents) { openSubagent = SubagentSelection(id: $0) }
            .background(TetherColors.background)
            .transition(.opacity)
        }
      }
      .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: model.activeSubagents.map(\.id))
    }
    .task { await model.connect() }
    .task {
      if draft.isEmpty {
        draft = model.draft.isEmpty ? (initialDraft.isEmpty ? model.branchDraft : initialDraft) : model.draft
      }
      #if DEBUG
      if seedAttachments { attachments.seedPlaceholders() }
      #endif
      #if DEBUG
      if let fixture = ProcessInfo.processInfo.environment["TETHER_DEBUG_CHAT_FIXTURE"], fixture.hasPrefix("branch"), fixture != "branch-child" {
        try? await Task.sleep(nanoseconds: 1_200_000_000)
        let isUser: (ChatItem) -> Bool = { if case .user = $0.kind { return true }; return false }
        if let item = fixture == "branch-fork" ? model.state.items.last(where: isUser) : model.state.items.first(where: isUser) {
          branching = ChatBranching.point(
            items: model.state.items, at: item.id, inherited: model.branch?.earlier ?? "", sessionId: model.agentSessionId,
            canFork: model.canFork)
        }
      }
      #endif
      if openControls {
        try? await Task.sleep(nanoseconds: 900_000_000)
        showingControls = true
      }
      #if DEBUG
      if ChatFixture.openWorkflowSheet {
        for _ in 0..<100 where model.workflowTracker.runs.isEmpty { try? await Task.sleep(nanoseconds: 100_000_000) }
        workflowSheet = model.workflowTracker.runs.first.map { ChatWorkflowSelection(id: $0.toolCallId) }
      }
      if let id = ChatFixture.openSubagentChat {
        for _ in 0..<100 where model.subagentCall(id) == nil { try? await Task.sleep(nanoseconds: 100_000_000) }
        openSubagent = SubagentSelection(id: id)
      }
      if ChatFixture.planMode == "plan-sheet" {
        try? await Task.sleep(nanoseconds: 1_500_000_000)
        reviewing = model.state.pendingPermissions.first
      }
      #endif
    }
    .task {
      guard focusComposer else { return }
      try? await Task.sleep(nanoseconds: 700_000_000)
      composerFocused = true
      #if DEBUG
      guard let sendDraft else { return }
      try? await Task.sleep(nanoseconds: 4_000_000_000)
      draft = sendDraft
      try? await Task.sleep(nanoseconds: 1_000_000_000)
      sendMessage()
      #endif
    }
    .onChange(of: draft) { _, next in
      model.draft = next
      model.saveBranchDraft(next)
    }
    .onChange(of: scenePhase) { _, phase in
      switch phase {
      case .active: model.sceneBecameActive()
      case .background: model.sceneEnteredBackground()
      default: break
      }
    }
    .onDisappear { if leavesOnDisappear { model.leave() } }
    .sensoryFeedback(.impact(weight: .light), trigger: model.state.pendingPermissions.first?.requestId)
    .sensoryFeedback(.impact(weight: .light), trigger: model.state.pendingQuestions.first?.requestId)
    .sensoryFeedback(.impact(flexibility: .soft, intensity: 0.7), trigger: sendTick)
    .sheet(item: $branching) { point in
      ChatBranchSheet(point: point, sourceTitle: model.title) { title, prompt in
        await onBranch?(point, title, prompt) ?? "Open this chat from a connected machine to branch it."
      }
    }
    .sheet(isPresented: $showingControls) { ChatControlsSheet(model: model) }
    .confirmationDialog("Bypass permissions", isPresented: Binding(
      get: { confirmingBypass != nil }, set: { if !$0 { confirmingBypass = nil } }
    ), titleVisibility: .visible) {
      Button("Bypass permissions", role: .destructive) {
        if let option = confirmingBypass { model.setOption(id: option, value: Self.bypass) }
        confirmingBypass = nil
      }
      Button("Cancel", role: .cancel) { confirmingBypass = nil }
    } message: {
      Text("Bypass permissions: the agent runs every tool without asking.")
    }
    .sheet(item: $workflowSheet) { ChatWorkflowSheet(model: model, callId: $0.id) }
    .sheet(item: $openSubagent) { SubagentChatView(model: model, callId: $0.id) }
    .photosPicker(
      isPresented: $pickingPhotos, selection: $pickedPhotos, maxSelectionCount: max(1, attachments.room),
      matching: .images
    )
    .onChange(of: pickedPhotos) { _, picked in
      guard !picked.isEmpty else { return }
      for item in picked.prefix(attachments.room) {
        attachments.add { try? await item.loadTransferable(type: Data.self) }
      }
      pickedPhotos = []
    }
    .fileImporter(isPresented: $pickingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
      guard case let .success(urls) = result else { return }
      attach(files: urls)
    }
    .task(id: uploads?.pending[model.chatName]) { drainUploads() }
    .sheet(item: Binding(get: { reviewing }, set: { reviewing = $0 })) { permission in
      PermissionReviewSheet(permission: permission, cwd: model.cwd)
    }
  }

  @ViewBuilder private var scroller: some View {
    if #available(iOS 18.0, *) {
      #if DEBUG
      FollowingTranscript(atBottom: $atBottom, scrolledUnder: $scrolledUnder, anchorRequest: $windowAnchor, sendTick: sendTick, reduceMotion: reduceMotion, startAtTop: startAtTop, probe: probeLastRow ? { m in
        metricsText = "off \(Int(m.offset)) content \(Int(m.content)) view \(Int(m.container))"
      } : nil) { transcript }
      #else
      FollowingTranscript(atBottom: $atBottom, scrolledUnder: $scrolledUnder, anchorRequest: $windowAnchor, sendTick: sendTick, reduceMotion: reduceMotion, startAtTop: startAtTop) { transcript }
      #endif
    } else {
      legacyScroller
    }
  }

  /// The window follows the end while the reader is there, and holds its start once they scroll up.
  private func windowFollowing(_ atEnd: Bool) {
    if atEnd { windowStart = nil; return }
    guard windowStart == nil else { return }
    let blocks = ChatGrouping.blocks(visibleItems)
    let range = ChatTranscriptWindow.range(lastIDs: blocks.map(\.lastID), start: nil)
    if range.lowerBound > 0 { windowStart = blocks[range.lowerBound].lastID }
  }

  private var transcript: some View {
    let items = visibleItems
    let blocks = ChatGrouping.blocks(items)
    let lastIDs = blocks.map(\.lastID)
    let range = ChatTranscriptWindow.range(lastIDs: lastIDs, start: windowStart)
    let working = model.state.turn == .working
    let finished = ChatTurns.finishedThrough(items, working: working)
    return VStack(alignment: .leading, spacing: 12) {
      if let branch = model.branch {
        VStack(alignment: .leading, spacing: 6) {
          Button { onOpenParent?(branch.parent) } label: {
            Label("Branched from \(branch.parent.title)", systemImage: "arrow.triangle.branch")
              .font(.chat(.caption)).multilineTextAlignment(.leading)
          }
          .accessibilityIdentifier("chatBranchParent")
          Text("Earlier context copied · original chat preserved").font(.chat(.caption2)).foregroundStyle(TetherColors.textSecondary)
          if !branch.earlier.isEmpty {
            DisclosureGroup("Earlier messages", isExpanded: $earlierBranchOpen) {
              Text(branch.readableEarlier).font(.chat(.caption)).foregroundStyle(TetherColors.textSecondary).textSelection(.enabled)
            }.font(.chat(.caption))
          }
        }
        .padding(12).frame(maxWidth: .infinity, alignment: .leading)
        .background(TetherColors.surface, in: RoundedRectangle(cornerRadius: 10))
      }
      if model.state.items.isEmpty { emptyState }
      if range.lowerBound > 0 {
        EarlierMessagesButton {
          windowStart = ChatTranscriptWindow.earlierStart(lastIDs: lastIDs, range: range)
          windowAnchor = blocks[range.lowerBound].id
        }
      }
      ForEach(blocks[range]) { block in
        switch block {
        case let .item(item):
          ChatItemRow(
            item: item, cwd: model.cwd, expanded: isExpanded(item), toggle: { toggleExpanded(item.id) },
            queued: model.state.isQueued(item.id),
            selectionEnabled: model.state.turn != .working || item.id <= (model.state.items.last(where: {
              if case .user = $0.kind { return !model.state.isQueued($0.id) }; return false
            })?.id ?? -1), host: model.hostLabel, agent: model.agent,
            signInRetry: model.needsSignIn && item.id == model.state.items.last?.id ? model.signInRetry : nil,
            retrySignIn: { model.retrySignIn() },
            branch: onBranch == nil ? nil : {
              branching = ChatBranching.point(
                items: model.state.items, at: item.id, queued: Set(model.state.queuedItemIds),
                inherited: model.branch?.earlier ?? "", sessionId: model.agentSessionId, canFork: model.canFork)
            }
          )
          .equatable()
          .chatArrival(id: item.id, lift: Self.isUser(item) ? 14 : 8)
        case let .tools(items):
          let foldable = block.lastID <= finished && Self.foldable(items)
          ToolGroupView(
            items: items, cwd: model.cwd, expandedIDs: Set(items.filter(isExpanded).map(\.id)),
            toggle: toggleExpanded, workflowIds: Set(model.workflowTracker.runs.map(\.toolCallId)),
            openWorkflow: { workflowSheet = ChatWorkflowSelection(id: $0) },
            toggleFold: foldable ? { toggleSteps(block.id) } : nil,
            folded: foldable && !openSteps.contains(block.id)
          )
          .equatable()
        }
      }
      ForEach(model.outbox.failed) { message in
        FailedMessageRow(
          message: message, canRetry: model.canSend,
          retry: { model.retry(message.id) }, discard: { model.discard(message.id) })
      }
      if model.state.turn == .working && !answerPending && !catchingUp {
        WorkingIndicator(activity: model.state.subagentActivity ?? ChatVerbs.pick(model.verbs, seed: turnSeed))
          .chatArrival(id: .max, lift: 4)
      }
      // Room for the floating Catching up pill, so it never sits on the last line.
      if catchingUp { Color.clear.frame(height: 28).accessibilityHidden(true) }
      #if DEBUG
      if probeLastRow {
        Color.clear.frame(height: 1)
          .onGeometryChange(for: Bool.self) { proxy in
            guard let viewport = proxy.bounds(of: .named("probe-viewport")) else { return false }
            return viewport.maxY > 0 && viewport.minY < 1
          } action: { lastRowVisible = $0 }
          .onDisappear { lastRowVisible = false }
      }
      #endif
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .padding(.horizontal, 16).padding(.top, 12).padding(.bottom, 16 + (queuedTexts.isEmpty ? 0 : chipsHeight + 8))
  }

  /// iOS 17: the transcript follows by scrolling to a sentinel when the tail changes.
  private var legacyScroller: some View {
    ScrollViewReader { proxy in
      ScrollView {
        VStack(spacing: 0) {
          transcript
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named(Self.space)).minY } action: {
              scrolledUnder = $0 < -1
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { _ in
              if !userScrolledUp { proxy.scrollTo(bottomID, anchor: .bottom) }
            }
          Color.clear.frame(height: 1).id(bottomID)
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named(Self.space)).maxY } action: { bottomEdge = $0 }
            .onDisappear { bottomEdge = .infinity }
        }
      }
      .coordinateSpace(name: Self.space)
      .onGeometryChange(for: CGFloat.self) { $0.size.height } action: {
        viewportHeight = $0
        if !userScrolledUp { proxy.scrollTo(bottomID, anchor: .bottom) }
      }
      .defaultScrollAnchor(.bottom)
      .scrollDismissesKeyboard(.interactively)
      .simultaneousGesture(
        DragGesture(minimumDistance: 14).onChanged { drag in
          if drag.translation.height > 24, !nearBottom { userScrolledUp = true }
        })
      .onChange(of: bottomEdge) { _, _ in if nearBottom { userScrolledUp = false } }
      .onChange(of: userScrolledUp) { _, up in windowFollowing(!up) }
      .onChange(of: windowAnchor) { _, id in
        guard let id else { return }
        windowAnchor = nil
        proxy.scrollTo(id, anchor: .top)
      }
      .onChange(of: model.state.tailSignature) { _, _ in
        if !userScrolledUp { proxy.scrollTo(bottomID, anchor: .bottom) }
      }
      .overlay(alignment: .bottom) {
        if userScrolledUp {
          JumpToLatestButton {
            userScrolledUp = false
            withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) {
              proxy.scrollTo(bottomID, anchor: .bottom)
            }
          }
        }
      }
      .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: userScrolledUp)
    }
  }

  /// An unanswered permission or question lives in the card, not in the scroll.
  /// Pending asks live in their cards, and queued messages above the composer until they start.
  private var visibleItems: [ChatItem] {
    model.displayItems.filter {
      if case let .permission(permission) = $0.kind { return permission.resolvedOptionId != nil }
      if case let .question(question) = $0.kind { return !question.isPending }
      if case .user = $0.kind { return !model.state.isQueued($0.id) }
      return true
    }
  }

  /// Changes when a new prompt starts a turn, so a turn keeps one word.
  private var turnSeed: Int {
    model.state.items.last { item in
      if case .user = item.kind { return !model.state.isQueued(item.id) }
      return false
    }?.id ?? 0
  }

  private var queuedTexts: [(id: String, text: String, localID: UUID?)] {
    let remote: [(id: String, text: String, localID: UUID?)] = model.state.items.compactMap { item in
      guard model.state.isQueued(item.id), case let .user(text, count, _, _) = item.kind else { return nil }
      if text.isEmpty { return ("remote-\(item.id)", ChatComposerRule.imageLabel(count), nil) }
      return ("remote-\(item.id)", count > 0 ? "\(ChatComposerRule.imageLabel(count)) · \(text)" : text, nil)
    }
    return remote + model.queuedMessages.map { message in
      let label = message.text.isEmpty ? ChatComposerRule.imageLabel(message.imageCount)
        : message.imageCount > 0 ? "\(ChatComposerRule.imageLabel(message.imageCount)) · \(message.text)" : message.text
      return (message.id.uuidString, label, message.id)
    }
  }

  private func editQueuedMessage(_ id: UUID) {
    guard attachments.encoding == 0,
      let message = model.editQueuedMessage(id, replacing: draft, images: attachments.ready) else { return }
    draft = message.text
    attachments.restore(message.images)
    cursor = draft.count
    caretRequest = draft.count
    composerFocused = true
  }

  /// Floats on the bar's top edge, over the end of the transcript, which keeps room for it.
  @ViewBuilder private var queuedChips: some View {
    let queued = queuedTexts
    if !queued.isEmpty {
      VStack(alignment: .trailing, spacing: 6) {
        ForEach(queued, id: \.id) { entry in
          HStack(spacing: 0) {
            if let id = entry.localID {
              Button { editQueuedMessage(id) } label: {
                queuedLabel(entry.text)
                  .padding(.leading, 12).padding(.trailing, 4)
                  .frame(minHeight: 36)
                  .contentShape(Rectangle())
              }
              .buttonStyle(.plain)
              .disabled(attachments.encoding > 0)
              .accessibilityLabel("Edit queued message: \(entry.text)")
              .accessibilityIdentifier("chatQueueEdit-\(id)")
              if model.isWorking, !model.steerRefused {
                Button { model.sendQueuedMessageNow(id) } label: {
                  Image(systemName: "arrow.up").font(.chat(.caption2).weight(.bold))
                    .foregroundStyle(TetherColors.background)
                    .frame(width: 22, height: 22)
                    .background(TetherColors.textPrimary, in: Circle())
                    .frame(width: 32, height: 36)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Send now: \(entry.text)")
                .accessibilityIdentifier("chatQueueSendNow-\(id)")
              }
              Button { model.removeQueuedMessage(id) } label: {
                Image(systemName: "xmark").font(.chat(.caption2).weight(.semibold))
                  .foregroundStyle(TetherColors.textFaint)
                  .frame(width: 32, height: 36)
                  .contentShape(Rectangle())
              }
              .buttonStyle(.plain)
              .accessibilityLabel("Remove queued message: \(entry.text)")
              .accessibilityIdentifier("chatQueueRemove-\(id)")
            } else {
              queuedLabel(entry.text)
                .padding(.horizontal, 12)
                .frame(minHeight: 36)
                .accessibilityLabel("Queued: \(entry.text)")
            }
          }
          .padding(.trailing, entry.localID == nil ? 0 : 2)
          .background(TetherColors.surfaceRaised, in: Capsule())
          .overlay(Capsule().stroke(TetherColors.border, lineWidth: 1))
          .accessibilityElement(children: .contain)
          .transition(.opacity.combined(with: .scale(scale: 0.94, anchor: .bottomTrailing)))
        }
      }
      .frame(maxWidth: .infinity, alignment: .trailing)
      .padding(.leading, 44).padding(.trailing, 16)
      .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { chipsHeight = $0 }
      .onDisappear { chipsHeight = 0 }
      .offset(y: -chipsHeight - 8)
    }
  }

  private func queuedLabel(_ text: String) -> some View {
    HStack(spacing: 6) {
      Image(systemName: "clock").font(.chat(.caption2)).foregroundStyle(TetherColors.textFaint)
      Text(text).font(.chat(.footnote)).foregroundStyle(TetherColors.textSecondary)
        .lineLimit(1).truncationMode(.tail)
    }
  }

  private func isExpanded(_ item: ChatItem) -> Bool {
    #if DEBUG
    if ProcessInfo.processInfo.environment["TETHER_DEBUG_TOOLS_OPEN"] != nil { return true }
    if ChatFixture.openTasks, case .compaction = item.kind { return true }
    if ChatFixture.openSubagents, case let .tool(call) = item.kind, call.subagent != nil { return true }
    if ChatFixture.openImages, case let .tool(call) = item.kind, !call.images.isEmpty { return true }
    #endif
    // Image rows start open, so for them membership in `expanded` means closed.
    if case let .tool(call) = item.kind, !call.images.isEmpty { return !expanded.contains(item.id) }
    return expanded.contains(item.id)
  }

  /// Opens the command's row in the transcript and brings it into view when it is in the window.
  private func openBackgroundCommand(_ command: ChatToolCall) {
    guard let item = model.state.items.first(where: { item in
      guard case let .tool(call) = item.kind else { return false }
      return call.id == command.id || call.children.contains { $0.id == command.id }
    }) else { return }
    withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { _ = expanded.insert(item.id) }
    if let block = ChatGrouping.blocks(visibleItems).first(where: { block in
      switch block {
      case let .item(entry): entry.id == item.id
      case let .tools(entries): entries.contains { $0.id == item.id }
      }
    }) {
      openSteps.insert(block.id)
      windowAnchor = block.id
    }
  }

  private static func isUser(_ item: ChatItem) -> Bool {
    if case .user = item.kind { return true }
    return false
  }

  /// Two or more steps fold; a command still running in the background keeps its row in view.
  private static func foldable(_ items: [ChatItem]) -> Bool {
    let calls = items.compactMap { item -> ChatToolCall? in
      if case let .tool(call) = item.kind { return call }
      return nil
    }
    return calls.count >= 2 && !calls.contains { $0.isActive || $0.isBackgroundRunning }
  }

  private func toggleSteps(_ id: Int) {
    withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) {
      if openSteps.contains(id) { openSteps.remove(id) } else { openSteps.insert(id) }
    }
  }

  private func toggleExpanded(_ id: Int) {
    withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) {
      if expanded.contains(id) { expanded.remove(id) } else { expanded.insert(id) }
    }
  }

  private var nearBottom: Bool { bottomEdge <= viewportHeight + 48 }

  private var emptyState: some View {
    VStack(spacing: 8) {
      Image(systemName: "text.bubble").font(.chat(.title)).foregroundStyle(TetherColors.textFaint)
      Text(model.readOnly ? "Nothing here yet" : "Ask the agent anything")
        .font(.chat(.subheadline)).foregroundStyle(TetherColors.textSecondary)
      Text(model.cwd).font(.caption.monospaced()).foregroundStyle(TetherColors.textFaint)
        .lineLimit(1).truncationMode(.head)
    }
    .frame(maxWidth: .infinity)
    .padding(.top, 80)
    .accessibilityElement(children: .combine)
  }

  // MARK: Header

  private var header: some View {
    HStack(spacing: 10) {
      backButton.zIndex(1)
      titleBlock.frame(maxWidth: .infinity, alignment: .leading)
      HStack(spacing: 10) {
        connectionBadge.animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: badgeText)
        moreMenu
      }
    }
    .padding(.leading, 12).padding(.trailing, 10).padding(.bottom, 6)
    .frame(minHeight: 48)
    .background(TetherColors.background.ignoresSafeArea(edges: .top))
    .overlay(alignment: .bottom) {
      if scrolledUnder { Rectangle().fill(TetherColors.border).frame(height: 0.5) }
    }
  }

  private var backButton: some View {
    Button { if let onSessions { onSessions() } else { dismiss() } } label: {
      Image(systemName: onSessions == nil ? "chevron.backward" : "line.3.horizontal")
        .font(.system(size: onSessions == nil ? 18 : 17, weight: .semibold))
        .foregroundStyle(TetherColors.textPrimary)
        .overlay(alignment: .topTrailing) {
          if onSessions != nil, sessionsNeedYou {
            Circle().fill(TetherColors.warning).frame(width: 8, height: 8).offset(x: 4, y: -3)
              .accessibilityHidden(true)
          }
        }
        .frame(width: 24, height: 44, alignment: .leading)
        // Narrow so the title sits close; the tap area reaches the screen edge and past the glyph.
        .contentShape(Rectangle().inset(by: -12))
    }
    .accessibilityLabel(onSessions == nil ? "Chats" : sessionsNeedYou ? "Open session list, a session needs you" : "Open session list")
    .accessibilityIdentifier(onSessions == nil ? "chatBack" : "chatSessions")
  }

  private var titleBlock: some View {
    VStack(alignment: .leading, spacing: 1) {
      HStack(spacing: 6) {
        if model.agent?.key != ChatAgents.claude.key { ChatAgentMark(agent: model.agent, size: 13) }
        Text(copiedFolder ? "Folder copied" : model.title)
          .font(.chat(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.textPrimary).lineLimit(1)
          .contentTransition(.opacity)
          .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: copiedFolder)
      }
      .accessibilityElement(children: .combine)
      .accessibilityAddTraits(.isHeader)
      Text("\(ChatFormat.folderName(model.cwd)) on \(model.hostLabel)")
        .font(.chat(.caption)).foregroundStyle(TetherColors.textSecondary).lineLimit(1)
        .accessibilityLabel("\(model.cwd) on \(model.hostLabel)")
    }
    .contentShape(Rectangle())
    .onLongPressGesture(minimumDuration: 0.4) { copyFolder() }
    .accessibilityHint("Long press copies the folder")
  }

  private func copyFolder() {
    UIPasteboard.general.string = model.cwd
    UINotificationFeedbackGenerator().notificationOccurred(.success)
    copiedFolder = true
    Task {
      try? await Task.sleep(nanoseconds: 1_300_000_000)
      copiedFolder = false
    }
  }

  private var moreMenu: some View {
    Menu {
      Button { showingControls = true } label: { MenuLabel("Session settings", systemImage: "slider.horizontal.3") }
        .accessibilityIdentifier("chatControls")
      if let onShowGit {
        Button(action: onShowGit) { MenuLabel("Git changes", systemImage: "arrow.triangle.branch") }
          .accessibilityIdentifier("chatGit")
      }
      if onContinueInTerminal != nil, model.state.sessionId != nil, !model.readOnly {
        Button { confirmingTerminal = true } label: { MenuLabel("Continue in terminal", systemImage: "terminal") }
      }
      if let id = model.state.sessionId {
        Button { UIPasteboard.general.string = "claude --resume \(id)" } label: {
          MenuLabel("Copy resume command", systemImage: "doc.on.doc")
        }
      }
      Button { copyFolder() } label: { MenuLabel("Copy folder path", systemImage: "folder") }
    } label: {
      Image(systemName: "ellipsis")
        .font(.system(size: 15, weight: .semibold))
        .foregroundStyle(TetherColors.textPrimary)
        .frame(width: 32, height: 32)
        .contentShape(Rectangle())
    }
    .accessibilityLabel("More")
    .alert("Continue in a terminal?", isPresented: $confirmingTerminal) {
      Button("Continue") {
        guard let id = model.state.sessionId, let onContinueInTerminal else { return }
        Task { if let reason = await onContinueInTerminal(id, model.cwd) { model.notice = reason } }
      }
      Button("Cancel", role: .cancel) {}
    } message: {
      Text("The chat ends here and Claude Code picks the conversation up in a new terminal session.")
    }
  }

  @ViewBuilder private var connectionBadge: some View {
    switch model.link.phase {
    case .lost:
      Button { model.reconnect() } label: {
        Label("Reconnect", systemImage: "arrow.clockwise").font(.chat(.caption).weight(.semibold))
          .lineLimit(1).fixedSize()
          .frame(height: 24).hitSlop(vertical: 10)
      }
      .accessibilityHint("The connection to the host was lost")
    case .connecting, .catchingUp:
      badge(color: TetherColors.textFaint, text: model.link.phase == .connecting ? "Connecting" : "Catching up")
    case .live:
      if answerPending {
        badge(color: TetherColors.textPrimary, text: "Needs you", strong: true)
      } else if working {
        badge(color: TetherColors.textPrimary, text: "Working", strong: true)
      } else {
        badge(color: nil, text: "Idle")
      }
    case .ended:
      badge(color: nil, text: "Ended")
    }
  }

  /// What the badge says; its changes crossfade.
  private var badgeText: String {
    switch model.link.phase {
    case .lost: "Reconnect"
    case .connecting: "Connecting"
    case .catchingUp: "Catching up"
    case .live: answerPending ? "Needs you" : working ? "Working" : "Idle"
    case .ended: "Ended"
    }
  }

  private func badge(color: Color?, text: String, strong: Bool = false) -> some View {
    HStack(spacing: 6) {
      if let color { Circle().fill(color).frame(width: 6, height: 6) }
      Text(text).font(.chat(.caption)).foregroundStyle(strong ? TetherColors.textPrimary : TetherColors.textSecondary)
        .lineLimit(1)
    }
    // A long title gives way first; the badge never wraps.
    .fixedSize()
    .accessibilityElement(children: .combine)
    .accessibilityLabel(text)
  }

  // MARK: Bottom bar

  private var bottomBar: some View {
    VStack(spacing: 10) {
      if let notice = model.notice {
        HStack(alignment: .top, spacing: 8) {
          Image(systemName: "exclamationmark.triangle").foregroundStyle(TetherColors.warning)
          Text(notice).font(.chat(.footnote)).foregroundStyle(TetherColors.textSecondary)
          Spacer(minLength: 0)
          Button { model.notice = nil } label: { Image(systemName: "xmark") }
            .font(.chat(.caption).weight(.semibold)).foregroundStyle(TetherColors.textFaint)
            .accessibilityLabel("Dismiss")
        }
        .padding(10)
        .background(TetherColors.surface, in: RoundedRectangle(cornerRadius: 12))
        .transition(.move(edge: .bottom).combined(with: .opacity))
      }
      if let question = pendingQuestion, model.state.pendingPermissions.isEmpty, !model.readOnly, !model.hasEnded {
        QuestionCard(
          question: question,
          position: model.state.pendingQuestions.count > 1 ? "1 of \(model.state.pendingQuestions.count)" : nil,
          enabled: model.canInteract,
          respond: { model.answerQuestion(question, action: $0, content: $1) },
          typing: { questionTyping = $0 })
          .id(question.requestId)
          .transition(.move(edge: .bottom).combined(with: .opacity))
        if model.answerFailures.contains(question.requestId) {
          Text("Couldn't send your answer. Try again.")
            .font(.chat(.caption)).foregroundStyle(TetherColors.textFaint)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 4)
            .accessibilityIdentifier("chatAnswerRetry")
        }
      } else if let permission = model.state.pendingPermissions.first, !model.readOnly, !model.hasEnded {
        PermissionCard(
          permission: permission, cwd: model.cwd,
          position: model.state.pendingPermissions.count > 1 ? "1 of \(model.state.pendingPermissions.count)" : nil,
          enabled: model.canInteract,
          approve: { model.approve(permission, option: $0) },
          review: { reviewing = permission }, startOpen: debugOpenMore)
          // A new request is a new card: the allow-always switch never carries over to it.
          .id(permission.requestId)
          .transition(.move(edge: .bottom).combined(with: .opacity))
        if model.answerFailures.contains(permission.requestId) {
          Text("Couldn't send your answer. Choose again to retry.")
            .font(.chat(.caption)).foregroundStyle(TetherColors.textFaint)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 4)
            .accessibilityIdentifier("chatAnswerRetry")
        }
      }
      if !model.runningWorkflows.isEmpty {
        ChatWorkflowStrip(runs: model.runningWorkflows) { workflowSheet = ChatWorkflowSelection(id: $0.toolCallId) }
      }
      if !model.hasEnded, !model.state.backgroundCommands.isEmpty {
        ChatTaskStrip(commands: model.state.backgroundCommands, open: openBackgroundCommand)
      }
      if model.readOnly {
        Label("Started on another device. Read only.", systemImage: "eye")
          .font(.chat(.footnote)).foregroundStyle(TetherColors.textSecondary)
          .frame(maxWidth: .infinity).padding(.vertical, 6)
      } else if model.hasEnded {
        HStack(spacing: 10) {
          Label(model.canResume ? "This chat has ended." : "This chat has ended. You can still read it.", systemImage: "moon.zzz")
            .font(.chat(.footnote)).foregroundStyle(TetherColors.textSecondary)
          if model.canResume {
            Button { Task { await model.resume() } } label: {
              Text("Resume").font(.chat(.footnote).weight(.semibold))
                .padding(.horizontal, 12).frame(minHeight: 30)
                .foregroundStyle(TetherColors.background)
                .background(TetherColors.textPrimary, in: Capsule())
                .frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(TetherPressStyle())
            .accessibilityHint("Restarts the agent on the host and picks the conversation back up")
            .accessibilityIdentifier("chatResume")
          }
        }
        .frame(maxWidth: .infinity).padding(.vertical, 2)
        .accessibilityIdentifier("chatEnded")
      } else if !(questionTyping && pendingQuestion != nil) {
        composer
      }
    }
    .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, 6)
    .background(TetherColors.background.ignoresSafeArea(.all, edges: .bottom))
    // Floats above the bar: anything in the bar's own stack would resize it while a chat reconnects.
    .overlay(alignment: .top) {
      if catchingUp {
        HStack(spacing: 6) {
          ProgressView().controlSize(.mini).tint(TetherColors.textFaint)
          Text("Catching up…").font(.chat(.caption)).foregroundStyle(TetherColors.textSecondary)
        }
        .padding(.horizontal, 10).padding(.vertical, 5)
        .background(TetherColors.surfaceRaised, in: Capsule())
        .overlay(Capsule().strokeBorder(TetherColors.border, lineWidth: 0.5))
        .padding(.bottom, 8)
        .frame(height: 0, alignment: .bottom)
        .transition(.opacity.combined(with: .offset(y: 6)))
        .allowsHitTesting(false)
        .accessibilityLabel("Catching up")
        .accessibilityIdentifier("chatCatchingUp")
      }
    }
    .animation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion), value: catchingUp)
    .animation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion), value: model.state.pendingPermissions.first?.requestId)
    .animation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion), value: pendingQuestion?.requestId)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: model.notice)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: model.runningWorkflows.isEmpty)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: model.state.backgroundCommands.isEmpty)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: model.hasEnded)
  }

  private var catchingUp: Bool { model.link.phase == .catchingUp || model.link.phase == .connecting }

  private var composer: some View {
    VStack(alignment: .leading, spacing: 6) {
      if let query = slashQuery {
        SlashPalette(query: query, commands: model.state.commands) { command in
          draft = ChatSlash.insertion(for: command).text
          composerFocused = true
        }
        .transition(.opacity.combined(with: .offset(y: 6)))
      }
      if let mention = mentionToken {
        MentionPalette(matches: ChatMention.matches(query: mention.query, files: model.fileIndex.files)) { match in
          let result = ChatMention.insertion(in: draft, token: mention, path: match.path)
          draft = result.text
          cursor = result.cursor
          caretRequest = result.cursor
          composerFocused = true
        }
        .transition(.opacity.combined(with: .offset(y: 6)))
      }
      if let error = attachments.error {
        AttachmentErrorRow(message: error) { attachments.error = nil }
          .transition(.opacity)
      }
      if !attachments.items.isEmpty {
        AttachmentStrip(attachments: attachments).transition(.opacity.combined(with: .offset(y: 6)))
      }
      VStack(alignment: .leading, spacing: 8) {
        composerField
          .lineLimit(1...6)
          .font(.chat(.subheadline))
          .padding(.horizontal, 6)
          .opacity(answerPending ? 0.55 : 1)
          .accessibilityLabel("Message the agent")
          .accessibilityHint(permissionPending ? "A permission is waiting above" : questionPending ? "A question is waiting above" : "")
          .accessibilityIdentifier("chatComposer")
        HStack(spacing: 6) {
          attachButton
          ForEach(Self.chipOptions, id: \.self) { id in
            if let option = model.state.option(id: id) { optionChip(option) }
          }
          Spacer(minLength: 4)
          contextUsed
          actionButton
        }
      }
      .padding(.leading, 8).padding(.trailing, 8).padding(.top, 12).padding(.bottom, 8)
      .background(TetherColors.surface, in: RoundedRectangle(cornerRadius: 22))
    }
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: slashQuery != nil)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: mentionToken != nil)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: attachments.items.isEmpty)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: attachments.error)
    .onChange(of: mentionCandidate != nil) { _, open in
      if open { Task { await model.loadMentionFiles() } }
    }
  }

  /// The settings that get a chip of their own; the rest sit behind "All settings".
  private static let chipOptions = ["model", "mode"]

  private func chipLabel(_ option: ACPConfigOption) -> String {
    if option.id == "mode", let short = ChatStatusLine.shortMode(option.currentValue) { return short }
    return model.state.currentChoice(of: option.id) ?? option.currentValue
  }

  private func choose(_ option: ACPConfigOption, _ value: String) {
    if option.id == "mode", value == Self.bypass, option.currentValue != value {
      confirmingBypass = option.id
    } else {
      model.setOption(id: option.id, value: value)
    }
  }

  private func optionChip(_ option: ACPConfigOption) -> some View {
    let change = model.optionChanges[option.id]
    let pending: Bool = { if case .pending = change { return true }; return false }()
    let failure: String? = { if case let .failed(_, message)? = change { return message }; return nil }()
    let risky = option.id == "mode" && option.currentValue == Self.bypass
    return Menu {
      Picker(option.name, selection: Binding(get: { option.currentValue }, set: { choose(option, $0) })) {
        ForEach(option.choices, id: \.value) { choice in Text(choice.name).tag(choice.value) }
      }
      if let failure { Text(failure) }
      Divider()
      Button { showingControls = true } label: { MenuLabel("All settings", systemImage: "slider.horizontal.3") }
    } label: {
      HStack(spacing: 4) {
        if pending { ProgressView().controlSize(.mini) }
        Text(chipLabel(option)).lineLimit(1)
        Image(systemName: "chevron.down").font(.system(size: 8, weight: .bold)).foregroundStyle(TetherColors.textFaint)
      }
      .font(.chat(.caption))
      .foregroundStyle(failure != nil || risky ? TetherColors.danger : TetherColors.textPrimary)
      .padding(.horizontal, 10).frame(height: 28)
      .background(TetherColors.surfaceRaised, in: Capsule())
      .hitSlop(vertical: 8)
    }
    .disabled(!model.canInteract)
    .opacity(model.canInteract ? 1 : 0.55)
    .accessibilityLabel(option.name)
    .accessibilityValue(pending ? "Changing" : chipLabel(option))
    .accessibilityIdentifier("chatChip-\(option.id)")
  }

  @ViewBuilder private var contextUsed: some View {
    if let used = model.state.contextUsed, ChatFormat.contextFraction(used: used, size: model.state.contextSize) != nil {
      // At accessibility sizes the bare count keeps the composer row inside the screen.
      Text(dynamicTypeSize.isAccessibilitySize ? ChatFormat.compactCount(used) : "\(ChatFormat.compactCount(used)) context")
        .font(.chat(.caption).monospacedDigit()).foregroundStyle(TetherColors.textFaint)
        .lineLimit(1).minimumScaleFactor(0.7)
        .contentTransition(.numericText(value: Double(used)))
        .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: used)
        .padding(.horizontal, 4)
        .accessibilityLabel("Context used")
        .accessibilityValue(ChatFormat.contextSummary(used: used, size: model.state.contextSize) ?? "")
    }
  }

  private var composerPrompt: Text {
    Text(permissionPending ? "Answer the permission above" : questionPending ? "Answer the question above" : working ? "Queue a message" : model.agent.map { "Message \($0.label)" } ?? "Message the agent")
      .foregroundStyle(TetherColors.placeholder)
  }

  @ViewBuilder private var composerField: some View {
    if #available(iOS 18.0, *) {
      CaretComposerField(
        text: $draft, cursor: $cursor, caretRequest: $caretRequest, prompt: composerPrompt, focus: $composerFocused)
    } else {
      TextField("", text: $draft, prompt: composerPrompt, axis: .vertical).focused($composerFocused)
    }
  }

  /// The `@word` being typed, while the host's folder listing is usable and nothing else owns the draft.
  private var mentionCandidate: ChatMention.Token? {
    guard !answerPending, !model.readOnly, !model.hasEnded, slashQuery == nil else { return nil }
    return ChatMention.token(in: draft, cursor: cursor)
  }

  private var mentionToken: ChatMention.Token? {
    guard let token = mentionCandidate,
      !ChatMention.matches(query: token.query, files: model.fileIndex.files, limit: 1).isEmpty
    else { return nil }
    return token
  }

  private var slashQuery: String? {
    guard !answerPending, !model.state.commands.isEmpty else { return nil }
    return ChatSlash.query(in: draft)
  }

  @Environment(\.dynamicTypeSize) private var dynamicTypeSize
  @ScaledMetric(relativeTo: .body) private var attachSide: CGFloat = 30
  @ScaledMetric(relativeTo: .body) private var attachGlyph: CGFloat = 16
  @ScaledMetric(relativeTo: .body) private var actionSide: CGFloat = 32
  @ScaledMetric(relativeTo: .body) private var actionGlyph: CGFloat = 14

  private var attachButton: some View {
    Menu {
      Button { pickingPhotos = true } label: { MenuLabel("Photo Library", systemImage: "photo.on.rectangle") }
      if onUpload != nil {
        Button { pickingFiles = true } label: { MenuLabel("File…", systemImage: "doc") }
      }
      if UIPasteboard.general.hasImages {
        Button { pasteImage() } label: { MenuLabel("Paste image", systemImage: "doc.on.clipboard") }
      }
    } label: {
      Image(systemName: "plus")
        .font(.system(size: min(attachGlyph, 28), weight: .medium))
        .foregroundStyle(TetherColors.textSecondary)
        .frame(width: min(attachSide, 52), height: min(attachSide, 52))
        .contentShape(Rectangle())
        .hitSlop(vertical: 7, horizontal: 4)
    }
    .disabled(answerPending || (attachments.room == 0 && onUpload == nil))
    .opacity(answerPending ? 0.55 : 1)
    .accessibilityLabel(onUpload == nil ? "Attach image" : "Attach image or file")
    .accessibilityIdentifier("chatAttach")
  }

  /// Images attach like a photo from the library; any other file is uploaded and its path joins the
  /// draft of this chat, even when the upload lands after another chat is on screen.
  private func attach(files urls: [URL]) {
    let chat = model.chatName
    let inbox = uploads
    let attachments = attachments
    let onUpload = onUpload
    Task {
      let read = await Task.detached { ChatFileSend.read(urls) }.value
      var problems = read.problems
      let split = ChatFileSend.split(read.files)
      let room = attachments.room
      for image in split.images.prefix(room) { attachments.add(data: image.data) }
      if split.images.count > room {
        problems.append(room == 0 ? "No room for more pictures in this message." : "Only \(room) more pictures fit in this message.")
      }
      if let onUpload {
        for file in split.uploads {
          if let path = await onUpload(file.data, file.name) {
            inbox?.add([path], chat: chat)
          } else {
            problems.append("Could not upload \(file.name).")
          }
        }
      }
      if !problems.isEmpty { attachments.error = problems.joined(separator: " ") }
    }
  }

  private func drainUploads() {
    guard let uploads else { return }
    let paths = uploads.take(chat: model.chatName)
    guard !paths.isEmpty else { return }
    let result = ChatFileSend.insertion(paths: paths, in: draft, cursor: cursor)
    draft = result.text
    cursor = result.cursor
    caretRequest = result.cursor
  }

  private func pasteImage() {
    let board = UIPasteboard.general
    let data =
      board.data(forPasteboardType: "public.jpeg") ?? board.data(forPasteboardType: "public.png")
      ?? board.image?.pngData()
    guard let data else { return }
    attachments.add(data: data)
  }

  private var debugOpenMore: Bool {
    #if DEBUG
    ChatFixture.planMode == "plan-more"
    #else
    false
    #endif
  }

  private var permissionPending: Bool { !model.state.pendingPermissions.isEmpty }
  private var pendingQuestion: ChatQuestion? { model.state.pendingQuestions.first }
  private var questionPending: Bool { pendingQuestion != nil }
  private var answerPending: Bool { permissionPending || questionPending }
  private var canSendNow: Bool {
    ChatComposerRule.canSend(
      text: draft, readyImages: attachments.ready.count, encoding: attachments.encoding, sessionCanSend: model.canSend)
  }

  private var working: Bool { model.state.turn == .working }
  private var action: ChatComposerRule.Action {
    ChatComposerRule.action(
      working: working, hasContent: !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !attachments.items.isEmpty)
  }
  private var stopping: Bool { action == .stop }

  private var discColor: Color {
    if stopping { return TetherColors.surfaceRaised }
    return canSendNow ? TetherColors.textPrimary : TetherColors.surfaceRaised
  }

  private var glyphColor: Color {
    if stopping { return TetherColors.textPrimary }
    return canSendNow ? TetherColors.background : TetherColors.textFaint
  }

  private func sendMessage() {
    deliverMessage()
  }

  private func deliverMessage() {
    guard canSendNow, model.send(text: draft, images: attachments.ready) else { return }
    draft = ""
    model.draft = ""
    attachments.clear()
    userScrolledUp = false
    sendTick += 1
  }

  private var actionButton: some View {
    Button {
      if stopping { model.cancel() } else { sendMessage() }
    } label: {
      Image(systemName: stopping ? "stop.fill" : "arrow.up")
        .font(.system(size: min(actionGlyph, 26), weight: .bold))
        .contentTransition(.symbolEffect(.replace))
        .frame(width: min(actionSide, 56), height: min(actionSide, 56))
        .foregroundStyle(glyphColor)
        .background(discColor, in: Circle())
        .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: stopping)
        .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: canSendNow)
        .hitSlop(vertical: 6, horizontal: 6)
    }
    .buttonStyle(TetherPressStyle())
    .disabled(stopping ? !model.canInteract : !canSendNow)
    .accessibilityLabel(stopping ? "Stop" : working ? "Queue message" : "Send")
    .accessibilityIdentifier("chatAction")
  }
}

/// Pinned above the composer so an approval is never lost in the scroll.
struct PermissionCard: View {
  let permission: ChatPermission
  let cwd: String
  let position: String?
  let enabled: Bool
  let approve: (ACPPermissionOption) -> Void
  let review: () -> Void

  @Environment(\.dynamicTypeSize) private var dynamicTypeSize
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var showMore = false
  /// The broader allow, offered as a switch: on, the primary button sends it instead.
  @State private var allowAlways = false
  var startOpen = false

  private func syncOpen() { if startOpen { showMore = true } }

  private var isPlan: Bool { permission.isPlanApproval }

  private var file: DiffFile? { permission.diff.map { ACPDiffAdapter.file(for: $0, relativeTo: cwd) } }

  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      HStack(alignment: .firstTextBaseline, spacing: 8) {
        VStack(alignment: .leading, spacing: 2) {
          Text(permission.title).font(.chat(.body).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
            .lineLimit(2)
            .accessibilityAddTraits(.isHeader)
          if let file, !permission.title.contains(file.path) {
            Text(file.path).font(.caption.monospaced()).foregroundStyle(TetherColors.textSecondary)
              .lineLimit(1).truncationMode(.head)
          }
        }
        Spacer(minLength: 0)
        if let file {
          HStack(spacing: 5) {
            if file.added > 0 { Text("+\(file.added)").foregroundStyle(TetherColors.success) }
            if file.removed > 0 { Text("\u{2212}\(file.removed)").foregroundStyle(TetherColors.danger) }
          }
          .font(.chat(.footnote).monospacedDigit())
        }
        if let position {
          Text(position).font(.chat(.caption2).monospacedDigit()).foregroundStyle(TetherColors.textFaint)
        }
      }
      preview
      actions
    }
    .padding(16)
    .background(TetherColors.surface, in: RoundedRectangle(cornerRadius: 22))
    .accessibilityElement(children: .contain)
    .onAppear(perform: syncOpen)
  }

  @State private var previewWidth: CGFloat = 0

  @ViewBuilder private var preview: some View {
    if let diff = permission.diff {
      let file = ACPDiffAdapter.file(for: diff, relativeTo: cwd)
      let rows = previewRows(file)
      VStack(alignment: .leading, spacing: 0) {
        ScrollView(.horizontal, showsIndicators: false) {
          VStack(alignment: .leading, spacing: 0) {
            ForEach(rows) { row in
              HStack(spacing: 6) {
                Text(gutter(row.kind)).foregroundStyle(edge(row.kind))
                  .frame(width: 10)
                Text(row.text.isEmpty ? " " : row.text)
                  .foregroundStyle(TetherColors.textPrimary)
                  .fixedSize(horizontal: true, vertical: false)
              }
              .font(.caption2.monospaced())
              .padding(.horizontal, 10).padding(.vertical, 1)
              .frame(maxWidth: .infinity, alignment: .leading)
              .background(edge(row.kind).opacity(0.12))
              .accessibilityLabel("\(accessibleKind(row.kind)) \(row.text)")
            }
          }
          .frame(minWidth: previewWidth, alignment: .leading)
          .fixedSize(horizontal: true, vertical: false)
          .padding(.vertical, 6)
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { previewWidth = $0 }
        Button(action: review) {
          HStack(spacing: 6) {
            Text("Show full diff").font(.chat(.footnote).weight(.medium))
            Image(systemName: "arrow.up.left.and.arrow.down.right").font(.chat(.caption))
            Spacer(minLength: 0)
          }
          .foregroundStyle(TetherColors.textSecondary)
          .padding(.horizontal, 10)
          .frame(minHeight: 36)
          .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Show full diff of \(file.path), \(file.added) added, \(file.removed) removed")
      }
      .background(TetherColors.background)
      .clipShape(RoundedRectangle(cornerRadius: 12))
    } else if isPlan, let text = permission.text {
      PlanPreview(text: text, review: review)
    } else if let text = permission.text, !text.isEmpty {
      Text(String(text.prefix(300))).font(.caption.monospaced()).foregroundStyle(TetherColors.textSecondary)
        .lineLimit(4)
        .padding(10).frame(maxWidth: .infinity, alignment: .leading)
        .background(TetherColors.background, in: RoundedRectangle(cornerRadius: 12))
    }
  }

  /// Up to five lines (three at accessibility sizes): the first removed ones, then the added ones, so a rewrite shows both sides.
  private func previewRows(_ file: DiffFile) -> [DiffRow] {
    let total = dynamicTypeSize.isAccessibilitySize ? 3 : 5
    let removed = Array(file.rows.filter { $0.kind == .removed }.prefix(2))
    let added = Array(file.rows.filter { $0.kind == .added }.prefix(total - removed.count))
    return removed + added
  }

  private func gutter(_ kind: DiffRow.Kind) -> String {
    switch kind {
    case .added: "+"
    case .removed: "−"
    default: " "
    }
  }

  private func accessibleKind(_ kind: DiffRow.Kind) -> String {
    switch kind {
    case .added: "Added"
    case .removed: "Removed"
    default: ""
    }
  }

  private func edge(_ kind: DiffRow.Kind) -> Color {
    switch kind {
    case .added: TetherColors.success
    case .removed: TetherColors.danger
    default: .clear
    }
  }

  /// Reject and the primary allow share one row; the rest are links, or behind "More options" past three.
  private var actions: some View {
    let full = ChatPermissionOptions.layout(permission.options)
    let always = ChatPermissionOptions.alwaysAllow(full, kind: permission.kind)
    var layout = full
    layout.more.removeAll { $0.optionId == always?.optionId }
    layout.collapsed = full.collapsed && layout.more.count > 1
    let pair = [layout.reject, layout.primary].compactMap { $0 }
    return VStack(spacing: 8) {
      if let always {
        Toggle(isOn: $allowAlways) {
          Text(always.name).font(.chat(.subheadline)).foregroundStyle(TetherColors.textPrimary)
        }
        .tint(TetherColors.accent)
        .disabled(!enabled)
        .accessibilityIdentifier("permissionAllowAlways")
      }
      if dynamicTypeSize.isAccessibilitySize {
        VStack(spacing: 8) { ForEach(pair, id: \.optionId) { actionButton($0, rejectId: layout.reject?.optionId) } }
      } else {
        HStack(spacing: 8) { ForEach(pair, id: \.optionId) { actionButton($0, rejectId: layout.reject?.optionId) } }
      }
      if layout.collapsed, !layout.more.isEmpty {
        Button { withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { showMore.toggle() } } label: {
          HStack(spacing: 4) {
            Text("More options").font(.chat(.footnote).weight(.medium))
            DisclosureChevron(open: showMore, font: .system(size: 9, weight: .bold), tint: TetherColors.textSecondary, flips: true)
          }
          .foregroundStyle(TetherColors.textSecondary)
          .frame(maxWidth: .infinity, minHeight: 28)
          .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("More options")
        .accessibilityValue(showMore ? "Expanded" : "Collapsed")
        .accessibilityIdentifier("permissionMore")
        if showMore {
          VStack(spacing: 6) {
            ForEach(layout.more, id: \.optionId) { option in
              Button { approve(option) } label: {
                Text(option.name).font(.chat(.subheadline).weight(.medium)).foregroundStyle(TetherColors.textPrimary)
                  .multilineTextAlignment(.center)
                  .frame(maxWidth: .infinity, minHeight: 36)
                  .padding(.horizontal, 10)
                  .background(TetherColors.surfaceRaised, in: RoundedRectangle(cornerRadius: 10))
              }
              .buttonStyle(TetherPressStyle())
              .disabled(!enabled)
              .opacity(enabled ? 1 : 0.5)
              .accessibilityLabel(option.name)
            }
          }
        }
      } else {
        ForEach(layout.more, id: \.optionId) { option in
          Button { approve(option) } label: {
            Text(option.name).font(.chat(.footnote).weight(.medium)).foregroundStyle(TetherColors.textSecondary)
              .multilineTextAlignment(.center)
              .frame(maxWidth: .infinity, minHeight: 24)
              .hitSlop(vertical: 10)
          }
          .buttonStyle(.plain)
          .disabled(!enabled)
          .opacity(enabled ? 1 : 0.5)
          .accessibilityLabel(option.name)
        }
      }
    }
  }

  private func actionButton(_ option: ACPPermissionOption, rejectId: String?) -> some View {
    let deny = option.optionId == rejectId
    let always = deny || !allowAlways ? nil
      : ChatPermissionOptions.alwaysAllow(ChatPermissionOptions.layout(permission.options), kind: permission.kind)
    return Button { approve(always ?? option) } label: {
      Text(option.name)
        .font(.chat(.subheadline).weight(.semibold))
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity, minHeight: 36)
        .padding(.horizontal, 10).padding(.vertical, 2)
        .foregroundStyle(deny ? TetherColors.textPrimary : TetherColors.background)
        .background(deny ? TetherColors.surfaceRaised : TetherColors.textPrimary, in: Capsule())
        .hitSlop(vertical: 5)
    }
    .buttonStyle(TetherPressStyle())
    .disabled(!enabled)
    .opacity(enabled ? 1 : 0.5)
    .accessibilityLabel(option.name)
    .accessibilityValue(always?.name ?? "")
  }
}

/// The agent's plan as markdown in a capped, scrollable box; the full text opens in a sheet.
private struct PlanPreview: View {
  let text: String
  let review: () -> Void
  @State private var blocks: [MarkdownBlock]

  init(text: String, review: @escaping () -> Void) {
    self.text = text
    self.review = review
    _blocks = State(initialValue: MarkdownDocument.parse(text))
  }

  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      ScrollView {
        MarkdownBodyView(blocks: blocks)
          .padding(10)
          .frame(maxWidth: .infinity, alignment: .leading)
      }
      .frame(maxHeight: 150)
      .scrollBounceBehavior(.basedOnSize)
      Rectangle().fill(TetherColors.border).frame(height: 0.5)
      Button(action: review) {
        HStack(spacing: 6) {
          Text("Show full plan").font(.chat(.footnote).weight(.medium))
          Image(systemName: "arrow.up.left.and.arrow.down.right").font(.chat(.caption))
          Spacer(minLength: 0)
        }
        .foregroundStyle(TetherColors.textSecondary)
        .padding(.horizontal, 10)
        .frame(minHeight: 36)
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .accessibilityIdentifier("planShowFull")
    }
    .background(TetherColors.background)
    .clipShape(RoundedRectangle(cornerRadius: 12))
    .onChange(of: text) { _, next in blocks = MarkdownDocument.parse(next) }
  }
}

extension ChatPermission: Identifiable {
  var id: ACPID { requestId }

  /// A mode switch that carries a plan's text: the agent asking to leave plan mode.
  var isPlanApproval: Bool { kind == .switchMode && !(text ?? "").isEmpty && diff == nil }
}

private struct PermissionReviewSheet: View {
  let permission: ChatPermission
  let cwd: String
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    NavigationStack {
      ScrollView {
        if let diff = permission.diff {
          DiffReviewView(files: [ACPDiffAdapter.file(for: diff, relativeTo: cwd)]).padding(.vertical, 8)
        } else if let text = permission.text {
          MarkdownBodyView(blocks: MarkdownDocument.parse(text), reading: true)
            .padding(16).frame(maxWidth: .infinity, alignment: .leading)
        }
      }
      .background(TetherColors.background)
      .navigationTitle(permission.isPlanApproval ? "Plan" : permission.title)
      .navigationBarTitleDisplayMode(.inline)
      .toolbar { ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() } }.withoutGlass() }
    }
  }
}

struct JumpToLatestButton: View {
  let action: () -> Void
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    Button(action: action) {
      HStack(spacing: 5) {
        Image(systemName: "arrow.down").font(.chat(.caption2).weight(.bold))
        Text("Jump to latest").font(.chat(.caption).weight(.medium))
      }
      .foregroundStyle(TetherColors.textPrimary)
      .padding(.horizontal, 12).frame(height: 28)
      .background(TetherColors.surfaceRaised, in: Capsule())
      .overlay(Capsule().strokeBorder(TetherColors.border, lineWidth: 0.5))
      .hitSlop(vertical: 8, horizontal: 8)
    }
    .buttonStyle(TetherPressStyle())
    .padding(.bottom, 8)
    .transition(.opacity.combined(with: .offset(y: 6)))
  }
}

/// iOS 18: the scroll view stays pinned to the end while content grows (`.sizeChanges`) and lets go
/// once the user scrolls up; "at the bottom" comes from the real offset and sizes.
@available(iOS 18.0, *)
private struct FollowingTranscript<Content: View>: View {
  @Binding var atBottom: Bool
  @Binding var scrolledUnder: Bool
  @Binding var anchorRequest: Int?
  let sendTick: Int
  let reduceMotion: Bool
  var startAtTop = false
  #if DEBUG
  var probe: ((ChatScrollMetrics) -> Void)?
  #endif
  @ViewBuilder var content: () -> Content

  @State private var position = ScrollPosition(edge: .bottom)
  @State private var sendPending = false
  @State private var sticking = true
  @State private var userScrolling = false

  var body: some View {
    ScrollViewReader { proxy in
      scroll
        .onChange(of: anchorRequest) { _, id in
          guard let id else { return }
          anchorRequest = nil
          sticking = false
          proxy.scrollTo(id, anchor: .top)
        }
    }
  }

  private var scroll: some View {
    ScrollView {
      content()
    }
    .scrollPosition($position)
    .defaultScrollAnchor(.bottom, for: .initialOffset)
    .defaultScrollAnchor(.bottom, for: .sizeChanges)
    .scrollDismissesKeyboard(.interactively)
    .onScrollGeometryChange(for: Bool.self) { geometry in
      geometry.contentOffset.y + geometry.contentInsets.top > 1
    } action: { _, under in
      scrolledUnder = under
    }
    .scrollEdgeEffectHiddenIfAvailable()
    .overlay(alignment: .bottom) {
      if !atBottom {
        JumpToLatestButton {
          sticking = true
          withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) {
            position.scrollTo(edge: .bottom)
          }
        }
      }
    }
    .task {
      guard startAtTop else { return }
      try? await Task.sleep(nanoseconds: 900_000_000)
      sticking = false
      position.scrollTo(edge: .top)
    }
    .onChange(of: sendTick) { _, _ in sendPending = true }
    .onScrollPhaseChange { _, phase in
      userScrolling = phase == .interacting || phase == .decelerating
    }
    .onScrollGeometryChange(for: ChatScrollMetrics.self) { geometry in
      ChatScrollMetrics(
        offset: geometry.visibleRect.minY, content: geometry.contentSize.height,
        container: geometry.visibleRect.height)
    } action: { old, new in
      #if DEBUG
      probe?(new)
      #endif
      var stick = ChatScrollFollow.sticks(sticking: sticking, old: old, new: new, userScrolling: userScrolling)
      let sent = sendPending && new.content > old.content
      if sent { sendPending = false; stick = true }
      if stick != sticking { sticking = stick }
      let held = new.isNearBottom || stick
      if atBottom != held { atBottom = held }
      guard sent || ChatScrollFollow.shouldFollowEnd(sticking: stick, userScrolling: userScrolling, new: new)
        || ChatScrollFollow.shouldJumpToEnd(old: old, new: new, sendPending: false)
      else { return }
      position.scrollTo(edge: .bottom)
    }
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: atBottom)
  }
}

extension View {
  @ViewBuilder fileprivate func scrollEdgeEffectHiddenIfAvailable() -> some View {
    if #available(iOS 26.0, *) { scrollEdgeEffectHidden(true, for: .all) } else { self }
  }
}

/// Sits at the top of a transcript that has older blocks than the window shows.
private struct EarlierMessagesButton: View {
  let action: () -> Void

  var body: some View {
    Button(action: action) {
      Text("Earlier messages")
        .font(.chat(.footnote).weight(.medium))
        .foregroundStyle(TetherColors.textSecondary)
        .frame(maxWidth: .infinity, minHeight: 36)
    }
    .buttonStyle(.plain)
    .accessibilityIdentifier("chatEarlierMessages")
    #if DEBUG
    .task {
      guard ChatFixture.autoEarlier else { return }
      try? await Task.sleep(nanoseconds: 2_500_000_000)
      action()
    }
    #endif
  }
}
