//! Pull requests (GitLab: merge requests) on the code host a task's remote is on: GitHub through `gh`, GitLab
//! (gitlab.com or an instance someone runs themselves) through `glab`. Everything above this module sees only the
//! types here; which host it is shows as [`Forge`]. Pushing and the checks before a push are plain git
//! ([`remote`]); a remote on neither host is only pushed to. See docs/design/code-hosts.md.

mod doctor;
mod github;
mod gitlab;
mod remote;

use std::path::Path;

use anyhow::Result;
use duolo_core::UserError;

pub use doctor::{diagnose, Diagnosis, RateLimit};
pub use duolo_core::forge::{Forge, ForgeRepo};
pub use duolo_core::github::{Gh, GitHubRepo};
pub use duolo_core::gitlab::{GitLabRepo, Glab};
pub use remote::{merge_unpushed, pr_target, push_check, push_merged, PrTarget};

use crate::git;

/// Where a repository is on GitHub (its `origin` remote).
pub fn github_repo(repo: &Path) -> Result<GitHubRepo> {
    crate::remote_url(repo, "origin")
        .as_deref()
        .and_then(GitHubRepo::from_remote)
        .ok_or_else(|| UserError::NotGitHubRepo { path: repo.display().to_string() }.into())
}

/// A pull request to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDraft {
    pub title: String,
    pub body: String,
    /// The branch on the remote it goes into (see [`pr_target`]).
    pub base: String,
    /// Opened as a draft: not ready for review yet.
    pub draft: bool,
}

/// A pull request opened (or found open) for a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub url: String,
    /// The branch already had an open one: its new commits were pushed, no second one opened.
    pub existed: bool,
    /// The remote's host when Duolo can only push there (see [`Located::PushOnly`]): only the branch was pushed,
    /// and `url` is the link the server printed for creating one (empty when it printed none).
    pub pushed_only: Option<String>,
    /// The host it is on; None when only pushed.
    pub forge: Option<Forge>,
    /// Its number (GitLab: the merge request's `iid`); 0 when only pushed.
    pub number: u64,
    /// The remote it was pushed to and opened through: later edits go through the same one, not wherever the
    /// branch pushes by default (a fork's `pushRemote` may have a #N of its own).
    pub remote: String,
}

/// How a pull request's checks went, worst first (as Orca rolls a task's pull requests up).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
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

    /// The worst of `all` (Neutral for none).
    pub fn worst(all: impl IntoIterator<Item = Self>) -> Self {
        all.into_iter().min().unwrap_or(Self::Neutral)
    }
}

/// Open, merged or closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReviewState {
    Open,
    Merged,
    Closed,
}

impl ReviewState {
    pub fn code(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }
}

/// Whether the host would merge it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mergeable {
    Yes,
    /// The branch conflicts with the base.
    Conflicts,
    /// Something else stands in the way: checks, approvals, open discussions, a draft.
    Blocked,
    /// Not worked out yet.
    Unknown,
}

impl Mergeable {
    pub fn code(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::Conflicts => "conflicts",
            Self::Blocked => "blocked",
            Self::Unknown => "unknown",
        }
    }
}

/// A pull request as its host has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub forge: Forge,
    /// GitHub's number, GitLab's `iid`.
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: ReviewState,
    pub draft: bool,
    /// Its checks rolled up (GitLab: its latest pipeline).
    pub checks: Checks,
    /// The commit at its head.
    pub head: String,
    /// The branch it comes from and the one it goes into.
    pub branch: String,
    pub base: String,
    pub mergeable: Mergeable,
    pub reviewers: Vec<String>,
    pub auto_merge: bool,
    /// GitLab: how many comments people left on it (`user_notes_count`), read with it. 0 on GitHub, which counts
    /// them in [`Hosting::activity`].
    pub notes: u64,
}

/// One check of a pull request: a GitHub check run or status, a GitLab pipeline job.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Check {
    pub name: String,
    /// The workflow (GitHub) or stage (GitLab) it belongs to, when it has one.
    pub group: String,
    pub state: Checks,
    /// Its page.
    pub url: String,
    /// What reads its log and reruns it: a GitHub Actions job id, a GitLab job id. Empty for a check run by
    /// something else (an outside CI's status), whose log is only on its page.
    pub job: String,
    /// The GitHub Actions run or GitLab pipeline it is part of (empty for an outside CI's status).
    pub run: String,
}

/// A review discussion: comments on a line (or on the whole pull request) with their replies.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Thread {
    pub id: String,
    /// The file and line it is on; None for one on the whole pull request.
    pub path: Option<String>,
    pub line: Option<u32>,
    pub resolved: bool,
    /// It can be marked resolved (GitHub: a review thread; GitLab: a resolvable discussion).
    pub resolvable: bool,
    /// Older than the latest push: the lines it was on have changed since.
    pub outdated: bool,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Note {
    pub author: String,
    pub body: String,
}

