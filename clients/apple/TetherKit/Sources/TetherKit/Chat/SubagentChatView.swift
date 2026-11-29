import SwiftUI

struct SubagentSelection: Identifiable, Equatable {
  var id: String
}

private struct ChatOpenSubagentKey: EnvironmentKey {
  static let defaultValue: ((String) -> Void)? = nil
}

extension EnvironmentValues {
  /// Set by the chat screen: opens a subagent launch row's own chat by call id.
  var chatOpenSubagent: ((String) -> Void)? {
    get { self[ChatOpenSubagentKey.self] }
    set { self[ChatOpenSubagentKey.self] = newValue }
  }
}

/// The subagents still at work, under the chat's header; each chip opens that subagent's chat.
struct ChatSubagentStrip: View {
  let calls: [ChatToolCall]
  let open: (String) -> Void

  var body: some View {
    ScrollView(.horizontal, showsIndicators: false) {
      HStack(spacing: 6) {
        ForEach(calls, id: \.id) { call in
          Button { open(call.id) } label: {
            HStack(spacing: 6) {
              ProgressView().controlSize(.mini).tint(TetherColors.textFaint)
              Text(call.subagentTitle).font(.chat(.caption)).foregroundStyle(TetherColors.textSecondary)
                .lineLimit(1).truncationMode(.tail)
            }
            .padding(.horizontal, 10).frame(height: 28)
            .frame(maxWidth: 220)
            .background(TetherColors.surface, in: Capsule())
            .overlay(Capsule().stroke(TetherColors.border, lineWidth: 1))
            .frame(minHeight: 36)
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel("Subagent running: \(call.subagentTitle)")
          .accessibilityHint("Opens its chat")
        }
      }
      .padding(.horizontal, 12)
    }
    .accessibilityElement(children: .contain)
    .accessibilityIdentifier("chatSubagentStrip")
  }
}

/// A subagent's own chat, read only: the brief, its prose and reasoning, every tool call with its
/// output or diff, live while it runs.
struct SubagentChatView: View {
  @Bindable var model: ChatSessionModel
  let callId: String
  @Environment(\.dismiss) private var dismiss
  @State private var expanded: Set<Int> = []

  var body: some View {
    let call = model.subagentCall(callId)
    VStack(spacing: 0) {
      header(call)
      if let call {
        transcript(call)
      } else {
        Text("This subagent is no longer in the chat.")
          .font(.chat(.footnote)).foregroundStyle(TetherColors.textSecondary).padding(16)
          .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
      }
    }
    .background(TetherColors.background.ignoresSafeArea())
    // A nested subagent lives inside its parent's chat; its row has no chat of its own to open.
    .environment(\.chatOpenSubagent, nil)
    .presentationDetents([.large])
    .presentationDragIndicator(.visible)
    .presentationBackground(TetherColors.background)
    .accessibilityIdentifier("subagentChat")
  }

  private func header(_ call: ChatToolCall?) -> some View {
    HStack(spacing: 10) {
      Image(systemName: "arrow.triangle.branch").font(.chat(.footnote)).foregroundStyle(TetherColors.textFaint)
        .accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 1) {
        Text(call?.subagentTitle ?? "Subagent")
          .font(.chat(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.textPrimary).lineLimit(1)
          .accessibilityAddTraits(.isHeader)
        if let call {
          Text(Self.subtitle(call)).font(.chat(.caption)).foregroundStyle(TetherColors.textSecondary).lineLimit(1)
        }
      }
      .frame(maxWidth: .infinity, alignment: .leading)
      Button("Done") { dismiss() }
        .font(.chat(.subheadline).weight(.semibold)).foregroundStyle(TetherColors.textPrimary)
        .frame(minWidth: 44, minHeight: 44)
        .macShortcut(.cancelAction)
        .accessibilityIdentifier("subagentChatDone")
    }
    .padding(.leading, 16).padding(.trailing, 10).padding(.top, 8)
    .overlay(alignment: .bottom) { Rectangle().fill(TetherColors.border).frame(height: 0.5) }
  }

  static func subtitle(_ call: ChatToolCall) -> String {
    var parts: [String] = []
    if let model = call.subagent?.model, !model.isEmpty { parts.append(model) }
    if call.subagent?.background == true { parts.append("background") }
    parts.append(call.isActive ? "working" : call.status == .failed ? "failed" : "done")
    return parts.joined(separator: " \u{00B7} ")
  }

  private func transcript(_ call: ChatToolCall) -> some View {
    let items = SubagentTranscript.items(for: call)
    return ScrollView {
      LazyVStack(alignment: .leading, spacing: 12) {
        if items.isEmpty {
          Text("Nothing yet.").font(.chat(.footnote)).foregroundStyle(TetherColors.textFaint)
        }
        ForEach(ChatGrouping.blocks(items)) { block in
          switch block {
          case let .item(item):
            ChatItemRow(
              item: item, cwd: model.cwd, expanded: expanded.contains(item.id), toggle: { toggle(item.id) },
              selectionEnabled: !call.isActive, host: model.hostLabel, agent: model.agent
            )
            .equatable()
          case let .tools(entries):
            ToolGroupView(
              items: entries, cwd: model.cwd, expandedIDs: expanded.intersection(entries.map(\.id)), toggle: toggle
            )
            .equatable()
          }
        }
        if call.isActive {
          WorkingIndicator(activity: call.children.last(where: \.isRunning)?.displayTitle)
        }
      }
      .frame(maxWidth: .infinity, alignment: .leading)
      .padding(.horizontal, 16).padding(.vertical, 12)
    }
    .modifier(FollowEndFromTop())
  }

  private func toggle(_ id: Int) {
    if expanded.contains(id) { expanded.remove(id) } else { expanded.insert(id) }
  }
}

/// A short chat starts at the top; a long one opens at its end and follows it as it grows.
private struct FollowEndFromTop: ViewModifier {
  func body(content: Content) -> some View {
    if #available(iOS 18.0, *) {
      content.defaultScrollAnchor(.bottom).defaultScrollAnchor(.top, for: .alignment)
    } else {
      content.defaultScrollAnchor(.bottom)
    }
  }
}
