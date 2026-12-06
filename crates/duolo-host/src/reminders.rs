//! Derives the task states and pending bot decisions used by plugin reminders and phone notifications.

use crate::live::{StatesReport, TaskStatus};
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
pub fn task_states(snapshot: &Snapshot, remote: &[(String, StatesReport)], at: u64) -> TaskStates {
    let waiting = bot_waiting(snapshot).is_some();
    let mut tasks: Vec<TaskStateEntry> = tasks(snapshot)
        .map(|t| {
            let state = if waiting && Some(t.id) == snapshot.bot { TaskState::NeedsYou } else { t.state };
            TaskStateEntry { task: TaskId(t.id), state, automation: t.automation.is_some() }
        })
        .collect();
    // The remote hosts' tasks too, in the desktop's numbering, so the same reminders cover them.
    for (host, report) in remote {
        tasks.extend(report.tasks.iter().map(|t| TaskStateEntry {
            task: TaskId(crate::hosts::remote_task(host, t.id)),
            state: t.state,
            automation: t.automation,
        }));
    }
    TaskStates { kind: TaskStatesKind::TaskStates, at, tasks }
}

/// A remote host's task by its number in the desktop's numbering.
pub fn remote_task(remote: &[(String, StatesReport)], task: u64) -> Option<(&str, &TaskStatus)> {
    remote.iter().find_map(|(host, report)| {
        report.tasks.iter().find(|t| crate::hosts::remote_task(host, t.id) == task).map(|t| (host.as_str(), t))
    })
}

/// A push to the phone for a remote host's task.
pub fn remote_notice(remote: &[(String, StatesReport)], notice: &Notice) -> Option<duolo_core::wire::Notice> {
    let (host, t) = remote_task(remote, notice.task)?;
    Some(duolo_core::wire::Notice {
        task: TaskId(notice.task),
        project: crate::hosts::remote_project(host, &t.project),
        title: t.title.clone(),
        untitled: t.untitled,
        state: notice.state,
        issues: t.issues,
        text: t.last.clone(),
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(task: u64, state: TaskState, kind: NoticeKind) -> Notice {
        Notice { task, state, kind }
    }

    fn ubuntu() -> Vec<(String, StatesReport)> {
        let task = TaskStatus {
            id: 3,
            project: "shop".into(),
            title: "Fix the cart".into(),
            untitled: false,
            state: TaskState::NeedsYou,
            automation: false,
            issues: 0,
            writer: "W".into(),
            reviewer: "R".into(),
            last: "Run the tests?".into(),
        };
        vec![("wsl:Ubuntu".into(), StatesReport { tasks: vec![task], running: 0, needs_input: 1, live: 1 })]
    }

    /// A WSL host's tasks get the same reminders: plugins see their states in the desktop's numbering, and a
    /// reminder for one becomes a phone push with its title and last words (Orca #57733: phones saw nothing of them).
    #[test]
    fn remote_tasks_are_reminded_too() {
        let id = crate::hosts::remote_task("wsl:Ubuntu", 3);
        let snapshot = Snapshot {
            projects: vec![],
            projects_by_recent: false,
            automations: vec![],
            automations_project: None,
            bot: None,
            bot_project: None,
            dispatch: false,
            plans: vec![],
            bot_ask: None,
            running: 0,
            needs_input: 0,
        };
        let states = task_states(&snapshot, &ubuntu(), 1);
        assert!(states.tasks.iter().any(|t| t.task == TaskId(id) && t.state == TaskState::NeedsYou));
        let push = remote_notice(&ubuntu(), &notice(id, TaskState::NeedsYou, NoticeKind::NeedsYou)).unwrap();
        assert_eq!(push.task, TaskId(id));
        assert_eq!(push.project, crate::hosts::remote_project("wsl:Ubuntu", "shop"));
        assert_eq!((push.title.as_str(), push.text.as_str()), ("Fix the cart", "Run the tests?"));
        assert_eq!(remote_notice(&ubuntu(), &notice(3, TaskState::NeedsYou, NoticeKind::NeedsYou)), None);
    }
}
