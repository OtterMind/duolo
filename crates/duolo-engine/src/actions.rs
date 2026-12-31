//! The action list: generic actions in plans (`duolo_core::PlanAction`), see docs/dispatch-bot.md.
//!
//! Each kind checks its params, writes its plan-card line, runs, and explains itself to the bot; the risk level decides whether the bot may
//! do it without approval (`Settings::needs_approval`). Adding a built-in kind is one entry in [`Engine::actions`]; layers
//! above the engine add theirs with [`Engine::add_action`] (the plugin host's `plugin.install`, later plugins' `bot_tools`).
//! Plan cards, phones and the CLI need no change either way.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use duolo_core::wire::TaskState;
use duolo_core::{
    t, tf, ActionOutcome, ActionStatus, Plan, PlanAction, PlanId, PlanStatus, Risk, Settings, State, TaskId, UserError,
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

use crate::engine::Engine;
use crate::events::now_millis;
use crate::status::AgentStatus;

/// A plan-card line: translated title and detail, and the task it concerns (clicking opens it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Described {
    pub title: String,
    pub detail: String,
    pub task: Option<TaskId>,
}

/// A kind of action.
pub trait Action: Send + Sync {
    /// The kind written in plans, e.g. `worktree.clean`.
    fn kind(&self) -> &str;
    fn risk(&self) -> Risk;
    /// Guide for the bot (English): when to use it and how to write params.
    fn guide(&self) -> &str;
    /// Checks params before proposing or running; nothing slow under the lock.
    fn check(&self, engine: &Engine, params: &Value) -> Result<()>;
    /// Validates and optionally normalizes/enriches params before proposing or running (for example capturing
    /// optimistic concurrency tokens at proposal time). Nothing slow under the lock.
    fn prepare(&self, engine: &Engine, params: &mut Value) -> Result<()> {
        self.check(engine, params)
    }
    /// The plan-card line; called on every UI refresh, so it only reads state, never disk or git.
    fn describe(&self, state: &State, params: &Value) -> Described;
    /// Runs it and returns a sentence (translated) for the bot and the plan. Slow work happens outside the lock.
    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String>;
    /// Whether this action always requires explicit human approval, even if `bot_approval` overrides its risk level.
    fn mandatory_approval(&self) -> bool {
        false
    }
    /// A card on the bot's home that offers it to the user; most actions have none.
    fn card(&self) -> Option<Card> {
        None
    }
}

/// A card on the bot's home (`Action::card`): already translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    /// A name from the shared icon set.
    pub icon: String,
    pub title: String,
    pub body: String,
}

/// Actions that come and go (a plugin's `bot_tools` while it is on), asked for every time the list is needed.
pub type ActionSource = Arc<dyn Fn() -> Vec<Arc<dyn Action>> + Send + Sync>;

impl Engine {
    /// All actions: the built-in ones, those added with [`Engine::add_action`], then those of the sources added
    /// with [`Engine::add_action_source`]. A kind listed earlier wins.
    pub fn actions(&self) -> Vec<Arc<dyn Action>> {
        let mut all: Vec<Arc<dyn Action>> =
            builtin_actions().into_iter().chain(self.extra_actions.iter().cloned()).collect();
        for action in self.action_sources.iter().flat_map(|source| source()) {
            if !all.iter().any(|a| a.kind() == action.kind()) {
                all.push(action);
            }
        }
        all
    }

    /// Adds actions that come and go, such as plugins' `bot_tools`: `source` is asked every time.
    pub fn add_action_source(&mut self, source: ActionSource) {
        self.action_sources.push(source);
    }

    /// Adds an action from a layer above the engine. A kind that is already there is replaced, so registering
    /// again (a plugin reloaded) never lists it twice; built-in kinds can't be replaced.
    pub fn add_action(&mut self, action: Arc<dyn Action>) {
        if builtin_actions().iter().any(|a| a.kind() == action.kind()) {
            return;
        }
        self.extra_actions.retain(|a| a.kind() != action.kind());
        self.extra_actions.push(action);
    }

