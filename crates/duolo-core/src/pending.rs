//! What waits for the user: plans to approve, Duolo Bot's question, tasks waiting for a choice, reviews waiting for a
//! decision. The same rule as the computer's sidebar and the phones' "N waiting for you" (mobile/contract/behavior.json,
//! `pending`); reminders use it to tell a new thing to confirm from one already reminded of.

use crate::TaskId;

/// One thing waiting for the user; [`Pending::key`] is the same id the phones use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Plan(u64),
    /// Duolo Bot's question, by when it asked.
    Ask(u64),
    Choice(TaskId),
    Review(TaskId),
}

impl Pending {
    pub fn key(self) -> String {
        match self {
            Self::Plan(id) => format!("plan-{id}"),
            Self::Ask(at) => format!("ask-{at}"),
            Self::Choice(task) => format!("choice-{}", task.0),
            Self::Review(task) => format!("review-{}", task.0),
        }
    }
}

/// A plan as the rule needs it.
#[derive(Debug, Clone, Copy)]
pub struct PlanFacts {
    pub id: u64,
    /// Unix milliseconds.
    pub created_at: u64,
    pub proposed: bool,
    /// Run by the bot on its own, nothing to approve.
    pub direct: bool,
}

/// A task as the rule needs it (Duolo Bot's own left out).
#[derive(Debug, Clone, Copy)]
pub struct TaskFacts {
    pub id: TaskId,
    /// Waits for the user: a choice it can read, or only its screen to answer from.
    pub prompt: bool,
    /// Its last review has a finding the writer declined and the user hasn't decided on ([`awaits_you`]), nor looked
    /// at as it is now and closed the review.
    pub deciding: bool,
}

/// A review finding the writer declined to fix and the user hasn't decided on yet.
pub fn awaits_you(open: bool, fixed: Option<bool>) -> bool {
    open && fixed == Some(false)
}

/// Plans waiting for approval, oldest first; then the bot's question; then tasks waiting for a choice; then reviews
/// waiting for a decision, both in the order given.
pub fn items(plans: &[PlanFacts], ask: Option<u64>, tasks: &[TaskFacts]) -> Vec<Pending> {
    let mut proposed: Vec<&PlanFacts> = plans.iter().filter(|p| p.proposed && !p.direct).collect();
    proposed.sort_by_key(|p| p.created_at);
    let mut out: Vec<Pending> = proposed.into_iter().map(|p| Pending::Plan(p.id)).collect();
    out.extend(ask.map(Pending::Ask));
    out.extend(tasks.iter().filter(|t| t.prompt).map(|t| Pending::Choice(t.id)));
    out.extend(tasks.iter().filter(|t| !t.prompt && t.deciding).map(|t| Pending::Review(t.id)));
    out
}

/// How many things one task's waiting keys are, the way [`items`] counts them: each plan and Duolo Bot's question on
/// its own; a task's choice or its review to decide on once (the choice first). `needs_you`: it waits for the user
/// on something without a key (a prompt only its screen shows), which counts once too. The app icon's number is the
/// sum over the tasks, on the computer and on phones alike.
pub fn count(needs_you: bool, keys: &[String]) -> usize {
    let kind = |k: &String| k.split('-').next().unwrap_or_default().to_string();
    let own = keys.iter().filter(|k| matches!(kind(k).as_str(), "plan" | "ask")).count();
    let task = keys.iter().any(|k| matches!(kind(k).as_str(), "prompt" | "review")) || (needs_you && own == 0);
    own + usize::from(task)
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn counts_each_plan_and_a_task_once() {
        let keys = |k: &[&str]| k.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        assert_eq!(count(true, &keys(&["plan-1", "plan-2", "ask-5"])), 3, "the bot's own, not its state on top");
        assert_eq!(count(false, &keys(&["review-2-1-0", "review-2-3-0"])), 1, "a review to decide on is one thing");
        assert_eq!(count(true, &keys(&["prompt-9", "review-2-1-0"])), 1);
        assert_eq!(count(true, &[]), 1, "a prompt only its screen shows");
        assert_eq!(count(false, &[]), 0);
    }

    /// The phones' cases, read from the same file.
    #[test]
    fn matches_the_contract() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mobile/contract/behavior.json");
        let contract: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        for case in contract["pending"]["cases"].as_array().unwrap() {
            let plans: Vec<PlanFacts> = case["plans"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| PlanFacts {
                    id: p["id"].as_u64().unwrap(),
                    created_at: p["createdAt"].as_u64().unwrap(),
                    proposed: p["status"] == "proposed",
                    direct: p["direct"].as_bool().unwrap_or(false),
                })
                .collect();
            let tasks: Vec<TaskFacts> = case["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| TaskFacts {
                    id: TaskId(t["id"].as_u64().unwrap()),
                    prompt: t["prompt"].as_bool().or(t["screen"].as_bool()).unwrap_or(false),
                    deciding: t["findings"].as_array().is_some_and(|f| {
                        f.iter().any(|f| {
                            awaits_you(f["open"].as_bool().unwrap(), f["fixed"].as_bool())
                                && f["looked"].as_bool() != Some(true)
                        })
                    }),
                })
                .collect();
            let ask = case.get("ask").and_then(|a| a["at"].as_u64());
            let out: Vec<String> = items(&plans, ask, &tasks).into_iter().map(Pending::key).collect();
            let want: Vec<String> =
                case["out"].as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect();
            assert_eq!(out, want, "{}", case["name"]);
        }
    }
}
