//! GitLab through `glab api`: REST v4, which gitlab.com and the open-source edition someone runs themselves both
//! have. Only what the free edition has is used (one reviewer, no approval rules or merge trains). `glab` holds the
//! sign-in and knows each instance's address (port, subfolder, http or https); Duolo names the instance by its host.

use anyhow::Result;
use duolo_core::gitlab::{encode_segment, http_status, GitLabRepo, Glab};
use serde_json::{json, Value};

use super::{
    AccountRepo, Check, Checks, Forge, Hosting, LineAt, MergeHow, Mergeable, Note, Person, PullRequestDraft,
    RemoteFile, RemoteFiles, Review, ReviewEdit, ReviewState, Thread, MAX_REMOTE_FILES,
};
use crate::{ChangeKind, FileChange, LineKind};

/// How many pages of discussions are read (100 each).
const DISCUSSION_PAGES: u32 = 5;

/// The prefix GitLab reads as "draft" in a title (every version since 13.2 also takes it on its own).
const DRAFT: &str = "Draft: ";

pub(super) struct GitLab {
    glab: Glab,
    repo: GitLabRepo,
}

impl GitLab {
    pub(super) fn new(glab: Glab, repo: GitLabRepo) -> Self {
        Self { glab, repo }
    }

    fn api(&self, method: &str, endpoint: &str, body: Option<&Value>) -> Result<Value> {
        let out = self.glab.api(&self.repo.host, method, endpoint, body)?;
        if out.is_empty() && method != "GET" {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&out)?)
    }

    /// `projects/<id>/<path>`.
    fn project(&self, path: &str) -> String {
        format!("projects/{}/{path}", self.repo.id())
    }

    fn mr(&self, iid: u64, rest: &str) -> String {
        let rest = if rest.is_empty() { String::new() } else { format!("/{rest}") };
        self.project(&format!("merge_requests/{iid}{rest}"))
    }

    /// The pipeline of the merge request's latest push.
    fn latest_pipeline(&self, review: &Review) -> Result<Option<u64>> {
        let list = self.api("GET", &self.mr(review.number, "pipelines?per_page=1"), None)?;
        Ok(list
            .as_array()
            .and_then(|l| l.first())
            .filter(|p| p["sha"].as_str().is_none_or(|sha| sha == review.head) || p["source"] == "merge_request_event")
            .and_then(|p| p["id"].as_u64()))
    }

    fn user_ids(&self, usernames: &[String]) -> Result<Vec<u64>> {
        let mut ids = Vec::new();
        for name in usernames.iter().take(1) {
            let found =
                self.api("GET", &format!("users?username={}", encode_segment(name.trim_start_matches('@'))), None)?;
            if let Some(id) = found.as_array().and_then(|l| l.first()).and_then(|u| u["id"].as_u64()) {
                ids.push(id);
            } else {
                return Err(duolo_core::UserError::GlabFailed { detail: format!("@{name} (404)") }.into());
            }
        }
        Ok(ids)
    }
}

impl Hosting for GitLab {
    fn forge(&self) -> Forge {
        Forge::GitLab
    }

