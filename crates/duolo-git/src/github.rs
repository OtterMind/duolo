//! GitHub：认出仓库在 GitHub 上的哪里，运行 GitHub 的命令行 `gh`（用的是用户自己登录的账号，Duolo 不存令牌），
//! 提 PR（推送任务的分支，再用 `gh` 创建 pull request）。从 issue 建任务也用这里的 [`Gh`]。

use std::path::Path;

use anyhow::Result;
use duolo_core::UserError;

pub use duolo_core::github::{Gh, GitHubRepo};

use super::{git, git_with};

/// Where a repository is on GitHub (its `origin` remote).
pub fn github_repo(repo: &Path) -> Result<GitHubRepo> {
    crate::remote_url(repo, "origin")
        .as_deref()
        .and_then(GitHubRepo::from_remote)
        .ok_or_else(|| UserError::NotGitHubRepo { path: repo.display().to_string() }.into())
}

/// 要创建的 PR。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDraft {
    pub title: String,
    pub body: String,
    /// 合并到远程上的哪个分支（见 [`pr_target`]）。
    pub base: String,
    /// Opened as a draft: not ready for review yet.
    pub draft: bool,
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
    create_with(&Gh::find()?, worktree, draft)
}

/// Replaces the description of the pull request at `url`, from a checkout of its repository (`gh pr edit`).
pub fn set_pull_request_body(worktree: &Path, url: &str, body: &str) -> Result<()> {
    set_body_with(&Gh::find()?, worktree, url, body)
}

/// One of the signed-in user's repositories on GitHub, offered to clone when adding a project.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRepo {
    /// `owner/name`.
    pub name: String,
    pub url: String,
    pub description: String,
    pub private: bool,
}

/// How many of the user's repositories are listed: `gh` asks GitHub for them a page at a time.
const ACCOUNT_REPOS: &str = "200";

/// The signed-in user's GitHub repositories, those pushed to most recently first (`ghMissing` / `ghSignedOut` when
/// `gh` can't tell). Asks GitHub: takes a moment.
pub fn account_repos() -> Result<Vec<AccountRepo>> {
    account_repos_with(&Gh::find()?, &duolo_core::process::home_dir())
}

fn account_repos_with(gh: &Gh, dir: &Path) -> Result<Vec<AccountRepo>> {
    let out = gh.run(
        dir,
        &["repo", "list", "--limit", ACCOUNT_REPOS, "--json", "nameWithOwner,url,description,isPrivate,pushedAt"],
    )?;
    Ok(parse_account_repos(&out))
}

fn parse_account_repos(json: &str) -> Vec<AccountRepo> {
    let mut list: Vec<(String, AccountRepo)> = serde_json::from_str::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|repo| {
            let text = |key: &str| repo.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let found = AccountRepo {
                name: text("nameWithOwner"),
                url: text("url"),
                description: text("description"),
                private: repo.get("isPrivate").and_then(|v| v.as_bool()).unwrap_or(false),
            };
            (!found.name.is_empty() && !found.url.is_empty()).then(|| (text("pushedAt"), found))
        })
        .collect();
    // ISO 8601 times sort as text.
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().map(|(_, repo)| repo).collect()
}

/// The description of the pull request at `url`, from a checkout of its repository.
pub fn pull_request_body(worktree: &Path, url: &str) -> Result<String> {
    body_with(&Gh::find()?, worktree, url)
}

fn body_with(gh: &Gh, worktree: &Path, url: &str) -> Result<String> {
    gh.run(worktree, &["pr", "view", url, "--json", "body", "--jq", ".body"])
}

fn set_body_with(gh: &Gh, worktree: &Path, url: &str, body: &str) -> Result<()> {
    // `--body=…`: a description starting with `-` is not taken for an option.
    let body = format!("--body={}", body.trim());
    gh.run(worktree, &["pr", "edit", url, &body])?;
    Ok(())
}

/// How a pull request's checks went, worst first (as Orca rolls a task's pull requests up).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Checks {
    Failure,
    Pending,
    Success,
    /// None ran, or none that pass or fail.
    Neutral,
}

impl Checks {
    pub fn code(self) -> &'static str {
        match self {
            Self::Failure => "failure",
            Self::Pending => "pending",
            Self::Success => "success",
            Self::Neutral => "neutral",
        }
    }
}

/// The pull request of a branch, as GitHub has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrStatus {
    pub number: u64,
    pub url: String,
    pub title: String,
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    pub checks: Checks,
}

