//! Built-in plugins with code (`NativePlugin`, docs/builtin-plugins.md): the host runs them through the same
//! protocol, capability check, crash and hang handling as programs.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_plugin_api::protocol::{CommandRunParams, ErrorCode, EventParams, InitializeResult, NotifyParams};
use duolo_plugin_api::{
    Command, CommandResult, HostApi, HostApiExt, Job, NativeEntry, NativePlugin, Overview, PluginError, TaskEvent,
    TaskId,
};
use duolo_plugin_host::{Desk, Host, HostError, HostOptions};
use serde_json::{json, Value};

#[derive(Default)]
struct FakeDesk {
    notices: Mutex<Vec<String>>,
    executed: Mutex<Vec<Command>>,
}

impl Desk for FakeDesk {
    fn overview(&self) -> Overview {
        Overview { rev: 7, ..Default::default() }
    }

    fn events_since(&self, _task: TaskId, _after: u64) -> Vec<TaskEvent> {
        Vec::new()
    }

    fn execute(&self, _id: &str, command: Command) -> CommandResult {
        self.executed.lock().unwrap().push(command);
        CommandResult { ok: true, task: None, error: None, ..Default::default() }
    }

    fn notify(&self, title: &str, _body: &str, _task: Option<TaskId>) {
        self.notices.lock().unwrap().push(title.into());
    }
}

/// A built-in plugin for the tests: its commands exercise the host, panic or hang.
struct Echo {
    host: Option<Arc<dyn HostApi>>,
    events: usize,
    starts: Arc<AtomicUsize>,
}

impl NativePlugin for Echo {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.host = Some(host);
        Ok(InitializeResult { commands: vec!["ping".into()], hooks: vec![], events: vec!["status".into()] })
    }

    fn event(&mut self, batch: EventParams) {
        self.events += batch.events.len();
    }

    fn command_job(&mut self, params: &CommandRunParams) -> Option<Job> {
        match params.command.as_str() {
            "job" => Some(Box::new(|| {
                std::thread::sleep(Duration::from_millis(200));
                Ok(json!("done"))
            })),
            "job-panic" => Some(Box::new(|| panic!("bug in a job"))),
            _ => None,
        }
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        let host = self.host.clone().unwrap();
        match params.command.as_str() {
            "ping" => Ok(json!("pong")),
            "events" => Ok(json!(self.events)),
            "overview" => Ok(json!(host.overview()?.rev)),
            "notify" => {
                host.notify(NotifyParams { title: "Done".into(), body: String::new(), task: None })?;
                Ok(Value::Null)
            }
            // Not in the manifest's capabilities: refused like a program's request.
            "store" => host.call("storage/set", json!({ "key": "k", "value": 1 })),
            // Granted, but pages open from the plugin's window only.
            "open" => host.call("url/open", json!({ "url": "https://example.com" })),
            // High risk, which a built-in plugin may use.
            "send" => {
                let command = Command::SendMessage { task: TaskId(1), text: "hi".into(), images: Vec::new() };
                Ok(json!(host.execute("1", command)?.ok))
            }
            "slow" => {
                std::thread::sleep(Duration::from_millis(1000));
                Ok(json!("done"))
            }
            "panic" => panic!("bug in a built-in plugin"),
            "hang" => {
                std::thread::sleep(Duration::from_secs(30));
                Ok(Value::Null)
            }
            other => Err(PluginError::new(ErrorCode::UnknownMethod, other)),
        }
    }
}

const MANIFEST: &str = r#"schema = 1
id = "test.echo"
name = "Echo"
version = "1.0.0"
execution = "program"
capabilities = ["task:read", "notify", "agent:send", "url:open"]
activation = ["event:status"]
"#;

fn host(options: HostOptions) -> (tempfile::TempDir, Arc<FakeDesk>, Host, Arc<AtomicUsize>) {
    let root = tempfile::tempdir().unwrap();
    let starts = Arc::new(AtomicUsize::new(0));
    let made = starts.clone();
    let entry = NativeEntry {
        id: "test.echo".into(),
        manifest: Some(MANIFEST),
        make: Arc::new(move || Box::new(Echo { host: None, events: 0, starts: made.clone() })),
        own_process: false,
    };
    let desk = Arc::new(FakeDesk::default());
    let options = HostOptions {
        backoff: Duration::from_millis(1),
        tick: Duration::from_millis(20),
        natives: vec![entry],
        ..options
    };
    let host = Host::start(Paths::at(root.path()), desk.clone(), options);
    (root, desk, host, starts)
}

fn run(host: &Host, command: &str) -> Result<Value, HostError> {
    host.run_command("test.echo", CommandRunParams { command: command.into(), task: None, agent: None, args: vec![] })
}

