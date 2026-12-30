//! 对 git 命令行的薄封装：仓库定位、worktree 管理、改动统计。
//!
//! 写操作统一走 `git` 命令行而不是自己实现，行为和用户手动操作完全一致。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use duolo_core::UserError;

mod include;
pub use include::{build_dirs, copy_ignored, ignored_to_copy, INCLUDE_FILE};
mod changes;
mod hosting;
mod merge;

pub use changes::{
    changed_files, diff_text, file_diff, parse_patch, ChangeKind, Changes, DiffLine, FileChange, FileDiff, Hunk,
    LineKind,
};
pub use hosting::{
    account_repos, create_pull_request, diagnose, github_repo, hosting, identify, locate, merge_unpushed, pr_target,
    pull_request_body, push_check, push_merged, review_bases, review_for_branch, set_pull_request_body, stack_of,
    template, AccountRepo, Check, Checks, Diagnosis, Forge, ForgeRepo, Gh, GitHubRepo, GitLabRepo, Glab, Hosting,
    Identity, LineAt, Located, MergeHow, Mergeable, Note, Person, PrTarget, PullRequest, PullRequestDraft, RateLimit,
    RemoteFile, RemoteFiles, Review, ReviewEdit, ReviewState, StackEntry, Thread,
};
pub use merge::{check_merge, commit_changes, merge_check, merge_into_base, MergeCheck, Merged};

use duolo_core::github::REPO_VARS;

/// A git command with the repository variables of the caller cleared ([`REPO_VARS`]).
pub(crate) fn git_command() -> std::process::Command {
    let mut cmd = duolo_core::process::command(git_program());
    for var in REPO_VARS {
        cmd.env_remove(var);
    }
    cmd
}

/// The git to run. On macOS `/usr/bin/git` is a stub that asks xcrun where the developer tools are on every call:
/// 9 of the 13 ms of CPU a `git --version` takes, and the changes count runs a few gits per task. The git it points
/// at is found once and run directly; while it can't be found (no developer tools yet), the stub runs as before.
fn git_program() -> PathBuf {
    let found = duolo_core::process::resolve("git");
    #[cfg(target_os = "macos")]
    if found == Path::new("/usr/bin/git") {
        static REAL: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        if let Some(real) = REAL.get_or_init(xcode_git).as_ref().filter(|path| path.is_file()) {
            return real.clone();
        }
    }
    found
}

/// Where the `/usr/bin/git` stub leads: `xcrun --find git`, which follows `DEVELOPER_DIR` and `xcode-select`.
#[cfg(target_os = "macos")]
fn xcode_git() -> Option<PathBuf> {
    use std::process::Stdio;
    let mut cmd = duolo_core::process::command("/usr/bin/xcrun");
    cmd.args(["--find", "git"]).stdin(Stdio::null()).stderr(Stdio::null());
    let output = cmd.output().ok().filter(|out| out.status.success())?;
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    (path.is_absolute() && path != Path::new("/usr/bin/git") && path.is_file()).then_some(path)
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_with(dir, args, &[])
}

/// 带上环境变量运行 git（在 [`REPO_VARS`] 去掉之后设置）。
fn git_with(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    git_raw(dir, args, env).map(|out| out.trim().to_string())
}

/// 和 [`git_with`] 一样，但输出原样返回（不去掉首尾的空白）：diff 的最后一行可能就是一个空格，文件名也可能以空格结尾。
fn git_raw(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    let mut cmd = git_command();
    cmd.arg("-C").arg(dir).args(args);
    cmd.envs(env.iter().copied());
    let output = cmd.output().map_err(|_| UserError::GitMissing)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(UserError::GitFailed { command: args.join(" "), detail }.into());
    }
    // A file in the system's code page (GBK on Chinese Windows) shows as its text, not as replacement marks.
    Ok(duolo_core::text::decode_local(&output.stdout))
}

/// 返回包含 `path` 的仓库根目录。
pub fn repo_root(path: &Path) -> Result<PathBuf> {
    git(path, &["rev-parse", "--show-toplevel"])
        .map(|root| duolo_core::paths::native(PathBuf::from(root)))
        .map_err(|_| UserError::NotGitRepo { path: path.display().to_string() }.into())
}

/// Whether `path` is in a repository or a worktree, by looking for `.git` in it and the folders above, as git does.
/// Without running git: for where that would take too long (under the engine's lock).
pub fn in_repo(path: &Path) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    // As git, past a `.git` that is none: a repository's folder has a `HEAD`, a worktree's file says where that is.
    let is_git = |dot: std::path::PathBuf| match dot.is_dir() {
        true => dot.join("HEAD").exists(),
        false => std::fs::read(dot).is_ok_and(|text| text.starts_with(b"gitdir:")),
    };
    path.ancestors().any(|dir| is_git(dir.join(".git")))
}

/// 当前分支名；处于分离头指针时返回提交号。
pub fn current_branch(root: &Path) -> Result<String> {
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if branch == "HEAD" {
        return git(root, &["rev-parse", "--short", "HEAD"]);
    }
    Ok(branch)
}

/// 本地分支列表，当前分支排在最前面。
pub fn branches(root: &Path) -> Result<Vec<String>> {
    let current = current_branch(root).ok();
    let out = git(root, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"])?;
    let mut list: Vec<String> = out.lines().map(str::trim).filter(|b| !b.is_empty()).map(String::from).collect();
    if let Some(current) = current {
        list.retain(|b| *b != current);
        list.insert(0, current);
    }
    Ok(list)
}

/// A branch a task can start from: a local one, or a remote-tracking one (`origin/topic`) with no local branch of the
/// same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseBranch {
    pub name: String,
    pub remote: bool,
}

/// The branches a task can start from: the local ones (the current one first, then by the last commit), then the
/// remote-tracking ones no local branch stands for (by the last commit): one a local branch tracks, or one whose name a
/// local branch tracking nothing has, is that local branch. Remote `HEAD`s are left out.
pub fn base_branches(root: &Path) -> Result<Vec<BaseBranch>> {
    let local = branches(root)?;
    let upstreams = local_upstreams(root)?;
    let out = git(root, &["for-each-ref", "--sort=-committerdate", "--format=%(refname)%09%(symref)", "refs/remotes"])?;
    let remotes: Vec<String> = git(root, &["remote"])?.lines().map(String::from).collect();
    let mut list: Vec<BaseBranch> = local.iter().map(|name| BaseBranch { name: name.clone(), remote: false }).collect();
    for line in out.lines() {
        let (refname, symref) = line.split_once('\t').unwrap_or((line, ""));
        let Some(name) = refname.strip_prefix("refs/remotes/") else { continue };
        // `origin/HEAD` points at the default branch, which is listed itself.
        if !symref.is_empty() {
            continue;
        }
        let tracked = upstreams.iter().any(|(_, upstream)| upstream == refname);
        let twin = split_remote(name, &remotes).is_some_and(|(_, branch)| {
            upstreams.iter().any(|(local, upstream)| local == branch && upstream.is_empty())
        });
        if !tracked && !twin {
            list.push(BaseBranch { name: name.to_string(), remote: true });
        }
    }
    Ok(list)
}

/// Each local branch and the ref it tracks (`refs/remotes/origin/topic`), empty when it tracks none.
fn local_upstreams(root: &Path) -> Result<Vec<(String, String)>> {
    let out = git(root, &["for-each-ref", "--format=%(refname:short)%09%(upstream)", "refs/heads"])?;
    Ok(out
        .lines()
        .map(|line| line.split_once('\t').unwrap_or((line, "")))
        .map(|(name, upstream)| (name.to_string(), upstream.to_string()))
        .collect())
}

/// `origin/topic` as its remote and branch, by the remotes there are (a remote's name may itself have a `/`).
fn split_remote<'a>(name: &'a str, remotes: &[String]) -> Option<(&'a str, &'a str)> {
    let mut remotes: Vec<&String> = remotes.iter().collect();
    remotes.sort_by_key(|r| std::cmp::Reverse(r.len()));
    remotes.into_iter().find_map(|remote| {
        let branch = name.strip_prefix(remote.as_str())?.strip_prefix('/')?;
        (!branch.is_empty()).then(|| (&name[..remote.len()], branch))
    })
}

/// How long fetching from a remote may take before it is given up (a server that doesn't answer, a dead connection).
pub const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetches the remotes' branches (`git fetch --all --prune`), never asking for a password. Takes seconds and needs the
/// network: never while holding the engine's lock. Given up after [`FETCH_TIMEOUT`].
pub fn fetch_branches(root: &Path) -> Result<()> {
    git_within(root, &["fetch", "--quiet", "--all", "--prune", "--no-tags"], FETCH_TIMEOUT)
}

/// The remote branch a review was merged into on the code host, which the local copy knows nothing of until it is
/// fetched: changes are counted from there too (see [`fork_point`]).
#[derive(Debug)]
pub struct MergedBase {
    /// The repository's own git folder, where git runs: a worktree can't be moved or deleted on Windows meanwhile.
    common: PathBuf,
    remote: String,
    branch: String,
    /// `refs/remotes/origin/main`
    tracking: String,
    head: String,
    worktree: PathBuf,
    /// Where `head` is kept, see [`merged_ref`].
    kept: String,
}

/// Where a checkout based on `base` keeps the head of its review that went in there, for [`fork_point`]. A ref of that
/// worktree alone: it goes when the worktree goes, and git keeps the commit until then.
fn merged_ref(base: &str) -> String {
    format!("refs/worktree/duolo/merged/{base}")
}

impl MergedBase {
    /// For a review of `head` that went into `into`, from the checkout at `worktree` based on `base`. None when a
    /// fetch wouldn't change what counts: `base` tracks no remote branch, or another than the review went into.
    pub fn find(worktree: &Path, base: &str, into: &str, head: &str) -> Result<Option<Self>> {
        let kept = merged_ref(base);
        let base = base_ref(worktree, base);
        let full = |name: &str| git(worktree, &["rev-parse", "--verify", "--quiet", "--symbolic-full-name", name]);
        let Ok(tracking) = full(&format!("{base}@{{upstream}}")).or_else(|_| full(&base)) else { return Ok(None) };
        let remotes: Vec<String> = git(worktree, &["remote"])?.lines().map(String::from).collect();
        let name = tracking.strip_prefix("refs/remotes/").and_then(|name| split_remote(name, &remotes));
        let Some((remote, branch)) = name.filter(|(_, branch)| *branch == into) else { return Ok(None) };
        let (remote, branch) = (remote.to_string(), branch.to_string());
        let common = worktree.join(git(worktree, &["rev-parse", "--git-common-dir"])?);
        let (head, worktree) = (head.to_string(), worktree.to_path_buf());
        Ok(Some(Self { common, remote, branch, tracking, head, worktree, kept }))
    }

    fn has_head(&self) -> bool {
        git(&self.common, &["merge-base", "--is-ancestor", &self.head, &self.tracking]).is_ok()
    }

    /// Keeps the review's head, so that changes count from it: whether this repository has that commit.
    fn keep_head(&self) -> bool {
        git(&self.worktree, &["update-ref", &self.kept, &format!("{}^{{commit}}", self.head)]).is_ok()
    }

    /// Fetches the branch unless it has the review's commits, and tells whether it has them now: not after a squashed
    /// or rebased merge, whose head is kept instead. Moves no local branch. Needs the network: never while holding the
    /// engine's lock.
    pub fn fetch(&self, timeout: std::time::Duration) -> Result<bool> {
        if self.has_head() {
            return Ok(true);
        }
        let kept = self.keep_head();
        let refspec = format!("+refs/heads/{}:{}", self.branch, self.tracking);
        git_within(&self.common, &["fetch", "--quiet", "--no-tags", &self.remote, &refspec], timeout)?;
        if self.has_head() {
            return Ok(true);
        }
        // Its last commit was made on the code host (its "Update branch"). A host may refuse to give one by its id:
        // then the changes stay counted as they were.
        let by_id = ["fetch", "--quiet", "--no-tags", &self.remote, &self.head];
        if !kept && git_within(&self.common, &by_id, timeout).is_ok() {
            self.keep_head();
        }
        Ok(false)
    }
}

/// The local branch to start a task from when `base` is a remote-tracking branch (`origin/topic`); None for any other
/// base. The remote's branch is fetched first, so the task starts from what is on the remote now (when that fails, from
/// what was fetched before), then a local branch tracking it is made: the task's base is that local branch, so its
/// diffs and pull request go against `topic`, not `origin/topic`. A local `topic` that already tracks it is that
/// branch, first moved forward to the remote's when it is behind ([`merge::fast_forward`]); one with commits of its
/// own, or that can't be moved without touching the user's changes, is the base as it is. One tracking something else
/// (another remote's `topic`), or a name git can't make (a local `feat` keeps `feat/x` from being made), is left
/// alone, and the task starts from `base` itself. Takes seconds: never while holding the engine's lock.
pub fn track_remote_branch(root: &Path, base: &str) -> Result<Option<String>> {
    let Some(branch) = tracking_name(root, base) else { return Ok(None) };
    let branch = branch.as_str();
    let remote = &base[..base.len() - branch.len() - 1];
    let remote_ref = format!("refs/remotes/{base}");
    let refspec = format!("+refs/heads/{branch}:{remote_ref}");
    if let Err(err) = git_within(root, &["fetch", "--quiet", "--no-tags", remote, &refspec], FETCH_TIMEOUT) {
        eprintln!("fetching {base} before starting a task from it: {err:#}");
    }
    if !branch_exists(root, branch) {
        return Ok(match git(root, &["branch", "--quiet", "--track", branch, &remote_ref]) {
            Ok(_) => Some(branch.to_string()),
            Err(err) => {
                eprintln!("starting a task from {base} itself, as no local {branch} could be made: {err:#}");
                None
            }
        });
    }
    // Made meanwhile (another task from the same remote branch) is the base; another remote's isn't.
    let tracks = local_upstreams(root)?.into_iter().any(|(local, upstream)| local == branch && upstream == remote_ref);
    if !tracks {
        return Ok(None);
    }
    if let Err(err) = merge::fast_forward(root, branch, &remote_ref) {
        eprintln!("starting a task from {branch} as it is, not moved to {base}: {err:#}");
    }
    Ok(Some(branch.to_string()))
}

/// The local branch a remote-tracking `base` (`origin/topic`) is tracked by when a task starts from it (`topic`); None
/// for any other base (a local branch, even one named like a remote's).
pub fn tracking_name(root: &Path, base: &str) -> Option<String> {
    if branch_exists(root, base)
        || git(root, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{base}")]).is_err()
    {
        return None;
    }
    let remotes: Vec<String> = git(root, &["remote"]).ok()?.lines().map(String::from).collect();
    split_remote(base, &remotes).map(|(_, branch)| branch.to_string())
}

/// The remote-tracking branch a local branch follows, in short form (`origin/main`), or None when it tracks none.
fn upstream_short(root: &Path, branch: &str) -> Option<String> {
    let name =
        git(root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", &format!("{branch}@{{upstream}}")]).ok()?;
    (!name.is_empty()).then_some(name)
}

/// Fetch the remote branch a local branch `base` follows and fast-forward `base` itself to it, so a task starting from
/// `base` begins from what is on the remote now. `base` keeps its name and commit when it tracks no remote, when it
/// cannot be fast-forwarded (its checkout has changes, or it has commits of its own), or when the fetch fails. Unlike
/// [`track_remote_branch`], which makes or moves the local branch the remote names, this moves the given branch, whose
/// name may differ from its upstream's (`dev` tracking `origin/main`). It talks to the remote, so never while holding
/// the engine's lock; it is given up after [`FETCH_TIMEOUT`].
pub fn refresh_tracking_base(root: &Path, base: &str) -> Result<()> {
    let Some(upstream) = upstream_short(root, base) else { return Ok(()) };
    let remotes: Vec<String> = git(root, &["remote"])?.lines().map(String::from).collect();
    let Some((remote, branch)) = split_remote(&upstream, &remotes) else { return Ok(()) };
    let remote_ref = format!("refs/remotes/{upstream}");
    let refspec = format!("+refs/heads/{branch}:{remote_ref}");
    if let Err(err) = git_within(root, &["fetch", "--quiet", "--no-tags", remote, &refspec], FETCH_TIMEOUT) {
        eprintln!("fetching {upstream} before starting a task from {base}: {err:#}");
    }
    if let Err(err) = merge::fast_forward(root, base, &remote_ref) {
        eprintln!("starting a task from {base} as it is, not moved to {upstream}: {err:#}");
    }
    Ok(())
}

/// Whether the local branches `names` can all be made in `root` as things are: none of them exists, and git can keep
/// them side by side (not `topic` with `topic/fix`, nor `main` with `MAIN` where file names ignore case). Git itself
/// answers, by preparing a ref transaction that makes them and dropping it: nothing is made.
pub fn branches_can_be_made(root: &Path, names: &[&str]) -> bool {
    let Ok(head) = git(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]) else { return false };
    let mut input = String::from("start\n");
    for name in names {
        input.push_str(&format!("create refs/heads/{name} {head}\n"));
    }
    input.push_str("prepare\nabort\n");
    let mut cmd = git_command();
    cmd.arg("-C").arg(root).args(["update-ref", "--stdin"]);
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return false };
    if let Some(mut stdin) = child.stdin.take() {
        // Refused part-way, git stops reading: the status says so.
        let _ = std::io::Write::write_all(&mut stdin, input.as_bytes());
    }
    child.wait().is_ok_and(|status| status.success())
}

