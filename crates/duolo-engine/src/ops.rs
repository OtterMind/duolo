//! 要花好几秒的操作：建 worktree、关任务。界面和后台循环共用一个加锁的 [`Engine`]，
//! 拿着锁做这些事，所有任务的按键和画面都会跟着卡住，所以分成几步，只在改状态时拿锁。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::Result;
use duolo_core::{
    tf, AgentKey, AgentKind, AutomationId, Command, CommandResult, Decision, HandoffMode, HandoffSeen, Image,
    ProjectId, TaskId, UserError,
};

use crate::engine::{Closed, Engine, NewTask, TaskOptions};

// 看改动、合并、提 PR：同样不拿着锁做，见 `changes.rs`。
pub use crate::changes::{
    merge_task, pr_target, pull_request, set_base, task_branches, task_changes, task_diff_text, task_file_diff,
    MergeResult,
};

fn lock(engine: &Mutex<Engine>) -> MutexGuard<'_, Engine> {
    engine.lock().unwrap_or_else(|p| p.into_inner())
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
    match takes_over {
        Some(kind) => {
            switch_writer(engine, task, kind, &text)?;
        }
        // The hooks run without the lock: what to send is worked out again before it goes, and a round, item or
        // writer that changed meanwhile stops it (rule 5).
        None => {
            send_checked(engine, origin, key, &text, &[], |engine| match engine.findings_message(task, round, items) {
                Ok(now) if now == text && engine.turn(key) == seen_turn => Ok(()),
                Ok(_) => Err(UserError::ReviewChanged.into()),
                Err(err) => Err(err),
            })?
        }
    }
    lock(engine).mark_findings_sent(task, round, &sent)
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

/// Checks what creating the task checks ([`Engine::check_task`]), with the branch it will have; then a remote branch
/// picked as the base (`origin/topic`) is fetched, and the local branch tracking it (made now, or moved forward when
/// behind) becomes the base (`duolo_git::track_remote_branch`). Checked first: a task that can't be made leaves the
/// user's branches as they were. Fetching takes seconds: without the engine's lock.
fn local_base(engine: &Mutex<Engine>, project: &ProjectId, opts: &TaskOptions) -> Result<TaskOptions> {
    let repo = lock(engine).check_task(project, opts)?;
    let Some(base) = opts.base.as_deref().map(str::trim).filter(|b| !b.is_empty() && !b.starts_with('-')) else {
        return Ok(opts.clone());
    };
    let Some(repo) = repo.filter(|r| duolo_git::has_commits(r)) else { return Ok(opts.clone()) };
    // The local branch that will track the base is made only when the task's branch can be made next to it, as git
    // sees it (`topic` keeps `topic/fix` from being made, `main` keeps `MAIN` where file names ignore case). A name the
    // user chose is theirs to change; a clash with the names Duolo gives (a remote's `duolo`) would keep every later
    // task from being named, so then none is made and the task starts from the base itself, as when git can't make it.
    let local = duolo_git::tracking_name(&repo, base).filter(|local| !duolo_git::branch_exists(&repo, local));
    if let Some(local) = local {
        let chosen = opts.branch.as_deref().map(str::trim).filter(|b| !b.is_empty());
        let named = format!("{}0", crate::engine::AUTO_BRANCH_PREFIX);
        if !duolo_git::branches_can_be_made(&repo, &[&local, chosen.unwrap_or(&named)]) {
            return match chosen {
                Some(name) => Err(UserError::BranchBesideBase { name: name.into(), base: local }.into()),
                None => Ok(opts.clone()),
            };
        }
    }
    match duolo_git::track_remote_branch(&repo, base)? {
        Some(local) => Ok(TaskOptions { base: Some(local), ..opts.clone() }),
        None => Ok(opts.clone()),
    }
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
    let ready = match local_base(engine, project, &hooked) {
        Err(err) if hooked.branch != opts.branch && branch_refused(&err) => local_base(engine, project, &own(&hooked))?,
        other => other?,
    };
    // Bound first: a guard in the `match` head would live through the arms, which lock again.
    let prepared = lock(engine).prepare_task(project, &prompt, &ready);
    let new = match prepared {
        Err(err) if ready.branch != opts.branch && branch_refused(&err) => {
            lock(engine).prepare_task(project, &prompt, &own(&ready))?
        }
        other => other?,
    };
    make(engine, new)
}

/// Takes away the worktree and branch just made for a task that couldn't be added, unless something else wrote to them
/// meanwhile (a checkout hook): then they are kept, and where they are is logged. A fork's changes are a copy of its
/// source's, still there, so its worktree goes with them.
fn take_back(repo: &std::path::Path, worktree: &std::path::Path, branch: &str, fork: bool) {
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
    let made = new.check_out().and_then(|()| {
        let checked_out = (!new.task.in_place)
            .then(|| (new.repo.clone(), new.task.worktree.clone(), new.task.branch.clone(), new.like.is_some()));
        let added = lock(engine).finish_task(new);
        if let (Err(_), Some((repo, worktree, branch, fork))) = (&added, checked_out) {
            take_back(&repo, &worktree, &branch, fork);
        }
        added
    });
    if made.is_err() {
        // A fork's request, written for its agent.
        lock(engine).forget_handoffs(id);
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
            let key = engine.switch_writer_at(task, kind, snapshot, request)?;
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
    let Some(worktree) = lock(engine).prepare_switch(id, &kind)? else { return lock(engine).writer_key(id) };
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
    let turn = agent_turn(key);
    let _in_order = turn.lock().unwrap_or_else(|p| p.into_inner());
    let hooks = lock(engine).prompt_hooks();
    let transform = crate::hooks::transform(hooks.as_deref(), key, text);
    lock(engine).send_transformed(key, text, transform, |engine, sent| engine.submit(key, sent))
}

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
    send_message_from(engine, None, task, text, &[])
}

