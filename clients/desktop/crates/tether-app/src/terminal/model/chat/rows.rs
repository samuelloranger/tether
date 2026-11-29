//! The transcript as rows: the agent's prose at full width, runs of tool calls as one surface,
//! everything else quiet. Only the recent window is laid out; "Earlier messages" grows it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tether_core::acp::agent;
use tether_core::acp::diff::{self, DiffRowKind};
use tether_core::acp::files::ChatFiles;
use tether_core::acp::format;
use tether_core::acp::grouping::{self, Block};
use tether_core::acp::images::ImageRef;
use tether_core::acp::message::ToolStatus;
use tether_core::acp::question::QuestionState;
use tether_core::acp::reducer::{
    ChatState, CompactionStatus, Item, ItemKind, ToolCall, Turn, subagent_transcript,
};
use tether_core::acp::tooldetail;
use tether_core::acp::turns::{self, DiffCounts};
use tether_core::acp::verbs;

use super::session::{Session, SignIn};
use super::view::{DiffKind, Entry, EntryBody, Picture, Pixels, Row, RowBody, TaskView, ToolState};

pub struct RowCtx<'a> {
    pub host: &'a str,
    pub files: Option<&'a ChatFiles>,
    pub thumbs: &'a HashMap<String, Arc<Pixels>>,
    /// What a running turn may show instead of "Working…".
    pub verbs: &'a [String],
    /// Pictures the rows show that have no thumbnail yet, with the file to make one from.
    pub need: Vec<(String, std::path::PathBuf)>,
    pub diffs: &'a mut DiffCounts,
}

fn diff_kind(kind: DiffRowKind) -> DiffKind {
    match kind {
        DiffRowKind::Hunk => DiffKind::Hunk,
        DiffRowKind::Added => DiffKind::Added,
        DiffRowKind::Removed => DiffKind::Removed,
        DiffRowKind::Context => DiffKind::Context,
        DiffRowKind::Plain => DiffKind::Plain,
    }
}

fn number(n: Option<usize>) -> String {
    n.map(|n| n.to_string()).unwrap_or_default()
}

/// Items that stay in the scroll: an unanswered permission or question lives in its card.
/// The transcript's items: pending asks live in their cards and queued messages above the
/// composer until they start.
pub fn visible(state: &ChatState) -> Vec<Item> {
    state
        .items
        .iter()
        .filter(|i| match &i.kind {
            ItemKind::Permission(p) => p.resolved_option_id.is_some(),
            ItemKind::Question(q) => !q.is_pending(),
            ItemKind::User { .. } => !state.is_queued(i.id),
            _ => true,
        })
        .cloned()
        .collect()
}

/// The block the laid-out window begins at now, when it does not begin at the first one.
pub fn current_start(s: &Session) -> Option<i64> {
    let blocks = grouping::blocks(&visible(s.state()));
    let last: Vec<i64> = blocks.iter().map(Block::last_id).collect();
    let range = grouping::window_range(&last, s.window_start);
    (range.start > 0).then(|| last[range.start])
}

pub fn earlier_start(s: &Session) -> Option<i64> {
    let blocks = grouping::blocks(&visible(s.state()));
    let last: Vec<i64> = blocks.iter().map(Block::last_id).collect();
    let range = grouping::window_range(&last, s.window_start);
    grouping::earlier_start(&last, range)
}

fn pictures(s: &Session, refs: &[ImageRef], ctx: &mut RowCtx<'_>) -> Vec<Picture> {
    refs.iter()
        .map(|r| {
            let pixels = ctx.thumbs.get(&r.id).cloned();
            if pixels.is_none()
                && let Some(files) = ctx.files
            {
                let path = files.images(&s.name).path(r);
                ctx.need.push((r.id.clone(), path));
            }
            Picture {
                id: r.id.clone(),
                width: r.pixel_width.unwrap_or(4),
                height: r.pixel_height.unwrap_or(3),
                pixels,
            }
        })
        .collect()
}