    /// Finds an action by kind; `unknownAction` when there is none.
    pub fn action(&self, kind: &str) -> Result<Arc<dyn Action>> {
        self.actions()
            .into_iter()
            .find(|a| a.kind() == kind)
            .ok_or_else(|| UserError::UnknownAction { kind: kind.into() }.into())
    }

    /// Whether this action needs your approval now (mandatory approval or risk-level settings).
    pub fn action_needs_approval(&self, action: &dyn Action) -> bool {
        action.mandatory_approval()
            || Settings::load(&self.paths().settings_file()).unwrap_or_default().needs_approval(action.risk())
    }

    /// Whether the task's agent is working or waiting for you: what this process sees plus the live status the desktop app writes (for the CLI).
    pub(crate) fn task_busy(&mut self, task: TaskId) -> bool {
        let here = self
            .writer_key(task)
            .is_ok_and(|key| matches!(self.agent_status(key), AgentStatus::Running | AgentStatus::NeedsInput));
        let live = crate::task_status::read_live(self.paths()).and_then(|tasks| tasks.get(&task).copied());
        here || live.is_some_and(|l| l.reviewing || matches!(l.state, TaskState::Writing | TaskState::NeedsYou))
    }
}

fn builtin_actions() -> [Arc<dyn Action>; 2] {
    [Arc::new(CleanWorktree), Arc::new(ArchiveTask)]
}

#[track_caller]
fn lock(engine: &Mutex<Engine>) -> crate::held::Held<'_> {
    crate::held::lock(engine)
}

/// Reads params in the action's format; `actionInvalid` when they don't parse, so the bot sees what's wrong.
fn params<T: DeserializeOwned>(kind: &str, params: &Value) -> Result<T> {
    serde_json::from_value(params.clone())
        .map_err(|err| UserError::ActionInvalid { kind: kind.into(), detail: err.to_string() }.into())
}

/// Params of an action on a single task.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OnTask {
    task: u64,
}

/// Whether the task's worktree may be touched: the task exists, isn't the bot, and doesn't run in the project folder itself.
fn own_worktree(engine: &Engine, task: TaskId) -> Result<()> {
    let found = engine.state().task(task).ok_or(UserError::TaskNotFound)?;
    if engine.is_bot(task) {
        return Err(UserError::BotTask.into());
    }
    if found.in_place {
        return Err(UserError::NeedsGit.into());
    }
    Ok(())
}

fn task_title(state: &State, task: TaskId) -> String {
    state.task(task).map(|t| t.title.clone()).unwrap_or_default()
}

/// Removes build output from a task's worktree (see `duolo_git::build_dirs`); a rebuild brings it back.
struct CleanWorktree;

impl Action for CleanWorktree {
    fn kind(&self) -> &str {
        "worktree.clean"
    }

    fn risk(&self) -> Risk {
        Risk::Reversible
    }

    fn guide(&self) -> &str {
        "Delete the build output in a task's worktree (git-ignored build folders such as node_modules or target, \
or any ignored folder with a CACHEDIR.TAG) to free disk space. Code, branches and uncommitted changes are \
untouched; the next build brings the folders back. Refused while the task's agent is working. \
Params: {\"task\": <number>}."
    }

    fn check(&self, engine: &Engine, params: &Value) -> Result<()> {
        let p: OnTask = self::params(self.kind(), params)?;
        own_worktree(engine, TaskId(p.task))
    }

