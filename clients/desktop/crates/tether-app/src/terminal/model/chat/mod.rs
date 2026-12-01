//! Chats with the host's agent, as tabs beside the sessions. One ACP stream per open chat, over an
//! exec channel on the terminal connection (`tether acp attach`); every other host command runs
//! on the control connection. The protocol, transcript and stores are `tether_core::acp`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tether_core::acp::agent::{self, AgentProfile, CLAUDE};
use tether_core::acp::client::Outbound;
use tether_core::acp::defaults::ChatDefaults;
use tether_core::acp::files::ChatFiles;
use tether_core::acp::host::{self, ChatSummary};
use tether_core::acp::images::ImageAttachment;
use tether_core::acp::message::{AcpId, ConfigOption};
use tether_core::acp::options::{OptionsCache, OptionsDraft, StartOptions};
use tether_core::acp::versions::{Kind, ManagedState};
use tether_core::acp::workflows;
use tether_core::connect::ConnectError;

#[cfg(debug_assertions)]
mod devsample;
mod mcp;
mod newchat;
mod organization;
mod rows;
mod screen;
mod session;
pub mod view;

pub use mcp::McpLibrary;
pub use newchat::{NewChat, NoticeRow};
use session::Session;
pub use view::{ChatScreen, Pixels};

/// While the host has chats its status is read this often, the iOS drawer's tick.
pub const POLL_WITH_CHATS: Duration = Duration::from_secs(5);
pub const POLL_WITHOUT: Duration = Duration::from_secs(10);
/// Streaming redraws at most this often; the newest state wins.
pub const FRAME: Duration = Duration::from_millis(33);
const FOLDER_COPIED_FOR: Duration = Duration::from_millis(1300);

#[derive(Debug, Clone, PartialEq)]
pub enum ExecTag {
    Status,
    Usage,
    Projects,
    Organize {
        name: String,
    },
    List,
    Inspect {
        name: String,
        generation: u64,
        why: InspectWhy,
    },
    Answers {
        name: String,
        generation: u64,
        why: AnswersWhy,
    },
    Files {
        name: String,
    },
    /// One poll of the chat's Workflow runs (see `acp::workflows`).
    Workflows {
        name: String,
        generation: u64,
    },
    Kill {
        name: String,
    },
    NewChat {
        request: u64,
        step: newchat::Step,
    },
    /// The host check the New chat dialog runs as it opens, to dim the agents the host can't run.
    AgentProbe,
    /// The host's agent versions, read as the New chat dialog opens and after an update.
    Versions {
        request: u64,
    },
    /// The words a running turn shows (see `acp::verbs`).
    Verbs,
}

