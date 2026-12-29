//! 任务页的"改动"：看改了哪些文件和 diff、按行留言交回给写代码的 Agent、合并进基准分支、提 PR。
//!
//! git 要好几秒（大仓库、推送、`gh` 联网），都不拿着引擎的锁做：先拿锁读出任务的 worktree 和基准分支，再放开锁干活。

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use duolo_core::{TaskId, UserError};
use duolo_git::{Changes, FileDiff, MergeCheck, Merged, PrTarget, PullRequest, PullRequestDraft};

use crate::engine::Engine;
use crate::hosted::Target;

#[track_caller]
fn lock(engine: &Mutex<Engine>) -> crate::held::Held<'_> {
    crate::held::lock(engine)
}

/// The task's working directory (works for both git worktrees and in-place folder tasks).
fn task_worktree(engine: &Mutex<Engine>, id: TaskId) -> Result<PathBuf> {
    let engine = lock(engine);
    engine.check_open(id)?;
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    Ok(task.worktree.clone())
}

/// The task's worktree and base branch; fails while the task is closing.
fn task_place(engine: &Mutex<Engine>, id: TaskId) -> Result<(PathBuf, String)> {
    let engine = lock(engine);
    engine.check_open(id)?;
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    // 直接在项目文件夹里运行的任务没有分支，看改动、合并、提 PR 都做不了。
    if task.in_place {
        return Err(UserError::NeedsGit.into());
    }
    Ok((task.worktree.clone(), task.base.clone()))
}

/// Fails for a task that works right on a branch with no other to go into (`Task::base_is_commit`): a pull request
/// would push its commits straight to the remote's default branch.
fn check_merge_target(engine: &Mutex<Engine>, id: TaskId) -> Result<()> {
    match lock(engine).state().task(id).filter(|t| t.base_is_commit()) {
        Some(task) => Err(UserError::NoMergeTarget { name: task.branch.clone() }.into()),
        None => Ok(()),
    }
}

/// The local branches the task can be based on: its repository's, other than its own.
pub fn task_branches(engine: &Mutex<Engine>, id: TaskId) -> Result<Vec<String>> {
    let (worktree, _) = task_place(engine, id)?;
    let own = lock(engine).state().task(id).map(|t| t.branch.clone());
    let mut branches = duolo_git::branches(&worktree)?;
    branches.retain(|b| Some(b) != own.as_ref());
    Ok(branches)
}

/// Bases the task on another local branch of its repository (see [`Engine::set_base`]).
pub fn set_base(engine: &Mutex<Engine>, id: TaskId, base: &str) -> Result<()> {
    let base = base.trim();
    let (worktree, _) = task_place(engine, id)?;
    if !duolo_git::branch_exists(&worktree, base) {
        return Err(UserError::BaseNotUsable { name: base.into() }.into());
    }
    lock(engine).set_base(id, base)
}

/// Marks the `from` of a multi-repo task's changes: what follows is each checkout's name, `from` and `to`, for
/// [`task_file_diff`] to find the file's repository by its path. The UI hands it back as it got it.
const MULTI: &str = "multi:";

/// A task's checkouts as the changes view needs them: folder name (None for a task of one repository), worktree, base.
fn task_checkouts(engine: &Mutex<Engine>, id: TaskId) -> Result<Vec<(Option<String>, PathBuf, String)>> {
    let engine = lock(engine);
    engine.check_open(id)?;
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    if task.in_place {
        return Err(UserError::NeedsGit.into());
    }
    if !task.spans_repos() {
        return Ok(vec![(None, task.worktree.clone(), task.base.clone())]);
    }
    let checkouts = task.checkouts();
    Ok(checkouts.iter().map(|c| (c.name.map(str::to_string), c.worktree.to_path_buf(), c.base.to_string())).collect())
}

/// The merged reviews whose base this process fetched or is fetching: the review's URL and the task's base, which the
/// user can change.
static MERGED: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Mutex::default);

/// When a merged review's base is fetched: the host may not answer, may have the merge a little later than it says
/// so, and two fetches of one branch at once get in each other's way.
const FETCH_WAITS: [Duration; 3] = [Duration::ZERO, Duration::from_secs(10), Duration::from_secs(60)];

/// `review` of the task was merged on the code host: fetches its base in the background, so that the task's changes no
/// longer count what went in (a fetch makes them count again, see `diffs`). Once per review, however often it is
/// looked at; when the last try failed, again at the next look.
pub fn merged(engine: &Mutex<Engine>, task: TaskId, review: &Target) {
    let Some((worktree, base)) = checkout(engine, task, &review.repo) else { return };
    let key = (review.url.clone(), base);
    if !lock_merged().insert(key.clone()) {
        return;
    }
    let (into, head) = (review.base.clone(), review.head.clone());
    std::thread::spawn(move || {
        if let Err(err) = fetch_merged(&worktree, &key.1, &into, &head, &FETCH_WAITS) {
            eprintln!("fetching {} after {} was merged: {err:#}", key.1, key.0);
            lock_merged().remove(&key);
        }
    });
}

/// [`merged`] for a command that ends right after: one try, waited for briefly. One that fails is no error of the
/// merge, and the app tries again when it sees the review.
pub fn merged_now(engine: &Mutex<Engine>, task: TaskId, review: &Target) {
    if let Some((worktree, base)) = checkout(engine, task, &review.repo) {
        if let Ok(Some(merged)) = duolo_git::MergedBase::find(&worktree, &base, &review.base, &review.head) {
            let _ = merged.fetch(Duration::from_secs(10));
        }
    }
}