fn crashes(host: &Host) -> usize {
    host.plugins().into_iter().find(|p| p.id == "test.echo").unwrap().crashes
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
fn built_in_code_runs_like_a_program() {
    let (_root, desk, host, starts) = host(HostOptions::default());
    let plugin = host.plugins().into_iter().find(|p| p.id == "test.echo").unwrap();
    assert!(plugin.enabled && plugin.problems.is_empty(), "{:?}", plugin.problems);
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    assert_eq!(run(&host, "overview"), Ok(json!(7)), "the host answers its requests");
    run(&host, "notify").unwrap();
    assert_eq!(*desk.notices.lock().unwrap(), ["Done"]);
    assert_eq!(run(&host, "send"), Ok(json!(true)), "built-in plugins may use high-risk capabilities");
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    host.shutdown();
}

#[test]
fn built_in_code_passes_the_same_capability_check() {
    let (_root, _desk, host, _) = host(HostOptions::default());
    let refused = run(&host, "store").unwrap_err();
    assert!(format!("{refused:?}").contains("capabilityDenied"), "{refused:?}");
    let refused = run(&host, "open").unwrap_err();
    assert!(format!("{refused:?}").contains("capabilityDenied"), "{refused:?}");
    host.shutdown();
}

#[test]
fn built_in_code_gets_its_events() {
    let (_root, _desk, host, _) = host(HostOptions::default());
    let status = |seq| TaskEvent {
        task: TaskId(1),
        seq,
        at: 0,
        kind: duolo_plugin_api::EventKind::Status { agent: 0, status: "idle".into() },
    };
    host.deliver(&[status(1), status(2)]);
    assert!(eventually(|| run(&host, "events") == Ok(json!(2))));
    host.shutdown();
}

#[test]
fn a_panic_is_a_crash_and_a_fresh_instance_takes_over() {
    let (_root, _desk, host, starts) = host(HostOptions::default());
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    assert!(run(&host, "panic").is_err());
    assert!(eventually(|| crashes(&host) == 1), "counted as a crash");
    assert!(eventually(|| run(&host, "ping") == Ok(json!("pong"))), "started again");
    assert_eq!(starts.load(Ordering::SeqCst), 2, "with a new instance");
    let log = host.log_tail("test.echo", 50).join("\n");
    assert!(log.contains("panicked: bug in a built-in plugin"), "{log}");
    host.shutdown();
}

#[test]
fn a_call_that_never_returns_times_out_and_counts_as_a_crash() {
    let (_root, _desk, host, starts) =
        host(HostOptions { call_timeout: Duration::from_millis(300), ..HostOptions::default() });
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    let started = Instant::now();
    assert!(run(&host, "hang").is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(eventually(|| crashes(&host) == 1));
    assert!(eventually(|| run(&host, "ping") == Ok(json!("pong"))), "a fresh instance answers");
    assert_eq!(starts.load(Ordering::SeqCst), 2);
    host.shutdown();
}

/// Runs `command` `n` times at once.
fn run_together(host: &Arc<Host>, command: &'static str, n: usize) -> Vec<Result<Value, HostError>> {
    let calls: Vec<_> = (0..n)
        .map(|_| {
            let host = host.clone();
            std::thread::spawn(move || run(&host, command))
        })
        .collect();
    calls.into_iter().map(|c| c.join().unwrap()).collect()
}

#[test]
fn a_call_that_only_waited_behind_others_is_not_a_crash() {
    let (_root, _desk, host, starts) =
        host(HostOptions { call_timeout: Duration::from_millis(1500), ..HostOptions::default() });
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    let host = Arc::new(host);
    // One at a time: the second waits 1 s, then takes 1 s itself, past the limit; the first keeps well within it on
    // a busy machine. Such a machine may also start the second thread only after the first call is done, so it is
    // tried a few times.
    let mut answers = Vec::new();
    for _ in 0..3 {
        answers = run_together(&host, "slow", 2);
        if answers.iter().any(Result::is_ok) && answers.iter().any(Result::is_err) {
            break;
        }
    }
    assert!(answers.iter().any(Result::is_ok) && answers.iter().any(Result::is_err), "{answers:?}");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(crashes(&host), 0);
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    assert_eq!(starts.load(Ordering::SeqCst), 1, "still the same instance");
}

#[test]
fn jobs_run_side_by_side() {
    let (_root, _desk, host, _) =
        host(HostOptions { call_timeout: Duration::from_millis(500), ..HostOptions::default() });
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    let host = Arc::new(host);
    let started = Instant::now();
    let answers = run_together(&host, "job", 4);
    assert!(answers.iter().all(|a| *a == Ok(json!("done"))), "{answers:?}");
    assert!(started.elapsed() < Duration::from_millis(500), "not one after another: {:?}", started.elapsed());
}

#[test]
fn a_jobs_panic_is_its_calls_error() {
    let (_root, _desk, host, starts) = host(HostOptions::default());
    assert!(run(&host, "job-panic").is_err());
    assert_eq!(run(&host, "ping"), Ok(json!("pong")));
    assert_eq!((crashes(&host), starts.load(Ordering::SeqCst)), (0, 1));
    let log = host.log_tail("test.echo", 50).join("\n");
    assert!(log.contains("a job panicked: bug in a job"), "{log}");
}
