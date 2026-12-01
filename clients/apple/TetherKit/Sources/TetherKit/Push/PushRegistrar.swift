import Foundation
import OSLog
import Security

import UIKit
import UserNotifications

/// Holds the device push identity handed to the host's `tether`. Failures are logged
/// and swallowed: push must never block or throw into UI.
@MainActor
public final class PushRegistrar {
  private enum PushError: Error { case secretUnavailable }

  private static let log = Logger(subsystem: "dev.tether.app", category: "push")
  private static let tokenDefaultsKey = "tether_push_device_token"
  private static let secretAccount = "tether_push_secret"
  private static let keychainService = "dev.tether.app"
  private static let keyBytes = 32

  private let defaults: UserDefaults

  public init(defaults: UserDefaults = .standard) {
    self.defaults = defaults
  }

  /// Persisted APNs token (lowercase 64-hex), if any.
  public var storedDeviceToken: String? {
    defaults.string(forKey: Self.tokenDefaultsKey)
  }

  /// The device's push identity for the v5 SSH path: the app hands this to the
  /// host's `tether register` over SSH. `nil` until APNs has issued a token.
  public struct PushIdentity: Sendable {
    public let token: String
    public let secretKey: String
    public let label: String
  }

  /// What the host's `tether` runs to learn this device; every value is quoted.
  nonisolated static func registerCommand(notify: String, identity: PushIdentity) -> String {
    "\(notify) register \(shellQuote(identity.token)) \(shellQuote(identity.secretKey)) \(shellQuote(identity.label))"
  }

  /// Printed only when `tether register` exited 0; a host without `tether` (127) or one whose
  /// `register` failed prints nothing, whatever the tool version.
  nonisolated static let registeredMarker = "tether-registered"

  /// `registerCommand` that echoes `registeredMarker` only on success. The tool's own output is
  /// dropped so a banner or a usage line can never look like the marker. Run through `sh -c`: the
  /// login shell may not parse `&&` or `2>&1` (fish before 3.0, tcsh).
  nonisolated static func checkedRegisterCommand(notify: String, identity: PushIdentity) -> String {
    let script = registerCommand(notify: notify, identity: identity) + " >/dev/null 2>&1 && echo \(registeredMarker)"
    return "sh -c \(shellQuote(script))"
  }

  nonisolated static func registrationSucceeded(output: String) -> Bool {
    output.split(whereSeparator: \.isNewline).contains { $0.trimmingCharacters(in: .whitespaces) == registeredMarker }
  }

  /// Hosts the host tool confirmed this launch, by address: the chat-only flow has no terminal
  /// connection to register from.
  private nonisolated static let registeredHosts = LockedBox(Set<String>())

  /// One-off registration for a host opened without a terminal. A host counts as registered
  /// for the launch only once the tool confirmed it; a failure is tried again on the next open.
  nonisolated static func registerOverSSH(
    identity: PushIdentity, config: SSHConnectionConfig, store: HostKeyStore,
    ops: (any SSHConnectionOps & Sendable)? = nil
  ) async {
    let key = "\(config.username)@\(config.host):\(config.port)"
    guard registeredHosts.update({ $0.insert(key).inserted }) else { return }
    let command = checkedRegisterCommand(notify: "~/.local/bin/tether", identity: identity)
    let output = LockedBox("")
    do {
      try await SSHConnector.execStream(
        config: config, store: store, command: command, ops: ops ?? LibSSH2Ops(config: config)
      ) { chunk in
        output.update { $0 += chunk }
        return true
      }
    } catch {}
    if !registrationSucceeded(output: output.update { $0 }) {
      registeredHosts.update { $0.remove(key) }
    }
  }

  public func pushIdentity() -> PushIdentity? {
    guard let token = storedDeviceToken, let secret = try? loadOrCreateSecretKey() else { return nil }
    let label = UIDevice.current.name
    return PushIdentity(token: token, secretKey: secret, label: label)
  }

  public func start() {
    #if DEBUG
    // The system notification prompt steals first responder and blocks the keyboard a
    // headless-sim repro needs.
    if ProcessInfo.processInfo.environment["TETHER_UITEST_PRESEED"] != nil { return }
    #endif
    Task {
      let center = UNUserNotificationCenter.current()
      do {
        let granted = try await center.requestAuthorization(options: [.alert, .sound, .badge])
        guard granted else {
          Self.log.info("Push permission not granted")
          return
        }
      } catch {
        Self.log.error("Push authorization failed: \(error.localizedDescription, privacy: .public)")
        return
      }
      UIApplication.shared.registerForRemoteNotifications()
    }
  }

  /// Called from `UIApplicationDelegate.didRegisterForRemoteNotifications`.
  public func handleDeviceToken(_ deviceToken: Data) {
    guard let hex = Self.normalizeDeviceToken(deviceToken) else {
      Self.log.error("APNs token was not 32 bytes (got \(deviceToken.count))")
      return
    }
    defaults.set(hex, forKey: Self.tokenDefaultsKey)
  }

  public func handleRegistrationFailure(_ error: Error) {
    Self.log.error(
      "APNs registration failed: \(error.localizedDescription, privacy: .public)"
    )
  }

  /// APNs tokens are 32 raw bytes → 64 lowercase hex chars.
  public static func normalizeDeviceToken(_ data: Data) -> String? {
    guard data.count == 32 else { return nil }
    return data.map { String(format: "%02x", $0) }.joined()
  }

  /// One AES-256 key per device (account `tether_push_secret`), shared with the
  /// host and later read by the Notification Service Extension.
  private func loadOrCreateSecretKey() throws -> String {
    if let existing = try readSecretKey(), !existing.isEmpty {
      return existing
    }
    var bytes = [UInt8](repeating: 0, count: Self.keyBytes)
    let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
    guard status == errSecSuccess else { throw PushError.secretUnavailable }
    let secret = Data(bytes).base64EncodedString()
    try writeSecretKey(secret)
    return secret
  }

  private func readSecretKey() throws -> String? {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.keychainService,
      kSecAttrAccount as String: Self.secretAccount,
      kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess else { throw PushError.secretUnavailable }
    guard let data = item as? Data, let value = String(data: data, encoding: .utf8) else {
      return nil
    }
    return value
  }

  private func writeSecretKey(_ value: String) throws {
    let data = Data(value.utf8)
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.keychainService,
      kSecAttrAccount as String: Self.secretAccount,
    ]
    // AFTER_FIRST_UNLOCK so the NSE can decrypt on a locked phone.
    let attributes: [String: Any] = [
      kSecValueData as String: data,
      kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
    ]
    let status = SecItemAdd(query.merging(attributes) { _, new in new } as CFDictionary, nil)
    if status == errSecDuplicateItem {
      let update = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
      guard update == errSecSuccess else { throw PushError.secretUnavailable }
      return
    }
    guard status == errSecSuccess else { throw PushError.secretUnavailable }
  }
}
