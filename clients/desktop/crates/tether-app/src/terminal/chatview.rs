//! The chat pane's Slint side: the model's `ChatScreen` in, callbacks back as messages.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use slint::{ComponentHandle, Model, ModelRc, SharedPixelBuffer, SharedString, VecModel};
use tether_core::markdown::{Item as MdItem, ItemKind, TableAlignment};

use crate::terminal::model::Msg;
use crate::terminal::model::chat::view::*;
use crate::terminal::model::chat::{ChatMsg, Pixels};
use crate::{
    AttachmentVm, ChatCardEntryVm, ChatEntryVm, ChatImageVm, ChatRowVm, ChatSideVm, ChatTabVm,
    ChatTaskVm, ChatVm, ChatWorkflowVm, ChipVm, CtlChoiceVm, CtlCommandVm, CtlOptionVm, DiffLineVm,
    MdItemVm, MdLinkVm, MdTableCellVm, MdTableRowVm, NcChoiceVm, NcMenuVm, NcNoticeVm, NcServerVm,
    PaletteItemVm, PermOptionVm, PlanUsageVm, QChoiceVm, QFieldVm, QueuedVm, QuotaWindowVm,
    SavedSessionVm, WfAgentVm, WfPhaseVm,
};
use tether_core::acp::versions::Kind;

thread_local! {
    static VIEWER_PATH: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
    static VIEWER_PIXELS: RefCell<Option<Arc<Pixels>>> = const { RefCell::new(None) };
    static IMAGES: RefCell<HashMap<usize, slint::Image>> = RefCell::new(HashMap::new());
    static ROWS: RefCell<Vec<Row>> = const { RefCell::new(Vec::new()) };
    static FIELDS: RefCell<Vec<FieldView>> = const { RefCell::new(Vec::new()) };
    static DRAFT_SEQ: RefCell<Option<u64>> = const { RefCell::new(None) };
    static BRANCH_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RENAME_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DIALOG_SHOWN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// One Slint image per decoded picture: the pixels are copied once, not on every redraw.
fn image(p: &Arc<Pixels>) -> slint::Image {
    let key = Arc::as_ptr(p) as usize;
    IMAGES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(img) = cache.get(&key) {
            return img.clone();
        }
        let img = slint::Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
            &p.rgba, p.width, p.height,
        ));
        // Pictures leave with the chat; a bounded cache keeps a long session from holding them all.
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, img.clone());
        img
    })
}

fn md_kind(k: ItemKind) -> i32 {
    match k {
        ItemKind::Heading => 0,
        ItemKind::Paragraph => 1,
        ItemKind::Bullet => 2,
        ItemKind::Numbered => 3,
        ItemKind::Code => 4,
        ItemKind::Quote => 5,
        ItemKind::Rule => 6,
        ItemKind::Table => 7,
    }
}

fn links(md: &MdItem) -> ModelRc<MdLinkVm> {
    model(
        md.links
            .iter()
            .map(|l| MdLinkVm {
                label: l.label.as_str().into(),
                url: l.url.as_str().into(),
            })
            .collect(),
    )
}

pub(super) fn md_vm(md: &MdItem) -> MdItemVm {
    let mut table_rows = Vec::new();
    let mut table_width = 0.;
    if let Some(table) = &md.table {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        // Bound each column independently: long descriptions wrap inside their cells.
        let widths: Vec<f32> = (0..columns)
            .map(|column| {
                let characters = table
                    .rows
                    .iter()
                    .filter_map(|r| r.get(column))
                    .flat_map(|s| s.lines())
                    .map(|s| s.chars().count())
                    .max()
                    .unwrap_or(0);
                (characters as f32 * 7.5 + 20.).clamp(100., 260.)
            })
            .collect();
        table_width = widths.iter().sum();
        for (index, row) in table.rows.iter().enumerate() {
            table_rows.push(MdTableRowVm {
                header: index < table.header_rows,
                cells: model(
                    widths
                        .iter()
                        .enumerate()
                        .map(|(column, width)| MdTableCellVm {
                            text: row.get(column).map_or("", String::as_str).into(),
                            width: *width,
                            alignment: match table.alignments.get(column) {
                                Some(TableAlignment::Center) => 2,
                                Some(TableAlignment::Right) => 3,
                                _ => 0,
                            },
                        })
                        .collect(),
                ),
            });
        }
    }
    MdItemVm {
        kind: md_kind(md.kind),
        level: i32::from(md.level),
        text: md.text.as_str().into(),
        links: links(md),
        table_rows: model(table_rows),
        table_width,
    }
}

fn diff_kind(k: DiffKind) -> i32 {
    match k {
        DiffKind::Hunk => 1,
        DiffKind::Added => 2,
        DiffKind::Removed => 3,
        DiffKind::Context => 4,
        DiffKind::Plain => 5,
    }
}

fn diff_vm(l: &DiffLine) -> DiffLineVm {
    DiffLineVm {
        kind: diff_kind(l.kind),
        old_no: l.old.as_str().into(),
        new_no: l.new.as_str().into(),
        text: l.text.as_str().into(),
        stat: SharedString::new(),
    }
}

fn pictures(list: &[Picture]) -> ModelRc<ChatImageVm> {
    model(
        list.iter()
            .map(|p| ChatImageVm {
                id: p.id.as_str().into(),
                image: p.pixels.as_ref().map(image).unwrap_or_default(),
                width: p.width as i32,
                height: p.height as i32,
                loaded: p.pixels.is_some(),
            })
            .collect(),
    )
}

fn tool_state(s: ToolState) -> i32 {
    match s {
        ToolState::Running => 0,
        ToolState::Done => 1,
        ToolState::Failed => 2,
    }
}

fn entry_vm(e: &Entry) -> ChatEntryVm {
    let mut vm = ChatEntryVm {
        key: e.key.as_str().into(),
        depth: i32::from(e.depth),
        rail: i32::from(e.rail),
        ..Default::default()
    };
    match &e.body {
        EntryBody::Tool {
            title,
            subtitle,
            state,
            added,
            removed,
            expandable,
            open,
            background,
            chat,
        } => {
            vm.kind = 0;
            vm.background = *background;
            vm.chat = *chat;
            vm.title = title.as_str().into();
            vm.subtitle = subtitle.as_str().into();
            vm.state = tool_state(*state);
            vm.added = *added as i32;
            vm.removed = *removed as i32;
            vm.expandable = *expandable;
            vm.open = *open;
        }
        EntryBody::Resolved { title } => {
            vm.kind = 1;
            vm.title = title.as_str().into();
        }
        EntryBody::Fold {
            summary,
            failed,
            open,
        } => {
            vm.kind = 8;
            vm.title = summary.as_str().into();
            vm.removed = *failed as i32;
            vm.state = if *failed > 0 { 2 } else { 1 };
            vm.open = *open;
            vm.expandable = true;
        }
        EntryBody::Markdown { items, selectable } => {
            vm.kind = 2;
            vm.markdown = model(items.iter().map(md_vm).collect());
            vm.selectable = *selectable;
        }
        EntryBody::Diff {
            selectable,
            kind,
            old,
            new,
            text,
        } => {
            vm.kind = 3;
            vm.selectable = *selectable;
            vm.selection_group = e.key.split(":diff:").next().unwrap_or(&e.key).into();
            vm.diff_kind = diff_kind(*kind);
            vm.old_no = old.as_str().into();
            vm.new_no = new.as_str().into();
            vm.text = text.as_str().into();
        }
        EntryBody::Pictures(list) => {
            vm.kind = 4;
            vm.images = pictures(list);
        }
        EntryBody::BriefToggle { open } => {
            vm.kind = 5;
            vm.title = "Brief".into();
            vm.open = *open;
        }
        EntryBody::ReportLabel => {
            vm.kind = 6;
            vm.title = "Report".into();
        }
        EntryBody::PlanStep { state, text } => {
            vm.kind = 7;
            vm.state = i32::from(*state);
            vm.text = text.as_str().into();
        }
    }
    vm
}

