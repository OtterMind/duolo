//! 不开界面的 Duolo：照桌面应用的后台循环跑引擎，用来在单独的数据目录里把调度 bot 从头到尾走一遍。
//!
//! ```sh
//! cargo build -p duolo-cli && cargo build -p duolo-engine --example headless
//! DUOLO_HOME=/tmp/duolo-e2e DUOLO_LOCALE=zh-CN target/debug/examples/headless /tmp/duolo-e2e/ctl
//! ```
//!
//! - 必须设 `DUOLO_HOME`，不碰正式的数据目录；`duolo` 命令（bot 用）和钩子程序都是同目录下构建出来的 `duolo`。
//! - 往 `<ctl>` 里放 `*.json`，内容是一条 [`Command`]（和手机发的一样），按文件名顺序执行，执行完改名成 `.done`。
//!   另外支持 `{"type": "add_project", "path": "..."}`。
//! - 标准输出一行一件事：对话、工具、状态、审阅、方案的变化、命令的结果。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use duolo_core::wire::{ReviewFacts, TaskState};
use duolo_core::{AgentRole, Command, EventKind, Paths, TaskId, Verdict};
use duolo_engine::dispatch::{write_live, LiveTask, LIVE_EVERY_MS};
use duolo_engine::{AgentStatus, Engine};

fn main() -> anyhow::Result<()> {
    let ctl = PathBuf::from(std::env::args().nth(1).expect("usage: headless <ctl-dir>"));
    let home = std::env::var_os(duolo_core::paths::HOME_ENV).expect("set DUOLO_HOME");
    std::fs::create_dir_all(&ctl)?;
    let mut engine = Engine::open(Paths::at(PathBuf::from(&home)))?;
    // 界面语言：`DUOLO_LOCALE`，没设时跟随系统。bot 用它回话，告诉 bot 的话也用它。
    if let Some(code) = std::env::var("DUOLO_LOCALE").ok().filter(|c| !c.is_empty()) {
        duolo_core::i18n::set_locale(&code);
    }
    engine.set_reply_language(duolo_core::i18n::language_name(duolo_core::i18n::locale()));
    let name = format!("duolo{}", std::env::consts::EXE_SUFFIX);
    let cli = std::env::current_exe()?.parent().unwrap().parent().unwrap().join(&name);
    anyhow::ensure!(cli.is_file(), "build duolo-cli first: {}", cli.display());
    let bin = engine.paths().root().join("bin");
    std::fs::create_dir_all(&bin)?;
    let _ = std::fs::remove_file(bin.join(&name));
    #[cfg(unix)]
    std::os::unix::fs::symlink(&cli, bin.join(&name))?;
    #[cfg(not(unix))]
    std::fs::copy(&cli, bin.join(&name))?;
    engine.set_cli_dir(bin);
    engine.set_hook_program(cli);
    println!("[ready] home={}", Path::new(&home).display());

    let engine = Mutex::new(engine);
    let mut plans = String::new();
    let mut live_at = Instant::now() - Duration::from_secs(60);
    loop {
        run_commands(&engine, &ctl);
        let mut e = engine.lock().unwrap();
        e.sync();
        e.retry_failed_resumes();
        e.poll_reviews();
        e.deliver_inbox();
        for event in e.poll_events() {
            print_event(event.task, &event.kind);
        }
        let now = serde_json::to_string(&e.state().plans)?;
        if now != plans {
            println!("[plans] {now}");
            plans = now;
        }
        if live_at.elapsed().as_millis() as u64 >= LIVE_EVERY_MS {
            live_at = Instant::now();
            let tasks = states(&mut e);
            write_live(e.paths(), tasks)?;
        }
        drop(e);
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// 执行 `<ctl>` 里新放进来的命令。
fn run_commands(engine: &Mutex<Engine>, ctl: &Path) {
    let mut files: Vec<_> = std::fs::read_dir(ctl)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::rename(&file, file.with_extension("done"));
        println!("[cmd] {}", text.trim());
        let value: serde_json::Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(err) => {
                println!("[cmd-error] {err}");
                continue;
            }
        };
        if value["type"] == "add_project" {
            let path = PathBuf::from(value["path"].as_str().unwrap_or_default());
            match engine.lock().unwrap().add_project(&path) {
                Ok(id) => println!("[cmd-ok] project {id}"),
                Err(err) => println!("[cmd-error] {err:#}"),
            }
            continue;
        }
        match serde_json::from_value::<Command>(value) {
            Ok(command) => {
                let result = duolo_engine::ops::execute_from(engine, Some("headless"), command);
                println!("[cmd-result] {}", serde_json::to_string(&result).unwrap_or_default());
            }
            Err(err) => println!("[cmd-error] {err}"),
        }
    }
}

fn print_event(task: TaskId, kind: &EventKind) {
    let one = |s: &str| s.replace('\n', "\n    ");
    match kind {
        EventKind::TaskCreated { title, branch } => println!("[#{task} created] {title} ({branch})"),
        EventKind::TaskRenamed { title, branch } => println!("[#{task} renamed] {title} ({branch})"),
        EventKind::TaskClosed => println!("[#{task} closed]"),
        EventKind::ConversationStarted => println!("[#{task} new conversation]"),
        EventKind::Message { speaker, text, .. } => println!("[#{task} {speaker:?}] {}", one(text)),
        EventKind::Tool { tool, target, .. } => println!("[#{task} tool] {tool} {}", one(target)),
        EventKind::Status { status, .. } => println!("[#{task} status] {status}"),
        EventKind::Prompt { question, detail, options, .. } => {
            println!("[#{task} PROMPT] {question} | {detail} | {options:?}")
        }
        EventKind::Approval { tool, target, .. } => println!("[#{task} approval] {tool} {target}"),
        EventKind::ReviewStarted { reviewer } => println!("[#{task} review-started] {reviewer}"),
        EventKind::ReviewFinished { ok, verdict, issues, summary } => {
            println!("[#{task} review-finished] ok={ok} {verdict} issues={issues} {}", one(summary))
        }
        EventKind::Diff { files, insertions, deletions } => {
            println!("[#{task} diff] {files} +{insertions} -{deletions}")
        }
        other => println!("[#{task}] {other:?}"),
    }
}

/// 各任务的列表状态，和桌面应用的快照一样算（见 duolo-app 的 view.rs）。
fn states(engine: &mut Engine) -> BTreeMap<TaskId, LiveTask> {
    let tasks: Vec<_> = engine.state().tasks.clone();
    let mut out = BTreeMap::new();
    for task in tasks {
        let writer = task.agent_with_role(AgentRole::Writer).map(|a| task.key(a.id));
        let status = writer.map_or(AgentStatus::NotStarted, |key| engine.agent_status(key));
        let since = writer.and_then(|key| engine.status_since(key)).unwrap_or(0);
        let reviewing = engine.review_started_at(task.id).is_some();
        let review = task.review.as_ref().map(|r| ReviewFacts {
            ok: r.ok,
            verdict: match r.verdict() {
                Verdict::Pass => "pass",
                Verdict::Issues(_) => "issues",
                Verdict::Unknown => "unknown",
            },
            finished_at: r.finished_at * 1000,
        });
        out.insert(task.id, LiveTask { state: TaskState::of(status.code(), reviewing, review, since), reviewing });
    }
    out
}
