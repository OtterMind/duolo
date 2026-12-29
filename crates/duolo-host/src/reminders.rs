//! Derives the task states and pending bot decisions used by plugin reminders and phone notifications.

use crate::live::{StatesReport, TaskStatus};
use crate::view::{AccountNoteView, PlanView, Snapshot, TaskView};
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
/// (`prompt-<event>`), and the review findings the writer declined, for the user to decide on
/// (`review-<round>-<item>-<revision>`, which every reply moves on: declined again after "fix it anyway" is a new thing
/// to decide), unless the user looked at them as they are and closed the review; and its agent waiting for usage to
/// come back (`quota-<event>`) or that couldn't start after switching accounts (`restart-<event>`).
/// The same things as "N waiting for you" (`duolo_core::pending`), and phones get them as `TaskOverview::waiting`.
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
    keys.extend(account_wait(task));
    if let Some(review) = &task.review {
        keys.extend(
            review
                .findings
                .iter()
                .filter(|f| pending::awaits_you(f.open, f.reply.as_ref().map(|r| r.fixed)) && !f.looked)
                .map(|f| format!("review-{}-{}-{}", review.round.max(1), f.id, f.revision)),
        );
    }
    keys
}

fn account_wait(task: &TaskView) -> Option<String> {
    match &task.account_note {
        Some(AccountNoteView::Waiting { seq, .. }) => Some(format!("quota-{seq}")),
        Some(AccountNoteView::Failed { seq, .. }) => Some(format!("restart-{seq}")),
        _ => None,
    }
}

/// The bot's account picker also needs its active wait, without adding an item to its approvals or reminders.
pub fn phone_waiting(snapshot: &Snapshot, task: &TaskView) -> Vec<String> {
    let mut keys = waiting(snapshot, task);
    if Some(task.id) == snapshot.bot {
        keys.extend(account_wait(task));
    }
    keys
}

/// Why a waiting key reminds.
pub fn reason_of(key: &str) -> NoticeReason {
    match key.split('-').next() {
        Some("plan") => NoticeReason::Plan,
        Some("ask") => NoticeReason::Ask,
        Some("review") => NoticeReason::Decide,
        Some("quota") => NoticeReason::Quota,
        Some("restart") => NoticeReason::Crashed,
        _ => NoticeReason::Prompt,
    }
}

/// A reminder about waiting keys, worded: what it is, the line to show, and what a phone needs to act on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worded {
    pub reason: NoticeReason,
    /// Duolo Bot's name for its plans and questions; the task's title otherwise (None).
    pub title: Option<String>,
    pub text: String,
    pub plan: Option<u64>,
    pub plan_safe: bool,
    pub round: u32,
    /// The keys it is about.
    pub keys: Vec<String>,
}

/// Words each thing `keys` name on its own (a review's findings together), so each keeps its reason and what a phone
/// acts on, and a phone's preferences can leave one out. What they name that is gone is left out.
pub fn word_each(snapshot: &Snapshot, task: &TaskView, keys: &[String]) -> Vec<Worded> {
    let reviews: Vec<String> = keys.iter().filter(|k| k.starts_with("review-")).cloned().collect();
    let mut out = Vec::new();
    for key in keys {
        let Some((kind, rest)) = key.split_once('-') else { continue };
        let mut worded = Worded {
            reason: reason_of(key),
            title: None,
            text: String::new(),
            plan: None,
            plan_safe: false,
            round: 0,
            keys: vec![key.clone()],
        };
        match kind {
            "plan" => {
                let Some(plan) = rest.parse().ok().and_then(|id: u64| snapshot.plans.iter().find(|p| p.id == id))
                else {
                    continue;
                };
                worded.title = Some(duolo_core::t("bot.name"));
                worded.text = tf("notify.botPlan", &[("title", &plan.title)]);
                worded.plan = Some(plan.id);
                worded.plan_safe = plan_safe(plan);
            }
            "ask" => {
                let Some(ask) = snapshot.bot_ask.as_ref() else { continue };
                let question = if ask.question.is_empty() { ask.options.join(" / ") } else { ask.question.clone() };
                worded.title = Some(duolo_core::t("bot.name"));
                worded.text = tf("notify.botAsk", &[("question", &question)]);
            }
            "review" => {
                let Some(review) = task.review.as_ref().filter(|_| reviews.first() == Some(key)) else { continue };
                let agent = review.reviewer.as_ref().map_or(&task.reviewer.name, |r| &r.name);
                worded.text = tf("notify.reviewDecide", &[("agent", agent), ("count", &reviews.len())]);
                worded.round = review.round.max(1);
                worded.keys.clone_from(&reviews);
            }
            "quota" => {
                let Some(AccountNoteView::Waiting { agent, until, choose, signed_out, .. }) = &task.account_note else {
                    continue;
                };
                let agent = agent_name(snapshot, agent);
                let left = until.map(|at| at.saturating_sub(duolo_core::text::now_secs() * 1000) / 60_000);
                worded.text = match left {
                    _ if *choose => tf("accountNote.choose", &[("agent", &agent)]),
                    _ if *signed_out => tf("accountNote.waitingSignedOut", &[("agent", &agent)]),
                    Some(minutes) if minutes >= 60 => {
                        tf("notify.quotaWaitHours", &[("agent", &agent), ("count", &minutes.div_ceil(60))])
                    }
                    Some(minutes) => tf("notify.quotaWaitMinutes", &[("agent", &agent), ("count", &minutes.max(1))]),
                    None => tf("notify.quotaWait", &[("agent", &agent)]),
                };
            }
            "restart" => {
                let Some(AccountNoteView::Failed { agent, .. }) = &task.account_note else { continue };
                worded.text = tf("notify.restartFailed", &[("agent", &agent_name(snapshot, agent))]);
            }
            _ => worded.text = task.waiting.as_ref().map(|w| w.question.clone()).unwrap_or_else(|| task.last.clone()),
        }
        out.push(worded);
    }
    out
}

