//! What a Duolo host does without a window: its engine's services (the phone link, plugins, reminders, the
//! background loops), the views it sends to the UI and the commands it runs.
//!
//! The desktop app runs the local host in its own process; a remote host (a WSL distro, see
//! docs/design/wsl-host.md) runs the same commands in `duolo serve`. Nothing here depends on Tauri.

pub mod accounts;
pub mod agent_path;
pub mod bot_tools;
pub mod client;
pub mod commands;
pub mod confirmations;
#[cfg(unix)]
pub mod daemon;
mod error;
pub mod hosts;
pub mod in_order;
pub mod lan;
pub mod live;
mod pace;
#[doc(hidden)]
pub mod perf;
pub mod phone;
pub mod phone_theme;
pub mod plugins;
pub mod quota_events;
pub mod quota_wait;
pub mod reminders;
pub mod remote;
pub mod reports;
pub mod rpc;
pub mod serve;
#[cfg(unix)]
pub mod shell_env;
pub mod ssh;
mod state;
pub mod stats;
pub mod tokens;
pub mod tools;
pub mod tunnel;
pub mod view;
pub mod viewer;
#[cfg(all(unix, feature = "web"))]
pub mod web;
pub mod wsl;

pub use error::{Error, Res};
pub use state::HostState;

/// What `duolo serve --attach` prints for the desktop before the protocol starts, each at the start of a line: a
/// server's login scripts may print anything before it.
const DAEMON_READY: &str = "DUOLO-READY";
const DAEMON_REFUSED: &str = "DUOLO-ERROR ";

use duolo_core::{Settings, TaskEvent, TaskId};
use duolo_engine::Engine;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::{thread, time::Duration};

/// The desktop's local host: the engine with what its commands keep, and the services around it.
#[derive(Debug)]
pub struct Runtime {
    shared: Arc<HostState>,
    pub link: OnceLock<(duolo_link::Link, Arc<phone::AppHost>)>,
    pub plugins: OnceLock<duolo_plugin_host::Host>,
    activity_ui: OnceLock<std::sync::Weak<dyn Ui>>,
    pub confirmations: confirmations::Confirmations,
    pending: Mutex<Vec<reminders::Notice>>,
    /// When the window was in front, for the usage statistics.
    pub front: Mutex<stats::Front>,
}