    fn describe(&self, state: &State, params: &Value) -> Described {
        let task = params.get("task").and_then(Value::as_u64).map(TaskId);
        let Some(task) = task else { return Described { title: self.kind().into(), ..Described::default() } };
        let scan = crate::patrol::scanned(state, task);
        Described {
            title: tf("action.cleanTitle", &[("id", &task), ("title", &task_title(state, task))]),
            detail: scan.map_or_else(String::new, |s| {
                tf(
                    "action.cleanDetail",
                    &[("dirs", &s.dirs.join(" · ")), ("size", &duolo_core::text::format_bytes(s.bytes))],
                )
            }),
            task: Some(task),
        }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p: OnTask = self::params(self.kind(), params)?;
        let task = TaskId(p.task);
        let (checkouts, names) = {
            let mut engine = lock(engine);
            own_worktree(&engine, task)?;
            if engine.task_busy(task) {
                return Err(UserError::TaskBusy.into());
            }
            // Each checkout of a multi-repo task (the folder holding them is no repository), under its name.
            let checkouts: Vec<(Option<String>, PathBuf)> = engine
                .state()
                .task(task)
                .map(|t| {
                    t.checkouts().into_iter().map(|c| (c.name.map(String::from), c.worktree.to_path_buf())).collect()
                })
                .unwrap_or_default();
            (checkouts, Settings::load(&engine.paths().settings_file()).unwrap_or_default().build_dirs())
        };
        let (mut removed, mut freed) = (Vec::new(), 0);
        for (name, worktree) in &checkouts {
            let (dirs, bytes) = remove_build_dirs(worktree, &names)?;
            removed.extend(
                dirs.into_iter().map(|d| name.as_ref().map_or_else(|| d.clone(), |name| format!("{name}/{d}"))),
            );
            freed += bytes;
        }
        lock(engine).update(|state| {
            crate::patrol::forget_cleaned(state, task);
            Ok(())
        })?;
        if removed.is_empty() {
            return Ok(tf("action.cleanNothing", &[("id", &task)]));
        }
        Ok(tf(
            "action.cleaned",
            &[("id", &task), ("dirs", &removed.join(" · ")), ("size", &duolo_core::text::format_bytes(freed))],
        ))
    }
}

/// Removes build output in `worktree`; returns what was removed (relative paths) and the bytes freed. Skips what can't be removed and goes on.
fn remove_build_dirs(worktree: &Path, names: &[String]) -> Result<(Vec<String>, u64)> {
    let mut removed = Vec::new();
    let mut freed = 0;
    for rel in duolo_git::build_dirs(worktree, names)? {
        let path = worktree.join(&rel);
        let size = crate::patrol::disk_usage(&path);
        // Don't follow symlinks: remove the link itself, leave its target alone.
        let result = match path.symlink_metadata() {
            Ok(meta) if meta.file_type().is_symlink() => std::fs::remove_file(&path),
            Ok(_) => std::fs::remove_dir_all(&path),
            Err(err) => Err(err),
        };
        match result {
            Ok(()) => {
                freed += size;
                removed.push(rel.to_string_lossy().replace('\\', "/"));
            }
            Err(err) => eprintln!("clean: cannot remove {}: {err}", path.display()),
        }
    }
    Ok((removed, freed))
}

/// Archive a task: like `duolo close`, uncommitted changes are saved to its branch first, then the worktree is removed.
struct ArchiveTask;

impl Action for ArchiveTask {
    fn kind(&self) -> &str {
        "task.archive"
    }

    fn risk(&self) -> Risk {
        Risk::Hard
    }

    fn guide(&self) -> &str {
        "Archive a task the user no longer needs (merged, abandoned, or long idle): uncommitted changes are saved \
to its branch, then its worktree is removed. The branch stays, so nothing is lost. Params: {\"task\": <number>}."
    }

    fn check(&self, engine: &Engine, params: &Value) -> Result<()> {
        let p: OnTask = self::params(self.kind(), params)?;
        let task = TaskId(p.task);
        engine.state().task(task).ok_or(UserError::TaskNotFound)?;
        if engine.is_bot(task) {
            return Err(UserError::BotTask.into());
        }
        Ok(())
    }