/// Messages waiting for the running turn, oldest first, as one line each.
pub fn queued(s: &Session) -> (Vec<String>, Vec<String>) {
    let state = s.state();
    let line = |text: &str, images: usize| match (text.trim(), images) {
        ("", n) => format::image_label(n),
        (t, 0) => t.to_string(),
        (t, n) => format!("{} \u{00B7} {t}", format::image_label(n)),
    };
    let mut lines: Vec<String> = state
        .queued_item_ids
        .iter()
        .filter_map(|id| state.items.iter().find(|i| i.id == *id))
        .filter_map(|item| match &item.kind {
            ItemKind::User {
                text, image_count, ..
            } => Some(line(text, *image_count)),
            _ => None,
        })
        .collect();
    let mut keys = vec![String::new(); lines.len()];
    let steerable = s.is_working() && !s.steer_refused;
    for m in s.held() {
        lines.push(line(&m.text, m.image_count()));
        keys.push(if steerable {
            m.id.to_string()
        } else {
            String::new()
        });
    }
    (lines, keys)
}

/// A strip row is one line tall: a multi-line command keeps its first line, marked as cut.
fn strip_title(title: &str) -> String {
    let mut lines = title.lines().map(str::trim).filter(|l| !l.is_empty());
    let first = lines.next().unwrap_or_default();
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first.to_string()
    }
}

/// The background commands still running, each with the key of the row that opens it.
pub fn tasks(s: &Session) -> Vec<TaskView> {
    let mut out = Vec::new();
    for item in &s.state().items {
        let ItemKind::Tool(call) = &item.kind else {
            continue;
        };
        let key = format!("item:{}", item.id);
        if call.is_background_running() {
            out.push(TaskView {
                key: key.clone(),
                title: strip_title(&call.title),
            });
        }
        for child in call.children.iter().filter(|c| c.is_background_running()) {
            out.push(TaskView {
                key: format!("child:{key}:{}", child.id),
                title: strip_title(&child.title),
            });
        }
    }
    out
}

/// A background launch completes at once; only the host's listing knows when its run ends.
fn subagent_working(s: &Session, call: &ToolCall) -> bool {
    !s.has_ended()
        && (call.is_active()
            || matches!(
                s.tool_status(call),
                ToolStatus::Pending | ToolStatus::InProgress
            ))
}

/// The subagents still working, each with the key of the row that opens its chat.
pub fn subagents(s: &Session) -> Vec<TaskView> {
    s.state()
        .items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::Tool(call) if call.subagent.is_some() && subagent_working(s, call) => {
                Some(TaskView {
                    key: format!("item:{}", item.id),
                    title: strip_title(&call.subagent_title()),
                })
            }
            _ => None,
        })
        .collect()
}

/// The launch call a subagent row key (`item:<id>`) names.
pub fn launch_call(state: &ChatState, key: &str) -> Option<String> {
    let id: i64 = key.strip_prefix("item:")?.parse().ok()?;
    state.items.iter().find_map(|item| match &item.kind {
        ItemKind::Tool(call) if item.id == id && call.subagent.is_some() => Some(call.id.clone()),
        _ => None,
    })
}

/// The top-level launch row a subagent chat opens on, with its item id.
pub fn launch<'a>(state: &'a ChatState, call_id: &str) -> Option<(i64, &'a ToolCall)> {
    state.items.iter().find_map(|item| match &item.kind {
        ItemKind::Tool(call) if call.subagent.is_some() && call.id == call_id => {
            Some((item.id, call))
        }
        _ => None,
    })
}

/// "model · background · running", the muted line under a subagent chat's title.
pub fn subagent_subtitle(s: &Session, call: &ToolCall) -> String {
    let info = call.subagent.as_ref();
    let mut parts = Vec::new();
    if let Some(model) = info.and_then(|i| i.model.clone()) {
        parts.push(model);
    }
    if info.is_some_and(|i| i.background) {
        parts.push("background".to_string());
    }
    parts.push(
        match status(s.tool_status(call), subagent_working(s, call)) {
            ToolState::Running => "running",
            ToolState::Failed => "failed",
            ToolState::Done => "done",
        }
        .to_string(),
    );
    parts.join(" \u{00B7} ")
}