/// How a pull request is merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeHow {
    Merge,
    Squash,
    /// GitHub: rebase the commits onto the base. GitLab merges as the project is set to (its own fast-forward or
    /// merge-commit setting), so it isn't offered there.
    Rebase,
}

impl MergeHow {
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "merge" => Some(Self::Merge),
            "squash" => Some(Self::Squash),
            "rebase" => Some(Self::Rebase),
            _ => None,
        }
    }
}

/// A change to a pull request's own fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewEdit {
    pub title: Option<String>,
    pub body: Option<String>,
    /// Logins (GitHub) or usernames (GitLab) to ask for a review; GitLab's free edition keeps only the first.
    pub reviewers: Vec<String>,
    /// Another branch to merge into: a stacked review moves down when the one under it is merged.
    pub base: Option<String>,
}

/// A review next to another in a stack: its branch is the other's base, or the other way round.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StackEntry {
    pub number: u64,
    pub url: String,
    pub title: String,
    pub branch: String,
    pub base: String,
}

impl From<&Review> for StackEntry {
    fn from(r: &Review) -> Self {
        Self {
            number: r.number,
            url: r.url.clone(),
            title: r.title.clone(),
            branch: r.branch.clone(),
            base: r.base.clone(),
        }
    }
}

/// Where `review` sits among the repository's open reviews: those under it, nearest last (each one's branch is the
/// base of the next), and those stacked directly on it. A branch two open reviews come from is ambiguous: the walk
/// down stops there.
pub fn stack_of(review: &Review, open: &[Review]) -> (Vec<StackEntry>, Vec<StackEntry>) {
    let mut below = Vec::new();
    let mut base = review.base.as_str();
    while below.len() < 20 {
        let mut under = open.iter().filter(|r| r.branch == base && r.number != review.number);
        match (under.next(), under.next()) {
            (Some(parent), None) if !below.iter().any(|e: &StackEntry| e.number == parent.number) => {
                below.push(StackEntry::from(parent));
                base = parent.base.as_str();
            }
            _ => break,
        }
    }
    below.reverse();
    let above =
        open.iter().filter(|r| r.base == review.branch && r.number != review.number).map(StackEntry::from).collect();
    (below, above)
}

/// How many files of a pull request are read from the host: past that, the review is better read on its page.
/// A line on the new side of a review's diff, as a line comment needs it: GitLab also wants the line's number in the
/// old file when it is unchanged, and the file's old path when it was renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineAt {
    pub path: String,
    pub old_path: String,
    pub line: u32,
    /// Its number before the change: Some for an unchanged (context) line, None for an added one.
    pub old_line: Option<u32>,
}

impl LineAt {
    /// `line` of `path` as the host's diff shows it on the new side; None when the diff doesn't show it there.
    pub fn find(files: &RemoteFiles, path: &str, line: u32) -> Option<Self> {
        if line == 0 {
            return None;
        }
        files.files.iter().filter(|f| f.change.path == path).find_map(|f| {
            let l = f.diff.hunks.iter().flat_map(|h| &h.lines).find(|l| l.new == Some(line))?;
            Some(Self {
                path: path.to_string(),
                old_path: f.change.old_path.clone().unwrap_or_else(|| path.to_string()),
                line,
                old_line: l.old,
            })
        })
    }
}

pub const MAX_REMOTE_FILES: usize = 300;

/// A file a pull request changes, as the host has it. It can differ from the task's checkout (commits not pushed
/// yet, or pushed by someone else).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub change: crate::FileChange,
    pub diff: crate::FileDiff,
    /// GitHub: the signed-in user marked it viewed (and it hasn't changed since). None on a host that keeps no such
    /// mark: GitLab keeps it in the browser only.
    pub viewed: Option<bool>,
}

/// The files of a pull request, in the host's order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteFiles {
    pub files: Vec<RemoteFile>,
    /// It changes more than [`MAX_REMOTE_FILES`] files: the rest are only on its page.
    pub more: bool,
}

/// Someone who can be asked to review: a GitHub login or a GitLab username.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Person {
    pub login: String,
    /// The display name, when it has one.
    pub name: String,
}

/// One of the signed-in user's repositories, offered to clone when adding a project.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRepo {
    /// `owner/name` (GitLab: the project's full path).
    pub name: String,
    pub url: String,
    pub description: String,
    pub private: bool,
    /// `github` or `gitlab`.
    pub forge: Forge,
    /// The host it is on (`github.com`, `gitlab.com`, `git.corp.example`).
    pub host: String,
}

