//! The agent host shared by the desktop and a future standalone process.
pub mod confirmations;
pub mod phone;
pub mod phone_theme;
pub mod plugins;
pub mod quota_events;
pub mod reminders;
#[cfg(unix)]
pub mod shell_env;
pub mod tools;
pub mod view;

use duolo_core::{Settings, TaskEvent, TaskId};
use duolo_engine::Engine;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, MutexGuard, OnceLock,
};
use std::{thread, time::Duration};

#[derive(Debug)]
pub struct EngineState {
    pub engine: Mutex<Engine>,
    pub projects_by_recent: AtomicBool,
}

impl EngineState {
    pub fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn snapshot(&self, engine: &mut Engine) -> view::Snapshot {
        view::snapshot(engine, self.projects_by_recent.load(Ordering::Relaxed))
    }
}

#[derive(Debug)]
pub struct Runtime {
    shared: Arc<EngineState>,
    pub link: OnceLock<(duolo_link::Link, Arc<phone::AppHost>)>,
    pub plugins: OnceLock<duolo_plugin_host::Host>,
    pub usage: duolo_engine::usage::UsageCache,
    pub confirmations: confirmations::Confirmations,
    pending: Mutex<Vec<reminders::Notice>>,
}

impl std::ops::Deref for Runtime {
    type Target = EngineState;
    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

impl Runtime {
    pub fn new(engine: Engine, settings: &Settings) -> Self {
        Self {
            shared: Arc::new(EngineState {
                engine: Mutex::new(engine),
                projects_by_recent: AtomicBool::new(settings.projects_by_recent()),
            }),
            link: OnceLock::new(),
            plugins: OnceLock::new(),
            usage: Default::default(),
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
    fn background_status(&self, snapshot: &view::Snapshot, notices: &[reminders::Notice]);
    fn notify(&self, title: &str, body: &str, task: Option<TaskId>);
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
        loop {
            let link = state.link.get();
            let held = std::time::Instant::now();
            let (snapshot, events, overview, due, pushes) = {
                let mut engine = state.engine();
                // `duolo new`、终端界面可能刚改过任务。
                engine.sync();
                engine.retry_failed_resumes();
                engine.poll_reviews();
                // 命令行、调度 bot 发给任务的话（`duolo send`、批准的方案）。
                engine.deliver_inbox();
                let events = engine.poll_events();
                let snapshot = state.snapshot(&mut engine);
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
                (snapshot, events, overview, due, pushes)
            };
            // 各任务的实时状态写给命令行（调度 bot 的 `duolo status`）。
            if live_at.elapsed().as_millis() as u64 >= duolo_engine::dispatch::LIVE_EVERY_MS {
                live_at = std::time::Instant::now();
                write_live(&state, &snapshot);
            }
            // 拿着锁的这段挡住所有按键和手机命令，太久时记一笔，方便找界面、手机变慢的原因。
            if held.elapsed() > SLOW_SNAPSHOT {
                eprintln!("snapshot: held the engine for {:?}", held.elapsed());
            }
            ui.background_status(&snapshot, &due);
            if let Some((link, _)) = link {
                link.notify(pushes);
            }
            // 任务的事件流（对话、工具调用、状态、等你选……），手机端也用它。
            if let (Some((link, _)), Some(overview)) = (link, overview) {
                link.publish(overview, &events);
            }
            // Plugins get the same events, queued per plugin; the engine lock is already released here.
            if let Some(plugins) = state.plugins.get() {
                plugins.deliver(&events);
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                plugins.deliver_states(&reminders::task_states(&snapshot, now.as_millis() as u64));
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

/// 把快照里各任务的状态写进实时状态文件，见 `duolo_engine::dispatch::write_live`。
fn write_live(state: &Runtime, snapshot: &view::Snapshot) {
    let paths = state.engine().paths().clone();
    let tasks = snapshot.projects.iter().flat_map(|p| &p.tasks).map(|task| {
        let live = duolo_engine::dispatch::LiveTask { state: task.state, reviewing: task.reviewing_since.is_some() };
        (duolo_core::TaskId(task.id), live)
    });
    if let Err(err) = duolo_engine::dispatch::write_live(&paths, tasks) {
        eprintln!("live: {err:#}");
    }
}

/// Starts the plans the bot submitted that need no approval (see `duolo_engine::dispatch::start_pending`). Its own loop:
/// creating worktrees takes seconds, and a plan should start within a second of `duolo plan propose`.
fn spawn_plan_loop(state: Arc<Runtime>) {
    thread::spawn(move || loop {
        duolo_engine::dispatch::start_pending(&state.engine);
        thread::sleep(PLAN_CHECK_EVERY);
    });
}

/// Background loop for automations: creates tasks and starts agents when due (see `duolo_engine::automation`); due patrols
/// and the bot's wake-ups run here too (see `duolo_engine::patrol`, `duolo_engine::wake`).
/// Kept apart from the snapshot loop: creating a task takes seconds and must not slow the 250ms snapshots.
fn spawn_automation_loop(state: Arc<Runtime>) {
    thread::spawn(move || loop {
        duolo_engine::automation::run_due(&state.engine);
        duolo_engine::patrol::run_due(&state.engine);
        duolo_engine::wake::run_due(&state.engine);
        thread::sleep(duolo_engine::automation::CHECK_EVERY);
    });
}