fn lock_merged() -> MutexGuard<'static, HashSet<(String, String)>> {
    MERGED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The worktree and base of the task's repository `repo` (empty for a task of one).
fn checkout(engine: &Mutex<Engine>, task: TaskId, repo: &str) -> Option<(PathBuf, String)> {
    let engine = lock(engine);
    let checkouts = engine.state().task(task).filter(|t| !t.in_place)?.checkouts();
    let found = checkouts.iter().find(|c| c.name.unwrap_or_default() == repo)?;
    Some((found.worktree.to_path_buf(), found.base.to_string()))
}

/// Tries after each of `waits` until the base has the review's commits, which it never gets when they were squashed
/// or rebased. An error is the last try's.
fn fetch_merged(worktree: &Path, base: &str, into: &str, head: &str, waits: &[Duration]) -> Result<()> {
    let Some(merged) = duolo_git::MergedBase::find(worktree, base, into, head)? else { return Ok(()) };
    let mut last = Ok(false);
    for wait in waits {
        std::thread::sleep(*wait);
        last = merged.fetch(duolo_git::FETCH_TIMEOUT);
        if matches!(last, Ok(true)) {
            break;
        }
    }
    last.map(drop)
}

/// One repository's pull request for a task, as [`task_pull_requests`] finds it.
#[derive(Debug, Clone)]
pub struct RepoPr {
    /// The repository's folder in the task's (its name); empty for a single-repository task.
    pub name: String,
    pub branch: String,
    pub pr: Option<duolo_git::Review>,
    /// Asking the code host failed: why.
    pub error: Option<String>,
    /// There is nothing to ask: no remote, or one on a host Duolo only pushes to.
    pub unhosted: bool,
}

/// Each of the task's repositories with its branch's pull request, the main one first. One lookup per repository,
/// all at once, without the engine's lock. The desktop refreshes visible open reviews with backoff.
pub fn task_pull_requests(engine: &Mutex<Engine>, id: TaskId) -> Result<Vec<RepoPr>> {
    let checkouts: Vec<(String, PathBuf, String)> = {
        let engine = lock(engine);
        let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
        if task.in_place {
            return Err(UserError::NeedsGit.into());
        }
        task.checkouts()
            .iter()
            .map(|c| (c.name.unwrap_or_default().to_string(), c.worktree.to_path_buf(), c.branch.to_string()))
            .collect()
    };
    let asked: Vec<_> = checkouts
        .into_iter()
        .map(|(name, worktree, branch)| {
            let asking = branch.clone();
            let thread = std::thread::spawn(move || duolo_git::review_for_branch(&worktree, &asking));
            (name, branch, thread)
        })
        .collect();
    Ok(asked
        .into_iter()
        .map(|(name, branch, thread)| {
            let (pr, error, unhosted) = match thread.join() {
                Ok(Ok(pr)) => (pr, None, false),
                Ok(Err(err)) => {
                    let unhosted = matches!(
                        err.downcast_ref::<UserError>(),
                        Some(UserError::NoRemote | UserError::NoCodeHost { .. })
                    );
                    (None, Some(duolo_core::error::describe(&err)), unhosted)
                }
                Err(_) => (None, Some(String::new()), false),
            };
            RepoPr { name, branch, pr, error, unhosted }
        })
        .collect())
}

/// The files the task changed, uncommitted changes and new files included. A multi-repo task's are its checkouts'
/// together, each file's path
/// starting with its repository's folder name (`api/src/main.rs`): the path from the folder its agents run in.
pub fn task_changes(engine: &Mutex<Engine>, id: TaskId) -> Result<Changes> {
    let checkouts = task_checkouts(engine, id)?;
    if let [(None, worktree, base)] = checkouts.as_slice() {
        return duolo_git::changed_files(worktree, base);
    }
    // Each repository at once: the wait is the slowest one's.
    let parts: Vec<Result<Changes>> = std::thread::scope(|scope| {
        let handles: Vec<_> = checkouts
            .iter()
            .map(|(_, worktree, base)| scope.spawn(move || duolo_git::changed_files(worktree, base)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("listing changes panicked"))))
            .collect()
    });
    let mut all =
        Changes { from: String::new(), to: String::new(), files: Vec::new(), more: 0, uncommitted: false, commits: 0 };
    let mut places = Vec::new();
    for ((name, _, _), part) in checkouts.iter().zip(parts) {
        let part = part?;
        let name = name.clone().unwrap_or_default();
        for mut file in part.files {
            file.path = format!("{name}/{}", file.path);
            file.old_path = file.old_path.map(|old| format!("{name}/{old}"));
            all.files.push(file);
        }
        all.more += part.more;
        all.uncommitted |= part.uncommitted;
        all.commits += part.commits;
        places.push((name, part.from, part.to));
    }
    all.from = format!("{MULTI}{}", serde_json::to_string(&places)?);
    all.to = MULTI.to_string();
    Ok(all)
}

/// One entry in a task's workspace file tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFileEntry {
    /// Forward-slash relative path from the task's worktree root.
    pub path: String,
    pub dir: bool,
}

/// Listing of files and directories inside a task's worktree.
#[derive(Debug, Clone)]
pub struct TaskFiles {
    pub entries: Vec<TaskFileEntry>,
    pub truncated: bool,
}

const SKIP_DIRS: &[&str] =
    &[".git", "node_modules", "target", ".next", "dist", "build", ".turbo", ".cache", "__pycache__", ".venv", "venv"];
const MAX_TASK_FILES: usize = 4000;

