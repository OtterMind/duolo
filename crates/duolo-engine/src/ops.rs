//! 要花好几秒的操作：建 worktree、关任务。界面和后台循环共用一个加锁的 [`Engine`]，
//! 拿着锁做这些事，所有任务的按键和画面都会跟着卡住，所以分成几步，只在改状态时拿锁。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_core::{
    tf, AgentKey, AgentKind, AutomationId, Command, CommandResult, Decision, HandoffMode, HandoffSeen, Image,
    ProjectId, TaskId, UserError,
};

use crate::engine::{Closed, Engine, NewTask, TaskOptions};

mod belongs;
mod history;
pub use history::{
    first_start_pending, history_agents, import_session, resume_command, session_history, session_preview,
    unrecorded_turns, History, HistoryRow, HISTORY_LIMIT,
};
mod migrate;
pub use migrate::{
    orca_found, orca_import, orca_scan, OrcaImported, OrcaPick, OrcaProjectPick, OrcaScan, OrcaScanProject,
    OrcaScanSession,
};

// 看改动、合并、提 PR：同样不拿着锁做，见 `changes.rs`。
pub use crate::changes::{
    merge_check, merge_task, pr_target, pull_request, push_merge, set_base, task_branches, task_changes,
    task_diff_text, task_file_diff, task_files, MergeResult, TaskFileEntry, TaskFiles,
};
pub use crate::edit_file::{read_edit, save_edit, EditText, Saved};
pub use crate::notes::{list_notes, notes_dir, Note};
pub use crate::text_file::{read_text, TextFile};

#[track_caller]
fn lock(engine: &Mutex<Engine>) -> crate::held::Held<'_> {
    crate::held::lock(engine)
}

/// 别的设备发来的决定：还是要改时把这条交回给写代码的 Agent（桌面界面自己发这句话）。
/// `seen`: the round and the finding's revision the user decided on; an older phone doesn't say, and its decision is
/// taken as before.
fn decide_finding(
    engine: &Mutex<Engine>,
    task: TaskId,
    item: u32,
    decision: &str,
    seen: Option<(u32, u64)>,
) -> Result<()> {
    let must_fix = decision == "must_fix";
    if must_fix {
        get_writer_ready(engine, task);
    }
    let mut engine = lock(engine);
    let decision = if must_fix { Decision::MustFix } else { Decision::Accepted };
    let before = engine
        .state()
        .task(task)
        .and_then(|t| t.review.as_ref())
        .and_then(|r| r.findings.iter().find(|f| f.id == item))
        .cloned();
    engine.decide_finding_seen(task, item, decision, seen)?;
    if let (true, Some(before)) = (must_fix, before) {
        let text = tf("review.mustFix", &[("id", &item), ("text", &before.text)]);
        if let Err(err) = engine.send_message(task, &text) {
            // Not handed back: the finding is as the user saw it, to try again.
            if let Err(undo) = engine.put_finding(task, before) {
                eprintln!("cannot undo the decision on finding {item} of task {task}: {undo:#}");
                duolo_core::errors::failed("review.undo", &undo);
            }
            return Err(err);
        }
    }
    Ok(())
}

/// Sends review round `round`'s findings to fix (or only `items`), worded by [`Engine::findings_to_send`]: one wording
/// for the desktop and phones. `fixer`, when it isn't the writer, takes the task over with them as its request
/// ([`switch_writer`]). The findings handed back are noted ([`Engine::mark_findings_sent`]).
pub fn send_findings(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    task: TaskId,
    round: u32,
    items: Option<&[u32]>,
    fixer: Option<&AgentKind>,
) -> Result<()> {
    let (text, sent, key, seen_turn, takes_over) = {
        let engine = lock(engine);
        let key = engine.writer_key(task)?;
        let writer = engine.state().task(task).and_then(|t| t.agent(key.agent)).map(|a| a.kind.clone());
        let takes_over = fixer.filter(|kind| Some(*kind) != writer.as_ref()).cloned();
        let (text, sent) = engine.findings_to_send(task, round, items)?;
        (text, sent, key, engine.turn(key), takes_over)
    };
    if let Some(kind) = takes_over {
        let switched = switch_writer_if(engine, task, kind, &text);
        let mut engine = lock(engine);
        let fixer = engine.writer_key(task)?;
        // Switched (a start that failed after the switch is an error too): the findings are the new writer's
        // request whether or not it starts now. One that failed to start gets it when it is started again, so they
        // are handed back either way and the error is reported.
        let took_over = match &switched {
            Ok(to) => to.is_some(),
            Err(_) => fixer != key,
        };
        if took_over {
            let started = match switched {
                Ok(_) if !engine.agent_status(fixer).is_live() => engine.start_agent(fixer),
                Ok(_) => Ok(()),
                Err(err) => Err(err),
            };
            // The start's error first: it is what the user can act on.
            let tracked = engine.track_or_mark_findings(fixer, task, round, &sent, &text, started.is_ok());
            started?;
            return tracked;
        }
        // Not switched: an error says why. Otherwise the writer already is that agent: they go the usual way, to
        // the writer the user saw (one switched meanwhile refuses them below, rule 5).
        switched?;
    }
    // The hooks run without the lock: what to send is worked out again before it goes, and a round, item or writer
    // that changed meanwhile stops it (rule 5). Findings are marked sent only once actually delivered (immediately
    // when accepted, or later when flushed from the pending queue).
    send_checked_with(
        engine,
        origin,
        key,
        &text,
        &[],
        |engine| match engine.findings_message(task, round, items) {
            Ok(now) if now == text && engine.turn(key) == seen_turn => Ok(()),
            Ok(_) => Err(UserError::ReviewChanged.into()),
            Err(err) => Err(err),
        },
        |engine, original, effective| engine.send_findings_message(task, round, &sent, original, effective),
    )
}

/// Finds what a review by `kind` (the task's own reviewer when None) runs, before the lock is taken to start it.
pub fn find_reviewer(engine: &Mutex<Engine>, task: TaskId, kind: Option<&AgentKind>) {
    // Bound first: the lock is let go here.
    let (programs, kind) = {
        let engine = lock(engine);
        (engine.review_programs(task, kind), kind.cloned().or_else(|| engine.reviewer_of(task).ok()))
    };
    programs.iter().for_each(duolo_core::process::find_before_start);
    if let Some(kind) = kind {
        share_account_files(engine, &kind);
    }
}

/// [`Engine::start_self_review`], what it runs found before the lock is taken.
pub fn start_self_review(engine: &Mutex<Engine>, writer: AgentKey) -> Result<()> {
    // Which release runs there says whether it can review its own work.
    make_ready(engine, writer, true);
    lock(engine).start_self_review(writer)
}

/// Reviews the task with `reviewer` when given (remembered, like `duolo handoff --review`) or its own reviewer.
/// Everything is checked before anything changes (docs/design/mobile-architecture-rules.md, rule 5): one that arrives
/// while a review runs is refused (`reviewChanged`) rather than changing the reviewer and dropping its focus.
pub fn review_with(
    engine: &Mutex<Engine>,
    task: TaskId,
    reviewer: Option<String>,
    reason: Option<String>,
    focus: Option<String>,
) -> Result<()> {
    let kind = reviewer.clone().map(AgentKind);
    find_reviewer(engine, task, kind.as_ref());
    let mut engine = lock(engine);
    if engine.review_started_at(task).is_some() {
        return Err(UserError::ReviewChanged.into());
    }
    engine.check_open(task)?;
    engine.needs_git(task)?;
    if let Some(kind) = &reviewer {
        engine.available_agent(&AgentKind(kind.clone()))?;
    }
    if let Some(kind) = reviewer.map(AgentKind) {
        engine.set_reviewer(task, kind.clone())?;
        engine.set_default_reviewer(kind)?;
    }
    engine.start_review_with(task, reason, focus)
}

/// Checks what creating the task checks ([`Engine::task_ground`], then git), with the branch it will have; then a remote branch
/// picked as the base (`origin/topic`) is fetched, and the local branch tracking it (made now, or moved forward when
/// behind) becomes the base (`duolo_git::track_remote_branch`). Checked first: a task that can't be made leaves the
/// user's branches as they were. Fetching takes seconds: without the engine's lock.
fn local_base(engine: &Mutex<Engine>, project: &ProjectId, opts: &TaskOptions) -> Result<TaskOptions> {
    // Bound first: the guard must not live on while git runs.
    let ground = lock(engine).task_ground(project, opts)?;
    let repo = ground.check(opts)?;
    let defaults = ground.project.repo_bases;
    let chosen = opts.branch.as_deref().map(str::trim).filter(|b| !b.is_empty());
    let mut ready = opts.clone();
    // A repository the task chooses no base for starts from the project's default for it (project settings), while
    // that branch is still there, locally or on a remote.
    let default_of = |repo: &Path| {
        defaults
            .iter()
            .find(|(r, _)| duolo_core::paths::same_folder(r, repo))
            .map(|(_, base)| base.clone())
            .filter(|base| duolo_git::branch_exists(repo, base) || duolo_git::tracking_name(repo, base).is_some())
    };
    if let Some(repo) = &repo {
        if ready.base.as_deref().map(str::trim).is_none_or(str::is_empty) {
            ready.base = default_of(repo).or(ready.base);
        }
    }
    if opts.works_on_base() {
        // Refused before anything is fetched or moved: another task may be at work where the branch is checked out.
        // One without commits runs in its folder, as it is.
        if let Some(repo) = repo.filter(|repo| duolo_git::has_commits(repo)) {
            if let Some(branch) = duolo_git::direct_branch(&repo, ready.base.as_deref())? {
                if let duolo_git::BranchPlace::Elsewhere(at) = &branch.place {
                    return Err(crate::engine::branch_in_use(branch.name, at));
                }
                if let Some(remote) = &branch.remote {
                    duolo_git::track_remote_branch(&repo, remote)?;
                }
                ready.base = Some(branch.name);
            }
        }
        return Ok(ready);
    }
    for other in &opts.repos {
        if !ready.bases.iter().any(|(r, _)| duolo_core::paths::same_folder(r, other)) {
            if let Some(base) = default_of(other) {
                ready.bases.push((other.clone(), base));
            }
        }
    }
    if let Some(repo) = repo {
        // With no base chosen the task starts from the repository's current branch, as `look` would default it. Naming
        // it here lets `tracked_base` fetch and fast-forward it first, so a new task begins from what is on the remote
        // now rather than a local copy that may be behind.
        if ready.base.as_deref().map(str::trim).is_none_or(str::is_empty) {
            ready.base = duolo_git::current_branch(&repo).ok();
        }
        if let Some(local) = tracked_base(&repo, ready.base.clone().as_deref(), chosen)? {
            ready.base = Some(local);
        }
    }
    // The other repositories of a multi-repo task: each base picked from its own branches, remote ones as well.
    // Only those the task changes (checked above): nothing is fetched or made in another.
    for (repo, base) in &mut ready.bases {
        if !opts.repos.iter().any(|r| duolo_core::paths::same_folder(r, repo)) {
            continue;
        }
        if let Some(local) = tracked_base(repo, Some(base.as_str()), chosen)? {
            *base = local;
        }
    }
    Ok(ready)
}

/// The local branch to use in `repo` for the remote `base` (`origin/topic`): fetched, and tracked by a local branch
/// made now or moved forward. None leaves the base as it is (a local branch, or none can be made).
fn tracked_base(repo: &Path, base: Option<&str>, chosen: Option<&str>) -> Result<Option<String>> {
    let Some(base) = base.map(str::trim).filter(|b| !b.is_empty() && !b.starts_with('-')) else {
        return Ok(None);
    };
    if !duolo_git::has_commits(repo) {
        return Ok(None);
    }
    // A local base branch that follows a remote is refreshed in place before the task starts from it: its upstream is
    // fetched and the branch fast-forwarded to it, so the task begins from what is on the remote now, not a local copy
    // that may be behind. The branch keeps its name and base (the task already starts from it), and is left as it is
    // when it tracks no remote or cannot be fast-forwarded; see [`duolo_git::refresh_tracking_base`].
    if duolo_git::branch_exists(repo, base) {
        duolo_git::refresh_tracking_base(repo, base)?;
        return Ok(None);
    }
    // The local branch that will track the base is made only when the task's branch can be made next to it, as git
    // sees it (`topic` keeps `topic/fix` from being made, `main` keeps `MAIN` where file names ignore case). A name the
    // user chose is theirs to change; a clash with the names Duolo gives (a remote's `duolo`) would keep every later
    // task from being named, so then none is made and the task starts from the base itself, as when git can't make it.
    let local = duolo_git::tracking_name(repo, base).filter(|local| !duolo_git::branch_exists(repo, local));
    if let Some(local) = local {
        let named = format!("{}0", crate::engine::AUTO_BRANCH_PREFIX);
        if !duolo_git::branches_can_be_made(repo, &[&local, chosen.unwrap_or(&named)]) {
            return match chosen {
                Some(name) => Err(UserError::BranchBesideBase { name: name.into(), base: local }.into()),
                None => Ok(None),
            };
        }
    }
    duolo_git::track_remote_branch(repo, base)
}

/// Run creation hooks first, outside the engine lock: the task is checked, and its base moved, with the branch they
/// give it. Then the checkout is prepared.
pub fn create_task(engine: &Mutex<Engine>, project: &ProjectId, prompt: &str, opts: &TaskOptions) -> Result<TaskId> {
    let hooks = lock(engine).prompt_hooks().filter(|_| !from_plugin(opts.origin.as_deref()));
    let (prompt, hooked) = match hooks {
        Some(hooks) => {
            let draft = hooks.task_create(crate::hooks::TaskDraft {
                project: project.0.clone(),
                prompt: prompt.into(),
                title: opts.title.clone(),
                branch: opts.branch.clone(),
            });
            (draft.prompt, TaskOptions { title: draft.title, branch: draft.branch, ..opts.clone() })
        }
        None => (prompt.to_string(), opts.clone()),
    };
    // A branch name from a hook that git refuses or that exists: the hook failing must not keep the user from creating
    // the task, so it goes ahead with the branch the user asked for. Also when made meanwhile (while the base was
    // fetched), then with the base already resolved.
    let own = |opts_now: &TaskOptions| TaskOptions { branch: opts.branch.clone(), ..opts_now.clone() };
    // Without a worktree of its own the task starts from no base and makes no branch: nothing to fetch or move.
    let ready = if lock(engine).new_task_worktree() {
        match local_base(engine, project, &hooked) {
            Err(err) if hooked.branch != opts.branch && branch_refused(&err) => {
                local_base(engine, project, &own(&hooked))?
            }
            other => other?,
        }
    } else {
        hooked
    };
    confirm_model(engine, opts);
    let new = match prepare(engine, project, &prompt, &ready) {
        Err(err) if ready.branch != opts.branch && branch_refused(&err) => {
            prepare(engine, project, &prompt, &own(&ready))?
        }
        other => other?,
    };
    make(engine, new)
}

/// [`Engine::prepare_task`], with the lock let go while git runs: only the choices and the task's number need it. A
/// branch of the chosen name made meanwhile is refused by git as the worktree is made.
fn prepare(engine: &Mutex<Engine>, project: &ProjectId, prompt: &str, opts: &TaskOptions) -> Result<NewTask> {
    let ground = lock(engine).task_ground(project, opts)?;
    let looked = ground.look(opts)?;
    let mut new = lock(engine).prepare_looked(looked, prompt, opts)?;
    new.name_branch();
    Ok(new)
}

/// A model chosen for a new task that its agent's list doesn't have: the list is looked up again first (outside the
/// lock), so a model newer than the list isn't left out at the start.
fn confirm_model(engine: &Mutex<Engine>, opts: &TaskOptions) {
    let Some(model) = opts.model.as_deref() else { return };
    let found = {
        let engine = lock(engine);
        let kind = opts.writer.clone().unwrap_or_else(|| engine.default_writer());
        let target = engine.model_target(&kind, opts.account.as_deref()).ok();
        target.map(|target| (engine.model_cache().clone(), target))
    };
    if let Some((cache, target)) = found {
        cache.confirm(&target, model);
    }
}

/// Takes away the worktree and branch just made for a task that couldn't be added, unless something else wrote to them
/// meanwhile (a checkout hook): then they are kept, and where they are is logged. A fork's changes are a copy of its
/// source's, still there, so its worktree goes with them.
pub(crate) fn take_back(repo: &std::path::Path, worktree: &std::path::Path, branch: &str, fork: bool) {
    let removed = duolo_git::remove_worktree(repo, worktree, fork).and_then(|()| {
        match duolo_git::branch_has_own_commits(repo, branch)? {
            true => anyhow::bail!("branch {branch} has commits of its own; kept"),
            false => duolo_git::delete_branch(repo, branch),
        }
    });
    if let Err(err) = removed {
        eprintln!("kept {} (branch {branch}) of a task that wasn't added: {err:#}", worktree.display());
        duolo_core::errors::failed("worktree.remove", &err);
    }
}

