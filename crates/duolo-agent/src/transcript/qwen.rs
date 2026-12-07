//! Qwen Code: `<data>/projects/<worktree, non-alphanumerics as ->/chats/<session id>.jsonl`, the folder named the way
//! Claude Code names it. Each line has `type` (user, assistant, tool_result, system), `sessionId` and a UTC
//! `timestamp`; `message.parts` are Gemini-style parts: `text` (with `thought: true` for reasoning) and
//! `functionCall`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::{claude::dir_name, recent_sessions, tool_target, user_text, Context, Entry, Format};

#[derive(Debug)]
pub(super) struct Qwen;

impl Format for Qwen {
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf> {
        recent_sessions(&chats(data, worktree), since)
    }

    /// The file is named after the session.
    fn session_id(&self, path: &Path) -> Option<String> {
        path.file_stem().map(|s| s.to_string_lossy().into_owned())
    }

    fn find(&self, data: &Path, worktree: &Path, id: &str) -> Option<PathBuf> {
        let path = chats(data, worktree).join(format!("{id}.jsonl"));
        path.is_file().then_some(path)
    }

    fn parse(&self, v: &Value) -> Vec<Entry> {
        let parts = v["message"]["parts"].as_array().into_iter().flatten();
        match v["type"].as_str() {
            // Only what the user typed: context files and command output come in with another provenance.
            Some("user") if v["provenance"].as_str().is_none_or(|p| p == "real_user") => {
                parts.filter_map(|p| p["text"].as_str().and_then(user_text)).collect()
            }
            Some("assistant") => parts
                .filter(|p| p["thought"].as_bool() != Some(true))
                .filter_map(|p| match (&p["text"], &p["functionCall"]) {
                    (Value::String(text), _) => {
                        Some(text.trim()).filter(|t| !t.is_empty()).map(|t| Entry::Agent(t.into()))
                    }
                    (_, call) if call.is_object() => Some(Entry::Tool {
                        tool: call["name"].as_str().unwrap_or("tool").into(),
                        target: tool_target(&call["args"]),
                    }),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn context(&self, v: &Value) -> Option<Context> {
        if v["type"] != "assistant" {
            return None;
        }
        let tokens = v["usageMetadata"]["totalTokenCount"].as_u64().filter(|&t| t > 0)?;
        Some(Context { tokens, window: v["contextWindowSize"].as_u64() })
    }
}

fn chats(data: &Path, worktree: &Path) -> PathBuf {
    data.join("projects").join(dir_name(worktree)).join("chats")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reasoning_and_generated_input_are_left_out() {
        let reply = json!({"type": "assistant", "message": {"role": "model", "parts": [
            {"text": "The user asks to run a command.", "thought": true},
            {"functionCall": {"name": "run_shell_command", "args": {"command": "echo hi > hello.txt"}}},
            {"text": "Done."}
        ]}, "usageMetadata": {"totalTokenCount": 18460}, "contextWindowSize": 1048576});
        assert_eq!(
            Qwen.parse(&reply),
            [
                Entry::Tool { tool: "run_shell_command".into(), target: "echo hi > hello.txt".into() },
                Entry::Agent("Done.".into())
            ]
        );
        assert_eq!(Qwen.context(&reply), Some(Context { tokens: 18460, window: Some(1048576) }));
        let context_file = json!({"type": "user", "provenance": "system", "message": {"parts": [{"text": "rules"}]}});
        assert!(Qwen.parse(&context_file).is_empty());
    }
}
