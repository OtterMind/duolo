//! GitHub through the user's own `gh` command: finding it, running it, and telling which GitHub repository a
//! remote URL points to. No git state is read here, so plugins can use it too (the GitHub Issues plugin).

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::UserError;

/// These make git (and gh, which runs git) work on another repository whatever directory it runs in. Duolo
/// inherits them when started from a git hook or alias.
pub const REPO_VARS: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// A repository on GitHub.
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

/// GitHub's command line, as the user installed and signed in to it (Duolo keeps no token).
#[derive(Debug, Clone)]
pub struct Gh {
    program: PathBuf,
}

impl Gh {
    /// 找到装好的 `gh`；没装时报 `ghMissing`。
    pub fn find() -> Result<Self> {
        let program = crate::process::find("gh").ok_or(UserError::GhMissing)?;
        Ok(Self { program })
    }

    /// 用指定的程序（测试里换成假的）。
    pub fn at(program: &Path) -> Self {
        Self { program: program.to_path_buf() }
    }

    /// 在 `dir` 里运行，返回标准输出。不让它提问（没有终端，会一直等着）、不提示升级、不加颜色、不分页。
    /// 失败时：要登录的报 `ghSignedOut`，别的报 `ghFailed`，带上它报错的第一行。
    pub fn run(&self, dir: &Path, args: &[&str]) -> Result<String> {
        let mut cmd = crate::process::command(&self.program);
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

#[cfg(test)]
mod tests {
    use super::*;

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
