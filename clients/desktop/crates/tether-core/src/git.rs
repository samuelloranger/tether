//! Remote git and `gh` commands and the rules that read their output (iOS `GitRepositoryModel`,
//! `GitDiffModel`, `DiffFile`). Everything here is pure: commands are built as strings and
//! output is parsed from strings.

use serde::Deserialize;
use serde_json::Value;

use crate::zmx::shell_quote;

pub const NOT_A_REPO: &str = "__TETHER_NOTREPO__";
/// Emitted when `gh` is absent, so that is distinguishable from gh running and refusing.
pub const GH_MISSING: &str = "__TETHER_NO_GH__";
const RC_MARKER: &str = "\n__TETHER_RC__";
/// Larger patches are cut on the host: the list below is rendered row by row. The host sends one
/// byte past it, so a cut patch is told from one that is exactly this long.
pub const PATCH_BYTE_CAP: usize = 2 * 1024 * 1024;
/// Whatever the user's `diff.noprefix` or `diff.mnemonicPrefix` say, the parser reads `a/` and
/// `b/` paths.
const PATCH_OPTIONS: &str = "--no-color --no-ext-diff --src-prefix=a/ --dst-prefix=b/";
/// An absolute directory that is safe to put inside a quoted command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDir(String);

impl RepoDir {
    pub fn new(path: &str) -> Option<Self> {
        let path = path.trim();
        (path.starts_with('/') && path.len() < 4096 && !path.chars().any(char::is_control))
            .then(|| Self(path.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn q(&self) -> String {
        shell_quote(&self.0)
    }
}

/// A short or full commit hash. Anything else never reaches a command line.
pub fn valid_commit_id(id: &str) -> bool {
    (4..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// A path inside the repository: no way out of it, no control characters.
pub fn valid_repo_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() < 4096
        && !path.starts_with('/')
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|part| part == "..")
}

pub fn join_repo_path(top: &str, relative: &str) -> Option<String> {
    let top = RepoDir::new(top)?;
    valid_repo_relative(relative)
        .then(|| format!("{}/{relative}", top.as_str().trim_end_matches('/')))
}

/// The exec channel reports a non-zero exit as a failure and drops stdout with it. Running the
/// script in `sh -c` also keeps it independent of the login shell (fish rejects `{ }`).
/// `GIT_OPTIONAL_LOCKS=0`: the panel's polling must never take the index lock from a git command
/// the user is running in the terminal.
pub fn wrap(script: &str) -> String {
    let inner =
        format!("export GIT_OPTIONAL_LOCKS=0; {{ {script}\n}}; printf '\\n__TETHER_RC__%s' \"$?\"");
    format!("sh -c {}", shell_quote(&inner))
}

/// Splits the output of a `wrap`ped command into its text and exit status.
pub fn unwrap_output(output: &str) -> (String, Option<i32>) {
    match output.rfind(RC_MARKER) {
        Some(at) => {
            let rc = output[at + RC_MARKER.len()..].trim().parse().ok();
            (output[..at].to_owned(), rc)
        }
        None => (output.to_owned(), None),
    }
}

pub fn readlink_cwd_command(pid: i64) -> Option<String> {
    (pid > 0).then(|| format!("readlink /proc/{pid}/cwd 2>/dev/null"))
}

const OPEN_PR_FIELDS: &str =
    "number,title,headRefName,baseRefName,url,isDraft,changedFiles,reviewDecision,state";
/// `changedFiles` is what makes a list slow; merged ones go without it.
const MERGED_PR_FIELDS: &str = "number,title,headRefName,baseRefName,url,isDraft,state";

/// The local git state only: the PR list is its own command, so the panel never waits on GitHub.
pub fn workspace_command(dir: &RepoDir) -> String {
    let q = dir.q();
    wrap(&format!(
        "if git -C {q} rev-parse --is-inside-work-tree >/dev/null 2>&1; then \
         if git -C {q} rev-parse --verify -q HEAD >/dev/null 2>&1; then base=HEAD; else base=$(git -C {q} hash-object -t tree /dev/null); fi; \
         git -C {q} -c core.quotepath=off --no-pager diff {PATCH_OPTIONS} \"$base\" 2>/dev/null | head -c {cap}; printf '\\035'; \
         git -C {q} rev-parse --show-toplevel 2>/dev/null; printf '%s\\n' \"$(git -C {q} branch --show-current 2>/dev/null)\"; \
         u=$(git -C {q} rev-parse --abbrev-ref --symbolic-full-name '@{{u}}' 2>/dev/null) && c=$(git -C {q} rev-list --left-right --count 'HEAD...@{{u}}' 2>/dev/null) || {{ u=; c=; }}; \
         printf '%s\\n%s\\n\\035' \"$u\" \"$c\"; \
         git -C {q} --no-pager log -n 50 --format='%h%x1f%s%x1f%an%x1f%ct%x1e' 2>/dev/null; printf '\\035'; \
         git -C {q} -c core.quotepath=off ls-files --others --exclude-standard --full-name -- ':/' 2>/dev/null | head -n 200; \
         else printf '%s\\035\\035\\035' {nr}; fi",
        nr = shell_quote(NOT_A_REPO),
        cap = PATCH_BYTE_CAP + 1,
    ))
}

/// Open pull requests, then 0x1d, then the latest merged ones; both `gh` calls run at once.
pub fn pull_requests_command(dir: &RepoDir) -> String {
    wrap(&format!(
        "if ! command -v gh >/dev/null 2>&1; then printf '%s' {missing}; \
         elif ! cd {q} 2>/dev/null; then echo \"Couldn't open the repository folder.\"; \
         elif ! t=$(mktemp 2>/dev/null); then echo \"Couldn't create a temporary file on the host.\"; \
         else gh pr list --state merged --limit 20 --json {MERGED_PR_FIELDS} >\"$t\" 2>&1 & \
         gh pr list --state open --limit 50 --json {OPEN_PR_FIELDS} 2>&1; wait; \
         printf '\\035'; cat \"$t\"; rm -f \"$t\"; fi",
        missing = shell_quote(GH_MISSING),
        q = dir.q(),
    ))
}

pub fn docs_command(top: &RepoDir) -> String {
    wrap(&format!(
        "git -C {} -c core.quotepath=off ls-files --cached --others --exclude-standard -- '*.md' '*.markdown' 2>/dev/null | head -n 300",
        top.q()
    ))
}

pub fn commit_command(dir: &RepoDir, id: &str) -> Option<String> {
    valid_commit_id(id).then(|| {
        wrap(&format!(
            "git -C {} --no-pager show {} --patch {PATCH_OPTIONS} --format=%b%x1e 2>&1 | head -c {}",
            dir.q(),
            shell_quote(id),
            PATCH_BYTE_CAP + 1
        ))
    })
}

/// An untracked file's contents as an all-added patch. `relative` is from the top of the
/// repository, as `ls-files --full-name` gave it.
pub fn untracked_diff_command(top: &RepoDir, relative: &str) -> Option<String> {
    valid_repo_relative(relative).then(|| {
        wrap(&format!(
            // `diff --no-index` exits 1 when the file differs, which a pipe would hide; the
            // `false` keeps that status, and a folder that can't be entered says 2.
            "if cd {} 2>/dev/null; then git -c core.quotepath=off --no-pager diff --no-index {PATCH_OPTIONS} -- /dev/null {} 2>/dev/null | head -c {}; false; else echo \"Couldn't open the repository folder.\"; (exit 2); fi",
            top.q(),
            shell_quote(relative),
            PATCH_BYTE_CAP + 1
        ))
    })
}

/// `with_methods` adds `gh repo view`, run beside `gh pr view` rather than after it. The
/// caller leaves it out once it holds the repository's methods: they rarely change.
pub fn pr_detail_command(dir: &RepoDir, number: u64, with_methods: bool) -> String {
    let pr = format!(
        "gh pr view {number} --json statusCheckRollup,body,mergeable,mergeStateStatus,isDraft,state 2>/dev/null"
    );
    let script = if with_methods {
        format!(
            "r=$(mktemp); gh repo view --json mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed >\"$r\" 2>/dev/null & \
             {pr}; wait; printf '\\036'; cat \"$r\"; rm -f \"$r\""
        )
    } else {
        pr
    };
    wrap(&format!("cd {} && {{ {script}; }}", dir.q()))
}

pub fn pr_diff_command(dir: &RepoDir, number: u64) -> String {
    wrap(&format!(
        "cd {} && gh pr diff {number} --color never 2>&1 | head -c {}",
        dir.q(),
        PATCH_BYTE_CAP + 1
    ))
}

pub fn merge_command(dir: &RepoDir, number: u64, method: MergeMethod) -> String {
    wrap(&format!(
        "cd {} && gh pr merge {number} {} 2>&1",
        dir.q(),
        method.flag()
    ))
}

/// One byte past the cap tells the viewer the file was cut.
pub fn read_file_command(absolute: &str, cap: usize) -> Option<String> {
    let path = RepoDir::new(absolute)?;
    Some(wrap(&format!("head -c {} -- {}", cap + 1, path.q())))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    #[serde(rename = "headRefName")]
    pub head: String,
    #[serde(rename = "baseRefName")]
    pub base: String,
    pub url: String,
    #[serde(rename = "isDraft", default)]
    pub is_draft: bool,
    /// Only the open list asks for it.
    #[serde(rename = "changedFiles", default)]
    pub changed_files: Option<u32>,
    #[serde(rename = "reviewDecision", default)]
    pub review_decision: Option<String>,
    /// Absent from detail JSON and older list output; missing reads as open.
    #[serde(rename = "state", default)]
    pub raw_state: Option<String>,
}

impl PullRequest {
    pub fn state(&self) -> PrState {
        pr_state(self.raw_state.as_deref().unwrap_or(""))
    }
}

fn pr_state(raw: &str) -> PrState {
    match raw.to_ascii_uppercase().as_str() {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ => PrState::Open,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrList {
    /// Asked for and not answered yet: only a first load shows this.
    Loading,
    List(Vec<PullRequest>),
    ToolMissing,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Passed,
    Failed,
    Running,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCheck {
    pub name: String,
    pub state: CheckState,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeGate {
    Ready,
    Blocked,
    Behind,
    Conflicted,
    Draft,
    Computing,
}

impl MergeGate {
    pub fn can_merge(self) -> bool {
        self == Self::Ready
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Ready => "Ready to merge",
            Self::Blocked => "A required review or check is missing",
            Self::Behind => "Out of date with the base branch",
            Self::Conflicted => "Conflicts with the base branch",
            Self::Draft => "Still a draft",
            Self::Computing => "Checking mergeability\u{2026}",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn flag(self) -> &'static str {
        match self {
            Self::Merge => "--merge",
            Self::Squash => "--squash",
            Self::Rebase => "--rebase",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Merge => "Create a merge commit",
            Self::Squash => "Squash and merge",
            Self::Rebase => "Rebase and merge",
        }
    }
}

/// Squash is the common answer; otherwise whatever the repository allows.
pub fn default_method(methods: &[MergeMethod]) -> Option<MergeMethod> {
    methods
        .contains(&MergeMethod::Squash)
        .then_some(MergeMethod::Squash)
        .or_else(|| methods.first().copied())
}

/// The sections of the workspace command; `None` when the output is not four sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSections<'a> {
    pub diff: &'a str,
    pub location: &'a str,
    pub commits: &'a str,
    pub untracked: &'a str,
}

/// The outer separator is 0x1d, not 0x1e: commit records already end in 0x1e. A patch may hold
/// any byte, so it is split from the right and the patch takes whatever is left.
pub fn workspace_sections(output: &str) -> Option<WorkspaceSections<'_>> {
    let parts: Vec<&str> = output.rsplitn(4, '\u{1D}').collect();
    let [untracked, commits, location, diff] = parts.as_slice() else {
        return None;
    };
    Some(WorkspaceSections {
        diff,
        location,
        commits,
        untracked,
    })
}

/// Output past the cap ends mid-line, maybe mid-character: keep only whole lines.
pub fn capped_patch(output: &str) -> (&str, bool) {
    if output.len() <= PATCH_BYTE_CAP {
        return (output, false);
    }
    let head = &output.as_bytes()[..PATCH_BYTE_CAP];
    match head.iter().rposition(|&b| b == b'\n') {
        Some(at) => (&output[..at], true),
        None => ("", true),
    }
}

/// First line: the repository root. Second: the branch, empty when HEAD is detached.
pub fn parse_location(section: &str) -> (String, String) {
    let mut lines = section.lines().map(str::trim);
    let top = lines.next().unwrap_or("").to_owned();
    let branch = lines.next().unwrap_or("").to_owned();
    (top, branch)
}

/// Where the branch stands against its upstream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchStatus {
    pub upstream: String,
    pub ahead: u32,
    pub behind: u32,
}

/// Third and fourth lines of the location section: the upstream's name, then
/// `rev-list --left-right --count HEAD...@{u}`. Both are empty without an upstream (or on a
/// detached HEAD), and absent from older output.
pub fn parse_upstream(section: &str) -> Option<BranchStatus> {
    let mut lines = section.lines().skip(2);
    branch_status(lines.next().unwrap_or(""), lines.next().unwrap_or(""))
}

pub fn branch_status(upstream: &str, counts: &str) -> Option<BranchStatus> {
    let upstream = upstream.trim();
    if upstream.is_empty() {
        return None;
    }
    let mut numbers = counts.split_whitespace().map(|n| n.parse().ok());
    let (Some(Some(ahead)), Some(Some(behind))) = (numbers.next(), numbers.next()) else {
        return None;
    };
    Some(BranchStatus {
        upstream: upstream.to_owned(),
        ahead,
        behind,
    })
}

/// `main ↑2 ↓1`: a count shows only when it is not zero.
pub fn branch_label(branch: &str, status: Option<&BranchStatus>) -> String {
    let mut label = branch.to_owned();
    if let Some(s) = status {
        if s.ahead > 0 {
            label.push_str(&format!(" \u{2191}{}", s.ahead));
        }
        if s.behind > 0 {
            label.push_str(&format!(" \u{2193}{}", s.behind));
        }
    }
    label
}

pub fn parse_commits(output: &str) -> Vec<GitCommit> {
    output
        .split('\u{1E}')
        .filter_map(|record| {
            let fields: Vec<&str> = record.split('\u{1F}').collect();
            let [id, subject, author, timestamp] = fields.as_slice() else {
                return None;
            };
            Some(GitCommit {
                id: id.trim_start_matches('\n').to_owned(),
                subject: (*subject).to_owned(),
                author: (*author).to_owned(),
                timestamp: timestamp.trim().parse().ok()?,
            })
        })
        .collect()
}

pub fn parse_untracked(section: &str) -> Vec<String> {
    section
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn parse_pull_requests(output: &str) -> Result<Vec<PullRequest>, serde_json::Error> {
    serde_json::from_str(output)
}

/// "None open" and "could not ask" are different answers; never collapse both into an empty list.
/// `output` is `pull_requests_command`'s: open, 0x1d, merged. Either part failing fails the list,
/// so a half-read one never passes for the whole.
pub fn pull_request_result(output: &str) -> PrList {
    let trimmed = output.trim();
    if trimmed == GH_MISSING {
        return PrList::ToolMissing;
    }
    let mut pulls = Vec::new();
    for part in trimmed.split('\u{1D}').map(str::trim) {
        match parse_pull_requests(part) {
            Ok(list) => pulls.extend(list),
            // gh puts its reason on the first line.
            Err(_) => return PrList::Failed(part.lines().next().unwrap_or(part).to_owned()),
        }
    }
    // Closed-without-merge is noise.
    pulls.retain(|p| p.state() != PrState::Closed);
    PrList::List(pulls)
}

pub fn parse_checks(json: &str) -> Vec<GitCheck> {
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    checks_from(&entries)
}

fn checks_from(entries: &[Value]) -> Vec<GitCheck> {
    let text = |entry: &Value, key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
    entries
        .iter()
        .filter_map(|entry| {
            let name = text(entry, "name")
                .or_else(|| text(entry, "context"))
                .filter(|n| !n.is_empty())?;
            let url = text(entry, "detailsUrl")
                .or_else(|| text(entry, "targetUrl"))
                .unwrap_or_default();
            Some(GitCheck {
                name,
                state: check_state(entry),
                url,
            })
        })
        .collect()
}

fn check_state(entry: &Value) -> CheckState {
    let text = |key: &str| entry.get(key).and_then(Value::as_str);
    // A StatusContext carries only `state`; a CheckRun is running until its `status`
    // completes, and only then does `conclusion` mean anything.
    let verdict = text("conclusion")
        .or_else(|| text("state"))
        .unwrap_or("")
        .to_ascii_uppercase();
    if text("status").is_some_and(|s| !s.eq_ignore_ascii_case("COMPLETED")) {
        return CheckState::Running;
    }
    match verdict.as_str() {
        "" | "PENDING" | "QUEUED" | "IN_PROGRESS" | "EXPECTED" => CheckState::Running,
        "SUCCESS" => CheckState::Passed,
        "SKIPPED" | "NEUTRAL" => CheckState::Skipped,
        _ => CheckState::Failed,
    }
}

pub fn is_running(checks: &[GitCheck]) -> bool {
    checks.iter().any(|c| c.state == CheckState::Running)
}

pub fn rollup(checks: &[GitCheck]) -> Option<CheckState> {
    if checks.is_empty() {
        return None;
    }
    let any = |s| checks.iter().any(|c| c.state == s);
    Some(if any(CheckState::Failed) {
        CheckState::Failed
    } else if any(CheckState::Running) {
        CheckState::Running
    } else {
        CheckState::Passed
    })
}

pub fn check_headline(checks: &[GitCheck]) -> String {
    let count = |s| checks.iter().filter(|c| c.state == s).count();
    match rollup(checks) {
        None => "No checks".into(),
        Some(CheckState::Failed) => format!("{} failing", count(CheckState::Failed)),
        Some(CheckState::Running) => {
            format!("{} of {} running", count(CheckState::Running), checks.len())
        }
        Some(_) => format!(
            "{} check{} passed",
            checks.len(),
            if checks.len() == 1 { "" } else { "s" }
        ),
    }
}

pub fn merge_gate(output: &str) -> MergeGate {
    let Ok(object) = serde_json::from_str::<Value>(output) else {
        return MergeGate::Computing;
    };
    let upper = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_uppercase()
    };
    let (mergeable, status) = (upper("mergeable"), upper("mergeStateStatus"));
    let is_draft = object
        .get("isDraft")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // GitHub folds drafts and conflicts into BLOCKED under branch protection.
    if is_draft || status == "DRAFT" {
        MergeGate::Draft
    } else if mergeable == "CONFLICTING" || status == "DIRTY" {
        MergeGate::Conflicted
    } else if mergeable == "UNKNOWN" || status == "UNKNOWN" || status.is_empty() {
        MergeGate::Computing
    } else if status == "BEHIND" {
        MergeGate::Behind
    } else if status == "BLOCKED" {
        MergeGate::Blocked
    } else {
        MergeGate::Ready
    }
}

pub fn allowed_merge_methods(output: &str) -> Vec<MergeMethod> {
    let Ok(object) = serde_json::from_str::<Value>(output) else {
        return Vec::new();
    };
    [
        ("mergeCommitAllowed", MergeMethod::Merge),
        ("squashMergeAllowed", MergeMethod::Squash),
        ("rebaseMergeAllowed", MergeMethod::Rebase),
    ]
    .into_iter()
    .filter(|(key, _)| object.get(*key).and_then(Value::as_bool) == Some(true))
    .map(|(_, method)| method)
    .collect()
}

/// Checks, mergeability and allowed methods of one pull request, from `pr_detail_command`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrDetail {
    pub checks: Vec<GitCheck>,
    pub gate: MergeGate,
    pub methods: Vec<MergeMethod>,
    pub state: PrState,
}

impl PrDetail {
    pub fn merged(&self) -> bool {
        self.state == PrState::Merged
    }

    pub fn can_merge(&self) -> bool {
        self.state == PrState::Open && self.gate.can_merge() && !self.methods.is_empty()
    }

    pub fn settled(&self) -> bool {
        !is_running(&self.checks) && self.gate != MergeGate::Computing
    }

    pub fn marked_merged(&self) -> Self {
        Self {
            state: PrState::Merged,
            ..self.clone()
        }
    }
}

pub fn parse_pr_detail(output: &str) -> Option<PrDetail> {
    let (pr, repo) = output.split_once('\u{1E}').unwrap_or((output, ""));
    let object: Value = serde_json::from_str(pr).ok()?;
    let checks = object
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .map(|entries| checks_from(entries))
        .unwrap_or_default();
    Some(PrDetail {
        checks,
        gate: merge_gate(pr),
        methods: allowed_merge_methods(repo),
        state: pr_state(object.get("state").and_then(Value::as_str).unwrap_or("")),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    FileHeader,
    Hunk,
    Added,
    Removed,
    Context,
    /// Inside a file but not a line of code: `\ No newline at end of file`, `Binary files … differ`.
    Note,
}

/// A classified line and how many marker columns precede its code: one in a plain diff, one per
/// parent in a combined (merge) diff.
pub type ClassifiedLine<'a> = (LineKind, &'a str, usize);

/// A line's prefix only means something in the right place: inside a hunk the first column is the
/// marker (so a removed `-- comment` is a removal, not a `--- ` header), and the hunk's own line
/// counts say where it ends. Mirrors iOS `GitDiffModel.classify`.
pub fn classify(diff: &str) -> Vec<ClassifiedLine<'_>> {
    use LineKind::*;
    if diff.is_empty() {
        return Vec::new();
    }
    let mut raw: Vec<&str> = diff.split('\n').collect();
    if raw.last() == Some(&"") {
        raw.pop();
    }
    let mut lines = Vec::with_capacity(raw.len());
    let (mut in_file, mut in_hunk) = (false, false);
    // A hunk has started in this file: a +/-/context line after one whose counts ran out is still
    // code (a miscounted header), unless it reads as the next file's header.
    let mut after_hunk = false;
    let mut parents = 1usize;
    let (mut old_left, mut new_left) = (0i64, 0i64);

    for text in raw {
        let first = text.as_bytes().first().copied();
        if in_hunk {
            if parents == 1 {
                let kind = match first {
                    Some(b'+') => {
                        new_left -= 1;
                        Some(Added)
                    }
                    Some(b'-') => {
                        old_left -= 1;
                        Some(Removed)
                    }
                    Some(b' ') | None => {
                        old_left -= 1;
                        new_left -= 1;
                        Some(Context)
                    }
                    Some(b'\\') => Some(Note),
                    // A stray line is shown, not allowed to end the hunk and take the rest of its
                    // lines with it.
                    _ => (!leaves_hunk(text)).then_some(Note),
                };
                if let Some(kind) = kind {
                    lines.push((kind, text, 1));
                    if old_left <= 0 && new_left <= 0 {
                        in_hunk = false;
                    }
                    continue;
                }
                in_hunk = false;
            } else if let Some(kind) = combined_kind(text, parents) {
                lines.push((kind, text, parents));
                continue;
            } else if !leaves_hunk(text) {
                lines.push((Note, text, 1));
                continue;
            } else {
                in_hunk = false;
            }
        }

        let kind =
            if text.starts_with("diff ") || text.starts_with("--- ") || text.starts_with("+++ ") {
                in_file = true;
                after_hunk = false;
                FileHeader
            } else if after_hunk && parents == 1 && matches!(first, Some(b'+' | b'-' | b' ')) {
                match first {
                    Some(b'+') => Added,
                    Some(b'-') => Removed,
                    _ => Context,
                }
            } else if in_file && first == Some(b'@') {
                let ats = text.bytes().take_while(|&b| b == b'@').count();
                parents = ats.saturating_sub(1).max(1);
                (old_left, new_left) = hunk_counts(text);
                in_hunk = parents > 1 || old_left > 0 || new_left > 0;
                after_hunk = true;
                Hunk
            } else if text.starts_with("Binary files ") || first == Some(b'\\') {
                Note
            } else if in_file {
                FileHeader
            } else {
                Context
            };
        lines.push((kind, text, 1));
    }
    lines
}

/// Only the next file or the next hunk ends a hunk early.
fn leaves_hunk(line: &str) -> bool {
    line.starts_with('@') || line.starts_with("diff ")
}

/// `@@ -a,b +c,d @@`: the lines the hunk spans on each side (a missing count means one).
fn hunk_counts(header: &str) -> (i64, i64) {
    let (mut old, mut new) = (0, 0);
    for token in header.split(' ').filter(|t| !t.is_empty()).skip(1) {
        let sign = match token.as_bytes()[0] {
            b'-' => '-',
            b'+' => '+',
            _ => break,
        };
        let mut parts = token[1..].split(',');
        parts.next();
        let count = parts.next().map_or(1, |c| c.parse().unwrap_or(0));
        if sign == '-' {
            old = count;
        } else {
            new = count;
        }
    }
    (old, new)
}

/// A combined diff marks each parent in its own column; a line added against any parent reads as
/// an addition. Anything without a marker in every column has left the hunk.
fn combined_kind(line: &str, parents: usize) -> Option<LineKind> {
    let markers = &line.as_bytes()[..parents.min(line.len())];
    if markers.len() < parents {
        return line.is_empty().then_some(LineKind::Context);
    }
    let (mut added, mut removed) = (false, false);
    for marker in markers {
        match marker {
            b'+' => added = true,
            b'-' => removed = true,
            b' ' => {}
            _ => return None,
        }
    }
    Some(if added {
        LineKind::Added
    } else if removed {
        LineKind::Removed
    } else {
        LineKind::Context
    })
}

/// Splits `git show --format=%b%x1e` into message and patch. Without the marker git separates
/// them with a bare `---`, which the classifier would read as a deletion.
pub fn commit_show(output: &str) -> (String, String) {
    let Some(marker) = output.find('\u{1E}') else {
        return (String::new(), output.to_owned());
    };
    let patch = output[marker + 1..].trim_start_matches('\n');
    (output[..marker].trim().to_owned(), patch.to_owned())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Context,
    Added,
    Removed,
    Hunk,
    Plain,
}

/// One line of a patch, with the numbers git only states once per hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub kind: RowKind,
    /// The whole `@@ -a,b +c,d @@ context` line, for hunk rows only.
    pub header: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// The marker is dropped: the gutter carries it instead of a character.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    pub rows: Vec<DiffRow>,
}

impl DiffFile {
    /// `git show` prints a message and a stat block before the first file.
    pub fn is_preamble(&self) -> bool {
        self.path.is_empty()
    }
}

/// Markers are ASCII, so `n` bytes are `n` characters.
fn drop_markers(s: &str, n: usize) -> &str {
    s.get(n.min(s.len())..).unwrap_or("")
}

pub fn group_diff(patch: &str) -> Vec<DiffFile> {
    let mut files = Vec::new();
    let mut path = String::new();
    let mut rows: Vec<DiffRow> = Vec::new();
    let (mut added, mut removed) = (0u32, 0u32);
    let (mut old_line, mut new_line) = (0u32, 0u32);

    let flush = |files: &mut Vec<DiffFile>,
                 path: &str,
                 rows: &mut Vec<DiffRow>,
                 added: &mut u32,
                 removed: &mut u32| {
        if !rows.is_empty() || !path.is_empty() {
            files.push(DiffFile {
                path: path.to_owned(),
                added: *added,
                removed: *removed,
                rows: std::mem::take(rows),
            });
        }
        *added = 0;
        *removed = 0;
    };

    for (kind, text, markers) in classify(patch) {
        if kind == LineKind::FileHeader {
            if is_file_start(text) {
                flush(&mut files, &path, &mut rows, &mut added, &mut removed);
                path = new_path(text);
            }
            continue;
        }
        let row = |kind, old_line, new_line, text: &str| DiffRow {
            kind,
            header: String::new(),
            old_line,
            new_line,
            text: text.to_owned(),
        };
        match kind {
            LineKind::Hunk => {
                (old_line, new_line) = hunk_start(text);
                let mut hunk = row(RowKind::Hunk, None, None, &hunk_context(text));
                hunk.header = text.trim_end().to_owned();
                rows.push(hunk);
            }
            LineKind::Added => {
                added += 1;
                rows.push(row(
                    RowKind::Added,
                    None,
                    Some(new_line),
                    drop_markers(text, markers),
                ));
                new_line += 1;
            }
            LineKind::Removed => {
                removed += 1;
                rows.push(row(
                    RowKind::Removed,
                    Some(old_line),
                    None,
                    drop_markers(text, markers),
                ));
                old_line += 1;
            }
            LineKind::Context if !path.is_empty() => {
                rows.push(row(
                    RowKind::Context,
                    Some(old_line),
                    Some(new_line),
                    drop_markers(text, markers),
                ));
                old_line += 1;
                new_line += 1;
            }
            // A note is no line of either file: it takes no number and keeps its words.
            _ => rows.push(row(RowKind::Plain, None, None, text)),
        }
    }
    flush(&mut files, &path, &mut rows, &mut added, &mut removed);
    files.retain(|f| !f.rows.is_empty());
    files
}

pub fn diff_stat(files: &[DiffFile]) -> (u32, u32) {
    files
        .iter()
        .fold((0, 0), |(a, r), f| (a + f.added, r + f.removed))
}

fn is_file_start(header: &str) -> bool {
    ["diff --git ", "diff --cc ", "diff --combined "]
        .iter()
        .any(|p| header.starts_with(p))
}

fn new_path(header: &str) -> String {
    if let Some(at) = header.find(" b/") {
        return header[at + 3..].to_owned();
    }
    header
        .strip_prefix("diff --cc ")
        .or_else(|| header.strip_prefix("diff --combined "))
        .unwrap_or(header)
        .to_owned()
}

fn hunk_start(header: &str) -> (u32, u32) {
    let parts: Vec<&str> = header.split(' ').filter(|p| !p.is_empty()).collect();
    let number = |prefix: char| {
        parts
            .iter()
            .find(|p| p.starts_with(prefix))
            .map(|token| {
                token[1..]
                    .chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(1)
            })
            .unwrap_or(1)
    };
    (number('-'), number('+'))
}

fn hunk_context(header: &str) -> String {
    header
        .split("@@")
        .nth(2)
        .map(|c| c.trim().to_owned())
        .unwrap_or_default()
}

/// The first line of a failed command's output, for a one-line notice.
pub fn first_line(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/Sources/App.swift b/Sources/App.swift\n\
index 8de5128..bae5af6 100644\n\
--- a/Sources/App.swift\n\
+++ b/Sources/App.swift\n\
@@ -12,6 +12,7 @@ struct App {\n\
\x20  let a = 1\n\
-  let b = 2\n\
+  let b = 3\n\
+  let c = 4\n\
\x20  let d = 5\n\
diff --git a/README.md b/README.md\n\
--- a/README.md\n\
+++ b/README.md\n\
@@ -1,2 +1,1 @@\n\
-old\n\
\x20kept";

    fn code(file: &DiffFile) -> Vec<&DiffRow> {
        file.rows
            .iter()
            .filter(|r| r.kind != RowKind::Hunk)
            .collect()
    }

    #[test]
    fn splits_the_patch_into_files_named_by_their_new_path() {
        let files = group_diff(PATCH);
        let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["Sources/App.swift", "README.md"]);
    }

    #[test]
    fn counts_additions_and_removals_per_file() {
        let files = group_diff(PATCH);
        assert_eq!((files[0].added, files[0].removed), (2, 1));
        assert_eq!((files[1].added, files[1].removed), (0, 1));
        assert_eq!(diff_stat(&files), (2, 2));
    }

    #[test]
    fn numbers_lines_from_the_hunk_header() {
        let files = group_diff(PATCH);
        let rows = code(&files[0]);
        let old: Vec<_> = rows.iter().map(|r| r.old_line).collect();
        let new: Vec<_> = rows.iter().map(|r| r.new_line).collect();
        assert_eq!(old, [Some(12), Some(13), None, None, Some(14)]);
        assert_eq!(new, [Some(12), None, Some(13), Some(14), Some(15)]);
    }

    #[test]
    fn strips_the_marker_and_keeps_only_the_hunk_context() {
        let files = group_diff(PATCH);
        let find = |k| files[0].rows.iter().find(|r| r.kind == k).unwrap();
        assert_eq!(find(RowKind::Added).text, "  let b = 3");
        assert_eq!(find(RowKind::Removed).text, "  let b = 2");
        assert_eq!(find(RowKind::Hunk).text, "struct App {");
        assert_eq!(find(RowKind::Hunk).header, "@@ -12,6 +12,7 @@ struct App {");
    }

    #[test]
    fn index_and_path_headers_are_not_rows() {
        let files = group_diff(PATCH);
        for row in &files[0].rows {
            assert!(!row.text.starts_with("index "));
            assert!(!row.text.starts_with("+++ "));
            assert!(!row.text.starts_with("--- "));
        }
    }

    #[test]
    fn anything_before_the_first_file_is_kept_as_a_preamble() {
        let out = "Fix the thing\n\n Sources/App.swift | 2 +-\n 1 file changed\n\n\
diff --git a/Sources/App.swift b/Sources/App.swift\n@@ -1,1 +1,1 @@\n-a\n+b";
        let files = group_diff(out);
        assert_eq!(files.len(), 2);
        assert!(files[0].is_preamble());
        assert!(
            files[0]
                .rows
                .iter()
                .any(|r| r.text.contains("Fix the thing"))
        );
        assert_eq!(files[1].path, "Sources/App.swift");
    }

    #[test]
    fn empty_input_has_no_files() {
        assert!(group_diff("").is_empty());
    }

    #[test]
    fn a_mode_change_header_is_classified_not_matched_by_name() {
        let files =
            group_diff("diff --git a/x b/x\nold mode 100644\nnew mode 100755\n@@ -1 +1 @@\n-a\n+b");
        assert_eq!(files.len(), 1);
        assert!(files[0].rows.iter().all(|r| !r.text.contains("mode 100")));
        let removed: Vec<_> = files[0]
            .rows
            .iter()
            .filter(|r| r.kind == RowKind::Removed)
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(removed, ["a"]);
    }

    #[test]
    fn plus_minus_file_headers_are_not_added_or_removed() {
        let kinds: Vec<_> = classify("--- a/x\n+++ b/x").iter().map(|l| l.0).collect();
        assert_eq!(kinds, [LineKind::FileHeader, LineKind::FileHeader]);
    }

    #[test]
    fn a_removed_double_dash_line_inside_a_hunk_is_a_removal() {
        let patch = "diff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,1 @@\n--- comment\n select 1;\n";
        let kinds: Vec<_> = classify(patch).iter().map(|l| l.0).collect();
        use LineKind::*;
        assert_eq!(
            kinds,
            [FileHeader, FileHeader, FileHeader, Hunk, Removed, Context]
        );
        let files = group_diff(patch);
        assert_eq!((files[0].added, files[0].removed), (0, 1));
        assert_eq!(files[0].rows[1].text, "-- comment");
        assert_eq!(files[0].rows[1].old_line, Some(1));
    }

    #[test]
    fn an_added_double_plus_line_inside_a_hunk_is_an_addition() {
        let patch = "diff --git a/a.c b/a.c\n--- a/a.c\n+++ b/a.c\n@@ -1 +1,2 @@\n x;\n+++x;\n";
        let files = group_diff(patch);
        assert_eq!((files[0].added, files[0].removed), (1, 0));
        let added = files[0]
            .rows
            .iter()
            .find(|r| r.kind == RowKind::Added)
            .unwrap();
        assert_eq!(added.text, "++x;");
        assert_eq!(added.new_line, Some(2));
    }

    #[test]
    fn the_next_files_headers_follow_a_hunk_whose_counts_ran_out() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-x\n+y\ndiff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -0,0 +1 @@\n+z\n";
        let files = group_diff(patch);
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].path, "b");
        assert_eq!((files[1].added, files[1].removed), (1, 0));
    }

    #[test]
    fn hunk_counts_default_to_one_when_omitted() {
        assert_eq!(hunk_counts("@@ -3 +4,0 @@ fn x"), (1, 0));
        assert_eq!(hunk_counts("@@ -0,0 +1,12 @@"), (0, 12));
    }

    #[test]
    fn a_combined_diff_reads_one_marker_per_parent() {
        let patch = "diff --cc m.txt\nindex 1,2..3\n--- a/m.txt\n+++ b/m.txt\n@@@ -1,1 -1,1 +1,2 @@@\n  kept\n++both\n- gone\n";
        let files = group_diff(patch);
        assert_eq!(files[0].path, "m.txt");
        let rows: Vec<_> = files[0]
            .rows
            .iter()
            .skip(1)
            .map(|r| (r.kind, r.text.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (RowKind::Context, "kept"),
                (RowKind::Added, "both"),
                (RowKind::Removed, "gone")
            ]
        );
    }

    #[test]
    fn the_trailing_newline_of_a_patch_adds_no_row() {
        let files = group_diff("diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b\n");
        assert_eq!(files[0].rows.len(), 3);
    }

    #[test]
    fn classifies_each_line_of_a_unified_diff() {
        let diff = "diff --git a/foo.txt b/foo.txt\nindex 1234567..89abcde 100644\n--- a/foo.txt\n+++ b/foo.txt\n@@ -1,3 +1,3 @@ context header\n unchanged line\n-removed line\n+added line";
        let kinds: Vec<_> = classify(diff).iter().map(|l| l.0).collect();
        use LineKind::*;
        assert_eq!(
            kinds,
            [
                FileHeader, FileHeader, FileHeader, FileHeader, Hunk, Context, Removed, Added
            ]
        );
    }

    #[test]
    fn a_binary_change_and_a_missing_newline_note_are_plain_rows() {
        let files = group_diff(
            "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ\ndiff --git a/t b/t\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b",
        );
        assert_eq!(files[0].path, "i.png");
        assert_eq!(files[0].rows[0].kind, RowKind::Plain);
        assert!(files[0].rows[0].text.starts_with("Binary files"));
        let rows = &files[1].rows;
        assert_eq!(rows[2].kind, RowKind::Plain);
        assert_eq!(rows[3].new_line, Some(1));
    }

    #[test]
    fn a_commit_show_is_split_into_its_message_and_its_patch() {
        let out = "Rework the thing.\n\nA second paragraph.\n\u{1E}diff --git a/foo.txt b/foo.txt\n--- a/foo.txt\n+++ b/foo.txt\n@@ -1 +1 @@\n-old\n+new";
        let (body, patch) = commit_show(out);
        assert_eq!(body, "Rework the thing.\n\nA second paragraph.");
        assert!(patch.starts_with("diff --git "));
        assert!(!patch.contains("Rework"));
    }

    #[test]
    fn an_empty_commit_message_leaves_no_stray_lines() {
        let (body, patch) = commit_show("\u{1E}diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b");
        assert_eq!(body, "");
        let kinds: Vec<_> = classify(&patch).iter().map(|l| l.0).collect();
        assert_eq!(
            kinds,
            [
                LineKind::FileHeader,
                LineKind::Hunk,
                LineKind::Removed,
                LineKind::Added
            ]
        );
    }

    #[test]
    fn output_without_the_marker_is_all_patch() {
        let (body, patch) = commit_show("diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b");
        assert_eq!(body, "");
        assert!(patch.starts_with("diff --git "));
    }

    #[test]
    fn parses_branch_location_and_commits() {
        assert_eq!(
            parse_location("/repo\nfeat/x\n"),
            ("/repo".into(), "feat/x".into())
        );
        assert_eq!(parse_location("/repo\n"), ("/repo".into(), String::new()));
        let commits = parse_commits("abc123\u{1F}Add workspace\u{1F}Sam\u{1F}1727000000\u{1E}");
        assert_eq!(
            commits,
            [GitCommit {
                id: "abc123".into(),
                subject: "Add workspace".into(),
                author: "Sam".into(),
                timestamp: 1_727_000_000
            }]
        );
    }

    #[test]
    fn one_command_carries_all_four_sections() {
        let out = "PATCH\u{1D}/r\nfeat/x\n\u{1D}abc\u{1F}s\u{1F}a\u{1F}1\u{1E}\u{1D}new.txt\n";
        let s = workspace_sections(out).unwrap();
        assert_eq!(s.diff, "PATCH");
        assert_eq!(s.location, "/r\nfeat/x\n");
        assert_eq!(s.commits, "abc\u{1F}s\u{1F}a\u{1F}1\u{1E}");
        assert_eq!(parse_untracked(s.untracked), ["new.txt"]);
        assert!(workspace_sections("only\u{1D}two").is_none());
    }

    #[test]
    fn a_record_separator_inside_a_section_does_not_split_it() {
        let commits = "a\u{1F}s\u{1F}n\u{1F}1\u{1E}b\u{1F}t\u{1F}n\u{1F}2\u{1E}";
        let out = format!("+a\u{1E}b\u{1D}/r\nmain\n\u{1D}{commits}\u{1D}");
        let s = workspace_sections(&out).unwrap();
        assert_eq!(s.diff, "+a\u{1E}b");
        assert_eq!(s.commits, commits);
        assert_eq!(parse_commits(s.commits).len(), 2);
    }

    #[test]
    fn the_upstream_and_its_counts_follow_the_branch() {
        let section = "/r\nmain\norigin/main\n2\t1\n";
        assert_eq!(parse_location(section), ("/r".into(), "main".into()));
        let status = parse_upstream(section).unwrap();
        assert_eq!(
            status,
            BranchStatus {
                upstream: "origin/main".into(),
                ahead: 2,
                behind: 1
            }
        );
        assert_eq!(
            branch_label("main", Some(&status)),
            "main \u{2191}2 \u{2193}1"
        );
    }

    #[test]
    fn no_upstream_or_a_detached_head_shows_only_the_branch() {
        assert_eq!(parse_upstream("/r\nmain\n\n\n"), None);
        assert_eq!(parse_upstream("/r\n\n\n\n"), None);
        // Older output had only the root and the branch.
        assert_eq!(parse_upstream("/r\nmain\n"), None);
        assert_eq!(branch_status("origin/main", "garbage"), None);
        assert_eq!(branch_label("main", None), "main");
        let even = branch_status("origin/main", "0\t0").unwrap();
        assert_eq!(branch_label("main", Some(&even)), "main");
        let behind = branch_status("origin/main", "0\t3").unwrap();
        assert_eq!(branch_label("main", Some(&behind)), "main \u{2193}3");
    }

    #[test]
    fn the_workspace_command_reads_the_upstream_without_failing_when_there_is_none() {
        let command = workspace_command(&RepoDir::new("/r").unwrap());
        assert!(command.contains("--symbolic-full-name"), "{command}");
        assert!(command.contains("--left-right --count"), "{command}");
        assert!(command.contains("|| { u=; c=; }"), "{command}");
    }

    #[test]
    fn an_untracked_file_is_diffed_against_nothing_from_the_top_of_the_repository() {
        let top = RepoDir::new("/r").unwrap();
        let command = untracked_diff_command(&top, "docs/it's new.txt").unwrap();
        assert!(command.contains("diff --no-index"), "{command}");
        assert!(
            command.contains("--src-prefix=a/ --dst-prefix=b/"),
            "{command}"
        );
        assert!(command.contains("-- /dev/null "), "{command}");
        assert!(command.contains("head -c 2097153"), "{command}");
        assert!(!command.contains("it's new"), "{command}");
        assert!(untracked_diff_command(&top, "../etc/passwd").is_none());
        assert!(untracked_diff_command(&top, "/etc/passwd").is_none());
        assert!(workspace_command(&top).contains("--full-name -- "));
    }

    #[test]
    fn a_group_separator_inside_the_patch_stays_in_the_patch() {
        let out = "+a\u{1D}b\u{1D}/r\nmain\n\u{1D}\u{1D}new.txt\n";
        let s = workspace_sections(out).unwrap();
        assert_eq!(s.diff, "+a\u{1D}b");
        assert_eq!(s.location, "/r\nmain\n");
        assert_eq!(s.untracked, "new.txt\n");
    }

    #[test]
    fn the_working_tree_diff_forces_prefixes_handles_an_unborn_branch_and_is_capped() {
        let command = workspace_command(&RepoDir::new("/r").unwrap());
        assert!(
            command.contains("--src-prefix=a/ --dst-prefix=b/"),
            "{command}"
        );
        assert!(
            command.contains("hash-object -t tree /dev/null"),
            "an unborn branch diffs against the empty tree of the repository's own hash"
        );
        assert!(command.contains("head -c 2097153"), "{command}");
        let commit = commit_command(&RepoDir::new("/r").unwrap(), "abc1234").unwrap();
        assert!(
            commit.contains("--src-prefix=a/ --dst-prefix=b/"),
            "{commit}"
        );
        assert!(commit.contains("head -c 2097153"), "{commit}");
    }

    #[test]
    fn a_patch_past_the_cap_keeps_only_whole_lines() {
        let short = "diff --git a/x b/x\n+a\n";
        assert_eq!(capped_patch(short), (short, false));
        let line = "+".repeat(99) + "\n";
        let long = line.repeat(PATCH_BYTE_CAP / 100 + 1);
        let (cut, truncated) = capped_patch(&long);
        assert!(truncated);
        assert!(cut.len() < PATCH_BYTE_CAP);
        assert!(cut.ends_with(&"+".repeat(99)));
        let exact = "a".repeat(PATCH_BYTE_CAP);
        assert_eq!(capped_patch(&exact), (exact.as_str(), false));
    }

    #[test]
    fn the_not_a_repo_branch_still_yields_five_sections() {
        let out = format!("{NOT_A_REPO}\u{1D}\u{1D}\u{1D}");
        assert_eq!(workspace_sections(&out).unwrap().diff, NOT_A_REPO);
    }

    fn pr_json(number: u32, state: Option<&str>, draft: bool) -> String {
        let state = state.map_or(String::new(), |s| format!(",\"state\":\"{s}\""));
        format!(
            "{{\"number\":{number},\"title\":\"t\",\"headRefName\":\"h\",\"baseRefName\":\"main\",\"url\":\"u\",\"isDraft\":{draft},\"changedFiles\":1,\"reviewDecision\":null{state}}}"
        )
    }

    #[test]
    fn parses_pull_requests_from_gh_json() {
        let json = "[{\"number\":196,\"title\":\"Native interactions\",\"headRefName\":\"feat/native\",\"baseRefName\":\"main\",\"url\":\"https://example.test/pr/196\",\"isDraft\":false,\"changedFiles\":12,\"reviewDecision\":\"REVIEW_REQUIRED\"}]";
        let pulls = parse_pull_requests(json).unwrap();
        assert_eq!(
            pulls,
            [PullRequest {
                number: 196,
                title: "Native interactions".into(),
                head: "feat/native".into(),
                base: "main".into(),
                url: "https://example.test/pr/196".into(),
                is_draft: false,
                changed_files: Some(12),
                review_decision: Some("REVIEW_REQUIRED".into()),
                raw_state: None,
            }]
        );
        assert_eq!(pulls[0].state(), PrState::Open);
    }

    #[test]
    fn an_empty_list_means_there_are_no_pull_requests() {
        assert_eq!(pull_request_result("[]"), PrList::List(vec![]));
        assert_eq!(pull_request_result("  []\n"), PrList::List(vec![]));
    }

    #[test]
    fn a_missing_github_cli_is_reported_as_such() {
        assert_eq!(pull_request_result(GH_MISSING), PrList::ToolMissing);
    }

    #[test]
    fn anything_else_is_carried_back_as_the_reason_it_failed() {
        assert_eq!(
            pull_request_result("gh: set the GH_TOKEN environment variable.\n"),
            PrList::Failed("gh: set the GH_TOKEN environment variable.".into())
        );
        assert_eq!(
            pull_request_result("failed to run git: fatal: not a git repository\nsecond\n"),
            PrList::Failed("failed to run git: fatal: not a git repository".into())
        );
    }

    #[test]
    fn the_list_keeps_open_and_merged_and_drops_closed() {
        let json = format!(
            "[{},{},{}]",
            pr_json(1, Some("OPEN"), false),
            pr_json(2, Some("MERGED"), false),
            pr_json(3, Some("CLOSED"), false)
        );
        let PrList::List(pulls) = pull_request_result(&json) else {
            panic!("expected a list");
        };
        let numbers: Vec<_> = pulls.iter().map(|p| p.number).collect();
        assert_eq!(numbers, [1, 2]);
        assert_eq!(pulls[1].state(), PrState::Merged);
    }

    #[test]
    fn open_and_merged_lists_are_read_together_open_first() {
        let merged = "[{\"number\":2,\"title\":\"m\",\"headRefName\":\"h\",\"baseRefName\":\"main\",\"url\":\"u\",\"isDraft\":false,\"state\":\"MERGED\"}]";
        let out = format!("[{}]\n\u{1D}{merged}\n", pr_json(9, Some("OPEN"), false));
        let PrList::List(pulls) = pull_request_result(&out) else {
            panic!("expected a list");
        };
        let numbers: Vec<_> = pulls.iter().map(|p| p.number).collect();
        assert_eq!(numbers, [9, 2]);
        assert_eq!(pulls[0].changed_files, Some(1));
        assert_eq!(pulls[1].changed_files, None);
        assert_eq!(pulls[1].state(), PrState::Merged);
        assert_eq!(pull_request_result("[]\u{1D}[]"), PrList::List(vec![]));
    }

    #[test]
    fn either_half_failing_fails_the_whole_list() {
        assert_eq!(
            pull_request_result("[]\u{1D}HTTP 502: Bad Gateway\nmore"),
            PrList::Failed("HTTP 502: Bad Gateway".into())
        );
        assert_eq!(
            pull_request_result("gh: auth required\n\u{1D}[]"),
            PrList::Failed("gh: auth required".into())
        );
        assert_eq!(
            pull_request_result("Couldn't open the repository folder.\n"),
            PrList::Failed("Couldn't open the repository folder.".into())
        );
    }

    #[test]
    fn the_pull_request_command_asks_open_and_merged_at_once() {
        let command = pull_requests_command(&RepoDir::new("/r").unwrap());
        assert!(
            command.contains("--state merged --limit 20 --json number,title,headRefName,baseRefName,url,isDraft,state "),
            "{command}"
        );
        assert!(
            command.contains("--state open --limit 50 --json number,title,headRefName,baseRefName,url,isDraft,changedFiles,reviewDecision,state "),
            "{command}"
        );
        assert!(command.contains(" & gh pr list --state open"), "{command}");
        assert!(command.contains("; wait; "), "{command}");
        assert!(command.contains(GH_MISSING), "{command}");
        assert!(!workspace_command(&RepoDir::new("/r").unwrap()).contains("gh pr"));
    }

    /// Runs the real command against a stand-in `gh` that answers the merged half last.
    #[cfg(unix)]
    fn run_pull_requests_command(tmpdir: &str) -> PrList {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let gh = bin.path().join("gh");
        std::fs::write(
            &gh,
            "#!/bin/sh\ncase \"$*\" in\n\
             *'--state merged'*) sleep 0.2; echo '[{\"number\":2,\"title\":\"m\",\"headRefName\":\"h\",\"baseRefName\":\"main\",\"url\":\"u\",\"isDraft\":false,\"state\":\"MERGED\"}]' ;;\n\
             *'--state open'*) echo '[{\"number\":9,\"title\":\"o\",\"headRefName\":\"h\",\"baseRefName\":\"main\",\"url\":\"u\",\"isDraft\":false,\"changedFiles\":4,\"state\":\"OPEN\"}]' ;;\n\
             esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            bin.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let dir = RepoDir::new(repo.path().to_str().unwrap()).unwrap();
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(pull_requests_command(&dir))
            .env("PATH", path)
            .env("TMPDIR", tmpdir)
            .output()
            .unwrap();
        let (text, rc) = unwrap_output(&String::from_utf8(out.stdout).unwrap());
        assert_eq!(rc, Some(0), "{text}");
        pull_request_result(&text)
    }

    #[cfg(unix)]
    #[test]
    fn the_pull_request_command_waits_for_both_halves_on_a_real_shell() {
        let tmp = tempfile::tempdir().unwrap();
        let PrList::List(pulls) = run_pull_requests_command(tmp.path().to_str().unwrap()) else {
            panic!("expected a list");
        };
        assert_eq!(pulls.iter().map(|p| p.number).collect::<Vec<_>>(), [9, 2]);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    /// The detail command with a stand-in `gh` whose repo half is the slow one.
    #[cfg(unix)]
    #[test]
    fn the_detail_command_runs_both_reads_and_the_warm_form_only_the_pr_view() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let log = bin.path().join("calls");
        let gh = bin.path().join("gh");
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\necho \"$1 $2\" >> {}\ncase \"$1\" in\n\
                 repo) sleep 0.2; echo '{{\"squashMergeAllowed\":true}}' ;;\n\
                 pr) echo '{{\"state\":\"OPEN\",\"mergeable\":\"MERGEABLE\",\"mergeStateStatus\":\"CLEAN\",\"isDraft\":false}}' ;;\n\
                 esac\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!(
            "{}:{}",
            bin.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let dir = RepoDir::new(repo.path().to_str().unwrap()).unwrap();
        let run = |with_methods| {
            let out = std::process::Command::new("sh")
                .arg("-c")
                .arg(pr_detail_command(&dir, 7, with_methods))
                .env("PATH", &path)
                .output()
                .unwrap();
            parse_pr_detail(&unwrap_output(&String::from_utf8(out.stdout).unwrap()).0).unwrap()
        };
        assert_eq!(run(true).methods, [MergeMethod::Squash]);
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().count(), 2, "{calls}");
        std::fs::remove_file(&log).unwrap();
        assert!(run(false).methods.is_empty());
        assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), "pr view");
    }

    #[cfg(unix)]
    #[test]
    fn a_host_without_a_temporary_file_says_so() {
        assert_eq!(
            run_pull_requests_command("/nonexistent/tether-test"),
            PrList::Failed("Couldn't create a temporary file on the host.".into())
        );
    }

    #[test]
    fn a_pull_request_without_a_state_field_is_open() {
        let pulls = parse_pull_requests(&format!("[{}]", pr_json(1, None, true))).unwrap();
        assert_eq!(pulls[0].state(), PrState::Open);
        assert!(pulls[0].is_draft);
    }

    #[test]
    fn parses_check_runs_with_their_state_and_link() {
        let json = r#"[{"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://example.test/lint"},
 {"__typename":"CheckRun","name":"ios-build","status":"IN_PROGRESS","conclusion":"","detailsUrl":"https://example.test/ios"},
 {"__typename":"CheckRun","name":"flaky","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://example.test/flaky"}]"#;
        let checks = parse_checks(json);
        let names: Vec<_> = checks.iter().map(|c| c.name.as_str()).collect();
        let states: Vec<_> = checks.iter().map(|c| c.state).collect();
        assert_eq!(names, ["lint", "ios-build", "flaky"]);
        assert_eq!(
            states,
            [CheckState::Passed, CheckState::Running, CheckState::Failed]
        );
        assert_eq!(checks[0].url, "https://example.test/lint");
    }

    #[test]
    fn parses_the_older_status_context_shape_too() {
        let json = r#"[{"__typename":"StatusContext","context":"ci/external","state":"SUCCESS","targetUrl":"https://example.test/ext"}]"#;
        let checks = parse_checks(json);
        assert_eq!(checks[0].name, "ci/external");
        assert_eq!(checks[0].state, CheckState::Passed);
        assert_eq!(checks[0].url, "https://example.test/ext");
    }

    #[test]
    fn skipped_and_neutral_runs_are_not_failures() {
        let json = r#"[{"name":"optional","status":"COMPLETED","conclusion":"SKIPPED","detailsUrl":""},
 {"name":"advisory","status":"COMPLETED","conclusion":"NEUTRAL","detailsUrl":""}]"#;
        let states: Vec<_> = parse_checks(json).iter().map(|c| c.state).collect();
        assert_eq!(states, [CheckState::Skipped, CheckState::Skipped]);
    }

    #[test]
    fn unreadable_output_yields_no_checks() {
        assert!(parse_checks("not json").is_empty());
        assert!(parse_checks("[]").is_empty());
    }

    fn check(state: CheckState) -> GitCheck {
        GitCheck {
            name: "c".into(),
            state,
            url: String::new(),
        }
    }

    #[test]
    fn a_pipeline_is_running_until_every_check_settles() {
        assert!(is_running(&[
            check(CheckState::Running),
            check(CheckState::Passed)
        ]));
        assert!(!is_running(&[check(CheckState::Failed)]));
        assert!(!is_running(&[]));
    }

    #[test]
    fn the_headline_names_what_matters_first() {
        use CheckState::*;
        assert_eq!(check_headline(&[]), "No checks");
        assert_eq!(
            check_headline(&[check(Passed), check(Passed)]),
            "2 checks passed"
        );
        assert_eq!(check_headline(&[check(Passed)]), "1 check passed");
        assert_eq!(check_headline(&[check(Failed), check(Passed)]), "1 failing");
        assert_eq!(
            check_headline(&[check(Failed), check(Running)]),
            "1 failing"
        );
        assert_eq!(
            check_headline(&[check(Running), check(Passed)]),
            "1 of 2 running"
        );
    }

    #[test]
    fn the_rollup_is_the_worst_state() {
        use CheckState::*;
        assert_eq!(
            rollup(&[check(Passed), check(Running), check(Failed)]),
            Some(Failed)
        );
        assert_eq!(rollup(&[check(Passed), check(Running)]), Some(Running));
        assert_eq!(rollup(&[check(Passed)]), Some(Passed));
        assert_eq!(rollup(&[]), None);
    }

    fn gate(status: &str, mergeable: &str, draft: bool) -> MergeGate {
        merge_gate(&format!(
            "{{\"mergeable\":\"{mergeable}\",\"mergeStateStatus\":\"{status}\",\"isDraft\":{draft}}}"
        ))
    }

    #[test]
    fn github_says_the_pull_request_can_merge() {
        for status in ["CLEAN", "UNSTABLE", "HAS_HOOKS"] {
            assert_eq!(
                gate(status, "MERGEABLE", false),
                MergeGate::Ready,
                "{status}"
            );
        }
        assert!(MergeGate::Ready.can_merge());
    }

    #[test]
    fn each_refusal_keeps_the_reason_github_gave() {
        assert_eq!(gate("BLOCKED", "MERGEABLE", false), MergeGate::Blocked);
        assert_eq!(gate("BEHIND", "MERGEABLE", false), MergeGate::Behind);
        assert_eq!(gate("DIRTY", "MERGEABLE", false), MergeGate::Conflicted);
        assert_eq!(gate("DRAFT", "MERGEABLE", false), MergeGate::Draft);
        for g in [
            MergeGate::Blocked,
            MergeGate::Behind,
            MergeGate::Conflicted,
            MergeGate::Draft,
            MergeGate::Computing,
        ] {
            assert!(!g.can_merge());
            assert!(!g.reason().is_empty());
        }
    }

    #[test]
    fn a_conflict_outranks_blocked_and_a_draft_outranks_everything() {
        assert_eq!(gate("BLOCKED", "CONFLICTING", false), MergeGate::Conflicted);
        assert_eq!(gate("BLOCKED", "MERGEABLE", true), MergeGate::Draft);
        assert_eq!(gate("BEHIND", "MERGEABLE", true), MergeGate::Draft);
    }

    #[test]
    fn an_undecided_github_never_allows_a_merge() {
        assert_eq!(gate("UNKNOWN", "MERGEABLE", false), MergeGate::Computing);
        assert_eq!(gate("CLEAN", "UNKNOWN", false), MergeGate::Computing);
        assert_eq!(merge_gate("not json"), MergeGate::Computing);
        assert_eq!(merge_gate("{}"), MergeGate::Computing);
        assert_eq!(MergeGate::Ready.reason(), "Ready to merge");
    }

    #[test]
    fn only_the_methods_the_repository_allows_are_offered() {
        let json =
            r#"{"mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":true}"#;
        assert_eq!(
            allowed_merge_methods(json),
            [MergeMethod::Squash, MergeMethod::Rebase]
        );
        let all =
            r#"{"mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":true}"#;
        assert_eq!(
            allowed_merge_methods(all),
            [MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase]
        );
        assert!(allowed_merge_methods("gh: not found").is_empty());
        assert!(
            allowed_merge_methods(
                r#"{"mergeCommitAllowed":false,"squashMergeAllowed":false,"rebaseMergeAllowed":false}"#
            )
            .is_empty()
        );
    }

    #[test]
    fn each_method_carries_its_flag_and_a_label() {
        assert_eq!(MergeMethod::Merge.flag(), "--merge");
        assert_eq!(MergeMethod::Squash.flag(), "--squash");
        assert_eq!(MergeMethod::Rebase.flag(), "--rebase");
        assert_eq!(MergeMethod::Squash.label(), "Squash and merge");
        assert_eq!(
            default_method(&[MergeMethod::Merge, MergeMethod::Squash]),
            Some(MergeMethod::Squash)
        );
        assert_eq!(
            default_method(&[MergeMethod::Rebase]),
            Some(MergeMethod::Rebase)
        );
        assert_eq!(default_method(&[]), None);
    }

    #[test]
    fn the_detail_reads_checks_gate_methods_and_state() {
        let pr = r#"{"statusCheckRollup":[{"name":"lint","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"u"}],"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isDraft":false,"state":"OPEN","body":"x"}"#;
        let repo =
            r#"{"mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":false}"#;
        let detail = parse_pr_detail(&format!("{pr}\u{1E}{repo}")).unwrap();
        assert_eq!(detail.checks.len(), 1);
        assert_eq!(detail.gate, MergeGate::Ready);
        assert_eq!(detail.methods, [MergeMethod::Squash]);
        assert!(detail.can_merge());
        assert!(detail.settled());
        assert!(detail.marked_merged().merged());
        assert!(!detail.marked_merged().can_merge());
    }

    #[test]
    fn a_detail_without_repository_settings_offers_no_merge() {
        let pr = r#"{"statusCheckRollup":[],"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isDraft":false,"state":"OPEN"}"#;
        let detail = parse_pr_detail(pr).unwrap();
        assert!(detail.methods.is_empty());
        assert!(!detail.can_merge());
        assert!(parse_pr_detail("gh: nope").is_none());
    }

    #[test]
    fn a_merged_or_closed_pull_request_cannot_merge_again() {
        let pr = r#"{"statusCheckRollup":[],"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","isDraft":false,"state":"MERGED"}"#;
        let repo = r#"{"squashMergeAllowed":true}"#;
        let detail = parse_pr_detail(&format!("{pr}\u{1E}{repo}")).unwrap();
        assert!(detail.merged());
        assert!(!detail.can_merge());
    }

    #[test]
    fn directories_and_paths_are_validated_before_they_reach_a_command() {
        assert!(RepoDir::new("/home/u/src").is_some());
        assert!(RepoDir::new("relative").is_none());
        assert!(RepoDir::new("/a\nb").is_none());
        assert!(RepoDir::new("").is_none());
        assert!(valid_commit_id("abc1234"));
        assert!(!valid_commit_id("abc; rm -rf /"));
        assert!(!valid_commit_id("ab"));
        assert!(valid_repo_relative("docs/guide.md"));
        assert!(!valid_repo_relative("../etc/passwd"));
        assert!(!valid_repo_relative("a/../../b"));
        assert!(!valid_repo_relative("/etc/passwd"));
        assert!(!valid_repo_relative("a\nb"));
        assert_eq!(
            join_repo_path("/repo/", "docs/a.md").as_deref(),
            Some("/repo/docs/a.md")
        );
        assert_eq!(join_repo_path("/repo", "../x"), None);
    }

    #[test]
    fn every_command_quotes_what_it_interpolates() {
        let dir = RepoDir::new("/home/u/it's here").unwrap();
        for command in [
            workspace_command(&dir),
            pull_requests_command(&dir),
            pr_detail_command(&dir, 7, true),
            pr_detail_command(&dir, 7, false),
            pr_diff_command(&dir, 7),
            merge_command(&dir, 7, MergeMethod::Squash),
            commit_command(&dir, "abc1234").unwrap(),
            docs_command(&dir),
        ] {
            assert!(command.starts_with("sh -c "), "{command}");
            assert!(!command.contains("it's here"), "{command}");
        }
        assert!(commit_command(&dir, "abc; touch x").is_none());
        assert!(merge_command(&dir, 7, MergeMethod::Squash).contains("--squash"));
    }

    #[test]
    fn a_wrapped_command_reports_its_exit_status_even_when_it_fails() {
        let command = wrap("echo hi; exit 3");
        assert!(command.starts_with("sh -c 'export GIT_OPTIONAL_LOCKS=0; "));
        assert!(workspace_command(&RepoDir::new("/r").unwrap()).contains("GIT_OPTIONAL_LOCKS=0"));
        assert_eq!(
            unwrap_output("hi\n\n__TETHER_RC__3"),
            ("hi\n".to_owned(), Some(3))
        );
        assert_eq!(unwrap_output("plain"), ("plain".to_owned(), None));
    }

    #[test]
    fn the_file_command_asks_for_one_byte_past_the_cap() {
        let command = read_file_command("/r/docs/a b.md", 1000).unwrap();
        assert!(command.contains("head -c 1001"));
        assert!(read_file_command("relative.md", 10).is_none());
        assert_eq!(
            readlink_cwd_command(42).unwrap(),
            "readlink /proc/42/cwd 2>/dev/null"
        );
        assert!(readlink_cwd_command(0).is_none());
    }

    #[test]
    fn the_first_line_skips_blank_lines() {
        assert_eq!(first_line("\n\n  boom \nmore"), "boom");
        assert_eq!(first_line(""), "");
    }
}
