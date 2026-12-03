//! The host at run time (docs/plugin-p0.md, "Plugin host"): one process per program plugin, started when
//! there is something for it to do (an event it listens to, one of its commands) and stopped after
//! [`HostOptions::idle`] without messages. Events wait in a bounded queue per plugin. A program that exits on
//! its own is started again after a growing pause, and turned off after too many crashes.
//!
//! Locks: `state` is held only for bookkeeping, never while starting, stopping or waiting for a plugin. The
//! engine lock is never taken here at all; the [`Desk`] takes it briefly inside each call.
//!
//! Hooks (`hook/run`) and schedules (`schedule/fire`) arrive in step 5: they will call [`Host::call`] on the
//! plugins that declare them, the same way [`Host::run_command`] does.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use duolo_core::{t, tf, Paths};
use duolo_plugin_api::protocol::{
    method, ActionStateParams, CommandRunParams, ErrorCode, EventsSinceParams, ExecuteParams, InitializeParams,
    InitializeResult, LogParams, NotifyParams, StorageKey, StorageKeys, StorageSetParams, StorageValue,
};
use duolo_plugin_api::{Capability, Execution, TaskEvent, API_VERSION, DUOLO_VERSION, MANIFEST_FILE};
use serde::Serialize;
use serde_json::Value;

use crate::crash::{Crashes, Decision};
use crate::desk::Desk;
use crate::gate::authorize;
use crate::log::PluginLog;
use crate::process::{describe, Handler, Launch, Process};
use crate::queue::EventQueue;
use crate::registry::{Consent, Origin, Plugin, Registry};
use crate::rpc::{lock, CallError};
use crate::state;
use crate::storage::{Storage, StorageError};

#[derive(Debug, Clone)]
pub struct HostOptions {
    /// Stop a program after this long without messages either way.
    pub idle: Duration,
    /// How long `initialize` may take (the first start may compile or download).
    pub init_timeout: Duration,
    /// How long a plugin gets to answer `command/run`.
    pub call_timeout: Duration,
    /// The first pause before starting a crashed program again; it doubles with each crash.
    pub backoff: Duration,
    /// How often queued events are delivered and idle programs stopped.
    pub tick: Duration,
    /// Safe mode: built-in plugins only.
    pub safe: bool,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(5 * 60),
            init_timeout: Duration::from_secs(10),
            call_timeout: Duration::from_secs(30),
            backoff: Duration::from_secs(1),
            tick: Duration::from_millis(250),
            safe: false,
        }
    }
}

/// Why the host could not do something for a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// No working plugin with this id, or it is off.
    Unavailable { plugin: String },
    /// It crashed and will be started again in a moment.
    Restarting { plugin: String },
    /// It could not be started or did not answer.
    Failed { plugin: String, detail: String },
}

impl HostError {
    pub fn into_user_error(self) -> duolo_core::UserError {
        match self {
            Self::Unavailable { plugin } | Self::Restarting { plugin } => {
                duolo_core::UserError::PluginUnavailable { plugin }
            }
            Self::Failed { plugin, detail } => duolo_core::UserError::PluginFailed { plugin, detail },
        }
    }
}

/// A plugin as the plugins page and `duolo plugin ls` show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
    /// `builtin`, `user` or `dev`.
    pub origin: String,
    /// `data`, `web` or `program`; empty when the manifest could not be read.
    pub execution: String,
    pub ok: bool,
    pub enabled: bool,
    /// `notNeeded`, `given`, `needed` or `changed`.
    pub consent: String,
    pub capabilities: Vec<String>,
    pub granted: Vec<String>,
    pub problems: Vec<ProblemInfo>,
    pub running: bool,
    /// Crashes in the last ten minutes.
    pub crashes: usize,
    pub dir: Option<String>,
    pub commands: Vec<CommandInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProblemInfo {
    pub error: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInfo {
    pub id: String,
    pub title: String,
}

/// The running host. Cheap to clone; the last clone dropped does not stop programs, call [`Host::shutdown`].
#[derive(Clone)]
pub struct Host {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Host")
    }
}

