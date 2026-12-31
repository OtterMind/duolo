//! `duolo serve`: a host without a window, driven by the desktop app (docs/design/wsl-host.md,
//! docs/design/ssh-host.md). It runs the same background loops as the desktop's local host and answers the UI's
//! commands.
//!
//! With `--stdio` (a WSL distro) it serves one desktop over its standard input and output, and stops its agents and
//! returns when that ends. As a daemon (a server over SSH, see `crate::daemon`) desktops come and go: its agents go on
//! without one, and a newer desktop takes over from the one before.
//!
//! Browsers (`duolo serve --web`, docs/design/web-client.md) are served beside the desktop as [`Viewer`]s: any number
//! of them, none of which takes the desktop's place.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::{AgentKey, TaskId, UserError};
use duolo_engine::{Shown, Size};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::in_order::{self, Lane};
use crate::rpc::{self, Hello, Incoming, Out};
use crate::tunnel::{self, Tunnels};
use crate::{commands, live, Error, HostState};

/// The plan loop's look when nothing woke it, as the desktop's.
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(30);
/// How long the last answers get to be written before the process ends.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// The desktop being served.
#[derive(Debug, Clone)]
struct Client {
    id: u64,
    out: Arc<Out>,
}

/// A browser being served. It watches terminals beside the desktop, as phones do, so nothing of the desktop's is
/// taken over: not its place, nor the size of a terminal until the user types in the browser.
#[derive(Debug)]
pub struct Viewer {
    id: u64,
    out: Arc<Out>,
    /// Locked after the engine, never the other way round.
    terminals: Mutex<HashMap<AgentKey, Watched>>,
    /// It went away. What it asked for before is still done, as it asks for the answers when it is back; but it watches
    /// nothing any more. Set under the engine's lock with its watches taken off, so calls still on their way add none.
    gone: AtomicBool,
    /// It was signed out, or browsers aren't served any more: nothing it asked for is done.
    refused: Arc<AtomicBool>,
}

/// A terminal as one browser shows it.
#[derive(Debug, Default)]
struct Watched {
    watch: Option<u64>,
    /// What fits in the browser.
    size: Option<Size>,
}

impl Viewer {
    fn terminals(&self) -> MutexGuard<'_, HashMap<AgentKey, Watched>> {
        self.terminals.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn watches(&self) -> bool {
        !self.gone.load(Ordering::SeqCst) && !self.refused.load(Ordering::SeqCst)
    }
}

/// A host being served: its loops, the desktop connected now, if any, and the browsers.
#[derive(Debug)]
pub struct Server {
    host: Arc<HostState>,
    client: Mutex<Option<Client>>,
    viewers: Mutex<Vec<Arc<Viewer>>>,
    /// What cancels the clone each page of a browser's has going; by page, as its connection may be another one by then.
    clones: Mutex<HashMap<String, Arc<AtomicBool>>>,
    #[cfg(all(unix, feature = "web"))]
    web: std::sync::OnceLock<Arc<crate::web::Web>>,
    next_client: AtomicU64,
    stop: AtomicBool,
    plans: duolo_core::wake::Signal,
    answered: Answered,
    /// Terminals start from what they show now instead of a replay of all they printed: over a network, megabytes.
    light: bool,
}

/// A command a desktop asked for.
struct Asked {
    id: u64,
    key: Option<String>,
    method: String,
    params: Value,
}

/// Why serving a desktop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// It went away.
    Gone,
    /// It asked the host to stop its agents and exit, which it did.
    ShutDown,
}

/// Serves the desktop on `input` and `output` until the input ends or the desktop asks to shut down; the agents
/// are stopped either way.
pub fn serve(input: impl BufRead, output: impl std::io::Write + Send + 'static, host: Arc<HostState>) {
    let server = Server::start(host, false);
    let out = Arc::new(Out::new(output));
    server.take_client(&out);
    let ended = server.serve_client(input, &out);
    server.stop();
    if ended == Ended::Gone {
        server.stop_agents();
    }
}

impl Server {
    /// Starts the background loops, and the agents that were running when the host restarted to update.
    pub fn start(host: Arc<HostState>, light: bool) -> Arc<Self> {
        duolo_core::log::keep_notes();
        let server = Arc::new(Self {
            host,
            client: Mutex::default(),
            viewers: Mutex::default(),
            clones: Mutex::default(),
            #[cfg(all(unix, feature = "web"))]
            web: Default::default(),
            next_client: AtomicU64::new(1),
            stop: AtomicBool::new(false),
            plans: duolo_core::wake::Signal::new(),
            answered: Answered::default(),
            light,
        });
        server.spawn_loops();
        let weak_server = Arc::downgrade(&server);
        server.host.lan.attach_host(Arc::downgrade(&server.host));
        server.host.lan.add_listener(Arc::new(move || {
            if let Some(server) = weak_server.upgrade() {
                server.notify_lan_updated();
            }
        }));
        server.host.lan.warm_if_enabled();
        let h = server.host.clone();
        thread::spawn(move || {
            let resumed = duolo_engine::ops::resume_after_restart(&h.engine);
            if !resumed.is_empty() {
                eprintln!("resumed {} agents after the restart", resumed.len());
            }
        });
        server
    }

