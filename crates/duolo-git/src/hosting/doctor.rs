//! Why reviews don't work for a repository: which host its remote is on, whether `gh` or `glab` is there and signed
//! in, whether the host answers and how much of its rate limit is left. Every step is reported, a failed one with
//! the reason, so someone with a self-hosted GitLab (another port, a subfolder, a private CA, a VPN) sees where it
//! stops. Asked for by the user; never on a timer.

use std::path::Path;

use duolo_core::forge::remote_host;
use duolo_core::github::Gh;
use duolo_core::gitlab::Glab;
use serde::Serialize;

use super::{identify, Forge, Identity};

/// How long each step may take: a host behind a VPN that isn't connected fails fast.
const STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// What was found for one repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    /// The remote's address without a password or token in it.
    pub remote: String,
    pub host: String,
    /// None when Duolo can only push there.
    pub forge: Option<Forge>,
    /// `gh version 2.87.3`, `glab 1.140.0`; None when it isn't installed.
    pub cli: Option<String>,
    /// The signed-in account, as the host answered.
    pub account: Option<String>,
    /// The server's version (GitLab only: it decides what an older instance can do).
    pub server: Option<String>,
    pub rate: Option<RateLimit>,
    /// Why it stopped, in the user's language; None when everything answered.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RateLimit {
    pub remaining: u64,
    pub limit: u64,
    /// Unix seconds when it fills up again.
    pub reset: u64,
}

/// Checks step by step (see the module) the remote `branch`'s review is looked up on, as [`super::hosting`] does.
pub fn diagnose(worktree: &Path, branch: &str) -> Diagnosis {
    let mut out = Diagnosis::default();
    let remote = super::remote::push_remote(worktree, branch).unwrap_or_else(|_| "origin".into());
    let remote = remote.as_str();
    let Some(url) = crate::remote_url(worktree, remote) else {
        out.problem = Some(duolo_core::error::describe(&duolo_core::UserError::NoRemote.into()));
        return out;
    };
    out.remote = without_secret(&url);
    out.host = remote_host(&url).unwrap_or_default();
    let fail = |out: &mut Diagnosis, err: anyhow::Error| out.problem = Some(duolo_core::error::describe(&err));
    match identify(worktree, remote) {
        Err(err) => fail(&mut out, err),
        Ok(Identity::Unknown { .. }) => {}
        Ok(Identity::GitHub(repo)) => {
            out.forge = Some(Forge::GitHub);
            out.host = repo.host.clone();
            let gh = match Gh::find() {
                Ok(gh) => gh.within(STEP_TIMEOUT),
                Err(err) => return Diagnosis { problem: Some(duolo_core::error::describe(&err)), ..out },
            };
            out.cli = gh.run(worktree, &["--version"]).ok().and_then(|v| v.lines().next().map(String::from));
            let host = repo.host.as_str();
            match gh.run(worktree, &["api", "--hostname", host, "user", "--jq", ".login"]) {
                Ok(login) => out.account = Some(login.trim().to_string()),
                Err(err) => return Diagnosis { problem: Some(duolo_core::error::describe(&err)), ..out },
            }
            // A GitHub Enterprise server with rate limiting turned off has no such endpoint.
            if let Ok(core) = gh.run(worktree, &["api", "--hostname", host, "rate_limit", "--jq", ".resources.core"]) {
                out.rate = github_rate(&core);
            }
            if let Err(err) =
                gh.run(worktree, &["api", "--hostname", host, &format!("repos/{}/{}", repo.owner, repo.name)])
            {
                fail(&mut out, err);
            }
        }
        Ok(Identity::GitLab(repo)) => {
            out.forge = Some(Forge::GitLab);
            out.host = repo.host.clone();
            let glab = match Glab::find() {
                Ok(glab) => glab.within(STEP_TIMEOUT),
                Err(err) => return Diagnosis { problem: Some(duolo_core::error::describe(&err)), ..out },
            };
            out.cli = glab.run(&repo.host, &["version"]).ok().and_then(|v| v.lines().next().map(String::from));
            match glab.run(&repo.host, &["api", "--include", "user"]) {
                Ok(answer) => {
                    let (headers, body) =
                        answer.split_once("\n\n").or_else(|| answer.split_once("\r\n\r\n")).unwrap_or(("", &answer));
                    out.rate = gitlab_rate(headers);
                    out.account = serde_json::from_str::<serde_json::Value>(body)
                        .ok()
                        .and_then(|v| v["username"].as_str().map(String::from));
                }
                Err(err) => return Diagnosis { problem: Some(duolo_core::error::describe(&err)), ..out },
            }
            out.server = glab
                .api(&repo.host, "GET", "version", None)
                .ok()
                .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
                .and_then(|v| v["version"].as_str().map(String::from));
            if let Err(err) = glab.api(&repo.host, "GET", &format!("projects/{}", repo.id()), None) {
                fail(&mut out, err);
            }
        }
    }
    out
}

/// `https://user:token@host/x.git` → `https://host/x.git`: shown and sent to the client, it must not carry a secret.
fn without_secret(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) =
                rest.split_once('/').map(|(a, p)| (a, format!("/{p}"))).unwrap_or((rest, String::new()));
            match authority.rsplit_once('@') {
                // `ssh://git@host` names a user, not a secret.
                Some((user, host)) if user.contains(':') || scheme.starts_with("http") => {
                    format!("{scheme}://{host}{path}")
                }
                _ => url.to_string(),
            }
        }
        None => url.to_string(),
    }
}

fn github_rate(core: &str) -> Option<RateLimit> {
    let v: serde_json::Value = serde_json::from_str(core).ok()?;
    Some(RateLimit { remaining: v["remaining"].as_u64()?, limit: v["limit"].as_u64()?, reset: v["reset"].as_u64()? })
}

/// GitLab sends its limit as headers (`RateLimit-Remaining: 1999`); an instance may turn it off and send none.
fn gitlab_rate(headers: &str) -> Option<RateLimit> {
    let header = |name: &str| {
        headers.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case(name).then(|| v.trim().parse::<u64>().ok()).flatten()
        })
    };
    Some(RateLimit {
        remaining: header("RateLimit-Remaining")?,
        limit: header("RateLimit-Limit")?,
        reset: header("RateLimit-Reset").unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_left_out_of_the_address() {
        assert_eq!(without_secret("https://ann:glpat-x@git.corp/g/p.git"), "https://git.corp/g/p.git");
        assert_eq!(without_secret("https://oauth2:tok@gitlab.com:8443/g/p"), "https://gitlab.com:8443/g/p");
        assert_eq!(without_secret("http://token@10.0.0.5/p.git"), "http://10.0.0.5/p.git");
        assert_eq!(without_secret("ssh://git@git.corp:2222/g/p.git"), "ssh://git@git.corp:2222/g/p.git");
        assert_eq!(without_secret("git@github.com:a/b.git"), "git@github.com:a/b.git");
    }

    #[test]
    fn rate_limits_from_either_host() {
        assert_eq!(
            github_rate(r#"{"limit":5000,"remaining":4373,"reset":1797876570,"used":627}"#),
            Some(RateLimit { remaining: 4373, limit: 5000, reset: 1797876570 })
        );
        let headers = "HTTP/2.0 200 OK\nRatelimit-Limit: 2000\nratelimit-remaining: 1999\nRatelimit-Reset: 1797875820";
        assert_eq!(gitlab_rate(headers), Some(RateLimit { remaining: 1999, limit: 2000, reset: 1797875820 }));
        // An instance with rate limits turned off.
        assert_eq!(gitlab_rate("HTTP/1.1 200 OK\nServer: nginx"), None);
    }
}