struct Inner {
    paths: Paths,
    desk: Arc<dyn Desk>,
    options: HostOptions,
    state: Mutex<State>,
    stopped: AtomicBool,
}

struct State {
    registry: Registry,
    slots: HashMap<String, Slot>,
    /// Numbers each start, so an old process's exit is not mistaken for the new one's.
    next_generation: u64,
    /// Modification times of `plugins.json` and the plugins folder: when the command line turns a plugin
    /// on or off, or a plugin is installed, the running host notices and reads everything again.
    outside: (Option<SystemTime>, Option<SystemTime>),
}

/// What the host keeps for one program plugin.
struct Slot {
    queue: EventQueue,
    process: Option<Arc<Process>>,
    generation: u64,
    crashes: Crashes,
    retry_at: Option<Instant>,
    /// A start is under way on the pump.
    starting: bool,
    /// Only one start at a time.
    start_lock: Arc<Mutex<()>>,
    log: Arc<PluginLog>,
    /// Modification time of a development plugin's manifest, to restart it when it changes.
    stamp: Option<SystemTime>,
}

impl Host {
    /// Loads the plugins and starts the pump thread that delivers events and stops idle programs.
    pub fn start(paths: Paths, desk: Arc<dyn Desk>, options: HostOptions) -> Self {
        let registry = if options.safe { Registry::load_safe(&paths) } else { Registry::load(&paths) };
        let inner = Arc::new(Inner {
            paths,
            desk,
            options,
            state: Mutex::new(State { registry, slots: HashMap::new(), next_generation: 1, outside: (None, None) }),
            stopped: AtomicBool::new(false),
        });
        let host = Self { inner };
        let stop = host.sync_slots(&mut host.state());
        stop_all_in_background(stop);
        let weak = Arc::downgrade(&host.inner);
        thread::spawn(move || pump(weak));
        host
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.inner.state)
    }

    pub fn safe_mode(&self) -> bool {
        self.inner.options.safe
    }

    /// Reads the plugins again (after installing, enabling, editing a development plugin).
    pub fn reload(&self) {
        let stop = {
            let mut state = self.state();
            state.registry = self.load_registry();
            self.sync_slots(&mut state)
        };
        stop_all_in_background(stop);
        self.inner.desk.plugins_changed();
    }

    fn load_registry(&self) -> Registry {
        if self.inner.options.safe {
            Registry::load_safe(&self.inner.paths)
        } else {
            Registry::load(&self.inner.paths)
        }
    }

    /// Makes the slots match the runnable plugins; returns processes to stop (plugins turned off or gone).
    fn sync_slots(&self, state: &mut State) -> Vec<Arc<Process>> {
        let runnable: Vec<(String, BTreeSet<String>, Option<SystemTime>)> = state
            .registry
            .active()
            .filter(|p| runnable(p))
            .map(|p| (p.id(), activation_events(p), manifest_stamp(p)))
            .collect();
        let mut stop = Vec::new();
        let ids: BTreeSet<&String> = runnable.iter().map(|(id, _, _)| id).collect();
        state.slots.retain(|id, slot| {
            let keep = ids.contains(id);
            if !keep {
                stop.extend(slot.process.take());
            }
            keep
        });
        for (id, events, stamp) in runnable {
            let data = self.inner.paths.plugin_data().join(&id);
            state.slots.entry(id).or_insert_with(|| Slot {
                queue: EventQueue::new(events),
                process: None,
                generation: 0,
                crashes: Crashes::default(),
                retry_at: None,
                starting: false,
                start_lock: Arc::new(Mutex::new(())),
                log: Arc::new(PluginLog::new(&data)),
                stamp,
            });
        }
        stop
    }

    /// New task events from the engine. Call it after releasing the engine lock; it only queues.
    pub fn deliver(&self, events: &[TaskEvent]) {
        if events.is_empty() {
            return;
        }
        for slot in self.state().slots.values_mut() {
            slot.queue.push(events);
        }
    }

    /// Runs one of a plugin's commands (⌘K, a toolbar button, `duolo <plugin> <command>`), starting the
    /// program if needed. Blocks until the plugin answers; call it off the UI thread.
    pub fn run_command(&self, plugin: &str, params: CommandRunParams) -> Result<Value, HostError> {
        self.call(plugin, method::COMMAND_RUN, serde_json::to_value(params).unwrap_or_default())
    }

    /// Calls a plugin, starting it if needed. A plugin that does not answer in time is stopped and counted
    /// as a crash. Step 5's hooks and schedules go through here too.
    pub fn call(&self, plugin: &str, method: &str, params: Value) -> Result<Value, HostError> {
        let process = self.ensure_running(plugin)?;
        match process.call(method, params, self.inner.options.call_timeout) {
            Ok(value) => Ok(value),
            Err(err) => {
                let detail = describe(&err);
                if err == CallError::TimedOut {
                    self.log(plugin, "error", &format!("{method}: {detail}; stopping it"));
                    let generation = self.state().slots.get(plugin).map(|s| s.generation);
                    if let Some(generation) = generation {
                        self.forget_process(plugin, generation);
                        thread::spawn({
                            let process = process.clone();
                            move || process.stop()
                        });
                        self.inner.crashed(plugin);
                    }
                }
                Err(HostError::Failed { plugin: plugin.into(), detail })
            }
        }
    }

    fn forget_process(&self, plugin: &str, generation: u64) {
        if let Some(slot) = self.state().slots.get_mut(plugin).filter(|s| s.generation == generation) {
            slot.process = None;
        }
    }

    /// The running process of a plugin, started (and initialized) if it is not running.
    fn ensure_running(&self, id: &str) -> Result<Arc<Process>, HostError> {
        let unavailable = || HostError::Unavailable { plugin: id.into() };
        let start_lock = {
            let state = self.state();
            let slot = state.slots.get(id).ok_or_else(unavailable)?;
            if let Some(process) = slot.process.as_ref().filter(|p| p.alive()) {
                return Ok(process.clone());
            }
            if slot.retry_at.is_some_and(|at| at > Instant::now()) {
                return Err(HostError::Restarting { plugin: id.into() });
            }
            slot.start_lock.clone()
        };
        let _one_at_a_time = lock(&start_lock);
        let (launch, init, origin, granted, log, generation) = {
            let mut state = self.state();
            let plugin = state.registry.get(id).filter(|p| runnable(p)).cloned().ok_or_else(unavailable)?;
            let granted = state.registry.granted(&plugin);
            let generation = state.next_generation;
            state.next_generation += 1;
            let slot = state.slots.get_mut(id).ok_or_else(unavailable)?;
            if let Some(process) = slot.process.as_ref().filter(|p| p.alive()) {
                return Ok(process.clone());
            }
            slot.generation = generation;
            let data = self.inner.paths.plugin_data().join(id);
            let init = InitializeParams {
                api: API_VERSION,
                duolo: DUOLO_VERSION.into(),
                plugin: id.into(),
                locale: self.inner.desk.locale(),
                capabilities: granted.clone(),
                data_dir: data.display().to_string(),
            };
            (
                launch_of(&plugin, &data).ok_or_else(unavailable)?,
                init,
                plugin.origin,
                granted,
                slot.log.clone(),
                generation,
            )
        };
        let handler = Arc::new(PluginHandler {
            inner: Arc::downgrade(&self.inner),
            id: id.to_string(),
            origin,
            granted,
            generation,
            desk: self.inner.desk.clone(),
            log: log.clone(),
            storage: Storage::new(self.inner.paths.plugin_data().join(id)),
        });
        let failed = |detail: String| HostError::Failed { plugin: id.into(), detail };
        let process = Process::spawn(id, &launch, handler).map_err(|e| {
            log.write("error", &format!("cannot start {}: {e}", launch.program.display()));
            self.inner.crashed(id);
            failed(e.to_string())
        })?;
        let params = serde_json::to_value(&init).unwrap_or_default();
        let answer = process.call(method::INITIALIZE, params, self.inner.options.init_timeout);
        let result: InitializeResult = match answer.map(serde_json::from_value) {
            Ok(Ok(result)) => result,
            Ok(Err(e)) => return Err(self.failed_start(id, &process, &log, format!("bad initialize answer: {e}"))),
            Err(e) => return Err(self.failed_start(id, &process, &log, describe(&e))),
        };
        process.notify(method::INITIALIZED, Value::Null);
        log.write("info", &format!("started {} (generation {generation})", launch.program.display()));
        let mut state = self.state();
        let slot = state.slots.get_mut(id).ok_or_else(unavailable)?;
        slot.queue.want(result.events);
        slot.process = Some(process.clone());
        slot.retry_at = None;
        Ok(process)
    }

    fn failed_start(&self, id: &str, process: &Arc<Process>, log: &PluginLog, detail: String) -> HostError {
        log.write("error", &format!("initialize failed: {detail}"));
        let process = process.clone();
        thread::spawn(move || process.stop());
        self.inner.crashed(id);
        HostError::Failed { plugin: id.into(), detail }
    }

    /// Turns a plugin on. For a plugin that runs code this records the user's agreement to what it asks for
    /// now (its capabilities and execution); the consent dialog must have been shown first.
    pub fn enable(&self, id: &str) -> Result<(), HostError> {
        let manifest = {
            let state = self.state();
            state.registry.get(id).and_then(|p| p.manifest.clone())
        }
        .ok_or_else(|| HostError::Unavailable { plugin: id.into() })?;
        let saved = state::agree(&self.inner.paths.plugin_state_file(), &manifest);
        saved.map_err(|e| HostError::Failed { plugin: id.into(), detail: format!("{e:#}") })?;
        self.reload();
        if let Some(slot) = self.state().slots.get_mut(id) {
            slot.crashes.clear();
            slot.retry_at = None;
        }
        Ok(())
    }

    /// Turns a plugin off and stops its program.
    pub fn disable(&self, id: &str) -> Result<(), HostError> {
        state::set_enabled(&self.inner.paths.plugin_state_file(), id, false)
            .map_err(|e| HostError::Failed { plugin: id.into(), detail: format!("{e:#}") })?;
        self.reload();
        Ok(())
    }

    /// Every plugin for the plugins page, with what the user agreed to and whether it is running.
    pub fn plugins(&self) -> Vec<PluginInfo> {
        let state = self.state();
        let now = Instant::now();
        state.registry.iter().map(|p| info(&state.registry, p, state.slots.get(&p.id()), now)).collect()
    }

    /// Toolbar buttons and "More" menu items of the active plugins.
    pub fn task_actions(&self) -> Vec<crate::actions::TaskActionInfo> {
        crate::actions::task_actions(&self.state().registry)
    }

    /// The last `n` lines of a plugin's log.
    pub fn log_tail(&self, id: &str, n: usize) -> Vec<String> {
        PluginLog::new(&self.inner.paths.plugin_data().join(id)).tail(n)
    }

    fn log(&self, id: &str, level: &str, message: &str) {
        PluginLog::new(&self.inner.paths.plugin_data().join(id)).write(level, message);
    }

    /// Stops every program and the pump. Takes a few seconds at most; call it when quitting.
    pub fn shutdown(&self) {
        self.inner.stopped.store(true, Ordering::SeqCst);
        let processes: Vec<Arc<Process>> = self.state().slots.values_mut().filter_map(|s| s.process.take()).collect();
        let stops: Vec<_> = processes.into_iter().map(|p| thread::spawn(move || p.stop())).collect();
        for stop in stops {
            let _ = stop.join();
        }
    }

    /// One round of the pump: deliver queued events, start programs that have work, stop idle ones, and
    /// restart development plugins whose manifest changed.
    fn tick(&self) {
        let now = Instant::now();
        let outside = (modified(&self.inner.paths.plugin_state_file()), modified(&self.inner.paths.plugins()));
        let seen = std::mem::replace(&mut self.state().outside, outside);
        if seen != outside {
            self.reload();
        }
        let changed = {
            let state = self.state();
            state.slots.iter().any(|(id, slot)| {
                slot.stamp.is_some() && state.registry.get(id).and_then(manifest_stamp_of_plugin) != slot.stamp
            })
        };
        if changed {
            self.restart_changed();
        }
        let mut send = Vec::new();
        let mut stop = Vec::new();
        let mut start = Vec::new();
        {
            let mut state = self.state();
            for (id, slot) in state.slots.iter_mut() {
                match slot.process.clone().filter(|p| p.alive()) {
                    Some(process) if !slot.queue.is_empty() => {
                        while let Some(batch) = slot.queue.take() {
                            send.push((process.clone(), batch));
                        }
                    }
                    Some(process) if process.idle_for() >= self.inner.options.idle => {
                        slot.process = None;
                        stop.push(process);
                    }
                    Some(_) => {}
                    None => {
                        let due = slot.retry_at.is_none_or(|at| at <= now);
                        if !slot.queue.is_empty() && due && !slot.starting {
                            slot.starting = true;
                            start.push(id.clone());
                        }
                    }
                }
            }
        }
        for (process, batch) in send {
            process.notify(method::EVENT, serde_json::to_value(batch).unwrap_or_default());
        }
        stop_all_in_background(stop);
        for id in start {
            let host = self.clone();
            thread::spawn(move || {
                let _ = host.ensure_running(&id);
                if let Some(slot) = host.state().slots.get_mut(&id) {
                    slot.starting = false;
                }
            });
        }
    }

    /// A development plugin's manifest changed: read everything again and restart it with the new manifest.
    fn restart_changed(&self) {
        let stop: Vec<Arc<Process>> = {
            let mut state = self.state();
            let changed: Vec<String> = state
                .slots
                .iter()
                .filter(|(id, slot)| {
                    slot.stamp.is_some() && state.registry.get(id).and_then(manifest_stamp_of_plugin) != slot.stamp
                })
                .map(|(id, _)| id.clone())
                .collect();
            changed.iter().filter_map(|id| state.slots.remove(id)).filter_map(|mut s| s.process.take()).collect()
        };
        stop_all_in_background(stop);
        self.reload();
    }
}

