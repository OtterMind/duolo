//! GitHub (and GitHub Enterprise) through `gh`: pull requests, their checks, review threads and merging.
//! `gh` runs in the task's worktree, so it picks the repository the way it does for the user (a fork's pull
//! request goes to its parent).

use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_core::github::{Gh, GitHubRepo};
use serde_json::Value;

use super::{
    AccountRepo, Check, Checks, Forge, Hosting, LineAt, MergeHow, Mergeable, Note, Person, PullRequestDraft,
    RemoteFile, RemoteFiles, Review, ReviewEdit, ReviewState, Thread, MAX_REMOTE_FILES,
};
use crate::{ChangeKind, FileChange};

/// The fields read for a pull request.
const FIELDS: &str =
    "number,url,title,state,isDraft,statusCheckRollup,headRefOid,headRefName,headRepository,headRepositoryOwner,baseRefName,mergeable,mergeStateStatus,autoMergeRequest,reviewRequests";

pub(super) struct GitHub {
    gh: Gh,
    dir: PathBuf,
    source: GitHubRepo,
}

impl GitHub {
    pub(super) fn new(gh: Gh, dir: &Path, source: GitHubRepo) -> Self {
        Self { gh, dir: dir.to_path_buf(), source }
    }

    // gh can target a fork's parent. Identically named branches in unrelated forks must never
    // supply the review we update after a push.
    fn matches_push_remote(&self, pr: &Value) -> bool {
        pr["headRepositoryOwner"]["login"].as_str().is_some_and(|owner| owner.eq_ignore_ascii_case(&self.source.owner))
            && pr["headRepository"]["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(&self.source.name))
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        self.gh.run(&self.dir, args)
    }

    /// A GraphQL call on the pull request's host.
    fn graphql(&self, review: &Review, query: &str, vars: &[(&str, &str)], typed: &[(&str, String)]) -> Result<Value> {
        let place = Place::of(&review.url)?;
        let query = format!("query={query}");
        let mut args = vec!["api", "graphql", "--hostname", place.host.as_str(), "-f", query.as_str()];
        // The repository's own variables only where the query asks for them: a mutation names its node by id.
        let mut owned: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
        if query.contains("$owner") {
            owned.extend([format!("owner={}", place.owner), format!("name={}", place.name)]);
        }
        for v in &owned {
            args.extend(["-f", v.as_str()]);
        }
        let typed: Vec<String> = typed.iter().map(|(k, v)| format!("{k}={v}")).collect();
        for v in &typed {
            args.extend(["-F", v.as_str()]);
        }
        let out = self.run(&args)?;
        Ok(serde_json::from_str(&out)?)
    }

    /// A REST call on the pull request's repository (`repos/<owner>/<name>/<path>`).
    fn rest(
        &self,
        url: &str,
        method: &str,
        path: &str,
        fields: &[(&str, &str)],
        typed: &[(&str, String)],
    ) -> Result<String> {
        let place = Place::of(url)?;
        let endpoint = format!("repos/{}/{}/{path}", place.owner, place.name);
        let mut args = vec!["api", "--hostname", place.host.as_str(), "-X", method, endpoint.as_str()];
        let raw: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
        for v in &raw {
            args.extend(["-f", v.as_str()]);
        }
        let typed: Vec<String> = typed.iter().map(|(k, v)| format!("{k}={v}")).collect();
        for v in &typed {
            args.extend(["-F", v.as_str()]);
        }
        self.run(&args)
    }
}

/// Where a pull request is, from its page: `https://<host>/<owner>/<name>/pull/<n>`.
struct Place {
    host: String,
    owner: String,
    name: String,
}

impl Place {
    fn of(url: &str) -> Result<Self> {
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
        let mut parts = rest.split('/');
        let (host, owner, name) = (parts.next(), parts.next(), parts.next());
        match (host, owner, name) {
            (Some(h), Some(o), Some(n)) if !h.is_empty() && !o.is_empty() && !n.is_empty() => {
                Ok(Self { host: h.to_string(), owner: o.to_string(), name: n.to_string() })
            }
            _ => anyhow::bail!("not a pull request's address: {url}"),
        }
    }
}

impl Hosting for GitHub {
    fn forge(&self) -> Forge {
        Forge::GitHub
    }

    fn open_reviews(&self) -> Result<Vec<Review>> {
        let out = self.run(&[
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            "100",
            "--json",
            "number,url,title,state,isDraft,headRefOid,headRefName,baseRefName,isCrossRepository",
        ])?;
        Ok(serde_json::from_str::<Vec<Value>>(&out)?
            .iter()
            .filter(|r| r["isCrossRepository"] == false)
            .map(parse_review)
            .collect())
    }

    fn review_for_branch(&self, branch: &str) -> Result<Option<Review>> {
        let out = self.run(&["pr", "list", "--head", branch, "--state", "all", "--limit", "10", "--json", FIELDS])?;
        let mut list: Vec<Value> = serde_json::from_str(out.trim())?;
        list.retain(|item| self.matches_push_remote(item));
        Ok(list.iter().find(|r| r["state"] == "OPEN").or_else(|| list.first()).map(parse_review))
    }

    fn review(&self, number: u64) -> Result<Review> {
        let out = self.run(&["pr", "view", &number.to_string(), "--json", FIELDS])?;
        let item = serde_json::from_str(out.trim())?;
        if !self.matches_push_remote(&item) {
            return Err(duolo_core::UserError::RefreshPr.into());
        }
        Ok(parse_review(&item))
    }

