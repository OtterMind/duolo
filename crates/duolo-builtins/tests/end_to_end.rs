//! The built-in plugins with code, run by a real plugin host: what goes in through the plugin interface and
//! what comes out of it, with nothing else of Duolo in between.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_core::wire::TaskState;
use duolo_core::Paths;
use duolo_plugin_api::protocol::{NoticeKind, TaskNoticeParams, TaskStateEntry, TaskStates, TaskStatesKind};
use duolo_plugin_api::{Command, CommandResult, Overview, TaskEvent, TaskId};
use duolo_plugin_host::{Desk, Host, HostOptions};

#[derive(Default)]
struct FakeDesk {
    notices: Mutex<Vec<TaskNoticeParams>>,
    badges: Mutex<Vec<(String, Option<u32>)>>,
    asked: Mutex<Vec<String>>,
}

impl Desk for FakeDesk {
    fn overview(&self) -> Overview {
        Overview::default()
    }
    fn events_since(&self, _: TaskId, _: u64) -> Vec<TaskEvent> {
        Vec::new()
    }
    fn execute(&self, _: &str, _: Command) -> CommandResult {
        CommandResult { ok: false, task: None, error: None, ..Default::default() }
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
    fn task_notice(&self, _plugin: &str, notice: TaskNoticeParams) {
        self.notices.lock().unwrap().push(notice);
    }
    fn badge(&self, plugin: &str, count: Option<u32>) {
        self.badges.lock().unwrap().push((plugin.into(), count));
    }
    fn ask_agent(&self, prompt: &str) -> Result<String, String> {
        self.asked.lock().unwrap().push(prompt.into());
        Ok("`feat/Export orders as CSV`".into())
    }
}

fn host() -> (tempfile::TempDir, Arc<FakeDesk>, Host) {
    let root = tempfile::tempdir().unwrap();
    let desk = Arc::new(FakeDesk::default());
    let options = HostOptions {
        tick: Duration::from_millis(20),
        natives: duolo_builtins::natives(),
        builtins: duolo_plugin_host::Builtins::new(duolo_builtins::manifests()),
        ..HostOptions::default()
    };
    let host = Host::start(Paths::at(root.path()), desk.clone(), options);
    (root, desk, host)
}

fn states(at: u64, tasks: &[(u64, TaskState)]) -> TaskStates {
    let tasks = tasks
        .iter()
        .map(|&(task, state)| TaskStateEntry { task: TaskId(task), state, automation: false, waiting: Vec::new() })
        .collect();
    TaskStates { kind: TaskStatesKind::TaskStates, at, tasks }
}

fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn reminders_go_from_task_states_to_a_notice_and_the_badge() {
    let (_root, desk, host) = host();
    // The plugin wakes on its first `task_states`; deliver until it has seen the starting point.
    let start = states(0, &[(1, TaskState::Writing)]);
    assert!(eventually(|| {
        host.deliver_states(&start);
        !desk.badges.lock().unwrap().is_empty()
    }));
    // The app sends the states with every snapshot, several times a second, and only the latest one waits in
    // the plugin's queue. Waiting for the user has to hold for a moment before it counts.
    let mut at = 100;
    assert!(eventually(|| {
        host.deliver_states(&states(at, &[(1, TaskState::NeedsYou)]));
        at += 250;
        !desk.notices.lock().unwrap().is_empty()
    }));
    let notice = desk.notices.lock().unwrap()[0].clone();
    assert_eq!((notice.task, notice.kind, notice.state), (TaskId(1), NoticeKind::NeedsYou, TaskState::NeedsYou));
    assert!(eventually(|| desk.badges.lock().unwrap().last() == Some(&("duolo.notifications".into(), Some(1)))));
    host.shutdown();
    assert_eq!(
        desk.badges.lock().unwrap().last(),
        Some(&("duolo.notifications".into(), None)),
        "cleared when it stops"
    );
}

#[test]
fn naming_asks_the_agent_and_cleans_the_answer() {
    let (_root, desk, host) = host();
    assert_eq!(host.suggest_branch("Export orders as CSV").as_deref(), Some("feat/export-orders-as-csv"));
    assert!(desk.asked.lock().unwrap()[0].ends_with("Export orders as CSV"));
    assert_eq!(host.suggest_branch("   "), None);
    host.shutdown();
}

#[test]
fn issues_come_from_the_task_source_plugin() {
    use duolo_plugin_api::protocol::task_source;
    duolo_core::i18n::set_locale("en");
    let (root, _desk, host) = host();
    // A folder that is no repository on GitHub: the plugin says so, in the user's language.
    let folder = root.path().join("notes");
    std::fs::create_dir(&folder).unwrap();
    let args = vec![folder.display().to_string(), String::new(), "false".into()];
    let err = host.task_source(task_source::LIST, args).unwrap_err();
    let shown = err.into_user_error().localized();
    assert!(shown.contains("GitHub"), "{shown}");
    host.shutdown();

    // Turned off: no plugin offers task sources.
    duolo_plugin_host::state::set_enabled(&Paths::at(root.path()).plugin_state_file(), "duolo.github-issues", false)
        .unwrap();
    let options = HostOptions {
        natives: duolo_builtins::natives(),
        builtins: duolo_plugin_host::Builtins::new(duolo_builtins::manifests()),
        ..HostOptions::default()
    };
    let host = Host::start(Paths::at(root.path()), Arc::new(FakeDesk::default()), options);
    let err = host.task_source(task_source::FETCH, vec![String::new(), "#1".into(), String::new()]).unwrap_err();
    assert_eq!(err, duolo_plugin_host::HostError::NoTaskSource);
    host.shutdown();
}

#[test]
fn database_statements_run_side_by_side() {
    use duolo_plugin_api::protocol::CommandRunParams;
    use serde_json::{json, Value};
    let (root, _desk, host) = host();
    let host = Arc::new(host);
    let run = |host: &Host, command: &str, args: Value| {
        let params =
            CommandRunParams { command: command.into(), task: None, agent: None, args: vec![args.to_string()] };
        host.run_command("duolo.database", params)
    };
    let file = root.path().join("shop.db");
    // An empty file is an empty SQLite database.
    std::fs::write(&file, b"").unwrap();
    let target = json!({ "kind": "sqlite", "path": file });
    let id = run(&host, "add", json!({ "project": "shop", "name": "", "target": target, "password": "" })).unwrap();
    let statement =
        |sql: &str| json!({ "project": "shop", "id": id, "operation": { "action": "execute", "sql": sql } });
    run(&host, "run", statement("CREATE TABLE t (n INTEGER)")).unwrap();
    // Statements are jobs: the panel's other calls and other statements don't wait for each other.
    let calls: Vec<_> = (0..4)
        .map(|n| {
            let (host, args) = (host.clone(), statement(&format!("INSERT INTO t VALUES ({n})")));
            std::thread::spawn(move || run(&host, "run", args))
        })
        .collect();
    for call in calls {
        call.join().unwrap().unwrap();
    }
    let count =
        json!({ "project": "shop", "id": id, "operation": { "action": "query", "sql": "SELECT count(*) FROM t" } });
    assert_eq!(run(&host, "run", count).unwrap()["rows"], json!([["4"]]));
    let history = run(&host, "history", json!({ "project": "shop", "id": id })).unwrap();
    assert_eq!(history.as_array().unwrap().len(), 6, "the jobs keep the history too");
    host.shutdown();
}