/// What a code host does with a repository's pull requests. One per repository; each call is one or a few calls to
/// the host's command line, asking the network: never under the engine's lock.
pub trait Hosting: Send + Sync {
    fn forge(&self) -> Forge;
    /// Open reviews with a source branch in this repository.
    fn open_reviews(&self) -> Result<Vec<Review>>;
    /// Prefer an open review, otherwise the latest one on this branch.
    fn review_for_branch(&self, branch: &str) -> Result<Option<Review>>;
    /// The pull request `number`.
    fn review(&self, number: u64) -> Result<Review>;
    /// Opens a pull request from `head` (already pushed) and returns its number and page.
    fn create(&self, head: &str, draft: &PullRequestDraft) -> Result<(u64, String)>;
    fn body(&self, number: u64) -> Result<String>;
    fn edit(&self, number: u64, edit: &ReviewEdit) -> Result<()>;
    /// Its checks, as they are on its head now.
    fn checks(&self, review: &Review) -> Result<Vec<Check>>;
    /// The end of a failed check's log: at most `lines` lines, without colours or timestamps. Empty when the host
    /// keeps none (an outside CI's status).
    fn check_log(&self, check: &Check, lines: usize) -> Result<String>;
    fn retry_job(&self, review: &Review, check: &Check) -> Result<()>;
    fn cancel_auto_merge(&self, review: &Review) -> Result<()>;
    fn remove_reviewer(&self, review: &Review, name: &str) -> Result<()>;
    /// Runs its failed checks again.
    fn rerun_failed(&self, review: &Review, failed: &[Check]) -> Result<()>;
    fn threads(&self, review: &Review) -> Result<Vec<Thread>>;
    fn reply(&self, review: &Review, thread: &str, body: &str) -> Result<()>;
    fn resolve(&self, review: &Review, thread: &str) -> Result<()>;
    /// A comment on the whole pull request.
    fn comment(&self, review: &Review, body: &str) -> Result<()>;
    /// A comment on a line of a file at its head, where the host's diff shows it (see [`LineAt::find`]).
    fn line_comment(&self, review: &Review, at: &LineAt, body: &str) -> Result<()>;
    /// Merges it now, or with `auto` once its checks pass. Returns whether it is merged now.
    fn merge(&self, review: &Review, how: MergeHow, auto: bool) -> Result<bool>;
    /// Closes it (`open` false) or opens it again.
    fn set_open(&self, review: &Review, open: bool) -> Result<()>;
    /// Marks it ready for review (`draft` false) or a draft again.
    fn set_draft(&self, review: &Review, draft: bool) -> Result<()>;
    /// The files it changes, with their patches, as the host has them (up to [`MAX_REMOTE_FILES`]).
    fn files(&self, review: &Review) -> Result<RemoteFiles>;
    /// Marks a file viewed or not for the signed-in user. Only where [`RemoteFile::viewed`] is Some.
    fn set_viewed(&self, review: &Review, path: &str, viewed: bool) -> Result<()>;
    /// Who can be asked to review it (people with access to the repository), up to 100.
    fn people(&self, review: &Review) -> Result<Vec<Person>>;
    /// A count that grows when people comment on it or review it: a change means someone said something. At most
    /// one call (none on GitLab, where it comes with the review).
    fn activity(&self, review: &Review) -> Result<u64>;
}

/// Which code host a remote is on, before anything is asked of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Identity {
    GitHub(GitHubRepo),
    GitLab(GitLabRepo),
    /// Neither GitHub nor a GitLab Duolo can tell: only pushed to.
    Unknown {
        host: String,
    },
}

/// What `remote` of `worktree` is on: GitHub by its address, an ssh alias for it or a host `gh` is signed in to
/// (GitHub Enterprise under another name); GitLab when it is gitlab.com or a host `glab` is signed in to (an
/// instance's name can be anything, so no other is guessed). Reads `glab`'s signed-in hosts (cached for a minute)
/// and, for an ssh alias, `ssh -G`.
pub fn identify(worktree: &Path, remote: &str) -> Result<Identity> {
    let url = crate::remote_url(worktree, remote).ok_or(UserError::NoRemote)?;
    Ok(match duolo_core::forge::resolve(worktree, &url) {
        Some(ForgeRepo::GitHub(repo)) => Identity::GitHub(repo),
        Some(ForgeRepo::GitLab(repo)) => Identity::GitLab(repo),
        None => Identity::Unknown { host: duolo_core::forge::remote_host(&url).ok_or(UserError::NoRemote)? },
    })
}

impl Identity {
    pub fn forge(&self) -> Option<Forge> {
        match self {
            Self::GitHub(_) => Some(Forge::GitHub),
            Self::GitLab(_) => Some(Forge::GitLab),
            Self::Unknown { .. } => None,
        }
    }
}

/// What can be done with a repository's remote.
pub enum Located {
    Hosted(Box<dyn Hosting>),
    /// Neither GitHub nor a GitLab `glab` knows: the branch is only pushed. `forge` says which host it is when that
    /// is plain from the address but its command line isn't there (gitlab.com without `glab`).
    PushOnly {
        host: String,
        forge: Option<Forge>,
    },
}

impl std::fmt::Debug for Located {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Hosted(hosting) => f.debug_tuple("Hosted").field(&hosting.forge()).finish(),
            Self::PushOnly { host, forge } => {
                f.debug_struct("PushOnly").field("host", host).field("forge", forge).finish()
            }
        }
    }
}