    fn describe(&self, state: &State, params: &Value) -> Described {
        let task = params.get("task").and_then(Value::as_u64).map(TaskId);
        let Some(task) = task else { return Described { title: self.kind().into(), ..Described::default() } };
        let detail = match crate::patrol::scanned(state, task) {
            Some(s) if s.commits == 0 && s.files == 0 => t("action.archiveClean"),
            Some(s) => tf("action.archiveSaves", &[("commits", &s.commits), ("files", &s.files)]),
            None => state.task(task).map(|t| tf("action.archiveBranch", &[("branch", &t.branch)])).unwrap_or_default(),
        };
        Described {
            title: tf("action.archiveTitle", &[("id", &task), ("title", &task_title(state, task))]),
            detail,
            task: Some(task),
        }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let p: OnTask = self::params(self.kind(), params)?;
        let task = TaskId(p.task);
        let title = {
            let engine = lock(engine);
            self.check(&engine, params)?;
            task_title(engine.state(), task)
        };
        let closed = crate::ops::close_task(engine, task)?;
        let mut note = tf("action.archived", &[("id", &task), ("title", &title)]);
        if let Some(branch) = closed.saved_to {
            note.push(' ');
            note.push_str(&tf("task.savedTo", &[("branch", &branch)]));
        }
        Ok(note)
    }
}

/// Runs one action and records the result as an [`ActionOutcome`].
pub(crate) fn perform(engine: &Mutex<Engine>, action: &PlanAction) -> ActionOutcome {
    outcome(&run_one(engine, action))
}

fn run_one(engine: &Mutex<Engine>, action: &PlanAction) -> Result<String> {
    let found = lock(engine).action(&action.kind);
    found.and_then(|a| a.run(engine, &action.params))
}

fn outcome(result: &Result<String>) -> ActionOutcome {
    match result {
        Ok(note) => ActionOutcome { status: ActionStatus::Done, note: note.clone(), at: now_millis() },
        Err(err) => {
            ActionOutcome { status: ActionStatus::Failed, note: duolo_core::error::describe(err), at: now_millis() }
        }
    }
}

/// The bot (or the CLI) runs an action directly. With `by_bot` the risk-level settings apply: one needing approval gets `actionNeedsApproval`
/// so the bot puts it in a plan; what runs is recorded as an approved plan (`direct`) shown in the chat. Returns what was done.
pub fn run_direct(
    engine: &Mutex<Engine>,
    kind: &str,
    mut params: Value,
    reason: Option<String>,
    by_bot: bool,
) -> Result<String> {
    let action = {
        let engine = lock(engine);
        let action = engine.action(kind)?;
        action.prepare(&engine, &mut params)?;
        if by_bot && engine.action_needs_approval(action.as_ref()) {
            return Err(UserError::ActionNeedsApproval { kind: kind.into() }.into());
        }
        action
    };
    let title = action.describe(lock(engine).state(), &params).title;
    let mut item = PlanAction { kind: kind.into(), params, reason, outcome: None };
    let result = run_one(engine, &item);
    item.outcome = Some(outcome(&result));
    if by_bot {
        let mut engine = lock(engine);
        if engine.dispatch_enabled() {
            engine.update(|state| {
                record_direct(state, title, item);
                Ok(())
            })?;
        }
    }
    // The caller gets the error itself, so the bot sees which one (`pluginNotInCatalog`…) and not a generic failure.
    result
}

/// A directly run action is recorded as an approved plan holding just that item.
fn record_direct(state: &mut State, title: String, action: PlanAction) -> PlanId {
    let id = state.next_plan_id;
    state.next_plan_id += 1;
    let now = now_millis();
    state.plans.push(Plan {
        id,
        title,
        created_at: now,
        items: Vec::new(),
        automations: Vec::new(),
        actions: vec![action],
        direct: true,
        auto: false,
        starting: false,
        by_others: false,
        agreement: None,
        conflicts: Vec::new(),
        status: PlanStatus::Approved,
        decided_at: Some(now),
    });
    id
}

