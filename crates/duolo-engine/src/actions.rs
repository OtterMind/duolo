//! 动作清单：方案里通用的动作（`duolo_core::PlanAction`），见 docs/dispatch-bot.md。
//!
//! 每种动作自己负责检查参数、写给方案卡看的一行、执行和给 bot 的说明；风险等级决定 bot 能不能不经批准
//! 直接做（`Settings::needs_approval`）。加一种动作只在 [`Engine::actions`] 里加一项，方案卡、手机、
//! 命令行都不用改。以后插件的 `bot_tools` 也从这里接进来。

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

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

/// 方案卡上的一行：已经翻译好的标题和说明，涉及哪个任务（点了打开）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Described {
    pub title: String,
    pub detail: String,
    pub task: Option<TaskId>,
}

/// 一种动作。
pub trait Action: Send + Sync {
    /// 方案里写的种类，例如 `worktree.clean`。
    fn kind(&self) -> &'static str;
    fn risk(&self) -> Risk;
    /// 给 bot 的说明（英文）：什么时候用、参数怎么写。
    fn guide(&self) -> &'static str;
    /// 提方案、直接做之前检查参数，不拿着锁做费时的事。
    fn check(&self, engine: &Engine, params: &Value) -> Result<()>;
    /// 方案卡上的一行；每次刷新界面都会调用，只看状态，不碰磁盘和 git。
    fn describe(&self, state: &State, params: &Value) -> Described;
    /// 执行，返回告诉 bot、记在方案上的一句话（已经翻译好）。费时的事不拿着锁做。
    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String>;
}

impl Engine {
    /// 所有的动作。
    pub fn actions(&self) -> Vec<Arc<dyn Action>> {
        vec![Arc::new(CleanWorktree), Arc::new(ArchiveTask)]
    }

    /// 按种类找动作，没有时报 `unknownAction`。
    pub fn action(&self, kind: &str) -> Result<Arc<dyn Action>> {
        self.actions()
            .into_iter()
            .find(|a| a.kind() == kind)
            .ok_or_else(|| UserError::UnknownAction { kind: kind.into() }.into())
    }

    /// 这种动作现在要不要你批准（按设置里的风险等级）。
    pub fn action_needs_approval(&self, action: &dyn Action) -> bool {
        Settings::load(&self.paths().settings_file()).unwrap_or_default().needs_approval(action.risk())
    }

    /// 任务的 Agent 是不是正在干活或者在等你：这个进程里看得到的，加上桌面应用写下的实时状态（命令行里用）。
    pub(crate) fn task_busy(&mut self, task: TaskId) -> bool {
        let here = self
            .writer_key(task)
            .is_ok_and(|key| matches!(self.agent_status(key), AgentStatus::Running | AgentStatus::NeedsInput));
        let live = crate::task_status::read_live(self.paths()).and_then(|tasks| tasks.get(&task).copied());
        here || live.is_some_and(|l| l.reviewing || matches!(l.state, TaskState::Writing | TaskState::NeedsYou))
    }
}

fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|p| p.into_inner())
}

/// 按动作的参数格式读参数，读不懂报 `actionInvalid`，bot 看得到哪里不对。
fn params<T: DeserializeOwned>(kind: &str, params: &Value) -> Result<T> {
    serde_json::from_value(params.clone())
        .map_err(|err| UserError::ActionInvalid { kind: kind.into(), detail: err.to_string() }.into())
}

/// 只针对一个任务的动作的参数。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OnTask {
    task: u64,
}

/// 能动这个任务的工作目录：任务在，不是 bot，不是直接在项目文件夹里运行的。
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

/// 删掉任务工作目录里的构建产物（见 `duolo_git::build_dirs`），重新构建就回来了。
struct CleanWorktree;

impl Action for CleanWorktree {
    fn kind(&self) -> &'static str {
        "worktree.clean"
    }

    fn risk(&self) -> Risk {
        Risk::Reversible
    }

    fn guide(&self) -> &'static str {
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
        let (worktree, names) = {
            let mut engine = lock(engine);
            own_worktree(&engine, task)?;
            if engine.task_busy(task) {
                return Err(UserError::TaskBusy.into());
            }
            let worktree = engine.state().task(task).map(|t| t.worktree.clone()).unwrap_or_default();
            (worktree, Settings::load(&engine.paths().settings_file()).unwrap_or_default().build_dirs())
        };
        let (removed, freed) = remove_build_dirs(&worktree, &names)?;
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