/// One reminder for several things: the first says what it is, the rest are counted. Only a reminder about a single
/// plan may approve it from the lock screen.
pub fn merge(mut each: Vec<Worded>) -> Option<Worded> {
    let rest = each.split_off(1.min(each.len()));
    let mut first = each.pop()?;
    if !rest.is_empty() {
        first.text = tf("notify.more", &[("text", &first.text), ("count", &rest.len())]);
        first.plan_safe = false;
        first.keys.extend(rest.into_iter().flat_map(|w| w.keys));
    }
    Some(first)
}

/// Words a reminder about `keys` ([`word_each`], then [`merge`]). None for no keys, or when what they name is gone.
pub fn word(snapshot: &Snapshot, task: &TaskView, keys: &[String]) -> Option<Worded> {
    merge(word_each(snapshot, task, keys))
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

/// Sets what each remote host's task in `overview` waits for to what its host last reported (`remote`). False when the
/// overview's share of a host is older than its report (a task it doesn't have yet, or in another state): phones then
/// mustn't withdraw notifications by it, which those tasks may still be true for.
pub fn wait_as_reported(overview: &mut duolo_core::wire::Overview, remote: &[(String, StatesReport)]) -> bool {
    for task in overview.tasks.iter_mut().filter(|t| t.host.is_some()) {
        if let Some((_, reported)) = remote_task(remote, task.id.0) {
            task.waiting.clone_from(&reported.waiting);
        }
    }
    remote.iter().all(|(host, report)| {
        report.tasks.iter().all(|reported| {
            let id = crate::hosts::remote_task(host, reported.id);
            overview.tasks.iter().any(|t| t.id.0 == id && t.state == reported.state)
        })
    })
}

/// A remote host's task by its number in the desktop's numbering.
pub fn remote_task(remote: &[(String, StatesReport)], task: u64) -> Option<(&str, &TaskStatus)> {
    remote.iter().find_map(|(host, report)| {
        report.tasks.iter().find(|t| crate::hosts::remote_task(host, t.id) == task).map(|t| (host.as_str(), t))
    })
}

/// A push to the phone for a remote host's task. What it waits for is worded by the host, each thing on its own
/// (`TaskStatus::worded`), and merged here as for the desktop's own tasks; a host before that words them all at once
/// (`TaskStatus::text`), and an older one not at all: its tasks are reminded of by their state alone. Its plans are only
/// opened from a push, never approved: plan numbers are the host's own (docs/design/mobile-architecture-rules.md,
/// rule 3).
pub fn remote_notice(remote: &[(String, StatesReport)], notice: &Notice) -> Option<duolo_core::wire::Notice> {
    let (host, t) = remote_task(remote, notice.task)?;
    let base = duolo_core::wire::Notice {
        task: TaskId(notice.task),
        project: crate::hosts::remote_project(host, &t.project),
        title: t.title.clone(),
        untitled: t.untitled,
        state: notice.state,
        issues: t.issues,
        ..Default::default()
    };
    let each = t
        .worded
        .iter()
        .filter_map(|w| {
            let keys: Vec<_> = w.keys.iter().filter(|k| notice.keys.contains(k)).cloned().collect();
            let reason = reason_of(keys.first()?);
            let text = if reason == NoticeReason::Decide && keys.len() < w.keys.len() {
                tf("notify.reviewDecide", &[("agent", &t.reviewer), ("count", &keys.len())])
            } else {
                w.text.clone()
            };
            Some(Worded { reason, title: w.title.clone(), text, plan: None, plan_safe: false, round: w.round, keys })
        })
        .collect();
    if let Some(worded) = merge(each) {
        return Some(duolo_core::wire::Notice {
            untitled: base.untitled && worded.title.is_none(),
            title: worded.title.unwrap_or(base.title.clone()),
            text: worded.text,
            reason: worded.reason.code().into(),
            round: worded.round,
            keys: worded.keys,
            ..base
        });
    }
    let worded = notice.keys.first().filter(|_| t.worded.is_empty() && !t.text.is_empty());
    let reviewed =
        matches!(notice.state, TaskState::Issues | TaskState::ReviewFailed | TaskState::Passed | TaskState::Reviewed);
    Some(duolo_core::wire::Notice {
        text: if worded.is_some() { t.text.clone() } else { t.last.clone() },
        reason: worded.map_or_else(|| NoticeReason::of_state(notice.state), |k| reason_of(k)).code().into(),
        round: if reviewed && worded.is_none() { t.round } else { 0 },
        keys: if worded.is_some() { notice.keys.clone() } else { Vec::new() },
        ..base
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

/// An agent's name by its plugin id, as the snapshot's tasks show it.
fn agent_name(snapshot: &Snapshot, kind: &str) -> String {
    tasks(snapshot)
        .flat_map(|t| &t.agents)
        .find(|a| a.kind == kind)
        .map_or_else(|| kind.to_string(), |a| a.name.clone())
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
            worded: vec![],
            round: 0,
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
            scratch_project: None,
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

    /// A host words each thing on its own: a push names the new one with its own words and reason, not the first thing
    /// the task waits for, and approving a remote plan is never offered.
    #[test]
    fn a_remote_push_says_what_is_new() {
        let mut remote = ubuntu();
        let task = &mut remote[0].1.tasks[0];
        let words = |key: &str, text: &str| crate::live::KeyWords {
            keys: vec![key.into()],
            title: Some("Duolo Bot".into()),
            text: text.into(),
            round: 0,
        };
        task.waiting = vec!["plan-1".into(), "ask-7".into()];
        task.worded = vec![words("plan-1", "Approve the export plan"), words("ask-7", "Merge #12 now?")];
        let id = crate::hosts::remote_task("wsl:Ubuntu", 3);
        let ask =
            Notice { task: id, state: TaskState::NeedsYou, kind: NoticeKind::NeedsYou, keys: vec!["ask-7".into()] };
        let push = remote_notice(&remote, &ask).unwrap();
        assert_eq!((push.text.as_str(), push.reason.as_str()), ("Merge #12 now?", "ask"));
        assert_eq!(push.keys, vec!["ask-7".to_string()]);
        let both = Notice { keys: vec!["plan-1".into(), "ask-7".into()], ..ask };
        let push = remote_notice(&remote, &both).unwrap();
        assert_eq!(push.reason, "plan");
        assert_eq!((push.plan, push.plan_safe), (None, false));
        assert_eq!(push.keys.len(), 2);
    }

    /// A host's tasks in the phones' overview wait for what the host last reported, the same report the pushes
    /// came from, not an older overview part.
    #[test]
    fn remote_tasks_wait_as_reported() {
        let mut remote = ubuntu();
        remote[0].1.tasks[0].waiting = vec!["prompt-5".into()];
        let id = crate::hosts::remote_task("wsl:Ubuntu", 3);
        let mut overview: duolo_core::wire::Overview = serde_json::from_value(serde_json::json!({
            "rev": 1,
            "tasks": [{
                "id": id, "project": "p", "host": "Ubuntu", "title": "Fix", "status": "idle", "state": "needs_you",
                "writer": { "kind": "k", "name": "K" }, "reviewer": { "kind": "k", "name": "K" }, "updatedAt": 1,
                "waiting": ["prompt-4"]
            }, {
                "id": 3, "project": "p", "title": "Mine", "status": "idle", "state": "needs_you",
                "writer": { "kind": "k", "name": "K" }, "reviewer": { "kind": "k", "name": "K" }, "updatedAt": 1,
                "waiting": ["prompt-9"]
            }]
        }))
        .unwrap();
        assert!(wait_as_reported(&mut overview, &remote));
        assert_eq!(overview.tasks[0].waiting, vec!["prompt-5".to_string()]);
        assert_eq!(overview.tasks[1].waiting, vec!["prompt-9".to_string()], "this computer's own as they are");
        // Older than the report: the task in another state, or not there yet.
        overview.tasks[0].state = TaskState::Writing;
        assert!(!wait_as_reported(&mut overview, &remote));
        overview.tasks.remove(0);
        assert!(!wait_as_reported(&mut overview, &remote));
    }
}
