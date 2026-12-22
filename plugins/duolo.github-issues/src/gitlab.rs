//! The project-local iid, not GitLab's global issue id, is what users see in links and closing keywords.
use super::{strip_comments, Issue, IssueComment, IssueSummary, Refusal, GH_TIMEOUT, RECENT_COMMENTS};
use anyhow::Result;
use duolo_core::forge::{resolve, ForgeRepo};
use duolo_core::gitlab::{encode_segment, http_status, GitLabRepo, Glab};
use serde_json::Value;
use std::path::Path;

pub(super) fn link(dir: &Path, input: &str) -> Option<(GitLabRepo, u64)> {
    let path = input.trim().split(['?', '#']).next()?;
    let (url, n) = path.split_once("/-/issues/").or_else(|| path.split_once("/-/work_items/"))?;
    let number = n.trim_end_matches('/').parse::<u64>().ok().filter(|n| *n > 0)?;
    let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
    let ForgeRepo::GitLab(project) = resolve(dir, &url)? else {
        return None;
    };
    Some((project, number))
}

fn summary(v: &Value) -> Option<IssueSummary> {
    Some(IssueSummary {
        number: v["iid"].as_u64()?,
        title: v["title"].as_str()?.into(),
        url: v["web_url"].as_str()?.into(),
        author: v["author"]["username"].as_str().unwrap_or_default().into(),
        labels: v["labels"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect(),
        updated_at: v["updated_at"].as_str().unwrap_or_default().into(),
    })
}

pub(super) fn list(project: &GitLabRepo, search: &str, mine: bool) -> Result<Vec<IssueSummary>> {
    let mut query = format!("projects/{}/issues?state=opened&order_by=updated_at&per_page=50", project.id());
    if mine {
        query.push_str("&scope=assigned_to_me");
    }
    if !search.trim().is_empty() {
        query.push_str(&format!("&search={}", encode_segment(search.trim())));
    }
    let raw = Glab::find()?.within(GH_TIMEOUT).api(&project.host, "GET", &query, None)?;
    let issues = serde_json::from_str::<Vec<Value>>(&raw)?;
    Ok(issues.iter().filter_map(summary).collect())
}

pub(super) fn fetch(project: &GitLabRepo, number: u64) -> Result<Issue> {
    let glab = Glab::find()?.within(std::time::Duration::from_secs(9));
    let query = format!("projects/{}/issues/{number}", project.id());
    let missing = || Refusal::not_found(&format!("{}#{number}", project.path));
    let raw = glab.api(&project.host, "GET", &query, None).map_err(|e| {
        if http_status(&e) == Some(404) {
            missing().into()
        } else {
            e
        }
    })?;
    let issue: Value = serde_json::from_str(&raw)?;
    let s = summary(&issue).ok_or_else(missing)?;
    let notes = glab
        .api(&project.host, "GET", &format!("{query}/notes?sort=desc&per_page=50"), None)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .unwrap_or_default();
    let mut comments: Vec<_> = notes
        .iter()
        .filter(|n| n["system"] != true)
        .filter_map(|n| {
            Some(IssueComment {
                author: n["author"]["username"].as_str().unwrap_or_default().into(),
                body: strip_comments(n["body"].as_str()?),
            })
        })
        .take(RECENT_COMMENTS)
        .collect();
    comments.reverse();
    Ok(Issue {
        number: s.number,
        title: s.title,
        url: s.url,
        labels: s.labels,
        author: s.author,
        body: strip_comments(issue["description"].as_str().unwrap_or_default()),
        comments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_and_results_use_nested_paths_and_local_numbers() {
        let (repo, n) = link(Path::new("."), "https://gitlab.com/group/sub/project/-/issues/7#note_12").unwrap();
        assert_eq!((repo.id(), n), ("group%2Fsub%2Fproject".into(), 7));
        assert_eq!(
            link(Path::new("."), "https://gitlab.com/group/sub/project/-/work_items/7?show=all"),
            Some((repo, n))
        );
        let item = summary(&serde_json::json!({"id":101,"iid":7,"web_url":"url","title":"Bug","labels":["ui"],"author":{"username":"alice"}})).unwrap();
        assert_eq!(item.number, n);
        assert_eq!(item.labels, ["ui"]);
        assert_eq!(item.author, "alice");
    }
}