/// Lists files and directories in a task's working directory (skipping heavy build/VCS folders).
pub fn task_files(engine: &Mutex<Engine>, id: TaskId) -> Result<TaskFiles> {
    let worktree = task_worktree(engine, id)?;
    list_worktree_files(&worktree)
}

fn list_worktree_files(root: &std::path::Path) -> Result<TaskFiles> {
    // Moved or deleted outside Duolo, or on a drive that isn't connected: said as such.
    duolo_core::paths::check_run_dir(root)?;
    list_worktree_files_with_limit(root, MAX_TASK_FILES)
}

fn list_worktree_files_with_limit(root: &std::path::Path, max_files: usize) -> Result<TaskFiles> {
    let mut entries = Vec::new();
    let mut truncated = false;
    // Traverse breadth-first so root and shallow directories are never starved by deep subtrees.
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::from([(root.to_path_buf(), String::new())]);
    while let Some((dir, prefix)) = queue.pop_front() {
        let read_dir = if prefix.is_empty() {
            std::fs::read_dir(&dir)?
        } else {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            rd
        };
        let mut children: Vec<(String, PathBuf, bool)> = Vec::new();
        for item in read_dir.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let Ok(ft) = item.file_type() else { continue };
            // Never follow symlinked directories to avoid cycles or escaping the worktree.
            if ft.is_symlink() {
                continue;
            }
            let is_dir = ft.is_dir();
            // In a worktree `.git` is a file, which git finds the repository by: not one to rename or delete either.
            if name == ".git" || is_dir && SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            children.push((name, item.path(), is_dir));
        }
        // Directories first, then files, case-insensitively.
        children.sort_by(|a, b| {
            b.2.cmp(&a.2).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())).then_with(|| a.0.cmp(&b.0))
        });
        for (name, path, is_dir) in children {
            if entries.len() >= max_files {
                truncated = true;
                break;
            }
            let rel = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
            entries.push(TaskFileEntry { path: rel.clone(), dir: is_dir });
            if is_dir {
                queue.push_back((path, rel));
            }
        }
        if truncated {
            break;
        }
    }
    Ok(TaskFiles { entries, truncated })
}

/// 一个文件的 diff，`from` / `to` 是 [`task_changes`] 给的。
pub fn task_file_diff(
    engine: &Mutex<Engine>,
    id: TaskId,
    from: &str,
    to: &str,
    path: &str,
    old_path: Option<&str>,
) -> Result<FileDiff> {
    if let Some(places) = from.strip_prefix(MULTI) {
        // A multi-repo task's file: in the repository its path starts with, from that repository's commits.
        let places: Vec<(String, String, String)> = serde_json::from_str(places)?;
        let checkouts = task_checkouts(engine, id)?;
        let (name, rest) = path.split_once('/').ok_or(UserError::TaskNotFound)?;
        let (_, from, to) = places.iter().find(|(n, _, _)| n == name).ok_or(UserError::TaskNotFound)?;
        let (_, worktree, _) =
            checkouts.iter().find(|(n, _, _)| n.as_deref() == Some(name)).ok_or(UserError::TaskNotFound)?;
        let old = old_path.and_then(|old| old.strip_prefix(&format!("{name}/")).map(str::to_string));
        return duolo_git::file_diff(worktree, from, to, rest, old.as_deref());
    }
    let (worktree, _) = task_place(engine, id)?;
    duolo_git::file_diff(&worktree, from, to, path, old_path)
}

