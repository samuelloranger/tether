import XCTest
@testable import TetherKit

/// Leaving and redialing must never leave a connection behind, and must never
/// wait behind a command stuck on the path that just died.
@MainActor
final class SSHTerminalControllerLifecycleTests: XCTestCase {
  private let config = SSHConnectionConfig(
    host: "example.internal", port: 22, username: "sam", credentials: [.password("pw")])

  private func makeController(_ script: DialScript, _ ops: FakeOps) -> SSHTerminalController {
    let store = InMemoryHostKeyStore()
    return SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work",
      dial: { try await script.dial($0, $1) },
      control: ControlConnection(config: config, store: store) { ops })
      .creating("work", "b", "c", "d")
  }

  func test_a_dial_that_finishes_after_leaving_closes_its_stream() async {
    let stream = ScriptedByteStream()
    let script = DialScript([stream], held: true)
    let controller = makeController(script, FakeOps())
    let connecting = Task { await controller.connect() }
    let entered = await eventually { script.hasEntered }
    XCTAssertTrue(entered)

    await controller.leave()
    script.open()
    await connecting.value

    XCTAssertTrue(stream.closed, "a stream dialed for a screen that is gone must be closed")
    XCTAssertNotEqual(controller.status, .connected)
  }

  func test_a_fresh_pty_gets_the_settled_size_not_a_keyboard_animation_frame() async {
    let stream = ScriptedByteStream()
    let controller = makeController(DialScript([stream]), FakeOps())
    controller.updateGridServer(cols: 100, rows: 30)
    controller.updateGrid(cols: 100, rows: 47)
    await controller.connect()
    let resized = await eventually { !stream.resizes.isEmpty }
    XCTAssertTrue(resized)
    // Anything after the first resize would land here too: the PTY only hears real changes.
    try? await Task.sleep(nanoseconds: 200_000_000)
    XCTAssertEqual(stream.resizes.first, [100, 30])
    XCTAssertFalse(stream.resizes.contains([100, 47]), "\(stream.resizes)")
    await controller.leave()
  }

  func test_a_push_registration_that_fails_is_tried_again_on_the_next_connect() async {
    let first = ScriptedByteStream()
    let second = ScriptedByteStream()
    let script = DialScript([first, second])
    let registers = LockedBox(0)
    let failing = LockedBox(true)
    let execResult: (String) throws -> String = { command in
      guard command.contains(" register ") else { return "" }
      registers.update { $0 += 1 }
      if failing.update({ $0 }) { throw SSHConnectError.transport("dropped") }
      return "\(PushRegistrar.registeredMarker)\n"
    }
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work",
      pushIdentity: .init(token: "t", secretKey: "k", label: "phone"),
      dial: { try await script.dial($0, $1) },
      // A redial cuts the control session; the next command opens a new one.
      control: ControlConnection(config: config, store: store) {
        let ops = FakeOps()
        ops.execResult = execResult
        return ops
      })
      .creating("work")
    await controller.connect()
    let tried = await eventually { registers.update { $0 } >= 1 }
    XCTAssertTrue(tried)
    // Lets a control-session retry of the failed attempt land before counting.
    try? await Task.sleep(nanoseconds: 300_000_000)
    let failedAttempts = registers.update { $0 }
    failing.update { $0 = false }

    await first.close()
    let retried = await eventually {
      script.dials == 2 && registers.update { $0 } > failedAttempts
    }
    XCTAssertTrue(retried, "a registration that failed must not count as done")
    await controller.leave()
  }

  func test_a_push_registration_the_host_tool_did_not_confirm_is_tried_again_on_the_next_connect() async {
    let first = ScriptedByteStream()
    let second = ScriptedByteStream()
    let script = DialScript([first, second])
    let registers = LockedBox(0)
    let failing = LockedBox(true)
    let execResult: (String) throws -> String = { command in
      guard command.contains(" register ") else { return "" }
      registers.update { $0 += 1 }
      // The command ran but `tether` was missing or exited non-zero: no marker, no throw.
      return failing.update({ $0 }) ? "" : "\(PushRegistrar.registeredMarker)\n"
    }
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work",
      pushIdentity: .init(token: "t", secretKey: "k", label: "phone"),
      dial: { try await script.dial($0, $1) },
      // A redial cuts the control session; the next command opens a new one.
      control: ControlConnection(config: config, store: store) {
        let ops = FakeOps()
        ops.execResult = execResult
        return ops
      })
      .creating("work")
    await controller.connect()
    let tried = await eventually { registers.update { $0 } >= 1 }
    XCTAssertTrue(tried)
    // Lets a control-session retry of the failed attempt land before counting.
    try? await Task.sleep(nanoseconds: 300_000_000)
    let failedAttempts = registers.update { $0 }
    failing.update { $0 = false }

    await first.close()
    let retried = await eventually {
      script.dials == 2 && registers.update { $0 } > failedAttempts
    }
    XCTAssertTrue(retried, "a registration without the success marker must not count as done")
    await controller.leave()
  }

  func test_a_listing_without_the_attached_session_is_asked_again() async {
    let ops = FakeOps()
    let listings = LockedBox(0)
    ops.execResult = { command in
      guard command.hasSuffix(" ls") else { return "" }
      let n = listings.update { $0 += 1; return $0 }
      let other = "name=other\tpid=1\tclients=0\tcreated=0\tcwd=x\n"
      // The connect's own refresh takes one of these: both must still be asked again.
      return n <= 2 ? other : other + "name=work\tpid=2\tclients=1\tcreated=0\tcwd=x\n"
    }
    let controller = makeController(DialScript([ScriptedByteStream()]), ops)
    await controller.connect()
    await controller.refreshSessions()
    XCTAssertEqual(controller.sessions.map(\.name).sorted(), ["other", "work"])
    await controller.leave()
  }

  func test_an_attached_session_that_ended_is_not_waited_for() async {
    let ops = FakeOps()
    let listings = LockedBox(0)
    ops.execResult = { command in
      guard command.hasSuffix(" ls") else { return "" }
      listings.update { $0 += 1 }
      return "name=other\tpid=1\tclients=0\tcreated=0\tcwd=x\n"
    }
    let controller = makeController(DialScript([ScriptedByteStream()]), ops)
    await controller.connect()
    try? await Task.sleep(for: SSHTerminalController.attachListingGrace + .milliseconds(300))
    let before = listings.update { $0 }
    await controller.refreshSessions()
    XCTAssertEqual(listings.update { $0 } - before, 1, "a refresh long after the attach asks once")
    await controller.leave()
  }

  private func countingDials(_ fail: @escaping @Sendable (Int) -> SSHConnectError?) -> (SSHTerminalController, LockedBox<Int>) {
    let dials = LockedBox(0)
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work",
      dial: { _, _ in
        let n = dials.update { $0 += 1; return $0 }
        if let error = fail(n) { throw error }
        return ScriptedByteStream()
      },
      control: ControlConnection(config: config, store: store) { FakeOps() })
      .creating("work")
    return (controller, dials)
  }

  func test_a_rejected_credential_is_not_tried_again() async {
    let (controller, dials) = countingDials { _ in .auth(.allFailed(detail: nil)) }
    await controller.connect()
    XCTAssertEqual(dials.update { $0 }, 1, "each try counts against the host's ban limit")
    guard case .failed = controller.status else { return XCTFail("\(controller.status)") }
  }

  func test_a_dropped_connect_is_tried_again() async {
    let (controller, dials) = countingDials { $0 < 3 ? .transport("connection reset") : nil }
    await controller.connect()
    XCTAssertEqual(dials.update { $0 }, 3)
    XCTAssertEqual(controller.status, .connected)
    await controller.leave()
  }

  func test_a_redial_after_a_drop_resets_the_control_connection() async {
    let first = ScriptedByteStream()
    let second = ScriptedByteStream()
    let script = DialScript([first, second])
    let ops = FakeOps()
    let controller = makeController(script, ops)
    await controller.connect()
    _ = await controller.historyText()

    await first.close()

    let redialed = await eventually { script.dials == 2 && controller.status == .connected }
    XCTAssertTrue(redialed)
    XCTAssertGreaterThanOrEqual(ops.interrupts, 1, "the control session rode the dead path and must be cut")
    await controller.leave()
  }

  func test_leaving_disconnects_the_terminal_even_with_a_command_stuck() async {
    let stream = ScriptedByteStream()
    let script = DialScript([stream])
    let ops = FakeOps()
    ops.execResult = { [unowned ops] command in
      command.contains("history") ? try ops.hang(command) : ""
    }
    let controller = makeController(script, ops)
    await controller.connect()
    let history = Task { await controller.historyText() }
    let hanging = await eventually { ops.isHanging }
    XCTAssertTrue(hanging)

    let leaving = Task { await controller.leave() }
    let closed = await eventually(timeout: 1) { stream.closed }

    XCTAssertTrue(closed, "the terminal must not outlive the screen behind a stuck command")
    // Unsticks a regressed build so it fails here instead of hanging the suite.
    ops.interrupt()
    await leaving.value
    _ = await history.value
  }

  func test_switching_off_the_interface_in_use_redials_at_once() async {
    let first = ScriptedByteStream()
    let second = ScriptedByteStream()
    let script = DialScript([first, second])
    let controller = makeController(script, FakeOps())
    await controller.connect()
    controller.pathChanged(NetworkReachability(availability: .usable, interfaces: [.wifi]))

    controller.pathChanged(NetworkReachability(availability: .usable, interfaces: [.cellular]))

    let redialed = await eventually { script.dials == 2 && controller.status == .connected }
    XCTAssertTrue(redialed, "the old socket is bound to an address that no longer routes")
    let oldClosed = await eventually { first.closed }
    XCTAssertTrue(oldClosed)
    await controller.leave()
  }

  func test_going_offline_says_so_at_once_and_redials_when_the_path_returns() async {
    let first = ScriptedByteStream()
    let second = ScriptedByteStream()
    let script = DialScript([first, second])
    let controller = makeController(script, FakeOps())
    await controller.connect()
    let wifi = NetworkReachability(availability: .usable, interfaces: [.wifi])
    controller.pathChanged(wifi)

    controller.pathChanged(NetworkReachability(availability: .offline))

    XCTAssertEqual(controller.status, .disconnected, "no more 'live' on a dead path")
    XCTAssertEqual(
      SSHTerminalController.connectionCopy(status: controller.status, reachability: controller.reachability)?.message,
      "Waiting for a network connection")
    try? await Task.sleep(nanoseconds: 100_000_000)
    XCTAssertEqual(script.dials, 1, "no dial into an offline path")

    controller.pathChanged(wifi)

    let back = await eventually { script.dials == 2 && controller.status == .connected }
    XCTAssertTrue(back)
    await controller.leave()
  }

  /// Killing the last session leaves the bare login shell under the empty state: typing must
  /// not reach it. Its reports are still kept — the pipeline only sends changes, so one
  /// dropped here would be missing once the next session attaches.
  func test_killing_the_only_session_gates_input_but_keeps_reports() async {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()

    await controller.killSession("work")
    stream.push(Data("\u{1B}]2;login shell\u{07}".utf8))
    let reported = await eventually { controller.terminalReport.title == "login shell" }
    controller.sendInput("typed")
    controller.sendPaste("pasted")
    try? await Task.sleep(nanoseconds: 300_000_000)

    XCTAssertFalse(controller.hasSession)
    XCTAssertTrue(reported)
    XCTAssertFalse(stream.writtenText.contains("typed"), stream.writtenText)
    XCTAssertFalse(stream.writtenText.contains("pasted"), stream.writtenText)
    await controller.leave()
  }

  /// Taps faster than a switch takes: each switch types in full before the next starts, and
  /// one a later tap replaced while it waited is never typed.
  func test_overlapping_switches_type_one_at_a_time_and_skip_replaced_ones() async {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    // Past the first attach's settle time, so b starts at once.
    try? await Task.sleep(nanoseconds: 300_000_000)
    var taps: [Task<Void, Never>] = []
    for name in ["b", "c", "d"] {
      taps.append(Task { await controller.switchSession(to: name) })
      try? await Task.sleep(nanoseconds: 20_000_000)
    }
    for tap in taps { await tap.value }

    let typed = await eventually { stream.writtenText.contains("attach 'd'") }
    XCTAssertTrue(typed)
    let events = stream.writtenText.compactMap { character -> String? in
      character == "\u{1C}" ? "detach" : nil
    }
    XCTAssertEqual(events.count, 2)
    let attaches = stream.writtenText.components(separatedBy: "attach '").dropFirst().map { $0.prefix(1) }
    XCTAssertEqual(attaches, ["w", "b", "d"])
    // Every attach after the first follows its own detach.
    let order = stream.writtenText.filter { $0 == "\u{1C}" || $0 == "\n" }
    XCTAssertEqual(String(order), "\n\u{1C}\n\u{1C}\n")
    XCTAssertEqual(controller.attach, "d")
    await controller.leave()
  }

  /// A tap just after the previous switch finished: its detach key still waits until the
  /// previous attach has had time to start, or it reaches the shell and its attach lands
  /// inside the session just opened.
  func test_a_switch_right_after_another_waits_for_its_attach_to_settle() async throws {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    let first = Task { await controller.switchSession(to: "b") }
    // The next tap lands as soon as b's attach is typed, while the switch still refreshes.
    let attached = await eventually { stream.writtenText.contains("attach 'b'") }
    XCTAssertTrue(attached)
    let second = Task { await controller.switchSession(to: "c") }
    await first.value
    await second.value

    let typed = await eventually { stream.writtenText.contains("attach 'c'") }
    XCTAssertTrue(typed)
    let writes = stream.timedWrites
    let attachB = try XCTUnwrap(writes.firstIndex { $0.text.contains("attach 'b'") })
    let detachC = try XCTUnwrap(writes[(attachB + 1)...].firstIndex { $0.text.contains("\u{1C}") })
    let gap = writes[detachC].at - writes[attachB].at
    // The settle time is 250 ms from when the attach was queued; without the wait the gap is
    // a few ms. The margin absorbs queueing delay on a loaded simulator.
    XCTAssertGreaterThanOrEqual(gap, .milliseconds(150))
    XCTAssertEqual(controller.attach, "c")
    await controller.leave()
  }

  /// With the host's output showing the client detach, the attach follows at once rather than
  /// after the ceiling, and still as its own write.
  func test_a_switch_types_the_attach_as_soon_as_the_detach_shows_in_the_output() async throws {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    stream.push(Data("\u{1B}[2J\u{1B}[H".utf8))
    let host = Task {
      _ = await eventually { stream.writtenText.contains("\u{1C}") }
      stream.push(Data("\u{1B}c$ ".utf8))
    }
    await controller.switchSession(to: "b")
    await host.value

    let writes = stream.timedWrites
    let detach = try XCTUnwrap(writes.firstIndex { $0.text == "\u{1C}" })
    let attach = try XCTUnwrap(writes.firstIndex { $0.text.contains("attach 'b'") })
    XCTAssertGreaterThan(attach, detach)
    XCTAssertLessThan(writes[attach].at - writes[detach].at, .milliseconds(150))
    await controller.leave()
  }

  /// The attach line waits for the detach to show, however late it comes inside the ceiling.
  func test_a_switch_holds_the_attach_until_the_detach_shows() async throws {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    stream.push(Data("\u{1B}[2J\u{1B}[H".utf8))
    let host = Task {
      _ = await eventually { stream.writtenText.contains("\u{1C}") }
      try? await Task.sleep(for: .milliseconds(120))
      stream.push(Data("\u{1B}c$ ".utf8))
    }
    await controller.switchSession(to: "b")
    await host.value

    let writes = stream.timedWrites
    let detach = try XCTUnwrap(writes.firstIndex { $0.text == "\u{1C}" })
    let attach = try XCTUnwrap(writes.firstIndex { $0.text.contains("attach 'b'") })
    XCTAssertGreaterThanOrEqual(writes[attach].at - writes[detach].at, .milliseconds(110))
    await controller.leave()
  }

  /// A reset the host printed before the detach key was typed is not the detach.
  func test_an_earlier_reset_does_not_release_the_attach() async throws {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    stream.push(Data("\u{1B}[2J\u{1B}[H\u{1B}c".utf8))
    try? await Task.sleep(for: .milliseconds(100))
    await controller.switchSession(to: "b")

    let writes = stream.timedWrites
    let detach = try XCTUnwrap(writes.firstIndex { $0.text == "\u{1C}" })
    let attach = try XCTUnwrap(writes.firstIndex { $0.text.contains("attach 'b'") })
    XCTAssertGreaterThanOrEqual(
      writes[attach].at - writes[detach].at, .nanoseconds(Int64(ZmxSwitch.settleNanoseconds)) - .milliseconds(20))
    await controller.leave()
  }

  /// The next detach key goes out once the previous attach has cleared the screen, not after
  /// the full ceiling.
  func test_a_switch_right_after_another_goes_once_the_previous_attach_is_up() async throws {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    let attached = await eventually { stream.writtenText.contains("attach '") }
    XCTAssertTrue(attached)
    stream.push(Data("\u{1B}[2J\u{1B}[H".utf8))
    // Let the read loop count the redraw before the tap.
    try? await Task.sleep(nanoseconds: 30_000_000)
    let host = Task {
      _ = await eventually { stream.writtenText.contains("\u{1C}") }
      stream.push(Data("\u{1B}c$ ".utf8))
    }
    await controller.switchSession(to: "b")
    await host.value

    let writes = stream.timedWrites
    let first = try XCTUnwrap(writes.firstIndex { $0.text.contains("attach '") })
    let detach = try XCTUnwrap(writes[(first + 1)...].firstIndex { $0.text.contains("\u{1C}") })
    XCTAssertLessThan(writes[detach].at - writes[first].at, .milliseconds(150))
    await controller.leave()
  }

  /// A connect types an attach too: a switch tapped right after it waits the same way.
  func test_a_switch_right_after_connecting_waits_for_the_first_attach_to_settle() async throws {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { _ in "" }
    let controller = makeController(DialScript([stream]), ops)
    await controller.connect()
    let attached = await eventually { stream.writtenText.contains("attach '") }
    XCTAssertTrue(attached)
    await controller.switchSession(to: "b")

    let writes = stream.timedWrites
    let first = try XCTUnwrap(writes.firstIndex { $0.text.contains("attach '") })
    let detach = try XCTUnwrap(writes[(first + 1)...].firstIndex { $0.text.contains("\u{1C}") })
    XCTAssertGreaterThanOrEqual(writes[detach].at - writes[first].at, .milliseconds(150))
    await controller.leave()
  }
}

