//! What a host does in the background, the same in the desktop app and in `duolo serve`.

use duolo_core::{Paths, TaskEvent};
use duolo_engine::Engine;

use crate::view::{self, Snapshot};
use crate::HostState;

/// One round of the snapshot loop, under the engine lock: takes in what other processes changed, then builds the
/// snapshot and collects the new task events.
pub fn poll(engine: &mut Engine, projects_by_recent: bool) -> (Snapshot, Vec<TaskEvent>) {
    // `duolo new` or the terminal UI may have just changed a task.
    engine.sync();
    engine.retry_failed_resumes();
    engine.poll_reviews();
    // Messages the command line and the dispatch bot left for tasks (`duolo send`, approved plans).
    engine.deliver_inbox();
    let events = engine.poll_events();
    (view::snapshot(engine, projects_by_recent), events)
}

/// Writes each task's state from the snapshot to the live state file, for the command line (the dispatch bot's
/// `duolo status`); see `duolo_engine::dispatch::write_live`.
pub fn write_live(paths: &Paths, snapshot: &Snapshot) {
    let tasks = snapshot.projects.iter().flat_map(|p| &p.tasks).map(|task| {
        let live = duolo_engine::dispatch::LiveTask { state: task.state, reviewing: task.reviewing_since.is_some() };
        (duolo_core::TaskId(task.id), live)
    });
    if let Err(err) = duolo_engine::dispatch::write_live(paths, tasks) {
        eprintln!("live: {err:#}");
    }
}

/// Starts the plans the bot submitted that need no approval (see `duolo_engine::dispatch::start_pending`).
/// Called about once a second in a loop of its own: creating worktrees takes seconds.
pub fn start_plans(host: &HostState) {
    duolo_engine::dispatch::start_pending(&host.engine);
}

/// Runs due automations, patrols and the bot's wake-ups. Called every `duolo_engine::automation::CHECK_EVERY` in a
/// loop of its own: creating a task takes seconds and must not slow the snapshots.
pub fn run_due(host: &HostState) {
    duolo_engine::automation::run_due(&host.engine);
    duolo_engine::patrol::run_due(&host.engine);
    duolo_engine::wake::run_due(&host.engine);
}
