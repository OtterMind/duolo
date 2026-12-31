//! What a host does in the background, the same in the desktop app and in `duolo serve`.

use std::time::Instant;

use duolo_core::{Paths, TaskEvent};
use duolo_engine::dispatch::LiveWriter;
use duolo_engine::{Engine, OutsideStamp};

use crate::pace::Pace;
use crate::view::{self, Snapshot};
use crate::HostState;

/// One round of the snapshot loop, under the engine lock: takes in what other processes changed, then builds the
/// snapshot and collects the new task events. What waits to be delivered goes in [`deliver_messages`], woken here.
pub fn poll(host: &HostState, engine: &mut Engine, projects_by_recent: bool) -> (Snapshot, Vec<TaskEvent>) {
    // `duolo new` or the terminal UI may have just changed a task.
    engine.sync();
    engine.retry_failed_resumes();
    engine.retry_restarts();
    engine.poll_reviews();
    if engine.has_deliveries() {
        host.deliveries.raise();
    }
    let events = engine.poll_events();
    (view::snapshot(engine, projects_by_recent), events)
}

/// Once this process is the one that runs the agents, the messages waiting in it are kept in a file, and those the
/// last one left are waiting again.
pub fn keep_waiting_messages(host: &HostState, writer: &LiveWriter) {
    if writer.is_owner() {
        host.engine().keep_waiting_messages();
    }
}

/// Writes each task's state from the snapshot to the live state file when they changed, for the command line (the
/// dispatch bot's `duolo status`); see `duolo_engine::dispatch::LiveWriter`.
pub fn write_live(writer: &mut LiveWriter, paths: &Paths, snapshot: &Snapshot) {
    let tasks = snapshot.projects.iter().flat_map(|p| &p.tasks).map(|task| {
        let live = duolo_engine::dispatch::LiveTask { state: task.state, reviewing: task.reviewing_since.is_some() };
        (duolo_core::TaskId(task.id), live)
    });
    if let Err(err) = writer.write(paths, tasks) {
        eprintln!("live: {err:#}");
        duolo_core::errors::failed("live.write", &err);
    }
}

/// Sleeps until the snapshot loop's next round (see [`crate::pace`]): `changes` raised (no sooner than
/// [`Pace::earliest`]), the round `pace` makes due with waits up to `max`, or a look every
/// [`crate::pace::PEEK_EVERY`] finding that another process changed something since `seen`, or that `moved` (what
/// the caller watches besides). True when raised.
pub(crate) fn wait_for_round(
    host: &HostState,
    pace: &Pace,
    max: std::time::Duration,
    seen: &OutsideStamp,
    moved: impl Fn() -> bool,
) -> bool {
    let due = pace.next(max);
    loop {
        let now = Instant::now();
        if now >= due {
            return false;
        }
        if host.changes().wait((due - now).min(crate::pace::PEEK_EVERY)) {
            std::thread::sleep(pace.earliest().saturating_duration_since(Instant::now()));
            return true;
        }
        if Instant::now() < due && (host.engine().outside_stamp() != *seen || moved()) {
            return false;
        }
    }
}

/// Messages the command line and the dispatch bot left for tasks (`duolo send`, approved plans), given to their agents
/// until `stopped`. A loop of its own: they may start an agent, whose version is asked first, which takes a moment.
pub fn deliver_messages(host: &HostState, stopped: impl Fn() -> bool) {
    // Agents start with the user's variables.
    duolo_core::process::await_shell_env();
    while !stopped() {
        if !duolo_engine::ops::deliver_messages(&host.engine).is_empty() {
            host.changed();
        }
        host.deliveries.wait(DELIVERIES_EVERY);
    }
}

/// Its look when nothing woke it.
const DELIVERIES_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Starts the plans the bot submitted that need no approval (see `duolo_engine::dispatch::start_pending`).
/// Called about once a second in a loop of its own: creating worktrees takes seconds.
pub fn start_plans(host: &HostState) {
    host.refresh_packages();
    duolo_engine::dispatch::start_pending(&host.engine);
}