/// 删掉 `worktree` 里的构建产物，返回删了哪些（相对路径）和腾出多少字节。删不掉的跳过，接着删别的。
fn remove_build_dirs(worktree: &Path, names: &[String]) -> Result<(Vec<String>, u64)> {
    let mut removed = Vec::new();
    let mut freed = 0;
    for rel in duolo_git::build_dirs(worktree, names)? {
        let path = worktree.join(&rel);
        let size = crate::patrol::disk_usage(&path);
        // 不跟着符号链接走：链接本身删掉，链到的地方不动。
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

/// 归档任务：和 `duolo close` 一样，没提交的改动先存到它的分支，再删掉工作目录。
struct ArchiveTask;

impl Action for ArchiveTask {
    fn kind(&self) -> &'static str {
        "task.archive"
    }

    fn risk(&self) -> Risk {
        Risk::Hard
    }

    fn guide(&self) -> &'static str {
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

/// 执行一个动作，把结果写成 [`ActionOutcome`]。
pub(crate) fn perform(engine: &Mutex<Engine>, action: &PlanAction) -> ActionOutcome {
    let found = lock(engine).action(&action.kind);
    let result = found.and_then(|a| a.run(engine, &action.params));
    match result {
        Ok(note) => ActionOutcome { status: ActionStatus::Done, note, at: now_millis() },
        Err(err) => {
            ActionOutcome { status: ActionStatus::Failed, note: duolo_core::error::describe(&err), at: now_millis() }
        }
    }
}

/// bot（或命令行）直接做一个动作。`by_bot` 时按设置的风险等级把关：要批准的报 `actionNeedsApproval`，
/// 让它放进方案；做了的记成一份已批准的方案（`direct`），对话里看得到。返回做了什么。
pub fn run_direct(
    engine: &Mutex<Engine>,
    kind: &str,
    params: Value,
    reason: Option<String>,
    by_bot: bool,
) -> Result<String> {
    let action = {
        let engine = lock(engine);
        let action = engine.action(kind)?;
        action.check(&engine, &params)?;
        if by_bot && engine.action_needs_approval(action.as_ref()) {
            return Err(UserError::ActionNeedsApproval { kind: kind.into() }.into());
        }
        action
    };
    let title = action.describe(lock(engine).state(), &params).title;
    let mut item = PlanAction { kind: kind.into(), params, reason, outcome: None };
    let outcome = perform(engine, &item);
    let failed = outcome.status == ActionStatus::Failed;
    let note = outcome.note.clone();
    item.outcome = Some(outcome);
    if by_bot {
        let mut engine = lock(engine);
        if engine.dispatch_enabled() {
            engine.update(|state| {
                record_direct(state, title, item);
                Ok(())
            })?;
        }
    }
    if failed {
        anyhow::bail!(note);
    }
    Ok(note)
}

/// 直接做了的动作记成一份已批准、只有这一项的方案。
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
        agreement: None,
        conflicts: Vec::new(),
        status: PlanStatus::Approved,
        decided_at: Some(now),
    });
    id
}

/// 给 bot 的动作说明：每种一段，带风险等级。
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
        assert!(worktree.join("notes/todo.md").exists(), "不在清单里的被忽略目录不动");
        assert!(worktree.join("src/main.rs").exists());
        drop(dir);
    }

    #[test]
    fn the_bot_needs_approval_for_hard_actions_and_its_direct_ones_are_recorded() {
        let (dir, mut engine, project) = engine_with_repo();
        let bot = engine.open_bot_in(dir.path()).unwrap();
        let task = engine.create_task(&project, "Old work").unwrap();
        let engine = Mutex::new(engine);
        let params = serde_json::json!({"task": task.0});
        let err = run_direct(&engine, "task.archive", params.clone(), None, true).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionNeedsApproval"));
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