/// The bot's guide to actions: one paragraph per kind, with its risk level.
pub(crate) fn guide(engine: &Engine) -> String {
    engine
        .actions()
        .iter()
        .map(|a| format!("  - `{}` (risk: {}): {}", a.kind(), a.risk().name(), a.guide()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn unknown_kinds_and_bad_params_are_refused() {
        let (_dir, engine, _) = engine_with_repo();
        let err = engine.action("nope.nothing").err().unwrap();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("unknownAction"));
        let clean = engine.action("worktree.clean").unwrap();
        let err = clean.check(&engine, &serde_json::json!({"tasks": 1})).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionInvalid"));
        let err = clean.check(&engine, &serde_json::json!({"task": 999})).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::TaskNotFound));
    }

    #[test]
    fn cleaning_removes_only_ignored_build_folders() {
        let (dir, mut engine, project) = engine_with_repo();
        let task = engine.create_task(&project, "Build things").unwrap();
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        write(&worktree.join(".gitignore"), "node_modules/\nnotes/\n");
        write(&worktree.join("node_modules/pkg/index.js"), "x");
        write(&worktree.join("notes/todo.md"), "keep me");
        write(&worktree.join("src/main.rs"), "fn main() {}");
        let engine = Mutex::new(engine);
        let note = run_direct(&engine, "worktree.clean", serde_json::json!({"task": task.0}), None, false).unwrap();
        assert!(note.contains("node_modules"), "{note}");
        assert!(!worktree.join("node_modules").exists());
        assert!(worktree.join("notes/todo.md").exists(), "ignored directories not on the list are left alone");
        assert!(worktree.join("src/main.rs").exists());
        drop(dir);
    }

    #[test]
    fn cleaning_a_multi_repo_task_goes_through_each_repository() {
        let (dir, mut engine, _) = engine_with_repo();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let project = engine.add_project(&plain).unwrap();
        let api = engine.add_repo(&project, Some("api")).unwrap();
        let web = engine.add_repo(&project, Some("web")).unwrap();
        for repo in [&api, &web] {
            write(&repo.join(".gitignore"), "node_modules/\n");
            let ok = duolo_core::process::command("git")
                .current_dir(repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"])
                .status()
                .unwrap();
            assert!(ok.success());
        }
        let opts = crate::TaskOptions { repo: Some(api), repos: vec![web], ..Default::default() };
        let task = engine.create_task_with(&project, "Build things", &opts).unwrap();
        let found = engine.state().task(task).unwrap().clone();
        let (api, web) = (found.worktree.clone(), found.companions[0].worktree.clone());
        for worktree in [&api, &web] {
            write(&worktree.join(".gitignore"), "node_modules/\n");
            write(&worktree.join("node_modules/pkg/index.js"), "x");
        }
        let engine = Mutex::new(engine);
        let note = run_direct(&engine, "worktree.clean", serde_json::json!({"task": task.0}), None, false).unwrap();
        assert!(note.contains("api/node_modules") && note.contains("web/node_modules"), "{note}");
        assert!(!api.join("node_modules").exists() && !web.join("node_modules").exists());
        drop(dir);
    }

    #[test]
    fn the_bot_needs_approval_unless_the_settings_allow_and_its_direct_ones_are_recorded() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let task = engine.create_task(&project, "Old work").unwrap();
        let engine = Mutex::new(engine);
        let params = serde_json::json!({"task": task.0});
        let settings = lock(&engine).paths().settings_file();
        Settings::update(&settings, |s| s.bot_autonomy = Some(duolo_core::Autonomy::Ask)).unwrap();
        for kind in ["task.archive", "worktree.clean"] {
            let err = run_direct(&engine, kind, params.clone(), None, true).unwrap_err();
            assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));
        }
        // Reversible actions run directly once the user allows it.
        Settings::update(&settings, |s| {
            s.bot_approval.insert(Risk::Reversible, false);
        })
        .unwrap();
        let err = run_direct(&engine, "worktree.clean", serde_json::json!({"task": bot.0}), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::BotTask));
        run_direct(&engine, "worktree.clean", params, Some("idle".into()), true).unwrap();
        let engine = lock(&engine);
        let plan = engine.state().plans.last().unwrap();
        assert!(plan.direct && plan.status == PlanStatus::Approved);
        assert_eq!(plan.actions[0].outcome.as_ref().unwrap().status, ActionStatus::Done);
        assert_eq!(plan.actions[0].reason.as_deref(), Some("idle"));
    }
}
