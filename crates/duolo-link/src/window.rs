//! What phones reading [`feature::phone::OVERVIEW_WINDOW`] get (docs/design/overview-size.md): a bounded window of
//! the overview, each row cut to what the list shows, and the rest in pages they ask for. Everything here is worked
//! out from the whole overview, so every such phone gets the same window of it.

use std::collections::{BTreeMap, HashMap, HashSet};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use duolo_core::wire::{
    feature, Overview, OverviewPatch, PlanOverview, ReviewBrief, RowVersion, TaskCursor, TaskOverview, TaskState,
};
use duolo_core::TaskId;
use sha2::{Digest, Sha256};

/// Tasks in the window: all that need the user or are at work, then the latest, up to this many.
pub const WINDOW_ROWS: usize = 60;
/// The window's tasks at most, serialized: the oldest of the latest go first past it.
pub const WINDOW_BYTES: usize = 64 * 1024;
/// A page of older tasks or plans when the phone doesn't say, and at most.
pub const PAGE_ROWS: usize = 40;
pub const MAX_PAGE_ROWS: usize = 100;
/// A page's rows at most, serialized (always one at least).
pub const PAGE_BYTES: usize = 64 * 1024;
/// Plans in the window besides those waiting for approval: the latest.
const WINDOW_PLANS: usize = 10;
/// An automation's runs in the window (newest first): the phone shows three.
const WINDOW_RUNS: usize = 3;
/// An automation's prompt in the window: phones don't show it, so a little is enough to tell it by.
const AUTOMATION_PROMPT_CHARS: usize = 200;
/// The whole window at most, serialized: past it (many plans or automations), only the plans waiting for approval
/// stay, then the latest tasks go, oldest first, until it fits.
const VIEW_BYTES: usize = crate::desk::MAX_PLAIN;
/// A task's last message, or a run's summary, in the window: its first sentence, at most this long.
const EXCERPT_CHARS: usize = 120;
/// What is kept of a last message whose first sentence is empty (only code), so it isn't taken for none.
const NO_EXCERPT_CHARS: usize = 200;

/// Whether the phone reads windows.
pub fn reads_windows(features: &[String]) -> bool {
    features.iter().any(|f| f == feature::phone::OVERVIEW_WINDOW)
}

/// A task's version: a hash of it as the computer has it, so it changes whenever anything of it does, the parts cut
/// from its row included.
pub fn row_version(task: &TaskOverview) -> String {
    let json = serde_json::to_vec(task).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(&Sha256::digest(&json)[..9])
}

/// The first sentence of some Markdown, without its formatting: the rule phones use for a row's second line
/// (`Excerpt.first`, samples in mobile/contract/behavior.json `preview`).
pub fn excerpt(markdown: &str) -> String {
    let mut code = false;
    for raw in markdown.lines() {
        let line = raw.trim();
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        if code || line.is_empty() {
            continue;
        }
        let mut line = line.to_string();
        while let Some(rest) = strip_marker(&line) {
            line = rest;
        }
        let mut line = strip_links(&line);
        for mark in ["**", "`", "~~"] {
            line = line.replace(mark, "");
        }
        if line.is_empty() {
            continue;
        }
        return first_sentence(&line).to_string();
    }
    String::new()
}

/// A line without the Markdown marker it starts with (`#`, `>`, a bullet or a number, then a space), if it has one.
fn strip_marker(line: &str) -> Option<String> {
    let rest = if let Some(hashes) = line.strip_prefix('#') {
        let more = hashes.len() - hashes.trim_start_matches('#').len();
        (more < 6).then(|| hashes.trim_start_matches('#'))?
    } else if let Some(rest) = line.strip_prefix(['>', '-', '*', '+']) {
        rest
    } else {
        let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits == 0 {
            return None;
        }
        line[digits..].strip_prefix(['.', ')'])?
    };
    let spaces = rest.len() - rest.trim_start().len();
    (spaces > 0).then(|| rest[spaces..].to_string())
}

