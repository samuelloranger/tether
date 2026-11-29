import Foundation

/// A subagent's chat as transcript items, for the screen that opens onto one: the brief it was
/// given, then its prose, reasoning and tool calls in order, then its report unless a message said it.
enum SubagentTranscript {
  static func items(for call: ChatToolCall) -> [ChatItem] {
    var kinds: [ChatItem.Kind] = []
    if let brief = call.subagent?.prompt, !brief.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
      kinds.append(.user(text: brief, offset: 0))
    }
    var shown = Set<String>()
    var said = Set<String>()
    for entry in call.log ?? [] {
      switch entry {
      case let .message(text, messageId):
        kinds.append(.assistant(text: text, messageId: messageId))
        said.insert(text.trimmingCharacters(in: .whitespacesAndNewlines))
      case let .thought(text):
        kinds.append(.thought(text: text))
      case let .tool(id):
        guard let child = call.children.first(where: { $0.id == id }), shown.insert(id).inserted else { continue }
        kinds.append(.tool(child))
      }
    }
    // Rows from before the log, or children nested by a path that kept no order, still show.
    for child in call.children where !shown.contains(child.id) {
      kinds.append(.tool(child))
    }
    // The report is usually the subagent's last message; it is added only when no message carried it.
    if call.subagent?.background != true, let report = call.text,
      ChatToolDetail.hasContent(text: report, rawOutput: nil),
      !said.contains(report.trimmingCharacters(in: .whitespacesAndNewlines))
    {
      kinds.append(.assistant(text: report, messageId: nil))
    }
    return kinds.enumerated().map { ChatItem(id: $0.offset, kind: $0.element) }
  }
}
