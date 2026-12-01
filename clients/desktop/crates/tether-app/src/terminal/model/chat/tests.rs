use std::time::Duration;

use tether_core::acp::defaults::ChatDefaults;
use tether_core::acp::files::ChatFiles;
use tether_core::connect::ConnectError;

use super::view::{ChatScreen, RowBody};
use super::*;

fn t(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

struct Harness {
    chats: Chats,
    _dir: tempfile::TempDir,
    files: ChatFiles,
    now: u64,
    jobs: Vec<ChatJob>,
    toasts: Vec<(String, String, String)>,
    remembered: Vec<(String, String)>,
    seen: Vec<(String, Vec<tether_core::acp::message::ConfigOption>)>,
    hangups: Vec<String>,
}

const CHECK_OK: &str = "tether=found\nversion={\"name\":\"tether\",\"protocol\":1}\nnode=ok\n";

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let files = ChatFiles::new(dir.path().to_path_buf(), "devbox.local:22");
        let mut h = Self {
            chats: Chats::new(
                Some(ChatFiles::new(dir.path().to_path_buf(), "devbox.local:22")),
                "devbox.local",
            ),
            _dir: dir,
            files,
            now: 0,
            jobs: Vec::new(),
            toasts: Vec::new(),
            remembered: Vec::new(),
            seen: Vec::new(),
            hangups: Vec::new(),
        };
        h.run(|c, now, out| c.on_connected(now, out));
        h.run(|c, now, out| c.on_tick(now, out));
        h
    }

    fn run(&mut self, f: impl FnOnce(&mut Chats, Duration, &mut Out)) {
        self.now += 10;
        let mut out = Out::default();
        f(&mut self.chats, t(self.now), &mut out);
        self.jobs.extend(out.jobs);
        self.toasts.extend(out.toasts);
        self.seen.extend(out.options_seen);
        self.remembered
            .extend(out.remembered.into_iter().map(|(_, id, value)| (id, value)));
    }

    fn msg(&mut self, m: ChatMsg) {
        self.run(|c, now, out| c.handle(m, now, out));
    }

    fn take(&mut self) -> Vec<ChatJob> {
        let jobs = std::mem::take(&mut self.jobs);
        let mut kept = Vec::new();
        for j in jobs {
            match j {
                ChatJob::Hangup { name } => self.hangups.push(name),
                other => kept.push(other),
            }
        }
        kept
    }

    fn screen(&mut self) -> ChatScreen {
        let mut out = Out::default();
        self.chats.dirty = true;
        let s = self.chats.screen(t(self.now), &mut out);
        self.jobs.extend(out.jobs);
        s.or_else(|| self.chats.last_screen.clone()).unwrap()
    }

    fn exec(&mut self, pred: impl Fn(&ExecTag) -> bool, output: &str) {
        let tag = self
            .take()
            .into_iter()
            .find_map(|j| match j {
                ChatJob::Exec { tag, .. } if pred(&tag) => Some(tag),
                _ => None,
            })
            .expect("an exec for that");
        self.msg(ChatMsg::ExecDone {
            tag,
            result: Ok(output.to_string()),
        });
    }

    /// Opens a new chat in `~/proj` through the host checks and returns its name.
    fn new_chat(&mut self) -> String {
        self.new_chat_checked(CHECK_OK)
    }

    /// `check` is what the host probe answered.
    fn new_chat_checked(&mut self, check: &str) -> String {
        self.run(|c, now, out| c.open_new_chat(0, "~/proj".into(), now, out));
        self.msg(ChatMsg::NewChatStart);
        self.exec(|t| matches!(t, ExecTag::NewChat { .. }), check);
        self.exec(|t| matches!(t, ExecTag::NewChat { .. }), "/home/sam");
        self.exec(
            |t| {
                matches!(
                    t,
                    ExecTag::NewChat {
                        step: newchat::Step::Validate,
                        ..
                    }
                )
            },
            "__TETHER_FOLDER__\0ready\0/home/sam/proj\0",
        );
        self.chats.active().unwrap().to_string()
    }

    fn dial_of(&self, jobs: &[ChatJob]) -> Option<(String, u64, String)> {
        jobs.iter().find_map(|j| match j {
            ChatJob::Dial {
                name,
                generation,
                command,
            } => Some((name.clone(), *generation, command.clone())),
            _ => None,
        })
    }

    /// Answers the dial and the host's recorded answers; returns what was written.
    fn open_stream(&mut self) -> (String, u64, Vec<String>) {
        let jobs = self.take();
        let (name, generation, _) = self.dial_of(&jobs).expect("a dial");
        self.jobs = jobs;
        self.msg(ChatMsg::Dialed {
            name: name.clone(),
            generation,
            result: Ok(()),
        });
        self.exec(|t| matches!(t, ExecTag::Answers { .. }), "{}");
        (name, generation, self.writes())
    }

    fn writes(&mut self) -> Vec<String> {
        let jobs = self.take();
        let mut out = Vec::new();
        for j in jobs {
            match j {
                ChatJob::Write { bytes, .. } => out.push(String::from_utf8(bytes).unwrap()),
                other => self.jobs.push(other),
            }
        }
        out
    }

    fn feed(&mut self, name: &str, generation: u64, line: &str) {
        self.msg(ChatMsg::Data {
            name: name.into(),
            generation,
            bytes: format!("{line}\n").into_bytes(),
        });
    }

    /// The replay window passes with nothing new: the link goes live.
    fn settle(&mut self) {
        self.now += 500;
        self.run(|c, now, out| c.on_tick(now, out));
    }

    /// A fresh chat through initialize and session/new, live.
    fn live_chat(&mut self) -> (String, u64) {
        let name = self.new_chat();
        let (name2, generation, writes) = self.open_stream();
        assert_eq!(name, name2);
        assert!(
            writes[0].contains("\"method\":\"initialize\""),
            "{writes:?}"
        );
        self.feed(
            &name,
            generation,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
        );
        let writes = self.writes();
        assert!(
            writes[0].contains("\"method\":\"session/new\""),
            "{writes:?}"
        );
        assert!(writes[0].contains("/home/sam/proj"), "{writes:?}");
        self.feed(
            &name,
            generation,
            r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#,
        );
        self.settle();
        (name, generation)
    }
}

fn rows(s: &ChatScreen) -> Vec<&RowBody> {
    s.rows.iter().map(|r| &r.body).collect()
}

#[test]
fn card_actions_send_one_agent_prompt_and_respect_busy_and_disconnected_states() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    let fixtures: Vec<serde_json::Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../apple/TetherKit/Tests/TetherKitTests/Fixtures/chat-cards.json"
    )))
    .unwrap();
    let update = serde_json::json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{
        "sessionUpdate":"tool_call_update","toolCallId":"publish","status":"completed","_meta":{"tether":{"card":true}},"rawOutput":format!("TETHER_CARD_V1\n{}",fixtures[1])}}});
    h.feed(&name, generation, &update.to_string());
    h.writes();
    let action = || ChatMsg::CardAction {
        id: "docker-lab".into(),
        container: "a123".into(),
        action: "restart".into(),
    };
    h.msg(action());
    let written = h.writes();
    assert_eq!(written.len(), 1);
    let prompt: serde_json::Value = serde_json::from_str(&written[0]).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    assert!(written[0].contains("jellyfin") && written[0].contains("a123"));
    h.msg(action());
    assert!(
        h.writes().is_empty(),
        "a repeated tap must not send another restart"
    );
    h.feed(
        &name,
        generation,
        &serde_json::json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}})
            .to_string(),
    );
    h.msg(ChatMsg::DraftEdited {
        text: "Another request".into(),
        cursor_byte: 15,
    });
    h.msg(ChatMsg::Send);
    h.writes();
    h.msg(action());
    assert_eq!(
        h.writes().len(),
        1,
        "a card action queues behind an existing prompt"
    );
    assert_eq!(h.screen().queued.len(), 1);
    h.msg(ChatMsg::Closed { name, generation });
    h.writes();
    h.msg(action());
    assert!(h.writes().is_empty(), "a disconnected card must not submit");
}

#[test]
fn connecting_reads_the_hosts_chat_status() {
    let mut h = Harness::new();
    let jobs = h.take();
    assert!(jobs.iter().any(|j| matches!(
        j,
        ChatJob::Exec { tag: ExecTag::Status, command } if command.ends_with("acp status 2>&1 || true")
    )));
}

#[test]
fn a_host_without_status_falls_back_to_ls() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        "tether: unknown acp command \"status\"\n",
    );
    assert!(h.take().iter().any(|j| matches!(
        j,
        ChatJob::Exec {
            tag: ExecTag::List,
            ..
        }
    )));
}

#[test]
fn listed_chats_become_tabs_oldest_first_with_their_state() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        concat!(
            r#"{"name":"chat-b","state":"running","logBytes":10,"cwd":"/home/sam/api","created":200,"turn":"waiting"}"#,
            "\n",
            r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"working","title":"Fix the build"}"#,
            "\n"
        ),
    );
    let s = h.screen();
    let tabs: Vec<_> = s
        .tabs
        .iter()
        .map(|t| (t.title.as_str(), t.label.as_str()))
        .collect();
    assert_eq!(tabs, [("Fix the build", "working"), ("api", "needs you")]);
    assert!(
        h.toasts.is_empty(),
        "the first read after connecting is a baseline"
    );
}

#[test]
fn a_chat_that_starts_waiting_toasts_once() {
    let mut h = Harness::new();
    let line = |turn: &str| {
        format!(
            r#"{{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"{turn}"}}"#
        )
    };
    h.exec(|t| *t == ExecTag::Status, &line("working"));
    h.now += 6000;
    h.run(|c, now, out| c.on_tick(now, out));
    h.exec(|t| *t == ExecTag::Status, &line("waiting"));
    h.now += 6000;
    h.run(|c, now, out| c.on_tick(now, out));
    h.exec(|t| *t == ExecTag::Status, &line("waiting"));
    assert_eq!(h.toasts.len(), 1);
    assert_eq!(h.toasts[0].0, "chat-a");
    assert_eq!(h.toasts[0].1, "web");
}

#[test]
fn a_chat_started_elsewhere_opens_read_only_without_spawning() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"idle"}"#,
    );
    h.msg(ChatMsg::Select("chat-a".into()));
    let jobs = h.take();
    let (_, _, command) = h.dial_of(&jobs).unwrap();
    assert!(command.contains("attach 'chat-a' --from 0"), "{command}");
    assert!(!command.contains("--spawn"), "{command}");
    let s = h.screen();
    assert_eq!(s.composer.banner, "Started on another device. Read only.");
}

/// A reopened chat dialed with no byte yet; returns the harness, its name and generation.
fn reopened(status_line: &str) -> (Harness, String, u64) {
    let mut h = Harness::new();
    h.exec(|t| *t == ExecTag::Status, status_line);
    h.msg(ChatMsg::Select("chat-a".into()));
    let jobs = h.take();
    let (name, generation, _) = h.dial_of(&jobs).unwrap();
    h.jobs = jobs;
    h.msg(ChatMsg::Dialed {
        name: name.clone(),
        generation,
        result: Ok(()),
    });
    h.exec(|t| matches!(t, ExecTag::Answers { .. }), "{}");
    (h, name, generation)
}

#[test]
fn a_reopened_chat_whose_status_line_says_replay_end_waits_for_the_header_on_a_byte_less_dial() {
    let (mut h, name, generation) = reopened(
        r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"idle","replayEnd":true}"#,
    );
    let phase = |h: &Harness| h.chats.sessions[&name].link.phase();
    pump_idle(&mut h, 1);
    assert_eq!(phase(&h), tether_core::acp::format::Phase::CatchingUp);
    h.feed(&name, generation, r#"{"_tether":{"replayEnd":0}}"#);
    assert_eq!(phase(&h), tether_core::acp::format::Phase::Live);
}

#[test]
fn a_reopened_chat_whose_status_line_lacks_replay_end_keeps_the_quiet_window() {
    let (mut h, name, _) = reopened(
        r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"idle"}"#,
    );
    pump_idle(&mut h, 1);
    assert_eq!(
        h.chats.sessions[&name].link.phase(),
        tether_core::acp::format::Phase::Live
    );
}

#[test]
fn a_missing_tool_on_the_host_stops_the_new_chat_with_the_reason() {
    let mut h = Harness::new();
    h.run(|c, now, out| c.open_new_chat(0, "~".into(), now, out));
    h.msg(ChatMsg::NewChatStart);
    h.exec(
        |t| matches!(t, ExecTag::NewChat { .. }),
        "tether=missing\nnode=missing\n",
    );
    let s = h.screen();
    let nc = s.new_chat.expect("the dialog stays");
    assert!(
        nc.error.contains("Install tether on devbox.local"),
        "{}",
        nc.error
    );
    assert!(nc.error.contains("Node.js is required"), "{}", nc.error);
    assert!(h.chats.active().is_none());
}

#[test]
fn a_new_chat_spawns_the_pinned_adapter_in_the_expanded_folder() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let jobs = h.take();
    let (dialed, _, command) = h.dial_of(&jobs).unwrap();
    assert_eq!(dialed, name);
    assert!(
        command.contains("--spawn 'npx -y @agentclientprotocol/claude-agent-acp@0.95.0'"),
        "{command}"
    );
    assert!(command.contains("--cwd '/home/sam/proj'"), "{command}");
    let s = h.screen();
    assert!(s.active);
    assert_eq!(s.tabs.last().unwrap().name, name);
    assert!(s.new_chat.is_none());
}

#[test]
fn nothing_is_sent_until_the_replay_settles() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#,
    );
    h.writes();
    h.msg(ChatMsg::DraftEdited {
        text: "hi".into(),
        cursor_byte: 2,
    });
    h.msg(ChatMsg::Send);
    assert!(h.writes().is_empty());
    h.settle();
    h.msg(ChatMsg::Send);
    let writes = h.writes();
    assert!(
        writes[0].contains("\"method\":\"session/prompt\""),
        "{writes:?}"
    );
}

