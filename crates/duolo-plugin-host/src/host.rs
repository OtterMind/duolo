//! The host at run time (docs/plugin-p0.md, "Plugin host"): one process per program plugin, started when
//! there is something for it to do (an event it listens to, one of its commands) and stopped after
//! [`HostOptions::idle`] without messages. Events wait in a bounded queue per plugin. A program that exits on
//! its own is started again after a growing pause, and turned off after too many crashes.
//!
//! Locks: `state` is held only for bookkeeping, never while starting, stopping or waiting for a plugin. The
//! engine lock is never taken here at all; the [`Desk`] takes it briefly inside each call.
//!
//! Hooks (`hook/run`, see [`crate::hooks`]) and schedules (`schedule/fire`, see [`crate::schedule`]) call the
//! plugins that declare them through the same path as [`Host::run_command`].
//!
//! Third-party JS plugins (`command = "node"` with one script) run as workers of one shared runner process
//! ([`crate::runner`]); everything else, and plugins in development mode, get a process of their own. Node is
//! the user's own when new enough, else downloaded once ([`crate::node`]).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use duolo_core::tools::ToolInfo;
use duolo_core::{t, tf, Paths};
use duolo_plugin_api::protocol::{
    hook, method, ActionStateParams, AgentPromptBefore, CommandRunParams, ErrorCode, EventsSinceParams, ExecuteParams,
    GrantInheritParams, GrantSetParams, GrantsGetParams, InitializeParams, InitializeResult, LegacySecretParams,
    LogLevel, LogParams, NotifyParams, ScheduleFireParams, SecretSetParams, SecretValue, StorageKey, StorageKeys,
    StorageSetParams, StorageValue, TaskCreateBefore, ToolCallParams, UrlOpenParams,
};
use duolo_plugin_api::{Capability, Execution, NativeEntry, TaskEvent, API_VERSION};
use serde::Serialize;
use serde_json::Value;

use crate::crash::{Crashes, Decision};
use crate::desk::Desk;
use crate::gate::authorize;
use crate::hooks::{Budget, Outcome, Reply};
use crate::log::PluginLog;
use crate::node::{Dist, Fetch, HttpFetch};
use crate::process::{describe, Handler, Launch, Process};
use crate::queue::EventQueue;
use crate::registry::{Consent, Origin, Plugin, Registry};
use crate::rpc::{lock, CallError};
use crate::runner::Runner;
use crate::state;
use crate::storage::{Storage, StorageError};
use duolo_plugin_api::protocol::{QuotaEvent, QuotaKind};

/// The command a naming provider answers with a branch name for the request in its first argument.
pub const SUGGEST_BRANCH: &str = "suggest-branch";

/// Longest badge on a toolbar button.
const MAX_BADGE_CHARS: usize = 16;

/// Hook calls in a row that may run out of time before a plugin counts as hung.
const HOOK_TIMEOUTS: u32 = 3;

/// How long a JS plugin waits before looking for Node again when it is missing.
const NODE_RETRY: Duration = Duration::from_secs(10);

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
    /// How often idle programs are stopped, crashed ones started again and the plugin folders looked at. Queued
    /// events don't wait for it: each delivery wakes the pump.
    pub tick: Duration,
    /// Safe mode: built-in plugins only.
    pub safe: bool,
    /// Wake plugins on their schedules. Only the desktop app does; a second host (tests, tools) must not.
    pub schedules: bool,
    /// Time budgets of a hook chain.
    pub hooks: Budget,
    /// A program that reads nothing of what was sent to it for this long is hung: it is stopped and counts
    /// as a crash.
    pub stuck: Duration,
    /// The code of built-in plugins (docs/builtin-plugins.md). Only a built-in plugin with an entry here runs;
    /// the desktop app passes them, and the rest of Duolo never refers to them.
    pub natives: Vec<NativeEntry>,
    /// This program, which runs a built-in plugin that asks for a process of its own when started for it
    /// (`native_program::run_if_asked`). Without it such a plugin runs on a thread like the others.
    pub native_program: Option<PathBuf>,
    /// The manifests of the built-in plugins (`duolo_builtins::manifests`): Duolo doesn't know them itself.
    pub builtins: crate::registry::Builtins,
    /// Warnings of built-in plugins also go to stderr, which the desktop and `duolo serve` keep in `duolo.log`. Not in
    /// a command, whose stderr the user reads.
    pub warnings_to_stderr: bool,
    /// Where plugins' passwords go (`secrets:own`): the system's credential store.
    pub secrets: Arc<dyn crate::secrets::Secrets>,
}

impl Default for HostOptions {
    fn default() -> Self {
        Self {
            idle: Duration::from_secs(5 * 60),
            init_timeout: Duration::from_secs(10),
            call_timeout: Duration::from_secs(30),
            backoff: Duration::from_secs(1),
            tick: Duration::from_secs(1),
            safe: false,
            schedules: true,
            hooks: Budget::default(),
            stuck: Duration::from_secs(30),
            natives: Vec::new(),
            native_program: None,
            builtins: crate::registry::Builtins::default(),
            warnings_to_stderr: true,
            secrets: Arc::new(crate::secrets::Keychain::default()),
        }
    }
}

/// What a plugin said went wrong, already written for the user: shown as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMessage(pub String);

impl std::fmt::Display for PluginMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PluginMessage {}

/// Why the host could not do something for a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// No working plugin with this id, or it is off.
    Unavailable { plugin: String },
    /// It crashed and will be started again in a moment.
    Restarting { plugin: String },
    /// It could not be started or did not answer.
    Failed { plugin: String, detail: String },
    /// A JS plugin, and Node is not there yet (being downloaded, or the download failed).
    NeedsNode { plugin: String },
    /// The plugin asks for something other than what the user was shown (it was updated meanwhile).
    Changed { plugin: String },
    /// No plugin that is on offers task sources (`task_sources`).
    NoTaskSource,
    /// It answered that the call failed (`commandFailed`); `message` is its own, written for the user.
    Refused { plugin: String, message: String },
}

impl HostError {
    pub fn into_user_error(self) -> duolo_core::UserError {
        match self {
            Self::Unavailable { plugin } | Self::Restarting { plugin } => {
                duolo_core::UserError::PluginUnavailable { plugin }
            }
            Self::Failed { plugin, detail } => duolo_core::UserError::PluginFailed { plugin, detail },
            Self::NeedsNode { plugin } => duolo_core::UserError::PluginNeedsNode { plugin },
            Self::Changed { plugin } => duolo_core::UserError::PluginChanged { plugin },
            Self::NoTaskSource => duolo_core::UserError::NoTaskSource,
            Self::Refused { plugin, message } => duolo_core::UserError::PluginFailed { plugin, detail: message },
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
    /// Runs with Node (see [`Host::node`]).
    pub needs_node: bool,
    /// What the user agrees to by enabling it now ([`state::fingerprint`]); the UI passes it back to
    /// [`Host::enable_as_shown`].
    pub fingerprint: Option<String>,
}

/// Node for JS plugins, for the plugins page and the consent dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeInfo {
    /// `ready`, `missing` (would be downloaded), `downloading`, `failed` or `unsupported`.
    pub state: String,
    /// The version Duolo downloads.
    pub version: String,
    /// Bytes to download.
    pub size: u64,
    /// Bytes downloaded so far.
    pub done: u64,
    /// Why the last download failed, in the user's language.
    pub error: Option<String>,
}

/// Where Node stands; kept by the host.
#[derive(Debug, Clone, Default)]
enum NodeState {
    #[default]
    Unknown,
    Ready(PathBuf),
    Missing,
    Downloading {
        done: u64,
    },
    Failed(String),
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
    /// The shared JS runner, while it runs.
    runner: Mutex<Option<Arc<Runner>>>,
    node: Mutex<NodeState>,
    fetch: Arc<dyn Fetch>,
    /// When schedules were last looked at.
    schedules_seen: Mutex<Option<Instant>>,
    /// One reload at a time, so an older read of the disk never replaces a newer one. Not the state lock:
    /// reading the plugin folders happens while holding this one only.
    reloading: Mutex<()>,
    /// Every plugin's process there is, from the moment it is spawned.
    live: Mutex<Vec<Weak<Process>>>,
    /// Raised when events are queued: the pump delivers them now rather than at its next tick.
    queued: Arc<duolo_core::wake::Signal>,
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

#[path = "reported_usage.rs"]
mod reported_usage;
pub use reported_usage::ProviderUsage;

/// What the host keeps for one program plugin.
struct Slot {
    usage: HashMap<String, reported_usage::Reading>,
    queue: EventQueue,
    process: Option<Arc<Process>>,
    generation: u64,
    isolated: bool,
    crashes: Crashes,
    retry_at: Option<Instant>,
    /// A start is under way on the pump.
    starting: bool,
    /// Only one start at a time.
    start_lock: Arc<Mutex<()>>,
    /// Hook calls to the running process that ran out of time in a row.
    hook_timeouts: u32,
    log: Arc<PluginLog>,
}

impl Host {
    /// Loads the plugins and starts the pump thread that delivers events and stops idle programs.
    pub fn start(paths: Paths, desk: Arc<dyn Desk>, options: HostOptions) -> Self {
        Self::start_with(paths, desk, options, Arc::new(HttpFetch))
    }

