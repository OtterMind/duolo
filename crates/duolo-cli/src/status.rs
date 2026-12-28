//! `duolo status`：所有项目和任务现在怎么样，调度 bot 回答进度前先看这个。
//! 实时状态（在写、等你、审阅中）由桌面应用写下，应用没开时只有记在状态里的（审阅结论、方案）。

use std::collections::{BTreeMap, HashSet};

use duolo_core::text::{format_elapsed, now_secs};
use duolo_core::{t, tf, Automation, Decision, Plan, PlanStatus, Review, State, Task, TaskId, Verdict};
use duolo_engine::dispatch::LiveTask;
use duolo_engine::Engine;
use serde_json::{json, Value};

type Live = BTreeMap<TaskId, LiveTask>;

/// How many of the latest plans the JSON has whatever became of them.
const LATEST_PLANS: usize = 10;

/// 给人看的。
pub(crate) fn print(engine: &Engine, live: Option<&Live>) {
    let state = engine.state();
    if live.is_none() {
        println!("{}\n", t("cli.statusAppClosed"));
    }
    let now = now_secs();
    let mut any = false;
    for project in state.projects.iter().filter(|p| state.bot_project.as_ref() != Some(&p.id)) {
        println!("{}  {}", project.id, project.root.display());
        for task in state.tasks_of(&project.id) {
            any = true;
            let mut parts = vec![format!("#{:<4} {}", task.id.0, task.title)];
            if let Some(live) = live.and_then(|l| l.get(&task.id)) {
                parts.push(tf(&format!("state.{}", state_code(live)), &[("count", &issues(task))]));
            }
            parts.push(agents(engine, task));
            if let Some(review) = review_text(task, live.and_then(|l| l.get(&task.id)).is_some_and(|l| l.reviewing)) {
                parts.push(review);
            }
            if let Some(plan) = task.plan {
                parts.push(tf("cli.statusPlan", &[("plan", &plan)]));
            }
            parts.push(format_elapsed(now.saturating_sub(task.created_at)));
            println!("  {}", parts.join("  ·  "));
            if !task.branch.is_empty() {
                println!("        {}", task.branch);
            }
        }
    }
    if !any {
        println!("{}", t("cli.noTasks"));
    }
    print_plans(engine, true);
}

/// 方案：`waiting` 时只列还等批准的。
pub(crate) fn print_plans(engine: &Engine, waiting: bool) {
    let plans: Vec<_> = engine.state().plans.iter().filter(|p| !waiting || p.status == PlanStatus::Proposed).collect();
    if plans.is_empty() {
        if !waiting {
            println!("{}", t("cli.planNone"));
        }
        return;
    }
    println!();
    for plan in plans {
        let status = match plan.status {
            PlanStatus::Proposed => t("cli.planWaiting"),
            PlanStatus::Approved => t("cli.planApproved"),
            PlanStatus::Discarded => t("cli.planDiscarded"),
        };
        println!("{}  ·  {status}", tf("cli.planLine", &[("plan", &plan.id), ("title", &plan.title)]));
        for item in &plan.items {
            let target = match (item.created, item.task, &item.project) {
                (Some(task), _, _) | (None, Some(task), _) => format!("#{task}"),
                (None, None, Some(project)) => project.to_string(),
                _ => String::new(),
            };
            println!("  - {}  ({target})", item.title);
        }
        for a in &plan.automations {
            match a.remove {
                Some(id) => println!("  - {}", tf("cli.planAutomationRemove", &[("id", &id)])),
                None => println!("  - {}", tf("cli.planAutomationAdd", &[("name", &a.name), ("cron", &a.cron)])),
            }
        }
        // Actions: the title the action wrote, with the outcome once run.
        for a in &plan.actions {
            let title = engine
                .action(&a.kind)
                .map(|action| action.describe(engine.state(), &a.params).title)
                .unwrap_or_else(|_| a.kind.clone());
            match a.outcome.as_ref().filter(|o| !o.note.is_empty()) {
                Some(o) => println!("  - {title}  ({})", o.note),
                None => println!("  - {title}"),
            }
        }
    }
}

