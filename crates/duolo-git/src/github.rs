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
    /// 任务的基准分支（本地分支名）；它跟踪着远程分支时，PR 合并到那个远程分支。
    pub base: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub url: String,
    /// 这个分支本来就有开着的 PR：推送了新提交，没有再建一个。
    pub existed: bool,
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

fn create_with(program: &Path, worktree: &Path, draft: &PullRequestDraft) -> Result<PullRequest> {
    if gh(program, worktree, &["auth", "status"]).is_err() {
        return Err(UserError::GhSignedOut.into());
    }
    let branch = git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| UserError::NotOnBranch)?;
    let config = |key: String| git(worktree, &["config", "--get", &key]).ok().filter(|v| !v.is_empty());
    // 推到基准分支跟踪的远程；没有的话用 origin，再没有就用唯一的那个。
    let remotes: Vec<String> = git(worktree, &["remote"])?.lines().map(String::from).collect();
    let remote = config(format!("branch.{}.remote", draft.base))
        .filter(|r| remotes.contains(r))
        .or_else(|| remotes.iter().find(|r| *r == "origin").cloned())
        .or_else(|| remotes.first().cloned())
        .ok_or(UserError::NoRemote)?;
    let base = config(format!("branch.{}.merge", draft.base))
        .map(|merge| merge.trim_start_matches("refs/heads/").to_string())
        .unwrap_or_else(|| draft.base.clone());
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let quiet = [("GIT_TERMINAL_PROMPT", std::ffi::OsStr::new("0"))];
    git_with(worktree, &["push", "--quiet", "--set-upstream", &remote, &refspec], &quiet)?;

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
    let out = gh(program, worktree, &["pr", "create", "--head", &branch, "--base", &base, &title, &body])?;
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
        let pr = create_with(&gh, &wt, &draft).unwrap();
        assert_eq!(pr, PullRequest { url: "https://github.com/o/r/pull/7".into(), existed: false });
        assert_eq!(git(&remote, &["rev-parse", "duolo/1-csv"]).unwrap(), git(&wt, &["rev-parse", "HEAD"]).unwrap());
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        let expected = format!("pr|create|--head|duolo/1-csv|--base|{base}|--title=Export CSV|--body=Orders as CSV|");
        assert!(log.contains(&expected), "{log}");

        // 已经有开着的 PR：只推送，不再建。
        std::fs::write(dir.path().join("existing"), "https://github.com/o/r/pull/7\n").unwrap();
        assert!(create_with(&gh, &wt, &draft).unwrap().existed);

        std::fs::write(dir.path().join("signed-out"), "").unwrap();
        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::GhSignedOut)), "{err:#}");
    }
}