/// Runs due automations, patrols and the bot's wake-ups, and goes on with agents whose usage is back. Called every
/// `duolo_engine::automation::CHECK_EVERY` in a loop of its own: creating a task and reading usage take seconds and
/// must not slow the snapshots.
pub fn run_due(host: &HostState) {
    host.refresh_packages();
    duolo_engine::automation::run_due(&host.engine);
    duolo_engine::patrol::run_due(&host.engine);
    duolo_engine::wake::run_due(&host.engine);
    crate::quota_wait::check_failures(host);
    crate::quota_wait::resume_due(host);
}

/// What reminders need of a host's tasks (`task-states`, pushed when it changes): the desktop shows the system
/// notifications and phone pushes for every host's tasks, and counts them on its icon.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StatesReport {
    pub tasks: Vec<TaskStatus>,
    pub running: usize,
    pub needs_input: usize,
    /// Its agents' sessions and reviews that quitting the desktop would stop (`Engine::live_agent_count`), idle ones
    /// included: the desktop asks before quitting while there are any, here or on a host.
    #[serde(default)]
    pub live: usize,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TaskStatus {
    pub id: u64,
    pub project: String,
    pub title: String,
    pub untitled: bool,
    pub state: duolo_core::wire::TaskState,
    pub automation: bool,
    /// Issues the last review found.
    pub issues: u32,
    /// The writer's and reviewer's names, for the notification's text.
    pub writer: String,
    pub reviewer: String,
    /// The last thing the agent said.
    pub last: String,
    /// What it waits on the user for (`reminders::waiting`), so the desktop's reminders see a new question or plan as
    /// they do for its own tasks; old hosts don't send it.
    #[serde(default)]
    pub waiting: Vec<String>,
    /// The reminder's text for those, worded here (`reminders::word`): the desktop can't, it has no prompts or plans
    /// of this host. Kept for desktops that don't read [`TaskStatus::worded`].
    #[serde(default)]
    pub text: String,
    /// Each thing it waits for, worded on its own (`reminders::word_each`): the desktop words a reminder from those
    /// its keys name, as it does for its own tasks. Old hosts don't send it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worded: Vec<KeyWords>,
    /// Its last review's round, for a reminder that the review is done.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One thing a remote host's task waits for, as its reminder says it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct KeyWords {
    /// The waiting keys it is about (a review's findings together).
    pub keys: Vec<String>,
    /// Duolo Bot's name for its plans and questions; None for the task's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: u32,
}

pub fn states_report(snapshot: &Snapshot, live: usize) -> StatesReport {
    let tasks = snapshot
        .projects
        .iter()
        .flat_map(|p| p.tasks.iter().map(move |t| (p, t)))
        .map(|(project, task)| TaskStatus {
            id: task.id,
            project: project.id.clone(),
            title: task.title.clone(),
            untitled: task.untitled,
            state: task.state,
            automation: task.automation.is_some(),
            issues: task.review.as_ref().map_or(0, |r| r.issues),
            writer: task
                .agents
                .iter()
                .find(|a| a.role == view::Role::Writer)
                .map(|a| a.name.clone())
                .unwrap_or_default(),
            reviewer: task.reviewer.name.clone(),
            last: task.last.clone(),
            waiting: crate::reminders::waiting(snapshot, task),
            text: {
                let waiting = crate::reminders::waiting(snapshot, task);
                crate::reminders::word(snapshot, task, &waiting).map(|w| w.text).unwrap_or_default()
            },
            worded: crate::reminders::word_each(snapshot, task, &crate::reminders::waiting(snapshot, task))
                .into_iter()
                .map(|w| KeyWords { keys: w.keys, title: w.title, text: w.text, round: w.round })
                .collect(),
            round: task.review.as_ref().map_or(0, |r| r.round),
        })
        .collect();
    StatesReport { tasks, running: snapshot.running, needs_input: snapshot.needs_input, live }
}