#[test]
fn a_stalled_replay_stays_held_until_the_hosts_announced_end_arrives() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    let first = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#;
    let second = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#;
    let end = first.len() + second.len() + 2;
    h.feed(
        &name,
        generation,
        &format!(r#"{{"_tether":{{"replayEnd":{end}}}}}"#),
    );
    h.feed(&name, generation, first);
    h.writes();
    h.msg(ChatMsg::DraftEdited {
        text: "hi".into(),
        cursor_byte: 2,
    });
    h.msg(ChatMsg::Send);
    h.settle();
    h.settle();
    h.msg(ChatMsg::Send);
    assert!(
        h.writes().is_empty(),
        "a quiet link is not a finished replay"
    );
    h.feed(&name, generation, second);
    h.msg(ChatMsg::Send);
    let writes = h.writes();
    assert!(
        writes
            .iter()
            .any(|w| w.contains("\"method\":\"session/prompt\"")),
        "{writes:?}"
    );
}

const CHECK_HEADER: &str = "tether=found\nversion={\"name\":\"tether\",\"protocol\":3}\nnode=ok\n";

fn pump_idle(h: &mut Harness, secs: u64) {
    for _ in 0..secs {
        h.now += 1000;
        h.run(|c, now, out| c.on_tick(now, out));
    }
}

const INIT_RESULT: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#;
const NEW_RESULT: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#;

fn prompt_written(h: &mut Harness) -> bool {
    h.msg(ChatMsg::DraftEdited {
        text: "hi".into(),
        cursor_byte: 2,
    });
    h.msg(ChatMsg::Send);
    h.writes()
        .iter()
        .any(|w| w.contains("\"method\":\"session/prompt\""))
}

#[test]
fn a_host_that_sends_the_header_keeps_a_byte_less_dial_catching_up_until_it_arrives() {
    let mut h = Harness::new();
    let name = h.new_chat_checked(CHECK_HEADER);
    let (_, generation, _) = h.open_stream();
    pump_idle(&mut h, 1);
    let phase = |h: &Harness| h.chats.sessions[&name].link.phase();
    assert_eq!(
        phase(&h),
        tether_core::acp::format::Phase::CatchingUp,
        "a slow first line is not a finished replay"
    );
    h.feed(&name, generation, r#"{"_tether":{"replayEnd":0}}"#);
    assert_eq!(phase(&h), tether_core::acp::format::Phase::Live);
}

#[test]
fn a_host_below_the_header_protocol_settles_a_byte_less_dial_on_the_quiet_window() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(&name, generation, INIT_RESULT);
    h.writes();
    h.feed(&name, generation, NEW_RESULT);
    pump_idle(&mut h, 1);
    assert!(prompt_written(&mut h));
}

#[test]
fn a_sent_message_and_the_agents_reply_show_in_the_transcript() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "Tidy the README".into(),
        cursor_byte: 15,
    });
    h.msg(ChatMsg::Send);
    let writes = h.writes();
    assert!(writes[0].contains("Tidy the README"));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"Done. **Two** sections moved."}}}}"#,
    );
    let s = h.screen();
    let shown = rows(&s);
    assert!(matches!(shown[0], RowBody::User { text, .. } if text == "Tidy the README"));
    assert!(
        matches!(shown[1], RowBody::Markdown { items: md, selectable: false } if md[0].text == "Done. Two sections moved.")
    );
    assert!(matches!(shown.last(), Some(RowBody::Working(_))));
    assert_eq!(s.composer.action_label, "Stop");
    let prompt: serde_json::Value = serde_json::from_str(&writes[0]).unwrap();
    h.feed(
        &name,
        generation,
        &serde_json::json!({
            "jsonrpc":"2.0", "id":prompt["id"], "result":{"stopReason":"end_turn"}
        })
        .to_string(),
    );
    assert!(matches!(
        rows(&h.screen())[1],
        RowBody::Markdown {
            selectable: true,
            ..
        }
    ));
    h.msg(ChatMsg::DraftEdited {
        text: "Another prompt".into(),
        cursor_byte: 14,
    });
    h.msg(ChatMsg::Send);
    assert!(
        matches!(
            rows(&h.screen())[1],
            RowBody::Markdown {
                selectable: true,
                ..
            }
        ),
        "completed replies remain selectable while a later turn runs"
    );
}

#[test]
fn a_prompt_that_never_reached_the_agent_waits_under_not_sent() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "lost".into(),
        cursor_byte: 4,
    });
    h.msg(ChatMsg::Send);
    let tag = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Write { tag: Some(tag), .. } => Some(tag),
            _ => None,
        })
        .unwrap();
    h.msg(ChatMsg::WriteFailed {
        name: name.clone(),
        generation,
        tag,
    });
    let s = h.screen();
    let rows = rows(&s);
    assert!(
        !rows.iter().any(|r| matches!(r, RowBody::User { .. })),
        "the transcript takes it back: {rows:?}"
    );
    assert!(
        matches!(rows.last(), Some(RowBody::NotSent { text, can_retry: true, .. }) if text == "lost")
    );
    assert_eq!(h.files.outbox(&name).len(), 1, "kept across a restart");
}

#[test]
fn a_permission_waits_in_its_card_and_approve_answers_it() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"Edit README.md","kind":"edit","content":[{"type":"diff","path":"/home/sam/proj/README.md","oldText":"a\n","newText":"b\n"}]},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}"#,
    );
    let s = h.screen();
    let card = s.permission.expect("a permission card");
    assert_eq!(card.path, "", "the title already names the file");
    assert_eq!((card.added, card.removed), (1, 1));
    assert_eq!(card.primary.as_ref().unwrap().0, "allow");
    assert_eq!(card.reject.as_ref().unwrap().0, "reject");
    assert_eq!(s.composer.placeholder, "Answer the permission above");
    h.msg(ChatMsg::Approve("allow".into()));
    let writes = h.writes();
    assert!(writes[0].contains("\"optionId\":\"allow\""), "{writes:?}");
    assert!(writes[0].contains("\"id\":\"p1\""), "{writes:?}");
    assert!(h.screen().permission.is_none());
}

#[test]
fn a_question_answers_with_one_click_on_a_single_choice() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"q1","method":"elicitation/create","params":{"sessionId":"s1","message":"Which runner?","requestedSchema":{"type":"object","properties":{"runner":{"type":"string","title":"Runner","oneOf":[{"const":"vitest","title":"Vitest"},{"const":"jest","title":"Jest"}]}},"required":["runner"]}}}"#,
    );
    let s = h.screen();
    let q = s.question.expect("a question card");
    assert_eq!(q.message, "Which runner?");
    assert!(!q.show_submit, "one single-choice field submits on click");
    h.msg(ChatMsg::QuestionChoose {
        field: "runner".into(),
        value: "jest".into(),
    });
    let writes = h.writes();
    assert!(writes[0].contains("\"action\":\"accept\""), "{writes:?}");
    assert!(writes[0].contains("\"runner\":\"jest\""), "{writes:?}");
}

#[test]
fn stop_cancels_the_turn() {
    let mut h = Harness::new();
    let (_, _) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "go".into(),
        cursor_byte: 2,
    });
    h.msg(ChatMsg::Send);
    h.writes();
    h.msg(ChatMsg::Stop);
    let writes = h.writes();
    assert!(
        writes[0].contains("\"method\":\"session/cancel\""),
        "{writes:?}"
    );
}

#[test]
fn leaving_the_front_keeps_the_chat_connected() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}}}"#,
    );
    h.run(|c, now, out| c.leave_active(now, out));
    assert!(
        h.hangups.is_empty(),
        "the chat stays connected behind the terminal"
    );
    h.msg(ChatMsg::Select(name.clone()));
    let jobs = h.take();
    assert!(
        h.dial_of(&jobs).is_none(),
        "coming back is a redraw, not a dial"
    );
    let s = h.screen();
    assert!(
        rows(&s)
            .iter()
            .any(|r| matches!(r, RowBody::Markdown { items: md, .. } if md[0].text == "hello")),
        "the transcript is still there"
    );
    // The stream was never replaced: the original generation still feeds it.
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" again"}}}}"#,
    );
    assert!(
        rows(&h.screen()).iter().any(
            |r| matches!(r, RowBody::Markdown { items: md, .. } if md[0].text == "hello again")
        )
    );
}

#[test]
fn past_the_live_cap_the_least_recent_chat_hangs_up() {
    let mut h = Harness::new();
    let mut opened = Vec::new();
    for _ in 0..=super::LIVE_CHATS {
        opened.push(h.live_chat().0);
    }
    let hung = h.hangups;
    assert!(hung.contains(&opened[0]), "{hung:?}");
    assert!(!hung.contains(opened.last().unwrap()), "{hung:?}");
}

#[test]
fn an_agent_that_stops_before_the_chat_starts_is_not_a_host_problem() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let jobs = h.take();
    let (dialed, generation, _) = h.dial_of(&jobs).expect("a dial");
    assert_eq!(name, dialed);
    h.msg(ChatMsg::Closed { name, generation });
    assert_eq!(
        h.screen().notice,
        "The agent stopped before the chat started."
    );
}

#[test]
fn an_agent_that_exits_during_initialize_or_session_new_reads_stopped() {
    for answered_initialize in [false, true] {
        let mut h = Harness::new();
        let name = h.new_chat();
        let (_, generation, _) = h.open_stream();
        if answered_initialize {
            h.feed(
                &name,
                generation,
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
            );
            h.writes();
        }
        h.msg(ChatMsg::Closed {
            name: name.clone(),
            generation,
        });
        assert_eq!(
            h.screen().notice,
            "The agent stopped before the chat started."
        );
    }
}

#[test]
fn an_agent_error_reads_as_its_message_without_the_host_prefix() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":"model unavailable"}}"#,
    );
    assert_eq!(h.screen().notice, "model unavailable");
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":""}}"#,
    );
    assert_eq!(
        h.screen().notice,
        "The agent reported an error (code -32603)."
    );
}

#[test]
fn a_stream_that_ends_on_an_ended_chat_reads_ended() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::Closed {
        name: name.clone(),
        generation,
    });
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Loss,
                    ..
                }
            )
        },
        &format!("{name}\tended\t4096\t/home/sam/proj\t300\tnpx\n"),
    );
    let s = h.screen();
    assert_eq!(s.header.phase_word, "Ended");
    assert_eq!(
        s.composer.banner,
        "This chat has ended. You can still read it."
    );
}

#[test]
fn a_dropped_stream_on_a_running_chat_offers_reconnect() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::Closed {
        name: name.clone(),
        generation,
    });
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Loss,
                    ..
                }
            )
        },
        &format!("{name}\trunning\t4096\t/home/sam/proj\t300\tnpx\n"),
    );
    assert_eq!(h.screen().header.phase, 3);
    h.msg(ChatMsg::Reconnect);
    assert!(h.take().iter().any(|j| matches!(
        j,
        ChatJob::Exec {
            tag: ExecTag::Answers { .. },
            ..
        }
    )));
}

#[test]
fn deleting_kills_on_the_host_and_forgets_the_chat_here() {
    let mut h = Harness::new();
    let (name, _) = h.live_chat();
    h.msg(ChatMsg::Delete(name.clone()));
    assert!(!h.screen().delete_title.is_empty());
    h.msg(ChatMsg::DeleteConfirmed);
    let jobs = h.take();
    assert!(jobs.iter().any(|j| matches!(
        j,
        ChatJob::Exec { tag: ExecTag::Kill { .. }, command } if command.ends_with(&format!("acp kill '{name}'"))
    )));
    let s = h.screen();
    assert!(!s.active);
    assert!(s.tabs.iter().all(|t| t.name != name));
    assert!(h.files.journal(&name).session_id.is_none());
}

#[test]
fn escape_closes_the_topmost_overlay_first() {
    let mut h = Harness::new();
    let _ = h.live_chat();
    h.msg(ChatMsg::Controls);
    h.msg(ChatMsg::OpenImage("abc".into()));
    h.msg(ChatMsg::Escape);
    let s = h.screen();
    assert!(s.viewer.is_none());
    assert!(s.controls.is_some());
    h.msg(ChatMsg::Escape);
    assert!(h.screen().controls.is_none());
}

#[test]
fn a_slash_draft_offers_the_agents_commands() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"compact","description":"Summarise"},{"name":"review","description":"Review a PR","input":{"hint":"number"}}]}}}"#,
    );
    h.msg(ChatMsg::DraftEdited {
        text: "/re".into(),
        cursor_byte: 3,
    });
    let s = h.screen();
    let (kind, rows) = s.composer.palette.clone().expect("a palette");
    assert_eq!(kind, view::PaletteKind::Slash);
    assert_eq!(rows[0].0, "/review");
    h.msg(ChatMsg::PalettePick(0));
    assert_eq!(h.screen().draft.as_deref(), Some("/review "));
}

#[test]
fn an_attached_image_waits_for_its_encoding_before_send() {
    let mut h = Harness::new();
    let (name, _) = h.live_chat();
    h.msg(ChatMsg::AttachBytes(vec![1, 2, 3]));
    let key = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Encode { key, .. } => Some(key),
            _ => None,
        })
        .unwrap();
    assert!(!h.screen().composer.action_enabled);
    h.msg(ChatMsg::Encoded {
        name,
        key,
        result: Err("That file isn't an image.".into()),
    });
    let s = h.screen();
    assert_eq!(s.composer.attach_error, "That file isn't an image.");
    assert!(s.composer.attachments.is_empty());
}

#[test]
fn an_exec_failure_never_breaks_the_list() {
    let mut h = Harness::new();
    let tag = ExecTag::Status;
    h.take();
    h.msg(ChatMsg::ExecDone {
        tag,
        result: Err(ConnectError::Timeout),
    });
    assert!(h.screen().tabs.is_empty());
}

#[test]
fn a_new_chat_asked_from_home_waits_for_the_machine() {
    use crate::terminal::model::{Msg, TerminalModel};
    use crate::terminal::testkit::*;
    let (mut m, _) = TerminalModel::new(
        machine(),
        crate::terminal::geometry::TermStyle::default(),
        grid(),
    );
    m.handle(Msg::Chat(ChatMsg::NewChatWhenReady), t(0));
    m.handle(Msg::Opened, t(1));
    let fx = m.handle(
        Msg::Ls {
            id: 1,
            result: Ok(vec![session("default", 1)]),
        },
        t(2),
    );
    let screen = fx.iter().find_map(|e| match e {
        crate::terminal::model::Effect::Ui(crate::terminal::model::UiEffect::Chat(s)) => {
            Some(s.clone())
        }
        _ => None,
    });
    assert!(screen.expect("a chat screen").new_chat.is_some());
}

