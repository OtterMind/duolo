//! 对 git 命令行的薄封装：仓库定位、worktree 管理、改动统计。
//!
//! 写操作统一走 `git` 命令行而不是自己实现，行为和用户手动操作完全一致。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use duolo_core::UserError;

mod include;
pub use include::{build_dirs, copy_ignored, ignored_to_copy, INCLUDE_FILE};
mod changes;
mod github;
mod merge;

pub use changes::{
    changed_files, diff_text, file_diff, ChangeKind, Changes, DiffLine, FileChange, FileDiff, Hunk, LineKind,
};
pub use github::{
    create_pull_request, github_repo, pr_target, Gh, GitHubRepo, PrTarget, PullRequest, PullRequestDraft,
};
pub use merge::{commit_changes, merge_into_base, Merged};

use duolo_core::github::REPO_VARS;

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_with(dir, args, &[])
}

/// 带上环境变量运行 git（在 [`REPO_VARS`] 去掉之后设置）。
fn git_with(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    git_raw(dir, args, env).map(|out| out.trim().to_string())
}

/// 和 [`git_with`] 一样，但输出原样返回（不去掉首尾的空白）：diff 的最后一行可能就是一个空格，文件名也可能以空格结尾。
fn git_raw(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    let mut cmd = duolo_core::process::command("git");
    cmd.arg("-C").arg(dir).args(args);
    for var in REPO_VARS {
        cmd.env_remove(var);
    }
    cmd.envs(env.iter().copied());
    let output = cmd.output().map_err(|_| UserError::GitMissing)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(UserError::GitFailed { command: args.join(" "), detail }.into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 返回包含 `path` 的仓库根目录。
pub fn repo_root(path: &Path) -> Result<PathBuf> {
    git(path, &["rev-parse", "--show-toplevel"])
        .map(|root| duolo_core::paths::native(PathBuf::from(root)))
        .map_err(|_| UserError::NotGitRepo { path: path.display().to_string() }.into())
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
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetches the remotes' branches (`git fetch --all --prune`), never asking for a password. Takes seconds and needs the
/// network: never while holding the engine's lock. Given up after [`FETCH_TIMEOUT`].
pub fn fetch_branches(root: &Path) -> Result<()> {
    git_within(root, &["fetch", "--quiet", "--all", "--prune", "--no-tags"], FETCH_TIMEOUT)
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
    let mut cmd = duolo_core::process::command("git");
    cmd.arg("-C").arg(root).args(["update-ref", "--stdin"]);
    for var in REPO_VARS {
        cmd.env_remove(var);
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return false };
    if let Some(mut stdin) = child.stdin.take() {
        // Refused part-way, git stops reading: the status says so.
        let _ = std::io::Write::write_all(&mut stdin, input.as_bytes());
    }
    child.wait().is_ok_and(|status| status.success())
}

/// Runs git that talks to a remote: never asking for a password, and ended with all it started after `timeout`.
fn git_within(dir: &Path, args: &[&str], timeout: std::time::Duration) -> Result<()> {
    let mut cmd = duolo_core::process::command("git");
    cmd.arg("-C").arg(dir).args(args);
    for var in REPO_VARS {
        cmd.env_remove(var);
    }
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
    git(parent, &["clone", "-q", url, dest_str])?;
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
    let mut cmd = duolo_core::process::command("git");
    cmd.arg("-C").arg(parent).args(["clone", "--progress", url]).arg(dest);
    for var in REPO_VARS {
        cmd.env_remove(var);
    }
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

/// 基于 `base` 新建分支 `branch`，并在 `path` 创建 worktree。
pub fn add_worktree(root: &Path, path: &Path, branch: &str, base: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let path_str = path.to_str().context("worktree path is not valid UTF-8")?;
    git(root, &["worktree", "add", "-b", branch, path_str, base])?;
    Ok(())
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
    let temp = tempfile::Builder::new().prefix("duolo-index").tempdir().context("cannot create a temporary index")?;
    let index = temp.path().join("index");
    // 从现在的暂存区开始，git 已经算好的文件信息不用重算。
    let current = worktree.join(git(worktree, &["rev-parse", "--git-path", "index"])?);
    if std::fs::copy(&current, &index).is_ok() {
        // Keep the index's own time: git rechecks a file written in the same second as the index was ("racily
        // clean"), and a copy stamped now would let a same-size change made in that second pass as unchanged.
        if let Ok(modified) = std::fs::metadata(&current).and_then(|m| m.modified()) {
            let _ = std::fs::File::options().write(true).open(&index).and_then(|f| f.set_modified(modified));
        }
    }
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    git_with(worktree, &["add", "-A"], &env)?;
    git_with(worktree, &["write-tree"], &env)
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

/// 任务从 `base` 分出来的那个提交：任务的改动都相对它算。`base` 之后的新提交是别人的，不算进来；
/// 任务合并过 `base`（或它的远程分支）的话，是最近一次合并的位置。
///
/// 仓库的默认分支（main）也算上：从功能分支建的任务后来合进了 main 的话，合进来的是别人已经合到 main 的改动，
/// 不是任务自己的，提 PR 到 main 时也不在里面。几个分支里取离任务最近的分叉点。
pub fn fork_point(worktree: &Path, base: &str) -> Result<String> {
    let base = base_ref(worktree, base);
    // 任务合并的往往是远程的 main，本地的 main 可能还是旧的，两个都要看。
    let upstream = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("{base}@{{upstream}}")]).ok();
    let mut refs = vec![base];
    refs.extend(upstream);
    for name in default_branches(worktree) {
        if !refs.contains(&name) {
            refs.push(name);
        }
    }
    let mut args = vec!["merge-base", "HEAD"];
    args.extend(refs.iter().map(String::as_str));
    git(worktree, &args)
}

/// 仓库的默认分支：本地的和远程的（`origin/HEAD` 指的，或者 main / master）里存在的那些。
fn default_branches(worktree: &Path) -> Vec<String> {
    let remote = git(worktree, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).ok();
    let local = remote.as_deref().and_then(|r| r.strip_prefix("origin/")).map(String::from);
    let mut names: Vec<String> = Vec::new();
    for name in
        remote.into_iter().chain(local).chain(["main", "master", "origin/main", "origin/master"].map(String::from))
    {
        if !names.contains(&name) && ref_exists(worktree, &name) {
            names.push(name);
        }
    }
    names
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

/// How many commits on the branch aren't in `base` yet, and how many files are uncommitted (modified or new, not ignored).
/// When both are 0, archiving loses nothing.
pub fn unmerged(worktree: &Path, base: &str) -> Result<(u32, u32)> {
    let range = format!("{}..HEAD", base_ref(worktree, base));
    let commits = git(worktree, &["rev-list", "--count", &range])?.parse().unwrap_or(0);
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

/// 任务相对 `base` 的改动统计，包括没提交的修改和还没加进 git 的新文件。和改动列表
/// （[`changed_files`]）同一个算法：相对同一个提交、比到 worktree 现在的样子、认得出改名，两处的数一样。
pub fn diff_stat(worktree: &Path, base: &str) -> Result<DiffStat> {
    // 没有共同的提交（例如任务新建了孤立分支）时直接和 base 比。
    let from = fork_point(worktree, base).unwrap_or_else(|_| base_ref(worktree, base));
    let to = snapshot_tree(worktree)?;
    let args = ["-c", "core.quotePath=false", "diff", "--no-ext-diff", "--shortstat", "--find-renames", &from, &to];
    Ok(parse_shortstat(&git(worktree, &args)?))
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
        assert_eq!(std::fs::read_to_string(mine.join("a.txt")).unwrap(), "pushed\n");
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

    /// 从功能分支建的任务后来合进了 main：main 上别人的改动不算，只算任务自己的（和提 PR 到 main 时一样）。
    #[test]
    fn diff_ignores_main_merged_into_a_task_from_a_feature_branch() {
        let (dir, repo, _) = repo_with_worktree();
        let main = current_branch(&repo).unwrap();
        git(&repo, &["branch", "feature"]).unwrap();
        let wt = dir.path().join("wt2");
        add_worktree(&repo, &wt, "task", "feature").unwrap();
        // 之后 main 上有了别人的改动，任务把 main 合了进来。
        for name in ["x", "y", "z"] {
            std::fs::write(repo.join(name), "1\n").unwrap();
        }
        commit_all(&repo, "others").unwrap();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "merge", "-q", &main]).unwrap();
        assert!(diff_stat(&wt, "feature").unwrap().is_empty(), "{:?}", diff_stat(&wt, "feature"));
        std::fs::write(wt.join("mine.txt"), "1\n2\n").unwrap();
        commit_all(&wt, "mine").unwrap();
        assert_eq!(diff_stat(&wt, "feature").unwrap(), DiffStat { files: 1, insertions: 2, deletions: 0 });
        assert_eq!(changed_files(&wt, "feature").unwrap().files.len(), 1);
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
