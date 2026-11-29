import SwiftUI

/// Which transcript rows animate in: only those that land while the chat is live.
enum ChatArrivalRule {
  /// Rows above the floor are new. No floor while the chat connects or replays, so history never animates.
  static func floor(phase: ChatLinkTracker.Phase, lastID: Int?) -> Int? {
    phase == .live ? (lastID ?? -1) : nil
  }

  static func arrives(id: Int, floor: Int?) -> Bool {
    guard let floor else { return false }
    return id > floor
  }
}

private struct ChatArrivalFloorKey: EnvironmentKey {
  static let defaultValue: Int? = nil
}

extension EnvironmentValues {
  var chatArrivalFloor: Int? {
    get { self[ChatArrivalFloorKey.self] }
    set { self[ChatArrivalFloorKey.self] = newValue }
  }
}

/// A new row fades in and settles up from just below. Offset, not a layout change: the transcript's
/// follow-the-end scrolling never sees it.
private struct ChatArrival: ViewModifier {
  let id: Int
  let lift: CGFloat
  @Environment(\.chatArrivalFloor) private var floor
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var settled = false
  @State private var arriving: Bool?

  func body(content: Content) -> some View {
    let hidden = (arriving ?? ChatArrivalRule.arrives(id: id, floor: floor)) && !settled
    content
      .opacity(hidden ? 0 : 1)
      .offset(y: hidden && !reduceMotion ? lift : 0)
      .onAppear {
        guard arriving == nil else { return }
        let arrives = ChatArrivalRule.arrives(id: id, floor: floor)
        arriving = arrives
        guard arrives else { return }
        withAnimation(TetherMotion.ui(TetherMotion.arrive, reduceMotion: reduceMotion)) { settled = true }
      }
  }
}

extension View {
  func chatArrival(id: Int, lift: CGFloat = 8) -> some View {
    modifier(ChatArrival(id: id, lift: lift))
  }
}

/// One chevron that turns as its section opens, instead of swapping glyphs.
struct DisclosureChevron: View {
  let open: Bool
  var font: Font = .chat(.caption2).weight(.semibold)
  var tint: Color = TetherColors.textFaint
  /// Points down when closed and flips up when open, for a section that opens below its button.
  var flips = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    Image(systemName: flips ? "chevron.down" : "chevron.right")
      .font(font).foregroundStyle(tint)
      .rotationEffect(.degrees(open ? (flips ? 180 : 90) : 0))
      .animation(TetherMotion.ui(TetherMotion.state, reduceMotion: reduceMotion), value: open)
      .accessibilityHidden(true)
  }
}

extension AnyTransition {
  /// A section opening under its header: it fades in from a few points above.
  static var chatReveal: AnyTransition { .opacity.combined(with: .offset(y: -4)) }
}

/// Fades a heavy view in once its first frame is on screen. Animating the insertion itself loses the
/// animation to the time that first frame takes to build: the view pops in fully drawn.
private struct RevealAfterFirstFrame: ViewModifier {
  let reduceMotion: Bool
  let onRevealed: () -> Void
  @State private var shown = false

  func body(content: Content) -> some View {
    content
      .opacity(shown ? 1 : 0)
      .scaleEffect(shown || reduceMotion ? 1 : TetherMotion.screenEntryScale + 0.02)
      .onAppear {
        guard !shown else { return }
        // Next run-loop turn: after the frame that built the view has been committed.
        DispatchQueue.main.async {
          withAnimation(TetherMotion.ui(TetherMotion.overlay, reduceMotion: reduceMotion)) { shown = true }
          onRevealed()
        }
      }
  }
}

extension View {
  func revealedAfterFirstFrame(reduceMotion: Bool, onRevealed: @escaping () -> Void = {}) -> some View {
    modifier(RevealAfterFirstFrame(reduceMotion: reduceMotion, onRevealed: onRevealed))
  }
}
