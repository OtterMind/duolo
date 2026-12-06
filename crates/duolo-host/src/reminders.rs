//! Derives the task states and pending bot decisions used by plugin reminders and phone notifications.

use crate::view::{Snapshot, TaskView};
use duolo_core::{wire::TaskState, TaskId};
use duolo_plugin_api::protocol::{NoticeKind, TaskStateEntry, TaskStates, TaskStatesKind};

/// A reminder a plugin asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notice {
    pub task: u64,
    pub state: TaskState,
    pub kind: NoticeKind,
}

/// Every task's state, as the task list shows it, for plugins (`task_states`). Duolo Bot counts as waiting for you while
/// a plan waits for approval or it asks you to pick (see [`bot_waiting`]), so the usual reminders cover it.
pub fn task_states(snapshot: &Snapshot, at: u64) -> TaskStates {
    let waiting = bot_waiting(snapshot).is_some();
    let tasks = tasks(snapshot)
        .map(|t| {
            let state = if waiting && Some(t.id) == snapshot.bot { TaskState::NeedsYou } else { t.state };
            TaskStateEntry { task: TaskId(t.id), state, automation: t.automation.is_some() }
        })
        .collect();
    TaskStates { kind: TaskStatesKind::TaskStates, at, tasks }
}

/// What Duolo Bot waits on you for, as a notification says it: the oldest plan to approve, or its question. Tasks it
/// dispatched that wait for you remind on their own.
pub fn bot_waiting(snapshot: &Snapshot) -> Option<String> {
    snapshot.bot?;
    if let Some(plan) = snapshot
        .plans
        .iter()
        .filter(|p| p.status == duolo_core::PlanStatus::Proposed && !p.direct)
        .min_by_key(|p| p.created_at)
    {
        return Some(duolo_core::tf("notify.botPlan", &[("title", &plan.title)]));
    }
    let ask = snapshot.bot_ask.as_ref()?;
    let question = if ask.question.is_empty() { ask.options.join(" / ") } else { ask.question.clone() };
    Some(duolo_core::tf("notify.botAsk", &[("question", &question)]))
}

pub fn tasks(snapshot: &Snapshot) -> impl Iterator<Item = &TaskView> {
    snapshot.projects.iter().flat_map(|p| &p.tasks)
}
