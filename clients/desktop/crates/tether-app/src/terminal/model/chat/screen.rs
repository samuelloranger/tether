//! Builds the pane from the chats' state.

use std::collections::HashMap;
use std::time::Duration;

use tether_core::acp::agent::{self, CLAUDE};
use tether_core::acp::diff::{self, DiffRowKind};
use tether_core::acp::format::{
    self, ComposerAction, Phase as LinkPhase, QuickCommand, StatusLine,
};
use tether_core::acp::host::{self, DrawerChatState};
use tether_core::acp::message::ToolKind;
use tether_core::acp::question::{FieldKind, QuestionDraft};
use tether_core::acp::reducer::Turn;
use tether_core::acp::workflows;

use super::newchat::Listing;
use super::rows::{self, RowCtx};
use super::session::{AttachmentState, OptionChange, Session};
use super::view::*;
use super::{ChatJob, Chats, Out};

fn phase(p: LinkPhase) -> (u8, &'static str) {
    match p {
        LinkPhase::Connecting => (0, "Connecting"),
        LinkPhase::CatchingUp => (1, "Catching up"),
        LinkPhase::Live => (2, "Live"),
        LinkPhase::Lost => (3, "Disconnected"),
        LinkPhase::Ended => (4, "Ended"),
    }
}

fn tab_state(state: DrawerChatState) -> i8 {
    match state {
        DrawerChatState::Working => 0,
        DrawerChatState::Waiting => 1,
        DrawerChatState::Idle => 2,
        DrawerChatState::Running => 3,
        DrawerChatState::Ended => 4,
        DrawerChatState::Tasks => 5,
    }
}

fn agent_index(agent: Option<&'static agent::AgentProfile>) -> i8 {
    agent::ALL
        .iter()
        .position(|p| Some(*p) == agent)
        .map_or(-1, |i| i as i8)
}

fn line(kind: DiffRowKind, old: Option<usize>, new: Option<usize>, text: &str) -> DiffLine {
    DiffLine {
        kind: match kind {
            DiffRowKind::Hunk => DiffKind::Hunk,
            DiffRowKind::Added => DiffKind::Added,
            DiffRowKind::Removed => DiffKind::Removed,
            DiffRowKind::Context => DiffKind::Context,
            DiffRowKind::Plain => DiffKind::Plain,
        },
        old: old.map(|n| n.to_string()).unwrap_or_default(),
        new: new.map(|n| n.to_string()).unwrap_or_default(),
        text: text.to_string(),
    }
}

fn char_to_byte(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(b, _)| b)
}