fn stop_all_in_background(processes: Vec<Arc<Process>>) {
    for process in processes {
        thread::spawn(move || process.stop());
    }
}

/// Runs [`Host::tick`] until the host is shut down or dropped.
fn pump(weak: Weak<Inner>) {
    loop {
        let Some(inner) = weak.upgrade() else { return };
        if inner.stopped.load(Ordering::SeqCst) {
            return;
        }
        let tick = inner.options.tick;
        Host { inner }.tick();
        thread::sleep(tick);
    }
}

impl Inner {
    /// Counts a crash: start again after a pause, or turn the plugin off and tell the user.
    fn crashed(&self, id: &str) {
        let decision = {
            let mut state = lock(&self.state);
            let Some(slot) = state.slots.get_mut(id) else { return };
            slot.process = None;
            let decision = slot.crashes.record(Instant::now(), self.options.backoff);
            if let Decision::Retry(pause) = decision {
                slot.retry_at = Some(Instant::now() + pause);
                slot.log.write("warn", &format!("crashed; starting again in {} s", pause.as_secs_f32()));
            }
            decision
        };
        if decision == Decision::Disable {
            let name = {
                let state = lock(&self.state);
                state.registry.get(id).and_then(|p| p.manifest.as_ref().map(|m| m.name.clone())).unwrap_or(id.into())
            };
            PluginLog::new(&self.paths.plugin_data().join(id)).write("error", "crashed too often; turned off");
            let _ = state::set_enabled(&self.paths.plugin_state_file(), id, false);
            {
                let mut state = lock(&self.state);
                state.registry =
                    if self.options.safe { Registry::load_safe(&self.paths) } else { Registry::load(&self.paths) };
                state.slots.remove(id);
            }
            self.desk.plugins_changed();
            self.desk.notify(&t("plugin.crashedTitle"), &tf("plugin.crashedBody", &[("plugin", &name)]), None);
        }
    }

