//! Derives the task states and pending bot decisions used by plugin reminders and phone notifications.

use crate::live::{StatesReport, TaskStatus};
use crate::view::{PlanView, Snapshot, TaskView};
use duolo_core::pending::{self, PlanFacts};
use duolo_core::wire::{NoticeReason, TaskState};
use duolo_core::{tf, Risk, TaskId};
use duolo_plugin_api::protocol::{NoticeKind, TaskStateEntry, TaskStates, TaskStatesKind};

/// A reminder a plugin asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub task: u64,
    pub state: TaskState,
    pub kind: NoticeKind,
    /// The new waiting keys it is about ([`waiting`]); empty for a plain state change.
    pub keys: Vec<String>,
}

/// What a task waits on the user for, one key per thing, for reminders to tell a new thing from one they already
/// reminded of: Duolo Bot's plans to approve (`plan-<id>`) and question (`ask-<at>`), a task's choice to make
/// (`prompt-<event>`), and the review findings the writer declined, for the user to decide on (`review-<round>-<item>`).
/// The same things as "N waiting for you" (`duolo_core::pending`).
pub fn waiting(snapshot: &Snapshot, task: &TaskView) -> Vec<String> {
    if Some(task.id) == snapshot.bot {
        let plans: Vec<PlanFacts> = snapshot
            .plans
            .iter()
            .map(|p| PlanFacts {
                id: p.id,
                created_at: p.created_at,
                proposed: p.status == duolo_core::PlanStatus::Proposed,
                direct: p.direct,
            })
            .collect();
        return pending::items(&plans, snapshot.bot_ask.as_ref().map(|a| a.at), &[])
            .into_iter()
            .map(pending::Pending::key)
            .collect();
    }
    let mut keys = Vec::new();
    if let Some(waiting) = task.waiting.as_ref().filter(|_| task.state == TaskState::NeedsYou) {
        keys.push(format!("prompt-{}", waiting.seq));
    }
    if let Some(review) = &task.review {
        keys.extend(
            review
                .findings
                .iter()
                .filter(|f| pending::awaits_you(f.open, f.reply.as_ref().map(|r| r.fixed)))
                .map(|f| format!("review-{}-{}", review.round.max(1), f.id)),
        );
    }
    keys
}

/// Why a waiting key reminds.
pub fn reason_of(key: &str) -> NoticeReason {
    match key.split('-').next() {
        Some("plan") => NoticeReason::Plan,
        Some("ask") => NoticeReason::Ask,
        Some("review") => NoticeReason::Decide,
        _ => NoticeReason::Prompt,
    }
}

/// A reminder about new waiting keys, worded: what it is, the line to show, and what a phone needs to act on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worded {
    pub reason: NoticeReason,
    /// Duolo Bot's name for its plans and questions; the task's title otherwise (None).
    pub title: Option<String>,
    pub text: String,
    pub plan: Option<u64>,
    pub plan_safe: bool,
    pub round: u32,
}

/// Words a reminder about `keys` (the first one says what it is; more are counted). None for no keys, or when what
/// they name is gone.
pub fn word(snapshot: &Snapshot, task: &TaskView, keys: &[String]) -> Option<Worded> {
    let first = keys.first()?;
    let (kind, rest) = first.split_once('-')?;
    let mut worded = Worded {
        reason: reason_of(first),
        title: None,
        text: String::new(),
        plan: None,
        plan_safe: false,
        round: 0,
    };
    match kind {
        "plan" => {
            let id: u64 = rest.parse().ok()?;
            let plan = snapshot.plans.iter().find(|p| p.id == id)?;
            worded.title = Some(duolo_core::t("bot.name"));
            worded.text = tf("notify.botPlan", &[("title", &plan.title)]);
            worded.plan = Some(id);
            worded.plan_safe = plan_safe(plan);
        }
        "ask" => {
            let ask = snapshot.bot_ask.as_ref()?;
            let question = if ask.question.is_empty() { ask.options.join(" / ") } else { ask.question.clone() };
            worded.title = Some(duolo_core::t("bot.name"));
            worded.text = tf("notify.botAsk", &[("question", &question)]);
        }
        "review" => {
            let review = task.review.as_ref()?;
            let count = keys.iter().filter(|k| k.starts_with("review-")).count();
            let agent = review.reviewer.as_ref().map_or(&task.reviewer.name, |r| &r.name);
            worded.text = tf("notify.reviewDecide", &[("agent", agent), ("count", &count)]);
            worded.round = review.round.max(1);
            return Some(worded);
        }
        _ => worded.text = task.waiting.as_ref().map(|w| w.question.clone()).unwrap_or_else(|| task.last.clone()),
    }
    if keys.len() > 1 {
        worded.text = tf("notify.more", &[("text", &worded.text), ("count", &(keys.len() - 1))]);
    }
    Some(worded)
}

/// A plan that only reads or does what can be undone: no task to create or continue, no automation, every action's
/// risk known and `read` or `reversible`. Only such a plan may be approved without opening it.
pub fn plan_safe(plan: &PlanView) -> bool {
    plan.items.is_empty()
        && plan.automations.is_empty()
        && !plan.actions.is_empty()
        && plan.actions.iter().all(|a| matches!(a.risk, Some(Risk::Read | Risk::Reversible)))
}

/// Every task's state, as the task list shows it, for plugins (`task_states`). Duolo Bot counts as waiting for you while
/// a plan waits for approval or it asks you to pick (see [`bot_waiting`]), so the usual reminders cover it.
pub fn task_states(snapshot: &Snapshot, remote: &[(String, StatesReport)], at: u64) -> TaskStates {
    let waiting = bot_waiting(snapshot).is_some();
    let mut tasks: Vec<TaskStateEntry> = tasks(snapshot)
        .map(|t| {
            let state = if waiting && Some(t.id) == snapshot.bot { TaskState::NeedsYou } else { t.state };
            TaskStateEntry {
                task: TaskId(t.id),
                state,
                automation: t.automation.is_some(),
                waiting: self::waiting(snapshot, t),
            }
        })
        .collect();
    // The remote hosts' tasks too, in the desktop's numbering, so the same reminders cover them.
    for (host, report) in remote {
        tasks.extend(report.tasks.iter().map(|t| TaskStateEntry {
            task: TaskId(crate::hosts::remote_task(host, t.id)),
            state: t.state,
            automation: t.automation,
            waiting: t.waiting.clone(),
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

/// A push to the phone for a remote host's task. What it waits for is worded by the host (`TaskStatus::text`); an
/// older host doesn't, and its tasks are reminded of by their state alone.
pub fn remote_notice(remote: &[(String, StatesReport)], notice: &Notice) -> Option<duolo_core::wire::Notice> {
    let (host, t) = remote_task(remote, notice.task)?;
    let worded = notice.keys.first().filter(|_| !t.text.is_empty());
    Some(duolo_core::wire::Notice {
        task: TaskId(notice.task),
        project: crate::hosts::remote_project(host, &t.project),
        title: t.title.clone(),
        untitled: t.untitled,
        state: notice.state,
        issues: t.issues,
        text: if worded.is_some() { t.text.clone() } else { t.last.clone() },
        reason: worded.map_or_else(|| NoticeReason::of_state(notice.state), |k| reason_of(k)).code().into(),
        ..Default::default()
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
        Notice { task, state, kind, keys: vec![] }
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
            waiting: vec![],
            text: String::new(),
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