/// A subagent's chat as rows, through the same builders as the main transcript. Its items get
/// ids no main-transcript item has, so folding a row here never folds one there.
pub fn build_subagent(
    s: &Session,
    launch_id: i64,
    call: &ToolCall,
    ctx: &mut RowCtx<'_>,
) -> Vec<Row> {
    let items: Vec<Item> = subagent_transcript(call)
        .into_iter()
        .map(|mut item| {
            item.id = -(launch_id * 100_000 + item.id) - 1;
            item
        })
        .collect();
    let last_item = items.last().map(|i| i.id);
    let mut rows = Vec::new();
    for block in grouping::blocks(&items) {
        match &block {
            Block::Item(item) => item_rows(s, item, last_item, ctx, &mut rows),
            Block::Tools(tools) => rows.push(Row {
                key: format!("tools:{}", tools[0].id),
                body: RowBody::Tools(tool_entries(s, tools, None, ctx)),
            }),
        }
    }
    if rows.is_empty() {
        rows.push(Row {
            key: "empty".into(),
            body: RowBody::Empty {
                message: "Nothing here yet".into(),
                folder: String::new(),
            },
        });
    }
    if subagent_working(s, call) {
        rows.push(Row {
            key: "working".into(),
            body: RowBody::Working(verbs::pick(
                agent::spinner_verbs(s.agent(), ctx.verbs),
                launch_id,
            )),
        });
    }
    rows
}

/// Changes when a new prompt starts a turn, so a turn keeps one word.
fn turn_seed(state: &ChatState) -> i64 {
    state
        .items
        .iter()
        .rev()
        .find(|i| matches!(i.kind, ItemKind::User { .. }) && !state.is_queued(i.id))
        .map_or(0, |i| i.id)
}

pub fn build(s: &Session, ctx: &mut RowCtx<'_>) -> Vec<Row> {
    let state = s.state();
    let mut rows = Vec::new();
    if state.items.is_empty() {
        rows.push(Row {
            key: "empty".into(),
            body: RowBody::Empty {
                message: if s.read_only {
                    "Nothing here yet".into()
                } else {
                    "Ask the agent anything".into()
                },
                folder: s.cwd.clone(),
            },
        });
    }
    let blocks = grouping::blocks(&visible(state));
    let last: Vec<i64> = blocks.iter().map(Block::last_id).collect();
    let range = grouping::window_range(&last, s.window_start);
    if range.start > 0 {
        rows.push(Row {
            key: "earlier".into(),
            body: RowBody::Earlier,
        });
    }
    let last_item = state.items.last().map(|i| i.id);
    let shown = visible(state);
    let working = s.is_working();
    let finished: HashSet<i64> = shown[..turns::finished_len(&shown, working)]
        .iter()
        .map(|i| i.id)
        .collect();
    for block in &blocks[range] {
        match block {
            Block::Item(item) => item_rows(s, item, last_item, ctx, &mut rows),
            Block::Tools(items) => {
                let fold = finished
                    .contains(&block.last_id())
                    .then(|| fold_of(s, items))
                    .flatten();
                rows.push(Row {
                    key: format!("tools:{}", items[0].id),
                    body: RowBody::Tools(tool_entries(s, items, fold, ctx)),
                });
            }
        }
    }
    for failed in s.outbox.failed() {
        let note = if failed.images_not_kept() {
            "Images not kept".to_string()
        } else if failed.image_count() > 0 {
            format::image_label(failed.image_count())
        } else {
            String::new()
        };
        rows.push(Row {
            key: failed.id.to_string(),
            body: RowBody::NotSent {
                text: failed.text.clone(),
                note,
                can_retry: s.can_send() && failed.can_retry(),
            },
        });
    }
    if state.turn == Turn::Working && !s.answer_pending() {
        rows.push(Row {
            key: "working".into(),
            body: RowBody::Working(state.subagent_activity().unwrap_or_else(|| {
                verbs::pick(agent::spinner_verbs(s.agent(), ctx.verbs), turn_seed(state))
            })),
        });
    }
    rows
}