    /// A process ended. Unexpected ends of the current process count as crashes.
    fn exited(&self, id: &str, generation: u64, expected: bool) {
        let current = {
            let mut state = lock(&self.state);
            match state.slots.get_mut(id).filter(|s| s.generation == generation) {
                Some(slot) => {
                    slot.process = None;
                    true
                }
                None => false,
            }
        };
        if current && !expected && !self.stopped.load(Ordering::SeqCst) {
            PluginLog::new(&self.paths.plugin_data().join(id)).write("error", "the program exited");
            self.crashed(id);
        }
    }
}

/// A plugin with a program to run.
fn runnable(plugin: &Plugin) -> bool {
    plugin.dir.is_some()
        && plugin.manifest.as_ref().is_some_and(|m| m.execution == Execution::Program && m.main.is_some())
}

/// The event types named in the manifest's `activation` (`event:status` → `status`).
fn activation_events(plugin: &Plugin) -> BTreeSet<String> {
    let Some(manifest) = &plugin.manifest else { return BTreeSet::new() };
    manifest.activation.iter().filter_map(|a| a.strip_prefix("event:")).map(str::to_string).collect()
}

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn manifest_stamp(plugin: &Plugin) -> Option<SystemTime> {
    (plugin.origin == Origin::Dev).then(|| manifest_stamp_of_plugin(plugin)).flatten()
}