/// Runs git that talks to a remote: never asking for a password, and ended with all it started after `timeout`.
pub(crate) fn git_within(dir: &Path, args: &[&str], timeout: std::time::Duration) -> Result<()> {
    let mut cmd = git_command();
    cmd.arg("-C").arg(dir).args(args);
    cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::piped());
    let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd).map_err(|_| UserError::GitMissing)?;
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(stderr) = stderr.as_mut() {
            let _ = std::io::Read::read_to_string(stderr, &mut text);
        }
        text
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None if std::time::Instant::now() >= deadline => break None,
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    tree.kill(None, std::time::Duration::from_secs(2));
    let _ = child.kill();
    let _ = child.wait();
    let detail = reader.join().unwrap_or_default().trim().to_string();
    match status {
        Some(status) if status.success() => Ok(()),
        Some(_) => Err(UserError::GitFailed { command: args.join(" "), detail }.into()),
        None => Err(UserError::GitFailed { command: args.join(" "), detail: "timed out".into() }.into()),
    }
}

/// `name` 能不能当作新分支名（`git check-ref-format --branch`）。
pub fn is_valid_branch_name(dir: &Path, name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && git(dir, &["check-ref-format", "--branch", name]).is_ok()
}

/// 仓库里是否已经有这个本地分支。
pub fn branch_exists(root: &Path, name: &str) -> bool {
    git(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).is_ok()
}

/// Whether the local branch `name` has commits no other branch, tag or remote has: deleting it would lose them.
pub fn branch_has_own_commits(root: &Path, name: &str) -> Result<bool> {
    let own = git(
        root,
        &[
            "rev-list",
            "--count",
            &format!("refs/heads/{name}"),
            "--not",
            &format!("--exclude=refs/heads/{name}"),
            "--all",
        ],
    )?;
    Ok(own.trim() != "0")
}

/// Deletes the local branch `name`, merged or not.
pub fn delete_branch(root: &Path, name: &str) -> Result<()> {
    git(root, &["branch", "-D", name])?;
    Ok(())
}

/// `path` 本身是不是一个 git 仓库的根目录（主仓库，不是别的仓库的 worktree）。
pub fn is_repo_root(path: &Path) -> bool {
    path.join(".git").is_dir()
}

/// 仓库里有没有提交（刚 `git init` 的没有，建不了 worktree）。
pub fn has_commits(repo: &Path) -> bool {
    git(repo, &["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
}

/// 把普通文件夹初始化为 git 仓库，并把现有文件做成第一次提交（没有文件时提交一个空提交），
/// 这样才能基于它创建 worktree。
pub fn init_repo(path: &Path) -> Result<()> {
    git(path, &["init", "-q"])?;
    git(path, &["add", "-A"])?;
    let mut args = vec!["commit", "-q", "--allow-empty", "-m", "Initial commit"];
    args.splice(0..0, identity(path));
    git(path, &args)?;
    Ok(())
}

/// 克隆 `url` 到 `dest`。
pub fn clone(url: &str, dest: &Path) -> Result<()> {
    let parent = dest.parent().context("clone destination has no parent")?;
    std::fs::create_dir_all(parent)?;
    let dest_str = dest.to_str().context("clone destination is not valid UTF-8")?;
    // `--`: a URL starting with `-` is not taken for an option.
    git(parent, &["clone", "-q", "--", url, dest_str])?;
    Ok(())
}

/// 克隆进行到哪一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClonePhase {
    /// 连接服务器（还没有进度）。
    Connecting,
    /// 服务器在清点、压缩要发的内容。
    Preparing,
    /// 下载。
    Receiving,
    /// 在本地整理下载的内容。
    Resolving,
    /// 把文件放进工作目录。
    CheckingOut,
}

/// 克隆的进度：哪一步、这一步的百分比，下载时还有已下载的大小和速度（git 的写法，例如 `12.30 MiB | 2.10 MiB/s`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneProgress {
    pub phase: ClonePhase,
    pub percent: Option<u8>,
    pub detail: String,
}

/// 从 git 的一行进度里认出是哪一步、多少（`Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s`）。
/// 不是进度的行为 None。git 用英文输出（运行时设了 `LC_ALL=C`）。
pub fn parse_clone_progress(line: &str) -> Option<CloneProgress> {
    let line = line.trim();
    let body = line.strip_prefix("remote:").map(str::trim).unwrap_or(line);
    let phase = if body.starts_with("Cloning into") {
        ClonePhase::Connecting
    } else if ["Enumerating objects", "Counting objects", "Compressing objects", "Total "]
        .iter()
        .any(|p| body.starts_with(p))
    {
        ClonePhase::Preparing
    } else if body.starts_with("Receiving objects") {
        ClonePhase::Receiving
    } else if body.starts_with("Resolving deltas") {
        ClonePhase::Resolving
    } else if body.starts_with("Updating files") || body.starts_with("Checking out files") {
        ClonePhase::CheckingOut
    } else {
        return None;
    };
    let percent = body.find('%').and_then(|end| {
        let digits = body[..end].trim_end().rsplit(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse::<u8>().ok().filter(|p| *p <= 100)
    });
    // 下载时 `(450/1000), ` 后面是大小和速度；done 之前的部分去掉。
    let detail = match phase {
        ClonePhase::Receiving => body
            .split_once("), ")
            .map(|(_, rest)| rest.trim_end_matches(", done.").trim().to_string())
            .unwrap_or_default(),
        _ => String::new(),
    };
    Some(CloneProgress { phase, percent, detail })
}

/// 克隆 `url` 到 `dest`，边下载边把进度交给 `on`。`cancel` 变成 true 时结束 git（连同它启动的进程），
/// 删掉克隆了一半的目录，返回 [`UserError::Cancelled`]。失败时也删掉克隆了一半的目录。
/// `dest` 应该还不存在。
pub fn clone_with_progress(
    url: &str,
    dest: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut on: impl FnMut(&CloneProgress),
) -> Result<()> {
    use std::io::Read;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::time::Duration;

    let parent = dest.parent().context("clone destination has no parent")?;
    std::fs::create_dir_all(parent)?;
    let mut cmd = git_command();
    // `--`: a URL starting with `-` is not taken for an option.
    cmd.arg("-C").arg(parent).args(["clone", "--progress", "--", url]).arg(dest);
    // 进度按英文认；没有终端时不要等着输入用户名密码（会一直卡住），直接失败告诉用户。
    cmd.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0");
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
    let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd).map_err(|_| UserError::GitMissing)?;
    let mut stderr = child.stderr.take().context("no stderr")?;
    // git 用 \r 刷新同一行进度，换行才是新的一行。
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let (mut buf, mut line) = ([0u8; 4096], Vec::new());
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\r' || b == b'\n' {
                    if !line.is_empty() && tx.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                        return;
                    }
                    line.clear();
                } else {
                    line.push(b);
                }
            }
        }
        if !line.is_empty() {
            let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
        }
    });
    let mut messages: Vec<String> = Vec::new();
    let cleanup = || {
        let _ = std::fs::remove_dir_all(dest);
    };
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => match parse_clone_progress(&line) {
                Some(progress) => on(&progress),
                // 不是进度的行留着，失败时告诉用户。
                None => {
                    messages.push(line.trim().to_string());
                    if messages.len() > 20 {
                        messages.remove(0);
                    }
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break child.wait()?,
        }
        if cancel.load(Ordering::SeqCst) {
            tree.kill(None, Duration::from_secs(2));
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            cleanup();
            return Err(UserError::Cancelled.into());
        }
    };
    let _ = reader.join();
    if !status.success() {
        cleanup();
        let detail = messages.iter().filter(|m| !m.is_empty()).cloned().collect::<Vec<_>>().join("\n");
        return Err(UserError::GitFailed { command: format!("clone {url}"), detail }.into());
    }
    Ok(())
}

/// 从克隆地址推出目录名：`git@github.com:a/shop.git` → `shop`。
pub fn repo_name_from_url(url: &str) -> Option<String> {
    let last = url.trim().trim_end_matches('/').rsplit(['/', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty()).then(|| name.to_string())
}

/// 远端 `name` 的地址；没有这个远端时为 None。
pub fn remote_url(repo: &Path, name: &str) -> Option<String> {
    git(repo, &["remote", "get-url", name]).ok().filter(|url| !url.is_empty())
}

/// 文件的身份：同一个目录不管路径怎么写（大小写、符号链接）都一样。
/// macOS / Linux 用设备号和 inode。
#[cfg(unix)]
pub fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// Windows：解析成真实路径（展开链接），再忽略大小写比较。
#[cfg(not(unix))]
pub fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::hash::{Hash, Hasher};
    let real = std::fs::canonicalize(path).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    real.to_string_lossy().to_lowercase().hash(&mut hasher);
    Some((0, hasher.finish()))
}

/// 在 `roots` 下找 git 仓库：每个目录本身和往下两层（例如 `~/code/org/repo`），不进入仓库内部和隐藏目录。
/// 只算主仓库（`.git` 是目录）；其他仓库的 worktree（`.git` 是文件）跳过，它们不是独立的项目。
/// 按最近修改时间从新到旧排列，最多 `limit` 个。
pub fn find_repos(roots: &[PathBuf], limit: usize) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u32, found: &mut Vec<(std::time::SystemTime, PathBuf)>) {
        let git = dir.join(".git");
        if git.is_dir() {
            let modified = std::fs::metadata(&git).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            found.push((modified, dir.to_path_buf()));
            return;
        }
        if git.exists() {
            return;
        }
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten().take(500) {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&entry.path(), depth - 1, found);
            }
        }
    }
    let mut found = Vec::new();
    // macOS 的文件系统默认不区分大小写，`~/projects` 和 `~/Projects` 是同一个目录：按文件标识去重。
    let mut seen = std::collections::HashSet::new();
    for root in roots.iter().filter(|r| file_id(r).is_some_and(|id| seen.insert(id))) {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for entry in entries.flatten().take(500) {
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&entry.path(), 1, &mut found);
            }
        }
    }
    found.sort_by_key(|repo| std::cmp::Reverse(repo.0));
    found.into_iter().take(limit).map(|(_, path)| path).collect()
}

/// Makes the branch `branch` from `base`, checked out in a new worktree at `path`.
pub fn add_worktree(root: &Path, path: &Path, branch: &str, base: &str) -> Result<()> {
    worktree_add(root, path, &["-b", branch], base)
}

/// Checks out the local branch `branch`, there already, in a new worktree at `path`. Git refuses one checked out
/// somewhere else (see [`direct_branch`]), also in a folder deleted since: only then is it told to go ahead, which
/// leaves what it recorded of that folder alone.
pub fn add_worktree_on(root: &Path, path: &Path, branch: &str) -> Result<()> {
    let holders = merge::holders(root, branch)?;
    let gone = !holders.is_empty() && holders.iter().all(|(_, there)| !there);
    worktree_add(root, path, if gone { &["--force"] } else { &[] }, branch)
}

/// A branch a task can work right on, as [`direct_branch`] finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectBranch {
    /// The local branch; made by [`track_remote_branch`] from `remote` when it isn't there yet.
    pub name: String,
    /// The remote-tracking branch picked that it follows: brought up to date with it first.
    pub remote: Option<String>,
    pub place: BranchPlace,
}

/// Where a branch is checked out: git keeps it in one folder at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchPlace {
    /// Nowhere: it can have a worktree.
    Free,
    /// In the repository's own folder.
    Here,
    /// In another folder, or in one that is rebasing it.
    Elsewhere(PathBuf),
}

/// The local branch a task would work right on when `picked` is chosen in `root` (None: the one checked out), and where
/// that is checked out. A remote one (`origin/topic`) is the local `topic` that tracks it, tracks nothing, or isn't there
/// yet. None when no branch is meant: a detached HEAD, a name that isn't a branch, or a local `topic` that tracks
/// something else. Only looks: nothing is fetched or changed.
pub fn direct_branch(root: &Path, picked: Option<&str>) -> Result<Option<DirectBranch>> {
    let checked_out = git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok();
    let picked = picked.map(str::trim).filter(|b| !b.is_empty());
    let Some(wanted) = picked.map(String::from).or_else(|| checked_out.clone()) else { return Ok(None) };
    let (name, remote) = if picked.is_none() || branch_exists(root, &wanted) {
        (wanted, None)
    } else {
        let Some(name) = tracking_name(root, &wanted) else { return Ok(None) };
        let upstream = local_upstreams(root)?.into_iter().find(|(local, _)| *local == name).map(|(_, up)| up);
        match upstream.as_deref() {
            Some("") => (name, None),
            Some(up) if up != format!("refs/remotes/{wanted}") => return Ok(None),
            _ => (name, Some(wanted)),
        }
    };
    let place = match merge::holders(root, &name)?.into_iter().find(|(_, there)| *there) {
        None => BranchPlace::Free,
        // Rebasing it there, the folder is on no branch.
        Some((at, _)) if duolo_core::paths::same_folder(&at, root) && checked_out.as_ref() == Some(&name) => {
            BranchPlace::Here
        }
        Some((at, _)) => BranchPlace::Elsewhere(at),
    };
    Ok(Some(DirectBranch { name, remote, place }))
}

fn worktree_add(root: &Path, path: &Path, options: &[&str], from: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let path_str = path.to_str().context("worktree path is not valid UTF-8")?;
    let turn = worktrees_turn(root);
    std::thread::scope(|scope| {
        let turn = turn.lock().unwrap_or_else(|p| p.into_inner());
        let adding = scope.spawn(|| git(root, &[&["worktree", "add"], options, &[path_str, from]].concat()));
        while !adding.is_finished() && !is_recorded(path) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // Its files and the repository's hooks take as long as they take: the next one doesn't wait for them.
        drop(turn);
        adding.join().unwrap_or_else(|_| Err(anyhow::anyhow!("git worktree add panicked")))
    })?;
    Ok(())
}

/// The repository's record of the worktree at `path` is written: other gits can read it.
fn is_recorded(path: &Path) -> bool {
    let Ok(link) = std::fs::read_to_string(path.join(".git")) else { return false };
    let Some(record) = link.strip_prefix("gitdir:").map(|dir| path.join(dir.trim())) else { return false };
    std::fs::read(record.join("commondir")).is_ok_and(|text| text.ends_with(b"\n"))
}

/// One worktree at a time is recorded in a repository or removed from it: git reads the others' records as it does,
/// and fails on one half written. Other repositories don't wait.
fn worktrees_turn(root: &Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};
    static TURNS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut turns = TURNS.lock().unwrap_or_else(|p| p.into_inner());
    turns.retain(|_, turn| Arc::strong_count(turn) > 1);
    turns.entry(root).or_default().clone()
}

/// 照着另一个 worktree 的样子新建一个：`snapshot`（[`snapshot_commit`] 记下的）的父提交上新建分支 `branch`，
/// 在 `path` 创建 worktree，再把快照里的文件放进去。没提交的改动照旧是没提交的，新文件照旧没加进 git。
pub fn add_worktree_like(root: &Path, path: &Path, branch: &str, snapshot: &str) -> Result<()> {
    add_worktree(root, path, branch, &format!("{snapshot}^"))?;
    // 只改工作目录，不改暂存区；快照里没有的文件也会删掉。
    git(path, &["restore", &format!("--source={snapshot}"), "--worktree", "--", "."])?;
    Ok(())
}

/// 重命名 worktree 当前所在的分支。
pub fn rename_branch(worktree: &Path, new_name: &str) -> Result<()> {
    git(worktree, &["branch", "-m", new_name])?;
    Ok(())
}

/// 删除 worktree 和它的登记（目录已经不在时只删登记）。分支保留，方便之后查看或合并。
pub fn remove_worktree(root: &Path, path: &Path, force: bool) -> Result<()> {
    let path_str = path.to_str().context("worktree path is not valid UTF-8")?;
    let mut args = vec!["worktree", "remove", path_str];
    if force {
        args.push("--force");
    }
    let turn = worktrees_turn(root);
    let _turn = turn.lock().unwrap_or_else(|p| p.into_inner());
    git(root, &args)?;
    Ok(())
}