#[test]
fn a_signed_out_agent_offers_another_try_after_signing_in() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#,
    );
    h.settle();
    let s = h.screen();
    assert!(matches!(
        rows(&s).last(),
        Some(RowBody::SignedOut { retry: Some(0), message }) if message.contains("isn't signed in on devbox.local")
    ));
    assert!(!s.composer.can_send);
    h.msg(ChatMsg::SignInRetry);
    let writes = h.writes();
    assert!(
        writes[0].contains("\"method\":\"initialize\""),
        "{writes:?}"
    );
    assert!(matches!(
        rows(&h.screen()).last(),
        Some(RowBody::SignedOut { retry: Some(1), .. })
    ));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":3,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32000,"message":"Authentication required"}}"#,
    );
    assert!(matches!(
        rows(&h.screen()).last(),
        Some(RowBody::SignedOut { retry: Some(2), .. })
    ));
}

#[test]
fn a_long_transcript_lays_out_its_end_and_earlier_messages_grows_it() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    for n in 0..80 {
        h.feed(
            &name,
            generation,
            &format!(
                r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{{"sessionUpdate":"agent_message_chunk","messageId":"m{n}","content":{{"type":"text","text":"reply {n}"}}}}}}}}"#
            ),
        );
    }
    let s = h.screen();
    assert!(matches!(rows(&s)[0], RowBody::Earlier));
    let shown = rows(&s)
        .iter()
        .filter(|r| matches!(r, RowBody::Markdown { .. }))
        .count();
    assert_eq!(shown, 60);
    h.msg(ChatMsg::Earlier);
    let s = h.screen();
    assert!(!matches!(rows(&s)[0], RowBody::Earlier));
    assert!(matches!(rows(&s)[0], RowBody::Markdown { items: md, .. } if md[0].text == "reply 0"));
}

#[test]
fn scrolled_up_the_window_holds_its_start_and_back_at_the_end_it_follows_again() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    let reply = |n: usize| {
        format!(
            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{{"sessionUpdate":"agent_message_chunk","messageId":"m{n}","content":{{"type":"text","text":"reply {n}"}}}}}}}}"#
        )
    };
    for n in 0..70 {
        h.feed(&name, generation, &reply(n));
    }
    let first = |s: &ChatScreen| {
        s.rows
            .iter()
            .find_map(|r| match &r.body {
                RowBody::Markdown { items: md, .. } => Some(md[0].text.clone()),
                _ => None,
            })
            .unwrap()
    };
    let before = first(&h.screen());
    h.msg(ChatMsg::Following(false));
    for n in 70..75 {
        h.feed(&name, generation, &reply(n));
    }
    assert_eq!(
        first(&h.screen()),
        before,
        "rows stay put while the reader is up there"
    );
    h.msg(ChatMsg::Following(true));
    assert_ne!(first(&h.screen()), before);
}

fn fail_last_write(h: &mut Harness, name: &str, generation: u64) {
    let tag = h
        .take()
        .into_iter()
        .rev()
        .find_map(|j| match j {
            ChatJob::Write { tag: Some(tag), .. } => Some(tag),
            _ => None,
        })
        .unwrap();
    h.msg(ChatMsg::WriteFailed {
        name: name.into(),
        generation,
        tag,
    });
}

#[test]
fn a_retried_message_that_lands_leaves_the_stored_outbox() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "lost".into(),
        cursor_byte: 4,
    });
    h.msg(ChatMsg::Send);
    fail_last_write(&mut h, &name, generation);
    assert_eq!(h.files.outbox(&name).len(), 1);
    let key = h
        .screen()
        .rows
        .iter()
        .find(|r| matches!(r.body, RowBody::NotSent { .. }))
        .unwrap()
        .key
        .clone();
    h.msg(ChatMsg::Retry(key));
    assert!(h.writes()[0].contains("lost"));
    assert!(
        h.files.outbox(&name).is_empty(),
        "a restart must not bring it back"
    );
}

#[test]
fn a_chat_opened_while_disconnected_dials_once_the_connection_returns() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"idle"}"#,
    );
    h.run(|c, now, out| c.on_dropped(now, out));
    h.msg(ChatMsg::Select("chat-a".into()));
    let jobs = h.take();
    assert!(h.dial_of(&jobs).is_none());
    h.run(|c, now, out| c.on_connected(now, out));
    h.run(|c, now, out| c.on_tick(now, out));
    let jobs = h.take();
    assert!(h.dial_of(&jobs).is_some(), "{jobs:?}");
}

#[test]
fn stop_reads_stopped_only_once_the_cancel_landed() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "go".into(),
        cursor_byte: 2,
    });
    h.msg(ChatMsg::Send);
    h.writes();
    h.msg(ChatMsg::Stop);
    let tag = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Write {
                tag: Some(tag),
                ack: true,
                ..
            } => Some(tag),
            _ => None,
        })
        .expect("an acknowledged cancel");
    let stopped = |h: &mut Harness| {
        rows(&h.screen())
            .iter()
            .any(|r| matches!(r, RowBody::Notice(t) if t == "Stopped"))
    };
    assert!(!stopped(&mut h));
    h.msg(ChatMsg::WriteFailed {
        name: name.clone(),
        generation,
        tag: tag.clone(),
    });
    assert!(!stopped(&mut h));
    assert_eq!(h.screen().notice, "Stop didn't reach the agent. Try again.");
    h.msg(ChatMsg::Written {
        name,
        generation,
        tag,
    });
    assert!(stopped(&mut h));
}

#[test]
fn a_prompt_that_fails_after_a_redial_is_taken_out_of_the_stored_journal() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "late".into(),
        cursor_byte: 4,
    });
    h.msg(ChatMsg::Send);
    let tag = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Write { tag: Some(tag), .. } => Some(tag),
            _ => None,
        })
        .unwrap();
    h.run(|c, now, out| c.leave_active(now, out));
    assert!(
        h.files
            .journal(&name)
            .entries
            .iter()
            .any(|e| e.text.as_deref() == Some("late"))
    );
    h.msg(ChatMsg::WriteFailed {
        name: name.clone(),
        generation,
        tag,
    });
    assert!(
        !h.files
            .journal(&name)
            .entries
            .iter()
            .any(|e| e.text.as_deref() == Some("late"))
    );
    assert_eq!(h.files.outbox(&name).len(), 1);
}

#[test]
fn a_spawned_chat_learns_its_identity_when_output_arrives_not_after_a_fixed_wait() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let jobs = h.take();
    let (_, generation, _) = h.dial_of(&jobs).expect("a dial");
    h.jobs = jobs;
    h.msg(ChatMsg::Dialed {
        name: name.clone(),
        generation,
        result: Ok(()),
    });
    h.exec(|t| matches!(t, ExecTag::Answers { .. }), "{}");
    // The first listing races the spawn and misses the chat.
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Learn,
                    ..
                }
            )
        },
        "",
    );
    let learn = |h: &mut Harness| {
        h.take().iter().any(|j| {
            matches!(
                j,
                ChatJob::Exec {
                    tag: ExecTag::Inspect {
                        why: InspectWhy::Learn,
                        ..
                    },
                    ..
                }
            )
        })
    };
    h.jobs.clear();
    for _ in 0..6 {
        h.now += 1000;
        h.run(|c, now, out| c.on_tick(now, out));
    }
    assert!(
        !learn(&mut h),
        "no blind retry before the host has answered"
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    assert!(learn(&mut h), "the first output triggers the listing read");
}

#[test]
fn an_idle_open_chat_does_not_rewrite_its_snapshot() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Learn,
                    ..
                }
            )
        },
        &format!("{name}\trunning\t4096\t/home/sam/proj\t300\tnpx\n"),
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}}}"#,
    );
    h.now += 4000;
    h.run(|c, now, out| c.on_tick(now, out));
    assert!(h.files.snapshot(&name).is_some());
    h.files.clear_snapshot(&name);
    for _ in 0..3 {
        h.now += 4000;
        h.run(|c, now, out| c.on_tick(now, out));
    }
    assert!(h.files.snapshot(&name).is_none());
}

#[test]
fn answering_a_card_hands_the_keyboard_back_to_the_composer() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"Run ls","kind":"execute"},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]}}"#,
    );
    let before = h.screen().focus_seq;
    h.msg(ChatMsg::Approve("allow".into()));
    assert!(h.screen().focus_seq > before);
}

#[test]
fn picking_one_answer_of_a_longer_question_keeps_the_keyboard_on_the_card() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"q1","method":"elicitation/create","params":{"sessionId":"s1","message":"Setup?","requestedSchema":{"type":"object","properties":{"a":{"type":"string","oneOf":[{"const":"x","title":"X"}]},"b":{"type":"string","title":"Notes"}}}}}"#,
    );
    let before = h.screen().focus_seq;
    h.msg(ChatMsg::QuestionChoose {
        field: "a".into(),
        value: "x".into(),
    });
    assert_eq!(h.screen().focus_seq, before);
    h.msg(ChatMsg::QuestionSubmit);
    assert!(h.screen().focus_seq > before);
}

#[test]
fn a_queued_message_waits_above_the_composer_until_the_agent_starts_it() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    for text in ["one", "two"] {
        h.msg(ChatMsg::DraftEdited {
            text: text.into(),
            cursor_byte: text.len(),
        });
        h.msg(ChatMsg::Send);
    }
    h.writes();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"Working on one"}}}}"#,
    );
    let s = h.screen();
    assert_eq!(s.queued, ["two"]);
    assert!(
        !rows(&s)
            .iter()
            .any(|r| matches!(r, RowBody::User { text, .. } if text == "two")),
        "not in the transcript while it waits"
    );

    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#,
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","messageId":"m2","content":{"type":"text","text":"Working on two"}}}}"#,
    );
    let s = h.screen();
    assert!(s.queued.is_empty());
    let rows = rows(&s);
    assert!(
        matches!(rows[1], RowBody::Markdown { items: md, .. } if md[0].text == "Working on one")
    );
    assert!(matches!(rows[2], RowBody::User { text, .. } if text == "two"));
}

#[test]
fn a_chat_started_elsewhere_on_a_shared_holder_is_joined_live() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"idle","multiClient":true}"#,
    );
    h.msg(ChatMsg::Select("chat-a".into()));
    let jobs = h.take();
    let (_, _, command) = h.dial_of(&jobs).unwrap();
    assert!(!command.contains("--spawn"), "{command}");
    let client = command
        .split("--client '")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .expect("names itself")
        .to_string();
    h.jobs = jobs;
    let (name, generation, writes) = h.open_stream();
    assert!(writes.is_empty(), "no handshake of its own: {writes:?}");
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"other-2","result":{"sessionId":"s1"}}"#,
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"_tether/client","params":{"client":"other","message":{"jsonrpc":"2.0","id":"other-3","method":"session/prompt","params":{"sessionId":"s1","prompt":[{"type":"text","text":"Started on the phone"}]}}}}"#,
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"other-3","result":{"stopReason":"end_turn"}}"#,
    );
    h.settle();
    let s = h.screen();
    assert_eq!(s.composer.banner, "");
    assert!(matches!(rows(&s)[0], RowBody::User { text, .. } if text == "Started on the phone"));

    h.msg(ChatMsg::DraftEdited {
        text: "And from the desktop".into(),
        cursor_byte: 20,
    });
    h.msg(ChatMsg::Send);
    let writes = h.writes();
    assert!(
        writes[0].contains(&format!("\"id\":\"{client}-1\"")),
        "{writes:?}"
    );
    assert!(writes[0].contains("\"sessionId\":\"s1\""), "{writes:?}");
}

fn send(h: &mut Harness, text: &str) {
    h.msg(ChatMsg::DraftEdited {
        text: text.into(),
        cursor_byte: text.len(),
    });
    h.msg(ChatMsg::Send);
}

fn tool_line(status: &str, kind: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{{"sessionUpdate":"{kind}","toolCallId":"t1","title":"Bash","kind":"execute","status":"{status}"}}}}}}"#
    )
}

fn method_count(writes: &[String], method: &str) -> usize {
    writes
        .iter()
        .filter(|w| w.contains(&format!("\"method\":\"{method}\"")))
        .count()
}

#[test]
fn queued_messages_go_into_the_running_turn_when_a_tool_call_ends() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    send(&mut h, "running");
    let mut writes = h.writes();
    h.feed(&name, generation, &tool_line("in_progress", "tool_call"));
    send(&mut h, "one");
    send(&mut h, "two");
    writes.extend(h.writes());
    assert_eq!(method_count(&writes, "_session/steering"), 0);
    assert_eq!(h.screen().queued, ["one", "two"]);

    h.feed(
        &name,
        generation,
        &tool_line("completed", "tool_call_update"),
    );
    let first = h.writes();
    assert_eq!(method_count(&first, "_session/steering"), 1, "{first:?}");
    assert!(first[0].contains("\"idleBehavior\":\"promptRequired\""));
    assert!(first[0].contains("\"text\":\"one\""));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":4,"result":{"outcome":"injected"}}"#,
    );
    let second = h.writes();
    assert_eq!(method_count(&second, "_session/steering"), 1, "{second:?}");
    assert!(second[0].contains("\"text\":\"two\""));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":5,"result":{"outcome":"injected"}}"#,
    );
    let s = h.screen();
    assert!(s.queued.is_empty());
    let users: Vec<_> = rows(&s)
        .into_iter()
        .filter_map(|r| match r {
            RowBody::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(users, ["running", "one", "two"]);

    send(&mut h, "after");
    let after = h.writes();
    assert!(after.is_empty(), "waits for the next boundary: {after:?}");
    assert_eq!(h.screen().queued, ["after"]);
}

#[test]
fn a_steer_codex_answers_with_a_new_turn_is_not_sent_again() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    send(&mut h, "running");
    send(&mut h, "late");
    h.writes();
    let key = h.screen().queued_keys[0].clone();
    h.msg(ChatMsg::SendNow(key));
    assert_eq!(method_count(&h.writes(), "_session/steering"), 1);
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":4,"result":{"outcome":"startedNewTurn"}}"#,
    );
    let after = h.writes();
    assert_eq!(method_count(&after, "session/prompt"), 0, "{after:?}");
    let s = h.screen();
    assert!(s.queued.is_empty());
    assert_eq!(user_texts(&s), ["running", "late"]);
}

