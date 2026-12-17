//! One running host instance ([`ManagedHost`]): drives the background loops once, fans out `snapshot`, `task-events`
//! and `task-states` notifications to zero, one or many connected client sessions, and cleans up each client's
//! terminal subscriptions when that client disconnects.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine as _;
use duolo_core::wake::Signal;
use duolo_core::{AgentKey, TaskId};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::live::StatesReport;
use crate::rpc::{Hello, Incoming};
use crate::server::transport::{PeerOut, TransportRead, TransportWrite};
use crate::{commands, live, Error, HostState};

/// Fallback interval for the plan loop when nothing raised its signal.
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(30);

/// Maximum concurrent slow RPC worker threads allowed per client connection.
const MAX_INFLIGHT_REQUESTS: usize = 16;

/// Timeout for draining final outbound frames when a client session ends.
const PEER_FLUSH_TIMEOUT: Duration = Duration::from_secs(2);

/// How a [`ManagedHost`] relates to client connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    /// Standalone or multi-user server daemon: disconnecting a client (or a client sending `shutdown`) only detaches
    /// that client connection. Agents, PTYs, plans and automations keep running until [`ManagedHost::shutdown`].
    Persistent,
    /// Parent-bound subprocess (`duolo serve --stdio` for WSL): when the single client sends `shutdown` or its input
    /// ends, [`ManagedHost::shutdown`] stops all running agents and exits.
    Ephemeral,
}

/// Configuration for a [`ManagedHost`].
#[derive(Debug, Clone)]
pub struct HostOptions {
    pub lifecycle: Lifecycle,
    /// Authenticated user id reported in `hello`, if this host belongs to a user on a multi-user server.
    pub user: Option<String>,
    /// Resume agents marked before a restart (`Engine::resume_after_restart`) when starting up.
    pub resume_on_start: bool,
    /// Sweep orphaned attachment images in the background when starting up.
    pub sweep_attachments: bool,
}

impl HostOptions {
    /// Options for a persistent daemon / multi-user tenant host.
    pub fn persistent(user: Option<String>) -> Self {
        Self { lifecycle: Lifecycle::Persistent, user, resume_on_start: true, sweep_attachments: true }
    }

    /// Options for an ephemeral single-client subprocess (`duolo serve --stdio`).
    pub fn ephemeral() -> Self {
        Self { lifecycle: Lifecycle::Ephemeral, user: None, resume_on_start: true, sweep_attachments: false }
    }
}

type Subscribers = Mutex<HashMap<u64, Arc<PeerOut>>>;

/// A running headless [`HostState`] with its background loops and multi-client subscriber hub.
pub struct ManagedHost {
    host: Arc<HostState>,
    options: HostOptions,
    subscribers: Arc<Subscribers>,
    latest_states: Arc<Mutex<Option<StatesReport>>>,
    next_client_id: AtomicU64,
    stop: Arc<AtomicBool>,
    shut_down_once: AtomicBool,
    plans_wake: Arc<Signal>,
    automations_wake: Arc<Signal>,
    loops: Mutex<Vec<JoinHandle<()>>>,
}

impl std::fmt::Debug for ManagedHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ManagedHost")
            .field("lifecycle", &self.options.lifecycle)
            .field("user", &self.options.user)
            .field("clients", &self.client_count())
            .field("stopped", &self.is_stopped())
            .finish()
    }
}

impl ManagedHost {
    /// Starts the background loops for `host` and returns a ready [`ManagedHost`].
    pub fn start(host: Arc<HostState>, options: HostOptions) -> Arc<Self> {
        let subscribers: Arc<Subscribers> = Arc::default();
        let latest_states: Arc<Mutex<Option<StatesReport>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let plans_wake = Arc::new(Signal::new());
        let automations_wake = Arc::new(Signal::new());

        let managed = Arc::new(Self {
            host: host.clone(),
            options: options.clone(),
            subscribers,
            latest_states,
            next_client_id: AtomicU64::new(1),
            stop,
            shut_down_once: AtomicBool::new(false),
            plans_wake,
            automations_wake,
            loops: Mutex::new(Vec::new()),
        });

        let handles = managed.spawn_loops();
        *managed.loops.lock().unwrap_or_else(|p| p.into_inner()) = handles;

        if options.resume_on_start {
            let h = host.clone();
            thread::spawn(move || {
                let resumed = h.with_locale(|| h.engine().resume_after_restart());
                if !resumed.is_empty() {
                    eprintln!("resumed {} agents after the restart", resumed.len());
                }
            });
        }
        if options.sweep_attachments {
            let h = host;
            thread::spawn(move || {
                duolo_engine::ops::sweep_attachments(&h.engine);
            });
        }

        managed
    }

