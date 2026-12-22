//! Which code host a repository's remote is on (GitHub or GitLab) and where: the part every layer shares. Talking to
//! a host is in [`crate::github`] and [`crate::gitlab`]; pull requests and merge requests in `duolo_git::hosting`.

use serde::{Deserialize, Serialize};

use crate::github::GitHubRepo;
use crate::gitlab::{GitLabRepo, KnownHost};

/// A code host Duolo opens pull requests (GitLab: merge requests) on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Forge {
    GitHub,
    GitLab,
}

impl Forge {
    /// How the desktop and phones name it: `github` or `gitlab`.
    pub fn code(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        }
    }
}

/// A repository on a code host, as a remote URL names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgeRepo {
    GitHub(GitHubRepo),
    GitLab(GitLabRepo),
}

impl ForgeRepo {
    /// The repository `url` points to: GitHub by its address (see [`GitHubRepo::from_remote`]), GitLab when the host
    /// is gitlab.com or one `glab` is signed in to (`known`). None for anything else, or a local path.
    pub fn from_remote(url: &str, known: &[KnownHost]) -> Option<Self> {
        if let Some(repo) = GitHubRepo::from_remote(url) {
            return Some(Self::GitHub(repo));
        }
        GitLabRepo::from_remote(url, known).map(Self::GitLab)
    }

    pub fn forge(&self) -> Forge {
        match self {
            Self::GitHub(_) => Forge::GitHub,
            Self::GitLab(_) => Forge::GitLab,
        }
    }

    pub fn host(&self) -> &str {
        match self {
            Self::GitHub(repo) => &repo.host,
            Self::GitLab(repo) => &repo.host,
        }
    }
}

/// The host an ssh alias stands for (`ssh -G` prints the configuration it would use); None without ssh.
fn ssh_hostname(alias: &str) -> Option<String> {
    if alias.starts_with('-') {
        return None;
    }
    let out = crate::process::output_tree_within(
        crate::process::command("ssh").args(["-G", alias]),
        std::time::Duration::from_secs(3),
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find_map(|l| l.strip_prefix("hostname "))?;
    Some(line.trim().to_ascii_lowercase()).filter(|h| !h.is_empty())
}

/// `https://host[:port]/a/b`, `ssh://user@host/a/b` or scp-style `user@host:a/b` → `host`.
pub fn remote_host(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.split('/').next()?,
        None => url.split_once(':')?.0,
    };
    let host = rest.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    (!host.is_empty() && !url.starts_with("file:") && !url.starts_with('/')).then_some(host)
}

/// Resolve only configured hosts. An SSH alias may have a different name from the API host.
pub fn resolve(dir: &std::path::Path, url: &str) -> Option<ForgeRepo> {
    if let Some(repo) = ForgeRepo::from_remote(url, &[]) {
        return Some(repo);
    }
    let url = url.trim();
    let host = remote_host(url)?;
    let mut urls = vec![url.to_owned()];
    if !url.contains("://") || url.starts_with("ssh://") {
        if let Some(real) = ssh_hostname(&host).filter(|h| h != &host) {
            let authority = url.split_once("://").map_or(url, |(_, rest)| rest);
            let start =
                url.len() - authority.len() + authority.split([':', '/']).next()?.rfind('@').map_or(0, |i| i + 1);
            if !url.get(start..start + host.len())?.eq_ignore_ascii_case(&host) {
                return None;
            }
            let mut resolved = url.to_owned();
            resolved.replace_range(start..start + host.len(), &real);
            urls.push(resolved);
        }
    }
    let known = crate::gitlab::Glab::find().map(|g| g.known_hosts()).unwrap_or_default();
    for candidate in &urls {
        if let Some(repo) = ForgeRepo::from_remote(candidate, &known) {
            return Some(repo);
        }
    }
    let gh = crate::github::Gh::find().ok()?;
    for candidate in &urls {
        let host = remote_host(candidate)?;
        if !gh.signed_in_to(dir, &host) {
            continue;
        }
        let path = match candidate.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?.1,
            None => candidate.split_once(':')?.1,
        };
        let mut repo = GitHubRepo::from_remote(&format!("https://github.com/{path}"))?;
        repo.host = host;
        return Some(ForgeRepo::GitHub(repo));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_name_their_host() {
        let github = ForgeRepo::from_remote("git@github.com:acme/shop.git", &[]).unwrap();
        assert_eq!((github.forge(), github.host()), (Forge::GitHub, "github.com"));
        let gitlab = ForgeRepo::from_remote("https://gitlab.com/acme/web/shop", &[]).unwrap();
        assert_eq!((gitlab.forge(), gitlab.host()), (Forge::GitLab, "gitlab.com"));
        assert_eq!(ForgeRepo::from_remote("https://git.corp.example/a/b.git", &[]), None);
        let known = [KnownHost { host: "git.corp.example".into(), subfolder: None }];
        assert_eq!(
            ForgeRepo::from_remote("https://git.corp.example/a/b.git", &known).map(|r| r.forge()),
            Some(Forge::GitLab)
        );
        assert_eq!(serde_json::to_string(&Forge::GitLab).unwrap(), "\"gitlab\"");
    }
}