fn user_texts(s: &ChatScreen) -> Vec<String> {
    rows(s)
        .into_iter()
        .filter_map(|r| match r {
            RowBody::User { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_steer_lost_with_the_connection_or_the_tab_is_held_again_without_its_row() {
    for drop_tab in [false, true] {
        let mut h = Harness::new();
        let (name, generation) = h.live_chat();
        send(&mut h, "running");
        send(&mut h, "steer me");
        h.writes();
        let key = h.screen().queued_keys[0].clone();
        h.msg(ChatMsg::SendNow(key));
        assert_eq!(method_count(&h.writes(), "_session/steering"), 1);
        assert_eq!(user_texts(&h.screen()), ["running", "steer me"]);
        if drop_tab {
            h.run(|chats, now, out| chats.on_dropped(now, out));
        } else {
            h.msg(ChatMsg::Closed {
                name: name.clone(),
                generation,
            });
        }
        let s = h.screen();
        assert_eq!(s.queued, ["steer me"], "drop_tab {drop_tab}");
        assert_eq!(user_texts(&s), ["running"], "drop_tab {drop_tab}");
    }
}

#[test]
fn send_now_steers_at_once_and_an_agent_without_steering_gets_prompts_straight_away() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    send(&mut h, "running");
    h.writes();
    send(&mut h, "first");
    send(&mut h, "urgent");
    let s = h.screen();
    assert_eq!(s.queued_keys.len(), 2);
    h.msg(ChatMsg::SendNow(s.queued_keys[1].clone()));
    let writes = h.writes();
    assert_eq!(method_count(&writes, "_session/steering"), 1, "{writes:?}");
    assert!(writes[0].contains("urgent") && !writes[0].contains("first"));

    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"Method not found"}}"#,
    );
    let writes = h.writes();
    assert_eq!(method_count(&writes, "session/prompt"), 2, "{writes:?}");
    assert!(writes[0].contains("urgent") && writes[1].contains("first"));
    let s = h.screen();
    assert_eq!(s.queued, ["urgent", "first"]);
    assert!(s.queued_keys.iter().all(String::is_empty));
    assert!(
        !rows(&s).iter().any(|r| matches!(r, RowBody::Error(_))),
        "a refused steer is no error row"
    );

    h.feed(&name, generation, &tool_line("in_progress", "tool_call"));
    h.feed(
        &name,
        generation,
        &tool_line("completed", "tool_call_update"),
    );
    send(&mut h, "later");
    let writes = h.writes();
    assert_eq!(method_count(&writes, "_session/steering"), 0);
    assert_eq!(method_count(&writes, "session/prompt"), 1, "{writes:?}");
}

#[test]
fn stop_sends_a_held_message_when_the_turn_ends_and_the_rest_wait() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    send(&mut h, "running");
    send(&mut h, "two");
    send(&mut h, "three");
    h.writes();
    h.msg(ChatMsg::Stop);
    let tag = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Write {
                tag: Some(tag),
                ack: true,
                ..
            } => Some(tag),
            _ => None,
        })
        .expect("an acknowledged cancel");
    h.msg(ChatMsg::Written {
        name: name.clone(),
        generation,
        tag,
    });
    assert!(h.writes().iter().all(|w| !w.contains("session/prompt")));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#,
    );
    let writes = h.writes();
    assert_eq!(method_count(&writes, "session/prompt"), 1, "{writes:?}");
    assert!(writes[0].contains("\"text\":\"two\""));
    assert_eq!(h.screen().queued, ["three"]);
}

#[test]
fn stop_sends_the_queued_messages_as_the_next_prompt() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    send(&mut h, "one");
    send(&mut h, "steer me");
    let s = h.screen();
    h.msg(ChatMsg::SendNow(s.queued_keys[0].clone()));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"Method not found"}}"#,
    );
    for text in ["two", "three"] {
        send(&mut h, text);
    }
    h.writes();
    assert_eq!(h.screen().queued, ["steer me", "two", "three"]);
    h.msg(ChatMsg::Stop);
    let tag = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Write {
                tag: Some(tag),
                ack: true,
                ..
            } => Some(tag),
            _ => None,
        })
        .expect("an acknowledged cancel");
    h.msg(ChatMsg::Written {
        name: name.clone(),
        generation,
        tag,
    });
    let writes = h.writes();
    let resent: Vec<&String> = writes
        .iter()
        .filter(|w| w.contains("session/prompt"))
        .collect();
    assert_eq!(resent.len(), 1, "{writes:?}");
    assert!(
        resent[0].contains(r#""text":"steer me\n\ntwo\n\nthree""#),
        "{writes:?}"
    );
    let users = |s: &ChatScreen| -> Vec<String> {
        rows(s)
            .iter()
            .filter_map(|r| match r {
                RowBody::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    };
    let s = h.screen();
    assert_eq!(
        s.queued,
        ["steer me\n\ntwo\n\nthree"],
        "waits for the stopped turn to end"
    );
    assert_eq!(
        users(&s),
        ["one"],
        "the dropped messages left the transcript"
    );

    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}"#,
    );
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","messageId":"m2","content":{"type":"text","text":"On it"}}}}"#,
    );
    let s = h.screen();
    assert!(s.queued.is_empty());
    assert_eq!(users(&s), ["one", "steer me\n\ntwo\n\nthree"]);
}

#[cfg(debug_assertions)]
#[test]
fn background_commands_notices_and_compaction_reach_the_screen() {
    use super::view::EntryBody;
    let mut h = Harness::new();
    h.chats.dev_sample("claude", t(h.now));
    let s = h.screen();

    assert_eq!(s.tasks.len(), 2);
    assert_eq!(s.tasks[0].title, "bun run dev --port 3000");
    let sample = s.tabs.iter().find(|t| t.name == "sample").unwrap();
    assert_eq!((sample.state, sample.label.as_str()), (5, "2 tasks"));
    let other = s.tabs.iter().find(|t| t.name == "other").unwrap();
    assert_eq!((other.state, other.label.as_str()), (5, "2 tasks"));

    let badges = s
        .rows
        .iter()
        .filter_map(|r| match &r.body {
            RowBody::Tools(entries) => Some(entries),
            _ => None,
        })
        .flatten()
        .filter(|e| {
            matches!(
                e.body,
                EntryBody::Tool {
                    background: true,
                    ..
                }
            )
        })
        .count();
    assert_eq!(badges, 2);
    let severities: Vec<u8> = s
        .rows
        .iter()
        .filter_map(|r| match &r.body {
            RowBody::AgentNotice { severity, .. } => Some(*severity),
            _ => None,
        })
        .collect();
    assert_eq!(severities, [2, 1]);
    assert!(s.rows.iter().any(|r| matches!(
        &r.body,
        RowBody::Compaction { state: 1, summary, open: false, .. } if summary.starts_with("1. Primary")
    )));

    let key = s.tasks[0].key.clone();
    h.msg(ChatMsg::OpenTool(key));
    assert!(h.screen().rows.iter().any(|r| matches!(
        &r.body,
        RowBody::Tools(entries) if entries.iter().any(|e| matches!(e.body, EntryBody::Tool { open: true, .. }))
    )));
}

fn options_json(model: &str, effort: &str) -> String {
    let select = |id: &str, current: &str, values: &[&str]| {
        let choices: Vec<String> = values
            .iter()
            .map(|v| format!(r#"{{"value":"{v}","name":"{v}"}}"#))
            .collect();
        format!(
            r#"{{"id":"{id}","name":"{id}","type":"select","currentValue":"{current}","options":[{}]}}"#,
            choices.join(",")
        )
    };
    format!(
        "[{},{},{}]",
        select("mode", "default", &["default", "plan"]),
        select("model", model, &["default", "opus", "sonnet"]),
        select("effort", effort, &["low", "medium", "high"]),
    )
}

#[test]
fn a_new_chat_sets_the_stored_defaults_one_after_the_other_and_shows_no_error() {
    let mut h = Harness::new();
    let mut defaults = ChatDefaults::default();
    defaults.remember("claude", "model", "opus");
    defaults.remember("claude", "effort", "high");
    defaults.remember("claude", "mode", "plan");
    h.chats.set_defaults(defaults);
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            options_json("default", "medium")
        ),
    );
    let sets = |w: &[String]| -> Vec<String> {
        w.iter()
            .filter(|l| l.contains("session/set_config_option"))
            .cloned()
            .collect()
    };
    let first = sets(&h.writes());
    assert_eq!(first.len(), 1, "one at a time");
    assert!(first[0].contains(r#""configId":"model""#) && first[0].contains(r#""value":"opus""#));
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":{}}}}}"#,
            options_json("opus", "medium")
        ),
    );
    let second = sets(&h.writes());
    assert!(
        second[0].contains(r#""configId":"effort""#) && second[0].contains(r#""value":"high""#)
    );
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":4,"result":{{"configOptions":{}}}}}"#,
            options_json("opus", "high")
        ),
    );
    let third = sets(&h.writes());
    assert!(third[0].contains(r#""configId":"mode""#) && third[0].contains(r#""value":"plan""#));
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":5,"error":{"code":-32602,"message":"nope"}}"#,
    );
    h.settle();
    assert!(sets(&h.writes()).is_empty());
    assert!(
        h.remembered.is_empty(),
        "applying a default is not a user choice"
    );
    assert_eq!(h.screen().composer.banner, "");
}

fn start_with_defaults(h: &mut Harness, stored: &[(&str, &str)]) -> (String, u64) {
    let mut defaults = ChatDefaults::default();
    for (id, value) in stored {
        defaults.remember("claude", id, value);
    }
    h.chats.set_defaults(defaults);
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            options_json("default", "medium")
        ),
    );
    h.settle();
    (name, generation)
}

#[test]
fn a_user_change_of_the_option_being_applied_is_not_taken_for_the_default() {
    let mut h = Harness::new();
    let (name, generation) = start_with_defaults(&mut h, &[("model", "opus")]);
    assert!(h.writes()[0].contains(r#""value":"opus""#));
    h.msg(ChatMsg::ControlsChoose {
        id: "model".into(),
        value: "sonnet".into(),
    });
    assert!(h.writes()[0].contains(r#""value":"sonnet""#));
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":{}}}}}"#,
            options_json("opus", "medium")
        ),
    );
    assert!(
        h.remembered.is_empty(),
        "the default is not a user choice: {:?}",
        h.remembered
    );
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":4,"result":{{"configOptions":{}}}}}"#,
            options_json("sonnet", "medium")
        ),
    );
    assert_eq!(
        h.remembered,
        vec![("model".to_string(), "sonnet".to_string())]
    );
    assert_eq!(h.screen().composer.banner, "");
}

#[test]
fn a_default_is_not_sent_over_an_option_the_user_changed_during_the_chain() {
    let mut h = Harness::new();
    let (name, generation) = start_with_defaults(&mut h, &[("model", "opus"), ("effort", "high")]);
    h.writes();
    h.msg(ChatMsg::ControlsChoose {
        id: "effort".into(),
        value: "low".into(),
    });
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":{}}}}}"#,
            options_json("opus", "medium")
        ),
    );
    let after = h.writes();
    assert!(
        after
            .iter()
            .all(|l| !l.contains("session/set_config_option")),
        "{after:?}"
    );
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":4,"result":{{"configOptions":{}}}}}"#,
            options_json("opus", "low")
        ),
    );
    assert_eq!(
        h.remembered,
        vec![("effort".to_string(), "low".to_string())]
    );
}

#[test]
fn a_confirmed_user_change_is_remembered_but_an_unconfirmed_one_is_not() {
    let mut h = Harness::new();
    let name = h.new_chat();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            options_json("default", "medium")
        ),
    );
    h.settle();
    assert!(h.writes().is_empty());
    h.msg(ChatMsg::ControlsChoose {
        id: "model".into(),
        value: "sonnet".into(),
    });
    assert!(h.writes()[0].contains("session/set_config_option"));
    assert!(h.remembered.is_empty(), "not before the agent confirms");
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":{}}}}}"#,
            options_json("sonnet", "medium")
        ),
    );
    assert_eq!(
        h.remembered,
        vec![("model".to_string(), "sonnet".to_string())]
    );
    h.msg(ChatMsg::ControlsChoose {
        id: "effort".into(),
        value: "low".into(),
    });
    h.writes();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"no"}}"#,
    );
    assert_eq!(h.remembered.len(), 1);
}

#[test]
fn joining_or_resuming_a_chat_sets_no_defaults() {
    let mut h = Harness::new();
    let mut defaults = ChatDefaults::default();
    defaults.remember("claude", "model", "opus");
    h.chats.set_defaults(defaults);
    h.exec(
        |t| *t == ExecTag::Status,
        r#"{"name":"chat-a","state":"running","logBytes":10,"cwd":"/home/sam/web","created":100,"turn":"idle","multiClient":true}"#,
    );
    h.msg(ChatMsg::Select("chat-a".into()));
    let (name, generation, writes) = h.open_stream();
    assert!(writes.is_empty(), "{writes:?}");
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":"other-2","result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            options_json("default", "medium")
        ),
    );
    h.settle();
    assert!(h.writes().is_empty(), "a joined chat keeps its own options");
}