    fn client(&self) -> MutexGuard<'_, Option<Client>> {
        self.client.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn viewers(&self) -> Vec<Arc<Viewer>> {
        self.viewers.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn notify_lan_updated(&self) {
        if let Some(Client { out, .. }) = self.client().as_ref() {
            let _ = out.notify_latest("lan-updated", Value::Null);
        }
        for viewer in self.viewers() {
            let _ = viewer.out.notify_latest("lan-updated", Value::Null);
        }
    }

    pub fn host(&self) -> &Arc<HostState> {
        &self.host
    }

    /// The web entry the daemon serves; its commands (`web_…`) are answered from now on.
    #[cfg(all(unix, feature = "web"))]
    pub fn set_web(&self, web: Arc<crate::web::Web>) {
        let _ = self.web.set(web);
    }

    #[cfg(all(unix, feature = "web"))]
    pub fn web(&self) -> Option<&Arc<crate::web::Web>> {
        self.web.get()
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Ends the loops, and serving browsers.
    pub fn stop(&self) {
        #[cfg(all(unix, feature = "web"))]
        if let Some(web) = self.web.get() {
            web.stop();
        }
        self.stop.store(true, Ordering::Relaxed);
        self.plans.raise();
        self.host.deliveries.raise();
        self.host.changed();
    }

    /// Stops the agents outside the engine lock, as the desktop does when it quits.
    pub fn stop_agents(&self) {
        let stop_all = self.host.engine().take_shutdown();
        stop_all();
    }

    /// Snapshots, events and states go to the desktop on `out` from now on; the one before is told and let go.
    fn take_client(self: &Arc<Self>, out: &Arc<Out>) {
        let before = {
            let mut client = self.client();
            if client.as_ref().is_some_and(|c| Arc::ptr_eq(&c.out, out)) {
                return;
            }
            let id = self.next_client.fetch_add(1, Ordering::Relaxed);
            client.replace(Client { id, out: out.clone() })
        };
        if let Some(before) = before {
            let _ = before.out.notify("replaced", Value::Null);
            before.out.end();
        }
        let (server, behind) = (self.clone(), out.clone());
        thread::spawn(move || {
            while let Some(key) = behind.wait_behind() {
                if let Err(err) = server.start_over(&behind, key) {
                    eprintln!("serve: terminal {key:?}: {err}");
                }
            }
        });
        // It gets a snapshot now, not when something changes.
        self.host.changed();
    }

    fn drop_client(&self, out: &Arc<Out>) {
        let mut client = self.client();
        if client.as_ref().is_some_and(|c| Arc::ptr_eq(&c.out, out)) {
            *client = None;
        }
    }

    /// Whether there is nothing to stay for: no desktop, no agent running and nothing that starts one by itself.
    pub fn idle(&self) -> bool {
        if self.client().is_some() || !self.viewers().is_empty() {
            return false;
        }
        // Whoever opens the page finds it there.
        #[cfg(all(unix, feature = "web"))]
        if self.web.get().is_some_and(|web| web.listening()) {
            return false;
        }
        let mut engine = self.host.engine();
        let starts_by_itself = {
            let state = engine.state();
            state.automations.iter().any(|a| a.enabled) || state.plans.iter().any(|p| p.starting)
        };
        !starts_by_itself && !engine.has_deliveries() && !engine.busy() && engine.live_agent_count() == 0
    }

    /// Serves one desktop until it goes away or asks the host to exit.
    pub fn serve_client(self: &Arc<Self>, input: impl BufRead, out: &Arc<Out>) -> Ended {
        let tunnels = Tunnels::default();
        let ended = self.read_requests(input, out, &tunnels, None);
        tunnels.close_all();
        self.drop_client(out);
        if ended == Ended::ShutDown {
            out.flush(LAST_WORDS);
        }
        out.end();
        ended
    }

    /// Serves a browser that signed in, beside the desktop, until its input ends. Once `refused` is set nothing more of
    /// what it asked for is done.
    pub fn serve_viewer(self: &Arc<Self>, input: impl BufRead, out: &Arc<Out>, refused: Arc<AtomicBool>) {
        let id = self.next_client.fetch_add(1, Ordering::Relaxed);
        let viewer = Arc::new(Viewer {
            id,
            out: out.clone(),
            terminals: Mutex::default(),
            gone: AtomicBool::new(false),
            refused,
        });
        self.viewers.lock().unwrap_or_else(|p| p.into_inner()).push(viewer.clone());
        let (server, behind) = (self.clone(), viewer.clone());
        thread::spawn(move || {
            while let Some((task, agent)) = behind.out.wait_behind() {
                server.start_viewer_over(&behind, AgentKey { task: TaskId(task), agent });
            }
        });
        // It gets a snapshot now, not when something changes.
        self.host.changed();
        self.read_requests(input, out, &Tunnels::default(), Some(viewer.clone()));
        self.viewers.lock().unwrap_or_else(|p| p.into_inner()).retain(|v| v.id != id);
        let mut engine = self.host.engine();
        viewer.gone.store(true, Ordering::SeqCst);
        for (key, watched) in viewer.terminals().drain() {
            if let Some(watch) = watched.watch {
                engine.unwatch_terminal(key, watch);
            }
        }
        drop(engine);
        out.end();
    }

    fn read_requests(
        self: &Arc<Self>,
        input: impl BufRead,
        out: &Arc<Out>,
        tunnels: &Tunnels,
        viewer: Option<Arc<Viewer>>,
    ) -> Ended {
        let desktop = viewer.is_none();
        let run = {
            let (server, out, tunnels) = (self.clone(), out.clone(), tunnels.clone());
            move |Asked { id, key, method, params }: Asked| {
                // Nobody is told: its connection was ended.
                if viewer.as_ref().is_some_and(|v| v.refused.load(Ordering::SeqCst)) {
                    return;
                }
                // Answered even when it panics: the desktop would wait for minutes.
                let work = || {
                    let work = std::panic::AssertUnwindSafe(|| match &viewer {
                        Some(viewer) => server.handle_viewer(viewer, &method, params),
                        None => server.handle(&out, &tunnels, &method, params),
                    });
                    let panicked = |_| Err(Error::internal(format!("{method} panicked")));
                    rpc::answer(std::panic::catch_unwind(work).unwrap_or_else(panicked))
                };
                let answer = match &key {
                    Some(key) => server.answered.once(key, work),
                    None => work(),
                };
                let _ = out.respond_with(id, answer);
                // What it changed shows in the next snapshot now, not at the idle pace.
                if !crate::QUIET_COMMANDS.contains(&method.as_str()) {
                    server.host.changed();
                }
            }
        };
        // Commands may take seconds (worktrees, merges, pull requests): each runs on its own thread so the next message
        // is read right away, as the desktop runs them off its main thread.
        let at_once = {
            let run = run.clone();
            move |asked: Asked| {
                let run = run.clone();
                thread::spawn(move || run(asked));
            }
        };
        // But what is typed into the terminals, which keeps its order.
        let typed = {
            let at_once = at_once.clone();
            Lane::start(move |asked: Asked| match in_order::is_quick(&asked.method, &asked.params) {
                true => run(asked),
                false => at_once(asked),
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
                    duolo_core::errors::failed_std("serve.message", &err);
                    continue;
                }
            };
            let (id, method) = match (message.id, message.method) {
                (Some(id), Some(method)) => (id, method),
                (None, Some(method)) if desktop && tunnel::is_message(&method) => {
                    tunnels.on_message(&method, message.params);
                    continue;
                }
                _ => continue,
            };
            if desktop && method == "shutdown" {
                self.stop_agents();
                let _ = out.respond(id, Ok(Value::Null));
                return Ended::ShutDown;
            }
            let asked = Asked { id, key: message.key, method, params: message.params };
            match typed.as_ref().filter(|_| in_order::is_input(&asked.method)) {
                Some(typed) => typed.send(asked),
                None => at_once(asked),
            }
        }
        Ended::Gone
    }

    /// `status`, `hello`, `prepare_restart` and `shutdown` keep their form in every version: a desktop asks them of
    /// a host of another build, to replace it.
    fn handle(
        self: &Arc<Self>,
        out: &Arc<Out>,
        tunnels: &Tunnels,
        method: &str,
        params: Value,
    ) -> Result<Value, Error> {
        let host = &self.host;
        match method {
            "status" => Ok(json!({
                "protocol": rpc::PROTOCOL,
                "build": rpc::build(),
                "live": host.engine().live_agent_count(),
                "working": host.engine().working_count(),
                "pid": std::process::id(),
            })),
            "hello" => {
                // A desktop of another build only looks: it can't show what this one would send.
                if params["build"].as_str().is_none_or(|build| build == rpc::build()) {
                    self.take_client(out);
                    // The desktop's language, also for a host whose own settings or system say another.
                    if let Some(locale) = params["locale"].as_str() {
                        commands::set_locale(host, locale.to_string())?;
                    }
                }
                Ok(serde_json::to_value(Hello::current()).map_err(anyhow::Error::from)?)
            }
            "snapshot" => {
                host.refresh_packages();
                let by_recent = projects_by_recent(host);
                Ok(serde_json::to_value(crate::view::snapshot(&mut host.engine(), by_recent))
                    .map_err(anyhow::Error::from)?)
            }
            "attach" => self.attach(out, params),
            "tunnel_open" => open_tunnel(out, tunnels, params),
            #[cfg(all(unix, feature = "web"))]
            method if method.starts_with("web_") => match self.web.get() {
                Some(web) => web.command(self, method, params),
                None => Err(Error::internal("no web entry".into())),
            },
            _ => match commands::dispatch(host, method, params) {
                Some(result) => Ok(result?),
                None => Err(Error::internal(format!("unknown method {method}"))),
            },
        }
    }

    /// What a browser asks for. Only what is meant for one (see [`crate::viewer`]), and what has to do with a terminal
    /// goes by its own watch of it.
    fn handle_viewer(self: &Arc<Self>, viewer: &Viewer, method: &str, params: Value) -> Result<Value, Error> {
        let host = &self.host;
        match method {
            "hello" => Ok(serde_json::to_value(Hello::current()).map_err(anyhow::Error::from)?),
            "snapshot" => self.handle(&viewer.out, &Tunnels::default(), method, params),
            "attach" => self.attach_viewer(viewer, params),
            "resize" => self.resize_viewer(viewer, params),
            "write" => self.write_viewer(viewer, params),
            "clone_project" | "clone_into_group" | "clone_repo" => {
                // Which of the page's clones it is about.
                let id = params["progress"].clone();
                let tell = |now: Value| {
                    let _ = viewer.out.notify("clone-progress", json!({ "id": id, "progress": now }));
                };
                let (page, cancel) = (page_of(&params), Arc::<AtomicBool>::default());
                self.clones().insert(page.clone(), cancel.clone());
                let cloned = crate::viewer::clone(host, method, &params, &cancel, tell);
                let mut clones = self.clones();
                if clones.get(&page).is_some_and(|latest| Arc::ptr_eq(latest, &cancel)) {
                    clones.remove(&page);
                }
                drop(clones);
                Ok(cloned.unwrap_or(Ok(Value::Null))?)
            }
            "cancel_clone" => {
                if let Some(cancel) = self.clones().get(&page_of(&params)) {
                    cancel.store(true, Ordering::SeqCst);
                }
                Ok(Value::Null)
            }
            _ if !crate::viewer::allowed(method) => Err(Error::internal(format!("{method} isn't for browsers"))),
            _ => match crate::viewer::dispatch(host, method, params.clone())
                .or_else(|| commands::dispatch(host, method, params))
            {
                Some(result) => Ok(result?),
                None => Err(Error::internal(format!("unknown method {method}"))),
            },
        }
    }

    fn clones(&self) -> MutexGuard<'_, HashMap<String, Arc<AtomicBool>>> {
        self.clones.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn attach_viewer(&self, viewer: &Viewer, params: Value) -> Result<Value, Error> {
        #[derive(Deserialize)]
        struct Args {
            task: u64,
            agent: u32,
            #[serde(default)]
            session: Option<u64>,
        }
        let Args { task, agent, session } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
        let key = AgentKey { task: TaskId(task), agent };
        let mut engine = self.host.engine();
        if !viewer.watches() || session.is_some() && engine.session_id(key) != session {
            return Ok(Value::Null);
        }
        let mut terminals = viewer.terminals();
        let watched = terminals.entry(key).or_default();
        if let Some(before) = watched.watch.take() {
            engine.unwatch_terminal(key, before);
        }
        let out = &viewer.out;
        let start = |mirror: duolo_pty::Mirror| start_from(out, (task, agent), &mirror);
        watched.watch = engine.watch_in_browser(key, session, watcher(out, (task, agent)), start)?;
        Ok(Value::Null)
    }

    fn resize_viewer(&self, viewer: &Viewer, params: Value) -> Result<Value, Error> {
        #[derive(Deserialize)]
        struct Args {
            task: u64,
            agent: u32,
            rows: u16,
            cols: u16,
        }
        let Args { task, agent, rows, cols } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
        let (key, size) = (AgentKey { task: TaskId(task), agent }, Size::new(rows, cols));
        let alone = self.client().is_none();
        let mut engine = self.host.engine();
        if !viewer.watches() {
            return Ok(Value::Null);
        }
        let mut terminals = viewer.terminals();
        let watched = terminals.entry(key).or_default();
        watched.size = Some(size);
        engine.resize_in_browser(key, watched.watch, size, alone);
        Ok(Value::Null)
    }

    fn write_viewer(&self, viewer: &Viewer, params: Value) -> Result<Value, Error> {
        #[derive(Deserialize)]
        struct Args {
            task: u64,
            agent: u32,
            data: String,
            #[serde(default)]
            scroll: Option<bool>,
        }
        let Args { task, agent, data, scroll } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
        let key = AgentKey { task: TaskId(task), agent };
        let alone = self.client().is_none();
        let mut engine = self.host.engine();
        if scroll.unwrap_or(false) {
            engine.write_scroll(key, data.as_bytes())?;
            return Ok(Value::Null);
        }
        if let Some(Watched { watch: Some(watch), size: Some(size) }) = viewer.terminals().get(&key) {
            engine.typed_in_browser(key, *watch, *size, alone, data.as_bytes());
        }
        engine.write(key, data.as_bytes())?;
        Ok(Value::Null)
    }

    /// As [`Server::start_over`], for a browser's own watch.
    fn start_viewer_over(&self, viewer: &Viewer, key: AgentKey) {
        let (out, terminal) = (&viewer.out, (key.task.0, key.agent));
        let engine = self.host.engine();
        let watch = viewer.terminals().get(&key).and_then(|w| w.watch);
        match engine.session(key).filter(|s| watch.is_some_and(|watch| s.watched_by(watch))) {
            Some(session) => session.start_over(|mirror| start_from(out, terminal, &mirror)),
            None => out.restart_terminal(terminal),
        }
    }

    /// Streams an agent's output as `terminal` notifications, after what it already wrote (as the desktop's
    /// `attach`). A later `attach` for the same agent replaces this one.
    fn attach(&self, out: &Arc<Out>, params: Value) -> Result<Value, Error> {
        #[derive(Deserialize)]
        struct Args {
            task: u64,
            agent: u32,
            #[serde(default)]
            session: Option<u64>,
        }
        let Args { task, agent, session } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
        let key = AgentKey { task: TaskId(task), agent };
        let engine = self.host.engine();
        // Before anything is dropped: another session of the agent's may be printing already.
        if session.is_some() && engine.session_id(key) != session {
            return Ok(Value::Null);
        }
        if self.light {
            let session = engine.session(key).ok_or(UserError::AgentNotRunning)?;
            session.attach_mirrored(sink(out, (task, agent)), |mirror| {
                out.restart_terminal((task, agent));
                let _ = out.terminal((task, agent), mirror);
            });
        } else {
            out.restart_terminal((task, agent));
            engine.attach_session(key, session, sink(out, (task, agent)))?;
        }
        Ok(Value::Null)
    }

    /// A terminal whose output was dropped because the desktop reads too slowly: cleared, then what it shows now, and
    /// its output from there on.
    fn start_over(&self, out: &Arc<Out>, (task, agent): rpc::TerminalKey) -> Result<(), Error> {
        let engine = self.host.engine();
        let Some(session) = engine.session(AgentKey { task: TaskId(task), agent }) else {
            out.restart_terminal((task, agent));
            return Ok(());
        };
        session.attach_mirrored(sink(out, (task, agent)), |mirror| {
            out.restart_terminal((task, agent));
            // RIS: an emptied terminal, scrollback included.
            let _ = out.terminal((task, agent), &[b"\x1bc", mirror].concat());
        });
        Ok(())
    }
}

/// Shows a browser a terminal from the start: its size, then what it shows now on an emptied screen, also when it was
/// shown before. What of it still waited to be sent is dropped.
fn start_from(out: &Out, terminal: rpc::TerminalKey, mirror: &duolo_pty::Mirror) {
    out.restart_terminal(terminal);
    let _ = tell_size(out, terminal, mirror.size);
    let _ = out.terminal(terminal, &[b"\x1bc", mirror.bytes.as_slice()].concat());
}

fn tell_size(out: &Out, (task, agent): rpc::TerminalKey, size: Size) -> std::io::Result<()> {
    out.notify("terminal-size", json!({ "task": task, "agent": agent, "rows": size.rows, "cols": size.cols }))
}

/// Sends a browser a terminal's output and sizes as they come, in one queue: what is drawn for a size follows it.
fn watcher(out: &Arc<Out>, terminal: rpc::TerminalKey) -> duolo_pty::Watcher {
    let out = out.clone();
    Box::new(move |shown| {
        let _ = match shown {
            Shown::Output(bytes) => out.terminal(terminal, bytes),
            Shown::Resized(size) => tell_size(&out, terminal, size),
        };
    })
}

fn sink(out: &Arc<Out>, key: rpc::TerminalKey) -> duolo_pty::OutputSink {
    let out = out.clone();
    Box::new(move |bytes: &[u8]| {
        let _ = out.terminal(key, bytes);
    })
}

/// Connects tunnel `tunnel` to `port` on this host's `localhost`.
fn open_tunnel(out: &Arc<Out>, tunnels: &Tunnels, params: Value) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Args {
        tunnel: u64,
        port: u16,
    }
    let Args { tunnel, port } = serde_json::from_value(params).map_err(anyhow::Error::from)?;
    let socket = tunnel::connect_local(port)?;
    let out = out.clone();
    tunnels.carry(tunnel, socket, Arc::new(move |method, params| out.notify(method, params).is_ok()))?.start();
    Ok(Value::Null)
}

/// Answers kept for a desktop that lost its connection before hearing them.
const ANSWERS_KEPT: usize = 512;
/// The most one of them may take, in bytes. What changes something answers briefly; a larger one was read (a file, a
/// snapshot), and is read again when asked again.
const ANSWER_MAX: usize = 256 * 1024;
/// The most all of them may take.
const ANSWERS_MAX: usize = 16 * 1024 * 1024;

/// About how much memory `value` takes.
fn weight(value: &Value) -> usize {
    let own = std::mem::size_of::<Value>();
    own + match value {
        Value::String(text) => text.len(),
        Value::Array(list) => list.iter().map(weight).sum(),
        Value::Object(map) => map.iter().map(|(key, value)| own + key.len() + weight(value)).sum(),
        _ => 0,
    }
}

/// An answer and its [`weight`].
#[derive(Debug)]
struct Kept(Value, usize);

/// The answers to requests with a key, so one asked again after reconnecting is answered and not run again: a merge or
/// a new task whose answer was lost must not happen twice.
#[derive(Debug, Default)]
struct Answered {
    answers: Mutex<VecDeque<(String, Option<Kept>)>>,
    done: Condvar,
}

impl Answered {
    /// `run`'s answer, from the run already going or finished under this key if there is one.
    fn once(&self, key: &str, run: impl FnOnce() -> Value) -> Value {
        {
            let mut answers = self.answers.lock().unwrap_or_else(|p| p.into_inner());
            while let Some((_, answer)) = answers.iter().find(|(k, _)| k == key) {
                match answer {
                    Some(Kept(answer, _)) => return answer.clone(),
                    None => answers = self.done.wait(answers).unwrap_or_else(|p| p.into_inner()),
                }
            }
            if answers.len() >= ANSWERS_KEPT {
                forget_oldest(&mut answers);
            }
            answers.push_back((key.to_string(), None));
        }
        let running = Running::new(self, key);
        let answer = run();
        match weight(&answer) {
            ..=ANSWER_MAX => running.finish(answer.clone()),
            _ => running.forget(),
        }
        answer
    }
}

/// The page a clone is for, or is cancelled by.
fn page_of(params: &Value) -> String {
    params["page"].as_str().unwrap_or_default().to_string()
}

/// Drops the oldest answer there is.
fn forget_oldest(answers: &mut VecDeque<(String, Option<Kept>)>) {
    if let Some(oldest) = answers.iter().position(|(_, answer)| answer.is_some()) {
        answers.remove(oldest);
    }
}

/// A command being run under its key: one that panics is answered too, or whoever asks again would wait for good.
struct Running<'a> {
    all: &'a Answered,
    key: &'a str,
    /// It said how it went; the entry under its key may be another run's by now.
    settled: std::cell::Cell<bool>,
}