@MainActor
final class SSHTerminalControllerSessionSwitchTests: XCTestCase {
  private let config = SSHConnectionConfig(
    host: "example.internal", port: 22, username: "sam", credentials: [.password("pw")])

  func test_a_launch_attaches_nothing_and_picking_a_session_is_a_switch() async {
    let store = InMemoryHostKeyStore()
    let ops = FakeOps()
    ops.execResult = { command in
      command.hasSuffix(" ls")
        ? "name=servers\tpid=1\tclients=0\tcreated=1789875110\tcwd=file://h/home/sam\n"
          + "name=work\tpid=2\tclients=0\tcreated=1789875100\tcwd=file://h/home/sam\n"
        : ""
    }
    let stream = ScriptedByteStream()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store,
      dial: { _, _ in stream },
      control: ControlConnection(config: config, store: store) { ops })
    await controller.connect()
    let listed = await eventually { controller.sessions.count == 2 }
    XCTAssertTrue(listed, "the empty screen lists the sessions to pick from")
    XCTAssertFalse(stream.writtenText.contains("zmx attach"), stream.writtenText)
    XCTAssertFalse(controller.hasSession)
    XCTAssertEqual(controller.sessionSwitches, 0)

    await controller.switchSession(to: "work")
    XCTAssertEqual(controller.attach, "work")
    XCTAssertEqual(controller.sessionSwitches, 1)
    await controller.leave()
  }

  func test_a_chosen_session_the_host_could_not_list_is_attached_by_the_next_listing_that_shows_it() async {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    let lock = NSLock()
    var lsCalls = 0
    ops.execResult = { command in
      guard command.contains("zmx ls") else { return "" }
      lock.lock(); lsCalls += 1; let n = lsCalls; lock.unlock()
      if n <= 3 { throw SSHConnectError.commandTimedOut }
      return "name=work\tpid=1\tclients=0\tcreated=5\tcwd=x\n"
    }
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work", picked: true,
      dial: { _, _ in stream },
      control: ControlConnection(config: config, store: store) { ops })

    await controller.connect()
    let attached = await eventually(timeout: 5) { stream.writtenText.contains("attach 'work'") }

    XCTAssertTrue(attached, stream.writtenText)
    XCTAssertEqual(stream.writtenText.components(separatedBy: "zmx attach").count, 2, stream.writtenText)
    await controller.leave()
  }

  func test_an_empty_host_creates_nothing() async {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    ops.execResult = { command in command.contains("zmx ls") ? "no sessions found in /tmp/zmx-1000\n" : "" }
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store,
      dial: { _, _ in stream },
      control: ControlConnection(config: config, store: store) { ops })

    await controller.connect()
    try? await Task.sleep(nanoseconds: 300_000_000)

    XCTAssertFalse(stream.writtenText.contains("zmx attach"), stream.writtenText)
    XCTAssertFalse(controller.hasSession)
    await controller.leave()
  }

  private func linkedController(
    to name: String, listing: String, stream: ScriptedByteStream
  ) -> SSHTerminalController {
    let ops = FakeOps()
    ops.execResult = { command in command.contains("zmx ls") ? listing : "" }
    let store = InMemoryHostKeyStore()
    return SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: name, picked: true,
      dial: { _, _ in stream },
      control: ControlConnection(config: config, store: store) { ops })
  }

  func test_a_link_to_a_session_on_an_empty_host_creates_nothing() async {
    let stream = ScriptedByteStream()
    let controller = linkedController(to: "default", listing: "no sessions found in /tmp/zmx-1000\n", stream: stream)

    await controller.connect()
    try? await Task.sleep(nanoseconds: 300_000_000)

    XCTAssertFalse(stream.writtenText.contains("zmx attach"), stream.writtenText)
    XCTAssertFalse(controller.hasSession)
    await controller.leave()
  }

  func test_a_link_attaches_its_session_when_listed_else_nothing() async {
    let listing = "name=work\tpid=1\tclients=0\tcreated=5\tcwd=x\nname=api\tpid=2\tclients=0\tcreated=9\tcwd=x\n"
    let linked = linkedController(to: "work", listing: listing, stream: ScriptedByteStream())
    await linked.connect()
    XCTAssertEqual(linked.attach, "work")
    await linked.leave()

    let goneStream = ScriptedByteStream()
    let gone = linkedController(to: "killed", listing: listing, stream: goneStream)
    await gone.connect()
    try? await Task.sleep(nanoseconds: 300_000_000)
    XCTAssertFalse(goneStream.writtenText.contains("zmx attach"), goneStream.writtenText)
    XCTAssertFalse(gone.hasSession)
    await gone.leave()
  }

  func test_a_link_tapped_while_connected_never_creates_its_session() async {
    let stream = ScriptedByteStream()
    let controller = linkedController(to: "work", listing: "no sessions found in /tmp/zmx-1000\n", stream: stream)
    await controller.connect()

    await controller.switchSession(to: "default")

    XCTAssertFalse(stream.writtenText.contains("zmx attach"), stream.writtenText)
    XCTAssertFalse(controller.hasSession)
    await controller.leave()
  }

  func test_a_redial_after_the_session_ended_does_not_recreate_it() async {
    let first = ScriptedByteStream()
    let second = ScriptedByteStream()
    let ops = FakeOps()
    let lock = NSLock()
    var listing = "name=work\tpid=1\tclients=0\tcreated=5\tcwd=x\n"
    ops.execResult = { command in
      lock.lock(); defer { lock.unlock() }
      return command.contains("zmx ls") ? listing : ""
    }
    let store = InMemoryHostKeyStore()
    let script = DialScript([first, second])
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work", picked: true,
      dial: { try await script.dial($0, $1) },
      control: ControlConnection(config: config, store: store) { ops })
    await controller.connect()
    let attached = await eventually { first.writtenText.contains("attach 'work'") }
    XCTAssertTrue(attached, first.writtenText)

    lock.lock(); listing = "no sessions found in /tmp/zmx-1000\n"; lock.unlock()
    await controller.connect(trigger: .manual)
    try? await Task.sleep(nanoseconds: 300_000_000)

    XCTAssertFalse(second.writtenText.contains("zmx attach"), second.writtenText)
    XCTAssertFalse(controller.hasSession)
    await controller.leave()
  }

  func test_a_tap_on_a_session_that_ended_since_the_last_listing_does_not_recreate_it() async {
    let stream = ScriptedByteStream()
    let ops = FakeOps()
    let lock = NSLock()
    var listing = "name=work\tpid=1\tclients=0\tcreated=5\tcwd=x\nname=api\tpid=2\tclients=0\tcreated=9\tcwd=x\n"
    ops.execResult = { command in
      lock.lock(); defer { lock.unlock() }
      return command.contains("zmx ls") ? listing : ""
    }
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work", picked: true,
      dial: { _, _ in stream },
      control: ControlConnection(config: config, store: store) { ops })
    await controller.connect()
    let listed = await eventually { controller.sessions.contains { $0.name == "api" } }
    XCTAssertTrue(listed)

    lock.lock(); listing = "name=work\tpid=1\tclients=0\tcreated=5\tcwd=x\n"; lock.unlock()
    await controller.switchSession(to: "api")

    XCTAssertFalse(stream.writtenText.contains("attach 'api'"), stream.writtenText)
    XCTAssertEqual(controller.attach, "work")
    await controller.leave()
  }

  func test_new_session_is_the_only_way_to_create_one() async {
    let stream = ScriptedByteStream()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: InMemoryHostKeyStore(),
      dial: { _, _ in stream },
      control: ControlConnection(config: config, store: InMemoryHostKeyStore()) { FakeOps() })
    await controller.connect()

    await controller.switchSession(to: "notes")
    XCTAssertFalse(stream.writtenText.contains("zmx attach"), stream.writtenText)

    await controller.createSession("notes")
    let created = await eventually { stream.writtenText.contains("attach 'notes'") }
    XCTAssertTrue(created, stream.writtenText)
    XCTAssertTrue(controller.hasSession)
    await controller.leave()
  }
}