fn select_json(id: &str, name: &str, current: &str, values: &[&str]) -> String {
    let choices: Vec<String> = values
        .iter()
        .map(|v| format!(r#"{{"value":"{v}","name":"{v}"}}"#))
        .collect();
    format!(
        r#"{{"id":"{id}","name":"{name}","type":"select","currentValue":"{current}","options":[{}]}}"#,
        choices.join(",")
    )
}

fn codex_options_json(effort: &str) -> String {
    format!(
        "[{},{},{}]",
        select_json("model", "Model", "gpt", &["gpt", "gpt-mini"]),
        select_json(
            "reasoning_effort",
            "Reasoning effort",
            effort,
            &["low", "medium", "high"]
        ),
        select_json("mode", "Mode", "agent", &["read-only", "agent"]),
    )
}

impl Harness {
    /// A New chat on `agent` in `~/proj`, started through the host checks.
    fn new_chat_on(&mut self, agent: &str) -> String {
        self.run(|c, now, out| c.open_new_chat(0, "~/proj".into(), now, out));
        self.msg(ChatMsg::NewChatAgent(agent.into()));
        self.msg(ChatMsg::NewChatStart);
        self.exec(|t| matches!(t, ExecTag::NewChat { .. }), CHECK_OK);
        self.exec(|t| matches!(t, ExecTag::NewChat { .. }), "/home/sam");
        self.exec(
            |t| {
                matches!(
                    t,
                    ExecTag::NewChat {
                        step: newchat::Step::Validate,
                        ..
                    }
                )
            },
            "__TETHER_FOLDER__\0ready\0/home/sam/proj\0",
        );
        self.chats.active().unwrap().to_string()
    }

    fn dialog(&mut self) -> super::view::NewChatView {
        self.screen().new_chat.expect("the dialog is open")
    }
}

#[test]
fn a_codex_chat_spawns_codex_is_recorded_and_wears_its_mark() {
    let mut h = Harness::new();
    let name = h.new_chat_on("codex");
    let jobs = h.take();
    let (_, _, command) = h.dial_of(&jobs).expect("a dial");
    assert!(
        command.contains("--spawn 'npx -y @agentclientprotocol/codex-acp@2.3.0'"),
        "{command}"
    );
    assert_eq!(h.files.agent(&name).as_deref(), Some("codex"));
    let screen = h.screen();
    assert_eq!(screen.tabs[0].agent, 1);
    assert_eq!(screen.header.agent_label, "Codex");
}

#[test]
fn the_next_dialog_opens_on_the_agent_picked_last() {
    let mut h = Harness::new();
    h.run(|c, now, out| c.open_new_chat(0, "~".into(), now, out));
    assert_eq!(h.dialog().agent, 0);
    h.msg(ChatMsg::NewChatCancel);
    let mut out = Out::default();
    h.chats
        .set_options_cache(Default::default(), "devbox.local:22", "opencode");
    h.chats.open_new_chat(0, "~".into(), t(h.now), &mut out);
    assert_eq!(h.dialog().agent, 2);
    h.msg(ChatMsg::NewChatCancel);
    h.msg(ChatMsg::NewChatCancel);
    h.run(|c, now, out| c.open_new_chat(0, "~".into(), now, out));
    h.msg(ChatMsg::NewChatAgent("codex".into()));
    h.msg(ChatMsg::NewChatStart);
    h.exec(|t| matches!(t, ExecTag::NewChat { .. }), CHECK_OK);
    h.exec(|t| matches!(t, ExecTag::NewChat { .. }), "/home/sam");
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::NewChat {
                    step: newchat::Step::Validate,
                    ..
                }
            )
        },
        "__TETHER_FOLDER__\0ready\0/home/sam/proj\0",
    );
    h.run(|c, now, out| c.open_new_chat(0, "~".into(), now, out));
    assert_eq!(h.dialog().agent, 1, "Codex was the last one started");
}

#[test]
fn continuing_lists_the_picked_agents_conversations_and_reloads_on_a_change() {
    let mut h = Harness::new();
    h.run(|c, now, out| c.open_new_chat(1, "/srv/app".into(), now, out));
    let command = |jobs: Vec<ChatJob>| {
        jobs.into_iter().rev().find_map(|j| match j {
            ChatJob::Exec {
                tag: ExecTag::NewChat { .. },
                command,
            } => Some(command),
            _ => None,
        })
    };
    let first = command(h.take()).expect("a listing");
    assert!(first.contains("sessions '/srv/app'") && !first.contains("--agent-cmd"));
    h.msg(ChatMsg::NewChatAgent("opencode".into()));
    let second = command(h.take()).expect("a reload");
    assert!(
        second.contains(r#"--agent-cmd 'PATH="$HOME/.opencode/bin:$PATH" opencode acp'"#),
        "{second}"
    );
    h.msg(ChatMsg::NewChatAgent("opencode".into()));
    assert!(
        command(h.take()).is_none(),
        "the same agent changes nothing"
    );
}

#[test]
fn the_sign_in_row_names_each_agents_own_command() {
    for (agent, command) in [
        ("claude", "run claude to sign in"),
        ("codex", "run codex login to sign in"),
        ("opencode", "run opencode auth login to sign in"),
    ] {
        let mut h = Harness::new();
        let name = h.new_chat_on(agent);
        let (_, generation, _) = h.open_stream();
        h.feed(
            &name,
            generation,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
        );
        h.writes();
        h.feed(
            &name,
            generation,
            r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}"#,
        );
        h.settle();
        let s = h.screen();
        assert!(
            matches!(rows(&s).last(), Some(RowBody::SignedOut { message, .. }) if message.contains(command)),
            "{agent}: {:?}",
            rows(&s).last()
        );
    }
}

#[test]
fn chats_this_device_did_not_start_take_their_agent_from_the_hosts_report() {
    let mut h = Harness::new();
    let lines = [
        r#"{"name":"chat-aaaaaa","state":"running","cwd":"/srv/a","spawn":"opencode acp","created":1}"#,
        r#"{"name":"chat-bbbbbb","state":"running","cwd":"/srv/b","created":2}"#,
        r#"{"name":"chat-cccccc","state":"running","cwd":"/srv/c","spawn":"mystery --acp","created":3}"#,
    ];
    h.exec(|t| *t == ExecTag::Status, &lines.join("\n"));
    let screen = h.screen();
    let agents: Vec<i8> = screen.tabs.iter().map(|t| t.agent).collect();
    assert_eq!(agents, [2, 0, -1]);
}

#[test]
fn a_settled_session_reports_its_options_once_for_the_new_chat_dialog() {
    let mut h = Harness::new();
    let name = h.new_chat_on("codex");
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            codex_options_json("medium")
        ),
    );
    assert!(h.seen.is_empty(), "not while the link is still catching up");
    h.settle();
    h.settle();
    assert_eq!(h.seen.len(), 1);
    assert_eq!(h.seen[0].0, "codex");
    let ids: Vec<_> = h.seen[0].1.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["model", "reasoning_effort", "mode"]);
}

#[test]
fn the_dialogs_picks_are_applied_and_the_confirmed_ones_become_that_agents_defaults() {
    let mut h = Harness::new();
    let cached = vec![
        devsample_option("model", "Model", "gpt", &["gpt", "gpt-mini"]),
        devsample_option(
            "reasoning_effort",
            "Reasoning effort",
            "medium",
            &["low", "medium", "high"],
        ),
        devsample_option("mode", "Mode", "agent", &["read-only", "agent"]),
    ];
    assert!(h.chats.cache_options("codex", &cached));
    h.run(|c, now, out| c.open_new_chat(0, "~/proj".into(), now, out));
    h.msg(ChatMsg::NewChatAgent("codex".into()));
    let dialog = h.dialog();
    assert_eq!(dialog.summary, "gpt \u{b7} medium \u{b7} agent");
    assert_eq!(dialog.menus.len(), 3);
    h.msg(ChatMsg::NewChatPick {
        id: "reasoning_effort".into(),
        value: "high".into(),
    });
    let dialog = h.dialog();
    assert!(dialog.menus[1].changed && !dialog.menus[0].changed);
    h.msg(ChatMsg::NewChatStart);
    h.exec(|t| matches!(t, ExecTag::NewChat { .. }), CHECK_OK);
    h.exec(|t| matches!(t, ExecTag::NewChat { .. }), "/home/sam");
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::NewChat {
                    step: newchat::Step::Validate,
                    ..
                }
            )
        },
        "__TETHER_FOLDER__\0ready\0/home/sam/proj\0",
    );
    let name = h.chats.active().unwrap().to_string();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            codex_options_json("medium")
        ),
    );
    let writes = h.writes();
    let set: Vec<_> = writes
        .iter()
        .filter(|l| l.contains("session/set_config_option"))
        .collect();
    assert_eq!(set.len(), 1, "{writes:?}");
    assert!(
        set[0].contains(r#""configId":"reasoning_effort""#) && set[0].contains(r#""value":"high""#)
    );
    assert!(h.remembered.is_empty(), "not before the agent confirms");
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":{}}}}}"#,
            codex_options_json("high")
        ),
    );
    assert_eq!(
        h.remembered,
        vec![("reasoning_effort".to_string(), "high".to_string())]
    );
}

#[test]
fn reset_applies_nothing_to_the_new_chat() {
    let mut h = Harness::new();
    let mut stored = ChatDefaults::default();
    stored.remember("codex", "reasoning_effort", "high");
    h.chats.set_defaults(stored);
    let cached = vec![devsample_option(
        "reasoning_effort",
        "Reasoning effort",
        "medium",
        &["low", "medium", "high"],
    )];
    h.chats.cache_options("codex", &cached);
    h.run(|c, now, out| c.open_new_chat(0, "~/proj".into(), now, out));
    h.msg(ChatMsg::NewChatAgent("codex".into()));
    assert_eq!(h.dialog().menus[0].value_name, "high");
    h.msg(ChatMsg::NewChatReset);
    assert_eq!(h.dialog().summary, "Codex's defaults");
    h.msg(ChatMsg::NewChatStart);
    h.exec(|t| matches!(t, ExecTag::NewChat { .. }), CHECK_OK);
    h.exec(|t| matches!(t, ExecTag::NewChat { .. }), "/home/sam");
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::NewChat {
                    step: newchat::Step::Validate,
                    ..
                }
            )
        },
        "__TETHER_FOLDER__\0ready\0/home/sam/proj\0",
    );
    let name = h.chats.active().unwrap().to_string();
    let (_, generation, _) = h.open_stream();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
    );
    h.writes();
    h.feed(
        &name,
        generation,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{}}}}}"#,
            codex_options_json("medium")
        ),
    );
    assert!(
        h.writes()
            .iter()
            .all(|l| !l.contains("session/set_config_option"))
    );
}

fn devsample_option(
    id: &str,
    name: &str,
    current: &str,
    values: &[&str],
) -> tether_core::acp::message::ConfigOption {
    use tether_core::acp::message::{ConfigChoice, ConfigOption};
    ConfigOption {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        category: None,
        current_value: current.into(),
        choices: values
            .iter()
            .map(|v| ConfigChoice {
                value: (*v).into(),
                name: (*v).into(),
                description: String::new(),
            })
            .collect(),
    }
}

#[test]
fn the_dialog_dims_the_agents_the_host_cannot_run_and_will_not_pick_them() {
    let mut h = Harness::new();
    h.run(|c, now, out| c.open_new_chat(0, "~".into(), now, out));
    h.exec(
        |t| matches!(t, ExecTag::AgentProbe),
        "tether=found\nversion={\"name\":\"tether\",\"protocol\":1}\nnode=ok\nopencode=missing\ncopilot=missing\n",
    );
    let dialog = h.dialog();
    assert_eq!(dialog.unavailable, [false, false, true, true, false]);
    assert_eq!(dialog.error, "");
    h.msg(ChatMsg::NewChatAgent("copilot".into()));
    let dialog = h.dialog();
    assert_eq!(dialog.agent, 0, "the pick is refused");
    assert!(
        dialog.error.contains("Copilot CLI on devbox.local"),
        "{}",
        dialog.error
    );
    h.msg(ChatMsg::NewChatAgent("codex".into()));
    let dialog = h.dialog();
    assert_eq!(dialog.agent, 1);
    assert_eq!(dialog.error, "");
}

#[test]
fn a_dialog_opening_on_an_agent_the_host_lacks_says_why() {
    let mut h = Harness::new();
    h.chats
        .set_options_cache(Default::default(), "devbox.local:22", "opencode");
    h.run(|c, now, out| c.open_new_chat(0, "~".into(), now, out));
    h.exec(
        |t| matches!(t, ExecTag::AgentProbe),
        "tether=found\nversion={\"name\":\"tether\",\"protocol\":1}\nnode=missing\nopencode=missing\n",
    );
    let dialog = h.dialog();
    assert_eq!(dialog.unavailable, [true, true, true, false, true]);
    assert!(
        dialog.error.contains("Install opencode"),
        "{}",
        dialog.error
    );
    h.msg(ChatMsg::NewChatMode(1));
    h.msg(ChatMsg::NewChatMode(0));
    assert!(
        h.dialog().error.contains("Install opencode"),
        "a mode change keeps the reason"
    );
}

// MARK: Workflows

const WORKFLOW_LAUNCH: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"toolu_w","title":"Workflow","kind":"other","status":"completed","_meta":{"claudeCode":{"toolName":"Workflow"}}}}}"#;

fn workflow_line(status: &str) -> String {
    let (agent, tail) = if status == "running" {
        ("running", String::new())
    } else {
        (
            "stopped",
            r#","summary":"Stopped early","endedAt":100"#.into(),
        )
    };
    format!(
        r#"{{"toolCallId":"toolu_w","runId":"wf_x","title":"review","status":"{status}","startedAt":10,"phases":[{{"title":"Scan","agents":[{{"label":"a","state":"done","startedAt":10,"endedAt":50}},{{"label":"b","state":"{agent}","startedAt":20}}]}},{{"title":"Merge","agents":[]}}]{tail}}}"#
    )
}

fn workflow_asks(h: &mut Harness) -> Vec<(ExecTag, String)> {
    let jobs = h.take();
    let mut asks = Vec::new();
    for job in jobs {
        match job {
            ChatJob::Exec {
                tag: tag @ ExecTag::Workflows { .. },
                command,
            } => asks.push((tag, command)),
            other => h.jobs.push(other),
        }
    }
    asks
}

fn tick_for(h: &mut Harness, ms: u64) {
    h.now += ms;
    h.run(|c, now, out| c.on_tick(now, out));
}