impl<'a> Running<'a> {
    fn new(all: &'a Answered, key: &'a str) -> Self {
        Self { all, key, settled: Default::default() }
    }

    fn finish(&self, answer: Value) {
        if self.settled.replace(true) {
            return;
        }
        let weight = weight(&answer);
        let mut answers = self.all.answers.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = answers.iter_mut().find(|(k, a)| k == self.key && a.is_none()) {
            entry.1 = Some(Kept(answer, weight));
        }
        while answers.iter().filter_map(|(_, a)| a.as_ref().map(|a| a.1)).sum::<usize>() > ANSWERS_MAX {
            forget_oldest(&mut answers);
        }
        self.all.done.notify_all();
    }

    /// Leaves no answer: whoever asks again, or waits, runs it anew.
    fn forget(&self) {
        self.settled.set(true);
        let mut answers = self.all.answers.lock().unwrap_or_else(|p| p.into_inner());
        answers.retain(|(key, answer)| key != self.key || answer.is_some());
        self.all.done.notify_all();
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.finish(rpc::answer(Err(Error::internal("the command failed".into()))));
    }
}

fn projects_by_recent(host: &HostState) -> bool {
    let path = host.paths().settings_file();
    duolo_core::Settings::load(&path).unwrap_or_default().projects_by_recent()
}