/// Makes the worktree of a prepared task, outside the lock, and adds the task. Nothing is kept for a restart: a
/// command resent after Duolo quit half-way finds the task by its `origin` once added, and is otherwise made anew
/// with a new number and path (docs/design/mobile-architecture-rules.md, rule 2).
fn make(engine: &Mutex<Engine>, new: NewTask) -> Result<TaskId> {
    let id = new.task.id;
    let (make_dir, folder) = (new.make_dir, new.task.worktree.clone());
    let linked_from = new.linked_from().map(Path::to_path_buf);
    let made = new.check_out().and_then(|()| {
        let checked_out = (!new.task.in_place).then(|| (new.task.clone(), new.like.is_some()));
        let added = lock(engine).finish_task(new);
        if let (Err(_), Some((task, fork))) = (&added, checked_out) {
            let made = vec![true; task.checkouts().len()];
            crate::engine::take_back_task(&task, &made, fork, linked_from.as_deref());
        }
        added
    });
    if made.is_err() {
        // A fork's request, written for its agent.
        lock(engine).forget_handoffs(id);
        if make_dir {
            crate::scratch::remove_if_empty(&folder);
        }
    }
    made
}

/// Hands a task to agent `to` for a phone (`Command::Handoff`); returns the new task of a fork.
fn handoff(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    task: TaskId,
    to: String,
    mode: HandoffMode,
    request: &str,
    seen: Option<&HandoffSeen>,
) -> Result<Option<TaskId>> {
    let kind = AgentKind(to);
    match mode {
        HandoffMode::Review => {
            let focus = Some(request.trim()).filter(|r| !r.is_empty()).map(str::to_string);
            review_with(engine, task, Some(kind.0), None, focus).map(|()| None)
        }
        HandoffMode::Fork => {
            let id = fork_from(engine, origin, task, kind, request)?;
            // The task is there either way: the phone opens it rather than making another.
            if let Err(err) = start_unattended(engine, id) {
                return Err(Started { task: id, err }.into());
            }
            Ok(Some(id))
        }
        HandoffMode::Relay => {
            make_kind_ready(engine, task, &kind);
            let worktree = {
                let engine = lock(engine);
                unchanged(&engine, task, seen)?;
                engine.prepare_switch(task, &kind)?
            };
            let Some(worktree) = worktree else { return Ok(None) };
            let snapshot = duolo_git::snapshot_commit(&worktree, crate::switch::SNAPSHOT_MESSAGE).ok();
            let mut engine = lock(engine);
            // The lock was let go for git: the writer may have moved on meanwhile.
            unchanged(&engine, task, seen)?;
            let Some(key) = engine.switch_writer_at(task, kind, snapshot, request)? else { return Ok(None) };
            // Like a task made from a phone: nobody at the computer opens it, so it starts now.
            if !engine.agent_status(key).is_live() {
                engine.start_agent(key)?;
            }
            Ok(None)
        }
    }
}

/// The task's writer is still the one the user saw, in the same status and given no work since (`TaskChanged`
/// otherwise, and when the phone didn't say what it saw: a relay stops the writer).
fn unchanged(engine: &Engine, task: TaskId, seen: Option<&HandoffSeen>) -> Result<()> {
    let Some(seen) = seen else { return Err(UserError::TaskChanged.into()) };
    let key = engine.writer_key(task)?;
    let kind = engine.state().task(task).and_then(|t| t.agent(key.agent)).map(|a| a.kind.0.as_str());
    let since = engine.status_since(key).unwrap_or(0);
    if kind == Some(seen.writer.as_str()) && since == seen.since && engine.turn(key) == seen.turn {
        Ok(())
    } else {
        Err(UserError::TaskChanged.into())
    }
}

fn branch_refused(err: &anyhow::Error) -> bool {
    matches!(
        err.downcast_ref(),
        Some(UserError::InvalidBranch { .. } | UserError::BranchExists { .. } | UserError::BranchBesideBase { .. })
    )
}

/// A command a plugin sent (its id is `plugin:<plugin>:<id>`). Hooks don't run for those: a plugin answering a
/// hook by creating a task or sending a message would otherwise run the same hook again, without end.
fn from_plugin(origin: Option<&str>) -> bool {
    origin.is_some_and(|o| o.starts_with("plugin:"))
}

/// One message at a time per agent, from the hooks to the terminal: a message whose hooks answer quickly
/// must not overtake an earlier one whose hooks are slow. Not the engine lock, which hooks never hold.
fn agent_turn(key: AgentKey) -> Arc<Mutex<()>> {
    static TURNS: std::sync::OnceLock<Mutex<HashMap<AgentKey, Arc<Mutex<()>>>>> = std::sync::OnceLock::new();
    let mut turns = TURNS.get_or_init(Mutex::default).lock().unwrap_or_else(|p| p.into_inner());
    turns.retain(|_, turn| Arc::strong_count(turn) > 1);
    turns.entry(key).or_default().clone()
}

/// 关闭任务，见 [`Engine::close_task`]。
pub fn close_task(engine: &Mutex<Engine>, id: TaskId) -> Result<Closed> {
    let mut closing = lock(engine).begin_close(id)?;
    let result = closing.run();
    lock(engine).finish_close(id, result)
}

/// 移除项目：先逐个关闭它的任务（没提交的改动提交到各自的分支，见 [`Engine::close_task`]），
/// 再把项目从列表里去掉，磁盘上的文件夹不动。有一个任务没能关掉（改动没法完整保存）就停下报错，
/// 项目和剩下的任务都留着；已经关掉的照旧关掉。返回关掉的任务各自的结果。
pub fn remove_project(engine: &Mutex<Engine>, id: &ProjectId) -> Result<Vec<Closed>> {
    let tasks: Vec<TaskId> = lock(engine).state().tasks_of(id).map(|t| t.id).collect();
    let mut closed = Vec::new();
    for task in tasks {
        closed.push(close_task(engine, task)?);
    }
    lock(engine).remove_project(id)?;
    Ok(closed)
}

/// 换写代码的 Agent，见 [`Engine::switch_writer_with`]。记下代码样子的 git 不拿着锁做。
pub fn switch_writer(engine: &Mutex<Engine>, id: TaskId, kind: AgentKind, request: &str) -> Result<AgentKey> {
    match switch_writer_if(engine, id, kind, request)? {
        Some(key) => Ok(key),
        None => lock(engine).writer_key(id),
    }
}

/// [`switch_writer`], None when the writer already is `kind` (maybe switched meanwhile): `request` was not given.
fn switch_writer_if(engine: &Mutex<Engine>, id: TaskId, kind: AgentKind, request: &str) -> Result<Option<AgentKey>> {
    make_kind_ready(engine, id, &kind);
    let Some(worktree) = lock(engine).prepare_switch(id, &kind)? else { return Ok(None) };
    let snapshot = duolo_git::snapshot_commit(&worktree, crate::switch::SNAPSHOT_MESSAGE).ok();
    lock(engine).switch_writer_at(id, kind, snapshot, request)
}

/// 分出新任务，见 [`Engine::fork_task`]。记下代码样子、建 worktree 的 git 不拿着锁做。
pub fn fork_task(engine: &Mutex<Engine>, id: TaskId, kind: AgentKind, request: &str) -> Result<TaskId> {
    fork_from(engine, None, id, kind, request)
}

/// [`fork_task`] for command `origin`: the new task remembers it, for [`created_by`].
fn fork_from(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    id: TaskId,
    kind: AgentKind,
    request: &str,
) -> Result<TaskId> {
    let mut new = lock(engine).prepare_fork(id, kind, request)?;
    new.task.origin = origin.map(str::to_string);
    make(engine, new)
}

/// 在项目里建一个仓库，见 [`Engine::add_repo`]。
pub fn add_repo(engine: &Mutex<Engine>, project: &ProjectId, name: Option<&str>) -> Result<PathBuf> {
    let dir = lock(engine).new_repo_dir(project, name)?;
    // 已有的文件夹可能很大，第一次提交要一会儿。
    duolo_git::init_repo(&dir)?;
    Ok(dir)
}

/// Sends what the user typed to an agent, after the prompt hooks (run without the lock) had their say. The
/// agent gets the changed text; the task keeps the user's own words.
pub fn submit(engine: &Mutex<Engine>, key: AgentKey, text: &str) -> Result<()> {
    submit_as(engine, key, text, true)
}

/// [`submit`] for a text a plugin sends: what the user held back stays ([`duolo_chat::Outgoing::in_person`]).
pub fn submit_for_plugin(engine: &Mutex<Engine>, key: AgentKey, text: &str) -> Result<()> {
    submit_as(engine, key, text, false)
}

fn submit_as(engine: &Mutex<Engine>, key: AgentKey, text: &str, in_person: bool) -> Result<()> {
    let turn = agent_turn(key);
    let _in_order = turn.lock().unwrap_or_else(|p| p.into_inner());
    let hooks = lock(engine).prompt_hooks();
    let transform = crate::hooks::transform(hooks.as_deref(), key, text);
    lock(engine).send_transformed(key, text, transform, |engine, sent| {
        engine.submit(key, duolo_chat::Outgoing { in_person, ..sent.into() })
    })
}

/// Words the user dictated, sent as if typed ([`Engine::dictate`]): after the prompt hooks and in order with the
/// other messages to the agent, like [`submit`]. Its Enter is pressed once the paste has reached the terminal and
/// the agent's paste delay is up, without the engine lock held meanwhile; false when a dialog on screen kept the
/// words in the input box ([`Engine::press_enter_for_user`]).
pub fn send_dictated(engine: &Mutex<Engine>, key: AgentKey, text: &str) -> Result<bool> {
    let turn = agent_turn(key);
    let _in_order = turn.lock().unwrap_or_else(|p| p.into_inner());
    let hooks = lock(engine).prompt_hooks();
    let transform = crate::hooks::transform(hooks.as_deref(), key, text);
    let Some(delay) = lock(engine).dictate(key, text, transform)? else { return Ok(true) };
    let deadline = Instant::now() + DICTATION_WRITE_WAIT;
    while !lock(engine).dictation_written(key) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    if !delay.is_zero() {
        std::thread::sleep(delay);
    }
    lock(engine).press_enter_for_user(key)
}

/// The longest a dictated paste is waited for to reach a slow agent's terminal before its Enter is pressed anyway.
const DICTATION_WRITE_WAIT: Duration = Duration::from_secs(10);

/// Sends comments on the diff to the task's writer (see [`Engine::send_comments`]). A running agent gets them
/// after the prompt hooks, like any message; one that has to be started first gets them as it starts.
pub fn send_comments(engine: &Mutex<Engine>, task: TaskId, comments: &[crate::LineComment]) -> Result<()> {
    let comments: Vec<crate::LineComment> = comments.iter().filter(|c| !c.body.trim().is_empty()).cloned().collect();
    if comments.is_empty() {
        return Ok(());
    }
    let running = {
        let mut engine = lock(engine);
        engine.check_open(task)?;
        let key = engine.writer_key(task)?;
        engine.is_running(key).then_some(key)
    };
    match running {
        Some(key) => submit(engine, key, &crate::changes::comments_message(&comments)),
        None => {
            get_writer_ready(engine, task);
            lock(engine).send_comments(task, &comments)
        }
    }
}

/// Runs the message hook outside the lock and checks the recipient again before delivery.
pub fn send_message(engine: &Mutex<Engine>, task: TaskId, text: &str) -> Result<()> {
    send_message_from(engine, None, task, text, &[], false)
}

/// [`send_message`] with images (files under `attachments/`, see [`crate::save_image`]); the text may be empty.
/// Deletes the file of an image taken out of a message before it was sent (see `attachments::discard`).
pub fn discard_image(engine: &Mutex<Engine>, id: &str) {
    let (paths, mut in_use) = {
        let engine = lock(engine);
        (engine.paths().clone(), engine.images_in_use())
    };
    in_use.extend(crate::waiting::images(&paths));
    crate::attachments::discard(&paths, id, &in_use);
}

/// Deletes images nothing has any more (see `attachments::sweep`); reads every event log, so not under the lock.
pub fn sweep_attachments(engine: &Mutex<Engine>) -> usize {
    let (paths, mut in_use) = {
        let engine = lock(engine);
        (engine.paths().clone(), engine.images_in_use())
    };
    in_use.extend(crate::waiting::images(&paths));
    crate::attachments::sweep(&paths, &in_use, crate::attachments::UNUSED_FOR)
}

pub fn send_message_with_images(engine: &Mutex<Engine>, task: TaskId, text: &str, images: &[Image]) -> Result<()> {
    send_message_from(engine, None, task, text, images, false)
}

/// [`send_message`] for a command with this `origin`; a plugin's own messages skip the hooks. `in_person`: see
/// [`duolo_chat::Outgoing::in_person`].
fn send_message_from(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    task: TaskId,
    text: &str,
    images: &[Image],
    in_person: bool,
) -> Result<()> {
    if text.trim().is_empty() && images.is_empty() {
        return Ok(());
    }
    let key = lock(engine).writer_key(task)?;
    send_checked(engine, origin, key, text, images, vec![], in_person, |_| Ok(()))
}

/// Keep prompt hooks and the standard writer checks for messages with session references.
pub fn send_chat_context(
    engine: &Mutex<Engine>,
    key: AgentKey,
    text: &str,
    refs: Vec<serde_json::Value>,
    images: &[Image],
) -> Result<()> {
    let context = lock(engine).prepare_chat_context(key, text, refs)?;
    send_checked(engine, None, key, &context.text, images, context.references, true, |engine| {
        engine.check_chat_session(key, &context.session)
    })
}

/// How long the agent may take to tell its commands.
const COMMANDS_TIMEOUT: Duration = Duration::from_secs(10);