fn workflow_chat(h: &mut Harness) -> (String, u64) {
    let (name, generation) = h.live_chat();
    h.feed(&name, generation, WORKFLOW_LAUNCH);
    (name, generation)
}

fn answer_workflows(h: &mut Harness, tag: ExecTag, output: &str) {
    h.msg(ChatMsg::ExecDone {
        tag,
        result: Ok(output.to_string()),
    });
}

/// The state of the first tool entry on screen.
fn first_tool_state(s: &ChatScreen) -> Option<super::view::ToolState> {
    s.rows.iter().find_map(|r| match &r.body {
        RowBody::Tools(entries) => entries.iter().find_map(|e| match &e.body {
            super::view::EntryBody::Tool { state, .. } => Some(*state),
            _ => None,
        }),
        _ => None,
    })
}

#[test]
fn a_workflow_call_is_polled_with_the_quoted_session_id_until_the_host_reports_its_end() {
    use super::view::ToolState;
    let mut h = Harness::new();
    workflow_chat(&mut h);
    tick_for(&mut h, 10);
    let mut asks = workflow_asks(&mut h);
    assert_eq!(asks.len(), 1);
    let (tag, command) = asks.remove(0);
    assert!(
        command.contains("tether acp workflows --session 's1' --json 2>&1"),
        "{command}"
    );
    tick_for(&mut h, 10);
    assert!(workflow_asks(&mut h).is_empty(), "one ask at a time");

    answer_workflows(&mut h, tag, &workflow_line("running"));
    let s = h.screen();
    assert_eq!(s.workflows.len(), 1);
    assert_eq!(
        s.workflows[0].text,
        "review \u{00B7} Scan \u{00B7} 1/2 agents"
    );
    assert_eq!(first_tool_state(&s), Some(ToolState::Running));

    tick_for(&mut h, 4000);
    assert!(workflow_asks(&mut h).is_empty(), "not before the interval");
    tick_for(&mut h, 1500);
    let (tag, _) = workflow_asks(&mut h).remove(0);
    answer_workflows(&mut h, tag, &workflow_line("completed"));
    let s = h.screen();
    assert!(s.workflows.is_empty());
    assert_eq!(first_tool_state(&s), Some(ToolState::Done));
    tick_for(&mut h, 60_000);
    assert!(
        workflow_asks(&mut h).is_empty(),
        "no more asks once the run is over"
    );
}

#[test]
fn a_killed_run_reads_failed_and_its_sheet_shows_stopped_agents_and_the_summary() {
    use super::view::ToolState;
    let mut h = Harness::new();
    workflow_chat(&mut h);
    tick_for(&mut h, 10);
    let (tag, _) = workflow_asks(&mut h).remove(0);
    answer_workflows(&mut h, tag, &workflow_line("killed"));
    let s = h.screen();
    assert!(s.workflows.is_empty());
    assert_eq!(first_tool_state(&s), Some(ToolState::Failed));
    let key = s
        .rows
        .iter()
        .find_map(|r| match &r.body {
            RowBody::Tools(entries) => entries.first().map(|e| e.key.clone()),
            _ => None,
        })
        .expect("the Workflow row");

    h.msg(ChatMsg::Toggle(key));
    let sheet = h
        .screen()
        .workflow
        .expect("tapping the row opens the sheet");
    assert_eq!(sheet.status, "killed");
    assert_eq!(sheet.state, 2);
    assert_eq!(sheet.summary, "Stopped early");
    assert_eq!(sheet.counts, "1/2 agents");
    assert_eq!(sheet.phases[0].agents[1].state, 2);
    assert_eq!(
        sheet.phases[0].agents[1].elapsed, "",
        "a stopped agent has no clock"
    );
    assert!(sheet.phases[1].agents.is_empty());
    h.msg(ChatMsg::Escape);
    assert!(h.screen().workflow.is_none());
}

#[test]
fn the_strip_opens_the_sheet_and_escape_closes_it_before_other_overlays() {
    let mut h = Harness::new();
    workflow_chat(&mut h);
    tick_for(&mut h, 10);
    let (tag, _) = workflow_asks(&mut h).remove(0);
    answer_workflows(&mut h, tag, &workflow_line("running"));
    let call = h.screen().workflows[0].call_id.clone();
    h.msg(ChatMsg::Controls);
    h.msg(ChatMsg::OpenWorkflow(call));
    let s = h.screen();
    let sheet = s.workflow.expect("the sheet");
    assert_eq!(sheet.state, 0);
    assert_eq!(sheet.phases[0].agents[1].state, 0);
    assert!(s.controls.is_some());
    h.msg(ChatMsg::Escape);
    let s = h.screen();
    assert!(s.workflow.is_none());
    assert!(s.controls.is_some());
}

#[test]
fn a_run_the_host_does_not_list_says_so_in_its_sheet() {
    let mut h = Harness::new();
    workflow_chat(&mut h);
    h.msg(ChatMsg::OpenWorkflow("toolu_w".into()));
    let sheet = h.screen().workflow.unwrap();
    assert!(sheet.missing);
}

#[test]
fn a_chat_without_a_workflow_call_never_asks() {
    let mut h = Harness::new();
    h.live_chat();
    tick_for(&mut h, 10_000);
    assert!(workflow_asks(&mut h).is_empty());
}

#[test]
fn an_old_host_is_asked_once_and_the_row_keeps_what_acp_said() {
    use super::view::ToolState;
    let mut h = Harness::new();
    workflow_chat(&mut h);
    tick_for(&mut h, 10);
    let (tag, _) = workflow_asks(&mut h).remove(0);
    answer_workflows(&mut h, tag, "tether: unknown acp command \"workflows\"");
    tick_for(&mut h, 60_000);
    assert!(workflow_asks(&mut h).is_empty());
    let s = h.screen();
    assert!(s.workflows.is_empty());
    assert_eq!(first_tool_state(&s), Some(ToolState::Done));
}

#[test]
fn polling_stops_when_the_chat_leaves_the_front_and_an_old_answer_is_dropped() {
    let mut h = Harness::new();
    let (name, _) = workflow_chat(&mut h);
    tick_for(&mut h, 10);
    let (stale, _) = workflow_asks(&mut h).remove(0);
    h.run(|c, now, out| c.leave_active(now, out));
    h.take();
    tick_for(&mut h, 30_000);
    assert!(
        workflow_asks(&mut h).is_empty(),
        "nothing is asked from the background"
    );
    answer_workflows(&mut h, stale, &workflow_line("running"));
    assert!(
        h.chats.sessions[&name].workflows.runs().is_empty(),
        "an answer for the older dial changes nothing"
    );
}

#[test]
fn a_dropped_connection_stops_the_polling() {
    let mut h = Harness::new();
    workflow_chat(&mut h);
    tick_for(&mut h, 10);
    assert_eq!(workflow_asks(&mut h).len(), 1);
    h.run(|c, now, out| c.on_dropped(now, out));
    tick_for(&mut h, 30_000);
    assert!(workflow_asks(&mut h).is_empty());
}

#[test]
fn only_a_running_run_ticks_the_open_sheet_each_second() {
    for (status, ticks) in [("running", true), ("killed", false)] {
        let mut h = Harness::new();
        workflow_chat(&mut h);
        tick_for(&mut h, 10);
        let (tag, _) = workflow_asks(&mut h).remove(0);
        answer_workflows(&mut h, tag, &workflow_line(status));
        h.msg(ChatMsg::OpenWorkflow("toolu_w".into()));
        tick_for(&mut h, 2000);
        h.chats.dirty = false;
        tick_for(&mut h, 1100);
        assert_eq!(h.chats.dirty, ticks, "{status}");
    }
}

#[test]
fn an_unchanged_answer_neither_redraws_nor_marks_the_chat_changed() {
    let mut h = Harness::new();
    let (name, _) = workflow_chat(&mut h);
    tick_for(&mut h, 10);
    let (tag, _) = workflow_asks(&mut h).remove(0);
    answer_workflows(&mut h, tag, &workflow_line("running"));
    tick_for(&mut h, 5100);
    let (tag, _) = workflow_asks(&mut h).remove(0);
    h.screen();
    let rev = h.chats.sessions[&name].changed_since_shown();
    h.chats.dirty = false;
    h.msg(ChatMsg::ExecDone {
        tag,
        result: Ok(workflow_line("running")),
    });
    assert!(!h.chats.dirty);
    assert_eq!(h.chats.sessions[&name].changed_since_shown(), rev);
}

#[test]
fn the_sample_shows_a_running_and_an_ended_workflow() {
    for (kind, running) in [("running", true), ("ended", false)] {
        let mut h = Harness::new();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        h.chats.dev_sample("claude", t(h.now));
        let sample = h.chats.sessions.get_mut("sample").unwrap();
        sample
            .workflows
            .set_runs(devsample::workflow_runs(kind, wall));
        h.msg(ChatMsg::OpenWorkflow(devsample::WORKFLOW_CALL.into()));
        let s = h.screen();
        assert_eq!(s.workflows.len(), usize::from(running));
        let sheet = s.workflow.unwrap();
        assert_eq!(sheet.state, if running { 0 } else { 2 });
    }
}