fn row_vm(r: &Row) -> ChatRowVm {
    let mut vm = ChatRowVm {
        key: r.key.as_str().into(),
        ..Default::default()
    };
    match &r.body {
        RowBody::Card {
            card,
            images,
            expanded,
            enabled,
            pending,
        } => {
            vm.kind = 17;
            vm.card_id = card.id.as_str().into();
            vm.card_kind = card.kind.as_str().into();
            vm.card_enabled = *enabled;
            vm.card_pending = *pending;
            vm.flag = card.supported();
            vm.text = card.title.as_str().into();
            vm.meta = format!(
                "{}\nFetched {}",
                card.source,
                fetched_label(&card.fetched_at)
            )
            .into();
            vm.images = pictures(images);
            let p = &card.payload;
            let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
            let temp = |v: &serde_json::Value| {
                v.as_f64()
                    .map_or("Unavailable".into(), |n| format!("{n}°{}", s(&p["unit"])))
            };
            let mut entries = Vec::new();
            if !card.supported() {
                vm.detail = card.fallback.as_str().into();
            } else if card.kind == "weather" {
                vm.detail = format!(
                    "{}\n{} · {}{}\n{}",
                    s(&p["location"]),
                    temp(&p["temperature"]),
                    s(&p["conditions"]),
                    p["feelsLike"].as_f64().map_or(String::new(), |_| format!(
                        " · Feels like {}",
                        temp(&p["feelsLike"])
                    )),
                    s(&p["timeZone"])
                )
                .into();
                for h in p["hourly"].as_array().into_iter().flatten() {
                    entries.push(ChatCardEntryVm {
                        title: format!(
                            "{} · {}",
                            h["label"]
                                .as_str()
                                .unwrap_or(h["time"].as_str().unwrap_or("")),
                            temp(&h["temperature"])
                        )
                        .into(),
                        detail: format!(
                            "{}{}",
                            s(&h["conditions"]),
                            h["precipitation"]
                                .as_f64()
                                .map_or(String::new(), |n| format!(" · {n}% rain"))
                        )
                        .into(),
                        ..Default::default()
                    });
                }
            } else if card.kind == "docker" {
                let rows = p["containers"].as_array().cloned().unwrap_or_default();
                let healthy = rows.iter().filter(|c| c["health"] == "healthy").count();
                vm.detail = format!(
                    "{}\n{} listed · {} healthy · {} total{}",
                    s(&p["host"]),
                    rows.len(),
                    healthy,
                    p["total"],
                    if rows.is_empty() {
                        "\nNo containers"
                    } else {
                        ""
                    }
                )
                .into();
                for c in rows {
                    let id = s(&c["id"]);
                    let key = format!("card:{}:{id}", card.id);
                    entries.push(ChatCardEntryVm {
                        id: id.clone().into(),
                        key: key.as_str().into(),
                        title: s(&c["name"]).into(),
                        detail: format!(
                            "{} · {}",
                            s(&c["state"]),
                            c["health"].as_str().unwrap_or("health unavailable")
                        )
                        .into(),
                        meta: format!(
                            "{id}\nCPU: {}\nMemory: {}{}",
                            c["cpuPercent"]
                                .as_f64()
                                .map_or("Unavailable".into(), |n| format!("{n}%")),
                            c["memoryBytes"]
                                .as_f64()
                                .map_or("Unavailable".into(), |n| format!(
                                    "{:.1} MiB",
                                    n / 1048576.0
                                )),
                            c["detail"]
                                .as_str()
                                .map_or(String::new(), |t| format!("\n{t}"))
                        )
                        .into(),
                        open: expanded.contains(&key),
                    });
                }
            } else {
                vm.detail = s(&p["alt"]).into();
            }
            vm.card_rows = model(entries);
        }
        RowBody::User {
            text,
            images,
            image_label,
        } => {
            vm.kind = 0;
            vm.text = text.as_str().into();
            vm.images = pictures(images);
            vm.meta = image_label.as_str().into();
        }
        RowBody::Markdown { items, selectable } => {
            vm.kind = 1;
            vm.markdown = model(items.iter().map(md_vm).collect());
            vm.selectable = *selectable;
        }
        RowBody::Pictures(list) => {
            vm.kind = 2;
            vm.images = pictures(list);
        }
        RowBody::Thought {
            text,
            open,
            selectable,
        } => {
            vm.kind = 3;
            vm.text = text.as_str().into();
            vm.open = *open;
            vm.selectable = *selectable;
        }
        RowBody::Tools(entries) => {
            vm.kind = 4;
            vm.entries = model(entries.iter().map(entry_vm).collect());
        }
        RowBody::Plan {
            summary,
            current,
            open,
            steps,
        } => {
            vm.kind = 5;
            vm.text = summary.as_str().into();
            vm.detail = current.as_str().into();
            vm.open = *open;
            vm.entries = model(steps.iter().map(entry_vm).collect());
        }
        RowBody::Notice(text) => {
            vm.kind = 6;
            vm.text = text.as_str().into();
        }
        RowBody::AgentNotice {
            severity,
            title,
            description,
        } => {
            vm.kind = 15;
            vm.state = i32::from(*severity);
            vm.text = title.as_str().into();
            vm.detail = description.as_str().into();
        }
        RowBody::Compaction {
            state,
            label,
            summary,
            open,
        } => {
            vm.kind = 16;
            vm.state = i32::from(*state);
            vm.text = label.as_str().into();
            vm.detail = summary.as_str().into();
            vm.flag = !summary.is_empty();
            vm.open = *open;
        }
        RowBody::Error(text) => {
            vm.kind = 7;
            vm.text = text.as_str().into();
        }
        RowBody::Divider(text) => {
            vm.kind = 8;
            vm.text = text.as_str().into();
        }
        RowBody::SignedOut { message, retry } => {
            vm.kind = 9;
            vm.text = message.as_str().into();
            vm.state = retry.map_or(-1, i32::from);
        }
        RowBody::Answered {
            question,
            answer,
            answered,
        } => {
            vm.kind = 10;
            vm.text = question.as_str().into();
            vm.detail = answer.as_str().into();
            vm.flag = *answered;
        }
        RowBody::NotSent {
            text,
            note,
            can_retry,
        } => {
            vm.kind = 11;
            vm.text = text.as_str().into();
            vm.meta = note.as_str().into();
            vm.open = *can_retry;
        }
        RowBody::Working(text) => {
            vm.kind = 12;
            vm.text = text.as_str().into();
        }
        RowBody::Earlier => vm.kind = 13,
        RowBody::Empty { message, folder } => {
            vm.kind = 14;
            vm.text = message.as_str().into();
            vm.detail = folder.as_str().into();
        }
    }
    vm
}

