//! 要花好几秒的操作：建 worktree、关任务。界面和后台循环共用一个加锁的 [`Engine`]，
//! 拿着锁做这些事，所有任务的按键和画面都会跟着卡住，所以分成几步，只在改状态时拿锁。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_core::{
    tf, AgentKey, AgentKind, AutomationId, Command, CommandResult, Decision, HandoffMode, HandoffSeen, Image,
    ProjectId, TaskId, UserError,
};

use crate::engine::{Closed, Engine, NewTask, TaskOptions};

mod history;
pub use history::{
    history_agents, import_session, resume_command, session_history, session_preview, History, HistoryRow,
    HISTORY_LIMIT,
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
    let mut engine = lock(engine);
    let must_fix = decision == "must_fix";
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
    for other in &opts.repos {
        if !ready.bases.iter().any(|(r, _)| duolo_core::paths::same_folder(r, other)) {
            if let Some(base) = default_of(other) {
                ready.bases.push((other.clone(), base));
            }
        }
    }
    if let Some(repo) = repo {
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
        None => lock(engine).send_comments(task, &comments),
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
            lock(engine).limit_reset(kind, &target.account_id());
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

pub fn execute_from(engine: &Mutex<Engine>, origin: Option<&str>, command: Command) -> CommandResult {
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
        Command::StartReview { task } => lock(engine).start_review(task).map(|()| None),
        Command::SwitchWriter { task, agent } => {
            // 和新建任务一样：没人在电脑前点开，直接启动接手的 Agent。
            switch_writer(engine, task, AgentKind(agent), "").and_then(|key| start_agent(engine, key)).map(|()| None)
        }
        Command::ResumeSession { task } => lock(engine).resume_earlier_session(task).map(|_| None),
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

/// [`Engine::start_agent`], with its program found before the lock is taken: looking through the PATH takes 100 ms and
/// more on some Windows computers.
pub fn start_agent(engine: &Mutex<Engine>, key: AgentKey) -> Result<()> {
    find_programs(engine, key, false);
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
        find_programs(engine, key, false);
        lock(engine).resume_marked(key)
    });
    started.collect()
}

/// Finds the program of the task's writer before the lock is taken to start it again, maybe another way (chat or
/// terminal).
pub fn find_writer(engine: &Mutex<Engine>, task: TaskId) {
    // Bound first: the lock is let go here.
    let key = lock(engine).writer_key(task);
    if let Ok(key) = key {
        find_programs(engine, key, true);
    }
}

fn find_programs(engine: &Mutex<Engine>, key: AgentKey, either: bool) {
    let programs = lock(engine).programs_of(key, either);
    programs.iter().for_each(duolo_core::process::find_before_start);
}

/// 手机上建的任务没人在电脑前点开，直接启动 Agent（已经在运行的不动）。
pub(crate) fn start_unattended(engine: &Mutex<Engine>, id: TaskId) -> Result<()> {
    let keys = lock(engine).unattended(id)?;
    keys.iter().for_each(|&key| find_programs(engine, key, false));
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
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "first"]);
    }

    /// Typing and the window wait for the engine's lock: git and the look for the agent's program go on without it.
    #[test]
    fn making_and_starting_a_task_runs_nothing_slow_under_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agent = home.join("agents/idle");
        std::fs::create_dir_all(&agent).unwrap();
        // Found through the PATH, by its name.
        let manifest = "schema = 1\nid = \"idle\"\nname = \"Idle\"\ncommand = \"cat\"\n[start]\nprompt = \"paste\"\n";
        std::fs::write(agent.join("agent.toml"), manifest).unwrap();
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
        std::fs::write(&script, format!("#!/bin/sh\necho started >> '{}'\nexec cat\n", starts.display())).unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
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
            git(dir.path(), &["init", "-q", "--bare", &upstream.to_string_lossy()]);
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
        git(dir.path(), &["init", "-q", "--bare", &upstream.to_string_lossy()]);
        git(&web, &["remote", "add", "origin", &upstream.to_string_lossy()]);
        git(&web, &["push", "-q", "origin", "HEAD:release"]);
        git(&web, &["fetch", "-q", "origin"]);
        engine.set_repo_base(&project, &api, Some("release")).unwrap();
        engine.set_repo_base(&project, &web, Some("origin/release")).unwrap();
        engine.set_repo_base(&project, &docs, Some("gone")).unwrap();
        let outside = dir.path().join("outside");
        git(dir.path(), &["init", "-q", &outside.to_string_lossy()]);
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
        git(dir.path(), &["init", "-q", "--bare", &upstream.to_string_lossy()]);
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