fn state_selectable(state: &ChatState, id: i64) -> bool {
    state.turn != Turn::Working
        || state
            .items
            .iter()
            .rev()
            .find(|i| matches!(i.kind, ItemKind::User { .. }) && !state.is_queued(i.id))
            .is_some_and(|user| id <= user.id)
}

fn item_rows(
    s: &Session,
    item: &Item,
    last_item: Option<i64>,
    ctx: &mut RowCtx<'_>,
    rows: &mut Vec<Row>,
) {
    let key = format!("item:{}", item.id);
    let body = match &item.kind {
        ItemKind::Card(card) => RowBody::Card {
            card: Box::new(card.clone()),
            images: pictures(s, &card.image.iter().cloned().collect::<Vec<_>>(), ctx),
            expanded: s.expanded.iter().cloned().collect(),
            enabled: s.can_send() && !s.card_pending(&card.id),
            pending: s.card_pending(&card.id),
        },
        ItemKind::User {
            text,
            image_count,
            images,
            ..
        } => RowBody::User {
            text: text.clone(),
            images: pictures(s, images, ctx),
            image_label: if images.is_empty() && *image_count > 0 {
                format::image_label(*image_count)
            } else {
                String::new()
            },
        },
        ItemKind::Assistant { text, .. } => RowBody::Markdown {
            items: tether_core::markdown::items(text),
            selectable: state_selectable(s.state(), item.id),
        },
        ItemKind::Images { refs, .. } => RowBody::Pictures(pictures(s, refs, ctx)),
        ItemKind::Thought { text } => RowBody::Thought {
            text: text.clone(),
            open: s.expanded.contains(&key),
            selectable: state_selectable(s.state(), item.id),
        },
        ItemKind::Tool(_) | ItemKind::Permission(_) => {
            RowBody::Tools(tool_entries(s, std::slice::from_ref(item), None, ctx))
        }
        ItemKind::Question(q) => {
            let (answer, answered) = match &q.state {
                QuestionState::Pending => return,
                QuestionState::Answered(_) => (
                    q.answer_summary().unwrap_or_else(|| "Answered".into()),
                    true,
                ),
                QuestionState::Declined => ("Declined".into(), false),
                QuestionState::Cancelled => ("No answer".into(), false),
            };
            RowBody::Answered {
                question: q.message.clone(),
                answer,
                answered,
            }
        }
        ItemKind::Plan(entries) => {
            let open = s.expanded.contains(&key);
            let done = entries.iter().filter(|e| e.status == "completed").count();
            let current = entries
                .iter()
                .find(|e| e.status == "in_progress")
                .map(|e| e.content.clone())
                .unwrap_or_default();
            let steps = if open {
                entries
                    .iter()
                    .enumerate()
                    .map(|(n, e)| Entry {
                        key: format!("{key}:step:{n}"),
                        depth: 0,
                        rail: 0,
                        body: EntryBody::PlanStep {
                            state: match e.status.as_str() {
                                "completed" => 2,
                                "in_progress" => 1,
                                _ => 0,
                            },
                            text: e.content.clone(),
                        },
                    })
                    .collect()
            } else {
                Vec::new()
            };
            RowBody::Plan {
                summary: format!("Plan \u{00B7} {done} of {}", entries.len()),
                current,
                open,
                steps,
            }
        }
        ItemKind::Notice(text) => RowBody::Notice(text.clone()),
        ItemKind::AgentNotice {
            severity,
            title,
            description,
        } => RowBody::AgentNotice {
            severity: match severity.as_deref() {
                Some("info") => 1,
                Some("warning") => 2,
                Some("error") => 3,
                _ => 0,
            },
            title: title.clone(),
            description: description.clone().unwrap_or_default(),
        },
        ItemKind::Compaction {
            status, summary, ..
        } => RowBody::Compaction {
            state: match status {
                CompactionStatus::InProgress => 0,
                CompactionStatus::Completed => 1,
                CompactionStatus::Failed => 2,
                CompactionStatus::Cancelled => 3,
            },
            label: match status {
                CompactionStatus::InProgress => "Compacting context\u{2026}",
                CompactionStatus::Completed => "Context compacted",
                CompactionStatus::Failed => "Compaction failed",
                CompactionStatus::Cancelled => "Compaction cancelled",
            }
            .into(),
            summary: summary.trim().to_string(),
            open: s.expanded.contains(&key) && !summary.trim().is_empty(),
        },
        ItemKind::Error(text) => RowBody::Error(text.clone()),
        ItemKind::Divider(text) => RowBody::Divider(text.clone()),
        ItemKind::SignedOut => RowBody::SignedOut {
            message: agent::sign_in_message(s.agent(), ctx.host),
            retry: (s.needs_sign_in() && Some(item.id) == last_item).then_some(match s.sign_in {
                SignIn::Idle => 0,
                SignIn::Checking => 1,
                SignIn::StillSignedOut => 2,
            }),
        },
    };
    rows.push(Row { key, body });
}

