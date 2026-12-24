//! 用录下来的真实收发跑一遍聊天模式：测试程序自己当假 Agent（见 `duolo_chat::testing`）。

use std::path::Path;
use std::time::{Duration, Instant};

use duolo_agent::Registry;
use duolo_chat::testing::{serve_if_asked, FIXTURE_ENV};
use duolo_chat::{Attachment, Chat, Entry, Outgoing, Protocol, Spec, Status, Update};
use duolo_core::{AgentKind, Config, Permission};

/// 被当成假 Agent 运行时，照着录下来的回答；平时什么也不做。
#[test]
fn fake_agent() {
    serve_if_asked();
}

fn chat(fixture: &str, spec: Spec) -> Chat {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(fixture);
    let exe = std::env::current_exe().unwrap();
    Chat::spawn(Spec {
        program: exe.display().to_string(),
        args: vec!["fake_agent".into(), "--exact".into(), "--nocapture".into(), "--test-threads=1".into()],
        env: vec![(FIXTURE_ENV.into(), fixture.display().to_string())],
        cwd: Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf(),
        ..spec
    })
    .unwrap()
}

/// 一直取更新，直到 `done`。
fn until(chat: &mut Chat, what: &str, mut done: impl FnMut(&mut Chat, &[Update]) -> bool) -> Vec<Update> {
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut all = Vec::new();
    loop {
        all.extend(chat.take_updates());
        if done(chat, &all) {
            return all;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}: {all:#?} {:?}", chat.status());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The updates but the models it offers (said as a session opens, by recordings that have them).
fn without_models(updates: Vec<Update>) -> Vec<Update> {
    updates.into_iter().filter(|u| !matches!(u, Update::Models(_))).collect()
}

/// Messages sent while it is busy wait in the chat; another process can take them back, each once.
#[test]
fn messages_waiting_for_the_turn_can_be_taken_back() {
    let mut c = chat("permission.txt", Spec { prompt: Some("Run the tests".into()), ..Spec::default() });
    until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    c.send("and then lint");
    let taken = c.take_queued();
    assert_eq!(taken.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["and then lint"]);
    assert!(c.take_queued().is_empty());
}

/// A message whose image is gone isn't sent: whoever shows the chat is told it failed, with nothing from the agent.
#[test]
fn a_message_with_its_image_gone_raises_the_changes() {
    let changes = std::sync::Arc::new(duolo_core::wake::Signal::new());
    let mut c = chat("permission.txt", Spec { changes: Some(changes.clone()), ..Spec::default() });
    until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    while changes.wait(Duration::from_millis(200)) {}
    let image = duolo_core::Image {
        id: "gone".into(),
        mime: "image/png".into(),
        width: 1,
        height: 1,
        bytes: 1,
        sha256: String::new(),
        key: None,
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/no-such-image.png");
    c.send(Outgoing { text: "Look".into(), images: vec![Attachment { image, path }], ..Outgoing::default() });
    assert!(changes.wait(Duration::from_secs(10)), "not raised");
    assert!(c.error().is_some());
}

/// Loses its connection in the first two turns, each reported as finished with the error as text (as Cursor does), and
/// finishes the third. The errors are the ones Cursor's plugin declares.
fn loses_connection(continue_after: &[Duration]) -> Chat {
    let agents = Registry::builtin();
    let cursor = agents.get(&AgentKind("cursor-cli".into())).unwrap();
    let spec = Spec {
        prompt: Some("Add a login form".into()),
        connection_errors: cursor.chat_connection_errors().to_vec(),
        continue_after: continue_after.to_vec(),
        ..Spec::default()
    };
    chat("lost-connection.txt", spec)
}

const LOST: &str = "Error: RetriableError: [unavailable] PING timed out";

fn sent(text: &str) -> Update {
    Update::Sent { text: text.into(), images: vec![], delivery: None }
}

/// What the first turn leaves: its work, without the error.
fn first_turn() -> Vec<Update> {
    vec![
        Update::Session("s-1".into()),
        sent("Add a login form"),
        Update::Entry(Entry::Tool { tool: "Edit".into(), target: "src/login.ts".into() }),
        Update::Entry(Entry::Agent("Editing the form.".into())),
    ]
}

#[test]
fn a_turn_cut_short_by_a_lost_connection_goes_on() {
    let mut c = loses_connection(&[Duration::from_millis(100); 3]);
    let done = Update::Entry(Entry::Agent("All done.".into()));
    let mut early = false;
    let updates = until(&mut c, "the end", |c, updates| {
        let idle = c.status() == Status::Idle;
        early |= idle && updates.len() > 1 && !updates.contains(&done);
        idle && updates.contains(&done)
    });
    let go_on = || sent(&duolo_core::t("chat.connectionLost"));
    assert_eq!(updates, [first_turn(), vec![go_on(), go_on(), done]].concat());
    assert_eq!(c.error(), None);
    assert!(!early, "still working while it waits to go on");
}

#[test]
fn a_connection_lost_too_often_fails_the_turn() {
    let mut c = loses_connection(&[Duration::from_millis(50)]);
    let failed = Update::TurnFailed(LOST.into());
    let updates = until(&mut c, "the failure", |c, u| c.status() == Status::Idle && u.contains(&failed));
    assert_eq!(updates, [first_turn(), vec![sent(&duolo_core::t("chat.connectionLost")), failed]].concat());
    assert_eq!(c.error().as_deref(), Some(LOST));
}

/// Waits to go on for a minute: long enough to do something meanwhile.
fn waiting_to_go_on() -> (Chat, Vec<Update>) {
    let mut c = loses_connection(&[Duration::from_secs(60)]);
    let updates = until(&mut c, "the first turn", |_, u| u.len() == first_turn().len());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(c.status(), Status::Working);
    (c, updates)
}

/// Losing the connection each time after some work isn't losing it in a row; it still ends at some point.
#[test]
fn work_done_in_between_starts_the_count_again_up_to_a_limit() {
    let recorded = include_str!("fixtures/lost-connection.txt");
    // The opening, then the first turn (it uses a tool) again and again.
    let turn = recorded.find(">> {\"jsonrpc\":\"2.0\",\"id\":3").unwrap();
    let next = recorded.find(">> {\"jsonrpc\":\"2.0\",\"id\":4").unwrap();
    let file = std::env::temp_dir().join(format!("duolo-lost-connection-{}.txt", std::process::id()));
    std::fs::write(&file, format!("{}{}", &recorded[..turn], recorded[turn..next].repeat(20))).unwrap();
    let mut c = chat(
        file.to_str().unwrap(),
        Spec {
            prompt: Some("Add a login form".into()),
            connection_errors: vec!["Error: RetriableError: [unavailable]".into()],
            continue_after: vec![Duration::from_millis(10)],
            ..Spec::default()
        },
    );
    let failed = Update::TurnFailed(LOST.into());
    let updates = until(&mut c, "the failure", |c, u| c.status() == Status::Idle && u.contains(&failed));
    let go_on = sent(&duolo_core::t("chat.connectionLost"));
    assert_eq!(updates.iter().filter(|u| **u == go_on).count(), 10);
    std::fs::remove_file(file).unwrap();
}

/// What Cursor calls retriable but isn't a lost connection is left as it is.
#[test]
fn only_a_lost_connection_goes_on() {
    let agents = Registry::builtin();
    let cursor = agents.get(&AgentKind("cursor-cli".into())).unwrap();
    let lost = |said: &str| cursor.chat_connection_errors().iter().any(|e| said.starts_with(e.as_str()));
    assert!(lost(LOST));
    assert!(lost("Error: RetriableError: [canceled] http/2 stream closed with error code CANCEL (0x8)"));
    assert!(lost("Error: RetriableError: Stream ended without turnEnded — connection likely dropped mid-stream"));
    assert!(lost("Error: RetriableError: [internal] HTTP/2 keepalive ping timed out after 5000ms"));
    assert!(lost("Error: RetriableError: [aborted] Client network socket disconnected before secure TLS connection"));
    assert!(!lost("Error: RetriableError: WritableIterable is closed"));
    assert!(!lost("Error: RetriableError: [internal] Failed to run step, exceeded max retries"));
    assert!(!lost("Error: RetriableError: [resource_exhausted] Error"));
}

#[test]
fn a_chat_replaced_while_it_waits_gives_its_error_once() {
    let (mut c, mut updates) = waiting_to_go_on();
    assert!(c.is_cut_short());
    assert_eq!(c.take_cut().as_deref(), Some(LOST));
    updates.extend(until(&mut c, "the end", |c, _| c.status() == Status::Idle));
    assert!(!c.is_cut_short() && c.take_cut().is_none());
    updates.extend(c.take_updates());
    assert_eq!(updates, first_turn());
}

/// What still waits is taken before the error, for the next process: the turn ends once the error is taken.
#[test]
fn a_chat_replaced_while_it_waits_gives_its_queue_too() {
    let mut c = loses_connection(&[Duration::from_secs(60)]);
    c.send("Then run the tests");
    let mut updates = until(&mut c, "the first turn", |c, _| c.is_cut_short());
    assert_eq!(c.take_queued(), [Outgoing::from("Then run the tests")]);
    assert!(c.is_cut_short() && c.take_cut().is_some());
    updates.extend(until(&mut c, "the end", |c, _| c.status() == Status::Idle));
    updates.extend(c.take_updates());
    assert_eq!(updates, first_turn(), "nothing more goes to this agent");
}

#[test]
fn a_stopped_turn_does_not_go_on() {
    let (mut c, mut updates) = waiting_to_go_on();
    let at = Instant::now();
    c.cancel();
    let failed = Update::TurnFailed(LOST.into());
    updates.extend(until(&mut c, "the stop", |c, u| c.status() == Status::Idle && u.contains(&failed)));
    assert!(at.elapsed() < Duration::from_secs(30), "waited to go on");
    assert_eq!(updates, [first_turn(), vec![failed]].concat());
}

/// Something already queued doesn't keep what the user says meanwhile from ending the wait.
#[test]
fn a_second_message_ends_the_wait_too() {
    let mut c = loses_connection(&[Duration::from_secs(60)]);
    c.send("Then run the tests");
    until(&mut c, "the first turn", |c, _| c.is_cut_short());
    std::thread::sleep(Duration::from_millis(300));
    assert!(c.is_cut_short(), "what was queued before waits for the work to go on");
    let at = Instant::now();
    c.send("Stop, leave that file");
    until(&mut c, "the queue", |_, u| u.contains(&sent("Then run the tests")));
    assert!(at.elapsed() < Duration::from_secs(30), "waited to go on");
}

#[test]
fn what_the_user_says_meanwhile_goes_instead() {
    let (mut c, mut updates) = waiting_to_go_on();
    let at = Instant::now();
    c.send("Leave it");
    // The fake agent loses this turn too: a new one, which waits to go on again.
    updates.extend(until(&mut c, "the message", |_, u| u.contains(&sent("Leave it"))));
    assert!(at.elapsed() < Duration::from_secs(30), "waited to go on");
    assert_eq!(updates, [first_turn(), vec![Update::TurnFailed(LOST.into()), sent("Leave it")]].concat());
}

#[test]
fn first_prompt_runs_and_permission_is_answered() {
    let mut c = chat("permission.txt", Spec { prompt: Some("Run the tests".into()), ..Spec::default() });
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert_eq!((ask.tool.as_str(), ask.target.as_str()), ("Bash", "pnpm test"));
    assert_eq!(ask.options, ["Allow once", "Reject"]);
    assert!(!c.answer(ask.id + 1, 0), "别的问题不答");
    assert!(!c.answer(ask.id, 5), "没有这个选项");
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| c.status() == Status::Idle && u.len() >= 2));
    assert_eq!(
        updates,
        vec![
            Update::Session("s-1".into()),
            Update::Sent { text: "Run the tests".into(), images: Vec::new(), delivery: None },
            Update::Entry(Entry::Tool { tool: "Bash".into(), target: "pnpm test".into() }),
            Update::Entry(Entry::Agent("You chose once.".into())),
        ]
    );
    c.send("again");
    let updates = until(&mut c, "the second turn", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert_eq!(updates[1], Update::Entry(Entry::Agent("Second turn.".into())));
    c.stop();
    assert!(matches!(c.status(), Status::Exited { .. }));
}

#[test]
fn full_access_allows_without_asking() {
    let spec = Spec { prompt: Some("Run the tests".into()), permission: Permission::Full, ..Spec::default() };
    let mut c = chat("permission.txt", spec);
    let updates = until(&mut c, "the reply", |c, u| c.status() == Status::Idle && u.len() >= 4);
    assert_eq!(updates[3], Update::Entry(Entry::Agent("You chose once.".into())));
    c.stop();
}

#[test]
fn switching_to_full_access_answers_the_open_question() {
    let mut c = chat("permission.txt", Spec { prompt: Some("Run the tests".into()), ..Spec::default() });
    until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    c.set_permission(Permission::Full);
    let updates = until(&mut c, "the reply", |c, u| c.status() == Status::Idle && !u.is_empty());
    assert!(updates.contains(&Update::Entry(Entry::Agent("You chose once.".into()))), "{updates:?}");
    c.stop();
}

#[test]
fn earlier_session_is_loaded_with_its_history() {
    let mut c = chat(
        "opencode-1.19.6.txt",
        Spec { session: Some("ses_1".into()), prompt: Some("unused".into()), ..Spec::default() },
    );
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    let updates = without_models(updates);
    let Update::History(history) = &updates[0] else { panic!("{updates:?}") };
    assert_eq!(history.len(), 4, "{history:?}");
    assert!(matches!(&history[0], Entry::User(text) if text.starts_with("Create a file hello.txt")));
    assert_eq!(updates[1], Update::Session("ses_1".into()));
    assert_eq!(updates.len(), 2, "接回的会话不再发第一句话");
}

#[test]
fn opencode_turn_matches_the_recording() {
    let mut c = chat("opencode-1.19.6.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    // The models it offers may come in between: they don't count toward the turn.
    let said = |u: &[Update]| u.iter().filter(|u| !matches!(u, Update::Models(_))).count();
    let updates = until(&mut c, "the turn", |c, u| c.status() == Status::Idle && said(u) >= 5);
    let updates = without_models(updates);
    assert_eq!(updates[0], Update::Session("ses_def92169effeTIBq4PNH9LCzj9".into()));
    assert_eq!(updates[4], Update::Entry(Entry::Agent("`ls` lists `hello.txt` and `README.md`.".into())));
}

#[test]
fn claude_turn_with_permission() {
    let spec = Spec { protocol: Protocol::Claude, prompt: Some("Create a file".into()), ..Spec::default() };
    let mut c = chat("claude-2.1.311.txt", spec);
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert!(ask.tool == "Write" && ask.target.ends_with("hello.txt"), "{ask:?}");
    assert_eq!(ask.options.first(), Some(&duolo_core::t("chat.allow")));
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    // 新开的会话，编号要等它收到第一句话才说。
    assert_eq!(updates[0], Update::Sent { text: "Create a file".into(), images: Vec::new(), delivery: None });
    assert_eq!(updates[1], Update::Session("8cf00cda-209b-4645-9d91-5721f9f251b1".into()));
    assert!(matches!(&updates[2], Update::Entry(Entry::Tool { tool, .. }) if tool == "Write"), "{updates:#?}");
    assert!(
        matches!(updates.last(), Some(Update::Entry(Entry::Agent(text))) if text.contains("README.md")),
        "{updates:#?}"
    );
}

#[test]
fn claude_reports_a_resumable_session_only_after_the_first_message() {
    let mut c = chat("claude-empty.txt", Spec { protocol: Protocol::Claude, ..Spec::default() });
    let updates = until(&mut c, "the empty chat", |c, _| c.status() == Status::Idle);
    assert!(updates.is_empty(), "{updates:?}");
    c.send("Hello");
    let updates = until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    let sessions: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            Update::Session(id) => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(sessions, ["empty"]);
}

/// 都不问：Claude 和 Codex 设上权限，问能不能做时直接允许，照样做完。
#[test]
fn full_access_on_claude_and_codex() {
    for (protocol, fixture) in [(Protocol::Claude, "claude-2.1.311.txt"), (Protocol::Codex, "codex-0.169.1.txt")] {
        let spec =
            Spec { protocol, prompt: Some("Create a file".into()), permission: Permission::Full, ..Spec::default() };
        let mut c = chat(fixture, spec);
        let updates = until(&mut c, "the reply", |c, u| {
            assert_ne!(c.status(), Status::Asking, "不该问");
            c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
        });
        assert!(
            matches!(updates.last(), Some(Update::Entry(Entry::Agent(text))) if text.contains("README.md")),
            "{updates:#?}"
        );
        c.stop();
    }
}

#[test]
fn codex_turn_and_resumed_thread() {
    let spec = Spec { protocol: Protocol::Codex, prompt: Some("Create a file".into()), ..Spec::default() };
    let mut c = chat("codex-0.169.1.txt", spec);
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert_eq!((ask.tool.as_str(), ask.target.as_str()), ("Bash", "printf %s hi > hello.txt"));
    assert_eq!(ask.options.len(), 3);
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    let thread = "01a212e4-ec52-77d3-a85f-f991647c34b2";
    assert_eq!(updates[0], Update::Session(thread.into()));
    assert!(
        matches!(updates.last(), Some(Update::Entry(Entry::Agent(text))) if text.contains("README.md")),
        "{updates:#?}"
    );
    c.stop();

    let spec = Spec { protocol: Protocol::Codex, session: Some(thread.into()), ..Spec::default() };
    let mut c = chat("codex-0.169.1.txt", spec);
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    let Update::History(history) = &updates[0] else { panic!("{updates:?}") };
    assert!(matches!(&history[0], Entry::User(text) if text.starts_with("Create a file hello.txt")), "{history:?}");
    assert_eq!(updates[1], Update::Session(thread.into()));
}

#[test]
fn grok_turn_with_permission() {
    let mut c = chat("grok-1.0.92.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert!(ask.tool == "Edit" && ask.target.ends_with("hello.txt"), "{ask:?}");
    assert_eq!(ask.options.len(), 3);
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    assert_eq!(updates[0], Update::Session("01a21310-839f-7a13-b0ab-d4c5e3e5af96".into()));
    assert!(updates.contains(&Update::Entry(Entry::Tool { tool: "Bash".into(), target: "ls".into() })), "{updates:#?}");
}

/// Hermes 0.23.6: asks before writing a file, then runs `ls`; the second run loads the session with its history.
#[test]
fn hermes_turn_with_permission() {
    let id = "local-46b2301d4fac102f1aa654852c8df3ea19c5feeb48a290ac3b0adbbc72bd293d";
    let mut c = chat("hermes-0.23.6.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert!(ask.target.ends_with("hello.txt"), "{ask:?}");
    assert_eq!(ask.options, ["Allow once", "Deny"]);
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    assert_eq!(updates[0], Update::Session(id.into()));
    c.stop();

    let mut c =
        chat("hermes-0.23.6.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    let Update::History(history) = &updates[0] else { panic!("{updates:?}") };
    assert!(matches!(&history[0], Entry::User(text) if text.starts_with("Create a file hello.txt")), "{history:?}");
}

/// GitHub Copilot 1.0.121: asks before running a shell command, then the session is loaded again with its history.
#[test]
fn copilot_turn_with_permission() {
    let id = "1623604c-ec93-4eec-8b66-f0e10633bc08";
    let mut c = chat("copilot-1.0.121.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert_eq!(ask.options, ["Allow once", "Always allow", "Deny"]);
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    assert_eq!(updates[0], Update::Session(id.into()));
    c.stop();

    let mut c = chat(
        "copilot-1.0.121.txt",
        Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() },
    );
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert!(matches!(&updates[0], Update::History(history) if !history.is_empty()), "{updates:?}");
}

/// Kimi Code 2.9.0: asks before writing a file, then the session is loaded again with its history.
#[test]
fn kimi_turn_with_permission() {
    let id = "session_838d36f2-8d0c-44cc-806b-8a0186997ede";
    let mut c = chat("kimi-2.9.0.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let mut updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    assert_eq!(ask.options, ["Approve once", "Approve for this session", "Reject"]);
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    assert_eq!(updates[0], Update::Session(id.into()));
    c.stop();

    let mut c =
        chat("kimi-2.9.0.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert!(matches!(&updates[0], Update::History(history) if !history.is_empty()), "{updates:?}");
}

/// CodeBuddy Code 2.189.0: asks before writing the file and before running `ls`, then the session is loaded again
/// with its history.
#[test]
fn codebuddy_turn_with_permissions() {
    let id = "01a24c2d-7987-72d4-b77d-6d25359559c6";
    let mut c = chat("codebuddy-2.189.0.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let mut asked = 0;
    let updates = until(&mut c, "the turn", |c, u| {
        if let Some(ask) = c.ask() {
            assert_eq!(ask.options, ["Always Allow", "Allow", "Reject"]);
            asked += 1;
            c.answer(ask.id, 0);
        }
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert_eq!(asked, 2);
    assert_eq!(updates[0], Update::Session(id.into()));
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c = chat(
        "codebuddy-2.189.0.txt",
        Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() },
    );
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert!(matches!(&updates[0], Update::History(history) if !history.is_empty()), "{updates:?}");
}

/// Gemini CLI 0.72.0 (its model calls served by DeepSeek through a local gateway): asks before writing the file and
/// before running `ls`, then the session is loaded again with its history.
#[test]
fn gemini_turn_with_permissions() {
    let id = "cc18f330-d1a1-4969-a18e-94c6a33efe17";
    let mut c = chat("gemini-0.72.0.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let mut asked = Vec::new();
    let updates = until(&mut c, "the reply", |c, u| {
        if let Some(ask) = c.ask() {
            asked.push(ask.options.clone());
            c.answer(ask.id, 0);
        }
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(asked[0], ["Allow for this session", "Allow", "Reject"]);
    assert_eq!(updates[0], Update::Session(id.into()));
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c =
        chat("gemini-0.72.0.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert!(matches!(&updates[0], Update::History(history) if !history.is_empty()), "{updates:?}");
}

/// Qwen Code 0.29.5 in its default auto mode: a turn with tools and no question, then the session loaded again.
#[test]
fn qwen_turn_and_loaded_session() {
    let id = "766eefcd-8e60-4045-be0e-d2726a0e658f";
    let mut c = chat("qwen-0.29.5.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let updates = until(&mut c, "the turn", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert_eq!(updates[0], Update::Session(id.into()));
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c =
        chat("qwen-0.29.5.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    let Update::History(history) = &updates[0] else { panic!("{updates:?}") };
    assert!(matches!(&history[0], Entry::User(text) if text.starts_with("Create a file hello.txt")), "{history:?}");
}

/// Kilo Code 7.8.40 (built on OpenCode): a turn with tools, then the session loaded again with its history.
#[test]
fn kilo_turn_and_loaded_session() {
    let id = "ses_db3f1ee39ffebMxF73t6RtpxqG";
    let mut c = chat("kilo-7.8.40.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let updates = until(&mut c, "the turn", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert_eq!(updates[0], Update::Session(id.into()));
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c =
        chat("kilo-7.8.40.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert!(matches!(&updates[0], Update::History(history) if !history.is_empty()), "{updates:?}");
}

/// goose 1.62.0 in its default auto mode: a turn with tools, then the session loaded again with its history.
#[test]
fn goose_turn_and_loaded_session() {
    let id = "20261206_8";
    let mut c = chat("goose-1.62.0.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let updates = until(&mut c, "the turn", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert_eq!(updates[0], Update::Session(id.into()));
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c =
        chat("goose-1.62.0.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the history", |c, u| c.status() == Status::Idle && u.len() >= 2);
    assert!(matches!(&updates[0], Update::History(history) if !history.is_empty()), "{updates:?}");
}

/// DeepSeek Harness 0.2.2: a turn with tools, then the same session picked up again with `session/resume`
/// (no history replay, no first prompt).
#[test]
fn dsh_turn_and_resumed_session() {
    let id = "949a4ba5-5aaf-4c3e-93e0-babeb582ef62";
    let mut c = chat("dsh-0.2.2-rc.5.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let updates = until(&mut c, "the turn", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert_eq!(updates[0], Update::Session(id.into()));
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c =
        chat("resume-only.txt", Spec { session: Some(id.into()), prompt: Some("unused".into()), ..Spec::default() });
    let updates = until(&mut c, "the session", |c, u| c.status() == Status::Idle && !u.is_empty());
    assert_eq!(updates, [Update::Session(id.into())]);
}

/// History that cannot be replayed (`session/load` fails) does not lose the session: it is resumed without it,
/// and the first prompt is not sent again.
#[test]
fn a_session_that_cannot_be_loaded_is_resumed() {
    let mut c = chat(
        "load-fails-resume-works.txt",
        Spec { session: Some("s-1".into()), prompt: Some("unused".into()), ..Spec::default() },
    );
    let updates = until(&mut c, "the session", |c, u| c.status() == Status::Idle && !u.is_empty());
    assert_eq!(updates, [Update::Session("s-1".into())]);
}

/// A conversation handed over from the terminal must be the same session: when it cannot be loaded, the chat
/// fails (the terminal keeps it) instead of a new session with the first prompt sent again.
#[test]
fn a_required_session_that_cannot_be_loaded_fails() {
    let mut c = chat(
        "load-fails-no-resume.txt",
        Spec {
            session: Some("s-1".into()),
            require_session: true,
            prompt: Some("Export orders".into()),
            ..Spec::default()
        },
    );
    let updates = until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error(), Some(duolo_core::t("chat.sessionNotPickedUp")));
    assert!(c.session_lost(), "the user can tell it to start a new one");
    assert!(updates.iter().chain(&c.take_updates()).all(|u| !matches!(u, Update::Session(_))), "no new session");
}

/// Codex refuses to resume the thread: with the session required, no `thread/start` follows (the fixture would
/// answer one with a new thread), and the chat says why.
#[test]
fn codex_does_not_start_over_a_required_thread() {
    let spec = Spec {
        protocol: Protocol::Codex,
        session: Some("t-1".into()),
        require_session: true,
        prompt: Some("Export orders".into()),
        ..Spec::default()
    };
    let mut c = chat("codex-resume-fails.txt", spec);
    let updates = until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error(), Some(duolo_core::t("chat.sessionNotPickedUp")));
    assert!(updates.iter().all(|u| !matches!(u, Update::Session(_))), "no new thread: {updates:#?}");
}

/// Claude Code continues a session only through its start arguments: an agent that declares none never got the
/// session, so a chat that must continue it stops instead of saying it did.
#[test]
fn claude_without_resume_arguments_does_not_claim_the_session() {
    let spec =
        Spec { protocol: Protocol::Claude, session: Some("s-1".into()), require_session: true, ..Spec::default() };
    let mut c = chat("claude-2.1.311.txt", spec);
    let updates = until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error(), Some(duolo_core::t("chat.sessionNotPickedUp")));
    assert!(updates.iter().all(|u| !matches!(u, Update::Session(_))), "{updates:#?}");
}

/// Codex answers `thread/resume` without saying which thread it took: that is not the thread picked up.
#[test]
fn codex_resume_without_the_thread_id_is_not_picked_up() {
    let spec =
        Spec { protocol: Protocol::Codex, session: Some("t-1".into()), require_session: true, ..Spec::default() };
    let mut c = chat("codex-resume-no-id.txt", spec);
    let updates = until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error(), Some(duolo_core::t("chat.sessionNotPickedUp")));
    assert!(updates.iter().all(|u| !matches!(u, Update::Session(_))), "{updates:#?}");
}

/// Resume arguments without the session id (`--continue` takes the latest one) do not pick that session up.
#[test]
fn claude_resume_arguments_without_the_id_do_not_claim_the_session() {
    let spec = Spec {
        protocol: Protocol::Claude,
        session: Some("s-1".into()),
        // Any argument without `{session}` (an option would stop the fake agent before the handshake).
        resume_session_args: vec!["latest".into()],
        require_session: true,
        ..Spec::default()
    };
    let mut c = chat("claude-2.1.311.txt", spec);
    let updates = until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error(), Some(duolo_core::t("chat.sessionNotPickedUp")));
    assert!(updates.iter().all(|u| !matches!(u, Update::Session(_))), "{updates:#?}");
}

/// No session id and the latest one not asked for (another task works in that folder): its resume arguments were
/// not passed, so it did not pick anything up, whatever the agent declares.
#[test]
fn claude_not_asked_for_the_latest_does_not_claim_it() {
    let spec = Spec {
        protocol: Protocol::Claude,
        resume_args: vec!["latest".into()],
        resume_latest: false,
        require_session: true,
        prompt: Some("Export orders".into()),
        ..Spec::default()
    };
    let mut c = chat("claude-2.1.311.txt", spec);
    let updates = until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error(), Some(duolo_core::t("chat.sessionNotPickedUp")));
    assert!(updates.iter().all(|u| !matches!(u, Update::Session(_))), "{updates:#?}");
}

#[test]
fn failed_start_reports_why() {
    assert!(Chat::spawn(Spec { program: "duolo-no-such-agent".into(), ..Spec::default() }).is_err());
    // 录下来的只有握手，开会话时假 Agent 回 "not recorded"，就像没登录时 Agent 拒绝一样。
    let mut c = chat("handshake-only.txt", Spec::default());
    until(&mut c, "the failure", |c, _| matches!(c.status(), Status::Exited { success: false, .. }));
    assert_eq!(c.error().as_deref(), Some("not recorded"));
}

/// Cline 3.0.75 signed out of its own account: the turn is refused with a JSON-RPC error. The chat goes back to
/// idle and says why (the desktop shows it under the conversation).
#[test]
fn refused_turn_reports_why() {
    let mut c = chat("cline-3.0.75-signed-out.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    until(&mut c, "the refusal", |c, _| c.status() == Status::Idle && c.error().is_some());
    assert!(c.error().unwrap().starts_with("Authentication required"), "{:?}", c.error());
}

/// pi-acp 0.0.36 with pi signed out: no session until the user signs in, which it offers to do in a terminal (its
/// own command with `--terminal-login`).
#[test]
fn signed_out_offers_its_ways_to_sign_in() {
    let mut c = chat("pi-acp-0.0.36-signed-out.txt", Spec { prompt: Some("hi".into()), ..Spec::default() });
    until(&mut c, "the refusal", |c, _| matches!(c.status(), Status::Exited { .. }));
    assert!(c.error().unwrap().starts_with("Authentication required"), "{:?}", c.error());
    let logins = c.logins();
    assert_eq!(logins.len(), 1, "{logins:?}");
    assert_eq!((logins[0].id.as_str(), logins[0].name.as_str()), ("pi_terminal_login", "Launch pi in the terminal"));
    let terminal = logins[0].terminal.as_ref().unwrap();
    assert_eq!(terminal.program, std::env::current_exe().unwrap().display().to_string());
    assert_eq!(
        terminal.args.last().map(String::as_str),
        Some("--terminal-login"),
        "its own command, one more argument"
    );
}

/// Signing in with a method the agent carries out itself (`authenticate`) before the session opens.
#[test]
fn signs_in_before_the_session() {
    let spec = Spec { prompt: Some("hi".into()), authenticate: Some("device-pairing".into()), ..Spec::default() };
    let mut c = chat("login-in-the-agent.txt", spec);
    let updates = until(&mut c, "the reply", |c, u| c.status() == Status::Idle && u.len() >= 3);
    assert_eq!(updates[2], Update::Entry(Entry::Agent("Hello.".into())));
    assert!(c.logins().is_empty(), "nothing refused");
    c.stop();
}

/// An earlier session whose login has expired: the refusal to pick it up asks for signing in, not for starting over.
#[test]
fn an_expired_login_asks_for_signing_in_to_pick_the_session_up() {
    let spec = Spec { session: Some("s0".into()), require_session: true, ..Spec::default() };
    let mut c = chat("login-expired-session.txt", spec);
    until(&mut c, "the refusal", |c, _| matches!(c.status(), Status::Exited { .. }));
    assert!(c.error().unwrap().starts_with("Authentication required"), "{:?}", c.error());
    assert_eq!(c.logins().len(), 1);
    assert!(!c.session_lost(), "it may still be picked up once signed in");
}

/// A turn refused for want of signing in, by an agent that can't open a session again: it signs in on the process
/// it has, which keeps the session, instead of a new process that would lose it. Signed in a terminal, it just goes
/// on; with the agent's own way, it is asked to sign in there.
#[test]
fn a_refused_turn_signs_in_on_the_same_session() {
    let mut c = chat("login-refused-turn-no-resume.txt", Spec::default());
    until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    c.send("one");
    until(&mut c, "the refusal", |c, _| c.status() == Status::Idle && !c.logins().is_empty());
    assert!(c.sign_in(None), "signed in a terminal: it goes on");
    assert!(c.logins().is_empty() && c.error().is_none());
    assert!(c.sign_in(Some("device-pairing")));
    c.send("two");
    let updates = until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.contains(&Update::Entry(Entry::Agent("Hello.".into())))
    });
    assert!(updates.iter().all(|u| !matches!(u, Update::Session(_))), "the same session: {updates:#?}");
    assert!(c.error().is_none());
    c.stop();
}

/// Signing in on the process fails: the ways to sign in are offered again, and a message written meanwhile waits
/// for a sign-in that works instead of going to an agent still signed out.
#[test]
fn a_message_waits_for_a_sign_in_that_works() {
    let mut c = chat("login-fails-then-works.txt", Spec::default());
    until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    c.send("one");
    until(&mut c, "the refusal", |c, _| c.status() == Status::Idle && !c.logins().is_empty());
    assert!(c.sign_in(Some("device-pairing")));
    c.send("two");
    let updates = until(&mut c, "the failed sign-in", |c, _| c.error().is_some() && !c.logins().is_empty());
    assert_eq!(c.error().as_deref(), Some("Pairing expired"));
    assert!(updates.iter().all(|u| !matches!(u, Update::Sent { .. })), "nothing sent: {updates:#?}");
    assert!(c.sign_in(Some("device-pairing")));
    until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.contains(&Update::Entry(Entry::Agent("Hello.".into())))
    });
    assert!(c.error().is_none() && c.logins().is_empty());
    c.stop();
}

/// Signing in on the process fails without a word, and the user signs in a terminal instead: the failure is still
/// said (with the ways to sign in shown by it), and the message waiting goes on at once.
#[test]
fn a_message_waiting_goes_on_once_signed_in_a_terminal() {
    let mut c = chat("login-fails-then-terminal.txt", Spec::default());
    until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    c.send("one");
    until(&mut c, "the refusal", |c, _| c.status() == Status::Idle && !c.logins().is_empty());
    assert!(c.sign_in(Some("device-pairing")));
    c.send("two");
    until(&mut c, "the failed sign-in", |c, _| c.error().is_some() && !c.logins().is_empty());
    assert_eq!(c.error(), Some(duolo_core::t("error.signInFailed")));
    assert!(c.sign_in(None));
    until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.contains(&Update::Entry(Entry::Agent("Hello.".into())))
    });
    c.stop();
}

/// The ways to sign in go with the turn that was refused for that: a later turn, and its other errors, don't offer
/// them.
#[test]
fn ways_to_sign_in_last_until_the_next_turn() {
    let mut c = chat("login-then-other-error.txt", Spec::default());
    until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    c.send("one");
    until(&mut c, "the refusal", |c, _| c.status() == Status::Idle && c.error().is_some());
    assert_eq!(c.logins().len(), 1);
    c.send("two");
    until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.contains(&Update::Entry(Entry::Agent("Hello.".into())))
    });
    assert!(c.logins().is_empty() && c.error().is_none());
    c.send("three");
    until(&mut c, "the error", |c, _| c.status() == Status::Idle && c.error().is_some());
    assert_eq!(c.error().as_deref(), Some("Model overloaded"));
    assert!(c.logins().is_empty(), "not for signing in");
    c.stop();
}

/// 用真的 Agent 跑一遍：开会话、干活（要授权时都允许）、退出后接回同一个会话再问一句。
/// 要装好、登录好对应的 CLI，手动运行，例如：
/// `cargo test -p duolo-chat --test chat real_claude -- --ignored`
/// 同时设 `DUOLO_CHAT_RECORD=<文件>` 就把收发录下来，整理后放进 `tests/fixtures/` 当测试数据。
fn real_agent(agent: &str) {
    let dir = std::env::temp_dir().join(format!("duolo-chat-{agent}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("README.md"), "# Demo\n").unwrap();
    let (registry, _) = Registry::load(&Config::default(), &dir.join("no-plugins"));
    let plugin = registry.get(&AgentKind(agent.into())).unwrap();
    let launch = plugin.chat().unwrap();
    let real = |session: Option<String>, prompt: Option<&str>| {
        Chat::spawn(Spec {
            protocol: Protocol::from_name(&launch.protocol).unwrap(),
            acp_model_list: plugin.acp_model_list().map(String::from),
            program: launch.program.clone(),
            args: launch.args.clone(),
            resume_session_args: launch.resume_session_args.clone(),
            resume_args: launch.resume_args.clone(),
            env: launch.env.clone(),
            env_remove: registry.env_remove(),
            cwd: dir.clone(),
            session,
            prompt: prompt.map(str::to_string),
            ..Spec::default()
        })
        .unwrap()
    };
    let replied = |c: &mut Chat, u: &[Update]| {
        if let Some(ask) = c.ask() {
            c.answer(ask.id, 0);
        }
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    };
    let mut c = real(
        None,
        Some("Create a file hello.txt containing 'hi', then run `ls` and tell me the result in one sentence."),
    );
    let updates = until(&mut c, "the first turn", replied);
    let session = updates.iter().find_map(|u| match u {
        Update::Session(id) => Some(id.clone()),
        _ => None,
    });
    let session = session.unwrap_or_else(|| panic!("{updates:#?}"));
    assert!(std::fs::read_to_string(dir.join("hello.txt")).unwrap().contains("hi"), "{updates:#?}");
    assert!(updates.iter().any(|u| matches!(u, Update::Entry(Entry::Tool { .. }))), "{updates:#?}");
    c.stop();

    let mut c = real(Some(session.clone()), None);
    c.send("What file did you create? Answer with only the file name.");
    let updates = until(&mut c, "the second turn", replied);
    assert!(updates.contains(&Update::Session(session)), "{updates:#?}");
    assert!(
        updates.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(text)) if text.contains("hello.txt"))),
        "{updates:#?}"
    );
    c.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs opencode and a model"]
fn real_opencode() {
    real_agent("opencode");
}

#[test]
#[ignore = "needs a logged-in claude"]
fn real_claude() {
    real_agent("claude");
}

#[test]
#[ignore = "needs a logged-in claude"]
fn real_claude_full_access() {
    real_full_access("claude");
}

#[test]
#[ignore = "needs a logged-in codex"]
fn real_codex_full_access() {
    real_full_access("codex");
}

#[test]
#[ignore = "needs a logged-in codex"]
fn real_codex() {
    real_agent("codex");
}

#[test]
#[ignore = "needs a logged-in grok"]
fn real_grok() {
    real_agent("grok");
}

#[test]
#[ignore = "needs a logged-in agy"]
fn real_antigravity() {
    real_agent("antigravity");
}

#[test]
#[ignore = "needs dsh with a DeepSeek API key"]
fn real_dsh() {
    real_agent("dsh");
}

#[test]
#[ignore = "needs hermes with a model configured"]
fn real_hermes() {
    real_agent("hermes");
}

#[test]
#[ignore = "needs qwen with a model configured"]
fn real_qwen() {
    real_agent("qwen");
}

#[test]
#[ignore = "needs kilo with a model configured"]
fn real_kilo() {
    real_agent("kilo");
}

#[test]
#[ignore = "needs goose with a model configured"]
fn real_goose() {
    real_agent("goose");
}

#[test]
#[ignore = "needs copilot signed in"]
fn real_copilot() {
    real_agent("copilot");
}

#[test]
#[ignore = "needs kimi with a model configured"]
fn real_kimi() {
    real_agent("kimi");
}

#[test]
#[ignore = "needs codebuddy signed in, or CODEBUDDY_API_KEY set and a model in models.json"]
fn real_codebuddy() {
    real_agent("codebuddy");
}

#[test]
#[ignore = "needs cline signed in"]
fn real_cline() {
    real_agent("cline");
}

/// 都不问：真的 Agent 建文件、运行命令，一次也不问。
fn real_full_access(agent: &str) {
    let dir = std::env::temp_dir().join(format!("duolo-chat-full-{agent}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (registry, _) = Registry::load(&Config::default(), &dir.join("no-plugins"));
    let plugin = registry.get(&AgentKind(agent.into())).unwrap();
    let launch = plugin.chat().unwrap();
    let mut c = Chat::spawn(Spec {
        protocol: Protocol::from_name(&launch.protocol).unwrap(),
        acp_model_list: plugin.acp_model_list().map(String::from),
        program: launch.program.clone(),
        args: launch.args.clone(),
        env: launch.env.clone(),
        env_remove: registry.env_remove(),
        cwd: dir.clone(),
        prompt: Some(
            "Create a file hello.txt containing 'hi', then run `ls` and tell me the result in one sentence.".into(),
        ),
        permission: Permission::Full,
        ..Spec::default()
    })
    .unwrap();
    let updates = until(&mut c, "the turn", |c, u| {
        assert!(c.ask().is_none(), "不该问：{:?}", c.ask());
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert!(std::fs::read_to_string(dir.join("hello.txt")).unwrap().contains("hi"), "{updates:#?}");
    c.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs gemini signed in or with an API key"]
fn real_gemini() {
    real_agent("gemini");
}

/// The models a chat offers, as it lists them when it opens.
fn models_of(updates: &[Update]) -> Vec<(String, bool)> {
    let listed = updates.iter().find_map(|u| match u {
        Update::Models(models) => Some(models.clone()),
        _ => None,
    });
    listed.unwrap_or_default().into_iter().map(|m| (m.id, m.default)).collect()
}

fn refused(updates: &[Update]) -> Vec<&str> {
    updates
        .iter()
        .filter_map(|u| match u {
            Update::ModelRefused(model) => Some(model.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn claude_lists_its_models_and_refuses_one_it_does_not_have() {
    let spec = Spec { protocol: Protocol::Claude, model: Some("nope".into()), ..Spec::default() };
    let mut c = chat("models-claude.txt", spec);
    let updates = until(&mut c, "the refusal", |_, u| !refused(u).is_empty());
    // Its own "default" entry is left out: the one it stands for is marked.
    assert_eq!(models_of(&updates), [("opus".into(), true), ("haiku".into(), false)]);
    assert!(!c.can_set_model());
    assert!(updates.iter().any(|u| matches!(u, Update::Models(list) if list[0].efforts == ["low", "high", "max"])));
    assert_eq!(refused(&updates), ["nope"]);
    c.stop();
}

#[test]
fn codex_changes_models_between_turns_and_restores_defaults() {
    let spec = Spec {
        protocol: Protocol::Codex,
        prompt: Some("List the files".into()),
        model: Some("gpt-a".into()),
        effort: Some("high".into()),
        ..Spec::default()
    };
    let mut c = chat("models-codex-turns.txt", spec);
    let updates = until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    assert!(c.can_set_model());
    assert!(updates.iter().any(|u| matches!(u, Update::Models(list)
        if list[0].efforts == ["medium", "high"] && list[0].default_effort.as_deref() == Some("medium"))));
    let ask = c.ask().unwrap();
    // The next prompt is already queued. The first turn and its approval must be left alone.
    c.send("Now summarize");
    c.set_model(Some("gpt-b".into()), Some("high".into()));
    assert!(c.answer(ask.id, 0));
    let updates = until(&mut c, "both replies", |c, u| {
        c.status() == Status::Idle && u.iter().filter(|u| matches!(u, Update::Entry(Entry::Agent(_)))).count() == 2
    });
    assert!(updates.contains(&Update::Entry(Entry::Agent("gpt-a high".into()))), "{updates:?}");
    assert!(updates.contains(&Update::Entry(Entry::Agent("gpt-b high".into()))), "{updates:?}");
    assert_eq!(models_of(&updates), [("gpt-a".into(), true), ("gpt-b".into(), false)]);

    for (model, expected) in [(Some("gpt-b".into()), "gpt-b low"), (None, "gpt-a medium")] {
        c.set_model(model, None);
        c.send("Summarize again");
        let updates = until(&mut c, "the next turn", |c, u| {
            c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
        });
        assert!(updates.contains(&Update::Entry(Entry::Agent(expected.into()))), "{updates:?}");
    }
    c.set_model(Some("unknown".into()), Some("high".into()));
    let updates = until(&mut c, "the refusal", |_, u| !refused(u).is_empty());
    assert_eq!(refused(&updates), ["unknown"]);
}

#[test]
fn codex_restores_the_resumed_threads_configured_model_and_effort() {
    let spec =
        Spec { protocol: Protocol::Codex, session: Some("thread".into()), require_session: true, ..Spec::default() };
    let mut c = chat("models-codex-turns.txt", spec);
    let updates = until(&mut c, "the thread", |c, u| c.status() == Status::Idle && !u.is_empty());
    assert!(models_of(&updates).is_empty(), "An unchanged session skips the catalog lookup");
    assert_eq!(c.model_defaults(), (Some("personal".into()), Some("high".into())));
    c.set_model(Some("gpt-a".into()), Some("medium".into()));
    c.send("List the files");
    until(&mut c, "the question", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    c.set_model(None, None);
    c.send("Now summarize");
    assert!(c.answer(ask.id, 0));
    let updates = until(&mut c, "both replies", |c, u| {
        c.status() == Status::Idle && u.iter().filter(|u| matches!(u, Update::Entry(Entry::Agent(_)))).count() == 2
    });
    assert!(updates.contains(&Update::Entry(Entry::Agent("gpt-a medium".into()))), "{updates:?}");
    assert!(updates.contains(&Update::Entry(Entry::Agent("personal high".into()))), "{updates:?}");
}

#[test]
fn codex_goes_back_to_the_configured_default_after_starting_on_a_chosen_model() {
    let spec = Spec { protocol: Protocol::Codex, model: Some("gpt-a".into()), ..Spec::default() };
    let mut c = chat("models-codex-configured.txt", spec);
    until(&mut c, "the thread", |c, u| c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Session(_))));
    assert_eq!(c.model_defaults(), (Some("personal".into()), Some("high".into())), "as its config says");
    c.set_model(None, None);
    c.send("Summarize");
    let updates = until(&mut c, "the turn", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    });
    assert!(updates.contains(&Update::Entry(Entry::Agent("personal high".into()))), "not the catalog's: {updates:?}");
}

#[test]
fn codex_is_given_only_a_model_it_lists() {
    let spec = |model: &str| Spec { protocol: Protocol::Codex, model: Some(model.into()), ..Spec::default() };
    let mut c = chat("models-codex.txt", spec("gpt-b"));
    let updates = until(&mut c, "the thread", |_, u| u.iter().any(|u| matches!(u, Update::Session(_))));
    assert_eq!(models_of(&updates), [("gpt-a".into(), true), ("gpt-b".into(), false), ("gpt-old".into(), false)]);
    assert!(updates
        .iter()
        .any(|u| matches!(u, Update::Models(list) if list.iter().any(|m| m.id == "gpt-old" && m.hidden))));
    assert!(refused(&updates).is_empty());
    c.stop();
    // A hidden id is still valid when supplied directly.
    let mut c = chat("models-codex.txt", spec("gpt-old"));
    let updates = until(&mut c, "the thread", |_, u| u.iter().any(|u| matches!(u, Update::Session(_))));
    assert!(refused(&updates).is_empty());
    c.stop();
    // It would take any: one it doesn't list is not asked for.
    let mut c = chat("models-codex.txt", spec("gpt-9"));
    let updates = until(&mut c, "the thread", |_, u| u.iter().any(|u| matches!(u, Update::Session(_))));
    assert_eq!(refused(&updates), ["gpt-9"]);
    c.stop();
    for (fixture, allow_unlisted_model) in [("models-codex-partial.txt", false), ("models-codex.txt", true)] {
        let mut c = chat(fixture, Spec { allow_unlisted_model, ..spec("custom") });
        let updates = until(&mut c, "the thread", |_, u| u.iter().any(|u| matches!(u, Update::Session(_))));
        assert!(refused(&updates).is_empty());
        c.stop();
    }
    // A version that lists none: asked for as it is.
    let mut c = chat("models-codex-unlisted.txt", spec("gpt-9"));
    let updates = until(&mut c, "the thread", |_, u| u.iter().any(|u| matches!(u, Update::Session(_))));
    assert!(models_of(&updates).is_empty());
    assert!(refused(&updates).is_empty());
    c.stop();
}

#[test]
fn acp_sets_the_model_by_its_config_option_or_as_the_session_model() {
    let spec = |model: &str| Spec { model: Some(model.into()), ..Spec::default() };
    // In groups too; refused by the agent: left on its own.
    let mut c = chat("models-acp.txt", spec("openai/gpt"));
    let updates = until(&mut c, "the refusal", |_, u| !refused(u).is_empty());
    assert_eq!(
        models_of(&updates),
        [("anthropic/opus".into(), true), ("anthropic/haiku".into(), false), ("openai/gpt".into(), false)]
    );
    assert_eq!(refused(&updates), ["openai/gpt"]);
    c.stop();
    // A custom id is tried too. The agent rejects it.
    let mut c = chat("models-acp.txt", spec("gemini/pro"));
    assert_eq!(refused(&until(&mut c, "the refusal", |_, u| !refused(u).is_empty())), ["gemini/pro"]);
    c.stop();
    // The session's `models`: set as the session model, and taken.
    let mut c = chat("models-acp-models.txt", spec("haiku"));
    let updates = until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    assert_eq!(models_of(&updates), [("fable-5".into(), true), ("haiku".into(), false)]);
    assert!(refused(&updates).is_empty());
    c.stop();
}

/// A session picked up again whose reply says nothing of models may be on the one set when it was made.
#[test]
fn acp_says_nothing_of_the_model_on_a_session_picked_up_without_models() {
    let spec = Spec { session: Some("s-1".into()), model: Some("haiku".into()), ..Spec::default() };
    let mut c = chat("load-fails-resume-works.txt", spec);
    let updates = until(&mut c, "the session", |c, u| c.status() == Status::Idle && !u.is_empty());
    assert_eq!(updates, [Update::Session("s-1".into())]);
    c.stop();
}

#[test]
fn models_are_listed_from_the_handshake_alone() {
    let fixture = |name: &str| Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    let spec = |protocol, name: &str| Spec {
        protocol,
        program: std::env::current_exe().unwrap().display().to_string(),
        args: vec!["fake_agent".into(), "--exact".into(), "--nocapture".into(), "--test-threads=1".into()],
        env: vec![(FIXTURE_ENV.into(), fixture(name).display().to_string())],
        cwd: Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf(),
        ..Spec::default()
    };
    let ids = |models: Vec<duolo_core::models::ModelInfo>| models.into_iter().map(|m| m.id).collect::<Vec<_>>();
    let timeout = Duration::from_secs(60);
    assert_eq!(
        ids(Chat::list_models(spec(Protocol::Claude, "models-claude.txt"), timeout).unwrap()),
        ["opus", "haiku"]
    );
    assert_eq!(
        ids(Chat::list_models(spec(Protocol::Codex, "models-codex.txt"), timeout).unwrap()),
        ["gpt-a", "gpt-b", "gpt-old"]
    );
    // A declared extension may supply models at initialization or via a session-free request.
    let acp = |fixture| Spec { acp_model_list: Some("demo/list_models".into()), ..spec(Protocol::Acp, fixture) };
    let init = Chat::list_models(acp("models-acp-init.txt"), timeout).unwrap();
    assert!(init[0].default);
    assert_eq!(ids(init), ["m"]);
    assert_eq!(ids(Chat::list_models(acp("models-acp-list.txt"), timeout).unwrap()), ["m", "n"]);
    // Without an extension, no probe session is started.
    assert!(Chat::list_models(spec(Protocol::Acp, "models-acp.txt"), timeout).unwrap().is_empty());
}

/// The real agent's handshake lists its models; `cargo test -p duolo-chat --test chat real_models -- --ignored`.
fn real_models(agent: &str) -> Vec<duolo_core::models::ModelInfo> {
    let dir = std::env::temp_dir().join(format!("duolo-models-{agent}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (registry, _) = Registry::load(&Config::default(), &dir.join("no-plugins"));
    let plugin = registry.get(&AgentKind(agent.into())).unwrap();
    let launch = plugin.chat().unwrap();
    let spec = Spec {
        protocol: Protocol::from_name(&launch.protocol).unwrap(),
        acp_model_list: plugin.acp_model_list().map(String::from),
        program: launch.program,
        args: launch.args,
        env: launch.env,
        env_remove: registry.env_remove(),
        cwd: dir.clone(),
        ..Spec::default()
    };
    let models = Chat::list_models(spec, Duration::from_secs(30)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!models.is_empty(), "{agent} listed no models");
    models
}

#[test]
#[ignore = "needs a logged-in claude"]
fn real_models_claude() {
    let models = real_models("claude");
    eprintln!("{models:#?}");
    assert!(models.iter().any(|m| m.default), "the default is marked");
}

#[test]
#[ignore = "needs a logged-in codex"]
fn real_models_codex() {
    eprintln!("{:#?}", real_models("codex"));
}

#[test]
#[ignore = "requires the installed agent"]
fn real_models_grok() {
    real_models("grok");
}

fn isolated_pi(dir: &Path, fixture: &str) -> Spec {
    let (registry, _) = Registry::load(&Config::default(), &dir.join("no-plugins"));
    let mut launch = registry.get(&AgentKind("pi".into())).unwrap().chat().unwrap();
    let extension = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(fixture);
    launch.args.extend(["--no-extensions", "--no-skills", "--no-mcp", "-e"].map(String::from));
    launch.args.push(extension.display().to_string());
    launch.env.push(("PI_CODING_AGENT_DIR".into(), dir.join("agent").display().to_string()));
    launch.env.push(("HOME".into(), dir.display().to_string()));
    Spec {
        protocol: Protocol::from_name(&launch.protocol).unwrap(),
        program: launch.program,
        args: launch.args,
        env: launch.env,
        env_remove: registry.env_remove(),
        cwd: dir.to_path_buf(),
        resume_session_args: launch.resume_session_args,
        ..Spec::default()
    }
}

/// Exercises the actual CLI, including simultaneous dialogs and the command's handled disposition.
#[test]
#[ignore = "requires Pi with native RPC, no model required"]
fn real_pi_extension_dialogs() {
    use duolo_core::FormAnswer;
    let dir = std::env::temp_dir().join(format!("duolo-pi-dialogs-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut c = Chat::spawn(Spec {
        permission: Permission::Full,
        prompt: Some("/duolotest".into()),
        ..isolated_pi(&dir, "pi-dialogs.mjs")
    })
    .unwrap();
    for title in ["Proceed?", "Color?", "Name?", "Edit", "First?", "Second?"] {
        until(&mut c, title, |c, _| {
            c.status() == Status::Asking || c.status() == Status::Idle || matches!(c.status(), Status::Exited { .. })
        });
        let ask = c.ask().unwrap_or_else(|| panic!("missing {title}: {:?}", c.error()));
        assert_eq!(ask.tool, title);
        if title == "Proceed?" {
            assert_eq!(ask.target, "A local test.");
            assert!(c.answer(ask.id, 1));
            continue;
        }
        let q = &ask.questions[0];
        let mut answer = FormAnswer::default();
        match title {
            "Color?" => {
                assert_eq!(q.options[1].label, "Blue");
                answer.picked.push(1);
            }
            "Name?" => assert_eq!(q.text_input.as_ref().unwrap().placeholder, "Type here"),
            "Edit" => {
                let text = q.text_input.as_ref().unwrap();
                assert!(text.multiline);
                assert_eq!(text.prefill, "  one\n  two");
                answer.text = "  new\n  text\n".into();
            }
            _ => answer.text = title.into(),
        }
        assert!(c.answer_form(ask.id, &[answer]));
    }
    until(&mut c, "handled", |c, _| c.status() == Status::Idle);
    assert_eq!(c.error(), None);
    for (command, outcome) in [("/duolocancel", "cancelled.json"), ("/duolotimeout", "expired.json")] {
        c.send(command);
        until(&mut c, command, |c, _| c.status() == Status::Asking);
        let ask = c.ask().unwrap();
        if command == "/duolocancel" {
            c.cancel();
        }
        until(&mut c, "idle", |c, _| c.status() == Status::Idle);
        assert_eq!(c.error(), None);
        assert!(c.ask().is_none());
        assert!(!c.answer_form(ask.id, &[FormAnswer::default()]));
        assert_eq!(std::fs::read_to_string(dir.join(outcome)).unwrap(), "true");
    }
    c.stop();
    let answers: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("answers.json")).unwrap()).unwrap();
    assert_eq!(answers, serde_json::json!([false, "Blue", "", "  new\n  text\n", "First?", "Second?"]));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pi_resumes_with_history_and_waits_through_retries() {
    let mut c = chat(
        "pi-rpc.txt",
        Spec {
            protocol: Protocol::Pi,
            session: Some("session-1".into()),
            require_session: true,
            prompt: Some("Do not resend".into()),
            model: Some("provider/missing".into()),
            ..Spec::default()
        },
    );
    let history = until(&mut c, "the session", |c, _| c.status() == Status::Idle);
    assert_eq!(
        history,
        [
            Update::History(vec![
                Entry::User("Previous".into()),
                Entry::Agent("Saved answer".into()),
                Entry::Tool { tool: "read".into(), target: "README.md".into() }
            ]),
            Update::Session("session-1".into()),
            Update::ModelRefused("provider/missing".into())
        ]
    );
    c.send(Outgoing { delivery: Some(41), ..Outgoing::from("Choose") });
    let mut turn = until(&mut c, "the dialog", |c, _| c.status() == Status::Asking);
    let ask = c.ask().unwrap();
    // The hand-back queued behind this form must keep its own delivery number through the retry.
    c.send(Outgoing { delivery: Some(42), ..Outgoing::from("Again") });
    assert!(!c.answer(ask.id, 0));
    assert!(c.answer_form(ask.id, &[duolo_core::FormAnswer { picked: vec![1], ..Default::default() }]));
    turn.extend(until(&mut c, "settled", |c, events| {
        c.status() == Status::Idle && events.iter().any(|u| matches!(u, Update::TurnFailed(_)))
    }));
    assert_eq!(
        turn,
        [
            Update::Sent { text: "Choose".into(), images: vec![], delivery: Some(41) },
            Update::Entry(Entry::Agent("Checking.".into())),
            Update::Entry(Entry::Tool { tool: "bash".into(), target: "pwd".into() }),
            Update::Entry(Entry::Agent("Picked Blue.".into())),
            Update::Sent { text: "Again".into(), images: vec![], delivery: Some(42) },
            // The refused turn is said once as an update too, for clients that only see the task's events.
            Update::TurnFailed("Offline".into())
        ]
    );
    assert_eq!(c.error().as_deref(), Some("Offline"));
    c.send("/local");
    until(&mut c, "legacy command", |c, _| c.status() == Status::Idle);
    assert_eq!(c.error(), None);
}

#[test]
fn pi_refuses_an_unrelated_session() {
    let mut c = chat(
        "pi-rpc.txt",
        Spec {
            protocol: Protocol::Pi,
            session: Some("different".into()),
            require_session: true,
            prompt: Some("Never replay".into()),
            ..Spec::default()
        },
    );
    let updates = until(&mut c, "exit", |c, _| matches!(c.status(), Status::Exited { .. }));
    assert!(c.session_lost() && updates.is_empty());
}

#[test]
#[ignore = "requires Pi with native RPC, uses a loopback model"]
fn real_pi_chat_and_resume() {
    let dir = std::env::temp_dir().join(format!("duolo-pi-chat-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let mut spec = Spec {
        prompt: Some("Local test".into()),
        model: Some("duolo-local/example".into()),
        ..isolated_pi(&dir, "pi-model.mjs")
    };
    spec.args.extend(["--model", "duolo-local/example"].map(String::from));
    let mut c = Chat::spawn(spec.clone()).unwrap();
    let updates = until(&mut c, "the local reply", |c, _| matches!(c.status(), Status::Idle | Status::Exited { .. }));
    assert_eq!(c.error(), None);
    assert_eq!(updates.iter().filter(|u| matches!(u, Update::Entry(Entry::Agent(_)))).count(), 1, "{updates:?}");
    assert!(updates.contains(&Update::Entry(Entry::Agent("Local reply.".into()))));
    let Update::Session(id) = &updates[0] else { panic!("{updates:?}") };
    c.stop();
    let mut c = Chat::spawn(Spec { session: Some(id.clone()), require_session: true, ..spec }).unwrap();
    let resumed = until(&mut c, "resume", |c, _| matches!(c.status(), Status::Idle | Status::Exited { .. }));
    assert_eq!(c.error(), None);
    assert_eq!(
        resumed,
        [
            Update::History(vec![Entry::User("Local test".into()), Entry::Agent("Local reply.".into())]),
            Update::Session(id.clone())
        ]
    );
    c.stop();
    std::fs::remove_dir_all(dir).unwrap();
}