/// 记下 worktree 现在的样子（包括没提交的改动和新文件，不包括被 git 忽略的）：一个以 `HEAD` 为父提交的提交，
/// 只写进 git 的对象库，不改 worktree、分支和暂存区。没有分支指着它，git 至少两周后才会清理。
pub fn snapshot_commit(worktree: &Path, message: &str) -> Result<String> {
    let tree = snapshot_tree(worktree)?;
    let mut args = identity(worktree);
    args.extend(["commit-tree", &tree, "-p", "HEAD", "-m", message]);
    git(worktree, &args)
}

/// worktree 现在的样子（包括没提交的改动和新文件，不包括被 git 忽略的）写成一个 tree 对象，返回它的编号。
/// 用一份临时的暂存区，不改 worktree、分支和暂存区。
pub fn snapshot_tree(worktree: &Path) -> Result<String> {
    let git_dir = git_dir(worktree);
    // A linked worktree (one Duolo made) is snapshotted often, by the change count; see `refreshed_index`.
    let linked = git_dir.as_deref().filter(|dir| dir.join("commondir").is_file());
    let mut temp = tempfile::Builder::new();
    let temp = temp.prefix("duolo-index");
    // Next to where the refreshed index is kept, so it can be renamed there; elsewhere if that folder can't be written.
    let temp = linked
        .and_then(|dir| temp.tempdir_in(dir).ok())
        .map_or_else(|| temp.tempdir(), Ok)
        .context("cannot create a temporary index")?;
    let index = temp.path().join("index");
    // Start from the current index: what git already knows about the files isn't worked out again.
    let current = match &git_dir {
        Some(dir) => dir.join("index"),
        None => worktree.join(git(worktree, &["rev-parse", "--git-path", "index"])?),
    };
    let refreshed = linked.and_then(|dir| refreshed_index(worktree, dir, &current, temp.path()));
    // The refreshed one may be gone already, replaced by a snapshot running alongside: then the real one. With
    // neither, `add -A` would start from nothing and leave out files tracked despite being ignored.
    let copied = refreshed.is_some_and(|refreshed| copy_index(&refreshed, &index)) || copy_index(&current, &index);
    if !copied && current.exists() {
        anyhow::bail!("cannot copy the index of {}", worktree.display());
    }
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    git_with(worktree, &["add", "-A"], &env)?;
    git_with(worktree, &["write-tree"], &env)
}

/// Turns the files of `worktree` into what they were in `commit` ([`snapshot_commit`]), and returns a commit of how
/// they were just before. Only files: the branch, its commits and the staging area stay, and so does what git
/// ignores now, also when it did not yet in `commit`. A file that changes meanwhile stops it before anything is touched.
pub fn restore_files(worktree: &Path, commit: &str) -> Result<String> {
    let before = snapshot_commit(worktree, "Duolo: before going back")?;
    turn_into(worktree, &before, commit)
        .map_err(|err| anyhow::anyhow!("{err:#} (the files as they were are kept in commit {before})"))?;
    Ok(before)
}

/// [`restore_files`], once how the files are now is kept as `before`.
fn turn_into(worktree: &Path, before: &str, commit: &str) -> Result<()> {
    let temp = tempfile::Builder::new().prefix("duolo-index").tempdir().context("cannot create a temporary index")?;
    let index = temp.path().join("index");
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    let left_alone = kept_nowhere(worktree, before, commit)?;
    let mut target = commit.to_string();
    if !left_alone.is_empty() {
        git_with(worktree, &["read-tree", commit], &env)?;
        for paths in left_alone.chunks(100) {
            let mut args = vec!["update-index", "--force-remove", "--"];
            args.extend(paths.iter().map(String::as_str));
            git_with(worktree, &args, &env)?;
        }
        target = git_with(worktree, &["write-tree"], &env)?;
    }
    git_with(worktree, &["read-tree", before], &env)?;
    // Files are only written over when they are as the index says.
    let _ = git_with(worktree, &["update-index", "-q", "--ignore-submodules", "--refresh"], &env);
    git_with(worktree, &["read-tree", "-m", "-u", before, &target], &env)?;
    // For a file it can't write or remove git only warns.
    let mut wrong = names(&git_raw(worktree, &["diff-files", "-z", "--name-only", "--ignore-submodules"], &env)?);
    let new: Vec<String> =
        differing(worktree, "A", before, &target)?.into_iter().map(|path| path.to_lowercase()).collect();
    wrong.extend(differing(worktree, "D", before, &target)?.into_iter().filter(|path| {
        // Still there, and not as the same name in another case.
        let there = std::fs::symlink_metadata(worktree.join(path)).is_ok_and(|found| !found.is_dir());
        there && !new.contains(&path.to_lowercase())
    }));
    if let Some(first) = wrong.first() {
        anyhow::bail!("git could not change {} of the files, such as {first}", wrong.len());
    }
    Ok(())
}

/// The files that are new (`A`) or gone (`D`) from one tree to the other.
fn differing(worktree: &Path, kind: &str, from: &str, to: &str) -> Result<Vec<String>> {
    let filter = format!("--diff-filter={kind}");
    let out = git_raw(worktree, &["diff-tree", "-r", "-z", "--name-only", "--no-renames", &filter, from, to], &[])?;
    Ok(names(&out))
}

/// The names in git's `-z` output.
fn names(out: &str) -> Vec<String> {
    out.split('\0').filter(|name| !name.is_empty()).map(str::to_string).collect()
}

/// The files of `commit` that going back to it from `before` would write over something `before` doesn't have: there
/// is something at their place that git ignores by now, and overwriting it would lose it for good.
fn kept_nowhere(worktree: &Path, before: &str, commit: &str) -> Result<Vec<String>> {
    let gone = differing(worktree, "D", before, commit)?;
    let mut kept = differing(worktree, "A", before, commit)?;
    kept.retain(|path| {
        // Itself, or something other than a folder where one of its folders would be.
        let mut at = worktree.to_path_buf();
        let mut parts = Path::new(path).components().peekable();
        let taken = loop {
            let Some(part) = parts.next() else { break false };
            at.push(part);
            match std::fs::symlink_metadata(&at) {
                Err(_) => break false,
                Ok(found) if parts.peek().is_none() || !found.is_dir() => break true,
                Ok(_) => {}
            }
        };
        // Where case doesn't count, a file renamed only in case is in `before` under its other name.
        let same = |other: &String| {
            other.to_lowercase() == path.to_lowercase()
                && std::fs::canonicalize(worktree.join(other)).ok() == std::fs::canonicalize(&at).ok()
        };
        // A file where a folder was, or the other way round: `before` has it too.
        let replaced = |other: &String| Path::new(path).starts_with(other) || Path::new(other).starts_with(path);
        // A folder may hold ignored files beside what `before` has.
        let hides = || {
            let args = ["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "--", path];
            at.is_dir() && git(worktree, &args).map_or(true, |ignored| !ignored.is_empty())
        };
        taken && (hides() || !gone.iter().any(|other| same(other) || replaced(other)))
    });
    Ok(kept)
}

/// Whether `commit` is still there: nothing points at a snapshot, so git deletes it some weeks later.
pub fn has_commit(repo: &Path, commit: &str) -> bool {
    git(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

/// Copies an index keeping its own time: git rechecks a file written in the same second as the index was ("racily
/// clean"), and a copy stamped now would let a same-size change made in that second pass as unchanged.
fn copy_index(from: &Path, to: &Path) -> bool {
    let Ok(modified) = std::fs::metadata(from).and_then(|m| m.modified()) else { return false };
    std::fs::copy(from, to).is_ok()
        && std::fs::File::options().write(true).open(to).and_then(|f| f.set_modified(modified)).is_ok()
}

/// The prefix of the index [`refreshed_index`] keeps in a linked worktree's git folder.
const SNAPSHOT_INDEX: &str = "duolo-snapshot-index";

/// The real index of a linked worktree with its files' details refreshed, kept in its git folder until the real
/// index changes. Started from the real index itself, files written in the same instant as it ("racily clean", as in
/// a worktree just checked out that nobody ran `git status` in) would be hashed again by every snapshot. Only the
/// details are refreshed: it tracks the same files and points at the same objects as the real index, so files git
/// doesn't track are judged by the ignore rules of the moment, and `git gc` keeps what it points at. Named after the
/// real index's stamp, so a changed one (staging, a commit) is never mistaken for it; git removes it with the
/// worktree. `None` when it can't be made: then start from the real index.
fn refreshed_index(worktree: &Path, git_dir: &Path, current: &Path, temp: &Path) -> Option<PathBuf> {
    // Stamped before it's read: if it changes in between, the next snapshot makes a new one.
    let (stamp, _) = FileStamp::read(current)?;
    let name = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        stamp.hash(&mut hasher);
        format!("{SNAPSHOT_INDEX}-{:016x}", hasher.finish())
    };
    let kept = git_dir.join(&name);
    if kept.is_file() {
        return Some(kept);
    }
    let fresh = temp.join("refreshed");
    if !copy_index(current, &fresh) {
        return None;
    }
    // `-q` goes on past modified files (they stay as they are, for `add -A` to hash) and still writes the index.
    let env = [("GIT_INDEX_FILE", fresh.as_os_str())];
    let _ = git_with(worktree, &["update-index", "-q", "--ignore-submodules", "--refresh"], &env);
    for old in std::fs::read_dir(git_dir).ok()?.flatten() {
        if old.file_name().to_string_lossy().starts_with(SNAPSHOT_INDEX) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    std::fs::rename(&fresh, &kept).ok()?;
    Some(kept)
}

/// 把 worktree 现在的样子检出到 `dest`，给审阅这样只读的事用，返回检出的提交（见 [`snapshot_commit`]）。
/// `dest` 是一个独立的克隆：对象借用原仓库的（不复制），但分支、配置都是自己的，也没有远程，
/// 在里面删分支、推送都碰不到原仓库。用完调用 [`remove_snapshot`]。
pub fn snapshot(worktree: &Path, dest: &Path) -> Result<String> {
    let parent = dest.parent().context("snapshot path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let dest_str = dest.to_str().context("snapshot path is not valid UTF-8")?;
    let commit = snapshot_commit(worktree, "Duolo snapshot")?;
    let common = worktree.join(git(worktree, &["rev-parse", "--git-common-dir"])?);
    let common = common.to_str().context("repository path is not valid UTF-8")?;
    // 不带模板：用户的模板里可能有钩子。
    git(parent, &["clone", "--quiet", "--shared", "--no-checkout", "--template=", common, dest_str])?;
    git(dest, &["remote", "remove", "origin"])?;
    // 不跑钩子；大文件（LFS）不下载，审阅看的是改动。
    let env = [("GIT_LFS_SKIP_SMUDGE", std::ffi::OsStr::new("1"))];
    git_with(dest, &["-c", "core.hooksPath=/dev/null", "checkout", "--quiet", "--detach", &commit], &env)?;
    Ok(commit)
}

/// 删掉 [`snapshot`] 建的副本。里面被改过、多了文件也照样删。
pub fn remove_snapshot(dest: &Path) -> Result<()> {
    // Windows 上刚结束的进程可能还占着文件，等一会儿再试。
    let mut removed = std::fs::remove_dir_all(dest);
    for _ in 0..10 {
        match &removed {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                std::thread::sleep(std::time::Duration::from_millis(300));
                removed = std::fs::remove_dir_all(dest);
            }
            _ => break,
        }
    }
    match removed {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

/// 给审阅者看的改动：`from` 之后的提交、改了哪些文件、完整的 diff（到 `to`），写成一份 Markdown。
/// 审阅者不用自己运行 git（有的审阅者手里没有运行命令的工具）。
pub fn changes_report(worktree: &Path, from: &str, to: &str) -> Result<String> {
    let range = format!("{from}..{to}~1");
    // 文件名原样写，不转义成 `\346\226…`。
    let plain = ["-c", "core.quotePath=false"];
    let commits = git(worktree, &["log", "--oneline", "--no-decorate", &range])?;
    let files = git(worktree, &[&plain[..], &["diff", "--stat=200", "--find-renames", from, to]].concat())?;
    let diff = git(worktree, &[&plain[..], &["diff", "--find-renames", from, to]].concat())?;
    let or_none = |text: String| if text.is_empty() { "(none)".to_string() } else { text };
    Ok(format!(
        "# Changes to review\n\nEverything changed since commit {from}, including work that was not committed yet.\n\n\
## Commits\n\n{}\n\n## Files\n\n{}\n\n## Diff\n\n{}\n",
        or_none(commits),
        or_none(files),
        or_none(diff)
    ))
}

/// What changed between two snapshots (`from` reviewed earlier, `to` now), as a section of the review file. None when
/// `from` is gone: snapshot commits aren't on any branch, and git drops them some weeks after.
pub fn changes_since_report(worktree: &Path, from: &str, to: &str) -> Result<Option<String>> {
    if git(worktree, &["cat-file", "-e", &format!("{from}^{{commit}}")]).is_err() {
        return Ok(None);
    }
    let plain = ["-c", "core.quotePath=false"];
    let files = git(worktree, &[&plain[..], &["diff", "--stat=200", "--find-renames", from, to]].concat())?;
    let diff = git(worktree, &[&plain[..], &["diff", "--find-renames", from, to]].concat())?;
    let or_none = |text: String| if text.is_empty() { "(none)".to_string() } else { text };
    Ok(Some(format!(
        "# Changed since the previous review\n\nWhat changed after the previous review (snapshot {from}).\n\n\
## Files\n\n{}\n\n## Diff\n\n{}\n",
        or_none(files),
        or_none(diff)
    )))
}

/// `path` 现在还是不是一个能用的 worktree（它的 `.git` 文件还在，主仓库也还在）。
pub fn is_worktree(path: &Path) -> bool {
    // 先看 `.git`：没有它时 git 会往上找到别的仓库（例如家目录本身就是仓库），那就认错了。
    path.join(".git").is_file() && git(path, &["rev-parse", "--git-dir"]).is_ok()
}

/// 把 worktree 里还没有保存到任何分支的内容保存下来，之后就可以放心删除它：
/// 没提交的改动（包括新文件）提交到当前分支；不在任何分支上时（Agent 切到了某个提交，或者 rebase 做到一半），
/// 给它建一个分支 `fallback`（已经有了就加序号）。rebase、merge 自动暂存的改动放进 `git stash`。被 git 忽略的文件不算。
/// `base` 是任务的基准分支，它里面原本就有的子模块提交不算没保存。
///
/// 返回保存到了哪个分支；本来就没有要保存的返回 None。没法完整保存时报错，什么都不删。
pub fn save_worktree(worktree: &Path, base: &str, fallback: &str, message: &str) -> Result<Option<String>> {
    reveal_hidden_changes(worktree)?;
    if let Some(nested) = unpushed_nested(worktree, Some(base))? {
        return Err(UserError::NestedRepo { path: nested.display().to_string() }.into());
    }
    let saved = commit_until_clean(worktree, message)?;
    keep_autostash(worktree)?;
    Ok(current_or_new_branch(worktree, fallback)?.filter(|b| saved || b.is_new).map(|b| b.name))
}

/// [`save_worktree`] 之后、已经挪走等着删除的 worktree：把挪动时刚好写进来的改动也保存下来。
/// 有子模块时跳过：子模块的配置里记着原来的位置，挪走后 git 打不开它（前一次已经保存过了）。
pub fn save_moved_worktree(moved: &Path, fallback: &str, message: &str) -> Result<Option<String>> {
    if !nested_links(moved)?.is_empty() {
        return Ok(None);
    }
    let saved = commit_until_clean(moved, message)?;
    Ok(current_or_new_branch(moved, fallback)?.filter(|b| saved || b.is_new).map(|b| b.name))
}

/// 提交全部改动，返回有没有提交过。Agent 的子进程可能还在写文件：再确认一遍，直到没有新的改动。
fn commit_until_clean(worktree: &Path, message: &str) -> Result<bool> {
    let mut saved = false;
    for _ in 0..3 {
        if let Some(path) = nested_changes(worktree)? {
            return Err(UserError::NestedRepo { path: path.display().to_string() }.into());
        }
        match commit_all(worktree, message) {
            Ok(false) => return Ok(saved),
            Ok(true) => saved = true,
            // 文件正写到一半，git 读到的比它说的长度短（Windows 上常见）：等一下再来。
            Err(err) if is_being_written(&err) => std::thread::sleep(std::time::Duration::from_millis(300)),
            Err(err) => return Err(err),
        }
    }
    Err(UserError::StillChanging { path: worktree.display().to_string() }.into())
}

/// git 读文件时它还在被写。
fn is_being_written(err: &anyhow::Error) -> bool {
    match err.downcast_ref::<UserError>() {
        Some(UserError::GitFailed { detail, .. }) => {
            detail.contains("short read") || detail.contains("changed as we read")
        }
        _ => false,
    }
}

struct Branch {
    name: String,
    is_new: bool,
}

/// 当前分支。不在分支上、当前提交也不属于任何分支时新建 `fallback`；已经属于别的分支时返回 None。
fn current_or_new_branch(worktree: &Path, fallback: &str) -> Result<Option<Branch>> {
    match git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        Ok(name) => Ok(Some(Branch { name, is_new: false })),
        Err(_) => {
            let kept = git(
                worktree,
                &["for-each-ref", "--count=1", "--contains", "HEAD", "refs/heads", "refs/remotes", "refs/tags"],
            )?;
            if !kept.is_empty() {
                return Ok(None);
            }
            let name = unique_branch(worktree, fallback);
            git(worktree, &["branch", &name, "HEAD"])?;
            Ok(Some(Branch { name, is_new: true }))
        }
    }
}

/// 用 `update-index --assume-unchanged` / `--skip-worktree` 藏起来的文件，git 看不到它们的改动：取消标记。
fn reveal_hidden_changes(worktree: &Path) -> Result<()> {
    let listed = git(worktree, &["ls-files", "-v", "-z"])?;
    let entries = || listed.split('\0').filter(|e| e.len() > 2).map(|e| (e.as_bytes()[0], &e[2..]));
    let assumed: Vec<&str> = entries().filter(|(tag, _)| tag.is_ascii_lowercase()).map(|(_, path)| path).collect();
    // 稀疏检出的文件也有 skip-worktree 标记，但它们不在磁盘上，不用管。
    let skipped: Vec<&str> = entries()
        .filter(|(tag, path)| tag.eq_ignore_ascii_case(&b'S') && worktree.join(path).symlink_metadata().is_ok())
        .map(|(_, path)| path)
        .collect();
    for (flag, paths) in [("--no-assume-unchanged", assumed), ("--no-skip-worktree", skipped)] {
        for chunk in paths.chunks(100) {
            git(worktree, &[&["update-index", flag, "--"], chunk].concat())?;
        }
    }
    Ok(())
}

/// rebase、merge 开始前自动暂存的改动（`rebase.autoStash`）只记在 worktree 的登记里，删掉就没了：放进 `git stash`。
fn keep_autostash(worktree: &Path) -> Result<()> {
    for name in ["rebase-merge/autostash", "rebase-apply/autostash", "MERGE_AUTOSTASH"] {
        let path = worktree.join(git(worktree, &["rev-parse", "--git-path", name])?);
        let Ok(sha) = std::fs::read_to_string(path) else { continue };
        let sha = sha.trim();
        let stashed = git(worktree, &["stash", "list", "--format=%H"])?;
        if !sha.is_empty() && !stashed.lines().any(|s| s == sha) {
            git(worktree, &["stash", "store", "-m", "autostash", sha])?;
        }
    }
    Ok(())
}

/// 提交全部改动（包括新文件），没有改动时返回 false。
fn commit_all(dir: &Path, message: &str) -> Result<bool> {
    // 有文件加不进来（例如没有读权限）就报错，不能漏掉。
    git(dir, &["-c", "add.ignoreErrors=false", "add", "-A"])?;
    // 有改动时 git 以 1 退出，没有时是 0。
    if git(dir, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(false);
    }
    // 只是为了不丢东西：不跑钩子，不签名（签名可能弹窗要密码）。
    let mut args = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "-q",
        "--no-verify",
        "-m",
        message,
    ];
    args.splice(0..0, identity(dir));
    git(dir, &args)?;
    Ok(true)
}

/// 没有配置完整的 git 身份时，提交用的占位身份（配置好了就是空的）。
fn identity(dir: &Path) -> Vec<&'static str> {
    let known = ["GIT_AUTHOR_IDENT", "GIT_COMMITTER_IDENT"].iter().all(|var| git(dir, &["var", var]).is_ok());
    if known {
        Vec::new()
    } else {
        vec!["-c", "user.name=Duolo", "-c", "user.email=duolo@localhost"]
    }
}

/// worktree 里有改动的另一个仓库：没加进来的嵌套仓库，或者有改动的子模块。
/// `git add` 只会记下它的提交号，不会保存里面的内容，删掉 worktree 就没了。
fn nested_changes(worktree: &Path) -> Result<Option<PathBuf>> {
    let out = git(
        worktree,
        &["status", "--porcelain=v2", "-z", "--untracked-files=all", "--ignore-submodules=none", "--no-renames"],
    )?;
    // <sub> 是 `S<提交变了><有改动><有新文件>`。只是提交变了不算：有没有推送由 unpushed_nested 看。
    let dirty = |sub: &str| sub.starts_with('S') && (sub.contains('M') || sub.contains('U'));
    Ok(out
        .split('\0')
        .find_map(|entry| match entry.as_bytes().first()? {
            // 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
            b'1' => {
                let mut fields = entry.splitn(9, ' ');
                dirty(fields.nth(2)?).then(|| fields.nth(5)).flatten()
            }
            // u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>
            b'u' => {
                let mut fields = entry.splitn(11, ' ');
                dirty(fields.nth(2)?).then(|| fields.nth(7)).flatten()
            }
            // 列出全部新文件时，只有嵌套仓库会以目录的形式出现。
            b'?' => entry[2..].strip_suffix('/'),
            _ => None,
        })
        .map(|path| worktree.join(path)))
}

/// 已经记进 git、也检出了的另一个仓库：子模块，或者提交成了引用的嵌套仓库。返回相对路径。
fn nested_links(dir: &Path) -> Result<Vec<String>> {
    // <模式> <提交> <阶段>\t<路径>；160000 是对另一个仓库的引用。
    Ok(git(dir, &["ls-files", "--stage", "-z"])?
        .split('\0')
        .filter(|e| e.starts_with("160000 "))
        .filter_map(|e| e.split_once('\t'))
        .map(|(_, path)| path.to_string())
        .filter(|path| dir.join(path).join(".git").exists())
        .collect())
}

/// [`nested_links`] 里有还没推送到任何地方的提交或暂存的那一个。
fn unpushed_nested(dir: &Path, base: Option<&str>) -> Result<Option<PathBuf>> {
    for path in nested_links(dir)? {
        let nested = dir.join(&path);
        let mut args = vec!["rev-list", "-n1", "HEAD", "--branches"];
        if git(&nested, &["rev-parse", "--verify", "--quiet", "refs/stash"]).is_ok() {
            args.push("refs/stash");
        }
        args.extend(["--not", "--remotes", "--tags"]);
        // 任务开始前就记在基准分支里的提交，别处一定有。
        let known =
            base.and_then(|base| git(dir, &["rev-parse", "--verify", "--quiet", &format!("{base}:{path}")]).ok());
        if let Some(known) = known.as_deref().filter(|sha| git(&nested, &["cat-file", "-e", sha]).is_ok()) {
            args.push(known);
        }
        // 读不出来（例如还没有提交）也当作没保存。
        if git(&nested, &args).map_or(true, |unpushed| !unpushed.is_empty()) {
            return Ok(Some(nested));
        }
        if let Some(deeper) = unpushed_nested(&nested, None)? {
            return Ok(Some(deeper));
        }
    }
    Ok(None)
}

/// `wanted` 已经存在时依次加 `-2`、`-3`…，返回仓库里还没有的分支名。
pub fn unique_branch(repo: &Path, wanted: &str) -> String {
    if !branch_exists(repo, wanted) {
        return wanted.to_string();
    }
    (2..).map(|n| format!("{wanted}-{n}")).find(|b| !branch_exists(repo, b)).expect("a free suffix always exists")
}

/// 工作区相对 `base` 的改动统计（包含未提交的修改）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

impl DiffStat {
    pub fn is_empty(&self) -> bool {
        self.files == 0
    }
}

/// The commit the task forked from `base` at, or where it last merged `base`: its changes count from here, which is
/// what merging it into `base` brings. Commits `base` got after are someone else's.
///
/// Only `base` and its upstream count, not the repository's default branch: a task based on a branch behind main that
/// merged main would bring main's commits into that branch, so they are shown. To count only what a pull request to
/// main would bring, base the task on main.
///
/// A review squashed or rebased into `base` leaves other commits there than the task's: what went in is then told by
/// the review's head ([`MergedBase`]), until the task merges a newer `base`.
pub fn fork_point(worktree: &Path, base: &str) -> Result<String> {
    let kept = merged_ref(base);
    let base = base_ref(worktree, base);
    // The task often merged the remote branch while the local one is behind: both count.
    let upstream = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("{base}@{{upstream}}")]).ok();
    let mut args = vec!["merge-base", "HEAD", base.as_str()];
    args.extend(upstream.as_deref());
    let fork = git(worktree, &args)?;
    // The last of the task's commits that went in: all of them, or the ones before those it made since.
    let merged = ref_exists(worktree, &kept).then(|| git(worktree, &["merge-base", "HEAD", &kept]).ok()).flatten();
    let newer = |merged: &String| git(worktree, &["merge-base", "--is-ancestor", &fork, merged]).is_ok();
    Ok(merged.filter(newer).unwrap_or(fork))
}