    /// [`Host::start`], downloading Node through `fetch`.
    pub fn start_with(paths: Paths, desk: Arc<dyn Desk>, options: HostOptions, fetch: Arc<dyn Fetch>) -> Self {
        let registry = load_registry(&paths, &options);
        let inner = Arc::new(Inner {
            paths,
            desk,
            options,
            state: Mutex::new(State { registry, slots: HashMap::new(), next_generation: 1, outside: (None, None) }),
            stopped: AtomicBool::new(false),
            runner: Mutex::new(None),
            node: Mutex::new(NodeState::Unknown),
            fetch,
            schedules_seen: Mutex::new(None),
            reloading: Mutex::new(()),
            live: Mutex::default(),
            queued: Arc::new(duolo_core::wake::Signal::new()),
        });
        let host = Self { inner };
        let stop = host.sync_slots(&mut host.state());
        stop_all_in_background(stop);
        let (weak, queued) = (Arc::downgrade(&host.inner), host.inner.queued.clone());
        duolo_core::keep::running("plugin events", move || pump(weak.clone(), &queued));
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
        let _one_at_a_time = lock(&self.inner.reloading);
        // Reads the disk before taking the state lock, which deliveries, permission checks and the UI need.
        let registry = self.load_registry();
        let stop = {
            let mut state = self.state();
            let changed: Vec<_> = state
                .slots
                .keys()
                .filter(|id| match (state.registry.get(id), registry.get(id)) {
                    (Some(old), Some(new)) => {
                        old.origin != new.origin
                            || old.dir != new.dir
                            || old.manifest != new.manifest
                            || state.registry.granted(old) != registry.granted(new)
                    }
                    _ => true,
                })
                .cloned()
                .collect();
            let mut stop: Vec<_> =
                changed.iter().filter_map(|id| state.slots.remove(id)).filter_map(|s| s.process).collect();
            state.registry = registry;
            stop.extend(self.sync_slots(&mut state));
            stop
        };
        stop_all_in_background(stop);
        self.inner.desk.plugins_changed();
    }

    fn load_registry(&self) -> Registry {
        load_registry(&self.inner.paths, &self.inner.options)
    }

    /// The code of a built-in plugin.
    fn native<'a>(&'a self, plugin: &Plugin) -> Option<&'a NativeEntry> {
        native_of(&self.inner.options, plugin)
    }

    /// A plugin with something to run: a program, or built-in code.
    fn runnable(&self, plugin: &Plugin) -> bool {
        runnable(plugin) || self.native(plugin).is_some()
    }

