//! The host with real plugin processes. The plugin is this test binary itself: when the host starts it, it
//! runs only the `fake_plugin` test, which sees `DUOLO_PLUGIN_ID` and speaks the protocol on stdin/stdout.
//! That keeps the tests free of Node, Python or shell scripts, on every system.

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_plugin_api::protocol::{AgentPromptBefore, CommandRunParams, TaskCreateBefore};
use duolo_plugin_api::{Command, CommandResult, EventKind, Overview, TaskEvent, TaskId};
use duolo_plugin_host::hooks::Budget;
use duolo_plugin_host::{Desk, Host, HostError, HostOptions, PluginState};
use serde_json::{json, Value};

// ---- the fake plugin ----

/// Runs as the plugin when the host started this binary; does nothing in a normal test run.
#[test]
fn fake_plugin() {
    let Ok(id) = std::env::var("DUOLO_PLUGIN_ID") else { return };
    // The test harness printed "test fake_plugin ... " without a newline; end that line first.
    println!();
    if id == "acme.silent" {
        // Never answers initialize.
        let data = std::path::PathBuf::from(std::env::var("DUOLO_PLUGIN_DATA").unwrap());
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("pid"), std::process::id().to_string()).unwrap();
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut out = std::io::stdout();
    let mut events = 0u64;
    let mut dropped = 0u64;
    let mut next_id = 1000u64;
    let mut fired: Vec<Value> = Vec::new();
    let send = |out: &mut std::io::Stdout, v: Value| {
        writeln!(out, "{v}").unwrap();
        out.flush().unwrap();
    };
    while let Some(Ok(line)) = lines.next() {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        let id = message.get("id").cloned();
        let method = message["method"].as_str().unwrap_or_default().to_string();
        match method.as_str() {
            "initialize" => send(
                &mut out,
                json!({"jsonrpc": "2.0", "id": id, "result": {"commands": ["ping"], "events": ["status", "quota_reset"]}}),
            ),
            "event" => {
                events += message["params"]["events"].as_array().map_or(0, |a| a.len() as u64);
                dropped += message["params"]["dropped"].as_u64().unwrap_or(0);
            }
            "hook/run" => {
                if id_is_slow(&id) {
                    std::thread::sleep(Duration::from_secs(3));
                }
                let mut payload = message["params"]["payload"].clone();
                let field = if payload.get("prompt").is_some() { "prompt" } else { "text" };
                let text = format!(
                    "{} [{}]",
                    payload[field].as_str().unwrap_or_default(),
                    std::env::var("DUOLO_PLUGIN_ID").unwrap()
                );
                payload[field] = json!(text);
                send(
                    &mut out,
                    json!({"jsonrpc": "2.0", "id": id, "result": {"decision": "continue", "payload": payload}}),
                );
            }
            "schedule/fire" => {
                fired.push(message["params"].clone());
                send(&mut out, json!({"jsonrpc": "2.0", "id": id, "result": null}));
            }
            "shutdown" => {
                send(&mut out, json!({"jsonrpc": "2.0", "id": id, "result": null}));
                return;
            }
            "command/run" => {
                let command = message["params"]["command"].as_str().unwrap_or_default().to_string();
                // Asks the host something and waits for the answer, counting events that arrive meanwhile.
                let mut ask = |out: &mut std::io::Stdout, method: &str, params: Value| -> Value {
                    next_id += 1;
                    let me = next_id;
                    send(out, json!({"jsonrpc": "2.0", "id": me, "method": method, "params": params}));
                    while let Some(Ok(line)) = lines.next() {
                        let Ok(reply) = serde_json::from_str::<Value>(&line) else { continue };
                        if reply["id"] == json!(me) && reply.get("method").is_none() {
                            return reply;
                        }
                        if reply["method"] == "event" {
                            events += reply["params"]["events"].as_array().map_or(0, |a| a.len() as u64);
                        }
                    }
                    Value::Null
                };
                let result = match command.as_str() {
                    "ping" => json!("pong"),
                    "overview" => ask(&mut out, "overview", Value::Null)["result"].clone(),
                    "deny" => {
                        let params = json!({"id": "1", "command": {"type": "send_message", "task": 1, "text": "hi"}});
                        ask(&mut out, "execute", params)["error"]["data"]["code"].clone()
                    }
                    "answer" => {
                        let params = json!({"id": "2", "command": {"type": "answer", "task": 1, "option": 0}});
                        ask(&mut out, "execute", params)["error"]["data"]["code"].clone()
                    }
                    "create" => {
                        let params =
                            json!({"id": "3", "command": {"type": "create_task", "project": "p", "prompt": "x"}});
                        ask(&mut out, "execute", params)["result"].clone()
                    }
                    "store" => {
                        ask(&mut out, "storage/set", json!({"key": "webhook", "value": "https://x"}));
                        ask(&mut out, "storage/get", json!({"key": "webhook"}))["result"]["value"].clone()
                    }
                    "notify" => {
                        ask(&mut out, "notify", json!({"title": "Done", "body": "Task 3", "task": 3}));
                        json!(true)
                    }
                    "report" => json!({"windows":[{"minutes":60,"percent":42.0}]}),
                    "badges" => {
                        let set = |out: &mut std::io::Stdout,
                                   ask: &mut dyn FnMut(&mut std::io::Stdout, &str, Value) -> Value,
                                   action: &str,
                                   badge: &str| {
                            let answer =
                                ask(out, "taskActions/setState", json!({"task": 1, "action": action, "badge": badge}));
                            answer["error"]["data"]["code"].as_str().unwrap_or("ok").to_string()
                        };
                        json!([
                            set(&mut out, &mut ask, "count", "3"),
                            set(&mut out, &mut ask, "someone-else", "3"),
                            set(&mut out, &mut ask, "count", &"9".repeat(40)),
                        ])
                    }
                    "events" => json!({"events": events, "dropped": dropped}),
                    "fired" => json!(fired),
                    "sleep" => {
                        std::thread::sleep(Duration::from_secs(20));
                        json!(null)
                    }
                    "exit" => std::process::exit(3),
                    "deaf" => {
                        // Answers, then stops reading its input for good.
                        send(&mut out, json!({"jsonrpc": "2.0", "id": id, "result": null}));
                        std::thread::sleep(Duration::from_secs(60));
                        return;
                    }
                    _ => json!(null),
                };
                send(&mut out, json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            _ => {}
        }
    }
}

/// The fake plugin with this id answers hooks slowly.
fn id_is_slow(_id: &Option<Value>) -> bool {
    std::env::var("DUOLO_PLUGIN_ID").is_ok_and(|id| id.contains("slow"))
}

// ---- helpers ----

#[derive(Default)]
struct FakeDesk {
    notices: Mutex<Vec<(String, String, Option<TaskId>)>>,
    executed: Mutex<Vec<(String, Command)>>,
    /// Panics when told the plugins changed, once.
    fails: std::sync::atomic::AtomicBool,
}

impl Desk for FakeDesk {
    fn plugins_changed(&self) {
        assert!(!self.fails.swap(false, std::sync::atomic::Ordering::SeqCst), "a round that fails");
    }

    fn overview(&self) -> Overview {
        Overview { rev: 42, ..Default::default() }
    }

    fn events_since(&self, _task: TaskId, _after: u64) -> Vec<TaskEvent> {
        Vec::new()
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        self.executed.lock().unwrap().push((id.to_string(), command));
        CommandResult { ok: true, task: Some(TaskId(9)), error: None, ..Default::default() }
    }

    fn notify(&self, title: &str, body: &str, task: Option<TaskId>) {
        self.notices.lock().unwrap().push((title.into(), body.into(), task));
    }
}

fn quick() -> HostOptions {
    HostOptions {
        idle: Duration::from_secs(60),
        init_timeout: Duration::from_secs(20),
        call_timeout: Duration::from_secs(20),
        backoff: Duration::from_millis(1),
        tick: Duration::from_millis(20),
        ..HostOptions::default()
    }
}

const CAPABILITIES: &str = r#"["task:read", "task:create", "storage:own", "notify", "agent:send"]"#;

/// Installs a program plugin whose program is this test binary.
fn install(paths: &Paths, id: &str, capabilities: &str) {
    install_with(paths, id, capabilities, "");
}

/// [`install`] with more manifest lines at the end (hooks, schedules).
fn install_with(paths: &Paths, id: &str, capabilities: &str, extra: &str) {
    install_for_event(paths, id, capabilities, extra, "status");
}

fn install_for_event(paths: &Paths, id: &str, capabilities: &str, extra: &str, event: &str) {
    let dir = paths.plugins().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = toml::Value::String(std::env::current_exe().unwrap().display().to_string());
    // Waking on an event needs the capability that delivers it; without it, only the command wakes it.
    let needed = if event.starts_with("quota_") { "usage:read" } else { "task:read" };
    let activation = if capabilities.contains(needed) {
        format!("\"event:{event}\", \"command:ping\"")
    } else {
        "\"command:ping\"".into()
    };
    let manifest = format!(
        "schema = 1\nid = \"{id}\"\nname = \"Fake\"\nversion = \"1.0.0\"\nexecution = \"program\"\n\
         capabilities = {capabilities}\nactivation = [{activation}]\n\
         [main]\ncommand = {exe}\nargs = [\"fake_plugin\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\n\
         [[contributes.commands]]\nid = \"ping\"\ntitle = \"Ping\"\n{extra}"
    );
    std::fs::write(dir.join("duolo-plugin.toml"), manifest).unwrap();
}

fn setup(id: &str, options: HostOptions) -> (tempfile::TempDir, Paths, Arc<FakeDesk>, Host) {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    install(&paths, id, CAPABILITIES);
    let desk = Arc::new(FakeDesk::default());
    let host = Host::start(paths.clone(), desk.clone(), options);
    host.enable(id).unwrap();
    (root, paths, desk, host)
}

fn run(host: &Host, plugin: &str, command: &str) -> Result<Value, HostError> {
    let params = CommandRunParams { command: command.into(), task: None, agent: None, args: vec![] };
    host.run_command(plugin, params)
}

fn info(host: &Host, id: &str) -> duolo_plugin_host::PluginInfo {
    host.plugins().into_iter().find(|p| p.id == id).unwrap()
}

/// Waits up to five seconds for `check` to hold.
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

fn status(seq: u64) -> TaskEvent {
    TaskEvent { task: TaskId(1), seq, at: 0, kind: EventKind::Status { agent: 0, status: "idle".into() } }
}

fn shutdown(host: &Host) {
    host.shutdown();
}

// ---- tests ----

#[test]
fn plugin_list_localizes_external_plugin_names() {
    let (_root, paths, _desk, host) = setup("acme.echo", quick());
    let dir = paths.plugins().join("acme.localized");
    std::fs::create_dir_all(dir.join("locales")).unwrap();
    std::fs::write(dir.join("locales/en.json"), r#"{"label":"Localized plugin"}"#).unwrap();
    std::fs::write(
        dir.join("duolo-plugin.toml"),
        "schema = 1\nid = \"acme.localized\"\nname = \"%label%\"\nversion = \"1.0.0\"\nexecution = \"data\"",
    )
    .unwrap();
    host.reload();
    assert_eq!(info(&host, "acme.localized").name, "Localized plugin");
    shutdown(&host);
}

#[test]
fn commands_run_in_the_plugin_process() {
    let (_root, _paths, _desk, host) = setup("acme.echo", quick());
    assert!(!info(&host, "acme.echo").running, "started only when needed");
    assert_eq!(run(&host, "acme.echo", "ping"), Ok(json!("pong")));
    let info = info(&host, "acme.echo");
    assert!(info.running && info.enabled);
    assert_eq!(info.consent, "given");
    shutdown(&host);
}

#[test]
fn plugins_call_the_host_within_their_capabilities() {
    let (_root, _paths, desk, host) = setup("acme.echo", quick());
    assert_eq!(run(&host, "acme.echo", "overview").unwrap()["rev"], 42);
    assert_eq!(run(&host, "acme.echo", "store"), Ok(json!("https://x")));
    // agent:send is granted, but only development plugins may use it.
    assert_eq!(run(&host, "acme.echo", "deny"), Ok(json!("capabilityDenied")));
    // Answering an agent's question is never available to plugins.
    assert_eq!(run(&host, "acme.echo", "answer"), Ok(json!("capabilityDenied")));
    assert_eq!(run(&host, "acme.echo", "create").unwrap()["task"], 9);
    let executed = desk.executed.lock().unwrap().clone();
    assert_eq!(executed.len(), 1);
    assert_eq!(executed[0].0, "plugin:acme.echo:3", "ids are made per plugin");
    run(&host, "acme.echo", "notify").unwrap();
    assert_eq!(desk.notices.lock().unwrap()[0], ("Done".into(), "Task 3".into(), Some(TaskId(3))));
    shutdown(&host);
}

#[test]
fn calls_without_the_capability_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    install(&paths, "acme.echo", r#"["notify"]"#);
    let host = Host::start(paths.clone(), Arc::new(FakeDesk::default()), quick());
    host.enable("acme.echo").unwrap();
    assert_eq!(run(&host, "acme.echo", "overview"), Ok(Value::Null), "the plugin got an error, no overview");
    let log = host.log_tail("acme.echo", 50).join("\n");
    assert!(log.contains("refused overview: CapabilityDenied"), "{log}");
    shutdown(&host);
}

#[test]
fn programs_wait_for_consent_and_safe_mode_has_none() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    install(&paths, "acme.echo", CAPABILITIES);
    let host = Host::start(paths.clone(), Arc::new(FakeDesk::default()), quick());
    assert_eq!(info(&host, "acme.echo").consent, "needed");
    assert!(matches!(run(&host, "acme.echo", "ping"), Err(HostError::Unavailable { .. })));
    host.enable("acme.echo").unwrap();
    assert_eq!(run(&host, "acme.echo", "ping"), Ok(json!("pong")));

    // The plugin now asks for more: it is turned off until the user agrees again.
    install(&paths, "acme.echo", r#"["task:read", "task:write"]"#);
    host.reload();
    let changed = info(&host, "acme.echo");
    assert_eq!((changed.consent.as_str(), changed.enabled), ("changed", false));
    assert!(eventually(|| !info(&host, "acme.echo").running), "its program was stopped");
    shutdown(&host);

    let safe = Host::start(paths.clone(), Arc::new(FakeDesk::default()), HostOptions { safe: true, ..quick() });
    assert!(safe.plugins().iter().all(|p| p.origin == "builtin"));
    assert!(matches!(run(&safe, "acme.echo", "ping"), Err(HostError::Unavailable { .. })));
    shutdown(&safe);
}

#[test]
fn reported_usage_requires_consent_and_is_removed_when_disabled() {
    let (_root, paths, _desk, host) = setup("acme.echo", quick());
    install_with(&paths, "acme.provider", r#"["usage:provide"]"#,
        "[[contributes.commands]]\nid = \"report\"\ntitle = \"Report\"\n[[contributes.usage_sources]]\nid = \"sample\"\ntitle = \"Sample quota\"\ncommand = \"report\"");
    host.reload();
    assert!(host.reported_usage().is_empty());
    host.enable("acme.provider").unwrap();
    assert!(eventually(|| host.reported_usage().iter().any(|s| s.id == "sample" && s.windows[0].percent == 42.0)));
    host.disable("acme.provider").unwrap();
    assert!(host.reported_usage().is_empty());
    shutdown(&host);
}

#[test]
fn quota_events_start_only_granted_listeners_and_never_grant_task_access() {
    use duolo_plugin_api::protocol::{QuotaEvent, QuotaKind};
    let (_root, paths, _desk, host) = setup("acme.echo", quick());
    run(&host, "acme.echo", "ping").unwrap();
    assert!(!host.observes_quota());
    install_for_event(&paths, "acme.usage", r#"["usage:read"]"#, "", "quota_reset");
    host.reload();
    host.enable("acme.usage").unwrap();
    assert!(host.observes_quota());
    assert!(!info(&host, "acme.usage").running);
    host.deliver_quota(&[QuotaEvent {
        kind: QuotaKind::QuotaReset,
        agent: "agent".into(),
        account: 1,
        at: 1,
        minutes: Some(300),
        percent: Some(0.0),
        resets_at: None,
    }]);
    assert!(eventually(|| info(&host, "acme.usage").running));
    assert!(eventually(|| run(&host, "acme.usage", "events").is_ok_and(|v| v["events"] == 1)));
    assert_eq!(run(&host, "acme.echo", "events").unwrap()["events"], 0);
    host.deliver(&[status(1)]);
    assert!(eventually(|| run(&host, "acme.echo", "events").is_ok_and(|v| v["events"] == 1)));
    assert_eq!(run(&host, "acme.usage", "events").unwrap()["events"], 1);
    host.disable("acme.usage").unwrap();
    assert!(!host.observes_quota());
    shutdown(&host);
}

#[test]
fn events_are_delivered_by_type() {
    let (_root, _paths, _desk, host) = setup("acme.echo", quick());
    let tool = TaskEvent {
        task: TaskId(1),
        seq: 9,
        at: 0,
        kind: EventKind::Tool { agent: 0, tool: "Edit".into(), target: "a".into(), call: None },
    };
    // Not running yet: the status events start it (activation `event:status`); the tool event is not wanted.
    host.deliver(&[status(1), tool, status(2), status(3)]);
    assert!(eventually(|| run(&host, "acme.echo", "events").is_ok_and(|v| v["events"] == 3)));
    shutdown(&host);
}

#[test]
fn a_full_queue_drops_the_oldest_events() {
    let (_root, _paths, _desk, host) = setup("acme.echo", quick());
    let many: Vec<TaskEvent> = (0..(duolo_plugin_api::protocol::EVENT_QUEUE as u64 + 50)).map(status).collect();
    host.deliver(&many);
    assert!(eventually(|| run(&host, "acme.echo", "events")
        .is_ok_and(|v| v["events"] == duolo_plugin_api::protocol::EVENT_QUEUE as u64 && v["dropped"] == 50)));
    shutdown(&host);
}

/// A plugin that stops reading its stdin must not make the host pile events up in memory: events wait in the
/// bounded queue, and once nothing is read for a while the plugin counts as hung.
#[test]
fn a_plugin_that_stops_reading_is_stopped_as_hung() {
    let options = HostOptions { stuck: Duration::from_millis(500), ..quick() };
    let (_root, _paths, _desk, host) = setup("acme.echo", options);
    assert_eq!(run(&host, "acme.echo", "deaf"), Ok(Value::Null));
    let started = std::time::Instant::now();
    let mut n = 0;
    while info(&host, "acme.echo").crashes == 0 && started.elapsed() < Duration::from_secs(15) {
        let batch: Vec<TaskEvent> = (n..n + 200).map(status).collect();
        n += 200;
        host.deliver(&batch);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(info(&host, "acme.echo").crashes, 1, "the hung plugin was stopped and counted");
    shutdown(&host);
}

#[test]
fn a_plugin_that_does_not_answer_is_stopped_and_started_again() {
    let options = HostOptions { call_timeout: Duration::from_millis(500), ..quick() };
    let (_root, _paths, _desk, host) = setup("acme.echo", options);
    assert!(matches!(run(&host, "acme.echo", "sleep"), Err(HostError::Failed { .. })));
    assert_eq!(info(&host, "acme.echo").crashes, 1);
    assert!(eventually(|| run(&host, "acme.echo", "ping") == Ok(json!("pong"))));
    shutdown(&host);
}

#[test]
fn a_plugin_that_never_starts_fails_in_time() {
    let options = HostOptions { init_timeout: Duration::from_millis(500), ..quick() };
    let (_root, _paths, _desk, host) = setup("acme.silent", options);
    let started = Instant::now();
    assert!(matches!(run(&host, "acme.silent", "ping"), Err(HostError::Failed { .. })));
    assert!(started.elapsed() < Duration::from_secs(10));
    shutdown(&host);
}

/// Its program isn't in a slot before it answered `initialize`; quitting ends it all the same.
#[cfg(unix)]
#[test]
fn quitting_stops_a_program_that_is_still_starting() {
    let (_root, paths, _desk, host) = setup("acme.silent", quick());
    let starting = {
        let host = host.clone();
        std::thread::spawn(move || run(&host, "acme.silent", "ping"))
    };
    let file = paths.plugin_data().join("acme.silent/pid");
    let running = || {
        let Some(pid) = std::fs::read_to_string(&file).ok().filter(|pid| !pid.is_empty()) else { return false };
        std::process::Command::new("ps").args(["-p", &pid]).output().unwrap().status.success()
    };
    assert!(eventually(running));
    shutdown(&host);
    assert!(!running());
    assert!(starting.join().unwrap().is_err());
}

#[test]
fn crashes_pause_then_turn_the_plugin_off() {
    let options = HostOptions { backoff: Duration::from_millis(300), ..quick() };
    let (_root, paths, desk, host) = setup("acme.echo", options);
    assert!(run(&host, "acme.echo", "exit").is_err());
    assert!(eventually(|| info(&host, "acme.echo").crashes == 1));
    // Right after a crash it waits before starting again.
    assert!(matches!(run(&host, "acme.echo", "ping"), Err(HostError::Restarting { .. })));
    for n in 2..=5 {
        assert!(eventually(|| run(&host, "acme.echo", "ping").is_ok()), "restarted before crash {n}");
        assert!(run(&host, "acme.echo", "exit").is_err());
        assert!(eventually(|| n == 5 || info(&host, "acme.echo").crashes == n), "crash {n} counted");
    }
    assert!(eventually(|| !info(&host, "acme.echo").enabled), "turned off after five crashes");
    let state = PluginState::load(&paths.plugin_state_file());
    assert_eq!(state.entry("acme.echo").unwrap().enabled, Some(false));
    assert!(eventually(|| desk.notices.lock().unwrap().len() == 1), "the user is told once");
    // Turning it back on starts with a clean slate.
    host.enable("acme.echo").unwrap();
    assert_eq!(info(&host, "acme.echo").crashes, 0);
    assert_eq!(run(&host, "acme.echo", "ping"), Ok(json!("pong")));
    shutdown(&host);
}

#[test]
fn idle_programs_are_stopped() {
    let options = HostOptions { idle: Duration::from_millis(300), ..quick() };
    let (_root, _paths, _desk, host) = setup("acme.echo", options);
    assert_eq!(run(&host, "acme.echo", "ping"), Ok(json!("pong")));
    assert!(eventually(|| !info(&host, "acme.echo").running));
    assert_eq!(info(&host, "acme.echo").crashes, 0, "an idle stop is not a crash");
    // And it starts again when needed.
    assert_eq!(run(&host, "acme.echo", "ping"), Ok(json!("pong")));
    shutdown(&host);
}

#[test]
fn logs_keep_what_the_plugin_and_host_say() {
    let (_root, _paths, _desk, host) = setup("acme.echo", quick());
    run(&host, "acme.echo", "ping").unwrap();
    let log = host.log_tail("acme.echo", 100).join("\n");
    assert!(log.contains("info started"), "{log}");
    // The test harness banner on stdout is not a protocol message; it is kept as output.
    assert!(log.contains("stdout running 1 test"), "{log}");
    shutdown(&host);
}

#[test]
fn changes_from_the_command_line_reach_the_running_host() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    let host = Host::start(paths.clone(), Arc::new(FakeDesk::default()), quick());
    assert!(host.plugins().iter().all(|p| p.id != "acme.echo"));
    // Installed and agreed to while Duolo is open, the way `duolo plugin enable` does it.
    install(&paths, "acme.echo", CAPABILITIES);
    let manifest: duolo_plugin_api::Manifest =
        toml::from_str(&std::fs::read_to_string(paths.plugins().join("acme.echo/duolo-plugin.toml")).unwrap()).unwrap();
    duolo_plugin_host::state::agree(&paths.plugin_state_file(), &manifest).unwrap();
    assert!(eventually(|| run(&host, "acme.echo", "ping") == Ok(json!("pong"))));
    duolo_plugin_host::state::set_enabled(&paths.plugin_state_file(), "acme.echo", false).unwrap();
    assert!(eventually(|| host.plugins().iter().any(|p| p.id == "acme.echo" && !p.enabled && !p.running)));
    shutdown(&host);
}

/// The thread that hands plugins their events and notices changes goes on after a round that panics.
#[test]
fn the_host_keeps_working_after_a_round_that_panics() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    let desk = Arc::new(FakeDesk::default());
    let host = Host::start(paths.clone(), desk.clone(), quick());
    desk.fails.store(true, std::sync::atomic::Ordering::SeqCst);
    let enable = |on| duolo_plugin_host::state::set_enabled(&paths.plugin_state_file(), "acme.echo", on).unwrap();
    enable(false);
    assert!(eventually(|| !desk.fails.load(std::sync::atomic::Ordering::SeqCst)), "the round ran and failed");
    // Seen only by the same thread's later rounds.
    install(&paths, "acme.echo", CAPABILITIES);
    assert!(eventually(|| host.plugins().iter().any(|p| p.id == "acme.echo")));
    shutdown(&host);
}

#[test]
fn disabling_stops_the_program() {
    let (_root, _paths, _desk, host) = setup("acme.echo", quick());
    run(&host, "acme.echo", "ping").unwrap();
    host.disable("acme.echo").unwrap();
    assert!(!info(&host, "acme.echo").enabled);
    assert!(eventually(|| !info(&host, "acme.echo").running));
    assert!(matches!(run(&host, "acme.echo", "ping"), Err(HostError::Unavailable { .. })));
    shutdown(&host);
}

// ---- hooks and schedules ----

const HOOKS: &str =
    "[[contributes.hooks]]\nhook = \"task.create.before\"\n[[contributes.hooks]]\nhook = \"agent.prompt.before\"\n";

fn hook_host(ids: &[&str], options: HostOptions) -> (tempfile::TempDir, Host) {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    for id in ids {
        install_with(&paths, id, r#"["hooks:transform", "hooks:prompt"]"#, HOOKS);
    }
    let host = Host::start(paths, Arc::new(FakeDesk::default()), options);
    for id in ids {
        host.enable(id).unwrap();
    }
    (root, host)
}

fn new_task(prompt: &str) -> TaskCreateBefore {
    TaskCreateBefore { project: "web".into(), prompt: prompt.into(), title: None, branch: None }
}

#[test]
fn hooks_run_through_the_plugins_in_order() {
    let (_root, host) = hook_host(&["acme.one", "acme.two"], quick());
    // Measure registration order independently of OS process scheduling during a parallel build.
    for id in ["acme.one", "acme.two"] {
        run(&host, id, "ping").unwrap();
    }
    let changed = host.task_create_before(new_task("Fix login"));
    assert_eq!(changed.prompt, "Fix login [acme.one] [acme.two]");
    assert_eq!(changed.project, "web");
    // `hooks:prompt` is high risk: installed plugins don't rewrite messages, even when granted it.
    let (message, _) = host.agent_prompt_before(AgentPromptBefore { task: TaskId(4), agent: 0, text: "go".into() });
    assert_eq!(message.text, "go");
    let log = host.log_tail("acme.one", 50).join("\n");
    assert!(log.contains("task.create.before: changed it"), "{log}");
    shutdown(&host);
}

#[test]
fn only_plugins_in_development_rewrite_messages_to_agents() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    install_with(&paths, "acme.one", r#"["hooks:transform", "hooks:prompt"]"#, HOOKS);
    let folder = paths.plugins().join("acme.one");
    let dev = root.path().join("src-acme.one");
    std::fs::rename(&folder, &dev).unwrap();
    let dev = dev.canonicalize().unwrap();
    duolo_plugin_host::state::set_dev(&paths.plugin_state_file(), &dev, true).unwrap();
    let host = Host::start(paths, Arc::new(FakeDesk::default()), quick());
    host.enable("acme.one").unwrap();
    let plugin = info(&host, "acme.one");
    assert_eq!((plugin.origin.as_str(), plugin.problems.len()), ("dev", 0), "{:?}", plugin.problems);
    run(&host, "acme.one", "ping").unwrap();
    let (message, _) = host.agent_prompt_before(AgentPromptBefore { task: TaskId(4), agent: 0, text: "go".into() });
    assert_eq!(message.text, "go [acme.one]");
    shutdown(&host);
}

#[test]
fn a_slow_hook_is_skipped_and_the_action_goes_on() {
    let options = HostOptions {
        hooks: Budget { per_plugin: Duration::from_millis(1500), total: Duration::from_secs(2) },
        ..quick()
    };
    let (_root, host) = hook_host(&["acme.fast", "acme.slow"], options);
    // Warm both up, so the timing below is about answering, not starting.
    run(&host, "acme.fast", "ping").unwrap();
    run(&host, "acme.slow", "ping").unwrap();
    let started = Instant::now();
    let changed = host.task_create_before(new_task("Fix login"));
    assert!(started.elapsed() < Duration::from_millis(2500), "{:?}", started.elapsed());
    assert_eq!(changed.prompt, "Fix login [acme.fast]", "the slow plugin is skipped, the fast one counts");
    let log = host.log_tail("acme.slow", 50).join("\n");
    assert!(log.contains("did not answer the hook in time"), "{log}");
    assert_eq!(info(&host, "acme.slow").crashes, 0, "a slow hook is not a crash");
    shutdown(&host);
}

#[test]
fn a_plugin_whose_hooks_keep_timing_out_is_stopped_as_hung() {
    let options = HostOptions {
        hooks: Budget { per_plugin: Duration::from_millis(300), total: Duration::from_millis(400) },
        ..quick()
    };
    let (_root, host) = hook_host(&["acme.slow"], options);
    run(&host, "acme.slow", "ping").unwrap();
    for _ in 0..3 {
        assert_eq!(host.task_create_before(new_task("Fix login")).prompt, "Fix login");
    }
    assert!(eventually(|| info(&host, "acme.slow").crashes == 1), "three timeouts in a row count as a crash");
    let log = host.log_tail("acme.slow", 50).join("\n");
    assert!(log.contains("in a row ran out of time"), "{log}");
    shutdown(&host);
}

/// In either form: an `entries` button on the toolbar, or the older `task_actions`.
#[test]
fn plugins_set_the_state_of_their_own_buttons_only() {
    for point in ["[[contributes.entries]]\nslot = \"task.toolbar\"", "[[contributes.task_actions]]"] {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::at(root.path());
        let button =
            format!("{point}\nid = \"count\"\nicon = \"bell\"\ntitle = \"Count\"\naction = \"command:ping\"\n");
        install_with(&paths, "acme.echo", r#"["ui:actions"]"#, &button);
        let desk = Arc::new(FakeDesk::default());
        let host = Host::start(paths, desk.clone(), quick());
        host.enable("acme.echo").unwrap();
        assert!(info(&host, "acme.echo").problems.is_empty(), "{:?}", info(&host, "acme.echo").problems);
        assert_eq!(run(&host, "acme.echo", "badges"), Ok(json!(["ok", "invalidParams", "invalidParams"])), "{point}");
        shutdown(&host);
    }
}

#[test]
fn without_hook_plugins_the_payload_passes_at_once() {
    let (_root, _paths, _desk, host) = setup("acme.echo", quick());
    let started = Instant::now();
    assert_eq!(host.task_create_before(new_task("Fix login")), new_task("Fix login"));
    assert!(started.elapsed() < Duration::from_millis(100));
    assert!(!info(&host, "acme.echo").running, "plugins without the hook are not started");
    shutdown(&host);
}

#[test]
fn schedules_wake_the_plugin() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    let schedule = "[[contributes.schedules]]\nid = \"every-minute\"\ncron = \"* * * * *\"\n";
    install_with(&paths, "acme.clock", r#"["schedule"]"#, schedule);
    // Last fired two minutes ago, so this minute is due.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let book = json!({ "every-minute": { "last": now - 120, "run": 6 } });
    let data = paths.plugin_data().join("acme.clock");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("schedules.json"), book.to_string()).unwrap();
    let host = Host::start(paths.clone(), Arc::new(FakeDesk::default()), quick());
    host.enable("acme.clock").unwrap();
    assert!(eventually(
        || run(&host, "acme.clock", "fired").is_ok_and(|v| v == json!([{ "schedule": "every-minute", "run": 7 }]))
    ));
    let saved: Value = serde_json::from_slice(&std::fs::read(data.join("schedules.json")).unwrap()).unwrap();
    assert_eq!(saved["every-minute"]["run"], 7);
    shutdown(&host);
}

#[test]
fn schedules_need_the_capability_granted_and_the_desktop_app() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    let schedule = "[[contributes.schedules]]\nid = \"m\"\ncron = \"* * * * *\"\n";
    install_with(&paths, "acme.clock", r#"["schedule"]"#, schedule);
    let host = Host::start(paths.clone(), Arc::new(FakeDesk::default()), HostOptions { schedules: false, ..quick() });
    host.enable("acme.clock").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!paths.plugin_data().join("acme.clock/schedules.json").exists(), "a host without schedules never looks");
    shutdown(&host);
}

/// The consent dialog shows one manifest; if the plugin is updated before the user agrees, the agreement must
/// not cover what they never saw.
#[test]
fn enabling_checks_the_plugin_is_still_what_was_shown() {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    install(&paths, "acme.echo", r#"["task:read"]"#);
    let host = Host::start(paths.clone(), Arc::new(FakeDesk::default()), quick());
    let shown = info(&host, "acme.echo").fingerprint.unwrap();
    // Updated while the dialog was open: it now also asks to send messages to agents.
    install(&paths, "acme.echo", r#"["task:read", "agent:send"]"#);
    host.reload();
    assert_eq!(host.enable_as_shown("acme.echo", Some(&shown)), Err(HostError::Changed { plugin: "acme.echo".into() }));
    assert!(!info(&host, "acme.echo").enabled);
    let now = info(&host, "acme.echo").fingerprint.unwrap();
    host.enable_as_shown("acme.echo", Some(&now)).unwrap();
    assert!(info(&host, "acme.echo").enabled);
    shutdown(&host);
}
