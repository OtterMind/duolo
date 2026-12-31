//! Codex：`<数据目录>/sessions/<年>/<月>/<日>/rollout-*.jsonl`，第一行记着工作目录；
//! 后台审阅用的 `codex exec` 也会写，它的 `source` 是 `exec`，跳过。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use duolo_core::tokens::Tokens;
use duolo_core::{Finding, Severity};
use serde_json::Value;

use super::{
    first_lines, recent_sessions, said, short, sorted_dirs, tool_target, user_text, Context, Entry, Format, InUse,
    StreamLine, Usage, UsageState,
};

#[derive(Debug)]
pub(super) struct Codex;

impl Format for Codex {
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf> {
        // 最近几天的目录就够了：会话是 Agent 这次启动后才建的。
        let mut days = Vec::new();
        for year in sorted_dirs(&data.join("sessions")).into_iter().rev().take(2) {
            for month in sorted_dirs(&year).into_iter().rev().take(2) {
                days.extend(sorted_dirs(&month).into_iter().rev().take(3));
            }
        }
        let sessions = days.iter().flat_map(|day| recent_sessions(day, since));
        sessions.filter(|p| matches(p, worktree)).collect()
    }

    fn history_files(&self, data: &Path, worktree: &Path, wanted: Option<&str>) -> Vec<PathBuf> {
        let candidates = match wanted {
            Some(id) => self.find(data, worktree, id).into_iter().collect(),
            None => all_sessions(data),
        };
        let here =
            |path: &PathBuf| interactive_cwd(path).is_some_and(|dir| duolo_core::paths::same_folder(&dir, worktree));
        candidates.into_iter().filter(here).collect()
    }

    fn history_files_all(&self, data: &Path) -> Option<Vec<(PathBuf, PathBuf)>> {
        let files = all_sessions(data).into_iter();
        Some(
            files
                .filter_map(|path| {
                    Some((super::memo("codex-cwd", &path, Path::new(""), || interactive_cwd(&path))?, path))
                })
                .collect(),
        )
    }

    /// Reads every session's first line once, whatever the number of folders.
    fn history_files_many(&self, data: &Path, folders: &[&Path]) -> Vec<(usize, PathBuf)> {
        all_sessions(data)
            .into_iter()
            .filter_map(|path| {
                let dir = interactive_cwd(&path)?;
                let index = folders.iter().position(|folder| duolo_core::paths::same_folder(&dir, folder))?;
                Some((index, path))
            })
            .collect()
    }