/// The plans worth reading with every status: waiting for approval, being started, with a task not archived yet, and
/// the latest few. A plan is kept for every request ever made, so all of them would soon be most of the output;
/// `duolo plan ls` lists them.
fn current_plans(state: &State) -> Vec<&Plan> {
    let tasks: HashSet<_> = state.tasks.iter().map(|task| task.id).collect();
    // By its items: a plan may go on with a task that another one made, or nobody's plan did.
    let open = |plan: &Plan| plan.items.iter().any(|i| i.created.or(i.task).is_some_and(|id| tasks.contains(&id)));
    let earlier = state.plans.len().saturating_sub(LATEST_PLANS);
    let kept = |(at, plan): &(usize, &Plan)| {
        *at >= earlier || plan.status == PlanStatus::Proposed || plan.starting || open(plan)
    };
    state.plans.iter().enumerate().filter(kept).map(|(_, plan)| plan).collect()
}

/// What the dispatch bot reads.
pub(crate) fn json(engine: &Engine, live: Option<&Live>) -> Value {
    let state = engine.state();
    let plans = current_plans(state);
    let agents: Vec<Value> = engine
        .available_agents()
        .iter()
        .filter(|p| p.is_installed())
        .map(|p| json!({ "id": p.id(), "name": p.name() }))
        .collect();
    let projects: Vec<Value> = state
        .projects
        .iter()
        .filter(|p| state.bot_project.as_ref() != Some(&p.id))
        .map(|p| {
            let tasks: Vec<Value> = state.tasks_of(&p.id).map(|task| task_json(task, live)).collect();
            let mut project = json!({ "id": p.id.0, "name": p.name, "root": p.root, "tasks": tasks });
            // A project of several repositories: their folders, for a plan's `repos` (one task across them).
            let repos = duolo_engine::project_repos(p);
            if repos.len() > 1 {
                project["repos"] = repos.iter().map(|r| json!(duolo_engine::repo_name(&p.root, r))).collect();
            }
            project
        })
        .collect();
    json!({
        "app_open": live.is_some(),
        "agents": agents,
        "default_writer": engine.default_writer().0,
        "default_reviewer": engine.default_reviewer().0,
        "projects": projects,
        "plans": plans,
        "older_plans": state.plans.len() - plans.len(),
        "automations": state.automations.iter().map(automation_json).collect::<Vec<_>>(),
    })
}

/// 一个定时任务和它最近几次执行的结果，`duolo automation show --json` 也用。
pub(crate) fn automation_json(a: &Automation) -> Value {
    json!({
        "id": a.id.0,
        "name": a.name,
        "cron": a.cron,
        "enabled": a.enabled,
        "next_run": a.next_run_at.map(duolo_engine::automation::local_time),
        "project": a.project.0,
        "task": a.task,
        "agent": a.agent.as_ref().map(|k| k.0.clone()),
        "prompt": a.prompt,
        "runs": a.runs.iter().rev().map(|r| json!({
            "scheduled_for": duolo_engine::automation::local_time(r.scheduled_for),
            "outcome": r.outcome,
            "result": r.result,
        })).collect::<Vec<_>>(),
    })
}

fn task_json(task: &Task, live: Option<&Live>) -> Value {
    let live = live.and_then(|l| l.get(&task.id));
    let writer = task.agents.iter().find(|a| a.role == duolo_core::AgentRole::Writer).map(|a| a.kind.0.clone());
    let mut value = task_fields(task, live, writer);
    // A multi-repo task: each repository's checkout, the main one first.
    if task.spans_repos() {
        value["folder"] = json!(task.folder());
        value["checkouts"] = task
            .checkouts()
            .iter()
            .map(|c| json!({ "name": c.name, "repo": c.repo, "branch": c.branch, "base": c.base, "worktree": c.worktree }))
            .collect();
    }
    value
}

fn task_fields(task: &Task, live: Option<&duolo_engine::dispatch::LiveTask>, writer: Option<String>) -> Value {
    json!({
        "id": task.id.0,
        "title": task.title,
        "state": live.map(state_code),
        "reviewing": live.map(|l| l.reviewing),
        "writer": writer,
        "reviewer": task.reviewer.as_ref().map(|k| k.0.clone()),
        "branch": task.branch,
        "base": task.base,
        "plan": task.plan,
        "created_at": task.created_at,
        "review": task.review.as_ref().map(review_json),
        "earlier_rounds": task.earlier_reviews.len(),
    })
}