    /// Underlying [`HostState`].
    pub fn state(&self) -> &Arc<HostState> {
        &self.host
    }

    /// Number of currently connected client sessions watching this host.
    pub fn client_count(&self) -> usize {
        self.subscribers.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    /// True once [`ManagedHost::shutdown`] has been called.
    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Builds the `Hello` handshake payload describing this host instance.
    pub fn hello_reply(&self) -> Hello {
        let mut hello = Hello::current();
        hello.persistent = self.options.lifecycle == Lifecycle::Persistent;
        hello.user = self.options.user.clone();
        hello.workspace = self.host.workspace().map(|p| p.display().to_string());
        hello
    }

    /// Serves a connected client on the calling thread until the client disconnects or sends `shutdown`.
    ///
    /// In [`Lifecycle::Persistent`] mode, disconnecting cleans up only this client's notifications and terminal
    /// subscriptions while agents continue running. In [`Lifecycle::Ephemeral`] mode, disconnecting also shuts down
    /// the host and stops all agents.
    pub fn serve_client(&self, reader: impl TransportRead, writer: impl TransportWrite) {
        let out = Arc::new(PeerOut::new(writer));
        self.serve_peer(reader, out);
    }

    /// Serves a client whose outbound [`PeerOut`] was already constructed (for example, after an initial handshake in
    /// [`crate::server::Server`]).
    pub fn serve_peer(&self, mut reader: impl TransportRead, out: Arc<PeerOut>) {
        let client_id = self.register_subscriber(out.clone());
        let terminals: Arc<Mutex<HashMap<AgentKey, u64>>> = Arc::default();
        let inflight: Arc<(Mutex<usize>, Condvar)> = Arc::new((Mutex::new(0), Condvar::new()));

        while !self.is_stopped() {
            let line = match reader.recv() {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => break,
            };
            if line.trim().is_empty() {
                continue;
            }
            let message: Incoming = match serde_json::from_str(&line) {
                Ok(message) => message,
                Err(err) => {
                    eprintln!("server: unreadable message: {err}");
                    continue;
                }
            };
            let (Some(id), Some(method)) = (message.id, message.method) else { continue };
            if method == "shutdown" {
                if self.options.lifecycle == Lifecycle::Ephemeral {
                    self.stop_agents_and_loops();
                }
                let _ = out.respond(id, Ok(Value::Null));
                break;
            }

            // Fast ordering-sensitive calls (`write`, `newline`, `resize`, `attach`, `cancel_clone`, `hello`,
            // `set_locale`) run inline so rapid terminal keystrokes stay strictly FIFO, `attach` never races
            // disconnect cleanup, and `cancel_clone` is never queued behind slow git operations.
            if is_inline_method(&method) {
                let hello = self.hello_reply();
                let result = self
                    .host
                    .with_locale(|| handle_request(&self.host, &out, &terminals, hello, &method, message.params));
                let _ = out.respond(id, result);
                if !crate::QUIET_COMMANDS.contains(&method.as_str()) {
                    self.host.changed();
                }
                continue;
            }

            // Slow commands (worktrees, merges, pull requests) run on bounded worker threads so subsequent requests on
            // this connection are read without head-of-line blocking or unbounded thread creation.
            {
                let (lock, cvar) = &*inflight;
                let mut active = lock.lock().unwrap_or_else(|p| p.into_inner());
                while *active >= MAX_INFLIGHT_REQUESTS {
                    active = cvar.wait(active).unwrap_or_else(|p| p.into_inner());
                }
                *active += 1;
            }
            let host = self.host.clone();
            let reply_out = out.clone();
            let attached = terminals.clone();
            let hello = self.hello_reply();
            let inflight_slot = inflight.clone();
            thread::spawn(move || {
                struct SlotGuard(Arc<(Mutex<usize>, Condvar)>);
                impl Drop for SlotGuard {
                    fn drop(&mut self) {
                        let (lock, cvar) = &*self.0;
                        let mut active = lock.lock().unwrap_or_else(|p| p.into_inner());
                        *active = active.saturating_sub(1);
                        cvar.notify_one();
                    }
                }
                let _slot = SlotGuard(inflight_slot);
                let result =
                    host.with_locale(|| handle_request(&host, &reply_out, &attached, hello, &method, message.params));
                let _ = reply_out.respond(id, result);
                if !crate::QUIET_COMMANDS.contains(&method.as_str()) {
                    host.changed();
                }
            });
        }

        self.unregister_subscriber(client_id);
        let drained: Vec<(AgentKey, u64)> = terminals.lock().unwrap_or_else(|p| p.into_inner()).drain().collect();
        if !drained.is_empty() {
            let engine = self.host.engine();
            for (key, sub_id) in drained {
                engine.unsubscribe_session(key, sub_id);
            }
        }

        out.flush_close(PEER_FLUSH_TIMEOUT);

        if self.options.lifecycle == Lifecycle::Ephemeral {
            self.shutdown();
        }
    }

    fn register_subscriber(&self, out: Arc<PeerOut>) -> u64 {
        let id = self.next_client_id.fetch_add(1, Ordering::Relaxed);
        // Lock `latest_states` before inserting into `subscribers` so a new client neither misses the current
        // `task-states` report nor receives a stale one out of order.
        let cached = self.latest_states.lock().unwrap_or_else(|p| p.into_inner()).clone();
        self.subscribers.lock().unwrap_or_else(|p| p.into_inner()).insert(id, out.clone());
        if let Some(states) = cached {
            let _ = out.notify("task-states", json!(states));
        }
        // Wake the snapshot loop when the first viewer arrives so idle pacing switches to active responsiveness.
        self.host.changed();
        id
    }

    fn unregister_subscriber(&self, id: u64) {
        self.subscribers.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    }

    fn stop_agents_and_loops(&self) {
        self.stop.store(true, Ordering::Release);
        self.host.changed();
        self.plans_wake.raise();
        self.automations_wake.raise();
        if !self.shut_down_once.swap(true, Ordering::AcqRel) {
            let stop_all = self.host.engine().take_shutdown();
            stop_all();
        }
    }

    /// Stops background loops, terminates all running agents on this host and joins the background threads.
    pub fn shutdown(&self) {
        self.stop_agents_and_loops();
        self.subscribers.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.loops.lock().unwrap_or_else(|p| p.into_inner()));
        let current = thread::current().id();
        for handle in handles {
            if handle.thread().id() != current {
                let _ = handle.join();
            }
        }
    }