/// `[text](url)` as `text`.
fn strip_links(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let link = after.find(']').filter(|&close| close > 0).and_then(|close| {
            let target = after[close + 1..].strip_prefix('(')?;
            let end = target.find(')')?;
            Some((close, close + 2 + end + 1))
        });
        match link {
            Some((close, skip)) => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..close]);
                rest = &after[skip..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Up to the first `。！？`, or `.!?` followed by a space.
fn first_sentence(line: &str) -> &str {
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let end = at + c.len_utf8();
        match c {
            '。' | '！' | '？' => return &line[..end],
            '.' | '!' | '?' if chars.peek().is_some_and(|(_, next)| next.is_whitespace()) => return &line[..end],
            _ => {}
        }
    }
    line
}

fn cut(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

/// The task as a window's row: its last message's first sentence, its review's findings counted, its version.
pub fn row(task: &TaskOverview) -> TaskOverview {
    let mut row = task.clone();
    row.v = row_version(task);
    let first = excerpt(&task.last);
    row.last = if first.is_empty() && !task.last.trim().is_empty() {
        cut(&task.last, NO_EXCERPT_CHARS)
    } else {
        cut(&first, EXCERPT_CHARS)
    };
    if let Some(review) = row.review.as_mut().filter(|r| !r.findings.is_empty()) {
        let waiting = review.findings.iter().filter(|f| f.open && f.fixed == Some(false));
        review.brief = Some(ReviewBrief {
            findings: review.findings.len() as u32,
            waiting: waiting.clone().count() as u32,
            unlooked: waiting.filter(|f| !f.looked).count() as u32,
            answered: review.findings.iter().any(|f| f.fixed.is_some()),
        });
        review.findings.clear();
    }
    row
}

/// Needs the user, or is at work: always in the window, whatever its age.
pub(crate) fn active(task: &TaskOverview) -> bool {
    matches!(
        task.state,
        TaskState::NeedsYou
            | TaskState::Issues
            | TaskState::ReviewFailed
            | TaskState::Crashed
            | TaskState::Writing
            | TaskState::Reviewing
    ) || task.prompt.is_some()
        || task.reviewing_since.is_some()
        || !task.waiting.is_empty()
}

fn serialized(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |b| b.len())
}

/// The plans in the window: those waiting for approval and the latest, in the overview's order.
fn window_plans(overview: &Overview) -> Vec<&PlanOverview> {
    let mut latest: Vec<&PlanOverview> = overview.plans.iter().collect();
    latest.sort_by_key(|p| std::cmp::Reverse((p.created_at, p.id)));
    let kept: HashSet<u64> = latest.iter().take(WINDOW_PLANS).map(|p| p.id).collect();
    overview.plans.iter().filter(|p| p.status == "proposed" || kept.contains(&p.id)).collect()
}

/// The tasks in the window, by their place in the overview.
fn window_tasks(overview: &Overview) -> Vec<usize> {
    let plans = window_plans(overview);
    // A plan's progress and an automation's last runs are read from their tasks.
    let mut wanted: HashSet<TaskId> = overview.bot.into_iter().collect();
    for plan in &plans {
        wanted.extend(plan.items.iter().flat_map(|i| i.task.into_iter().chain(i.created)));
    }
    for automation in &overview.automations {
        wanted.extend(automation.task);
        wanted.extend(automation.runs.iter().take(WINDOW_RUNS).filter_map(|r| r.task));
    }
    let tasks = &overview.tasks;
    let needed = |i: usize| active(&tasks[i]) || wanted.contains(&tasks[i].id);
    let mut chosen: Vec<usize> = (0..tasks.len()).filter(|&i| needed(i)).collect();
    let mut latest: Vec<usize> = (0..tasks.len()).filter(|&i| !needed(i)).collect();
    latest.sort_by_key(|&i| std::cmp::Reverse((tasks[i].updated_at, tasks[i].id.0)));
    chosen.extend(latest.into_iter().take(WINDOW_ROWS.saturating_sub(chosen.len())));
    // Too big still: the oldest go first, the bot last of all.
    let mut bytes: usize = chosen.iter().map(|&i| serialized(&row(&tasks[i]))).sum();
    if bytes > WINDOW_BYTES {
        chosen.sort_by_key(|&i| (Some(tasks[i].id) == overview.bot, needed(i), tasks[i].updated_at));
        let mut keep = chosen.len();
        for &i in &chosen {
            if bytes <= WINDOW_BYTES || keep == 1 {
                break;
            }
            bytes -= serialized(&row(&tasks[i]));
            keep -= 1;
        }
        chosen.drain(..chosen.len() - keep);
    }
    chosen.sort_unstable();
    chosen
}

