//! GitHub：认出仓库在 GitHub 上的哪里，运行 GitHub 的命令行 `gh`（用的是用户自己登录的账号，Duolo 不存令牌），
//! 提 PR（推送任务的分支，再用 `gh` 创建 pull request）。从 issue 建任务也用这里的 [`Gh`]。

use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_core::UserError;

use super::{git, git_with, REPO_VARS};

/// GitHub 上的一个仓库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubRepo {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl GitHubRepo {
    /// 从远端地址认出 GitHub 仓库：`https://github.com/a/b(.git)`、`git@github.com:a/b.git`、
    /// `ssh://git@github.com/a/b.git`。GitHub Enterprise（`github.<公司>.com`）也算；
    /// ssh 配置里的别名（`git@github-work:a/b.git`）当作 github.com。别的网站返回 None。
    pub fn from_remote(url: &str) -> Option<Self> {
        let url = url.trim();
        let (host, path) = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            // scp 式写法：`[user@]host:path`
            None => url.split_once(':')?,
        };
        // 去掉 `user[:token]@` 和端口。
        let host = host.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
        let host = match host.as_str() {
            "github.com" | "www.github.com" | "ssh.github.com" => "github.com".to_string(),
            h if h.contains("github") && !h.contains('.') => "github.com".to_string(),
            h if h.starts_with("github.") => host,
            _ => return None,
        };
        let mut parts = path.trim_matches('/').split('/');
        let owner = parts.next().filter(|s| !s.is_empty())?;
        let name = parts.next()?;
        let name = name.strip_suffix(".git").unwrap_or(name);
        if name.is_empty() || parts.next().is_some() {
            return None;
        }
        Some(Self { host, owner: owner.into(), name: name.into() })
    }

    /// 交给 `gh --repo` 的写法：`[HOST/]OWNER/REPO`。
    pub fn spec(&self) -> String {
        if self.host == "github.com" {
            format!("{}/{}", self.owner, self.name)
        } else {
            format!("{}/{}/{}", self.host, self.owner, self.name)
        }
    }
}

/// 仓库在 GitHub 上的哪里（看 `origin` 远端）。
pub fn github_repo(repo: &Path) -> Result<GitHubRepo> {
    crate::remote_url(repo, "origin")
        .as_deref()
        .and_then(GitHubRepo::from_remote)
        .ok_or_else(|| UserError::NotGitHubRepo { path: repo.display().to_string() }.into())
}

/// GitHub 的命令行。
#[derive(Debug, Clone)]
pub struct Gh {
    program: PathBuf,
}

impl Gh {
    /// 找到装好的 `gh`；没装时报 `ghMissing`。
    pub fn find() -> Result<Self> {
        let program = duolo_core::process::find("gh").ok_or(UserError::GhMissing)?;
        Ok(Self { program })
    }

    /// 用指定的程序（测试里换成假的）。
    pub fn at(program: &Path) -> Self {
        Self { program: program.to_path_buf() }
    }

    /// 在 `dir` 里运行，返回标准输出。不让它提问（没有终端，会一直等着）、不提示升级、不加颜色、不分页。
    /// 失败时：要登录的报 `ghSignedOut`，别的报 `ghFailed`，带上它报错的第一行。
    pub fn run(&self, dir: &Path, args: &[&str]) -> Result<String> {
        let mut cmd = duolo_core::process::command(&self.program);
        cmd.current_dir(dir).args(args);
        for var in REPO_VARS {
            cmd.env_remove(var);
        }
        cmd.env("GH_PROMPT_DISABLED", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env("GH_PAGER", "")
            .stdin(std::process::Stdio::null());
        let output = cmd.output().map_err(|_| UserError::GhMissing)?;
        if !output.status.success() {
            return Err(classify(output.status.code(), &String::from_utf8_lossy(&output.stderr)).into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

/// `gh` 失败的原因：要登录（退出码 4，或者报错里叫你 `gh auth login`），或者别的。
fn classify(code: Option<i32>, stderr: &str) -> UserError {
    let lower = stderr.to_ascii_lowercase();
    if code == Some(4) || lower.contains("gh auth login") || lower.contains("not logged in") {
        return UserError::GhSignedOut;
    }
    let detail = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    UserError::GhFailed { detail }
}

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
    create_with(&Gh::find()?, worktree, draft)
}

fn create_with(gh: &Gh, worktree: &Path, draft: &PullRequestDraft) -> Result<PullRequest> {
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

    let open =
        gh.run(worktree, &["pr", "list", "--head", &branch, "--state", "open", "--json", "url", "--jq", ".[0].url"])?;
    if open.starts_with("http") {
        return Ok(PullRequest { url: open, existed: true });
    }
    let title = if draft.title.trim().is_empty() { branch.as_str() } else { draft.title.trim() };
    // 标题、说明用 `--title=…` 的写法：用户写的以 `-` 开头时不会被当成别的参数。
    let (title, body) = (format!("--title={title}"), format!("--body={}", draft.body.trim()));
    let out = gh.run(worktree, &["pr", "create", "--head", &branch, "--base", &base, &title, &body])?;
    // 最后一行是 PR 的地址，前面可能有提示。
    let url = out.lines().rev().map(str::trim).find(|l| l.starts_with("http")).unwrap_or_default().to_string();
    Ok(PullRequest { url, existed: false })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::path::PathBuf;

    use super::*;
    #[cfg(unix)]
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

    #[test]
    fn github_remotes() {
        let repo =
            |owner: &str, name: &str| GitHubRepo { host: "github.com".into(), owner: owner.into(), name: name.into() };
        let shop = Some(repo("acme", "shop"));
        assert_eq!(GitHubRepo::from_remote("https://github.com/acme/shop.git"), shop);
        assert_eq!(GitHubRepo::from_remote("https://github.com/acme/shop/"), shop);
        assert_eq!(GitHubRepo::from_remote("git@github.com:acme/shop.git"), shop);
        assert_eq!(GitHubRepo::from_remote("ssh://git@github.com:22/acme/shop.git"), shop);
        assert_eq!(GitHubRepo::from_remote("https://bot:token@github.com/acme/shop"), shop);
        assert_eq!(GitHubRepo::from_remote("git@github-work:acme/shop.git"), shop, "ssh 别名");
        let enterprise = GitHubRepo::from_remote("https://github.corp.example/acme/shop").unwrap();
        assert_eq!(enterprise.spec(), "github.corp.example/acme/shop");
        assert_eq!(repo("acme", "shop").spec(), "acme/shop");
        assert_eq!(GitHubRepo::from_remote("https://gitlab.com/acme/shop.git"), None);
        assert_eq!(GitHubRepo::from_remote("/srv/git/shop.git"), None);
        assert_eq!(GitHubRepo::from_remote("https://github.com/acme"), None);
    }

    #[test]
    fn gh_failures() {
        assert_eq!(classify(Some(4), ""), UserError::GhSignedOut);
        let hint = "To get started with GitHub CLI, please run:  gh auth login";
        assert_eq!(classify(Some(1), hint), UserError::GhSignedOut);
        assert_eq!(
            classify(Some(1), "\nHTTP 502: Bad gateway\nmore"),
            UserError::GhFailed { detail: "HTTP 502: Bad gateway".into() }
        );
    }
}