    fn spawn_loops(&self) -> Vec<JoinHandle<()>> {
        let mut handles = Vec::with_capacity(3);

        let host = self.host.clone();
        let subs = self.subscribers.clone();
        let latest = self.latest_states.clone();
        let stop = self.stop.clone();
        let plans = self.plans_wake.clone();
        let ephemeral = self.options.lifecycle == Lifecycle::Ephemeral;
        handles.push(thread::spawn(move || {
            let mut last_snapshot = None;
            let mut last_states = None;
            let paths = host.engine().paths().clone();
            let mut live_writer = duolo_engine::dispatch::LiveWriter::open(&paths);
            let mut pace = crate::pace::Pace::new(Instant::now());
            let initial_by_recent = projects_by_recent(&host);
            host.projects_by_recent.store(initial_by_recent, Ordering::Relaxed);

            while !stop.load(Ordering::Acquire) {
                let by_recent = host.projects_by_recent.load(Ordering::Relaxed);
                let ((snapshot, events), count, busy, quiet, seen, starting) = host.with_locale(|| {
                    let mut engine = host.engine();
                    let seen = engine.outside_stamp();
                    let polled = live::poll(&mut engine, by_recent);
                    let starting = engine.state().plans.iter().any(|p| p.starting);
                    (polled, engine.live_agent_count(), engine.busy(), engine.output_quiet_for(), seen, starting)
                });
                if starting {
                    plans.raise();
                }
                live::write_live(&mut live_writer, &paths, &snapshot);
                let states = host.with_locale(|| live::states_report(&snapshot, count));
                let events_changed = !events.is_empty();
                let snap_changed = last_snapshot.as_ref() != Some(&snapshot);
                let states_changed = last_states.as_ref() != Some(&states);
                let changed = busy || events_changed || snap_changed || states_changed;

                if states_changed {
                    *latest.lock().unwrap_or_else(|p| p.into_inner()) = Some(states.clone());
                }

                if events_changed || snap_changed || states_changed {
                    let events_val = events_changed.then(|| json!(events));
                    let snap_val = snap_changed.then(|| json!(snapshot));
                    let states_val = states_changed.then(|| json!(states));
                    let alive = broadcast(&subs, events_val.as_ref(), snap_val.as_ref(), states_val.as_ref());
                    if ephemeral && !alive && last_states.is_some() {
                        // In ephemeral `--stdio` mode, a broken output pipe means the parent desktop is gone.
                        break;
                    }
                }

                last_states = Some(states);
                last_snapshot = Some(snapshot);
                pace.ran(Instant::now(), changed, quiet);
                let has_viewers = !subs.lock().unwrap_or_else(|p| p.into_inner()).is_empty();
                let idle_cap = if has_viewers { crate::pace::IDLE_MAX } else { crate::pace::HIDDEN_MAX };
                let max = live_writer.due_in().map_or(idle_cap, |due| idle_cap.min(due));
                live::wait_for_round(&host, &pace, max, &seen, || stop.load(Ordering::Acquire));
            }
            plans.raise();
        }));

        let host = self.host.clone();
        let stop = self.stop.clone();
        let plans = self.plans_wake.clone();
        handles.push(thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                host.with_locale(|| live::start_plans(&host));
                plans.wait(PLAN_CHECK_EVERY);
            }
        }));

        let host = self.host.clone();
        let stop = self.stop.clone();
        let wake = self.automations_wake.clone();
        handles.push(thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                host.with_locale(|| live::run_due(&host));
                wake.wait(duolo_engine::automation::CHECK_EVERY);
            }
        }));

        handles
    }
}