/// The latest pull request from `branch` of the repository at `worktree`, None when it has none. One `gh` call.
pub fn pr_status(worktree: &Path, branch: &str) -> Result<Option<PrStatus>> {
    pr_status_with(&Gh::find()?, worktree, branch)
}

fn pr_status_with(gh: &Gh, worktree: &Path, branch: &str) -> Result<Option<PrStatus>> {
    let fields = "number,url,title,state,isDraft,statusCheckRollup";
    let out =
        gh.run(worktree, &["pr", "list", "--head", branch, "--state", "all", "--limit", "1", "--json", fields])?;
    let list: serde_json::Value = serde_json::from_str(out.trim()).unwrap_or_default();
    let Some(pr) = list.as_array().and_then(|l| l.first()) else { return Ok(None) };
    Ok(Some(PrStatus {
        number: pr["number"].as_u64().unwrap_or_default(),
        url: pr["url"].as_str().unwrap_or_default().to_string(),
        title: pr["title"].as_str().unwrap_or_default().to_string(),
        state: pr["state"].as_str().unwrap_or("open").to_lowercase(),
        draft: pr["isDraft"].as_bool().unwrap_or(false),
        checks: rollup(pr["statusCheckRollup"].as_array().map(Vec::as_slice).unwrap_or_default()),
    }))
}

/// The worst of a pull request's checks: check runs (`status`, `conclusion`) and commit statuses (`state`).
fn rollup(checks: &[serde_json::Value]) -> Checks {
    checks
        .iter()
        .map(|c| {
            let field = |k: &str| c[k].as_str().unwrap_or_default().to_uppercase();
            match (field("status").as_str(), field("conclusion").as_str(), field("state").as_str()) {
                (_, _, "FAILURE" | "ERROR") => Checks::Failure,
                (_, _, "PENDING" | "EXPECTED") => Checks::Pending,
                (_, _, "SUCCESS") => Checks::Success,
                (s, _, _) if !s.is_empty() && s != "COMPLETED" => Checks::Pending,
                (_, "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE", _) => {
                    Checks::Failure
                }
                (_, "SUCCESS", _) => Checks::Success,
                _ => Checks::Neutral,
            }
        })
        .min()
        .unwrap_or(Checks::Neutral)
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

/// The remote `branch` is pushed to: its own push remote, the repository's default one, then the remote it tracks
/// (as for a pull request). In a fork that tracks `upstream` and pushes to `origin`, that is `origin`.
fn push_remote(worktree: &Path, branch: &str) -> Result<String> {
    let remotes: Vec<String> = git(worktree, &["remote"])?.lines().map(String::from).collect();
    let configured = config(worktree, &format!("branch.{branch}.pushRemote"))
        .or_else(|| config(worktree, "remote.pushDefault"))
        .filter(|r| remotes.contains(r));
    match configured {
        Some(remote) => Ok(remote),
        None => pick_remote(worktree, branch),
    }
}

/// The branch on `remote` that `branch` pushes to: the one it tracks when it tracks a branch there, otherwise the
/// same name (a branch tracking another remote's `main` is not pushed over this one's).
fn upstream_name(worktree: &Path, branch: &str, remote: &str) -> String {
    let tracks_here = config(worktree, &format!("branch.{branch}.remote")).as_deref() == Some(remote);
    config(worktree, &format!("branch.{branch}.merge"))
        .filter(|_| tracks_here)
        .map(|m| m.trim_start_matches("refs/heads/").to_string())
        .unwrap_or_else(|| branch.to_string())
}

/// Whether `remote`'s `upstream` branch has commits the local `local` lacks (fetched into its tracking ref; nothing
/// local changes). Not on the remote yet: no.
fn remote_is_ahead(worktree: &Path, remote: &str, upstream: &str, local: &str) -> Result<bool> {
    let listed = git_with(worktree, &["ls-remote", "--heads", remote, &format!("refs/heads/{upstream}")], &quiet())?;
    if listed.is_empty() {
        return Ok(false);
    }
    let tracking = format!("refs/remotes/{remote}/{upstream}");
    git_with(
        worktree,
        &["fetch", "--quiet", "--no-tags", remote, &format!("+refs/heads/{upstream}:{tracking}")],
        &quiet(),
    )?;
    Ok(git(worktree, &["merge-base", "--is-ancestor", &tracking, &format!("refs/heads/{local}")]).is_err())
}

/// Before merging into `target` and pushing: the remote both go to, after making sure neither push would be refused:
/// the remote's `target` has no commits the local one lacks, and the remote's copy of the task's branch none its
/// branch lacks (rebased since it was pushed). So nothing changes when a push would fail. Asks the remote and
/// fetches those two branches; changes no local branch. A branch not on the remote yet is fine: the push creates it.
pub fn push_check(worktree: &Path, target: &str) -> Result<String> {
    let remote = push_remote(worktree, target)?;
    if remote_is_ahead(worktree, &remote, &upstream_name(worktree, target, &remote), target)? {
        return Err(UserError::PushBehind { base: target.to_string(), remote }.into());
    }
    let branch = git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| UserError::NotOnBranch)?;
    if remote_is_ahead(worktree, &remote, &branch, &branch)? {
        return Err(UserError::BranchDiverged { branch, remote }.into());
    }
    Ok(remote)
}

