//! GitHub and GitLab issues via the signed-in command lines. Keep the existing task-source identity.

mod gitlab;
mod manage;
use duolo_core::forge::ForgeRepo;
use duolo_core::gitlab::GitLabRepo;

pub const PLUGIN_ID: &str = "duolo.github-issues";

use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use duolo_core::github::{Gh, GitHubRepo, REPO_VARS};
use duolo_core::text::truncate_chars;
use duolo_core::{IssueRef, UserError};

/// How long a `gh` command may take: less than the host waits for a call, so a stuck network is the user's
/// error (`ghTimedOut`), not a plugin the host takes for hung.
const GH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
use duolo_plugin_api::protocol::{task_source, CommandRunParams, ErrorCode, InitializeResult, SourceDraft, SourceItem};
use duolo_plugin_api::{HostApi, NativeEntry, NativePlugin, PluginError};
use serde::Deserialize;
use serde_json::Value;

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry { id: PLUGIN_ID.into(), manifest: None, make: Arc::new(|| Box::new(Issues)), own_process: false }
}

struct Issues;

impl NativePlugin for Issues {
    fn activate(&mut self, _host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        Ok(InitializeResult {
            commands: [task_source::LIST, task_source::FETCH]
                .into_iter()
                .chain(command::ALL)
                .map(String::from)
                .collect(),
            hooks: vec![],
            events: vec![],
        })
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        let arg = |i: usize| params.args.get(i).map(String::as_str).unwrap_or_default();
        let answer = match params.command.as_str() {
            task_source::LIST => list(Path::new(arg(0)), arg(1), arg(2) == "true").and_then(|items| {
                let items: Vec<SourceItem> = items.into_iter().map(SourceItem::from).collect();
                Ok(serde_json::to_value(items)?)
            }),
            task_source::FETCH => fetch(Path::new(arg(0)), arg(1)).and_then(|issue| {
                let draft = SourceDraft {
                    number: issue.number,
                    url: issue.url.clone(),
                    title: issue.title.clone(),
                    prompt: with_note(&issue.prompt(), arg(2)),
                };
                Ok(serde_json::to_value(draft)?)
            }),
            command::CREATE => manage::create(Path::new(arg(0)), arg(1), arg(2), &manage::label_list(arg(3)))
                .and_then(|c| Ok(serde_json::to_value(c)?)),
            command::COMMENT => manage::comment(Path::new(arg(0)), arg(1), arg(2)).map(|()| Value::Null),
            command::CLOSE | command::REOPEN => {
                manage::set_open(Path::new(arg(0)), arg(1), params.command == command::REOPEN).map(|()| Value::Null)
            }
            command::LABELS => manage::labels(Path::new(arg(0))).and_then(|l| Ok(serde_json::to_value(l)?)),
            command::ATTENTION => manage::attention(Path::new(arg(0))).and_then(|l| Ok(serde_json::to_value(l)?)),
            command::DONE => manage::done(Path::new(arg(0)), arg(1)).map(|()| Value::Null),
            command::REVIEW => manage::review_number(Path::new(arg(0)), arg(1))
                .and_then(|n| manage::review_prompt(Path::new(arg(0)), n))
                .map(|(title, url, prompt)| serde_json::json!({ "title": title, "url": url, "prompt": prompt })),
            other => return Err(PluginError::new(ErrorCode::UnknownMethod, other)),
        };
        // The reason in the user's language: Duolo shows it as it is.
        answer.map_err(|err| {
            let shown = match err.downcast_ref::<Refusal>() {
                Some(why) => why.0.clone(),
                None => duolo_core::error::describe(&err),
            };
            PluginError::new(ErrorCode::CommandFailed, shown)
        })
    }
}