fn ref_exists(worktree: &Path, name: &str) -> bool {
    git(worktree, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).is_ok()
}

/// 拿来比较的基准：基准分支在本地已经没有了（例如合并后删掉了）时，用远程的同名分支；
/// 远程也没有就用仓库的默认分支（`origin/HEAD` 指的，或者 main / master）。都找不到时原样返回。
pub fn base_ref(worktree: &Path, base: &str) -> String {
    let exists = |name: &str| ref_exists(worktree, name);
    if exists(base) {
        return base.to_string();
    }
    let remote = format!("origin/{base}");
    if exists(&remote) {
        return remote;
    }
    let default = git(worktree, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).ok();
    default
        .into_iter()
        .chain(["main", "master", "origin/main", "origin/master"].map(String::from))
        .find(|name| exists(name))
        .unwrap_or_else(|| base.to_string())
}

/// What a task working right on the local branch `branch` is compared with and merged into: the repository's default
/// branch (`origin/HEAD`'s, or main / master, there locally or on origin). The default branch itself, or a repository
/// with no such branch, has nothing to go into: then the commit `branch` is at now, so what the task adds still shows.
pub fn base_for_branch(root: &Path, branch: &str) -> Result<String> {
    let head = git(root, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).ok();
    let default = head
        .iter()
        .filter_map(|name| name.strip_prefix("origin/"))
        .chain(["main", "master"])
        .find(|name| branch_exists(root, name) || ref_exists(root, &format!("refs/remotes/origin/{name}")));
    match default {
        Some(name) if name != branch => Ok(name.to_string()),
        _ => git(root, &["rev-parse", "--short=10", &format!("refs/heads/{branch}^{{commit}}")]),
    }
}

/// How many commits on the branch aren't in `base` yet, as themselves or squashed ([`MergedBase`]), and how many files are uncommitted (modified or new, not ignored).
/// When both are 0, archiving loses nothing.
pub fn unmerged(worktree: &Path, base: &str) -> Result<(u32, u32)> {
    let (range, kept) = (format!("{}..HEAD", base_ref(worktree, base)), merged_ref(base));
    let mut args = vec!["rev-list", "--count", &range];
    if ref_exists(worktree, &kept) {
        args.extend(["--not", &kept]);
    }
    let commits = git(worktree, &args)?.parse().unwrap_or(0);
    let status = git_raw(worktree, &["status", "--porcelain", "-z"], &[])?;
    let mut entries = status.split('\0').filter(|e| !e.is_empty());
    let mut files = 0;
    while let Some(entry) = entries.next() {
        files += 1;
        // Renames and copies are followed by the original path; don't count it again.
        if entry.starts_with('R') || entry.starts_with('C') {
            entries.next();
        }
    }
    Ok((commits, files))
}

/// The commit checked out.
pub fn head_commit(repo: &Path) -> Result<String> {
    git(repo, &["rev-parse", "--verify", "HEAD"])
}

/// Whether `commit` is on a remote-tracking branch, i.e. pushed as far as this clone knows.
pub fn pushed(repo: &Path, commit: &str) -> bool {
    git(repo, &["branch", "-r", "--contains", commit]).is_ok_and(|out| !out.is_empty())
}

/// Clones `url` into `dest` (which must not exist) and checks out `rev` (a tag, branch or commit; the default
/// branch when `None`). Returns the commit checked out. Never asks for credentials: a private repository fails
/// instead of waiting on a prompt nobody sees.
pub fn clone_at(url: &str, rev: Option<&str>, dest: &Path) -> Result<String> {
    let parent = dest.parent().unwrap_or(dest);
    let no_prompt: [(&str, &std::ffi::OsStr); 1] = [("GIT_TERMINAL_PROMPT", "0".as_ref())];
    let dest_arg = dest.to_string_lossy();
    git_with(parent, &["clone", "--quiet", "--no-checkout", "--", url, &dest_arg], &no_prompt)?;
    let target = rev.unwrap_or("HEAD");
    // `--end-of-options` keeps a rev that starts with `-` from being read as an option.
    let commit = git(dest, &["rev-parse", "--verify", "--end-of-options", &format!("{target}^{{commit}}")])?;
    git(dest, &["checkout", "--quiet", "--detach", &commit])?;
    Ok(commit)
}

/// The task's changes against `base`, uncommitted edits and files not added to git yet included. Counted the same way
/// as the list of changes ([`changed_files`]): from the same commit to the worktree as it is now, with renames
/// detected, so both show the same numbers.
pub fn diff_stat(worktree: &Path, base: &str) -> Result<DiffStat> {
    diff_stat_from(worktree, &diff_origin(worktree, base))
}

/// The commit [`diff_stat`] counts from: the [`fork_point`], or the base itself when there is none. A fork point
/// mostly moves when [`RefsStamp`] changes, so it can be kept a while.
pub fn diff_origin(worktree: &Path, base: &str) -> String {
    // With no common commit (the task started an orphan branch, say) compare with base itself.
    fork_point(worktree, base).unwrap_or_else(|_| base_ref(worktree, base))
}

/// [`diff_stat`] from a commit [`diff_origin`] gave.
pub fn diff_stat_from(worktree: &Path, from: &str) -> Result<DiffStat> {
    let to = snapshot_tree(worktree)?;
    let args = ["-c", "core.quotePath=false", "diff", "--no-ext-diff", "--shortstat", "--find-renames", from, &to];
    Ok(parse_shortstat(&git(worktree, &args)?))
}

/// What a worktree's change count depends on besides its files, read without starting git: the checked-out commit,
/// the base branch and its upstream (through the config and the last fetch from any remote). Equal stamps mean git
/// most likely did nothing there in between (no commit, checkout, merge, or fetch or update of the base), so
/// [`diff_origin`] is most likely unchanged and only edited files can change the count. Not the index: staging
/// doesn't change the count, and editors rewrite it whenever they ask `git status`. Refs it doesn't cover, such as
/// the default branch [`base_ref`] falls back to once the base is deleted, can still move: keep what depends on it
/// only for a while, and only once [`RefsStamp::settled`]. Compare for equality only.
#[derive(Debug, Clone)]
pub struct RefsStamp {
    /// HEAD and loose refs by content: a commit id settles a ref whatever the file's times say.
    refs: Vec<Option<String>>,
    /// Other files by their times, size and inode: two writes within one timestamp tick can look the same.
    files: Vec<Option<FileStamp>>,
    /// The latest time any of `files` was written or changed, and when the stamp was taken.
    newest: Option<std::time::SystemTime>,
    taken: std::time::SystemTime,
}

impl PartialEq for RefsStamp {
    fn eq(&self, other: &Self) -> bool {
        (&self.refs, &self.files) == (&other.refs, &other.files)
    }
}

impl Eq for RefsStamp {}

/// How long after a file was last written its stamp can tell a later write apart: FAT and network shares keep
/// times to 2 seconds.
const RACY_WRITE: std::time::Duration = std::time::Duration::from_secs(2);