impl ExecTag {
    /// The longest the command may take, when the default is too short.
    pub fn deadline(&self) -> Option<Duration> {
        match self {
            Self::NewChat { step, .. } => step.deadline(),
            Self::Versions { .. } => newchat::Step::Versions.deadline(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectWhy {
    /// Whether the stored snapshot may be resumed.
    Resume,
    /// The identity a fresh log's snapshots are stored under.
    Learn,
    /// What a lost stream means.
    Loss,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AnswersWhy {
    Dial,
    /// A write of this answer failed: the host may have taken one first.
    Adopt(AcpId),
}

/// What a failed write takes back; the line itself says how (`Outbound::undo`).
#[derive(Debug, Clone, PartialEq)]
pub enum WriteTag {
    Request(Outbound),
    Prompt {
        out: Outbound,
        text: String,
        images: Vec<ImageAttachment>,
        lost: usize,
    },
    /// A permission or question answer: the host may have taken one first.
    Answer(Outbound),
    Cancel(Outbound),
    /// A held message sent into the running turn.
    Steer(Outbound),
    Config {
        out: Outbound,
        id: String,
        value: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ImageSource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatJob {
    Exec {
        tag: ExecTag,
        command: String,
    },
    Dial {
        name: String,
        generation: u64,
        command: String,
    },
    Write {
        name: String,
        generation: u64,
        bytes: Vec<u8>,
        tag: Option<WriteTag>,
        /// Report the write once it landed: a Stop is journaled only after its cancel is sent.
        ack: bool,
    },
    Hangup {
        name: String,
    },
    Encode {
        name: String,
        key: String,
        source: ImageSource,
    },
    Thumb {
        id: String,
        path: PathBuf,
    },
}

#[derive(Debug)]
pub enum ChatMsg {
    // From the window.
    Select(String),
    Actions(String),
    ActionsClose,
    Pin(String),
    Archive(String),
    Restore(String),
    Archived(bool),
    CollapseProject(String),
    /// A project's +: the New chat dialog opens on its folder.
    NewChatIn(String),
    RemoveProject(String),
    Rename(String),
    RenameSave(String),
    Branch(String),
    BranchCreate {
        title: String,
        prompt: String,
    },
    BranchCancel,
    Parent,
    RefreshUsage,

    Delete(String),
    /// Home's Chat on a machine card: the dialog opens once the session list is in.
    NewChatWhenReady,
    DeleteConfirmed,
    DeleteCancelled,
    NewChat(u8),
    Toggle(String),
    CardAction {
        id: String,
        container: String,
        action: String,
    },
    /// A task line in the strip: open the tool row it stands for.
    OpenTool(String),
    /// A running workflow in its strip, or its row in the transcript: open the run's sheet.
    OpenWorkflow(String),
    /// The `item:<id>` key of a subagent row: its chat replaces the transcript.
    OpenSubagent(String),
    CloseSubagent,
    CloseWorkflow,
    /// Debug builds: show the canned chat.
    #[cfg(debug_assertions)]
    DevSample(String),
    OpenLink(String),
    OpenImage(String),
    CloseViewer,
    CopyFolder,
    Earlier,
    Following(bool),
    Retry(String),
    SendNow(String),
    Discard(String),
    SignInRetry,
    DismissNotice,
    Reconnect,
    /// Resume on an ended chat.
    Resume,
    DraftEdited {
        text: String,
        cursor_byte: usize,
    },
    Send,
    Stop,
    AttachFiles(Vec<PathBuf>),
    /// The composer's +: a picker for any file, whose result goes to the chat in front now.
    AttachRequested,
    /// Text for a chat's draft at its caret, such as a sent file's path; that chat need not be in front.
    InsertText {
        name: String,
        text: String,
    },
    AttachBytes(Vec<u8>),
    RemoveAttachment(String),
    DismissAttachError,
    PalettePick(usize),
    PaletteClose,
    Approve(String),
    Review,
    CloseReview,
    QuestionChoose {
        field: String,
        value: String,
    },
    QuestionText {
        name: String,
        text: String,
    },
    QuestionFlag {
        name: String,
        value: bool,
    },
    QuestionOpenCustom(String),
    QuestionSubmit,
    QuestionDecline,
    Controls,
    ControlsClose,
    ControlsChoose {
        id: String,
        value: String,
    },
    ControlsDismiss(String),
    ControlsCommand(String),
    BypassConfirmed,
    BypassCancelled,
    NewChatStart,
    NewChatCancel,
    NewChatMode(u8),
    NewChatFolder(String),
    NewChatBrowse,
    NewChatBack,
    NewChatChoose,
    NewChatNavigate(String),
    NewChatFilter(String),
    NewChatName(Option<String>),
    NewChatCreateChild,
    NewChatCreateFolder,
    /// The agent picker: an agent key.
    NewChatAgent(String),
    /// The opened Options row: one menu's choice.
    NewChatPick {
        id: String,
        value: String,
    },
    NewChatReset,
    /// Update on the New chat dialog's notice: the one thing that starts an adapter update.
    NewChatUpdate(Kind),
    /// Not now on that notice.
    NewChatDismissUpdate(Kind),
    /// Copy on a notice for an update the user runs themselves.
    NewChatCopy(String),
    NewChatContinue(String),
    NewChatRetry,
    /// The trash on a saved conversation of the Continue list: asks first.
    NewChatDelete(String),
    NewChatDeleteConfirm,
    NewChatDeleteCancel,
    /// The extra-folder row's text, added to the chat's folders.
    NewChatAddFolder(String),
    NewChatRemoveFolder(usize),
    NewChatToggleServer(String),
    NewChatServerForm(bool),
    NewChatSaveServer {
        name: String,
        url: String,
        headers: String,
    },
    NewChatDeleteServer(String),
    /// Esc with the chat in front: the topmost overlay closes.
    Escape,
    // From the driver.
    ExecDone {
        tag: ExecTag,
        result: Result<String, ConnectError>,
    },
    Dialed {
        name: String,
        generation: u64,
        result: Result<(), String>,
    },
    Data {
        name: String,
        generation: u64,
        bytes: Vec<u8>,
    },
    Closed {
        name: String,
        generation: u64,
    },
    WriteFailed {
        name: String,
        generation: u64,
        tag: WriteTag,
    },
    Written {
        name: String,
        generation: u64,
        tag: WriteTag,
    },
    Encoded {
        name: String,
        key: String,
        result: Result<(ImageAttachment, Arc<Pixels>), String>,
    },
    Thumb {
        id: String,
        pixels: Option<Arc<Pixels>>,
    },
}

/// What the chats ask of the terminal model around them.
#[derive(Debug, Default)]
pub struct Out {
    pub jobs: Vec<ChatJob>,
    pub open_url: Option<String>,
    pub clipboard: Option<String>,
    /// The system picker for files, on behalf of this chat.
    pub pick_files: Option<String>,
    /// The chat left the front: the terminal's own tab comes back.
    pub show_terminal: bool,
    pub toasts: Vec<(String, String, String)>,
    /// Options the user changed and the agent confirmed: `(agent key, option id, value)`.
    pub remembered: Vec<(String, String, String)>,
    /// The options a settled session offers, per agent key, for the New chat dialog's menus.
    pub options_seen: Vec<(String, Vec<ConfigOption>)>,
    /// The agent a chat was just started with: the next dialog opens on it.
    pub picked_agent: Option<String>,
    /// Whether the host manages agent versions, when that answer changed.
    pub managed_support: Option<bool>,
    /// An update notice dismissed: `(kind, agent key, version)`.
    pub update_dismissed: Option<(Kind, String, String)>,
}

/// Chats kept connected while another chat or the terminal is in front. Each one holds an ACP
/// stream on the terminal connection, so the host's session budget has to cover them too.
pub const LIVE_CHATS: usize = 4;

pub struct Chats {
    files: Option<ChatFiles>,
    mcp: Option<McpLibrary>,
    actions: Option<String>,
    rename: Option<String>,
    branch_dialog: Option<organization::BranchDialog>,
    pending_branch: Option<(String, organization::BranchDialog)>,
    archived: bool,
    collapsed_projects: HashSet<String>,
    /// The host's saved projects, shown even with no chat in them.
    projects: Vec<String>,
    projects_asked: Option<Duration>,
    plan_usage: tether_core::acp::organization::PlanUsage,
    usage_asked: Option<Duration>,
    usage_loading: bool,
    pub(super) usage_visible: bool,
    organization_error: String,
    defaults: ChatDefaults,
    options_cache: OptionsCache,
    managed: ManagedState,
    /// The host as the options cache and the chat files name it (`host:port`).
    scope: String,
    last_agent: String,
    /// The host as messages name it.
    host: String,
    /// The machine's own name, for the header's "folder on host".
    pub(super) label: String,
    /// The SSH user, so a project folder opens New chat as `~/…`.
    pub(super) user: String,
    listed: Vec<ChatSummary>,
    /// Chats started here that the host has not listed yet.
    provisional: Vec<ChatSummary>,
    status_supported: bool,
    polled_at: Option<Duration>,
    polling: bool,
    sessions: HashMap<String, Session>,
    /// The chats kept connected, least recently shown first. Past `LIVE_CHATS` the first hangs up.
    live_order: Vec<String>,
    active: Option<String>,
    new_chat: Option<NewChat>,
    /// Asked of the host the first time a chat opens; empty until then, and then Tether's own.
    verbs: Vec<String>,
    verbs_asked: bool,
    delete_prompt: Option<String>,
    controls_open: bool,
    bypass: Option<(String, String)>,
    diff_counts: tether_core::acp::turns::DiffCounts,
    review: bool,
    /// The Workflow call whose run the sheet shows.
    workflow_open: Option<String>,
    /// The launch call of the subagent whose chat replaces the transcript.
    subagent_open: Option<String>,
    workflow_redrawn: Duration,
    viewer: Option<String>,
    thumbs: HashMap<String, Arc<Pixels>>,
    thumbs_asked: HashSet<String>,
    follow_seq: u64,
    focus_seq: u64,
    draft_seq: u64,
    folder_copied_at: Option<Duration>,
    waiting_seen: HashSet<String>,
    /// The first listing after a connect only learns what is already waiting: nothing toasts.
    baseline: bool,
    new_chat_when_ready: bool,
    dirty: bool,
    shown_at: Option<Duration>,
    last_screen: Option<ChatScreen>,
    connected: bool,
    focused: bool,
}

impl Chats {
    pub fn set_mcp(&mut self, library: McpLibrary) {
        self.mcp = Some(library);
    }

    pub fn set_defaults(&mut self, defaults: ChatDefaults) {
        self.defaults = defaults;
    }

    pub fn set_options_cache(&mut self, cache: OptionsCache, scope: &str, last_agent: &str) {
        self.options_cache = cache;
        self.scope = scope.to_string();
        self.last_agent = last_agent.to_string();
    }

    pub fn set_managed(&mut self, state: ManagedState) {
        self.managed = state;
    }

    /// The host manages agent versions: Claude and Codex chats spawn `tether acp agent …`.
    pub fn managed_host(&self) -> bool {
        self.managed.supported(&self.scope) == Some(true)
    }

    pub fn remember(&mut self, agent: &str, id: &str, value: &str) {
        self.defaults.remember(agent, id, value);
    }

    /// Keeps the model's copy of the cache current; true when the list changed and is to be saved.
    pub fn cache_options(&mut self, agent: &str, options: &[ConfigOption]) -> bool {
        self.options_cache.store(&self.scope, agent, options)
    }

    pub fn scope(&self) -> &str {
        &self.scope
    }

    fn draft_for(&self, agent: &AgentProfile) -> OptionsDraft {
        OptionsDraft::new(
            agent,
            &self.defaults,
            self.options_cache.get(&self.scope, agent.key),
        )
    }

    /// Agents of chats this device started.
    fn local_agents(&self, names: &[String]) -> HashMap<String, String> {
        self.files
            .as_ref()
            .map(|f| f.agents(names))
            .unwrap_or_default()
    }

    fn agent_of(&self, chat: &ChatSummary) -> Option<&'static AgentProfile> {
        let local = self.files.as_ref().and_then(|f| f.agent(&chat.name));
        agent::resolve(local.as_deref(), &chat.spawn)
    }

    pub fn new(files: Option<ChatFiles>, host: &str) -> Self {
        Self {
            files,
            mcp: None,
            actions: None,
            rename: None,
            branch_dialog: None,
            pending_branch: None,
            archived: false,
            collapsed_projects: HashSet::new(),
            projects: Vec::new(),
            projects_asked: None,
            plan_usage: Default::default(),
            usage_asked: None,
            usage_loading: false,
            usage_visible: true,
            organization_error: String::new(),
            defaults: ChatDefaults::default(),
            options_cache: OptionsCache::default(),
            managed: ManagedState::default(),
            scope: host.to_string(),
            last_agent: String::new(),
            host: host.to_string(),
            label: host.to_string(),
            user: String::new(),
            listed: Vec::new(),
            provisional: Vec::new(),
            status_supported: true,
            polled_at: None,
            polling: false,
            sessions: HashMap::new(),
            live_order: Vec::new(),
            active: None,
            new_chat: None,
            verbs: Vec::new(),
            verbs_asked: false,
            delete_prompt: None,
            controls_open: false,
            bypass: None,
            diff_counts: Default::default(),
            review: false,
            workflow_open: None,
            subagent_open: None,
            workflow_redrawn: Duration::ZERO,
            viewer: None,
            thumbs: HashMap::new(),
            thumbs_asked: HashSet::new(),
            follow_seq: 0,
            focus_seq: 0,
            draft_seq: 0,
            folder_copied_at: None,
            waiting_seen: HashSet::new(),
            baseline: true,
            new_chat_when_ready: false,
            dirty: false,
            shown_at: None,
            last_screen: None,
            connected: false,
            focused: true,
        }
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn draft_of(&self, name: &str) -> Option<(String, usize)> {
        self.sessions.get(name).map(|s| (s.draft.clone(), s.cursor))
    }

    /// The active chat's folder, when the host reported an absolute one.
    pub fn active_cwd(&self) -> Option<&str> {
        let active = self.active.as_deref()?;
        self.ordered()
            .into_iter()
            .find(|c| c.name == active)
            .map(|c| c.cwd.as_str())
            .filter(|cwd| cwd.starts_with('/'))
    }

    pub fn is_chat(&self, name: &str) -> bool {
        self.tab_names().iter().any(|n| n == name)
    }

    pub fn tab_names(&self) -> Vec<String> {
        self.ordered()
            .into_iter()
            .filter(|c| {
                !c.organization.archived
                    || self.active.as_deref() == Some(c.name.as_str())
                    || c.turn == host::HostTurn::Waiting
            })
            .map(|c| c.name.clone())
            .collect()
    }

    /// Oldest left, like the session tabs; chats started here sit at the end until listed.
    fn ordered(&self) -> Vec<&ChatSummary> {
        let mut chats: Vec<&ChatSummary> = self.listed.iter().collect();
        chats.sort_by_key(|c| c.created);
        for p in &self.provisional {
            if !chats.iter().any(|c| c.name == p.name) {
                chats.push(p);
            }
        }
        chats
    }

    pub fn on_connected(&mut self, now: Duration, out: &mut Out) {
        self.connected = true;
        self.baseline = true;
        // The first read waits for the next tick, behind the session list.
        self.polled_at = None;
        if let Some(name) = self.active.clone() {
            self.with_session(&name, now, out, |s, ctx| s.reconnect_if_lost(ctx));
        }
    }

    pub fn on_dropped(&mut self, now: Duration, out: &mut Out) {
        self.connected = false;
        self.polling = false;
        self.usage_loading = false;
        // A dropped connection never answers the organize exec; keep the dialog for a retry.
        if let Some((name, _)) = self.pending_branch.take() {
            if let Some(files) = &self.files {
                files.clear(&name);
            }
            self.organization_error = "Connection lost before the branch was created.".into();
        }
        let names: Vec<String> = self.sessions.keys().cloned().collect();
        for name in names {
            self.with_session(&name, now, out, |s, ctx| s.background(ctx));
        }
        // Only the chat in front redials.
        self.live_order = self.active.iter().cloned().collect();
    }

    pub fn on_focus(&mut self, focused: bool, now: Duration, out: &mut Out) {
        self.focused = focused;
        if focused && let Some(name) = self.active.clone() {
            self.with_session(&name, now, out, |s, ctx| s.reconnect_if_lost(ctx));
        }
    }

    pub fn on_tick(&mut self, now: Duration, out: &mut Out) {
        self.poll_usage(now, out);
        let every = if self.has_chats() {
            POLL_WITH_CHATS
        } else {
            POLL_WITHOUT
        };
        if self
            .polled_at
            .is_none_or(|t| now.saturating_sub(t) >= every)
        {
            self.poll(now, out);
        }
        if self
            .folder_copied_at
            .is_some_and(|t| now.saturating_sub(t) >= FOLDER_COPIED_FOR)
        {
            self.folder_copied_at = None;
            self.dirty = true;
        }
        let names: Vec<String> = self.sessions.keys().cloned().collect();
        for name in names {
            self.with_session(&name, now, out, |s, ctx| s.tick(ctx));
        }
        // Elapsed times and "no activity" read from the clock: redraw each second while the sheet
        // is open on a run that is still going (an ended run's clock is fixed), and every half
        // minute while a strip shows.
        let sheet_clock = self.workflow_open.as_ref().is_some_and(|id| {
            self.active_session()
                .and_then(|s| s.workflows.run_for_call(id))
                .is_some_and(workflows::Run::is_running)
        });
        let every = if sheet_clock {
            Some(Duration::from_secs(1))
        } else if self
            .active_session()
            .is_some_and(|s| !s.running_workflows().is_empty())
        {
            Some(Duration::from_secs(30))
        } else {
            None
        };
        if let Some(every) = every
            && now.saturating_sub(self.workflow_redrawn) >= every
        {
            self.workflow_redrawn = now;
            self.dirty = true;
        }
        if let Some(nc) = self.new_chat.as_mut() {
            while let Some(job) = nc.tick(now) {
                out.jobs.push(job);
                self.dirty = true;
            }
        }
    }

    fn has_chats(&self) -> bool {
        !self.listed.is_empty() || !self.provisional.is_empty()
    }

    fn poll(&mut self, now: Duration, out: &mut Out) {
        if !self.connected || self.polling {
            return;
        }
        self.polling = true;
        self.polled_at = Some(now);
        let (tag, command) = if self.status_supported {
            (ExecTag::Status, format!("{} || true", host::STATUS))
        } else {
            (ExecTag::List, format!("{} 2>/dev/null || true", host::LIST))
        };
        out.jobs.push(ChatJob::Exec { tag, command });
        self.poll_projects(now, out);
    }

    fn on_listing(&mut self, chats: Vec<ChatSummary>, now: Duration, out: &mut Out) {
        for chat in &chats {
            let waiting = chat.is_running
                && chat.has_status
                && chat.turn == tether_core::acp::host::HostTurn::Waiting;
            if waiting && self.waiting_seen.insert(chat.name.clone()) {
                let looking = self.focused && self.active.as_deref() == Some(chat.name.as_str());
                if !looking && !self.baseline {
                    let title = self.title_of(chat);
                    out.toasts.push((
                        chat.name.clone(),
                        title,
                        "The agent needs your answer.".to_string(),
                    ));
                }
            } else if !waiting {
                self.waiting_seen.remove(&chat.name);
            }
        }
        self.baseline = false;
        self.provisional
            .retain(|p| !chats.iter().any(|c| c.name == p.name));
        let gone: Vec<String> = self
            .listed
            .iter()
            .filter(|c| !chats.iter().any(|n| n.name == c.name))
            .map(|c| c.name.clone())
            .filter(|n| !self.provisional.iter().any(|p| &p.name == n))
            .collect();
        self.listed = chats;
        let listed = self.listed.clone();
        for chat in &listed {
            let agent = self.agent_of(chat);
            if let Some(s) = self.sessions.get_mut(&chat.name) {
                s.set_agent(agent);
            }
        }
        for name in gone {
            // Killed from another client: its tab goes, as a session's does.
            if self.active.as_deref() == Some(name.as_str()) {
                self.leave_active(now, out);
            }
            if let Some(mut s) = self.sessions.remove(&name) {
                s.leave(&mut self.ctx(now, out));
            }
            self.live_order.retain(|n| n != &name);
        }
        self.dirty = true;
    }

    fn title_of(&self, chat: &ChatSummary) -> String {
        let titles = self.stored_titles(std::slice::from_ref(&chat.name));
        host::drawer_rows(std::slice::from_ref(chat), &titles, &HashMap::new())
            .first()
            .map(|r| r.title.clone())
            .unwrap_or_else(|| chat.name.clone())
    }

    fn stored_titles(&self, names: &[String]) -> HashMap<String, String> {
        self.files
            .as_ref()
            .map(|f| f.titles(names))
            .unwrap_or_default()
    }

    /// Opens a chat tab: a chat kept in the background is already connected and only takes the
    /// front; another one opens from its journal.
    pub fn select(&mut self, name: &str, now: Duration, out: &mut Out) {
        if self.active.as_deref() == Some(name) {
            return;
        }
        if !self.verbs_asked {
            self.verbs_asked = true;
            out.jobs.push(ChatJob::Exec {
                tag: ExecTag::Verbs,
                command: tether_core::acp::verbs::command(),
            });
        }
        if let Some(previous) = self.active.take() {
            self.with_session(&previous, now, out, |s, _ctx| s.deactivate());
        }
        let Some(chat) = self.ordered().into_iter().find(|c| c.name == name).cloned() else {
            return;
        };
        if !self.sessions.contains_key(name) {
            let journal = self
                .files
                .as_ref()
                .map(|f| f.journal(name))
                .unwrap_or_default();
            let mode = host::open_mode(&journal, chat.multi_client);
            let session = Session::new(
                name,
                &chat.cwd,
                mode,
                chat.multi_client,
                None,
                self.files.as_ref(),
            )
            .with_agent(self.agent_of(&chat))
            .with_replay_end_header(chat.replay_end);
            self.sessions.insert(name.to_string(), session);
        }
        self.active = Some(name.to_string());
        self.keep_live(name, now, out);
        self.controls_open = false;
        self.review = false;
        self.workflow_open = None;
        self.subagent_open = None;
        // A bypass confirmation belongs to the chat it was raised in.
        self.bypass = None;
        self.follow_seq += 1;
        self.focus_seq += 1;
        self.draft_seq += 1;
        self.with_session(name, now, out, |s, ctx| {
            s.activate();
            s.connect(ctx)
        });
        self.dirty = true;
    }

    /// Chats stay connected while out of front; past the cap the least recently shown hangs up so
    /// the connection budget stays bounded.
    fn keep_live(&mut self, name: &str, now: Duration, out: &mut Out) {
        self.live_order.retain(|n| n != name);
        self.live_order.push(name.to_string());
        while self.live_order.len() > LIVE_CHATS {
            let Some(victim) = self
                .live_order
                .iter()
                .find(|n| self.active.as_deref() != Some(n.as_str()))
                .cloned()
            else {
                break;
            };
            self.live_order.retain(|n| n != &victim);
            self.with_session(&victim, now, out, |s, ctx| s.background(ctx));
        }
    }

    /// Chats kept connected behind the front, which the terminal's own attach budget covers.
    pub fn live_count(&self) -> usize {
        self.live_order
            .iter()
            .filter(|n| self.sessions.contains_key(*n))
            .count()
    }

    /// A route from the new-chat dialog: the chat starts and takes the front.
    #[allow(clippy::too_many_arguments)]
    fn open_route(
        &mut self,
        name: String,
        cwd: String,
        load: Option<String>,
        multi: bool,
        replay_end: bool,
        agent: &'static AgentProfile,
        start: StartOptions,
        setup: tether_core::acp::journal::Journal,
        now: Duration,
        out: &mut Out,
    ) {
        if let Some(files) = &self.files
            && let Err(e) = files.set_agent(&name, agent.key)
        {
            tracing::warn!("chat agent not saved: {e}");
        }
        if setup != tether_core::acp::journal::Journal::default()
            && let Some(files) = &self.files
            && let Err(e) = files.save_journal(&name, &setup)
        {
            tracing::warn!("chat setup not saved: {e}");
        }
        self.last_agent = agent.key.to_string();
        out.picked_agent = Some(agent.key.to_string());
        let created = self.ordered().iter().map(|c| c.created).max().unwrap_or(0) + 1;
        self.provisional.push(ChatSummary {
            name: name.clone(),
            is_running: true,
            log_bytes: 0,
            cwd: cwd.clone(),
            created,
            spawn: agent.spawn_for(self.managed_host()).to_string(),
            turn: host::HostTurn::Idle,
            host_title: None,
            has_status: false,
            multi_client: multi,
            replay_end,
            tasks: 0,
            organization: Default::default(),
        });
        let session = Session::new(
            &name,
            &cwd,
            host::OpenMode::Resume,
            multi,
            load,
            self.files.as_ref(),
        )
        .with_agent(Some(agent))
        .with_replay_end_header(replay_end)
        .with_start(start);
        self.sessions.insert(name.clone(), session);
        self.select(&name, now, out);
    }

    /// `active` is the agent key of the chat in front; the other two agents get a tab each.
    #[cfg(debug_assertions)]
    fn dev_sample(&mut self, active: &str, now: Duration) {
        let front = agent::by_key(active).unwrap_or(&CLAUDE);
        let mut sample = Session::new(
            "sample",
            "/srv/app",
            host::OpenMode::Resume,
            false,
            None,
            None,
        )
        .with_agent(Some(front));
        // `TETHER_DEV_CHAT_WORKFLOW` (`running` or `ended`) adds a Workflow run to the sample,
        // and `TETHER_DEV_CHAT_WORKFLOW_OPEN` opens its sheet.
        let workflow = crate::app::dev_env("TETHER_DEV_CHAT_WORKFLOW");
        let mut state = devsample::state(workflow.is_some());
        if let Some(kind) = crate::app::dev_env("TETHER_DEV_CHAT_ASK") {
            devsample::ask(&mut state, &kind);
        }
        // `TETHER_DEV_CHAT_SUBAGENT` (`strip`, or `open` to show the first one's chat) leaves two
        // subagents working on the sample.
        let subagent = crate::app::dev_env("TETHER_DEV_CHAT_SUBAGENT");
        if subagent.is_some() {
            devsample::subagent(&mut state);
        }
        if subagent.as_deref() == Some("open") {
            self.subagent_open = Some(devsample::SUBAGENT_CALL.into());
        }
        if let Some(files) = &self.files {
            for item in &mut state.items {
                if let tether_core::acp::reducer::ItemKind::Card(card) = &mut item.kind {
                    if card.kind == "image" {
                        use tether_core::acp::images::ImageSink;
                        let data = devsample::card_image();
                        if let Some(prepared) =
                            tether_core::acp::images::prepare_data(&data, Some("image/png"))
                        {
                            files.images("sample").write(&prepared.data, &prepared.r);
                            card.image = Some(prepared.r);
                        }
                    } else if card.kind == "docker" {
                        sample.expanded.insert(format!("card:{}:a123", card.id));
                    }
                }
            }
        }
        sample.dev_state(state, now);
        if crate::app::dev_env("TETHER_DEV_CHAT_ENDED").is_some() {
            sample.dev_ended();
        }
        if let Some(kind) = &workflow {
            let wall = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            sample
                .workflows
                .set_runs(devsample::workflow_runs(kind, wall));
            if crate::app::dev_env("TETHER_DEV_CHAT_WORKFLOW_OPEN").is_some() {
                self.workflow_open = Some(devsample::WORKFLOW_CALL.into());
            }
        }
        self.sessions.insert("sample".into(), sample);
        let rows = [
            ("sample", "/srv/app", front, "Release the new build"),
            ("other", "/srv/docs", &agent::CODEX, "Fix the pack cleanup"),
            ("third", "/srv/site", &agent::OPENCODE, "Tidy the README"),
        ];
        for (i, (name, cwd, agent, title)) in rows.into_iter().enumerate() {
            let mut chat = ChatSummary::new(name, cwd);
            chat.has_status = true;
            chat.spawn = agent.spawn.to_string();
            chat.host_title = Some(title.to_string());
            chat.created = i as i64;
            if name == "other" {
                chat.tasks = 2;
            }
            if name == "third" {
                chat.turn = host::HostTurn::Waiting;
            }
            self.provisional.push(chat);
        }
        if crate::app::dev_env("TETHER_DEV_CHAT_ORGANIZATION").is_some() {
            self.projects = vec!["/srv/notes".into(), "/srv/old/site".into()];
            let wall = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            use tether_core::acp::organization::{ProviderUsage, UsageWindow};
            self.plan_usage.claude = ProviderUsage {
                five_hour: Some(UsageWindow {
                    used_percent: 42.0,
                    resets_at: wall + 8280,
                }),
                weekly: Some(UsageWindow {
                    used_percent: 68.0,
                    resets_at: wall + 273600,
                }),
                updated_at: wall,
                stale: false,
                error: None,
                ..Default::default()
            };
            self.plan_usage.codex = ProviderUsage {
                five_hour: Some(UsageWindow {
                    used_percent: 24.0,
                    resets_at: wall + 14760,
                }),
                weekly: Some(UsageWindow {
                    used_percent: 83.0,
                    resets_at: wall + 115200,
                }),
                updated_at: wall,
                stale: false,
                error: None,
                ..Default::default()
            };
            self.plan_usage.opencode = ProviderUsage {
                active: Some(true),
                five_hour: Some(UsageWindow {
                    used_percent: 28.0,
                    resets_at: wall + 13320,
                }),
                weekly: Some(UsageWindow {
                    used_percent: 46.0,
                    resets_at: wall + 378000,
                }),
                monthly: Some(UsageWindow {
                    used_percent: 63.0,
                    resets_at: wall + 1036800,
                }),
                updated_at: wall,
                ..Default::default()
            };
            if let Some(c) = self.provisional.iter_mut().find(|c| c.name == "sample") {
                c.organization.pinned = true;
            }
            let mut archived = ChatSummary::new("archived", "/srv/app");
            archived.host_title = Some("Previous release review".into());
            archived.organization.archived = true;
            self.provisional.push(archived);
        }
        // opencode has no chat on this host yet: its dialog shows the first-time note.
        for a in [&agent::CLAUDE, &agent::CODEX] {
            self.options_cache
                .store(&self.scope, a.key, &devsample::options(a.key));
        }
        self.active = Some("sample".into());
        if crate::app::dev_env("TETHER_DEV_CHAT_BRANCH").is_some()
            && let Some(id) = self
                .active_session()
                .and_then(|s| {
                    s.state().items.iter().find(|i| {
                        matches!(i.kind, tether_core::acp::reducer::ItemKind::User { .. })
                    })
                })
                .map(|i| i.id)
        {
            self.handle_organization(
                &ChatMsg::Branch(format!("item:{id}")),
                now,
                &mut Out::default(),
            );
        }
        self.follow_seq += 1;
        self.focus_seq += 1;
    }

    pub fn take_new_chat_when_ready(&mut self) -> bool {
        std::mem::take(&mut self.new_chat_when_ready)
    }

    /// `folder` is where the dialog starts: the active session's directory when it has one.
    pub fn open_new_chat(&mut self, mode: u8, folder: String, now: Duration, out: &mut Out) {
        self.dirty = true;
        let agent = agent::by_key(&self.last_agent).unwrap_or(&CLAUDE);
        let mut nc = NewChat::open(mode, folder, agent, self.draft_for(agent));
        nc.saved_servers = self.mcp.as_ref().map(McpLibrary::list).unwrap_or_default();
        nc.set_managed(&self.scope, self.managed.clone());
        self.new_chat = Some(nc);
        #[cfg(debug_assertions)]
        if crate::app::dev_env("TETHER_DEV_CHAT_SAMPLE").is_some()
            && let Some(kind) = crate::app::dev_env("TETHER_DEV_CHAT_UPDATE")
            && let Some(nc) = self.new_chat.as_mut()
        {
            nc.preview_update(&kind);
        }
        #[cfg(debug_assertions)]
        if crate::app::dev_env("TETHER_DEV_CHAT_SAMPLE").is_some()
            && let Some(state) = crate::app::dev_env("TETHER_DEV_CHAT_FOLDER_STATE")
            && let Some(nc) = self.new_chat.as_mut()
        {
            nc.preview_folder(&state);
        }
        #[cfg(debug_assertions)]
        if crate::app::dev_env("TETHER_DEV_CHAT_SAMPLE").is_some()
            && let Some(kind) = crate::app::dev_env("TETHER_DEV_CHAT_NC")
            && let Some(nc) = self.new_chat.as_mut()
        {
            nc.preview_folder("ready");
            nc.preview_setup(&kind);
            return;
        }
        out.jobs.push(newchat::probe_job());
        if let Some(nc) = self.new_chat.as_mut() {
            out.jobs.push(nc.versions_job());
        }
        if let Some(job) = self.new_chat.as_mut().and_then(|n| n.reload(now)) {
            out.jobs.push(job);
        }
    }

    pub fn leave_active(&mut self, now: Duration, out: &mut Out) {
        if let Some(name) = self.active.take() {
            // The chat keeps its stream behind the terminal: coming back is a redraw.
            self.with_session(&name, now, out, |s, _ctx| s.deactivate());
            out.show_terminal = true;
        }
        self.controls_open = false;
        self.review = false;
        self.workflow_open = None;
        self.subagent_open = None;
        // A bypass confirmation belongs to the chat it was raised in.
        self.bypass = None;
        self.viewer = None;
        self.dirty = true;
    }

    pub fn handle(&mut self, msg: ChatMsg, now: Duration, out: &mut Out) {
        self.dirty = true;
        if self.handle_organization(&msg, now, out) {
            return;
        }
        match msg {
            #[cfg(debug_assertions)]
            ChatMsg::DevSample(agent) => self.dev_sample(&agent, now),
            ChatMsg::Select(name) => self.select(&name, now, out),
            ChatMsg::Delete(name) => self.delete_prompt = Some(name),
            ChatMsg::NewChatWhenReady => self.new_chat_when_ready = true,
            ChatMsg::DeleteCancelled => {
                self.delete_prompt = None;
                self.focus_seq += 1;
            }
            ChatMsg::DeleteConfirmed => self.delete_confirmed(now, out),
            ChatMsg::NewChat(mode) => self.open_new_chat(mode, "~".into(), now, out),
            ChatMsg::NewChatCancel => {
                self.new_chat = None;
                self.focus_seq += 1;
            }
            ChatMsg::NewChatMode(mode) => {
                if let Some(job) = self.new_chat.as_mut().and_then(|n| n.set_mode(mode, now)) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatFolder(text) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.set_folder(text, now);
                }
            }
            ChatMsg::NewChatBrowse => {
                if let Some(job) = self.new_chat.as_mut().and_then(|nc| nc.browse(now)) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatBack => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.back();
                }
            }
            ChatMsg::NewChatChoose => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.choose_folder(now);
                }
            }
            ChatMsg::NewChatNavigate(path) => {
                if let Some(job) = self.new_chat.as_mut().and_then(|nc| nc.navigate(path)) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatFilter(filter) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.filter = filter;
                }
            }
            ChatMsg::NewChatName(name) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.set_new_name(name);
                }
            }
            ChatMsg::NewChatCreateChild => {
                if let Some(job) = self.new_chat.as_mut().and_then(|nc| nc.create_child()) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatCreateFolder => {
                if let Some(job) = self.new_chat.as_mut().and_then(|nc| nc.create_folder()) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatAgent(key) => {
                if let Some(agent) = agent::by_key(&key) {
                    let draft = self.draft_for(agent);
                    if let Some(job) = self
                        .new_chat
                        .as_mut()
                        .and_then(|n| n.set_agent(agent, draft, now))
                    {
                        out.jobs.push(job);
                    }
                }
            }
            ChatMsg::NewChatPick { id, value } => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.options.pick(&id, &value);
                }
            }
            ChatMsg::NewChatUpdate(kind) => {
                if let Some(job) = self.new_chat.as_mut().and_then(|n| n.start_update(kind)) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatDismissUpdate(kind) => {
                if let Some((kind, agent, version)) =
                    self.new_chat.as_mut().and_then(|n| n.dismiss_update(kind))
                {
                    self.managed.dismiss(&self.scope, kind, &agent, &version);
                    out.update_dismissed = Some((kind, agent, version));
                }
            }
            ChatMsg::NewChatCopy(text) => out.clipboard = Some(text),
            ChatMsg::NewChatReset => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.options.reset();
                }
            }
            ChatMsg::NewChatRetry => {
                if let Some(nc) = self.new_chat.as_mut() {
                    if !nc.folder_loading && nc.folder_info.as_ref().is_none_or(|f| !f.ready()) {
                        nc.recheck(now);
                    }
                    if let Some(job) = nc.reload(now) {
                        out.jobs.push(job);
                    }
                }
            }
            ChatMsg::NewChatStart => {
                if let Some(job) = self.new_chat.as_mut().and_then(|n| n.start(None)) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatDelete(id) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.ask_delete(id);
                }
            }
            ChatMsg::NewChatDeleteCancel => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.cancel_delete();
                }
            }
            ChatMsg::NewChatDeleteConfirm => {
                if let Some(job) = self.new_chat.as_mut().and_then(NewChat::confirm_delete) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::NewChatAddFolder(text) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.add_folder(&text);
                }
            }
            ChatMsg::NewChatRemoveFolder(i) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.remove_folder(i);
                }
            }
            ChatMsg::NewChatToggleServer(name) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.toggle_server(&name);
                }
            }
            ChatMsg::NewChatServerForm(open) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.set_adding_server(open);
                }
            }
            ChatMsg::NewChatSaveServer { name, url, headers } => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.save_server(&name, &url, &headers, self.mcp.as_ref());
                }
            }
            ChatMsg::NewChatDeleteServer(name) => {
                if let Some(nc) = self.new_chat.as_mut() {
                    nc.delete_server(&name, self.mcp.as_ref());
                }
            }
            ChatMsg::NewChatContinue(id) => {
                if let Some(job) = self.new_chat.as_mut().and_then(|n| n.start(Some(id))) {
                    out.jobs.push(job);
                }
            }
            ChatMsg::ExecDone {
                tag: ExecTag::Versions { request },
                result,
            } => {
                let Some(nc) = self.new_chat.as_mut() else {
                    return;
                };
                if let newchat::Next::Support(supported) =
                    nc.on_exec(request, newchat::Step::Versions, result, &self.host)
                {
                    self.managed.set_supported(&self.scope, supported);
                    out.managed_support = Some(supported);
                }
            }
            ChatMsg::ExecDone {
                tag: ExecTag::AgentProbe,
                result,
            } => {
                if let (Some(nc), Ok(output)) = (self.new_chat.as_mut(), result) {
                    nc.on_probe(&output, &self.host);
                }
            }
            ChatMsg::ExecDone {
                tag: ExecTag::NewChat { request, step },
                result,
            } => {
                let Some(nc) = self.new_chat.as_mut() else {
                    return;
                };
                match nc.on_exec(request, step, result, &self.host) {
                    newchat::Next::Nothing => {}
                    newchat::Next::Job(job) => out.jobs.push(job),
                    newchat::Next::Support(supported) => {
                        self.managed.set_supported(&self.scope, supported);
                        out.managed_support = Some(supported);
                    }
                    newchat::Next::Options(options) => {
                        // chat_out stores it in the model's own cache and saves it.
                        let agent = nc.agent;
                        let mut cache = self.options_cache.clone();
                        if cache.store(&self.scope, agent.key, &options) {
                            out.options_seen.push((agent.key.to_string(), options));
                        }
                        nc.options.refresh(
                            agent,
                            &self.defaults,
                            cache.get(&self.scope, agent.key),
                        );
                    }
                    newchat::Next::Open {
                        cwd,
                        load,
                        multi,
                        replay_end,
                        agent,
                        start,
                        dirs,
                        mcp,
                    } => {
                        self.new_chat = None;
                        let name = host::new_chat_name();
                        let setup = tether_core::acp::journal::Journal {
                            additional_directories: dirs,
                            mcp_servers: mcp,
                            ..Default::default()
                        };
                        self.open_route(
                            name, cwd, load, multi, replay_end, agent, start, setup, now, out,
                        );
                    }
                }
            }
            ChatMsg::ExecDone {
                tag: ExecTag::Verbs,
                result,
            } => {
                self.verbs = tether_core::acp::verbs::parse(&result.unwrap_or_default());
                self.dirty = true;
            }
            ChatMsg::ExecDone {
                tag: ExecTag::Status,
                result,
            } => {
                self.polling = false;
                if let Ok(output) = result {
                    let listing = host::parse_status(&output);
                    if listing.unsupported {
                        self.status_supported = false;
                        self.polled_at = None;
                        self.poll(now, out);
                    } else {
                        self.on_listing(listing.chats, now, out);
                    }
                }
            }
            ChatMsg::ExecDone {
                tag: ExecTag::List,
                result,
            } => {
                self.polling = false;
                if let Ok(output) = result {
                    self.on_listing(host::parse_listing(&output).chats, now, out);
                }
            }
            ChatMsg::ExecDone {
                tag: ExecTag::Kill { .. },
                ..
            } => {
                self.polled_at = None;
                self.poll(now, out);
            }
            ChatMsg::Escape => self.escape(now, out),
            ChatMsg::Controls => {
                self.controls_open = !self.controls_open;
            }
            ChatMsg::ControlsClose => {
                self.controls_open = false;
                self.bypass = None;
                self.focus_seq += 1;
            }
            ChatMsg::ControlsChoose { id, value } => {
                let bypass = id == "mode" && value == "bypassPermissions";
                let current = self
                    .active_session()
                    .and_then(|s| s.state().option(&id).map(|o| o.current_value == value));
                if bypass && current == Some(false) {
                    self.bypass = Some((id, value));
                } else if let Some(name) = self.active.clone() {
                    self.with_session(&name, now, out, |s, ctx| s.set_option(&id, &value, ctx));
                }
            }
            ChatMsg::BypassConfirmed => {
                if let (Some((id, value)), Some(name)) = (self.bypass.take(), self.active.clone()) {
                    self.with_session(&name, now, out, |s, ctx| s.set_option(&id, &value, ctx));
                }
            }
            ChatMsg::BypassCancelled => {
                self.bypass = None;
                self.focus_seq += 1;
            }
            ChatMsg::ControlsCommand(text) => {
                if let Some(name) = self.active.clone() {
                    let sent = self
                        .with_session(&name, now, out, |s, ctx| s.send_text(&text, ctx))
                        .unwrap_or(false);
                    if sent {
                        self.controls_open = false;
                        self.follow_seq += 1;
                    }
                }
            }
            // Only the links the grid would open: http, https and mailto.
            ChatMsg::OpenLink(url) => {
                if tether_core::links::is_openable(&url) {
                    out.open_url = Some(url);
                }
            }
            ChatMsg::OpenSubagent(key) => {
                let call = self
                    .active_session()
                    .and_then(|s| rows::launch_call(s.state(), &key));
                if call.is_some() {
                    self.subagent_open = call;
                    self.follow_seq += 1;
                    self.focus_seq += 1;
                }
            }
            ChatMsg::CloseSubagent => {
                self.subagent_open = None;
                self.follow_seq += 1;
                self.focus_seq += 1;
            }
            ChatMsg::OpenWorkflow(call_id) => self.workflow_open = Some(call_id),
            ChatMsg::CloseWorkflow => {
                self.workflow_open = None;
                self.focus_seq += 1;
            }
            // A Workflow row the host lists opens the run's sheet instead of unfolding.
            ChatMsg::Toggle(key) | ChatMsg::OpenTool(key)
                if self
                    .active_session()
                    .and_then(|s| s.workflow_call_for_key(&key))
                    .is_some() =>
            {
                self.workflow_open = self
                    .active_session()
                    .and_then(|s| s.workflow_call_for_key(&key));
            }
            ChatMsg::Review => self.review = true,
            ChatMsg::CloseReview => {
                self.review = false;
                self.focus_seq += 1;
            }
            ChatMsg::OpenImage(id) => self.viewer = Some(id),
            ChatMsg::CloseViewer => {
                self.viewer = None;
                self.focus_seq += 1;
            }
            ChatMsg::CopyFolder => {
                if let Some(s) = self.active_session() {
                    out.clipboard = Some(s.cwd.clone());
                    self.folder_copied_at = Some(now);
                }
            }
            ChatMsg::Thumb { id, pixels } => {
                if let Some(p) = pixels {
                    self.thumbs.insert(id, p);
                }
            }
            ChatMsg::Send => {
                if let Some(name) = self.active.clone() {
                    let sent = self
                        .with_session(&name, now, out, |s, ctx| s.send_draft(ctx))
                        .unwrap_or(false);
                    if sent {
                        self.follow_seq += 1;
                        self.draft_seq += 1;
                    }
                }
            }
            ChatMsg::AttachRequested => out.pick_files = self.active.clone(),
            ChatMsg::AttachFiles(paths) => {
                if let Some(name) = self.active.clone() {
                    self.with_session(&name, now, out, |s, ctx| {
                        for p in paths {
                            s.attach(ImageSource::File(p), ctx);
                        }
                    });
                }
            }
            ChatMsg::InsertText { name, text } => {
                let inserted = self
                    .with_session(&name, now, out, |s, _| s.insert_text(&text))
                    .unwrap_or(false);
                if inserted && self.active.as_deref() == Some(name.as_str()) {
                    self.draft_seq += 1;
                }
            }
            ChatMsg::AttachBytes(bytes) => {
                if let Some(name) = self.active.clone() {
                    self.with_session(&name, now, out, |s, ctx| {
                        s.attach(ImageSource::Bytes(bytes), ctx)
                    });
                }
            }
            ChatMsg::PalettePick(i) => {
                if let Some(name) = self.active.clone() {
                    let picked = self
                        .with_session(&name, now, out, |s, ctx| s.palette_pick(i, ctx))
                        .unwrap_or(false);
                    if picked {
                        self.draft_seq += 1;
                    }
                }
            }
            // Per-chat messages from the driver name their chat.
            ChatMsg::Dialed {
                name,
                generation,
                result,
            } => {
                self.with_session(&name, now, out, |s, ctx| {
                    s.on_dialed(generation, result, ctx)
                });
            }
            ChatMsg::Data {
                name,
                generation,
                bytes,
            } => {
                self.with_session(&name, now, out, |s, ctx| s.on_data(generation, &bytes, ctx));
                // Streaming output redraws at the frame rate, not per chunk.
                self.dirty = self.shown_at.is_none_or(|t| now.saturating_sub(t) >= FRAME);
            }
            ChatMsg::Closed { name, generation } => {
                self.with_session(&name, now, out, |s, ctx| s.on_closed(generation, ctx));
            }
            ChatMsg::WriteFailed {
                name,
                generation,
                tag,
            } => {
                self.with_session(&name, now, out, |s, ctx| {
                    s.on_write_failed(generation, tag, ctx)
                });
            }
            ChatMsg::Written {
                name,
                generation,
                tag,
            } => {
                self.with_session(&name, now, out, |s, ctx| s.on_written(generation, tag, ctx));
            }
            ChatMsg::Encoded { name, key, result } => {
                self.with_session(&name, now, out, |s, _| s.on_encoded(&key, result));
            }
            ChatMsg::ExecDone {
                tag:
                    ExecTag::Inspect {
                        name,
                        generation,
                        why,
                    },
                result,
            } => {
                self.with_session(&name, now, out, |s, ctx| {
                    s.on_inspect(generation, why, result.ok(), ctx)
                });
            }
            ChatMsg::ExecDone {
                tag:
                    ExecTag::Answers {
                        name,
                        generation,
                        why,
                    },
                result,
            } => {
                self.with_session(&name, now, out, |s, ctx| {
                    s.on_answers(generation, why, result.ok(), ctx)
                });
            }
            ChatMsg::ExecDone {
                tag: ExecTag::Files { name },
                result,
            } => {
                self.with_session(&name, now, out, |s, ctx| s.on_files(result.ok(), ctx));
            }
            ChatMsg::ExecDone {
                tag: ExecTag::Workflows { name, generation },
                result,
            } => {
                let changed = self
                    .with_session(&name, now, out, |s, ctx| {
                        s.on_workflows(generation, result.ok(), ctx)
                    })
                    .unwrap_or(false);
                self.dirty = changed;
            }
            // The rest act on the chat in front.
            other => {
                if let Some(name) = self.active.clone() {
                    // An answered card leaves; the keyboard goes back to the composer.
                    let answered = self
                        .with_session(&name, now, out, |s, ctx| {
                            let before = s.first_pending();
                            s.handle_ui(other, ctx);
                            before.is_some() && s.first_pending() != before
                        })
                        .unwrap_or(false);
                    if answered {
                        self.focus_seq += 1;
                    }
                }
            }
        }
    }

    /// Whether a subagent's chat is in front: its launch row must still be in the transcript.
    fn subagent_shown(&self) -> bool {
        match (&self.subagent_open, self.active_session()) {
            (Some(id), Some(s)) => rows::launch(s.state(), id).is_some(),
            _ => false,
        }
    }

    fn escape(&mut self, now: Duration, out: &mut Out) {
        if self.pending_branch.is_some() {
            return;
        }
        if self.branch_dialog.take().is_some()
            || self.rename.take().is_some()
            || self.actions.take().is_some()
        {
            self.organization_error.clear();
            return;
        }
        // Whatever closes, the keyboard goes back to the composer.
        self.focus_seq += 1;
        if self.delete_prompt.take().is_some() {
            return;
        }
        if let Some(nc) = self.new_chat.as_mut()
            && (nc.delete_asked.take().is_some() || std::mem::take(&mut nc.adding_server))
        {
            return;
        }
        if self.new_chat.take().is_some() {
            return;
        }
        if self.viewer.take().is_some() {
            return;
        }
        if self.bypass.take().is_some() {
            return;
        }
        if self.workflow_open.take().is_some() {
            return;
        }
        if self.subagent_shown() {
            self.subagent_open = None;
            self.follow_seq += 1;
            return;
        }
        if self.review {
            self.review = false;
            return;
        }
        if self.controls_open {
            self.controls_open = false;
            return;
        }
        if let Some(name) = self.active.clone() {
            self.with_session(&name, now, out, |s, ctx| {
                s.handle_ui(ChatMsg::PaletteClose, ctx)
            });
        }
    }

    fn delete_confirmed(&mut self, now: Duration, out: &mut Out) {
        let Some(name) = self.delete_prompt.take() else {
            return;
        };
        if self.active.as_deref() == Some(name.as_str()) {
            self.leave_active(now, out);
        }
        if let Some(mut s) = self.sessions.remove(&name) {
            s.leave(&mut self.ctx(now, out));
        }
        self.live_order.retain(|n| n != &name);
        out.jobs.push(ChatJob::Exec {
            tag: ExecTag::Kill { name: name.clone() },
            command: host::kill_command(&name),
        });
        if let Some(files) = &self.files {
            files.clear(&name);
        }
        self.listed.retain(|c| c.name != name);
        self.provisional.retain(|c| c.name != name);
    }

    fn active_session(&self) -> Option<&Session> {
        self.active.as_ref().and_then(|n| self.sessions.get(n))
    }

    fn ctx<'a>(&'a mut self, now: Duration, out: &'a mut Out) -> session::Ctx<'a> {
        session::Ctx {
            now,
            out,
            files: self.files.as_ref(),
            connected: self.connected,
            defaults: &self.defaults,
            mcp: self.mcp.as_ref(),
            managed: self.managed.supported(&self.scope) == Some(true),
        }
    }

    fn with_session<R>(
        &mut self,
        name: &str,
        now: Duration,
        out: &mut Out,
        f: impl FnOnce(&mut Session, &mut session::Ctx<'_>) -> R,
    ) -> Option<R> {
        let mut s = self.sessions.remove(name)?;
        let result = {
            let mut ctx = session::Ctx {
                now,
                out,
                files: self.files.as_ref(),
                connected: self.connected,
                defaults: &self.defaults,
                mcp: self.mcp.as_ref(),
                managed: self.managed_host(),
            };
            f(&mut s, &mut ctx)
        };
        self.sessions.insert(name.to_string(), s);
        Some(result)
    }

    /// The pane as it should look now, when anything changed since the last one.
    pub fn screen(&mut self, now: Duration, out: &mut Out) -> Option<ChatScreen> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let screen = screen::build(self, now, out);
        if self.last_screen.as_ref() == Some(&screen) {
            return None;
        }
        self.shown_at = Some(now);
        self.last_screen = Some(screen.clone());
        Some(screen)
    }

    /// A chunk that arrived inside the frame window still has to be drawn once the window passes.
    pub fn flush_due(&mut self, now: Duration) {
        let active = self.active.as_ref().and_then(|n| self.sessions.get(n));
        if self
            .shown_at
            .is_some_and(|t| now.saturating_sub(t) >= FRAME)
            && active.is_some_and(Session::changed_since_shown)
        {
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests;