fn review_json(r: &Review) -> Value {
    json!({
        "round": r.round.max(1),
        "ok": r.ok,
        "verdict": r.verdict().code(),
        "summary": r.summary(),
        "reviewer": r.reviewer.as_ref().map(|k| k.0.clone()),
        "reason": r.reason,
        "findings": r.findings,
        "open_findings": r.findings.iter().filter(|f| f.open()).count(),
        "overstepped": r.overstepped,
    })
}

fn state_code(live: &LiveTask) -> String {
    serde_json::to_value(live.state).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

fn issues(task: &Task) -> u32 {
    task.review.as_ref().map_or(0, |r| r.verdict().issues())
}

fn agents(engine: &Engine, task: &Task) -> String {
    let writer = task.agents.iter().find(|a| a.role == duolo_core::AgentRole::Writer);
    let mut text = writer.map(|a| engine.agents().name(&a.kind)).unwrap_or_default();
    if let Some(reviewer) = &task.reviewer {
        text.push_str(&format!(" → {}", engine.agents().name(reviewer)));
    }
    text
}

/// 审阅到了哪一步，和桌面侧边栏第二行一样的说法（`app/src/lib/format.ts` 的 `reviewState`）。
fn review_text(task: &Task, reviewing: bool) -> Option<String> {
    if reviewing {
        return Some(t("review.metaRunning"));
    }
    let r = task.review.as_ref()?;
    let n = |key: &str, n: usize| tf(key, &[("n", &n)]);
    let text = if !r.ok {
        t("review.metaFailed")
    } else if r.findings.is_empty() {
        match r.verdict() {
            Verdict::Pass => t("review.metaPass"),
            Verdict::Issues(count) => n("review.metaIssues", count as usize),
            Verdict::Rework => t("review.metaRework"),
            Verdict::Unknown => t("review.metaDone"),
        }
    } else if r.verdict() == Verdict::Rework && !r.findings.iter().any(|f| f.sent_at.is_some() || f.reply.is_some()) {
        t("review.metaRework")
    } else {
        // To fix: P0 and unverified possible blockers, and whatever else was handed back; the rest is optional.
        let todo = r
            .findings
            .iter()
            .filter(|f| f.open() && f.reply.is_none())
            .filter(|f| f.blocking() || f.sent_at.is_some() || f.decision == Some(Decision::MustFix))
            .count();
        let decide = r.findings.iter().filter(|f| f.open() && f.reply.as_ref().is_some_and(|x| !x.fixed)).count();
        if todo > 0 {
            n("review.metaIssues", todo)
        } else if decide > 0 {
            n("review.metaDecide", decide)
        } else if r.findings.iter().any(|f| f.reply.as_ref().is_some_and(|x| x.fixed)) {
            t("review.metaReplied")
        } else {
            t("review.metaSettled")
        }
    };
    Some(format!("{} ({})", text, tf("review.round", &[("n", &r.round.max(1))])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_has_the_plans_under_way_and_the_latest() {
        let mut state = State::default();
        for id in 1..=30 {
            let status = if id == 2 { "proposed" } else { "approved" };
            let plan = json!({ "id": id, "title": "Plan", "created_at": id, "items": [], "status": status });
            state.plans.push(serde_json::from_value(plan).unwrap());
        }
        state.plans[4].starting = true;
        let task = json!({
            "id": 1, "project": "shop", "title": "Fix the cart", "prompt": "", "branch": "", "base": "main",
            "worktree": "wt1", "created_at": 1, "agents": [], "plan": 8
        });
        state.tasks.push(serde_json::from_value(task).unwrap());
        // Made by one plan, continued by a later one; the task of a third is archived.
        for (at, item) in [
            (7, json!({ "title": "Fix", "prompt": "", "created": 1 })),
            (11, json!({ "title": "Test", "prompt": "", "task": 1, "created": 1 })),
            (13, json!({ "title": "Gone", "prompt": "", "created": 9 })),
        ] {
            state.plans[at].items.push(serde_json::from_value(item).unwrap());
        }
        let ids = |state: &State| current_plans(state).iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(&state), [vec![2, 5, 8, 12], (21..=30).collect()].concat());
        state.plans.truncate(3);
        assert_eq!(ids(&state), [1, 2, 3]);
    }
}