impl Server {
    /// The snapshot loop (new snapshots and task events pushed as notifications, the live state file for `duolo
    /// status`), the plan loop and the automation loop, until stopped. Rounds run when something changed, as the
    /// desktop's (see `crate::pace`), with or without a desktop connected.
    fn spawn_loops(self: &Arc<Self>) {
        let server = self.clone();
        thread::spawn(move || server.push_snapshots());
        let server = self.clone();
        thread::spawn(move || live::deliver_messages(&server.host, || server.stopped()));
        let server = self.clone();
        thread::spawn(move || {
            while !server.stopped() {
                live::start_plans(&server.host);
                server.plans.wait(PLAN_CHECK_EVERY);
            }
        });
        let server = self.clone();
        thread::spawn(move || {
            while !server.stopped() {
                live::run_due(&server.host);
                thread::sleep(duolo_engine::automation::CHECK_EVERY);
            }
        });
    }

    fn push_snapshots(&self) {
        let h = &self.host;
        // What the desktop connected now was last sent.
        let mut sent_to = None;
        let mut last = None;
        let mut last_states = None;
        // The browsers that have the last snapshot.
        let mut sent_viewers = HashSet::new();
        let paths = h.paths().clone();
        let mut live = duolo_engine::dispatch::LiveWriter::open(&paths);
        let mut pace = crate::pace::Pace::new(Instant::now());
        while !self.stopped() {
            live::keep_waiting_messages(h, &live);
            crate::before_snapshot(h);
            let client = self.client().clone();
            if client.as_ref().map(|c| c.id) != sent_to {
                (last, last_states) = (None, None);
                sent_to = client.as_ref().map(|c| c.id);
            }
            let viewers = self.viewers();
            let ((snapshot, events), count, busy, quiet, seen, starting) = {
                let mut engine = h.engine();
                // Before reading in: whatever another process changes from here on shows to the next look.
                let seen = engine.outside_stamp();
                let polled = live::poll(h, &mut engine, h.projects_by_recent.load(Ordering::Relaxed));
                let starting = engine.state().plans.iter().any(|p| p.starting);
                (polled, engine.live_agent_count(), engine.busy(), engine.output_quiet_for(), seen, starting)
            };
            if starting {
                self.plans.raise();
            }
            live::write_live(&mut live, &paths, &snapshot);
            let states = live::states_report(&snapshot, count);
            let changed =
                busy || !events.is_empty() || last.as_ref() != Some(&snapshot) || last_states.as_ref() != Some(&states);
            if let Some(Client { out, .. }) = &client {
                let sent = (events.is_empty() || out.notify("task-events", json!(events)).is_ok())
                    && (last.as_ref() == Some(&snapshot) || out.notify_latest("snapshot", json!(snapshot)).is_ok())
                    && (last_states.as_ref() == Some(&states)
                        || out.notify_latest("task-states", json!(states)).is_ok());
                if !sent {
                    // It is gone; its input ends too, and whoever reads that cleans up.
                    self.drop_client(out);
                }
            }
            tell_viewers(&viewers, &mut sent_viewers, &events, &snapshot, last.as_ref() != Some(&snapshot));
            last_states = Some(states);
            last = Some(snapshot);
            pace.ran(Instant::now(), changed, quiet);
            let max = live.due_in().map_or(crate::pace::IDLE_MAX, |due| crate::pace::IDLE_MAX.min(due));
            live::wait_for_round(h, &pace, max, &seen, || self.stopped());
        }
    }
}