fn manifest_stamp_of_plugin(plugin: &Plugin) -> Option<SystemTime> {
    let dir = plugin.dir.as_ref()?;
    std::fs::metadata(dir.join(MANIFEST_FILE)).and_then(|m| m.modified()).ok()
}

/// The program to start, with the replacement for this system if there is one.
fn launch_of(plugin: &Plugin, data: &std::path::Path) -> Option<Launch> {
    let manifest = plugin.manifest.as_ref()?;
    let main = manifest.main.as_ref()?;
    let replacement = if cfg!(windows) {
        main.windows.as_ref()
    } else if cfg!(target_os = "macos") {
        main.macos.as_ref()
    } else {
        main.linux.as_ref()
    };
    let (command, args) = match replacement {
        Some(r) => (r.command.clone(), r.args.clone()),
        None => (main.command.clone(), main.args.clone()),
    };
    Some(Launch {
        program: PathBuf::from(command),
        args,
        dir: plugin.dir.clone()?,
        env: vec![
            ("DUOLO_PLUGIN_ID".into(), manifest.id.clone()),
            ("DUOLO_PLUGIN_DATA".into(), data.display().to_string()),
            ("DUOLO_PLUGIN_API".into(), format!("{}.{}", API_VERSION.0, API_VERSION.1)),
        ],
    })
}