fn status(shown: ToolStatus, active: bool) -> ToolState {
    if active {
        ToolState::Running
    } else if shown == ToolStatus::Failed {
        ToolState::Failed
    } else {
        ToolState::Done
    }
}

/// The key a finished turn's run of steps is folded or opened under.
pub fn fold_key(items: &[Item]) -> String {
    format!("fold:{}", items[0].id)
}

fn top_calls(items: &[Item]) -> Vec<&ToolCall> {
    items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::Tool(call) => Some(call),
            _ => None,
        })
        .collect()
}

/// Two or more steps fold; one still running, or a command running in the background, keeps
/// its row in view. The folded run's summary, failures and whether the reader opened it.
fn fold_of(s: &Session, items: &[Item]) -> Option<(String, usize, bool)> {
    let calls = top_calls(items);
    let busy = |c: &&ToolCall| {
        c.is_active()
            || c.is_background_running()
            || matches!(
                s.tool_status(c),
                ToolStatus::Pending | ToolStatus::InProgress
            )
    };
    if calls.len() < 2 || calls.iter().any(busy) {
        return None;
    }
    let failed = calls
        .iter()
        .filter(|c| c.status == ToolStatus::Failed)
        .count();
    Some((
        turns::fold_summary(&calls),
        failed,
        s.expanded.contains(&fold_key(items)),
    ))
}

/// The fold key of the run of steps the item at `key` (a tool row or one of its children) sits in.
pub fn fold_key_of(s: &Session, key: &str) -> Option<String> {
    let id: i64 = key
        .strip_prefix("item:")
        .or_else(|| key.strip_prefix("child:item:"))?
        .split(':')
        .next()?
        .parse()
        .ok()?;
    grouping::blocks(&visible(s.state()))
        .into_iter()
        .find_map(|block| match block {
            Block::Tools(items) if items.iter().any(|i| i.id == id) => Some(fold_key(&items)),
            _ => None,
        })
}

/// Dots are the rows that carry one; the rail runs from the first to the last of them.
fn lay_rail(entries: &mut [Entry]) {
    let dot = |e: &Entry| {
        matches!(
            e.body,
            EntryBody::Tool { .. } | EntryBody::Resolved { .. } | EntryBody::Fold { .. }
        )
    };
    let Some(first) = entries.iter().position(dot) else {
        return;
    };
    let last = entries.iter().rposition(dot).unwrap_or(first);
    for (i, e) in entries.iter_mut().enumerate() {
        e.rail = match i {
            _ if first == last || i < first || i > last => 0,
            _ if i == first => 2,
            _ if i == last => 3,
            _ => 1,
        };
    }
}