    fn create(&self, head: &str, draft: &PullRequestDraft) -> Result<(u64, String)> {
        let title = if draft.title.trim().is_empty() { head } else { draft.title.trim() };
        // `--title=…`: a title or description starting with `-` is not taken for an option.
        let (title, body) = (format!("--title={title}"), format!("--body={}", draft.body.trim()));
        let mut args = vec!["pr", "create", "--head", head, "--base", draft.base.trim(), &title, &body];
        if draft.draft {
            args.push("--draft");
        }
        let out = self.run(&args)?;
        // The last line is its address; there may be notes before it.
        let url = out.lines().rev().map(str::trim).find(|l| l.starts_with("http")).unwrap_or_default().to_string();
        let number = number_of(&url);
        if number == 0 {
            return Err(duolo_core::UserError::RefreshPr.into());
        }
        // Best effort: the pull request is there whether or not GitHub's stacks take it.
        let _ = self.join_stack(&url, number, draft.base.trim());
        Ok((number, url))
    }

    fn body(&self, number: u64) -> Result<String> {
        self.run(&["pr", "view", &number.to_string(), "--json", "body", "--jq", ".body"])
    }

    fn edit(&self, number: u64, edit: &ReviewEdit) -> Result<()> {
        let number = number.to_string();
        let mut args = vec!["pr".to_string(), "edit".to_string(), number];
        if let Some(title) = &edit.title {
            args.push(format!("--title={}", title.trim()));
        }
        if let Some(body) = &edit.body {
            args.push(format!("--body={}", body.trim()));
        }
        if !edit.reviewers.is_empty() {
            args.push(format!("--add-reviewer={}", edit.reviewers.join(",")));
        }
        if let Some(base) = &edit.base {
            args.push(format!("--base={}", base.trim()));
        }
        if args.len() == 3 {
            return Ok(());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run(&args)?;
        Ok(())
    }

    fn checks(&self, review: &Review) -> Result<Vec<Check>> {
        let out = self.run(&["pr", "view", &review.number.to_string(), "--json", "statusCheckRollup"])?;
        let v: Value = serde_json::from_str(out.trim())?;
        let root = review.url.split_once("/pull/").ok_or(duolo_core::UserError::RefreshPr)?.0;
        Ok(v["statusCheckRollup"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                let mut check = parse_check(item);
                // Third-party commit statuses may link to arbitrary hosts. Only this repository's numeric
                // Actions ids may be used for authenticated log reads or reruns.
                if !check.url.starts_with(&format!("{root}/actions/runs/")) || check.run.parse::<u64>().is_err() {
                    check.run.clear();
                    check.job.clear();
                } else if check.job.parse::<u64>().is_err() {
                    check.job.clear();
                }
                check
            })
            .collect())
    }

    fn check_log(&self, check: &Check, lines: usize) -> Result<String> {
        if check.job.is_empty() {
            return Ok(String::new());
        }
        let place = Place::of(&check.url)?;
        let endpoint = format!("repos/{}/{}/actions/jobs/{}/logs", place.owner, place.name, check.job);
        let log = self.run(&["api", "--hostname", &place.host, &endpoint])?;
        Ok(actions_log_tail(&log, lines))
    }

    fn retry_job(&self, review: &Review, check: &Check) -> Result<()> {
        self.rest(&review.url, "POST", &format!("actions/jobs/{}/rerun", check.job), &[], &[])?;
        Ok(())
    }

    fn cancel_auto_merge(&self, review: &Review) -> Result<()> {
        self.run(&["pr", "merge", &review.number.to_string(), "--disable-auto"])?;
        Ok(())
    }

    fn remove_reviewer(&self, review: &Review, name: &str) -> Result<()> {
        self.run(&["pr", "edit", &review.number.to_string(), &format!("--remove-reviewer={name}")])?;
        Ok(())
    }

    fn rerun_failed(&self, review: &Review, failed: &[Check]) -> Result<()> {
        let place = Place::of(&review.url)?;
        let spec = repo_spec(&place);
        let mut runs: Vec<&str> = failed.iter().map(|c| c.run.as_str()).filter(|r| !r.is_empty()).collect();
        runs.sort();
        runs.dedup();
        for run in runs {
            self.run(&["run", "rerun", run, "--failed", "--repo", &spec])?;
        }
        Ok(())
    }

