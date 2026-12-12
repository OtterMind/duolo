//! What a Duolo host does without a window: its engine's services (the phone link, plugins, reminders, the
//! background loops), the views it sends to the UI and the commands it runs.
//!
//! The desktop app runs the local host in its own process; a remote host (a WSL distro, see
//! docs/design/wsl-host.md) runs the same commands in `duolo serve`. Nothing here depends on Tauri.

pub mod accounts;
pub mod bot_tools;
pub mod client;
pub mod commands;
pub mod confirmations;
mod error;
pub mod hosts;
pub mod live;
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
}

pub fn start_loops(state: Arc<Runtime>, ui: Arc<dyn Ui>) {
    spawn_snapshot_loop(state.clone(), ui);
    spawn_automation_loop(state.clone());
    spawn_plan_loop(state);
}

/// How often to look for plans that start without approval.
const PLAN_CHECK_EVERY: Duration = Duration::from_secs(1);
/// 状态推送的间隔。
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(250);
/// 生成一次快照拿着引擎的锁超过这么久就记下来。
const SLOW_SNAPSHOT: Duration = Duration::from_millis(100);

/// 后台定时生成状态快照，变化时推送给界面；有在线的手机时也推给它们。
fn spawn_snapshot_loop(state: Arc<Runtime>, ui: Arc<dyn Ui>) {
    thread::spawn(move || {
        let mut last = None;
        let mut live_at = std::time::Instant::now() - std::time::Duration::from_secs(60);
        let mut accounts_rev = None;
        // The app icon's number and since when: the overview changes only when the number does.
        let mut notice_at = 0;
        let mut notice_states = Vec::new();
        let mut counted: Option<(u32, u64)> = None;
        loop {
            let link = state.link.get();
            let held = std::time::Instant::now();
            let (snapshot, events, overview, due, pushes, accounts) = {
                let mut engine = state.engine();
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
                (snapshot, events, overview, due, pushes, accounts)
            };
            // A phone (or an agent running out) switched accounts: the desktop's usage and settings read them again.
            if accounts_rev.replace(accounts).is_some_and(|was| was != accounts) {
                ui.plugin_event(plugins::UiEvent::AccountsSwitched);
            }
            // 各任务的实时状态写给命令行（调度 bot 的 `duolo status`）。
            if live_at.elapsed().as_millis() as u64 >= duolo_engine::dispatch::LIVE_EVERY_MS {
                live_at = std::time::Instant::now();
                live::write_live(&state.engine().paths().clone(), &snapshot);
            }
            // 拿着锁的这段挡住所有按键和手机命令，太久时记一笔，方便找界面、手机变慢的原因。
            if held.elapsed() > SLOW_SNAPSHOT {
                eprintln!("snapshot: held the engine for {:?}", held.elapsed());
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
            if states.tasks != notice_states || !pushes.is_empty() {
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
            // Plugins get the same events, queued per plugin; the engine lock is already released here.
            if let Some(plugins) = state.plugins.get() {
                plugins.deliver(&events);
                plugins.deliver(&remote_events);
                plugins.deliver_states(&states);
            }
            if !events.is_empty() {
                ui.events(&events);
            }
            if last.as_ref() != Some(&snapshot) {
                ui.snapshot(&snapshot);
                last = Some(snapshot);
            }
            thread::sleep(SNAPSHOT_INTERVAL);
        }
    });
}

/// Starts the plans the bot submitted that need no approval (see `duolo_engine::dispatch::start_pending`). Its own loop:
/// creating worktrees takes seconds, and a plan should start within a second of `duolo plan propose`.
fn spawn_plan_loop(state: Arc<Runtime>) {
    thread::spawn(move || {
        // Plans start agents: with the user's variables.
        duolo_core::process::await_shell_env();
        loop {
            live::start_plans(&state);
            thread::sleep(PLAN_CHECK_EVERY);
        }
    });
}

/// Background loop for automations: creates tasks and starts agents when due (see `duolo_engine::automation`); due patrols
/// and the bot's wake-ups run here too (see `duolo_engine::patrol`, `duolo_engine::wake`).
/// Kept apart from the snapshot loop: creating a task takes seconds and must not slow the 250ms snapshots.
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
