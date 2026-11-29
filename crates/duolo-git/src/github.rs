//! 提 PR：推送任务的分支，再用 GitHub 的命令行 `gh` 创建 pull request（用的是用户自己登录的账号）。

use std::path::Path;

use anyhow::Result;
use duolo_core::UserError;

use super::{git, git_with, REPO_VARS};

/// 要创建的 PR。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDraft {
    pub title: String,
    pub body: String,
    /// 合并到远程上的哪个分支（见 [`pr_target`]）。
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub url: String,
    /// 这个分支本来就有开着的 PR：推送了新提交，没有再建一个。
    pub existed: bool,
}

/// PR 能合并到哪些分支。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrTarget {
    /// 推送到的远程。
    pub remote: String,
    /// 任务所在的分支。
    pub head: String,
    /// 远程上的分支。
    pub branches: Vec<String>,
    /// 默认合并到哪个：任务的基准分支（或者它跟踪的远程分支）还在远程上就用它，
    /// 不在了（例如合并后删掉了）用远程的默认分支，再没有用 main / master。
    pub base: String,
}

/// 推送 `worktree` 当前的分支，创建 PR（已经有开着的就用它）。没提交的改动不会推送，先提交。
pub fn create_pull_request(worktree: &Path, draft: &PullRequestDraft) -> Result<PullRequest> {
    let gh = duolo_core::process::find("gh").ok_or(UserError::GhMissing)?;
    create_with(&gh, worktree, draft)
}

/// 运行 `gh`：不让它提问（没有终端，会一直等着），失败时带上它的说明。
fn gh(program: &Path, dir: &Path, args: &[&str]) -> Result<String> {
    let mut cmd = duolo_core::process::command(program);
    cmd.current_dir(dir).args(args);
    for var in REPO_VARS {
        cmd.env_remove(var);
    }
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null());
    let output = cmd.output().map_err(|_| UserError::GhMissing)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(UserError::GhFailed { detail }.into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 推送、问远程时不让 git 提问（没有终端，会一直等着）。
fn quiet() -> [(&'static str, &'static std::ffi::OsStr); 1] {
    [("GIT_TERMINAL_PROMPT", std::ffi::OsStr::new("0"))]
}

/// 推到基准分支跟踪的远程；没有的话用 origin，再没有就用唯一的那个。
fn pick_remote(worktree: &Path, base: &str) -> Result<String> {
    let remotes: Vec<String> = git(worktree, &["remote"])?.lines().map(String::from).collect();
    config(worktree, &format!("branch.{base}.remote"))
        .filter(|r| remotes.contains(r))
        .or_else(|| remotes.iter().find(|r| *r == "origin").cloned())
        .or_else(|| remotes.first().cloned())
        .ok_or_else(|| UserError::NoRemote.into())
}

fn config(worktree: &Path, key: &str) -> Option<String> {
    git(worktree, &["config", "--get", key]).ok().filter(|v| !v.is_empty())
}

/// PR 能合并到哪些分支、默认哪个（见 [`PrTarget`]）。问一次远程；连不上时用本地记着的远程分支。
pub fn pr_target(worktree: &Path, base: &str) -> Result<PrTarget> {
    let head = git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| UserError::NotOnBranch)?;
    let remote = pick_remote(worktree, base)?;
    let (mut branches, default) =
        match git_with(worktree, &["ls-remote", "--symref", &remote, "HEAD", "refs/heads/*"], &quiet()) {
            Ok(listed) => parse_ls_remote(&listed),
            Err(_) => {
                let prefix = format!("refs/remotes/{remote}/");
                let refs = git(worktree, &["for-each-ref", "--format=%(refname)", &prefix])?;
                let branches =
                    refs.lines().filter_map(|r| r.strip_prefix(&prefix)).filter(|b| *b != "HEAD").map(String::from);
                let default = git(worktree, &["symbolic-ref", "--quiet", &format!("{prefix}HEAD")])
                    .ok()
                    .and_then(|r| r.strip_prefix(&prefix).map(String::from));
                (branches.collect(), default)
            }
        };
    branches.retain(|b| *b != head);
    branches.sort();
    let tracked =
        config(worktree, &format!("branch.{base}.merge")).map(|m| m.trim_start_matches("refs/heads/").to_string());
    let base = [tracked, Some(base.to_string()), default, Some("main".into()), Some("master".into())]
        .into_iter()
        .flatten()
        .find(|b| branches.contains(b))
        .or_else(|| branches.first().cloned())
        .unwrap_or_else(|| base.to_string());
    Ok(PrTarget { remote, head, branches, base })
}

/// `git ls-remote --symref <remote> HEAD refs/heads/*` 的输出：远程的分支和默认分支。
fn parse_ls_remote(text: &str) -> (Vec<String>, Option<String>) {
    let mut branches = Vec::new();
    let mut default = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("ref: refs/heads/") {
            default = rest.split('\t').next().map(String::from);
        } else if let Some(name) = line.split('\t').nth(1).and_then(|r| r.strip_prefix("refs/heads/")) {
            branches.push(name.to_string());
        }
    }
    (branches, default)
}

