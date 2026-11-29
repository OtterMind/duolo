//! 从 GitHub issue 建任务：用 GitHub 命令行（`gh`）列出、读取项目仓库的 issue，拼成交给 Agent 的需求。
//!
//! 仓库看 `origin` 远端是不是 GitHub；登录、权限都交给 `gh` 自己（`gh auth login`），Duolo 不存令牌。
//! 每次都要联网，一两秒，调用方不要拿着引擎的锁调用。

use std::path::Path;
use std::process::Output;

use anyhow::Result;
use duolo_core::text::{slug, truncate_chars};
use duolo_core::{IssueRef, UserError};
use serde::Deserialize;

/// 列表最多取多少个 issue。
const LIST_LIMIT: &str = "50";
/// 需求里最多带最近几条评论。
const RECENT_COMMENTS: usize = 3;
/// 正文、评论太长时截断（字符数），免得把整个讨论串塞给 Agent。
const BODY_MAX_CHARS: usize = 8000;
const COMMENT_MAX_CHARS: usize = 2000;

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

/// 用户指的是哪个 issue：编号（当前仓库的），或者带着仓库的链接 / `owner/repo#123`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueQuery {
    pub repo: Option<GitHubRepo>,
    pub number: u64,
}

/// 认出 `123`、`#123`、`owner/repo#123`、`https://github.com/owner/repo/issues/123`（后面可以带
/// `#issuecomment-…`、`?…`）。不是这些写法时返回 None。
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

/// 列表里的一个 issue。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub labels: Vec<String>,
    /// ISO 8601，GitHub 给的原样。
    pub updated_at: String,
}

/// 一个 issue 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub body: String,
    pub author: String,
    pub labels: Vec<String>,
    /// 旧的在前。
    pub comments: Vec<IssueComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueComment {
    pub author: String,
    pub body: String,
}

impl Issue {
    /// 任务记下的来源。
    pub fn reference(&self) -> IssueRef {
        IssueRef { number: self.number, url: self.url.clone(), title: self.title.clone() }
    }

    /// 交给 Agent 的需求（英文，见 docs/i18n.md）。第一行是 issue 标题，任务标题从它来。
    /// 只把 issue 当需求：不让 Agent 自己去关闭、评论或修改 issue。
    pub fn prompt(&self) -> String {
        let mut out = format!("{} (#{})\n\nGitHub issue: {}\n", self.title.trim(), self.number, self.url);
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
             Don't close, comment on, or edit the issue on GitHub yourself.\n",
        );
        out
    }
}

/// 用户在 issue 之外另外交代的话，接在需求后面；没有时原样返回。
pub fn with_note(prompt: &str, note: &str) -> String {
    let note = note.trim();
    if note.is_empty() {
        return prompt.to_string();
    }
    format!("{}\n\nAdditional instructions:\n{note}\n", prompt.trim_end())
}

/// 分支名里 issue 的那一段：`issue-123-fix-login`；标题没有可用的 ASCII 字符时只有 `issue-123`。
pub fn branch_label(issue: &IssueRef) -> String {
    let title = slug(&issue.title);
    if title == "task" && !issue.title.to_ascii_lowercase().contains("task") {
        format!("issue-{}", issue.number)
    } else {
        format!("issue-{}-{title}", issue.number)
    }
}

/// 仓库在 GitHub 上的哪里（看 `origin` 远端）。
pub fn github_repo(repo: &Path) -> Result<GitHubRepo> {
    duolo_git::remote_url(repo, "origin")
        .as_deref()
        .and_then(GitHubRepo::from_remote)
        .ok_or_else(|| UserError::NotGitHubRepo { path: repo.display().to_string() }.into())
}

/// 仓库打开着的 issue，最近更新的在前。`search` 是 GitHub 的搜索语法（可以只写关键字），
/// `mine` 只要分配给自己的。
pub fn list(repo: &Path, search: &str, mine: bool) -> Result<Vec<IssueSummary>> {
    let github = github_repo(repo)?;
    let spec = github.spec();
    let mut args = vec!["issue", "list", "--repo", &spec, "--state", "open", "--limit", LIST_LIMIT];
    args.extend(["--json", "number,title,url,author,labels,updatedAt"]);
    if mine {
        args.extend(["--assignee", "@me"]);
    }
    // `--search=…` 的写法：GitHub 的搜索语法可以 `-` 开头（`-label:bug`），分开写会被 gh 当成参数。
    let search = format!("--search={}", search.trim());
    if search.len() > "--search=".len() {
        args.push(&search);
    }
    let output = gh(repo, &args)?;
    if !output.status.success() {
        return Err(gh_error(&output, None));
    }
    parse_list(&String::from_utf8_lossy(&output.stdout))
}