impl Drop for ManagedHost {
    fn drop(&mut self) {
        if !self.is_stopped() {
            self.stop_agents_and_loops();
        }
    }
}

/// Sends notifications to every registered subscriber, pruning any subscriber whose transport closed.
/// Returns `true` if at least one subscriber remained open (or none were connected).
fn broadcast(subs: &Subscribers, events: Option<&Value>, snapshot: Option<&Value>, states: Option<&Value>) -> bool {
    let targets: Vec<(u64, Arc<PeerOut>)> =
        subs.lock().unwrap_or_else(|p| p.into_inner()).iter().map(|(&id, out)| (id, out.clone())).collect();
    if targets.is_empty() {
        return true;
    }
    let mut dead = Vec::new();
    let mut any_ok = false;
    for (id, out) in targets {
        let ok = events.is_none_or(|v| out.notify("task-events", v.clone()).is_ok())
            && snapshot.is_none_or(|v| out.notify("snapshot", v.clone()).is_ok())
            && states.is_none_or(|v| out.notify("task-states", v.clone()).is_ok());
        if ok {
            any_ok = true;
        } else {
            dead.push(id);
        }
    }
    if !dead.is_empty() {
        let mut guard = subs.lock().unwrap_or_else(|p| p.into_inner());
        for id in dead {
            guard.remove(&id);
        }
    }
    any_ok
}

fn handle_request(
    host: &HostState,
    out: &Arc<PeerOut>,
    attached: &Arc<Mutex<HashMap<AgentKey, u64>>>,
    hello: Hello,
    method: &str,
    params: Value,
) -> Result<Value, Error> {
    match method {
        "hello" => {
            if let Some(locale) = params["locale"].as_str() {
                host.set_locale(locale);
            }
            Ok(serde_json::to_value(hello).map_err(anyhow::Error::from)?)
        }
        "snapshot" => host.with_locale(|| {
            let by_recent = host.projects_by_recent.load(Ordering::Relaxed);
            Ok(serde_json::to_value(crate::view::snapshot(&mut host.engine(), by_recent))
                .map_err(anyhow::Error::from)?)
        }),
        "attach" => attach_client(host, out, attached, params),
        _ => match commands::dispatch(host, method, params) {
            Some(result) => Ok(result?),
            None => Err(Error::internal(format!("unknown method {method}"))),
        },
    }
}

/// Subscribes this client connection to an agent's terminal output, replacing only this connection's earlier
/// subscription for that `(task, agent)` while leaving other clients' subscriptions intact.
fn attach_client(
    host: &HostState,
    out: &Arc<PeerOut>,
    attached: &Arc<Mutex<HashMap<AgentKey, u64>>>,
    params: Value,
) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Args {
        task: u64,
        agent: u32,
        #[serde(default)]
        session: Option<u64>,
    }
    let Args { task, agent, session } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
    let key = AgentKey { task: TaskId(task), agent };
    let out = out.clone();
    let sink = Box::new(move |bytes: &[u8]| {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let _ = out.notify("terminal", json!({ "task": task, "agent": agent, "data": data }));
    });
    let engine = host.engine();
    if let Some(previous) = attached.lock().unwrap_or_else(|p| p.into_inner()).remove(&key) {
        engine.unsubscribe_session(key, previous);
    }
    if let Some(sub_id) = engine.subscribe_session(key, session, sink)? {
        attached.lock().unwrap_or_else(|p| p.into_inner()).insert(key, sub_id);
    }
    Ok(Value::Null)
}

fn is_inline_method(method: &str) -> bool {
    matches!(method, "write" | "newline" | "resize" | "attach" | "cancel_clone" | "hello" | "set_locale")
}

fn projects_by_recent(host: &HostState) -> bool {
    let path = host.engine().paths().settings_file();
    duolo_core::Settings::load(&path).unwrap_or_default().projects_by_recent()
}