    fn threads(&self, review: &Review) -> Result<Vec<Thread>> {
        const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){\
            pullRequest(number:$number){\
            reviewThreads(first:100){nodes{id isResolved isOutdated path line originalLine \
              comments(first:50){nodes{author{__typename login} body}}}}\
            comments(last:50){nodes{id body author{__typename login}}}\
            reviews(last:50){nodes{id state body author{__typename login}}}}}}";
        let v = self.graphql(review, QUERY, &[], &[("number", review.number.to_string())])?;
        Ok(parse_threads(&v["data"]["repository"]["pullRequest"]))
    }

    fn reply(&self, review: &Review, thread: &str, body: &str) -> Result<()> {
        // A review's own text has no thread to reply in: the answer goes on the pull request.
        if thread.starts_with("review:") {
            return self.comment(review, body);
        }
        const MUTATION: &str = "mutation($thread:ID!,$body:String!){addPullRequestReviewThreadReply(\
            input:{pullRequestReviewThreadId:$thread,body:$body}){comment{id}}}";
        self.graphql(review, MUTATION, &[("thread", thread), ("body", body.trim())], &[])?;
        Ok(())
    }

    fn resolve(&self, review: &Review, thread: &str) -> Result<()> {
        const MUTATION: &str = "mutation($thread:ID!){resolveReviewThread(input:{threadId:$thread}){thread{id}}}";
        self.graphql(review, MUTATION, &[("thread", thread)], &[])?;
        Ok(())
    }

    fn comment(&self, review: &Review, body: &str) -> Result<()> {
        let body = format!("--body={}", body.trim());
        self.run(&["pr", "comment", &review.number.to_string(), &body])?;
        Ok(())
    }

    fn line_comment(&self, review: &Review, at: &LineAt, body: &str) -> Result<()> {
        // GitHub places it by the new path and line alone, renamed or not.
        let path_in = format!("pulls/{}/comments", review.number);
        let fields =
            [("body", body.trim()), ("commit_id", review.head.as_str()), ("path", at.path.as_str()), ("side", "RIGHT")];
        self.rest(&review.url, "POST", &path_in, &fields, &[("line", at.line.to_string())])?;
        Ok(())
    }

    fn merge(&self, review: &Review, how: MergeHow, auto: bool) -> Result<bool> {
        if !auto {
            if let Some(merged) = self.merge_in_stack(review, how)? {
                return Ok(merged);
            }
        }
        let how = match how {
            MergeHow::Merge => "--merge",
            MergeHow::Squash => "--squash",
            MergeHow::Rebase => "--rebase",
        };
        let number = review.number.to_string();
        let mut args = vec!["pr", "merge", number.as_str(), how, "--match-head-commit", review.head.as_str()];
        if auto {
            args.push("--auto");
        }
        self.run(&args)?;
        Ok(self.review(review.number)?.state == ReviewState::Merged)
    }

    fn set_open(&self, review: &Review, open: bool) -> Result<()> {
        self.run(&["pr", if open { "reopen" } else { "close" }, &review.number.to_string()])?;
        Ok(())
    }

    fn set_draft(&self, review: &Review, draft: bool) -> Result<()> {
        let number = review.number.to_string();
        let mut args = vec!["pr", "ready", number.as_str()];
        if draft {
            args.push("--undo");
        }
        self.run(&args)?;
        Ok(())
    }

    fn files(&self, review: &Review) -> Result<RemoteFiles> {
        let pages = MAX_REMOTE_FILES / 100;
        let mut raw = Vec::new();
        let mut more = false;
        for page in 1..=pages {
            let path = format!("pulls/{}/files?per_page=100&page={page}", review.number);
            let items: Vec<Value> = serde_json::from_str(&self.rest(&review.url, "GET", &path, &[], &[])?)?;
            let full = items.len() == 100;
            raw.extend(items);
            if !full {
                break;
            }
            more = page == pages;
        }
        // The marks are a nicety: a host that doesn't answer (an older Enterprise server) still shows the files.
        let viewed = self.viewed(review).ok();
        let files = raw
            .iter()
            .filter_map(parse_file)
            .map(|mut f| {
                f.viewed = viewed.as_ref().map(|v| v.get(&f.change.path).copied().unwrap_or(false));
                f
            })
            .collect();
        Ok(RemoteFiles { files, more })
    }

    fn set_viewed(&self, review: &Review, path: &str, viewed: bool) -> Result<()> {
        const QUERY: &str =
            "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){id}}}";
        let v = self.graphql(review, QUERY, &[], &[("number", review.number.to_string())])?;
        let id = v["data"]["repository"]["pullRequest"]["id"].as_str().ok_or(duolo_core::UserError::RefreshPr)?;
        let mutation = if viewed {
            "mutation($id:ID!,$path:String!){markFileAsViewed(input:{pullRequestId:$id,path:$path}){clientMutationId}}"
        } else {
            "mutation($id:ID!,$path:String!){unmarkFileAsViewed(input:{pullRequestId:$id,path:$path}){clientMutationId}}"
        };
        self.graphql(review, mutation, &[("id", id), ("path", path)], &[])?;
        Ok(())
    }

    fn activity(&self, review: &Review) -> Result<u64> {
        // Comments on the pull request, reviews (an approval too) and line threads: one GraphQL call for the counts.
        const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){\
            pullRequest(number:$number){comments{totalCount} reviews{totalCount} reviewThreads{totalCount}}}}";
        let v = self.graphql(review, QUERY, &[], &[("number", review.number.to_string())])?;
        let pr = &v["data"]["repository"]["pullRequest"];
        if pr.is_null() {
            return Err(duolo_core::UserError::RefreshPr.into());
        }
        let count = |k: &str| pr[k]["totalCount"].as_u64().unwrap_or_default();
        Ok(count("comments") + count("reviews") + count("reviewThreads"))
    }

    fn people(&self, review: &Review) -> Result<Vec<Person>> {
        // Those a review can be asked of: people with push access (GitHub's "assignable users").
        let out = self.rest(&review.url, "GET", "assignees?per_page=100", &[], &[])?;
        Ok(serde_json::from_str::<Vec<Value>>(&out)?
            .iter()
            .filter_map(|u| u["login"].as_str())
            .map(|login| Person { login: login.to_string(), name: String::new() })
            .collect())
    }
}

/// How long a stack's merge is waited for (GitHub merges it in the background).
const STACK_MERGE_POLLS: u32 = 120;

impl GitHub {
    /// github.com's stacks of pull requests (their own API; Enterprise servers don't have it). A pull request
    /// opened onto the branch of exactly one open pull request joins that one's stack, or starts one with it, when
    /// that one is the top of its stack. Anything else leaves it a plain pull request onto that branch.
    fn join_stack(&self, url: &str, number: u64, base: &str) -> Result<()> {
        let place = Place::of(url)?;
        if place.host != "github.com" || base.is_empty() {
            return Ok(());
        }
        let head = duolo_core::gitlab::encode_segment(&format!("{}:{base}", place.owner));
        let parents: Vec<Value> = serde_json::from_str(&self.rest(
            url,
            "GET",
            &format!("pulls?head={head}&state=open&per_page=2"),
            &[],
            &[],
        )?)?;
        let [parent] = parents.as_slice() else { return Ok(()) };
        let Some(parent) = parent["number"].as_u64() else { return Ok(()) };
        let stacks = parse_stacks(&self.rest(url, "GET", &format!("stacks?pull_request={parent}"), &[], &[])?);
        let (path, members) = match stacks.as_slice() {
            [] => ("stacks".to_string(), vec![parent, number]),
            [stack] if stack.open && stack.pulls.last() == Some(&parent) => {
                (format!("stacks/{}/add", stack.number), vec![number])
            }
            _ => return Ok(()),
        };
        let typed: Vec<(&str, String)> = members.iter().map(|n| ("pull_requests[]", n.to_string())).collect();
        self.rest(url, "POST", &path, &[], &typed)?;
        Ok(())
    }

