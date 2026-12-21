//! 把任务的分支合并进基准分支。
//!
//! 基准分支一般检出在用户自己的工作目录（主 worktree）里，那里的文件是用户的，所以先把所有可能弄丢东西的情况
//! 都查一遍，有一项不行就什么都不做、告诉用户：工作目录有没提交的改动、正在合并或 rebase、合并会盖掉
//! 没加进 git（或被忽略）的文件、会有冲突；不能快进时先问用户要不要建合并提交。
//! 基准分支没有检出在任何地方时，不碰任何工作目录，直接在 git 里算好合并结果再移动分支。

use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_core::UserError;

use super::{git, git_raw, identity, nested_changes};

/// 合并的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub base: String,
    /// 合并后基准分支指向的提交。
    pub commit: String,
    /// 快进（基准分支直接移到任务的提交上），否则建了一个合并提交。
    pub fast_forward: bool,
    /// 基准分支检出在哪个工作目录（文件跟着更新了）；没检出时为 None。
    pub worktree: Option<PathBuf>,
}

/// 提交任务里没提交的改动（包括新文件），用用户确认过的提交信息。没有改动时返回 false。
/// 这是用户要的提交，照常运行钩子、签名；钩子拦下时报错，改动原样留着。
pub fn commit_changes(worktree: &Path, message: &str) -> Result<bool> {
    // 嵌套仓库只会记下一个提交号，合并过去别人拿不到里面的内容。
    if let Some(path) = nested_changes(worktree)? {
        return Err(UserError::NestedRepo { path: path.display().to_string() }.into());
    }
    git(worktree, &["-c", "add.ignoreErrors=false", "add", "-A"])?;
    if git(worktree, &["diff", "--cached", "--quiet"]).is_ok() {
        return Ok(false);
    }
    let mut args = identity(worktree);
    args.extend(["commit", "-q", "-m", message]);
    git(worktree, &args)?;
    Ok(true)
}

/// 运行 git，返回是否成功和标准输出（`merge-tree` 有冲突时以 1 退出，冲突的文件在标准输出里）。
fn git_status(dir: &Path, args: &[&str]) -> Result<(Option<i32>, String)> {
    let mut cmd = crate::git_command();
    cmd.arg("-C").arg(dir).args(args);
    let output = cmd.output().map_err(|_| UserError::GitMissing)?;
    let code = output.status.code();
    if !matches!(code, Some(0 | 1)) {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(UserError::GitFailed { command: args.join(" "), detail }.into());
    }
    Ok((code, String::from_utf8_lossy(&output.stdout).into_owned()))
}

/// The working folder (`git worktree list --porcelain`) that has `branch` checked out, or is rebasing it: its HEAD is
/// detached meanwhile, and the rebase moves the branch when it ends, the one it rebases (`head-name`) and those it
/// updates along the way (`--update-refs`), each only from the commit it was at.
fn checked_out_at(dir: &Path, branch: &str) -> Result<Option<PathBuf>> {
    let wanted = format!("branch refs/heads/{branch}");
    let full = format!("refs/heads/{branch}");
    let list = git(dir, &["worktree", "list", "--porcelain"])?;
    Ok(list.split("\n\n").find_map(|record| {
        let mut lines = record.lines();
        let path = duolo_core::paths::native(PathBuf::from(lines.next()?.strip_prefix("worktree ")?));
        let rest: Vec<&str> = lines.collect();
        let rebasing = || {
            ["rebase-merge/head-name", "rebase-apply/head-name", "rebase-merge/update-refs"].iter().any(|name| {
                git(&path, &["rev-parse", "--git-path", name])
                    .ok()
                    .and_then(|at| std::fs::read_to_string(path.join(at)).ok())
                    .is_some_and(|text| text.lines().any(|line| line.trim() == full))
            })
        };
        (rest.contains(&wanted.as_str()) || (rest.contains(&"detached") && rebasing())).then_some(path)
    }))
}