#[test]
fn project_sidebar_keeps_pinned_chats_in_their_project_and_archived_waiting_chats_discoverable() {
    let mut h = Harness::new();
    h.exec(|t|*t==ExecTag::Status,concat!(
        r#"{"name":"p","state":"running","cwd":"/srv/a","created":1,"pinned":true,"customTitle":"Pinned title"}"#,"\n",
        r#"{"name":"w","state":"running","cwd":"/srv/b","created":2,"archived":true,"turn":"waiting"}"#,"\n",
        r#"{"name":"a","state":"ended","cwd":"/srv/a","created":3,"archived":true}"#));
    let s = h.screen();
    assert_eq!(sections(&s), ["Needs you · archived", "  w", "a", "  p"]);
    assert!(
        s.sidebar
            .iter()
            .find(|r| r.tab.as_ref().is_some_and(|t| t.name == "p"))
            .unwrap()
            .pinned
    );
    h.msg(ChatMsg::Archived(true));
    let s = h.screen();
    assert!(
        s.sidebar
            .iter()
            .filter_map(|r| r.tab.as_ref())
            .any(|t| t.name == "a")
    );
}

#[test]
fn archiving_does_not_issue_a_kill_and_restoring_uses_metadata() {
    let mut h = Harness::new();
    h.take();
    h.msg(ChatMsg::Archive("chat".into()));
    let jobs = h.take();
    assert!(jobs.iter().any(|j|matches!(j,ChatJob::Exec{tag:ExecTag::Organize{name},command} if name=="chat" && command.contains("archived"))));
    assert!(!jobs.iter().any(|j| matches!(
        j,
        ChatJob::Exec {
            tag: ExecTag::Kill { .. },
            ..
        }
    )));
    h.msg(ChatMsg::Restore("chat".into()));
    assert!(h.take().iter().any(|j|matches!(j,ChatJob::Exec{tag:ExecTag::Organize{..},command} if command.contains("false"))));
}

#[test]
fn usage_polling_is_bounded_and_hidden_sidebar_never_polls() {
    let mut h = Harness::new();
    h.take();
    h.chats.usage_loading = false;
    h.chats.usage_asked = Some(t(0));
    h.run(|c, _, out| c.on_tick(t(59999), out));
    assert!(!h.take().iter().any(|j| matches!(
        j,
        ChatJob::Exec {
            tag: ExecTag::Usage,
            ..
        }
    )));
    h.chats.usage_visible = false;
    h.run(|c, _, out| c.on_tick(t(60001), out));
    assert!(!h.take().iter().any(|j| matches!(
        j,
        ChatJob::Exec {
            tag: ExecTag::Usage,
            ..
        }
    )));
    h.chats.usage_visible = true;
    h.run(|c, _, out| c.on_tick(t(60001), out));
    assert_eq!(
        h.take()
            .iter()
            .filter(|j| matches!(
                j,
                ChatJob::Exec {
                    tag: ExecTag::Usage,
                    ..
                }
            ))
            .count(),
        1
    );
}

#[test]
fn subscription_rows_hide_inactive_accounts_and_keep_monthly_and_stale_details() {
    let mut h = Harness::new();
    assert!(h.screen().usage.is_empty());
    h.msg(ChatMsg::ExecDone {
        tag: ExecTag::Usage,
        result: Ok(r#"{"claude":{"fiveHour":{"usedPercent":0,"resetsAt":1800000000},"updatedAt":1000},"codex":{"active":false,"fiveHour":{"usedPercent":40,"resetsAt":1800000000}},"opencode":{"active":true,"fiveHour":{"usedPercent":28,"resetsAt":1800000000},"monthly":{"usedPercent":63,"resetsAt":1800000000},"updatedAt":1000}}"#.into()),
    });
    let screen = h.screen();
    assert_eq!(
        screen
            .usage
            .iter()
            .map(|u| u.provider.as_str())
            .collect::<Vec<_>>(),
        ["Claude", "Go"]
    );
    assert_eq!(screen.usage[0].windows[0].used, Some(0.0));
    assert_eq!(screen.usage[0].windows[1].used, None);
    assert_eq!(screen.usage[1].windows[2].used, Some(63.0));
    h.msg(ChatMsg::ExecDone {
        tag: ExecTag::Usage,
        result: Err(ConnectError::Transport("offline".into())),
    });
    let stale = h.screen();
    assert_eq!(stale.usage.len(), 2);
    assert!(stale.usage.iter().all(|u| u.stale));
}

#[test]
fn copilot_is_a_monthly_credit_row_without_fake_five_hour_or_weekly_limits() {
    let mut h = Harness::new();
    h.msg(ChatMsg::ExecDone {
        tag: ExecTag::Usage,
        result: Ok(r#"{"copilot":{"active":true,"monthlyMeter":{"used":0.25,"limit":null,"unit":"credits","resetsAt":1800000000},"updatedAt":1000}}"#.into()),
    });
    let screen = h.screen();
    assert_eq!(screen.usage.len(), 1);
    let copilot = &screen.usage[0];
    assert_eq!(copilot.provider, "Copilot");
    assert_eq!(copilot.agent, 3);
    assert_eq!(copilot.windows.len(), 1);
    assert_eq!(copilot.windows[0].short_window, "Month");
    assert_eq!(copilot.windows[0].value, "0.25 credits");
    assert_eq!(copilot.windows[0].used, None);
    h.msg(ChatMsg::ExecDone {
        tag: ExecTag::Usage,
        result: Err(ConnectError::Transport("offline".into())),
    });
    assert!(h.screen().usage[0].stale);
}

#[test]
fn creating_a_branch_preserves_original_and_opens_distinct_unsent_draft() {
    let mut h = Harness::new();
    let (parent, _) = h.live_chat();
    h.msg(ChatMsg::DraftEdited {
        text: "original prompt".into(),
        cursor_byte: 15,
    });
    h.msg(ChatMsg::Send);
    let id = h
        .chats
        .active_session()
        .unwrap()
        .state()
        .items
        .iter()
        .find(|i| matches!(i.kind, tether_core::acp::reducer::ItemKind::User { .. }))
        .unwrap()
        .id;
    h.take();
    h.msg(ChatMsg::Branch(format!("item:{id}")));
    assert!(h.screen().branch.is_some());
    h.msg(ChatMsg::BranchCreate {
        title: "Alternative".into(),
        prompt: "edited prompt".into(),
    });
    assert_eq!(
        h.chats.active(),
        Some(parent.as_str()),
        "parent stays active before metadata acknowledgement"
    );
    let child_name = h.chats.pending_branch.as_ref().unwrap().0.clone();
    h.exec(|tag|matches!(tag,ExecTag::Organize{name} if name==&child_name),r#"{"title":"Alternative","pinned":false,"archived":false,"parent":{"name":"source","title":"Original","method":"copy"}}"#);
    let child = h.chats.active().unwrap().to_string();
    assert_ne!(child, parent);
    assert_eq!(h.chats.active_session().unwrap().draft, "edited prompt");
    assert_eq!(h.files.branch(&child).unwrap().parent.name, parent);
    assert!(h.chats.sessions.get(&parent).unwrap().state().items.iter().any(|i|matches!(&i.kind,tether_core::acp::reducer::ItemKind::User{text,..} if text=="original prompt")));
    assert!(
        !h.writes().iter().any(|s| s.contains("session/prompt")),
        "create must not send the prompt"
    );
}

#[test]
fn first_branch_seed_write_blocks_overlap_and_failure_keeps_explicit_retry() {
    use tether_core::acp::organization::{Branch, Parent};
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.take();
    h.chats.sessions.get_mut(&name).unwrap().branch = Some(Branch {
        parent: Parent {
            name: "parent".into(),
            title: "Parent".into(),
            method: "copy".into(),
        },
        context: "Earlier context".into(),
        draft: "first".into(),
    });
    h.msg(ChatMsg::DraftEdited {
        text: "first".into(),
        cursor_byte: 5,
    });
    h.msg(ChatMsg::Send);
    let tag = h
        .take()
        .into_iter()
        .find_map(|j| match j {
            ChatJob::Write {
                tag: Some(tag),
                ack: true,
                ..
            } => Some(tag),
            _ => None,
        })
        .expect("first seed write requests acknowledgement");
    assert!(!h.chats.active_session().unwrap().can_send());
    h.msg(ChatMsg::DraftEdited {
        text: "second".into(),
        cursor_byte: 6,
    });
    h.msg(ChatMsg::Send);
    assert!(
        h.writes().is_empty(),
        "second prompt must wait for first send outcome"
    );
    h.msg(ChatMsg::WriteFailed {
        name: name.clone(),
        generation,
        tag,
    });
    assert!(h.chats.active_session().unwrap().can_send());
    assert_eq!(h.files.outbox(&name)[0].text, "first");
    let retry = h.chats.active_session().unwrap().outbox.persisted()[0].id;
    h.msg(ChatMsg::Retry(retry.to_string()));
    assert!(
        h.writes()
            .iter()
            .any(|wire| wire.contains("tether/branchContext")),
        "explicit retry keeps the context"
    );
}

#[test]
fn branch_metadata_failure_keeps_parent_and_editable_prompt_without_spawning() {
    let mut h = Harness::new();
    let (parent, _) = h.live_chat();
    h.take();
    h.msg(ChatMsg::DraftEdited {
        text: "original".into(),
        cursor_byte: 8,
    });
    h.msg(ChatMsg::Send);
    h.take();
    let id = h
        .chats
        .active_session()
        .unwrap()
        .state()
        .items
        .iter()
        .find(|i| matches!(i.kind, tether_core::acp::reducer::ItemKind::User { .. }))
        .unwrap()
        .id;
    h.msg(ChatMsg::Branch(format!("item:{id}")));
    h.msg(ChatMsg::BranchCreate {
        title: "Alternative".into(),
        prompt: "edited".into(),
    });
    let child = h.chats.pending_branch.as_ref().unwrap().0.clone();
    h.exec(
        |tag| matches!(tag,ExecTag::Organize{name} if name==&child),
        "unknown acp command organize",
    );
    assert_eq!(h.chats.active(), Some(parent.as_str()));
    assert!(h.chats.pending_branch.is_none());
    assert_eq!(
        h.chats.branch_dialog.as_ref().unwrap().branch.draft,
        "edited"
    );
    assert!(
        !h.take().iter().any(|j| matches!(j, ChatJob::Dial { .. })),
        "failed organization never spawns a child"
    );
    assert!(!h.chats.organization_error.is_empty());
    h.msg(ChatMsg::Escape);
    assert!(h.chats.branch_dialog.is_none());
    assert!(
        h.chats.organization_error.is_empty(),
        "escape leaves no stray error dialog"
    );
}

#[test]
fn dropping_while_a_branch_is_pending_keeps_the_dialog_for_a_retry() {
    let mut h = Harness::new();
    let (parent, _) = h.live_chat();
    h.take();
    h.msg(ChatMsg::DraftEdited {
        text: "original".into(),
        cursor_byte: 8,
    });
    h.msg(ChatMsg::Send);
    h.take();
    let id = h
        .chats
        .active_session()
        .unwrap()
        .state()
        .items
        .iter()
        .find(|i| matches!(i.kind, tether_core::acp::reducer::ItemKind::User { .. }))
        .unwrap()
        .id;
    h.msg(ChatMsg::Branch(format!("item:{id}")));
    h.msg(ChatMsg::BranchCreate {
        title: "Alternative".into(),
        prompt: "edited".into(),
    });
    assert!(h.chats.pending_branch.is_some());
    h.run(|c, now, out| c.on_dropped(now, out));
    assert!(h.chats.pending_branch.is_none());
    assert_eq!(h.chats.active(), Some(parent.as_str()));
    assert_eq!(
        h.chats.branch_dialog.as_ref().unwrap().branch.draft,
        "edited"
    );
    h.msg(ChatMsg::BranchCancel);
    assert!(h.chats.branch_dialog.is_none(), "cancel works again");
}

#[test]
fn an_organize_reply_keeps_the_project_from_status() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        r#"{"name":"chat","state":"running","logBytes":10,"cwd":"/home/sam/api/src","created":100,"turn":"idle","projectRoot":"/home/sam/api"}"#,
    );
    h.msg(ChatMsg::Archive("chat".into()));
    h.exec(
        |tag| matches!(tag, ExecTag::Organize { name } if name == "chat"),
        r#"{"pinned":true,"archived":false}"#,
    );
    let chat = h.chats.listed.iter().find(|c| c.name == "chat").unwrap();
    assert!(chat.organization.pinned);
    assert_eq!(chat.organization.project_root, "/home/sam/api");
}

const RETIRED_LINE: &str = r#"{"name":"old-x","state":"running","cwd":"/home/sam","created":5,"pinned":true,"spawn":"tether hermes"}"#;
const PROJECT_LINE: &str =
    r#"{"name":"c","state":"running","cwd":"/srv/a","created":1,"spawn":"claude"}"#;

fn sections(s: &ChatScreen) -> Vec<String> {
    s.sidebar
        .iter()
        .map(|r| match &r.tab {
            Some(t) => format!("  {}", t.name),
            None => r.section.clone(),
        })
        .collect()
}

#[test]
fn a_chat_of_a_retired_agent_is_left_out_of_the_sidebar() {
    let mut h = Harness::new();
    h.exec(
        |t| *t == ExecTag::Status,
        &format!("{RETIRED_LINE}\n{PROJECT_LINE}"),
    );
    let s = h.screen();
    assert_eq!(sections(&s), ["a", "  c"]);
}

#[test]
fn a_dropped_connection_still_counts_the_chat_in_front() {
    let mut h = Harness::new();
    h.live_chat();
    h.live_chat();
    assert_eq!(h.chats.live_count(), 2);
    h.run(|c, now, out| c.on_dropped(now, out));
    assert_eq!(h.chats.live_count(), 1, "the chat in front redials");
}

#[test]
fn the_folder_field_shows_what_was_typed_not_an_abbreviation() {
    let mut h = Harness::new();
    h.run(|c, now, out| c.open_new_chat(0, "/home/sam/proj".into(), now, out));
    h.msg(ChatMsg::NewChatFolder("/home/sam".into()));
    assert_eq!(h.screen().new_chat.unwrap().folder, "/home/sam");
    h.msg(ChatMsg::NewChatFolder("/home/sam/e".into()));
    assert_eq!(h.screen().new_chat.unwrap().folder, "/home/sam/e");
}

#[test]
fn a_saved_project_without_chats_stays_listed_and_can_be_removed() {
    let mut h = Harness::new();
    h.exec(|t| *t == ExecTag::Status, PROJECT_LINE);
    h.msg(ChatMsg::ExecDone {
        tag: ExecTag::Projects,
        result: Ok("{\"path\":\"/srv/a\"}\n{\"path\":\"/srv/empty\"}\n".into()),
    });
    let s = h.screen();
    assert_eq!(sections(&s), ["a", "  c", "empty"]);
    let empty = s.sidebar.iter().find(|r| r.section == "empty").unwrap();
    assert!(empty.empty && empty.project && !empty.collapsed);
    assert!(!s.sidebar.iter().find(|r| r.section == "a").unwrap().empty);

    h.msg(ChatMsg::NewChatIn("/srv/empty".into()));
    assert_eq!(h.screen().new_chat.unwrap().folder, "/srv/empty");
    h.msg(ChatMsg::NewChatCancel);
    h.chats.user = "me".into();
    h.msg(ChatMsg::NewChatIn("/home/me/sites/app".into()));
    assert_eq!(h.screen().new_chat.unwrap().folder, "~/sites/app");
    h.msg(ChatMsg::NewChatCancel);

    h.take();
    h.msg(ChatMsg::RemoveProject("/srv/empty".into()));
    assert_eq!(sections(&h.screen()), ["a", "  c"]);
    assert!(h.take().iter().any(|j| matches!(j, ChatJob::Exec { tag: ExecTag::Projects, command } if command.contains("projects remove '/srv/empty'"))));
}

#[test]
fn projects_go_newest_first_with_pinned_chats_on_top_and_same_names_show_a_path() {
    let mut h = Harness::new();
    h.exec(|t| *t == ExecTag::Status, concat!(
        r#"{"name":"old","state":"running","cwd":"/home/me/work/app","created":1}"#, "\n",
        r#"{"name":"pin","state":"running","cwd":"/home/me/docs","created":2,"pinned":true}"#, "\n",
        r#"{"name":"new","state":"running","cwd":"/home/me/docs","created":5}"#, "\n",
        r#"{"name":"mid","state":"running","cwd":"/home/me/work/app","created":3,"turn":"waiting"}"#));
    h.msg(ChatMsg::ExecDone {
        tag: ExecTag::Projects,
        result: Ok("{\"path\":\"/home/me/sites/app\"}\n".into()),
    });
    let s = h.screen();
    assert_eq!(
        sections(&s),
        ["docs", "  pin", "  new", "app", "  mid", "  old", "app"]
    );
    let heads: Vec<_> = s.sidebar.iter().filter(|r| r.tab.is_none()).collect();
    assert_eq!(
        heads.iter().map(|r| r.detail.as_str()).collect::<Vec<_>>(),
        ["", "~/work/app", "~/sites/app"]
    );
    assert_eq!(heads.iter().map(|r| r.count).collect::<Vec<_>>(), [2, 2, 0]);
    assert!(heads[1].waiting && !heads[0].waiting);
    h.msg(ChatMsg::CollapseProject("/home/me/work/app".into()));
    let s = h.screen();
    assert_eq!(sections(&s), ["docs", "  pin", "  new", "app", "app"]);
    assert!(
        s.sidebar
            .iter()
            .filter(|r| r.tab.is_none())
            .nth(1)
            .unwrap()
            .collapsed
    );
}

const FORK_CAPS: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"fork":{},"resume":{},"delete":{}},"mcpCapabilities":{"http":true}}}}"#;

impl Harness {
    /// A chat whose agent advertised fork and resume, through session/new as `s1`.
    fn capable_chat(&mut self) -> (String, u64) {
        let name = self.new_chat();
        let (_, generation, _) = self.open_stream();
        self.feed(&name, generation, FORK_CAPS);
        self.writes();
        self.feed(
            &name,
            generation,
            r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}"#,
        );
        self.settle();
        (name, generation)
    }

    fn ask(
        &mut self,
        name: &str,
        generation: u64,
        id: i64,
        text: &str,
        reply: &str,
        message: &str,
    ) {
        self.msg(ChatMsg::DraftEdited {
            text: text.into(),
            cursor_byte: text.len(),
        });
        self.msg(ChatMsg::Send);
        self.writes();
        self.feed(
            name,
            generation,
            &serde_json::json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{
                "sessionUpdate":"agent_message_chunk","messageId":message,"content":{"type":"text","text":reply}}}})
            .to_string(),
        );
        self.feed(
            name,
            generation,
            &serde_json::json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":"end_turn"}})
                .to_string(),
        );
    }

    /// Branches the chat in front before its last prompt and opens the branch's stream.
    fn branch_last(&mut self, last_user_id: i64) -> (String, u64) {
        self.msg(ChatMsg::Branch(format!("item:{last_user_id}")));
        self.msg(ChatMsg::BranchCreate {
            title: "Alternative".into(),
            prompt: "Take another route".into(),
        });
        self.exec(|t| matches!(t, ExecTag::Organize { .. }), "{}");
        let name = self.chats.active().unwrap().to_string();
        let (_, generation, _) = self.open_stream();
        (name, generation)
    }
}