fn info(registry: &Registry, plugin: &Plugin, slot: Option<&Slot>, now: Instant) -> PluginInfo {
    let manifest = plugin.manifest.as_ref();
    let names = |caps: &[Capability]| caps.iter().map(Capability::name).collect::<Vec<_>>();
    PluginInfo {
        id: plugin.id(),
        name: manifest.map_or_else(|| plugin.id(), |m| m.name.clone()),
        version: manifest.map(|m| m.version.clone()).unwrap_or_default(),
        description: manifest.and_then(|m| m.description.as_deref()).map(|d| plugin.text(d)),
        origin: match plugin.origin {
            Origin::Builtin => "builtin",
            Origin::User => "user",
            Origin::Dev => "dev",
        }
        .into(),
        execution: plugin.execution().map(|e| e.name().to_string()).unwrap_or_default(),
        ok: plugin.ok(),
        enabled: plugin.ok() && registry.enabled(plugin),
        consent: match registry.consent(plugin) {
            Consent::NotNeeded => "notNeeded",
            Consent::Given => "given",
            Consent::Needed => "needed",
            Consent::Changed => "changed",
        }
        .into(),
        capabilities: manifest.map(|m| names(&m.capabilities)).unwrap_or_default(),
        granted: names(&registry.granted(plugin)),
        problems: plugin.problems.iter().map(|p| ProblemInfo { error: p.is_error(), message: p.message() }).collect(),
        running: slot.and_then(|s| s.process.as_ref()).is_some_and(|p| p.alive()),
        crashes: slot.map_or(0, |s| s.crashes.recent(now)),
        dir: plugin.dir.as_ref().map(|d| d.display().to_string()),
        commands: manifest
            .map(|m| {
                m.contributes
                    .commands
                    .iter()
                    .map(|c| CommandInfo { id: c.id.clone(), title: plugin.text(&c.title) })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Answers what one plugin sends.
struct PluginHandler {
    inner: Weak<Inner>,
    id: String,
    origin: Origin,
    granted: Vec<Capability>,
    generation: u64,
    desk: Arc<dyn Desk>,
    log: Arc<PluginLog>,
    storage: Storage,
}

type Answer = Result<Value, (ErrorCode, String)>;

fn params<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, (ErrorCode, String)> {
    serde_json::from_value(value).map_err(|e| (ErrorCode::InvalidParams, e.to_string()))
}

fn storage_error(err: StorageError) -> (ErrorCode, String) {
    match err {
        StorageError::BadKey => (ErrorCode::InvalidParams, "the key is empty or too long".into()),
        StorageError::TooLarge => (ErrorCode::TooLarge, "the storage limit would be exceeded".into()),
        StorageError::Io(detail) => (ErrorCode::Busy, detail),
    }
}

impl PluginHandler {
    fn dispatch(&self, name: &str, value: Value) -> Answer {
        match name {
            method::OVERVIEW => Ok(serde_json::to_value(self.desk.overview()).unwrap_or_default()),
            method::EVENTS_SINCE => {
                let p: EventsSinceParams = params(value)?;
                Ok(serde_json::to_value(self.desk.events_since(p.task, p.after)).unwrap_or_default())
            }
            method::EXECUTE => {
                let p: ExecuteParams = params(value)?;
                // Ids are per plugin, so two plugins never collide.
                let result = self.desk.execute(&format!("plugin:{}:{}", self.id, p.id), p.command);
                if result.ok {
                    Ok(serde_json::to_value(result).unwrap_or_default())
                } else {
                    Err((ErrorCode::CommandFailed, result.error.unwrap_or_default()))
                }
            }
            method::STORAGE_GET => {
                let p: StorageKey = params(value)?;
                Ok(serde_json::to_value(StorageValue { value: self.storage.get(&p.key) }).unwrap_or_default())
            }
            method::STORAGE_SET => {
                let p: StorageSetParams = params(value)?;
                self.storage.set(&p.key, p.value).map_err(storage_error)?;
                Ok(Value::Null)
            }
            method::STORAGE_DELETE => {
                let p: StorageKey = params(value)?;
                self.storage.delete(&p.key).map_err(storage_error)?;
                Ok(Value::Null)
            }
            method::STORAGE_KEYS => {
                Ok(serde_json::to_value(StorageKeys { keys: self.storage.keys() }).unwrap_or_default())
            }
            method::NOTIFY => {
                let p: NotifyParams = params(value)?;
                self.desk.notify(&p.title, &p.body, p.task);
                Ok(Value::Null)
            }
            method::LOG => {
                let p: LogParams = params(value)?;
                self.log.write(&format!("{:?}", p.level).to_lowercase(), &p.message);
                Ok(Value::Null)
            }
            method::ACTION_STATE => {
                let p: ActionStateParams = params(value)?;
                self.desk.action_state(&self.id, p);
                Ok(Value::Null)
            }
            other => Err((ErrorCode::UnknownMethod, format!("unknown method {other}"))),
        }
    }
}

impl Handler for PluginHandler {
    fn request(&self, name: &str, value: Value) -> Answer {
        if let Err(code) = authorize(name, &value, &self.granted, self.origin) {
            self.log.write("warn", &format!("refused {name}: {code:?}"));
            return Err((code, format!("{name} was refused")));
        }
        self.dispatch(name, value)
    }

    fn notification(&self, name: &str, value: Value) {
        // Notifications get no answer, but pass the same gate.
        if authorize(name, &value, &self.granted, self.origin).is_err() {
            self.log.write("warn", &format!("ignored notification {name}"));
            return;
        }
        if let Err((_, detail)) = self.dispatch(name, value) {
            self.log.write("warn", &format!("notification {name}: {detail}"));
        }
    }

    fn output(&self, stream: &str, line: &str) {
        self.log.write(stream, line);
    }

    fn exited(&self, expected: bool) {
        if let Some(inner) = self.inner.upgrade() {
            inner.exited(&self.id, self.generation, expected);
        }
    }
}