/// The commands and skills `key`'s agent takes in chat mode; empty when it runs none or doesn't tell in time.
pub fn chat_commands(engine: &Mutex<Engine>, key: AgentKey) -> Vec<duolo_chat::CommandInfo> {
    let until = Instant::now() + COMMANDS_TIMEOUT;
    loop {
        let commands = match lock(engine).chats.get(&key) {
            Some(chat) if !chat.is_closed() => chat.commands(),
            _ => return Vec::new(),
        };
        if let Some(commands) = commands {
            return commands;
        }
        if Instant::now() >= until {
            return Vec::new();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What the tool call `call` ([`duolo_core::ToolCall::id`]) was given and gave back: so far, for a subagent still at
/// work. None when it is not kept any more.
pub fn tool_detail(engine: &Mutex<Engine>, key: AgentKey, call: &str) -> Option<duolo_chat::ToolDetail> {
    let paths = {
        let engine = lock(engine);
        if let Some(detail) = engine.chats.get(&key).and_then(|chat| chat.running_detail(call)) {
            return Some(detail);
        }
        engine.paths().clone()
    };
    crate::chat_files::read_call(&paths, key.task, call)
}

/// A message the chat can go back to before, by its event's number; `files`: the task's files can go back too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewindPoint {
    pub seq: u64,
    pub files: bool,
}

/// The messages `key`'s chat can go back to: those of the session it is on.
pub fn rewind_points(engine: &Mutex<Engine>, key: AgentKey) -> Vec<RewindPoint> {
    points_of(engine, key).map(|(points, _)| points).unwrap_or_default().into_iter().map(|p| p.1).collect()
}

/// Each with what is kept of it; and the task's folder.
#[allow(clippy::type_complexity)]
fn points_of(engine: &Mutex<Engine>, key: AgentKey) -> Option<(Vec<(crate::chat_files::Point, RewindPoint)>, PathBuf)> {
    let (paths, session, folder, events) = {
        let engine = lock(engine);
        let task = engine.state().task(key.task)?;
        let session = task.agent(key.agent)?.session.clone()?;
        let running = engine.chats.get(&key).is_some_and(|chat| !chat.is_closed());
        if !running || engine.is_bot(key.task) {
            return None;
        }
        (engine.paths().clone(), session, task.folder().to_path_buf(), engine.events_since(key.task, 0).ok()?)
    };
    let there: std::collections::HashSet<u64> =
        duolo_core::without_rewound(events).into_iter().map(|e| e.seq).collect();
    let points = crate::chat_files::points(&paths, key.task).into_iter();
    let points = points.filter(|p| p.agent == key.agent && p.session == session && there.contains(&p.seq));
    let points = points.map(|p| {
        let seen = RewindPoint { seq: p.seq, files: p.files.is_some() };
        (p, seen)
    });
    Some((points.collect(), folder))
}

/// Takes `key`'s chat back to before the user's message `seq` ([`rewind_points`]): the agent forgets it and all after
/// it. `files`: the task's files go back to how they were then as well; how they are now is kept as a commit, named in
/// the event. The agent must be done with its turn. An error leaves the conversation as it was; `Ok(Err(_))`: it went
/// back, but the files did not.
pub fn rewind_chat(engine: &Mutex<Engine>, key: AgentKey, seq: u64, files: bool) -> Result<Result<()>> {
    let (points, folder) = points_of(engine, key).ok_or(UserError::CannotRewind)?;
    let (mut earlier, mut at): (Vec<_>, Vec<_>) =
        points.into_iter().map(|(p, _)| p).filter(|p| p.seq <= seq).partition(|p| p.seq < seq);
    let point = at.pop().ok_or(UserError::CannotRewind)?;
    let commit = point.files.filter(|_| files);
    if files && !commit.as_ref().is_some_and(|commit| duolo_git::has_commit(&folder, commit)) {
        return Err(UserError::CannotRewind.into());
    }
    let step = {
        let engine = lock(engine);
        let chat = engine.chats.get(&key).ok_or(UserError::AgentNotRunning)?;
        chat.rewind(&point.session, point.place).ok_or(UserError::TaskBusy)?
    };
    step.run().map_err(|reason| UserError::RewindFailed { reason })?;
    let restored = commit.map(|commit| duolo_git::restore_files(&folder, &commit)).transpose();
    let restored = restored.map_err(|err| UserError::RewindFilesFailed { reason: format!("{err:#}") }.into());
    let mut engine = lock(engine);
    // An agent that went on in a copy of the session has the earlier messages there, at the same places.
    if let Some(session) = step.session().filter(|session| *session != point.session) {
        for point in &mut earlier {
            point.session.clone_from(&session);
            crate::chat_files::save_point(engine.paths(), key.task, point);
        }
    }
    let saved = restored.as_ref().ok().cloned().flatten();
    // The conversation did go back, whatever became of the files. A new session (Codex's copy) is taken in first.
    engine.drain_chat(key);
    engine.record(key.task, duolo_core::EventKind::Rewound { agent: key.agent, to: seq, saved });
    engine.changes().raise();
    // Only now may what the user sent meanwhile go: it comes after going back.
    drop(step);
    Ok(restored.map(|_| ()))
}

/// How long an agent may take to say whether it gave a message back.
const WITHDRAW_TIMEOUT: Duration = Duration::from_secs(10);

/// Takes the user's message `id`, waiting in `key`'s chat, back ([`Engine::waiting_messages`]). False when the agent
/// had read it. Waits for the agent when it was handed the message already.
pub fn withdraw_message(engine: &Mutex<Engine>, key: AgentKey, id: u64) -> bool {
    let withdrawal = lock(engine).withdraw_message(key, id);
    match withdrawal {
        Some(duolo_chat::Withdrawal::Done(_)) => true,
        // No answer: it waits again, rather than be dropped by a late one after the caller heard that it stays. Said
        // just now: the answer is there.
        Some(duolo_chat::Withdrawal::Asked(told)) => match told.recv_timeout(WITHDRAW_TIMEOUT) {
            Ok(_) => true,
            Err(_) => !lock(engine).keep_message(key, id) && told.try_recv().is_ok(),
        },
        None => false,
    }
}

/// [`send_message_from`] that checks `still` again under the lock, after the hooks, before it delivers.
#[allow(clippy::too_many_arguments)]
fn send_checked(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    key: AgentKey,
    text: &str,
    images: &[Image],
    references: Vec<duolo_chat::ContextReference>,
    in_person: bool,
    still: impl Fn(&mut Engine) -> Result<()>,
) -> Result<()> {
    let task = key.task;
    send_checked_with(engine, origin, key, text, images, still, move |engine, original, sent| {
        engine.send_message_with(task, original, sent, images, references, in_person)
    })
}

/// Runs prompt hooks outside the engine lock, re-checks `still` under the lock, then delivers via `deliver`.
fn send_checked_with(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    key: AgentKey,
    text: &str,
    images: &[Image],
    still: impl Fn(&mut Engine) -> Result<()>,
    deliver: impl FnOnce(&mut Engine, &str, &str) -> Result<()>,
) -> Result<()> {
    let text = text.trim();
    if text.is_empty() && images.is_empty() {
        return Ok(());
    }
    let task = key.task;
    let turn = agent_turn(key);
    let _in_order = turn.lock().unwrap_or_else(|p| p.into_inner());
    let hooks = lock(engine).prompt_hooks().filter(|_| !from_plugin(origin) && !text.is_empty());
    let transform = crate::hooks::transform(hooks.as_deref(), key, text);
    make_ready(engine, key, false);
    let mut engine = lock(engine);
    if engine.writer_key(task)? != key {
        return Err(UserError::AgentNotRunning.into());
    }
    still(&mut engine)?;
    engine.send_transformed(key, text, transform, |engine, sent| deliver(engine, text, sent))
}

/// Runs a task-creating command a remote host got through the desktop, once per id: the desktop sends it again when
/// its answer was lost, maybe while the first is still making the worktree. That one is waited for; after it, the
/// task it made is found (in memory only: the desktop's journal remembers the command, and a restart finds the task
/// by its origin).
pub fn execute_creation_once(engine: &Mutex<Engine>, origin: &str, command: Command) -> CommandResult {
    static RUNNING: std::sync::OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = std::sync::OnceLock::new();
    let one = {
        let mut running = RUNNING.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
        running.retain(|_, one| Arc::strong_count(one) > 1);
        Arc::clone(running.entry(origin.to_string()).or_default())
    };
    let _turn = one.lock().unwrap_or_else(|p| p.into_inner());
    created_by(engine, origin).unwrap_or_else(|| execute_from(engine, Some(origin), command))
}

/// 执行别的设备发来的命令。
pub fn execute(engine: &Mutex<Engine>, command: Command) -> CommandResult {
    execute_from(engine, None, command)
}

/// 执行别的设备发来的命令，`origin` 是命令编号：新建的任务记下它，重发时用 [`created_by`] 找回。
/// A phone's [`Command::ResetUsageLimit`]: the account found under the engine's lock, the provider asked without it.
/// Only a reset spent is done; nothing to reset and none left are said as their errors. Answered at once: the phone
/// asks for the accounts again itself.
fn reset_usage_limit(engine: &Mutex<Engine>, kind: &AgentKind, token: &str) -> Result<()> {
    use crate::usage::{ResetOutcome, ResetProblem};
    let target = lock(engine).usage_target_of(kind, token, true).ok_or(UserError::AccountNotFound)?;
    match crate::usage::spend_reset(&target) {
        Ok(ResetOutcome::Reset { .. }) => {
            limit_reset(engine, kind, &target.account_id());
            Ok(())
        }
        Ok(ResetOutcome::NothingToReset) => Err(UserError::UsageResetNothing.into()),
        Ok(ResetOutcome::NoCredit) => Err(UserError::UsageResetNoCredit.into()),
        Err(ResetProblem::NotOffered) => Err(UserError::UsageResetNotOffered.into()),
        Err(ResetProblem::SignedOut) => Err(UserError::UsageResetSignedOut.into()),
        Err(ResetProblem::Failed) => Err(UserError::UsageResetFailed.into()),
    }
}

/// Adds a project to the computer's projects folder ([`Command::CreateProject`]): a clone of `url` (named after it,
/// or `name`), else an empty repository `name`. The clone runs without the engine's lock; a caller that shows its
/// progress clones on its own (`duolo_host`'s phone link does).
pub fn create_project(engine: &Mutex<Engine>, name: Option<&str>, url: Option<&str>) -> Result<ProjectId> {
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    let parent = duolo_core::process::projects_dir();
    match url.map(str::trim).filter(|u| !u.is_empty()) {
        Some(url) => {
            let dest = parent.join(clone_name(url, name)?);
            if dest.exists() {
                return Err(UserError::PathExists { path: dest.display().to_string() }.into());
            }
            duolo_core::storage::make_dir(&parent)?;
            duolo_git::clone(url, &dest)?;
            lock(engine).add_project(&dest)
        }
        None => {
            let name = name.ok_or(UserError::NotAFolder { path: String::new() })?;
            duolo_core::storage::make_dir(&parent)?;
            lock(engine).create_project_folder(&parent, name)
        }
    }
}

/// Where several repositories cloned as one project go ([`Command::CreateProject`]'s `urls`): the folder `name` in the
/// projects folder (named after the first repository when not given, as the desktop does), and each one's folder in
/// it. Refused when a URL isn't one, two go to the same folder, or the name isn't a folder's.
pub fn clone_group(name: Option<&str>, urls: &[String]) -> Result<(PathBuf, Vec<(String, PathBuf)>)> {
    let urls: Vec<String> = urls.iter().map(|u| u.trim().to_string()).filter(|u| !u.is_empty()).collect();
    let first = urls.first().ok_or_else(|| UserError::InvalidCloneUrl { url: String::new() })?;
    let group = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => clone_name(first, Some(n))?,
        None => format!("{}-workspace", clone_name(first, None)?),
    };
    let folder = duolo_core::process::projects_dir().join(&group);
    let mut clones: Vec<(String, PathBuf)> = Vec::new();
    for url in urls {
        let dest = folder.join(clone_name(&url, None)?);
        if clones.iter().any(|(_, had)| had == &dest) {
            return Err(UserError::PathExists { path: dest.display().to_string() }.into());
        }
        clones.push((url, dest));
    }
    Ok((folder, clones))
}

/// `dest` is a clone of `url` (as git keeps it: the address cloned from, give or take a trailing `/` or `.git`).
pub fn cloned_from(dest: &std::path::Path, url: &str) -> bool {
    let bare = |u: &str| u.trim().trim_end_matches('/').trim_end_matches(".git").to_string();
    duolo_git::is_repo_root(dest) && duolo_git::remote_url(dest, "origin").is_some_and(|had| bare(&had) == bare(url))
}

/// The first of `clones` whose folder holds something other than a clone of its URL: refused, it is kept. A clone left
/// by a try that stopped at a later one is used as it is.
pub fn taken_clone(clones: &[(String, PathBuf)]) -> Option<&PathBuf> {
    clones.iter().find(|(url, dest)| dest.exists() && !cloned_from(dest, url)).map(|(_, dest)| dest)
}

/// Adds a folder already on the computer as a project, as a phone names it ([`Command::CreateProject`]'s `path`).
pub fn add_folder(engine: &Mutex<Engine>, path: &str) -> Result<ProjectId> {
    let path = PathBuf::from(path.trim());
    if !path.is_absolute() || !path.is_dir() {
        return Err(UserError::NotAFolder { path: path.display().to_string() }.into());
    }
    lock(engine).add_project(&path)
}

/// Adds the repository just cloned to `dest` as a project. Git is asked for its top folder before taking the lock.
pub fn add_cloned_project(engine: &Mutex<Engine>, dest: &Path) -> Result<ProjectId> {
    let root = duolo_git::repo_root(dest).unwrap_or_else(|_| dest.to_path_buf());
    Ok(lock(engine).add_project_as(&root, false)?.0)
}

/// Adds the repository just cloned to `dest`, outside the project's folder, to `project`; as [`add_cloned_project`].
pub fn add_cloned_repo(engine: &Mutex<Engine>, project: &ProjectId, dest: &Path) -> Result<PathBuf> {
    let root = duolo_git::repo_root(dest).map_err(|_| UserError::NoRepository)?;
    lock(engine).add_repo_at(project, root)
}

/// The folder a clone of `url` goes to: `name` when given, else the repository's name; refused when `url` isn't one.
pub fn clone_name(url: &str, name: Option<&str>) -> Result<String> {
    let from_url = duolo_git::repo_name_from_url(url)
        .filter(|_| (url.contains('/') || url.contains(':')) && !url.starts_with('-'))
        .ok_or_else(|| UserError::InvalidCloneUrl { url: url.to_string() })?;
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) if n.contains(['/', '\\']) || n == "." || n == ".." => {
            Err(UserError::NotAFolder { path: n.to_string() }.into())
        }
        Some(n) => Ok(n.to_string()),
        None => Ok(from_url),
    }
}

/// The command's name on the wire (`create_task`), for the records of errors.
fn type_of(command: &Command) -> String {
    // `{"type":"create_task",…`: writing stops where the space ends, however long the prompt after it is.
    let mut head = [0; 64];
    let _ = serde_json::to_writer(&mut head[..], command);
    String::from_utf8_lossy(&head).split('"').nth(3).unwrap_or("unknown").to_string()
}

pub fn execute_from(engine: &Mutex<Engine>, origin: Option<&str>, command: Command) -> CommandResult {
    let name = format!("execute.{}", type_of(&command));
    // A pull request's address, for the result.
    let mut url = None;
    let result = match command {
        Command::CreateTask {
            project,
            prompt,
            repo,
            base,
            branch,
            writer,
            reviewer,
            images,
            account,
            repos,
            model,
            bases,
        } => {
            let writer = writer.map(AgentKind);
            // Phones name the account by its token: found among the writer's accounts before the task is made.
            let account = match account {
                Some(token) => {
                    let engine = lock(engine);
                    let kind = writer.clone().unwrap_or_else(|| engine.default_writer());
                    engine.account_by_token(&kind, &token).map(Some).ok_or_else(|| UserError::AccountNotFound.into())
                }
                None => Ok(None),
            };
            // A phone's quick task: the scratch project, made on first use.
            let project = match project.as_str() {
                crate::scratch::QUICK_PROJECT => lock(engine).scratch_project(),
                _ => Ok(ProjectId(project)),
            };
            // Phones name the repositories by their folder in the project; the desktop gives paths.
            let named = project.and_then(|project| {
                let main = match repo.filter(|r| !r.trim().is_empty()) {
                    Some(r) if std::path::Path::new(&r).is_absolute() => Some(PathBuf::from(r)),
                    Some(r) => crate::dispatch::repos_named(engine, &project, &[r])?.pop(),
                    None => None,
                };
                let others = crate::dispatch::repos_named(engine, &project, &repos)?;
                // Each one's base, by the same names: one named that isn't among them is refused with the rest.
                let names: Vec<String> = bases.keys().cloned().collect();
                let paths = crate::dispatch::repos_named(engine, &project, &names)?;
                let bases: Vec<(PathBuf, String)> = paths.into_iter().zip(bases.into_values()).collect();
                Ok((project, main, others, bases))
            });
            account.and_then(|account| named.map(|named| (account, named))).and_then(
                |(account, (project, repo, repos, bases))| {
                    let opts = TaskOptions {
                        on_base: false,
                        repo,
                        base,
                        branch,
                        title: None,
                        writer,
                        reviewer: reviewer.map(AgentKind),
                        surface: None,
                        issue: None,
                        permission: None,
                        origin: origin.map(str::to_string),
                        images,
                        account,
                        model: model.filter(|m| !m.trim().is_empty()),
                        dir: None,
                        repos,
                        bases,
                    };
                    // Before the task is made: one without the images it was asked with is not what the user sent.
                    let images = lock(engine).image_files(&opts.images).map(|_| ());
                    images.and_then(|()| create_task(engine, &project, &prompt, &opts)).and_then(|id| {
                        match start_unattended(engine, id) {
                            Ok(()) => Ok(Some(id)),
                            Err(err) => Err(Started { task: id, err }.into()),
                        }
                    })
                },
            )
        }
        Command::CreateProject { path: Some(path), .. } => add_folder(engine, &path).map(|_| None),
        Command::CreateProject { name, urls, .. } if !urls.is_empty() => {
            // Here at once, one after another; the phone link clones in the background, showing how far it is.
            clone_group(name.as_deref(), &urls).and_then(|(folder, clones)| {
                if let Some(dest) = taken_clone(&clones) {
                    return Err(UserError::PathExists { path: dest.display().to_string() }.into());
                }
                for (url, dest) in &clones {
                    if !dest.exists() {
                        duolo_core::storage::make_dir(&folder)?;
                        duolo_git::clone(url, dest)?;
                    }
                }
                lock(engine).add_project(&folder).map(|_| None)
            })
        }
        Command::CreateProject { name, url, .. } => {
            create_project(engine, name.as_deref(), url.as_deref()).map(|_| None)
        }
        Command::SendMessage { task, text, images } => {
            // From this computer's own window: a phone doesn't show what is held, so it doesn't send it either.
            send_message_from(engine, origin, task, &text, &images, origin.is_none()).map(|()| None)
        }
        Command::Answer { task, option, prompt } => lock(engine).answer(task, option, prompt).map(|()| None),
        Command::AnswerForm { task, prompt, answers } => {
            lock(engine).answer_form(task, &answers, prompt).map(|()| None)
        }
        Command::PressKeys { task, keys, screen } => lock(engine).press_keys(task, &keys, &screen).map(|()| None),
        Command::Interrupt { task, keep } => match origin.is_some() && !from_plugin(origin) && !keep {
            true => lock(engine).interrupt_from_phone(task),
            false => lock(engine).interrupt(task),
        }
        .map(|()| None),
        Command::WithdrawMessage { task, message } => {
            let key = lock(engine).writer_key(task);
            key.map(|key| {
                withdraw_message(engine, key, message);
                None
            })
        }
        Command::SendMessageNow { task, message } => {
            let mut engine = lock(engine);
            engine.writer_key(task).and_then(|key| engine.send_waiting_now(key, message)).map(|()| None)
        }
        Command::StartReview { task } => {
            find_reviewer(engine, task, None);
            lock(engine).start_review(task).map(|()| None)
        }
        Command::SwitchWriter { task, agent } => {
            // 和新建任务一样：没人在电脑前点开，直接启动接手的 Agent。
            switch_writer(engine, task, AgentKind(agent), "").and_then(|key| start_agent(engine, key)).map(|()| None)
        }
        Command::ResumeSession { task } => resume_earlier_session(engine, task).map(|_| None),
        Command::SetTaskAccount { task, account, restart } => {
            if restart {
                find_writer(engine, task);
            }
            let mut engine = lock(engine);
            let id = match account {
                Some(token) => engine
                    .writer_kind(task)
                    .and_then(|kind| engine.account_by_token(&kind, &token))
                    .ok_or_else(|| UserError::AccountNotFound.into())
                    .map(Some),
                None => Ok(None),
            };
            id.and_then(|id| engine.set_task_account(task, id.as_deref(), restart)).map(|()| None)
        }
        Command::RestartAgent { task } => {
            duolo_core::process::await_shell_env();
            find_writer(engine, task);
            lock(engine).restart_agent(task).map(|()| None)
        }
        Command::SetSurface { task, surface } => {
            duolo_core::process::await_shell_env();
            find_writer(engine, task);
            lock(engine).set_surface(task, surface).map(|()| None)
        }
        // As the desktop's dialogs do with what they fill in: the task's title (its issue's) and request. Pushing and
        // `gh` need the user's variables.
        Command::CreatePr { task, draft } => {
            duolo_core::process::await_shell_env();
            crate::changes::default_pr_text(engine, task)
                .and_then(|(title, body)| {
                    crate::changes::pull_request(engine, task, &title, &title, &body, None, draft)
                })
                .map(|prs| {
                    // Only pushed to a host that isn't GitHub: its link creates the merge request, when it printed one.
                    url = prs.into_iter().next().map(|pr| pr.url).filter(|url| !url.is_empty());
                    None
                })
        }
        Command::MergeTask { task, merge_commit, push } => {
            duolo_core::process::await_shell_env();
            crate::changes::default_pr_text(engine, task)
                .and_then(|(title, _)| crate::changes::merge_task(engine, task, &title, merge_commit, None, None, push))
                .map(|_| None)
        }
        Command::SetReviewer { task, agent } => lock(engine).set_reviewer(task, AgentKind(agent)).map(|()| None),
        Command::CloseTask { task } => close_task(engine, task).map(|_| None),
        Command::OpenBot => lock(engine).open_bot().map(Some),
        Command::NewBotConversation => lock(engine).new_bot_conversation().map(|()| None),
        Command::ApprovePlan { plan, items } => {
            crate::dispatch::approve_plan(engine, plan, items.as_deref()).map(|_| None)
        }
        Command::DiscardPlan { plan } => lock(engine).discard_plan(plan).map(|()| None),
        Command::CancelWake { wake } => lock(engine).remove_wake(wake).map(|()| None),
        Command::SetAutomationEnabled { automation, enabled } => {
            lock(engine).set_automation_enabled(AutomationId(automation), enabled).map(|()| None)
        }
        Command::RunAutomation { automation } => {
            // Drop the guard before the scheduler acquires it to claim the request.
            let requested = lock(engine).request_automation_run(AutomationId(automation));
            requested.map(|()| {
                crate::automation::run_due(engine);
                None
            })
        }
        // Commands only grow (AGENTS.md): an older phone's decision still counts, unchecked as it always was.
        Command::DecideFinding { task, item, decision } => {
            decide_finding(engine, task, item, &decision, None).map(|()| None)
        }
        Command::DecideFindingSeen { task, item, decision, round, revision } => {
            decide_finding(engine, task, item, &decision, Some((round, revision))).map(|()| None)
        }
        Command::FindingsLooked { task, round, items } => {
            lock(engine).findings_looked(task, round, &items).map(|()| None)
        }
        Command::ReviewWith { task, reviewer, reason, focus } => {
            review_with(engine, task, reviewer, reason, focus).map(|()| None)
        }
        Command::CancelReview { task, run } => lock(engine).cancel_review_run(task, run).map(|()| None),
        Command::SendFindings { task, round, items, fixer } => {
            let fixer = fixer.map(AgentKind);
            send_findings(engine, origin, task, round, items.as_deref(), fixer.as_ref()).map(|()| None)
        }
        Command::Handoff { task, to, mode, request, seen } => {
            handoff(engine, origin, task, to, mode, &request, seen.as_ref())
        }
        Command::ChangeAccount { agent, account, previous, version, expected } => lock(engine)
            .change_account(&AgentKind(agent), &account, &previous, &version, expected.as_deref())
            .map(|()| None),
        Command::ChooseAccount { agent, account } => {
            lock(engine).choose_account_by_token(&AgentKind(agent), &account).map(|()| None)
        }
        Command::SetAutoSwitchAccount { on } => lock(engine).set_auto_switch_account(on).map(|()| None),
        Command::ResetUsageLimit { agent, account } => {
            reset_usage_limit(engine, &AgentKind(agent), &account).map(|()| None)
        }
    };
    match result {
        Ok(task) => CommandResult { ok: true, task, error: None, url, ..Default::default() },
        Err(err) => {
            let user = err.chain().find_map(|e| e.downcast_ref::<UserError>());
            // The answer says only what kind it was: the rest is known here alone.
            eprintln!("{name}: {err:#}");
            duolo_core::errors::failed(&name, &err);
            let code = user.map_or("internal", UserError::code);
            let params =
                user.map(|e| e.params().into_iter().map(|(k, v)| (k.to_string(), v)).collect()).unwrap_or_default();
            let task = err.downcast_ref::<Started>().map(|s| s.task);
            CommandResult { ok: false, task, error: Some(code.to_string()), params, ..Default::default() }
        }
    }
}