/// Rows change in place: replacing the model would rebuild every row (and drop a selection)
/// on each streamed chunk.
fn sync<V: PartialEq + Clone, T: Clone + 'static>(
    current: ModelRc<T>,
    shown: &RefCell<Vec<V>>,
    next: &[V],
    convert: impl Fn(&V) -> T,
) -> Option<ModelRc<T>> {
    let mut shown = shown.borrow_mut();
    let Some(vec) = current.as_any().downcast_ref::<VecModel<T>>() else {
        *shown = next.to_vec();
        return Some(model(next.iter().map(convert).collect()));
    };
    if vec.row_count() != shown.len() {
        *shown = next.to_vec();
        return Some(model(next.iter().map(convert).collect()));
    }
    while vec.row_count() > next.len() {
        vec.remove(vec.row_count() - 1);
    }
    for (i, row) in next.iter().enumerate() {
        if i >= vec.row_count() {
            vec.push(convert(row));
        } else if shown.get(i) != Some(row) {
            vec.set_row_data(i, convert(row));
        }
    }
    *shown = next.to_vec();
    None
}

/// How the queued strip goes from the messages it shows to `next`: the first `leaving` start or
/// are removed, and `arriving` join at the back. Messages leave from the front and arrive at
/// the back, so the smallest such split is the one that happened.
fn queue_shift<'a>(shown: &[String], next: &'a [String]) -> (usize, &'a [String]) {
    (0..=shown.len())
        .find_map(|k| {
            let kept = &shown[k..];
            next.starts_with(kept).then(|| (k, &next[kept.len()..]))
        })
        .unwrap_or((shown.len(), next))
}

/// How long a leaving chip stays to fade out (`Motion.base` and a frame).
const QUEUED_FADE: std::time::Duration = std::time::Duration::from_millis(200);

fn sync_queued(vm: &ChatVm, next: &[String], keys: &[String]) {
    let current = vm.get_queued();
    let Some(rows) = current.as_any().downcast_ref::<VecModel<QueuedVm>>() else {
        vm.set_queued(model(
            next.iter()
                .zip(keys)
                .map(|(t, k)| queued_vm(t, k, false))
                .collect(),
        ));
        return;
    };
    let staying: Vec<(usize, String)> = rows
        .iter()
        .enumerate()
        .filter(|(_, q)| !q.leaving)
        .map(|(i, q)| (i, q.text.to_string()))
        .collect();
    let shown: Vec<String> = staying.iter().map(|(_, t)| t.clone()).collect();
    let (leaving, arriving) = queue_shift(&shown, next);
    for (i, text) in staying.iter().take(leaving) {
        rows.set_row_data(*i, queued_vm(text, "", true));
    }
    let first = next.len() - arriving.len();
    for (text, key) in arriving.iter().zip(&keys[first..]) {
        rows.push(queued_vm(text, key, false));
    }
    if leaving > 0 {
        let rows = current.clone();
        slint::Timer::single_shot(QUEUED_FADE, move || {
            if let Some(rows) = rows.as_any().downcast_ref::<VecModel<QueuedVm>>() {
                for i in (0..rows.row_count()).rev() {
                    if rows.row_data(i).is_some_and(|q| q.leaving) {
                        rows.remove(i);
                    }
                }
            }
        });
    }
}

fn queued_vm(text: &str, key: &str, leaving: bool) -> QueuedVm {
    QueuedVm {
        text: text.into(),
        key: key.into(),
        leaving,
    }
}

fn option(o: &Option<(String, String)>) -> PermOptionVm {
    o.as_ref()
        .map(|(id, label)| PermOptionVm {
            id: id.as_str().into(),
            label: label.as_str().into(),
        })
        .unwrap_or_default()
}

fn field_vm(f: &FieldView) -> QFieldVm {
    QFieldVm {
        name: f.name.as_str().into(),
        title: f.title.as_str().into(),
        show_title: f.show_title,
        kind: i32::from(f.kind),
        choices: model(
            f.choices
                .iter()
                .map(|c| QChoiceVm {
                    value: c.value.as_str().into(),
                    title: c.title.as_str().into(),
                    description: c.description.as_str().into(),
                    picked: c.picked,
                })
                .collect(),
        ),
        custom_name: f.custom_name.as_str().into(),
        custom_open: f.custom_open,
        custom_text: f.custom_text.as_str().into(),
        text: f.text.as_str().into(),
        placeholder: f.placeholder.as_str().into(),
        flag: f.flag,
    }
}