/// [`send_message`] with images (files under `attachments/`, see [`crate::save_image`]); the text may be empty.
/// Deletes the file of an image taken out of a message before it was sent (see `attachments::discard`).
pub fn discard_image(engine: &Mutex<Engine>, id: &str) {
    let (paths, in_use) = {
        let engine = lock(engine);
        (engine.paths().clone(), engine.images_in_use())
    };
    crate::attachments::discard(&paths, id, &in_use);
}

/// Deletes images nothing has any more (see `attachments::sweep`); reads every event log, so not under the lock.
pub fn sweep_attachments(engine: &Mutex<Engine>) -> usize {
    let (paths, in_use) = {
        let engine = lock(engine);
        (engine.paths().clone(), engine.images_in_use())
    };
    crate::attachments::sweep(&paths, &in_use, crate::attachments::UNUSED_FOR)
}

pub fn send_message_with_images(engine: &Mutex<Engine>, task: TaskId, text: &str, images: &[Image]) -> Result<()> {
    send_message_from(engine, None, task, text, images)
}

/// [`send_message`] for a command with this `origin`; a plugin's own messages skip the hooks.
fn send_message_from(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    task: TaskId,
    text: &str,
    images: &[Image],
) -> Result<()> {
    if text.trim().is_empty() && images.is_empty() {
        return Ok(());
    }
    let key = lock(engine).writer_key(task)?;
    send_checked(engine, origin, key, text, images, |_| Ok(()))
}

/// [`send_message_from`] that checks `still` again under the lock, after the hooks, before it delivers.
fn send_checked(
    engine: &Mutex<Engine>,
    origin: Option<&str>,
    key: AgentKey,
    text: &str,
    images: &[Image],
    still: impl Fn(&Engine) -> Result<()>,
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
    still(&engine)?;
    engine.send_transformed(key, text, transform, |engine, sent| engine.send_message_with(task, text, sent, images))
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

pub fn execute_from(engine: &Mutex<Engine>, origin: Option<&str>, command: Command) -> CommandResult {
    let result = match command {
        Command::CreateTask { project, prompt, repo, base, branch, writer, reviewer, images, account } => {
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
            account.and_then(|account| {
                let opts = TaskOptions {
                    repo: repo.map(PathBuf::from),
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
                };
                // Before the task is made: one without the images it was asked with is not what the user sent.
                let images = lock(engine).image_files(&opts.images).map(|_| ());
                images.and_then(|()| create_task(engine, &ProjectId(project), &prompt, &opts)).and_then(|id| {
                    match start_unattended(engine, id) {
                        Ok(()) => Ok(Some(id)),
                        Err(err) => Err(Started { task: id, err }.into()),
                    }
                })
            })
        }
        Command::SendMessage { task, text, images } => {
            send_message_from(engine, origin, task, &text, &images).map(|()| None)
        }
        Command::Answer { task, option, prompt } => lock(engine).answer(task, option, prompt).map(|()| None),
        Command::PressKeys { task, keys, screen } => lock(engine).press_keys(task, &keys, &screen).map(|()| None),
        Command::Interrupt { task } => lock(engine).interrupt(task).map(|()| None),
        Command::StartReview { task } => lock(engine).start_review(task).map(|()| None),
        Command::SwitchWriter { task, agent } => {
            // 和新建任务一样：没人在电脑前点开，直接启动接手的 Agent。
            switch_writer(engine, task, AgentKind(agent), "")
                .and_then(|key| lock(engine).start_agent(key))
                .map(|()| None)
        }
        Command::ResumeSession { task } => lock(engine).resume_earlier_session(task).map(|_| None),
        Command::SetTaskAccount { task, account, restart } => {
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
            lock(engine).restart_agent(task).map(|()| None)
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
        Ok(task) => CommandResult { ok: true, task, error: None },
        Err(err) => {
            let code = err.chain().find_map(|e| e.downcast_ref::<UserError>()).map_or("internal", UserError::code);
            let task = err.downcast_ref::<Started>().map(|s| s.task);
            CommandResult { ok: false, task, error: Some(code.to_string()) }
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
    CommandResult { ok: error.is_none(), task: Some(task), error }
}

/// 手机上建的任务没人在电脑前点开，直接启动 Agent（已经在运行的不动）。
fn start_unattended(engine: &Mutex<Engine>, id: TaskId) -> Result<()> {
    let mut engine = lock(engine);
    let key = engine.writer_key(id)?;
    if !engine.agent_status(key).is_live() {
        engine.start_agent(key)?;
    }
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