    fn history_titles(&self, data: &Path) -> std::collections::HashMap<String, String> {
        use std::io::BufRead;
        let mut titles = std::collections::HashMap::new();
        if let Ok(file) = std::fs::File::open(data.join("session_index.jsonl")) {
            for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
                let Ok(row) = serde_json::from_str::<Value>(&line) else { continue };
                if let (Some(id), Some(title)) = (row["id"].as_str(), row["thread_name"].as_str()) {
                    titles.insert(id.to_owned(), short(title));
                }
            }
        }
        titles
    }

    /// Codex compresses the records it hasn't touched for a week, and moves archived ones to a folder of their own.
    fn keeps(&self, data: &Path, _worktree: &Path, id: &str) -> bool {
        let names = [format!("-{id}.jsonl"), format!("-{id}.jsonl.zst")];
        let holds = |dir: &Path| {
            let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
            files.map(|e| e.file_name()).any(|n| names.iter().any(|end| n.to_string_lossy().ends_with(end)))
        };
        let days = sorted_dirs(&data.join("sessions")).into_iter().rev();
        let mut days = days.flat_map(|year| sorted_dirs(&year)).flat_map(|month| sorted_dirs(&month));
        holds(&data.join("archived_sessions")) || days.any(|day| holds(&day))
    }

    /// 恢复的会话可能是很多天以前建的：文件名以编号结尾。
    fn find(&self, data: &Path, _worktree: &Path, id: &str) -> Option<PathBuf> {
        let suffix = format!("-{id}.jsonl");
        for year in sorted_dirs(&data.join("sessions")).into_iter().rev() {
            for month in sorted_dirs(&year).into_iter().rev() {
                for day in sorted_dirs(&month).into_iter().rev() {
                    let found = std::fs::read_dir(&day)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|e| e.path())
                        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)));
                    if found.is_some() {
                        return found;
                    }
                }
            }
        }
        None
    }

    /// 第一行的 `payload.id`。
    fn session_id(&self, path: &Path) -> Option<String> {
        let first: Value = serde_json::from_str(&first_lines(path).next()?).ok()?;
        first["payload"]["id"].as_str().map(str::to_string)
    }

    fn native_review_instructions(&self) -> Option<&'static str> {
        Some(
            "Keep the native review JSON schema. Put the requested verdict marker and summary at the start of \
              overall_explanation. Put each issue in findings with its [P0], [P1] or [P2] title, body and location. \
              Do not duplicate the list in overall_explanation.",
        )
    }

    /// The command renders the review schema into one agent_message, dropping numeric priority and
    /// overall_correctness. Preserve that message and extract only comments with a source range.
    fn native_findings(&self, output: &str) -> Vec<Finding> {
        let mut findings = Vec::new();
        let mut lines = output.lines().peekable();
        while let Some(line) = lines.next() {
            let Some((title, location)) = line.strip_prefix("- ").and_then(|l| l.rsplit_once(" — ")) else {
                continue;
            };
            let Some((path, range)) = location.rsplit_once(':') else { continue };
            let (start, end) = range.split_once('-').unwrap_or((range, range));
            if path.is_empty() || start.parse::<u32>().is_err() || end.parse::<u32>().is_err() {
                continue;
            }
            let (severity, title) = match title.split_once(']') {
                Some(("[P0", text)) => (Severity::Critical, text),
                Some(("[P1", text)) => (Severity::Suggestion, text),
                Some(("[P2" | "[P3", text)) => (Severity::Style, text),
                _ => (Severity::Suggestion, title),
            };
            let mut text = title.trim().to_owned();
            while let Some(body) = lines.next_if(|l| l.starts_with("  ")) {
                text.push(' ');
                text.push_str(body.trim());
            }
            let location = if start == end { format!("{path}:{start}") } else { location.to_owned() };
            findings.push(Finding::new(findings.len() as u32 + 1, severity, Some(location), text));
        }
        findings
    }

    /// The JSON command reports complete messages, followed by a separate turn outcome.
    fn stream_line(&self, v: &Value) -> StreamLine {
        let mut line = StreamLine::default();
        let item = &v["item"];
        match v["type"].as_str() {
            Some("item.started") if item["type"] == "command_execution" => {
                line.entries.push(Entry::Tool {
                    tool: "exec".into(),
                    target: short(item["command"].as_str().unwrap_or_default()),
                });
            }
            Some("item.completed") if item["type"] == "agent_message" => {
                if let Some(text) = item["text"].as_str() {
                    line.progress_only = item["phase"] == "commentary";
                    line.entries.push(Entry::Agent(text.trim().to_owned()));
                }
            }
            Some("turn.completed") => line.confirm_last = true,
            // A connection error can be the last event. A retry's turn outcome supersedes it.
            Some("error") => {
                line.answer = v["message"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| Err(s.into()));
            }
            Some("turn.failed") => {
                line.answer = Some(Err(v["error"]["message"].as_str().unwrap_or_default().into()));
            }
            _ => {}
        }
        line
    }

    fn parse(&self, v: &Value) -> Vec<Entry> {
        if v["type"] != "response_item" {
            return Vec::new();
        }
        let p = &v["payload"];
        match p["type"].as_str() {
            Some("message") => {
                let text: String = p["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                match p["role"].as_str() {
                    Some("user") => user_text(&text).into_iter().collect(),
                    Some("assistant") if !text.trim().is_empty() => vec![Entry::Agent(text.trim().into())],
                    _ => Vec::new(),
                }
            }
            Some("function_call") => {
                let args: Value =
                    p["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or(Value::Null);
                vec![Entry::Tool { tool: p["name"].as_str().unwrap_or("tool").into(), target: tool_target(&args) }]
            }
            Some("custom_tool_call") => vec![Entry::Tool {
                tool: p["name"].as_str().unwrap_or("tool").into(),
                target: short(p["input"].as_str().unwrap_or_default()),
            }],
            Some("local_shell_call") => vec![Entry::Tool { tool: "shell".into(), target: tool_target(&p["action"]) }],
            _ => Vec::new(),
        }
    }

    /// `token_count` 事件：最近一次请求的用量（输入已经包括读缓存的部分）和模型的窗口。
    fn context(&self, v: &Value) -> Option<Context> {
        if v["type"] != "event_msg" || v["payload"]["type"] != "token_count" {
            return None;
        }
        let info = &v["payload"]["info"];
        let last = &info["last_token_usage"];
        let tokens = last["total_tokens"]
            .as_u64()
            .or_else(|| Some(last["input_tokens"].as_u64()? + last["output_tokens"].as_u64().unwrap_or(0)))?;
        Some(Context { tokens, window: info["model_context_window"].as_u64() })
    }

    /// Each turn's `turn_context`.
    fn in_use(&self, v: &Value) -> Option<InUse> {
        if v["type"] != "turn_context" {
            return None;
        }
        Some(InUse { model: said(&v["payload"]["model"])?, effort: said(&v["payload"]["effort"]) })
    }

    /// Archived sessions were moved (or copied) out of `sessions`.
    fn usage_roots(&self, data: &Path) -> Vec<PathBuf> {
        vec![data.join("sessions"), data.join("archived_sessions")]
    }

    fn usage_markers(&self) -> &'static [&'static str] {
        &["token_count", "turn_context", "session_meta"]
    }

    /// `token_count` events: `last_token_usage` is the request's (its input includes the part read from the cache),
    /// `total_token_usage` the session's so far; an event repeating the total (said again after a rate limit update)
    /// is no new request. The model is the last `turn_context`'s, the session the first `session_meta`'s.
    fn usage(&self, v: &Value, file: &mut UsageState) -> Option<Usage> {
        let p = &v["payload"];
        match v["type"].as_str() {
            Some("session_meta") => {
                if file.session.is_none() {
                    file.session = p["id"].as_str().map(str::to_string);
                }
                None
            }
            Some("turn_context") => {
                file.model = p["model"].as_str().filter(|m| !m.is_empty()).map(str::to_string).or(file.model.take());
                None
            }
            Some("event_msg") if p["type"] == "token_count" => {
                let info = &p["info"];
                let last = &info["last_token_usage"];
                let total = info["total_token_usage"]["total_tokens"].as_u64();
                if !last.is_object() || (total.is_some() && total == file.total) {
                    return None;
                }
                file.total = total.or(file.total);
                let n = |key: &str| last[key].as_u64().unwrap_or(0);
                let cached = n("cached_input_tokens").min(n("input_tokens"));
                let tokens = Tokens {
                    input: n("input_tokens") - cached,
                    cache_read: cached,
                    cache_write: 0,
                    output: n("output_tokens"),
                };
                let key = total.zip(file.session.as_ref()).map(|(total, session)| format!("{session}:{total}"));
                (!tokens.is_empty()).then(|| Usage { tokens, model: file.model.clone(), key })
            }
            _ => None,
        }
    }
}