    /// A pull request in one of github.com's stacks is merged through the stack (with those under it, in order).
    /// None when it isn't in one, or GitHub has no stacks here: merged the usual way.
    /// Whether `review` is in an open stack, which GitHub merges as one. Only reads. Stacks are optional: none for
    /// the repository (404), a token or SSO that may not read them (403), the service down or slow all read as not
    /// stacked, and the ordinary merge goes on: nothing was asked to merge yet.
    pub(crate) fn in_open_stack(&self, review: &Review) -> Result<bool> {
        if Place::of(&review.url)?.host != "github.com" {
            return Ok(false);
        }
        match self.rest(&review.url, "GET", &format!("stacks?pull_request={}", review.number), &[], &[]) {
            Ok(out) => Ok(parse_stacks(&out).iter().any(|s| s.open)),
            Err(err) => {
                eprintln!("stacks of {}: {}", review.url, duolo_core::error::describe(&err));
                Ok(false)
            }
        }
    }

    fn merge_in_stack(&self, review: &Review, how: MergeHow) -> Result<Option<bool>> {
        if !self.in_open_stack(review)? {
            return Ok(None);
        }
        let method = match how {
            MergeHow::Merge => "merge",
            MergeHow::Squash => "squash",
            MergeHow::Rebase => "rebase",
        };
        let path = format!("pulls/{}/merge-async", review.number);
        let fields = [("merge_action", "direct_merge"), ("merge_method", method), ("sha", review.head.as_str())];
        let mut answer = parse_async_merge(&self.rest(&review.url, "PUT", &path, &fields, &[])?);
        for _ in 0..STACK_MERGE_POLLS {
            match answer {
                AsyncMerge::Done => return Ok(Some(self.review(review.number)?.state == ReviewState::Merged)),
                AsyncMerge::Failed(message) => {
                    return Err(duolo_core::UserError::GhFailed { detail: message }.into());
                }
                AsyncMerge::Pending(uuid) => {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    let poll = format!("{path}/{}", duolo_core::gitlab::encode_segment(&uuid));
                    // The merge was asked for: a poll that fails is tried again, not taken for a failed merge.
                    answer = match self.rest(&review.url, "GET", &poll, &[], &[]) {
                        Ok(out) => parse_async_merge(&out),
                        Err(_) => AsyncMerge::Pending(uuid),
                    };
                }
            }
        }
        // Still running: the dialog's refresh shows when it is in.
        Ok(Some(false))
    }

    /// Which files the signed-in user marked viewed. A mark made before the file last changed doesn't count
    /// (GitHub calls it DISMISSED).
    fn viewed(&self, review: &Review) -> Result<std::collections::HashMap<String, bool>> {
        const QUERY: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String){repository(owner:$owner,name:$name){\
            pullRequest(number:$number){files(first:100,after:$after){nodes{path viewerViewedState} pageInfo{hasNextPage endCursor}}}}}";
        let mut marks = std::collections::HashMap::new();
        let mut after: Option<String> = None;
        for _ in 0..MAX_REMOTE_FILES / 100 {
            // A cursor is a string: `-f`, never read as a number or a file the way `-F` would.
            let vars: Vec<(&str, &str)> = after.as_deref().map(|c| ("after", c)).into_iter().collect();
            let v = self.graphql(review, QUERY, &vars, &[("number", review.number.to_string())])?;
            let files = &v["data"]["repository"]["pullRequest"]["files"];
            for node in files["nodes"].as_array().into_iter().flatten() {
                if let Some(path) = node["path"].as_str() {
                    marks.insert(path.to_string(), node["viewerViewedState"] == "VIEWED");
                }
            }
            match files["pageInfo"]["endCursor"].as_str() {
                Some(cursor) if files["pageInfo"]["hasNextPage"] == true => after = Some(cursor.to_string()),
                _ => break,
            }
        }
        Ok(marks)
    }
}

/// One of github.com's stacks: its pull requests, from the bottom.
#[derive(Debug, PartialEq, Eq)]
struct Stack {
    number: u64,
    open: bool,
    pulls: Vec<u64>,
}

