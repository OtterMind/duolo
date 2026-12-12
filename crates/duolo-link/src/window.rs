//! What phones reading [`feature::phone::OVERVIEW_WINDOW`] get (docs/design/overview-size.md): a bounded window of
//! the overview, each row cut to what the list shows, and the rest in pages they ask for. Everything here is worked
//! out from the whole overview, so every such phone gets the same window of it.

use std::cmp::Reverse;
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
/// The tasks outside the window that changed, in a patch at most, serialized: past it, the rest go in the next one (the
/// first goes whatever its size, so each patch has one, as the patch has room for it).
const OLDER_BYTES: usize = 32 * 1024;
/// A task outside the window this big as a row never goes in a patch (it might not fit any): phones keep the row they
/// have till they read the pages again.
const OLDER_ROW_BYTES: usize = crate::desk::MAX_PLAIN / 2;
/// A task's fields that move with every bit of its agent's work (what it said last, when, its last event, the lines
/// changed) keep, for phones, what they were at the start of a span this long: phones get a working agent's row once a
/// span, all such rows together, not once a second (Orca's 30 s; docs/design/push-pacing.md, P1).
const HOLD_MS: u64 = 30_000;

/// The tasks outside the window a phone keeps, at most this many: the least recently given are let go, and the phone
/// may then keep one this computer no longer tells it of (T3 Code keeps as many).
const KEPT: usize = 2048;
/// What was given to a phone and not in the `sync` it sent next may be on its way still (a page's answer, say): it is
/// taken to have it for this long after it was given, or till a `sync` says it has it. A live connection takes far less;
/// past this it was lost with the connection, and taking it to have it costs a row it leaves out.
const UNSAID: std::time::Duration = std::time::Duration::from_secs(30);

/// What a phone has of the tasks outside the window, as it said in its last `sync` (docs/design/push-pacing.md, P5) and
/// as it was given them since (rows in pages, with plans and in patches; the window's rows as they left it; states with
/// plans), each with the overview rev it is of. Only these are patched or said to be gone.
#[derive(Debug, Default, Clone)]
pub struct Kept {
    /// Least recently given first.
    order: std::collections::VecDeque<TaskId>,
    /// What it has of each, of which overview rev, and when it was given it when no `sync` has said so since.
    has: HashMap<TaskId, (Has, u64, Option<std::time::Instant>)>,
}

/// What a phone has of a task outside the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Has {
    /// Its row, of this version ([`TaskOverview::v`]).
    Row(String),
    /// Only its state and how many issues it found ([`plan_issues`]), from the plan history: the row goes once either
    /// changes.
    State(TaskState, u32),
    /// The state (and issues) it said it has, and a row of this version given it since, which it may have had or not:
    /// the row goes once either differs.
    StateOrRow(TaskState, u32, String),
}

impl Has {
    /// Whether the phone needs `task`'s row, as `now` is its version.
    fn differs(&self, task: &TaskOverview, now: &str) -> bool {
        match self {
            Self::Row(v) => v != now,
            Self::State(state, issues) => *state != task.state || *issues != plan_issues(task),
            Self::StateOrRow(state, issues, v) => *state != task.state || *issues != plan_issues(task) || v != now,
        }
    }
}

/// How many issues a task found, as the plan history says it of one it gives only the state of: for one in
/// [`TaskState::Issues`].
pub fn plan_issues(task: &TaskOverview) -> u32 {
    match task.state {
        TaskState::Issues => task.review.as_ref().map_or(0, |r| r.issues),
        _ => 0,
    }
}

impl Kept {
    /// What a phone says it keeps in a `sync` at `rev`: its rows' versions (the latest first) and the tasks it has only
    /// the states (and issues) of; with what it was given before (`before`) and may not have had yet, [`UNSAID`].
    ///
    /// What it says it has goes first, all of it. What it was given since goes too, as it may have had it by now:
    /// a task it says nothing of, as there is room (the latest given first, the first let go); a row of one it says
    /// only the state of, beside that state, as it has either. A row it says it has goes over what it was given: it is
    /// either the row given or one from before it, which differs from the task now as well.
    pub fn reported(rows: &[RowVersion], states: &[(TaskId, TaskState, u32)], rev: u64, before: Option<&Kept>) -> Self {
        let mut kept = Self::default();
        for (task, state, issues) in states {
            kept.put(*task, Has::State(*state, *issues), rev, None);
        }
        for row in rows.iter().take(KEPT).rev() {
            kept.put(row.id, Has::Row(row.v.clone()), rev, None);
        }
        let Some(before) = before else { return kept };
        let room = KEPT.saturating_sub(kept.has.len());
        let mut unsaid = 0;
        for task in before.order.iter().rev() {
            let Some((has, at, Some(given))) = before.has.get(task) else { continue };
            if given.elapsed() >= UNSAID {
                continue;
            }
            match kept.has.get_mut(task) {
                None if unsaid < room => {
                    unsaid += 1;
                    kept.order.push_front(*task);
                    kept.has.insert(*task, (has.clone(), *at, Some(*given)));
                }
                None => {}
                Some(entry) => {
                    if let (Has::State(state, issues), Has::Row(v) | Has::StateOrRow(.., v)) = (&entry.0, has) {
                        *entry = (Has::StateOrRow(*state, *issues, v.clone()), *at, Some(*given));
                    }
                }
            }
        }
        kept
    }

    /// A page (or a plan's) of the overview at `rev` gave the phone `task` as `v`: not over what a patch of a later rev
    /// gave it, which the phone keeps over the page (a page read before a patch is answered first).
    pub fn read(&mut self, task: TaskId, v: String, rev: u64) {
        if self.has.get(&task).is_none_or(|(_, at, _)| *at <= rev) {
            self.given(task, Has::Row(v), rev);
        }
    }

    /// The plan history gave the phone only `task`'s state and `issues`, of the overview at `rev`: what it has when it
    /// has nothing else of the task; a row it has stays what it goes by.
    pub fn read_state(&mut self, task: TaskId, state: TaskState, issues: u32, rev: u64) {
        if !self.has.contains_key(&task) {
            self.given(task, Has::State(state, issues), rev);
        }
    }

    /// A patch of the overview at `rev` leaves the phone with `task` as `v`: it puts that in place of any it has.
    pub fn patched(&mut self, task: TaskId, v: String, rev: u64) {
        self.given(task, Has::Row(v), rev);
    }