    /// Makes the slots match the runnable plugins; returns processes to stop (plugins turned off or gone).
    fn sync_slots(&self, state: &mut State) -> Vec<Arc<Process>> {
        let runnable: Vec<(String, BTreeSet<String>)> = state
            .registry
            .active()
            .filter(|p| self.runnable(p))
            .map(|p| {
                let grants = state.registry.granted(p);
                let events = activation_events(p).into_iter().filter(|name| allows_event(name, &grants)).collect();
                (p.id(), events)
            })
            .collect();
        let mut stop = Vec::new();
        let ids: BTreeSet<&String> = runnable.iter().map(|(id, _)| id).collect();
        state.slots.retain(|id, slot| {
            let keep = ids.contains(id);
            if !keep {
                stop.extend(slot.process.take());
            }
            keep
        });
        for (id, events) in runnable {
            let data = self.inner.paths.plugin_data().join(&id);
            state.slots.entry(id).or_insert_with(|| Slot {
                usage: HashMap::new(),
                queue: EventQueue::new(events),
                process: None,
                generation: 0,
                isolated: false,
                crashes: Crashes::default(),
                retry_at: None,
                starting: false,
                start_lock: Arc::new(Mutex::new(())),
                hook_timeouts: 0,
                log: Arc::new(PluginLog::new(&data)),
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
        self.inner.queued.raise();
    }

    /// Poll account sources only while a permitted plugin subscribes to quota events.
    pub fn observes_quota(&self) -> bool {
        self.state().slots.values().any(|slot| QuotaKind::ALL.iter().any(|kind| slot.queue.wants(kind.name())))
    }

    /// Every task's state, as the task list shows it, for plugins watching `task_states` (reminders). Cheap:
    /// only plugins that asked for it get it, and only the latest one waits in a queue.
    pub fn deliver_states(&self, states: &duolo_plugin_api::protocol::TaskStates) {
        for slot in self.state().slots.values_mut() {
            slot.queue.push_states(states);
        }
        self.inner.queued.raise();
    }

    /// A branch name for a new task's request, from the first plugin offering naming (`naming_providers`,
    /// command `suggest-branch`). `None` when there is none, or it failed: the task keeps its own name.
    pub fn suggest_branch(&self, prompt: &str) -> Option<String> {
        let plugin = {
            let state = self.state();
            let found = state
                .registry
                .active()
                .filter(|p| self.runnable(p))
                .find(|p| p.manifest.as_ref().is_some_and(|m| !m.contributes.naming_providers.is_empty()))
                .map(Plugin::id);
            found?
        };
        let params =
            CommandRunParams { command: SUGGEST_BRANCH.into(), task: None, agent: None, args: vec![prompt.into()] };
        let answer = self.run_command(&plugin, params).ok()?;
        answer.as_str().map(str::to_string).filter(|name| !name.is_empty())
    }

    /// Runs a command of the plugin offering task sources (`task_sources`, e.g. GitHub issues; see
    /// `protocol::task_source`). Takes as long as the plugin needs (it may go to the network): never call it
    /// with a lock held.
    pub fn task_source(&self, command: &str, args: Vec<String>) -> Result<Value, HostError> {
        let plugin = {
            let state = self.state();
            let found = state
                .registry
                .active()
                .filter(|p| self.runnable(p))
                .find(|p| p.manifest.as_ref().is_some_and(|m| !m.contributes.task_sources.is_empty()))
                .map(Plugin::id);
            found.ok_or(HostError::NoTaskSource)?
        };
        self.run_command(&plugin, CommandRunParams { command: command.into(), task: None, agent: None, args })
    }

    /// Plugins offering tools to agents (`agent_tools`) that are on and may run.
    pub fn tool_plugins(&self) -> Vec<String> {
        let state = self.state();
        let offering = state.registry.active().filter(|p| self.runnable(p));
        offering
            .filter(|p| p.manifest.as_ref().is_some_and(|m| !m.contributes.agent_tools.is_empty()))
            .map(Plugin::id)
            .collect()
    }

    /// The tools of the plugins that are on, of `plugin` only when given, as agents are shown them.
    pub fn agent_tools(&self, plugin: Option<&str>) -> Vec<ToolInfo> {
        let state = self.state();
        let offering = state.registry.active().filter(|p| self.runnable(p) && plugin.is_none_or(|id| p.id() == id));
        offering
            .flat_map(|p| {
                let tools = p.manifest.as_ref().map(|m| m.contributes.agent_tools.clone()).unwrap_or_default();
                tools.into_iter().map(move |tool| ToolInfo {
                    plugin: p.id(),
                    input_schema: serde_json::to_value(&tool.input_schema).unwrap_or_default(),
                    name: tool.name,
                    description: tool.description,
                })
            })
            .collect()
    }

    /// The active plugins' tools for Duolo Bot.
    pub fn bot_tools(&self) -> Vec<crate::bot_tools::BotTool> {
        crate::bot_tools::list(&self.state().registry)
    }

    /// Runs one of a plugin's `bot_tools` (`botTool/run`) and returns its note. Takes as long as the plugin needs:
    /// never call it with a lock held.
    pub fn run_bot_tool(&self, plugin: &str, tool: &str, params: Value) -> Result<String, HostError> {
        if !self.bot_tools().iter().any(|t| t.plugin == plugin && t.name == tool) {
            return Err(HostError::Unavailable { plugin: plugin.into() });
        }
        let params = duolo_plugin_api::protocol::BotToolRunParams { tool: tool.into(), params };
        let answer = self.call(plugin, method::BOT_TOOL_RUN, serde_json::to_value(params).unwrap_or_default())?;
        Ok(match answer {
            Value::String(note) => note,
            other => other.get("note").and_then(Value::as_str).unwrap_or_default().to_string(),
        })
    }

    /// Hands an agent's tool call to the plugin (`tool/call`); the caller found the task and its grants. Takes
    /// as long as the plugin needs: never call it with a lock held.
    pub fn call_tool(&self, plugin: &str, params: ToolCallParams) -> Result<Value, HostError> {
        if !self.agent_tools(Some(plugin)).iter().any(|tool| tool.name == params.tool) {
            return Err(HostError::Unavailable { plugin: plugin.into() });
        }
        self.call(plugin, method::TOOL_CALL, serde_json::to_value(params).unwrap_or_default())
    }

    /// `plugin` came with Duolo, so its id and its commands' names are Duolo's own words.
    pub fn is_builtin(&self, plugin: &str) -> bool {
        self.state().registry.active().any(|p| p.id() == plugin && p.origin == Origin::Builtin)
    }

    /// A call made by a plugin's own UI (its panels in the desktop app), on its behalf: the same capability check
    /// and the same methods as a program's request. Errors from the desktop app come back as they are, so a
    /// `UserError` still reaches the UI with its code.
    pub fn ui_call(&self, plugin: &str, name: &str, params: Value) -> anyhow::Result<Value> {
        let (origin, granted, actions, levels) = {
            let state = self.state();
            let found = state.registry.active().find(|p| p.id() == plugin).cloned();
            let found = found.ok_or_else(|| duolo_core::UserError::PluginUnavailable { plugin: plugin.into() })?;
            (found.origin, state.registry.granted(&found), action_ids(&found), grant_levels(&found))
        };
        // Its own commands: the panel and the program are one plugin, so no capability is needed.
        if name == method::COMMAND_RUN {
            let params: CommandRunParams = serde_json::from_value(params)?;
            return self.run_command(plugin, params).map_err(|err| match err {
                HostError::Refused { message, .. } => PluginMessage(message).into(),
                other => other.into_user_error().into(),
            });
        }
        if let Err(code) = crate::gate::authorize(name, &params, &granted, origin) {
            self.log(plugin, "warn", &format!("its panel may not call {name} ({code:?})"));
            return Err(ui_refusal(plugin, code, String::new()).into());
        }
        if method::TASK_CALLS.contains(&name) {
            return self.inner.desk.task_call(name, params);
        }
        if name == method::URL_OPEN {
            let p: UrlOpenParams = serde_json::from_value(params)?;
            if !p.url.to_ascii_lowercase().starts_with("https://") {
                return Err(ui_refusal(plugin, ErrorCode::InvalidParams, String::new()).into());
            }
            self.inner.desk.open_url(&p.url).map_err(|detail| ui_refusal(plugin, ErrorCode::CommandFailed, detail))?;
            return Ok(Value::Null);
        }
        let handler = PluginHandler {
            actions,
            levels,
            inner: Arc::downgrade(&self.inner),
            id: plugin.to_string(),
            origin,
            granted,
            generation: 0,
            desk: self.inner.desk.clone(),
            log: Arc::new(PluginLog::new(&self.inner.paths.plugin_data().join(plugin))),
            warnings_to_stderr: origin == Origin::Builtin && self.inner.options.warnings_to_stderr,
            storage: Storage::new(self.inner.paths.plugin_data().join(plugin)),
        };
        handler.dispatch(name, params).map_err(|(code, detail)| {
            self.log(plugin, "warn", &format!("its panel's {name}: {detail} ({code:?})"));
            ui_refusal(plugin, code, detail).into()
        })
    }

    pub fn deliver_quota(&self, events: &[QuotaEvent]) {
        if events.is_empty() {
            return;
        }
        for slot in self.state().slots.values_mut() {
            for event in events {
                slot.queue.push_quota(event);
            }
        }
        self.inner.queued.raise();
    }

    /// Update already active programs; a cold start receives the current locale in initialize.
    pub fn locale_changed(&self, locale: &str) {
        let state = self.state();
        for process in state.slots.values().filter_map(|slot| slot.process.as_ref()) {
            process.notify(method::LOCALE_CHANGED, serde_json::json!({ "locale": locale }));
        }
        drop(state);
        self.inner.desk.plugins_changed();
    }

    /// Runs one of a plugin's commands (⌘K, a toolbar button, `duolo <plugin> <command>`), starting the
    /// program if needed. Blocks until the plugin answers; call it off the UI thread.
    pub fn run_command(&self, plugin: &str, params: CommandRunParams) -> Result<Value, HostError> {
        self.call(plugin, method::COMMAND_RUN, serde_json::to_value(params).unwrap_or_default())
    }

    /// Calls a plugin, starting it if needed. A plugin that does not answer in time is stopped and counted
    /// as a crash, unless it was busy answering other calls ([`Process::hung`]). Step 5's hooks and schedules
    /// go through here too.
    pub fn call(&self, plugin: &str, method: &str, params: Value) -> Result<Value, HostError> {
        let process = self.ensure_running(plugin)?;
        match process.call(method, params, self.inner.options.call_timeout) {
            Ok(value) => Ok(value),
            Err(CallError::Rejected(e)) if e.data_code.as_deref() == Some("commandFailed") => {
                Err(HostError::Refused { plugin: plugin.into(), message: e.message })
            }
            Err(err) => {
                let detail = describe(&err);
                if err == CallError::TimedOut && !process.hung(self.inner.options.call_timeout) {
                    // Waited behind its other calls, or is a job that takes longer: busy, not hung.
                    self.log(plugin, "warn", &format!("{method}: {detail} (busy, not hung)"));
                } else if err == CallError::TimedOut {
                    self.log(plugin, "error", &format!("{method}: {detail}; stopping it"));
                    let generation = self
                        .state()
                        .slots
                        .get(plugin)
                        .filter(|s| s.process.as_ref().is_some_and(|p| Arc::ptr_eq(p, &process)))
                        .map(|s| s.generation);
                    if let Some(generation) = generation {
                        self.inner.crashed(plugin, generation);
                        thread::spawn({
                            let process = process.clone();
                            move || process.stop()
                        });
                    }
                }
                Err(HostError::Failed { plugin: plugin.into(), detail })
            }
        }
    }

    /// The running process of a plugin, started (and initialized) if it is not running.
    fn ensure_running(&self, id: &str) -> Result<Arc<Process>, HostError> {
        let unavailable = || HostError::Unavailable { plugin: id.into() };
        if self.inner.stopped.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        let start_lock = {
            let state = self.state();
            let slot = state.slots.get(id).ok_or_else(unavailable)?;
            if let Some(process) = slot.process.as_ref().filter(|p| p.alive()) {
                // Under the lock the pump checks idleness with, so it can't stop what we are about to use.
                process.touch();
                return Ok(process.clone());
            }
            if slot.retry_at.is_some_and(|at| at > Instant::now()) {
                return Err(HostError::Restarting { plugin: id.into() });
            }
            slot.start_lock.clone()
        };
        let _one_at_a_time = lock(&start_lock);
        let (start, init, origin, granted, log, generation, actions, levels) = {
            let mut state = self.state();
            let plugin = state.registry.get(id).filter(|p| self.runnable(p)).cloned().ok_or_else(unavailable)?;
            let granted = state.registry.granted(&plugin);
            let generation = state.next_generation;
            state.next_generation += 1;
            let slot = state.slots.get_mut(id).ok_or_else(unavailable)?;
            if let Some(process) = slot.process.as_ref().filter(|p| p.alive()) {
                return Ok(process.clone());
            }
            if !Arc::ptr_eq(&start_lock, &slot.start_lock) || self.inner.stopped.load(Ordering::SeqCst) {
                return Err(unavailable());
            }
            if slot.retry_at.is_some_and(|at| at > Instant::now()) {
                return Err(HostError::Restarting { plugin: id.into() });
            }
            slot.generation = generation;
            let data = self.inner.paths.plugin_data().join(id);
            let init = InitializeParams {
                api: API_VERSION,
                duolo: duolo_core::build().into(),
                plugin: id.into(),
                locale: self.inner.desk.locale(),
                capabilities: granted.clone(),
                data_dir: data.display().to_string(),
            };
            let start = match self.native(&plugin) {
                Some(entry) => match &self.inner.options.native_program {
                    Some(program) if entry.own_process => Start::NativeProgram(Launch {
                        program: program.clone(),
                        args: crate::native_program::args(id),
                        env: plugin_env(id, &data),
                        dir: data,
                    }),
                    _ => Start::Native(entry.make.clone()),
                },
                None => {
                    let launch = launch_of(&plugin, &data).ok_or_else(unavailable)?;
                    let alone = runs_alone(plugin.origin, slot.isolated, &granted);
                    let shared = shared_script(&launch).filter(|_| !alone).map(str::to_owned);
                    Start::Program { launch, shared }
                }
            };
            let (actions, levels) = (action_ids(&plugin), grant_levels(&plugin));
            (start, init, plugin.origin, granted, slot.log.clone(), generation, actions, levels)
        };
        let mut start = start;
        if let Start::Program { launch, .. } = &mut start {
            if is_node(&launch.program) {
                match self.node_path() {
                    Some(node) => launch.program = node,
                    None => {
                        // A failed download waits for an explicit retry from the plugins page.
                        if self.node().state == "missing" {
                            self.install_node();
                        }
                        // Don't look for Node again on every tick while events wait.
                        if let Some(slot) = self.state().slots.get_mut(id) {
                            slot.retry_at = Some(Instant::now() + NODE_RETRY);
                        }
                        return Err(HostError::NeedsNode { plugin: id.into() });
                    }
                }
            }
        }
        let handler = Arc::new(PluginHandler {
            actions,
            levels,
            inner: Arc::downgrade(&self.inner),
            id: id.to_string(),
            origin,
            granted,
            generation,
            desk: self.inner.desk.clone(),
            log: log.clone(),
            warnings_to_stderr: origin == Origin::Builtin && self.inner.options.warnings_to_stderr,
            storage: Storage::new(self.inner.paths.plugin_data().join(id)),
        });
        let failed = |detail: String| HostError::Failed { plugin: id.into(), detail };
        let what = start.describe();
        let mut live = lock(&self.inner.live);
        // Checked under the lock `shutdown` takes after setting it: nothing starts that it doesn't see.
        if self.inner.stopped.load(Ordering::SeqCst) {
            return Err(unavailable());
        }
        let spawned = match &start {
            Start::Native(make) => Process::spawn_native(id, make, handler),
            Start::NativeProgram(launch) => Process::spawn_native_program(id, launch, handler),
            Start::Program { launch, shared: Some(script) } => {
                let main = launch.dir.join(script);
                let load = |handler| {
                    self.runner(&launch.program)
                        .and_then(|runner| Process::spawn_shared(id, &runner, &main, &launch.env, handler))
                };
                // The runner may have stopped (its last plugin went idle) between getting it and loading into
                // it: that is not this plugin's crash, so try once more with a fresh runner.
                load(handler.clone()).or_else(|_| load(handler))
            }
            Start::Program { launch, shared: None } => Process::spawn(id, launch, handler),
        };
        live.retain(|p| p.strong_count() > 0);
        live.extend(spawned.as_ref().ok().map(Arc::downgrade));
        drop(live);
        let process = spawned.map_err(|e| {
            log.write("error", &format!("cannot start {what}: {e}"));
            self.inner.crashed(id, generation);
            failed(e.to_string())
        })?;
        let params = serde_json::to_value(&init).unwrap_or_default();
        let answer = process.call(method::INITIALIZE, params, self.inner.options.init_timeout);
        let result: InitializeResult = match answer.map(serde_json::from_value) {
            Ok(Ok(result)) => result,
            Ok(Err(e)) => {
                return Err(self.failed_start(id, generation, &process, &log, format!("bad initialize answer: {e}")))
            }
            Err(e) => return Err(self.failed_start(id, generation, &process, &log, describe(&e))),
        };
        process.notify(method::INITIALIZED, Value::Null);
        log.write("info", &format!("started {what} (generation {generation})"));
        let mut state = self.state();
        let slot = state
            .slots
            .get_mut(id)
            .filter(|s| s.generation == generation && !self.inner.stopped.load(Ordering::SeqCst))
            .ok_or_else(unavailable)?;
        let locale = self.inner.desk.locale();
        if locale != init.locale {
            process.notify(method::LOCALE_CHANGED, serde_json::json!({ "locale": locale }));
        }
        slot.queue.want(result.events.into_iter().filter(|name| allows_event(name, &init.capabilities)));
        slot.process = Some(process.clone());
        slot.retry_at = None;
        Ok(process)
    }

    fn failed_start(
        &self,
        id: &str,
        generation: u64,
        process: &Arc<Process>,
        log: &PluginLog,
        detail: String,
    ) -> HostError {
        log.write("error", &format!("initialize failed: {detail}"));
        self.inner.crashed(id, generation);
        let process = process.clone();
        thread::spawn(move || process.stop());
        HostError::Failed { plugin: id.into(), detail }
    }

    /// Turns a plugin on. For a plugin that runs code this records the user's agreement to what it asks for
    /// now (its capabilities and execution); the consent dialog must have been shown first.
    pub fn enable(&self, id: &str) -> Result<(), HostError> {
        self.enable_as_shown(id, None)
    }

    /// [`Host::enable`] for what the user was shown: `fingerprint` is [`PluginInfo::fingerprint`] as the
    /// consent dialog (or the switch) had it. If the plugin changed since, nothing is granted and the UI asks
    /// again, so the user never agrees to capabilities they did not see.
    pub fn enable_as_shown(&self, id: &str, fingerprint: Option<&str>) -> Result<(), HostError> {
        let manifest = {
            let state = self.state();
            state.registry.get(id).and_then(|p| p.manifest.clone())
        }
        .ok_or_else(|| HostError::Unavailable { plugin: id.into() })?;
        if fingerprint.is_some_and(|shown| shown != state::fingerprint(&manifest)) {
            return Err(HostError::Changed { plugin: id.into() });
        }
        let saved = state::agree(&self.inner.paths.plugin_state_file(), &manifest);
        saved.map_err(|e| HostError::Failed { plugin: id.into(), detail: format!("{e:#}") })?;
        self.reload();
        if let Some(slot) = self.state().slots.get_mut(id) {
            slot.crashes.clear();
            slot.retry_at = None;
        }
        if needs_node(&manifest) && self.node_path().is_none() {
            self.install_node();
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

    pub fn widgets(&self) -> Vec<crate::widgets::WidgetInfo> {
        crate::widgets::widgets(&self.state().registry)
    }

    pub fn native_accounts(&self) -> crate::registry::NativeAccounts {
        self.state().registry.native_accounts()
    }

    /// Which plugin draws each view compiled into the desktop app.
    pub fn views(&self) -> Vec<crate::actions::ViewInfo> {
        crate::actions::views(&self.state().registry)
    }

    /// Native contributions (issues as tasks, branch names) and the plugin offering each now.
    pub fn natives(&self) -> Vec<crate::actions::NativeInfo> {
        crate::actions::natives(&self.state().registry)
    }

    /// What the active plugins put in the interface outside the task toolbar (`entries`): project menu items,
    /// sidebar buttons.
    pub fn entries(&self) -> Vec<crate::actions::EntryInfo> {
        crate::actions::entries(&self.state().registry)
    }

    /// Toolbar buttons and "More" menu items of the active plugins.
    pub fn task_actions(&self) -> Vec<crate::actions::TaskActionInfo> {
        crate::actions::task_actions(&self.state().registry)
    }

    /// The last `n` lines of a plugin's log.
    pub fn log_tail(&self, id: &str, n: usize) -> Vec<String> {
        PluginLog::for_id(&self.inner.paths.plugin_data(), id).map_or_else(Vec::new, |log| log.tail(n))
    }

    fn log(&self, id: &str, level: &str, message: &str) {
        PluginLog::new(&self.inner.paths.plugin_data().join(id)).write(level, message);
    }

    /// Stops every program and the pump. Takes a few seconds at most; call it when quitting.
    pub fn shutdown(&self) {
        self.inner.stopped.store(true, Ordering::SeqCst);
        self.inner.queued.raise();
        // Also the ones still starting, which no slot has yet: a program that hangs then would outlive Duolo.
        let processes: Vec<Arc<Process>> = lock(&self.inner.live).drain(..).filter_map(|p| p.upgrade()).collect();
        self.state().slots.values_mut().for_each(|s| s.process = None);
        let stops: Vec<_> = processes.into_iter().map(|p| thread::spawn(move || p.stop())).collect();
        for stop in stops {
            let _ = stop.join();
        }
        if let Some(runner) = lock(&self.inner.runner).take() {
            runner.stop();
        }
    }

    /// One round of the pump: deliver queued events, start programs that have work, stop idle ones, and
    /// restart development plugins whose manifest changed.
    fn tick(&self, watch: &mut crate::dev::Watch) {
        let now = Instant::now();
        let outside = (modified(&self.inner.paths.plugin_state_file()), modified(&self.inner.paths.plugins()));
        let seen = std::mem::replace(&mut self.state().outside, outside);
        if seen != outside {
            self.reload();
        }
        if !self.safe_mode() {
            let dirs = self.state().registry.state().dev.clone();
            let changed = watch.changed(&dirs, now);
            if !changed.is_empty() {
                self.restart_changed(&changed);
            }
        }
        if self.inner.options.schedules {
            self.check_schedules();
        }
        let mut send = Vec::new();
        let mut stop = Vec::new();
        let mut start = Vec::new();
        let mut hung = Vec::new();
        {
            let mut state = self.state();
            for (id, slot) in state.slots.iter_mut() {
                match slot.process.clone().filter(|p| p.alive()) {
                    Some(process) if process.stuck_for() >= self.inner.options.stuck => {
                        hung.push((id.clone(), slot.generation, process));
                    }
                    // One batch at a time, and only once the last one was read: events wait in the bounded
                    // queue (which drops the oldest), never in the pipe, so a slow plugin costs fixed memory.
                    Some(process) if !slot.queue.is_empty() => {
                        if process.backlog() == 0 {
                            if let Some(batch) = slot.queue.take() {
                                send.push((process, batch));
                            }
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
        for (id, generation, process) in hung {
            self.log(&id, "error", "stopped reading its input; stopping it");
            self.inner.crashed(&id, generation);
            stop.push(process);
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

    /// Invalidate programs from edited folders, then rediscover data, translations and manifests.
    fn restart_changed(&self, folders: &BTreeSet<PathBuf>) {
        let stop = {
            let mut state = self.state();
            let changed: Vec<_> = state
                .registry
                .iter()
                .filter(|p| p.origin == Origin::Dev && p.dir.as_ref().is_some_and(|d| folders.contains(d)))
                .map(Plugin::id)
                .collect();
            changed.iter().filter_map(|id| state.slots.remove(id)).filter_map(|s| s.process).collect()
        };
        stop_all_in_background(stop);
        self.reload();
    }
}

/// Hooks, schedules, the shared runner and Node.
impl Host {
    /// Runs `payload` through the plugins that declare `hook` and were granted its capability
    /// ([`hook::capability`]), in load order. A high-risk one (`hooks:prompt`) only counts for plugins in
    /// development, like `agent:send`.
    /// Returns at once when there are none. Blocks for at most the chain's budget; never call it while
    /// holding the engine lock.
    pub fn run_hook(&self, hook_name: &str, payload: Value) -> Outcome {
        let plugins: Vec<String> = {
            let state = self.state();
            state
                .registry
                .active()
                .filter(|p| self.runnable(p) && state.slots.contains_key(&p.id()))
                .filter(|p| {
                    p.manifest.as_ref().is_some_and(|m| m.contributes.hooks.iter().any(|h| h.hook == hook_name))
                })
                .filter(|p| {
                    let needed = hook::capability(hook_name);
                    state.registry.granted(p).contains(&needed)
                        && (!needed.high_risk() || crate::gate::may_take_high_risk(p.origin))
                })
                .map(|p| p.id())
                .collect()
        };
        if plugins.is_empty() {
            return Outcome { payload, changed_by: Vec::new() };
        }
        let outcome = crate::hooks::chain(
            hook_name,
            &plugins,
            payload,
            self.inner.options.hooks,
            |plugin, params, timeout| self.call_within(plugin, method::HOOK_RUN, params, timeout),
            |plugin, why| self.log(plugin, "warn", &format!("{hook_name}: {}", why.describe())),
        );
        for plugin in &outcome.changed_by {
            self.log(plugin, "info", &format!("{hook_name}: changed it"));
        }
        outcome
    }

    /// `task.create.before`: what a new task will be created with.
    pub fn task_create_before(&self, new: TaskCreateBefore) -> TaskCreateBefore {
        let payload = serde_json::to_value(&new).unwrap_or_default();
        let outcome = self.run_hook(hook::TASK_CREATE_BEFORE, payload);
        serde_json::from_value(outcome.payload).unwrap_or(new)
    }

    /// `agent.prompt.before`: what will be sent to an agent.
    pub fn agent_prompt_before(&self, message: AgentPromptBefore) -> (AgentPromptBefore, Vec<String>) {
        let payload = serde_json::to_value(&message).unwrap_or_default();
        let outcome = self.run_hook(hook::AGENT_PROMPT_BEFORE, payload);
        (serde_json::from_value(outcome.payload).unwrap_or(message), outcome.changed_by)
    }

    /// Calls a plugin and gives up after `timeout`, including the time to start it. A late answer is not a crash:
    /// the start (or the call) goes on in the background and the plugin is warm next time.
    fn call_within(&self, plugin: &str, name: &str, params: Value, timeout: Duration) -> Reply {
        let (tx, rx) = std::sync::mpsc::channel();
        let (host, plugin_id, name) = (self.clone(), plugin.to_string(), name.to_string());
        let deadline = Instant::now() + timeout;
        thread::spawn(move || {
            let result = host.ensure_running(&plugin_id).and_then(|process| {
                let timeout = deadline.saturating_duration_since(Instant::now());
                if timeout.is_zero() {
                    return Err(HostError::Failed {
                        plugin: plugin_id.clone(),
                        detail: describe(&CallError::TimedOut),
                    });
                }
                let result = process.call(&name, params, timeout);
                host.count_timeouts(&plugin_id, &process, result.as_ref().err() == Some(&CallError::TimedOut));
                result.map_err(|e| HostError::Failed { plugin: plugin_id.clone(), detail: describe(&e) })
            });
            let _ = tx.send(result);
        });
        match rx.recv_timeout(timeout) {
            Ok(Ok(value)) => Reply::Answer(value),
            Ok(Err(HostError::Failed { detail, .. })) if detail == describe(&CallError::TimedOut) => Reply::TimedOut,
            Ok(Err(err)) => Reply::Failed(format!("{err:?}")),
            Err(_) => Reply::TimedOut,
        }
    }

    /// Keeps count of a running plugin's hook calls that ran out of time in a row. A slow answer now and then
    /// only skips that plugin for the call; [`HOOK_TIMEOUTS`] in a row means it is hung (stuck in a loop), so
    /// it is stopped and the time counts as a crash, instead of costing every message its full budget.
    fn count_timeouts(&self, id: &str, process: &Arc<Process>, timed_out: bool) {
        let hung = {
            let mut state = self.state();
            let Some(slot) =
                state.slots.get_mut(id).filter(|s| s.process.as_ref().is_some_and(|p| Arc::ptr_eq(p, process)))
            else {
                return;
            };
            slot.hook_timeouts = if timed_out { slot.hook_timeouts + 1 } else { 0 };
            (slot.hook_timeouts >= HOOK_TIMEOUTS).then_some(slot.generation)
        };
        if let Some(generation) = hung {
            self.log(id, "error", &format!("{HOOK_TIMEOUTS} hook calls in a row ran out of time; stopping it"));
            self.inner.crashed(id, generation);
            let process = process.clone();
            thread::spawn(move || process.stop());
        }
    }

    /// Wakes plugins whose schedules are due. Looks once a second at most.
    fn check_schedules(&self) {
        {
            let mut seen = lock(&self.inner.schedules_seen);
            if seen.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
                return;
            }
            *seen = Some(Instant::now());
        }
        let scheduled: Vec<(String, Vec<(String, String)>)> = {
            let state = self.state();
            state
                .registry
                .active()
                .filter(|p| self.runnable(p) && state.slots.contains_key(&p.id()))
                .filter(|p| state.registry.granted(p).contains(&Capability::Schedule))
                .filter_map(|p| {
                    let m = p.manifest.as_ref()?;
                    let list: Vec<(String, String)> =
                        m.contributes.schedules.iter().map(|s| (s.id.clone(), s.cron.clone())).collect();
                    (!list.is_empty()).then(|| (p.id(), list))
                })
                .collect()
        };
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        for (plugin, schedules) in scheduled {
            let data = self.inner.paths.plugin_data().join(&plugin);
            let mut book = crate::schedule::Book::load(&data);
            let (wakes, changed) = crate::schedule::check(&mut book, &schedules, now, &chrono::Local);
            if changed {
                if let Err(err) = book.save() {
                    // Without the record the same time would fire again; wait until it can be written.
                    self.log(&plugin, "error", &format!("cannot save schedules: {err:#}"));
                    continue;
                }
            }
            for wake in wakes {
                let host = self.clone();
                let plugin = plugin.clone();
                thread::spawn(move || {
                    let params = ScheduleFireParams { schedule: wake.schedule.clone(), run: wake.run };
                    host.log(&plugin, "info", &format!("schedule {} (run {})", wake.schedule, wake.run));
                    if let Err(err) =
                        host.call(&plugin, method::SCHEDULE_FIRE, serde_json::to_value(params).unwrap_or_default())
                    {
                        host.log(&plugin, "warn", &format!("schedule {}: {err:?}", wake.schedule));
                    }
                });
            }
        }
    }

    /// The shared runner, started if it is not running.
    fn runner(&self, node: &std::path::Path) -> std::io::Result<Arc<Runner>> {
        let mut current = lock(&self.inner.runner);
        if let Some(runner) = current.as_ref().filter(|r| r.alive()) {
            return Ok(runner.clone());
        }
        let script = crate::runner::install_script(&self.inner.paths.runtime().join("runner"))?;
        let log = PluginLog::new(&self.inner.paths.plugin_data().join("_runner"));
        let runner = Runner::spawn(node, &script, move |line| log.write("stderr", line))?;
        *current = Some(runner.clone());
        Ok(runner)
    }

    /// Plugins running in the shared runner right now.
    pub fn runner_plugins(&self) -> Vec<String> {
        lock(&self.inner.runner).as_ref().filter(|r| r.alive()).map(|r| r.plugins()).unwrap_or_default()
    }

    /// Node to run JS plugins with, when there is one.
    fn node_path(&self) -> Option<PathBuf> {
        if let NodeState::Ready(path) = &*lock(&self.inner.node) {
            if path.is_file() {
                return Some(path.clone());
            }
        }
        let found = crate::node::find(&self.inner.paths.runtime());
        let mut node = lock(&self.inner.node);
        match (&found, &*node) {
            (Some(path), _) => *node = NodeState::Ready(path.clone()),
            (None, NodeState::Downloading { .. } | NodeState::Failed(_)) => {}
            (None, _) => *node = NodeState::Missing,
        }
        found
    }

    /// Where Node stands, for the plugins page and the consent dialog.
    pub fn node(&self) -> NodeInfo {
        if matches!(*lock(&self.inner.node), NodeState::Unknown) {
            self.node_path();
        }
        node_info(&lock(&self.inner.node))
    }

    /// Downloads Node in the background unless it is there or on its way. Progress goes to
    /// [`Desk::node_progress`].
    pub fn install_node(&self) {
        let Some(dist) = Dist::current() else {
            *lock(&self.inner.node) = NodeState::Failed(crate::node::InstallError::Unsupported.message());
            self.inner.desk.node_progress(&self.node());
            return;
        };
        {
            let mut node = lock(&self.inner.node);
            if matches!(*node, NodeState::Ready(_) | NodeState::Downloading { .. }) {
                return;
            }
            *node = NodeState::Downloading { done: 0 };
        }
        self.inner.desk.node_progress(&self.node());
        let host = self.clone();
        thread::spawn(move || {
            let runtime = host.inner.paths.runtime();
            let mut reported = 0u64;
            let mut progress = |done: u64, total: u64| {
                *lock(&host.inner.node) = NodeState::Downloading { done };
                // About every 1%.
                if done.saturating_sub(reported) >= (total / 100).max(1) {
                    reported = done;
                    host.inner.desk.node_progress(&node_info(&lock(&host.inner.node)));
                }
            };
            let result = crate::node::install(&runtime, &dist, &dist.url(), host.inner.fetch.as_ref(), &mut progress);
            *lock(&host.inner.node) = match result {
                Ok(path) => NodeState::Ready(path),
                Err(err) => NodeState::Failed(err.message()),
            };
            host.inner.desk.node_progress(&host.node());
        });
    }
}

/// The program is plain `node` (or `node.exe`), to be replaced by the Node Duolo found or downloaded. A full
/// path to some Node is used as written.
fn is_node(program: &std::path::Path) -> bool {
    program.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("node")) && program.components().count() == 1
}

/// The manifest's program is Node, on this system.
pub fn needs_node(manifest: &duolo_plugin_api::Manifest) -> bool {
    let Some(main) = &manifest.main else { return false };
    let replacement = if cfg!(windows) {
        main.windows.as_ref()
    } else if cfg!(target_os = "macos") {
        main.macos.as_ref()
    } else {
        main.linux.as_ref()
    };
    is_node(std::path::Path::new(replacement.map_or(&main.command, |r| &r.command)))
}

/// The script of a plugin that can run in the shared runner: `node <one .js/.mjs/.cjs file>` and nothing else.
/// A JS plugin that may not share the runner: plugins in development (restarted on every edit), plugins that
/// crashed it before, and plugins holding a high-risk capability, because the shared runner is not a security
/// boundary (a worker can read and write the process's pipes).
fn runs_alone(origin: Origin, isolated: bool, granted: &[Capability]) -> bool {
    origin == Origin::Dev || isolated || granted.iter().any(Capability::high_risk)
}

fn shared_script(launch: &Launch) -> Option<&str> {
    if !is_node(&launch.program) {
        return None;
    }
    match launch.args.as_slice() {
        [script] if [".js", ".mjs", ".cjs"].iter().any(|ext| script.ends_with(ext)) && !script.starts_with('-') => {
            Some(script)
        }
        _ => None,
    }
}

fn node_info(state: &NodeState) -> NodeInfo {
    let dist = Dist::current();
    let (name, done, error) = match state {
        NodeState::Ready(_) => ("ready", 0, None),
        NodeState::Unknown | NodeState::Missing if dist.is_none() => ("unsupported", 0, None),
        NodeState::Unknown | NodeState::Missing => ("missing", 0, None),
        NodeState::Downloading { done } => ("downloading", *done, None),
        NodeState::Failed(error) => ("failed", 0, Some(error.clone())),
    };
    NodeInfo { state: name.into(), version: crate::node::VERSION.into(), size: dist.map_or(0, |d| d.size), done, error }
}

fn stop_all_in_background(processes: Vec<Arc<Process>>) {
    for process in processes {
        thread::spawn(move || process.stop());
    }
}

/// Runs [`Host::tick`] until the host is shut down or dropped: every [`HostOptions::tick`], and as soon as events are
/// `queued`.
fn pump(weak: Weak<Inner>, queued: &duolo_core::wake::Signal) {
    let mut watch = crate::dev::Watch::default();
    loop {
        let Some(inner) = weak.upgrade() else { return };
        if inner.stopped.load(Ordering::SeqCst) {
            return;
        }
        let tick = inner.options.tick;
        Host { inner }.tick(&mut watch);
        queued.wait(tick);
    }
}

impl Inner {
    /// Counts a crash: start again after a pause, or turn the plugin off and tell the user.
    fn crashed(&self, id: &str, generation: u64) {
        let decision = {
            let mut state = lock(&self.state);
            let Some(slot) = state.slots.get_mut(id).filter(|s| s.generation == generation) else { return };
            slot.generation = 0;
            slot.process = None;
            let decision = slot.crashes.record(Instant::now(), self.options.backoff);
            if let Decision::Retry(pause) = decision {
                slot.retry_at = Some(Instant::now() + pause);
                slot.log.write("warn", &format!("crashed; starting again in {} s", pause.as_secs_f32()));
            }
            decision
        };
        // Duolo's own plugins only: what another does wrong, or is called, is nothing to send.
        if lock(&self.state).registry.get(id).is_some_and(|p| p.origin == Origin::Builtin) {
            duolo_core::errors::failure(&format!("plugin.{id}"), "internal", Some("crashed"));
        }
        if decision == Decision::Disable {
            let name = {
                let state = lock(&self.state);
                state.registry.get(id).and_then(|p| p.manifest.as_ref().map(|m| m.name.clone())).unwrap_or(id.into())
            };
            PluginLog::new(&self.paths.plugin_data().join(id)).write("error", "crashed too often; turned off");
            let _ = state::set_enabled(&self.paths.plugin_state_file(), id, false);
            {
                let _one_at_a_time = lock(&self.reloading);
                let registry = load_registry(&self.paths, &self.options);
                let mut state = lock(&self.state);
                state.registry = registry;
                state.slots.remove(id);
            }
            self.desk.plugins_changed();
            self.desk.notify(&t("plugin.crashedTitle"), &tf("plugin.crashedBody", &[("plugin", &name)]), None);
        }
    }

    /// A process ended. Unexpected ends of the current process count as crashes.
    fn exited(&self, id: &str, generation: u64, expected: bool) {
        if !expected && !self.stopped.load(Ordering::SeqCst) {
            self.crashed(id, generation);
        } else if let Some(slot) = lock(&self.state).slots.get_mut(id).filter(|s| s.generation == generation) {
            slot.process = None;
        }
    }
}

/// How a plugin is started.
enum Start {
    /// Built-in code.
    Native(duolo_plugin_api::NativeFactory),
    /// Built-in code in a process of its own.
    NativeProgram(Launch),
    /// A program, alone or (`shared`: its script) in the shared JS runner.
    Program { launch: Launch, shared: Option<String> },
}

impl Start {
    /// For the log.
    fn describe(&self) -> String {
        match self {
            Self::Native(_) => "built-in code".into(),
            Self::NativeProgram(_) => "built-in code in its own process".into(),
            Self::Program { launch, .. } => launch.program.display().to_string(),
        }
    }
}

fn load_registry(paths: &Paths, options: &HostOptions) -> Registry {
    Registry::for_mode(paths, options.safe, &options.builtins)
        .with_builtins(options.natives.iter().filter_map(|n| n.manifest))
}

/// The code of a built-in plugin, when the host was given it.
fn native_of<'a>(options: &'a HostOptions, plugin: &Plugin) -> Option<&'a NativeEntry> {
    let id = plugin.manifest.as_ref().filter(|_| plugin.origin == Origin::Builtin)?.id.as_str();
    options.natives.iter().find(|n| n.id == id)
}

/// A plugin with a program to run.
fn runnable(plugin: &Plugin) -> bool {
    plugin.dir.is_some()
        && plugin.manifest.as_ref().is_some_and(|m| m.execution == Execution::Program && m.main.is_some())
}

fn allows_event(name: &str, grants: &[Capability]) -> bool {
    let needed = if QuotaKind::ALL.iter().any(|kind| kind.name() == name) {
        Capability::UsageRead
    } else {
        Capability::TaskRead
    };
    grants.contains(&needed)
}

/// The event types named in the manifest's `activation` (`event:status` → `status`).
fn activation_events(plugin: &Plugin) -> BTreeSet<String> {
    let Some(manifest) = &plugin.manifest else { return BTreeSet::new() };
    manifest.activation.iter().filter_map(|a| a.strip_prefix("event:")).map(str::to_string).collect()
}

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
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
        env: plugin_env(&manifest.id, data),
    })
}

fn plugin_env(id: &str, data: &std::path::Path) -> Vec<(String, String)> {
    vec![
        ("DUOLO_PLUGIN_ID".into(), id.into()),
        ("DUOLO_PLUGIN_DATA".into(), data.display().to_string()),
        ("DUOLO_PLUGIN_API".into(), format!("{}.{}", API_VERSION.0, API_VERSION.1)),
    ]
}

fn info(registry: &Registry, plugin: &Plugin, slot: Option<&Slot>, now: Instant) -> PluginInfo {
    let manifest = plugin.manifest.as_ref();
    let names = |caps: &[Capability]| caps.iter().map(Capability::name).collect::<Vec<_>>();
    PluginInfo {
        id: plugin.id(),
        name: manifest.map_or_else(|| plugin.id(), |m| plugin.text(&m.name)),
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
        fingerprint: manifest.map(state::fingerprint),
        commands: manifest
            .map(|m| {
                m.contributes
                    .commands
                    .iter()
                    .map(|c| CommandInfo { id: c.id.clone(), title: plugin.text(&c.title) })
                    .collect()
            })
            .unwrap_or_default(),
        needs_node: manifest.is_some_and(needs_node),
    }
}

/// Answers what one plugin sends.
/// Ids of a plugin's task toolbar buttons and "More" menu items, in either form (`entries` or the older points).
fn action_ids(plugin: &Plugin) -> Vec<String> {
    let Some(m) = &plugin.manifest else { return Vec::new() };
    // Asked on every call from a window: the ids only, not every entry rebuilt.
    let c = &m.contributes;
    let older = c.task_actions.iter().chain(&c.task_menu).map(|a| &a.id);
    older.chain(c.entries.iter().filter(|e| e.on_task()).map(|e| &e.id)).cloned().collect()
}

/// The grant levels a plugin's manifest declares (`grants`).
fn grant_levels(plugin: &Plugin) -> Vec<String> {
    let Some(m) = &plugin.manifest else { return Vec::new() };
    m.contributes.grants.iter().flat_map(|g| g.levels.iter().cloned()).collect()
}

/// Why a panel's call failed, in the user's language: a failed command says why itself; a refusal is
/// told by its code (the details go to the plugin's log).
fn ui_refusal(plugin: &str, code: ErrorCode, detail: String) -> duolo_core::UserError {
    let detail = match code {
        ErrorCode::CommandFailed if !detail.is_empty() => detail,
        _ => {
            let name = serde_json::to_value(code).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
            tf(&format!("error.pluginRpc.{name}"), &[("code", &name)])
        }
    };
    duolo_core::UserError::PluginFailed { plugin: plugin.into(), detail }
}

struct PluginHandler {
    inner: Weak<Inner>,
    id: String,
    origin: Origin,
    granted: Vec<Capability>,
    generation: u64,
    desk: Arc<dyn Desk>,
    log: Arc<PluginLog>,
    /// A built-in plugin's, where `HostOptions` has them there.
    warnings_to_stderr: bool,
    storage: Storage,
    /// Ids of its task actions and menu items, the only buttons whose state it may set.
    actions: Vec<String>,
    /// The grant levels its manifest declares, the only ones it may set.
    levels: Vec<String>,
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

/// An error from the desktop app or the credential store, as the plugin sees it.
fn failed(err: anyhow::Error) -> (ErrorCode, String) {
    (ErrorCode::CommandFailed, duolo_core::error::describe(&err))
}

fn check_resource(resource: &str) -> Result<(), (ErrorCode, String)> {
    if resource.is_empty() || resource.len() > 200 {
        return Err((ErrorCode::InvalidParams, "resource ids are 1 to 200 bytes".into()));
    }
    Ok(())
}

fn check_secret_key(key: &str) -> Result<(), (ErrorCode, String)> {
    if key.is_empty() || key.len() > crate::secrets::MAX_KEY {
        return Err((ErrorCode::InvalidParams, format!("keys are 1 to {} bytes", crate::secrets::MAX_KEY)));
    }
    Ok(())
}

impl PluginHandler {
    fn secrets(&self) -> Result<Arc<dyn crate::secrets::Secrets>, (ErrorCode, String)> {
        let inner = self.inner.upgrade().ok_or((ErrorCode::Busy, "the host stopped".to_string()))?;
        Ok(inner.options.secrets.clone())
    }

    fn authorize(&self, name: &str, value: &Value) -> Result<(), ErrorCode> {
        let inner = self.inner.upgrade().ok_or(ErrorCode::CapabilityDenied)?;
        let state = lock(&inner.state);
        if inner.stopped.load(Ordering::SeqCst)
            || state.slots.get(&self.id).is_none_or(|s| s.generation != self.generation)
        {
            return Err(ErrorCode::CapabilityDenied);
        }
        authorize(name, value, &self.granted, self.origin)
    }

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
            method::TERMINAL_OPEN => {
                let p: duolo_plugin_api::protocol::TerminalOpenParams = params(value)?;
                self.desk
                    .open_terminal(&self.id, p.task)
                    .map(Value::from)
                    .map_err(|err| (ErrorCode::CommandFailed, err))
            }
            method::TERMINAL_WRITE => {
                let p: duolo_plugin_api::protocol::TerminalWriteParams = params(value)?;
                self.desk
                    .write_terminal(&self.id, p.task, p.terminal, &p.text)
                    .map(|()| Value::Null)
                    .map_err(|err| (ErrorCode::CommandFailed, err))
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
                // What goes wrong in Duolo's own plugins is Duolo's to look into: also in `duolo.log`, which users send.
                if self.warnings_to_stderr && matches!(p.level, LogLevel::Warn | LogLevel::Error) {
                    eprintln!("plugin {}: {}", self.id, p.message.replace(['\r', '\n'], " "));
                }
                Ok(Value::Null)
            }
            method::USAGE_ACCOUNTS => Ok(serde_json::to_value(self.desk.usage_accounts()).unwrap_or_default()),
            method::TASK_NOTICE => {
                self.desk.task_notice(&self.id, params(value)?);
                Ok(Value::Null)
            }
            method::BADGE => {
                let p: duolo_plugin_api::protocol::BadgeParams = params(value)?;
                self.desk.badge(&self.id, Some(p.count));
                Ok(Value::Null)
            }
            // A page opens when the user clicks in the plugin's window (`Host::ui_call`), never on its own.
            method::URL_OPEN => Err((ErrorCode::CapabilityDenied, "only from the plugin's window".into())),
            method::AGENT_ASK => {
                let p: duolo_plugin_api::protocol::AgentAskParams = params(value)?;
                let text = self.desk.ask_agent(&p.prompt).map_err(|err| (ErrorCode::CommandFailed, err))?;
                Ok(serde_json::to_value(duolo_plugin_api::protocol::AgentAskResult { text }).unwrap_or_default())
            }
            name if method::TASK_CALLS.contains(&name) => {
                self.desk.task_call(name, value).map_err(|err| (ErrorCode::CommandFailed, format!("{err:#}")))
            }
            method::GRANTS_GET => {
                let p: GrantsGetParams = params(value)?;
                let grants = self.desk.plugin_grants(&self.id, &p.project).map_err(failed)?;
                Ok(serde_json::to_value(grants).unwrap_or_default())
            }
            method::GRANTS_SET => {
                let p: GrantSetParams = params(value)?;
                check_resource(&p.resource)?;
                if p.level.as_ref().is_some_and(|level| !self.levels.contains(level)) {
                    return Err((ErrorCode::InvalidParams, format!("{:?} is not one of its grant levels", p.level)));
                }
                self.desk.set_plugin_grant(&self.id, p).map_err(failed)?;
                Ok(Value::Null)
            }
            method::GRANTS_INHERIT => {
                let p: GrantInheritParams = params(value)?;
                check_resource(&p.resource)?;
                self.desk.inherit_plugin_grant(&self.id, p).map_err(failed)?;
                Ok(Value::Null)
            }
            method::SECRETS_GET => {
                let p: StorageKey = params(value)?;
                check_secret_key(&p.key)?;
                let value = self.secrets()?.get(&self.id, &p.key).map_err(failed)?;
                Ok(serde_json::to_value(SecretValue { value }).unwrap_or_default())
            }
            method::SECRETS_SET => {
                let p: SecretSetParams = params(value)?;
                check_secret_key(&p.key)?;
                if p.value.len() > crate::secrets::MAX_VALUE {
                    return Err((
                        ErrorCode::TooLarge,
                        format!("secrets are {} bytes at most", crate::secrets::MAX_VALUE),
                    ));
                }
                self.secrets()?.set(&self.id, &p.key, &p.value).map_err(failed)?;
                Ok(Value::Null)
            }
            method::SECRETS_DELETE => {
                let p: StorageKey = params(value)?;
                check_secret_key(&p.key)?;
                self.secrets()?.delete(&self.id, &p.key).map_err(failed)?;
                Ok(Value::Null)
            }
            method::LEGACY_STATE => Ok(self.desk.legacy_state()),
            method::LEGACY_SECRET => {
                let p: LegacySecretParams = params(value)?;
                check_secret_key(&p.key)?;
                // Duolo's own old services only; plugins' passwords go through `secrets/*`.
                if !p.service.starts_with("io.duolo.") || p.service.starts_with("io.duolo.plugin.") {
                    return Err((
                        ErrorCode::InvalidParams,
                        format!("{} is not one of Duolo's old services", p.service),
                    ));
                }
                let secrets = self.secrets()?;
                let value = if p.delete {
                    secrets.legacy_delete(&p.service, &p.key).map_err(failed)?;
                    None
                } else {
                    secrets.legacy_get(&p.service, &p.key).map_err(failed)?
                };
                Ok(serde_json::to_value(SecretValue { value }).unwrap_or_default())
            }
            method::ACTION_STATE => {
                let p: ActionStateParams = params(value)?;
                // Only its own buttons, with a badge that fits on one: the UI keeps a state per button.
                if !self.actions.contains(&p.action) {
                    return Err((ErrorCode::InvalidParams, format!("{} is not one of its task actions", p.action)));
                }
                if p.badge.as_ref().is_some_and(|b| b.chars().count() > MAX_BADGE_CHARS) {
                    return Err((ErrorCode::InvalidParams, format!("badges are {MAX_BADGE_CHARS} characters at most")));
                }
                self.desk.action_state(&self.id, p);
                Ok(Value::Null)
            }
            other => Err((ErrorCode::UnknownMethod, format!("unknown method {other}"))),
        }
    }
}

impl Handler for PluginHandler {
    fn request(&self, name: &str, value: Value) -> Answer {
        if let Err(code) = self.authorize(name, &value) {
            self.log.write("warn", &format!("refused {name}: {code:?}"));
            return Err((code, format!("{name} was refused")));
        }
        self.dispatch(name, value)
    }

    fn notification(&self, name: &str, value: Value) {
        // Notifications are handled on the reader thread (one per runner for JS plugins), so only quick ones
        // are taken; anything that may take a while (`execute` builds worktrees) must be a request.
        if !matches!(name, method::LOG | method::ACTION_STATE) {
            self.log.write("warn", &format!("ignored notification {name}: send it as a request"));
            return;
        }
        // Notifications get no answer, but pass the same gate.
        if self.authorize(name, &value).is_err() {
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

    fn runner_lost(&self) {
        if let Some(inner) = self.inner.upgrade() {
            if let Some(slot) = lock(&inner.state).slots.get_mut(&self.id).filter(|s| s.generation == self.generation) {
                slot.isolated = true;
            }
        }
    }

    fn exited(&self, expected: bool) {
        // What it showed goes with it.
        self.desk.badge(&self.id, None);
        if let Some(inner) = self.inner.upgrade() {
            inner.exited(&self.id, self.generation, expected);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_risk_plugins_never_share_the_runner() {
        assert!(!runs_alone(Origin::User, false, &[Capability::TaskRead, Capability::Notify]));
        assert!(runs_alone(Origin::User, false, &[Capability::TaskRead, Capability::AgentSend]));
        assert!(runs_alone(Origin::User, true, &[]), "a plugin that crashed the runner");
        assert!(runs_alone(Origin::Dev, false, &[]));
    }
}