pub fn build(chats: &mut Chats, now: Duration, out: &mut Out) -> ChatScreen {
    let mut screen = ChatScreen {
        active: chats.active.is_some(),
        follow_seq: chats.follow_seq,
        focus_seq: chats.focus_seq,
        ..Default::default()
    };
    let ordered: Vec<_> = chats.ordered().into_iter().cloned().collect();
    let names: Vec<String> = ordered.iter().map(|c| c.name.clone()).collect();
    let titles = chats.stored_titles(&names);
    let local_agents = chats.local_agents(&names);
    let rows = host::drawer_rows(&ordered, &titles, &local_agents);
    for mut row in rows.clone() {
        // An open chat knows its own commands sooner than the host's next status read.
        if let Some(open) = chats.sessions.get(&row.name)
            && !open.has_ended()
            && matches!(
                row.state,
                DrawerChatState::Idle | DrawerChatState::Running | DrawerChatState::Tasks
            )
            && open.state().turn == Turn::Idle
        {
            row.tasks = open.state().background_commands().len() as u32;
            row.state = if row.tasks > 0 {
                DrawerChatState::Tasks
            } else {
                DrawerChatState::Idle
            };
        }
        screen.tabs.push(TabView {
            active: chats.active.as_deref() == Some(row.name.as_str()),
            title: row.title.clone(),
            state: tab_state(row.state),
            label: row.tag(),
            agent: agent_index(row.agent),
            name: row.name,
        });
    }
    screen.branch_busy = chats.pending_branch.is_some();
    screen.archived = chats.archived;
    screen.archived_count = ordered.iter().filter(|c| c.organization.archived).count();
    screen.organization_error = chats.organization_error.clone();
    let sidebar = ordered
        .iter()
        .filter(|c| {
            if chats.archived {
                c.organization.archived
            } else {
                !c.organization.archived || c.turn == host::HostTurn::Waiting
            }
        })
        .filter(|c| {
            !tether_core::acp::agent::is_retired(
                local_agents.get(&c.name).map(String::as_str),
                &c.spawn,
            )
        })
        .collect::<Vec<_>>();
    let group = |c: &host::ChatSummary| -> (u8, String) {
        if c.organization.archived && c.turn == host::HostTurn::Waiting && !chats.archived {
            return (0, "Needs you · archived".into());
        }
        let path = if c.organization.project_root.is_empty() {
            &c.cwd
        } else {
            &c.organization.project_root
        };
        (1, path.clone())
    };
    // Projects by their newest chat, pinned chats first inside their own; saved projects with no
    // chat left come last.
    let mut groups: Vec<((u8, String), Vec<&host::ChatSummary>)> = Vec::new();
    for c in sidebar {
        let key = group(c);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, rows)) => rows.push(c),
            None => groups.push((key, vec![c])),
        }
    }
    for (_, rows) in &mut groups {
        rows.sort_by_key(|c| (!c.organization.pinned, std::cmp::Reverse(c.created)));
    }
    groups.sort_by_key(|(key, rows)| {
        (
            key.0,
            std::cmp::Reverse(rows.iter().map(|c| c.created).max().unwrap_or(0)),
        )
    });
    if !chats.archived {
        let mut empty: Vec<&String> = chats
            .projects
            .iter()
            .filter(|p| !groups.iter().any(|(k, _)| k.0 == 1 && &k.1 == *p))
            .collect();
        empty.sort();
        groups.extend(empty.into_iter().map(|p| ((1, p.clone()), Vec::new())));
    }
    let mut names: HashMap<String, usize> = HashMap::new();
    for ((kind, path), _) in &groups {
        if *kind == 1 {
            *names.entry(format::folder_name(path)).or_default() += 1;
        }
    }
    for ((kind, path), rows) in groups {
        let project = kind == 1;
        let collapsed = chats.collapsed_projects.contains(&path) && !rows.is_empty();
        let name = if project {
            format::folder_name(&path)
        } else {
            path.clone()
        };
        screen.sidebar.push(SidebarView {
            detail: if project && names.get(&name).copied().unwrap_or(0) > 1 {
                format::home_relative(&path)
            } else {
                String::new()
            },
            section: name,
            project_key: path,
            project,
            collapsed,
            empty: rows.is_empty(),
            count: rows.len() as u32,
            waiting: rows.iter().any(|c| c.turn == host::HostTurn::Waiting),
            pinned: false,
            tab: None,
        });
        if collapsed {
            continue;
        }
        for c in rows {
            if let Some(tab) = screen.tabs.iter().find(|t| t.name == c.name) {
                let mut tab = tab.clone();
                if !c.organization.custom_title.is_empty() {
                    tab.title = c.organization.custom_title.clone();
                }
                screen.sidebar.push(SidebarView {
                    pinned: c.organization.pinned,
                    tab: Some(tab),
                    ..SidebarView::default()
                });
            }
        }
    }
    if let Some(name) = &chats.actions
        && let Some(c) = ordered.iter().find(|c| &c.name == name)
    {
        screen.actions = Some((
            name.clone(),
            chats.title_of(c),
            c.organization.pinned,
            c.organization.archived,
        ));
    }
    screen.rename = chats.rename.clone();
    screen.rename_title = chats
        .rename
        .as_ref()
        .and_then(|name| ordered.iter().find(|c| &c.name == name))
        .map(|c| chats.title_of(c))
        .unwrap_or_default();
    if let Some(dialog) = &chats.branch_dialog {
        screen.branch = Some((
            dialog.title.clone(),
            dialog.branch.draft.clone(),
            dialog.branch.parent.title.clone(),
        ));
    }
    let wall = unix_now();
    for (provider, profile, usage) in [
        ("Claude", &agent::CLAUDE, &chats.plan_usage.claude),
        ("Codex", &agent::CODEX, &chats.plan_usage.codex),
        ("Go", &agent::OPENCODE, &chats.plan_usage.opencode),
        ("Copilot", &agent::COPILOT, &chats.plan_usage.copilot),
    ] {
        if !usage.is_active() {
            continue;
        }
        let mut windows = Vec::new();
        for (label, value) in [
            ("5 hours", &usage.five_hour),
            ("Weekly", &usage.weekly),
            ("Monthly", &usage.monthly),
        ] {
            if usage.monthly_meter.is_some() {
                continue;
            }
            if label == "Monthly" && value.is_none() {
                continue;
            }
            let valid = value.as_ref().filter(|w| w.valid());
            windows.push(UsageWindowView {
                window: label.into(),
                short_window: match label {
                    "5 hours" => "5h",
                    "Weekly" => "wk",
                    _ => "Month",
                }
                .into(),
                value: valid
                    .map(|w| format!("{:.0}%", w.used_percent))
                    .unwrap_or_else(|| "—".into()),
                detail_value: valid
                    .map(|w| format!("{:.0}% used", w.used_percent))
                    .unwrap_or_else(|| "Usage unavailable".into()),
                used: valid.map(|w| w.used_percent as f32),
                reset: valid
                    .map(|w| w.reset_text(wall))
                    .unwrap_or_else(|| "Unavailable".into()),
            });
        }
        if let Some(meter) = &usage.monthly_meter {
            windows.push(UsageWindowView {
                window: if meter.unit == "credits" {
                    "Monthly AI credits"
                } else {
                    "Monthly requests"
                }
                .into(),
                short_window: "Month".into(),
                value: meter.value(),
                detail_value: meter.detail_value(),
                used: meter.percent(),
                reset: meter.reset_text(wall),
            });
        }
        screen.usage.push(UsageView {
            provider: provider.into(),
            agent: i32::from(agent_index(Some(profile))),
            windows,
            freshness: usage.freshness(wall, chats.connected),
            stale: usage.is_stale(wall, chats.connected),
        });
    }
    screen.usage_freshness = screen
        .usage
        .iter()
        .find(|u| u.stale)
        .or_else(|| screen.usage.first())
        .map(|u| u.freshness.clone())
        .unwrap_or_default();
    screen.tabs.retain(|t| {
        ordered
            .iter()
            .find(|c| c.name == t.name)
            .is_none_or(|c| !c.organization.archived || t.active)
    });
    if let Some(name) = &chats.delete_prompt {
        screen.delete_title = screen
            .tabs
            .iter()
            .find(|t| &t.name == name)
            .map_or_else(|| name.clone(), |t| t.title.clone());
    }
    if let Some(nc) = &chats.new_chat {
        let notice = nc.notice();
        screen.new_chat = Some(NewChatView {
            update_unsupported: notice.unsupported,
            notices: notice.rows,
            host: chats.host.clone(),
            browse_path: nc.display_path(&nc.browse_folder),
            crumbs: nc.crumbs(),
            filter: nc.filter.clone(),
            naming: nc.new_name.is_some(),
            new_name: nc.new_name.clone().unwrap_or_default(),
            folder_loading: nc.folder_loading,
            folder_ready: nc.active_info().is_some_and(|f| f.ready()),
            folder_missing: nc.active_info().is_some_and(|f| f.missing()),
            folder_message: nc.active_info().map_or("", |f| f.message()).to_string(),
            folder_children: nc.visible_children(),
            folder_parent: nc
                .active_info()
                .map_or_else(|| "/".to_string(), |f| f.parent()),
            browsing: nc.browsing,
            creating: nc.creating,
            agent: agent_index(Some(nc.agent)),
            unavailable: agent::ALL
                .iter()
                .map(|a| nc.unavailable(a).is_some())
                .collect(),
            summary: nc.options.summary(),
            note: nc.options.note(),
            reset: nc.options.is_reset(),
            menus: nc
                .options
                .rows()
                .into_iter()
                .map(|r| OptionMenuView {
                    choices: r
                        .choices
                        .into_iter()
                        .map(|(value, name)| OptionChoiceView {
                            selected: value == r.value,
                            value,
                            name,
                        })
                        .collect(),
                    id: r.id,
                    name: r.name,
                    value_name: r.value_name,
                    changed: r.changed,
                })
                .collect(),
            mode: nc.mode,
            folder: nc.folder.clone(),
            busy: nc.busy,
            error: nc.shown_error().unwrap_or_default().to_string(),
            listing: match &nc.listing {
                Listing::Loading => ListingView::Loading,
                Listing::Failed(m) => ListingView::Failed(m.clone()),
                Listing::Loaded(sessions) => ListingView::Loaded(
                    sessions
                        .iter()
                        .map(|s| SavedView {
                            id: s.session_id.clone(),
                            title: s.display_title().to_string(),
                            when: host::continue_relative(s.updated_at, unix_now()),
                            recent: host::is_recent(s.updated_at, unix_now()),
                            busy: nc.continuing.as_deref() == Some(s.session_id.as_str()),
                            deleting: nc.deleting.as_deref() == Some(s.session_id.as_str()),
                        })
                        .collect(),
                ),
            },
            continuing: nc.continuing.is_some(),
            delete_open: nc.delete_asked.is_some(),
            extra_dirs: nc.extra_dirs.clone(),
            servers: nc
                .saved_servers
                .iter()
                .map(|s| ServerView {
                    name: s.name.clone(),
                    url: s.url.clone(),
                    on: nc.chosen_servers.contains(&s.name),
                })
                .collect(),
            adding_server: nc.adding_server,
            server_error: nc.server_error.clone().unwrap_or_default(),
        });
    }
    let Some(name) = chats.active.clone() else {
        return screen;
    };
    let Some(s) = chats.sessions.get(&name) else {
        return screen;
    };
    let state = s.state();

    let (phase_n, word) = phase(s.link.phase());
    let asked = !state.pending_permissions().is_empty() || !state.pending_questions().is_empty();
    screen.header = HeaderView {
        title: ordered
            .iter()
            .find(|c| c.name == name)
            .map(|c| chats.title_of(c))
            .unwrap_or_else(|| s.title()),
        folder: s.cwd.clone(),
        folder_copied: chats.folder_copied_at.is_some(),
        phase: phase_n,
        phase_word: word.to_string(),
        place: if chats.label.is_empty() {
            format::folder_name(&s.cwd)
        } else {
            format!("{} on {}", format::folder_name(&s.cwd), chats.label)
        },
        activity: if asked { 2 } else { u8::from(s.is_working()) },
        agent_label: if s.agent() == Some(&CLAUDE) {
            String::new()
        } else {
            agent::label(s.agent()).to_string()
        },
        agent: agent_index(s.agent()),
    };
    screen.notice = s.notice.clone().unwrap_or_default();
    let parent = s.branch.as_ref().map(|b| &b.parent).or_else(|| {
        ordered
            .iter()
            .find(|c| c.name == name)
            .and_then(|c| c.organization.parent.as_ref())
    });
    screen.parent_context = s
        .branch
        .as_ref()
        .map(|b| b.context.clone())
        .unwrap_or_default();
    if let Some(parent) = parent {
        screen.parent = parent.title.clone();
        screen.parent_available = ordered.iter().any(|c| c.name == parent.name);
    }

    let mut ctx = RowCtx {
        host: &chats.host,
        files: chats.files.as_ref(),
        thumbs: &chats.thumbs,
        verbs: &chats.verbs,
        need: Vec::new(),
        diffs: &mut chats.diff_counts,
    };
    let opened = chats
        .subagent_open
        .as_deref()
        .and_then(|id| rows::launch(state, id));
    if let Some((item_id, call)) = opened {
        screen.rows = rows::build_subagent(s, item_id, call, &mut ctx);
        screen.subagent = Some((call.subagent_title(), rows::subagent_subtitle(s, call)));
    } else {
        screen.rows = rows::build(s, &mut ctx);
    }
    (screen.queued, screen.queued_keys) = rows::queued(s);
    if !s.has_ended() {
        screen.tasks = rows::tasks(s);
        screen.subagents = rows::subagents(s);
        let wall = unix_now();
        screen.workflows = s
            .running_workflows()
            .into_iter()
            .map(|run| WorkflowStripView {
                call_id: run.tool_call_id.clone(),
                text: workflows::strip_text(run, wall),
            })
            .collect();
    }
    if let Some(id) = &chats.workflow_open {
        screen.workflow = Some(workflow_sheet(s.workflows.run_for_call(id), unix_now()));
    }
    let need = std::mem::take(&mut ctx.need);

    composer(s, &mut screen);
    screen.draft = Some(s.draft.clone());
    screen.caret = Some((chats.draft_seq, char_to_byte(&s.draft, s.cursor)));

    let ended = s.has_ended();
    let question = state.pending_questions().first().cloned();
    if let Some(q) = question.as_ref().filter(|_| !s.read_only && !ended) {
        let key = q.request_id.describe();
        let draft = s.question_drafts.get(&key).cloned().unwrap_or_default();
        screen.question = Some(question_view(s, q, &draft, state.pending_questions().len()));
    } else if let Some(p) = state
        .pending_permissions()
        .first()
        .cloned()
        .filter(|_| !s.read_only && !ended)
    {
        let total = state.pending_permissions().len();
        let plan = p.kind == ToolKind::SwitchMode
            && p.text.as_deref().is_some_and(|t| !t.is_empty())
            && p.diff.is_none();
        let file = p.diff.as_ref().map(|d| diff::file_for(d, &s.cwd));
        let preview = file
            .as_ref()
            .map(|f| {
                let removed: Vec<_> = f
                    .rows
                    .iter()
                    .filter(|r| r.kind == DiffRowKind::Removed)
                    .take(2)
                    .collect();
                let added: Vec<_> = f
                    .rows
                    .iter()
                    .filter(|r| r.kind == DiffRowKind::Added)
                    .take(5 - removed.len())
                    .collect();
                removed
                    .into_iter()
                    .chain(added)
                    .map(|r| line(r.kind, r.old_line, r.new_line, &r.text))
                    .collect()
            })
            .unwrap_or_default();
        let (layout, always) = format::permission_layout(&p.options).with_switch(p.kind);
        let pair = |o: &Option<tether_core::acp::message::PermissionOption>| {
            o.as_ref().map(|o| (o.option_id.clone(), o.name.clone()))
        };
        screen.permission = Some(PermissionView {
            plan,
            // Request ids are per agent process: two chats can both have `int(1)` waiting.
            key: format!("{}:{}", s.name, p.request_id.describe()),
            title: p.title.clone(),
            position: if total > 1 {
                format!("1 of {total}")
            } else {
                String::new()
            },
            path: file
                .as_ref()
                .filter(|f| !p.title.contains(&f.path))
                .map(|f| f.path.clone())
                .unwrap_or_default(),
            added: file.as_ref().map_or(0, |f| f.added),
            removed: file.as_ref().map_or(0, |f| f.removed),
            preview,
            plan_items: if plan {
                tether_core::markdown::items(p.text.as_deref().unwrap_or_default())
            } else {
                Vec::new()
            },
            text: p
                .text
                .as_deref()
                .map(|t| t.chars().take(300).collect())
                .unwrap_or_default(),
            primary: pair(&layout.primary),
            reject: pair(&layout.reject),
            always: pair(&always),
            more: layout
                .more
                .iter()
                .map(|o| (o.option_id.clone(), o.name.clone()))
                .collect(),
            collapsed: layout.collapsed,
            enabled: s.can_interact(),
            failure: if s.answer_failures.contains(&p.request_id) {
                "Couldn't send your answer. Choose again to retry.".into()
            } else {
                String::new()
            },
        });
        if chats.review {
            screen.review = Some(ReviewView {
                title: p.title.clone(),
                stat: file
                    .as_ref()
                    .map(|f| format!("+{} \u{2212}{}", f.added, f.removed))
                    .unwrap_or_default(),
                diff: file
                    .as_ref()
                    .map(|f| {
                        f.rows
                            .iter()
                            .map(|r| line(r.kind, r.old_line, r.new_line, &r.text))
                            .collect()
                    })
                    .unwrap_or_default(),
                markdown: if file.is_none() {
                    tether_core::markdown::items(p.text.as_deref().unwrap_or_default())
                } else {
                    Vec::new()
                },
            });
        }
    }

    if chats.controls_open {
        screen.controls = Some(ControlsView {
            read_only: s.read_only,
            options: state
                .config_options
                .iter()
                .map(|o| {
                    let change = s.option_changes.get(&o.id);
                    OptionView {
                        id: o.id.clone(),
                        name: o.name.clone(),
                        choices: o
                            .choices
                            .iter()
                            .map(|c| ChoiceRowView {
                                value: c.value.clone(),
                                name: c.name.clone(),
                                description: c.description.clone(),
                                selected: o.current_value == c.value,
                                pending: matches!(change, Some(OptionChange::Pending(v)) if *v == c.value),
                            })
                            .collect(),
                        failure: match change {
                            Some(OptionChange::Failed(_, m)) => m.clone(),
                            _ => String::new(),
                        },
                    }
                })
                .collect(),
            enabled: s.can_interact(),
            cost: state.cost.as_ref().map(format::cost).unwrap_or_default(),
            context: format::context_fraction(state.context_used, state.context_size)
                .map(|f| f as f32),
            context_text: format::context_summary(state.context_used, state.context_size)
                .unwrap_or_default(),
            model_id: state.model_id.clone().unwrap_or_default(),
            commands: QuickCommand::ALL
                .iter()
                .filter(|c| c.is_offered(&state.commands))
                .map(|c| (c.title().to_string(), c.detail().to_string(), c.text()))
                .collect(),
            commands_enabled: s.can_send() && !s.is_working(),
        });
    }
    screen.bypass_confirm = chats.bypass.is_some();

    if let Some(id) = &chats.viewer {
        let full = format!("full:{id}");
        let picture = chats.thumbs.get(&full).map(|p| Picture {
            id: id.clone(),
            width: p.width,
            height: p.height,
            pixels: Some(p.clone()),
        });
        let path = chats
            .files
            .as_ref()
            .map(|f| f.images(&name).directory().join(id));
        screen.viewer_path = path.clone().filter(|p| p.is_file());
        match (&picture, path) {
            (Some(_), _) => screen.viewer = Some(picture),
            (None, Some(path)) if path.exists() => {
                if chats.thumbs_asked.insert(full.clone()) {
                    out.jobs.push(ChatJob::Thumb { id: full, path });
                }
                screen.viewer = Some(Some(Picture {
                    id: id.clone(),
                    width: 0,
                    height: 0,
                    pixels: None,
                }));
            }
            _ => screen.viewer = Some(None),
        }
    }

    for (id, path) in need {
        if chats.thumbs_asked.insert(id.clone()) {
            out.jobs.push(ChatJob::Thumb { id, path });
        }
    }
    let _ = now;
    if let Some(s) = chats.sessions.get_mut(&name) {
        s.mark_shown();
    }
    screen
}