    /// The phone is given `has` of `task` now: it may not have it yet when it next says what it keeps.
    fn given(&mut self, task: TaskId, has: Has, rev: u64) {
        self.put(task, has, rev, Some(std::time::Instant::now()));
    }

    fn put(&mut self, task: TaskId, has: Has, rev: u64, given: Option<std::time::Instant>) {
        if self.has.insert(task, (has, rev, given)).is_some() {
            self.order.retain(|t| *t != task);
        }
        self.order.push_back(task);
        while self.order.len() > KEPT {
            if let Some(oldest) = self.order.pop_front() {
                self.has.remove(&oldest);
            }
        }
    }

    pub fn remove(&mut self, tasks: &[TaskId]) {
        let before = self.has.len();
        for task in tasks {
            self.has.remove(task);
        }
        if self.has.len() != before {
            self.order.retain(|t| self.has.contains_key(t));
        }
    }

    pub fn contains(&self, task: &TaskId) -> bool {
        self.has.contains_key(task)
    }

    fn get(&self, task: &TaskId) -> Option<&Has> {
        self.has.get(task).map(|(has, ..)| has)
    }

    fn ids(&self) -> impl Iterator<Item = TaskId> + '_ {
        self.has.keys().copied()
    }

    /// Whether a phone that keeps these needs a patch for them, the window being `now`: one gone from the computer, or
    /// outside the window and not as the phone has it.
    pub fn behind(&self, now: &Window, whole: &Overview) -> bool {
        let shown: HashSet<TaskId> = now.view.tasks.iter().map(|t| t.id).collect();
        let by_id: HashMap<TaskId, &TaskOverview> = whole.tasks.iter().map(|t| (t.id, t)).collect();
        self.has.iter().any(|(id, (has, ..))| match by_id.get(id) {
            None => true,
            Some(task) => !shown.contains(id) && now.versions.get(id).is_some_and(|v| has.differs(task, v)),
        })
    }
}

/// What phones were last given of each task, and when its moving fields were taken (Unix ms): [`hold`].
pub type Held = HashMap<TaskId, (TaskOverview, u64)>;

/// Gives `tasks` the moving fields phones were given (`held`) while only those changed within the same [`HOLD_MS`]
/// span; a task anything else changed in, or in `exact` (one a phone has open), goes as it is.
pub fn hold(held: &mut Held, tasks: &mut [TaskOverview], now: u64, exact: &HashSet<TaskId>) {
    let mut next = HashMap::with_capacity(tasks.len());
    for task in tasks.iter_mut() {
        if let Some((given, at)) = held.remove(&task.id) {
            if !exact.contains(&task.id) && at / HOLD_MS == now / HOLD_MS {
                let mut kept = task.clone();
                kept.last.clone_from(&given.last);
                kept.updated_at = given.updated_at;
                kept.seq = given.seq;
                kept.diff.clone_from(&given.diff);
                if kept == given {
                    *task = kept;
                    next.insert(task.id, (given, at));
                    continue;
                }
            }
        }
        next.insert(task.id, (task.clone(), now));
    }
    *held = next;
}

/// Whether the phone reads windows.
pub fn reads_windows(features: &[String]) -> bool {
    features.iter().any(|f| f == feature::phone::OVERVIEW_WINDOW)
}

/// A task's version: a hash of it as the computer has it, so it changes whenever anything of it does, the parts cut
/// from its row included.
pub fn row_version(task: &TaskOverview) -> String {
    version(task)
}

fn version(value: &impl serde::Serialize) -> String {
    let json = serde_json::to_vec(value).unwrap_or_default();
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
            v: version(&review.findings),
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

/// The tasks a plan's progress is read from.
fn plan_tasks(plan: &PlanOverview) -> impl Iterator<Item = TaskId> + '_ {
    plan.items.iter().flat_map(|i| i.task.into_iter().chain(i.created))
}

/// The tasks in the window as its rows, by their place in the overview.
fn window_tasks(overview: &Overview) -> Vec<(usize, TaskOverview)> {
    let plans = window_plans(overview);
    // A plan's progress and an automation's last runs are read from their tasks.
    let mut wanted: HashSet<TaskId> = overview.bot.into_iter().collect();
    for plan in &plans {
        wanted.extend(plan_tasks(plan));
    }
    for automation in &overview.automations {
        wanted.extend(automation.task);
        wanted.extend(automation.runs.iter().take(WINDOW_RUNS).filter_map(|r| r.task));
    }
    let tasks = &overview.tasks;
    let needed = |i: usize| active(&tasks[i]) || wanted.contains(&tasks[i].id);
    let mut chosen: Vec<usize> = (0..tasks.len()).filter(|&i| needed(i)).collect();
    let mut latest: Vec<usize> = (0..tasks.len()).filter(|&i| !needed(i)).collect();
    latest.sort_by_key(|&i| Reverse((tasks[i].updated_at, tasks[i].id.0)));
    chosen.extend(latest.into_iter().take(WINDOW_ROWS.saturating_sub(chosen.len())));
    let mut rows: Vec<(usize, TaskOverview, usize)> = chosen
        .into_iter()
        .map(|i| {
            let row = row(&tasks[i]);
            let size = serialized(&row);
            (i, row, size)
        })
        .collect();
    // Too big still: the oldest go first, the bot last of all.
    let mut bytes: usize = rows.iter().map(|r| r.2).sum();
    if bytes > WINDOW_BYTES {
        rows.sort_by_key(|&(i, _, _)| Reverse((Some(tasks[i].id) == overview.bot, needed(i), tasks[i].updated_at)));
        while bytes > WINDOW_BYTES && rows.len() > 1 {
            bytes -= rows.pop().map_or(0, |r| r.2);
        }
    }
    rows.sort_unstable_by_key(|r| r.0);
    rows.into_iter().map(|(i, row, _)| (i, row)).collect()
}