/// 任务相对基准分支的完整 diff（命令行用）。
pub fn task_diff_text(engine: &Mutex<Engine>, id: TaskId) -> Result<String> {
    let checkouts = task_checkouts(engine, id)?;
    if let [(None, worktree, base)] = checkouts.as_slice() {
        return duolo_git::diff_text(worktree, base);
    }
    // A multi-repo task's: each repository's under a heading with its folder name.
    let mut text = String::new();
    for (name, worktree, base) in &checkouts {
        let part = duolo_git::diff_text(worktree, base)?;
        if !part.trim().is_empty() {
            text.push_str(&format!("### {}\n{part}", name.as_deref().unwrap_or_default()));
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
    }
    Ok(text)
}

/// The commit message when none is given: the task's title, in full where it was cut from the request.
pub fn default_commit_message(engine: &Mutex<Engine>, id: TaskId) -> Result<String> {
    let engine = lock(engine);
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    Ok(if task.title.trim().is_empty() {
        format!("Duolo task #{}", id.0)
    } else {
        duolo_core::text::full_title(&task.title, &task.prompt)
    })
}

/// 合并的结果，加上有没有先提交没提交的改动。
#[derive(Debug, Clone)]
pub struct MergeResult {
    pub merged: Merged,
    pub committed: bool,
    /// The remote the task's branch and the merge were pushed to, when asked to push.
    pub pushed: Option<String>,
}

/// Commits uncommitted changes with `message`, then merges the task's branch into its base (see
/// [`duolo_git::merge_into_base`]). When it can't fast-forward, creates a merge commit only with `merge_commit`.
/// `confirmed` is the base the user saw when confirming the merge: when the task's base has changed since (from
/// another window), nothing is merged and the user is asked again.
/// `into` is a local branch the user picked to merge into instead of the base, this once (the task's base stays);
/// it is checked before anything is committed.
/// `push` then pushes the task's branch and the merge (see [`duolo_git::push_merged`]). The remote is checked first
/// (see [`duolo_git::push_check`]), so a refused push stops everything before anything changes. Asks the network:
/// never under the lock.
pub fn merge_task(
    engine: &Mutex<Engine>,
    id: TaskId,
    message: &str,
    merge_commit: bool,
    confirmed: Option<&str>,
    into: Option<&str>,
    push: bool,
) -> Result<MergeResult> {
    let checkouts = task_checkouts(engine, id)?;
    let into = into.map(str::trim).filter(|b| !b.is_empty());
    if into.is_none() {
        check_merge_target(engine, id)?;
    }
    if let [(None, worktree, base)] = checkouts.as_slice() {
        let target = match into {
            Some(into) => {
                if !duolo_git::branch_exists(worktree, into) {
                    return Err(UserError::MergeBaseMissing { base: into.to_string() }.into());
                }
                into.to_string()
            }
            None => {
                if confirmed.is_some_and(|confirmed| confirmed != base) {
                    return Err(UserError::BaseChanged { base: base.clone() }.into());
                }
                base.clone()
            }
        };
        let remote = if push { Some(duolo_git::push_check(worktree, &target)?) } else { None };
        let committed = duolo_git::commit_changes(worktree, message)?;
        let merged = duolo_git::merge_into_base(worktree, &target, merge_commit)?;
        if let Some(remote) = &remote {
            duolo_git::push_merged(worktree, &target, remote)?;
        }
        return Ok(MergeResult { merged, committed, pushed: remote });
    }
    // A multi-repo task merges each repository into its own base: another branch isn't offered for it.
    if into.is_some() {
        anyhow::bail!("a task of several repositories merges each into its own base");
    }
    let (_, _, base) = &checkouts[0];
    if confirmed.is_some_and(|confirmed| confirmed != base) {
        return Err(UserError::BaseChanged { base: base.clone() }.into());
    }
    // Pushed: every repository with something to merge, and one merged before whose push never went (a merge that
    // stopped partway). Each remote is checked before anything changes, so a refused push stops everything, as for
    // one repository.
    let mut pushes = Vec::new();
    if push {
        for (name, worktree, base) in &checkouts {
            let check = duolo_git::merge_check(worktree, base)?;
            if check.ahead || check.uncommitted || duolo_git::merge_unpushed(worktree, base)? {
                pushes.push(Push { name, worktree, base, remote: duolo_git::push_check(worktree, base)? });
            }
        }
    }
    // Every repository's changes are committed (on the task's branch, nothing lost), then every merge is checked,
    // and only when all can go is any made. A repository with nothing to merge is left as it is.
    let mut committed = false;
    for (_, worktree, _) in &checkouts {
        committed |= duolo_git::commit_changes(worktree, message)?;
    }
    let mut ready = Vec::new();
    for (name, worktree, base) in &checkouts {
        match duolo_git::check_merge(worktree, base, merge_commit) {
            Ok(()) => ready.push((name, worktree, base)),
            Err(err) if matches!(err.downcast_ref(), Some(UserError::NothingToMerge { .. })) => {}
            Err(err) => return Err(err),
        }
    }
    // Something can still change between the check and the merge (a base moved): the merges made by then stay, and
    // the user is told which went and which didn't, to merge again once it is fixed.
    let mut first = None;
    let mut done: Vec<String> = Vec::new();
    let mut failed: Vec<&PathBuf> = Vec::new();
    for (name, worktree, base) in &ready {
        match duolo_git::merge_into_base(worktree, base, merge_commit) {
            Ok(merged) => {
                first.get_or_insert(merged);
                done.push(repo_name(name, worktree));
            }
            Err(err) if done.is_empty() => return Err(err),
            Err(err) => {
                // Those merged go up now; any whose push fails goes with the next merge (see `merge_unpushed`).
                failed.extend(ready.iter().skip_while(|(_, w, _)| w != worktree).map(|(_, w, _)| *w));
                pushes.retain(|p| !failed.contains(&p.worktree));
                let _ = push_each(&pushes);
                let detail = err.downcast_ref::<UserError>().map_or_else(|| format!("{err:#}"), UserError::localized);
                // The message goes on after it: its own full stop left out.
                let detail = detail.trim_end().trim_end_matches(['.', '。', '．']).to_string();
                let repo = repo_name(name, worktree);
                return Err(UserError::MergedPartly { merged: done.join(", "), repo, detail }.into());
            }
        }
    }
    let merged = first.ok_or_else(|| UserError::NothingToMerge { base: checkouts[0].2.clone() })?;
    let pushed = push_each(&pushes)?;
    Ok(MergeResult { merged, committed, pushed })
}

/// One repository of a multi-repo task to push after merging: its remote, checked ([`duolo_git::push_check`]).
struct Push<'a> {
    name: &'a Option<String>,
    worktree: &'a PathBuf,
    base: &'a String,
    remote: String,
}

/// Pushes each repository's task branch and merge, all of them even when one fails; then says which failed (the
/// first, named) or the remotes they went to.
fn push_each(pushes: &[Push]) -> Result<Option<String>> {
    let mut failed = None;
    for p in pushes {
        if let Err(err) = duolo_git::push_merged(p.worktree, p.base, &p.remote) {
            failed.get_or_insert(match err.downcast::<UserError>() {
                Ok(UserError::MergedNotPushed { base, remote, detail }) => {
                    let base = format!("{base} ({})", repo_name(p.name, p.worktree));
                    UserError::MergedNotPushed { base, remote, detail }.into()
                }
                Ok(other) => other.into(),
                Err(err) => err,
            });
        }
    }
    if let Some(err) = failed {
        return Err(err);
    }
    let mut remotes: Vec<&str> = pushes.iter().map(|p| p.remote.as_str()).collect();
    remotes.sort_unstable();
    remotes.dedup();
    Ok((!remotes.is_empty()).then(|| remotes.join(", ")))
}

