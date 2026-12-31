//! 每个内置的 Agent 插件都要通过的检查。加新插件时在它的 `fixtures/` 里放上真实的画面和会话记录，这里不用改
//! （新的会话记录格式除外：在 [`session_file`] 里写明放在哪里）。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use duolo_agent::{Entry, Home, Plugin, Registry, Sessions, Start};
use duolo_core::process::Prompted;
use duolo_core::{AgentRole, Config, Permission};
use duolo_pty::{classify, AgentState, Rules};

use crate::prompt::{is_choosing, parse_prompt};

const QUIET: Duration = Duration::from_secs(10);

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn builtin() -> Registry {
    Registry::load(&Config::default(), Path::new("no-such-dir")).0
}

fn fixture_path(plugin: &Plugin, name: &str) -> PathBuf {
    repo().join("crates/duolo-agent/agents").join(plugin.id()).join("fixtures").join(name)
}

fn fixture(plugin: &Plugin, name: &str) -> String {
    let path = fixture_path(plugin, name);
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display())).replace("\r\n", "\n")
}

fn state(plugin: &Plugin, name: &str) -> AgentState {
    let screen = plugin.screen();
    let rules = Rules { approval: screen.approval.clone(), busy: screen.busy.clone() };
    classify(&rules, &fixture(plugin, name), QUIET)
}