/// The window of the whole overview.
pub fn view(overview: &Overview) -> Overview {
    let chosen = window_tasks(overview);
    let mut older: BTreeMap<String, u32> = BTreeMap::new();
    let picked: HashSet<usize> = chosen.iter().map(|c| c.0).collect();
    for (i, task) in overview.tasks.iter().enumerate() {
        if !picked.contains(&i) {
            *older.entry(task.project.clone()).or_default() += 1;
        }
    }
    let plans: Vec<PlanOverview> = window_plans(overview).into_iter().cloned().collect();
    let mut view = Overview {
        tasks: chosen.into_iter().map(|c| c.1).collect(),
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
/// read with the history), then the latest tasks that don't need the user, oldest first, but for those the plans left
/// are read from.
fn fit_view(view: &mut Overview, bot: Option<TaskId>) {
    let over = serialized(view).saturating_sub(VIEW_BYTES);
    if over == 0 {
        return;
    }
    let before = view.plans.len();
    view.plans.retain(|p| p.status == "proposed");
    view.older_plans += (before - view.plans.len()) as u32;
    let over = serialized(view).saturating_sub(VIEW_BYTES);
    let planned: HashSet<TaskId> = view.plans.iter().flat_map(plan_tasks).collect();
    let spared = |t: &TaskOverview| Some(t.id) == bot || active(t) || planned.contains(&t.id);
    for task in drop_oldest(&mut view.tasks, over, spared) {
        *view.older.get_or_insert_with(BTreeMap::new).entry(task.project).or_default() += 1;
    }
}

/// Takes tasks out of `tasks`, the least recently touched first and none `spared` says to keep, until they come to
/// `over` bytes serialized or none is left to take; returns them.
pub(crate) fn drop_oldest(
    tasks: &mut Vec<TaskOverview>,
    mut over: usize,
    spared: impl Fn(&TaskOverview) -> bool,
) -> Vec<TaskOverview> {
    if over == 0 {
        return Vec::new();
    }
    let mut oldest: Vec<usize> = (0..tasks.len()).filter(|&i| !spared(&tasks[i])).collect();
    oldest.sort_by_key(|&i| (tasks[i].updated_at, tasks[i].id.0));
    let mut going = HashSet::new();
    for i in oldest {
        if over == 0 {
            break;
        }
        over = over.saturating_sub(serialized(&tasks[i]));
        going.insert(i);
    }
    let mut dropped = Vec::new();
    let mut kept = Vec::with_capacity(tasks.len() - going.len());
    for (i, task) in std::mem::take(tasks).into_iter().enumerate() {
        if going.contains(&i) {
            dropped.push(task);
        } else {
            kept.push(task);
        }
    }
    *tasks = kept;
    dropped
}

/// The window of an overview, and each of its tasks' version ([`row_version`]), to tell which changed from one to the
/// next. Worked out once for every phone that reads windows.
#[derive(Debug)]
pub struct Window {
    pub view: Overview,
    versions: HashMap<TaskId, String>,
}

impl Window {
    /// The same window under another rev: one a patch made for one phone only goes by.
    pub fn with_rev(&self, rev: u64) -> Self {
        Self { view: Overview { rev, ..self.view.clone() }, versions: self.versions.clone() }
    }

    pub fn of(whole: &Overview) -> Self {
        Self { view: view(whole), versions: whole.tasks.iter().map(|t| (t.id, row_version(t))).collect() }
    }
}

/// What a phone that has the window `sent` and the tasks `kept` outside it needs to have `now` (of `whole`): what
/// changed in the window, the tasks it has gone from the computer, and the rows of those it keeps (with those leaving
/// the window now, as the window it has had them) that differ from what it has, the latest first within
/// [`OLDER_BYTES`]. Returns it; what the phone then has of the tasks outside the window, as each task and its row's
/// version, for [`Kept::patched`]; and whether some rows had no room (they go in the next patch).
pub fn patch(
    sent: &Window,
    now: &Window,
    whole: &Overview,
    kept: &Kept,
) -> (OverviewPatch, Vec<(TaskId, String)>, bool) {
    let mut patch = OverviewPatch::between(&sent.view, &now.view);
    let window: Vec<(TaskId, String)> =
        sent.view.tasks.iter().filter_map(|t| Some((t.id, sent.versions.get(&t.id)?.clone()))).collect();
    let (given, behind) = outside(&mut patch, &window, now, whole, kept);
    (patch, given, behind)
}

/// [`resume`] for a phone that said what it keeps outside the window (`kept`, [`Kept::reported`]): the window's rows
/// that differ, all else in the overview, and as [`patch`] has them, the tasks it has gone and the rows it keeps that
/// differ; it keeps its pages (`keep_older`).
pub fn resume_kept(
    now: &Window,
    whole: &Overview,
    base: u64,
    rows: &[RowVersion],
    kept: &Kept,
) -> (OverviewPatch, Vec<(TaskId, String)>, bool) {
    let mut patch = resume(&now.view, whole, base, rows);
    patch.keep_older = true;
    let window: Vec<(TaskId, String)> = rows.iter().map(|r| (r.id, r.v.clone())).collect();
    let (given, behind) = outside(&mut patch, &window, now, whole, kept);
    (patch, given, behind)
}

/// Puts in `patch` what a phone that has the window rows `window` (each task and its version) and keeps `kept` outside
/// it needs of the tasks outside the window `now`: those gone from the computer, and the rows that differ from what it
/// has, those leaving the window as the window had them ([`patch`]). Returns what it then has, and whether some had no
/// room.
fn outside(
    patch: &mut OverviewPatch,
    window: &[(TaskId, String)],
    now: &Window,
    whole: &Overview,
    kept: &Kept,
) -> (Vec<(TaskId, String)>, bool) {
    let had: HashSet<TaskId> = window.iter().map(|(id, _)| *id).chain(kept.ids()).collect();
    patch.deleted = had.iter().filter(|id| !now.versions.contains_key(id)).copied().collect();
    patch.deleted.sort_unstable();
    let shown: HashSet<TaskId> = now.view.tasks.iter().map(|t| t.id).collect();
    // Those leaving the window it keeps too, as the window it has had them (the phone puts that over any it read in a
    // page).
    let leaving: HashMap<TaskId, Has> =
        window.iter().filter(|(id, _)| !shown.contains(id)).map(|(id, v)| (*id, Has::Row(v.clone()))).collect();
    let has = |id: &TaskId| leaving.get(id).or_else(|| kept.get(id));
    let mut given: Vec<(TaskId, String)> =
        window.iter().filter(|(id, _)| leaving.contains_key(id) && now.versions.contains_key(id)).cloned().collect();
    let mut changed: Vec<&TaskOverview> = whole
        .tasks
        .iter()
        .filter(|t| !shown.contains(&t.id))
        .filter(|t| has(&t.id).zip(now.versions.get(&t.id)).is_some_and(|(has, v)| has.differs(t, v)))
        .collect();
    changed.sort_by_key(|t| Reverse((t.updated_at, t.id.0)));
    // What the patch has room for besides what changed in the window, within what the server takes.
    let room = crate::desk::MAX_PLAIN.saturating_sub(serialized(&*patch) + 1024);
    let mut bytes = 0;
    let mut behind = false;
    for task in changed {
        if bytes > OLDER_BYTES {
            behind = true;
            continue;
        }
        let row = row(task);
        let size = serialized(&row);
        if size > OLDER_ROW_BYTES {
            continue;
        }
        bytes += size;
        if (bytes > OLDER_BYTES && !patch.older_tasks.is_empty()) || bytes > room {
            behind = true;
            continue;
        }
        given.retain(|(id, _)| *id != task.id);
        given.push((task.id, row.v.clone()));
        patch.older_tasks.push(row);
    }
    (given, behind)
}

/// Tasks left out of the window, newest first, after `before`; `project` only that project's. A page holds
/// `limit` rows ([`PAGE_ROWS`] when 0, [`MAX_PAGE_ROWS`] at most) and [`PAGE_BYTES`], one at least. Returns them
/// and whether there are more.
pub fn task_page(
    overview: &Overview,
    view: &Overview,
    project: Option<&str>,
    before: Option<TaskCursor>,
    limit: u32,
) -> (Vec<TaskOverview>, bool) {
    // What the window sent left out, whatever left it out.
    let window: HashSet<TaskId> = view.tasks.iter().map(|t| t.id).collect();
    let mut left: Vec<&TaskOverview> = overview
        .tasks
        .iter()
        .filter(|t| !window.contains(&t.id))
        .filter(|t| project.is_none_or(|p| t.project == p))
        .filter(|t| before.is_none_or(|b| (t.updated_at, t.id.0) < (b.at, b.id.0)))
        .collect();
    left.sort_by_key(|t| Reverse((t.updated_at, t.id.0)));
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

/// Plans left out of the window `view`, newest first, before `before` (created then, and with a lower id when it has
/// one), with their tasks not in the window as its rows; paged as [`task_page`], the tasks counted in the bytes. A plan
/// whose tasks don't fit goes to the next page, or, first on its page, has those that fit and the states of the rest.
pub fn plan_page(overview: &Overview, view: &Overview, before: Option<(u64, Option<u64>)>, limit: u32) -> PlanPage {
    let kept: HashSet<u64> = view.plans.iter().map(|p| p.id).collect();
    let earlier = |p: &PlanOverview| match before {
        None => true,
        Some((at, None)) => p.created_at < at,
        Some((at, Some(id))) => (p.created_at, p.id) < (at, id),
    };
    let mut left: Vec<&PlanOverview> = overview.plans.iter().filter(|p| !kept.contains(&p.id) && earlier(p)).collect();
    left.sort_by_key(|p| Reverse((p.created_at, p.id)));
    let limit = if limit == 0 { PAGE_ROWS } else { (limit as usize).min(MAX_PAGE_ROWS) };
    let mut seen: HashSet<TaskId> = view.tasks.iter().map(|t| t.id).collect();
    let by_id: HashMap<TaskId, &TaskOverview> = overview.tasks.iter().map(|t| (t.id, t)).collect();
    let mut plans = Vec::new();
    let mut tasks = Vec::new();
    let mut states = BTreeMap::new();
    let mut issues = BTreeMap::new();
    let mut bytes = 0;
    for plan in &left {
        // Each task once, though the plan names it twice.
        let mut ids = HashSet::new();
        let rows: Vec<TaskOverview> = plan_tasks(plan)
            .filter(|id| !seen.contains(id) && ids.insert(*id))
            .filter_map(|id| by_id.get(&id))
            .map(|t| row(t))
            .collect();
        let size = serialized(plan) + rows.iter().map(serialized).sum::<usize>();
        if plans.len() == limit || (!plans.is_empty() && bytes + size > PAGE_BYTES) {
            break;
        }
        bytes += serialized(plan);
        plans.push((*plan).clone());
        for row in rows {
            let size = serialized(&row);
            if bytes + size > PAGE_BYTES {
                // Past the page: only how far it got.
                states.insert(row.id, row.state);
                if row.state == TaskState::Issues {
                    issues.insert(row.id, plan_issues(&row));
                }
                continue;
            }
            seen.insert(row.id);
            bytes += size;
            tasks.push(row);
        }
    }
    let more = plans.len() < left.len();
    PlanPage { plans, tasks, states, issues, more }
}

/// A page of the plans left out of the window ([`plan_page`]).
#[derive(Debug)]
pub struct PlanPage {
    pub plans: Vec<PlanOverview>,
    /// Their tasks not in the window, as its rows.
    pub tasks: Vec<TaskOverview>,
    /// The states of their tasks past the page's bytes.
    pub states: BTreeMap<TaskId, TaskState>,
    /// How many issues each of those found, for those in [`TaskState::Issues`].
    pub issues: BTreeMap<TaskId, u32>,
    /// There are older plans still.
    pub more: bool,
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

/// The tasks of `removed` gone from the computer too (`whole`): phones drop what they keep of these only.
fn deleted(removed: &[TaskId], whole: &Overview) -> Vec<TaskId> {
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
        keep_older: false,
        older_tasks: Vec::new(),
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
        let brief = review.brief.clone().unwrap();
        assert_eq!(
            brief,
            ReviewBrief {
                findings: 3,
                waiting: 2,
                unlooked: 1,
                answered: true,
                v: version(&full.review.as_ref().unwrap().findings)
            }
        );
        assert!(serialized(&cut) < 600, "{}", serialized(&cut));
        let mut decided = full.clone();
        decided.review.as_mut().unwrap().findings[0].decision = Some("accepted".into());
        assert_ne!(row(&decided).v, cut.v, "a change to a finding changes the row");
        assert_ne!(row(&decided).review.unwrap().brief.unwrap().v, brief.v, "and the findings' version");
        let mut talked = full.clone();
        talked.last = "Something else.".into();
        assert_ne!(row(&talked).v, cut.v);
        assert_eq!(row(&talked).review.unwrap().brief.unwrap().v, brief.v, "the findings' version stays");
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
            let (page, more) = task_page(&whole, &window, None, before, 0);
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
        let (odd, _) = task_page(&whole, &window, Some("odd"), None, 500);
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
        let (page, _) = task_page(&whole, &window, None, None, 100);
        assert_eq!(page.len() as u32, left, "what the window left out is in the pages");
        let PlanPage { plans, more, .. } = plan_page(&whole, &window, None, 0);
        assert!(plans.len() == 9 && !more);
    }

    fn plan(id: u64, created_at: u64, status: &str, tasks: &[u64]) -> PlanOverview {
        let agent = serde_json::json!({ "kind": "claude", "name": "Claude" });
        let items: Vec<serde_json::Value> = tasks
            .iter()
            .map(|t| serde_json::json!({ "title": "x", "writer": agent, "reviewer": agent, "created": t }))
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": id, "title": format!("Plan {id}"), "createdAt": created_at, "items": items, "status": status
        }))
        .unwrap()
    }

    /// What moves with an agent's work changes once a span; anything else, a new span, or a task a phone has open, at
    /// once.
    #[test]
    fn moving_fields_change_once_a_span() {
        let mut held = Held::new();
        let start = 1_800_000_010_000;
        let open = HashSet::new();
        let mut tasks = vec![task(1, "writing", 1)];
        hold(&mut held, &mut tasks, start, &open);
        let said = |at: u64| {
            let mut t = task(1, "writing", at);
            t.last = format!("Step {at}.");
            t.seq = at;
            vec![t]
        };
        let mut now = said(2);
        hold(&mut held, &mut now, start + 5_000, &open);
        assert_eq!(now[0].updated_at, 1, "held");
        let mut stopped = said(3);
        stopped[0].state = TaskState::NeedsYou;
        hold(&mut held, &mut stopped, start + 6_000, &open);
        assert_eq!((stopped[0].updated_at, stopped[0].seq), (3, 3), "the state changed: all of it");
        let mut later = said(4);
        later[0].state = TaskState::NeedsYou;
        hold(&mut held, &mut later, start + 7_000, &open);
        assert_eq!(later[0].updated_at, 3);
        let mut next_span = said(4);
        next_span[0].state = TaskState::NeedsYou;
        hold(&mut held, &mut next_span, start + HOLD_MS, &open);
        assert_eq!(next_span[0].updated_at, 4, "a new span");
        let mut watched = said(5);
        watched[0].state = TaskState::NeedsYou;
        hold(&mut held, &mut watched, start + HOLD_MS + 1, &[TaskId(1)].into());
        assert_eq!(watched[0].updated_at, 5, "open on a phone");
    }

    /// What a phone keeps that read `tasks` in pages of the overview at `rev`.
    fn kept_of(tasks: &[TaskOverview], rev: u64) -> Kept {
        let mut kept = Kept::default();
        for t in tasks {
            kept.read(t.id, row_version(t), rev);
        }
        kept
    }

    /// What a phone keeps once it has `given` by a patch of the overview at `rev` (as `Link` records it).
    fn patched(kept: &mut Kept, given: &[(TaskId, String)], rev: u64) {
        for (task, v) in given {
            kept.patched(*task, v.clone(), rev);
        }
    }

    /// From one window to the next, phones hear of the tasks they have gone from the computer and of the ones they keep
    /// outside the window that changed (to put in place of those), the latest first and within bytes; a phone that
    /// keeps none hears only of its window.
    #[test]
    fn a_patch_tells_of_tasks_outside_the_window() {
        let tasks: Vec<TaskOverview> = (1..=100).map(|i| task(i, "written", i)).collect();
        let all = kept_of(&tasks, 5);
        let before = Window::of(&overview(tasks.clone()));
        let mut after_tasks = tasks.clone();
        after_tasks[4].title = "renamed".into();
        after_tasks[7].title = "renamed too".into();
        after_tasks.retain(|t| t.id.0 != 6 && t.id.0 != 100);
        let whole = Overview { rev: 6, ..overview(after_tasks) };
        let after = Window::of(&whole);
        let (only_window, _, _) = patch(&before, &after, &whole, &Kept::default());
        assert_eq!(only_window.deleted, [TaskId(100)]);
        assert!(only_window.older_tasks.is_empty());
        let (patch, _, behind) = patch(&before, &after, &whole, &all);
        assert!(!behind);
        assert_eq!(patch.deleted, [TaskId(6), TaskId(100)]);
        let older: Vec<u64> = patch.older_tasks.iter().map(|t| t.id.0).collect();
        assert_eq!(older, [8, 5], "the latest first");
        assert_eq!(patch.older_tasks[1].last, "Did the work on task 5.", "cut as the window's rows");
        assert_eq!(patch.removed, [TaskId(100)]);
        assert!(patch.tasks.iter().any(|t| t["id"] == 40), "40 came into the window");

        let mut many = tasks.clone();
        for t in &mut many[..40] {
            t.title = "t".repeat(2_000);
        }
        let whole = Overview { rev: 7, ..overview(many) };
        let now = Window::of(&whole);
        let mut kept = all.clone();
        let (patch, given, mut behind) = super::patch(&before, &now, &whole, &kept);
        assert!(!patch.older_tasks.is_empty() && serialized(&patch.older_tasks) <= OLDER_BYTES);
        assert_eq!(patch.older_tasks[0].id.0, 40);
        assert!(behind);
        // What had no room goes in the next patches, though nothing changed since.
        patched(&mut kept, &given, 7);
        let mut sent: HashSet<u64> = patch.older_tasks.iter().map(|t| t.id.0).collect();
        while behind {
            let (next, given, more) = super::patch(&now, &now, &whole, &kept);
            assert!(!next.older_tasks.is_empty());
            sent.extend(next.older_tasks.iter().map(|t| t.id.0));
            patched(&mut kept, &given, 7);
            behind = more;
        }
        assert_eq!(sent, (1..=40).collect());
        let (last, _, _) = super::patch(&now, &now, &whole, &kept);
        assert!(last.older_tasks.is_empty(), "each once");

        // A row past the bytes on its own still goes, first in a patch.
        let mut big = tasks.clone();
        big[0].title = "t".repeat(40_000);
        big[1].title = "renamed".into();
        let whole = Overview { rev: 8, ..overview(big) };
        let now = Window::of(&whole);
        let mut kept = all.clone();
        let (first, given, behind) = super::patch(&now, &now, &whole, &kept);
        assert!(behind);
        patched(&mut kept, &given, 8);
        let (second, _, behind) = super::patch(&now, &now, &whole, &kept);
        assert!(!behind);
        let mut sent: Vec<u64> = first.older_tasks.iter().chain(&second.older_tasks).map(|t| t.id.0).collect();
        sent.sort_unstable();
        assert_eq!(sent, [1, 2]);
        // One past what any patch could hold isn't behind on: phones keep what they have.
        let mut huge = tasks.clone();
        huge[0].title = "t".repeat(OLDER_ROW_BYTES);
        huge[1].title = "renamed".into();
        let whole = Overview { rev: 9, ..overview(huge) };
        let now = Window::of(&whole);
        let (patch, _, behind) = super::patch(&now, &now, &whole, &all);
        assert!(!behind);
        assert_eq!(patch.older_tasks.iter().map(|t| t.id.0).collect::<Vec<_>>(), [2]);
    }

    /// A task that changed as it left the window goes with the patch, as the phone puts the row it had in place of any;
    /// one a page gave the phone goes when it differs from what the page had, though it is as the window last sent had
    /// it.
    #[test]
    fn a_patch_has_what_left_the_window_and_what_pages_gave() {
        let tasks: Vec<TaskOverview> = (1..=61).map(|i| task(i, "written", i)).collect();
        let before = Window::of(&overview(tasks.clone()));
        assert!(before.view.tasks.iter().any(|t| t.id.0 == 2) && !before.view.tasks.iter().any(|t| t.id.0 == 1));
        let mut next = tasks.clone();
        next[1].state = TaskState::Passed;
        next.push(task(62, "written", 62));
        let whole = overview(next.clone());
        let after = Window::of(&whole);
        let (patch, given, behind) = patch(&before, &after, &whole, &Kept::default());
        assert!(!behind && patch.removed == [TaskId(2)]);
        let older: Vec<(u64, TaskState)> = patch.older_tasks.iter().map(|t| (t.id.0, t.state)).collect();
        assert_eq!(older, [(2, TaskState::Passed)]);
        assert_eq!(given, [(TaskId(2), row_version(&next[1]))]);
        // A page gave the phone the new state first: the window's row it puts in place of that goes back to it.
        let page = kept_of(&next[1..2], 3);
        let (patch, _, _) = super::patch(&before, &after, &whole, &page);
        assert_eq!(patch.older_tasks.iter().map(|t| t.state).collect::<Vec<_>>(), [TaskState::Passed]);
        // Unchanged as it left: the phone has it as the window had it.
        let (patch, given, _) =
            super::patch(&before, &Window::of(&overview(tasks.clone())), &overview(tasks.clone()), &page);
        assert!(patch.older_tasks.is_empty());
        assert!(given.is_empty(), "nothing left the window");

        // Task 1 went from A to B and back while the phone read B in a page.
        let mut b = tasks.clone();
        b[0].title = "B".into();
        let mut kept = kept_of(&b[..1], 9);
        let (patch, given, _) = super::patch(&before, &before, &overview(tasks.clone()), &kept);
        assert_eq!(patch.older_tasks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Task 1"]);
        patched(&mut kept, &given, 9);
        let (patch, _, _) = super::patch(&before, &before, &overview(tasks), &kept);
        assert!(patch.older_tasks.is_empty(), "as the last patch had it");
    }

    /// What a phone has of a task: a page doesn't undo a patch of a later overview (the phone keeps the patch's row
    /// over it), a state doesn't stand in for a row, and one given again is let go last.
    #[test]
    fn what_a_phone_keeps() {
        let one = TaskId(1);
        let row = |v: &str| Has::Row(v.into());
        let mut kept = Kept::default();
        kept.patched(one, "10".into(), 10);
        kept.read(one, "9".into(), 9);
        assert_eq!(kept.get(&one), Some(&row("10")), "a page read before the patch");
        kept.read(one, "11".into(), 11);
        assert_eq!(kept.get(&one), Some(&row("11")));
        kept.patched(one, "12".into(), 10);
        assert_eq!(kept.get(&one), Some(&row("12")), "the phone puts a patch's row in place of any");
        kept.read_state(one, TaskState::Passed, 0, 13);
        assert_eq!(kept.get(&one), Some(&row("12")), "its row is what it goes by");
        kept.read_state(TaskId(2), TaskState::Passed, 0, 13);
        assert_eq!(kept.get(&TaskId(2)), Some(&Has::State(TaskState::Passed, 0)), "nothing else of it");

        let mut kept = Kept::default();
        for i in 1..=KEPT as u64 {
            kept.read(TaskId(i), i.to_string(), 1);
        }
        kept.read(one, "1".into(), 2);
        kept.read(TaskId(KEPT as u64 + 1), "0".into(), 2);
        assert!(kept.contains(&one) && !kept.contains(&TaskId(2)), "the least recently given goes");
        assert_eq!(kept.order.len(), KEPT);
    }

    /// What a phone says it keeps is what it is patched by: the rows that differ, those gone, and a task it has only
    /// the state of once that state or its issues change; back after this computer forgot what it sent, the same and
    /// the rest of the overview whole, its pages kept. What it was given and didn't say it has may be on its way.
    #[test]
    fn what_a_phone_says_it_keeps() {
        let tasks: Vec<TaskOverview> = (1..=100).map(|i| task(i, "written", i)).collect();
        let whole = Overview { rev: 5, ..overview(tasks.clone()) };
        let window = Window::of(&whole);
        let said = |ids: &[u64], stale: &[u64]| -> Vec<RowVersion> {
            ids.iter()
                .map(|&id| RowVersion {
                    id: TaskId(id),
                    v: if stale.contains(&id) { "old".into() } else { row_version(&tasks[id as usize - 1]) },
                })
                .collect()
        };
        let as_it_is = Kept::reported(&said(&[3, 2, 1], &[]), &[(TaskId(4), TaskState::Written, 0)], 5, None);
        assert!(!as_it_is.behind(&window, &whole), "as the computer has them");
        let (patch, _, _) = patch(&window, &window, &whole, &as_it_is);
        assert!(patch.older_tasks.is_empty() && patch.deleted.is_empty());

        // Task 2 it has an older row of, 9 gone from the computer, 4 (only its state) passed review.
        let mut now_tasks = tasks.clone();
        now_tasks[3].state = TaskState::Passed;
        let now_whole = Overview { rev: 6, ..overview(now_tasks.clone()) };
        let now = Window::of(&now_whole);
        let states = [(TaskId(4), TaskState::Written, 0), (TaskId(9), TaskState::Written, 0)];
        let kept = Kept::reported(&said(&[3, 2, 1], &[2]), &states, 5, None);
        let gone = Kept::reported(&[RowVersion { id: TaskId(500), v: "x".into() }], &[], 5, None);
        assert!(kept.behind(&window, &whole) && gone.behind(&window, &whole));
        let (patch, given, behind) = super::patch(&window, &now, &now_whole, &kept);
        assert!(!behind);
        let older: Vec<u64> = patch.older_tasks.iter().map(|t| t.id.0).collect();
        assert_eq!(older, [4, 2], "the latest first");
        assert_eq!(given.iter().map(|(id, _)| id.0).collect::<Vec<_>>(), [4, 2]);
        // One with only its state, reviewed again: issues still, one found and not three (one the window left out to
        // fit, as tasks with issues are in it otherwise).
        let mut again = task(5, "issues", 5);
        again.review = Some(
            serde_json::from_value(serde_json::json!({"finishedAt": 1, "ok": false, "verdict": "issues", "issues": 1}))
                .unwrap(),
        );
        assert!(
            Has::State(TaskState::Issues, 3).differs(&again, "")
                && !Has::State(TaskState::Issues, 1).differs(&again, "")
        );
        let (patch, _, _) = super::patch(&window, &now, &now_whole, &gone);
        assert_eq!(patch.deleted, [TaskId(500)]);

        // This computer doesn't know what it sent: the window's rows that differ, and the same outside it; all else of
        // the overview, so a field gone back to its default goes on the phone too, but its pages kept.
        let rows: Vec<RowVersion> = window.view.tasks.iter().map(|t| RowVersion { id: t.id, v: t.v.clone() }).collect();
        let (patch, given, behind) = resume_kept(&now, &now_whole, 5, &rows, &kept);
        assert!(patch.whole && patch.keep_older && !behind);
        assert_eq!(patch.older_tasks.iter().map(|t| t.id.0).collect::<Vec<_>>(), [4, 2]);
        assert_eq!(given.len(), 2);
        assert!(patch.tasks.is_empty(), "the window is as it has it");
        let mut had = serde_json::to_value(Overview { dispatch_disabled: true, ..window.view.clone() }).unwrap();
        patch.apply(&mut had);
        assert!(had.get("dispatchDisabled").is_none(), "{:?}", had.get("dispatchDisabled"));

        // Given since, and not said in the next sync (a page's answer on its way): taken to be had still.
        let mut before = kept.clone();
        before.read(TaskId(20), "20".into(), 6);
        before.read_state(TaskId(21), TaskState::Written, 0, 6);
        let next = Kept::reported(&said(&[3], &[]), &[], 6, Some(&before));
        assert_eq!(next.get(&TaskId(20)), Some(&Has::Row("20".into())));
        assert_eq!(next.get(&TaskId(21)), Some(&Has::State(TaskState::Written, 0)));
        assert!(!next.contains(&TaskId(2)) && !next.contains(&TaskId(4)), "what it said before and not now it let go");
        let mut long_ago = before.clone();
        for (_, (_, _, given)) in long_ago.has.iter_mut() {
            *given = given.and_then(|at| at.checked_sub(UNSAID));
        }
        let next = Kept::reported(&said(&[3], &[]), &[], 6, Some(&long_ago));
        assert!(!next.contains(&TaskId(20)), "lost with a connection: it says what it has next time");

        // Task 4 it has only the state of, then a page gives its row, and a sync before the page lands says the state:
        // it has either by now, so a rename (the state as it was) reaches it ...
        let mut before = kept.clone();
        before.read(TaskId(4), row_version(&tasks[3]), 6);
        let next = Kept::reported(&said(&[3], &[]), &[(TaskId(4), TaskState::Written, 0)], 6, Some(&before));
        assert_eq!(next.get(&TaskId(4)), Some(&Has::StateOrRow(TaskState::Written, 0, row_version(&tasks[3]))));
        let mut renamed = tasks.clone();
        renamed[3].title = "Renamed".into();
        let renamed_whole = Overview { rev: 7, ..overview(renamed) };
        assert!(next.behind(&Window::of(&renamed_whole), &renamed_whole));
        // ... and so does the row of a patch it lost: 4 passed review, and the sync after the patch says the state it had.
        let mut before = kept.clone();
        before.patched(TaskId(4), row_version(&now_tasks[3]), 6);
        let lost = Kept::reported(&said(&[3], &[]), &[(TaskId(4), TaskState::Written, 0)], 6, Some(&before));
        assert!(lost.behind(&now, &now_whole));
        let (patch, ..) = super::patch(&now, &now, &now_whole, &lost);
        assert_eq!(patch.older_tasks.iter().map(|t| t.id.0).collect::<Vec<_>>(), [4]);
        let again = Kept::reported(&said(&[3], &[]), &[(TaskId(4), TaskState::Written, 0)], 6, Some(&lost));
        assert!(again.behind(&now, &now_whole), "said again before the row came: either still");
        let had = Kept::reported(&[RowVersion { id: TaskId(4), v: row_version(&now_tasks[3]) }], &[], 6, Some(&lost));
        assert!(!had.behind(&now, &now_whole), "once it says the row, the row is what it has");
        // Only a state on its way: what the phone says goes.
        let mut before = kept.clone();
        before.read_state(TaskId(30), TaskState::Written, 0, 6);
        let next = Kept::reported(&said(&[3], &[]), &[(TaskId(30), TaskState::Passed, 0)], 6, Some(&before));
        assert_eq!(next.get(&TaskId(30)), Some(&Has::State(TaskState::Passed, 0)));
    }

    /// All a phone says it keeps is kept, however much it was given since: what it may have had of that takes the room
    /// left, and goes first when tasks are let go.
    #[test]
    fn what_a_phone_says_goes_first() {
        let rows: Vec<RowVersion> =
            (1..KEPT as u64).map(|id| RowVersion { id: TaskId(id), v: id.to_string() }).collect();
        let (stated, other) = (TaskId(5000), TaskId(6000));
        // A page with the row of one it says the state of, and another, lost before the sync.
        let mut before = Kept::default();
        before.read(stated, "s".into(), 1);
        before.read(other, "o".into(), 1);
        let kept = Kept::reported(&rows, &[(stated, TaskState::Written, 0)], 1, Some(&before));
        assert_eq!((kept.has.len(), kept.order.len()), (KEPT, KEPT));
        assert_eq!(kept.get(&stated), Some(&Has::StateOrRow(TaskState::Written, 0, "s".into())));
        assert!(rows.iter().all(|r| kept.contains(&r.id)) && !kept.contains(&other));
        let gone = Overview { rev: 2, ..overview(Vec::new()) };
        let (patch, ..) = super::patch(&Window::of(&gone), &Window::of(&gone), &gone, &kept);
        assert!(patch.deleted.contains(&stated), "its deletion goes");
        let room = Kept::reported(&rows[..10], &[(stated, TaskState::Written, 0)], 1, Some(&before));
        assert!(room.contains(&other));
        assert_eq!(room.order.front(), Some(&other));
        assert_eq!(room.order.len(), room.has.len());
    }

    /// Tasks let go all at once are all let go.
    #[test]
    fn kept_tasks_go_together() {
        let mut kept = kept_of(&(1..=3).map(|i| task(i, "written", i)).collect::<Vec<_>>(), 1);
        kept.remove(&[TaskId(1), TaskId(2), TaskId(3)]);
        assert_eq!(kept.ids().count(), 0);
        assert!(kept.order.is_empty());
    }

    /// The history goes past plans made in the same millisecond, and has their tasks the window left out; the window
    /// keeps the tasks of the plans it has whatever it leaves out to fit.
    #[test]
    fn plans_and_their_tasks() {
        let mut whole = overview((1..=200).map(|i| task(i, "written", i)).collect());
        whole.plans = (1..=20).map(|i| plan(i, 100 + i / 2, "approved", &[i, 200])).collect();
        let window = view(&whole);
        let mut seen = Vec::new();
        let mut tasks = Vec::new();
        let mut before = None;
        loop {
            let PlanPage { plans, tasks: page_tasks, more, .. } = plan_page(&whole, &window, before, 1);
            let last = plans.last().unwrap();
            before = Some((last.created_at, Some(last.id)));
            seen.extend(plans.iter().map(|p| p.id));
            tasks.extend(page_tasks.into_iter().map(|t| t.id.0));
            if !more {
                break;
            }
        }
        assert_eq!(seen, (1..=10).rev().collect::<Vec<_>>(), "each of the ten left out, none skipped");
        assert_eq!(tasks, (1..=10).rev().collect::<Vec<_>>(), "task 200 is in the window, not again");
        let PlanPage { plans: old_way, more, .. } = plan_page(&whole, &window, Some((105, None)), 0);
        assert!(!more && old_way.iter().all(|p| p.created_at < 105), "a phone without the id as before");

        // A plan with more tasks than a page holds: those that fit, and how far the rest got; the next plan on a page of
        // its own.
        let mut huge = overview((1..=300).map(|i| task(i, "written", i)).collect());
        for t in &mut huge.tasks {
            t.title = "t".repeat(2_000);
        }
        let planned: Vec<u64> = (1..=150).collect();
        huge.plans = (1..=12)
            .map(|i| match i {
                1 => plan(i, i, "approved", &[151]),
                2 => plan(i, i, "approved", &planned),
                _ => plan(i, i, "approved", &[]),
            })
            .collect();
        let window = view(&huge);
        let PlanPage { plans, tasks, states, more, .. } = plan_page(&huge, &window, None, 0);
        assert_eq!(plans.iter().map(|p| p.id).collect::<Vec<_>>(), [2], "1 has a page of its own");
        assert!(more && !tasks.is_empty() && tasks.len() < 150);
        assert!(serialized(&plans) + serialized(&tasks) <= PAGE_BYTES);
        let told: HashSet<u64> = tasks.iter().map(|t| t.id.0).chain(states.keys().map(|t| t.0)).collect();
        let in_window: HashSet<u64> = window.tasks.iter().map(|t| t.id.0).collect();
        assert!(
            planned.iter().all(|id| told.contains(id) || in_window.contains(id)),
            "every task of it, one way or another"
        );
        assert!(states.values().all(|s| *s == TaskState::Written));
        // One with issues found: how many, for the phone to say.
        let last = huge.tasks.iter_mut().find(|t| t.id.0 == 150).unwrap();
        last.state = TaskState::Issues;
        last.review =
            serde_json::from_value(serde_json::json!({"finishedAt": 1, "ok": true, "verdict": "issues", "issues": 3}))
                .ok();
        let PlanPage { states, issues, .. } = plan_page(&huge, &window, None, 0);
        assert_eq!(states.get(&TaskId(150)), Some(&TaskState::Issues));
        assert_eq!(issues, BTreeMap::from([(TaskId(150), 3)]));

        // A task the plan names twice is counted once: the next one still fits.
        let mut twice = overview((1..=100).map(|i| task(i, "written", i)).collect());
        twice.tasks[0].title = "t".repeat(40_000);
        twice.tasks[1].title = "t".repeat(15_000);
        twice.plans = (1..=12).map(|i| plan(i, i, "approved", if i == 1 { &[1, 1, 2] } else { &[] })).collect();
        let window = view(&twice);
        let PlanPage { tasks, .. } = plan_page(&twice, &window, Some((2, None)), 0);
        assert_eq!(tasks.iter().map(|t| t.id.0).collect::<Vec<_>>(), [1, 2]);

        let mut big = overview((1..=60).map(|i| task(i, "written", i)).collect());
        big.plans = vec![plan(1, 1, "proposed", &[2])];
        big.plans[0].title = "t".repeat(170_000);
        let window = view(&big);
        assert!(serialized(&window) <= VIEW_BYTES);
        assert!(window.tasks.len() < 60, "{}", window.tasks.len());
        assert!(window.tasks.iter().any(|t| t.id.0 == 2), "the plan's task stays");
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