pub fn apply(w: &crate::AppWindow, s: ChatScreen) {
    let vm = w.global::<ChatVm>();
    let context = s
        .tabs
        .iter()
        .find(|tab| tab.active)
        .map(|tab| tab.name.as_str())
        .unwrap_or("");
    if vm.get_selection_context().as_str() != context {
        w.global::<crate::ChatSelection>().invoke_clear();
        vm.set_selection_context(context.into());
    }
    vm.set_active(s.active);
    vm.set_has_chats(!s.tabs.is_empty());
    vm.set_tabs(model(
        s.tabs
            .iter()
            .map(|t| ChatTabVm {
                name: t.name.as_str().into(),
                title: t.title.as_str().into(),
                state: i32::from(t.state),
                label: t.label.as_str().into(),
                active: t.active,
                agent: i32::from(t.agent),
            })
            .collect(),
    ));
    vm.set_sidebar(model(
        s.sidebar
            .iter()
            .map(|r| ChatSideVm {
                section: r.section.as_str().into(),
                project_key: r.project_key.as_str().into(),
                project: r.project,
                empty: r.empty,
                collapsed: r.collapsed,
                detail: r.detail.as_str().into(),
                count: r.count as i32,
                waiting: r.waiting,
                pinned: r.pinned,
                tab: r
                    .tab
                    .as_ref()
                    .map(|t| ChatTabVm {
                        name: t.name.as_str().into(),
                        title: t.title.as_str().into(),
                        state: i32::from(t.state),
                        label: t.label.as_str().into(),
                        active: t.active,
                        agent: i32::from(t.agent),
                    })
                    .unwrap_or_default(),
            })
            .collect(),
    ));
    vm.set_archived(s.archived);
    vm.set_archived_count(s.archived_count as i32);
    vm.set_organization_error(s.organization_error.as_str().into());
    let (name, title, pinned, archived) = s.actions.clone().unwrap_or_default();
    vm.set_actions_active(s.tabs.iter().any(|t| t.active && t.name == name));
    vm.set_actions_name(name.into());
    vm.set_actions_title(title.into());
    vm.set_actions_pinned(pinned);
    vm.set_actions_archived(archived);
    vm.set_rename_open(s.rename.is_some());
    if !RENAME_SHOWN.replace(s.rename.is_some()) {
        vm.set_rename_title(s.rename_title.as_str().into());
    }
    vm.set_branch_busy(s.branch_busy);
    vm.set_branch_open(s.branch.is_some());
    if let Some((title, prompt, parent)) = &s.branch {
        if !BRANCH_SHOWN.replace(true) {
            vm.set_branch_title(title.as_str().into());
            vm.set_branch_prompt(prompt.as_str().into());
        }
        vm.set_branch_parent(parent.as_str().into());
    } else {
        BRANCH_SHOWN.set(false);
    }
    vm.set_parent_context(s.parent_context.as_str().into());
    vm.set_parent_title(s.parent.as_str().into());
    vm.set_parent_available(s.parent_available);
    vm.set_plan_usage(model(
        s.usage
            .iter()
            .map(|u| PlanUsageVm {
                provider: u.provider.as_str().into(),
                agent: u.agent,
                freshness: u.freshness.as_str().into(),
                stale: u.stale,
                windows: model(
                    u.windows
                        .iter()
                        .map(|w| QuotaWindowVm {
                            window: w.window.as_str().into(),
                            short_window: w.short_window.as_str().into(),
                            detail_value: w.detail_value.as_str().into(),
                            used: w.used.unwrap_or(-1.0),
                            value: w.value.as_str().into(),
                            reset: w.reset.as_str().into(),
                        })
                        .collect(),
                ),
            })
            .collect(),
    ));
    vm.set_usage_freshness(s.usage_freshness.as_str().into());
    vm.set_delete_title(s.delete_title.as_str().into());
    match &s.new_chat {
        Some(nc) => {
            vm.set_nc_open(true);
            // The field is the user's once the dialog is up: an echo of an older keystroke
            // arriving late would undo the newer ones.
            if !DIALOG_SHOWN.replace(true) {
                vm.set_nc_mode(i32::from(nc.mode));
                vm.set_nc_folder(nc.folder.as_str().into());
                // `TETHER_DEV_CHAT_OPTIONS` opens the Options row for a screenshot.
                vm.set_nc_opts_open(
                    cfg!(debug_assertions)
                        && crate::app::dev_env("TETHER_DEV_CHAT_OPTIONS").is_some(),
                );
            }
            vm.set_nc_agent(i32::from(nc.agent));
            vm.set_nc_unavailable(model(nc.unavailable.clone()));
            vm.set_nc_update_unsupported(nc.update_unsupported);
            vm.set_nc_notices(model(
                nc.notices
                    .iter()
                    .map(|n| NcNoticeVm {
                        kind: n.kind.index(),
                        text: n.text.as_str().into(),
                        tone: i32::from(n.tone),
                        busy: n.busy,
                        update: n.update,
                        dismiss: n.dismiss,
                        copy: n.copy.as_str().into(),
                    })
                    .collect(),
            ));
            vm.set_nc_summary(nc.summary.as_str().into());
            vm.set_nc_note(nc.note.as_str().into());
            vm.set_nc_is_reset(nc.reset);
            vm.set_nc_menus(model(
                nc.menus
                    .iter()
                    .map(|m| NcMenuVm {
                        id: m.id.as_str().into(),
                        name: m.name.as_str().into(),
                        value_name: m.value_name.as_str().into(),
                        changed: m.changed,
                        choices: model(
                            m.choices
                                .iter()
                                .map(|c| NcChoiceVm {
                                    value: c.value.as_str().into(),
                                    name: c.name.as_str().into(),
                                    selected: c.selected,
                                })
                                .collect(),
                        ),
                    })
                    .collect(),
            ));
            vm.set_nc_host(nc.host.as_str().into());
            vm.set_nc_browse_path(nc.browse_path.as_str().into());
            vm.set_nc_crumbs(model(
                nc.crumbs
                    .iter()
                    .map(|(name, path)| NcChoiceVm {
                        value: path.as_str().into(),
                        name: name.as_str().into(),
                        selected: false,
                    })
                    .collect(),
            ));
            vm.set_nc_filter(nc.filter.as_str().into());
            vm.set_nc_naming(nc.naming);
            vm.set_nc_new_name(nc.new_name.as_str().into());
            vm.set_nc_folder_loading(nc.folder_loading);
            vm.set_nc_folder_ready(nc.folder_ready);
            vm.set_nc_folder_missing(nc.folder_missing);
            vm.set_nc_folder_message(nc.folder_message.as_str().into());
            vm.set_nc_folder_children(model(
                nc.folder_children
                    .iter()
                    .map(|p| NcChoiceVm {
                        value: p.as_str().into(),
                        name: p.rsplit('/').next().unwrap_or(p).into(),
                        selected: false,
                    })
                    .collect(),
            ));
            vm.set_nc_folder_parent(nc.folder_parent.as_str().into());
            vm.set_nc_browsing(nc.browsing);
            vm.set_nc_creating(nc.creating);
            vm.set_nc_busy(nc.busy);
            vm.set_nc_error(nc.error.as_str().into());
            vm.set_nc_continuing(nc.continuing);
            vm.set_nc_delete_open(nc.delete_open);
            vm.set_nc_extra_dirs(model(
                nc.extra_dirs.iter().map(|d| d.as_str().into()).collect(),
            ));
            vm.set_nc_servers(model(
                nc.servers
                    .iter()
                    .map(|s| NcServerVm {
                        name: s.name.as_str().into(),
                        url: s.url.as_str().into(),
                        on: s.on,
                    })
                    .collect(),
            ));
            vm.set_nc_adding_server(nc.adding_server);
            vm.set_nc_server_error(nc.server_error.as_str().into());
            let (listing, error, sessions) = match &nc.listing {
                ListingView::Loading => (0, String::new(), Vec::new()),
                ListingView::Failed(m) => (1, m.clone(), Vec::new()),
                ListingView::Loaded(list) => (2, String::new(), list.clone()),
            };
            vm.set_nc_listing(listing);
            vm.set_nc_listing_error(error.into());
            vm.set_nc_sessions(model(
                sessions
                    .iter()
                    .map(|v| SavedSessionVm {
                        id: v.id.as_str().into(),
                        title: v.title.as_str().into(),
                        when: v.when.as_str().into(),
                        recent: v.recent,
                        busy: v.busy,
                        deleting: v.deleting,
                    })
                    .collect(),
            ));
        }
        None => {
            DIALOG_SHOWN.set(false);
            vm.set_nc_open(false);
        }
    }
    if !s.active {
        vm.set_ctl_open(false);
        vm.set_bypass_confirm(false);
        vm.set_review_open(false);
        vm.set_wf_open(false);
        vm.set_viewer_open(false);
        return;
    }

    let h = &s.header;
    vm.set_title(h.title.as_str().into());
    vm.set_folder(h.folder.as_str().into());
    vm.set_folder_copied(h.folder_copied);
    vm.set_phase(i32::from(h.phase));
    vm.set_phase_word(h.phase_word.as_str().into());
    vm.set_agent(i32::from(h.agent));
    vm.set_agent_label(h.agent_label.as_str().into());
    vm.set_place(h.place.as_str().into());
    vm.set_activity(i32::from(h.activity));
    vm.set_follow_seq(s.follow_seq as i32);
    vm.set_focus_seq(s.focus_seq as i32);
    vm.set_notice(s.notice.as_str().into());

    ROWS.with(|shown| {
        if let Some(fresh) = sync(vm.get_rows(), shown, &s.rows, row_vm) {
            vm.set_rows(fresh);
        }
    });

    sync_queued(&vm, &s.queued, &s.queued_keys);

    let tasks: Vec<ChatTaskVm> = s
        .tasks
        .iter()
        .map(|t| ChatTaskVm {
            key: t.key.as_str().into(),
            title: t.title.as_str().into(),
        })
        .collect();
    if vm.get_tasks().iter().ne(tasks.iter().cloned()) {
        vm.set_tasks(model(tasks));
    }
    let subagents: Vec<ChatTaskVm> = s
        .subagents
        .iter()
        .map(|t| ChatTaskVm {
            key: t.key.as_str().into(),
            title: t.title.as_str().into(),
        })
        .collect();
    if vm.get_subagents().iter().ne(subagents.iter().cloned()) {
        vm.set_subagents(model(subagents));
    }
    vm.set_sub_open(s.subagent.is_some());
    let (sub_title, sub_subtitle) = s.subagent.clone().unwrap_or_default();
    vm.set_sub_title(sub_title.into());
    vm.set_sub_subtitle(sub_subtitle.into());
    let workflows: Vec<ChatWorkflowVm> = s
        .workflows
        .iter()
        .map(|w| ChatWorkflowVm {
            call_id: w.call_id.as_str().into(),
            text: w.text.as_str().into(),
        })
        .collect();
    if vm.get_workflows().iter().ne(workflows.iter().cloned()) {
        vm.set_workflows(model(workflows));
    }
    match &s.workflow {
        Some(w) => {
            vm.set_wf_open(true);
            vm.set_wf_missing(w.missing);
            vm.set_wf_title(w.title.as_str().into());
            vm.set_wf_status(w.status.as_str().into());
            vm.set_wf_state(i32::from(w.state));
            vm.set_wf_counts(w.counts.as_str().into());
            vm.set_wf_elapsed(w.elapsed.as_str().into());
            vm.set_wf_quiet(w.quiet.as_str().into());
            vm.set_wf_description(w.description.as_str().into());
            vm.set_wf_summary(w.summary.as_str().into());
            vm.set_wf_spoken(w.spoken.as_str().into());
            vm.set_wf_phases(model(
                w.phases
                    .iter()
                    .map(|p| WfPhaseVm {
                        title: p.title.as_str().into(),
                        agents: model(
                            p.agents
                                .iter()
                                .map(|a| WfAgentVm {
                                    label: a.label.as_str().into(),
                                    state: i32::from(a.state),
                                    elapsed: a.elapsed.as_str().into(),
                                    activity: a.activity.as_str().into(),
                                    spoken: a.spoken.as_str().into(),
                                })
                                .collect(),
                        ),
                    })
                    .collect(),
            ));
        }
        None => vm.set_wf_open(false),
    }

    let c = &s.composer;
    vm.set_composer_shown(c.shown);
    vm.set_banner(c.banner.as_str().into());
    vm.set_can_resume(c.can_resume);
    vm.set_banner_icon(c.banner_icon.map_or(15, |i| i as i32));
    vm.set_placeholder(c.placeholder.as_str().into());
    vm.set_dimmed(c.dimmed);
    vm.set_catching_up(c.catching_up);
    vm.set_can_send(c.can_send);
    vm.set_stopping(c.stopping);
    vm.set_action_enabled(c.action_enabled);
    vm.set_action_label(c.action_label.as_str().into());
    vm.set_attachments(model(
        c.attachments
            .iter()
            .map(|a| AttachmentVm {
                key: a.key.as_str().into(),
                image: a.thumb.as_ref().map(image).unwrap_or_default(),
                ready: a.thumb.is_some(),
            })
            .collect(),
    ));
    vm.set_chips(model(
        c.chips
            .iter()
            .map(|chip| ChipVm {
                id: chip.id.as_str().into(),
                name: chip.name.as_str().into(),
                label: chip.label.as_str().into(),
                pending: chip.pending,
                risky: chip.risky,
                failure: chip.failure.as_str().into(),
                choices: model(
                    chip.choices
                        .iter()
                        .map(|c| CtlChoiceVm {
                            value: c.value.as_str().into(),
                            name: c.name.as_str().into(),
                            description: c.description.as_str().into(),
                            selected: c.selected,
                            pending: c.pending,
                        })
                        .collect(),
                ),
            })
            .collect(),
    ));
    vm.set_chips_enabled(c.chips_enabled);
    vm.set_context_used(c.context.as_str().into());
    vm.set_context_detail(c.context_detail.as_str().into());
    vm.set_attach_error(c.attach_error.as_str().into());
    match &c.palette {
        Some((kind, rows)) => {
            let kind = match kind {
                PaletteKind::Slash => 1,
                PaletteKind::Files => 2,
            };
            if vm.get_palette_kind() != kind {
                vm.set_palette_index(0);
            }
            vm.set_palette_kind(kind);
            vm.set_palette(model(
                rows.iter()
                    .map(|(p, s)| PaletteItemVm {
                        primary: p.as_str().into(),
                        secondary: s.as_str().into(),
                    })
                    .collect(),
            ));
            if vm.get_palette_index() >= rows.len() as i32 {
                vm.set_palette_index(0);
            }
        }
        None => {
            vm.set_palette_kind(0);
            vm.set_palette(model(Vec::new()));
        }
    }
    if let (Some(draft), Some((seq, caret))) = (&s.draft, s.caret) {
        let changed = DRAFT_SEQ.with(|d| d.replace(Some(seq)) != Some(seq));
        if changed {
            vm.set_draft(draft.as_str().into());
            vm.set_caret(caret as i32);
            vm.set_caret_seq(vm.get_caret_seq() + 1);
        }
    }

    match &s.permission {
        Some(p) => {
            vm.set_perm_shown(true);
            vm.set_perm_plan(p.plan);
            vm.set_perm_key(p.key.as_str().into());
            vm.set_perm_title(p.title.as_str().into());
            vm.set_perm_position(p.position.as_str().into());
            vm.set_perm_path(p.path.as_str().into());
            vm.set_perm_added(p.added as i32);
            vm.set_perm_removed(p.removed as i32);
            vm.set_perm_rows(model(p.preview.iter().map(diff_vm).collect()));
            vm.set_perm_md(model(p.plan_items.iter().map(md_vm).collect()));
            vm.set_perm_text(p.text.as_str().into());
            vm.set_perm_primary(option(&p.primary));
            vm.set_perm_reject(option(&p.reject));
            vm.set_perm_always(option(&p.always));
            vm.set_perm_more(model(
                p.more
                    .iter()
                    .map(|(id, label)| PermOptionVm {
                        id: id.as_str().into(),
                        label: label.as_str().into(),
                    })
                    .collect(),
            ));
            vm.set_perm_collapsed(p.collapsed);
            vm.set_perm_enabled(p.enabled);
            vm.set_perm_failure(p.failure.as_str().into());
        }
        None => vm.set_perm_shown(false),
    }

    match &s.question {
        Some(q) => {
            vm.set_q_shown(true);
            vm.set_q_message(q.message.as_str().into());
            vm.set_q_position(q.position.as_str().into());
            FIELDS.with(|shown| {
                if let Some(fresh) = sync(vm.get_q_fields(), shown, &q.fields, field_vm) {
                    vm.set_q_fields(fresh);
                }
            });
            vm.set_q_show_submit(q.show_submit);
            vm.set_q_can_submit(q.can_submit);
            vm.set_q_enabled(q.enabled);
            vm.set_q_failure(q.failure.as_str().into());
        }
        None => {
            vm.set_q_shown(false);
            FIELDS.with(|shown| shown.borrow_mut().clear());
            vm.set_q_fields(model(Vec::new()));
        }
    }

    match &s.controls {
        Some(ctl) => {
            vm.set_ctl_open(true);
            vm.set_ctl_read_only(ctl.read_only);
            vm.set_ctl_enabled(ctl.enabled);
            vm.set_ctl_cost(ctl.cost.as_str().into());
            vm.set_context(ctl.context.unwrap_or(-1.0));
            vm.set_context_text(ctl.context_text.as_str().into());
            vm.set_ctl_model_id(ctl.model_id.as_str().into());
            vm.set_ctl_commands_enabled(ctl.commands_enabled);
            vm.set_ctl_options(model(
                ctl.options
                    .iter()
                    .map(|o| CtlOptionVm {
                        id: o.id.as_str().into(),
                        name: o.name.as_str().into(),
                        failure: o.failure.as_str().into(),
                        choices: model(
                            o.choices
                                .iter()
                                .map(|c| CtlChoiceVm {
                                    value: c.value.as_str().into(),
                                    name: c.name.as_str().into(),
                                    description: c.description.as_str().into(),
                                    selected: c.selected,
                                    pending: c.pending,
                                })
                                .collect(),
                        ),
                    })
                    .collect(),
            ));
            vm.set_ctl_commands(model(
                ctl.commands
                    .iter()
                    .map(|(title, detail, text)| CtlCommandVm {
                        title: title.as_str().into(),
                        detail: detail.as_str().into(),
                        text: text.as_str().into(),
                    })
                    .collect(),
            ));
        }
        None => vm.set_ctl_open(false),
    }
    vm.set_bypass_confirm(s.bypass_confirm);

    match &s.review {
        Some(r) => {
            vm.set_review_open(true);
            vm.set_review_title(r.title.as_str().into());
            let mut lines: Vec<DiffLineVm> = r.diff.iter().map(diff_vm).collect();
            if !lines.is_empty() && !r.stat.is_empty() {
                lines.insert(
                    0,
                    DiffLineVm {
                        kind: 0,
                        text: r.title.as_str().into(),
                        stat: r.stat.as_str().into(),
                        ..Default::default()
                    },
                );
            }
            vm.set_review_diff(model(lines));
            vm.set_review_md(model(r.markdown.iter().map(md_vm).collect()));
        }
        None => vm.set_review_open(false),
    }

    VIEWER_PATH.with(|slot| *slot.borrow_mut() = s.viewer_path.clone());
    VIEWER_PIXELS.with(|slot| {
        *slot.borrow_mut() = s
            .viewer
            .as_ref()
            .and_then(|p| p.as_ref())
            .and_then(|p| p.pixels.clone())
    });
    match &s.viewer {
        Some(Some(p)) => {
            vm.set_viewer_open(true);
            vm.set_viewer_missing(false);
            vm.set_viewer_image(p.pixels.as_ref().map(image).unwrap_or_default());
        }
        Some(None) => {
            vm.set_viewer_open(true);
            vm.set_viewer_missing(true);
        }
        None => vm.set_viewer_open(false),
    }
}