fn tool_entries(
    s: &Session,
    items: &[Item],
    fold: Option<(String, usize, bool)>,
    ctx: &mut RowCtx<'_>,
) -> Vec<Entry> {
    let mut out = Vec::new();
    let folded = fold.as_ref().is_some_and(|(_, _, open)| !open);
    if let Some((summary, failed, open)) = fold {
        out.push(Entry {
            key: fold_key(items),
            depth: 0,
            rail: 0,
            body: EntryBody::Fold {
                summary,
                failed,
                open,
            },
        });
    }
    for item in items.iter().filter(|_| !folded) {
        let key = format!("item:{}", item.id);
        match &item.kind {
            ItemKind::Tool(call) if call.subagent.is_some() => {
                subagent(s, call, &key, ctx, &mut out);
            }
            ItemKind::Tool(call) => tool(s, call, &key, 0, ctx, &mut out),
            ItemKind::Permission(p) => {
                let Some(resolved) = &p.resolved_option_id else {
                    continue;
                };
                let option = p.options.iter().find(|o| &o.option_id == resolved);
                out.push(Entry {
                    key,
                    depth: 0,
                    rail: 0,
                    body: EntryBody::Resolved {
                        title: format!(
                            "{} \u{00B7} {}",
                            option.map_or("Cancelled", |o| o.name.as_str()),
                            p.title
                        ),
                    },
                });
            }
            _ => {}
        }
    }
    lay_rail(&mut out);
    out
}

/// A closed tool row shows at most two lines of its title (a heredoc command can run to hundreds).
fn two_lines(title: &str) -> Option<String> {
    let mut lines = title.trim_end().lines();
    let kept: Vec<&str> = lines.by_ref().take(2).collect();
    lines.next()?;
    Some(kept.join("\n") + " \u{2026}")
}

fn tool(
    s: &Session,
    call: &ToolCall,
    key: &str,
    depth: u8,
    ctx: &mut RowCtx<'_>,
    out: &mut Vec<Entry>,
) {
    let counts = call.diff.as_ref().map(|d| ctx.diffs.count(d, &s.cwd));
    let short = two_lines(call.display_title());
    // A Workflow row the host lists opens the run's sheet instead of unfolding.
    let sheet = s.workflow_listed(call);
    let shown = s.tool_status(call);
    let expandable = sheet
        || call.diff.is_some()
        || !call.images.is_empty()
        || short.is_some()
        || tooldetail::has_content(call.text.as_deref(), call.raw_output.as_deref());
    let open = expandable && !sheet && s.expanded.contains(key);
    let running = matches!(shown, ToolStatus::Pending | ToolStatus::InProgress);
    out.push(Entry {
        key: key.to_string(),
        depth,
        rail: 0,
        body: EntryBody::Tool {
            title: short
                .filter(|_| !open)
                .unwrap_or_else(|| call.display_title().to_string()),
            subtitle: String::new(),
            state: status(shown, running || call.is_background_running()),
            added: counts.as_ref().map_or(0, |c| c.1),
            removed: counts.as_ref().map_or(0, |c| c.2),
            expandable,
            open,
            background: call.is_background_running(),
            chat: false,
        },
    });
    if !open {
        return;
    }
    if let Some(d) = &call.diff {
        let file = diff::file_for(d, &s.cwd);
        for (n, row) in file.rows.iter().enumerate() {
            out.push(Entry {
                key: format!("{key}:diff:{n}"),
                depth,
                rail: 0,
                body: EntryBody::Diff {
                    selectable: !running && !call.is_background_running(),
                    kind: diff_kind(row.kind),
                    old: number(row.old_line),
                    new: number(row.new_line),
                    text: row.text.clone(),
                },
            });
        }
        return;
    }
    if !call.images.is_empty() {
        out.push(Entry {
            key: format!("{key}:images"),
            depth,
            rail: 0,
            body: EntryBody::Pictures(pictures(s, &call.images, ctx)),
        });
    }
    out.push(Entry {
        key: format!("{key}:md"),
        depth,
        rail: 0,
        body: EntryBody::Markdown {
            items: tooldetail::blocks(call.text.as_deref(), call.raw_output.as_deref()),
            selectable: !running && !call.is_background_running(),
        },
    });
}