fn workflow_sheet(run: Option<&workflows::Run>, now: i64) -> WorkflowSheetView {
    let Some(run) = run else {
        return WorkflowSheetView {
            missing: true,
            title: "Workflow".into(),
            status: String::new(),
            state: 0,
            counts: String::new(),
            elapsed: String::new(),
            quiet: String::new(),
            description: String::new(),
            phases: Vec::new(),
            summary: String::new(),
            spoken: "This workflow is no longer listed on the host.".into(),
        };
    };
    let status = workflows::status_word(run);
    let counts = format!("{}/{} agents", run.done_count(), run.total_count());
    let elapsed = workflows::run_elapsed(run, now).unwrap_or_default();
    let quiet = workflows::quiet(run, now).unwrap_or_default();
    let spoken = [
        format!("Workflow {status}"),
        format!("{} of {} agents done", run.done_count(), run.total_count()),
        elapsed.clone(),
        quiet.clone(),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect::<Vec<_>>()
    .join(", ");
    WorkflowSheetView {
        missing: false,
        title: run.title.clone(),
        status,
        state: match run.status {
            workflows::RunStatus::Running => 0,
            workflows::RunStatus::Completed => 1,
            workflows::RunStatus::Ended(_) => 2,
        },
        counts,
        elapsed,
        quiet,
        description: run.description.clone().unwrap_or_default(),
        phases: run
            .phases
            .iter()
            .map(|phase| WorkflowPhaseView {
                title: if phase.title.is_empty() {
                    "Agents".into()
                } else {
                    phase.title.clone()
                },
                agents: phase
                    .agents
                    .iter()
                    .map(|agent| {
                        let elapsed = workflows::agent_elapsed(agent, now).unwrap_or_default();
                        let activity = if agent.state == workflows::AgentState::Running {
                            agent.activity.clone().unwrap_or_default()
                        } else {
                            String::new()
                        };
                        let word = workflows::agent_state_word(agent.state);
                        WorkflowAgentView {
                            spoken: [agent.label.as_str(), word, &elapsed, &activity]
                                .into_iter()
                                .filter(|p| !p.is_empty())
                                .collect::<Vec<_>>()
                                .join(", "),
                            label: agent.label.clone(),
                            state: match agent.state {
                                workflows::AgentState::Running => 0,
                                workflows::AgentState::Done => 1,
                                workflows::AgentState::Stopped => 2,
                            },
                            elapsed,
                            activity,
                        }
                    })
                    .collect(),
            })
            .collect(),
        summary: if run.is_running() {
            String::new()
        } else {
            run.summary.clone().unwrap_or_default()
        },
        spoken,
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn composer(s: &Session, screen: &mut ChatScreen) {
    let state = s.state();
    let c = &mut screen.composer;
    let permission = !state.pending_permissions().is_empty();
    let question = !state.pending_questions().is_empty();
    let working = state.turn == tether_core::acp::reducer::Turn::Working;
    if s.read_only {
        c.banner = "Started on another device. Read only.".into();
        c.banner_icon = Some(Icon::Eye);
    } else if s.has_ended() {
        c.banner = "This chat has ended. You can still read it.".into();
        c.can_resume = s.can_resume();
        c.banner_icon = Some(Icon::Moon);
    }
    c.shown = true;
    c.placeholder = if permission {
        "Answer the permission above".to_string()
    } else if question {
        "Answer the question above".to_string()
    } else if working {
        "Queue a message".to_string()
    } else {
        format!("Message {}", agent::label(s.agent()))
    };
    c.dimmed = permission || question;
    c.catching_up = matches!(
        s.link.phase(),
        LinkPhase::Connecting | LinkPhase::CatchingUp
    );
    let has_content = !s.draft.trim().is_empty() || !s.attachments.is_empty();
    let action = format::composer_action(working, has_content);
    c.stopping = action == ComposerAction::Stop;
    c.can_send = s.can_send_now() && !c.dimmed;
    c.action_enabled = if c.stopping {
        s.can_interact()
    } else {
        c.can_send
    };
    c.action_label = if c.stopping {
        "Stop"
    } else if working {
        "Queue message"
    } else {
        "Send"
    }
    .into();
    c.attachments = s
        .attachments
        .iter()
        .map(|a| AttachmentView {
            key: a.key.clone(),
            thumb: match &a.state {
                AttachmentState::Ready(_, t) => Some(t.clone()),
                AttachmentState::Encoding => None,
            },
        })
        .collect();
    c.chips_enabled = s.can_interact();
    c.chips = ["model", "mode"]
        .into_iter()
        .filter_map(|id| chip(s, id))
        .collect();
    if format::context_fraction(state.context_used, state.context_size).is_some()
        && let Some(used) = state.context_used
    {
        c.context = format::compact_count(used);
        c.context_detail =
            format::context_summary(state.context_used, state.context_size).unwrap_or_default();
    }
    c.attach_error = s.attach_error.clone().unwrap_or_default();
    c.palette = s.palette().map(|(slash, rows)| {
        (
            if slash {
                PaletteKind::Slash
            } else {
                PaletteKind::Files
            },
            rows,
        )
    });
}

/// The settings that get a chip of their own; the rest sit behind "All settings".
fn chip(s: &Session, id: &str) -> Option<ChipView> {
    let state = s.state();
    let option = state.option(id)?;
    let change = s.option_changes.get(id);
    let failure = match change {
        Some(OptionChange::Failed(_, m)) => m.clone(),
        _ => String::new(),
    };
    let label = (id == "mode")
        .then(|| StatusLine::short_mode(&option.current_value))
        .flatten()
        .or_else(|| state.current_choice(id))
        .unwrap_or_else(|| option.current_value.clone());
    Some(ChipView {
        id: option.id.clone(),
        name: option.name.clone(),
        label,
        choices: option
            .choices
            .iter()
            .map(|c| ChoiceRowView {
                value: c.value.clone(),
                name: c.name.clone(),
                description: c.description.clone(),
                selected: option.current_value == c.value,
                pending: matches!(change, Some(OptionChange::Pending(v)) if *v == c.value),
            })
            .collect(),
        pending: matches!(change, Some(OptionChange::Pending(_))),
        risky: !failure.is_empty() || (id == "mode" && option.current_value == "bypassPermissions"),
        failure,
    })
}

fn question_view(
    s: &Session,
    q: &tether_core::acp::question::Question,
    draft: &QuestionDraft,
    total: usize,
) -> QuestionView {
    let enabled = s.can_interact();
    let fields: Vec<FieldView> = q
        .fields
        .iter()
        .map(|f| {
            let (kind, multi) = match &f.kind {
                FieldKind::Single(_) => (0, false),
                FieldKind::Multi(_) => (1, true),
                FieldKind::Text => (2, false),
                FieldKind::Boolean => (3, false),
            };
            let _ = multi;
            let custom = f.custom.as_ref();
            FieldView {
                name: f.name.clone(),
                title: if f.required {
                    format!("{} *", f.title)
                } else {
                    f.title.clone()
                },
                show_title: q.fields.len() > 1 || f.required,
                kind,
                choices: f
                    .choices()
                    .iter()
                    .map(|c| ChoiceView {
                        value: c.value.clone(),
                        title: c.title.clone(),
                        description: if !c.description.is_empty()
                            && !c.description.eq_ignore_ascii_case(&c.title)
                        {
                            c.description.clone()
                        } else {
                            String::new()
                        },
                        picked: draft.is_picked(f, &c.value),
                    })
                    .collect(),
                custom_name: custom.map(|c| c.name.clone()).unwrap_or_default(),
                custom_open: custom.is_some_and(|c| draft.is_custom_open(&c.name)),
                custom_text: custom
                    .map(|c| draft.text(&c.name).to_string())
                    .unwrap_or_default(),
                text: draft.text(&f.name).to_string(),
                placeholder: if f.description.is_empty() {
                    f.title.clone()
                } else {
                    f.description.clone()
                },
                flag: draft.flag(&f.name),
            }
        })
        .collect();
    let any_custom_open = q
        .fields
        .iter()
        .filter_map(|f| f.custom.as_ref())
        .any(|c| draft.is_custom_open(&c.name));
    QuestionView {
        message: q.message.clone(),
        position: if total > 1 {
            format!("1 of {total}")
        } else {
            String::new()
        },
        fields,
        show_submit: !draft.submits_on_tap(&q.fields) || q.fields.is_empty() || any_custom_open,
        can_submit: enabled && draft.can_submit(&q.fields),
        enabled,
        failure: if s.answer_failures.contains(&q.request_id) {
            "Couldn't send your answer. Try again.".into()
        } else {
            String::new()
        },
    }
}