fn send(m: ChatMsg) {
    if let Some(sink) = crate::terminal::glue::current() {
        sink(Msg::Chat(m));
    }
}

fn index(i: i32) -> usize {
    usize::try_from(i).unwrap_or(0)
}

/// Wired once per window, like the git panel: the callbacks route through the current sink.
pub fn wire(ui: &crate::AppWindow) {
    super::chatselection::wire(ui);
    let vm = ui.global::<ChatVm>();
    vm.on_actions(|n| send(ChatMsg::Actions(n.into())));
    vm.on_actions_close(|| send(ChatMsg::ActionsClose));
    vm.on_pin(|n| send(ChatMsg::Pin(n.into())));
    vm.on_archive(|n| send(ChatMsg::Archive(n.into())));
    vm.on_restore(|n| send(ChatMsg::Restore(n.into())));
    vm.on_show_archived(|v| send(ChatMsg::Archived(v)));
    vm.on_collapse_project(|p| send(ChatMsg::CollapseProject(p.into())));
    vm.on_new_chat_in(|p| send(ChatMsg::NewChatIn(p.into())));
    vm.on_remove_project(|p| send(ChatMsg::RemoveProject(p.into())));
    vm.on_rename(|n| send(ChatMsg::Rename(n.into())));
    vm.on_rename_save(|title| send(ChatMsg::RenameSave(title.into())));
    vm.on_branch(|k| send(ChatMsg::Branch(k.into())));
    vm.on_branch_create(|title, prompt| {
        send(ChatMsg::BranchCreate {
            title: title.into(),
            prompt: prompt.into(),
        })
    });
    vm.on_branch_cancel(|| send(ChatMsg::BranchCancel));
    vm.on_parent(|| send(ChatMsg::Parent));
    vm.on_refresh_usage(|| send(ChatMsg::RefreshUsage));
    vm.on_select(|n| send(ChatMsg::Select(n.into())));
    vm.on_delete(|n| send(ChatMsg::Delete(n.into())));
    vm.on_delete_confirmed(|| send(ChatMsg::DeleteConfirmed));
    vm.on_delete_cancelled(|| send(ChatMsg::DeleteCancelled));
    vm.on_new_chat(|mode| send(ChatMsg::NewChat(u8::try_from(mode).unwrap_or(0))));
    vm.on_toggle(|k| send(ChatMsg::Toggle(k.into())));
    vm.on_card_action(|id, container, action| {
        send(ChatMsg::CardAction {
            id: id.into(),
            container: container.into(),
            action: action.into(),
        })
    });
    vm.on_task_open(|k| send(ChatMsg::OpenTool(k.into())));
    vm.on_subagent_open(|k| send(ChatMsg::OpenSubagent(k.into())));
    vm.on_subagent_close(|| send(ChatMsg::CloseSubagent));
    vm.on_workflow_open(|id| send(ChatMsg::OpenWorkflow(id.into())));
    vm.on_close_workflow(|| send(ChatMsg::CloseWorkflow));
    vm.on_open_link(|url| send(ChatMsg::OpenLink(url.into())));
    let weak = ui.as_weak();
    vm.on_open_image(move |id| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<ChatVm>().set_viewer_status("".into());
        }
        send(ChatMsg::OpenImage(id.into()));
    });
    vm.on_close_viewer(|| send(ChatMsg::CloseViewer));
    let weak = ui.as_weak();
    vm.on_save_image(move || {
        let source = VIEWER_PATH.with(|slot| slot.borrow().clone());
        let weak = weak.clone();
        if let Some(source) = source {
            let _ = slint::spawn_local(async move {
                let result = crate::terminal::chatmedia::read_source(&source)
                    .map_err(|e| e.message().to_string());
                let Ok(bytes) = result else {
                    if let Some(w) = weak.upgrade() {
                        w.global::<ChatVm>().set_viewer_status(
                            "Image could not be read. Reopen it and try again.".into(),
                        );
                    }
                    return;
                };
                let ext = image::guess_format(&bytes)
                    .ok()
                    .and_then(|f| f.extensions_str().first().copied())
                    .unwrap_or("png");
                if let Some(file) = rfd::AsyncFileDialog::new()
                    .set_title("Save image")
                    .set_file_name(format!("tether-image.{ext}"))
                    .save_file()
                    .await
                {
                    let result = file.write(&bytes).await;
                    if let Some(w) = weak.upgrade() {
                        w.global::<ChatVm>().set_viewer_status(if result.is_ok() {
                            "Image saved".into()
                        } else {
                            "Image could not be saved. Try another location.".into()
                        });
                    }
                }
            });
        }
    });
    let weak = ui.as_weak();
    vm.on_copy_image(move || {
        let pixels = VIEWER_PIXELS.with(|slot| slot.borrow().clone());
        if let (Some(p), Some(w)) = (pixels, weak.upgrade()) {
            let result = crate::terminal::glue::platform().copy_image(arboard::ImageData {
                width: p.width as usize,
                height: p.height as usize,
                bytes: std::borrow::Cow::Borrowed(&p.rgba),
            });
            w.global::<ChatVm>().set_viewer_status(if result.is_ok() {
                "Image copied · paste it to share".into()
            } else {
                "Image could not be copied. Save it to share instead.".into()
            });
        }
    });
    vm.on_copy_folder(|| send(ChatMsg::CopyFolder));
    vm.on_earlier(|| send(ChatMsg::Earlier));
    vm.on_following(|at_end| send(ChatMsg::Following(at_end)));
    vm.on_retry(|k| send(ChatMsg::Retry(k.into())));
    vm.on_send_now(|k| send(ChatMsg::SendNow(k.into())));
    vm.on_discard(|k| send(ChatMsg::Discard(k.into())));
    vm.on_sign_in_retry(|| send(ChatMsg::SignInRetry));
    vm.on_dismiss_notice(|| send(ChatMsg::DismissNotice));
    vm.on_reconnect(|| send(ChatMsg::Reconnect));
    vm.on_resume(|| send(ChatMsg::Resume));
    vm.on_draft_edited(|text, cursor| {
        send(ChatMsg::DraftEdited {
            text: text.into(),
            cursor_byte: index(cursor),
        })
    });
    vm.on_send(|| send(ChatMsg::Send));
    vm.on_stop(|| send(ChatMsg::Stop));
    vm.on_attach_files(|| send(ChatMsg::AttachRequested));
    // Ctrl+V with a picture on the clipboard attaches it; text pastes into the composer as usual.
    vm.on_paste_image(|| {
        use tether_core::paste::ClipboardSnapshot;
        match crate::terminal::glue::platform().read_clipboard() {
            ClipboardSnapshot::Image(png) => {
                send(ChatMsg::AttachBytes(png));
                true
            }
            ClipboardSnapshot::Files(files) => {
                send(ChatMsg::AttachFiles(files));
                true
            }
            ClipboardSnapshot::Text(_) | ClipboardSnapshot::Empty => false,
        }
    });
    vm.on_remove_attachment(|k| send(ChatMsg::RemoveAttachment(k.into())));
    vm.on_dismiss_attach_error(|| send(ChatMsg::DismissAttachError));
    vm.on_palette_pick(|i| send(ChatMsg::PalettePick(index(i))));
    vm.on_palette_close(|| send(ChatMsg::PaletteClose));
    vm.on_approve(|id| send(ChatMsg::Approve(id.into())));
    vm.on_review(|| send(ChatMsg::Review));
    vm.on_close_review(|| send(ChatMsg::CloseReview));
    vm.on_q_choose(|field, value| {
        send(ChatMsg::QuestionChoose {
            field: field.into(),
            value: value.into(),
        })
    });
    vm.on_q_text(|name, text| {
        send(ChatMsg::QuestionText {
            name: name.into(),
            text: text.into(),
        })
    });
    vm.on_q_flag(|name, value| {
        send(ChatMsg::QuestionFlag {
            name: name.into(),
            value,
        })
    });
    vm.on_q_open_custom(|n| send(ChatMsg::QuestionOpenCustom(n.into())));
    vm.on_q_submit(|| send(ChatMsg::QuestionSubmit));
    vm.on_q_decline(|| send(ChatMsg::QuestionDecline));
    vm.on_controls(|| send(ChatMsg::Controls));
    vm.on_ctl_close(|| send(ChatMsg::ControlsClose));
    vm.on_ctl_choose(|id, value| {
        send(ChatMsg::ControlsChoose {
            id: id.into(),
            value: value.into(),
        })
    });
    vm.on_ctl_dismiss(|id| send(ChatMsg::ControlsDismiss(id.into())));
    vm.on_ctl_command(|text| send(ChatMsg::ControlsCommand(text.into())));
    vm.on_bypass_confirmed(|| send(ChatMsg::BypassConfirmed));
    vm.on_bypass_cancelled(|| send(ChatMsg::BypassCancelled));
    vm.on_nc_browse(|| send(ChatMsg::NewChatBrowse));
    vm.on_nc_back(|| send(ChatMsg::NewChatBack));
    vm.on_nc_choose(|| send(ChatMsg::NewChatChoose));
    vm.on_nc_navigate(|path| send(ChatMsg::NewChatNavigate(path.into())));
    vm.on_nc_filter_edited(|filter| send(ChatMsg::NewChatFilter(filter.into())));
    vm.on_nc_name_edited(|name| send(ChatMsg::NewChatName(Some(name.into()))));
    vm.on_nc_name_cancel(|| send(ChatMsg::NewChatName(None)));
    vm.on_nc_create_child(|| send(ChatMsg::NewChatCreateChild));
    vm.on_nc_create_folder(|| send(ChatMsg::NewChatCreateFolder));
    vm.on_nc_start(|| send(ChatMsg::NewChatStart));
    vm.on_nc_cancel(|| send(ChatMsg::NewChatCancel));
    vm.on_nc_mode_changed(|m| send(ChatMsg::NewChatMode(u8::try_from(m).unwrap_or(0))));
    vm.on_nc_folder_edited(|f| send(ChatMsg::NewChatFolder(f.into())));
    vm.on_nc_continue(|id| send(ChatMsg::NewChatContinue(id.into())));
    vm.on_nc_retry(|| send(ChatMsg::NewChatRetry));
    vm.on_nc_delete(|id| send(ChatMsg::NewChatDelete(id.into())));
    vm.on_nc_delete_confirm(|| send(ChatMsg::NewChatDeleteConfirm));
    vm.on_nc_delete_cancel(|| send(ChatMsg::NewChatDeleteCancel));
    vm.on_nc_add_folder(|text| send(ChatMsg::NewChatAddFolder(text.into())));
    vm.on_nc_remove_folder(|i| {
        send(ChatMsg::NewChatRemoveFolder(
            usize::try_from(i).unwrap_or(0),
        ))
    });
    vm.on_nc_toggle_server(|name| send(ChatMsg::NewChatToggleServer(name.into())));
    vm.on_nc_server_form(|open| send(ChatMsg::NewChatServerForm(open)));
    vm.on_nc_save_server(|name, url, headers| {
        send(ChatMsg::NewChatSaveServer {
            name: name.into(),
            url: url.into(),
            headers: headers.into(),
        });
    });
    vm.on_nc_delete_server(|name| send(ChatMsg::NewChatDeleteServer(name.into())));
    vm.on_nc_agent_picked(|i| {
        if let Some(agent) = usize::try_from(i)
            .ok()
            .and_then(|i| tether_core::acp::agent::ALL.get(i))
        {
            send(ChatMsg::NewChatAgent(agent.key.to_string()));
        }
    });
    vm.on_nc_pick(|id, value| {
        send(ChatMsg::NewChatPick {
            id: id.into(),
            value: value.into(),
        })
    });
    vm.on_nc_reset(|| send(ChatMsg::NewChatReset));
    vm.on_nc_update(|kind| send(ChatMsg::NewChatUpdate(Kind::from_index(kind))));
    vm.on_nc_dismiss_update(|kind| send(ChatMsg::NewChatDismissUpdate(Kind::from_index(kind))));
    vm.on_nc_copy(|text| send(ChatMsg::NewChatCopy(text.into())));
}