fn subagent(s: &Session, call: &ToolCall, key: &str, ctx: &mut RowCtx<'_>, out: &mut Vec<Entry>) {
    let info = call.subagent.as_ref();
    let background = info.is_some_and(|i| i.background);
    let report = (!background && tooldetail::has_content(call.text.as_deref(), None))
        .then(|| call.text.clone())
        .flatten();
    let brief = info
        .and_then(|i| i.prompt.clone())
        .filter(|p| !p.trim().is_empty());
    let expandable = !call.children.is_empty() || brief.is_some() || report.is_some();
    let open = expandable && s.expanded.contains(key);
    let shown = s.tool_status(call);
    let mut parts = Vec::new();
    if let Some(model) = info.and_then(|i| i.model.clone()) {
        parts.push(model);
    }
    if background {
        parts.push("background".to_string());
    }
    match call.children.len() {
        0 => {}
        1 => parts.push("1 tool call".into()),
        n => parts.push(format!("{n} tool calls")),
    }
    out.push(Entry {
        key: key.to_string(),
        depth: 0,
        rail: 0,
        body: EntryBody::Tool {
            title: call.subagent_title(),
            subtitle: parts.join(" \u{00B7} "),
            state: status(
                shown,
                matches!(shown, ToolStatus::Pending | ToolStatus::InProgress) || call.is_active(),
            ),
            added: 0,
            removed: 0,
            expandable,
            open,
            background: false,
            // Only a top-level launch opens a chat; a nested one lives inside its parent's.
            chat: launch_call(s.state(), key).is_some(),
        },
    });
    if !open {
        return;
    }
    for child in &call.children {
        let child_key = format!("child:{key}:{}", child.id);
        tool(s, child, &child_key, 1, ctx, out);
    }
    if let Some(brief) = brief {
        let brief_key = format!("brief:{key}");
        let brief_open = s.expanded.contains(&brief_key);
        out.push(Entry {
            key: brief_key.clone(),
            depth: 0,
            rail: 0,
            body: EntryBody::BriefToggle { open: brief_open },
        });
        if brief_open {
            out.push(Entry {
                key: format!("{brief_key}:md"),
                depth: 0,
                rail: 0,
                body: EntryBody::Markdown {
                    items: tooldetail::blocks(Some(&brief), None),
                    selectable: true,
                },
            });
        }
    }
    if let Some(report) = report {
        out.push(Entry {
            key: format!("report:{key}"),
            depth: 0,
            rail: 0,
            body: EntryBody::ReportLabel,
        });
        out.push(Entry {
            key: format!("report:{key}:md"),
            depth: 0,
            rail: 0,
            body: EntryBody::Markdown {
                items: tooldetail::blocks(Some(&report), None),
                selectable: !call.is_active(),
            },
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn strip_titles_keep_one_line() {
        assert_eq!(super::strip_title("bun run dev"), "bun run dev");
        assert_eq!(
            super::strip_title("\nheads=(a b)\n  for i in 1 2; do\n done"),
            "heads=(a b) …"
        );
    }

    use super::two_lines;

    #[test]
    fn a_long_title_keeps_two_lines_and_a_short_one_is_left_alone() {
        assert_eq!(
            two_lines("cat <<EOF\na\nb\nEOF"),
            Some("cat <<EOF\na \u{2026}".into())
        );
        assert_eq!(two_lines("git status\nls\n"), None);
        assert_eq!(two_lines("Read file"), None);
    }
}
