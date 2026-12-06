//! GitHub Copilot CLI: `<data>/session-state/<session id>/events.jsonl`, next to a `workspace.yaml` whose `cwd:` line
//! is the folder the session works in. Each line is an event with `type`, `data` and a UTC `timestamp`:
//! `user.message` (`content` is what the user typed), `assistant.message` (`content` and `toolRequests`), and
//! `tool.execution_complete`, whose telemetry carries the context size.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::{modified, tool_target, user_text, Context, Entry, Format};

const FILE: &str = "events.jsonl";

#[derive(Debug)]
pub(super) struct Copilot;

impl Format for Copilot {
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf> {
        let sessions = std::fs::read_dir(data.join("session-state")).into_iter().flatten().flatten();
        sessions
            .map(|e| e.path())
            .filter(|dir| works_in(dir, worktree))
            .map(|dir| dir.join(FILE))
            .filter(|p| modified(p).is_some_and(|m| m >= since))
            .collect()
    }

    /// The session's folder name.
    fn session_id(&self, path: &Path) -> Option<String> {
        path.parent()?.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    fn find(&self, data: &Path, worktree: &Path, id: &str) -> Option<PathBuf> {
        let dir = data.join("session-state").join(id);
        let path = dir.join(FILE);
        (path.is_file() && works_in(&dir, worktree)).then_some(path)
    }

    fn parse(&self, v: &Value) -> Vec<Entry> {
        let data = &v["data"];
        match v["type"].as_str() {
            Some("user.message") => data["content"].as_str().and_then(user_text).into_iter().collect(),
            Some("assistant.message") => {
                let said = data["content"].as_str().map(str::trim).filter(|t| !t.is_empty());
                let tools = data["toolRequests"].as_array().into_iter().flatten().map(|call| Entry::Tool {
                    tool: call["name"].as_str().unwrap_or("tool").into(),
                    target: tool_target(&call["arguments"]),
                });
                said.map(|t| Entry::Agent(t.into())).into_iter().chain(tools).collect()
            }
            _ => Vec::new(),
        }
    }

    fn context(&self, v: &Value) -> Option<Context> {
        if v["type"] != "tool.execution_complete" {
            return None;
        }
        let metrics = &v["data"]["toolTelemetry"]["metrics"];
        let tokens = metrics["context_current_tokens"].as_f64().filter(|&t| t > 0.0)? as u64;
        Some(Context { tokens, window: metrics["context_token_limit"].as_f64().map(|w| w as u64) })
    }
}

/// The session's `workspace.yaml` names `worktree` as its folder.
fn works_in(session: &Path, worktree: &Path) -> bool {
    let wanted = worktree.display().to_string();
    let yaml = std::fs::read_to_string(session.join("workspace.yaml")).unwrap_or_default();
    yaml.lines().any(|line| line.strip_prefix("cwd:").is_some_and(|cwd| unquote(cwd.trim()) == wanted))
}

fn unquote(value: &str) -> &str {
    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_messages_tools_and_context() {
        let user = json!({"type": "user.message", "data": {"content": "Create hello.txt",
            "transformedContent": "<current_datetime>…</current_datetime>\n\nCreate hello.txt"}});
        assert_eq!(Copilot.parse(&user), [Entry::User("Create hello.txt".into())]);
        let call = json!({"type": "assistant.message", "data": {"content": "", "toolRequests": [
            {"name": "bash", "arguments": {"command": "printf 'hi' > hello.txt && ls", "description": "Create it"}}
        ]}});
        assert_eq!(
            Copilot.parse(&call),
            [Entry::Tool { tool: "bash".into(), target: "printf 'hi' > hello.txt && ls".into() }]
        );
        let reply = json!({"type": "assistant.message", "data": {"content": "Done.", "toolRequests": []}});
        assert_eq!(Copilot.parse(&reply), [Entry::Agent("Done.".into())]);
        let done = json!({"type": "tool.execution_complete", "data": {"toolTelemetry": {"metrics":
            {"context_token_limit": 922000.0, "context_current_tokens": 21321.0}}}});
        assert_eq!(Copilot.context(&done), Some(Context { tokens: 21321, window: Some(922000) }));
    }

    #[test]
    fn finds_only_sessions_of_the_worktree() {
        let data = tempfile::tempdir().unwrap();
        let session = data.path().join("session-state/1623604c-ec93-4eec-8b66-f0e10633bc08");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(session.join("workspace.yaml"), "id: 1623604c\ncwd: /work/demo\nclient_name: cli\n").unwrap();
        std::fs::write(session.join(FILE), "{}\n").unwrap();
        let id = "1623604c-ec93-4eec-8b66-f0e10633bc08";
        let found = Copilot.find(data.path(), Path::new("/work/demo"), id).unwrap();
        assert_eq!(Copilot.session_id(&found).as_deref(), Some(id));
        assert!(Copilot.find(data.path(), Path::new("/work/other"), id).is_none());
        assert_eq!(Copilot.locate(data.path(), Path::new("/work/demo"), SystemTime::UNIX_EPOCH), [found]);
    }
}
