//! What the chat pane shows, as plain data: the model builds it, `chatview` turns it into Slint.

use std::sync::Arc;

use tether_core::markdown::Item as MdItem;

/// Decoded pixels of a picture, shared between views without copying.
#[derive(Debug)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Pictures are decoded once and shared: the same allocation is the same picture.
impl PartialEq for Pixels {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[derive(Debug, Clone)]
pub struct Picture {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Option<Arc<Pixels>>,
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.width == other.width
            && self.height == other.height
            && match (&self.pixels, &other.pixels) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Hunk,
    Added,
    Removed,
    Context,
    Plain,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EntryBody {
    Tool {
        title: String,
        subtitle: String,
        state: ToolState,
        added: usize,
        removed: usize,
        expandable: bool,
        open: bool,
        /// A command the agent sent to the background that is still running.
        background: bool,
        /// A subagent's launch row: it can open the subagent's own chat.
        chat: bool,
    },
    Resolved {
        title: String,
    },
    /// The summary row of a finished turn's run of steps; the steps follow it while it is open.
    Fold {
        summary: String,
        failed: usize,
        open: bool,
    },
    Markdown {
        items: Vec<MdItem>,
        selectable: bool,
    },
    Diff {
        selectable: bool,
        kind: DiffKind,
        old: String,
        new: String,
        text: String,
    },
    Pictures(Vec<Picture>),
    /// "Brief" on a subagent: a toggle over the instructions it was given.
    BriefToggle {
        open: bool,
    },
    ReportLabel,
    PlanStep {
        state: u8,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    pub depth: u8,
    /// The timeline rail at this row: 0 none, 1 through the whole row, 2 from the dot down
    /// (the first dot), 3 from the top to the dot (the last one).
    pub rail: u8,
    pub body: EntryBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Moon = 20,
    Eye = 21,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowBody {
    Card {
        card: Box<tether_core::acp::cards::Card>,
        images: Vec<Picture>,
        expanded: Vec<String>,
        enabled: bool,
        pending: bool,
    },
    User {
        text: String,
        images: Vec<Picture>,
        image_label: String,
    },
    Markdown {
        items: Vec<MdItem>,
        selectable: bool,
    },
    Pictures(Vec<Picture>),
    Thought {
        text: String,
        open: bool,
        selectable: bool,
    },
    Tools(Vec<Entry>),
    Plan {
        summary: String,
        current: String,
        open: bool,
        steps: Vec<Entry>,
    },
    Notice(String),
    /// `severity`: 0 unsaid, 1 info, 2 warning, 3 error.
    AgentNotice {
        severity: u8,
        title: String,
        description: String,
    },
    /// `state`: 0 compacting, 1 done, 2 failed, 3 cancelled; a summary makes the rule open.
    Compaction {
        state: u8,
        label: String,
        summary: String,
        open: bool,
    },
    Error(String),
    Divider(String),
    /// `retry`: none while there is a session; 0 idle, 1 checking, 2 still signed out.
    SignedOut {
        message: String,
        retry: Option<u8>,
    },
    Answered {
        question: String,
        answer: String,
        answered: bool,
    },
    NotSent {
        text: String,
        note: String,
        can_retry: bool,
    },
    Working(String),
    Earlier,
    Empty {
        message: String,
        folder: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub key: String,
    pub body: RowBody,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabView {
    pub name: String,
    pub title: String,
    /// -1 nothing, 0 working, 1 needs you, 2 idle, 3 running, 4 ended, 5 idle with background commands.
    pub state: i8,
    pub label: String,
    pub active: bool,
    /// The agent's mark: its place in `agent::ALL`, -1 for an agent this build does not know.
    pub agent: i8,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeaderView {
    pub title: String,
    pub folder: String,
    pub folder_copied: bool,
    /// 0 connecting, 1 catching up, 2 live, 3 lost, 4 ended.
    pub phase: u8,
    pub phase_word: String,
    /// "<folder name> on <host label>".
    pub place: String,
    /// While the link is live: 0 idle, 1 working, 2 needs you.
    pub activity: u8,
    /// The agent's name for a chat that is not Claude's; empty for Claude.
    pub agent_label: String,
    pub agent: i8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentView {
    pub key: String,
    pub thumb: Option<Arc<Pixels>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteKind {
    Slash,
    Files,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ComposerView {
    pub shown: bool,
    pub banner: String,
    /// An ended chat of this device's own whose agent can resume its session.
    pub can_resume: bool,
    pub banner_icon: Option<Icon>,
    pub placeholder: String,
    pub dimmed: bool,
    pub catching_up: bool,
    pub can_send: bool,
    pub stopping: bool,
    pub action_enabled: bool,
    pub action_label: String,
    /// The model and mode settings that get a chip of their own.
    pub chips: Vec<ChipView>,
    pub chips_enabled: bool,
    /// Context used, as a compact count; empty when the agent has not said.
    pub context: String,
    pub context_detail: String,
    pub attachments: Vec<AttachmentView>,
    pub attach_error: String,
    pub palette: Option<(PaletteKind, Vec<(String, String)>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChipView {
    pub id: String,
    pub name: String,
    pub label: String,
    pub choices: Vec<ChoiceRowView>,
    pub pending: bool,
    /// The last change failed, or the mode skips every permission.
    pub risky: bool,
    pub failure: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub old: String,
    pub new: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionView {
    pub plan: bool,
    /// The request's id: what the card's switch state belongs to.
    pub key: String,
    pub title: String,
    pub position: String,
    /// The file's path, when the title does not already name it.
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub preview: Vec<DiffLine>,
    pub plan_items: Vec<MdItem>,
    pub text: String,
    /// (option id, label)
    pub primary: Option<(String, String)>,
    pub reject: Option<(String, String)>,
    /// The broader allow the card offers as a switch that widens the primary button.
    pub always: Option<(String, String)>,
    pub more: Vec<(String, String)>,
    pub collapsed: bool,
    pub enabled: bool,
    pub failure: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceView {
    pub value: String,
    pub title: String,
    pub description: String,
    pub picked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldView {
    pub name: String,
    pub title: String,
    pub show_title: bool,
    /// 0 single, 1 multi, 2 text, 3 yes or no.
    pub kind: u8,
    pub choices: Vec<ChoiceView>,
    pub custom_name: String,
    pub custom_open: bool,
    pub custom_text: String,
    pub text: String,
    pub placeholder: String,
    pub flag: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuestionView {
    pub message: String,
    pub position: String,
    pub fields: Vec<FieldView>,
    pub show_submit: bool,
    pub can_submit: bool,
    pub enabled: bool,
    pub failure: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceRowView {
    pub value: String,
    pub name: String,
    pub description: String,
    pub selected: bool,
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionView {
    pub id: String,
    pub name: String,
    pub choices: Vec<ChoiceRowView>,
    pub failure: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlsView {
    pub read_only: bool,
    pub options: Vec<OptionView>,
    pub enabled: bool,
    pub cost: String,
    /// How much of the context window is used, and the words for it.
    pub context: Option<f32>,
    pub context_text: String,
    pub model_id: String,
    /// (title, detail, text sent)
    pub commands: Vec<(String, String, String)>,
    pub commands_enabled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewView {
    pub title: String,
    pub diff: Vec<DiffLine>,
    /// The file row's `+n −m`, shown at the top of a diff.
    pub stat: String,
    pub markdown: Vec<MdItem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SavedView {
    pub id: String,
    pub title: String,
    pub when: String,
    pub recent: bool,
    pub busy: bool,
    pub deleting: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ListingView {
    Loading,
    Failed(String),
    Loaded(Vec<SavedView>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionChoiceView {
    pub value: String,
    pub name: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptionMenuView {
    pub id: String,
    pub name: String,
    pub value_name: String,
    pub changed: bool,
    pub choices: Vec<OptionChoiceView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewChatView {
    pub host: String,
    pub browse_path: String,
    pub crumbs: Vec<(String, String)>,
    pub filter: String,
    pub naming: bool,
    pub new_name: String,
    pub folder_loading: bool,
    pub folder_ready: bool,
    pub folder_missing: bool,
    pub folder_message: String,
    pub folder_children: Vec<String>,
    pub folder_parent: String,
    pub browsing: bool,
    pub creating: bool,
    pub agent: i8,
    /// In `agent::ALL` order: the host can't run that agent, so the picker dims it.
    pub unavailable: Vec<bool>,
    pub update_unsupported: bool,
    /// The adapter row, then the CLI row, when each has something to say.
    pub notices: Vec<super::NoticeRow>,
    pub summary: String,
    pub note: String,
    pub menus: Vec<OptionMenuView>,
    pub reset: bool,
    pub mode: u8,
    pub folder: String,
    pub busy: bool,
    pub error: String,
    pub listing: ListingView,
    pub continuing: bool,
    /// A saved conversation waits for the user to confirm its deletion.
    pub delete_open: bool,
    pub extra_dirs: Vec<String>,
    pub servers: Vec<ServerView>,
    pub adding_server: bool,
    pub server_error: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerView {
    pub name: String,
    pub url: String,
    pub on: bool,
}

/// A background command still running, as the strip above the composer lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskView {
    /// The key of the tool row it belongs to.
    pub key: String,
    pub title: String,
}

/// A background Workflow run still going, as the strip above the composer lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowStripView {
    /// The Workflow tool call the run belongs to; the sheet opens on it.
    pub call_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowAgentView {
    pub label: String,
    /// 0 running, 1 done, 2 stopped.
    pub state: u8,
    pub elapsed: String,
    pub activity: String,
    pub spoken: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowPhaseView {
    pub title: String,
    pub agents: Vec<WorkflowAgentView>,
}

/// One run in full: its phases with each agent's state and time, and the summary once it ended.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowSheetView {
    /// The host no longer lists the run.
    pub missing: bool,
    pub title: String,
    pub status: String,
    /// 0 running, 1 done, 2 ended another way.
    pub state: u8,
    pub counts: String,
    pub elapsed: String,
    pub quiet: String,
    pub description: String,
    pub phases: Vec<WorkflowPhaseView>,
    pub summary: String,
    pub spoken: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatScreen {
    pub viewer_path: Option<std::path::PathBuf>,
    pub active: bool,
    pub tabs: Vec<TabView>,
    pub sidebar: Vec<SidebarView>,
    pub archived: bool,
    pub archived_count: usize,
    pub actions: Option<(String, String, bool, bool)>,
    pub rename: Option<String>,
    pub rename_title: String,
    pub branch: Option<(String, String, String)>,
    pub branch_busy: bool,
    pub parent: String,
    pub parent_context: String,
    pub parent_available: bool,
    pub organization_error: String,
    pub usage: Vec<UsageView>,
    pub usage_freshness: String,

    pub header: HeaderView,
    pub rows: Vec<Row>,
    /// Sent while a turn runs and not started yet; shown above the composer, not in the transcript.
    pub queued: Vec<String>,
    /// Per queued line: the held message's key while a send-now is possible, else empty.
    pub queued_keys: Vec<String>,
    pub tasks: Vec<TaskView>,
    /// The subagents still working, as chips under the header; the key is the launch call.
    pub subagents: Vec<TaskView>,
    /// Set while a subagent's chat replaces the transcript: its title and its muted line.
    pub subagent: Option<(String, String)>,
    pub workflows: Vec<WorkflowStripView>,
    pub workflow: Option<WorkflowSheetView>,
    pub follow_seq: u64,
    pub notice: String,
    pub draft: Option<String>,
    pub caret: Option<(u64, usize)>,
    pub focus_seq: u64,
    pub composer: ComposerView,
    pub permission: Option<PermissionView>,
    pub question: Option<QuestionView>,
    pub controls: Option<ControlsView>,
    /// Bypass was picked and waits for the user's confirmation (from the controls or a chip).
    pub bypass_confirm: bool,
    pub review: Option<ReviewView>,
    /// The picture the viewer shows; `None` inside means the file is gone.
    pub viewer: Option<Option<Picture>>,
    pub new_chat: Option<NewChatView>,
    pub delete_title: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SidebarView {
    pub section: String,
    pub project_key: String,
    /// A project section, not Pinned or Needs you: it offers a new chat in its folder.
    pub project: bool,
    pub collapsed: bool,
    /// A saved project with no chat left in it.
    pub empty: bool,
    /// The `~`-relative path, only when another project has the same folder name.
    pub detail: String,
    /// The section's chats, and whether one of them needs an answer.
    pub count: u32,
    pub waiting: bool,
    /// On a chat row: the chat is pinned to the top of its project.
    pub pinned: bool,
    pub tab: Option<TabView>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageView {
    pub provider: String,
    pub agent: i32,
    pub windows: Vec<UsageWindowView>,
    pub freshness: String,
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsageWindowView {
    pub window: String,
    pub short_window: String,
    pub value: String,
    pub detail_value: String,
    pub used: Option<f32>,
    pub reset: String,
}