/// The window of the whole overview.
pub fn view(overview: &Overview) -> Overview {
    let chosen = window_tasks(overview);
    let mut older: BTreeMap<String, u32> = BTreeMap::new();
    let picked: HashSet<usize> = chosen.iter().copied().collect();
    for (i, task) in overview.tasks.iter().enumerate() {
        if !picked.contains(&i) {
            *older.entry(task.project.clone()).or_default() += 1;
        }
    }
    let plans: Vec<PlanOverview> = window_plans(overview).into_iter().cloned().collect();
    let mut view = Overview {
        tasks: chosen.iter().map(|&i| row(&overview.tasks[i])).collect(),
        older_plans: (overview.plans.len() - plans.len()) as u32,
        plans,
        older: Some(older),
        ..overview.clone()
    };
    for project in &mut view.projects {
        project.branches.clear();
    }
    for automation in &mut view.automations {
        automation.runs.truncate(WINDOW_RUNS);
        automation.prompt = cut(&automation.prompt, AUTOMATION_PROMPT_CHARS);
        for run in &mut automation.runs {
            run.summary = cut(&excerpt(&run.summary), EXCERPT_CHARS);
        }
    }
    fit_view(&mut view, overview.bot);
    view
}

/// Keeps the window within [`VIEW_BYTES`] whatever else it holds: the plans not waiting for approval go first (they are
/// read with the history), then the latest tasks that don't need the user, oldest first.
fn fit_view(view: &mut Overview, bot: Option<TaskId>) {
    if serialized(view) <= VIEW_BYTES {
        return;
    }
    let before = view.plans.len();
    view.plans.retain(|p| p.status == "proposed");
    view.older_plans += (before - view.plans.len()) as u32;
    let mut size = serialized(view);
    while size > VIEW_BYTES {
        let Some(i) = (0..view.tasks.len())
            .filter(|&i| Some(view.tasks[i].id) != bot && !active(&view.tasks[i]))
            .min_by_key(|&i| (view.tasks[i].updated_at, view.tasks[i].id.0))
        else {
            break;
        };
        let task = view.tasks.remove(i);
        size -= serialized(&task);
        *view.older.get_or_insert_with(BTreeMap::new).entry(task.project).or_default() += 1;
    }
}

/// Tasks left out of the window, newest first, after `before`; `project` only that project's. A page holds
/// `limit` rows ([`PAGE_ROWS`] when 0, [`MAX_PAGE_ROWS`] at most) and [`PAGE_BYTES`], one at least. Returns them
/// and whether there are more.
pub fn task_page(
    overview: &Overview,
    project: Option<&str>,
    before: Option<TaskCursor>,
    limit: u32,
) -> (Vec<TaskOverview>, bool) {
    // What the window sent left out, whatever left it out.
    let window: HashSet<TaskId> = view(overview).tasks.iter().map(|t| t.id).collect();
    let mut left: Vec<&TaskOverview> = overview
        .tasks
        .iter()
        .filter(|t| !window.contains(&t.id))
        .filter(|t| project.is_none_or(|p| t.project == p))
        .filter(|t| before.is_none_or(|b| (t.updated_at, t.id.0) < (b.at, b.id.0)))
        .collect();
    left.sort_by_key(|t| std::cmp::Reverse((t.updated_at, t.id.0)));
    let limit = if limit == 0 { PAGE_ROWS } else { (limit as usize).min(MAX_PAGE_ROWS) };
    let mut rows = Vec::new();
    let mut bytes = 0;
    for task in &left {
        let row = row(task);
        let size = serialized(&row);
        if rows.len() == limit || (!rows.is_empty() && bytes + size > PAGE_BYTES) {
            break;
        }
        bytes += size;
        rows.push(row);
    }
    let more = rows.len() < left.len();
    (rows, more)
}

