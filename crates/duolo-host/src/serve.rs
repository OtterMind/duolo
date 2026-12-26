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

use crate::in_order::{self, Lane};
use crate::rpc::{Hello, Incoming, Out};
use crate::{commands, live, Error, HostState};

/// The plan loop's look when nothing woke it, as the desktop's.
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(30);

/// Serves the desktop on `input` and `output` until the input ends or the desktop asks to shut down; the agents
/// are stopped either way.
pub fn serve(input: impl BufRead, output: impl std::io::Write + Send + 'static, host: Arc<HostState>) {
    let out = Arc::new(Out::new(output));
    let stop = Arc::new(AtomicBool::new(false));
    spawn_loops(&host, &out, &stop);
    // Agents that were running when the desktop restarted to update pick up where they were, as the desktop's own.
    let h = host.clone();
    thread::spawn(move || {
        let resumed = duolo_engine::ops::resume_after_restart(&h.engine);
        if !resumed.is_empty() {
            eprintln!("resumed {} agents after the restart", resumed.len());
        }
    });
    let run = {
        let (host, out) = (host.clone(), out.clone());
        move |id: u64, method: &str, params: Value| {
            // Answered even when it panics: the desktop would wait for minutes.
            let work = std::panic::AssertUnwindSafe(|| handle(&host, &out, method, params));
            let result =
                std::panic::catch_unwind(work).unwrap_or_else(|_| Err(Error::internal(format!("{method} panicked"))));
            let _ = out.respond(id, result);
            // What it changed shows in the next snapshot now, not at the idle pace.
            if !crate::QUIET_COMMANDS.contains(&method) {
                host.changed();
            }
        }
    };
    // Commands may take seconds (worktrees, merges, pull requests): each runs on its own thread so the next message is
    // read right away, as the desktop runs them off its main thread.
    let at_once = {
        let run = run.clone();
        move |(id, method, params): (u64, String, Value)| {
            let run = run.clone();
            thread::spawn(move || run(id, &method, params));
        }
    };
    // But what is typed into the terminals, which keeps its order.
    let typed = {
        let at_once = at_once.clone();
        Lane::start(move |(id, method, params): (u64, String, Value)| match in_order::is_quick(&method, &params) {
            true => run(id, &method, params),
            false => at_once((id, method, params)),
        })
    };
    let typed = typed.map_err(|err| eprintln!("serve: no thread for the terminals' input: {err}")).ok();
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
        match typed.as_ref().filter(|_| in_order::is_input(&method)) {
            Some(typed) => typed.send((id, method, message.params)),
            None => at_once((id, method, message.params)),
        }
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
        "hello" => {
            // The desktop's language, also for a host whose own settings or system say another.
            if let Some(locale) = params["locale"].as_str() {
                commands::set_locale(host, locale.to_string())?;
            }
            Ok(serde_json::to_value(Hello::current()).map_err(anyhow::Error::from)?)
        }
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
    let path = host.paths().settings_file();
    duolo_core::Settings::load(&path).unwrap_or_default().projects_by_recent()
}

/// The snapshot loop (new snapshots and task events pushed as notifications, the live state file for `duolo
/// status`), the plan loop and the automation loop, until `stop`. Rounds run when something changed, as the desktop's
/// (see `crate::pace`).
fn spawn_loops(host: &Arc<HostState>, out: &Arc<Out>, stop: &Arc<AtomicBool>) {
    let plans = Arc::new(duolo_core::wake::Signal::new());
    let (h, o, s, p) = (host.clone(), out.clone(), stop.clone(), plans.clone());
    thread::spawn(move || {
        let mut last = None;
        let mut last_states = None;
        let paths = h.paths().clone();
        let mut live = duolo_engine::dispatch::LiveWriter::open(&paths);
        let mut pace = crate::pace::Pace::new(Instant::now());
        let by_recent = projects_by_recent(&h);
        while !s.load(Ordering::Relaxed) {
            live::keep_waiting_messages(&h, &live);
            crate::before_snapshot(&h);
            let ((snapshot, events), count, busy, quiet, seen, starting) = {
                let mut engine = h.engine();
                // Before reading in: whatever another process changes from here on shows to the next look.
                let seen = engine.outside_stamp();
                let polled = live::poll(&mut engine, by_recent);
                let starting = engine.state().plans.iter().any(|p| p.starting);
                (polled, engine.live_agent_count(), engine.busy(), engine.output_quiet_for(), seen, starting)
            };
            if starting {
                p.raise();
            }
            live::write_live(&mut live, &paths, &snapshot);
            let states = live::states_report(&snapshot, count);
            let changed =
                busy || !events.is_empty() || last.as_ref() != Some(&snapshot) || last_states.as_ref() != Some(&states);
            let sent = (events.is_empty() || o.notify("task-events", json!(events)).is_ok())
                && (last.as_ref() == Some(&snapshot) || o.notify("snapshot", json!(snapshot)).is_ok())
                && (last_states.as_ref() == Some(&states) || o.notify("task-states", json!(states)).is_ok());
            last_states = Some(states);
            if !sent {
                // The desktop is gone; the input ends too and `serve` cleans up.
                break;
            }
            last = Some(snapshot);
            pace.ran(Instant::now(), changed, quiet);
            let max = live.due_in().map_or(crate::pace::IDLE_MAX, |due| crate::pace::IDLE_MAX.min(due));
            live::wait_for_round(&h, &pace, max, &seen, || s.load(Ordering::Relaxed));
        }
        // The plan loop sleeps until raised: it stops now too.
        p.raise();
    });
    let (h, s) = (host.clone(), stop.clone());
    thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            live::start_plans(&h);
            plans.wait(PLAN_CHECK_EVERY);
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
