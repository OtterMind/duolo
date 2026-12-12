//! 用录下来的真实收发跑一遍聊天模式：测试程序自己当假 Agent（见 `duolo_chat::testing`）。

use std::path::Path;
use std::time::{Duration, Instant};

use duolo_agent::Registry;
use duolo_chat::testing::{serve_if_asked, FIXTURE_ENV};
use duolo_chat::{Chat, Entry, Protocol, Spec, Status, Update};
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
            Update::Sent { text: "Run the tests".into(), images: Vec::new() },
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
    let Update::History(history) = &updates[0] else { panic!("{updates:?}") };
    assert_eq!(history.len(), 4, "{history:?}");
    assert!(matches!(&history[0], Entry::User(text) if text.starts_with("Create a file hello.txt")));
    assert_eq!(updates[1], Update::Session("ses_1".into()));
    assert_eq!(updates.len(), 2, "接回的会话不再发第一句话");
}

#[test]
fn opencode_turn_matches_the_recording() {
    let mut c = chat("opencode-1.19.6.txt", Spec { prompt: Some("Create a file".into()), ..Spec::default() });
    let updates = until(&mut c, "the turn", |c, u| c.status() == Status::Idle && u.len() >= 5);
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
    assert_eq!(ask.options.first().map(String::as_str), Some("Allow"));
    assert!(c.answer(ask.id, 0));
    updates.extend(until(&mut c, "the reply", |c, u| {
        c.status() == Status::Idle && u.iter().any(|u| matches!(u, Update::Entry(Entry::Agent(_))))
    }));
    // 新开的会话，编号要等它收到第一句话才说。
    assert_eq!(updates[0], Update::Sent { text: "Create a file".into(), images: Vec::new() });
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

/// 用真的 Agent 跑一遍：开会话、干活（要授权时都允许）、退出后接回同一个会话再问一句。
/// 要装好、登录好对应的 CLI，手动运行，例如：
/// `cargo test -p duolo-chat --test chat real_claude -- --ignored`
/// 同时设 `DUOLO_CHAT_RECORD=<文件>` 就把收发录下来，整理后放进 `tests/fixtures/` 当测试数据。
fn real_agent(agent: &str) {
    let dir = std::env::temp_dir().join(format!("duolo-chat-{agent}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("README.md"), "# Demo\n").unwrap();
    let (registry, _) = Registry::load(&Config::default(), &dir.join("no-plugins"));
    let launch = registry.get(&AgentKind(agent.into())).unwrap().chat().unwrap();
    let real = |session: Option<String>, prompt: Option<&str>| {
        Chat::spawn(Spec {
            protocol: Protocol::from_name(&launch.protocol).unwrap(),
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
    let launch = registry.get(&AgentKind(agent.into())).unwrap().chat().unwrap();
    let mut c = Chat::spawn(Spec {
        protocol: Protocol::from_name(&launch.protocol).unwrap(),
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