/// Plans left out of the window, newest first, created before `before`; paged as [`task_page`].
pub fn plan_page(overview: &Overview, before: Option<u64>, limit: u32) -> (Vec<PlanOverview>, bool) {
    let kept: HashSet<u64> = view(overview).plans.iter().map(|p| p.id).collect();
    let mut left: Vec<&PlanOverview> =
        overview.plans.iter().filter(|p| !kept.contains(&p.id) && before.is_none_or(|b| p.created_at < b)).collect();
    left.sort_by_key(|p| std::cmp::Reverse((p.created_at, p.id)));
    let limit = if limit == 0 { PAGE_ROWS } else { (limit as usize).min(MAX_PAGE_ROWS) };
    let mut plans = Vec::new();
    let mut bytes = 0;
    for plan in &left {
        let size = serialized(plan);
        if plans.len() == limit || (!plans.is_empty() && bytes + size > PAGE_BYTES) {
            break;
        }
        bytes += size;
        plans.push((*plan).clone());
    }
    let more = plans.len() < left.len();
    (plans, more)
}

/// A project's base branch and branches, as the whole overview has them.
pub fn branches(overview: &Overview, project: &str) -> (String, Vec<String>) {
    overview
        .projects
        .iter()
        .find(|p| p.id == project)
        .map(|p| (p.branch.clone(), p.branches.clone()))
        .unwrap_or_default()
}

/// The tasks that went from one window to the next and are gone from the computer too (`whole`): phones drop what
/// they keep of these only.
pub fn deleted(removed: &[TaskId], whole: &Overview) -> Vec<TaskId> {
    let present: HashSet<TaskId> = whole.tasks.iter().map(|t| t.id).collect();
    removed.iter().filter(|id| !present.contains(id)).copied().collect()
}