/// A machine opens with no chat shown: whatever the last one left goes.
pub fn reset(ui: &crate::AppWindow) {
    ROWS.with(|r| r.borrow_mut().clear());
    FIELDS.with(|f| f.borrow_mut().clear());
    DRAFT_SEQ.with(|d| *d.borrow_mut() = None);
    DIALOG_SHOWN.set(false);
    IMAGES.with(|i| i.borrow_mut().clear());
    let vm = ui.global::<ChatVm>();
    vm.set_rows(model(Vec::new()));
    vm.set_draft(SharedString::new());
    apply(ui, ChatScreen::default());
}

/// Something of the chat's sits in front of the terminal: keys belong to it, not the PTY.
pub fn takes_keys(ui: &crate::AppWindow) -> bool {
    ui.global::<ChatVm>().get_active() || dialog_open(ui)
}

/// A chat dialog or menu is up: the window shortcuts would act behind it.
pub fn dialog_open(ui: &crate::AppWindow) -> bool {
    let vm = ui.global::<ChatVm>();
    vm.get_add_menu()
        || vm.get_nc_open()
        || !vm.get_delete_title().is_empty()
        || vm.get_viewer_open()
}

/// Esc on the "+" menu only closes it; the model never knew it was open.
pub fn close_add_menu(ui: &crate::AppWindow) -> bool {
    let vm = ui.global::<ChatVm>();
    let open = vm.get_add_menu();
    vm.set_add_menu(false);
    open
}