/// The plugin's own commands besides the task source's, run from its views on the user's word.
pub mod command {
    /// `[repo, title, body, labels (comma-separated)]` → `{number, url}`.
    pub const CREATE: &str = "create";
    /// `[repo, issue, body]`; the issue as [`locate_issue`] reads it, its link best: a task's issue may be in
    /// another repository than its checkout's.
    pub const COMMENT: &str = "comment";
    /// `[repo, issue]`, the issue as for [`COMMENT`].
    pub const CLOSE: &str = "close";
    pub const REOPEN: &str = "reopen";
    /// `[repo]` → label names.
    pub const LABELS: &str = "labels";
    /// `[repo]` → what waits for the user (GitLab to-dos; GitHub review requests and mentions).
    pub const ATTENTION: &str = "attention";
    /// `[repo, to-do id]`: a GitLab to-do is done.
    pub const DONE: &str = "done";
    /// `[repo, number or link]` → `{title, url, prompt}`: a task that reviews a pull or merge request.
    pub const REVIEW: &str = "review";
    pub const ALL: [&str; 8] = [CREATE, COMMENT, CLOSE, REOPEN, LABELS, ATTENTION, DONE, REVIEW];
}

fn number(text: &str) -> Result<u64> {
    text.trim().parse().ok().filter(|n| *n > 0).ok_or_else(|| Refusal::invalid(text.trim()).into())
}

impl From<IssueSummary> for SourceItem {
    fn from(s: IssueSummary) -> Self {
        Self {
            number: s.number,
            title: s.title,
            url: s.url,
            author: s.author,
            labels: s.labels,
            updated_at: s.updated_at,
        }
    }
}

/// Resolve origin using the same rules as publishing.
fn origin(repo: &Path) -> Result<ForgeRepo> {
    let mut git = duolo_core::process::command("git");
    git.arg("-C").arg(repo).args(["remote", "get-url", "origin"]);
    for var in REPO_VARS {
        git.env_remove(var);
    }
    let url =
        git.output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let url = url.ok_or_else(|| UserError::NotGitHubRepo { path: repo.display().to_string() })?;
    duolo_core::forge::resolve(repo, &url).ok_or_else(|| not_known(repo, &url))
}

/// An origin that is neither GitHub nor a GitLab `glab` knows. On another host without `glab` it is most likely a
/// company's GitLab, which only `glab` (signed in to it) can tell: say so rather than that there is no remote.
fn not_known(repo: &Path, url: &str) -> anyhow::Error {
    let elsewhere = duolo_core::forge::remote_host(url).is_some_and(|host| host != "github.com");
    if elsewhere && duolo_core::gitlab::Glab::find().is_err() {
        return UserError::GlabMissing.into();
    }
    UserError::NotGitHubRepo { path: repo.display().to_string() }.into()
}

const LIST_LIMIT: &str = "50";

const RECENT_COMMENTS: usize = 3;

const BODY_MAX_CHARS: usize = 8000;
const COMMENT_MAX_CHARS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueQuery {
    pub repo: Option<GitHubRepo>,
    pub number: u64,
}

pub fn parse_query(input: &str) -> Option<IssueQuery> {
    let input = input.trim();
    let number = |s: &str| s.parse::<u64>().ok().filter(|&n| n > 0);
    if let Some(n) = number(input.strip_prefix('#').unwrap_or(input)) {
        return Some(IssueQuery { repo: None, number: n });
    }
    if let Some((repo, n)) = input.split_once('#') {
        let (owner, name) = repo.split_once('/')?;
        let valid = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if valid(owner) && valid(name) && !input.contains("://") {
            let repo = GitHubRepo { host: "github.com".into(), owner: owner.into(), name: name.into() };
            return Some(IssueQuery { repo: Some(repo), number: number(n)? });
        }
    }
    let link = input.split(['#', '?']).next()?;
    let link = if link.contains("://") { link.to_string() } else { format!("https://{link}") };
    let (repo_part, rest) = link.split_once("/issues/")?;
    let n = number(rest.trim_end_matches('/'))?;
    Some(IssueQuery { repo: Some(GitHubRepo::from_remote(repo_part)?), number: n })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub labels: Vec<String>,

    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub body: String,
    pub author: String,
    pub labels: Vec<String>,

    pub comments: Vec<IssueComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    pub author: String,
    pub body: String,
}

