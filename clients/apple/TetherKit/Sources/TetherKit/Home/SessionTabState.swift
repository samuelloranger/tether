import Foundation

/// The Mac tab strip's rules, free of UIKit and SSH: which sessions have tabs, which one is
/// active, which are attached, which rang while out of view.
struct SessionTabState: Equatable {
  /// OpenSSH's default `MaxSessions`: past it the host starts refusing channels.
  static let maxAttached = 10
  /// A tab created here may not show in `zmx ls` yet; once its attach is typed it survives this many
  /// listings without it.
  static let unconfirmedListings = 3

  private(set) var names: [String] = []
  private(set) var active: String?
  private(set) var attached: Set<String> = []
  private(set) var attention: Set<String> = []
  private var lastViewed: [String: Int] = [:]
  private var unconfirmed: [String: Int] = [:]
  /// Tabs created here whose attach has not been typed yet: no listing can show them, so none drops them.
  private var attaching: Set<String> = []
  private var clock = 0
  private var killed: Set<String> = []

  struct Change: Equatable {
    var removed: [String] = []
  }

  static func ordered(_ sessions: [ZmxSession]) -> [String] {
    sessions.sorted { ($0.created, $0.name) < ($1.created, $1.name) }.map(\.name)
  }

  /// `default` on an empty host, else the first free `session-N` counting from count + 1.
  static func newSessionName(existing: [String]) -> String {
    if existing.isEmpty { return "default" }
    var n = existing.count + 1
    let taken = Set(existing)
    while taken.contains("session-\(n)") { n += 1 }
    return "session-\(n)"
  }

  func name(at index: Int) -> String? {
    names.indices.contains(index) ? names[index] : nil
  }

  /// Wraps around; nil with no active tab or a single tab.
  func neighbour(offset: Int) -> String? {
    guard let active, let index = names.firstIndex(of: active), names.count > 1 else { return nil }
    let count = names.count
    return names[((index + offset) % count + count) % count]
  }

  mutating func select(_ name: String) -> [String] {
    guard names.contains(name) else { return [] }
    active = name
    clock += 1
    lastViewed[name] = clock
    attention.remove(name)
    attached.insert(name)
    guard attached.count > Self.maxAttached else { return [] }
    guard let victim = attached.filter({ $0 != name }).min(by: { (lastViewed[$0] ?? 0) < (lastViewed[$1] ?? 0) })
    else { return [] }
    attached.remove(victim)
    return [victim]
  }

  /// A tab for a session this client is about to create or adopt, selected at once.
  mutating func open(_ name: String) -> [String] {
    if !names.contains(name) {
      names.append(name)
      unconfirmed[name] = Self.unconfirmedListings
      attaching.insert(name)
    }
    return select(name)
  }

  /// The tab's controller has typed its attach (or given up): from here on the host's listings judge it.
  mutating func attachSent(_ name: String) { attaching.remove(name) }

  mutating func noteBell(_ name: String) {
    guard name != active, names.contains(name) else { return }
    attention.insert(name)
  }

  /// Drops a tab; an active one hands over to the left neighbour, else the right.
  @discardableResult
  mutating func remove(_ name: String) -> String? {
    guard let index = names.firstIndex(of: name) else { return nil }
    names.remove(at: index)
    attached.remove(name)
    attention.remove(name)
    lastViewed[name] = nil
    unconfirmed[name] = nil
    attaching.remove(name)
    guard active == name else { return nil }
    active = nil
    let next: String?
    if index > 0 { next = names[index - 1] } else { next = names.first }
    return next
  }

  /// A killed session can still show in a listing that was already in flight; its tab must not return.
  mutating func markKilled(_ name: String) { killed.insert(name) }

  /// Folds a fresh `zmx ls` into the strip.
  mutating func reconcile(listed rawListed: [ZmxSession]) -> Change {
    var change = Change()
    let rawNames = Set(rawListed.map(\.name))
    killed.formIntersection(rawNames)
    let listed = rawListed.filter { !killed.contains($0.name) }
    let listedOrder = Self.ordered(listed)
    let listedSet = Set(listedOrder)
    for name in unconfirmed.keys where !attaching.contains(name) {
      if listedSet.contains(name) {
        unconfirmed[name] = nil
      } else if let left = unconfirmed[name] {
        unconfirmed[name] = left - 1
      }
    }
    // A tab whose session ended leaves no tab active: the app never opens another by itself.
    let gone = Set(names.filter { !listedSet.contains($0) && !attaching.contains($0) && (unconfirmed[$0] ?? -1) < 0 })
    for name in names where gone.contains(name) {
      remove(name)
      change.removed.append(name)
    }
    let pending = names.filter { !listedSet.contains($0) }
    names = listedOrder + pending
    return change
  }
}