impl RefsStamp {
    /// Whether nothing it stamps was written so recently that another write could share its timestamp. Only then
    /// does an equal stamp later prove that git did nothing.
    pub fn settled(&self) -> bool {
        self.newest.is_none_or(|newest| self.taken.duration_since(newest).is_ok_and(|age| age >= RACY_WRITE))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FileStamp {
    modified: std::time::SystemTime,
    len: u64,
    /// The inode and the time of the last change to it: a file replaced, or rewritten keeping its modified time.
    #[cfg(unix)]
    inode: (u64, i64, i64),
}

impl FileStamp {
    fn read(path: &Path) -> Option<(Self, std::time::SystemTime)> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let changed = u64::try_from(meta.ctime())
                .ok()
                .map(|secs| std::time::UNIX_EPOCH + std::time::Duration::new(secs, meta.ctime_nsec() as u32));
            let stamp = FileStamp { modified, len: meta.len(), inode: (meta.ino(), meta.ctime(), meta.ctime_nsec()) };
            Some((stamp, changed.map_or(modified, |changed| changed.max(modified))))
        }
        #[cfg(not(unix))]
        Some((FileStamp { modified, len: meta.len() }, modified))
    }
}

/// The linked worktree at `worktree` is locked (`git worktree lock`): git won't remove its registration.
pub fn is_locked_worktree(worktree: &Path) -> bool {
    git_dir(worktree).is_some_and(|dir| dir.join("locked").exists())
}

/// The git folder of the checkout at `worktree`, found without starting git; `None` when it isn't where git usually
/// puts it (then ask git).
fn git_dir(worktree: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    // A linked worktree: `.git` is a file that says where its folder is.
    let text = std::fs::read_to_string(&dot_git).ok()?;
    Some(worktree.join(text.trim().strip_prefix("gitdir:")?.trim())).filter(|dir| dir.is_dir())
}

/// The checkout a linked worktree was made from, for a `path` in one: found without starting git. `None` for a path in
/// a repository's own checkout, in a submodule or in none, and when the repository has no checkout (a bare one).
pub fn main_checkout(path: &Path) -> Option<PathBuf> {
    let top = path.ancestors().find(|dir| dir.join(".git").exists())?;
    let git_dir = git_dir(top)?;
    // Only a linked worktree's folder says where the shared one is.
    let common = std::fs::read_to_string(git_dir.join("commondir")).ok()?;
    let common = duolo_core::paths::real(&git_dir.join(common.trim()))?;
    let main =
        common.parent().filter(|_| common.file_name().is_some_and(|name| name == ".git") && !is_bare(&common))?;
    Some(main.to_path_buf())
}

/// Whether the repository in the git folder `dir` says it has no checkout (`core.bare`): one made with
/// `git clone --bare url proj/.git` looks like that of a checkout at `proj`. Read without starting git, which writes
/// it into one of these two files (the second with `extensions.worktreeConfig`).
fn is_bare(dir: &Path) -> bool {
    let bare = |file: &str| {
        let text = std::fs::read_to_string(dir.join(file)).ok()?;
        let mut core = false;
        let mut found = None;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                core = line.to_ascii_lowercase().starts_with("[core]");
            } else if core {
                let (key, value) = line.split_once('=').unwrap_or((line, "true"));
                if key.trim().eq_ignore_ascii_case("bare") {
                    let value = value.split(['#', ';']).next().unwrap_or_default().trim().to_ascii_lowercase();
                    found = Some(matches!(value.as_str(), "true" | "yes" | "on" | "1"));
                }
            }
        }
        found
    };
    bare("config.worktree").or_else(|| bare("config")).unwrap_or(false)
}

/// The folders of the worktrees linked to the repository checked out at `root`, from its own records and without
/// starting git; none when it is a bare one, which [`main_checkout`] doesn't lead back to either. One whose folder was
/// deleted without telling git is still among them, unless something else is there now.
pub fn linked_worktrees(root: &Path) -> Vec<PathBuf> {
    if is_bare(&root.join(".git")) {
        return Vec::new();
    }
    let Ok(records) = std::fs::read_dir(root.join(".git").join("worktrees")) else { return Vec::new() };
    // The folder's own link leads back to its record; another repository made there since has a link or folder of its own.
    let is_its = |folder: &PathBuf, record: &Path| {
        let same = |dir: PathBuf| dir.canonicalize().ok() == record.canonicalize().ok();
        !folder.exists() || git_dir(folder).is_some_and(same)
    };
    let mut found: Vec<PathBuf> = records
        .flatten()
        .filter_map(|record| {
            // The worktree's `.git` file; relative to the record with `worktree.useRelativePaths`.
            let link = std::fs::read_to_string(record.path().join("gitdir")).ok()?;
            let link = PathBuf::from(link.trim());
            let folder = link.parent()?;
            let folder = match folder.is_absolute() {
                true => duolo_core::paths::native(folder.to_path_buf()),
                false => duolo_core::paths::real(&record.path().join(folder))?,
            };
            Some(folder).filter(|folder| is_its(folder, &record.path()))
        })
        .collect();
    found.sort();
    found
}

/// [`RefsStamp`] of `worktree` for `base`; `None` when its git folder isn't where git usually puts it.
pub fn refs_stamp(worktree: &Path, base: &str) -> Option<RefsStamp> {
    let taken = std::time::SystemTime::now();
    let found = RefsFiles::find(worktree, base)?;
    // A missing loose ref is in packed-refs (or reftable), stamped below.
    let read = |path: &PathBuf| std::fs::read_to_string(path).ok().map(|text| text.trim().to_string());
    let refs = std::iter::once(Some(found.head)).chain(found.refs.iter().map(read)).collect();
    let files = found.files.map(|path| FileStamp::read(&path));
    let newest = files.iter().flatten().map(|(_, at)| *at).max();
    Some(RefsStamp { refs, files: files.into_iter().map(|f| f.map(|(stamp, _)| stamp)).collect(), newest, taken })
}

/// What [`refs_stamp`] looks at.
struct RefsFiles {
    head_file: PathBuf,
    /// HEAD's content: a branch (`ref: refs/heads/…`) or a commit.
    head: String,
    /// Read by content.
    refs: Vec<PathBuf>,
    /// Stamped by their times, size and inode.
    files: [PathBuf; 4],
}

impl RefsFiles {
    fn find(worktree: &Path, base: &str) -> Option<Self> {
        let git_dir = git_dir(worktree)?;
        let common = match std::fs::read_to_string(git_dir.join("commondir")) {
            Ok(dir) => git_dir.join(dir.trim()),
            Err(_) => git_dir.clone(),
        };
        let head_file = git_dir.join("HEAD");
        let head = std::fs::read_to_string(&head_file).ok()?.trim().to_string();
        let mut refs = vec![
            common.join("refs").join("heads").join(base),
            common.join("refs").join("remotes").join("origin").join(base),
            common.join("refs").join("remotes").join(base),
            common.join("reftable").join("tables.list"),
            git_dir.join(merged_ref(base)),
        ];
        if let Some(branch) = head.strip_prefix("ref:") {
            refs.push(common.join(branch.trim()));
        }
        let files =
            [git_dir.join("FETCH_HEAD"), common.join("FETCH_HEAD"), common.join("packed-refs"), common.join("config")];
        Some(Self { head_file, head, refs, files })
    }
}

/// The files [`refs_stamp`] looks at, for a quicker look than it: only their times, size and inode, no reading.
/// A different [`Glance`] means git may have done something, and [`refs_stamp`] tells; the same one proves nothing
/// (two writes within one timestamp tick, or the branch HEAD points at having changed: find the paths again then).
pub fn refs_paths(worktree: &Path, base: &str) -> Option<Vec<PathBuf>> {
    let found = RefsFiles::find(worktree, base)?;
    Some(std::iter::once(found.head_file).chain(found.refs).chain(found.files).collect())
}

/// Files' modification times, sizes and inodes (and change times on Unix), as one `stat` each sees them: a different
/// one means a file was written, replaced or removed (see [`refs_paths`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glance(Vec<Option<FileStamp>>);

/// The [`Glance`] of `paths`.
pub fn glance(paths: &[PathBuf]) -> Glance {
    Glance(paths.iter().map(|path| FileStamp::read(path).map(|(stamp, _)| stamp)).collect())
}

