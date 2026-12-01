import XCTest
@testable import TetherKit

@MainActor
final class MacSessionTabsTests: XCTestCase {
  private let config = SSHConnectionConfig(
    host: "example.internal", port: 22, username: "sam", credentials: [.password("pw")])

  /// A boot connection still dialing types a new tab's attach only when its dial lands; until
  /// then no listing (here, another tab's) may count against the tab.
  func test_a_new_tab_on_a_still_dialing_boot_connection_outlives_listings_until_its_attach_is_typed() async {
    let boot = DialScript([ScriptedByteStream()], held: true)
    let listing = "name=other\tpid=1\tclients=1\tcreated=0\tcwd=x\n"
    var made = 0
    let config = config
    let tabs = MacSessionTabs(attach: nil, pushIdentity: nil) { attach, picked, _ in
      made += 1
      let script = made == 1 ? boot : DialScript([ScriptedByteStream()])
      let ops = FakeOps()
      ops.execResult = { $0.hasSuffix(" ls") ? listing : "" }
      let store = InMemoryHostKeyStore()
      return SSHTerminalController(
        title: "test", config: config, hostKeyStore: store, attach: attach, picked: picked,
        dial: { try await script.dial($0, $1) },
        control: ControlConnection(config: config, store: store) { ops })
    }
    let starting = Task { await tabs.start() }
    let dialing = await eventually { boot.hasEntered }
    XCTAssertTrue(dialing)
    tabs.open("other", running: "true")
    let reading = await eventually { tabs.controllers["other"]?.status == .connected }
    XCTAssertTrue(reading)

    tabs.beginNewSession()
    tabs.draftName = "new"
    tabs.commitNewSession()
    for _ in 0...SessionTabState.unconfirmedListings { await tabs.refresh() }

    XCTAssertTrue(tabs.state.names.contains("new"), "\(tabs.state.names)")
    tabs.leaveAll()
    boot.open()
    await starting.value
  }
}