#[test]
fn every_folder_is_a_builtin_plugin() {
    let mut folders: Vec<String> = std::fs::read_dir(repo().join("crates/duolo-agent/agents"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let registry = builtin();
    let mut ids: Vec<String> = registry.iter().map(|p| p.id().to_string()).collect();
    folders.sort();
    ids.sort();
    assert_eq!(folders, ids);
}

#[test]
fn has_what_the_interface_shows() {
    for p in builtin().iter() {
        assert_eq!(p.install(), p.install_runnable().unwrap_or_default(), "{}", p.id());
        let icon = p.icon().unwrap();
        assert!(icon.starts_with("<svg") && icon.contains("viewBox") && icon.contains("xmlns"), "{} 的图标", p.id());
        assert!(!icon.contains("<script"), "{} 的图标", p.id());
        assert!(duolo_agent::icon::shapes(p.id(), icon).is_some(), "{} icon shapes", p.id());
        if let Some(logo) = p.logo() {
            assert!(logo.starts_with("<svg") && logo.contains("viewBox") && logo.contains("xmlns"), "{} logo", p.id());
            assert!(!logo.contains("<script"), "{} logo script", p.id());
            assert!(!logo.contains("currentColor"), "{} logo currentColor", p.id());
        }
        assert!(!p.keys().interrupt.is_empty() && !p.keys().newline.is_empty(), "{} 的按键", p.id());
        let screen = p.screen();
        for word in screen.approval.iter().chain(&screen.busy).chain(&screen.choosing) {
            assert_eq!(*word, word.to_lowercase(), "{}：画面文字按小写比较", p.id());
            assert!(!word.trim().is_empty(), "{}：空的会匹配所有画面", p.id());
        }
    }
}

#[test]
fn prompt_arrives_whole_and_is_never_an_option() {
    let prompts = ["fix it", "- fix the login\n- add tests", "--help", "@notes do this", "导出订单 \"CSV\" & 100%"];
    for p in builtin().iter() {
        for prompt in prompts {
            let launch = p.launch(Start {
                role: AgentRole::Writer,
                resume: false,
                session: None,
                hooks: None,
                prompt: Some(prompt),
                instructions: None,
                instructions_by_file: None,
                permission: Permission::Own,
                args: &[],
                model: None,
            });
            match launch.paste {
                Some(paste) => assert_eq!(paste, prompt),
                None => {
                    let last = launch.args.last().unwrap();
                    assert!(last.ends_with(prompt), "{}: {:?}", p.id(), launch.args);
                    let guarded = launch.args.len() > 1 && launch.args[launch.args.len() - 2] == "--";
                    assert!(guarded || !last.starts_with('-') || last.len() > prompt.len(), "{}: {last:?}", p.id());
                }
            }
        }
        let blank = p.launch(Start {
            role: AgentRole::Writer,
            resume: false,
            session: None,
            hooks: None,
            prompt: None,
            instructions: None,
            instructions_by_file: None,
            permission: Permission::Own,
            args: &[],
            model: None,
        });
        assert!(blank.paste.is_none() && !blank.args.iter().any(|a| a == "--"), "{}: {:?}", p.id(), blank.args);
        let resumed = p.launch(Start {
            role: AgentRole::Writer,
            resume: true,
            session: None,
            hooks: None,
            prompt: None,
            instructions: None,
            instructions_by_file: None,
            permission: Permission::Own,
            args: &[],
            model: None,
        });
        if p.can_resume(None) {
            assert_ne!(resumed.args, blank.args, "{} 不能恢复会话", p.id());
        }
        // A basic adapter (launch only, docs/agents.md) may have no way back into a session; one that declares it
        // must put the session id where it belongs.
        if p.resumes_session() {
            let by_id = p.launch(Start {
                role: AgentRole::Writer,
                resume: true,
                session: Some(SESSION),
                hooks: None,
                prompt: None,
                instructions: None,
                instructions_by_file: None,
                permission: Permission::Own,
                args: &[],
                model: None,
            });
            assert!(by_id.args.iter().any(|a| a.contains(SESSION)), "{} cannot resume a session by id", p.id());
        }
        if p.assigns_session() {
            let start = Start {
                role: AgentRole::Writer,
                resume: false,
                session: Some(SESSION),
                hooks: None,
                prompt: Some("- x"),
                instructions: None,
                instructions_by_file: None,
                permission: Permission::Own,
                args: &[],
                model: None,
            };
            let launch = p.launch(start);
            let at = launch.args.iter().position(|a| a.contains(SESSION)).expect("定好的会话编号要交给它");
            assert!(launch.paste.is_some() || at < launch.args.len() - 1, "{}：编号要在提示词前面", p.id());
        }
    }
}

#[test]
/// Checks what is declared: some agents ask for no approval (pi), some show no dialog at startup, some show no fixed
/// words while working (they report their status). A basic adapter without `fixtures/` declares no screen words of
/// its own and goes by the common ones, the terminal title and how recently it wrote anything.
fn recognizes_its_own_screens() {
    for p in builtin().iter() {
        let id = p.id();
        let screen = p.screen();
        if !fixture_path(p, "").exists() {
            let common = duolo_agent::Screen::default();
            let own = (&screen.approval, &screen.busy, &screen.choosing, &screen.cursor);
            let words = (&common.approval, &common.busy, &common.choosing, &common.cursor);
            assert_eq!(own, words, "{id}: screen words of its own need real screens in fixtures/");
            continue;
        }
        let has = |name: &str| fixture_path(p, name).exists();
        let choosing = |name: &str| is_choosing(&fixture(p, name), screen);
        if !screen.approval.is_empty() {
            assert_eq!(state(p, "approval.txt"), AgentState::NeedsInput, "{id}");
            assert!(choosing("approval.txt"), "{id}：确认框上不能发消息（回车会替用户选）");
            // 带编号的选项手机上能回答（发数字键）；没编号的（只能用方向键选）回答不了，这里不要求。
            if fixture(p, "approval.txt").contains("1. ") || fixture(p, "approval.txt").contains("1 (") {
                let prompt =
                    parse_prompt(&fixture(p, "approval.txt")).unwrap_or_else(|| panic!("{id}：认不出确认框的选项"));
                assert!(prompt.options.len() >= 2 && !prompt.question.is_empty(), "{id}: {prompt:?}");
            }
        }
        if has("dialog.txt") {
            assert!(choosing("dialog.txt"), "{id}：启动时的对话框上不能发消息");
            assert_eq!(state(p, "dialog.txt"), AgentState::NeedsInput, "{id}");
        }
        if !screen.busy.is_empty() {
            assert_eq!(state(p, "busy.txt"), AgentState::Running, "{id}");
        }
        assert_eq!(state(p, "idle.txt"), AgentState::Idle, "{id}");
        assert!(!choosing("idle.txt") && parse_prompt(&fixture(p, "idle.txt")).is_none(), "{id}");
    }
}

/// 后台命令的最后一个选项可能会吞掉后面的参数（`--allowedTools <tools...>`），和提示词之间要隔开。
#[test]
fn background_prompts_are_kept_apart_from_options() {
    for p in builtin().iter() {
        for command in [p.review(), p.quick()].into_iter().flatten() {
            // A prompt joined to its flag (`--prompt=…`) is one argument: nothing can swallow it.
            let apart = command.separator.is_some() || command.prompt_flag.is_some();
            assert!(apart, "{}: {:?}", p.id(), command.argv);
            // Or the product's program for chat mode, which may run headless too (`dsh`).
            assert!([p.command(), p.chat_command()].contains(&command.argv[0].as_str()), "{:?}", command.argv);
        }
    }
}

/// What keeps an agent from updating itself mid-conversation in the terminal (`[start].env`, `always_args`) holds
/// in chat mode too: `[chat]` is declared separately and easy to forget.
#[test]
fn chat_mode_keeps_auto_updates_off() {
    let about_updates = |s: &str| {
        let s = s.to_lowercase();
        s.contains("update") || s.contains("version_check")
    };
    for p in builtin().iter() {
        let Some(chat) = p.chat() else { continue };
        for (key, value) in p.start_env().iter().filter(|(k, _)| about_updates(k)) {
            assert!(chat.env.contains(&(key.clone(), value.clone())), "{}: [chat].env lacks {key}", p.id());
        }
        for arg in p.always_args().iter().filter(|a| about_updates(a)) {
            assert!(chat.args.contains(arg), "{}: [chat].args lacks {arg}", p.id());
        }
    }
}

/// `fixtures/session.jsonl` 要放在哪里，相对 Agent 的家目录。
fn session_file(id: &str, worktree: &str) -> PathBuf {
    match id {
        "claude" => Path::new(".claude/projects").join(worktree.replace('/', "-")).join(format!("{SESSION}.jsonl")),
        "codex" => PathBuf::from(format!(".codex/sessions/2026/11/22/rollout-2026-11-22T10-00-00-{SESSION}.jsonl")),
        "trae" => PathBuf::from(format!(".trae/cli/sessions/2026/11/22/rollout-2026-11-22T10-00-00-{SESSION}.jsonl")),
        "pi" => Path::new(".pi/agent/sessions")
            .join(format!("--{}--", worktree.trim_start_matches('/').replace('/', "-")))
            .join(format!("2026-11-22T10-00-00-000Z_{SESSION}.jsonl")),
        "grok" => {
            Path::new(".grok/sessions").join(worktree.replace('/', "%2F")).join(SESSION).join("chat_history.jsonl")
        }
        "qwen" => {
            Path::new(".qwen/projects").join(worktree.replace('/', "-")).join("chats").join(format!("{SESSION}.jsonl"))
        }
        "antigravity" => Path::new(".gemini/antigravity-cli/brain")
            .join(SESSION)
            .join(".system_generated/logs/transcript_full.jsonl"),
        "copilot" => Path::new(".copilot/session-state").join(SESSION).join("events.jsonl"),
        other => panic!("没写明 {other} 的会话记录放在哪里"),
    }
}

/// 夹具里的会话编号。
const SESSION: &str = "0199a213-81c0-7800-8aa1-bbab2f1a1c2b";

#[test]
fn reads_its_own_conversation() {
    // 2100 年，一定晚于启动的时间；和真实的一样是 UTC。
    let now = "2100-01-01T00:00:00.000Z";
    assert!(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() < 4_102_444_800);
    let worktree = "/w/shop/1-export";
    // 会话存在数据库里的 Agent（用命令列出会话）没有会话记录文件，不在这里查。
    for p in builtin().iter().filter(|p| p.reads_conversation()) {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(session_file(p.id(), worktree));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let text = fixture(p, "session.jsonl").replace("{now}", now).replace("{worktree}", worktree);
        std::fs::write(&file, text).unwrap();
        if p.id() == "antigravity" {
            let cache = home.path().join(".gemini/antigravity-cli/cache/last_conversations.json");
            std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
            std::fs::write(&cache, serde_json::json!({ worktree: SESSION }).to_string()).unwrap();
        }

        let watch = p
            .watch(Path::new(worktree), &Home::At(home.path().to_path_buf()), Sessions::default(), Vec::new())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut entries = Vec::new();
        while entries.len() < 3 {
            assert!(Instant::now() < deadline, "{}: {entries:?}", p.id());
            entries.extend(watch.take());
            std::thread::sleep(Duration::from_millis(50));
        }
        let expected = [
            Entry::User("Export orders".into()),
            Entry::Agent("On it.".into()),
            Entry::Tool { tool: "Edit".into(), target: "src/orders.ts".into() },
        ];
        // 工具名各家写法不同（Edit / edit），不分大小写比。
        let lower = |entries: &[Entry]| -> Vec<Entry> {
            entries
                .iter()
                .map(|e| match e {
                    Entry::Tool { tool, target } => Entry::Tool { tool: tool.to_lowercase(), target: target.clone() },
                    other => other.clone(),
                })
                .collect()
        };
        assert_eq!(lower(&entries), lower(&expected), "{}", p.id());
        assert_eq!(watch.session().as_deref(), Some(SESSION), "{}：认不出会话编号，只能恢复最近的一次", p.id());
    }
}

/// 除了插件自己和默认配置，代码里不出现产品的名字：要按 Agent 区分的事写进插件的声明。
#[test]
fn only_plugins_know_product_names() {
    // duolo-chat 实现各家的聊天协议，和 duolo-agent 读各家的会话记录一样，协议名就是产品名。
    let allowed = ["duolo-agent", "duolo-chat", "duolo-core/src/config.rs", "duolo-engine/src/conformance.rs"];
    let mut sources = Vec::new();
    let mut dirs = vec![repo().join("crates"), repo().join("app/src")];
    while let Some(dir) = dirs.pop() {
        for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
            // A crate's `tests` folder is test code as a whole, like what follows `#[cfg(test)]`.
            if path.is_dir() && !["target", "gen", "tests"].iter().any(|skipped| path.ends_with(skipped)) {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs" || e == "ts" || e == "tsx") {
                sources.push(path);
            }
        }
    }
    assert!(sources.len() > 60);
    // Read once: that parses every agent's declaration.
    let quoted: Vec<String> = builtin().iter().map(|plugin| format!("\"{}\"", plugin.id())).collect();
    for path in sources {
        let name = path.display().to_string().replace('\\', "/");
        if allowed.iter().any(|a| name.contains(a)) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let code: Vec<&str> = text
            .split("#[cfg(test)]")
            .next()
            .unwrap()
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect();
        let code = code.join("\n");
        for quoted in &quoted {
            assert!(!code.contains(quoted), "{name} has {quoted}");
        }
    }
}

/// 本机装了的 Agent：真的运行一次，确认参数都认得（没登录，所以只会停在登录上，不花额度）。
/// `cargo test -p duolo-engine real_commands -- --ignored --nocapture`
#[test]
#[ignore = "要装好各个 Agent"]
fn real_commands_accept_our_arguments() {
    let home = tempfile::tempdir().unwrap();
    for p in builtin().iter().filter(|p| p.is_installed()) {
        for (what, command) in [("review", p.review()), ("quick", p.quick())] {
            let Some(command) = command else { continue };
            let mut prompted = Prompted::new(&command, Some("- list\n- of things")).unwrap();
            prompted.in_dir(home.path());
            for var in ["HOME", "USERPROFILE", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
                prompted.cmd.env(var, home.path());
            }
            let log = home.path().join("log");
            let file = std::fs::File::create(&log).unwrap();
            prompted.cmd.stdout(file.try_clone().unwrap()).stderr(file);
            let (mut child, tree) = prompted.spawn().unwrap();
            let deadline = Instant::now() + Duration::from_secs(8);
            while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            tree.kill(None, Duration::from_secs(2));
            let _ = child.kill();
            let out = std::fs::read_to_string(&log).unwrap_or_default();
            println!("== {} {what}\n{out}", p.id());
            for sign in ["unknown option", "unexpected argument", "invalid value", "Input must be provided", "Usage:"] {
                assert!(!out.contains(sign), "{} {what}: {out}", p.id());
            }
            assert!(!out.trim().is_empty(), "{} {what} 什么都没说", p.id());
        }
    }
}

/// Installed agents: their chat command, with the extra instructions Duolo adds, starts and answers the ACP
/// handshake (`initialize`). Uses the real home, but no session is opened, so nothing is spent; everything it
/// started is ended afterwards.
/// `cargo test -p duolo-engine real_chat_commands -- --ignored --nocapture`
#[test]
#[ignore = "要装好各个 Agent"]
fn real_chat_commands_accept_our_arguments() {
    use std::io::{BufRead, Write};
    let dir = tempfile::tempdir().unwrap();
    let mut failed = Vec::new();
    for p in builtin().iter().filter(|p| p.is_installed()) {
        let Some(chat) = p.chat().filter(|c| c.protocol == "acp") else { continue };
        let log = dir.path().join(format!("{}.log", p.id()));
        let mut cmd = duolo_core::process::command(&chat.program);
        cmd.args(&chat.args).args(p.chat_instructions_args("Be brief.\nAnswer in English.")).envs(chat.env.clone());
        cmd.current_dir(dir.path()).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
        cmd.stderr(std::fs::File::create(&log).unwrap());
        let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd).unwrap();
        let init =
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}}"#;
        let _ = writeln!(child.stdin.as_mut().unwrap(), "{init}");
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                let reply: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                if reply["id"] == 1 {
                    let _ = tx.send(reply);
                    return;
                }
            }
        });
        let reply = rx.recv_timeout(Duration::from_secs(30));
        tree.kill(None, Duration::from_secs(2));
        let _ = child.kill();
        let _ = child.wait();
        let err = std::fs::read_to_string(&log).unwrap_or_default();
        match reply {
            Ok(reply) if reply["result"]["protocolVersion"].is_number() => {
                println!("== {} chat: {}", p.id(), reply["result"]["agentInfo"])
            }
            Ok(reply) => failed.push(format!("{} chat: {reply}\n{err}", p.id())),
            Err(_) => failed.push(format!("{} chat: no answer to initialize\n{err}", p.id())),
        }
    }
    // Every agent is tried: one broken install doesn't hide the others.
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
