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
mod error;
pub mod hosts;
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
pub mod rpc;
pub mod serve;
#[cfg(unix)]
pub mod shell_env;
mod state;
pub mod tokens;
pub mod tools;
pub mod view;
pub mod wsl;

pub use error::{Error, Res};
pub use state::HostState;

use duolo_core::{Settings, TaskEvent, TaskId};
use duolo_engine::Engine;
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
    /// The window is on screen: the snapshot loop looks more often while it is (see [`pace`]).
    fn visible(&self) -> bool {
        true
    }
}

/// Commands the UI asks every few seconds while it is on screen that change nothing: they don't start a snapshot round
/// as other commands do (see [`HostState::changed`]). `host_call` reaches a remote host, which reports its own changes.
pub const QUIET_COMMANDS: &[&str] = &[
    "diff_stat",
    "link_status",
    "link_phones",
    "log",
    "plugins",
    "reported_usage",
    "setup_signed_in",
    "voice_status",
    "voice_key_status",
    "host_call",
];

pub fn start_loops(state: Arc<Runtime>, ui: Arc<dyn Ui>) {
    let plans = Arc::new(duolo_core::wake::Signal::new());
    spawn_snapshot_loop(state.clone(), ui.clone(), plans.clone());
    spawn_automation_loop(state.clone());
    spawn_review_watch_loop(state.clone(), ui);
    spawn_plan_loop(state, plans);
}

/// 生成一次快照拿着引擎的锁超过这么久就记下来。
const SLOW_SNAPSHOT: Duration = Duration::from_millis(100);
/// The plan loop's look when nothing woke it: plans are started when the state changes (see [`spawn_plan_loop`]).
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(30);

/// Builds the snapshot and pushes it to the UI when it changed, and to phones while any are online. Rounds run when
/// something changed, not on a fixed beat (see [`pace`]).
fn spawn_snapshot_loop(state: Arc<Runtime>, ui: Arc<dyn Ui>, plans: Arc<duolo_core::wake::Signal>) {
    thread::spawn(move || {
        let paths = state.engine().paths().clone();
        let mut live = duolo_engine::dispatch::LiveWriter::open(&paths);
        let mut pace = pace::Pace::new(std::time::Instant::now());
        let mut last = None;
        let mut accounts_rev = None;
        // The app icon's number and since when: the overview changes only when the number does.
        let mut notice_at = 0;
        let mut notice_states = Vec::new();
        let mut counted: Option<(u32, u64)> = None;
        loop {
            let link = state.link.get();
            let phones = |link: Option<&(duolo_link::Link, Arc<phone::AppHost>)>| {
                link.map(|(link, _)| (link.wants_updates(), link.holds_pushes()))
            };
            let looked = phones(link);
            let held = std::time::Instant::now();
            let (snapshot, events, overview, due, pushes, accounts, busy, quiet, seen, starting, waited) = {
                let mut engine = state.engine();
                let waited = held.elapsed();
                // Before reading in: whatever another process changes from here on shows to the next look.
                let seen = engine.outside_stamp();
                let accounts = engine.accounts_rev();
                let (snapshot, events) =
                    live::poll(&mut engine, state.projects_by_recent.load(std::sync::atomic::Ordering::Relaxed));
                let overview = link
                    .filter(|(link, _)| link.wants_updates())
                    .map(|(_, host)| host.overview(&mut engine, &snapshot));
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
            if held.elapsed() > SLOW_SNAPSHOT {
                eprintln!("snapshot: held the engine for {:?} (of which waiting for it {waited:?})", held.elapsed());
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
                let all: Vec<_> = events.iter().chain(&remote_events).cloned().collect();
                link.publish(overview, &all);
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
