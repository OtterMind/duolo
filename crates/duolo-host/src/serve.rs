//! `duolo serve --stdio`: a host without a window, driven by the desktop app over its standard input and output
//! (docs/design/wsl-host.md). It runs the same background loops as the desktop's local host and answers the UI's
//! commands; when its input ends (the desktop quit, crashed or closed the pipe) it stops its agents and returns.

use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use duolo_core::{AgentKey, TaskId};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::rpc::{Hello, Incoming, Out};
use crate::{commands, live, Error, HostState};

/// How often the host checks for a new snapshot and task events, as the desktop does.
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(250);
/// How often it looks for plans that start without approval.
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(1);

/// Serves the desktop on `input` and `output` until the input ends or the desktop asks to shut down; the agents
/// are stopped either way.
pub fn serve(input: impl BufRead, output: impl std::io::Write + Send + 'static, host: Arc<HostState>) {
    let out = Arc::new(Out::new(output));
    let stop = Arc::new(AtomicBool::new(false));
    spawn_loops(&host, &out, &stop);
    // Agents that were running when the desktop restarted to update pick up where they were, as the desktop's own.
    let h = host.clone();
    thread::spawn(move || {
        let resumed = h.engine().resume_after_restart();
        if !resumed.is_empty() {
            eprintln!("resumed {} agents after the restart", resumed.len());
        }
    });
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let message: Incoming = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(err) => {
                eprintln!("serve: unreadable message: {err}");
                continue;
            }
        };
        let (Some(id), Some(method)) = (message.id, message.method) else { continue };
        if method == "shutdown" {
            shut_down(&host);
            let _ = out.respond(id, Ok(Value::Null));
            stop.store(true, Ordering::Relaxed);
            return;
        }
        // Commands may take seconds (worktrees, merges, pull requests): each runs on its own thread so the next
        // message is read right away, as the desktop runs them off its main thread.
        let (host, out) = (host.clone(), out.clone());
        thread::spawn(move || {
            let result = handle(&host, &out, &method, message.params);
            let _ = out.respond(id, result);
        });
    }
    stop.store(true, Ordering::Relaxed);
    shut_down(&host);
}

/// Stops the agents outside the engine lock, as the desktop does when it quits.
fn shut_down(host: &HostState) {
    let stop_all = host.engine().take_shutdown();
    stop_all();
}

fn handle(host: &HostState, out: &Arc<Out>, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "hello" => Ok(serde_json::to_value(Hello::current()).map_err(anyhow::Error::from)?),
        "snapshot" => {
            let by_recent = projects_by_recent(host);
            Ok(serde_json::to_value(crate::view::snapshot(&mut host.engine(), by_recent))
                .map_err(anyhow::Error::from)?)
        }
        "attach" => attach(host, out, params),
        _ => match commands::dispatch(host, method, params) {
            Some(result) => Ok(result?),
            None => Err(Error::internal(format!("unknown method {method}"))),
        },
    }
}

/// Streams an agent's output as `terminal` notifications, after replaying what it already wrote (as the desktop's
/// `attach`). A later `attach` for the same agent replaces this one.
fn attach(host: &HostState, out: &Arc<Out>, params: Value) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Args {
        task: u64,
        agent: u32,
        #[serde(default)]
        session: Option<u64>,
    }
    let Args { task, agent, session } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
    let out = out.clone();
    let sink = Box::new(move |bytes: &[u8]| {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let _ = out.notify("terminal", json!({ "task": task, "agent": agent, "data": data }));
    });
    host.engine().attach_session(AgentKey { task: TaskId(task), agent }, session, sink)?;
    Ok(Value::Null)
}

fn projects_by_recent(host: &HostState) -> bool {
    let path = host.engine().paths().settings_file();
    duolo_core::Settings::load(&path).unwrap_or_default().projects_by_recent()
}

/// The snapshot loop (new snapshots and task events pushed as notifications, the live state file for `duolo
/// status`), the plan loop and the automation loop, until `stop`.
fn spawn_loops(host: &Arc<HostState>, out: &Arc<Out>, stop: &Arc<AtomicBool>) {
    let (h, o, s) = (host.clone(), out.clone(), stop.clone());
    thread::spawn(move || {
        let mut last = None;
        let mut last_states = None;
        let mut live_at = Instant::now() - Duration::from_secs(60);
        let by_recent = projects_by_recent(&h);
        while !s.load(Ordering::Relaxed) {
            let ((snapshot, events), live) = {
                let mut engine = h.engine();
                (live::poll(&mut engine, by_recent), engine.live_agent_count())
            };
            if live_at.elapsed().as_millis() as u64 >= duolo_engine::dispatch::LIVE_EVERY_MS {
                live_at = Instant::now();
                live::write_live(&h.engine().paths().clone(), &snapshot);
            }
            let states = live::states_report(&snapshot, live);
            let sent = (events.is_empty() || o.notify("task-events", json!(events)).is_ok())
                && (last.as_ref() == Some(&snapshot) || o.notify("snapshot", json!(snapshot)).is_ok())
                && (last_states.as_ref() == Some(&states) || o.notify("task-states", json!(states)).is_ok());
            last_states = Some(states);
            if !sent {
                // The desktop is gone; the input ends too and `serve` cleans up.
                break;
            }
            last = Some(snapshot);
            thread::sleep(SNAPSHOT_INTERVAL);
        }
    });
    let (h, s) = (host.clone(), stop.clone());
    thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            live::start_plans(&h);
            thread::sleep(PLAN_CHECK_EVERY);
        }
    });
    let (h, s) = (host.clone(), stop.clone());
    thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            live::run_due(&h);
            thread::sleep(duolo_engine::automation::CHECK_EVERY);
        }
    });
}