fn parse_stacks(json: &str) -> Vec<Stack> {
    serde_json::from_str::<Vec<Value>>(json)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| {
            Some(Stack {
                number: s["number"].as_u64().filter(|n| *n > 0)?,
                open: s["open"] == true,
                pulls: s["pull_requests"].as_array()?.iter().filter_map(|p| p["number"].as_u64()).collect(),
            })
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum AsyncMerge {
    Done,
    Pending(String),
    Failed(String),
}

/// `merge-async`'s answer: merged (or queued), still running (with an id to ask again), or why not.
fn parse_async_merge(json: &str) -> AsyncMerge {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    match v["status"].as_str() {
        Some("merged" | "enqueued") => AsyncMerge::Done,
        Some("pending") if v["details"]["uuid"].is_string() => {
            AsyncMerge::Pending(v["details"]["uuid"].as_str().unwrap_or_default().to_string())
        }
        _ => AsyncMerge::Failed(v["details"]["message"].as_str().unwrap_or("merge-async").to_string()),
    }
}

/// One file of `pulls/<n>/files`. GitHub leaves the patch out of a binary file, and of one too large to show.
fn parse_file(v: &Value) -> Option<RemoteFile> {
    let path = v["filename"].as_str().filter(|p| !p.is_empty())?.to_string();
    let status = v["status"].as_str().unwrap_or_default();
    let kind = match status {
        "added" => ChangeKind::Added,
        "removed" => ChangeKind::Deleted,
        "renamed" => ChangeKind::Renamed,
        _ => ChangeKind::Modified,
    };
    let count = |k: &str| v[k].as_u64().unwrap_or_default() as u32;
    let mut diff = match v["patch"].as_str() {
        Some(patch) => crate::parse_patch(patch),
        None => crate::FileDiff::default(),
    };
    if v["patch"].is_null() {
        if count("changes") > 0 {
            diff.too_large = true;
        } else if kind != ChangeKind::Renamed {
            diff.binary = true;
        }
    }
    let change = FileChange {
        old_path: v["previous_filename"].as_str().filter(|_| kind == ChangeKind::Renamed).map(String::from),
        path,
        kind,
        insertions: count("additions"),
        deletions: count("deletions"),
        binary: diff.binary,
    };
    Some(RemoteFile { change, diff, viewed: None })
}

/// `[HOST/]OWNER/REPO` for `--repo`.
fn repo_spec(place: &Place) -> String {
    if place.host == "github.com" {
        format!("{}/{}", place.owner, place.name)
    } else {
        format!("{}/{}/{}", place.host, place.owner, place.name)
    }
}

/// `…/pull/7` → 7.
fn number_of(url: &str) -> u64 {
    url.trim_end_matches('/').rsplit('/').next().and_then(|n| n.parse().ok()).unwrap_or_default()
}

fn parse_review(pr: &Value) -> Review {
    let text = |k: &str| pr[k].as_str().unwrap_or_default().to_string();
    let state = match text("state").to_ascii_uppercase().as_str() {
        "MERGED" => ReviewState::Merged,
        "CLOSED" => ReviewState::Closed,
        _ => ReviewState::Open,
    };
    let checks = pr["statusCheckRollup"].as_array().map(|l| l.iter().map(check_state).collect::<Vec<_>>());
    let mergeable = match (text("mergeStateStatus").as_str(), text("mergeable").as_str()) {
        ("DIRTY", _) | (_, "CONFLICTING") => Mergeable::Conflicts,
        ("BLOCKED" | "BEHIND" | "DRAFT", _) => Mergeable::Blocked,
        ("CLEAN" | "HAS_HOOKS" | "UNSTABLE", _) | (_, "MERGEABLE") => Mergeable::Yes,
        _ => Mergeable::Unknown,
    };
    Review {
        forge: Forge::GitHub,
        number: pr["number"].as_u64().unwrap_or_default(),
        url: text("url"),
        title: text("title"),
        state,
        draft: pr["isDraft"].as_bool().unwrap_or(false),
        checks: Checks::worst(checks.unwrap_or_default()),
        head: text("headRefOid"),
        branch: text("headRefName"),
        base: text("baseRefName"),
        mergeable,
        auto_merge: !pr["autoMergeRequest"].is_null(),
        notes: 0,
        reviewers: pr["reviewRequests"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["login"].as_str().map(String::from))
            .collect(),
    }
}

/// How one check went: a check run (`status`, `conclusion`) or a commit status (`state`).
fn check_state(c: &Value) -> Checks {
    let field = |k: &str| c[k].as_str().unwrap_or_default().to_uppercase();
    match (field("status").as_str(), field("conclusion").as_str(), field("state").as_str()) {
        (_, _, "FAILURE" | "ERROR") => Checks::Failure,
        (_, _, "PENDING" | "EXPECTED") => Checks::Pending,
        (_, _, "SUCCESS") => Checks::Success,
        (s, _, _) if !s.is_empty() && s != "COMPLETED" => Checks::Pending,
        (_, "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE", _) => Checks::Failure,
        (_, "SUCCESS", _) => Checks::Success,
        _ => Checks::Neutral,
    }
}

fn parse_check(c: &Value) -> Check {
    let text = |k: &str| c[k].as_str().unwrap_or_default().to_string();
    let url = [text("detailsUrl"), text("targetUrl")].into_iter().find(|u| !u.is_empty()).unwrap_or_default();
    // An Actions job's page: `…/actions/runs/<run>/job/<job>`.
    let (run, job) = match url.split_once("/actions/runs/") {
        Some((_, rest)) => {
            let mut parts = rest.split('/');
            let run = parts.next().unwrap_or_default().to_string();
            let job = match (parts.next(), parts.next()) {
                (Some("job"), Some(job)) => job.split(['?', '#']).next().unwrap_or_default().to_string(),
                _ => String::new(),
            };
            (run, job)
        }
        None => (String::new(), String::new()),
    };
    let name = [text("name"), text("context")].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
    Check { name, group: text("workflowName"), state: check_state(c), url, job, run }
}

/// An Actions log's lines are `<time> <text>`: the time goes. The end of a failed job is cleaning up; what failed is
/// at its last `##[error]`, so the tail ends there when there is one.
fn actions_log_tail(log: &str, lines: usize) -> String {
    let plain: Vec<&str> = log
        .lines()
        .map(|l| l.trim_start_matches('\u{feff}'))
        .map(|l| match l.split_once(' ') {
            Some((time, rest)) if time.len() >= 20 && time.contains('T') && time.ends_with('Z') => rest,
            _ => l,
        })
        .collect();
    let end = plain.iter().rposition(|l| l.contains("##[error]")).map(|i| i + 1).unwrap_or(plain.len());
    super::log_tail(&plain[..end].join("\n"), lines)
}

fn parse_threads(pr: &Value) -> Vec<Thread> {
    let is_bot = |a: &Value| a["__typename"].as_str() == Some("Bot");
    let login = |a: &Value| a["login"].as_str().unwrap_or_default().to_string();
    let mut threads: Vec<Thread> = pr["reviewThreads"]["nodes"]
        .as_array()
        .map(|l| {
            l.iter()
                .map(|t| Thread {
                    id: t["id"].as_str().unwrap_or_default().to_string(),
                    path: t["path"].as_str().map(String::from),
                    line: t["line"].as_u64().or_else(|| t["originalLine"].as_u64()).map(|n| n as u32),
                    resolved: t["isResolved"].as_bool().unwrap_or(false),
                    resolvable: true,
                    outdated: t["isOutdated"].as_bool().unwrap_or(false),
                    notes: t["comments"]["nodes"]
                        .as_array()
                        .map(|c| {
                            c.iter()
                                .map(|n| Note {
                                    author: login(&n["author"]),
                                    body: n["body"].as_str().unwrap_or_default().to_string(),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .filter(|t| !t.notes.is_empty())
                .collect()
        })
        .unwrap_or_default();
    for comment in pr["comments"]["nodes"].as_array().into_iter().flatten() {
        if let (Some(id), Some(body)) = (comment["id"].as_str(), comment["body"].as_str()) {
            threads.push(Thread {
                id: format!("review:{id}"),
                path: None,
                line: None,
                resolved: false,
                resolvable: false,
                outdated: false,
                notes: vec![Note { author: login(&comment["author"]), body: body.into() }],
            });
        }
    }
    // A review's own text (requested changes, or comments with words of their own) is feedback too; it can't be
    // resolved, only answered.
    if let Some(reviews) = pr["reviews"]["nodes"].as_array() {
        for r in reviews {
            let body = r["body"].as_str().unwrap_or_default().trim();
            let state = r["state"].as_str().unwrap_or_default();
            if body.is_empty() || is_bot(&r["author"]) || !matches!(state, "CHANGES_REQUESTED" | "COMMENTED") {
                continue;
            }
            threads.push(Thread {
                id: format!("review:{}", r["id"].as_str().unwrap_or_default()),
                path: None,
                line: None,
                resolved: false,
                resolvable: false,
                outdated: false,
                notes: vec![Note { author: login(&r["author"]), body: body.to_string() }],
            });
        }
    }
    threads
}

/// How many of the user's repositories are listed: `gh` asks GitHub for them a page at a time.
const ACCOUNT_REPOS: &str = "200";

pub(super) fn account_repos(gh: &Gh, dir: &Path) -> Result<Vec<AccountRepo>> {
    let out = gh.run(
        dir,
        &["repo", "list", "--limit", ACCOUNT_REPOS, "--json", "nameWithOwner,url,description,isPrivate,pushedAt"],
    )?;
    Ok(parse_account_repos(&out))
}

fn parse_account_repos(json: &str) -> Vec<AccountRepo> {
    let mut list: Vec<(String, AccountRepo)> = serde_json::from_str::<Vec<Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|repo| {
            let text = |key: &str| repo.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let url = text("url");
            let host = Place::of(&url).map(|p| p.host).unwrap_or_else(|_| "github.com".into());
            let found = AccountRepo {
                name: text("nameWithOwner"),
                url,
                description: text("description"),
                private: repo.get("isPrivate").and_then(|v| v.as_bool()).unwrap_or(false),
                forge: Forge::GitHub,
                host,
            };
            (!found.name.is_empty() && !found.url.is_empty()).then(|| (text("pushedAt"), found))
        })
        .collect();
    // ISO 8601 times sort as text.
    list.sort_by(|a, b| b.0.cmp(&a.0));
    list.into_iter().map(|(_, repo)| repo).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stacks lookup is optional: an error from it (a token or SSO that may not read stacks) leaves the
    /// ordinary merge to go on, with the head the user saw.
    /// Read-only, against github.com with the signed-in gh: a real pull request, one in a repository that is not
    /// there, and a token GitHub refuses. Each reads as not stacked, so the ordinary merge would go on; only GETs
    /// are sent.
    #[cfg(unix)]
    #[test]
    #[ignore = "set DUOLO_STACKS_PR to a pull request link on github.com; needs a signed-in gh"]
    fn real_stack_reads_never_stop_a_merge() {
        use std::os::unix::fs::PermissionsExt;
        let url = std::env::var("DUOLO_STACKS_PR").unwrap();
        let number: u64 = url.rsplit('/').next().unwrap().parse().unwrap();
        let real = duolo_core::process::command("sh").args(["-c", "command -v gh"]).output().unwrap();
        let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let shim = |name: &str, env: &str| {
            let path = dir.path().join(name);
            std::fs::write(
                &path,
                format!("#!/bin/sh\nprintf '%s|' \"$@\" >> {d}/gh.log\necho >> {d}/gh.log\n{env}exec {real} \"$@\"\n"),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let review_at = |url: &str| Review {
            forge: Forge::GitHub,
            number,
            url: url.into(),
            title: String::new(),
            state: ReviewState::Open,
            draft: false,
            head: "0".repeat(40),
            branch: "x".into(),
            base: "main".into(),
            checks: Checks::Neutral,
            mergeable: Mergeable::Yes,
            auto_merge: false,
            reviewers: Vec::new(),
            notes: 0,
        };
        let place = Place::of(&url).unwrap();
        let source = GitHubRepo { host: "github.com".into(), owner: place.owner.clone(), name: place.name.clone() };
        let gone =
            format!("https://github.com/{}/duolo-no-such-repo-{}/pull/{number}", place.owner, std::process::id());
        let cases = [
            ("signed in", shim("gh-ok", ""), url.clone()),
            ("no such repository", shim("gh-gone", ""), gone),
            ("token refused", shim("gh-bad", "GH_TOKEN=duolo-invalid-token GH_ENTERPRISE_TOKEN= "), url.clone()),
        ];
        for (case, gh, link) in cases {
            let host = GitHub::new(Gh::at(&gh), dir.path(), source.clone());
            assert!(!host.in_open_stack(&review_at(&link)).unwrap(), "{case}");
        }
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        assert_eq!(log.lines().count(), 3, "{log}");
        for line in log.lines() {
            assert!(line.contains("stacks?pull_request="), "{line}");
            assert!(!["PUT", "POST", "PATCH", "DELETE", "merge"].iter().any(|w| line.contains(w)), "{line}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_merge_goes_on_when_stacks_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let gh = dir.path().join("gh");
        let merged = r#"{"number":7,"url":"https://github.com/acme/shop/pull/7","state":"MERGED","headRefOid":"abc",
            "headRefName":"feat","baseRefName":"main","headRepositoryOwner":{"login":"acme"},"headRepository":{"name":"shop"}}"#;
        std::fs::write(dir.path().join("merged.json"), merged.replace('\n', " ")).unwrap();
        std::fs::write(
            &gh,
            format!(
                "#!/bin/sh\nprintf '%s|' \"$@\" >> {d}/gh.log\necho >> {d}/gh.log\ncase \"$*\" in\n\
                 *stacks*) echo 'gh: Resource protected by organization SAML enforcement (HTTP 403)' >&2; exit 1 ;;\n\
                 *'pr view'*) cat {d}/merged.json ;;\nesac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let source = GitHubRepo { host: "github.com".into(), owner: "acme".into(), name: "shop".into() };
        let host = GitHub::new(Gh::at(&gh), dir.path(), source);
        let review = Review {
            forge: Forge::GitHub,
            number: 7,
            url: "https://github.com/acme/shop/pull/7".into(),
            title: String::new(),
            state: ReviewState::Open,
            draft: false,
            checks: Checks::Success,
            head: "abc".into(),
            branch: "feat".into(),
            base: "main".into(),
            mergeable: Mergeable::Yes,
            reviewers: Vec::new(),
            auto_merge: false,
            notes: 0,
        };
        assert!(host.merge(&review, MergeHow::Squash, false).unwrap());
        let log = std::fs::read_to_string(dir.path().join("gh.log")).unwrap();
        assert!(log.contains("stacks?pull_request=7"), "{log}");
        assert!(log.contains("pr|merge|7|--squash|--match-head-commit|abc|"), "{log}");
        assert!(!log.contains("merge-async"), "{log}");
    }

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
        assert_eq!((repos[0].description.as_str(), repos[0].host.as_str()), ("The app", "github.com"));
        assert!(parse_account_repos("not json").is_empty());
    }

    #[test]
    fn stacks_and_their_merges() {
        let stacks = parse_stacks(
            r#"[{"number":3,"open":true,"pull_requests":[{"number":10},{"number":11}]},{"number":0},{"open":true}]"#,
        );
        assert_eq!(stacks, [Stack { number: 3, open: true, pulls: vec![10, 11] }]);
        assert!(parse_stacks("not json").is_empty());
        assert_eq!(parse_async_merge(r#"{"status":"merged"}"#), AsyncMerge::Done);
        assert_eq!(parse_async_merge(r#"{"status":"enqueued"}"#), AsyncMerge::Done);
        assert_eq!(
            parse_async_merge(r#"{"status":"pending","details":{"uuid":"u-1"}}"#),
            AsyncMerge::Pending("u-1".into())
        );
        assert_eq!(
            parse_async_merge(r#"{"status":"failed","details":{"message":"Checks failed"}}"#),
            AsyncMerge::Failed("Checks failed".into())
        );
        // Pending without an id to ask about is not something to wait for.
        assert!(matches!(parse_async_merge(r#"{"status":"pending"}"#), AsyncMerge::Failed(_)));
    }

    #[test]
    fn pull_request_files() {
        let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let file = parse_file(&v(
            r#"{"filename":"src/b.rs","previous_filename":"src/a.rs","status":"renamed","additions":1,"deletions":1,
                "changes":2,"patch":"@@ -3,2 +3,2 @@ fn main\n-old\n+new\n same"}"#,
        ))
        .unwrap();
        assert_eq!(
            (file.change.kind, file.change.old_path.as_deref(), file.change.insertions, file.change.deletions),
            (ChangeKind::Renamed, Some("src/a.rs"), 1, 1)
        );
        let hunk = &file.diff.hunks[0];
        assert_eq!((hunk.section.as_str(), hunk.new_start, hunk.lines.len()), ("fn main", 3, 3));
        let binary =
            parse_file(&v(r#"{"filename":"logo.png","status":"added","additions":0,"deletions":0,"changes":0}"#));
        assert!(binary.unwrap().diff.binary);
        let large = parse_file(&v(r#"{"filename":"big.json","status":"modified","additions":9000,"changes":9000}"#));
        let large = large.unwrap();
        assert!(large.diff.too_large && !large.diff.binary);
        let moved = parse_file(&v(r#"{"filename":"b","previous_filename":"a","status":"renamed","changes":0}"#));
        assert!(!moved.unwrap().diff.binary);
        assert!(parse_file(&v(r#"{"status":"added"}"#)).is_none());
    }

    #[test]
    fn checks_roll_up_to_the_worst() {
        let v = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let pr = |rollup: &str| parse_review(&v(&format!(r#"{{"statusCheckRollup":{rollup}}}"#))).checks;
        assert_eq!(pr("[]"), Checks::Neutral);
        assert_eq!(pr(r#"[{"status":"COMPLETED","conclusion":"SUCCESS"},{"state":"SUCCESS"}]"#), Checks::Success);
        assert_eq!(
            pr(r#"[{"status":"COMPLETED","conclusion":"SUCCESS"},{"status":"IN_PROGRESS","conclusion":""}]"#),
            Checks::Pending
        );
        assert_eq!(pr(r#"[{"status":"IN_PROGRESS"},{"status":"COMPLETED","conclusion":"FAILURE"}]"#), Checks::Failure);
        assert_eq!(pr(r#"[{"status":"COMPLETED","conclusion":"SKIPPED"}]"#), Checks::Neutral);
    }

    #[test]
    fn a_pull_request_as_gh_lists_it() {
        let pr: Value = serde_json::from_str(
            r#"{"number":7,"url":"https://github.com/o/r/pull/7","title":"Add x","state":"OPEN","isDraft":true,
                "headRefOid":"abc","headRefName":"feat/x","baseRefName":"main","mergeable":"CONFLICTING",
                "mergeStateStatus":"DIRTY","statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"}]}"#,
        )
        .unwrap();
        let review = parse_review(&pr);
        assert_eq!(
            (review.number, review.state, review.draft, review.checks),
            (7, ReviewState::Open, true, Checks::Failure)
        );
        assert_eq!((review.head.as_str(), review.branch.as_str(), review.base.as_str()), ("abc", "feat/x", "main"));
        assert_eq!(review.mergeable, Mergeable::Conflicts);
    }

    #[test]
    fn checks_know_their_actions_job() {
        let c: Value = serde_json::from_str(
            r#"{"__typename":"CheckRun","name":"test","workflowName":"CI","status":"COMPLETED","conclusion":"FAILURE",
                "detailsUrl":"https://github.com/o/r/actions/runs/123/job/456?pr=7"}"#,
        )
        .unwrap();
        let check = parse_check(&c);
        assert_eq!((check.name.as_str(), check.group.as_str(), check.state), ("test", "CI", Checks::Failure));
        assert_eq!((check.run.as_str(), check.job.as_str()), ("123", "456"));
        let status: Value =
            serde_json::from_str(r#"{"context":"ci/jenkins","state":"ERROR","targetUrl":"https://ci.example/9"}"#)
                .unwrap();
        let outside = parse_check(&status);
        assert_eq!((outside.name.as_str(), outside.state, outside.job.as_str()), ("ci/jenkins", Checks::Failure, ""));
    }

    #[test]
    fn an_actions_log_ends_at_its_error() {
        let log = "\u{feff}2026-12-21T16:08:00.1Z Run cargo test\n2026-12-21T16:08:01.1Z test a ... FAILED\n\
                   2026-12-21T16:08:02.1Z ##[error]Process completed with exit code 101.\n\
                   2026-12-21T16:08:03.1Z Post job cleanup.\n2026-12-21T16:08:04.1Z Cleaning up orphan processes\n";
        assert_eq!(
            actions_log_tail(log, 10),
            "Run cargo test\ntest a ... FAILED\n##[error]Process completed with exit code 101."
        );
        assert_eq!(actions_log_tail("2026-12-21T16:08:00.1Z ok\n", 10), "ok");
    }

    #[test]
    fn review_threads_and_requested_changes() {
        let pr: Value = serde_json::from_str(
            r#"{"reviewThreads":{"nodes":[
                {"id":"T1","isResolved":false,"isOutdated":false,"path":"src/a.rs","line":12,
                 "comments":{"nodes":[{"author":{"__typename":"User","login":"ann"},"body":"Off by one"},
                                      {"author":{"__typename":"User","login":"bo"},"body":"Agreed"}]}},
                {"id":"T2","isResolved":true,"isOutdated":true,"path":"src/b.rs","line":null,"originalLine":3,
                 "comments":{"nodes":[{"author":{"login":"ann"},"body":"Rename"}]}}]},
              "reviews":{"nodes":[
                {"id":"R1","state":"CHANGES_REQUESTED","body":"Needs tests","author":{"__typename":"User","login":"ann"}},
                {"id":"R2","state":"APPROVED","body":"LGTM","author":{"login":"bo"}},
                {"id":"R3","state":"COMMENTED","body":"Coverage 80%","author":{"__typename":"Bot","login":"codecov"}},
                {"id":"R4","state":"COMMENTED","body":"","author":{"login":"bo"}}]}}"#,
        )
        .unwrap();
        let threads = parse_threads(&pr);
        assert_eq!(threads.len(), 3);
        assert_eq!(
            (threads[0].path.as_deref(), threads[0].line, threads[0].notes.len()),
            (Some("src/a.rs"), Some(12), 2)
        );
        assert_eq!((threads[1].resolved, threads[1].outdated, threads[1].line), (true, true, Some(3)));
        assert_eq!((threads[2].id.as_str(), threads[2].resolvable), ("review:R1", false));
    }

    #[test]
    fn places_of_pull_requests() {
        let place = Place::of("https://github.corp.example/acme/shop/pull/3").unwrap();
        assert_eq!(repo_spec(&place), "github.corp.example/acme/shop");
        assert_eq!(repo_spec(&Place::of("https://github.com/acme/shop/pull/3").unwrap()), "acme/shop");
        assert_eq!(number_of("https://github.com/o/r/pull/7"), 7);
    }
}