/// The viewer's own clock: the stamp carries the fetch's offset, which means little to the reader.
fn fetched_label(stamp: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(stamp).map_or_else(
        |_| stamp.to_string(),
        |t| {
            t.with_timezone(&chrono::Local)
                .format("%b %-d, %-I:%M %p")
                .to_string()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{fetched_label, md_vm, queue_shift};
    use slint::Model;

    #[test]
    fn fetched_stamp_is_readable_and_unparsable_input_passes_through() {
        assert!(!fetched_label("2026-11-01T08:00:00-05:00").contains('T'));
        assert_eq!(fetched_label("yesterday"), "yesterday");
    }

    #[test]
    fn table_cells_share_bounded_column_widths_and_keep_empty_cells() {
        let description = "A long description with spaces. ".repeat(40);
        let source = format!(
            "| Component | Version | Notes |\n|:---|---:|:---:|\n| Player | 1.8.0 | {description} |\n| Decoder | | [Releases](https://example.test/releases) |"
        );
        let parsed = tether_core::markdown::items(&source);
        let vm = md_vm(&parsed[0]);
        assert_eq!(vm.table_rows.row_count(), 3);
        let header = vm.table_rows.row_data(0).unwrap();
        assert!(header.header);
        let row = vm.table_rows.row_data(1).unwrap();
        let last = vm.table_rows.row_data(2).unwrap();
        assert!(!row.header);
        assert_eq!(row.cells.row_count(), 3);
        for column in 0..3 {
            let cell = row.cells.row_data(column).unwrap();
            assert!((100. ..=260.).contains(&cell.width));
            assert_eq!(cell.width, header.cells.row_data(column).unwrap().width);
            assert_eq!(cell.width, last.cells.row_data(column).unwrap().width);
        }
        assert_eq!(row.cells.row_data(2).unwrap().width, 260.);
        assert_eq!(row.cells.row_data(1).unwrap().alignment, 3);
        assert_eq!(row.cells.row_data(2).unwrap().alignment, 2);
        assert_eq!(last.cells.row_data(1).unwrap().text, "");
        assert_eq!(
            vm.links.row_data(0).unwrap().url,
            "https://example.test/releases"
        );
        assert_eq!(
            vm.table_width,
            header.cells.iter().map(|c| c.width).sum::<f32>()
        );
    }

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_queued_message_arrives_at_the_back_and_starts_from_the_front() {
        let next = v(&["a", "b", "c"]);
        assert_eq!(queue_shift(&v(&["a", "b"]), &next), (0, &next[2..]));
        let next = v(&["b", "c"]);
        assert_eq!(queue_shift(&v(&["a", "b", "c"]), &next), (1, &next[2..]));
        let next = v(&["c", "d"]);
        assert_eq!(queue_shift(&v(&["a", "b", "c"]), &next), (2, &next[1..]));
    }

    #[test]
    fn an_unrelated_queue_replaces_every_chip_and_an_unchanged_one_moves_nothing() {
        let next = v(&["x", "y"]);
        assert_eq!(queue_shift(&v(&["a", "b"]), &next), (2, &next[..]));
        let next = v(&["a", "a"]);
        assert_eq!(queue_shift(&v(&["a", "a"]), &next), (0, &next[2..]));
        assert_eq!(queue_shift(&[], &[]), (0, &[][..]));
    }
}