/// 解析 `git diff --shortstat` 的输出，例如
/// ` 3 files changed, 12 insertions(+), 4 deletions(-)`。
fn parse_shortstat(text: &str) -> DiffStat {
    let mut stat = DiffStat::default();
    for part in text.split(',') {
        let mut words = part.split_whitespace();
        let (Some(num), Some(label)) = (words.next(), words.next()) else { continue };
        let Ok(num) = num.parse::<u32>() else { continue };
        if label.starts_with("file") {
            stat.files = num;
        } else if label.starts_with("insertion") {
            stat.insertions = num;
        } else if label.starts_with("deletion") {
            stat.deletions = num;
        }
    }
    stat
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many tasks made at once in one repository, others closed meanwhile.
    #[test]
    fn worktrees_made_and_removed_at_once_do_not_trip_over_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_repo(&repo).unwrap();
        let base = current_branch(&repo).unwrap();
        std::thread::scope(|scope| {
            for n in 0..12 {
                let (repo, base, dir) = (&repo, &base, dir.path());
                scope.spawn(move || {
                    let tree = dir.join(format!("tree-{n}"));
                    add_worktree(repo, &tree, &format!("topic-{n}"), base).unwrap();
                    if n % 2 == 0 {
                        remove_worktree(repo, &tree, true).unwrap();
                    }
                });
            }
        });
        assert_eq!((0..12).filter(|n| dir.path().join(format!("tree-{n}/.git")).exists()).count(), 6);
    }

    /// A linked worktree leads to its repository and back, from the records alone.
    #[test]
    fn a_linked_worktree_and_its_repository_find_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let root = duolo_core::paths::real(dir.path()).unwrap();
        let repo = root.join("shop");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        init_repo(&repo).unwrap();
        assert!(linked_worktrees(&repo).is_empty());
        let base = current_branch(&repo).unwrap();
        let (one, two) = (root.join("trees/one"), root.join("trees/two"));
        add_worktree(&repo, &two, "two", &base).unwrap();
        add_worktree(&repo, &one, "one", &base).unwrap();
        std::fs::create_dir_all(one.join("src/api")).unwrap();

        assert_eq!(linked_worktrees(&repo), [one.clone(), two.clone()]);
        assert!(linked_worktrees(&one).is_empty());
        for path in [&one, &one.join("src/api"), &two] {
            assert_eq!(main_checkout(path).as_deref(), Some(repo.as_path()), "{}", path.display());
        }
        assert_eq!(main_checkout(&repo.join("src")), None);
        assert_eq!(main_checkout(&root), None);

        // As git writes them with `worktree.useRelativePaths`.
        let record = repo.join(".git/worktrees/one");
        std::fs::write(record.join("gitdir"), "../../../../trees/one/.git\n").unwrap();
        std::fs::write(one.join(".git"), "gitdir: ../../shop/.git/worktrees/one\n").unwrap();
        assert_eq!(linked_worktrees(&repo), [one.clone(), two.clone()]);
        assert_eq!(main_checkout(&one), Some(repo.clone()));

        // A bare repository has no checkout to go to.
        let bare = root.join("bare.git");
        git(&root, &["clone", "-q", "--bare", repo.to_str().unwrap(), bare.to_str().unwrap()]).unwrap();
        let tree = root.join("trees/bare");
        git(&bare, &["worktree", "add", "-q", tree.to_str().unwrap(), &base]).unwrap();
        assert_eq!(main_checkout(&tree), None);
        // Nor one kept where a checkout has its `.git`.
        let around = root.join("around");
        git(&root, &["clone", "-q", "--bare", repo.to_str().unwrap(), around.join(".git").to_str().unwrap()]).unwrap();
        let tree = around.join("main");
        git(&around, &["worktree", "add", "-q", tree.to_str().unwrap(), &base]).unwrap();
        assert_eq!((main_checkout(&tree), linked_worktrees(&around)), (None, vec![]));
        // As git keeps it when worktrees have settings of their own.
        git(&around, &["config", "extensions.worktreeConfig", "true"]).unwrap();
        git(&around, &["config", "--unset", "core.bare"]).unwrap();
        git(&around, &["config", "--worktree", "core.bare", "true"]).unwrap();
        assert!(around.join(".git/config.worktree").exists());
        assert_eq!(main_checkout(&tree), None);
    }

    /// Told without git what git would say: also past a `.git` that is none.
    #[test]
    fn in_repo_agrees_with_git() {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        let (plain, empty, repo) = (at("plain/inside"), at("empty/inside"), at("repo"));
        at("empty/.git");
        init_repo(&repo).unwrap();
        let tree = dir.path().join("tree");
        add_worktree(&repo, &tree, "topic", &current_branch(&repo).unwrap()).unwrap();
        for path in [&plain, &empty, &repo, &at("repo/inside"), &tree] {
            assert_eq!(in_repo(path), repo_root(path).is_ok(), "{}", path.display());
        }
        assert!(in_repo(&tree) && in_repo(&repo) && !in_repo(&empty));
    }

    /// A checkout that takes long, here for its hook, holds up no other in the repository.
    #[cfg(unix)]
    #[test]
    fn a_slow_checkout_holds_up_no_other() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        init_repo(&repo).unwrap();
        let base = current_branch(&repo).unwrap();
        let hook = repo.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\nsleep 2\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let began = std::time::Instant::now();
        std::thread::scope(|scope| {
            for n in 0..5 {
                let (repo, base, dir) = (&repo, &base, dir.path());
                scope.spawn(move || {
                    add_worktree(repo, &dir.join(format!("tree-{n}")), &format!("topic-{n}"), base).unwrap()
                });
            }
        });
        let took = began.elapsed().as_secs();
        assert!((2..8).contains(&took), "side by side, not 10 s one after another: {took} s");
    }

    /// Remote branches with no local twin are listed after the local ones; `origin/HEAD` and remote twins of local
    /// branches aren't. Picking one fetches what was pushed since and makes a local branch tracking it.
    #[test]
    fn remote_branches_can_be_picked_and_are_fetched_first() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        std::fs::create_dir(&first).unwrap();
        std::fs::write(first.join("a.txt"), "a\n").unwrap();
        init_repo(&first).unwrap();
        let commit = |repo: &Path, msg: &str| {
            git(
                repo,
                &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", msg],
            )
            .unwrap()
        };
        // A commit on `branch` without checking it out.
        let commit_on = |repo: &Path, branch: &str, msg: &str| {
            let tree = git(repo, &["rev-parse", &format!("{branch}^{{tree}}")]).unwrap();
            let args =
                ["-c", "user.name=t", "-c", "user.email=t@example.com", "commit-tree", &tree, "-p", branch, "-m", msg];
            let new = git(repo, &args).unwrap();
            git(repo, &["update-ref", &format!("refs/heads/{branch}"), &new]).unwrap();
        };
        git(&first, &["branch", "topic"]).unwrap();
        git(&first, &["branch", "shared"]).unwrap();
        let upstream = dir.path().join("upstream.git");
        git(dir.path(), &["clone", "-q", "--bare", &first.to_string_lossy(), &upstream.to_string_lossy()]).unwrap();
        let mine = dir.path().join("mine");
        git(dir.path(), &["clone", "-q", &upstream.to_string_lossy(), &mine.to_string_lossy()]).unwrap();
        git(&mine, &["branch", "shared", "origin/shared"]).unwrap();

        let list = base_branches(&mine).unwrap();
        let current = current_branch(&mine).unwrap();
        assert_eq!(list[0], BaseBranch { name: current.clone(), remote: false });
        assert!(list.contains(&BaseBranch { name: "shared".into(), remote: false }));
        assert!(list.contains(&BaseBranch { name: "origin/topic".into(), remote: true }));
        assert!(!list.iter().any(|b| b.name == "origin/HEAD" || b.name == "origin/shared"), "{list:?}");
        assert!(!list.iter().any(|b| b.name == format!("origin/{current}")), "{list:?}");

        // Someone pushes to the remote branch after the last fetch.
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", &upstream.to_string_lossy(), &other.to_string_lossy()]).unwrap();
        git(&other, &["checkout", "-q", "topic"]).unwrap();
        commit(&other, "pushed later");
        git(&other, &["push", "-q", "origin", "topic"]).unwrap();
        let pushed = git(&other, &["rev-parse", "HEAD"]).unwrap();

        assert_eq!(track_remote_branch(&mine, "origin/topic").unwrap().as_deref(), Some("topic"));
        assert_eq!(git(&mine, &["rev-parse", "topic"]).unwrap(), pushed, "starts from what is on the remote now");
        assert_eq!(git(&mine, &["config", "branch.topic.merge"]).unwrap(), "refs/heads/topic");
        // Local branches, and what isn't a remote branch, are left as they are.
        assert_eq!(track_remote_branch(&mine, "shared").unwrap(), None);
        assert_eq!(track_remote_branch(&mine, "origin/nope").unwrap(), None);
        assert!(!base_branches(&mine).unwrap().iter().any(|b| b.name == "origin/topic"), "now local");

        // Another remote's `topic`, at another commit: listed, and picked as itself, not as the local `topic`.
        git(&mine, &["remote", "add", "fork", &other.to_string_lossy()]).unwrap();
        commit(&other, "only on the fork");
        git(&mine, &["fetch", "-q", "fork"]).unwrap();
        assert!(base_branches(&mine).unwrap().contains(&BaseBranch { name: "fork/topic".into(), remote: true }));
        assert_eq!(track_remote_branch(&mine, "fork/topic").unwrap(), None);
        assert_eq!(git(&mine, &["rev-parse", "topic"]).unwrap(), pushed, "the local topic is left alone");
        assert_eq!(track_remote_branch(&mine, "origin/topic").unwrap().as_deref(), Some("topic"));

        // Pushed again: the local topic is behind, and is moved forward to what is on the remote now.
        git(&other, &["checkout", "-q", "-b", "next", "origin/topic"]).unwrap();
        commit(&other, "pushed again");
        git(&other, &["push", "-q", "origin", "next:topic"]).unwrap();
        let again = git(&other, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(track_remote_branch(&mine, "origin/topic").unwrap().as_deref(), Some("topic"));
        assert_eq!(git(&mine, &["rev-parse", "topic"]).unwrap(), again);
        // A local topic with commits of its own is the base as it is.
        commit_on(&mine, "topic", "only mine");
        let own = git(&mine, &["rev-parse", "topic"]).unwrap();
        assert_eq!(track_remote_branch(&mine, "origin/topic").unwrap().as_deref(), Some("topic"));
        assert_eq!(git(&mine, &["rev-parse", "topic"]).unwrap(), own, "its commits are kept");

        // The branch checked out in the user's folder is moved forward there, files and all; not over their changes.
        git(&other, &["checkout", "-q", &current]).unwrap();
        std::fs::write(other.join("a.txt"), "pushed\n").unwrap();
        git(&other, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qam", "a"]).unwrap();
        git(&other, &["push", "-q", "origin", &current]).unwrap();
        let remote = format!("origin/{current}");
        assert_eq!(track_remote_branch(&mine, &remote).unwrap().as_deref(), Some(current.as_str()));
        // Git on Windows may check the file out with CRLF line endings (core.autocrlf).
        let checked_out = std::fs::read_to_string(mine.join("a.txt")).unwrap().replace("\r\n", "\n");
        assert_eq!(checked_out, "pushed\n");
        std::fs::write(other.join("a.txt"), "pushed again\n").unwrap();
        git(&other, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qam", "a"]).unwrap();
        git(&other, &["push", "-q", "origin", &current]).unwrap();
        std::fs::write(mine.join("a.txt"), "mine\n").unwrap();
        let before = git(&mine, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(track_remote_branch(&mine, &remote).unwrap().as_deref(), Some(current.as_str()));
        assert_eq!(git(&mine, &["rev-parse", "HEAD"]).unwrap(), before);
        assert_eq!(std::fs::read_to_string(mine.join("a.txt")).unwrap(), "mine\n");

        // An ignored file of the user's where the remote adds a folder: kept, and the branch is the base as it is.
        git(&mine, &["checkout", "--", "a.txt"]).unwrap();
        std::fs::write(mine.join(".git/info/exclude"), "cache\n").unwrap();
        std::fs::write(mine.join("cache"), "precious\n").unwrap();
        std::fs::create_dir(other.join("cache")).unwrap();
        std::fs::write(other.join("cache/item"), "item\n").unwrap();
        git(&other, &["add", "cache/item"]).unwrap();
        git(&other, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "cache"]).unwrap();
        git(&other, &["push", "-q", "origin", &current]).unwrap();
        assert_eq!(track_remote_branch(&mine, &remote).unwrap().as_deref(), Some(current.as_str()));
        assert_eq!(git(&mine, &["rev-parse", "HEAD"]).unwrap(), before);
        assert_eq!(std::fs::read_to_string(mine.join("cache")).unwrap(), "precious\n");

        // Being rebased in the user's folder (its HEAD detached meanwhile): not moved under the rebase.
        std::fs::remove_file(mine.join("cache")).unwrap();
        let rebase =
            ["-c", "user.name=t", "-c", "user.email=t@example.com", "rebase", "-q", "--exec", "false", "HEAD~1"];
        assert!(git(&mine, &rebase).is_err(), "stops at the failing step");
        assert!(git(&mine, &["symbolic-ref", "-q", "HEAD"]).is_err(), "detached");
        assert_eq!(track_remote_branch(&mine, &remote).unwrap().as_deref(), Some(current.as_str()));
        assert_eq!(git(&mine, &["rev-parse", &format!("refs/heads/{current}")]).unwrap(), before);
        git(&mine, &["rebase", "--abort"]).unwrap();

        // Updated along the way by a rebase of another branch (`--update-refs`): not moved under it either.
        git(&other, &["push", "-q", "origin", &format!("{current}:upd")]).unwrap();
        git(&mine, &["fetch", "-q", "origin"]).unwrap();
        assert_eq!(track_remote_branch(&mine, "origin/upd").unwrap().as_deref(), Some("upd"));
        let upd = git(&mine, &["rev-parse", "upd"]).unwrap();
        let side = dir.path().join("side");
        git(&mine, &["worktree", "add", "-q", "-b", "feat2", &side.to_string_lossy(), "upd"]).unwrap();
        commit(&side, "on feat2");
        let rebase = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "rebase",
            "-q",
            "--update-refs",
            "--exec",
            "false",
            "upd~1",
        ];
        let _ = git(&side, &rebase);
        // Git before 2.38 has no `--update-refs`: nothing to check there.
        if git(&side, &["symbolic-ref", "-q", "HEAD"]).is_err() {
            commit(&other, "pushed to upd");
            git(&other, &["push", "-q", "origin", "HEAD:upd"]).unwrap();
            assert_eq!(track_remote_branch(&mine, "origin/upd").unwrap().as_deref(), Some("upd"));
            assert_eq!(git(&mine, &["rev-parse", "upd"]).unwrap(), upd, "not moved under the rebase");
            git(&side, &["rebase", "--abort"]).unwrap();
        }

        // A local `feat` keeps git from making `feat/x`: the task starts from `origin/feat/x` itself.
        git(&other, &["push", "-q", "origin", "next:feat/x"]).unwrap();
        git(&mine, &["branch", "feat"]).unwrap();
        git(&mine, &["fetch", "-q", "origin"]).unwrap();
        assert_eq!(track_remote_branch(&mine, "origin/feat/x").unwrap(), None);
    }

    /// Git says which branches can be made side by side; asking makes none.
    #[test]
    fn branches_that_git_cant_keep_side_by_side() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        init_repo(dir.path()).unwrap();
        git(dir.path(), &["branch", "feat"]).unwrap();
        let can = |names: &[&str]| branches_can_be_made(dir.path(), names);
        assert!(can(&["topic", "fix"]));
        assert!(!can(&["topic", "topic/fix"]));
        assert!(!can(&["duolo", "duolo/0"]));
        assert!(!can(&["feat/x"]), "a local feat is in the way");
        assert!(!can(&["feat"]), "exists");
        if git(dir.path(), &["config", "core.ignorecase"]).is_ok_and(|v| v == "true") {
            assert!(!can(&["zed", "ZED"]));
        }
        let made = git(dir.path(), &["for-each-ref", "--format=%(refname:short)", "refs/heads"]).unwrap();
        assert_eq!(made.lines().filter(|b| !["feat", "main", "master"].contains(b)).count(), 0, "{made}");
    }

    #[test]
    fn remote_names_may_have_a_slash() {
        let remotes = vec!["origin".to_string(), "team/fork".to_string()];
        assert_eq!(split_remote("team/fork/feat/x", &remotes), Some(("team/fork", "feat/x")));
        assert_eq!(split_remote("origin/feat", &remotes), Some(("origin", "feat")));
        assert_eq!(split_remote("origin/", &remotes), None);
        assert_eq!(split_remote("upstream/feat", &remotes), None);
    }

    #[test]
    fn clone_at_checks_out_the_asked_revision() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("plugin");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        init_repo(&repo).unwrap();
        let first = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(repo.join("later.txt"), "later").unwrap();
        git(&repo, &["add", "."]).unwrap();
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "later"]).unwrap();
        let url = repo.to_string_lossy().into_owned();
        let at = dir.path().join("pinned");
        assert_eq!(clone_at(&url, Some(&first), &at).unwrap(), first);
        assert!(at.join("README.md").exists() && !at.join("later.txt").exists());
        let head = dir.path().join("head");
        assert_ne!(clone_at(&url, None, &head).unwrap(), first);
        assert!(head.join("later.txt").exists());
        assert!(clone_at(&url, Some("no-such-tag"), &dir.path().join("bad")).is_err());
    }

    /// Commits not in the base branch and uncommitted files (a rename counts once); (0, 0) when there are none.
    #[test]
    fn unmerged_counts_commits_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        init_repo(&repo).unwrap();
        let base = current_branch(&repo).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "feat", &base).unwrap();
        assert_eq!(unmerged(&wt, &base).unwrap(), (0, 0));
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        git(&wt, &["add", "b.txt"]).unwrap();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "b"]).unwrap();
        git(&wt, &["mv", "a.txt", "c.txt"]).unwrap();
        std::fs::write(wt.join("d.txt"), "d\n").unwrap();
        assert_eq!(unmerged(&wt, &base).unwrap(), (1, 2));
    }

    #[test]
    fn clone_progress_lines() {
        let p = |line| parse_clone_progress(line).map(|p| (p.phase, p.percent, p.detail));
        assert_eq!(p("Cloning into '/x/shop'..."), Some((ClonePhase::Connecting, None, String::new())));
        assert_eq!(p("remote: Counting objects:  12% (3/25)"), Some((ClonePhase::Preparing, Some(12), String::new())));
        assert_eq!(
            p("Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s"),
            Some((ClonePhase::Receiving, Some(45), "1.20 MiB | 2.00 MiB/s".into()))
        );
        assert_eq!(
            p("Receiving objects: 100% (1000/1000), 3.10 MiB | 2.40 MiB/s, done."),
            Some((ClonePhase::Receiving, Some(100), "3.10 MiB | 2.40 MiB/s".into()))
        );
        assert_eq!(p("Resolving deltas:  30% (3/10)"), Some((ClonePhase::Resolving, Some(30), String::new())));
        assert_eq!(p("Updating files:  80% (8/10)"), Some((ClonePhase::CheckingOut, Some(80), String::new())));
        assert_eq!(p("fatal: repository 'x' not found"), None);
    }

    /// 从另一个仓库克隆（走 file://，和网络克隆一样有进度），收到下载的进度；取消后不留下克隆了一半的目录。
    #[test]
    fn clone_reports_progress_and_can_be_cancelled() {
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        for i in 0..50 {
            std::fs::write(src.join(format!("f{i}.txt")), format!("{i}\n").repeat(200)).unwrap();
        }
        init_repo(&src).unwrap();
        let url = format!("file://{}", src.display()).replace('\\', "/");

        let dest = dir.path().join("out").join("shop");
        let mut phases = Vec::new();
        clone_with_progress(&url, &dest, &AtomicBool::new(false), |p| phases.push(p.phase)).unwrap();
        assert!(dest.join("f0.txt").exists());
        assert!(phases.contains(&ClonePhase::Receiving), "{phases:?}");

        let again = dir.path().join("out").join("again");
        let err = clone_with_progress(&url, &again, &AtomicBool::new(true), |_| {}).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::Cancelled)), "{err:#}");
        assert!(!again.exists(), "取消后不留下克隆了一半的目录");

        let missing = dir.path().join("out").join("missing");
        let err = clone_with_progress("file:///nowhere/at/all", &missing, &AtomicBool::new(false), |_| {}).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::GitFailed { .. })), "{err:#}");
        assert!(!missing.exists());
    }

    #[test]
    fn shortstat() {
        let s = parse_shortstat(" 3 files changed, 12 insertions(+), 4 deletions(-)");
        assert_eq!(s, DiffStat { files: 3, insertions: 12, deletions: 4 });
        let s = parse_shortstat(" 1 file changed, 1 deletion(-)");
        assert_eq!(s, DiffStat { files: 1, insertions: 0, deletions: 1 });
        assert!(parse_shortstat("").is_empty());
    }

    #[test]
    fn a_file_being_written_means_still_changing() {
        let busy = |detail: &str| -> anyhow::Error {
            UserError::GitFailed { command: "add -A".into(), detail: detail.into() }.into()
        };
        assert!(is_being_written(&busy("error: short read while indexing busy.txt\nfatal: updating files failed")));
        assert!(!is_being_written(&busy("error: open(\"a\"): Permission denied\nerror: unable to index file 'a'")));
        assert!(!is_being_written(&anyhow::anyhow!("short read")));
    }

    #[test]
    fn worktree_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let run = |args: &[&str]| git(&repo, args).unwrap();
        run(&["init", "-q", "-b", "main"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);

        let root = repo_root(&repo).unwrap();
        assert_eq!(current_branch(&root).unwrap(), "main");

        let wt = dir.path().join("wt/1-demo");
        add_worktree(&root, &wt, "duolo/1-demo", "main").unwrap();
        assert!(wt.join(".git").exists());
        std::fs::write(wt.join("a.txt"), "hello\n").unwrap();
        git(&wt, &["add", "a.txt"]).unwrap();
        let stat = diff_stat(&wt, "main").unwrap();
        assert_eq!(stat.files, 1);
        assert_eq!(stat.insertions, 1);

        remove_worktree(&root, &wt, true).unwrap();
        assert!(!wt.exists());
        assert_eq!(branches(&root).unwrap()[0], "main");
    }

    /// 一个仓库和它的 worktree（在 `feat` 分支上）。
    fn repo_with_worktree() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "*.log\n").unwrap();
        init_repo(&repo).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "feat", "HEAD").unwrap();
        (dir, repo, wt)
    }

    /// 基准分支合并后被删掉了：改用默认分支算改动，不报错。
    #[test]
    fn deleted_base_falls_back_to_the_default_branch() {
        let (dir, repo, _) = repo_with_worktree();
        // 默认分支叫什么看 git 的设置（CI 上是 master）。
        let main = current_branch(&repo).unwrap();
        git(&repo, &["branch", "gone"]).unwrap();
        let wt = dir.path().join("wt2");
        add_worktree(&repo, &wt, "feat2", "gone").unwrap();
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        git(&repo, &["branch", "-D", "gone"]).unwrap();
        assert_eq!(base_ref(&wt, "gone"), main);
        assert_eq!(fork_point(&wt, "gone").unwrap(), git(&repo, &["rev-parse", &main]).unwrap());
        assert_eq!(diff_stat(&wt, "gone").unwrap().files, 1);
        assert_eq!(changes::changed_files(&wt, "gone").unwrap().files.len(), 1);
    }

    #[test]
    fn snapshot_keeps_a_same_size_change_made_in_the_second_of_the_last_commit() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git(repo, &["init", "-q"]).unwrap();
        // Commit, then change the file to the same size, all within one second; the snapshot comes a second later.
        let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        while now().subsec_millis() > 100 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::fs::write(repo.join("t.txt"), "v1\n").unwrap();
        git(repo, &["add", "t.txt"]).unwrap();
        git(repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "v1"]).unwrap();
        std::fs::write(repo.join("t.txt"), "v2\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1300));
        let tree = snapshot_tree(repo).unwrap();
        assert_eq!(git(repo, &["cat-file", "-p", &format!("{tree}:t.txt")]).unwrap(), "v2");
    }

    /// A worktree's snapshots start from the real index with its files' details refreshed, kept until it changes,
    /// and still see each change, even one of the same size made right after.
    #[test]
    fn files_go_back_to_a_snapshot_and_nothing_else_does() {
        let (_dir, _repo, wt) = repo_with_worktree();
        std::fs::write(wt.join(".gitignore"), "ignored\n").unwrap();
        std::fs::write(wt.join("ignored"), "mine").unwrap();
        std::fs::write(wt.join("kept.txt"), "kept\n").unwrap();
        let then = snapshot_commit(&wt, "then").unwrap();
        let head = git(&wt, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        std::fs::remove_file(wt.join("kept.txt")).unwrap();
        std::fs::create_dir(wt.join("sub")).unwrap();
        std::fs::write(wt.join("sub/new.txt"), "new\n").unwrap();
        git(&wt, &["add", "a.txt"]).unwrap();
        let staged = git(&wt, &["diff", "--cached"]).unwrap();

        let before = restore_files(&wt, &then).unwrap();
        assert_eq!(snapshot_tree(&wt).unwrap(), git(&wt, &["rev-parse", &format!("{then}^{{tree}}")]).unwrap());
        assert!(!wt.join("sub").exists() && wt.join("kept.txt").exists());
        assert_eq!(std::fs::read_to_string(wt.join("ignored")).unwrap(), "mine");
        assert_eq!(git(&wt, &["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(git(&wt, &["diff", "--cached"]).unwrap(), staged, "the staging area is left alone");

        // And forward again, from the commit it returned.
        assert!(has_commit(&wt, &before) && !has_commit(&wt, "0123456789012345678901234567890123456789"));
        restore_files(&wt, &before).unwrap();
        // Git on Windows may write the file back with CRLF line endings (core.autocrlf).
        assert_eq!(std::fs::read_to_string(wt.join("a.txt")).unwrap().replace("\r\n", "\n"), "changed\n");
        assert!(wt.join("sub/new.txt").exists() && !wt.join("kept.txt").exists());
    }

    /// What git began to ignore since is in no commit: going back leaves it as it is.
    #[test]
    fn going_back_leaves_what_is_ignored_by_now() {
        let (_dir, _repo, wt) = repo_with_worktree();
        let write = |name: &str, text: &str| std::fs::write(wt.join(name), text).unwrap();
        // Git on Windows may write files back with CRLF line endings (core.autocrlf).
        let read = |name: &str| std::fs::read_to_string(wt.join(name)).unwrap().replace("\r\n", "\n");
        write(".env", "OLD=1\n");
        write("Name.txt", "name\n");
        write("was-file", "file\n");
        std::fs::create_dir(wt.join("out")).unwrap();
        write("out/log", "then\n");
        write("gone.txt", "gone\n");
        write("mixed", "file\n");
        let then = snapshot_commit(&wt, "then").unwrap();

        write(".gitignore", "*.log\n.env\nout\n");
        write(".env", "NEW=2\n");
        std::fs::remove_dir_all(wt.join("out")).unwrap();
        write("out", "a file now\n");
        std::fs::remove_file(wt.join("gone.txt")).unwrap();
        std::fs::rename(wt.join("Name.txt"), wt.join("name.txt")).unwrap();
        std::fs::remove_file(wt.join("was-file")).unwrap();
        std::fs::create_dir(wt.join("was-file")).unwrap();
        write("was-file/inside", "x\n");
        std::fs::remove_file(wt.join("mixed")).unwrap();
        std::fs::create_dir(wt.join("mixed")).unwrap();
        write("mixed/new", "x\n");
        write("mixed/secret.log", "mine\n");
        write("a.txt", "changed\n");

        restore_files(&wt, &then).unwrap();
        assert_eq!((read(".env"), read("out")), ("NEW=2\n".into(), "a file now\n".into()));
        assert_eq!(
            (read(".gitignore"), read("a.txt"), read("gone.txt")),
            ("*.log\n".into(), "a\n".into(), "gone\n".into())
        );
        assert_eq!((read("Name.txt"), read("was-file")), ("name\n".into(), "file\n".into()));
        assert_eq!(read("mixed/secret.log"), "mine\n");
    }

    #[test]
    fn snapshots_of_a_worktree_start_from_the_refreshed_index() {
        let (_dir, _repo, wt) = repo_with_worktree();
        let kept = || {
            let dir = git_dir(&wt).unwrap();
            let names = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
            names.filter(|name| name.starts_with(SNAPSHOT_INDEX)).collect::<Vec<_>>()
        };
        let first = snapshot_tree(&wt).unwrap();
        let refreshed = kept();
        assert_eq!(refreshed.len(), 1);
        assert_eq!(snapshot_tree(&wt).unwrap(), first);
        assert_eq!(kept(), refreshed, "the real index didn't change");
        std::fs::write(wt.join("a.txt"), "b\n").unwrap();
        let changed = snapshot_tree(&wt).unwrap();
        assert_eq!(git(&wt, &["cat-file", "-p", &format!("{changed}:a.txt")]).unwrap(), "b");
        std::fs::write(wt.join("new.txt"), "new\n").unwrap();
        assert_ne!(snapshot_tree(&wt).unwrap(), changed);
        assert_eq!(
            git(&wt, &["status", "--porcelain"]).unwrap(),
            "M a.txt\n?? new.txt",
            "the real index is left alone"
        );
        git(&wt, &["add", "new.txt"]).unwrap();
        snapshot_tree(&wt).unwrap();
        assert_eq!(kept().len(), 1);
        assert_ne!(kept(), refreshed, "made again once the real index changed");
    }

    /// A worktree whose git folder can't be written (a read-only mount, say) is snapshotted as before.
    #[cfg(unix)]
    #[test]
    fn a_snapshot_works_without_writing_the_git_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (_dir, _repo, wt) = repo_with_worktree();
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        let folder = git_dir(&wt).unwrap();
        let mode = |m| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let tree = snapshot_tree(&wt);
        mode(0o755);
        assert_eq!(git(&wt, &["cat-file", "-p", &format!("{}:a.txt", tree.unwrap())]).unwrap(), "changed");
    }

    /// A file left out of git since the last snapshot (newly ignored) is left out of the next one too.
    #[test]
    fn a_snapshot_leaves_out_what_is_ignored_now() {
        let (_dir, _repo, wt) = repo_with_worktree();
        std::fs::write(wt.join(".env"), "public\n").unwrap();
        let first = snapshot_tree(&wt).unwrap();
        assert!(git(&wt, &["cat-file", "-e", &format!("{first}:.env")]).is_ok());
        std::fs::write(wt.join(".gitignore"), "*.log\n.env\n").unwrap();
        std::fs::write(wt.join(".env"), "private\n").unwrap();
        let tree = snapshot_tree(&wt).unwrap();
        assert!(git(&wt, &["cat-file", "-e", &format!("{tree}:.env")]).is_err(), ".env is ignored now");
    }

    /// An ignored file added with `--force` since the last snapshot is in the next one.
    #[test]
    fn a_snapshot_has_what_was_force_added_since() {
        let (_dir, _repo, wt) = repo_with_worktree();
        std::fs::write(wt.join("fixture.log"), "kept\n").unwrap();
        snapshot_tree(&wt).unwrap();
        git(&wt, &["add", "-f", "fixture.log"]).unwrap();
        commit_all(&wt, "fixture").unwrap();
        let tree = snapshot_tree(&wt).unwrap();
        assert_eq!(git(&wt, &["cat-file", "-p", &format!("{tree}:fixture.log")]).unwrap(), "kept");
    }

    /// Objects only an earlier snapshot made are fair game for `git gc`; a later snapshot still has every file.
    #[test]
    fn a_snapshot_after_gc_has_every_file() {
        let (_dir, _repo, wt) = repo_with_worktree();
        std::fs::write(wt.join("new.txt"), "new\n").unwrap();
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        // Older than the indexes by more than git's racy window, so their details alone settle them.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        snapshot_tree(&wt).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        git(&wt, &["gc", "-q", "--prune=now"]).unwrap();
        let tree = snapshot_tree(&wt).unwrap();
        assert_eq!(git(&wt, &["cat-file", "-p", &format!("{tree}:new.txt")]).unwrap(), "new");
        assert_eq!(git(&wt, &["cat-file", "-p", &format!("{tree}:a.txt")]).unwrap(), "changed");
    }

    #[test]
    fn snapshot_has_every_change_and_leaves_the_worktree_alone() {
        let (dir, repo, wt) = repo_with_worktree();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "step one"])
            .unwrap();
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        std::fs::write(wt.join("staged.txt"), "staged\n").unwrap();
        git(&wt, &["add", "staged.txt"]).unwrap();
        std::fs::write(wt.join("新文件.txt"), "new\n").unwrap();
        std::fs::write(wt.join("debug.log"), "noise\n").unwrap();
        // 检出时的钩子不跑。
        let hook = repo.join(".git/hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\ntouch hook-ran\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let status = || git(&wt, &["status", "--porcelain"]).unwrap();
        let base = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        let before = (status(), git(&wt, &["rev-parse", "HEAD"]).unwrap());

        let copy = dir.path().join("snap/1-review");
        let commit = snapshot(&wt, &copy).unwrap();
        // Windows 上 git 检出时可能把换行换成 CRLF（core.autocrlf）。
        let read = |path: &Path| std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert_eq!(read(&copy.join("a.txt")), "changed\n");
        assert_eq!(read(&copy.join("新文件.txt")), "new\n");
        assert!(copy.join("staged.txt").exists() && !copy.join("debug.log").exists());
        assert!(!copy.join("hook-ran").exists());
        let diff = git(&copy, &["diff", "--name-only", &before.1]).unwrap();
        assert_eq!(diff.lines().count(), 3, "{diff}");
        assert_eq!((status(), git(&wt, &["rev-parse", "HEAD"]).unwrap()), before, "原来的没动");

        // 副本自己的分支、没有远程：在里面删分支、推送碰不到原仓库。
        assert!(copy.join(".git").is_dir());
        assert_eq!(git(&copy, &["remote"]).unwrap(), "");
        git(&copy, &["branch", "-f", "feat", "HEAD"]).unwrap();
        git(&copy, &["branch", "-D", "feat"]).unwrap();
        assert_eq!(git(&repo, &["rev-parse", "feat"]).unwrap(), before.1);

        let report = changes_report(&wt, &base, &commit).unwrap();
        assert!(report.contains("step one") && !report.contains("Duolo snapshot"), "{report}");
        assert!(report.contains("新文件.txt") && report.contains("+changed"), "{report}");

        // The next round sees what changed since this snapshot; one git no longer has is not known.
        std::fs::write(wt.join("a.txt"), "fixed\n").unwrap();
        let later = snapshot_commit(&wt, "Duolo snapshot").unwrap();
        let since = changes_since_report(&wt, &commit, &later).unwrap().unwrap();
        assert!(since.contains("+fixed") && since.contains("-changed") && !since.contains("新文件.txt"), "{since}");
        assert_eq!(changes_since_report(&wt, &"0".repeat(40), &later).unwrap(), None);
        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();

        // 审阅时被写了东西也照样删掉。
        std::fs::write(copy.join("junk.txt"), "x\n").unwrap();
        remove_snapshot(&copy).unwrap();
        assert!(!copy.exists());
        assert!(!git(&repo, &["worktree", "list"]).unwrap().contains("1-review"));
        assert_eq!(read(&wt.join("a.txt")), "changed\n");
        remove_snapshot(&copy).unwrap();
    }

    #[test]
    fn saves_uncommitted_work_before_removal() {
        let (_dir, repo, wt) = repo_with_worktree();
        assert!(is_worktree(&wt));
        assert!(!is_worktree(&repo), "主仓库不是 worktree");
        assert_eq!(save_worktree(&wt, "HEAD", "saved", "save").unwrap(), None, "没有改动就不提交");

        std::fs::write(wt.join("a.txt"), "changed\n").unwrap();
        std::fs::create_dir(wt.join("新目录")).unwrap();
        std::fs::write(wt.join("新目录/b.txt"), "new\n").unwrap();
        std::fs::write(wt.join("debug.log"), "noise\n").unwrap();
        // 提交钩子失败也不能拦住保存。
        let hook = repo.join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

        assert_eq!(save_worktree(&wt, "HEAD", "saved", "save").unwrap().as_deref(), Some("feat"));
        remove_worktree(&repo, &wt, true).unwrap();
        assert_eq!(git(&repo, &["show", "feat:a.txt"]).unwrap(), "changed");
        assert_eq!(git(&repo, &["show", "feat:新目录/b.txt"]).unwrap(), "new");
        assert!(git(&repo, &["show", "feat:debug.log"]).is_err(), "被忽略的文件不提交");
    }

    #[test]
    fn saves_commits_that_are_on_no_branch() {
        let (_dir, repo, wt) = repo_with_worktree();
        git(&wt, &["checkout", "-q", "--detach"]).unwrap();
        assert_eq!(save_worktree(&wt, "HEAD", "saved", "save").unwrap(), None, "这个提交已经在分支上");

        std::fs::write(wt.join("a.txt"), "detached\n").unwrap();
        git(&repo, &["branch", "saved"]).unwrap();
        assert_eq!(save_worktree(&wt, "HEAD", "saved", "save").unwrap().as_deref(), Some("saved-2"));
        assert_eq!(git(&repo, &["show", "saved-2:a.txt"]).unwrap(), "detached");
    }

    #[test]
    fn refuses_to_drop_nested_repositories() {
        let (_dir, _repo, wt) = repo_with_worktree();
        let nested = wt.join("vendor/lib");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("x.txt"), "x\n").unwrap();
        init_repo(&nested).unwrap();
        let err = save_worktree(&wt, "HEAD", "saved", "save").unwrap_err();
        match err.downcast_ref() {
            Some(UserError::NestedRepo { path }) => assert!(Path::new(path) == nested, "{path}"),
            _ => panic!("{err:#}"),
        }
        assert!(nested.join("x.txt").exists());
    }

    /// worktree 里的另一个仓库（有一次提交），返回它的路径。
    fn nested(wt: &Path) -> PathBuf {
        let dir = wt.join("lib");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("x.txt"), "x\n").unwrap();
        init_repo(&dir).unwrap();
        dir
    }

    fn is_nested_error(result: Result<Option<String>>) -> bool {
        matches!(result.unwrap_err().downcast_ref(), Some(UserError::NestedRepo { .. }))
    }

    #[test]
    fn refuses_nested_repository_that_is_already_committed() {
        let (_dir, _repo, wt) = repo_with_worktree();
        let lib = nested(&wt);
        commit_all(&wt, "embed").unwrap();
        assert!(is_nested_error(save_worktree(&wt, "HEAD~1", "saved", "save")), "只记了引用，内容没保存");

        // 提交已经在别处（远程分支）时可以放心删，但暂存不行。
        git(&lib, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
        assert_eq!(save_worktree(&wt, "HEAD~1", "saved", "save").unwrap(), None);
        std::fs::write(lib.join("x.txt"), "wip\n").unwrap();
        git(&lib, &["-c", "user.name=t", "-c", "user.email=t@t", "stash", "-q"]).unwrap();
        assert!(is_nested_error(save_worktree(&wt, "HEAD~1", "saved", "save")));
    }

    #[test]
    fn saves_changes_hidden_from_git_status() {
        let (_dir, repo, wt) = repo_with_worktree();
        std::fs::write(wt.join("a.txt"), "assumed\n").unwrap();
        git(&wt, &["update-index", "--assume-unchanged", "a.txt"]).unwrap();
        std::fs::write(wt.join(".gitignore"), "skipped\n").unwrap();
        git(&wt, &["update-index", "--skip-worktree", ".gitignore"]).unwrap();
        assert_eq!(save_worktree(&wt, "HEAD", "saved", "save").unwrap().as_deref(), Some("feat"));
        assert_eq!(git(&repo, &["show", "feat:a.txt"]).unwrap(), "assumed");
        assert_eq!(git(&repo, &["show", "feat:.gitignore"]).unwrap(), "skipped");
    }

    #[test]
    fn keeps_autostash_of_an_unfinished_rebase() {
        let (_dir, repo, wt) = repo_with_worktree();
        let identity = ["-c", "user.name=t", "-c", "user.email=t@t"];
        let run = |dir: &Path, args: &[&str]| git(dir, &[&identity, args].concat());
        let main = current_branch(&repo).unwrap();
        for (dir, text) in [(&repo, "theirs\n"), (&wt, "ours\n")] {
            std::fs::write(dir.join("a.txt"), text).unwrap();
            run(dir, &["commit", "-qam", "change"]).unwrap();
        }
        std::fs::write(wt.join(".gitignore"), "precious\n").unwrap();
        run(&wt, &["-c", "rebase.autoStash=true", "rebase", &main]).unwrap_err();
        for _ in 0..2 {
            save_worktree(&wt, "HEAD", "saved", "save").unwrap();
        }
        assert_eq!(git(&repo, &["stash", "list"]).unwrap().lines().count(), 1, "重试时不重复暂存");
        assert_eq!(git(&repo, &["show", "stash@{0}:.gitignore"]).unwrap(), "precious");
    }

    #[test]
    fn refuses_while_files_keep_changing() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_dir, _repo, wt) = repo_with_worktree();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (flag, log) = (stop.clone(), wt.join("busy.txt"));
        // 不停地往后追加：每两次 git 之间都有新的改动，读到的内容也不会和上次一样。
        // （先清空再写的话，机器忙时线程停在清空之后，git 两次都读到空文件，就当成没改动了。）
        let writer = std::thread::spawn(move || {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&log).unwrap();
            let mut n = 0u64;
            while !flag.load(Ordering::Relaxed) {
                n += 1;
                writeln!(file, "{n}").unwrap();
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        let result = save_worktree(&wt, "HEAD", "saved", "save");
        stop.store(true, Ordering::Relaxed);
        writer.join().unwrap();
        let err = result.unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::StillChanging { .. })), "{err:#}");
        assert!(save_worktree(&wt, "HEAD", "saved", "save").unwrap().is_some(), "停下来之后能保存");
    }

    #[test]
    fn saves_late_changes_after_moving() {
        let (_dir, repo, wt) = repo_with_worktree();
        let moved = wt.with_file_name("moved");
        std::fs::rename(&wt, &moved).unwrap();
        std::fs::write(moved.join("late.txt"), "late\n").unwrap();
        assert_eq!(save_moved_worktree(&moved, "saved", "save").unwrap().as_deref(), Some("feat"));
        remove_worktree(&repo, &wt, true).unwrap();
        assert_eq!(git(&repo, &["show", "feat:late.txt"]).unwrap(), "late");
    }

    #[test]
    fn broken_worktree_is_recognized() {
        let (_dir, repo, wt) = repo_with_worktree();
        std::fs::rename(&repo, repo.with_file_name("moved")).unwrap();
        assert!(!is_worktree(&wt));
    }

    #[test]
    fn diff_counts_only_the_tasks_own_changes() {
        let (_dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        assert!(diff_stat(&wt, &main).unwrap().is_empty());

        // 别人往基准分支上提交了三个文件：和这个任务无关。
        for name in ["x", "y", "z"] {
            std::fs::write(repo.join(name), "1\n").unwrap();
        }
        commit_all(&repo, "others").unwrap();
        assert!(diff_stat(&wt, &main).unwrap().is_empty(), "{:?}", diff_stat(&wt, &main));

        // 已提交、没提交、还没加进 git 的新文件都算；被忽略的、二进制的行数不算。
        std::fs::write(wt.join("committed.txt"), "1\n2\n").unwrap();
        commit_all(&wt, "mine").unwrap();
        std::fs::write(wt.join("a.txt"), "a\nb\n").unwrap();
        std::fs::create_dir(wt.join("new")).unwrap();
        std::fs::write(wt.join("new/文件.txt"), "1\n2\nno newline").unwrap();
        std::fs::write(wt.join("new/bin"), b"\0\n\n\n").unwrap();
        std::fs::write(wt.join("x.log"), "ignored\n").unwrap();
        let stat = diff_stat(&wt, &main).unwrap();
        assert_eq!(stat, DiffStat { files: 4, insertions: 6, deletions: 0 });

        // 合并基准分支之后，别人的改动也不算。
        git(&wt, &["add", "-A"]).unwrap();
        commit_all(&wt, "more").unwrap();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "merge", "-q", &main]).unwrap();
        assert_eq!(diff_stat(&wt, &main).unwrap().files, 4);
    }

    /// Editing files and staging them leave the stamp alone; committing, the base branch moving and fetching from
    /// any remote each change it.
    #[test]
    fn refs_stamp_changes_with_what_git_does_not_with_edits() {
        let (_dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        let stamp = || refs_stamp(&wt, &main).expect("a linked worktree has a stamp");
        let first = stamp();
        assert_eq!(diff_stat_from(&wt, &diff_origin(&wt, &main)).unwrap(), diff_stat(&wt, &main).unwrap());

        std::fs::write(wt.join("edited.txt"), "1\n").unwrap();
        assert_eq!(stamp(), first, "an edit is not something git did");

        git(&wt, &["add", "-A"]).unwrap();
        assert_eq!(stamp(), first, "staging doesn't change the count");

        commit_all(&wt, "mine").unwrap();
        let committed = stamp();
        assert_ne!(committed, first);

        std::fs::write(repo.join("other.txt"), "1\n").unwrap();
        commit_all(&repo, "others").unwrap();
        let moved = stamp();
        assert_ne!(moved, committed, "the base branch moved");

        // A remote other than origin, as when the base tracks `upstream/main`.
        git(&wt, &["fetch", "-q", &repo.display().to_string(), &main]).unwrap();
        assert_ne!(stamp(), moved, "fetched");
        assert!(refs_stamp(&repo, &main).is_some(), "the main checkout has one too");
    }

    /// The quick look sees what the stamp sees, from the same files, without reading them.
    #[test]
    fn a_glance_changes_with_what_git_does() {
        let (_dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        let paths = refs_paths(&wt, &main).expect("a linked worktree has them");
        let first = glance(&paths);
        std::fs::write(wt.join("edited.txt"), "1\n").unwrap();
        git(&wt, &["add", "-A"]).unwrap();
        assert_eq!(glance(&paths), first, "edits and staging are not looked at");
        commit_all(&wt, "mine").unwrap();
        let committed = glance(&paths);
        assert_ne!(committed, first, "a commit");
        std::fs::write(repo.join("other.txt"), "1\n").unwrap();
        commit_all(&repo, "others").unwrap();
        assert_ne!(glance(&paths), committed, "the base branch moved");
    }

    /// A task whose pull request was merged on the code host has no changes once its base was fetched.
    #[test]
    fn a_merge_on_the_remote_counts_once_its_base_is_fetched() {
        let (dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        // Without a remote there is nothing to fetch.
        assert!(MergedBase::find(&wt, &main, &main, "HEAD").unwrap().is_none());

        let host = dir.path().join("host.git");
        git(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &host.to_string_lossy()]).unwrap();
        git(&repo, &["remote", "add", "origin", &host.to_string_lossy()]).unwrap();
        git(&repo, &["fetch", "-q", "origin"]).unwrap();
        git(&repo, &["branch", "-q", &format!("--set-upstream-to=origin/{main}"), &main]).unwrap();
        std::fs::write(wt.join("mine.txt"), "1\n").unwrap();
        commit_all(&wt, "mine").unwrap();
        let head = git(&wt, &["rev-parse", "HEAD"]).unwrap();
        // Merged there, as the code host does: this repository hears nothing of it.
        git(&wt, &["push", "-q", "origin", &format!("HEAD:refs/heads/{main}")]).unwrap();
        git(&repo, &["update-ref", &format!("refs/remotes/origin/{main}"), &main]).unwrap();
        assert_eq!(diff_stat(&wt, &main).unwrap().files, 1);
        let (stamp, local) = (refs_stamp(&wt, &main), git(&repo, &["rev-parse", &main]).unwrap());

        let merged = |head: &str| MergedBase::find(&wt, &main, &main, head).unwrap().unwrap();
        assert!(merged(&head).fetch(FETCH_TIMEOUT).unwrap());
        assert!(diff_stat(&wt, &main).unwrap().is_empty());
        assert_ne!(refs_stamp(&wt, &main), stamp, "the task is counted again");
        assert_eq!(git(&repo, &["rev-parse", &main]).unwrap(), local, "the user's branch stays");

        // Went into another branch than the task's changes are counted from: a fetch wouldn't change them.
        assert!(MergedBase::find(&wt, &main, "release", &head).unwrap().is_none());
        // Squashed: what went in isn't the task's commit.
        let squashed = "0123456789012345678901234567890123456789";
        assert!(!merged(squashed).fetch(FETCH_TIMEOUT).unwrap());
        // It has the merge now: the remote isn't asked again.
        std::fs::remove_dir_all(&host).unwrap();
        assert!(merged(&head).fetch(FETCH_TIMEOUT).unwrap());
        assert!(merged(squashed).fetch(FETCH_TIMEOUT).is_err(), "asked for another");
    }

    /// Squashed, what went in isn't the task's commits: only what came after them still counts.
    #[test]
    fn a_squashed_merge_leaves_only_what_came_after_it() {
        let (dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        let host = dir.path().join("host.git");
        git(dir.path(), &["clone", "-q", "--bare", &repo.to_string_lossy(), &host.to_string_lossy()]).unwrap();
        git(&repo, &["remote", "add", "origin", &host.to_string_lossy()]).unwrap();
        git(&repo, &["fetch", "-q", "origin"]).unwrap();
        git(&repo, &["branch", "-q", &format!("--set-upstream-to=origin/{main}"), &main]).unwrap();
        let write = |dir: &Path, name: &str| {
            std::fs::write(dir.join(name), "1\n").unwrap();
            commit_all(dir, name).unwrap();
            git(dir, &["rev-parse", "HEAD"]).unwrap()
        };
        write(&wt, "mine.txt");
        // A commit made on the code host ("Update branch"), which the task's branch doesn't have.
        let local = git(&wt, &["rev-parse", "HEAD"]).unwrap();
        let tree = format!("{local}^{{tree}}");
        let there = git(&host, &["fetch", "-q", &wt.to_string_lossy(), "HEAD:refs/heads/topic"]);
        there.unwrap();
        let commit = |parent: &str, message: &str| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            git(&host, &[&who[..], &["commit-tree", "-p", parent, "-m", message, &tree]].concat()).unwrap()
        };
        let head = commit(&local, "updated there");
        git(&host, &["update-ref", "refs/heads/topic", &head]).unwrap();
        git(&host, &["update-ref", &format!("refs/heads/{main}"), &commit(&main, "squashed")]).unwrap();
        // The base has it already, so nothing else tells the count.
        git(&repo, &["fetch", "-q", "origin"]).unwrap();
        assert_eq!((diff_stat(&wt, &main).unwrap().files, unmerged(&wt, &main).unwrap()), (1, (1, 0)));

        let stamp = refs_stamp(&wt, &main);
        let merged = MergedBase::find(&wt, &main, &main, &head).unwrap().unwrap();
        assert!(!merged.fetch(FETCH_TIMEOUT).unwrap());
        assert!(diff_stat(&wt, &main).unwrap().is_empty());
        assert_eq!(unmerged(&wt, &main).unwrap(), (0, 0));
        assert_ne!(refs_stamp(&wt, &main), stamp, "the task is counted again");
        git(&wt, &["branch", "-q", "other", &local]).unwrap();
        assert_eq!(fork_point(&wt, "other").unwrap(), local, "it went into another branch");

        write(&wt, "more.txt");
        let files = || changed_files(&wt, &main).unwrap().files.into_iter().map(|f| f.path).collect::<Vec<_>>();
        assert_eq!(files(), ["more.txt"]);
        assert_eq!(unmerged(&wt, &main).unwrap(), (1, 0));

        // The base goes on and the task merges it: counted from there again, not with the base's own changes.
        git(&repo, &["merge", "-q", "--ff-only", &format!("origin/{main}")]).unwrap();
        write(&repo, "others.txt");
        let merge = ["-c", "user.name=t", "-c", "user.email=t@example.com", "merge", "-q", "--no-edit", &main];
        git(&wt, &merge).unwrap();
        assert_eq!(files(), ["more.txt"]);
    }

    /// A stamp proves nothing while a file it stamps was just written: another write could share its timestamp.
    #[test]
    fn a_stamp_settles_once_its_files_are_old_enough() {
        let (_dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        let stamp = refs_stamp(&wt, &main).unwrap();
        // Taken as its files were written: on a busy machine making the repository can take longer than RACY_WRITE.
        let stamp = RefsStamp { taken: stamp.newest.unwrap(), ..stamp };
        assert!(!stamp.settled(), "its files were just written");
        let later = RefsStamp { taken: stamp.taken + RACY_WRITE, ..stamp.clone() };
        assert!(later.settled());
        assert_eq!(later, stamp, "when it was taken doesn't count");
    }

    /// The changes are what merging into the base brings: a task based on a feature branch that merged main shows
    /// main's commits too, as merging into the feature branch would bring them; based on main, only its own.
    #[test]
    fn diff_is_what_merging_into_the_base_brings() {
        let (dir, repo, _) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        git(&repo, &["branch", "feature"]).unwrap();
        let wt = dir.path().join("wt2");
        add_worktree(&repo, &wt, "task", "feature").unwrap();
        // Then main gets someone else's changes, and the task merges main.
        for name in ["x", "y", "z"] {
            std::fs::write(repo.join(name), "1\n").unwrap();
        }
        commit_all(&repo, "others").unwrap();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "merge", "-q", &main]).unwrap();
        std::fs::write(wt.join("mine.txt"), "1\n2\n").unwrap();
        commit_all(&wt, "mine").unwrap();
        assert_eq!(diff_stat(&wt, "feature").unwrap().files, 4);
        assert_eq!(changed_files(&wt, "feature").unwrap().files.len(), 4);
        assert_eq!(diff_stat(&wt, &main).unwrap(), DiffStat { files: 1, insertions: 2, deletions: 0 });
        assert_eq!(changed_files(&wt, &main).unwrap().files.len(), 1);
    }

    /// 任务列表上的统计和改动列表一样：改名还没 `git add` 时也认得出是改名，不算成删一个、加一个。
    #[test]
    fn stat_matches_the_change_list() {
        let (dir, repo, _) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        let lines: String = (1..=50).map(|n| format!("line {n}\n")).collect();
        std::fs::write(repo.join("old.txt"), &lines).unwrap();
        commit_all(&repo, "add").unwrap();
        let wt = dir.path().join("wt2");
        add_worktree(&repo, &wt, "task", &main).unwrap();
        std::fs::rename(wt.join("old.txt"), wt.join("new.txt")).unwrap();
        std::fs::write(wt.join("big.txt"), "x\n".repeat(600_000)).unwrap();
        let stat = diff_stat(&wt, &main).unwrap();
        let changes = changed_files(&wt, &main).unwrap();
        let sum = |f: fn(&FileChange) -> u32| changes.files.iter().map(f).sum::<u32>();
        assert_eq!(
            (stat.files as usize, stat.insertions, stat.deletions),
            (changes.files.len(), sum(|f| f.insertions), sum(|f| f.deletions))
        );
        assert_eq!(
            stat,
            DiffStat { files: 2, insertions: 600_000, deletions: 0 },
            "改名的 50 行不算，1MB 以上的新文件照算"
        );
    }

    #[test]
    fn diff_ignores_changes_merged_from_the_remote() {
        let (dir, repo, wt) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        // 远程的 main 比本地的新，任务合并了远程的。
        let remote = dir.path().join("remote");
        clone(repo.to_str().unwrap(), &remote).unwrap();
        std::fs::write(remote.join("theirs"), "1\n").unwrap();
        commit_all(&remote, "theirs").unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["fetch", "-q", "origin"]).unwrap();
        git(&repo, &["branch", "-q", "--set-upstream-to", &format!("origin/{main}"), &main]).unwrap();
        git(&wt, &["merge", "-q", &format!("origin/{main}")]).unwrap();
        assert!(diff_stat(&wt, &main).unwrap().is_empty());
    }

    #[test]
    fn branch_names() {
        let dir = tempfile::tempdir().unwrap();
        init_repo(dir.path()).unwrap();
        assert!(is_repo_root(dir.path()));
        assert!(is_valid_branch_name(dir.path(), "feat/order-csv"));
        assert!(!is_valid_branch_name(dir.path(), "bad name"));
        assert!(!is_valid_branch_name(dir.path(), "-x"));
        let current = current_branch(dir.path()).unwrap();
        assert!(branch_exists(dir.path(), &current));
        assert!(!branch_exists(dir.path(), "feat/nope"));
    }

    #[test]
    fn init_plain_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.md"), "hi\n").unwrap();
        init_repo(dir.path()).unwrap();
        assert!(repo_root(dir.path()).is_ok());
        assert_eq!(git(dir.path(), &["ls-files"]).unwrap(), "notes.md");
    }

    #[test]
    fn finds_repos_two_levels_down() {
        let dir = tempfile::tempdir().unwrap();
        for repo in ["shop", "org/api", "org/deep/too-deep"] {
            std::fs::create_dir_all(dir.path().join(repo).join(".git")).unwrap();
        }
        std::fs::create_dir_all(dir.path().join(".hidden/.git")).unwrap();
        // 别的仓库的 worktree：`.git` 是一个文件。
        std::fs::create_dir_all(dir.path().join("shop-feature")).unwrap();
        std::fs::write(dir.path().join("shop-feature/.git"), "gitdir: ../shop/.git/worktrees/x\n").unwrap();
        // 同一个目录用两个路径传进来（别名），只算一次。
        let alias = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path(), alias.path().join("same")).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(dir.path(), alias.path().join("same")).unwrap();
        let roots = [dir.path().to_path_buf(), alias.path().join("same")];
        let mut found: Vec<_> = find_repos(&roots, 10)
            .into_iter()
            .map(|p| p.strip_prefix(dir.path()).unwrap().display().to_string().replace('\\', "/"))
            .collect();
        found.sort();
        assert_eq!(found, ["org/api", "shop"]);
    }

    #[test]
    fn name_from_url() {
        assert_eq!(repo_name_from_url("git@github.com:a/shop.git").as_deref(), Some("shop"));
        assert_eq!(repo_name_from_url("https://github.com/a/shop/").as_deref(), Some("shop"));
        assert_eq!(repo_name_from_url("").as_deref(), None);
    }
}
