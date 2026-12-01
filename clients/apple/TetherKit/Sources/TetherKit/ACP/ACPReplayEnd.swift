import Foundation

/// The holder's replay-end header: a first line before any log byte, `{"_tether":{"replayEnd":N}}`,
/// naming the log size the replay runs up to. It is not part of the log, so it is stripped before
/// offsets are counted. A holder that predates it never sends one.
struct ACPReplayEndScan {
  private static let prefix = Data(#"{"_tether":{"replayEnd":"#.utf8)
  private static let suffix = Data("}}\n".utf8)
  /// The prefix, a 20-digit size and the suffix.
  private static let maxHeader = prefix.count + 20 + suffix.count

  /// The log size the replay runs up to, once the holder has said.
  private(set) var end: Int?
  /// Bytes held back while they might still turn out to be the header.
  private var held = Data()
  private var decided = false

  /// Returns the log bytes in `data`: the header, if this is where it sits, is taken out. Bytes
  /// that might still be a header wait here until the next chunk decides.
  mutating func strip(_ data: Data) -> Data {
    if decided { return data }
    var buffer = held + data
    held = Data()
    let check = min(buffer.count, Self.prefix.count)
    guard buffer.prefix(check) == Self.prefix.prefix(check) else {
      decided = true
      return buffer
    }
    guard let newline = buffer.firstIndex(of: 0x0A) else {
      if buffer.count > Self.maxHeader {
        decided = true
        return buffer
      }
      held = buffer
      return Data()
    }
    decided = true
    let line = buffer[buffer.startIndex...newline]
    guard line.hasSuffix(Self.suffix), line.count > Self.prefix.count + Self.suffix.count - 1,
      let digits = String(data: line.dropFirst(Self.prefix.count).dropLast(Self.suffix.count), encoding: .utf8),
      let size = Int(digits), size >= 0
    else { return buffer }
    end = size
    buffer.removeSubrange(buffer.startIndex...newline)
    return buffer
  }
}

private extension Data {
  func hasSuffix(_ suffix: Data) -> Bool { count >= suffix.count && self.suffix(suffix.count) == suffix }
}
