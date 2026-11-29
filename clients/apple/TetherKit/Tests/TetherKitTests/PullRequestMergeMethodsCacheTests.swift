import XCTest
@testable import TetherKit

@MainActor
final class PullRequestMergeMethodsCacheTests: XCTestCase {
  private let config = SSHConnectionConfig(
    host: "example.internal", port: 22, username: "sam", credentials: [.password("pw")])
  private let prJSON = #"{"statusCheckRollup":[],"body":"","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isDraft":false,"state":"OPEN"}"#
  private let repoJSON = #"{"mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":true}"#
  private let pullRequest = GitPullRequest(number: 7, title: "t", head: "h", base: "main", url: "https://example.test/pr/7", isDraft: false, changedFiles: nil, reviewDecision: nil, rawState: nil)

  private func makeController(folder: String, ops: FakeOps) -> SSHTerminalController {
    let store = InMemoryHostKeyStore()
    let controller = SSHTerminalController(
      title: "test", config: config, hostKeyStore: store, attach: "work",
      dial: { _, _ in ScriptedByteStream() },
      control: ControlConnection(config: config, store: store) { ops })
    controller.setGitTarget(.folder(folder))
    return controller
  }

  /// Answers like the host: the resolved directory, then `gh pr view` and, only when the script asks, `gh repo view`.
  private func makeOps(cwd: String = "/repo", mergeOutput: String = "") -> FakeOps {
    let ops = FakeOps()
    let pr = prJSON, repo = repoJSON
    ops.execResult = { command in
      if command.contains("gh pr merge") { return "P\(cwd)\u{1C}\(mergeOutput)" }
      let tail = command.contains("gh repo view") ? "\u{1E}\(repo)" : ""
      return "P\(cwd)\u{1C}\(pr)\(tail)"
    }
    return ops
  }

  private func execs(_ ops: FakeOps, containing text: String) -> Int {
    ops.commands.filter { $0.contains(text) }.count
  }

