//! The built-in plugin with C libraries runs in a process of its own (`duolo_plugin_host::native_program`): when that
//! process dies, as a memory fault would have it, only the call it was on is lost.
#![cfg(unix)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_plugin_api::protocol::CommandRunParams;
use duolo_plugin_api::{Command, CommandResult, Overview, TaskEvent, TaskId};
use duolo_plugin_host::{Builtins, Desk, Host, HostError, HostOptions};
use serde_json::{json, Value};

struct FakeDesk;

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
    /// More than one message may hold: a long history must not keep the plugin from starting.
    fn legacy_state(&self) -> Value {
        json!({ "projects": [], "plans": "x".repeat(3 * 1024 * 1024) })
    }
    fn ask_agent(&self, _: &str) -> Result<String, String> {
        Ok("feat/x".into())
    }
}

fn run(host: &Host, command: &str, args: Value) -> Result<Value, HostError> {
    let params = CommandRunParams { command: command.into(), task: None, agent: None, args: vec![args.to_string()] };
    host.run_command("duolo.database", params)
}

/// The plugin processes this test started.
fn plugin_pids() -> Vec<String> {
    let me = std::process::id().to_string();
    let out = std::process::Command::new("pgrep").args(["-P", &me, "-f", "__plugin duolo.database"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn a_crashing_database_library_does_not_take_duolo_along() {
    let root = tempfile::tempdir().unwrap();
    let options = HostOptions {
        tick: Duration::from_millis(20),
        backoff: Duration::from_millis(1),
        natives: duolo_builtins::natives(),
        native_program: Some(env!("CARGO_BIN_EXE_duolo").into()),
        builtins: Builtins::new(duolo_builtins::manifests()),
        secrets: Arc::new(duolo_plugin_host::secrets::MemorySecrets::default()),
        ..HostOptions::default()
    };
    let host = Host::start(Paths::at(root.path()), Arc::new(FakeDesk), options);
    assert!(plugin_pids().is_empty(), "nothing runs before it is used");

    let target = json!({ "kind": "sqlite", "path": root.path().join("shop.db") });
    std::fs::write(root.path().join("shop.db"), "").unwrap();
    let id = run(&host, "add", json!({ "projects": [], "name": "Shop", "target": target, "password": "" })).unwrap();
    let query = |sql: &str| run(&host, "run", json!({ "id": id, "operation": { "action": "query", "sql": sql } }));
    let answer = query("SELECT 6 * 7").unwrap();
    assert!(answer.to_string().contains("42"), "{answer}");
    let first = plugin_pids();
    assert_eq!(first.len(), 1, "it runs in a process of its own");

    // It dies in the middle of a query.
    let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";
    std::thread::scope(|scope| {
        let call = scope.spawn(|| query(endless));
        std::thread::sleep(Duration::from_millis(300));
        let begun = Instant::now();
        assert!(std::process::Command::new("kill").args(["-KILL", &first[0]]).status().unwrap().success());
        let answer = call.join().unwrap();
        assert!(answer.is_err(), "{answer:?}");
        assert!(begun.elapsed() < Duration::from_secs(5), "the caller hears at once");
    });
    assert!(host.suggest_branch("Export orders").is_some(), "the other plugins go on");

    // The next use starts it again, with what was saved.
    assert!(eventually(|| query("SELECT 6 * 7").is_ok_and(|a| a.to_string().contains("42"))));
    let second = plugin_pids();
    assert!(second.len() == 1 && second != first, "{first:?} {second:?}");
    assert_eq!(host.plugins().into_iter().find(|p| p.id == "duolo.database").unwrap().crashes, 1);

    host.shutdown();
    assert!(eventually(|| plugin_pids().is_empty()), "quitting ends it");
}
