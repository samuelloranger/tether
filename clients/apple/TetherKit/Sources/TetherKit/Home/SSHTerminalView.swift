import SwiftUI
import UIKit
import UniformTypeIdentifiers
import PhotosUI

/// The terminal screen: header + slide-over session sidebar + terminal, backed by
/// SSH + zmx. Home is reached from the bottom of the sidebar.
public struct SSHTerminalView: View {
  @Bindable var controller: SSHTerminalController
  var preferences: AppPreferences
  var onHome: () -> Void
  /// Set on Mac: `controller` is then the active tab's.
  private let tabs: MacSessionTabs?
  private let questionRunner: NotificationActionRunner?
  @State private var answering: AgentQuestionTarget?

  @State private var focused = false
  @State private var accessory = TerminalAccessoryModel()
  @State private var drawerOpen = false
  @State private var containerWidth: CGFloat = 0
  /// Opening the drawer takes the keyboard; closing it hands it back.
  @State private var focusedBeforeDrawer = false
  /// Live horizontal drag on the drawer, `nil` when no finger is on it.
  @State private var dragTranslation: CGFloat?
  @State private var showSettings = false
  @State private var showGit = false
  /// Set by a row's Git menu item; nil means the open chat's folder, else the attached session.
  @State private var gitOverride: GitTarget?
  @State private var collapsedProjects: Set<String> = []
  @State private var showingArchive = false
  @State private var chatActions: DrawerChatRow?
  @State private var renamingChat: DrawerChatRow?
  @State private var chatNewTitle = ""
  @State private var archivedChat: DrawerChatRow?
  @State private var quotaDetail: String?
  @State private var pendingContinue: PendingContinue?
  @State private var selectionText: String?
  /// The one destructive route: every "kill" entry point sets this, and the
  /// single confirmation dialog is the only thing that acts on it.
  @State private var pendingKill: String?
  @State private var pendingChatKill: DrawerChatRow?
  /// The main area: the terminal, or a chat swapped in over it. The terminal stays attached under a chat.
  @State private var content = DrawerContent()
  /// Chats kept connected while another chat or the terminal is in front.
  @State private var liveChats = LiveChatModels()
  @State private var showNewChat = false
  @State private var newChatMode: NewChatSheet.Mode = .new
  @State private var newChatAgent: ChatAgentProfile?
  @State private var newChatOptionsOpen = false
  @State private var newChatBrowseFolders = false
  @State private var newChatChanges: [String: String] = [:]
  /// A project's + sets the New chat sheet's folder; nil uses the attached session's.
  @State private var newChatFolder: String?
  @State private var showFileImporter = false
  @State private var showHistory = false
  @State private var showPhotoPicker = false
  @State private var photoItem: PhotosPickerItem?
  @State private var showCopyConfirmation = false
  @State private var promptNotice: String?
  /// Bumped per bell that should flash; drives the flash's keyframes.
  @State private var bellFlashes = 0
  @Environment(\.scenePhase) private var scenePhase
  @State private var backgroundDetach = BackgroundDetach()
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.dynamicTypeSize) private var dynamicTypeSize
  /// The drawer holds text, so it grows with it — but never past the screen.
  @ScaledMetric(relativeTo: .body) private var drawerWidth: CGFloat = 280
  @ScaledMetric(relativeTo: .title3) private var tapTarget: CGFloat = 40
  /// Four scaled targets plus the title are wider than a phone at accessibility sizes, and an oversize
  /// header widens the whole screen (the drawer slides off its left edge).
  private var headerTapTarget: CGFloat { min(tapTarget, 44) }
  /// The drawer header stacks at accessibility sizes, but three uncapped targets still outgrew the panel.
  private var drawerTapTarget: CGFloat { min(max(44, tapTarget), 56) }
  @ScaledMetric(relativeTo: .caption2) private var lampSize: CGFloat = 9
  @ScaledMetric(relativeTo: .caption2) private var glyphSlot: CGFloat = 14

  public init(
    controller: SSHTerminalController, preferences: AppPreferences,
    questionRunner: NotificationActionRunner? = nil, tabs: MacSessionTabs? = nil, onHome: @escaping () -> Void
  ) {
    self.tabs = tabs
    self.controller = controller
    self.preferences = preferences
    self.questionRunner = questionRunner
    self.onHome = onHome
  }

  public var body: some View {
    presentations(core)
  }

  // Split from `presentations` so the type checker keeps up with the modifier chain.
  private var core: some View {
    layers
    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { containerWidth = $0 }
    .overlay(alignment: .bottom) {
      transferBanner.animation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion), value: controller.transfer)
    }
    .copyConfirmation(isPresented: $showCopyConfirmation)
    .overlay(alignment: .top) {
      if let promptNotice {
        transferPill { Label(promptNotice, systemImage: "text.line.first.and.arrowtriangle.forward") }
          .padding(.top, 56)
          .onTapGesture { self.promptNotice = nil }
          .task(id: promptNotice) {
            try? await Task.sleep(nanoseconds: 2_500_000_000)
            self.promptNotice = nil
          }
      }
    }
    .overlay {
      if tabs == nil { drawerGestures }
    }
    .sensoryFeedback(trigger: controller.status) {
      switch controller.status {
      case .connected: .success
      case .disconnected: .warning
      case .failed: .error
      case .connecting: nil
      }
    }
    .sensoryFeedback(trigger: controller.transfer) {
      switch controller.transfer {
      case .sent: .success
      case .failed: .error
      case .idle, .sending: nil
      }
    }
    .sensoryFeedback(.selection, trigger: controller.attach)
    .fileImporter(isPresented: $showFileImporter, allowedContentTypes: [.item]) { result in
      guard case let .success(url) = result else { return }
      let stop = url.startAccessingSecurityScopedResource()
      let data = try? Data(contentsOf: url)
      if stop { url.stopAccessingSecurityScopedResource() }
      guard let data else { return }
      Task { await controller.sendFile(data: data, filename: url.lastPathComponent) }
    }
    .photosPicker(isPresented: $showPhotoPicker, selection: $photoItem, matching: .any(of: [.images, .videos]))
    .onChange(of: photoItem) { _, item in
      guard let item else { return }
      Task {
        defer { photoItem = nil }
        await send(item)
      }
    }
    .task(id: ObjectIdentifier(controller)) {
      if tabs == nil {
        controller.startNetworkWatch()
        await controller.connect()
      }
      #if DEBUG
      if ProcessInfo.processInfo.environment["TETHER_SSH_DRAWER"] != nil { drawerOpen = true }
      await applyDebugDrawerMode()
      if ProcessInfo.processInfo.environment["TETHER_SSH_GIT"] != nil { showGit = true }
      if let name = ProcessInfo.processInfo.environment["TETHER_SSH_SENDFILE"] {
        await controller.sendFile(data: Data("tether upload test\n".utf8), filename: name)
      }
      #endif
    }
    .task(id: "\(ObjectIdentifier(controller).hashValue)-\(scenePhase == .active && controller.status == .connected)") {
      while !Task.isCancelled, scenePhase == .active, controller.status == .connected {
        await controller.refreshAgentStatus()
        await controller.refreshChats()
        await controller.refreshProjects()
        try? await Task.sleep(nanoseconds: 5_000_000_000)
      }
    }
    .onChange(of: scenePhase) { _, phase in
      switch phase {
      case .active:
        if let tabs {
          tabs.enterForeground()
          refocusOnMac()
        } else {
          backgroundDetach.end(controller: controller)
          liveChats.sceneBecameActive()
          Task { await controller.enterForeground() }
        }
      case .background:
        // A hidden or minimized Mac window is still a desktop terminal: nothing detaches.
        if tabs == nil {
          liveChats.sceneEnteredBackground()
          backgroundDetach.begin(controller: controller)
        }
      default:
        break
      }
    }
    .onDisappear { liveChats.leaveAll() }
    .task(id: scenePhase == .active) {
      guard let tabs, scenePhase == .active else { return }
      while !Task.isCancelled {
        await tabs.refresh()
        try? await Task.sleep(nanoseconds: 10_000_000_000)
      }
    }
    .onChange(of: controller.status) { _, status in
      if status == .connected, let tabs { Task { await tabs.refresh() } }
    }
    .onChange(of: windowTitle, initial: true) { _, title in
      if tabs != nil { MacWindowTitle.set(title) }
    }
    .onChange(of: controller.hasSession) { _, has in
      if !has && !TetherPlatform.isMac { focused = false }
    }
    .task(id: "usage-\(drawerOpen)-\(scenePhase == .active)-\(controller.status == .connected)") {
      guard drawerOpen, scenePhase == .active, controller.status == .connected else { return }
      try? await Task.sleep(nanoseconds: Self.drawerSlideTime)
      while !Task.isCancelled {
        await controller.refreshPlanUsage()
        try? await Task.sleep(nanoseconds: 120_000_000_000)
      }
    }
    .onChange(of: controller.planUsage.subscriptions.map(\.id)) { _, ids in
      if let id = quotaDetail, !ids.contains(id) { quotaDetail = nil }
    }
    .onChange(of: drawerOpen) { _, open in
      if open { focusedBeforeDrawer = focused } else if focusedBeforeDrawer, !content.showsChat { focused = true }
    }
    .onChange(of: controller.requestedChat, initial: true) { _, name in
      guard let name else { return }
      controller.requestedChat = nil
      openChat(ChatRoute.opening(
        name: name, chats: controller.chats, journal: UserDefaultsChatJournalStore(name: name).load(),
        localAgent: controller.chatTitles.agent(for: name)))
    }
    .onChange(of: controller.sessionSwitches) { _, _ in
      if content.showsChat { showTerminal() }
    }
    .onChange(of: drawerProgress > 0 || content.showsChat, initial: true) { _, hidden in accessory.visible = !hidden }
    .onChange(of: modalOpen) { _, open in
      guard tabs != nil else { return }
      if open { focused = false } else { refocusOnMac() }
    }
    .onChange(of: ObjectIdentifier(controller)) { refocusOnMac() }
    .onAppear { refocusOnMac() }
    .focusedSceneValue(\.terminalMenuActions, menuActions)
  }

  /// The screen's layers; `core` adds the modifiers, which keeps each expression small enough for older compilers.
  private var layers: some View {
    ZStack(alignment: .leading) {
      terminalStack
        .opacity(content.showsChat ? 0 : 1)
        .allowsHitTesting(!content.showsChat)
        .accessibilityHidden(content.showsChat)
        .ignoresSafeArea(.keyboard, edges: content.showsChat ? .bottom : [])
      if let route = content.chat {
        EmbeddedChat(
          model: liveChats.model(for: route, fresh: content.fresh) { controller.makeChatModel(route: route) },
          folder: route.cwd,
          controller: controller, needsYou: drawerNeedsYou, onSessions: { setDrawer(open: true) },
          onContinueInTerminal: { id, cwd in await continueInTerminal(chat: route.name, sessionId: id, cwd: cwd) },
          onOpenChat: openChat)
          .revealedAfterFirstFrame(reduceMotion: reduceMotion) { setDrawer(open: false) }
          .id(content.viewID)
          .transition(.asymmetric(insertion: .identity, removal: .opacity))
      }
      if drawerProgress > 0 {
        Color.black.opacity(0.6 * min(drawerProgress, 1)).ignoresSafeArea()
          .onTapGesture { setDrawer(open: false) }
          .transition(.opacity)
      }
      // Always mounted, parked off the leading edge: building the panel on open cost the slide its
      // first frames, so it appeared already open.
      drawer
        // Past fully open the panel stretches rather than tearing away from
        // the edge, so the pull still reads as the finger being heard.
        .frame(width: panelWidth * max(1, drawerProgress))
        // Reduce Motion: a settled panel fades in place; only a drag moves it.
        .offset(x: reduceMotion && dragTranslation == nil ? 0 : -panelWidth * (1 - min(drawerProgress, 1)))
        .opacity(reduceMotion ? min(drawerProgress, 1) : 1)
        .allowsHitTesting(drawerProgress > 0)
        .accessibilityHidden(drawerProgress == 0)
    }
  }

  private var quotaSubscription: Binding<ChatUsageSubscription?> {
    Binding(
      get: { quotaDetail.flatMap { id in controller.planUsage.subscriptions.first { $0.id == id } } },
      set: { if $0 == nil { quotaDetail = nil } })
  }

  private func presentations(_ base: some View) -> some View {
    base
    .sheet(item: quotaSubscription) { subscription in
      ChatQuotaDetailView(subscription: subscription, host: controller.title, onClose: { quotaDetail = nil })
        .presentationDetents([.medium, .large])
    }
    .sheet(item: $answering, onDismiss: { Task { await controller.refreshAgentStatus() } }) { target in
      if let questionRunner {
        AgentQuestionSheet(target: target, runner: questionRunner) { answering = nil }
      }
    }
    .sheet(isPresented: $showSettings) {
      TerminalSettingsSheet(preferences: preferences) { showSettings = false }
        .macSheetSize(width: 560, height: 680)
    }
    .sheet(isPresented: $showNewChat, onDismiss: { newChatFolder = nil }) {
      NewChatSheet(
        initialFolder: newChatFolder ?? controller.activeSessionCwd ?? "~",
        hostName: controller.title,
        initialMode: newChatMode,
        initialAgent: newChatAgent,
        initiallyOpenOptions: newChatOptionsOpen,
        initiallyBrowseFolders: newChatBrowseFolders,
        initialChanges: newChatChanges,
        storedDefaults: { ChatOptionDefaultsStore().stored(agent: $0.key) },
        cachedOptions: { controller.cachedOptions(agent: $0) },
        onAgentPicked: { ChatLastAgentStore().set($0) },
        checkAgents: { await controller.unavailableAgents() },
        checkFolder: { await controller.chatFolder($0, create: $1) },
        onStart: { folder, request in
          switch await controller.newChat(cwdText: folder, request: request) {
          case let .failed(message): return message
          case let .ready(route):
            showNewChat = false
            openChat(route)
            return nil
          }
        },
        loadSessions: { await controller.savedSessions(folderText: $0, agent: $1) },
        onContinue: { folder, session, request in
          switch await controller.continueChat(session: session, folderText: folder, request: request) {
          case let .failed(message): return message
          case let .ready(route):
            showNewChat = false
            openChat(route)
            return nil
          }
        },
        onDeleteSession: { _, session, agent in await controller.deleteSavedSession(session, agent: agent) },
        mcpStore: controller.mcpServerStore,
        loadVersions: { await controller.agentVersions() },
        onUpdateAgent: { await controller.updateAgent($0) },
        liveOptions: { await controller.liveOptions(folderText: $0, agent: $1) },
        managedStore: controller.managedAgents,
        onCancel: { showNewChat = false }
      )
    }
    .sheet(isPresented: $showGit, onDismiss: { gitOverride = nil; controller.setGitTarget(.session) }) {
      GitDiffView(controller: controller) { showGit = false }
        // Set again on appear: a sheet queued behind a chat's own Git sheet opens after that one reset it.
        .onAppear {
          controller.setGitTarget(gitOverride ?? content.chat.map { GitTarget.forChat(folder: $0.cwd) } ?? .session)
        }
        .macSheetSize(width: 900, height: 640, large: true)
    }
    .sheet(isPresented: $showHistory) {
      TerminalHistoryView(controller: controller, preferences: preferences) { showHistory = false }
        .macSheetSize(width: 900, height: 640, large: true)
    }
    .destructiveConfirmation(
      $pendingKill,
      title: { "Kill \($0)?" },
      actionLabel: "Kill session",
      message: "Everything running in this session stops."
    ) { name in
      if let tabs { tabs.kill(name) } else { Task { await controller.killSession(name) } }
    }
    .confirmationDialog(chatActions?.title ?? "Chat", isPresented: Binding(
      get: { chatActions != nil }, set: { if !$0 { chatActions = nil } }), titleVisibility: .visible
    ) {
      if let row = chatActions {
        Button(row.pinned ? "Unpin chat" : "Pin chat") { updateChat(row, patch: ["pinned": !row.pinned]) }
        Button("Rename…") { chatNewTitle = row.title; renamingChat = row }
        Button(row.archived ? "Restore chat" : "Archive chat") {
          updateChat(row, patch: ["archived": !row.archived], archive: !row.archived)
        }
        Button("Delete…", role: .destructive) { pendingChatKill = row }
      }
    }
    .alert("Rename chat", isPresented: Binding(get: { renamingChat != nil }, set: { if !$0 { renamingChat = nil } })) {
      TextField("Chat name", text: $chatNewTitle)
      Button("Save") {
        if let row = renamingChat { updateChat(row, patch: ["title": chatNewTitle.trimmingCharacters(in: .whitespacesAndNewlines)]) }
        renamingChat = nil
      }
      Button("Cancel", role: .cancel) { renamingChat = nil }
    }
    .alert(
      "Continue in a terminal?",
      isPresented: Binding(get: { pendingContinue != nil }, set: { if !$0 { pendingContinue = nil } })
    ) {
      Button("Continue") {
        guard let pending = pendingContinue else { return }
        pendingContinue = nil
        setDrawer(open: false)
        Task {
          if let reason = await continueInTerminal(chat: pending.chat, sessionId: pending.sessionId, cwd: pending.cwd) {
            promptNotice = reason
          }
        }
      }
      Button("Cancel", role: .cancel) { pendingContinue = nil }
    } message: {
      Text("The chat ends here and Claude Code picks the conversation up in a new terminal session.")
    }
    .destructiveConfirmation(
      $pendingChatKill,
      title: { "Delete \($0.title)?" },
      actionLabel: "Delete chat",
      message: "The agent stops and the conversation is removed from the host."
    ) { row in
      content.chatKilled(row.name)
      liveChats.leave(row.name)
      Task { await controller.killChat(row.name) }
    }
  }

  /// Two Claude Codes on one conversation would both write it, so the chat's agent ends first; if
  /// the host does not confirm that, the chat stays and the reason is returned for it to show.
  private func continueInTerminal(chat: String, sessionId: String, cwd: String) async -> String? {
    guard await controller.endChatAgent(chat) else {
      return "Couldn't end the chat on the host, so it stays here. Try again."
    }
    await controller.forgetChat(chat)
    liveChats.leave(chat)
    let name = "claude-" + String(sessionId.prefix(8))
    let command = ZmxSwitch.resumeCommand(sessionId: sessionId, cwd: cwd)
    showTerminal()
    if let tabs { tabs.open(name, running: command) } else { await controller.openSession(name, running: command) }
    return nil
  }

  private func openChat(_ route: ChatRoute) {
    controller.chatRestorationPending = false
    controller.chatTitles.lastOpenedChat = route.name
    focused = false
    focusedBeforeDrawer = false
    let before = content.viewID
    content.open(route)
    // A new chat closes the drawer once it has drawn (`revealedAfterFirstFrame`); the same one closes it now.
    if content.viewID == before { setDrawer(open: false) }
  }

  private func showTerminal() {
    controller.chatRestorationPending = false
    controller.chatTitles.lastOpenedChat = nil
    guard content.showsChat else { return }
    withAnimation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion)) { content.showTerminal() }
  }

  private var terminalStack: some View {
    VStack(spacing: 0) {
      header
      if let tabs {
        MacSessionStrip(tabs: tabs, onKill: { pendingKill = $0 })
      }
      ZStack {
        TetherSurfaceRepresentable(
          frames: controller.frames,
          sessionKey: controller.sessionKey,
          fontName: preferences.terminalFont.postScriptName,
          fontSize: preferences.terminalFontSize,
          lineSpacing: preferences.terminalLineSpacing,
          horizontalPadding: preferences.terminalPadding,
          cursorStyle: preferences.terminalCursorStyle,
          theme: preferences.terminalTheme,
          onGridSizeChange: { controller.updateGrid(cols: $0, rows: $1) },
          onGridSizeSettled: { controller.updateGridServer(cols: $0, rows: $1) },
          onCellPixelSize: { controller.updateCellPixelSize(width: $0, height: $1) },
          onScrollLines: { controller.scroll(lines: $0) },
          onTap: { focused = true },
          onSelectionText: { selectionText = $0 },
          onOpenURL: { UIApplication.shared.open($0) },
          // The file is on the host, not the phone: hand over its path instead.
          onOpenFile: { path, line, column in
            let location = LinkTarget.file(path: path, line: line, column: column).text
            acknowledgeCopy(location, announce: "Path copied", into: $showCopyConfirmation)
          },
          onCopyLink: { acknowledgeCopy($0, into: $showCopyConfirmation) },
          onMouseBytes: { controller.sendInput($0) },
          mouseMode: controller.mouseMode,
          mouseSgr: controller.mouseSgr,
          freezesGrid: drawerOpen || modalOpen || content.showsChat
        )
        .accessibilityIdentifier("sshTerminalSurface")
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(preferences.terminalTheme.backgroundColor)
        .onChange(of: preferences.terminalTheme.id) { controller.requestTheme(preferences.terminalTheme) }
        .id(ObjectIdentifier(controller))
        statusOverlay
        emptyStateOverlay
        bellFlashOverlay
      }
      .overlay(alignment: .bottom) { heldQuestionBanner }
      // Over the terminal, not above it: in the stack it took rows from the grid, and the
      // host saw a resize when it came and another when it expired.
      .overlay(alignment: .top) { agentAlertBanner }
      .frame(maxWidth: .infinity, maxHeight: .infinity)
      .onChange(of: controller.bellRings) { ringBell() }
      .onChange(of: preferences.keyBar, initial: true) { accessory.layout = preferences.keyBar }
      .onChange(of: preferences.compactKeys, initial: true) { accessory.compact = preferences.compactKeys }
      TerminalInputBridge(
        accessory: TetherPlatform.isMac ? AnyView(EmptyView()) : AnyView(
          TerminalAccessoryBar(
            model: accessory,
            onKey: { controller.sendInput($0) },
            onPaste: { controller.sendPaste($0) },
            onArrow: { controller.sendInput($0.escapeSequence) },
            onHideKeyboard: { focused = false }
          )
        ),
        // Kept while the drawer is open (dropping it resized the grid under the drawer), but
        // faded: it lives in the keyboard's window, so it would draw over the drawer.
        showsAccessory: !TetherPlatform.isMac,
        accessoryInteractive: drawerProgress == 0,
        compactAccessory: preferences.compactKeys,
        onSubmitBytes: submit,
        isFocused: $focused
      )
      .id(ObjectIdentifier(controller))
      .frame(height: 1)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .background(preferences.terminalTheme.backgroundColor.ignoresSafeArea())
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: controller.agentAlert?.id)
    .animation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion), value: controller.heldQuestion?.version)
  }

  /// A session or a chat other than the one on screen is waiting on an answer.
  private var drawerNeedsYou: Bool {
    controller.othersWaiting || DrawerChatRows.othersWaiting(chats: controller.chats, open: content.chat?.name)
  }

  private var header: some View {
    HStack(spacing: 4) {
      if tabs == nil {
        headerButton("line.3.horizontal", id: "sshTerminalDrawer",
                     label: drawerNeedsYou ? "Open session list, a session needs you" : "Open session list") {
          setDrawer(open: true)
        }
        .overlay(alignment: .topTrailing) {
          if drawerNeedsYou {
            Circle().fill(TetherColors.warning).frame(width: 8, height: 8).offset(x: -8, y: 8)
              .accessibilityHidden(true)
          }
        }
      }
      Circle().fill(lampColor).frame(width: min(lampSize, 12), height: min(lampSize, 12)).padding(.leading, tabs == nil ? 4 : 8)
        .scaleEffect(controller.status == .connected ? 1 : 1.12)
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 0) {
        Text(controller.title).font(.app(.subheadline).weight(.semibold))
          .foregroundStyle(TetherColors.textPrimary)
        HStack(spacing: 4) {
          Text(sessionLabel)
          Text("·")
          // State is spelled out as well as coloured — the lamp alone would be
          // invisible to Differentiate Without Color and to VoiceOver.
          Text(statusLabel).foregroundStyle(controller.status == .connected ? TetherColors.textSecondary : lampColor)
        }
        .font(.app(.caption))
        .foregroundStyle(TetherColors.textSecondary)
      }
      .padding(.leading, 6)
      .lineLimit(1)
      .accessibilityElement(children: .combine)
      .accessibilityLabel("\(controller.title), session \(controller.attach), \(statusLabel)")
      Spacer()
      headerButton("arrow.triangle.branch", id: "sshTerminalGit", label: "Git changes") { showGit = true }
      headerButton("gearshape", id: "sshTerminalSettings", label: "Terminal settings") { showSettings = true }
      Menu {
        Group {
          Button(action: newSession) { MenuLabel("New session", systemImage: "plus") }
          Button { showFileImporter = true } label: { MenuLabel("Send file…", systemImage: "square.and.arrow.up") }
          Button { showPhotoPicker = true } label: { MenuLabel("Send photo or video…", systemImage: "photo") }
          Button(action: copySelection) { MenuLabel("Copy selection", systemImage: "doc.on.doc") }
            .disabled(selectionText?.isEmpty ?? true)
          Button { showHistory = true } label: { MenuLabel("Terminal history", systemImage: "clock.arrow.circlepath") }
          Divider()
          Button { jump(.previous) } label: { MenuLabel("Previous prompt", systemImage: "chevron.up") }
          Button { jump(.next) } label: { MenuLabel("Next prompt", systemImage: "chevron.down") }
          Button(action: copyLastOutput) { MenuLabel("Copy last output", systemImage: "text.badge.checkmark") }
          Divider()
          Button(role: .destructive) { pendingKill = controller.attach } label: { MenuLabel("Kill \(controller.attach)", systemImage: "xmark.circle") }
        }
        .macMenuIcons()
      } label: {
        Image(systemName: "ellipsis").font(.app(.title3).weight(.semibold))
          .frame(width: headerTapTarget, height: headerTapTarget).contentShape(Rectangle())
      }
      .macPlainMenu()
      .accessibilityIdentifier("sshTerminalOverflow")
      .accessibilityLabel("More terminal actions")
      .help("More terminal actions")
      .accessibilityShowsLargeContentViewer()
    }
    .foregroundStyle(TetherColors.textPrimary)
    // A bar, like the system's: past this size the row outgrows the screen and widens every view under it
    // (the drawer measures its width from here). The buttons offer the Large Content Viewer instead.
    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
    // Behind the open drawer the header's controls recede instead of reading as a second set.
    .opacity(1 - 0.6 * min(drawerProgress, 1))
    .animation(TetherMotion.ui(TetherMotion.arrive, reduceMotion: reduceMotion), value: controller.status)
    .padding(.horizontal, 10).padding(.vertical, 6)
    // Up under the status bar too, or the strip there shows the terminal's colour.
    .background(TetherColors.surface.ignoresSafeArea(edges: .top))
    .overlay(alignment: .bottom) {
      if let progress = controller.terminalReport.progress { progressBar(progress) }
    }
  }

  private func progressBar(_ progress: TerminalProgress) -> some View {
    let tint: Color = switch progress.state {
    case .error: TetherColors.danger
    case .warning: TetherColors.warning
    case .normal, .indeterminate: TetherColors.textPrimary
    }
    return Group {
      if progress.state == .indeterminate {
        ProgressView().progressViewStyle(.linear)
      } else {
        ProgressView(value: Double(progress.percent), total: 100).progressViewStyle(.linear)
      }
    }
    .tint(tint)
    .scaleEffect(y: 0.6)
    .accessibilityElement()
    .accessibilityLabel(progress.state == .indeterminate ? "Working" : "Progress")
    .accessibilityValue(progress.state == .indeterminate ? "" : "\(progress.percent) percent")
    .accessibilityIdentifier("sshTerminalProgress")
  }

  private func headerButton(_ icon: String, id: String, label: String, action: @escaping () -> Void) -> some View {
    Button(action: action) {
      Image(systemName: icon).font(.app(.title3).weight(.semibold))
        .frame(width: headerTapTarget, height: headerTapTarget).contentShape(Rectangle())
    }
    .buttonStyle(TetherPressStyle())
    .accessibilityIdentifier(id)
    .accessibilityLabel(label)
    .help(label)
    .accessibilityShowsLargeContentViewer()
  }

  private var drawer: some View {
    let chatRows = DrawerLayout.waitingFirst(
      DrawerChatRows.rows(
        chats: controller.chats, titles: controller.chatTitles.titles(for: controller.chats.map(\.name)),
        agents: controller.chatTitles.agents(for: controller.chats.map(\.name)))
    ) { $0.state == .waiting }
    let sessions = DrawerLayout.waitingFirst(controller.sessions) { controller.agentStatuses[$0.name]?.state == .waiting }
    let folders = DrawerLayout.sessionFolders(controller.sessions)
    let visible = chatRows.filter { !$0.archived }
    let archived = chatRows.filter(\.archived)
    let groups = ChatOrganization.groups(chatRows, saved: controller.projects)
    let attention = ChatOrganization.attention(chatRows)
    let stacksFooter = DynamicTypeLayout.stacksVertically(for: dynamicTypeSize)
    let footer = VStack(spacing: 0) {
      if let archivedChat {
        HStack {
          Text("Chat archived").font(.app(.caption))
          Spacer()
          Button("Undo") { updateChat(archivedChat, patch: ["archived": false]); self.archivedChat = nil }
            .font(.app(.caption).weight(.semibold)).frame(minHeight: 44)
        }.padding(.horizontal, 16).background(TetherColors.surfaceRaised)
        .transition(.move(edge: .bottom).combined(with: .opacity))
      }
      if !controller.planUsage.subscriptions.isEmpty {
        Divider().overlay(TetherColors.border)
        ChatPlanUsageView(
          usage: controller.planUsage, loading: controller.planUsageLoading, host: controller.title,
          onSelect: { quotaDetail = $0 }
        ) {
          Task { await controller.refreshPlanUsage() }
        }
        // Its fixed-width quota columns would otherwise widen the whole panel past the screen edge.
        .frame(maxWidth: panelWidth)
        .clipped()
      }
      if !showingArchive {
        Button { withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { showingArchive = true } } label: {
          HStack { Label("Archived chats", systemImage: "archivebox"); Spacer(); Text("\(archived.count)") }
            .font(.app(.caption)).foregroundStyle(TetherColors.textSecondary).frame(minHeight: 44)
        }
        .padding(.horizontal, 12)
        .accessibilityIdentifier("drawerArchive")
      }
    }
    return VStack(alignment: .leading, spacing: 0) {
      drawerHeader(terminals: sessions.count, chats: visible.count)
      Divider().overlay(TetherColors.border)
      ScrollView {
        VStack(spacing: 8) {
          if !sessions.isEmpty { sectionHeader("Terminals", count: sessions.count) }
          ForEach(sessions) { sessionRow($0, folder: folders[$0.name]) }
          if sessions.isEmpty && chatRows.isEmpty && groups.isEmpty {
            Text("Nothing running yet. Use + to start a terminal or a chat.")
              .font(.app(.caption)).multilineTextAlignment(.leading)
              .foregroundStyle(TetherColors.textFaint).padding(.top, 4)
          }
          if showingArchive {
            Button { withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { showingArchive = false } } label: {
              Label("Archived chats", systemImage: "chevron.backward").font(.app(.subheadline).weight(.semibold))
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            }
            Text("History stays available. Archiving does not stop an agent.")
              .font(.app(.caption)).foregroundStyle(TetherColors.textSecondary)
            ForEach(archived) { chatRow($0) }
            if archived.isEmpty { Text("No archived chats.").font(.app(.caption)).foregroundStyle(TetherColors.textSecondary) }
          } else {
            if !attention.isEmpty {
              sectionHeader("Needs you · archived", count: attention.count)
              ForEach(attention) { chatRow($0) }
            }
            if !groups.isEmpty { sectionHeader("Projects", count: groups.count) }
            ForEach(groups) { group in
              projectHeader(group)
              if !collapsedProjects.contains(group.path) { ForEach(group.rows) { chatRow($0) } }
            }
          }
        }
        .padding(.horizontal, 12).padding(.bottom, 12)
        .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: sessions.map(\.name))
        .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: chatRows.map(\.id))
        // At accessibility sizes the footer scrolls with the list; pinned, it squeezed the list to nothing.
        if stacksFooter { footer }
      }
      if !stacksFooter { footer }
    }
    .frame(maxHeight: .infinity, alignment: .top)
    .background(TetherColors.background.ignoresSafeArea())
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: archivedChat)
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: controller.planUsage.subscriptions.map(\.id))
    .accessibilityIdentifier("sshSessionDrawer")
    .accessibilityAction(.escape) { setDrawer(open: false) }
  }

  private func projectHeader(_ group: ChatProjectGroup) -> some View {
    let collapsed = collapsedProjects.contains(group.path) && !group.rows.isEmpty
    return HStack(spacing: 0) {
      Button {
        withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) {
          if collapsedProjects.contains(group.path) { collapsedProjects.remove(group.path) }
          else { collapsedProjects.insert(group.path) }
        }
      } label: {
        HStack(spacing: 6) {
          DisclosureChevron(open: !collapsed, font: .system(size: 9, weight: .semibold), tint: TetherColors.textSecondary)
            .frame(width: 10)
            .opacity(group.rows.isEmpty ? 0 : 1)
          Image(systemName: "folder").font(.app(.caption)).foregroundStyle(TetherColors.textFaint)
          Text(group.title).font(.app(.caption).weight(.semibold)).lineLimit(1).layoutPriority(1)
          if let detail = group.detail {
            Text(detail).font(.app(.caption2)).foregroundStyle(TetherColors.textFaint)
              .lineLimit(1).truncationMode(.head)
          }
          Text("· \(group.rows.count)").font(.app(.caption)).foregroundStyle(TetherColors.textFaint)
          Spacer(minLength: 0)
          if group.needsYou && collapsed {
            Circle().fill(TetherColors.textPrimary).frame(width: 7, height: 7)
              .accessibilityLabel("A chat needs you")
          }
        }
        .foregroundStyle(TetherColors.textSecondary).frame(minHeight: 36).contentShape(Rectangle())
      }
      .buttonStyle(TetherPressStyle()).accessibilityLabel(group.path)
      .accessibilityValue(
        group.rows.isEmpty ? "no chats" : "\(group.rows.count) chat\(group.rows.count == 1 ? "" : "s"), \(collapsed ? "collapsed" : "expanded")")
      Button { startChat(in: group.path) } label: {
        Image(systemName: "plus").font(.app(.caption).weight(.semibold))
          .foregroundStyle(TetherColors.textSecondary)
          .frame(width: 36, height: 36).contentShape(Rectangle())
      }
      .buttonStyle(TetherPressStyle())
      .accessibilityLabel("New chat in \(group.title)")
      .help("New chat in \(group.title)")
      .accessibilityIdentifier("projectNewChat_\(group.title)")
    }
    .opacity(group.rows.isEmpty ? 0.55 : 1)
    .contextMenu {
      Button { startChat(in: group.path) } label: { Label("New chat here", systemImage: "plus.bubble") }
      Button {
        acknowledgeCopy(group.path, announce: "Folder copied", into: $showCopyConfirmation)
      } label: { Label("Copy folder", systemImage: "folder") }
      if group.rows.isEmpty {
        Button(role: .destructive) {
          Task { if let failure = await controller.removeProject(group.path) { promptNotice = failure } }
        } label: {
          Label("Remove project", systemImage: "minus.circle")
        }
      }
    }
  }

  private func startChat(in path: String) {
    newChatFolder = DrawerLayout.tildeFolder(path, user: controller.config.username)
    newChatMode = .new
    showNewChat = true
  }

  private var drawerStateLabel: String {
    if case .connected = controller.status { return "connected" }
    return statusLabel
  }

  @ViewBuilder private var drawerHeaderActions: some View {
    Button {
      setDrawer(open: false)
      onHome()
    } label: {
      Text("Switch").font(.app(.footnote).weight(.medium)).foregroundStyle(TetherColors.textSecondary)
        .lineLimit(1).fixedSize()
        .padding(.horizontal, 6).frame(minHeight: drawerTapTarget).contentShape(Rectangle())
    }
    .buttonStyle(TetherPressStyle())
    .accessibilityIdentifier("sshDrawerHome")
    .accessibilityLabel("Switch machine")
    .help("Switch machine")
    Button { showSettings = true } label: {
      Image(systemName: "gearshape").font(.app(.body).weight(.semibold)).foregroundStyle(TetherColors.textSecondary)
        .frame(width: drawerTapTarget, height: drawerTapTarget).contentShape(Rectangle())
    }
    .buttonStyle(TetherPressStyle())
    .accessibilityIdentifier("sshDrawerSettings")
    .accessibilityLabel("Settings")
    .help("Settings")
    Menu {
      Button(action: startNewTerminal) { Label("New terminal", systemImage: "terminal") }
        .accessibilityIdentifier("sshNewTerminal")
      Button { newChatMode = .new; showNewChat = true } label: { Label("New chat…", systemImage: "bubble.left") }
        .accessibilityIdentifier("sshNewChat")
      Button { newChatMode = .resume; showNewChat = true } label: {
        Label("Continue a chat…", systemImage: "arrow.counterclockwise")
      }
      .accessibilityIdentifier("sshContinueChat")
    } label: {
      Image(systemName: "plus").font(.app(.body).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
        .frame(width: drawerTapTarget, height: drawerTapTarget).contentShape(Rectangle())
    }
    .accessibilityIdentifier("sshNewSessionAdd")
    .accessibilityLabel("New terminal or chat")
    .help("New terminal or chat")
  }

  private func drawerHeader(terminals: Int, chats: Int) -> some View {
    let stacked = DynamicTypeLayout.stacksVertically(for: dynamicTypeSize)
    let titleRow: AnyLayout = stacked
      ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
      : AnyLayout(HStackLayout(spacing: 8))
    return VStack(alignment: .leading, spacing: 0) {
      titleRow {
        Text(controller.title).font(.app(.subheadline).weight(.semibold))
          .foregroundStyle(TetherColors.textPrimary).lineLimit(stacked ? 2 : 1)
          .frame(maxWidth: .infinity, alignment: .leading)
          .padding(.vertical, stacked ? 8 : 0)
        HStack(spacing: 8) {
          if stacked { Spacer(minLength: 0) }
          drawerHeaderActions
        }
      }
      HStack(alignment: .firstTextBaseline, spacing: 5) {
        Circle().fill(lampColor).frame(width: 6, height: 6).accessibilityHidden(true)
        Text(DrawerLayout.summary(state: drawerStateLabel, terminals: terminals, chats: chats))
          .font(.app(.caption)).foregroundStyle(TetherColors.textSecondary)
      }
      .padding(.bottom, 8)
      .accessibilityElement(children: .combine)
    }
    .padding(.leading, 14).padding(.trailing, 6).padding(.top, 4)
  }

  private func sectionHeader(_ title: String, count: Int) -> some View {
    HStack(spacing: 6) {
      Text(title).foregroundStyle(TetherColors.textSecondary)
      Text("\(count)").foregroundStyle(TetherColors.textFaint).monospacedDigit()
    }
    .font(.app(.caption).weight(.medium))
    .frame(maxWidth: .infinity, alignment: .leading)
    .padding(.horizontal, 2).padding(.top, 10)
    .accessibilityElement(children: .combine)
    .accessibilityAddTraits(.isHeader)
  }

  /// The one row shape for sessions and chats: the glyph and two lines on the left, only the kill control
  /// trailing. The kill control stays visible: keyboard and VoiceOver users never need the context menu,
  /// and a full-swipe kill would destroy work without a prompt.
  private func drawerRow<Main: View>(
    selected: Bool,
    killID: String, killLabel: String, killSymbol: String = "xmark", onKill: @escaping () -> Void,
    @ViewBuilder main: () -> Main
  ) -> some View {
    HStack(spacing: 6) {
      main()
      Button(action: onKill) {
        Image(systemName: killSymbol).font(.app(.footnote).weight(.semibold))
          .foregroundStyle(TetherColors.textFaint)
          .frame(width: 44, height: 44).contentShape(Rectangle())
      }
      .buttonStyle(TetherPressStyle())
      .padding(.trailing, -12).padding(.vertical, -6)
      .accessibilityIdentifier(killID)
      .accessibilityLabel(killLabel)
      .accessibilityHint("Asks to confirm first")
      .help(killLabel)
    }
    .padding(.horizontal, 12).padding(.vertical, 8)
    .modifier(DrawerRowChrome(selected: selected))
    .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: selected)
  }

  private func sessionRow(_ session: ZmxSession, folder: String?) -> some View {
    let isCurrent = controller.hasSession && session.name == controller.attach
    let isSelected = isCurrent && !content.showsChat
    let agent = controller.agentStatuses[session.name]
    let showsDetail = DynamicTypeLayout.showsDetail(for: dynamicTypeSize)
    let shownFolder = showsDetail ? folder : nil
    let hasStatus = agent != nil || isCurrent
    return drawerRow(
      selected: isSelected,
      killID: "zmxKill_\(session.name)", killLabel: "Kill session \(session.name)",
      onKill: { pendingKill = session.name }
    ) {
      Button {
        openSession(session.name)
      } label: {
        HStack(alignment: .top, spacing: 10) {
          VStack(alignment: .leading, spacing: 2) {
            Text(session.name).font(.app(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
              .lineLimit(1)
            if shownFolder != nil || hasStatus {
              HStack(spacing: 4) {
                if let shownFolder {
                  Text(shownFolder).foregroundStyle(TetherColors.textSecondary).lineLimit(1).truncationMode(.middle)
                  if hasStatus { Text("·").foregroundStyle(TetherColors.textFaint) }
                }
                if let agent {
                  TimelineView(.periodic(from: .now, by: 60)) { context in
                    AgentStatusTag(status: agent, now: context.date)
                  }
                  .fixedSize()
                } else if isCurrent {
                  Text("attached").foregroundStyle(TetherColors.textSecondary).fixedSize()
                }
              }
              .font(.app(.caption))
              .accessibilityHidden(true)
            }
          }
          Spacer(minLength: 4)
        }
        .contentShape(Rectangle())
      }
      .buttonStyle(TetherPressStyle())
      .accessibilityIdentifier("zmxSession_\(session.name)")
      .accessibilityLabel(sessionAccessibilityLabel(session, isCurrent: isCurrent))
      .accessibilityHint(isCurrent ? "Already attached" : "Attaches this session")
      .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
    .contextMenu {
      Button { openSession(session.name) } label: { Label("Open", systemImage: "terminal") }
      Button {
        acknowledgeCopy(session.name, announce: "Name copied", into: $showCopyConfirmation)
      } label: { Label("Copy name", systemImage: "doc.on.doc") }
      if let git = DrawerLayout.gitTarget(cwd: session.displayCwd, isAttached: isCurrent) {
        Button { openGit(git) } label: { Label("Git", systemImage: "arrow.triangle.branch") }
      }
      Button(role: .destructive) { pendingKill = session.name } label: { Label("Kill", systemImage: "xmark.circle") }
    }
  }

  private func openSession(_ name: String) {
    showTerminal()
    focusedBeforeDrawer = true
    Task { await controller.switchSession(to: name) }
    setDrawer(open: false)
  }

  /// The Git sheet over a row's folder, whichever session or chat is in front.
  private func openGit(_ target: GitTarget) {
    gitOverride = target
    showGit = true
  }

  private func chatSubtitle(_ row: DrawerChatRow, agentLabel: String?, folder: Bool) -> some View {
    HStack(spacing: 4) {
      if let agentLabel {
        Text(agentLabel).foregroundStyle(TetherColors.textSecondary).lineLimit(1).fixedSize()
        Text("·").foregroundStyle(TetherColors.textFaint)
      }
      if folder && !row.subtitle.isEmpty {
        Text(row.subtitle).foregroundStyle(TetherColors.textSecondary).lineLimit(1).truncationMode(.middle)
        Text("·").foregroundStyle(TetherColors.textFaint)
      }
      ChatStateTag(state: row.state)
    }
  }

  private func chatRow(_ row: DrawerChatRow) -> some View {
    let isSelected = content.isSelected(chat: row.name)
    let ended = row.state == .ended
    let showsDetail = DynamicTypeLayout.showsDetail(for: dynamicTypeSize)
    return drawerRow(
      selected: isSelected,
      killID: "chatActions_\(row.name)", killLabel: "Actions for \(row.title)", killSymbol: "ellipsis",
      onKill: { chatActions = row }
    ) {
      Button {
        openChat(controller.chatRoute(for: row))
      } label: {
        HStack(alignment: .top, spacing: 10) {
          ChatAgentMark(agent: row.agent, size: glyphSlot + 2)
            .opacity(ended ? 0.55 : 1)
            .frame(width: glyphSlot).padding(.top, 1)
            .accessibilityHidden(true)
          VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline, spacing: 5) {
              Text(row.title).font(.app(.subheadline).weight(.semibold))
                .foregroundStyle(ended ? TetherColors.textSecondary : TetherColors.textPrimary)
                .lineLimit(2).multilineTextAlignment(.leading)
              if row.pinned {
                Image(systemName: "pin.fill").font(.system(size: 9, weight: .semibold))
                  .foregroundStyle(TetherColors.textFaint).accessibilityHidden(true)
              }
            }
            Group {
              if let agentLabel = row.agentLabel, showsDetail {
                let fits = DrawerLayout.chatSubtitleFits
                ViewThatFits(in: .horizontal) {
                  chatSubtitle(row, agentLabel: fits[0].agentLabel ? agentLabel : nil, folder: fits[0].folder)
                    .fixedSize(horizontal: true, vertical: false)
                  chatSubtitle(row, agentLabel: fits[1].agentLabel ? agentLabel : nil, folder: fits[1].folder)
                    .fixedSize(horizontal: true, vertical: false)
                  // The last candidate is what ViewThatFits falls back to when nothing fits, so it must
                  // be able to shrink; fixed, it widened the whole drawer at the largest text sizes.
                  chatSubtitle(row, agentLabel: fits[2].agentLabel ? agentLabel : nil, folder: fits[2].folder)
                }
              } else {
                chatSubtitle(row, agentLabel: nil, folder: showsDetail)
              }
            }
            .font(.app(.caption))
            .accessibilityHidden(true)
          }
          Spacer(minLength: 4)
        }
        .contentShape(Rectangle())
      }
      .buttonStyle(TetherPressStyle())
      .accessibilityIdentifier("chatRow_\(row.name)")
      .accessibilityLabel(
        (["Chat \(row.title)", row.pinned ? "pinned" : nil, row.agentLabel, row.stateLabel, row.subtitle].compactMap { $0 }.filter { !$0.isEmpty })
          .joined(separator: ", "))
      .accessibilityHint(isSelected ? "Already open" : "Opens this chat")
      .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
    .contextMenu {
      Button { openChat(controller.chatRoute(for: row)) } label: { Label("Open", systemImage: "bubble.left") }
      Button {
        acknowledgeCopy(row.cwd, announce: "Folder copied", into: $showCopyConfirmation)
      } label: { Label("Copy folder", systemImage: "folder") }
      if let git = DrawerLayout.gitTarget(cwd: row.cwd, isAttached: false) {
        Button { openGit(git) } label: { Label("Git", systemImage: "arrow.triangle.branch") }
      }
      ContinueInTerminalItem(row: row) { pendingContinue = $0 }
      Button { updateChat(row, patch: ["pinned": !row.pinned]) } label: {
        Label(row.pinned ? "Unpin chat" : "Pin chat", systemImage: row.pinned ? "pin.slash" : "pin")
      }
      Button { chatNewTitle = row.title; renamingChat = row } label: { Label("Rename…", systemImage: "pencil") }
      Button { updateChat(row, patch: ["archived": !row.archived], archive: !row.archived) } label: {
        Label(row.archived ? "Restore chat" : "Archive chat", systemImage: row.archived ? "arrow.uturn.backward" : "archivebox")
      }
      Button(role: .destructive) { pendingChatKill = row } label: { Label("Delete", systemImage: "trash") }
    }
  }

  private func updateChat(_ row: DrawerChatRow, patch: [String: Any], archive: Bool = false) {
    Task {
      if let failure = await controller.organizeChat(row.name, patch: patch) { promptNotice = failure }
      else if archive {
        archivedChat = row
        try? await Task.sleep(for: .seconds(6))
        if archivedChat?.name == row.name { archivedChat = nil }
      }
    }
  }

  private func sessionAccessibilityLabel(_ session: ZmxSession, isCurrent: Bool) -> String {
    var parts = [session.name, isCurrent ? "attached" : "not attached"]
    if let agent = controller.agentStatuses[session.name] {
      parts.append("agent \(AgentStatusTag.label(for: agent, now: Date()))")
    }
    if DynamicTypeLayout.showsDetail(for: dynamicTypeSize) {
      parts.append(session.displayCwd)
      if session.clients > 0 { parts.append("\(session.clients) client\(session.clients == 1 ? "" : "s")") }
    }
    return parts.joined(separator: ", ")
  }

  private func send(_ item: PhotosPickerItem) async {
    let isVideo = MediaTransfer.isVideo(contentTypes: item.supportedContentTypes)
    await controller.sendPickedMedia(item, isVideo: isVideo)
  }

  private func startNewTerminal() {
    showTerminal()
    focusedBeforeDrawer = true
    Task { await controller.createSession(nextSessionName()) }
    setDrawer(open: false)
  }

  /// Folds latched Ctrl/Alt into typed input so the keyboard can produce Ctrl+C, Alt+B etc.
  private func submit(_ text: String) {
    let ctrl = accessory.ctrlArmed && TerminalKeyMap.ctrlFolded(text) != nil
    let alt = accessory.altArmed && text.count == 1
    guard ctrl || alt else {
      controller.sendInput(text)
      return
    }
    if ctrl { accessory.ctrlArmed = false }
    if alt { accessory.altArmed = false }
    controller.sendInput(TerminalKeyMap.modified(text, ctrl: ctrl, alt: alt))
  }

  private func newSession() {
    if let tabs { tabs.beginNewSession() } else {
      Task { await controller.createSession(nextSessionName()) }
    }
  }

  private func goToSession(_ name: String) {
    if let tabs { tabs.select(name) } else { Task { await controller.switchSession(to: name) } }
  }

  private var windowTitle: String { "\(controller.title) · \(controller.attach)" }

  private var modalOpen: Bool {
    showSettings || showGit || showHistory || showFileImporter || showPhotoPicker
      || pendingKill != nil || pendingChatKill != nil || showNewChat || answering != nil || tabs?.draftName != nil
  }

  /// A desktop terminal takes typing without a click. Flipped off and on because the
  /// bridge only reacts to a change of the binding.
  /// shortcut: an 80 ms timer stands in for a focus request the bridge can see (#396).
  private func refocusOnMac() {
    guard tabs != nil, !modalOpen else { return }
    focused = false
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) {
      if !modalOpen { focused = true }
    }
  }

  private var menuActions: TerminalMenuActions? {
    guard let tabs else { return nil }
    var actions = TerminalMenuActions()
    actions.newSession = { tabs.beginNewSession() }
    actions.selectSession = { tabs.selectIndex($0) }
    actions.nextSession = { tabs.step(1) }
    actions.previousSession = { tabs.step(-1) }
    actions.killSession = { pendingKill = tabs.state.active }
    actions.showHistory = { showHistory = true }
    // The menu bar's Git follows what is in front: a chat's folder, else the session's.
    actions.showGit = {
      if let route = content.chat { controller.setGitTarget(GitTarget.forChat(folder: route.cwd)) }
      showGit = true
    }
    actions.sendFile = { showFileImporter = true }
    actions.openSettings = { showSettings = true }
    actions.backToMachines = onHome
    actions.sessionCount = tabs.state.names.count
    return actions
  }

  #if DEBUG
  /// `TETHER_DEBUG_DRAWER`: `open` the drawer over the terminal, `chat` a chat swapped in,
  /// `chat-open` the drawer over that chat, `newchat` the folder sheet, `motion` a scripted run through the drawer
  /// and chat transitions for a screen recording.
  private func applyDebugDrawerMode() async {
    guard let mode = ProcessInfo.processInfo.environment["TETHER_DEBUG_DRAWER"] else { return }
    try? await Task.sleep(nanoseconds: 600_000_000)
    await controller.refreshSessions()
    let row = DrawerChatRows.rows(chats: controller.chats, titles: controller.chatTitles.titles(for: controller.chats.map(\.name)), agents: controller.chatTitles.agents(for: controller.chats.map(\.name))).first
    switch mode {
    case "chat", "chat-open":
      if let row { content.open(controller.chatRoute(for: row)) }
      if mode == "chat-open" { try? await Task.sleep(nanoseconds: 700_000_000); drawerOpen = true }
    case "projects-archive": showingArchive = true; drawerOpen = true
    case "projects-newchat": startChat(in: "/home/dev/notes")
    case "projects-collapsed":
      collapsedProjects = ["/home/dev/sites/rawkoon", "/home/dev/sites/tether"]
      drawerOpen = true
    case "newchat", "newchat-missing": showNewChat = true
    case "newchat-folders": newChatBrowseFolders = true; showNewChat = true
    case "newchat-claude", "newchat-codex-open", "newchat-opencode-first":
      newChatAgent = mode == "newchat-claude" ? ChatAgents.claude : mode == "newchat-codex-open" ? ChatAgents.codex : ChatAgents.opencode
      newChatOptionsOpen = mode != "newchat-claude"
      if mode == "newchat-codex-open" { newChatChanges = ["reasoning_effort": "high"] }
      showNewChat = true
    case "newchat-continue", "newchat-continue-empty", "newchat-continue-error", "newchat-continue-recent":
      newChatMode = .resume
      showNewChat = true
    case "motion":
      // Drives the real animated paths so a screen recording shows each transition.
      let rows = DrawerChatRows.rows(chats: controller.chats, titles: controller.chatTitles.titles(for: controller.chats.map(\.name)), agents: controller.chatTitles.agents(for: controller.chats.map(\.name)))
      let pause: UInt64 = 1_500_000_000
      setDrawer(open: true); try? await Task.sleep(nanoseconds: pause)
      if let first = rows.first { openChat(controller.chatRoute(for: first)) }; try? await Task.sleep(nanoseconds: pause)
      setDrawer(open: true); try? await Task.sleep(nanoseconds: pause)
      if rows.count > 1 { openChat(controller.chatRoute(for: rows[1])) }; try? await Task.sleep(nanoseconds: pause)
      setDrawer(open: true); try? await Task.sleep(nanoseconds: pause)
      withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { showingArchive = true }
      try? await Task.sleep(nanoseconds: pause)
      withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { showingArchive = false }
      try? await Task.sleep(nanoseconds: pause)
      let folders = ChatOrganization.groups(rows, saved: controller.projects).map(\.path)
      withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { collapsedProjects = Set(folders) }
      try? await Task.sleep(nanoseconds: pause)
      withAnimation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion)) { collapsedProjects = [] }
      try? await Task.sleep(nanoseconds: pause)
      setDrawer(open: false); showTerminal()
    case "pick": break
    default: drawerOpen = true
    }
  }
  #endif

  private func nextSessionName() -> String {
    var n = controller.sessions.count + 1
    let names = Set(controller.sessions.map(\.name))
    while names.contains("session-\(n)") { n += 1 }
    return "session-\(n)"
  }

  private var lampColor: Color {
    switch controller.status {
    case .connecting, .disconnected: return TetherColors.warning
    // Colour only when something is wrong; a healthy link is the quiet case.
    case .connected: return TetherColors.textFaint
    case .failed: return TetherColors.danger
    }
  }

  private var sessionLabel: String {
    if case .connected = controller.status, !controller.hasSession { return "no session" }
    return controller.terminalReport.title ?? controller.attach
  }

  private var statusLabel: String {
    SSHTerminalController.connectionCopy(
      status: controller.status, reachability: controller.reachability
    )?.shortLabel ?? "live"
  }

  /// The drag lives in UIKit (see `DrawerGestureHost`) and takes no touches itself;
  /// the header button stays the primary, assistive-tech route in.
  private var drawerGestures: some View {
    DrawerGestureHost(
      isOpen: { drawerOpen },
      onBegan: { dragTranslation = 0 },
      onChanged: { dragTranslation = $0 },
      onEnded: { translation, velocity in
        let open = DrawerDragDecision.settlesOpen(
          isOpen: drawerOpen, translationX: translation, velocityX: velocity, width: panelWidth)
        let wasOpen = drawerOpen
        withAnimation(TetherMotion.drawerSettle(reduceMotion: reduceMotion)) {
          dragTranslation = nil
          drawerOpen = open
        }
        if open, !wasOpen { refreshSessionsAfterSlide() }
      },
      onCancelled: {
        withAnimation(TetherMotion.drawerSettle(reduceMotion: reduceMotion)) { dragTranslation = nil }
      }
    )
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }

  /// At accessibility sizes the panel takes the screen minus a strip of scrim to tap shut.
  private var panelWidth: CGFloat {
    if dynamicTypeSize.isAccessibilitySize, containerWidth > 0 { return max(320, containerWidth - 44) }
    return min(max(drawerWidth, 320), 390)
  }

  /// Where the panel sits right now: the live drag if there is one, otherwise
  /// the settled state.
  private var drawerProgress: Double {
    guard let dragTranslation else { return drawerOpen ? 1 : 0 }
    return DrawerDragDecision.progress(isOpen: drawerOpen, translationX: dragTranslation, width: panelWidth)
  }

  private func setDrawer(open: Bool) {
    withAnimation(TetherMotion.drawerSettle(reduceMotion: reduceMotion)) {
      dragTranslation = nil
      drawerOpen = open
    }
    if open { refreshSessionsAfterSlide() }
  }

  /// How long the drawer takes to settle. Its contents refresh after that: a row redrawn mid-slide, outside
  /// the animation, jumps to where the panel ends up and slides no further.
  private static let drawerSlideTime: UInt64 = 350_000_000

  private func refreshSessionsAfterSlide() {
    Task {
      try? await Task.sleep(nanoseconds: Self.drawerSlideTime)
      await controller.refreshSessions()
    }
  }

  private func jump(_ direction: PromptJump) {
    Task {
      if await !controller.jumpToPrompt(direction) {
        await showPromptNotice(direction == .previous ? "No earlier prompt" : "No later prompt")
      }
    }
  }

  private func copyLastOutput() {
    Task {
      guard let output = await controller.lastCommandOutput() else {
        await showPromptNotice("No finished command to copy")
        return
      }
      acknowledgeCopy(output, into: $showCopyConfirmation)
    }
  }

  /// Prompt navigation reads the shell's OSC 133 marks; a shell that emits none finds nothing.
  private func showPromptNotice(_ message: String) async {
    promptNotice = PromptNotice.text(message, shellMarksPrompts: await controller.shellMarksPrompts())
  }

  private func copySelection() {
    guard let text = selectionText, !text.isEmpty else { return }
    acknowledgeCopy(text, into: $showCopyConfirmation)
  }

  @ViewBuilder
  private var agentAlertBanner: some View {
    if let alert = controller.agentAlert {
      AgentAlertBanner(
        alert: alert,
        onOpen: { goToSession(alert.session) },
        onDismiss: { controller.dismissAgentAlert() }
      )
      .transition(.opacity)
      .task(id: "\(alert.session)-\(alert.since.timeIntervalSince1970)") {
        guard let lifetime = alert.bannerLifetime else { return }
        try? await Task.sleep(nanoseconds: UInt64(lifetime * 1_000_000_000))
        controller.expireAgentAlert(alert)
      }
    }
  }

  @ViewBuilder
  private var heldQuestionBanner: some View {
    if questionRunner != nil, let question = controller.heldQuestion {
      HeldQuestionBanner(
        status: question,
        onAnswer: {
          answering = AgentQuestionTarget(
            link: SessionDeepLink(sessionId: question.session, identityName: question.hostLabel ?? controller.title),
            expect: AgentExpectation(state: question.state.rawValue, version: question.version)
          )
        },
        onDismiss: { controller.dismissHeldQuestion() }
      )
      .transition(TetherMotion.screenTransition(reduceMotion: reduceMotion))
    }
  }

  @ViewBuilder
  private var transferBanner: some View {
    switch controller.transfer {
    case .idle:
      EmptyView()
    case let .sending(name):
      transferPill { HStack(spacing: 8) { ProgressView().tint(TetherColors.textFaint); Text("Sending \(name)…") } }
    case let .sent(path):
      transferPill { Label("Sent to \(path)", systemImage: "checkmark.circle") }
        .task { try? await Task.sleep(nanoseconds: 2_500_000_000); controller.clearTransfer() }
    case let .failed(message):
      transferPill { Label(message, systemImage: "exclamationmark.triangle") }
        .onTapGesture { controller.clearTransfer() }
    }
  }

  private func transferPill(@ViewBuilder _ content: () -> some View) -> some View {
    content()
      .font(.caption.monospaced())
      .foregroundStyle(TetherColors.textPrimary)
      .padding(.horizontal, 14).padding(.vertical, 10)
      .background(TetherColors.surface.opacity(0.95), in: Capsule())
      .overlay(Capsule().strokeBorder(TetherColors.border))
      .padding(.bottom, 24).padding(.horizontal, 16)
      .shadow(radius: 8, y: 2)
      .transition(TetherMotion.screenTransition(reduceMotion: reduceMotion))
  }

  private static let bellHaptic = UIImpactFeedbackGenerator(style: .medium)

  private func ringBell() {
    let mode = preferences.bellMode
    if mode.haptic { Self.bellHaptic.impactOccurred() }
    if mode.flash { bellFlashes += 1 }
  }

  private var bellFlashOverlay: some View {
    let peak = reduceMotion ? 0.08 : 0.18
    return Color(uiColor: TerminalTheme.uiColor(preferences.terminalTheme.foreground))
      .keyframeAnimator(initialValue: 0.0, trigger: bellFlashes) { flash, opacity in
        flash.opacity(opacity)
      } keyframes: { _ in
        LinearKeyframe(peak, duration: 0.02)
        LinearKeyframe(0, duration: reduceMotion ? 0.3 : 0.15)
      }
      .allowsHitTesting(false)
      .accessibilityHidden(true)
  }

  /// One overlay for every not-connected state. The copy comes from the controller so
  /// a network blocker and an SSH failure can never be confused.
  @ViewBuilder
  private var statusOverlay: some View {
    if let copy = SSHTerminalController.connectionCopy(
      status: controller.status, reachability: controller.reachability, refusedHostKey: controller.refusedHostKey
    ) {
      VStack(spacing: 12) {
        switch copy.indicator {
        case .spinner:
          ProgressView().tint(TetherColors.textFaint)
        case let .warning(symbol):
          Image(systemName: symbol).font(.app(.largeTitle)).foregroundStyle(TetherColors.warning)
        case let .error(symbol):
          Image(systemName: symbol).font(.app(.largeTitle)).foregroundStyle(TetherColors.danger)
        }
        if let mismatch = copy.hostKeyMismatch {
          hostKeyMismatchDetail(mismatch)
        } else {
          Text(copy.message).font(.app(.footnote))
            .foregroundStyle(TetherColors.textSecondary).multilineTextAlignment(.center)
        }
        if copy.offersRetry {
          Button("Retry") { Task { await controller.connect(trigger: .manual) } }
            .font(.app(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.background)
            .padding(.horizontal, 20).padding(.vertical, 10)
            .background(TetherColors.textPrimary, in: Capsule())
            .buttonStyle(TetherPressStyle())
            .accessibilityIdentifier("sshTerminalRetry")
        }
      }
      .padding(24).frame(maxWidth: 320)
      .background(TetherColors.surface.opacity(0.95), in: RoundedRectangle(cornerRadius: 16))
      .transition(TetherMotion.screenTransition(reduceMotion: reduceMotion))
      .accessibilityElement(children: .contain)
      .accessibilityLabel(copy.message)
      .accessibilityIdentifier("sshTerminalStatus")
    }
  }

  private func hostKeyMismatchDetail(_ mismatch: SSHTerminalController.HostKeyRefusal) -> some View {
    VStack(alignment: .leading, spacing: 10) {
      Text("This host's key changed").font(.app(.headline)).foregroundStyle(TetherColors.textPrimary)
      Text("The key this host sent doesn't match the one Tether saved on the first connection, so it won't connect. If you didn't reinstall the host or change its key, someone may be intercepting the connection.")
        .font(.app(.footnote)).foregroundStyle(TetherColors.textSecondary)
      fingerprintRow("Expected", mismatch.expected)
      fingerprintRow("Received", mismatch.got)
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .accessibilityElement(children: .contain)
  }

  private func fingerprintRow(_ label: String, _ value: String) -> some View {
    VStack(alignment: .leading, spacing: 2) {
      Text(label).font(.app(.caption).weight(.medium)).foregroundStyle(TetherColors.textSecondary)
      Text(value).font(.footnote.monospaced())
        .foregroundStyle(TetherColors.textPrimary).textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
  }

  /// Shown while no zmx session is attached: the app never opens one by itself, so the
  /// terminal stays gated until the user picks a session here or starts one. It covers the
  /// whole grid — underneath is the bare login shell, or whatever the last session left behind.
  @ViewBuilder
  private var emptyStateOverlay: some View {
    if case .connected = controller.status, !controller.hasSession {
      ZStack {
        preferences.terminalTheme.backgroundColor
        emptyStateCard
      }
      .transition(.opacity)
    }
  }

  /// Newest first; the drawer has the rest.
  private var pickableSessions: [ZmxSession] {
    Array(controller.sessions.sorted { $0.created > $1.created }.prefix(6))
  }

  private var emptyStateCard: some View {
    let chats = DrawerLayout.waitingFirst(
      DrawerChatRows.rows(
        chats: controller.chats, titles: controller.chatTitles.titles(for: controller.chats.map(\.name)),
        agents: controller.chatTitles.agents(for: controller.chats.map(\.name)))
        .filter { $0.isRunning && !$0.archived }
    ) { $0.state == .waiting }
    return GeometryReader { geometry in
      ScrollView {
        VStack(spacing: 14) {
          Image(systemName: "terminal").font(.app(.largeTitle)).foregroundStyle(TetherColors.textSecondary)
          Text(controller.sessions.isEmpty && chats.isEmpty ? "No session on \(controller.title)" : "Open a session on \(controller.title)")
            .font(.app(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
            .multilineTextAlignment(.center)
          if controller.sessions.isEmpty && chats.isEmpty {
            Text("Nothing runs until you start one.")
              .font(.app(.caption)).foregroundStyle(TetherColors.textSecondary)
          } else {
            VStack(spacing: 6) {
              if !controller.sessions.isEmpty { sectionHeader("Terminals", count: controller.sessions.count) }
              ForEach(pickableSessions) { session in
                Button { goToSession(session.name) } label: {
                  VStack(alignment: .leading, spacing: 2) {
                    Text(session.name).font(.app(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
                    Text(session.displayCwd).font(.app(.caption))
                      .foregroundStyle(TetherColors.textSecondary).lineLimit(1).truncationMode(.head)
                  }
                  .frame(maxWidth: .infinity, alignment: .leading)
                  .padding(.horizontal, 12).padding(.vertical, 8)
                  .background(TetherColors.surfaceRaised, in: RoundedRectangle(cornerRadius: 12))
                }
                .buttonStyle(TetherPressStyle())
                .accessibilityIdentifier("sshEmptyStateSession_\(session.name)")
              }
              if controller.sessions.count > pickableSessions.count, tabs == nil {
                Button("All sessions") { setDrawer(open: true) }
                  .font(.app(.caption).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
              }
              if !chats.isEmpty {
                sectionHeader("Active chats", count: chats.count)
                ForEach(chats) { chatRow($0) }
              }
            }
          }
          Button("New session") {
            if let tabs { tabs.beginNewSession() } else {
              setDrawer(open: true)
            }
          }
          .font(.app(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.background)
          .padding(.horizontal, 20).padding(.vertical, 10)
          .background(TetherColors.textPrimary, in: Capsule())
          .buttonStyle(TetherPressStyle())
          .accessibilityIdentifier("sshEmptyStateNew")
        }
        .padding(.horizontal, 20).padding(.vertical, 28).frame(maxWidth: 460)
        .background(TetherColors.surface, in: RoundedRectangle(cornerRadius: 22))
        .padding(.horizontal, 16).padding(.vertical, 24)
        .frame(maxWidth: .infinity, minHeight: geometry.size.height)
      }
    }
  }
}

/// A drawer row's fill: only the open row is marked.
private struct DrawerRowChrome: ViewModifier {
  let selected: Bool

  func body(content: Content) -> some View {
    let shape = RoundedRectangle(cornerRadius: 12)
    // The state words carry "needs you" and "ended"; the row only marks what is open.
    content
      .background(selected ? TetherColors.surfaceRaised : .clear, in: shape)
      .contentShape(shape)
  }
}

private struct PendingContinue: Equatable {
  let chat: String
  let sessionId: String
  let cwd: String
}

/// Reads the chat's journal only when the context menu is built, not on every drawer frame.
private struct ContinueInTerminalItem: View {
  let row: DrawerChatRow
  let onContinue: (PendingContinue) -> Void

  var body: some View {
    if let id = DrawerLayout.resumableSessionId(row, journal: UserDefaultsChatJournalStore(name: row.name).load()) {
      Button { onContinue(PendingContinue(chat: row.name, sessionId: id, cwd: row.cwd)) } label: {
        Label("Continue in terminal", systemImage: "terminal")
      }
    }
  }
}