/// 第一行说它在 `worktree` 里，而且不是后台运行的。
/// Every session file, oldest day first.
fn all_sessions(data: &Path) -> Vec<PathBuf> {
    sorted_dirs(&data.join("sessions"))
        .into_iter()
        .flat_map(|year| sorted_dirs(&year))
        .flat_map(|month| sorted_dirs(&month))
        .flat_map(|day| recent_sessions(&day, SystemTime::UNIX_EPOCH))
        .collect()
}

/// The folder a session the user started works in; None for background runs (`exec`), subagents and files whose
/// name doesn't end with the id they record.
fn interactive_cwd(path: &Path) -> Option<PathBuf> {
    let meta = serde_json::from_str::<Value>(&first_lines(path).next()?).ok()?;
    let p = &meta["payload"];
    let started = meta["type"] == "session_meta"
        && p["source"] != "exec"
        && p["source"] != "subagent"
        && p["source"].get("subagent").is_none()
        && p["id"]
            .as_str()
            .is_some_and(|id| path.file_stem().is_some_and(|stem| stem.to_string_lossy().ends_with(&format!("-{id}"))));
    started.then(|| p["cwd"].as_str().map(PathBuf::from)).flatten()
}

fn matches(path: &Path, worktree: &Path) -> bool {
    let Some(first) = first_lines(path).next() else { return false };
    let Ok(meta) = serde_json::from_str::<Value>(&first) else { return false };
    let payload = &meta["payload"];
    payload["cwd"].as_str().is_some_and(|cwd| Path::new(cwd) == worktree) && payload["source"].as_str() != Some("exec")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_review_extracts_comments_without_requiring_an_english_heading() {
        let output = "[ISSUES 1] A bug.\n\n- [P0] Check the total — /work/My Project/order.rs:4-4\n  It fails.\n  Fix it.\n\n- [P3] Rename — C:\\work\\order.rs:6-8\n  Unclear.";
        let issues = Codex.native_findings(output);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].location.as_deref(), Some("/work/My Project/order.rs:4"));
        assert_eq!(issues[0].text, "Check the total It fails. Fix it.");
        assert!(issues[0].blocking());
        assert_eq!(issues[1].id, 2);
        assert_eq!(issues[1].severity.priority(), "P2");
        assert_eq!(issues[1].location.as_deref(), Some("C:\\work\\order.rs:6-8"));
        assert!(Codex.native_findings("No issues.\n- Summary — test").is_empty());
    }

    #[test]
    fn context_comes_from_token_counts() {
        let line = serde_json::json!({"type": "event_msg", "payload": {"type": "token_count", "info": {
            "total_token_usage": {"input_tokens": 43906, "output_tokens": 210, "total_tokens": 44116},
            "last_token_usage": {"input_tokens": 23377, "cached_input_tokens": 20608, "output_tokens": 66, "total_tokens": 23443},
            "model_context_window": 258400
        }}});
        assert_eq!(Codex.context(&line), Some(Context { tokens: 23443, window: Some(258400) }));
        // 刚开始的会话还没有用量（`info` 是 null）。
        let empty = serde_json::json!({"type": "event_msg", "payload": {"type": "token_count", "info": null}});
        assert_eq!(Codex.context(&empty), None);
    }
}