    fn open_reviews(&self) -> Result<Vec<Review>> {
        let list =
            self.api("GET", &self.project("merge_requests?state=opened&per_page=100&order_by=updated_at"), None)?;
        Ok(list
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["source_project_id"].is_u64() && r["source_project_id"] == r["target_project_id"])
            .map(parse_review)
            .collect())
    }

    fn review_for_branch(&self, branch: &str) -> Result<Option<Review>> {
        let query = format!(
            "merge_requests?source_branch={}&state=all&order_by=created_at&sort=desc&per_page=20",
            encode_segment(branch)
        );
        let list = self.api("GET", &self.project(&query), None)?;
        // The list leaves out the pipeline: the merge request itself has it.
        let candidates: Vec<_> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["source_project_id"].is_u64() && m["source_project_id"] == m["target_project_id"])
            .collect();
        let current = candidates.iter().find(|m| m["state"] == "opened").or_else(|| candidates.first());
        match current.and_then(|m| m["iid"].as_u64()) {
            Some(iid) => self.review(iid).map(Some),
            None => Ok(None),
        }
    }

    fn review(&self, number: u64) -> Result<Review> {
        // Asks GitLab to work out again whether it can be merged when it doesn't know (`unchecked`), as its page
        // does: a merge request read only through the API otherwise can wait for someone to open it. A known
        // answer is not checked again.
        let path = format!("{}?with_merge_status_recheck=true", self.mr(number, ""));
        Ok(parse_review(&self.api("GET", &path, None)?))
    }

    fn create(&self, head: &str, draft: &PullRequestDraft) -> Result<(u64, String)> {
        let title = if draft.title.trim().is_empty() { head } else { draft.title.trim() };
        let title = if draft.draft { format!("{DRAFT}{title}") } else { title.to_string() };
        let body = json!({
            "source_branch": head,
            "target_branch": draft.base.trim(),
            "title": title,
            "description": draft.body.trim(),
        });
        let created = self.api("POST", &self.project("merge_requests"), Some(&body))?;
        let url = created["web_url"].as_str().unwrap_or_default().to_string();
        let iid =
            created["iid"].as_u64().filter(|n| *n > 0 && !url.is_empty()).ok_or(duolo_core::UserError::RefreshPr)?;
        Ok((iid, url))
    }

    fn body(&self, number: u64) -> Result<String> {
        let mr = self.api("GET", &self.mr(number, ""), None)?;
        Ok(mr["description"].as_str().unwrap_or_default().to_string())
    }

    fn edit(&self, number: u64, edit: &ReviewEdit) -> Result<()> {
        let mut body = serde_json::Map::new();
        if let Some(title) = &edit.title {
            body.insert("title".into(), json!(title.trim()));
        }
        if let Some(text) = &edit.body {
            body.insert("description".into(), json!(text.trim()));
        }
        if !edit.reviewers.is_empty() {
            // The list replaces the merge request's reviewers: the ones it has stay, after the new ones, since GitLab
            // Free keeps only the first.
            let mut ids = self.user_ids(&edit.reviewers)?;
            let mr = self.api("GET", &self.mr(number, ""), None)?;
            let had = mr["reviewers"].as_array().into_iter().flatten().filter_map(|r| r["id"].as_u64());
            for id in had {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            body.insert("reviewer_ids".into(), json!(ids));
        }
        if let Some(base) = &edit.base {
            body.insert("target_branch".into(), json!(base.trim()));
        }
        if body.is_empty() {
            return Ok(());
        }
        self.api("PUT", &self.mr(number, ""), Some(&Value::Object(body)))?;
        Ok(())
    }

    fn checks(&self, review: &Review) -> Result<Vec<Check>> {
        let Some(pipeline) = self.latest_pipeline(review)? else { return Ok(Vec::new()) };
        let jobs = self.api("GET", &self.project(&format!("pipelines/{pipeline}/jobs?per_page=100")), None)?;
        Ok(jobs.as_array().map(|l| l.iter().map(|j| parse_job(j, pipeline)).collect()).unwrap_or_default())
    }

    fn check_log(&self, check: &Check, lines: usize) -> Result<String> {
        if check.job.is_empty() {
            return Ok(String::new());
        }
        match self.glab.api(&self.repo.host, "GET", &self.project(&format!("jobs/{}/trace", check.job)), None) {
            Ok(log) => Ok(super::log_tail(&log, lines)),
            // A job cancelled before it started has no log.
            Err(err) if http_status(&err) == Some(404) => Ok(String::new()),
            Err(err) => Err(err),
        }
    }

    fn retry_job(&self, _review: &Review, check: &Check) -> Result<()> {
        self.api("POST", &self.project(&format!("jobs/{}/retry", check.job)), None)?;
        Ok(())
    }

    fn cancel_auto_merge(&self, review: &Review) -> Result<()> {
        self.api("POST", &self.mr(review.number, "cancel_merge_when_pipeline_succeeds"), None)?;
        Ok(())
    }

    fn remove_reviewer(&self, review: &Review, name: &str) -> Result<()> {
        let path = self.mr(review.number, "");
        let mr = self.api("GET", &path, None)?;
        let ids: Vec<_> = mr["reviewers"]
            .as_array()
            .ok_or(duolo_core::UserError::RefreshPr)?
            .iter()
            .filter(|u| u["username"] != name)
            .filter_map(|u| u["id"].as_u64())
            .collect();
        self.api("PUT", &path, Some(&json!({"reviewer_ids":ids})))?;
        Ok(())
    }

    fn rerun_failed(&self, _review: &Review, failed: &[Check]) -> Result<()> {
        let mut pipelines: Vec<&str> = failed.iter().map(|c| c.run.as_str()).filter(|r| !r.is_empty()).collect();
        pipelines.sort();
        pipelines.dedup();
        for pipeline in pipelines {
            self.api("POST", &self.project(&format!("pipelines/{pipeline}/retry")), None)?;
        }
        Ok(())
    }

    fn threads(&self, review: &Review) -> Result<Vec<Thread>> {
        let mut all = Vec::new();
        for page in 1..=DISCUSSION_PAGES {
            let list =
                self.api("GET", &self.mr(review.number, &format!("discussions?per_page=100&page={page}")), None)?;
            let items = list.as_array().cloned().unwrap_or_default();
            let full = items.len() == 100;
            all.extend(items.iter().filter_map(|d| parse_discussion(d, &review.head)));
            if !full {
                break;
            }
        }
        Ok(all)
    }

    fn reply(&self, review: &Review, thread: &str, body: &str) -> Result<()> {
        let path = self.mr(review.number, &format!("discussions/{}/notes", encode_segment(thread)));
        self.api("POST", &path, Some(&json!({ "body": body.trim() })))?;
        Ok(())
    }

    fn resolve(&self, review: &Review, thread: &str) -> Result<()> {
        let path = self.mr(review.number, &format!("discussions/{}", encode_segment(thread)));
        self.api("PUT", &path, Some(&json!({ "resolved": true })))?;
        Ok(())
    }

    fn comment(&self, review: &Review, body: &str) -> Result<()> {
        self.api("POST", &self.mr(review.number, "notes"), Some(&json!({ "body": body.trim() })))?;
        Ok(())
    }

    fn line_comment(&self, review: &Review, at: &LineAt, body: &str) -> Result<()> {
        let mr = self.api("GET", &self.mr(review.number, ""), None)?;
        let refs = &mr["diff_refs"];
        if refs["head_sha"].as_str() != Some(&review.head) {
            return Err(duolo_core::UserError::RefreshPr.into());
        }
        let body = json!({ "body": body.trim(), "position": line_position(refs, at) });
        self.api("POST", &self.mr(review.number, "discussions"), Some(&body))?;
        Ok(())
    }

    fn merge(&self, review: &Review, how: MergeHow, auto: bool) -> Result<bool> {
        // Only what was looked at is merged: a push since then makes GitLab refuse (409).
        let mut body = json!({ "sha": review.head, "squash": how == MergeHow::Squash });
        if auto {
            // `auto_merge` since 17.11; older versions know only the other name. Each ignores the one it lacks.
            body["auto_merge"] = json!(true);
            body["merge_when_pipeline_succeeds"] = json!(true);
        }
        // 405: not mergeable now (GitLab still checking, a draft, a blocking rule); 406: a conflict.
        let merged = self.api("PUT", &self.mr(review.number, "merge"), Some(&body)).map_err(|err| {
            if matches!(http_status(&err), Some(405 | 406)) {
                duolo_core::UserError::ReviewNotMergeable.into()
            } else {
                err
            }
        })?;
        Ok(merged["state"].as_str() == Some("merged"))
    }

    fn set_open(&self, review: &Review, open: bool) -> Result<()> {
        let event = if open { "reopen" } else { "close" };
        self.api("PUT", &self.mr(review.number, ""), Some(&json!({ "state_event": event })))?;
        Ok(())
    }

    fn set_draft(&self, review: &Review, draft: bool) -> Result<()> {
        let bare = undraft(&review.title);
        let title = if draft { format!("{DRAFT}{bare}") } else { bare.to_string() };
        self.api("PUT", &self.mr(review.number, ""), Some(&json!({ "title": title })))?;
        Ok(())
    }

    fn files(&self, review: &Review) -> Result<RemoteFiles> {
        let pages = MAX_REMOTE_FILES / 100;
        let mut raw = Vec::new();
        let mut more = false;
        for page in 1..=pages {
            match self.api("GET", &self.mr(review.number, &format!("diffs?per_page=100&page={page}")), None) {
                Ok(list) => {
                    let items = list.as_array().cloned().unwrap_or_default();
                    let full = items.len() == 100;
                    raw.extend(items);
                    if !full {
                        break;
                    }
                    more = page == pages;
                }
                // Before 15.7 there is only `changes`, with every file in one answer.
                Err(err) if page == 1 && http_status(&err) == Some(404) => {
                    let mr = self.api("GET", &self.mr(review.number, "changes"), None)?;
                    raw = mr["changes"].as_array().cloned().unwrap_or_default();
                    more = mr["overflow"].as_bool().unwrap_or(false) || raw.len() > MAX_REMOTE_FILES;
                    raw.truncate(MAX_REMOTE_FILES);
                    break;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(RemoteFiles { files: raw.iter().filter_map(parse_file).collect(), more })
    }

    fn set_viewed(&self, _review: &Review, _path: &str, _viewed: bool) -> Result<()> {
        // GitLab has no API for it: its "viewed" marks live in the browser.
        Err(duolo_core::UserError::RefreshPr.into())
    }

    fn activity(&self, review: &Review) -> Result<u64> {
        Ok(review.notes)
    }

    fn people(&self, _review: &Review) -> Result<Vec<Person>> {
        // `members/all` includes those who have access through a parent group.
        let list = self.api("GET", &self.project("members/all?per_page=100"), None)?;
        Ok(parse_people(&list))
    }
}

/// One file of `merge_requests/:iid/diffs` (or of `changes` before 15.7: the same fields).
fn parse_file(v: &Value) -> Option<RemoteFile> {
    let new_path = v["new_path"].as_str().unwrap_or_default();
    let old_path = v["old_path"].as_str().unwrap_or(new_path);
    let flag = |k: &str| v[k].as_bool().unwrap_or(false);
    let kind = if flag("new_file") {
        ChangeKind::Added
    } else if flag("deleted_file") {
        ChangeKind::Deleted
    } else if flag("renamed_file") {
        ChangeKind::Renamed
    } else {
        ChangeKind::Modified
    };
    let path = if kind == ChangeKind::Deleted { old_path } else { new_path };
    if path.is_empty() {
        return None;
    }
    let patch = v["diff"].as_str().unwrap_or_default();
    let mut diff = crate::parse_patch(patch);
    // A file too large for the page comes without its patch.
    diff.too_large = flag("too_large") || (patch.is_empty() && flag("collapsed"));
    let count = |k: LineKind| diff.hunks.iter().flat_map(|h| &h.lines).filter(|l| l.kind == k).count() as u32;
    let change = FileChange {
        path: path.to_string(),
        old_path: (kind == ChangeKind::Renamed).then(|| old_path.to_string()),
        kind,
        insertions: count(LineKind::Added),
        deletions: count(LineKind::Deleted),
        binary: diff.binary,
    };
    Some(RemoteFile { change, diff, viewed: None })
}

fn parse_people(list: &Value) -> Vec<Person> {
    list.as_array()
        .into_iter()
        .flatten()
        // Blocked and deactivated accounts can't review.
        .filter(|u| u["state"].as_str().is_none_or(|s| s == "active"))
        .filter_map(|u| {
            let login = u["username"].as_str()?.to_string();
            Some(Person { login, name: u["name"].as_str().unwrap_or_default().to_string() })
        })
        .collect()
}

/// A title without the prefixes GitLab reads as "draft".
fn undraft(title: &str) -> &str {
    let mut title = title.trim_start();
    loop {
        let lower = title.to_ascii_lowercase();
        let cut = ["draft:", "[draft]", "(draft)", "wip:", "[wip]"].iter().find(|p| lower.starts_with(*p));
        match cut {
            Some(prefix) => title = title[prefix.len()..].trim_start(),
            None => return title,
        }
    }
}

fn parse_review(mr: &Value) -> Review {
    let text = |k: &str| mr[k].as_str().unwrap_or_default().to_string();
    let state = match text("state").as_str() {
        "merged" => ReviewState::Merged,
        "closed" | "locked" => ReviewState::Closed,
        _ => ReviewState::Open,
    };
    let pipeline =
        mr["head_pipeline"]["status"].as_str().or_else(|| mr["pipeline"]["status"].as_str()).unwrap_or_default();
    let detailed = text("detailed_merge_status");
    let mergeable = if mr["has_conflicts"].as_bool() == Some(true) {
        Mergeable::Conflicts
    } else if !detailed.is_empty() {
        match detailed.as_str() {
            "mergeable" => Mergeable::Yes,
            "conflict" | "broken_status" => Mergeable::Conflicts,
            "checking" | "unchecked" | "preparing" | "approvals_syncing" => Mergeable::Unknown,
            _ => Mergeable::Blocked,
        }
    } else {
        // Versions before 15.6 have only `merge_status`.
        match text("merge_status").as_str() {
            "can_be_merged" => Mergeable::Yes,
            "cannot_be_merged" => Mergeable::Conflicts,
            _ => Mergeable::Unknown,
        }
    };
    Review {
        forge: Forge::GitLab,
        number: mr["iid"].as_u64().unwrap_or_default(),
        url: text("web_url"),
        title: text("title"),
        state,
        // `work_in_progress` before 14.0.
        draft: mr["draft"].as_bool().or_else(|| mr["work_in_progress"].as_bool()).unwrap_or(false),
        checks: pipeline_state(pipeline, false),
        head: text("sha"),
        branch: text("source_branch"),
        base: text("target_branch"),
        mergeable,
        auto_merge: mr["merge_when_pipeline_succeeds"].as_bool().unwrap_or(false),
        notes: mr["user_notes_count"].as_u64().unwrap_or_default(),
        reviewers: mr["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["username"].as_str().map(String::from))
            .collect(),
    }
}

/// A pipeline's or job's status. A job allowed to fail doesn't fail the merge request.
fn pipeline_state(status: &str, allowed_to_fail: bool) -> Checks {
    match status {
        "failed" if allowed_to_fail => Checks::Neutral,
        "failed" => Checks::Failure,
        "success" => Checks::Success,
        "running"
        | "pending"
        | "created"
        | "preparing"
        | "waiting_for_resource"
        | "scheduled"
        | "waiting_for_callback" => Checks::Pending,
        // canceled, skipped, manual, or no pipeline at all.
        _ => Checks::Neutral,
    }
}

fn parse_job(job: &Value, pipeline: u64) -> Check {
    let text = |k: &str| job[k].as_str().unwrap_or_default().to_string();
    let allowed = job["allow_failure"].as_bool().unwrap_or(false);
    Check {
        name: text("name"),
        group: text("stage"),
        state: pipeline_state(&text("status"), allowed),
        url: text("web_url"),
        job: job["id"].as_u64().map(|id| id.to_string()).unwrap_or_default(),
        run: pipeline.to_string(),
    }
}

/// A discussion with words in it (system notes, such as "added 1 commit", are left out). A note on a line has a
/// position; one made before the latest push is outdated.
fn parse_discussion(d: &Value, head: &str) -> Option<Thread> {
    let notes: Vec<&Value> =
        d["notes"].as_array()?.iter().filter(|n| !n["system"].as_bool().unwrap_or(false)).collect();
    let first = notes.first()?;
    let position = &first["position"];
    let resolvable = notes.iter().any(|n| n["resolvable"].as_bool().unwrap_or(false));
    let resolved = resolvable
        && notes
            .iter()
            .filter(|n| n["resolvable"].as_bool().unwrap_or(false))
            .all(|n| n["resolved"].as_bool().unwrap_or(false));
    let path = position["new_path"].as_str().or_else(|| position["old_path"].as_str()).map(String::from);
    let line = position["new_line"].as_u64().or_else(|| position["old_line"].as_u64()).map(|n| n as u32);
    let at = position["head_sha"].as_str().unwrap_or_default();
    Some(Thread {
        id: d["id"].as_str()?.to_string(),
        path,
        line,
        resolved,
        resolvable,
        outdated: !at.is_empty() && !head.is_empty() && at != head,
        notes: notes
            .iter()
            .map(|n| Note {
                author: n["author"]["username"].as_str().unwrap_or_default().to_string(),
                body: n["body"].as_str().unwrap_or_default().to_string(),
            })
            .collect(),
    })
}

/// Where a line comment goes: an added line by its new number only, an unchanged one by both (GitLab refuses it
/// otherwise), each path as the diff has it.
fn line_position(refs: &Value, at: &LineAt) -> Value {
    let mut position = json!({
        "position_type": "text",
        "base_sha": refs["base_sha"],
        "start_sha": refs["start_sha"],
        "head_sha": refs["head_sha"],
        "old_path": at.old_path,
        "new_path": at.path,
        "new_line": at.line,
    });
    if let Some(old) = at.old_line {
        position["old_line"] = json!(old);
    }
    position
}

/// The projects the signed-in user is a member of on `host`, most recently active first.
pub(super) fn account_repos(glab: &Glab, host: &str) -> Result<Vec<AccountRepo>> {
    let out =
        glab.api(host, "GET", "projects?membership=true&order_by=last_activity_at&sort=desc&per_page=100", None)?;
    Ok(parse_account_repos(&out, host))
}

fn parse_account_repos(json: &str, host: &str) -> Vec<AccountRepo> {
    serde_json::from_str::<Vec<Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            let text = |key: &str| p[key].as_str().unwrap_or_default().to_string();
            let repo = AccountRepo {
                name: text("path_with_namespace"),
                url: text("http_url_to_repo"),
                description: text("description"),
                private: text("visibility") != "public",
                forge: Forge::GitLab,
                host: host.to_string(),
            };
            (!repo.name.is_empty() && !repo.url.is_empty()).then_some(repo)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_request_as_gitlab_has_it() {
        let mr: Value = serde_json::from_str(
            r#"{"iid":1,"web_url":"http://localhost:8929/duolo-test/shop/-/merge_requests/1","title":"Draft: Demo",
                "state":"opened","draft":true,"sha":"a038","source_branch":"fail-demo","target_branch":"main",
                "has_conflicts":false,"detailed_merge_status":"ci_must_pass","head_pipeline":{"id":1,"status":"failed"}}"#,
        )
        .unwrap();
        let review = parse_review(&mr);
        assert_eq!(
            (review.number, review.state, review.draft, review.checks),
            (1, ReviewState::Open, true, Checks::Failure)
        );
        assert_eq!(
            (review.branch.as_str(), review.base.as_str(), review.mergeable),
            ("fail-demo", "main", Mergeable::Blocked)
        );
        let old: Value = serde_json::from_str(
            r#"{"iid":2,"state":"merged","work_in_progress":false,"merge_status":"can_be_merged","head_pipeline":null}"#,
        )
        .unwrap();
        let review = parse_review(&old);
        assert_eq!(
            (review.state, review.checks, review.mergeable),
            (ReviewState::Merged, Checks::Neutral, Mergeable::Yes)
        );
        let conflicted: Value =
            serde_json::from_str(r#"{"has_conflicts":true,"detailed_merge_status":"mergeable"}"#).unwrap();
        assert_eq!(parse_review(&conflicted).mergeable, Mergeable::Conflicts);
    }

    #[test]
    fn jobs_allowed_to_fail_do_not_fail() {
        let job: Value = serde_json::from_str(
            r#"{"id":5,"name":"lint","stage":"test","status":"failed","allow_failure":true,"web_url":"http://h/-/jobs/5"}"#,
        )
        .unwrap();
        let check = parse_job(&job, 9);
        assert_eq!(
            (check.state, check.job.as_str(), check.run.as_str(), check.group.as_str()),
            (Checks::Neutral, "5", "9", "test")
        );
        assert_eq!(pipeline_state("running", false), Checks::Pending);
        assert_eq!(pipeline_state("manual", false), Checks::Neutral);
    }

    #[test]
    fn discussions_without_system_notes() {
        let d: Value = serde_json::from_str(
            r#"{"id":"4a01","notes":[
                {"body":"Off by one","system":false,"resolvable":true,"resolved":false,"author":{"username":"ann"},
                 "position":{"new_path":"src/a.rs","new_line":12,"old_path":"src/a.rs","old_line":null,"head_sha":"old"}},
                {"body":"Fixed","system":false,"resolvable":true,"resolved":false,"author":{"username":"bo"}}]}"#,
        )
        .unwrap();
        let t = parse_discussion(&d, "new").unwrap();
        assert_eq!(
            (t.id.as_str(), t.path.as_deref(), t.line, t.resolvable, t.resolved),
            ("4a01", Some("src/a.rs"), Some(12), true, false)
        );
        assert!(t.outdated);
        assert_eq!(t.notes.iter().map(|n| n.author.as_str()).collect::<Vec<_>>(), ["ann", "bo"]);
        let system: Value =
            serde_json::from_str(r#"{"id":"x","notes":[{"body":"added 1 commit","system":true}]}"#).unwrap();
        assert_eq!(parse_discussion(&system, "h"), None);
        let general: Value = serde_json::from_str(
            r#"{"id":"y","individual_note":true,"notes":[{"body":"Thanks","system":false,"resolvable":false,"author":{"username":"c"}}]}"#,
        )
        .unwrap();
        let t = parse_discussion(&general, "h").unwrap();
        assert_eq!((t.resolvable, t.resolved, t.path), (false, false, None));
    }

    #[test]
    fn line_comments_place_unchanged_lines_by_both_numbers() {
        let refs = json!({ "base_sha": "b", "start_sha": "s", "head_sha": "h" });
        let added = LineAt { path: "a.txt".into(), old_path: "a.txt".into(), line: 3, old_line: None };
        let p = line_position(&refs, &added);
        assert_eq!((p["new_line"].as_u64(), p.get("old_line")), (Some(3), None));
        assert_eq!(p["head_sha"], "h");
        let kept = LineAt { path: "new/b.txt".into(), old_path: "old/b.txt".into(), line: 4, old_line: Some(6) };
        let p = line_position(&refs, &kept);
        assert_eq!((p["new_line"].as_u64(), p["old_line"].as_u64()), (Some(4), Some(6)));
        assert_eq!((p["old_path"].as_str(), p["new_path"].as_str()), (Some("old/b.txt"), Some("new/b.txt")));
    }

    #[test]
    fn files_from_diffs_and_old_changes() {
        let list: Value = serde_json::from_str(
            r#"[{"diff":"@@ -0,0 +1,2 @@\n+a\n+b\n","new_path":"ci.yml","old_path":"ci.yml","new_file":true,
                 "renamed_file":false,"deleted_file":false,"too_large":false,"collapsed":false},
                {"diff":"@@ -1,2 +1,2 @@\n-x\n+y\n z\n","new_path":"src/b.rs","old_path":"src/a.rs",
                 "new_file":false,"renamed_file":true,"deleted_file":false},
                {"diff":"","new_path":"gone.txt","old_path":"gone.txt","deleted_file":true,"too_large":true},
                {"diff":"Binary files a/logo.png and b/logo.png differ\n","new_path":"logo.png","old_path":"logo.png"}]"#,
        )
        .unwrap();
        let files: Vec<_> = list.as_array().unwrap().iter().filter_map(parse_file).collect();
        let summary: Vec<_> = files
            .iter()
            .map(|f| (f.change.path.as_str(), f.change.kind, f.change.insertions, f.change.deletions, f.viewed))
            .collect();
        assert_eq!(
            summary,
            [
                ("ci.yml", ChangeKind::Added, 2, 0, None),
                ("src/b.rs", ChangeKind::Renamed, 1, 1, None),
                ("gone.txt", ChangeKind::Deleted, 0, 0, None),
                ("logo.png", ChangeKind::Modified, 0, 0, None),
            ]
        );
        assert_eq!(files[1].change.old_path.as_deref(), Some("src/a.rs"));
        assert_eq!(files[1].diff.hunks[0].lines[2].new, Some(2));
        assert!(files[2].diff.too_large && !files[2].change.binary);
        assert!(files[3].change.binary);
    }

    #[test]
    fn active_members_can_review() {
        let list: Value = serde_json::from_str(
            r#"[{"username":"ann","name":"Ann","state":"active"},{"username":"old","state":"blocked"},{"name":"x"}]"#,
        )
        .unwrap();
        assert_eq!(parse_people(&list), [Person { login: "ann".into(), name: "Ann".into() }]);
    }

    #[test]
    fn draft_prefixes() {
        assert_eq!(undraft("Draft: Add x"), "Add x");
        assert_eq!(undraft("[Draft] WIP: Add x"), "Add x");
        assert_eq!(undraft("Add draft mode"), "Add draft mode");
    }

    #[test]
    fn member_projects() {
        let json = r#"[{"path_with_namespace":"team/api/shop","http_url_to_repo":"https://git.corp/team/api/shop.git",
                        "description":null,"visibility":"internal"},{"path_with_namespace":""}]"#;
        let repos = parse_account_repos(json, "git.corp");
        assert_eq!(repos.len(), 1);
        assert_eq!(
            (repos[0].name.as_str(), repos[0].private, repos[0].host.as_str()),
            ("team/api/shop", true, "git.corp")
        );
    }
}