/// A task was made but its agent didn't start: the result still names the task, so a phone opens it rather than
/// making another.
#[derive(Debug)]
struct Started {
    task: TaskId,
    err: anyhow::Error,
}

impl std::fmt::Display for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "task {} was made, but its agent didn't start: {:#}", self.task, self.err)
    }
}

impl std::error::Error for Started {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.err.as_ref())
    }
}

/// The result of a task made for a phone: its agent started too, or the task named with why it didn't.
fn started_result(engine: &Mutex<Engine>, task: TaskId) -> CommandResult {
    let error = start_unattended(engine, task)
        .err()
        .map(|e| e.downcast_ref::<UserError>().map_or("internal", UserError::code).to_string());
    CommandResult { ok: error.is_none(), task: Some(task), error, ..Default::default() }
}

/// [`Engine::start_reviewer`], its reviewer's version known before the lock is taken: whether it can review in the
/// terminal depends on it.
pub fn start_reviewer(engine: &Mutex<Engine>, task: TaskId) -> Result<AgentKey> {
    loop {
        // Bound first: the lock is let go here.
        let kind = lock(engine).reviewer_of(task)?;
        make_kind_ready(engine, task, &kind);
        let key = {
            let mut engine = lock(engine);
            // Another reviewer picked meanwhile: that one then, got ready first.
            if engine.reviewer_of(task)? != kind {
                continue;
            }
            engine.add_reviewer(task, kind)?
        };
        make_startable(engine, key, false);
        lock(engine).start_agent(key)?;
        return Ok(key);
    }
}

/// The agent for small jobs ([`Engine::quick_agent`]), its version known: one too old for its command makes way for the
/// next. Runs them, without the lock.
pub fn quick_agent(engine: &Mutex<Engine>) -> Option<duolo_core::process::OneShot> {
    let mut asked = HashSet::new();
    loop {
        // Bound first: the lock is let go here.
        let choice = lock(engine).quick_choice();
        match choice {
            Some((plugin, _)) if asked.insert(plugin.kind()) => plugin.learn_version(),
            Some((_, command)) => return Some(command),
            None => return lock(engine).quick_agent(),
        }
    }
}

/// [`Engine::start_agent`], with its program found and asked its version before the lock is taken: looking through the
/// PATH takes 100 ms and more on some Windows computers.
pub fn start_agent(engine: &Mutex<Engine>, key: AgentKey) -> Result<()> {
    make_ready(engine, key, false);
    lock(engine).start_agent(key)
}

/// Whether `key` still waits to be resumed after a restart ([`resume_after_restart`]).
pub fn is_to_resume(engine: &Mutex<Engine>, key: AgentKey) -> bool {
    lock(engine).marked_for_restart().contains(&key)
}

/// When Duolo starts: resumes the agents that ran when it restarted to update, once. Returns the ones started. The
/// lock is let go between them: with many, the window would wait for them all as it opens.
pub fn resume_after_restart(engine: &Mutex<Engine>) -> Vec<AgentKey> {
    let marked = lock(engine).marked_for_restart();
    let started = marked.into_iter().filter(|&key| {
        make_ready(engine, key, false);
        lock(engine).resume_marked(key)
    });
    started.collect()
}

/// Gives the messages left on tasks to their writers ([`Engine::deliver_inbox`]), and gets ready what Duolo may start by
/// itself (`Engine::not_asked`). Asking an agent its version may take seconds: in a loop of its own.
pub fn deliver_messages(engine: &Mutex<Engine>) -> Vec<TaskId> {
    // Bound first: the lock is let go here.
    let not_asked = lock(engine).not_asked();
    not_asked.into_iter().for_each(|key| make_ready(engine, key, true));
    let messaged = lock(engine).messaged();
    messaged.into_iter().for_each(|key| make_ready(engine, key, false));
    lock(engine).deliver_inbox()
}

/// [`Engine::resume_earlier_session`], the agent it goes back to got ready first.
pub fn resume_earlier_session(engine: &Mutex<Engine>, task: TaskId) -> Result<AgentKey> {
    // Bound first: the lock is let go here.
    let kind = lock(engine).earlier_kind(task);
    if let Some(kind) = kind {
        make_kind_ready(engine, task, &kind);
    }
    lock(engine).resume_earlier_session(task)
}

/// [`Engine::set_bot_agent`], the agent got ready first: a bot that runs goes on with it at once.
pub fn set_bot_agent(engine: &Mutex<Engine>, kind: AgentKind) -> Result<()> {
    // Bound first: the lock is let go here.
    let bot = lock(engine).state().bot;
    if let Some(bot) = bot {
        make_kind_ready(engine, bot, &kind);
    }
    lock(engine).set_bot_agent(kind)
}

/// Gets the task's writer ready before the lock is taken to send it something, which starts it when it doesn't run.
pub(crate) fn get_writer_ready(engine: &Mutex<Engine>, task: TaskId) {
    // Bound first: the lock is let go here.
    let key = lock(engine).writer_key(task);
    if let Ok(key) = key {
        make_ready(engine, key, false);
    }
}

/// Finds the program of the task's writer before the lock is taken to start it again, maybe another way (chat or
/// terminal).
pub fn find_writer(engine: &Mutex<Engine>, task: TaskId) {
    // Bound first: the lock is let go here.
    let key = lock(engine).writer_key(task);
    if let Ok(key) = key {
        make_ready(engine, key, true);
    }
}

/// Removes an account. The folder of one added in Duolo is moved away without its sign-in; a sign-in from elsewhere
/// only leaves the list and can be brought back.
pub fn remove_account(engine: &Mutex<Engine>, kind: &AgentKind, id: &str) -> Result<()> {
    let own = lock(engine).own_folder(kind, id)?;
    match own {
        Some(folder) => {
            folder.put_away()?;
            lock(engine).forget_account(kind, id)?;
        }
        None => change_accounts(engine, kind, |engine, accounts| engine.hide_account(kind, id, accounts))?,
    }
    change_accounts(engine, kind, |engine, accounts| engine.choose_instead(kind, id, accounts))
}

/// Gets `key` ready before what was read of its account's usage has it started again
/// ([`Engine::limit_checked`], [`Engine::quota_checked`]).
pub fn find_to_restart(engine: &Mutex<Engine>, key: AgentKey) {
    make_ready(engine, key, true);
}

/// One of the account's usage-limit resets was spent, or its usage is back: switching no longer skips it, and what waits
/// for it goes on with it now. Except what the user already woke with another account ([`crate::QuotaWait::chose`]): it
/// goes on with that one at the next check.
pub fn limit_reset(engine: &Mutex<Engine>, kind: &AgentKind, id: &str) {
    let waiting = {
        let mut engine = lock(engine);
        engine.account_back(kind, id);
        engine.waiting_agents(kind)
    };
    for key in waiting {
        // Again when something it depends on changed meanwhile, until it no longer waits, or not for this account.
        loop {
            let Some(check) = lock(engine).wait_check(key) else { break };
            let Some(account) = check.waits_for(id) else { break };
            find_to_restart(engine, key);
            if lock(engine).quota_checked(&check, &[], crate::WaitStep::GoOn(account)) {
                break;
            }
        }
    }
}

/// Changes what the user set for the accounts of `kind`, which `change` gets as listed, in their order: the folders are
/// read without the lock, again when the accounts changed meanwhile.
pub fn change_accounts(
    engine: &Mutex<Engine>,
    kind: &AgentKind,
    change: impl FnOnce(&mut Engine, &[crate::Account]) -> Result<()>,
) -> Result<()> {
    loop {
        let (reader, rev) = {
            let engine = lock(engine);
            (engine.account_reader(kind)?, engine.accounts_rev())
        };
        let accounts = reader.read().accounts;
        let mut engine = lock(engine);
        if engine.accounts_rev() == rev {
            return change(&mut engine, &accounts);
        }
    }
}

/// The running writer `key` goes on with `account`, just chosen for its kind ([`Engine::follow_chosen_account`]).
pub fn follow_chosen_account(engine: &Mutex<Engine>, key: AgentKey, account: &str, drop_draft: bool) -> Result<()> {
    find_writer(engine, key.task);
    let kind = {
        let engine = lock(engine);
        if engine.writer_key(key.task)? != key {
            return Err(UserError::TaskChanged.into());
        }
        engine.plugin_of(key)?.kind()
    };
    change_accounts(engine, &kind, |engine, accounts| engine.follow_chosen_account(key, account, accounts, drop_draft))
}

/// Lists the accounts of `kind` taken off the list again.
pub fn restore_accounts(engine: &Mutex<Engine>, kind: &AgentKind) -> Result<()> {
    lock(engine).restore_accounts(kind)
}

/// What starting `key` needs and is slow, before the lock is taken for it.
fn make_ready(engine: &Mutex<Engine>, key: AgentKey, either: bool) {
    // Bound first: the lock is let go here.
    let kind = lock(engine).starts(key, either);
    if let Some(kind) = kind {
        make_kind_ready(engine, key.task, &kind);
        make_startable(engine, key, either);
    }
}

/// Which release of `kind` runs in the task, also for one that isn't in it yet (`release.rs`).
fn make_kind_ready(engine: &Mutex<Engine>, task: TaskId, kind: &AgentKind) {
    share_account_files(engine, kind);
    let ask = lock(engine).release_ask(task, kind);
    if let Some(ask) = ask {
        let answer = ask.answer();
        lock(engine).learned(ask, answer);
    }
}

/// What the config shared by the accounts of `kind` names, there for each of them.
fn share_account_files(engine: &Mutex<Engine>, kind: &AgentKind) {
    // Bound first: the lock is let go here.
    let reader = lock(engine).account_reader(kind);
    if let Ok(reader) = reader {
        reader.share_named_files();
    }
}

/// The programs it starts, found; for a reviewer, where the work it reads begins.
fn make_startable(engine: &Mutex<Engine>, key: AgentKey, either: bool) {
    let programs = lock(engine).programs_of(key, either);
    programs.iter().for_each(duolo_core::process::find_before_start);
    // Not for one that runs already and stays: nothing would use it.
    let starts = lock(engine).starts(key, either).is_some();
    let review = lock(engine).to_review(key).filter(|_| starts);
    if let Some((worktree, base)) = review {
        let fork = crate::review::fork_of(&worktree, &base);
        lock(engine).reviewed_from.insert(key, fork);
    }
    // Which conversations its account can open depends on its version, known by now.
    if starts {
        place_session(engine, key);
    }
}

/// Notes which account the session of `key` is in, when that isn't known: a task from before Duolo noted it. Whether a
/// start can go on with it depends on that.
fn place_session(engine: &Mutex<Engine>, key: AgentKey) {
    let Some(session) = lock(engine).unplaced_session(key) else { return };
    let Some(account) = session.find() else { return };
    if let Err(err) = lock(engine).place_session(key, &session.id, &account) {
        eprintln!("cannot note the account of a session: {err:#}");
        duolo_core::errors::failed("accounts.place", &err);
    }
}

/// 手机上建的任务没人在电脑前点开，直接启动 Agent（已经在运行的不动）。
pub(crate) fn start_unattended(engine: &Mutex<Engine>, id: TaskId) -> Result<()> {
    let keys = lock(engine).unattended(id)?;
    keys.iter().for_each(|&key| make_ready(engine, key, false));
    let mut engine = lock(engine);
    // Asked again: another writer may have taken over while the lock was let go.
    let key = engine.writer_key(id)?;
    if !engine.agent_status(key).is_live() {
        engine.start_agent(key)?;
    }
    // A setup command that doesn't run doesn't keep the agent from working: it shows in the task's terminal, to be run
    // again there.
    let _ = engine.start_setup(id);
    Ok(())
}

/// What command `origin` made, when Duolo quit after making it but before it could answer: the task with that
/// origin, its agent started if it isn't yet. None when nothing was made; the command then runs again.
pub fn created_by(engine: &Mutex<Engine>, origin: &str) -> Option<CommandResult> {
    let id = {
        let mut engine = lock(engine);
        engine.sync();
        engine.state().tasks.iter().find(|t| t.origin.as_deref() == Some(origin)).map(|t| t.id)?
    };
    Some(started_result(engine, id))
}