/// After merging into `target`: pushes the task's branch, then `target`, to `remote` (from [`push_check`]). The
/// merge is done by then, so a failure says it stays ([`UserError::MergedNotPushed`]).
pub fn push_merged(worktree: &Path, target: &str, remote: &str) -> Result<()> {
    let push = || -> Result<()> {
        let branch =
            git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| UserError::NotOnBranch)?;
        let own = format!("refs/heads/{branch}:refs/heads/{branch}");
        git_with(worktree, &["push", "--quiet", "--set-upstream", remote, &own], &quiet())?;
        let merged = format!("refs/heads/{target}:refs/heads/{}", upstream_name(worktree, target, remote));
        git_with(worktree, &["push", "--quiet", remote, &merged], &quiet())?;
        Ok(())
    };
    push().map_err(|err| {
        let detail = match err.downcast_ref::<UserError>() {
            Some(UserError::GitFailed { detail, .. }) => detail.clone(),
            _ => format!("{err:#}"),
        };
        UserError::MergedNotPushed { base: target.to_string(), remote: remote.to_string(), detail }.into()
    })
}

/// The task's branch is merged into the local `target` but the remote's copy of `target` (as last fetched) doesn't
/// have it yet: a merge whose push still has to go. Local git only. A repository without a remote has nothing to
/// push (a merge meant to be pushed checks for one first, see [`push_check`]).
pub fn merge_unpushed(worktree: &Path, target: &str) -> Result<bool> {
    let Ok(remote) = push_remote(worktree, target) else { return Ok(false) };
    let is_ancestor = |a: &str, b: &str| git(worktree, &["merge-base", "--is-ancestor", a, b]).is_ok();
    if !is_ancestor("HEAD", &format!("refs/heads/{target}")) {
        return Ok(false);
    }
    let tracking = format!("refs/remotes/{remote}/{}", upstream_name(worktree, target, &remote));
    let on_remote = git(worktree, &["rev-parse", "--verify", "--quiet", &tracking]).is_ok();
    Ok(!(on_remote && is_ancestor("HEAD", &tracking)))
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

fn create_with(gh: &Gh, worktree: &Path, draft: &PullRequestDraft) -> Result<PullRequest> {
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

    let open =
        gh.run(worktree, &["pr", "list", "--head", &branch, "--state", "open", "--json", "url", "--jq", ".[0].url"])?;
    if open.starts_with("http") {
        return Ok(PullRequest { url: open, existed: true });
    }
    let title = if draft.title.trim().is_empty() { branch.as_str() } else { draft.title.trim() };
    // 标题、说明用 `--title=…` 的写法：用户写的以 `-` 开头时不会被当成别的参数。
    let (title, body) = (format!("--title={title}"), format!("--body={}", draft.body.trim()));
    let mut args = vec!["pr", "create", "--head", &branch, "--base", base, &title, &body];
    if draft.draft {
        args.push("--draft");
    }
    let out = gh.run(worktree, &args)?;
    // 最后一行是 PR 的地址，前面可能有提示。
    let url = out.lines().rev().map(str::trim).find(|l| l.starts_with("http")).unwrap_or_default().to_string();
    Ok(PullRequest { url, existed: false })
}

#[cfg(test)]
mod tests {
    #[test]
    fn account_repositories_come_most_recently_pushed_first() {
        let json = r#"[
            {"nameWithOwner":"me/old","url":"https://github.com/me/old","description":"","isPrivate":false,"pushedAt":"2025-01-02T00:00:00Z"},
            {"nameWithOwner":"me/new","url":"https://github.com/me/new","description":"The app","isPrivate":true,"pushedAt":"2026-12-01T00:00:00Z"},
            {"nameWithOwner":"","url":"","pushedAt":"2026-12-02T00:00:00Z"}
        ]"#;
        let repos = parse_account_repos(json);
        assert_eq!(repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["me/new", "me/old"]);
        assert!(repos[0].private);
        assert_eq!(repos[0].description, "The app");
        assert!(parse_account_repos("not json").is_empty());
    }

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::path::PathBuf;

    use super::*;
    use crate::{add_worktree, commit_all, current_branch, init_repo};

    /// 假的 `gh`：参数记进 `gh.log`；`pr list` 回答 `existing` 文件的内容；有 `signed-out` 文件时什么命令都按没登录退出。
    #[cfg(unix)]
    fn fake_gh(dir: &Path) -> PathBuf {
        let script = dir.join("gh");
        let d = dir.display();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s|' \"$@\" >> {d}/gh.log\necho >> {d}/gh.log\n\
                 [ -e {d}/signed-out ] && {{ echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4; }}\n\
                 case \"$1 $2\" in\n\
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
    fn checks_the_remote_then_pushes_the_branch_and_the_merge() {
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

        let err = push_check(&wt, &base).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::NoRemote)), "{err:#}");
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        // Not on the remote yet: the push creates it.
        assert_eq!(push_check(&wt, &base).unwrap(), "origin");
        git(&repo, &["push", "-q", "origin", &base]).unwrap();
        assert_eq!(push_check(&wt, &base).unwrap(), "origin");

        crate::merge_into_base(&wt, &base, false).unwrap();
        push_merged(&wt, &base, "origin").unwrap();
        let on_remote = |branch: &str| git(&remote, &["rev-parse", &format!("refs/heads/{branch}")]).unwrap();
        assert_eq!(on_remote(&base), git(&repo, &["rev-parse", &base]).unwrap());
        assert_eq!(on_remote("duolo/1-csv"), git(&wt, &["rev-parse", "HEAD"]).unwrap());

        // Someone else pushed to the base since: stop before merging, nothing changed.
        let other = dir.path().join("other");
        git(dir.path(), &["clone", "-q", remote.to_str().unwrap(), other.to_str().unwrap()]).unwrap();
        std::fs::write(other.join("c.txt"), "c\n").unwrap();
        commit_all(&other, "Theirs").unwrap();
        git(&other, &["push", "-q", "origin", &format!("HEAD:{base}")]).unwrap();
        let before = git(&repo, &["rev-parse", &base]).unwrap();
        let err = push_check(&wt, &base).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::PushBehind { .. })), "{err:#}");
        assert_eq!(git(&repo, &["rev-parse", &base]).unwrap(), before);

        // A push refused after merging says the merge stays.
        let err = push_merged(&wt, &base, "origin").unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::MergedNotPushed { .. })), "{err:#}");
    }

    /// A task branch rewritten since it was pushed would be refused after the merge: stop before anything changes.
    #[test]
    fn a_rebased_task_branch_stops_the_merge_before_anything_changes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        init_repo(&repo).unwrap();
        let base = current_branch(&repo).unwrap();
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["init", "-q", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["push", "-q", "origin", &base]).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "duolo/1-csv", "HEAD").unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit_all(&wt, "Task").unwrap();
        git(&wt, &["push", "-q", "origin", "duolo/1-csv"]).unwrap();
        assert_eq!(push_check(&wt, &base).unwrap(), "origin");

        std::fs::write(wt.join("b.txt"), "b2\n").unwrap();
        git(&wt, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-a", "--amend", "-m", "Task"])
            .unwrap();
        let err = push_check(&wt, &base).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::BranchDiverged { .. })), "{err:#}");
    }

    /// A fork: the base tracks `upstream` and pushes go to `origin`. The merge goes to `origin`'s branch of the same
    /// name, never over `upstream`'s.
    #[test]
    fn a_fork_pushes_to_its_push_remote() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        init_repo(&repo).unwrap();
        let base = current_branch(&repo).unwrap();
        for name in ["origin", "upstream"] {
            let bare = dir.path().join(format!("{name}.git"));
            git(dir.path(), &["init", "-q", "--bare", bare.to_str().unwrap()]).unwrap();
            git(&repo, &["remote", "add", name, bare.to_str().unwrap()]).unwrap();
            git(&repo, &["push", "-q", name, &base]).unwrap();
        }
        git(&repo, &["config", &format!("branch.{base}.remote"), "upstream"]).unwrap();
        git(&repo, &["config", &format!("branch.{base}.merge"), "refs/heads/trunk"]).unwrap();
        git(&repo, &["config", "remote.pushDefault", "origin"]).unwrap();
        let wt = dir.path().join("wt");
        add_worktree(&repo, &wt, "duolo/1-csv", "HEAD").unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        commit_all(&wt, "Task").unwrap();

        let remote = push_check(&wt, &base).unwrap();
        assert_eq!(remote, "origin");
        crate::merge_into_base(&wt, &base, false).unwrap();
        push_merged(&wt, &base, &remote).unwrap();
        let head = |bare: &str, branch: &str| {
            git(&dir.path().join(bare), &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).ok()
        };
        assert_eq!(head("origin.git", &base), Some(git(&repo, &["rev-parse", &base]).unwrap()));
        assert_eq!(head("origin.git", "trunk"), None, "not the name it tracks on another remote");
        assert_ne!(head("upstream.git", &base), Some(git(&repo, &["rev-parse", &base]).unwrap()));
    }

    #[test]
    fn checks_roll_up_to_the_worst() {
        let v = |s: &str| serde_json::from_str::<Vec<serde_json::Value>>(s).unwrap();
        assert_eq!(rollup(&[]), Checks::Neutral);
        let passed = v(r#"[{"status":"COMPLETED","conclusion":"SUCCESS"},{"state":"SUCCESS"}]"#);
        assert_eq!(rollup(&passed), Checks::Success);
        let running = v(r#"[{"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"IN_PROGRESS","conclusion":""}]"#);
        assert_eq!(rollup(&running), Checks::Pending);
        let failed = v(r#"[{"status":"IN_PROGRESS"},{"status":"COMPLETED","conclusion":"FAILURE"}]"#);
        assert_eq!(rollup(&failed), Checks::Failure);
        assert_eq!(rollup(&v(r#"[{"status":"COMPLETED","conclusion":"SKIPPED"}]"#)), Checks::Neutral);
    }

    #[cfg(unix)]
    #[test]
    fn reads_a_branchs_pull_request() {
        let dir = tempfile::tempdir().unwrap();
        let gh = Gh::at(&fake_gh(dir.path()));
        assert_eq!(pr_status_with(&gh, dir.path(), "feat/x").unwrap(), None, "none yet");
        std::fs::write(
            dir.path().join("existing"),
            r#"[{"number":7,"url":"https://github.com/o/r/pull/7","title":"Add x","state":"OPEN","isDraft":true,
                "statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"}]}]"#,
        )
        .unwrap();
        let pr = pr_status_with(&gh, dir.path(), "feat/x").unwrap().unwrap();
        assert_eq!((pr.number, pr.state.as_str(), pr.draft, pr.checks), (7, "open", true, Checks::Failure));
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        assert!(log.contains("--head|feat/x|--state|all|"), "{log}");
    }

    #[cfg(unix)]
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
        let gh = Gh::at(&fake_gh(dir.path()));
        let draft = PullRequestDraft {
            title: "Export CSV".into(),
            body: "Orders as CSV".into(),
            base: base.clone(),
            draft: false,
        };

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

        set_body_with(&gh, &wt, "https://github.com/o/r/pull/7", "Orders as CSV\n").unwrap();
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        assert!(log.contains("pr|edit|https://github.com/o/r/pull/7|--body=Orders as CSV|"), "{log}");

        // gh 没登录：照 gh 自己的退出码说没登录。
        std::fs::write(dir.path().join("signed-out"), "").unwrap();
        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::GhSignedOut)), "{err:#}");
        std::fs::remove_file(dir.path().join("signed-out")).unwrap();

        // 已经有开着的 PR：只推送，不再建。
        std::fs::write(dir.path().join("existing"), "https://github.com/o/r/pull/7\n").unwrap();
        assert!(create_with(&gh, &wt, &draft).unwrap().existed);

        // 基准分支已经有了任务的全部提交：没有可以提的。
        git(&wt, &["push", "-q", "origin", &format!("HEAD:{base}")]).unwrap();
        let err = create_with(&gh, &wt, &draft).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::PrNoCommits { .. })), "{err:#}");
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