/// [`identify`], then the host's command line to talk to it. GitHub without `gh` fails (`ghMissing`), as it always
/// has; GitLab without `glab` is only pushed to, saying so.
pub fn locate(worktree: &Path, remote: &str) -> Result<Located> {
    Ok(match identify(worktree, remote)? {
        Identity::GitHub(repo) => Located::Hosted(Box::new(github::GitHub::new(Gh::find()?, worktree, repo))),
        Identity::GitLab(repo) => match Glab::find() {
            Ok(glab) => Located::Hosted(Box::new(gitlab::GitLab::new(glab, repo))),
            Err(_) => Located::PushOnly { host: repo.host, forge: Some(Forge::GitLab) },
        },
        Identity::Unknown { host } => Located::PushOnly { host, forge: None },
    })
}

/// The code host of the remote `branch` is pushed to; `noCodeHost` when Duolo can only push there.
pub fn hosting(worktree: &Path, branch: &str) -> Result<Box<dyn Hosting>> {
    let remote = remote::push_remote(worktree, branch)?;
    match locate(worktree, &remote)? {
        Located::Hosted(hosting) => Ok(hosting),
        Located::PushOnly { forge: Some(Forge::GitLab), .. } => Err(UserError::GlabMissing.into()),
        Located::PushOnly { host, .. } => Err(UserError::NoCodeHost { host }.into()),
    }
}

/// Pushes `worktree`'s branch and opens a pull request (or uses the open one). Uncommitted changes aren't pushed:
/// commit them first. On a remote Duolo can only push to, only pushes.
pub fn create_pull_request(worktree: &Path, draft: &PullRequestDraft) -> Result<PullRequest> {
    let remote = remote::pick_remote(worktree, &draft.base)?;
    let located = locate(worktree, &remote)?;
    create_with(worktree, draft, &remote, located)
}

fn create_with(worktree: &Path, draft: &PullRequestDraft, remote: &str, located: Located) -> Result<PullRequest> {
    let branch = remote::push_for_review(worktree, remote, &draft.base)?;
    match located {
        Located::PushOnly { host, forge } => {
            let url = remote::push_branch_saying(worktree, remote, &branch)?;
            Ok(PullRequest { url, existed: false, pushed_only: Some(host), forge, number: 0, remote: remote.into() })
        }
        Located::Hosted(hosting) => {
            let forge = Some(hosting.forge());
            let link = if forge == Some(Forge::GitLab) {
                remote::push_branch_saying(worktree, remote, &branch)?
            } else {
                remote::push_branch(worktree, remote, &branch)?;
                String::new()
            };
            let publish = || -> Result<PullRequest> {
                if let Some(open) = hosting.review_for_branch(&branch)?.filter(|r| r.state == ReviewState::Open) {
                    return Ok(PullRequest {
                        url: open.url,
                        existed: true,
                        pushed_only: None,
                        forge,
                        number: open.number,
                        remote: remote.into(),
                    });
                }
                let (number, url) = hosting.create(&branch, draft)?;
                Ok(PullRequest { url, existed: false, pushed_only: None, forge, number, remote: remote.into() })
            };
            // Public projects can allow anonymous lookups but require sign-in at creation.
            publish().or_else(|err| match err.downcast_ref() {
                Some(UserError::GlabSignedOut { host }) => {
                    let remote = remote.into();
                    Ok(PullRequest {
                        url: link,
                        existed: false,
                        pushed_only: Some(host.clone()),
                        forge,
                        number: 0,
                        remote,
                    })
                }
                _ => Err(err),
            })
        }
    }
}

/// Existing reviews that can be used as a new task's starting branch. Fork heads may have the same
/// name as an unrelated local branch, so only include reviews from this repository.
/// Their branches not fetched yet (a teammate's new one) are fetched, in one go, so a task can start from
/// `origin/<branch>`.
pub fn review_bases(root: &Path) -> Result<Vec<Review>> {
    let reviews = match locate(root, "origin")? {
        Located::Hosted(host) => host.open_reviews()?,
        Located::PushOnly { host, .. } => return Err(UserError::NoCodeHost { host }.into()),
    };
    fetch_missing(root, &reviews);
    Ok(reviews)
}