/// Settings → Agents: the agents in the ACP Registry, each with the agent here that already stands for it.
pub fn acp_registry(engine: &Mutex<Engine>) -> Result<Vec<crate::acp_registry::Listing>> {
    let entries = crate::acp_registry::fetch()?;
    let engine = lock(engine);
    let here = |id: &str| engine.agents().iter().find(|p| p.stands_for(id)).map(|p| p.kind());
    Ok(entries.iter().map(|e| crate::acp_registry::Listing { added: here(&e.id), ..e.listing() }).collect())
}

/// Settings → Agents: adds the ACP Registry's agent `id`, which runs only in chat mode, downloading its build
/// first (without the lock). An agent here that already stands for it is returned instead.
pub fn add_acp_agent(engine: &Mutex<Engine>, id: &str) -> Result<AgentKind> {
    let entries = crate::acp_registry::fetch()?;
    let entry = entries.iter().find(|e| e.id == id).ok_or(UserError::AcpNotListed { agent: id.into() })?;
    let builds = {
        let engine = lock(engine);
        if let Some(plugin) = engine.agents().iter().find(|p| p.stands_for(id)) {
            return Ok(plugin.kind());
        }
        engine.paths().acp_builds()
    };
    let agent = crate::acp_registry::prepare(&builds, entry)?;
    lock(engine).add_new_agent(&agent, Some(id))
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use duolo_core::Paths;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// How often `work` looked through the PATH or ran a program while it held the engine; the fewest of a few tries,
    /// as other tests change the places looked in, which forgets what was found.
    fn slow_calls_held(mut work: impl FnMut()) -> usize {
        let mut once = || {
            // Not at hand from the last time.
            duolo_core::process::forget("cat");
            let before = crate::held::slow_calls();
            work();
            crate::held::slow_calls() - before
        };
        (0..5).map(|_| once()).min().unwrap()
    }

    fn repo_at(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "--template=", "-b", "main"]);
        git(dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
    }

    #[test]
    fn a_command_is_named_as_on_the_wire_however_long_it_is() {
        let long = format!("\"quoted\" {}", "x".repeat(10_000));
        let send = serde_json::json!({ "type": "send_message", "task": 1, "text": long });
        assert_eq!(type_of(&serde_json::from_value(send).unwrap()), "send_message");
        assert_eq!(type_of(&Command::OpenBot), "open_bot");
        let longest = serde_json::json!({ "type": "set_auto_switch_account", "on": true });
        assert_eq!(type_of(&serde_json::from_value(longest).unwrap()), "set_auto_switch_account");
    }

    #[test]
    fn adding_a_clone_runs_nothing_slow_under_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (api, web) = (dir.path().join("api"), dir.path().join("web"));
        repo_at(&api);
        repo_at(&web);
        let engine = Mutex::new(Engine::open(Paths::at(dir.path().join("home"))).unwrap());
        assert_eq!(slow_calls_held(|| drop(add_cloned_project(&engine, &api).unwrap())), 0);
        let project = lock(&engine).state().projects[0].id.clone();
        assert_eq!(slow_calls_held(|| drop(add_cloned_repo(&engine, &project, &web).unwrap())), 0);
        assert_eq!(lock(&engine).state().projects[0].extra_repos.len(), 1);
    }

    /// Typing and the window wait for the engine's lock: git and the look for the agent's program go on without it.
    #[test]
    fn making_and_starting_a_task_runs_nothing_slow_under_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agent = home.join("agents/idle");
        std::fs::create_dir_all(&agent).unwrap();
        // Found through the PATH, by its name.
        let manifest = format!(
            "schema = 1\nid = \"idle\"\nname = \"Idle\"\ncommand = \"cat\"\n[start]\nprompt = \"paste\"\nresume_args = [\"-u\"]\n\
             [account]\nhome_env = \"IDLE_HOME\"\nhome = {:?}\n",
            dir.path().join("idle-home").display().to_string()
        );
        std::fs::write(agent.join("agent.toml"), &manifest).unwrap();
        let other = home.join("agents/other");
        std::fs::create_dir_all(&other).unwrap();
        // How it is started depends on its version.
        let versioned = "[permissions.since]\nauto = \"1.0.0\"\n";
        let manifest = manifest.replace("idle", "other").replace("Idle", "Other");
        let manifest = manifest.replace("[account]", "review_env = { READ_ONLY = \"1\" }\n[account]");
        std::fs::write(other.join("agent.toml"), manifest + versioned).unwrap();
        let selfish = home.join("agents/selfish");
        std::fs::create_dir_all(&selfish).unwrap();
        let manifest =
            "schema = 1\nid = \"selfish\"\nname = \"Selfish\"\ncommand = \"cat\"\n[start]\nprompt = \"paste\"\n\
                        [review]\nargs = [\"-\"]\nself_review_args = [\"--self\"]\n";
        std::fs::write(selfish.join("agent.toml"), manifest).unwrap();
        let folder = dir.path().join("project");
        repo_at(&folder.join("api"));
        repo_at(&folder.join("web"));
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let engine = Mutex::new(engine);
        let made = std::cell::RefCell::new(Vec::new());
        let writer = Some(AgentKind("idle".into()));
        let both = vec![folder.join("api"), folder.join("web")];
        let count = std::cell::Cell::new(0);
        let make = |repos: &[PathBuf], named: bool| {
            count.set(count.get() + 1);
            let branch = named.then(|| format!("topic-{}", count.get()));
            let opts = TaskOptions {
                writer: writer.clone(),
                repo: repos.first().cloned(),
                repos: repos.to_vec(),
                branch,
                ..Default::default()
            };
            made.borrow_mut().push(create_task(&engine, &project, "Export orders", &opts).unwrap());
        };
        assert_eq!(slow_calls_held(|| make(&both[..1], false)), 0, "one repository");
        assert_eq!(slow_calls_held(|| make(&both, true)), 0, "two, on a branch the user named");
        let on_branch = || {
            count.set(count.get() + 1);
            let name = format!("there-{}", count.get());
            git(&both[0], &["branch", &name]);
            let opts = TaskOptions {
                writer: writer.clone(),
                repo: Some(both[0].clone()),
                base: Some(name),
                on_base: true,
                ..Default::default()
            };
            create_task(&engine, &project, "Export orders", &opts).unwrap();
        };
        assert_eq!(slow_calls_held(on_branch), 0, "right on a branch there already");
        let next = || lock(&engine).writer_key(made.borrow_mut().pop().unwrap()).unwrap();
        let start = || {
            let key = next();
            start_agent(&engine, key).unwrap();
            assert!(lock(&engine).is_running(key));
        };
        assert_eq!(slow_calls_held(start), 0, "starting");
        (0..5).for_each(|_| make(&both[..1], false));
        let resume = || {
            let key = next();
            let mark = |state: &mut duolo_core::State| {
                state.task_mut(key.task).unwrap().agent_mut(key.agent).unwrap().resume_on_start = true;
                Ok(())
            };
            lock(&engine).update(mark).unwrap();
            assert_eq!(resume_after_restart(&engine), [key]);
            assert!(resume_after_restart(&engine).is_empty(), "only once");
        };
        assert_eq!(slow_calls_held(resume), 0, "resuming after a restart");
        make(&both[..1], false);
        let task = made.borrow_mut().pop().unwrap();
        start_unattended(&engine, task).unwrap();
        let key = lock(&engine).writer_key(task).unwrap();
        let restart = || {
            find_writer(&engine, task);
            lock(&engine).restart_now(key).unwrap();
            assert!(lock(&engine).is_running(key));
        };
        assert_eq!(slow_calls_held(restart), 0, "restarting");
        let kind = lock(&engine).writer_kind(task).unwrap();
        let other = lock(&engine).new_account_dir(&kind).unwrap().display().to_string();
        // Another account each time: with the one it uses there is nothing to do.
        let mut next = [other.as_str(), ""].into_iter().cycle();
        let follow = || {
            let account = next.next().unwrap();
            lock(&engine).choose_account(&kind, account).unwrap();
            follow_chosen_account(&engine, key, account, false).unwrap();
            assert_eq!(lock(&engine).started_account(key).as_deref(), Some(account));
        };
        assert_eq!(slow_calls_held(follow), 0, "going on with the account just chosen");
        lock(&engine).choose_account(&kind, "").unwrap();
        let to = std::cell::Cell::new("idle");
        let switch = || {
            to.set(if to.get() == "idle" { "other" } else { "idle" });
            let key = switch_writer(&engine, task, AgentKind(to.get().into()), "").unwrap();
            assert!(lock(&engine).is_running(key));
        };
        assert_eq!(slow_calls_held(switch), 0, "switching the agent");
        lock(&engine).set_reviewer(task, AgentKind("other".into())).unwrap();
        let review = || {
            let key = start_reviewer(&engine, task).unwrap();
            assert!(lock(&engine).is_running(key));
            assert_eq!(start_reviewer(&engine, task).unwrap(), key, "it runs already");
            assert!(lock(&engine).reviewed_from.is_empty(), "nothing is left for a later start");
            lock(&engine).stop_agent(key);
        };
        assert_eq!(slow_calls_held(review), 0, "starting a reviewer");
        let in_background = || {
            review_with(&engine, task, None, None, None).unwrap();
            lock(&engine).cancel_review(task);
        };
        assert_eq!(slow_calls_held(in_background), 0, "reviewing in the background");
        let opts = TaskOptions {
            writer: Some(AgentKind("selfish".into())),
            repo: Some(both[0].clone()),
            ..Default::default()
        };
        let own = create_task(&engine, &project, "Export orders", &opts).unwrap();
        let writer = lock(&engine).writer_key(own).unwrap();
        let self_review = || {
            start_self_review(&engine, writer).unwrap();
            lock(&engine).cancel_review(own);
        };
        assert_eq!(slow_calls_held(self_review), 0, "reviewing its own work");
        let stopped = || {
            let mut engine = lock(&engine);
            let key = engine.writer_key(task).unwrap();
            engine.stop_agent(key);
            key
        };
        let message = || {
            let key = stopped();
            send_message(&engine, task, "Go on").unwrap();
            assert!(lock(&engine).is_running(key));
        };
        assert_eq!(slow_calls_held(message), 0, "a message that starts it");
        let left = || {
            let key = stopped();
            lock(&engine).post_message(task, "Go on", false).unwrap();
            assert_eq!(deliver_messages(&engine), [task]);
            assert!(lock(&engine).is_running(key));
        };
        assert_eq!(slow_calls_held(left), 0, "a message left for it");
        // As a phone or an automation makes one: its agent and the project's setup command start with it.
        let setup = |state: &mut duolo_core::State| {
            state.project_mut(&project).unwrap().setup = Some("true".into());
            Ok(())
        };
        lock(&engine).update(setup).unwrap();
        let unattended = || {
            make(&both[..1], false);
            let task = made.borrow_mut().pop().unwrap();
            start_unattended(&engine, task).unwrap();
            assert!(lock(&engine).state().task(task).unwrap().agents.iter().all(|a| a.launched));
        };
        assert_eq!(slow_calls_held(unattended), 0, "with a setup command");
        let stop = lock(&engine).take_shutdown();
        stop();
    }

    /// Every way an agent that doesn't run gets started: got ready without the lock, on the release its task's folder
    /// asks for, though the one elsewhere is older.
    #[test]
    fn however_an_agent_is_started_it_is_the_release_of_its_task() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agent = home.join("agents/old");
        std::fs::create_dir_all(&agent).unwrap();
        let program = agent.join("old-agent");
        let script =
            "#!/bin/sh\n[ \"$1\" = --version ] && { cat .version 2>/dev/null || echo 1.1.0; exit; }\nexec cat\n";
        crate::engine::tests::write_script(&program, script);
        let command = program.display().to_string();
        let manifest = format!(
            "schema = 1\nid = \"old\"\nname = \"Old\"\ncommand = {command:?}\n[start]\nprompt = \"paste\"\n\
             [permissions.since]\nauto = \"1.4.0\"\n"
        );
        std::fs::write(agent.join("agent.toml"), manifest).unwrap();
        let folder = dir.path().join("project");
        repo_at(&folder);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let engine = Mutex::new(engine);
        let kind = AgentKind("old".into());
        let opts = TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let comment = crate::LineComment {
            path: "orders.rs".into(),
            start: 1,
            end: 1,
            old: false,
            code: String::new(),
            body: "Rename it".into(),
        };
        let failed = |key: AgentKey| {
            let mut engine = lock(&engine);
            engine.stop_agent(key);
            engine.retry_soon(key, "", &crate::Account::default_account());
        };
        type Way<'a> = (&'a str, Box<dyn Fn(AgentKey) + 'a>);
        let ways: Vec<Way> = vec![
            ("opened", Box::new(|key| start_agent(&engine, key).unwrap())),
            ("made on a phone", Box::new(|key| start_unattended(&engine, key.task).unwrap())),
            ("sent a message", Box::new(|key| send_message(&engine, key.task, "Go on").unwrap())),
            (
                "sent comments",
                Box::new(|key| send_comments(&engine, key.task, std::slice::from_ref(&comment)).unwrap()),
            ),
            (
                "left a message",
                Box::new(|key| {
                    lock(&engine).post_message(key.task, "Go on", false).unwrap();
                    assert!(lock(&engine).has_deliveries());
                    assert_eq!(deliver_messages(&engine), [key.task]);
                }),
            ),
            (
                "kept from an earlier Duolo",
                Box::new(|key| {
                    lock(&engine).start_agent(key).unwrap();
                    assert_eq!(lock(&engine).not_asked(), [key]);
                    deliver_messages(&engine);
                }),
            ),
            (
                "tried again",
                Box::new(|key| {
                    failed(key);
                    deliver_messages(&engine);
                    lock(&engine).retry_restarts();
                }),
            ),
        ];
        for (way, start) in ways {
            let task = create_task(&engine, &project, "Export orders", &opts).unwrap();
            let key = lock(&engine).writer_key(task).unwrap();
            std::fs::write(lock(&engine).state().task(task).unwrap().folder().join(".version"), "1.5.0").unwrap();
            start(key);
            let mut engine = lock(&engine);
            assert!(engine.is_running(key), "{way}");
            assert_eq!(engine.plugin_in(task, &kind).unwrap().version().as_deref(), Some("1.5.0"), "{way}");
            assert!(engine.not_asked().is_empty() && !engine.has_deliveries(), "{way}: asked once");
            engine.stop_agent(key);
        }
        assert_eq!(lock(&engine).agents().get(&kind).unwrap().version().as_deref(), Some("1.1.0"), "elsewhere");
    }

    /// A turn failed and the usage read for it says the account ran out: the agent goes on with the next one.
    #[test]
    fn switching_accounts_after_a_usage_check_runs_nothing_slow_under_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agent = home.join("agents/idle");
        std::fs::create_dir_all(&agent).unwrap();
        // One for each try of `slow_calls_held`.
        (1..=5).for_each(|n| std::fs::create_dir_all(home.join(format!("accounts/idle/{n}"))).unwrap());
        let manifest = "schema = 1\nid = \"idle\"\nname = \"Idle\"\ncommand = \"cat\"\n[start]\nprompt = \"paste\"\n\
            [account]\nlogin_args = [\"login\"]\nhome_env = \"IDLE_HOME\"\nhome = \"~/.idle\"\nusage = \"idle\"\nchecks_usage = true\n";
        std::fs::write(agent.join("agent.toml"), manifest).unwrap();
        let folder = dir.path().join("project");
        repo_at(&folder);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let project = engine.add_project(&folder).unwrap();
        let engine = Mutex::new(engine);
        let kind = AgentKind("idle".into());
        let opts = TaskOptions { writer: Some(kind.clone()), ..Default::default() };
        let task = create_task(&engine, &project, "Export orders", &opts).unwrap();
        let key = lock(&engine).writer_key(task).unwrap();
        start_agent(&engine, key).unwrap();
        let switch = || {
            let before = lock(&engine).chosen_account_id(&kind);
            lock(&engine).turn_failed(key, "model".into());
            let check = lock(&engine).limit_checks().remove(0);
            find_to_restart(&engine, key);
            lock(&engine).limit_checked(&check, Some(None));
            let mut engine = lock(&engine);
            assert!(engine.is_running(key) && engine.chosen_account_id(&kind) != before);
        };
        assert_eq!(slow_calls_held(switch), 0);
        let stop = lock(&engine).take_shutdown();
        stop();
    }

    /// The lock is let go between the steps: tasks made at once still get branches and folders of their own, an agent
    /// started from everywhere at once runs once, and one whose start comes after Duolo began to quit doesn't run.
    #[test]
    fn steps_without_the_lock_do_not_mix_up() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agent = home.join("agents/idle");
        std::fs::create_dir_all(&agent).unwrap();
        let starts = dir.path().join("starts");
        let script = dir.path().join("idle");
        crate::engine::tests::write_script(
            &script,
            format!("#!/bin/sh\n[ \"$1\" = --version ] && exit\necho started >> '{}'\nexec cat\n", starts.display()),
        );
        let manifest = format!(
            "schema = 1\nid = \"idle\"\nname = \"Idle\"\ncommand = {:?}\n[start]\nprompt = \"paste\"\n",
            script.display().to_string()
        );
        std::fs::write(agent.join("agent.toml"), manifest).unwrap();
        let folder = dir.path().join("project");
        repo_at(&folder);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let engine = Mutex::new(engine);
        let opts = TaskOptions { writer: Some(AgentKind("idle".into())), ..Default::default() };
        let make = || create_task(&engine, &project, "Export orders", &opts).unwrap();
        let tasks: Vec<TaskId> = thread::scope(|scope| {
            let makers: Vec<_> = (0..6).map(|_| scope.spawn(make)).collect();
            makers.into_iter().map(|maker| maker.join().unwrap()).collect()
        });
        let state = lock(&engine).state().clone();
        let of = |what: fn(&duolo_core::Task) -> String| {
            tasks.iter().map(|id| what(state.task(*id).unwrap())).collect::<std::collections::HashSet<_>>().len()
        };
        assert_eq!((of(|t| t.branch.clone()), of(|t| t.worktree.display().to_string())), (6, 6));

        let key = lock(&engine).writer_key(tasks[0]).unwrap();
        thread::scope(|scope| (0..6).for_each(|_| drop(scope.spawn(|| start_agent(&engine, key).unwrap()))));
        let started = || std::fs::read_to_string(&starts).unwrap_or_default().lines().count();
        let deadline = Instant::now() + Duration::from_secs(10);
        while started() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(200));
        assert_eq!(started(), 1, "started once");

        // Quitting, as the window does and as an update does: what still waited for the lock doesn't start, reviews
        // neither, and the agents to resume keep their marks for the next start.
        let late = lock(&engine).writer_key(tasks[1]).unwrap();
        let mark = |state: &mut duolo_core::State| {
            state.task_mut(late.task).unwrap().agent_mut(late.agent).unwrap().resume_on_start = true;
            Ok(())
        };
        lock(&engine).update(mark).unwrap();
        for quit in [|engine: &mut Engine| engine.shutdown(), |engine: &mut Engine| engine.take_shutdown()()] {
            quit(&mut lock(&engine));
            let quitting = |err: anyhow::Error| matches!(err.downcast_ref(), Some(UserError::Quitting));
            assert!(quitting(start_agent(&engine, late).unwrap_err()));
            assert!(quitting(lock(&engine).start_review(late.task).unwrap_err()));
            assert!(resume_after_restart(&engine).is_empty());
            assert!(!lock(&engine).is_running(key) && !lock(&engine).is_running(late));
            assert_eq!(lock(&engine).marked_for_restart(), [late]);
            lock(&engine).stay();
        }
        assert!(is_to_resume(&engine, late) && !is_to_resume(&engine, key));
        assert_eq!(resume_after_restart(&engine), [late], "at the next start");
        assert!(!is_to_resume(&engine, late));
        lock(&engine).shutdown();
    }

    /// The name Duolo gives a branch gets a suffix when it is taken, in any of the task's repositories.
    #[test]
    fn a_taken_branch_name_gets_a_suffix_in_every_repository() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("project");
        let both = vec![folder.join("api"), folder.join("web")];
        both.iter().for_each(|repo| repo_at(repo));
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let next = engine.state().next_task_id;
        let wanted = format!("{}{next}-export-orders", crate::engine::AUTO_BRANCH_PREFIX);
        git(&both[1], &["branch", &wanted]);
        let engine = Mutex::new(engine);
        let opts = TaskOptions { repo: Some(both[0].clone()), repos: both.clone(), ..Default::default() };
        let id = create_task(&engine, &project, "Export orders", &opts).unwrap();
        let engine = lock(&engine);
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.branch, format!("{wanted}-2"));
        assert_eq!(task.companions[0].branch, task.branch);
        assert!(task.companions[0].worktree.join(".git").exists());
    }

    /// 做 `work` 的同时不停地拿锁，返回最久等了多久。
    fn longest_wait(engine: &Mutex<Engine>, work: impl FnOnce()) -> Duration {
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            let probe = scope.spawn(|| {
                let mut longest = Duration::ZERO;
                while !done.load(Ordering::Relaxed) {
                    let asked = Instant::now();
                    lock(engine).poll_events();
                    longest = longest.max(asked.elapsed());
                    thread::sleep(Duration::from_millis(5));
                }
                longest
            });
            // `work` 里断言失败时也要让探测线程停下来，不然测试会一直卡住。
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            done.store(true, Ordering::Relaxed);
            let longest = probe.join().unwrap();
            result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            longest
        })
    }

    /// Hooks that give every new task the same branch and count how often they ran.
    struct BranchHook {
        branch: String,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl crate::hooks::PromptHooks for BranchHook {
        fn task_create(&self, draft: crate::hooks::TaskDraft) -> crate::hooks::TaskDraft {
            self.calls.fetch_add(1, Ordering::SeqCst);
            crate::hooks::TaskDraft { branch: Some(self.branch.clone()), ..draft }
        }
        fn agent_prompt(&self, _: TaskId, _: u32, _: &str) -> Option<duolo_core::PromptTransform> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    fn hooked(branch: &str) -> (tempfile::TempDir, Mutex<Engine>, ProjectId, Arc<BranchHook>) {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let hook = Arc::new(BranchHook { branch: branch.into(), calls: Default::default() });
        engine.set_prompt_hooks(hook.clone());
        (dir, Mutex::new(engine), project, hook)
    }

    fn branch_of(engine: &Mutex<Engine>, task: TaskId) -> String {
        lock(engine).state().task(task).unwrap().branch.clone()
    }

    /// Another repository of a multi-repo task given a remote branch as its base starts from a local branch tracking
    /// it, as the main one does; a repository the task doesn't change is left alone.
    #[test]
    fn a_remote_base_is_tracked_in_each_repository_of_the_task() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let project = engine.add_project(&plain).unwrap();
        let api = engine.add_repo(&project, Some("api")).unwrap();
        let web = engine.add_repo(&project, Some("web")).unwrap();
        let docs = engine.add_repo(&project, Some("docs")).unwrap();
        let engine = Mutex::new(engine);
        for repo in [&api, &web, &docs] {
            git(repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        }
        for repo in [&web, &docs] {
            let upstream = dir.path().join(format!("{}.git", repo.file_name().unwrap().to_string_lossy()));
            git(dir.path(), &["init", "-q", "--template=", "--bare", &upstream.to_string_lossy()]);
            git(repo, &["remote", "add", "origin", &upstream.to_string_lossy()]);
            git(repo, &["push", "-q", "origin", "HEAD:release"]);
            git(repo, &["fetch", "-q", "origin"]);
        }
        let opts = TaskOptions {
            repo: Some(api.clone()),
            repos: vec![web.clone()],
            bases: vec![(web.clone(), "origin/release".into()), (docs.clone(), "origin/release".into())],
            ..Default::default()
        };
        let task = create_task(&engine, &project, "Add a field", &opts).unwrap();
        let found = lock(&engine).state().task(task).unwrap().clone();
        assert_eq!(found.companions[0].base, "release");
        assert!(duolo_git::branch_exists(&web, "release"));
        assert!(!duolo_git::branch_exists(&docs, "release"), "not a repository of the task");
    }

    /// Each repository the task chooses no base for starts from the project's default for it, a remote one tracked as
    /// a chosen one is; a default whose branch is gone, or one the task overrides, is passed over.
    #[test]
    fn a_repository_starts_from_the_projects_default_branch_for_it() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let project = engine.add_project(&plain).unwrap();
        let api = engine.add_repo(&project, Some("api")).unwrap();
        let web = engine.add_repo(&project, Some("web")).unwrap();
        let docs = engine.add_repo(&project, Some("docs")).unwrap();
        for repo in [&api, &web, &docs] {
            git(repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        }
        git(&api, &["branch", "release"]);
        let upstream = dir.path().join("web.git");
        git(dir.path(), &["init", "-q", "--template=", "--bare", &upstream.to_string_lossy()]);
        git(&web, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        git(&web, &["push", "-q", "origin", "HEAD:release"]);
        git(&web, &["fetch", "-q", "origin"]);
        engine.set_repo_base(&project, &api, Some("release")).unwrap();
        engine.set_repo_base(&project, &web, Some("origin/release")).unwrap();
        engine.set_repo_base(&project, &docs, Some("gone")).unwrap();
        let outside = dir.path().join("outside");
        git(dir.path(), &["init", "-q", "--template=", &outside.to_string_lossy()]);
        let err = engine.set_repo_base(&project, &outside, Some("main")).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::NoRepository));
        let current = duolo_git::current_branch(&docs).unwrap();
        let engine = Mutex::new(engine);

        let opts =
            TaskOptions { repo: Some(api.clone()), repos: vec![web.clone(), docs.clone()], ..Default::default() };
        let task = create_task(&engine, &project, "Add a field", &opts).unwrap();
        let found = lock(&engine).state().task(task).unwrap().clone();
        assert_eq!(found.base, "release");
        assert_eq!(found.companions[0].base, "release");
        assert!(duolo_git::branch_exists(&web, "release"), "the remote default is tracked");
        assert_eq!(found.companions[1].base, current, "a gone default is passed over");

        let chosen = TaskOptions { repo: Some(api.clone()), base: Some(current.clone()), ..Default::default() };
        let task = create_task(&engine, &project, "Fix a bug", &chosen).unwrap();
        assert_eq!(lock(&engine).state().task(task).unwrap().base, current, "the task's own choice wins");

        // Unset again: the one checked out.
        lock(&engine).set_repo_base(&project, &api, None).unwrap();
        assert!(lock(&engine).state().project(&project).unwrap().repo_bases.keys().all(|r| r != &api));
    }

    /// A phone names each repository's base by the repository's name, as it names the repositories.
    #[test]
    fn a_phone_names_each_repositorys_base() {
        let (dir, mut engine, _) = crate::engine::tests::engine_with_repo();
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let project = engine.add_project(&plain).unwrap();
        let api = engine.add_repo(&project, Some("api")).unwrap();
        let web = engine.add_repo(&project, Some("web")).unwrap();
        for repo in [&api, &web] {
            git(repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        }
        git(&web, &["branch", "release"]);
        let engine = Mutex::new(engine);
        let task = |bases: &[(&str, &str)]| Command::CreateTask {
            account: None,
            project: project.0.clone(),
            prompt: "Add the export".into(),
            repo: Some("api".into()),
            base: None,
            branch: None,
            writer: Some("shell".into()),
            reviewer: None,
            images: Vec::new(),
            repos: vec!["web".into()],
            model: None,
            bases: bases.iter().map(|(r, b)| (r.to_string(), b.to_string())).collect(),
        };
        let unknown = execute(&engine, task(&[("docs", "main")]));
        assert_eq!(unknown.error.as_deref(), Some("noRepository"), "a repository not in the project");
        let made = execute(&engine, task(&[("web", "release")]));
        let found = lock(&engine).state().task(made.task.expect("made")).unwrap().clone();
        assert_eq!(found.companions[0].base, "release");
    }

    /// A phone adds a folder on the computer by its whole path; several repositories go into one folder, named after
    /// the first unless named, each in its own.
    #[test]
    fn a_phone_adds_a_folder_or_several_repositories_as_one_project() {
        let (dir, engine, _) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let folder = dir.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        let added = execute(
            &engine,
            Command::CreateProject {
                name: None,
                url: None,
                urls: Vec::new(),
                path: Some(folder.display().to_string()),
            },
        );
        assert!(added.ok, "{:?}", added.error);
        assert!(lock(&engine).state().projects.iter().any(|p| duolo_core::paths::same_folder(&p.root, &folder)));
        let relative = execute(
            &engine,
            Command::CreateProject { name: None, url: None, urls: Vec::new(), path: Some("notes".into()) },
        );
        assert_eq!(relative.error.as_deref(), Some("notAFolder"));

        let urls = ["https://github.com/acme/api.git".to_string(), "git@github.com:acme/web.git".to_string()];
        let (group, clones) = clone_group(None, &urls).unwrap();
        assert_eq!(group.file_name().unwrap(), "api-workspace");
        let names: Vec<_> = clones.iter().map(|(_, d)| d.strip_prefix(&group).unwrap().display().to_string()).collect();
        assert_eq!(names, ["api", "web"]);
        assert_eq!(clone_group(Some("shop"), &urls).unwrap().0.file_name().unwrap(), "shop");
        assert!(clone_group(None, &[urls[0].clone(), urls[0].clone()]).is_err(), "two into one folder");
        assert!(clone_group(None, &["not a url".into()]).is_err());
    }

    /// Cloning several into one folder uses a repository there only when it is a clone of that URL: an unrelated
    /// folder, or a clone of another remote, is refused, never added as that repository.
    #[test]
    fn only_a_clone_of_the_same_url_is_used_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let upstream = dir.path().join("api.git");
        git(dir.path(), &["init", "-q", "--template=", "--bare", &upstream.to_string_lossy()]);
        let url = format!("file://{}", upstream.display());
        let group = dir.path().join("shop");
        let clone = group.join("api");
        std::fs::create_dir_all(&group).unwrap();
        git(&group, &["clone", "-q", &url, "api"]);
        let fresh = group.join("web");
        assert_eq!(taken_clone(&[(url.clone(), clone.clone()), ("https://x/web.git".into(), fresh.clone())]), None);
        assert_eq!(taken_clone(&[("https://github.com/acme/api.git".into(), clone.clone())]), Some(&clone));
        std::fs::create_dir(&fresh).unwrap();
        assert_eq!(taken_clone(&[("https://x/web.git".into(), fresh.clone())]), Some(&fresh));
    }

    /// A repository outside the project is refused before its remote branch is fetched or tracked: nothing in it
    /// changes. One inside, given a remote branch, starts from a local branch tracking it.
    #[test]
    fn a_remote_base_is_tracked_only_in_the_projects_repository() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let root = lock(&engine).state().project(&project).unwrap().root.clone();
        let upstream = dir.path().join("upstream.git");
        git(dir.path(), &["clone", "-q", "--bare", &root.to_string_lossy(), &upstream.to_string_lossy()]);
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", &upstream.to_string_lossy(), &other.to_string_lossy()]);
        git(&root, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        git(&root, &["branch", "topic"]);
        git(&root, &["push", "-q", "origin", "topic"]);
        git(&root, &["branch", "-D", "topic"]);
        git(&other, &["fetch", "-q"]);

        let outside =
            TaskOptions { repo: Some(other.clone()), base: Some("origin/topic".into()), ..Default::default() };
        let err = create_task(&engine, &project, "Fix login", &outside).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::NoRepository));
        assert!(!duolo_git::branch_exists(&other, "topic"), "nothing made in the other repository");

        // A task that can't be made (its branch exists) is refused before the local branch is made.
        let taken = duolo_git::current_branch(&root).unwrap();
        let refused =
            TaskOptions { base: Some("origin/topic".into()), branch: Some(taken.clone()), ..Default::default() };
        let err = create_task(&engine, &project, "Fix login", &refused).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::BranchExists { name: taken }));
        assert!(!duolo_git::branch_exists(&root, "topic"), "nothing made");
        // Nor when the task's own branch can't be made next to the one that will track its base (the same name, or
        // one under it).
        for name in ["topic", "topic/fix"] {
            let beside =
                TaskOptions { base: Some("origin/topic".into()), branch: Some(name.into()), ..Default::default() };
            let err = create_task(&engine, &project, "Fix login", &beside).unwrap_err();
            let clash = UserError::BranchBesideBase { name: name.into(), base: "topic".into() };
            assert_eq!(err.downcast_ref::<UserError>(), Some(&clash));
            assert!(!duolo_git::branch_exists(&root, "topic"), "nothing made");
        }
        // A remote's `duolo` would keep the branches Duolo names from being made: none tracks it, the task starts from
        // it as it is.
        git(&root, &["push", "-q", "origin", "HEAD:duolo"]);
        git(&root, &["fetch", "-q", "origin"]);
        let named = TaskOptions { base: Some("origin/duolo".into()), ..Default::default() };
        let task = create_task(&engine, &project, "Fix login", &named).unwrap();
        assert_eq!(lock(&engine).state().task(task).unwrap().base, "origin/duolo");
        assert!(!duolo_git::branch_exists(&root, "duolo"));

        let inside = TaskOptions { base: Some("origin/topic".into()), ..Default::default() };
        let task = create_task(&engine, &project, "Fix login", &inside).unwrap();
        assert_eq!(lock(&engine).state().task(task).unwrap().base, "topic");
        assert!(duolo_git::branch_exists(&root, "topic"));

        // Pushed since: refused, the local topic isn't moved; made, it is moved forward first.
        let at = |branch: &str| {
            let out = std::process::Command::new("git").arg("-C").arg(&root).args(["rev-parse", branch]).output();
            String::from_utf8_lossy(&out.unwrap().stdout).trim().to_string()
        };
        let before = at("topic");
        git(&other, &["checkout", "-q", "topic"]);
        git(
            &other,
            &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"],
        );
        git(&other, &["push", "-q", "origin", "topic"]);
        let err = create_task(&engine, &project, "Fix login", &refused).unwrap_err();
        assert!(matches!(err.downcast_ref::<UserError>(), Some(UserError::BranchExists { .. })));
        assert_eq!(at("topic"), before, "not moved for a task that wasn't made");
        create_task(&engine, &project, "Fix login", &inside).unwrap();
        assert_ne!(at("topic"), before);
    }

    /// A task can work right on a branch that is there: checked out in its worktree, never renamed, kept with its commits
    /// when the task closes, and compared with the default branch.
    #[test]
    fn a_task_works_right_on_an_existing_branch() {
        let (_dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let root = lock(&engine).state().project(&project).unwrap().root.clone();
        git(&root, &["branch", "-M", "main"]);
        // One an earlier task left, named by Duolo.
        git(&root, &["branch", "duolo/3-login"]);
        let on = |base: &str| TaskOptions { base: Some(base.into()), on_base: true, ..Default::default() };
        // The name asked for means nothing: no branch is made.
        let opts = TaskOptions { branch: Some("bad name".into()), ..on("duolo/3-login") };
        let id = create_task(&engine, &project, "", &opts).unwrap();
        let task = lock(&engine).state().task(id).unwrap().clone();
        assert!(task.existing_branch && !task.in_place);
        assert_eq!((task.branch.as_str(), task.base.as_str()), ("duolo/3-login", "main"));
        assert_eq!(duolo_git::current_branch(&task.worktree).unwrap(), "duolo/3-login");
        lock(&engine).name_task(id, "Fix login", Some("fix/login")).unwrap();
        lock(&engine).rename_branch(id, "fix/login").unwrap();
        assert_eq!(lock(&engine).state().task(id).unwrap().title, "Fix login");
        assert_eq!(lock(&engine).state().task(id).unwrap().branch, "duolo/3-login");
        assert_eq!(duolo_git::current_branch(&task.worktree).unwrap(), "duolo/3-login");

        // Git keeps a branch in one folder at a time.
        let err = create_task(&engine, &project, "Again", &on("duolo/3-login")).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BranchInUse { name, .. }) if name == "duolo/3-login"));
        let err = create_task(&engine, &project, "Again", &on("gone")).unwrap_err();
        assert_eq!(err.downcast_ref(), Some(&UserError::BaseNotUsable { name: "gone".into() }));

        std::fs::write(task.worktree.join("login.rs"), "fn login() {}\n").unwrap();
        let closed = lock(&engine).close_task(id).unwrap();
        assert_eq!(closed.saved_to.as_deref(), Some("duolo/3-login"));
        assert!(duolo_git::branch_has_own_commits(&root, "duolo/3-login").unwrap());

        // The default branch, in no folder: compared with where it is now.
        git(&root, &["checkout", "-q", "-b", "elsewhere"]);
        let id = create_task(&engine, &project, "Fix main", &on("main")).unwrap();
        let task = lock(&engine).state().task(id).unwrap().clone();
        assert_eq!(task.branch, "main");
        assert!(duolo_git::head_commit(&root).unwrap().starts_with(&task.base), "{}", task.base);
        lock(&engine).close_task(id).unwrap();

        // The one checked out in the repository's folder, also when none is picked: right there, as it is.
        for opts in [on("elsewhere"), TaskOptions { on_base: true, ..Default::default() }] {
            let id = create_task(&engine, &project, "Look around", &opts).unwrap();
            let task = lock(&engine).state().task(id).unwrap().clone();
            assert!(task.in_place && !task.existing_branch);
            assert!(duolo_core::paths::same_folder(&task.worktree, &root));
        }
        lock(&engine).shutdown();
    }

    /// A remote branch to work right on: the local one tracking it is made and checked out.
    #[test]
    fn a_task_works_right_on_a_remote_branch() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let root = lock(&engine).state().project(&project).unwrap().root.clone();
        let upstream = dir.path().join("upstream.git");
        git(dir.path(), &["clone", "-q", "--bare", &root.to_string_lossy(), &upstream.to_string_lossy()]);
        git(&root, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        git(&root, &["push", "-q", "origin", "HEAD:topic"]);
        git(&root, &["fetch", "-q", "origin"]);
        let opts = TaskOptions { base: Some("origin/topic".into()), on_base: true, ..Default::default() };
        let id = create_task(&engine, &project, "Fix login", &opts).unwrap();
        let task = lock(&engine).state().task(id).unwrap().clone();
        assert!(task.existing_branch);
        assert_eq!(task.branch, "topic");
        assert_eq!(duolo_git::current_branch(&task.worktree).unwrap(), "topic");
        lock(&engine).shutdown();
    }

    /// A repository on `main` with `topic` pushed to `origin`, and a commit more on the remote's; `rev` reads a commit.
    fn with_remote_topic() -> (tempfile::TempDir, Mutex<Engine>, ProjectId, PathBuf) {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let upstream = dir.path().join("upstream.git");
        git(&root, &["branch", "-M", "main"]);
        git(dir.path(), &["clone", "-q", "--bare", &root.to_string_lossy(), &upstream.to_string_lossy()]);
        git(&root, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        git(&root, &["branch", "topic"]);
        git(&root, &["push", "-q", "origin", "topic"]);
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", "-b", "topic", &upstream.to_string_lossy(), &other.to_string_lossy()]);
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "more"];
        git(&other, &commit);
        git(&other, &["push", "-q", "origin", "topic"]);
        git(&root, &["fetch", "-q", "origin"]);
        (dir, Mutex::new(engine), project, root)
    }

    fn rev(dir: &Path, name: &str) -> String {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(["rev-parse", name]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn right_on(base: &str) -> TaskOptions {
        TaskOptions { base: Some(base.into()), on_base: true, ..Default::default() }
    }

    /// A remote branch means its local twin, tracking it or not; one another task works on is refused before it moves.
    #[test]
    fn working_on_a_remote_branch_never_moves_another_tasks_files() {
        let (_dir, engine, project, root) = with_remote_topic();
        // Pushed without `-u`: the local branch as it is.
        let id = create_task(&engine, &project, "One", &right_on("origin/topic")).unwrap();
        let task = lock(&engine).state().task(id).unwrap().clone();
        assert_eq!((task.branch.as_str(), task.base.as_str()), ("topic", "main"));
        git(&root, &["branch", "-q", "--set-upstream-to=origin/topic", "topic"]);
        let before = rev(&root, "topic");
        assert_ne!(before, rev(&root, "origin/topic"));
        let err = create_task(&engine, &project, "Two", &right_on("origin/topic")).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BranchInUse { .. })), "{err}");
        assert_eq!(rev(&root, "topic"), before, "the first task's branch and files stay");
        // Free again: brought up to date first.
        lock(&engine).close_task(id).unwrap();
        create_task(&engine, &project, "Three", &right_on("origin/topic")).unwrap();
        assert_eq!(rev(&root, "topic"), rev(&root, "origin/topic"));
        lock(&engine).shutdown();
    }

    /// A new task whose base is a local branch that follows a remote fetches and fast-forwards it first, so it starts
    /// from what is on the remote now and the local branch is brought up to date as well.
    #[test]
    fn a_new_task_fast_forwards_the_local_base_branch_to_the_remote() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let upstream = dir.path().join("upstream.git");
        git(&root, &["branch", "-M", "main"]);
        git(dir.path(), &["clone", "-q", "--bare", &root.to_string_lossy(), &upstream.to_string_lossy()]);
        git(&root, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        // Local `main` tracks `origin/main`.
        git(&root, &["push", "-q", "-u", "origin", "main"]);
        // The remote's `main` moves ahead through another clone; the repo has not fetched it.
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", &upstream.to_string_lossy(), &other.to_string_lossy()]);
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "more"];
        git(&other, &commit);
        git(&other, &["push", "-q", "origin", "main"]);
        let behind = rev(&root, "main");
        let engine = Mutex::new(engine);

        // No base chosen: the task starts from `main`, fetched and fast-forwarded before it does.
        let id = create_task(&engine, &project, "Add a field", &TaskOptions::default()).unwrap();
        let task = lock(&engine).state().task(id).unwrap().clone();
        assert_eq!(task.base, "main");
        let ahead = rev(&root, "origin/main");
        assert_ne!(behind, ahead, "the remote was ahead to begin with");
        assert_eq!(rev(&root, "main"), ahead, "local main was fast-forwarded to the remote");
        assert_eq!(rev(&task.worktree, "HEAD"), ahead, "the task starts from the remote tip");
        lock(&engine).shutdown();
    }

    /// A base branch whose name differs from the upstream it follows (`dev` tracking `origin/main`) is fast-forwarded
    /// in place: the task keeps that branch as its base rather than switching to a branch named after the remote.
    #[test]
    fn a_base_that_follows_a_differently_named_remote_is_refreshed_in_place() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        let upstream = dir.path().join("upstream.git");
        git(&root, &["branch", "-M", "main"]);
        git(dir.path(), &["clone", "-q", "--bare", &root.to_string_lossy(), &upstream.to_string_lossy()]);
        git(&root, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        git(&root, &["push", "-q", "-u", "origin", "main"]);
        // `dev` follows `origin/main`, under a different name.
        git(&root, &["branch", "dev"]);
        git(&root, &["branch", "-q", "--set-upstream-to=origin/main", "dev"]);
        let main_before = rev(&root, "main");
        // The remote's `main` moves ahead.
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", &upstream.to_string_lossy(), &other.to_string_lossy()]);
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "more"];
        git(&other, &commit);
        git(&other, &["push", "-q", "origin", "main"]);
        let engine = Mutex::new(engine);

        let opts = TaskOptions { base: Some("dev".into()), ..Default::default() };
        let id = create_task(&engine, &project, "Add a field", &opts).unwrap();
        let task = lock(&engine).state().task(id).unwrap().clone();
        let ahead = rev(&root, "origin/main");
        assert_eq!(task.base, "dev", "the base stays the branch the user chose, not one named after the remote");
        assert_eq!(rev(&root, "dev"), ahead, "dev itself was fast-forwarded to the remote");
        assert_eq!(rev(&root, "main"), main_before, "a differently named branch is left where it was");
        assert_eq!(rev(&task.worktree, "HEAD"), ahead, "the task starts from the remote tip");
        lock(&engine).shutdown();
    }

    /// A detached HEAD is no branch, one being rebased is in use, and a folder deleted by hand doesn't hold one.
    #[test]
    fn a_branch_is_worked_on_only_where_it_can_be() {
        let (dir, engine, project, root) = with_remote_topic();
        let gone = dir.path().join("gone");
        git(&root, &["worktree", "add", "-q", &gone.to_string_lossy(), "topic"]);
        std::fs::remove_dir_all(&gone).unwrap();
        let id = create_task(&engine, &project, "One", &right_on("topic")).unwrap();
        assert_eq!(lock(&engine).state().task(id).unwrap().branch, "topic");
        // The folder's old record is still first in git's list: the task's own counts.
        let err = create_task(&engine, &project, "Two", &right_on("topic")).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BranchInUse { .. })), "{err}");

        git(&root, &["checkout", "-q", "--detach"]);
        let current = TaskOptions { on_base: true, ..Default::default() };
        let err = create_task(&engine, &project, "Three", &current).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BaseNotUsable { .. })), "{err}");
        // As git leaves it while a rebase of `main` waits here.
        std::fs::create_dir_all(root.join(".git/rebase-merge")).unwrap();
        std::fs::write(root.join(".git/rebase-merge/head-name"), "refs/heads/main\n").unwrap();
        let err = create_task(&engine, &project, "Four", &right_on("main")).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BranchInUse { .. })), "{err}");
        lock(&engine).shutdown();
    }

    /// Without commits the task runs in the folder as it is: making the branch HEAD points at would show every file
    /// as deleted.
    #[test]
    fn a_repository_without_commits_gets_no_branch_from_the_remote() {
        let (dir, engine, project, _root) = with_remote_topic();
        let root = lock(&engine).state().project(&project).unwrap().root.join("empty");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "--template=", "-b", "topic"]);
        git(&root, &["remote", "add", "origin", &dir.path().join("upstream.git").to_string_lossy()]);
        git(&root, &["fetch", "-q", "origin"]);
        let opts = TaskOptions { repo: Some(root.clone()), ..right_on("origin/topic") };
        let id = create_task(&engine, &project, "One", &opts).unwrap();
        assert!(lock(&engine).state().task(id).unwrap().in_place);
        assert!(!duolo_git::branch_exists(&root, "topic"));
        lock(&engine).shutdown();
    }

    /// A checkout hook that fails must not leave the user's branch held by a folder no task has.
    #[cfg(unix)]
    #[test]
    fn a_failed_checkout_lets_the_branch_go() {
        let (_dir, engine, project, root) = with_remote_topic();
        let hook = root.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        crate::engine::tests::write_script(&hook, "#!/bin/sh\nexit 1\n");
        create_task(&engine, &project, "One", &right_on("topic")).unwrap_err();
        std::fs::remove_file(&hook).unwrap();
        create_task(&engine, &project, "One", &right_on("topic")).unwrap();
        lock(&engine).shutdown();
    }

    /// Right on the default branch there is nothing to merge into, and a pull request would push to it: both are
    /// refused until a base is picked. A fork goes into that branch.
    #[test]
    fn a_task_on_the_default_branch_has_nothing_to_go_into() {
        let (_dir, engine, project, root) = with_remote_topic();
        git(&root, &["checkout", "-q", "-b", "dev"]);
        let id = create_task(&engine, &project, "Fix main", &right_on("main")).unwrap();
        let before = rev(&root, "origin/main");
        let refused = |err: anyhow::Error| {
            assert_eq!(err.downcast_ref(), Some(&UserError::NoMergeTarget { name: "main".into() }), "{err}");
        };
        refused(merge_check(&engine, id).unwrap_err());
        refused(merge_task(&engine, id, "x", false, None, None, false).unwrap_err());
        refused(pr_target(&engine, id).unwrap_err());
        refused(pull_request(&engine, id, "x", "x", "", Some("dev"), false).unwrap_err());
        assert_eq!(rev(&root, "origin/main"), before);
        let worktree = lock(&engine).state().task(id).unwrap().worktree.clone();
        std::fs::write(worktree.join("fix.txt"), "fixed\n").unwrap();
        let fork = lock(&engine).fork_task(id, AgentKind::shell(), "").unwrap();
        let fork = lock(&engine).state().task(fork).unwrap().clone();
        assert_eq!((fork.branch.as_str(), fork.base.as_str()), ("main-2", "main"));
        assert!(!fork.existing_branch);
        set_base(&engine, id, "dev").unwrap();
        merge_check(&engine, id).unwrap();
        lock(&engine).shutdown();
    }

    /// A task that couldn't be added takes its worktree with it, never the user's branch.
    #[test]
    fn a_task_that_is_not_added_leaves_the_branch_it_worked_on() {
        let (_dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let root = lock(&engine).state().project(&project).unwrap().root.clone();
        git(&root, &["branch", "topic"]);
        let opts = TaskOptions { base: Some("topic".into()), on_base: true, ..Default::default() };
        let new = lock(&engine).prepare_task(&project, "Export orders", &opts).unwrap();
        let worktree = new.task.worktree.clone();
        lock(&engine).remove_project(&project).unwrap();
        make(&engine, new).unwrap_err();
        assert!(!worktree.exists());
        assert!(duolo_git::branch_exists(&root, "topic"));
        lock(&engine).shutdown();
    }

    /// The branch a hook gives the task is the one checked, whether or not a base is given: the user's own, taken, is
    /// replaced by the hook's either way.
    #[test]
    fn the_hooks_branch_is_checked_with_or_without_a_base() {
        for with_base in [false, true] {
            let (_dir, engine, project, _) = hooked("free");
            let root = lock(&engine).state().project(&project).unwrap().root.clone();
            let current = duolo_git::current_branch(&root).unwrap();
            let base = with_base.then(|| current.clone());
            let taken = TaskOptions { branch: Some(current), base, ..Default::default() };
            let task = create_task(&engine, &project, "Fix login", &taken).unwrap();
            assert_eq!(branch_of(&engine, task), "free", "with a base: {with_base}");
        }
    }

    /// A hook's branch that exists or that git refuses must not keep the user from creating the task.
    #[test]
    fn a_task_is_created_even_when_the_hooks_branch_is_refused() {
        let (_dir, engine, project, _) = hooked("fix/login");
        let first = create_task(&engine, &project, "Fix login", &TaskOptions::default()).unwrap();
        assert_eq!(branch_of(&engine, first), "fix/login");
        let second = create_task(&engine, &project, "Fix login again", &TaskOptions::default()).unwrap();
        assert!(branch_of(&engine, second).starts_with("duolo/"), "{}", branch_of(&engine, second));

        let (_dir, engine, project, _) = hooked("bad..branch");
        let task = create_task(&engine, &project, "Fix login", &TaskOptions::default()).unwrap();
        assert!(branch_of(&engine, task).starts_with("duolo/"));
        // The user's own branch is still checked as before.
        let mine = TaskOptions { branch: Some("bad..mine".into()), ..Default::default() };
        let (_dir, engine, project, _) = hooked("bad..branch");
        assert!(create_task(&engine, &project, "x", &mine).is_err());
    }

    /// A plugin answering a hook by creating a task would run the same hook again, without end.
    #[test]
    fn commands_from_plugins_skip_the_hooks() {
        let (_dir, engine, project, hook) = hooked("fix/a");
        let opts = TaskOptions { origin: Some("plugin:acme.rules:1".into()), ..Default::default() };
        let task = create_task(&engine, &project, "From a plugin", &opts).unwrap();
        assert_eq!(hook.calls.load(Ordering::SeqCst), 0);
        assert!(branch_of(&engine, task).starts_with("duolo/"));
        create_task(&engine, &project, "From the user", &TaskOptions::default()).unwrap();
        assert_eq!(hook.calls.load(Ordering::SeqCst), 1);
    }

    /// A late "review with" while a review runs changes nothing: not the reviewer, not the remembered default.
    #[test]
    fn a_review_request_during_a_review_changes_nothing() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let id = create_task(&engine, &project, "Export orders", &TaskOptions::default()).unwrap();
        drop(engine);
        let home = dir.path().join("home");
        std::fs::write(home.join("config.toml"), "review_command = [\"sh\", \"-c\", \"sleep 5; echo ok\"]\n").unwrap();
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        let (reviewer, other) = {
            let engine = lock(&engine);
            (engine.reviewer_of(id).unwrap(), engine.default_writer())
        };
        assert_ne!(reviewer, other);
        review_with(&engine, id, None, None, None).unwrap();
        let late = review_with(&engine, id, Some(other.0.clone()), None, Some("paging".into())).unwrap_err();
        assert_eq!(late.downcast_ref::<UserError>(), Some(&UserError::ReviewChanged));
        let mut engine = lock(&engine);
        assert_eq!(engine.reviewer_of(id).unwrap(), reviewer);
        assert_ne!(engine.default_reviewer(), other);
        engine.cancel_review(id);
        engine.shutdown();
    }

    /// A relay confirmed on the phone for what the user saw: refused once the writer or its status changed, or it was
    /// given a message since (before its status shows it), or the phone didn't say what it saw.
    #[test]
    fn a_relay_is_refused_when_the_writer_moved_on() {
        let (_dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let id = create_task(&engine, &project, "Export orders", &TaskOptions::default()).unwrap();
        let (since, turn, first, other) = {
            let mut engine = lock(&engine);
            let key = engine.writer_key(id).unwrap();
            engine.start_agent(key).unwrap();
            let since = engine.status_since(key).unwrap_or(0);
            let seen = engine.turn(key);
            // A message the user hasn't seen the writer take up yet.
            engine.write(key, b"work\r").unwrap();
            (since, seen, engine.default_writer().0, engine.default_reviewer().0)
        };
        let (first, other) = (first.as_str(), other.as_str());
        assert_ne!(first, other);
        let relay = |writer: &str, since: u64, turn: u64| Command::Handoff {
            task: id,
            to: other.into(),
            mode: HandoffMode::Relay,
            request: "Finish the tests".into(),
            seen: Some(HandoffSeen { writer: writer.into(), since, turn }),
        };
        let unseen = Command::Handoff {
            task: id,
            to: other.into(),
            mode: HandoffMode::Relay,
            request: String::new(),
            seen: None,
        };
        let writer = |engine: &Mutex<Engine>| {
            let engine = lock(engine);
            let key = engine.writer_key(id).unwrap();
            engine.state().task(id).unwrap().agent(key.agent).unwrap().kind.0.clone()
        };
        let stale =
            [relay(first, since + 1, turn + 1), relay(other, since, turn + 1), relay(first, since, turn), unseen];
        for stale in stale {
            let result = execute_from(&engine, Some("c-1"), stale);
            assert_eq!(result.error.as_deref(), Some("taskChanged"));
            assert_eq!(writer(&engine), first);
        }
        let result = execute_from(&engine, Some("c-2"), relay(first, since, turn + 1));
        assert!(result.ok, "{result:?}");
        assert_eq!(writer(&engine), other);
        lock(&engine).shutdown();
    }

    /// Duolo quit half-way through a phone's fork: with its worktree made but the task not added, the resent command
    /// makes the fork anew, beside what was left, with the parent's changes; once added, the resend finds it.
    #[test]
    fn a_fork_cut_short_is_made_anew_and_one_made_is_found() {
        let (_dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let parent = create_task(&engine, &project, "Export orders", &TaskOptions::default()).unwrap();
        let from = lock(&engine).state().task(parent).unwrap().worktree.clone();
        std::fs::write(from.join("orders.csv"), "id\n").unwrap();
        let reviewer = lock(&engine).default_reviewer();
        let mut cut_short = lock(&engine).prepare_fork(parent, reviewer.clone(), "Use paging").unwrap();
        cut_short.task.origin = Some("c-1".into());
        cut_short.check_out().unwrap();
        // Duolo quits here, before adding it.
        assert_eq!(created_by(&engine, "c-1"), None, "nothing was added");
        let fork = Command::Handoff {
            task: parent,
            to: reviewer.0.clone(),
            mode: HandoffMode::Fork,
            request: "Use paging".into(),
            seen: None,
        };
        let made = execute_from(&engine, Some("c-1"), fork).task.unwrap();
        let task = lock(&engine).state().task(made).unwrap().clone();
        assert_ne!(task.worktree, cut_short.task.worktree, "beside what was left, not in it");
        assert_eq!(std::fs::read_to_string(task.worktree.join("orders.csv")).unwrap(), "id\n");
        assert_eq!(created_by(&engine, "c-1").and_then(|r| r.task), Some(made));
        lock(&engine).shutdown();
    }

    /// "Fix it anyway" that can't reach the writer leaves the finding as the user saw it, to try again.
    #[test]
    fn a_hand_back_that_was_not_sent_changes_nothing() {
        let (dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let id = create_task(&engine, &project, "Export orders", &TaskOptions::default()).unwrap();
        lock(&engine).shutdown();
        let home = dir.path().join("home");
        let review = "printf '[ISSUES 1] one\\n1. [critical] a.rs:3 — bad\\n'";
        // The writer's program is gone: nothing can be sent to it.
        std::fs::write(
            home.join("config.toml"),
            format!("review_command = [\"sh\", \"-c\", {review:?}]\n[agents.claude]\ncommand = \"/no/such/agent\"\n"),
        )
        .unwrap();
        let engine = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        lock(&engine).start_review(id).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while lock(&engine).poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "review timed out");
            thread::sleep(Duration::from_millis(50));
        }
        lock(&engine).reply_finding(id, 1, false, "not now").unwrap();
        let finding =
            |engine: &Mutex<Engine>| lock(engine).state().task(id).unwrap().review.clone().unwrap().findings[0].clone();
        let before = finding(&engine);
        let decide = Command::DecideFindingSeen {
            task: id,
            item: 1,
            decision: "must_fix".into(),
            round: 1,
            revision: before.revision,
        };
        let result = execute_from(&engine, Some("c-1"), decide);
        assert!(!result.ok, "{result:?}");
        assert_eq!(finding(&engine), before);
        lock(&engine).shutdown();
    }

    /// A task that can't be added (its project went away meanwhile) leaves no worktree or branch behind.
    #[test]
    fn a_task_not_added_takes_its_worktree_away() {
        let (_dir, engine, project) = crate::engine::tests::engine_with_repo();
        let engine = Mutex::new(engine);
        let new = lock(&engine).prepare_task(&project, "Export orders", &TaskOptions::default()).unwrap();
        let (repo, worktree, branch) = (new.repo.clone(), new.task.worktree.clone(), new.task.branch.clone());
        lock(&engine).remove_project(&project).unwrap();
        let err = make(&engine, new).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::ProjectNotFound));
        assert!(!worktree.exists());
        assert!(!duolo_git::branch_exists(&repo, &branch));
        lock(&engine).shutdown();
    }

    /// What a checkout hook wrote in a task that wasn't added is kept: a new file keeps the worktree, a commit the
    /// branch.
    #[test]
    fn taking_a_task_back_keeps_what_else_was_written() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let new = engine.prepare_task(&project, "Export orders", &TaskOptions::default()).unwrap();
        new.check_out().unwrap();
        let (repo, worktree, branch) = (new.repo.clone(), new.task.worktree.clone(), new.task.branch.clone());
        std::fs::write(worktree.join("hooked.txt"), "from a hook").unwrap();
        take_back(&repo, &worktree, &branch, false);
        assert!(worktree.join("hooked.txt").exists());

        let git = |args: &[&str]| {
            assert!(std::process::Command::new("git").args(args).current_dir(&worktree).status().unwrap().success())
        };
        git(&["add", "hooked.txt"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "hook"]);
        take_back(&repo, &worktree, &branch, false);
        assert!(!worktree.exists());
        assert!(duolo_git::branch_exists(&repo, &branch), "its commit is kept");
        engine.shutdown();
    }

    #[test]
    fn messages_to_one_agent_take_turns() {
        let key = AgentKey { task: TaskId(7), agent: 0 };
        let turn = agent_turn(key);
        let held = turn.lock().unwrap();
        let other = agent_turn(AgentKey { task: TaskId(8), agent: 0 });
        assert!(other.try_lock().is_ok(), "another agent is not held up");
        let waiter = thread::spawn(move || {
            let started = Instant::now();
            let turn = agent_turn(key);
            let _mine = turn.lock().unwrap();
            started.elapsed()
        });
        thread::sleep(Duration::from_millis(100));
        drop(held);
        assert!(waiter.join().unwrap() >= Duration::from_millis(90), "the second message waited for the first");
    }

    /// 移除项目：关掉它的任务（没提交的改动留在分支上），项目从列表里去掉，磁盘上的文件夹和分支都在。
    #[test]
    fn removing_a_project_closes_its_tasks_and_keeps_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        duolo_git::init_repo(&repo).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        let mut opened = Engine::open(Paths::at(&home)).unwrap();
        let project = opened.add_project(&repo).unwrap();
        let other = opened.add_project(&dir.path().join("home")).unwrap();
        let engine = Mutex::new(opened);
        let task = create_task(&engine, &project, "Export orders", &TaskOptions::default()).unwrap();
        let (worktree, branch) = {
            let engine = lock(&engine);
            let t = engine.state().task(task).unwrap();
            (t.worktree.clone(), t.branch.clone())
        };
        std::fs::write(worktree.join("a.txt"), "changed\n").unwrap();

        let err = lock(&engine).remove_project(&project).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::ProjectHasTasks)), "{err:#}");

        let closed = remove_project(&engine, &project).unwrap();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].saved_to.as_deref(), Some(branch.as_str()), "没提交的改动提交到了任务的分支");
        let engine = lock(&engine);
        assert!(engine.state().project(&project).is_none());
        assert!(engine.state().project(&other).is_some(), "别的项目不动");
        assert!(engine.state().task(task).is_none() && !worktree.exists());
        assert_eq!(std::fs::read_to_string(repo.join("a.txt")).unwrap(), "a\n", "项目文件夹原样留着");
        assert!(duolo_git::branch_exists(&repo, &branch), "分支保留");
    }

    /// A phone's new project: named after the repository, or the folder asked for; a name with a path in it is refused.
    #[test]
    fn a_phones_clone_is_named_after_its_repository() {
        assert_eq!(clone_name("https://github.com/acme/shop.git", None).unwrap(), "shop");
        assert_eq!(clone_name("git@github.com:acme/shop.git", Some(" store ")).unwrap(), "store");
        assert!(clone_name("shop", None).is_err(), "not a URL");
        assert!(clone_name("--template=/tmp/x", None).is_err(), "an option, not a URL");
        assert!(clone_name("https://github.com/acme/shop.git", Some("../x")).is_err());
        assert!(clone_name("https://github.com/acme/shop.git", Some("..")).is_err());
    }

    /// A phone's quick task names the reserved project: it goes to the scratch project.
    #[test]
    fn a_phones_quick_task_goes_to_the_scratch_project() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        let mut opened = Engine::open(Paths::at(&home)).unwrap();
        // Made here first, not in the real ~/DuoloProjects.
        let scratch = opened.scratch_project_in(dir.path()).unwrap();
        let engine = Mutex::new(opened);
        let create = Command::CreateTask {
            account: None,
            project: crate::QUICK_PROJECT.into(),
            prompt: "Draft a note".into(),
            repo: None,
            base: None,
            branch: None,
            writer: None,
            reviewer: None,
            images: Vec::new(),
            repos: Vec::new(),
            model: None,
            bases: Default::default(),
        };
        let result = execute_from(&engine, Some("c-quick"), create);
        assert!(result.ok, "{result:?}");
        let engine = lock(&engine);
        let task = engine.state().task(result.task.unwrap()).unwrap();
        assert_eq!(task.project, scratch);
        assert!(task.in_place && task.worktree.starts_with(dir.path().join("Scratch")));
    }

    /// 手机发来的建任务：任务记下命令编号；电脑重启后照编号还能找回，不会再建一个。
    #[test]
    fn finds_the_task_a_command_created_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        duolo_git::init_repo(&repo).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(
            home.join("config.toml"),
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n",
        )
        .unwrap();
        let mut opened = Engine::open(Paths::at(&home)).unwrap();
        let project = opened.add_project(&repo).unwrap();
        let engine = Mutex::new(opened);
        let create = Command::CreateTask {
            account: None,
            project: project.0.clone(),
            prompt: "Export orders".into(),
            repo: None,
            base: None,
            branch: None,
            writer: None,
            reviewer: None,
            images: Vec::new(),
            repos: Vec::new(),
            model: None,
            bases: Default::default(),
        };
        let result = execute_from(&engine, Some("c-1"), create);
        assert!(result.ok, "{result:?}");
        assert_eq!(created_by(&engine, "c-1").and_then(|r| r.task), result.task);
        assert_eq!(created_by(&engine, "c-2"), None);
        drop(engine);

        let reopened = Mutex::new(Engine::open(Paths::at(&home)).unwrap());
        assert_eq!(created_by(&reopened, "c-1").and_then(|r| r.task), result.task);
        let mut engine = lock(&reopened);
        let key = engine.writer_key(result.task.unwrap()).unwrap();
        assert!(engine.agent_status(key).is_live(), "found after a restart, its agent is started as the phone asked");
        assert_eq!(engine.state().tasks.len(), 1);
    }

    #[test]
    fn slow_git_does_not_hold_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        duolo_git::init_repo(&repo).unwrap();
        // 让检出、统计改动、保存都要一秒多：大仓库就是这样。
        std::fs::write(repo.join(".git/slow.sh"), "#!/bin/sh\nsleep 1.2\ncat\n").unwrap();
        std::fs::create_dir_all(repo.join(".git/info")).unwrap();
        std::fs::write(repo.join(".git/info/attributes"), "*.txt filter=slow\n").unwrap();
        let script = format!("sh {}", repo.join(".git/slow.sh").display());
        for side in ["clean", "smudge"] {
            git(&repo, &["config", &format!("filter.slow.{side}"), &script]);
        }
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let config = "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"cat\", \"agent\"]\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut opened = Engine::open(Paths::at(&home)).unwrap();
        let project = opened.add_project(&repo).unwrap();
        let engine = Mutex::new(opened);

        let mut task = None;
        let started = Instant::now();
        let waited = longest_wait(&engine, || {
            task = Some(create_task(&engine, &project, "Export orders", &TaskOptions::default()).unwrap());
        });
        assert!(started.elapsed() > Duration::from_secs(1), "检出应该是慢的");
        assert!(waited < Duration::from_millis(500), "建任务时等了 {waited:?}");

        let task = task.unwrap();
        let worktree = lock(&engine).state().task(task).unwrap().worktree.clone();
        std::fs::write(worktree.join("a.txt"), "changed\n").unwrap();
        {
            let mut engine = lock(&engine);
            let key = engine.writer_key(task).unwrap();
            engine.start_agent(key).unwrap();
        }
        let waited = longest_wait(&engine, || thread::sleep(Duration::from_secs(3)));
        assert!(waited < Duration::from_millis(500), "统计改动时等了 {waited:?}");

        let mut closed = None;
        let waited = longest_wait(&engine, || {
            thread::scope(|scope| {
                let closing = scope.spawn(|| close_task(&engine, task));
                thread::sleep(Duration::from_millis(300));
                // 关到一半：不能再启动它的 Agent，也不能再关一次。
                let mut guard = lock(&engine);
                assert!(guard.is_closing(task));
                let key = guard.writer_key(task).unwrap();
                for err in [guard.start_agent(key).unwrap_err(), guard.begin_close(task).unwrap_err()] {
                    assert!(matches!(err.downcast_ref(), Some(UserError::TaskClosing)), "{err:#}");
                }
                drop(guard);
                closed = Some(closing.join().unwrap().unwrap());
            });
        });
        assert!(waited < Duration::from_millis(500), "关任务时等了 {waited:?}");
        assert!(closed.unwrap().saved_to.is_some());
        assert!(!lock(&engine).is_closing(task) && !worktree.exists());
    }
}
