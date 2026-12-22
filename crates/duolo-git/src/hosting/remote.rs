//! Pushing a task's branch and the checks before a push: plain git, the same on every host.

use std::path::Path;

use anyhow::Result;
use duolo_core::UserError;

use super::{Forge, Identity};
use crate::{git, git_with};

/// The branches a pull request can go into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrTarget {
    /// The remote it is pushed to.
    pub remote: String,
    /// The task's branch.
    pub head: String,
    /// The remote's branches.
    pub branches: Vec<String>,
    /// The default: the task's base (or the remote branch it tracks) while it is on the remote, otherwise the
    /// remote's default branch, otherwise main or master.
    pub base: String,
    /// The remote's host when Duolo can only push there: the pull request's title and description have no use.
    pub pushed_only: Option<String>,
    /// The code host it is on (GitLab without `glab` too, so the dialog can say to install it).
    pub forge: Option<Forge>,
    /// The repository's pull request template, to start the description from.
    pub template: Option<String>,
}

/// Fetches the remote's `base` and checks the branch has commits it lacks, so the host's own raw error ("Head sha
/// can't be blank") never reaches the user. Returns the branch's name. Changes nothing.
pub(super) fn push_for_review(worktree: &Path, remote: &str, base: &str) -> Result<String> {
    let branch = git(worktree, &["symbolic-ref", "--quiet", "--short", "HEAD"]).map_err(|_| UserError::NotOnBranch)?;
    let base = base.trim();
    let tracking = format!("refs/remotes/{remote}/{base}");
    let fetched = git_with(
        worktree,
        &["fetch", "--quiet", "--no-tags", remote, &format!("+refs/heads/{base}:{tracking}")],
        &quiet(),
    );
    if fetched.is_err() {
        return Err(UserError::PrBaseMissing { base: base.to_string() }.into());
    }
    if git(worktree, &["rev-list", "--count", &format!("{tracking}..HEAD")])? == "0" {
        return Err(UserError::PrNoCommits { base: base.to_string() }.into());
    }
    Ok(branch)
}

/// Pushes `branch` to the same name on `remote`, tracking it.
pub(super) fn push_branch(worktree: &Path, remote: &str, branch: &str) -> Result<()> {
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    git_with(worktree, &["push", "--quiet", "--set-upstream", remote, &refspec], &quiet())?;
    Ok(())
}

/// [`push_branch`] to a host Duolo can only push to, keeping the link its server prints for opening a merge
/// request (GitLab, Gitea and Bitbucket print one on a push); empty when it printed none.
pub(super) fn push_branch_saying(worktree: &Path, remote: &str, branch: &str) -> Result<String> {
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let args = ["push", "--set-upstream", remote, refspec.as_str()];
    let mut cmd = crate::git_command();
    cmd.arg("-C").arg(worktree).args(args).envs(quiet()).stdin(std::process::Stdio::null());
    let output = cmd.output().map_err(|_| UserError::GitMissing)?;
    let said = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        return Err(UserError::GitFailed { command: args.join(" "), detail: said.trim().to_string() }.into());
    }
    Ok(merge_request_link(&said).unwrap_or_default())
}

/// The link the server's messages on a push give for creating a merge request: the first after it says so ("To
/// create a merge request for … visit:", "Create a new pull request for …:"), or one that is such a page itself. An
/// announcement's link is not it.
fn merge_request_link(said: &str) -> Option<String> {
    let mut asked = false;
    for line in said.lines().filter_map(|line| line.trim().strip_prefix("remote:")) {
        let lower = line.to_ascii_lowercase();
        asked |= lower.contains("merge request") || lower.contains("pull request");
        let link = line.split_whitespace().find(|w| w.starts_with("https://") || w.starts_with("http://"));
        let creates =
            |url: &str| ["/merge_requests/new", "/pull-requests/new", "/compare/"].iter().any(|p| url.contains(p));
        if let Some(link) = link.filter(|url| asked || creates(url)) {
            return Some(link.to_string());
        }
    }
    None
}

/// Pushing and asking a remote, git asks nothing (there is no terminal: it would wait forever).
fn quiet() -> [(&'static str, &'static std::ffi::OsStr); 1] {
    [("GIT_TERMINAL_PROMPT", std::ffi::OsStr::new("0"))]
}