/// What a phone that has the window `rows` (at `base`) needs to have `view`, when this computer doesn't know what it
/// sent it: the rows that differ, the ones to go, the order, and every other field whole (Orca's row deltas).
pub fn resume(view: &Overview, whole: &Overview, base: u64, rows: &[RowVersion]) -> OverviewPatch {
    let had: HashMap<TaskId, &str> = rows.iter().map(|r| (r.id, r.v.as_str())).collect();
    let tasks = view
        .tasks
        .iter()
        .filter(|t| had.get(&t.id) != Some(&t.v.as_str()))
        .map(|t| serde_json::to_value(t).unwrap_or_default())
        .collect();
    let now: HashSet<TaskId> = view.tasks.iter().map(|t| t.id).collect();
    let removed: Vec<TaskId> = rows.iter().map(|r| r.id).filter(|id| !now.contains(id)).collect();
    let mut set = match serde_json::to_value(view) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    set.remove("rev");
    set.remove("tasks");
    OverviewPatch {
        rev: view.rev,
        base,
        tasks,
        deleted: deleted(&removed, whole),
        removed,
        order: Some(view.tasks.iter().map(|t| t.id).collect()),
        set,
        whole: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_core::wire::{FindingOverview, ReviewOverview};

    fn task(id: u64, state: &str, updated: u64) -> TaskOverview {
        serde_json::from_value(serde_json::json!({
            "id": id, "project": if id.is_multiple_of(2) { "even" } else { "odd" }, "title": format!("Task {id}"),
            "status": "idle", "state": state,
            "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"},
            "updatedAt": updated, "last": format!("Did the work on task {id}. {}", "And more. ".repeat(100))
        }))
        .unwrap()
    }

    fn overview(tasks: Vec<TaskOverview>) -> Overview {
        Overview { rev: 5, tasks, ..Overview::default() }
    }

    /// The same first sentence as phones make (mobile/contract/behavior.json `preview`).
    #[test]
    fn excerpts_as_phones_do() {
        let text = include_str!("../../../mobile/contract/behavior.json");
        let behavior: serde_json::Value = serde_json::from_str(text).unwrap();
        for case in behavior["preview"].as_array().unwrap() {
            let (input, out) = (case["in"].as_str().unwrap(), case["out"].as_str().unwrap());
            assert_eq!(excerpt(input), out, "{input:?}");
            assert_eq!(excerpt(&excerpt(input)), out, "again: {input:?}");
        }
        assert_eq!(excerpt("[a](b) and [c] and [](d)"), "a and [c] and [](d)");
        assert_eq!(excerpt("####### seven"), "####### seven");
        assert_eq!(excerpt("12) item"), "item");
    }

    /// A row has its last message's first sentence, its findings counted, and a version that changes with what was cut.
    #[test]
    fn a_row_is_cut_to_what_the_list_shows() {
        let finding = |id, fixed: Option<bool>, looked| FindingOverview {
            revision: 0,
            id,
            severity: "critical".into(),
            location: None,
            text: "x".repeat(2_000),
            fixed,
            note: String::new(),
            decision: None,
            open: true,
            sent: false,
            blocking: None,
            looked,
        };
        let mut full = task(1, "issues", 10);
        let review: ReviewOverview =
            serde_json::from_value(serde_json::json!({ "finishedAt": 1, "ok": false, "verdict": "issues" })).unwrap();
        full.review = Some(ReviewOverview {
            findings: vec![finding(1, Some(false), false), finding(2, Some(false), true), finding(3, None, false)],
            ..review
        });
        let cut = row(&full);
        assert_eq!(cut.last, "Did the work on task 1.");
        let review = cut.review.as_ref().unwrap();
        assert!(review.findings.is_empty());
        assert_eq!(review.brief, Some(ReviewBrief { findings: 3, waiting: 2, unlooked: 1, answered: true }));
        assert!(serialized(&cut) < 600, "{}", serialized(&cut));
        let mut decided = full.clone();
        decided.review.as_mut().unwrap().findings[0].decision = Some("accepted".into());
        assert_ne!(row(&decided).v, cut.v, "a change to a finding changes the row");
        let code = TaskOverview { last: "```\nonly code\n```".into(), ..task(2, "written", 1) };
        assert!(!row(&code).last.is_empty(), "a last message isn't taken for none");
    }

    /// The window holds every task that needs the user or is at work, then the latest up to 60 rows; the rest is
    /// counted by project and read in pages, newest first, that end where the window does.
    #[test]
    fn a_window_and_its_pages() {
        let mut tasks: Vec<TaskOverview> = (1..=1_000).map(|i| task(i, "written", i)).collect();
        tasks[3] = task(4, "needs_you", 4);
        tasks[4] = task(5, "writing", 5);
        let whole = overview(tasks);
        let window = view(&whole);
        assert_eq!(window.tasks.len(), WINDOW_ROWS);
        assert!(serialized(&window) < WINDOW_BYTES, "{}", serialized(&window));
        let ids: HashSet<u64> = window.tasks.iter().map(|t| t.id.0).collect();
        assert!(ids.contains(&4) && ids.contains(&5) && ids.contains(&1000) && !ids.contains(&900));
        assert_eq!(window.older.as_ref().unwrap().values().sum::<u32>(), 940);

        let mut seen = HashSet::new();
        let mut before = None;
        loop {
            let (page, more) = task_page(&whole, None, before, 0);
            assert!(!page.is_empty() && page.len() <= PAGE_ROWS);
            assert!(serialized(&page) <= PAGE_BYTES);
            assert!(page.windows(2).all(|w| w[0].updated_at > w[1].updated_at), "newest first");
            for t in &page {
                assert!(!ids.contains(&t.id.0) && seen.insert(t.id.0), "{}", t.id.0);
            }
            let last = page.last().unwrap();
            before = Some(TaskCursor { at: last.updated_at, id: last.id });
            if !more {
                break;
            }
        }
        assert_eq!(seen.len(), 940);
        let (odd, _) = task_page(&whole, Some("odd"), None, 500);
        assert_eq!(odd.len(), MAX_PAGE_ROWS);
        assert!(odd.iter().all(|t| t.project == "odd"));
    }

    /// Past the bytes, the oldest of the latest go first; what needs the user stays.
    #[test]
    fn a_window_keeps_to_its_bytes() {
        let mut tasks: Vec<TaskOverview> = (1..=60).map(|i| task(i, "written", i)).collect();
        for t in &mut tasks {
            t.title = "t".repeat(3_000);
        }
        tasks[0].state = TaskState::NeedsYou;
        let window = view(&overview(tasks));
        assert!(serialized(&window.tasks) <= WINDOW_BYTES);
        assert!(window.tasks.len() < 60 && window.tasks.iter().any(|t| t.id.0 == 1));
        assert!(window.tasks.iter().any(|t| t.id.0 == 60) && !window.tasks.iter().any(|t| t.id.0 == 2));
    }

    /// Whatever else the window holds, it fits: plans not waiting for approval go to the history, then the latest tasks
    /// to the pages. An automation keeps its newest three runs.
    #[test]
    fn a_window_fits_whatever_else_it_holds() {
        use duolo_core::wire::{AutomationOverview, AutomationRunOverview};
        let run = |n: u64| AutomationRunOverview {
            at: n,
            task: Some(TaskId(n)),
            status: "ok".into(),
            reason: None,
            summary: format!("Run {n}. {}", "x".repeat(500)),
        };
        let automation = |id: u64| AutomationOverview {
            id,
            name: format!("Job {id}"),
            cron: "0 9 * * *".into(),
            enabled: true,
            auto_paused: false,
            next_run_at: None,
            project: None,
            task: None,
            prompt: "p".repeat(5_000),
            runs: (1..=5).rev().map(run).collect(),
        };
        let plan = |id: u64, status: &str| -> PlanOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "title": "t".repeat(3_000), "createdAt": id, "items": [], "status": status
            }))
            .unwrap()
        };
        let mut whole = overview((1..=60).map(|i| task(i, "written", i)).collect());
        whole.automations = (1..=320).map(automation).collect();
        whole.plans = (1..=10).map(|i| plan(i, if i == 1 { "proposed" } else { "approved" })).collect();
        let window = view(&whole);
        assert!(serialized(&window) <= VIEW_BYTES, "{}", serialized(&window));
        assert_eq!(window.plans.iter().map(|p| p.id).collect::<Vec<_>>(), [1], "only the plan waiting for approval");
        assert_eq!(window.older_plans, 9);
        let runs: Vec<u64> = window.automations[0].runs.iter().map(|r| r.at).collect();
        assert_eq!(runs, [5, 4, 3], "the newest three");
        let left = 60 - window.tasks.len() as u32;
        assert!(left > 0 && window.older.as_ref().unwrap().values().sum::<u32>() == left);
        let (page, _) = task_page(&whole, None, None, 100);
        assert_eq!(page.len() as u32, left, "what the window left out is in the pages");
        let (plans, more) = plan_page(&whole, None, 0);
        assert!(plans.len() == 9 && !more);
    }

    /// A phone back with an older window gets the rows that differ, the ones to go (and which of those are gone from
    /// the computer), and every other field; applied to what it has, that makes the window.
    #[test]
    fn resuming_sends_what_differs() {
        let tasks: Vec<TaskOverview> = (1..=80).map(|i| task(i, "written", i)).collect();
        let before = view(&overview(tasks.clone()));
        let mut after_tasks = tasks.clone();
        after_tasks[79].title = "renamed".into();
        after_tasks.remove(70);
        after_tasks.push(task(81, "written", 81));
        after_tasks.push(task(82, "written", 82));
        let whole = Overview { rev: 9, badge: Some(3), ..overview(after_tasks) };
        let after = view(&whole);
        let rows: Vec<RowVersion> = before.tasks.iter().map(|t| RowVersion { id: t.id, v: t.v.clone() }).collect();
        let patch = resume(&after, &whole, before.rev, &rows);
        let changed: Vec<u64> = patch.tasks.iter().map(|t| t["id"].as_u64().unwrap()).collect();
        assert_eq!(changed, [80, 81, 82], "one renamed, two new");
        assert_eq!(patch.removed, [TaskId(21), TaskId(71)], "one older now, one gone");
        assert_eq!(patch.deleted, [TaskId(71)]);
        let mut had = serde_json::to_value(&before).unwrap();
        had["botAsk"] = serde_json::json!({ "gone": true });
        patch.apply(&mut had);
        let mut want = serde_json::to_value(&after).unwrap();
        assert_eq!(had.as_object_mut().unwrap().remove("botAsk"), None, "a field gone goes");
        assert_eq!(had, want.take());
    }
}