fn create_with(program: &Path, worktree: &Path, draft: &PullRequestDraft) -> Result<PullRequest> {
    if gh(program, worktree, &["auth", "status"]).is_err() {
        return Err(UserError::GhSignedOut.into());
    }
    let branch = git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| UserError::NotOnBranch)?;
    let remote = pick_remote(worktree, &draft.base)?;
    let base = draft.base.trim();
    // 先在本地问清楚，不把 GitHub 的原始报错（"Head sha can't be blank"之类）交给用户。
    let tracking = format!("refs/remotes/{remote}/{base}");
    let fetched = git_with(
        worktree,
        &["fetch", "--quiet", "--no-tags", &remote, &format!("+refs/heads/{base}:{tracking}")],
        &quiet(),
    );
    if fetched.is_err() {
        return Err(UserError::PrBaseMissing { base: base.to_string() }.into());
    }
    if git(worktree, &["rev-list", "--count", &format!("{tracking}..HEAD")])? == "0" {
        return Err(UserError::PrNoCommits { base: base.to_string() }.into());
    }
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    git_with(worktree, &["push", "--quiet", "--set-upstream", &remote, &refspec], &quiet())?;

    let open = gh(
        program,
        worktree,
        &["pr", "list", "--head", &branch, "--state", "open", "--json", "url", "--jq", ".[0].url"],
    )?;
    if open.starts_with("http") {
        return Ok(PullRequest { url: open, existed: true });
    }
    let title = if draft.title.trim().is_empty() { branch.as_str() } else { draft.title.trim() };
    // 标题、说明用 `--title=…` 的写法：用户写的以 `-` 开头时不会被当成别的参数。
    let (title, body) = (format!("--title={title}"), format!("--body={}", draft.body.trim()));
    let out = gh(program, worktree, &["pr", "create", "--head", &branch, "--base", base, &title, &body])?;
    // 最后一行是 PR 的地址，前面可能有提示。
    let url = out.lines().rev().map(str::trim).find(|l| l.starts_with("http")).unwrap_or_default().to_string();
    Ok(PullRequest { url, existed: false })
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::*;
    use crate::{add_worktree, commit_all, current_branch, init_repo};

    /// 假的 `gh`：参数记进 `gh.log`；`pr list` 回答 `existing` 文件的内容，`auth status` 在有 `signed-out` 文件时失败。
    fn fake_gh(dir: &Path) -> PathBuf {
        let script = dir.join("gh");
        let d = dir.display();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s|' \"$@\" >> {d}/gh.log\necho >> {d}/gh.log\n\
                 case \"$1 $2\" in\n\
                 'auth status') [ -e {d}/signed-out ] && exit 1; exit 0 ;;\n\
                 'pr list') cat {d}/existing 2>/dev/null; exit 0 ;;\n\
                 'pr create') echo 'Creating pull request'; echo 'https://github.com/o/r/pull/7' ;;\n\
                 esac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[test]
    fn pushes_the_branch_and_creates_a_pull_request() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        init_repo(&repo).unwrap();
        let base = current_branch(&repo).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "duolo/1-csv", "HEAD").unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit_all(&wt, "Task").unwrap();
        let gh = fake_gh(dir.path());
        let draft = PullRequestDraft { title: "Export CSV".into(), body: "Orders as CSV".into(), base: base.clone() };

        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::NoRemote)), "{err:#}");

        let remote = dir.path().join("remote.git");
        git(dir.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        // 远程上还没有基准分支：说清楚，不推送。
        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::PrBaseMissing { .. })), "{err:#}");
        git(&repo, &["push", "-q", "origin", &base]).unwrap();
        let target = pr_target(&wt, &base).unwrap();
        assert_eq!((target.base.as_str(), target.head.as_str()), (base.as_str(), "duolo/1-csv"));
        assert_eq!(target.branches, vec![base.clone()]);
        let pr = create_with(&gh, &wt, &draft).unwrap();
        assert_eq!(pr, PullRequest { url: "https://github.com/o/r/pull/7".into(), existed: false });
        assert_eq!(git(&remote, &["rev-parse", "duolo/1-csv"]).unwrap(), git(&wt, &["rev-parse", "HEAD"]).unwrap());
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        let expected = format!("pr|create|--head|duolo/1-csv|--base|{base}|--title=Export CSV|--body=Orders as CSV|");
        assert!(log.contains(&expected), "{log}");

        // 已经有开着的 PR：只推送，不再建。
        std::fs::write(dir.path().join("existing"), "https://github.com/o/r/pull/7\n").unwrap();
        assert!(create_with(&gh, &wt, &draft).unwrap().existed);

        // 基准分支已经有了任务的全部提交：没有可以提的。
        git(&wt, &["push", "-q", "origin", &format!("HEAD:{base}")]).unwrap();
        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::PrNoCommits { .. })), "{err:#}");

        std::fs::write(dir.path().join("signed-out"), "").unwrap();
        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::GhSignedOut)), "{err:#}");
    }

    /// 任务的基准分支在远程上被删掉了：默认改成远程的默认分支。
    #[test]
    fn deleted_base_targets_the_default_branch() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        init_repo(&repo).unwrap();
        let main = current_branch(&repo).unwrap();
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&remote, &["symbolic-ref", "HEAD", &format!("refs/heads/{main}")]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["branch", "feat/old"]).unwrap();
        git(&repo, &["push", "-q", "origin", &main, "feat/old"]).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "duolo/2-x", "feat/old").unwrap();
        assert_eq!(pr_target(&wt, "feat/old").unwrap().base, "feat/old");

        git(&repo, &["push", "-q", "origin", "--delete", "feat/old"]).unwrap();
        git(&repo, &["branch", "-D", "feat/old"]).unwrap();
        let target = pr_target(&wt, "feat/old").unwrap();
        assert_eq!((target.base, target.branches), (main.clone(), vec![main]));
    }

    #[test]
    fn reads_branches_and_default_from_ls_remote() {
        let listed = "ref: refs/heads/main\tHEAD\nabc\tHEAD\nabc\trefs/heads/main\ndef\trefs/heads/dev\n";
        assert_eq!(parse_ls_remote(listed), (vec!["main".to_string(), "dev".to_string()], Some("main".to_string())));
    }
}