/// The remote the base tracks; otherwise origin; otherwise the only one.
pub(super) fn pick_remote(worktree: &Path, base: &str) -> Result<String> {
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
pub(super) fn push_remote(worktree: &Path, branch: &str) -> Result<String> {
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

/// The branches a pull request can go into and the default (see [`PrTarget`]). Asks the remote once; when it can't be
/// reached, the remote branches known locally.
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
    let (forge, pushed_only) = match super::identify(worktree, &remote) {
        Ok(Identity::GitHub(_)) => (Some(Forge::GitHub), None),
        // Without `glab` it is only pushed to, but it is still GitLab: the dialog says to install it.
        Ok(Identity::GitLab(repo)) => (
            Some(Forge::GitLab),
            (!duolo_core::gitlab::Glab::find()
                .is_ok_and(|glab| glab.known_hosts().iter().any(|h| h.host == repo.host)))
            .then_some(repo.host),
        ),
        Ok(Identity::Unknown { host }) => (None, Some(host)),
        Err(_) => (None, None),
    };
    let template = forge.and_then(|forge| super::template(worktree, forge));
    Ok(PrTarget { remote, head, branches, base, pushed_only, forge, template })
}

/// `git ls-remote --symref <remote> HEAD refs/heads/*`'s output: the remote's branches and its default.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{add_worktree, commit_all, current_branch, init_repo};
    use duolo_core::forge::remote_host;

    #[test]
    fn a_remote_not_on_github_is_only_pushed_with_the_link_its_server_printed() {
        assert_eq!(remote_host("http://10.1.160.67/zhsf/ga/bmj-api.git").as_deref(), Some("10.1.160.67"));
        assert_eq!(remote_host("ssh://git@gitlab.example.com:2222/a/b.git").as_deref(), Some("gitlab.example.com"));
        assert_eq!(remote_host("git@gitlab.example.com:a/b.git").as_deref(), Some("gitlab.example.com"));
        assert_eq!(remote_host("/srv/git/b.git"), None);
        let said = "remote: \nremote: To create a merge request for feat, visit:\nremote:   \
                    http://10.1.160.67/zhsf/ga/bmj-api/-/merge_requests/new?merge_request%5Bsource_branch%5D=feat\n\
                    To http://10.1.160.67/zhsf/ga/bmj-api.git\n * [new branch]      feat -> feat\n";
        assert_eq!(
            merge_request_link(said).as_deref(),
            Some("http://10.1.160.67/zhsf/ga/bmj-api/-/merge_requests/new?merge_request%5Bsource_branch%5D=feat")
        );
        assert_eq!(merge_request_link("To http://host/a.git\n"), None, "only the server's own messages");
        let announced = format!("remote: Maintenance tonight, see https://status.example.com\n{said}");
        assert_eq!(merge_request_link(&announced), merge_request_link(said), "not the announcement's link");
        assert_eq!(merge_request_link("remote: Read https://example.com/help\n"), None);
        let gitea = "remote: Create a new pull request for 'feat':\nremote:   https://git.example.com/o/r/compare/main...feat\n";
        assert_eq!(merge_request_link(gitea).as_deref(), Some("https://git.example.com/o/r/compare/main...feat"));

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        crate::init_repo(&repo).unwrap();
        let base = crate::current_branch(&repo).unwrap();
        let remote = dir.path().join("remote.git");
        git(dir.path(), &["clone", "--bare", "-q", repo.to_str().unwrap(), remote.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["checkout", "-q", "-b", "feat"]).unwrap();
        let missing = push_for_review(&repo, "origin", "develop").unwrap_err();
        assert!(matches!(missing.downcast_ref(), Some(UserError::PrBaseMissing { .. })));
        let nothing = push_for_review(&repo, "origin", &base).unwrap_err();
        assert!(matches!(nothing.downcast_ref(), Some(UserError::PrNoCommits { .. })));
        std::fs::write(repo.join("b.txt"), "b\n").unwrap();
        crate::commit_all(&repo, "Add b").unwrap();
        let branch = push_for_review(&repo, "origin", &base).unwrap();
        assert_eq!(push_branch_saying(&repo, "origin", &branch).unwrap(), "", "a local remote prints no link");
        assert_eq!(git(&remote, &["rev-parse", "feat"]).unwrap(), git(&repo, &["rev-parse", "HEAD"]).unwrap());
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

    /// The task's base was deleted on the remote: the default becomes the remote's default branch.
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