  func test_second_open_issues_only_the_pr_view_call() async {
    let ops = makeOps()
    let controller = makeController(folder: "/repo", ops: ops)
    let first = await controller.loadPullRequestDetail(pullRequest)
    let second = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(first.methods, [.squash, .rebase])
    XCTAssertEqual(second.methods, [.squash, .rebase])
    XCTAssertEqual(execs(ops, containing: "gh pr view"), 2)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 1)
  }

  func test_the_cold_and_warm_commands_are_pinned() {
    let pr = "gh pr view 7 --json statusCheckRollup,body,mergeable,mergeStateStatus,isDraft,state 2>/dev/null"
    XCTAssertEqual(
      SSHTerminalController.pullRequestDetailCommand(number: 7, withMethods: false), "{ \(pr); }")
    XCTAssertEqual(
      SSHTerminalController.pullRequestDetailCommand(number: 7, withMethods: true),
      "{ r=$(mktemp); gh repo view --json mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed >\"$r\" 2>/dev/null & \(pr); wait; printf '\\036'; cat \"$r\"; rm -f \"$r\"; }")
  }

  func test_a_host_answering_from_another_directory_reads_its_own_methods() async {
    let ops = makeOps()
    let controller = makeController(folder: "/repo", ops: ops)
    _ = await controller.loadPullRequestDetail(pullRequest)
    let pr = prJSON
    ops.execResult = { command in
      command.contains("gh repo view")
        ? "P/moved\u{1C}{\"mergeCommitAllowed\":true}" : "P/moved\u{1C}\(pr)"
    }
    let moved = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(moved.methods, [.merge], "never the cached repository's squash and rebase")
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
  }

  func test_a_successful_merge_with_output_is_not_a_failure() async {
    let ops = makeOps(mergeOutput: "✓ Squashed and merged pull request #7\n")
    let controller = makeController(folder: "/repo", ops: ops)
    let merged = await controller.mergePullRequest(pullRequest, method: .squash)
    XCTAssertTrue(merged)
    XCTAssertNil(controller.gitActionMessage)
  }

  func test_another_repository_does_not_borrow_the_cached_methods() async {
    let ops = makeOps()
    let controller = makeController(folder: "/repo", ops: ops)
    _ = await controller.loadPullRequestDetail(pullRequest)
    controller.setGitTarget(.folder("/other"))
    ops.execResult = { command in
      "P/other\u{1C}\(self.prJSON)" + (command.contains("gh repo view") ? "\u{1E}{\"mergeCommitAllowed\":true}" : "")
    }
    let other = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(other.methods, [.merge])
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
  }

  func test_expiry_refetches() async {
    let ops = makeOps()
    let controller = makeController(folder: "/repo", ops: ops)
    var now = Date(timeIntervalSince1970: 1_000)
    controller.clock = { now }
    _ = await controller.loadPullRequestDetail(pullRequest)
    now += SSHTerminalController.mergeMethodsTTL - 1
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 1)
    now += 2
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
  }

  func test_a_disallowed_method_merge_failure_drops_the_cache() async {
    let ops = makeOps(
      mergeOutput: "Squash merges are not allowed on this repository.\n__TETHER_MERGE_FAILED__")
    let controller = makeController(folder: "/repo", ops: ops)
    _ = await controller.loadPullRequestDetail(pullRequest)
    let merged = await controller.mergePullRequest(pullRequest, method: .squash)
    XCTAssertFalse(merged)
    XCTAssertEqual(controller.gitActionMessage, "Squash merges are not allowed on this repository.")
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
  }

  func test_an_unrelated_merge_failure_keeps_the_cache() async {
    let ops = makeOps(mergeOutput: "network down\n__TETHER_MERGE_FAILED__")
    let controller = makeController(folder: "/repo", ops: ops)
    _ = await controller.loadPullRequestDetail(pullRequest)
    _ = await controller.mergePullRequest(pullRequest, method: .squash)
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 1)
  }

  func test_an_unreadable_repo_view_is_not_cached() async {
    let ops = FakeOps()
    let pr = prJSON
    ops.execResult = { _ in "P/repo\u{1C}\(pr)\u{1E}" }
    let controller = makeController(folder: "/repo", ops: ops)
    _ = await controller.loadPullRequestDetail(pullRequest)
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
  }

  func test_a_refusal_drops_every_directory_of_the_repository() async {
    let ops = FakeOps()
    let pr = prJSON, repo = repoJSON
    ops.execResult = { command in
      let cwd = command.contains("/repo/b") ? "/repo/b" : "/repo/a"
      if command.contains("gh pr merge") {
        return "P\(cwd)\u{1C}Squash merges are not allowed on this repository.\n__TETHER_MERGE_FAILED__"
      }
      return "P\(cwd)\u{1C}\(pr)" + (command.contains("gh repo view") ? "\u{1E}\(repo)" : "")
    }
    let controller = makeController(folder: "/repo/a", ops: ops)
    _ = await controller.loadPullRequestDetail(pullRequest)
    controller.setGitTarget(.folder("/repo/b"))
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
    _ = await controller.mergePullRequest(pullRequest, method: .squash)
    controller.setGitTarget(.folder("/repo/a"))
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 3, "the other directory refetches too")
  }

  func test_a_multi_line_refusal_shows_its_first_line_only() async {
    let ops = makeOps(mergeOutput: "\nfirst problem\nsecond line\n__TETHER_MERGE_FAILED__")
    let controller = makeController(folder: "/repo", ops: ops)
    _ = await controller.mergePullRequest(pullRequest, method: .squash)
    XCTAssertEqual(controller.gitActionMessage, "first problem")
  }

  func test_an_empty_pr_payload_with_a_valid_repo_payload_is_empty_and_not_cached() async {
    let ops = FakeOps()
    let repo = repoJSON
    ops.execResult = { _ in "P/repo\u{1C}\u{1E}\(repo)" }
    let controller = makeController(folder: "/repo", ops: ops)
    let detail = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(detail, .empty)
    _ = await controller.loadPullRequestDetail(pullRequest)
    XCTAssertEqual(execs(ops, containing: "gh repo view"), 2)
  }
}
