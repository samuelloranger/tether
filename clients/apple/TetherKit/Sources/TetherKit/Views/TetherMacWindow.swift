import SwiftUI
import UIKit

/// Mac Catalyst window chrome and menu-bar cleanup. Every entry point is a no-op
/// off the Mac, so the iPhone app never calls into UIKit scene APIs it lacks.
public enum TetherMacWindow {
  public static let minimumSize = CGSize(width: 720, height: 480)
  public static let defaultSize = CGSize(width: 1180, height: 760)
  private static let sizedKey = "tether.mac.windowSized"

  /// Hides the app-name title and the empty toolbar, bounds the window below, and
  /// sizes it once on first launch (afterwards the system restores the user's size).
  @MainActor public static func configureScenes() {
    #if targetEnvironment(macCatalyst)
    for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
      scene.titlebar?.titleVisibility = .hidden
      scene.titlebar?.toolbar = nil
      scene.sizeRestrictions?.minimumSize = minimumSize
      sizeOnFirstLaunch(scene)
    }
    #endif
  }

  /// A geometry request made while the scene is still connecting is silently dropped, so
  /// the request waits for the scene to be active. The flag is set with the request and
  /// cleared again if the system reports it failed, so a dropped request is retried.
  static func needsDefaultSize(sized: Bool, requestPending: Bool) -> Bool {
    !sized && !requestPending
  }

  #if targetEnvironment(macCatalyst)
  @MainActor private static var pendingScenes = Set<ObjectIdentifier>()

  @MainActor private static func sizeOnFirstLaunch(_ scene: UIWindowScene) {
    let id = ObjectIdentifier(scene)
    guard needsDefaultSize(sized: UserDefaults.standard.bool(forKey: sizedKey), requestPending: pendingScenes.contains(id))
    else { return }
    if scene.activationState == .foregroundActive {
      requestDefaultSize(scene)
      return
    }
    pendingScenes.insert(id)
    var token: NSObjectProtocol?
    token = NotificationCenter.default.addObserver(
      forName: UIScene.didActivateNotification, object: scene, queue: .main
    ) { [weak scene] _ in
      if let token { NotificationCenter.default.removeObserver(token) }
      MainActor.assumeIsolated {
        pendingScenes.remove(id)
        if let scene { requestDefaultSize(scene) }
      }
    }
  }

  @MainActor private static func requestDefaultSize(_ scene: UIWindowScene) {
    guard !UserDefaults.standard.bool(forKey: sizedKey) else { return }
    let current = scene.effectiveGeometry.systemFrame
    let frame = CGRect(
      x: current.midX - defaultSize.width / 2, y: current.midY - defaultSize.height / 2,
      width: defaultSize.width, height: defaultSize.height
    )
    UserDefaults.standard.set(true, forKey: sizedKey)
    scene.requestGeometryUpdate(.Mac(systemFrame: frame)) { _ in
      UserDefaults.standard.set(false, forKey: sizedKey)
    }
  }
  #endif

  /// Menus this app has no use for. Called from the app delegate's `buildMenu`:
  /// SwiftUI's `CommandGroup(replacing:)` cannot remove UIKit's own menus.
  /// `.newScene` stays: it is the menu SwiftUI's `.newItem` group lives in.
  public static func removeDeadMenus(from builder: any UIMenuBuilder) {
    guard builder.system == .main else { return }
    let dead: [UIMenu.Identifier] = [
      .format, .help, .toolbar, .document, .openRecent, .print, .share,
      .find, .replace, .spelling, .substitutions, .transformations, .speech,
    ]
    for identifier in dead { builder.remove(menu: identifier) }
  }

  /// Opaque navigation bars in sheets, in the app's own colours.
  @MainActor public static func applyBarAppearance() {
    #if targetEnvironment(macCatalyst)
    let appearance = UINavigationBarAppearance()
    appearance.configureWithOpaqueBackground()
    appearance.backgroundColor = UIColor(TetherColors.background)
    appearance.shadowColor = UIColor(TetherColors.border)
    appearance.titleTextAttributes = [.foregroundColor: UIColor(TetherColors.textPrimary)]
    let bar = UINavigationBar.appearance()
    bar.standardAppearance = appearance
    bar.scrollEdgeAppearance = appearance
    bar.compactAppearance = appearance
    // The proxy only reaches bars created from now on; a sheet open while the theme
    // changes keeps its bar.
    for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
      for window in scene.windows { restyleBars(in: window, with: appearance) }
    }
    #endif
  }

  #if targetEnvironment(macCatalyst)
  @MainActor private static func restyleBars(in view: UIView, with appearance: UINavigationBarAppearance) {
    if let bar = view as? UINavigationBar {
      bar.standardAppearance = appearance
      bar.scrollEdgeAppearance = appearance
      bar.compactAppearance = appearance
    }
    for subview in view.subviews { restyleBars(in: subview, with: appearance) }
  }
  #endif
}