impl std::ops::Deref for Runtime {
    type Target = HostState;
    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

impl Runtime {
    pub fn new(engine: Engine, settings: &Settings) -> Self {
        Self {
            shared: Arc::new(HostState::with_settings(engine, settings)),
            link: OnceLock::new(),
            plugins: OnceLock::new(),
            activity_ui: OnceLock::new(),
            confirmations: Default::default(),
            pending: Default::default(),
            front: Default::default(),
        }
    }
    /// 连上服务器，等手机来配对、收发（见 `duolo_link`）。没配置服务器时什么也不做。
    pub fn start_link(&self, name: String, platform: &str, paired: impl Fn() + Send + Sync + 'static) {
        let state = self;
        let (paths, server) = {
            let engine = state.engine();
            (engine.paths().clone(), engine.config().server.clone())
        };
        let settings = duolo_core::Settings::load(&paths.settings_file()).unwrap_or_default();
        let host = Arc::new(phone::AppHost::new(self.shared.clone(), &settings, paired));
        let options = duolo_link::Options { paths, server, name, platform: platform.into() };
        let link = duolo_link::Link::start(options, host.clone());
        let _ = state.link.set((link, host));
    }
}

pub trait Ui: Send + Sync {
    fn snapshot(&self, snapshot: &view::Snapshot);
    fn events(&self, events: &[TaskEvent]);
    /// The system notifications, the tray and the like, for this computer's tasks and the remote hosts' (`remote`).
    fn background_status(
        &self,
        snapshot: &view::Snapshot,
        remote: &[(String, live::StatesReport)],
        notices: &[reminders::Notice],
    );
    fn notify(&self, title: &str, body: &str, task: Option<TaskId>);
    /// A web page in the user's browser, for a plugin's window (`url/open`). The error is in the user's language.
    fn open_url(&self, _url: &str) -> Result<(), String> {
        Err(duolo_core::t("error.cantOpenUrl"))
    }
    fn badge(&self, plugin: &str, count: Option<u32>);
    fn plugin_event(&self, event: plugins::UiEvent);
    fn lan_updated(&self) {}
    /// The window is on screen: the snapshot loop looks more often while it is (see [`pace`]).
    fn visible(&self) -> bool {
        true
    }
}

/// Commands the UI asks every few seconds while it is on screen that change nothing: they don't start a snapshot round
/// as other commands do (see [`HostState::changed`]). `host_call` reaches a remote host, which reports its own changes.
pub const QUIET_COMMANDS: &[&str] = &[
    "diff_stat",
    "document_version",
    "link_status",
    "link_phones",
    "lan_status",
    "log",
    "ui_error",
    "command_failed",
    "plugins",
    "reported_usage",
    "setup_signed_in",
    "voice_status",
    "voice_key_status",
    "host_call",
];

pub fn start_loops(state: Arc<Runtime>, ui: Arc<dyn Ui>) {
    let lan_ui = Arc::downgrade(&ui);
    state.lan.attach_host(Arc::downgrade(&state.shared));
    state.lan.add_listener(Arc::new(move || {
        if let Some(ui) = lan_ui.upgrade() {
            ui.lan_updated();
        }
    }));
    state.lan.warm_if_enabled();
    let plans = Arc::new(duolo_core::wake::Signal::new());
    spawn_snapshot_loop(state.clone(), ui.clone(), plans.clone());
    spawn_automation_loop(state.clone());
    spawn_review_watch_loop(state.clone(), ui);
    reports::start(state.clone());
    let messages = state.clone();
    duolo_core::keep::running("message loop", move || live::deliver_messages(&messages, || false));
    spawn_plan_loop(state, plans);
}

/// 生成一次快照拿着引擎的锁超过这么久就记下来。
const SLOW_SNAPSHOT: Duration = Duration::from_millis(100);
/// The plan loop's look when nothing woke it: plans are started when the state changes (see [`spawn_plan_loop`]).
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(30);

/// Whether the agents' commands were looked for already, which the phones' overview needs. If not, looks for them on
/// a thread of its own, once at a time, and raises a round when done.
fn agents_known(state: &Arc<Runtime>, agents: duolo_engine::Registry) -> bool {
    static LOOKING: AtomicBool = AtomicBool::new(false);
    if agents.commands_known() {
        return true;
    }
    if let Some(looking) = Claim::take(&LOOKING) {
        let state = state.clone();
        thread::spawn(move || {
            agents.look_up_commands();
            drop(looking);
            state.changed();
        });
    }
    false
}

/// Holds a flag up until dropped, a panic included: work done once at a time that failed can start again.
struct Claim(&'static AtomicBool);

impl Claim {
    /// None while another has it.
    fn take(flag: &'static AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then(|| Self(flag))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Looks for the commands of the tasks' agents that weren't yet, without the engine's lock: the snapshot asks for their
/// versions under it. Before the first environment check no version is known: only those that tell whether an agent
/// runs in chat mode or in the terminal here (`[chat].alone`) are needed. Returns the agents, and how long it waited
/// for the lock.
pub(crate) fn before_snapshot(host: &HostState) -> (duolo_engine::Registry, Duration) {
    host.refresh_packages();
    let asked = std::time::Instant::now();
    let engine = host.engine();
    let waited = asked.elapsed();
    let agents = engine.agents().clone();
    let kinds: std::collections::HashSet<_> =
        engine.state().tasks.iter().flat_map(|t| &t.agents).map(|a| a.kind.clone()).collect();
    drop(engine);
    let probed = duolo_core::process::anything_probed();
    let asked = kinds.iter().filter_map(|kind| agents.get(kind).ok());
    let asked = asked.filter(|p| probed || p.lone_chat_command().is_some());
    duolo_core::process::look_up(asked.flat_map(|p| p.commands()));
    (agents, waited)
}

/// Builds the snapshot and pushes it to the UI when it changed, and to phones while any are online. Rounds run when
/// something changed, not on a fixed beat (see [`pace`]). After a panic it starts over and shows everything again.
fn spawn_snapshot_loop(state: Arc<Runtime>, ui: Arc<dyn Ui>, plans: Arc<duolo_core::wake::Signal>) {
    duolo_core::keep::running("snapshot loop", move || {
        let paths = state.paths().clone();
        let mut live = duolo_engine::dispatch::LiveWriter::open(&paths);
        let mut pace = pace::Pace::new(std::time::Instant::now());
        let mut last = None;
        let mut accounts_rev = None;
        // The app icon's number and since when: the overview changes only when the number does.
        let mut notice_at = 0;
        let mut notice_states = Vec::new();
        let mut counted: Option<(u32, u64)> = None;
        // Events phones haven't had yet, while the agents' commands were being looked for.
        let mut held_events = Vec::new();
        loop {
            live::keep_waiting_messages(&state, &live);
            let link = state.link.get();
            let phones = |link: Option<&(duolo_link::Link, Arc<phone::AppHost>)>| {
                link.map(|(link, _)| (link.wants_updates(), link.holds_pushes()))
            };
            let looked = phones(link);
            let online = link.is_some_and(|(link, _)| link.wants_updates());
            // Phones wait for the look through the PATH; this round, which the window shows, doesn't.
            let (agents, waited_before) = before_snapshot(&state);
            let for_phones = online && agents_known(&state, agents);
            let held = std::time::Instant::now();
            let (snapshot, events, overview, due, pushes, accounts, busy, quiet, seen, starting, waited) = {
                let mut engine = state.engine();
                let waited = held.elapsed();
                // Before reading in: whatever another process changes from here on shows to the next look.
                let seen = engine.outside_stamp();
                let accounts = engine.accounts_rev();
                let (snapshot, events) = live::poll(
                    &state,
                    &mut engine,
                    state.projects_by_recent.load(std::sync::atomic::Ordering::Relaxed),
                );
                let overview = link.filter(|_| for_phones).map(|(_, host)| host.overview(&mut engine, &snapshot));
                // Reminders plugins asked for since the last snapshot (when to remind is theirs, see `alerts`):
                // a system notification here, a push to the phone.
                let due = std::mem::take(&mut *state.pending.lock().unwrap_or_else(|p| p.into_inner()));
                let pushes = match link {
                    Some((link, _)) if !due.is_empty() && link.has_phones() => {
                        phone::notices(&mut engine, &snapshot, &due)
                    }
                    _ => Vec::new(),
                };
                let starting = engine.state().plans.iter().any(|p| p.starting);
                let (busy, quiet) = (engine.busy(), engine.output_quiet_for());
                (snapshot, events, overview, due, pushes, accounts, busy, quiet, seen, starting, waited)
            };
            // `duolo plan propose` (or an approval) left a plan to start: the plan loop starts it now.
            if starting {
                plans.raise();
            }
            // A phone (or an agent running out) switched accounts: the desktop's usage and settings read them again.
            if accounts_rev.replace(accounts).is_some_and(|was| was != accounts) {
                ui.plugin_event(plugins::UiEvent::AccountsSwitched);
            }
            // Each task's live state for the command line (the dispatch bot's `duolo status`), when it changed.
            live::write_live(&mut live, &paths, &snapshot);
            // While the lock is held, every key press and phone command waits: a long hold is logged, to find why the
            // UI or the phone got slow. The wait for the lock is told apart: then someone else held it that long.
            let (held, waited) = (held.elapsed() + waited_before, waited + waited_before);
            if held > SLOW_SNAPSHOT {
                eprintln!("snapshot: held the engine for {held:?} (of which waiting for it {waited:?})");
            }
            // The remote hosts' tasks: reminded, pushed and counted like this computer's.
            let remote = state.remote.states();
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let states = reminders::task_states(&snapshot, &remote, now.as_millis() as u64);
            let mut pushes = pushes;
            // The number on the phone's app icon: what waits for the user on this computer and its hosts, as of now,
            // counted by the same rule as the phones' "N waiting for you" (docs/design/mobile-architecture-rules.md,
            // rule 4).
            let badge = states
                .tasks
                .iter()
                .map(|t| duolo_core::pending::count(t.state == duolo_core::wire::TaskState::NeedsYou, &t.waiting))
                .sum::<usize>() as u32;
            if counted.is_none_or(|(was, _)| was != badge) {
                counted = Some((badge, states.at));
            }
            if link.is_some_and(|(link, _)| link.has_phones()) {
                pushes.extend(due.iter().filter_map(|n| reminders::remote_notice(&remote, n)));
                for push in &mut pushes {
                    push.badge = Some(badge);
                    push.at = states.at;
                }
            }
            let states_changed = states.tasks != notice_states;
            if states_changed || !pushes.is_empty() {
                notice_at = states.at.max(notice_at + 1);
                notice_states.clone_from(&states.tasks);
                for push in &mut pushes {
                    push.at = notice_at;
                }
            }
            ui.background_status(&snapshot, &remote, &due);
            if let Some((link, _)) = link {
                link.notify(pushes);
            }
            // 任务的事件流（对话、工具调用、状态、等你选……），手机端也用它。The remote hosts' share of the
            // overview and their events go too: phones replace the whole overview each time.
            let remote_events = state.remote.take_events();
            if let (Some((link, _)), Some(mut overview)) = (link, overview) {
                if let Some(hosts) = state.hosts.get() {
                    state.remote.phone_parts(hosts, false).add_to(&mut overview);
                }
                // What a host's tasks wait for, from the same report as the pushes and `notice_at`: its overview
                // part may be an older one still being refreshed, and a phone withdraws by these keys. Still older
                // than the report in what tasks there are or their states, it withdraws nothing (0) until refreshed.
                let current = reminders::wait_as_reported(&mut overview, &remote);
                overview.notice_at = if current { notice_at } else { 0 };
                overview.badge = Some(badge);
                overview.badge_at = counted.map_or(states.at, |(_, at)| at);
                held_events.extend(events.iter().chain(&remote_events).cloned());
                link.publish(overview, &std::mem::take(&mut held_events));
            } else if online {
                held_events.extend(events.iter().chain(&remote_events).cloned());
            } else {
                held_events.clear();
            }
            // Plugins get the same events, queued per plugin; the engine lock is already released here. The states
            // go every round, changed or not: plugins settle reminders by the time in them.
            if let Some(plugins) = state.plugins.get() {
                plugins.deliver(&events);
                plugins.deliver(&remote_events);
                plugins.deliver_states(&states);
            }
            if !events.is_empty() {
                ui.events(&events);
            }
            let changed = busy
                || states_changed
                || !events.is_empty()
                || !remote_events.is_empty()
                || !due.is_empty()
                || last.as_ref() != Some(&snapshot);
            if last.as_ref() != Some(&snapshot) {
                ui.snapshot(&snapshot);
                last = Some(snapshot);
            }
            pace.ran(std::time::Instant::now(), changed, quiet);
            // Someone looks (the window, a phone online), or reminders held back for an offline phone wait for its
            // window to have room: no longer than a few seconds between rounds. Without the live file's lock, its
            // heartbeat sets the longest wait too.
            let watched = ui.visible() || looked.is_some_and(|(online, held)| online || held);
            let max = if watched { pace::IDLE_MAX } else { pace::HIDDEN_MAX };
            let max = live.due_in().map_or(max, |due| max.min(due));
            live::wait_for_round(&state, &pace, max, &seen, || phones(state.link.get()) != looked);
        }
    });
}

/// Starts the plans the bot submitted that need no approval (see `duolo_engine::dispatch::start_pending`). Its own loop:
/// creating worktrees takes seconds, and a plan should start within a second of `duolo plan propose`. The snapshot
/// loop sees the plan come in (`state.json` changed) and raises `plans`.
fn spawn_plan_loop(state: Arc<Runtime>, plans: Arc<duolo_core::wake::Signal>) {
    thread::spawn(move || {
        // Plans start agents: with the user's variables.
        duolo_core::process::await_shell_env();
        loop {
            live::start_plans(&state);
            plans.wait(PLAN_CHECK_EVERY);
        }
    });
}

/// Watched pull and merge requests (see `duolo_engine::review_watch`, which has the cost): each looked at when it is
/// due, the user notified of what changed. On its own thread: a look asks the network and takes seconds.
fn spawn_review_watch_loop(state: Arc<Runtime>, ui: Arc<dyn Ui>) {
    thread::spawn(move || {
        // gh and glab need the user's PATH and proxy settings.
        duolo_core::process::await_shell_env();
        let mut watcher = duolo_engine::review_watch::Watcher::default();
        loop {
            watcher.tick(&state.engine, std::time::Instant::now(), &|task, title, text| {
                ui.notify(title, text, Some(task))
            });
            thread::sleep(duolo_engine::review_watch::CHECK_EVERY);
        }
    });
}

/// Background loop for automations: creates tasks and starts agents when due (see `duolo_engine::automation`); due patrols
/// and the bot's wake-ups run here too (see `duolo_engine::patrol`, `duolo_engine::wake`).
/// Kept apart from the snapshot loop: creating a task takes seconds and must not hold up the snapshots. Every
/// `CHECK_EVERY` (30 s) rather than on a raise: schedules are by the minute, and a run started from elsewhere
/// (`duolo automation run`) starts its task itself.
fn spawn_automation_loop(state: Arc<Runtime>) {
    thread::spawn(move || {
        // Runs start agents: with the user's variables.
        duolo_core::process::await_shell_env();
        loop {
            live::run_due(&state);
            thread::sleep(duolo_engine::automation::CHECK_EVERY);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a phone, only the tasks' agents are looked for, and before the snapshot takes the engine's lock.
    #[test]
    fn a_snapshot_finds_its_tasks_agents_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        let mut engine = Engine::open(duolo_core::Paths::at(dir.path().join("home"))).unwrap();
        let folder = dir.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let project = engine.add_project(&folder).unwrap();
        // One whose chat mode depends on its version.
        let kind = duolo_core::AgentKind("pi".into());
        let opts = duolo_engine::TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        engine.create_task_with(&project, "", &opts).unwrap();
        let command = engine.agents().get(&kind).unwrap().command().to_string();
        let host = HostState::new(engine);
        duolo_core::process::remember("duolo-test-checked", &["--version".into()], "1.0.0");
        let searches = |prepare: bool| {
            // Other tests adding places to look in forget what is known: the best of a few tries.
            (0..20)
                .map(|_| {
                    duolo_core::process::forget(&command);
                    if prepare {
                        before_snapshot(&host);
                    }
                    let mut engine = host.engine();
                    let before = duolo_core::process::searches();
                    view::snapshot(&mut engine, false);
                    duolo_core::process::searches() - before
                })
                .min()
                .unwrap()
        };
        assert_eq!(searches(false), 1, "the snapshot asks for the agent's version");
        assert_eq!(searches(true), 0);
    }

    /// A mistake in one round must not leave the window as it was until Duolo is restarted.
    #[test]
    fn the_window_is_updated_again_after_a_round_that_panics() {
        #[derive(Default)]
        struct FailsOnce {
            tries: std::sync::atomic::AtomicUsize,
            shown: duolo_core::wake::Signal,
        }
        impl Ui for FailsOnce {
            fn snapshot(&self, _: &view::Snapshot) {
                assert!(self.tries.fetch_add(1, Ordering::SeqCst) > 0, "a round that fails");
                self.shown.raise();
            }
            fn events(&self, _: &[TaskEvent]) {}
            fn background_status(
                &self,
                _: &view::Snapshot,
                _: &[(String, live::StatesReport)],
                _: &[reminders::Notice],
            ) {
            }
            fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
            fn badge(&self, _: &str, _: Option<u32>) {}
            fn plugin_event(&self, _: plugins::UiEvent) {}
        }
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::open(duolo_core::Paths::at(dir.path())).unwrap();
        let state = Arc::new(Runtime::new(engine, &Default::default()));
        let ui = Arc::new(FailsOnce::default());
        spawn_snapshot_loop(state, ui.clone(), Default::default());
        assert!(ui.shown.wait(Duration::from_secs(20)));
    }

    /// Work that panics can be started again: phones would get nothing more otherwise.
    #[test]
    fn a_claim_is_given_back_after_a_panic() {
        static BUSY: AtomicBool = AtomicBool::new(false);
        let claim = Claim::take(&BUSY).unwrap();
        assert!(Claim::take(&BUSY).is_none(), "one at a time");
        let failed = thread::spawn(move || {
            let _claim = claim;
            panic!("a look through the PATH that fails");
        });
        assert!(failed.join().is_err());
        assert!(Claim::take(&BUSY).is_some());
    }
}