impl Issue {
    pub fn reference(&self) -> IssueRef {
        IssueRef { number: self.number, url: self.url.clone(), title: self.title.clone() }
    }

    pub fn prompt(&self) -> String {
        let service =
            if self.url.contains("/-/issues/") || self.url.contains("/-/work_items/") { "GitLab" } else { "GitHub" };
        let mut out = format!("{} (#{})\n\n{service} issue: {}\n", self.title.trim(), self.number, self.url);
        if !self.labels.is_empty() {
            out.push_str(&format!("Labels: {}\n", self.labels.join(", ")));
        }
        let body = self.body.trim();
        out.push('\n');
        if body.is_empty() {
            out.push_str("(The issue has no description.)\n");
        } else {
            out.push_str(&truncate_chars(body, BODY_MAX_CHARS));
            out.push('\n');
        }
        let comments: Vec<&IssueComment> = self.comments.iter().filter(|c| !c.body.trim().is_empty()).collect();
        let recent = &comments[comments.len().saturating_sub(RECENT_COMMENTS)..];
        if !recent.is_empty() {
            out.push_str("\nRecent comments on the issue:\n");
            for comment in recent {
                let author = if comment.author.is_empty() { "someone" } else { &comment.author };
                out.push_str(&format!(
                    "\n@{author} wrote:\n{}\n",
                    truncate_chars(comment.body.trim(), COMMENT_MAX_CHARS)
                ));
            }
        }
        out.push_str(
            "\n---\nThe issue above is the requirement for this task. \
             Don't close, comment on, or edit the issue yourself.\n",
        );
        out
    }
}

pub fn with_note(prompt: &str, note: &str) -> String {
    let note = note.trim();
    if note.is_empty() {
        return prompt.to_string();
    }
    format!("{}\n\nAdditional instructions:\n{note}\n", prompt.trim_end())
}

/// List open issues. Call outside the engine lock because gh contacts GitHub.
pub fn list(repo: &Path, search: &str, mine: bool) -> Result<Vec<IssueSummary>> {
    let spec = match origin(repo)? {
        ForgeRepo::GitHub(github) => github.spec(),
        ForgeRepo::GitLab(project) => return gitlab::list(&project, search, mine),
    };
    let gh = Gh::find()?.within(GH_TIMEOUT);
    let mut args = vec!["issue", "list", "--repo", &spec, "--state", "open", "--limit", LIST_LIMIT];
    args.extend(["--json", "number,title,url,author,labels,updatedAt"]);
    if mine {
        args.extend(["--assignee", "@me"]);
    }

    // A leading dash in a search expression must stay part of the value.
    let search = format!("--search={}", search.trim());
    if search.len() > "--search=".len() {
        args.push(&search);
    }
    parse_list(&gh.run(repo, &args)?)
}