/// Fetches the branches of `reviews` that `origin` has no remote-tracking ref for here. A failure leaves them out:
/// the picker still lists them, and starting from one says what is missing.
fn fetch_missing(root: &Path, reviews: &[Review]) {
    let refspecs: Vec<String> = reviews
        .iter()
        .map(|r| r.branch.as_str())
        .filter(|b| !b.is_empty() && !b.starts_with('-'))
        .filter(|b| git(root, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{b}")]).is_err())
        .map(|b| format!("+refs/heads/{b}:refs/remotes/origin/{b}"))
        .collect();
    if refspecs.is_empty() {
        return;
    }
    let fetch = |specs: &[String]| {
        let mut args = vec!["fetch", "--quiet", "--no-tags", "origin"];
        args.extend(specs.iter().map(String::as_str));
        crate::git_within(root, &args, crate::FETCH_TIMEOUT)
    };
    let Err(err) = fetch(&refspecs) else { return };
    // One branch gone from the remote by now (deleted after the list was read) fails the whole fetch: the others
    // are fetched one by one, a few at most.
    eprintln!("fetching the branches of open reviews: {err:#}");
    if refspecs.len() > 1 {
        for spec in refspecs.iter().take(FETCH_ONE_BY_ONE) {
            let _ = fetch(std::slice::from_ref(spec));
        }
    }
}

/// How many review branches are fetched one at a time when fetching them together failed.
const FETCH_ONE_BY_ONE: usize = 20;

/// The latest pull request from `branch`; None when it has none.
pub fn review_for_branch(worktree: &Path, branch: &str) -> Result<Option<Review>> {
    hosting(worktree, branch)?.review_for_branch(branch)
}

/// The description of `pr`, read where it was opened.
pub fn pull_request_body(worktree: &Path, pr: &PullRequest) -> Result<String> {
    opened_at(worktree, pr)?.body(pr.number)
}

/// Replaces the description of `pr`, where it was opened.
pub fn set_pull_request_body(worktree: &Path, pr: &PullRequest, body: &str) -> Result<()> {
    let edit = ReviewEdit { body: Some(body.to_string()), ..ReviewEdit::default() };
    opened_at(worktree, pr)?.edit(pr.number, &edit)
}

/// The host `pr` was opened on, through the remote it was opened through, and still the one its number is: a
/// remote changed since then is refused rather than edited by number.
fn opened_at(worktree: &Path, pr: &PullRequest) -> Result<Box<dyn Hosting>> {
    let Located::Hosted(host) = locate(worktree, &pr.remote)? else { return Err(UserError::RefreshPr.into()) };
    if pr.number == 0 || host.review(pr.number)?.url != pr.url {
        return Err(UserError::RefreshPr.into());
    }
    Ok(host)
}

/// The repository's pull request template, when it has one: `.github/pull_request_template.md` (and the other
/// places GitHub looks) on GitHub, `.gitlab/merge_request_templates/Default.md` (or the only one there) on GitLab.
/// Read from the checkout: no network.
pub fn template(worktree: &Path, forge: Forge) -> Option<String> {
    let root = worktree.canonicalize().ok()?;
    let read = |rel: &str| {
        let file = root.join(rel).canonicalize().ok()?;
        let info = file.metadata().ok()?;
        if !file.starts_with(&root) || !info.is_file() || info.len() > 64 * 1024 {
            return None;
        }
        std::fs::read_to_string(file).ok().filter(|t| !t.trim().is_empty())
    };
    match forge {
        Forge::GitHub => [
            ".github/pull_request_template.md",
            ".github/PULL_REQUEST_TEMPLATE.md",
            "pull_request_template.md",
            "PULL_REQUEST_TEMPLATE.md",
            "docs/pull_request_template.md",
            "docs/PULL_REQUEST_TEMPLATE.md",
        ]
        .into_iter()
        .find_map(read),
        Forge::GitLab => {
            let dir = worktree.join(".gitlab/merge_request_templates");
            read(".gitlab/merge_request_templates/Default.md")
                .or_else(|| read(".gitlab/merge_request_templates/default.md"))
                .or_else(|| {
                    let mut names: Vec<_> = std::fs::read_dir(&dir)
                        .ok()?
                        .filter_map(|e| e.ok()?.file_name().into_string().ok())
                        .filter(|n| n.ends_with(".md"))
                        .collect();
                    names.sort();
                    (names.len() == 1).then(|| read(&format!(".gitlab/merge_request_templates/{}", names[0]))).flatten()
                })
        }
    }
}

/// The signed-in user's repositories on GitHub and on each GitLab `glab` is signed in to, those worked on most
/// recently first within each host. A host that can't tell is left out; fails only when none can
/// (`ghMissing` / `ghSignedOut` when neither command line is there). Asks the network: takes a moment.
pub fn account_repos() -> Result<Vec<AccountRepo>> {
    let home = duolo_core::process::home_dir();
    let mut all = Vec::new();
    let mut first_err = None;
    match Gh::find().and_then(|gh| github::account_repos(&gh, &home)) {
        Ok(list) => all.extend(list),
        Err(err) => first_err = Some(err),
    }
    if let Ok(glab) = Glab::find() {
        for host in glab.known_hosts() {
            match gitlab::account_repos(&glab, &host.host) {
                Ok(list) => all.extend(list),
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
    }
    match (all.is_empty(), first_err) {
        (true, Some(err)) => Err(err),
        _ => Ok(all),
    }
}

/// `text` without terminal colour codes, carriage-return progress lines and GitLab's section markers, its last
/// `lines` lines at most.
pub(crate) fn log_tail(text: &str, lines: usize) -> String {
    let cleaned: Vec<String> = text
        .lines()
        .filter_map(|line| {
            let marker = line.contains("section_start:") || line.contains("section_end:");
            // A carriage return redraws the line: what is after the last one is what shows.
            let shown = line.rsplit('\r').next().unwrap_or(line);
            let shown = strip_ansi(shown);
            (!(marker && shown.trim().is_empty())).then_some(shown)
        })
        .collect();
    let start = cleaned.len().saturating_sub(lines);
    cleaned[start..].join("\n").trim_end().to_string()
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    // GitLab's markers sit after a colour reset: `section_start:…` may follow it on the same line.
    match out.find("section_start:").or_else(|| out.find("section_end:")) {
        Some(at) => {
            let rest = &out[at..];
            // `section_start:<time>:<name>` ends where the marker's own text does.
            let after = rest.splitn(3, ':').nth(2).map(|r| r.find(char::is_whitespace).map(|i| &r[i..]).unwrap_or(""));
            format!("{}{}", &out[..at], after.unwrap_or("")).trim_end().to_string()
        }
        None => out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::path::PathBuf;

    /// A fake command line: its arguments (and standard input) go into `<name>.log`; `answers` maps a word found in
    /// the arguments to what it prints. A `signed-out` file makes every call fail as `gh` does when signed out.
    #[cfg(unix)]
    fn fake(dir: &Path, name: &str, answers: &[(&str, &str)]) -> PathBuf {
        let script = dir.join(name);
        let d = dir.display();
        let mut cases = String::new();
        for (word, file) in answers {
            cases.push_str(&format!("  *'{word}'*) cat {d}/{file} 2>/dev/null; exit 0 ;;\n"));
        }
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s|' \"$@\" >> {d}/{name}.log\n[ -t 0 ] || cat >> {d}/{name}.log\necho >> {d}/{name}.log\n\
                 [ -e {d}/signed-out ] && {{ echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4; }}\n\
                 case \"$*\" in\n{cases}esac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    /// A repository with a bare `origin` holding its base, and a task's worktree one commit ahead of it.
    fn task_with_remote(dir: &Path) -> (PathBuf, PathBuf, String) {
        let repo = dir.join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "a\n").unwrap();
        crate::init_repo(&repo).unwrap();
        let base = crate::current_branch(&repo).unwrap();
        let remote = dir.join("remote.git");
        git(dir, &["init", "-q", "--bare", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["remote", "add", "origin", remote.to_str().unwrap()]).unwrap();
        git(&repo, &["push", "-q", "origin", &base]).unwrap();
        let wt = dir.join("wt");
        crate::add_worktree(&repo, &wt, "duolo/1-csv", "HEAD").unwrap();
        std::fs::write(wt.join("b.txt"), "b\n").unwrap();
        crate::commit_all(&wt, "Task").unwrap();
        (wt, remote, base)
    }

    /// A teammate's new review: its branch was never fetched here, and a task can start from it once the picker
    /// listed it.
    #[test]
    fn the_branches_of_listed_reviews_are_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, remote, base) = task_with_remote(dir.path());
        let repo = dir.path().join("repo");
        let other = dir.path().join("teammate");
        git(dir.path(), &["clone", "-q", remote.to_str().unwrap(), other.to_str().unwrap()]).unwrap();
        git(&other, &["checkout", "-q", "-b", "feat/x"]).unwrap();
        std::fs::write(other.join("x.txt"), "x\n").unwrap();
        git(&other, &["add", "x.txt"]).unwrap();
        git(&other, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "x"]).unwrap();
        git(&other, &["push", "-q", "origin", "feat/x"]).unwrap();
        assert_eq!(crate::tracking_name(&repo, "origin/feat/x"), None, "not fetched yet");

        let review =
            |branch: &str| Review { branch: branch.into(), base: base.clone(), ..open_review(9, branch, &base) };
        // `gone` was deleted on the remote after the list was read: the others still come.
        fetch_missing(&wt, &[review("gone"), review("feat/x"), review(&base), review("-gone")]);
        assert_eq!(crate::tracking_name(&repo, "origin/feat/x").as_deref(), Some("feat/x"));
        assert_eq!(crate::track_remote_branch(&repo, "origin/feat/x").unwrap().as_deref(), Some("feat/x"));
    }

    #[cfg(unix)]
    #[test]
    fn pushes_the_branch_and_opens_a_pull_request_on_github() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, remote, base) = task_with_remote(dir.path());
        std::fs::write(dir.path().join("created"), "Creating pull request\nhttps://github.com/o/r/pull/7\n").unwrap();
        std::fs::write(dir.path().join("existing"), "[]").unwrap();
        let gh = Gh::at(&fake(dir.path(), "gh", &[("pr list", "existing"), ("pr create", "created")]));
        let hosted = || {
            Located::Hosted(Box::new(github::GitHub::new(
                gh.clone(),
                &wt,
                GitHubRepo::from_remote("https://github.com/o/r").unwrap(),
            )))
        };
        let draft = PullRequestDraft {
            title: "Export CSV".into(),
            body: "Orders as CSV".into(),
            base: base.clone(),
            draft: false,
        };

        let pr = create_with(&wt, &draft, "origin", hosted()).unwrap();
        let opened = PullRequest {
            url: "https://github.com/o/r/pull/7".into(),
            existed: false,
            pushed_only: None,
            forge: Some(Forge::GitHub),
            number: 7,
            remote: "origin".into(),
        };
        assert_eq!(pr, opened);
        assert_eq!(git(&remote, &["rev-parse", "duolo/1-csv"]).unwrap(), git(&wt, &["rev-parse", "HEAD"]).unwrap());
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        let expected = format!("pr|create|--head|duolo/1-csv|--base|{base}|--title=Export CSV|--body=Orders as CSV|");
        assert!(log.contains(&expected), "{log}");

        // Signed out: as gh's own exit code says.
        std::fs::write(dir.path().join("signed-out"), "").unwrap();
        let err = create_with(&wt, &draft, "origin", hosted()).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::GhSignedOut)), "{err:#}");
        std::fs::remove_file(dir.path().join("signed-out")).unwrap();

        // One is open already: only pushed, none opened.
        std::fs::write(
            dir.path().join("existing"),
            r#"[
                {"number":9,"url":"https://github.com/o/r/pull/9","state":"OPEN","headRepositoryOwner":{"login":"fork"},"headRepository":{"name":"r"}},
                {"number":7,"url":"https://github.com/o/r/pull/7","state":"OPEN","headRepositoryOwner":{"login":"O"},"headRepository":{"name":"r"}}
            ]"#,
        )
        .unwrap();
        let pr = create_with(&wt, &draft, "origin", hosted()).unwrap();
        assert!(pr.existed && pr.number == 7);

        // The base has all of the task's commits: nothing to open.
        git(&wt, &["push", "-q", "origin", &format!("HEAD:{base}")]).unwrap();
        let err = create_with(&wt, &draft, "origin", hosted()).unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(UserError::PrNoCommits { .. })), "{err:#}");
    }

    #[cfg(unix)]
    #[test]
    fn opens_a_merge_request_on_gitlab() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, _remote, base) = task_with_remote(dir.path());
        std::fs::write(dir.path().join("none"), "[]").unwrap();
        std::fs::write(
            dir.path().join("created"),
            r#"{"iid":3,"web_url":"https://git.corp/team/shop/-/merge_requests/3"}"#,
        )
        .unwrap();
        let script = fake(dir.path(), "glab", &[("source_branch", "none"), ("--method POST", "created")]);
        let repo = GitLabRepo { host: "git.corp:8443".into(), path: "team/shop".into() };
        let hosted = Located::Hosted(Box::new(gitlab::GitLab::new(Glab::at(&script), repo)));
        let draft =
            PullRequestDraft { title: "Export CSV".into(), body: "Orders".into(), base: base.clone(), draft: true };
        let pr = create_with(&wt, &draft, "origin", hosted).unwrap();
        assert_eq!((pr.number, pr.forge, pr.existed), (3, Some(Forge::GitLab), false));
        assert_eq!(pr.url, "https://git.corp/team/shop/-/merge_requests/3");
        let log = std::fs::read_to_string(dir.path().join("glab.log")).unwrap();
        assert!(log.contains("projects/team%2Fshop/merge_requests?source_branch=duolo%2F1-csv&state=all"), "{log}");
        let input = log.split_once("--input|-|").unwrap().1.trim();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(input).unwrap(),
            serde_json::json!({
                "description":"Orders","source_branch":"duolo/1-csv","target_branch":base,"title":"Draft: Export CSV"
            })
        );
    }

    #[test]
    fn a_host_duolo_can_only_push_to_gets_the_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, remote, base) = task_with_remote(dir.path());
        let draft = PullRequestDraft { title: "T".into(), body: String::new(), base, draft: false };
        let only = Located::PushOnly { host: "git.example".into(), forge: None };
        let pr = create_with(&wt, &draft, "origin", only).unwrap();
        assert_eq!(
            pr,
            PullRequest {
                url: String::new(),
                existed: false,
                pushed_only: Some("git.example".into()),
                forge: None,
                number: 0,
                remote: "origin".into(),
            }
        );
        assert_eq!(git(&remote, &["rev-parse", "duolo/1-csv"]).unwrap(), git(&wt, &["rev-parse", "HEAD"]).unwrap());
    }

    #[test]
    fn log_tails_are_plain_text() {
        let log = "\u{1b}[0Ksection_start:1700000000:step_script\r\u{1b}[0K\u{1b}[32;1mExecuting\u{1b}[0;m\n\
                   $ npm test\n50%\r100%\nFAIL fixed.txt is missing\n\u{1b}[0Ksection_end:1700000001:step_script\r\u{1b}[0K\n\
                   \u{1b}[31;1mERROR: Job failed: exit code 1\u{1b}[0;m\n";
        assert_eq!(
            log_tail(log, 50),
            "Executing\n$ npm test\n100%\nFAIL fixed.txt is missing\nERROR: Job failed: exit code 1"
        );
        assert_eq!(log_tail(log, 2), "FAIL fixed.txt is missing\nERROR: Job failed: exit code 1");
    }

    #[test]
    fn templates_come_from_the_checkout() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(template(dir.path(), Forge::GitHub), None);
        std::fs::create_dir_all(dir.path().join(".github")).unwrap();
        std::fs::write(dir.path().join(".github/pull_request_template.md"), "## Summary\n").unwrap();
        assert_eq!(template(dir.path(), Forge::GitHub).as_deref(), Some("## Summary\n"));
        let mr = dir.path().join(".gitlab/merge_request_templates");
        std::fs::create_dir_all(&mr).unwrap();
        std::fs::write(mr.join("Bug.md"), "## Bug\n").unwrap();
        assert_eq!(template(dir.path(), Forge::GitLab).as_deref(), Some("## Bug\n"), "the only one");
        std::fs::write(mr.join("Feature.md"), "## Feature\n").unwrap();
        assert_eq!(template(dir.path(), Forge::GitLab), None, "which of several is a choice");
        std::fs::write(mr.join("Default.md"), "## Default\n").unwrap();
        assert_eq!(template(dir.path(), Forge::GitLab).as_deref(), Some("## Default\n"));
    }

    fn open_review(number: u64, branch: &str, base: &str) -> Review {
        Review {
            forge: Forge::GitLab,
            number,
            url: format!("https://git.test/p/-/merge_requests/{number}"),
            title: format!("MR {number}"),
            state: ReviewState::Open,
            draft: false,
            checks: Checks::Neutral,
            head: "abc".into(),
            branch: branch.into(),
            base: base.into(),
            mergeable: Mergeable::Unknown,
            reviewers: Vec::new(),
            auto_merge: false,
            notes: 0,
        }
    }

    #[test]
    fn a_line_comment_goes_where_the_hosts_diff_shows_it() {
        let file = |path: &str, old: Option<&str>, patch: &str| RemoteFile {
            change: crate::FileChange {
                path: path.into(),
                old_path: old.map(String::from),
                kind: if old.is_some() { crate::ChangeKind::Renamed } else { crate::ChangeKind::Modified },
                insertions: 1,
                deletions: 1,
                binary: false,
            },
            diff: crate::parse_patch(patch),
            viewed: None,
        };
        let files = RemoteFiles {
            files: vec![
                file("a.txt", None, "@@ -1,2 +1,3 @@\n one\n-two\n+deux\n+trois\n"),
                file("new/b.txt", Some("old/b.txt"), "@@ -4,2 +4,2 @@\n keep\n-x\n+y\n"),
            ],
            more: false,
        };
        let at = |path: &str, line| LineAt::find(&files, path, line);
        let line = |path: &str, old_path: &str, line, old_line| {
            Some(LineAt { path: path.into(), old_path: old_path.into(), line, old_line })
        };
        assert_eq!(at("a.txt", 1), line("a.txt", "a.txt", 1, Some(1)), "unchanged: both numbers");
        assert_eq!(at("a.txt", 3), line("a.txt", "a.txt", 3, None), "added: the new number only");
        assert_eq!(at("new/b.txt", 4), line("new/b.txt", "old/b.txt", 4, Some(4)), "renamed: the old path too");
        assert_eq!(at("a.txt", 4), None, "past the hunk");
        assert_eq!(at("a.txt", 0), None);
        assert_eq!(at("old/b.txt", 4), None, "by the new path");
    }

    #[test]
    fn stacks_follow_branches() {
        let open = [
            open_review(1, "a", "main"),
            open_review(2, "b", "a"),
            open_review(3, "c", "b"),
            open_review(4, "d", "b"),
            open_review(5, "x", "main"),
        ];
        let numbers = |l: &[StackEntry]| l.iter().map(|e| e.number).collect::<Vec<_>>();
        let (below, above) = stack_of(&open[2], &open);
        assert_eq!((numbers(&below), numbers(&above)), (vec![1, 2], vec![]));
        let (below, above) = stack_of(&open[1], &open);
        assert_eq!((numbers(&below), numbers(&above)), (vec![1], vec![3, 4]));
        assert_eq!(stack_of(&open[4], &open), (vec![], vec![]));
        // Two open reviews from the same branch: which one is under it can't be told.
        let twins = [open_review(1, "a", "main"), open_review(2, "a", "main"), open_review(3, "c", "a")];
        assert_eq!(stack_of(&twins[2], &twins).0, vec![]);
        // Branches merging into each other don't loop.
        let ring = [open_review(1, "a", "b"), open_review(2, "b", "a")];
        assert_eq!(numbers(&stack_of(&ring[0], &ring).0), vec![2]);
    }

    #[test]
    fn checks_roll_up_to_the_worst() {
        assert_eq!(Checks::worst([]), Checks::Neutral);
        assert_eq!(Checks::worst([Checks::Success, Checks::Pending, Checks::Neutral]), Checks::Pending);
        assert_eq!(Checks::worst([Checks::Success, Checks::Failure]), Checks::Failure);
    }
}