/// The events and the snapshot to the browsers: written out once for all of them, and not at all without any. `sent`
/// are those that had the one before; the others get this one also when nothing changed.
fn tell_viewers(
    viewers: &[Arc<Viewer>],
    sent: &mut HashSet<u64>,
    events: &[duolo_core::TaskEvent],
    snapshot: &crate::view::Snapshot,
    changed: bool,
) {
    sent.retain(|id| viewers.iter().any(|v| v.id == *id));
    // One that is gone is cleaned up by whoever reads its input.
    if !events.is_empty() && !viewers.is_empty() {
        if let Ok(line) = rpc::notification("task-events", events) {
            viewers.iter().for_each(|v| drop(v.out.notify_line("task-events", &line, false)));
        }
    }
    let due: Vec<_> = viewers.iter().filter(|v| sent.insert(v.id) || changed).collect();
    if !due.is_empty() {
        if let Ok(line) = rpc::notification("snapshot", snapshot) {
            due.iter().for_each(|v| drop(v.out.notify_line("snapshot", &line, true)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asked again under the same key, also while it runs, a command runs once and everyone gets its answer.
    #[test]
    fn a_request_asked_again_runs_once() {
        let answered = Arc::new(Answered::default());
        let runs = Arc::new(AtomicU64::new(0));
        let ask = |key: &'static str| {
            let (answered, runs) = (answered.clone(), runs.clone());
            thread::spawn(move || {
                answered.once(key, || {
                    thread::sleep(Duration::from_millis(50));
                    json!(runs.fetch_add(1, Ordering::SeqCst))
                })
            })
        };
        let all: Vec<Value> =
            (0..4).map(|_| ask("a")).collect::<Vec<_>>().into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(all, vec![json!(0); 4]);
        assert_eq!(ask("b").join().unwrap(), json!(1));
        // One that panicked is answered with an error instead of being waited for.
        let panicking = answered.clone();
        assert!(thread::spawn(move || panicking.once("c", || panic!("on purpose"))).join().is_err());
        assert!(answered.once("c", || unreachable!())["error"].is_object());
    }

    /// A run that left no answer has nothing to say about the next one under its key.
    #[test]
    fn a_run_that_left_no_answer_doesnt_end_the_next() {
        let answered = Answered::default();
        let first = Running::new(&answered, "file");
        first.forget();
        // Whoever waited for it runs it anew.
        answered.answers.lock().unwrap().push_back(("file".into(), None));
        drop(first);
        assert!(answered.answers.lock().unwrap()[0].1.is_none(), "the next run was answered with an error");
        Running::new(&answered, "file").finish(json!("read"));
        assert_eq!(answered.once("file", || unreachable!()), json!("read"));
    }

    /// Asking for a session that is over leaves alone what the running one printed.
    #[test]
    fn attaching_an_outdated_session_drops_nothing() {
        struct Gate(std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<Vec<u8>>);
        impl std::io::Write for Gate {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                let _ = self.1.send(bytes.to_vec());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        for light in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let paths = duolo_core::Paths::at(dir.path().join(".duolo"));
            let engine = duolo_engine::Engine::open(paths).unwrap();
            let server = Server::start(Arc::new(HostState::new(engine)), light);
            let (go, pass) = std::sync::mpsc::channel();
            let (wrote, written) = std::sync::mpsc::channel();
            let out = Arc::new(Out::new(Gate(pass, wrote)));
            out.notify("first", Value::Null).unwrap();
            out.terminal((1, 0), b"printed").unwrap();
            server.attach(&out, json!({ "task": 1, "agent": 0, "session": 7 })).unwrap();
            for _ in 0..2 {
                go.send(()).unwrap();
                written.recv_timeout(Duration::from_secs(5)).expect("the output was dropped");
            }
            server.stop.store(true, Ordering::SeqCst);
        }
    }

    /// A call still on its way when the browser went, or was signed out, adds no watch.
    #[test]
    fn a_browser_that_is_gone_watches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        let server = Server::start(Arc::new(HostState::new(engine)), true);
        let out = Arc::new(Out::new(std::io::sink()));
        for (gone, refused) in [(true, false), (false, true)] {
            let (gone, refused) = (AtomicBool::new(gone), Arc::new(AtomicBool::new(refused)));
            let viewer = Viewer { id: 1, out: out.clone(), terminals: Mutex::default(), gone, refused };
            server.attach_viewer(&viewer, json!({ "task": 1, "agent": 0 })).unwrap();
            server.resize_viewer(&viewer, json!({ "task": 1, "agent": 0, "rows": 9, "cols": 9 })).unwrap();
            assert!(viewer.terminals().is_empty());
        }
        server.stop.store(true, Ordering::SeqCst);
    }

    /// Files and snapshots that went by don't stay in memory.
    #[test]
    fn answers_kept_stay_small() {
        let answered = Answered::default();
        let kept = |answered: &Answered| answered.answers.lock().unwrap().len();
        let text = |bytes: usize| json!(["file", "x".repeat(bytes)]);
        assert_eq!(answered.once("file", || text(ANSWER_MAX)), text(ANSWER_MAX));
        assert_eq!(kept(&answered), 0);
        assert_eq!(answered.once("file", || json!("again")), json!("again"));
        for n in 0..200 {
            answered.once(&format!("read-{n}"), || text(ANSWER_MAX - 1024));
        }
        let total: usize = answered.answers.lock().unwrap().iter().filter_map(|(_, a)| a.as_ref().map(|a| a.1)).sum();
        assert!(total <= ANSWERS_MAX, "{total}");
        assert!(kept(&answered) > 32);
        assert_eq!(answered.once("read-199", || unreachable!()), text(ANSWER_MAX - 1024));
    }
}