/// A repository of a task as the user knows it: its name in the task's folder, else its folder's.
fn repo_name(name: &Option<String>, worktree: &std::path::Path) -> String {
    name.clone().unwrap_or_else(|| worktree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

/// Pushes a merge made earlier whose push failed: the task's branch, then `into` (the task's base when None). Checks
/// the remote first, as [`merge_task`] does. Returns the remote. Asks the network: never under the lock.
/// A multi-repo task pushes every repository merged whose push hasn't gone ([`duolo_git::merge_unpushed`]), each to
/// its own base.
pub fn push_merge(engine: &Mutex<Engine>, id: TaskId, into: Option<&str>) -> Result<String> {
    let checkouts = task_checkouts(engine, id)?;
    if let [(None, worktree, base)] = checkouts.as_slice() {
        let target = into.map(str::trim).filter(|b| !b.is_empty()).unwrap_or(base);
        let remote = duolo_git::push_check(worktree, target)?;
        duolo_git::push_merged(worktree, target, &remote)?;
        return Ok(remote);
    }
    let mut pushes = Vec::new();
    for (name, worktree, base) in &checkouts {
        if duolo_git::merge_unpushed(worktree, base)? {
            pushes.push(Push { name, worktree, base, remote: duolo_git::push_check(worktree, base)? });
        }
    }
    Ok(push_each(&pushes)?.unwrap_or_default())
}

/// What merging the task into its base would do now (see [`duolo_git::merge_check`]), with the base it checked:
/// local git only, without the lock. A multi-repo task's repositories together: anything to merge or commit in any,
/// their conflicts (a companion's under its name), and a remote only when every one has one.
pub fn merge_check(engine: &Mutex<Engine>, id: TaskId) -> Result<(String, MergeCheck)> {
    check_merge_target(engine, id)?;
    let checkouts = task_checkouts(engine, id)?;
    let mut all = MergeCheck { ahead: false, uncommitted: false, conflicts: Vec::new(), has_remote: true };
    for (name, worktree, base) in &checkouts {
        let check = duolo_git::merge_check(worktree, base)?;
        all.ahead |= check.ahead;
        all.uncommitted |= check.uncommitted;
        all.has_remote &= check.has_remote;
        all.conflicts.extend(check.conflicts.into_iter().map(|file| match name {
            Some(name) => format!("{name}/{file}"),
            None => file,
        }));
    }
    Ok((checkouts[0].2.clone(), all))
}

/// PR 能合并到远程的哪些分支、默认哪个（要问远程，几秒）。
pub fn pr_target(engine: &Mutex<Engine>, id: TaskId) -> Result<PrTarget> {
    check_merge_target(engine, id)?;
    let (worktree, base) = task_place(engine, id)?;
    duolo_git::pr_target(&worktree, &base)
}

/// The pull request's title and body when no commit message was given: a task made from an issue has the issue's full
/// title and only links the issue (the request also holds words for the agent, not for the pull request); otherwise the
/// task's title, in full where the sidebar cut it from the request ([`duolo_core::text::full_title`]), and the request.
pub fn default_pr_text(engine: &Mutex<Engine>, id: TaskId) -> Result<(String, String)> {
    let engine = lock(engine);
    let task = engine.state().task(id).ok_or(UserError::TaskNotFound)?;
    Ok(match &task.issue {
        Some(issue) => (issue.title.clone(), format!("Fixes {}", issue.url)),
        None => (duolo_core::text::full_title(&task.title, &task.prompt), task.prompt.clone()),
    })
}

/// `body` as another repository's pull request has it: the task's issue is part of it, not closed by it. Only a closing
/// keyword right before the issue's link (`Fixes <link>`, as [`default_pr_text`] writes it, or `closes`, `resolved:`
/// ...) becomes "Part of"; the rest of what the user wrote stays as it is.
fn part_of_issue(body: &str, issue: Option<&str>) -> String {
    const CLOSING: [&str; 9] =
        ["close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved"];
    let Some(issue) = issue.filter(|i| !i.is_empty()) else { return body.to_string() };
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find(issue) {
        let before = &rest[..at];
        let head = before.trim_end();
        let word_at = head.char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
        let word = head[word_at..].trim_end_matches(':');
        if before.len() > head.len() && CLOSING.iter().any(|k| word.eq_ignore_ascii_case(k)) {
            out.push_str(&before[..word_at]);
            out.push_str("Part of ");
        } else {
            out.push_str(before);
        }
        out.push_str(issue);
        rest = &rest[at + issue.len()..];
    }
    out.push_str(rest);
    out
}

/// Commits what is uncommitted with `message`, pushes the task's branch and opens a pull request into the remote's
/// `base` through its host (None: [`pr_target`]'s). A task across repositories opens one in each that changed: all of them,
/// the main repository's first.
pub fn pull_request(
    engine: &Mutex<Engine>,
    id: TaskId,
    message: &str,
    title: &str,
    body: &str,
    base: Option<&str>,
    draft: bool,
) -> Result<Vec<PullRequest>> {
    check_merge_target(engine, id)?;
    let checkouts = task_checkouts(engine, id)?;
    if let [(None, worktree, task_base)] = checkouts.as_slice() {
        let base = match base {
            Some(base) => base.to_string(),
            None => duolo_git::pr_target(worktree, task_base)?.base,
        };
        duolo_git::commit_changes(worktree, message)?;
        let draft = PullRequestDraft { title: title.to_string(), body: body.to_string(), base, draft };
        return Ok(vec![duolo_git::create_pull_request(worktree, &draft)?]);
    }
    // A multi-repo task: a pull request in each repository that changed, all linking each other. The base chosen is
    // the main repository's (picked from its branches); the others go to their own default. Only one closes the
    // task's issue: the others are part of it.
    let issue = lock(engine).state().task(id).and_then(|t| t.issue.as_ref().map(|i| i.url.clone()));
    let mut opened: Vec<(&PathBuf, String, PullRequest)> = Vec::new();
    let mut failed = None;
    for (i, (name, worktree, task_base)) in checkouts.iter().enumerate() {
        // The first one opened closes the issue (the main repository's, unless it had nothing to bring).
        let own = if opened.is_empty() { body.to_string() } else { part_of_issue(body, issue.as_deref()) };
        let before: Vec<&str> = opened.iter().map(|(_, _, pr)| pr.url.as_str()).filter(|u| !u.is_empty()).collect();
        let open = || -> Result<Option<PullRequest>> {
            duolo_git::commit_changes(worktree, message)?;
            let changes = duolo_git::changed_files(worktree, task_base)?;
            if changes.files.is_empty() && changes.commits == 0 {
                return Ok(None);
            }
            let base = match base.filter(|_| i == 0) {
                Some(base) => base.to_string(),
                None => duolo_git::pr_target(worktree, task_base)?.base,
            };
            let draft = PullRequestDraft { title: title.to_string(), body: with_related(&own, &before), base, draft };
            match duolo_git::create_pull_request(worktree, &draft) {
                // Changed from its own base, but the remote's already has all of it: nothing to bring there.
                Err(err) if matches!(err.downcast_ref(), Some(UserError::PrNoCommits { .. })) => Ok(None),
                other => other.map(Some),
            }
        };
        match open() {
            Ok(Some(pr)) => opened.push((worktree, own, pr)),
            Ok(None) => {}
            Err(err) if opened.is_empty() => return Err(err),
            // The ones open stay open: linked below, and the user told which, to open the rest once it is fixed.
            Err(err) => {
                let repo = name.clone().unwrap_or_else(|| {
                    worktree.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                });
                failed = Some((repo, err));
                break;
            }
        }
    }
    if opened.is_empty() {
        return Err(UserError::NothingToMerge { base: checkouts[0].2.clone() }.into());
    }
    // The ones opened first couldn't name those after them: their descriptions now link all the others. One the
    // branch already had keeps its description unless it is still what Duolo wrote (opened by an earlier try that
    // stopped part way): it may be someone's own words. The pull requests are open either way, so a failure here
    // only leaves a link out.
    let urls: Vec<&str> = opened.iter().map(|(_, _, pr)| pr.url.as_str()).collect();
    for (i, (worktree, own, pr)) in opened.iter().enumerate() {
        // Only pushed: there is no description of Duolo's to link from.
        if pr.pushed_only.is_some() {
            continue;
        }
        let others: Vec<&str> =
            urls.iter().enumerate().filter(|&(j, url)| j != i && !url.is_empty()).map(|(_, url)| *url).collect();
        let wanted = with_related(own, &others);
        let rewrite = match pr.existed {
            false => i + 1 < opened.len(),
            true => duolo_git::pull_request_body(worktree, pr)
                .is_ok_and(|now| written_by_us(&now, own) && now.trim() != wanted.trim()),
        };
        if !rewrite {
            continue;
        }
        if let Err(err) = duolo_git::set_pull_request_body(worktree, pr, &wanted) {
            eprintln!("linking pull request {}: {err:#}", pr.url);
        }
    }
    if let Some((repo, err)) = failed {
        let detail = err.downcast_ref::<UserError>().map_or_else(|| format!("{err:#}"), UserError::localized);
        // The message goes on after it: its own full stop left out.
        let detail = detail.trim_end().trim_end_matches(['.', '。', '．']).to_string();
        return Err(UserError::PrOpenedPartly { opened: urls.join(", "), repo, detail }.into());
    }
    Ok(opened.into_iter().map(|(_, _, pr)| pr).collect())
}

/// Whether a pull request's description `now` is what Duolo wrote for it (`own`, perhaps with related pull requests
/// listed under it) rather than someone's own words.
fn written_by_us(now: &str, own: &str) -> bool {
    // Saved from GitHub's page, a description has `\r\n` line ends.
    let (now, own) = (now.replace("\r\n", "\n"), own.replace("\r\n", "\n"));
    let (now, own) = (now.trim(), own.trim());
    now == own || now.strip_prefix(own).is_some_and(|rest| rest.trim_start().starts_with("Related pull requests:"))
}

/// A pull request's description with the task's other pull requests listed under it.
fn with_related(own: &str, others: &[&str]) -> String {
    if others.is_empty() {
        return own.to_string();
    }
    let mut body = format!("{own}\n\nRelated pull requests:\n");
    for url in others {
        body.push_str(&format!("- {url}\n"));
    }
    body
}

/// diff 上的一条留言：哪个文件的哪几行，那几行的代码，说了什么。
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineComment {
    pub path: String,
    pub start: u32,
    pub end: u32,
    /// 留言在删掉的行上：行号是原来的文件里的。
    #[serde(default)]
    pub old: bool,
    #[serde(default)]
    pub code: String,
    pub body: String,
}

/// 把留言组成一条发给 Agent 的话（英文，见 docs/i18n.md 的"发给 Agent 的提示词"）。
pub fn comments_message(comments: &[LineComment]) -> String {
    let mut text = String::from(
        "I reviewed your changes and left comments on specific lines. Please address each one \
(line numbers are in the current version of the file unless noted):\n",
    );
    for (i, c) in comments.iter().enumerate() {
        let lines = if c.start == c.end { format!("line {}", c.start) } else { format!("lines {}-{}", c.start, c.end) };
        let old = if c.old { ", removed lines (numbers in the original version)" } else { "" };
        text.push_str(&format!("\n{}. {} ({lines}{old})\n", i + 1, c.path));
        let code = c.code.trim_end_matches('\n');
        if !code.trim().is_empty() {
            // 代码里有 ``` 时用更长的围栏。
            let fence = "`".repeat(3.max(longest_backticks(code) + 1));
            text.push_str(&format!("{fence}\n{code}\n{fence}\n"));
        }
        text.push_str(c.body.trim());
        text.push('\n');
    }
    text.trim_end().to_string()
}

fn longest_backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

impl Engine {
    /// 把 diff 上的留言发给任务写代码的 Agent：在运行时用 [`Engine::submit`]（它停在对话框上时先排队），
    /// 没在运行时接着上次的会话启动，准备好后再发。
    pub fn send_comments(&mut self, task: TaskId, comments: &[LineComment]) -> Result<()> {
        let comments: Vec<LineComment> = comments.iter().filter(|c| !c.body.trim().is_empty()).cloned().collect();
        if comments.is_empty() {
            return Ok(());
        }
        self.check_open(task)?;
        let text = comments_message(&comments);
        let key = self.writer_key(task)?;
        if self.is_running(key) {
            self.submit(key, &text)
        } else {
            self.start_agent(key)?;
            self.queue_message(key, text);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_issue_closing_line_becomes_part_of() {
        let url = "https://github.com/o/r/issues/5";
        let body = format!("Fixes a crash when exporting\n\nFixes {url}\nSee also {url}, closes: {url}");
        assert_eq!(
            super::part_of_issue(&body, Some(url)),
            format!("Fixes a crash when exporting\n\nPart of {url}\nSee also {url}, Part of {url}")
        );
        assert_eq!(super::part_of_issue("Fixes the build", None), "Fixes the build");
        assert_eq!(super::part_of_issue(&format!("修复\u{3000}{url}"), Some(url)), format!("修复\u{3000}{url}"));
    }

    use super::*;

    /// The sidebar's title is cut from a long request; the pull request has it in full, not ending in "…".
    #[test]
    fn a_pull_request_has_the_title_in_full() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let prompt = "In the api repository add subtract(a, b) to calc.py and test it";
        let id = engine.create_task(&project, prompt).unwrap();
        assert!(engine.state().task(id).unwrap().title.ends_with('…'));
        let engine = Mutex::new(engine);
        let (title, body) = default_pr_text(&engine, id).unwrap();
        assert_eq!(title, prompt);
        assert_eq!(body, prompt);
    }

    /// One that failed is tried again, and so is one whose merge the host doesn't have yet.
    #[test]
    fn a_merged_review_has_its_base_fetched_until_the_merge_is_there() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let task = engine.create_task(&project, "Fix the cart").unwrap();
        let repo = engine.state().project(&project).unwrap().root.clone();
        let git = |args: &[&str]| {
            let out = duolo_core::process::command("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let (worktree, base) = task_place(&Mutex::new(engine), task).unwrap();
        let host = dir.path().join("host.git").to_string_lossy().into_owned();
        git(&["remote", "add", "origin", &host]);
        git(&["update-ref", &format!("refs/remotes/origin/{base}"), &base]);
        git(&["branch", "-q", &format!("--set-upstream-to=origin/{base}"), &base]);
        let head = git(&["commit-tree", "-p", &base, "-m", "the task's", &format!("{base}^{{tree}}")]);
        let fetch = |waits: &[Duration]| fetch_merged(&worktree, &base, &base, &head, waits);
        // Whether git fetched since this was last asked.
        let fetched = || std::fs::remove_file(repo.join(".git/FETCH_HEAD")).is_ok();
        assert!(fetch(&[Duration::ZERO; 2]).is_err(), "the host isn't there");
        git(&["clone", "-q", "--bare", ".", &host]);
        fetched();
        fetch(&[Duration::ZERO]).unwrap();
        assert!(fetched(), "not merged there yet, or squashed");
        // The merge gets there between two tries.
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                git(&["push", "-q", &host, &format!("{head}:refs/heads/{base}")]);
            });
            fetch(&[Duration::ZERO, Duration::from_secs(3)]).unwrap();
        });
        assert_eq!(git(&["rev-parse", &format!("origin/{base}")]), head);
        fetched();
        fetch(&[Duration::ZERO; 3]).unwrap();
        assert!(!fetched(), "it has the merge: not asked again");
    }

    #[test]
    fn a_merged_review_is_fetched_for_once_per_base_with_nothing_slow_under_the_lock() {
        let (dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let task = engine.create_task(&project, "Fix the cart").unwrap();
        let base = engine.state().task(task).unwrap().base.clone();
        let engine = Mutex::new(engine);
        let url = format!("https://example.test/{}/pull/1", dir.path().display());
        let review = Target { repo: String::new(), number: 1, url, head: "abc".into(), base: "main".into() };
        let known = || lock_merged().iter().filter(|(url, _)| *url == review.url).count();
        let slow = crate::held::slow_calls();
        merged(&engine, task, &review);
        merged(&engine, task, &review);
        assert_eq!((known(), crate::held::slow_calls()), (1, slow));
        assert!(lock_merged().contains(&(review.url.clone(), base)));
        let rebased = lock(&engine).update(|state| {
            state.task_mut(task).unwrap().base = "other".into();
            Ok(())
        });
        rebased.unwrap();
        merged(&engine, task, &review);
        assert_eq!(known(), 2, "counted from another branch now");
        merged(&engine, TaskId(999), &review);
        assert_eq!(known(), 2);
    }

    #[test]
    fn a_pull_request_lists_the_tasks_others() {
        assert_eq!(with_related("Orders as CSV", &[]), "Orders as CSV");
        assert_eq!(
            with_related("Orders as CSV", &["https://github.com/o/api/pull/1", "https://github.com/o/web/pull/2"]),
            "Orders as CSV\n\nRelated pull requests:\n- https://github.com/o/api/pull/1\n- https://github.com/o/web/pull/2\n"
        );
    }

    #[test]
    fn only_a_description_duolo_wrote_is_relinked() {
        let ours = with_related("Orders as CSV", &["https://github.com/o/api/pull/1"]);
        assert!(written_by_us("Orders as CSV\n", "Orders as CSV"));
        assert!(written_by_us(&ours, "Orders as CSV"));
        assert!(written_by_us(&ours.replace('\n', "\r\n"), "Orders as CSV"));
        assert!(!written_by_us("Orders as CSV, reviewed by Ana", "Orders as CSV"));
        assert!(!written_by_us("My own words", "Orders as CSV"));
    }

    #[test]
    fn comments_become_one_message_with_paths_lines_and_code() {
        let comments = [
            LineComment {
                path: "src/a.rs".into(),
                start: 3,
                end: 3,
                old: false,
                code: "let x = 1;".into(),
                body: "Use a constant".into(),
            },
            LineComment {
                path: "README.md".into(),
                start: 10,
                end: 12,
                old: true,
                code: "```sh\nrun\n```".into(),
                body: " Why was this removed? ".into(),
            },
        ];
        let text = comments_message(&comments);
        assert!(text.contains("\n1. src/a.rs (line 3)\n```\nlet x = 1;\n```\nUse a constant\n"), "{text}");
        assert!(text.contains("2. README.md (lines 10-12, removed lines"), "{text}");
        assert!(text.contains("````\n```sh\nrun\n```\n````\nWhy was this removed?"), "{text}");
    }

    #[test]
    fn the_files_of_a_folder_that_is_gone_say_so() {
        let dir = tempfile::tempdir().unwrap();
        let err = list_worktree_files(&dir.path().join("gone")).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::FolderGone { .. })), "{err:#}");
    }

    #[test]
    fn worktree_files_lists_and_skips_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("README.md"), "hello\nworld\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(root.join("node_modules/pkg/index.js"), "module.exports = 1;\n").unwrap();
        std::fs::write(root.join("bin.dat"), [0u8, 1, 2, 3]).unwrap();

        let listed = list_worktree_files(&root).unwrap();
        assert!(!listed.truncated);
        let paths: Vec<_> = listed.entries.iter().map(|e| (e.path.as_str(), e.dir)).collect();
        assert_eq!(paths, vec![("src", true), ("bin.dat", false), ("README.md", false), ("src/main.rs", false)]);
    }

    /// Renamed or deleted from the file tree, it would cut the task off from its repository.
    #[test]
    fn the_git_file_of_a_worktree_is_not_listed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".git"), "gitdir: /repo/.git/worktrees/1\n").unwrap();
        std::fs::write(dir.path().join(".gitignore"), "target\n").unwrap();
        let listed = list_worktree_files(dir.path()).unwrap();
        assert_eq!(listed.entries.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), [".gitignore"]);
    }

    #[test]
    fn worktree_files_bfs_prevents_shallow_starvation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        std::fs::create_dir_all(root.join("aaa_heavy/nested")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..20 {
            std::fs::write(root.join(format!("aaa_heavy/nested/f{i:02}.txt")), "x").unwrap();
        }
        std::fs::write(root.join("src/lib.rs"), "pub fn ok() {}\n").unwrap();
        std::fs::write(root.join("zzz_root.toml"), "[pkg]\n").unwrap();

        let listed = list_worktree_files_with_limit(&root, 6).unwrap();
        assert!(listed.truncated);
        let paths: Vec<_> = listed.entries.iter().map(|e| e.path.as_str()).collect();
        // Root directories and root files are visited before nested files inside aaa_heavy.
        assert!(paths.contains(&"aaa_heavy"), "{paths:?}");
        assert!(paths.contains(&"src"), "{paths:?}");
        assert!(paths.contains(&"zzz_root.toml"), "{paths:?}");
        assert!(paths.contains(&"src/lib.rs"), "{paths:?}");
    }

    #[test]
    fn in_place_task_lists_and_reads_project_files_without_worktree() {
        let (_dir, mut engine, project) = crate::engine::tests::engine_with_repo();
        let root = engine.state().project(&project).unwrap().root.clone();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("README.md"), "# In-place repo\n").unwrap();
        std::fs::write(root.join("src/app.rs"), "pub fn run() {}\n").unwrap();

        std::fs::write(engine.paths().settings_file(), r#"{"worktree_for_new_tasks": false}"#).unwrap();
        let id = engine.create_task(&project, "Browse in-place files").unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert!(task.in_place);
        assert_eq!(task.worktree, root);

        let engine = Mutex::new(engine);
        let listed = task_files(&engine, id).unwrap();
        let paths: Vec<_> = listed.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"README.md"), "{paths:?}");
        assert!(paths.contains(&"src/app.rs"), "{paths:?}");
        assert!(!paths.iter().any(|p| p == &".git" || p.starts_with(".git/")), "{paths:?}");

        assert!(task_changes(&engine, id).is_err());
    }
}