/// 工作目录正在做到一半的事（合并、rebase、cherry-pick、revert）。
fn operation_in_progress(dir: &Path) -> Result<bool> {
    for name in ["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        if dir.join(git(dir, &["rev-parse", "--git-path", name])?).exists() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `-z` 输出的路径列表。
fn paths(out: &str) -> Vec<String> {
    out.split('\0').filter(|p| !p.is_empty()).map(String::from).collect()
}

/// Moves the local branch `branch` forward to `to` when it is behind it. Checked out somewhere, it is fast-forwarded
/// there, only when nothing of the user's there would be lost ([`check_target`]); not checked out, only the branch
/// moves (and only from where it was read). An error, with the branch left as it is, when it has commits `to` hasn't
/// or can't be moved safely.
pub(crate) fn fast_forward(root: &Path, branch: &str, to: &str) -> Result<()> {
    let old = git(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}^{{commit}}")])?;
    let new = git(root, &["rev-parse", "--verify", "--quiet", &format!("{to}^{{commit}}")])?;
    if old == new {
        return Ok(());
    }
    if git(root, &["merge-base", "--is-ancestor", &old, &new]).is_err() {
        anyhow::bail!("{branch} has commits of its own");
    }
    match checked_out_at(root, branch)? {
        Some(target) => {
            check_target(&target, &old, &new)?;
            git(&target, &["merge", "--ff-only", "--no-overwrite-ignore", "-q", &new])?;
        }
        None => {
            let message = format!("fast-forward to {to}");
            git(root, &["update-ref", "-m", &message, &format!("refs/heads/{branch}"), &new, &old])?;
        }
    }
    Ok(())
}

/// 合并前在检出着基准分支的工作目录里查一遍，有会弄丢用户东西的情况就报错。
/// `old` 是基准分支现在的提交，`head` 是要合并进来的。
fn check_target(target: &Path, old: &str, head: &str) -> Result<()> {
    let at = || target.display().to_string();
    if !target.is_dir() {
        return Err(UserError::MergeBaseBusy { path: at() }.into());
    }
    if operation_in_progress(target)? {
        return Err(UserError::MergeBaseBusy { path: at() }.into());
    }
    // 已经加进 git 的文件有改动（暂存的、没暂存的）：合并会和它们搅在一起，冲突了也分不开。
    if !git(target, &["status", "--porcelain", "--untracked-files=no", "--ignore-submodules=none"])?.is_empty() {
        return Err(UserError::MergeBaseDirty { path: at() }.into());
    }
    let touched = paths(&git_raw(target, &["diff", "--name-only", "--no-renames", "-z", old, head], &[])?);
    // 用 assume-unchanged / skip-worktree 藏起来的改动 git status 看不到，合并时会被直接盖掉。
    let listed = git_raw(target, &["ls-files", "-v", "-z"], &[])?;
    let hidden = listed
        .split('\0')
        .filter(|e| e.len() > 2)
        .filter(|e| e.as_bytes()[0].is_ascii_lowercase() || e.as_bytes()[0] == b'S')
        .any(|e| touched.iter().any(|t| *t == e[2..]) && target.join(&e[2..]).symlink_metadata().is_ok());
    if hidden {
        return Err(UserError::MergeBaseDirty { path: at() }.into());
    }
    // 合并要新建的文件在工作目录里已经有了（没加进 git 的，或者被忽略的，例如 `.env`）：git 会盖掉被忽略的。
    let added =
        paths(&git_raw(target, &["diff", "--name-only", "--no-renames", "--diff-filter=A", "-z", old, head], &[])?);
    let blocking: Vec<String> =
        added.into_iter().filter(|p| target.join(p).symlink_metadata().is_ok()).take(5).collect();
    if !blocking.is_empty() {
        return Err(UserError::MergeWouldOverwrite { path: at(), files: blocking.join(", ") }.into());
    }
    Ok(())
}

/// What merging the task's branch into `base` would do now, for the merge button: whether there is anything to
/// merge, and which files would conflict. Changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeCheck {
    /// Commits on the task's branch that `base` doesn't have.
    pub ahead: bool,
    /// Changes not committed yet; merging commits them first.
    pub uncommitted: bool,
    /// Files both sides changed in ways git can't combine (at most [`CONFLICTS_SHOWN`]). Uncommitted changes are
    /// not part of this: they are committed only when the user merges.
    pub conflicts: Vec<String>,
    /// The repository has a remote to push the merge to (`git remote` lists one).
    pub has_remote: bool,
}

/// How many conflicting files a check lists.
pub const CONFLICTS_SHOWN: usize = 20;

/// See [`MergeCheck`]. A few local git commands, no network; run it without the engine's lock.
pub fn merge_check(worktree: &Path, base: &str) -> Result<MergeCheck> {
    let uncommitted = !git_raw(worktree, &["status", "--porcelain", "-z", "--untracked-files=normal"], &[])?.is_empty();
    let Ok(old) = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{base}^{{commit}}")]) else {
        return Err(UserError::MergeBaseMissing { base: base.to_string() }.into());
    };
    let head = git(worktree, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let is_ancestor = |a: &str, b: &str| git(worktree, &["merge-base", "--is-ancestor", a, b]).is_ok();
    let ahead = !is_ancestor(&head, &old);
    let mut conflicts = Vec::new();
    if ahead && !is_ancestor(&old, &head) {
        let (code, out) =
            git_status(worktree, &["merge-tree", "--write-tree", "--name-only", "--no-messages", &old, &head])?;
        if code != Some(0) {
            // The first line is the tree written; the conflicting files follow.
            conflicts = out
                .lines()
                .skip(1)
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(CONFLICTS_SHOWN)
                .map(String::from)
                .collect();
        }
    }
    let has_remote = !git(worktree, &["remote"])?.trim().is_empty();
    Ok(MergeCheck { ahead, uncommitted, conflicts, has_remote })
}

/// 把 `worktree` 当前的提交合并进基准分支 `base`（本地分支）。worktree 里还有没提交的改动时报错，
/// 先用 [`commit_changes`] 提交。不能快进时，`merge_commit` 为 true 才建合并提交，否则报 `mergeNotFastForward`。
/// 任何检查没通过都不改任何东西。
pub fn merge_into_base(worktree: &Path, base: &str, merge_commit: bool) -> Result<Merged> {
    let plan = plan_merge(worktree, base, merge_commit)?;
    run_merge(worktree, base, plan)
}

/// Checks everything [`merge_into_base`] checks, changing nothing: a task of several repositories checks them all
/// before merging any.
pub fn check_merge(worktree: &Path, base: &str, merge_commit: bool) -> Result<()> {
    plan_merge(worktree, base, merge_commit).map(|_| ())
}

/// What [`merge_into_base`] found it can do.
struct MergePlan {
    old: String,
    head: String,
    name: String,
    fast_forward: bool,
    /// The merged tree when it is not a fast-forward.
    tree: Option<String>,
    /// The worktree the base is checked out in, checked.
    target: Option<PathBuf>,
}

fn plan_merge(worktree: &Path, base: &str, merge_commit: bool) -> Result<MergePlan> {
    if !git_raw(worktree, &["status", "--porcelain", "-z", "--untracked-files=normal"], &[])?.is_empty() {
        return Err(UserError::MergeUncommitted.into());
    }
    let Ok(old) = git(worktree, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{base}^{{commit}}")]) else {
        return Err(UserError::MergeBaseMissing { base: base.to_string() }.into());
    };
    let head = git(worktree, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let name =
        git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).unwrap_or_else(|_| head[..12].to_string());
    let is_ancestor = |a: &str, b: &str| git(worktree, &["merge-base", "--is-ancestor", a, b]).is_ok();
    if is_ancestor(&head, &old) {
        return Err(UserError::NothingToMerge { base: base.to_string() }.into());
    }
    let fast_forward = is_ancestor(&old, &head);
    if !fast_forward && !merge_commit {
        return Err(UserError::MergeNotFastForward { base: base.to_string() }.into());
    }
    // 先在 git 里试着合并一次（不碰任何工作目录），有冲突就停下。
    let mut tree = None;
    if !fast_forward {
        let (code, out) =
            git_status(worktree, &["merge-tree", "--write-tree", "--name-only", "--no-messages", &old, &head])?;
        let mut lines = out.lines();
        let written = lines.next().unwrap_or_default().trim().to_string();
        if code != Some(0) {
            let files: Vec<&str> = lines.map(str::trim).filter(|l| !l.is_empty()).take(5).collect();
            return Err(UserError::MergeConflict { base: base.to_string(), files: files.join(", ") }.into());
        }
        tree = Some(written);
    }
    let target = checked_out_at(worktree, base)?;
    if let Some(target) = &target {
        check_target(target, &old, &head)?;
    }
    Ok(MergePlan { old, head, name, fast_forward, tree, target })
}

fn run_merge(worktree: &Path, base: &str, plan: MergePlan) -> Result<Merged> {
    let MergePlan { old, head, name, fast_forward, tree, target } = plan;
    let message = format!("Merge branch '{name}' into {base}");
    let commit = match &target {
        Some(target) => {
            let mut args = identity(target);
            if fast_forward {
                args.extend(["merge", "--ff-only", "--no-overwrite-ignore", "--no-edit", "-q", &head]);
            } else {
                args.extend(["merge", "--no-ff", "--no-overwrite-ignore", "--no-edit", "-q", "-m", &message, &head]);
            }
            if let Err(err) = git(target, &args) {
                // 前面查过工作目录是干净的，退回去不会丢东西。
                if target.join(git(target, &["rev-parse", "--git-path", "MERGE_HEAD"])?).exists() {
                    let _ = git(target, &["merge", "--abort"]);
                }
                return Err(err);
            }
            git(target, &["rev-parse", "HEAD"])?
        }
        None => {
            let new = match &tree {
                None => head.clone(),
                Some(tree) => {
                    let mut args = identity(worktree);
                    args.extend(["commit-tree", tree, "-p", &old, "-p", &head, "-m", &message]);
                    git(worktree, &args)?
                }
            };
            // 带上原来的值：这期间基准分支被别人移动过就失败，不覆盖。
            git(worktree, &["update-ref", "-m", &message, &format!("refs/heads/{base}"), &new, &old])?;
            new
        }
    };
    Ok(Merged { base: base.to_string(), commit, fast_forward, worktree: target })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{add_worktree, commit_all, current_branch, init_repo};

    /// 一个仓库（主 worktree 检出着基准分支）和任务的 worktree（`feat` 分支），返回基准分支名。
    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "*.env\n").unwrap();
        init_repo(&repo).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "feat", "HEAD").unwrap();
        let base = current_branch(&repo).unwrap();
        (dir, repo, wt, base)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
    }

    fn code(err: &anyhow::Error) -> &'static str {
        err.downcast_ref::<UserError>().map_or("internal", UserError::code)
    }

    #[test]
    fn commits_then_fast_forwards_the_users_checkout() {
        let (_dir, repo, wt, base) = setup();
        let err = merge_into_base(&wt, &base, false).unwrap_err();
        assert_eq!(code(&err), "nothingToMerge");

        std::fs::write(wt.join("b.txt"), "new\n").unwrap();
        assert_eq!(code(&merge_into_base(&wt, &base, false).unwrap_err()), "mergeUncommitted");
        assert!(commit_changes(&wt, "Add b").unwrap());
        assert!(!commit_changes(&wt, "Add b").unwrap(), "没有改动就不提交");
        assert_eq!(git(&wt, &["log", "-1", "--format=%s"]).unwrap(), "Add b");

        // 主 worktree 里没加进 git 的文件不影响（不是合并要新建的）。
        std::fs::write(repo.join("notes.md"), "mine\n").unwrap();
        let merged = merge_into_base(&wt, &base, false).unwrap();
        assert!(merged.fast_forward);
        assert_eq!(
            merged.worktree.as_deref().map(std::fs::canonicalize).unwrap().unwrap(),
            repo.canonicalize().unwrap()
        );
        assert_eq!(read(&repo.join("b.txt")), "new\n", "用户的工作目录跟着更新");
        assert_eq!(read(&repo.join("notes.md")), "mine\n");
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), git(&wt, &["rev-parse", "HEAD"]).unwrap());
        assert_eq!(code(&merge_into_base(&wt, &base, false).unwrap_err()), "nothingToMerge");
    }

    #[test]
    fn stops_when_the_users_checkout_is_not_safe() {
        let (_dir, repo, wt, base) = setup();
        std::fs::write(wt.join("a.txt"), "task\n").unwrap();
        std::fs::write(wt.join("secret.env"), "from task\n").unwrap();
        git(&wt, &["add", "-f", "secret.env"]).unwrap();
        commit_changes(&wt, "Task").unwrap();
        let before = git(&repo, &["rev-parse", "HEAD"]).unwrap();

        // 没提交的改动。
        std::fs::write(repo.join("a.txt"), "user's work\n").unwrap();
        assert_eq!(code(&merge_into_base(&wt, &base, false).unwrap_err()), "mergeBaseDirty");
        assert_eq!(read(&repo.join("a.txt")), "user's work\n");
        git(&repo, &["checkout", "--", "a.txt"]).unwrap();

        // 藏起来的改动。
        std::fs::write(repo.join("a.txt"), "hidden\n").unwrap();
        git(&repo, &["update-index", "--assume-unchanged", "a.txt"]).unwrap();
        assert_eq!(code(&merge_into_base(&wt, &base, false).unwrap_err()), "mergeBaseDirty");
        git(&repo, &["update-index", "--no-assume-unchanged", "a.txt"]).unwrap();
        git(&repo, &["checkout", "--", "a.txt"]).unwrap();

        // 被忽略的文件会被合并盖掉。
        std::fs::write(repo.join("secret.env"), "user's secret\n").unwrap();
        let err = merge_into_base(&wt, &base, false).unwrap_err();
        assert_eq!(code(&err), "mergeWouldOverwrite", "{err:#}");
        assert_eq!(read(&repo.join("secret.env")), "user's secret\n");
        std::fs::remove_file(repo.join("secret.env")).unwrap();

        // 正在合并别的东西。
        let merge_head = repo.join(".git/MERGE_HEAD");
        std::fs::write(&merge_head, format!("{before}\n")).unwrap();
        assert_eq!(code(&merge_into_base(&wt, &base, false).unwrap_err()), "mergeBaseBusy");
        std::fs::remove_file(merge_head).unwrap();

        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), before, "上面都没动基准分支");
        assert!(merge_into_base(&wt, &base, false).unwrap().fast_forward);
        assert_eq!(read(&repo.join("secret.env")), "from task\n");
    }

    #[test]
    fn asks_before_a_merge_commit_and_stops_on_conflicts() {
        let (_dir, repo, wt, base) = setup();
        std::fs::write(wt.join("b.txt"), "task\n").unwrap();
        commit_changes(&wt, "Task").unwrap();
        // 用户在基准分支上又提交了别的。
        std::fs::write(repo.join("c.txt"), "user\n").unwrap();
        commit_all(&repo, "User").unwrap();

        assert_eq!(code(&merge_into_base(&wt, &base, false).unwrap_err()), "mergeNotFastForward");
        let merged = merge_into_base(&wt, &base, true).unwrap();
        assert!(!merged.fast_forward);
        assert_eq!(git(&repo, &["rev-list", "--count", "--merges", "HEAD"]).unwrap(), "1");
        assert!(repo.join("b.txt").exists() && repo.join("c.txt").exists());
        assert_eq!(git(&repo, &["status", "--porcelain"]).unwrap(), "");

        // 两边改了同一行：有冲突，什么都不动。
        std::fs::write(wt.join("a.txt"), "task\n").unwrap();
        commit_changes(&wt, "Task a").unwrap();
        std::fs::write(repo.join("a.txt"), "user\n").unwrap();
        commit_all(&repo, "User a").unwrap();
        let before = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        let err = merge_into_base(&wt, &base, true).unwrap_err();
        match err.downcast_ref() {
            Some(UserError::MergeConflict { files, .. }) => assert_eq!(files, "a.txt"),
            _ => panic!("{err:#}"),
        }
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), before);
        assert_eq!(git(&repo, &["status", "--porcelain"]).unwrap(), "");
        assert!(!repo.join(".git/MERGE_HEAD").exists());
    }

    #[test]
    fn checks_what_a_merge_would_do_without_changing_anything() {
        let (_dir, repo, wt, base) = setup();
        let check = merge_check(&wt, &base).unwrap();
        let nothing = MergeCheck { ahead: false, uncommitted: false, conflicts: vec![], has_remote: false };
        assert_eq!(check, nothing, "no remote: nothing to push the merge to");

        std::fs::write(wt.join("a.txt"), "task\n").unwrap();
        assert!(merge_check(&wt, &base).unwrap().uncommitted);
        commit_changes(&wt, "Task a").unwrap();
        assert_eq!(merge_check(&wt, &base).unwrap(), MergeCheck { ahead: true, ..nothing.clone() });
        git(&repo, &["remote", "add", "origin", "https://example.com/shop.git"]).unwrap();
        assert!(merge_check(&wt, &base).unwrap().has_remote);

        // The same line changed on the base: a conflict, and the base is left as it was.
        std::fs::write(repo.join("a.txt"), "user\n").unwrap();
        commit_all(&repo, "User a").unwrap();
        let before = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(merge_check(&wt, &base).unwrap().conflicts, vec!["a.txt".to_string()]);
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), before);
        assert_eq!(git(&repo, &["status", "--porcelain"]).unwrap(), "");

        assert_eq!(code(&merge_check(&wt, "missing").unwrap_err()), "mergeBaseMissing");
    }

    #[test]
    fn merges_a_base_that_is_not_checked_out_without_touching_any_folder() {
        let (_dir, repo, wt, base) = setup();
        // 用户的工作目录换到别的分支上：基准分支没有检出在任何地方。
        git(&repo, &["checkout", "-q", "-b", "other"]).unwrap();
        std::fs::write(repo.join("a.txt"), "user's work\n").unwrap();
        std::fs::write(wt.join("b.txt"), "task\n").unwrap();
        commit_changes(&wt, "Task").unwrap();
        let merged = merge_into_base(&wt, &base, false).unwrap();
        assert!(merged.fast_forward && merged.worktree.is_none());
        assert_eq!(git(&repo, &["rev-parse", &base]).unwrap(), git(&wt, &["rev-parse", "HEAD"]).unwrap());
        assert_eq!(read(&repo.join("a.txt")), "user's work\n");
        assert!(!repo.join("b.txt").exists());

        // 不能快进时在 git 里建合并提交。
        git(&repo, &["checkout", "-q", "--", "a.txt"]).unwrap();
        git(&repo, &["checkout", "-q", &base]).unwrap();
        std::fs::write(repo.join("c.txt"), "user\n").unwrap();
        commit_all(&repo, "User").unwrap();
        git(&repo, &["checkout", "-q", "other"]).unwrap();
        std::fs::write(wt.join("d.txt"), "task\n").unwrap();
        commit_changes(&wt, "Task d").unwrap();
        let merged = merge_into_base(&wt, &base, true).unwrap();
        assert!(!merged.fast_forward && merged.worktree.is_none());
        let files = git(&repo, &["ls-tree", "--name-only", &base]).unwrap();
        assert!(files.contains("c.txt") && files.contains("d.txt"), "{files}");
        assert_eq!(git(&repo, &["rev-parse", "HEAD"]).unwrap(), git(&repo, &["rev-parse", "other"]).unwrap());

        assert_eq!(code(&merge_into_base(&wt, "nope", false).unwrap_err()), "mergeBaseMissing");
    }
}