/// 读一个 issue：`input` 是编号、`#123` 或链接（见 [`parse_query`]）。编号指的是当前仓库的。
pub fn fetch(repo: &Path, input: &str) -> Result<Issue> {
    let query = parse_query(input).ok_or_else(|| UserError::InvalidIssue { input: input.trim().into() })?;
    let github = match query.repo {
        Some(github) => github,
        None => github_repo(repo)?,
    };
    let (spec, number) = (github.spec(), query.number.to_string());
    let args = ["issue", "view", &number, "--repo", &spec, "--json", "number,title,url,body,author,labels,comments"];
    let output = gh(repo, &args)?;
    if !output.status.success() {
        return Err(gh_error(&output, Some(format!("{spec}#{number}"))));
    }
    parse_issue(&String::from_utf8_lossy(&output.stdout))
}

/// 运行 `gh`：不让它提问、不提示升级、不加颜色。
fn gh(dir: &Path, args: &[&str]) -> Result<Output> {
    let mut cmd = duolo_core::process::command("gh");
    cmd.current_dir(dir)
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env("GH_PAGER", "");
    cmd.output().map_err(|_| UserError::GhMissing.into())
}

/// `gh` 失败了：没登录、找不到 issue，其他的带上它的报错。
fn gh_error(output: &Output, issue: Option<String>) -> anyhow::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    classify_failure(output.status.code(), &stderr, issue).into()
}

fn classify_failure(code: Option<i32>, stderr: &str, issue: Option<String>) -> UserError {
    let lower = stderr.to_ascii_lowercase();
    // gh 需要登录时退出码是 4。
    if code == Some(4) || lower.contains("gh auth login") || lower.contains("not logged in") {
        return UserError::GhSignedOut;
    }
    if let Some(issue) = issue {
        if lower.contains("could not resolve to an issue") || lower.contains("could not resolve to a repository") {
            return UserError::IssueNotFound { issue };
        }
    }
    let detail = stderr.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    UserError::GhFailed { detail }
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

/// `gh issue list --json` 的输出。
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

/// 去掉 HTML 注释（没闭合的留着），再把因此多出来的空行并成一个。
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

/// `gh issue view --json` 的输出。
pub fn parse_issue(json: &str) -> Result<Issue> {
    let raw: RawIssue = serde_json::from_str(json)?;
    // 网页上写的正文是 CRLF 换行；issue 模板里的 `<!-- … -->` 说明在网页上看不到，给 Agent 也只是干扰。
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

    #[test]
    fn github_remotes() {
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
        // 只带最近三条评论。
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

    #[test]
    fn branch_labels() {
        let r = |n, title: &str| IssueRef { number: n, url: String::new(), title: title.into() };
        assert_eq!(branch_label(&r(12, "Login loops on Safari")), "issue-12-login-loops-on-safari");
        assert_eq!(branch_label(&r(5, "登录")), "issue-5");
        assert_eq!(branch_label(&r(6, "Task list")), "issue-6-task-list");
    }

    #[test]
    fn gh_failures() {
        assert_eq!(classify_failure(Some(4), "", None), UserError::GhSignedOut);
        let hint = "To get started with GitHub CLI, please run:  gh auth login";
        assert_eq!(classify_failure(Some(1), hint, None), UserError::GhSignedOut);
        let missing =
            "GraphQL: Could not resolve to an issue or pull request with the number of 99. (repository.issue)";
        assert_eq!(
            classify_failure(Some(1), missing, Some("acme/shop#99".into())),
            UserError::IssueNotFound { issue: "acme/shop#99".into() }
        );
        assert_eq!(
            classify_failure(Some(1), "\nHTTP 502: Bad gateway\nmore", None),
            UserError::GhFailed { detail: "HTTP 502: Bad gateway".into() }
        );
    }
}