/// Why an issue can't be had, already in the user's language: shown as it is. (Duolo's own error codes are for
/// Duolo's own errors; `gh`'s are shared with creating pull requests.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl Refusal {
    pub(crate) fn invalid(input: &str) -> Self {
        Self(duolo_core::tf("issue.error.invalid", &[("input", &input)]))
    }

    fn not_found(issue: &str) -> Self {
        Self(duolo_core::tf("issue.error.notFound", &[("issue", &issue)]))
    }

    /// A title or comment with nothing in it.
    pub(crate) fn empty() -> Self {
        Self(duolo_core::t("issue.error.empty"))
    }

    /// A link into another repository where only this checkout's own will do.
    pub(crate) fn elsewhere(link: &str) -> Self {
        Self(duolo_core::tf("issue.error.otherRepo", &[("link", &link)]))
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

/// The issue `input` names and the repository it is in. A number (`12`, `#12`) is the checkout's own; a link or
/// `owner/repo#12` names its repository, which may be another one. In a GitLab checkout `group/project#12` is a
/// project on the same instance, as GitLab writes it; elsewhere it is on github.com.
pub(crate) fn locate_issue(repo: &Path, input: &str) -> Result<(ForgeRepo, u64)> {
    if let Some((project, number)) = gitlab::link(repo, input) {
        return Ok((ForgeRepo::GitLab(project), number));
    }
    let text = input.trim();
    if let Some((path, n)) = text.split_once('#') {
        let part = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if path.contains('/') && !path.contains("://") && path.split('/').all(part) {
            // An origin that isn't known (none, another host) leaves `owner/repo#12` to github.com, as before.
            if let Ok(ForgeRepo::GitLab(own)) = origin(repo) {
                let project = GitLabRepo { host: own.host, path: path.to_string() };
                return Ok((ForgeRepo::GitLab(project), number(n)?));
            }
        }
    }
    let query = parse_query(text).ok_or_else(|| Refusal::invalid(text))?;
    Ok(match query.repo {
        Some(github) => (ForgeRepo::GitHub(github), query.number),
        None => (origin(repo)?, query.number),
    })
}

/// Whether `a` and `b` are the same repository (host and path, in any case).
pub(crate) fn same_repo(a: &ForgeRepo, b: &ForgeRepo) -> bool {
    match (a, b) {
        (ForgeRepo::GitHub(a), ForgeRepo::GitHub(b)) => {
            a.host.eq_ignore_ascii_case(&b.host)
                && a.owner.eq_ignore_ascii_case(&b.owner)
                && a.name.eq_ignore_ascii_case(&b.name)
        }
        (ForgeRepo::GitLab(a), ForgeRepo::GitLab(b)) => {
            a.host.eq_ignore_ascii_case(&b.host) && a.path.eq_ignore_ascii_case(&b.path)
        }
        _ => false,
    }
}

/// Fetch a single issue and its recent comments.
pub fn fetch(repo: &Path, input: &str) -> Result<Issue> {
    let github = match locate_issue(repo, input)? {
        (ForgeRepo::GitHub(github), number) => (github, number),
        (ForgeRepo::GitLab(project), number) => return gitlab::fetch(&project, number),
    };
    let gh = Gh::find()?.within(GH_TIMEOUT);
    let (spec, number) = (github.0.spec(), github.1.to_string());
    let args = ["issue", "view", &number, "--repo", &spec, "--json", "number,title,url,body,author,labels,comments"];
    let json = gh.run(repo, &args).map_err(|err| not_found(err, format!("{spec}#{number}")))?;
    parse_issue(&json)
}

fn not_found(err: anyhow::Error, issue: String) -> anyhow::Error {
    match err.downcast_ref::<UserError>() {
        Some(UserError::GhFailed { detail }) => {
            let lower = detail.to_ascii_lowercase();
            if lower.contains("could not resolve to an issue") || lower.contains("could not resolve to a repository") {
                return Refusal::not_found(&issue).into();
            }
            err
        }
        _ => err,
    }
}

#[derive(Deserialize)]
struct RawUser {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
struct RawLabel {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSummary {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    author: Option<RawUser>,
    #[serde(default)]
    labels: Vec<RawLabel>,
    #[serde(default)]
    updated_at: String,
}

#[derive(Deserialize)]
struct RawComment {
    author: Option<RawUser>,
    #[serde(default)]
    body: String,
}

#[derive(Deserialize)]
struct RawIssue {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    body: Option<String>,
    author: Option<RawUser>,
    #[serde(default)]
    labels: Vec<RawLabel>,
    #[serde(default)]
    comments: Vec<RawComment>,
}

fn login(user: Option<RawUser>) -> String {
    user.map(|u| u.login).unwrap_or_default()
}

fn label_names(labels: Vec<RawLabel>) -> Vec<String> {
    labels.into_iter().map(|l| l.name).filter(|n| !n.is_empty()).collect()
}

pub fn parse_list(json: &str) -> Result<Vec<IssueSummary>> {
    let raw: Vec<RawSummary> = serde_json::from_str(json)?;
    Ok(raw
        .into_iter()
        .map(|r| IssueSummary {
            number: r.number,
            title: r.title,
            url: r.url,
            author: login(r.author),
            labels: label_names(r.labels),
            updated_at: r.updated_at,
        })
        .collect())
}

/// Remove hidden instructions in GitHub issue templates.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let Some(end) = rest[start..].find("-->") else { break };
        out.push_str(&rest[..start]);
        rest = &rest[start + end + 3..];
    }
    out.push_str(rest);
    let mut lines: Vec<&str> = Vec::new();
    for line in out.lines() {
        if line.trim().is_empty() && lines.last().is_none_or(|l| l.trim().is_empty()) {
            continue;
        }
        lines.push(line);
    }
    lines.join("\n").trim().to_string()
}

pub fn parse_issue(json: &str) -> Result<Issue> {
    let raw: RawIssue = serde_json::from_str(json)?;

    let lf = |text: String| strip_comments(&text.replace("\r\n", "\n"));
    Ok(Issue {
        number: raw.number,
        title: raw.title,
        url: raw.url,
        body: lf(raw.body.unwrap_or_default()),
        author: login(raw.author),
        labels: label_names(raw.labels),
        comments: raw
            .comments
            .into_iter()
            .map(|c| IssueComment { author: login(c.author), body: lf(c.body) })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(owner: &str, name: &str) -> GitHubRepo {
        GitHubRepo { host: "github.com".into(), owner: owner.into(), name: name.into() }
    }

    /// A checkout whose `origin` is `url`.
    fn checkout(url: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for args in [vec!["init", "-q"], vec!["remote", "add", "origin", url]] {
            let ok = std::process::Command::new("git").arg("-C").arg(dir.path()).args(&args).status().unwrap();
            assert!(ok.success());
        }
        dir
    }

    fn gitlab(path: &str) -> ForgeRepo {
        ForgeRepo::GitLab(GitLabRepo { host: "gitlab.com".into(), path: path.into() })
    }

    #[test]
    fn an_issue_is_where_its_reference_says() {
        let gh = checkout("https://github.com/acme/shop.git");
        let at = |input: &str| locate_issue(gh.path(), input).ok();
        assert_eq!(at("12"), Some((ForgeRepo::GitHub(repo("acme", "shop")), 12)), "a number is the checkout's");
        assert_eq!(at("#12"), Some((ForgeRepo::GitHub(repo("acme", "shop")), 12)));
        // Another repository's issue is that repository's, not this one's #12.
        assert_eq!(at("other/lib#12"), Some((ForgeRepo::GitHub(repo("other", "lib")), 12)));
        assert_eq!(at("https://github.com/other/lib/issues/12"), Some((ForgeRepo::GitHub(repo("other", "lib")), 12)));
        assert_eq!(at("https://gitlab.com/g/sub/p/-/issues/4"), Some((gitlab("g/sub/p"), 4)));

        // In a GitLab checkout, `path#N` is a project on the same instance, as GitLab writes it.
        let gl = checkout("https://gitlab.com/acme/shop.git");
        let at = |input: &str| locate_issue(gl.path(), input).ok();
        assert_eq!(at("5"), Some((gitlab("acme/shop"), 5)));
        assert_eq!(at("acme/lib#5"), Some((gitlab("acme/lib"), 5)));
        assert_eq!(at("group/sub/lib#5"), Some((gitlab("group/sub/lib"), 5)));
        assert_eq!(at("acme/lib#x"), None);
        assert_eq!(at("acme/l b#5"), None);

        // With an origin that isn't GitHub or GitLab, a named repository is still read from github.com.
        let other = checkout("https://git.example.org/acme/shop.git");
        let at = |input: &str| locate_issue(other.path(), input).ok();
        assert_eq!(at("other/lib#12"), Some((ForgeRepo::GitHub(repo("other", "lib")), 12)));
        assert_eq!(at("12"), None, "a bare number needs a known origin");
    }

    #[test]
    fn empty_writing_is_refused_for_what_it_is() {
        let gh = checkout("https://github.com/acme/shop.git");
        let said = |r: Result<()>| r.unwrap_err().to_string();
        assert_eq!(said(manage::create(gh.path(), "  ", "", &[]).map(|_| ())), Refusal::empty().0);
        assert_eq!(said(manage::comment(gh.path(), "12", " \n")), Refusal::empty().0);
        assert_eq!(said(manage::set_open(gh.path(), "#0", false)), Refusal::invalid("#0").0);
    }

    #[test]
    fn a_review_link_must_be_in_the_checkouts_repository() {
        let gh = checkout("git@github.com:acme/shop.git");
        let number = |input: &str| manage::review_number(gh.path(), input);
        assert_eq!(number("7").unwrap(), 7);
        assert_eq!(number("#7").unwrap(), 7);
        assert_eq!(number("https://github.com/Acme/Shop/pull/7/files").unwrap(), 7, "same repository, any case");
        let err = number("https://github.com/other/lib/pull/5").unwrap_err();
        assert_eq!(err.to_string(), Refusal::elsewhere("https://github.com/other/lib/pull/5").0);
        assert!(number("https://gitlab.com/acme/shop/-/merge_requests/5").is_err(), "another host");
        assert!(number("abc").is_err());

        let gl = checkout("https://gitlab.com/g/sub/shop.git");
        assert_eq!(manage::review_number(gl.path(), "!3").unwrap(), 3);
        assert_eq!(manage::review_number(gl.path(), "https://gitlab.com/g/sub/shop/-/merge_requests/3").unwrap(), 3);
        assert!(manage::review_number(gl.path(), "https://gitlab.com/g/other/-/merge_requests/3").is_err());
    }

    #[test]
    fn issue_queries() {
        let local = |n| Some(IssueQuery { repo: None, number: n });
        assert_eq!(parse_query("123"), local(123));
        assert_eq!(parse_query(" #123 "), local(123));
        let other = |n| Some(IssueQuery { repo: Some(repo("acme", "shop")), number: n });
        assert_eq!(parse_query("acme/shop#7"), other(7));
        assert_eq!(parse_query("https://github.com/acme/shop/issues/7"), other(7));
        assert_eq!(parse_query("https://github.com/acme/shop/issues/7#issuecomment-1"), other(7));
        assert_eq!(parse_query("github.com/acme/shop/issues/7/"), other(7));
        assert_eq!(parse_query("https://github.com/acme/shop/issues/7?x=1"), other(7));
        assert_eq!(parse_query("https://github.com/acme/shop/pull/7"), None);
        assert_eq!(parse_query("https://gitlab.com/acme/shop/issues/7"), None);
        assert_eq!(parse_query("#0"), None);
        assert_eq!(parse_query("fix the login"), None);
        assert_eq!(parse_query(""), None);
    }

    #[test]
    fn parses_gh_list() {
        let json = r#"[{"author":{"id":"U1","is_bot":false,"login":"alice","name":"Alice"},
            "labels":[{"id":"L1","name":"bug","description":"","color":"d73a4a"}],
            "number":12,"title":"Login loops","updatedAt":"2026-11-20T08:00:00Z",
            "url":"https://github.com/acme/shop/issues/12"},
            {"author":null,"labels":[],"number":3,"title":"Ghost","updatedAt":"","url":"u"}]"#;
        let list = parse_list(json).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].number, 12);
        assert_eq!(list[0].author, "alice");
        assert_eq!(list[0].labels, ["bug"]);
        assert_eq!(list[0].updated_at, "2026-11-20T08:00:00Z");
        assert_eq!(list[1].author, "");
        assert_eq!(parse_list("[]").unwrap(), []);
        assert!(parse_list("not json").is_err());
    }

    #[test]
    fn parses_gh_view() {
        let json = r#"{"author":{"login":"alice"},"body":"Steps:\r\n1. sign in","comments":[
            {"author":{"login":"bob"},"authorAssociation":"MEMBER","body":"Seen on Safari too.",
             "createdAt":"2026-11-21T00:00:00Z","url":"x","viewerDidAuthor":false}],
            "labels":[{"name":"bug"}],"number":12,"title":"Login loops",
            "url":"https://github.com/acme/shop/issues/12"}"#;
        let issue = parse_issue(json).unwrap();
        assert_eq!(issue.title, "Login loops");
        assert_eq!(issue.body, "Steps:\n1. sign in");
        assert_eq!(
            strip_comments("<!--\ntemplate\n-->\n\nReal text\n<!-- hint -->\n\n\nMore\n<!-- open"),
            "Real text\n\nMore\n<!-- open"
        );
        assert_eq!(issue.comments, [IssueComment { author: "bob".into(), body: "Seen on Safari too.".into() }]);
        let empty = parse_issue(r#"{"number":1,"title":"t","url":"u","body":null}"#).unwrap();
        assert_eq!((empty.body.as_str(), empty.comments.len()), ("", 0));
    }

    fn sample() -> Issue {
        Issue {
            number: 12,
            title: "Login loops".into(),
            url: "https://github.com/acme/shop/issues/12".into(),
            body: "Steps:\n1. sign in\n".into(),
            author: "alice".into(),
            labels: vec!["bug".into()],
            comments: (1..=5).map(|i| IssueComment { author: format!("u{i}"), body: format!("note {i}") }).collect(),
        }
    }

    #[test]
    fn prompt_text() {
        let prompt = sample().prompt();
        assert!(prompt.starts_with("Login loops (#12)\n\nGitHub issue: https://github.com/acme/shop/issues/12\n"));
        assert!(prompt.contains("Labels: bug\n"));
        assert!(prompt.contains("\nSteps:\n1. sign in\n"));

        assert!(!prompt.contains("note 2"));
        assert!(prompt.contains("@u3 wrote:\nnote 3\n") && prompt.contains("@u5 wrote:\nnote 5\n"));
        assert!(prompt.contains("Don't close, comment on, or edit the issue"));
        assert_eq!(duolo_core::text::derive_title(&prompt), "Login loops (#12)");

        let bare = Issue { body: " ".into(), labels: vec![], comments: vec![], ..sample() }.prompt();
        assert!(bare.contains("(The issue has no description.)"));
        assert!(!bare.contains("Labels:") && !bare.contains("Recent comments"));

        let long = Issue { body: "x".repeat(BODY_MAX_CHARS + 50), ..sample() }.prompt();
        assert!(long.contains('…') && long.chars().count() < BODY_MAX_CHARS + 1000);

        assert_eq!(with_note("A\n", "  "), "A\n");
        assert_eq!(with_note("A\n", "add a test"), "A\n\nAdditional instructions:\nadd a test\n");
    }

    /// Through the plugin's command, as an agent or a view sends it, against a real host: a review of the
    /// checkout's own repository by link, `!N` and `#N`, an issue of another project by `path#N`, and a review link
    /// of another repository, refused before anything is read.
    #[test]
    #[ignore = "set DUOLO_ISSUES_READ_REPO, DUOLO_REVIEW_OWN (a review link of it) and DUOLO_REVIEW_OTHER (one of another repository)"]
    fn review_links_through_the_command() {
        let dir = std::env::var("DUOLO_ISSUES_READ_REPO").unwrap();
        let own = std::env::var("DUOLO_REVIEW_OWN").unwrap();
        let other = std::env::var("DUOLO_REVIEW_OTHER").unwrap();
        let run = |command: &str, args: &[&str]| {
            let args = args.iter().map(|a| a.to_string()).collect();
            Issues.command(CommandRunParams { command: command.into(), task: None, agent: None, args })
        };
        let number = own.trim_end_matches('/').rsplit('/').next().unwrap();
        for input in [own.clone(), format!("!{number}"), format!("#{number}")] {
            let made = run(command::REVIEW, &[&dir, &input]).unwrap();
            assert_eq!(made["url"].as_str(), Some(own.as_str()), "{input}");
            assert!(made["prompt"].as_str().unwrap().contains(&own), "{input}");
        }
        let refused = run(command::REVIEW, &[&dir, &other]).unwrap_err();
        assert_eq!(refused.code, ErrorCode::CommandFailed);
        assert_eq!(refused.message, Refusal::elsewhere(&other).0);
        if let Ok(issue) = std::env::var("DUOLO_ISSUE_OTHER") {
            let (path, n) = issue.split_once('#').unwrap();
            let draft = run(task_source::FETCH, &[&dir, &issue, ""]).unwrap();
            assert!(draft["url"].as_str().unwrap().ends_with(&format!("/{path}/-/issues/{n}")), "{draft}");
        }
    }

    #[test]
    fn answers_as_a_task_source() {
        let mut plugin = Issues;
        let started = plugin.activate(Arc::new(NoHost)).unwrap();
        assert_eq!(&started.commands[..2], [task_source::LIST, task_source::FETCH]);
        assert!(started.commands.iter().any(|c| c == command::CREATE));
        let run = |command: &str, args: &[&str]| {
            let args = args.iter().map(|a| a.to_string()).collect();
            Issues.command(CommandRunParams { command: command.into(), task: None, agent: None, args })
        };
        assert_eq!(run("delete", &[]).unwrap_err().code, ErrorCode::UnknownMethod);
        // A number that isn't one is refused before running anything.
        assert_eq!(run(command::CLOSE, &["/nowhere", "x"]).unwrap_err().code, ErrorCode::CommandFailed);
        assert_eq!(run(command::REVIEW, &["/nowhere", "not a review"]).unwrap_err().code, ErrorCode::CommandFailed);
        // Not a number, `#123` or a link: refused before running gh, in the user's language.
        let refused = run(task_source::FETCH, &["/nowhere", "not an issue", ""]).unwrap_err();
        assert_eq!(refused.code, ErrorCode::CommandFailed);
        assert!(refused.message.contains("not an issue"), "{}", refused.message);
        let item = SourceItem::from(parse_list(r#"[{"number":7,"title":"Bug","url":"u","author":{"login":"ann"},"labels":[{"name":"p1"}],"updatedAt":"t"}]"#).unwrap().remove(0));
        assert_eq!((item.number, item.author.as_str(), item.labels.as_slice()), (7, "ann", &["p1".to_string()][..]));
    }

    struct NoHost;
    impl HostApi for NoHost {
        fn call(&self, _: &str, _: Value) -> Result<Value, PluginError> {
            unreachable!("the issues plugin asks Duolo for nothing")
        }
    }

    #[test]
    fn issue_not_found() {
        let missing =
            "GraphQL: Could not resolve to an issue or pull request with the number of 99. (repository.issue)";
        let err = not_found(UserError::GhFailed { detail: missing.into() }.into(), "acme/shop#99".into());
        assert_eq!(err.downcast_ref(), Some(&Refusal::not_found("acme/shop#99")));
        let err = not_found(UserError::GhSignedOut.into(), "acme/shop#99".into());
        assert_eq!(err.downcast_ref(), Some(&UserError::GhSignedOut));
    }
}