#[test]
fn a_branch_forks_the_source_session_at_the_last_assistant_message_and_drops_the_text_seed() {
    let mut h = Harness::new();
    let (name, generation) = h.capable_chat();
    h.ask(
        &name,
        generation,
        3,
        "first question",
        "first answer",
        "m-1",
    );
    h.ask(
        &name,
        generation,
        4,
        "second question",
        "second answer",
        "m-2",
    );
    let last_user = h
        .chats
        .active_session()
        .unwrap()
        .state()
        .items
        .iter()
        .filter(|i| matches!(i.kind, tether_core::acp::reducer::ItemKind::User { .. }))
        .map(|i| i.id)
        .next_back()
        .unwrap();
    let (branch, generation) = h.branch_last(last_user);
    assert_ne!(branch, name);
    let journal = h.files.journal(&branch);
    assert_eq!(journal.fork_source.as_ref().unwrap().session_id, "s1");
    assert_eq!(
        journal.fork_source.as_ref().unwrap().message_id.as_deref(),
        Some("m-1")
    );
    assert!(!h.files.branch(&branch).unwrap().context.is_empty());
    h.feed(&branch, generation, FORK_CAPS);
    let writes = h.writes();
    let fork: serde_json::Value = serde_json::from_str(&writes[0]).unwrap();
    assert_eq!(fork["method"], "session/fork");
    assert_eq!(fork["params"]["sessionId"], "s1");
    assert_eq!(
        fork["params"]["_meta"]["jetbrains"]["air"]["fork"]["messageId"],
        "m-1"
    );
    h.feed(
        &branch,
        generation,
        &serde_json::json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"forked","modes":{}}})
            .to_string(),
    );
    assert_eq!(
        h.files.journal(&branch).session_id.as_deref(),
        Some("forked")
    );
    assert!(h.files.branch(&branch).unwrap().context.is_empty());
}

#[test]
fn a_refused_fork_shows_no_error_and_falls_back_to_a_new_session_with_the_seed() {
    let mut h = Harness::new();
    let (name, generation) = h.capable_chat();
    h.ask(
        &name,
        generation,
        3,
        "first question",
        "first answer",
        "m-1",
    );
    h.ask(
        &name,
        generation,
        4,
        "second question",
        "second answer",
        "m-2",
    );
    let last_user = h
        .chats
        .active_session()
        .unwrap()
        .state()
        .items
        .iter()
        .filter(|i| matches!(i.kind, tether_core::acp::reducer::ItemKind::User { .. }))
        .map(|i| i.id)
        .next_back()
        .unwrap();
    let (branch, generation) = h.branch_last(last_user);
    h.feed(&branch, generation, FORK_CAPS);
    h.writes();
    h.feed(
        &branch,
        generation,
        r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"cannot fork"}}"#,
    );
    let writes = h.writes();
    assert!(
        writes[0].contains("\"method\":\"session/new\""),
        "{writes:?}"
    );
    h.feed(
        &branch,
        generation,
        r#"{"jsonrpc":"2.0","id":3,"result":{"sessionId":"fresh","modes":{}}}"#,
    );
    h.settle();
    let s = h.screen();
    assert_eq!(s.notice, "");
    assert!(
        s.rows
            .iter()
            .all(|r| !format!("{:?}", r.body).contains("cannot fork"))
    );
    assert!(h.files.journal(&branch).fork_source.is_none());
    assert!(!h.files.branch(&branch).unwrap().context.is_empty());
}

#[test]
fn an_ended_chat_offers_resume_only_when_the_agent_advertised_it_and_revives_the_same_chat() {
    let mut h = Harness::new();
    let (name, generation) = h.capable_chat();
    h.msg(ChatMsg::Closed {
        name: name.clone(),
        generation,
    });
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Loss,
                    ..
                }
            )
        },
        &format!("{name}\tended\t4096\t/home/sam/proj\t300\tnpx\n"),
    );
    let s = h.screen();
    assert_eq!(s.header.phase_word, "Ended");
    assert!(s.composer.can_resume);
    h.msg(ChatMsg::Resume);
    let jobs = h.take();
    let (_, new_generation, command) = h.dial_of(&jobs).expect("a dial");
    assert!(
        command.contains(&format!("attach {name} "))
            || command.contains(&format!("attach '{name}'")),
        "{command}"
    );
    assert!(
        command.contains("--spawn") && command.ends_with("--revive"),
        "{command}"
    );
    h.jobs = jobs;
    h.msg(ChatMsg::Dialed {
        name: name.clone(),
        generation: new_generation,
        result: Ok(()),
    });
    h.exec(|t| matches!(t, ExecTag::Answers { .. }), "{}");
    let writes = h.writes();
    let init: serde_json::Value = serde_json::from_str(&writes[0]).unwrap();
    assert_eq!(init["method"], "initialize");
    h.feed(
        &name,
        new_generation,
        &FORK_CAPS.replace("\"id\":1", &format!("\"id\":{}", init["id"])),
    );
    let writes = h.writes();
    let resume: serde_json::Value = serde_json::from_str(&writes[0]).unwrap();
    assert_eq!(resume["method"], "session/resume");
    assert_eq!(resume["params"]["sessionId"], "s1");
    assert_eq!(resume["params"]["cwd"], "/home/sam/proj");
    h.feed(
        &name,
        new_generation,
        &serde_json::json!({"jsonrpc":"2.0","id":resume["id"],"result":{"modes":{}}}).to_string(),
    );
    h.settle();
    let s = h.screen();
    assert_eq!(s.notice, "");
    assert!(!s.composer.can_resume);
    assert_eq!(s.header.phase, 2);
}

#[test]
fn resume_is_not_offered_without_the_capability_and_a_failed_revive_says_so() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.msg(ChatMsg::Closed {
        name: name.clone(),
        generation,
    });
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Loss,
                    ..
                }
            )
        },
        &format!("{name}\tended\t4096\t/home/sam/proj\t300\tnpx\n"),
    );
    assert!(!h.screen().composer.can_resume);

    let mut h = Harness::new();
    let (name, generation) = h.capable_chat();
    h.msg(ChatMsg::Closed {
        name: name.clone(),
        generation,
    });
    h.exec(
        |t| {
            matches!(
                t,
                ExecTag::Inspect {
                    why: InspectWhy::Loss,
                    ..
                }
            )
        },
        &format!("{name}\tended\t4096\t/home/sam/proj\t300\tnpx\n"),
    );
    h.msg(ChatMsg::Resume);
    let jobs = h.take();
    let (_, new_generation, _) = h.dial_of(&jobs).unwrap();
    h.jobs = jobs;
    h.msg(ChatMsg::Dialed {
        name: name.clone(),
        generation: new_generation,
        result: Ok(()),
    });
    h.exec(|t| matches!(t, ExecTag::Answers { .. }), "{}");
    h.writes();
    h.msg(ChatMsg::Closed {
        name: name.clone(),
        generation: new_generation,
    });
    assert_eq!(
        h.screen().notice,
        "Couldn't resume this chat. Update tether on the host, or start a new chat."
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_finished_turn_folds_its_steps() {
    use super::view::EntryBody;
    let mut h = Harness::new();
    h.chats.dev_sample("claude", t(h.now));
    let s = h.screen();

    let tools: Vec<&Vec<super::view::Entry>> = s
        .rows
        .iter()
        .filter_map(|r| match &r.body {
            RowBody::Tools(entries) => Some(entries),
            _ => None,
        })
        .collect();
    let EntryBody::Fold {
        summary,
        failed,
        open,
    } = &tools[0][0].body
    else {
        panic!("the ended turn's steps fold")
    };
    assert_eq!(
        summary,
        "Read 2 files, searched once, edited 1 file, ran 1 command"
    );
    assert_eq!((*failed, *open), (0, false));
    assert_eq!(tools[0].len(), 1, "folded: the summary row only");
    assert!(
        !tools[1]
            .iter()
            .any(|e| matches!(e.body, EntryBody::Fold { .. })),
        "commands running in the background keep their rows"
    );

    assert!(s.header.place.starts_with("app on "), "{}", s.header.place);
    assert_eq!(s.header.activity, 0);
    let chips: Vec<_> = s
        .composer
        .chips
        .iter()
        .map(|c| (c.id.as_str(), c.label.as_str()))
        .collect();
    assert_eq!(chips, [("model", "Opus"), ("mode", "Ask")]);
    assert_eq!(s.composer.context, "41k");
    assert_eq!(s.composer.placeholder, "Message Claude");

    // Opening a row inside the folded run opens the run.
    let fold = tools[0][0].key.clone();
    let id: i64 = fold.strip_prefix("fold:").unwrap().parse().unwrap();
    h.msg(ChatMsg::OpenTool(format!("item:{}", id + 1)));
    let s = h.screen();
    let opened = s.rows.iter().find_map(|r| match &r.body {
        RowBody::Tools(entries) if entries[0].key == fold => Some(entries),
        _ => None,
    });
    let opened = opened.unwrap();
    assert!(matches!(opened[0].body, EntryBody::Fold { open: true, .. }));
    assert!(opened.len() > 5);
    assert_eq!(
        opened.iter().map(|e| e.rail).collect::<Vec<_>>()[..3],
        [2, 1, 1],
        "the rail starts at the summary's dot and runs through the rows"
    );
    h.msg(ChatMsg::Toggle(fold));
    let s = h.screen();
    assert!(s.rows.iter().any(|r| matches!(
        &r.body,
        RowBody::Tools(entries) if entries.len() == 1 && matches!(entries[0].body, EntryBody::Fold { open: false, .. })
    )));
}

#[cfg(debug_assertions)]
#[test]
fn the_permission_card_turns_its_one_broader_allow_into_a_switch() {
    let mut h = Harness::new();
    h.chats.dev_sample("claude", t(h.now));
    let mut state = devsample::state(false);
    devsample::ask(&mut state, "permission");
    h.chats
        .sessions
        .get_mut("sample")
        .unwrap()
        .dev_state(state, t(h.now));
    let s = h.screen();
    let p = s.permission.expect("a permission waits");
    assert_eq!(p.always.map(|a| a.0), Some("always".to_string()));
    assert_eq!(p.primary.map(|a| a.0), Some("allow".to_string()));
    assert!(p.more.is_empty());
    assert!(!p.collapsed);
    assert_eq!(p.path, "", "the title already names the file");
    assert_eq!(s.header.activity, 2);
}

#[cfg(debug_assertions)]
#[test]
fn bypass_from_a_chip_asks_before_it_changes_anything() {
    let mut h = Harness::new();
    h.chats.dev_sample("claude", t(h.now));
    assert!(!h.screen().bypass_confirm);
    h.msg(ChatMsg::ControlsChoose {
        id: "mode".into(),
        value: "bypassPermissions".into(),
    });
    let s = h.screen();
    assert!(s.bypass_confirm);
    assert!(s.controls.is_none(), "the panel need not be open");
    h.msg(ChatMsg::BypassCancelled);
    assert!(!h.screen().bypass_confirm);
    h.msg(ChatMsg::ControlsChoose {
        id: "mode".into(),
        value: "bypassPermissions".into(),
    });
    h.run(|c, now, out| c.leave_active(now, out));
    assert!(
        !h.screen().bypass_confirm,
        "leaving the chat drops its confirmation"
    );
}

#[test]
fn a_permission_title_that_does_not_name_the_file_gets_its_path_under_it() {
    let mut h = Harness::new();
    let (name, generation) = h.live_chat();
    h.feed(
        &name,
        generation,
        r#"{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"Update the readme","kind":"edit","content":[{"type":"diff","path":"/home/sam/proj/README.md","oldText":"a\n","newText":"b\n"}]},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"reject","name":"Reject","kind":"reject_once"}]}}"#,
    );
    let card = h.screen().permission.expect("a permission card");
    assert_eq!(card.path, "README.md");
    assert!(card.always.is_none());
}

#[cfg(debug_assertions)]
#[test]
fn a_working_subagent_shows_as_a_chip_and_its_chat_replaces_the_transcript() {
    use super::view::{EntryBody, RowBody};
    let mut h = Harness::new();
    h.chats.dev_sample("claude", t(h.now));
    let now = t(h.now);
    let session = h.chats.sessions.get_mut("sample").unwrap();
    let mut state = session.state().clone();
    super::devsample::subagent(&mut state);
    session.dev_state(state, now);

    let s = h.screen();
    assert_eq!(s.subagents.len(), 2);
    assert_eq!(s.subagents[0].title, "Find where the retry cap is read");
    assert!(s.subagent.is_none());
    let opens = s
        .rows
        .iter()
        .filter_map(|r| match &r.body {
            RowBody::Tools(e) => Some(e),
            _ => None,
        })
        .flatten()
        .filter(|e| matches!(e.body, EntryBody::Tool { chat: true, .. }))
        .count();
    assert_eq!(opens, 2, "each launch row offers Open chat");

    let key = s.subagents[0].key.clone();
    h.msg(ChatMsg::OpenSubagent(key));
    let s = h.screen();
    let (title, subtitle) = s.subagent.clone().unwrap();
    assert_eq!(title, "Find where the retry cap is read");
    assert_eq!(subtitle, "haiku \u{00B7} running");
    assert!(
        matches!(s.rows[0].body, RowBody::User { .. }),
        "the brief leads"
    );
    assert!(
        s.rows
            .iter()
            .any(|r| matches!(r.body, RowBody::Thought { .. }))
    );
    assert!(
        s.rows
            .iter()
            .any(|r| matches!(r.body, RowBody::Markdown { .. }))
    );
    assert!(matches!(s.rows.last().unwrap().body, RowBody::Working(_)));

    h.msg(ChatMsg::Escape);
    assert!(h.screen().subagent.is_none());
}
