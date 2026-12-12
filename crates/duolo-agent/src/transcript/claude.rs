//! Claude Code：`<数据目录>/projects/<工作目录，非字母数字换成 ->/<会话>.jsonl`。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use super::{first_lines, recent_sessions, tool_target, user_text, Context, Entry, Format, StreamLine};

#[derive(Debug)]
pub(super) struct Claude;

impl Format for Claude {
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf> {
        let sessions = recent_sessions(&data.join("projects").join(dir_name(worktree)), since);
        sessions.into_iter().filter(|p| !is_headless(p)).collect()
    }

    /// 文件名就是会话编号。
    fn session_id(&self, path: &Path) -> Option<String> {
        path.file_stem().map(|s| s.to_string_lossy().into_owned())
    }

    fn session_path(&self, data: &Path, worktree: &Path, id: &str) -> Option<PathBuf> {
        Some(data.join("projects").join(dir_name(worktree)).join(format!("{id}.jsonl")))
    }

    fn parse(&self, v: &Value) -> Vec<Entry> {
        if v["isMeta"].as_bool() == Some(true) || v["isSidechain"].as_bool() == Some(true) {
            return Vec::new();
        }
        let content = &v["message"]["content"];
        match v["type"].as_str() {
            Some("user") => match content {
                Value::String(text) => user_text(text).into_iter().collect(),
                Value::Array(items) => items
                    .iter()
                    .filter(|i| i["type"] == "text")
                    .filter_map(|i| i["text"].as_str().and_then(user_text))
                    .collect(),
                _ => Vec::new(),
            },
            // A message sent while the agent was busy, given to it mid-turn: kept as a queued command, never as a
            // `user` line. Only the user's prompts; background tasks' notices come this way too.
            Some("attachment")
                if v["attachment"]["type"] == "queued_command" && v["attachment"]["commandMode"] == "prompt" =>
            {
                match &v["attachment"]["prompt"] {
                    Value::String(text) => user_text(text).into_iter().collect(),
                    Value::Array(items) => items
                        .iter()
                        .filter(|i| i["type"] == "text")
                        .filter_map(|i| i["text"].as_str().and_then(user_text))
                        .collect(),
                    _ => Vec::new(),
                }
            }
            Some("assistant") => content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| match item["type"].as_str() {
                    Some("text") => {
                        item["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(|t| Entry::Agent(t.into()))
                    }
                    Some("tool_use") => Some(Entry::Tool {
                        tool: item["name"].as_str().unwrap_or("tool").into(),
                        target: tool_target(&item["input"]),
                    }),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn stream_line(&self, v: &Value) -> StreamLine {
        let mut line = StreamLine::default();
        if !v["parent_tool_use_id"].is_null() || v["isSidechain"] == true || v["isMeta"] == true {
            return line;
        }
        match v["type"].as_str() {
            Some("stream_event") => {
                let event = &v["event"];
                match event["type"].as_str() {
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        line.delta = event["delta"]["text"].as_str().map(str::to_owned);
                    }
                    Some("content_block_stop") => line.delta = Some("\n".into()),
                    _ => {}
                }
            }
            Some("result") => {
                let text = v["result"].as_str().unwrap_or_default().trim().to_string();
                line.answer = Some(if v["is_error"] == true { Err(text) } else { Ok(text) });
            }
            Some("assistant") => {
                // Synthetic API errors carry the same error type as the StopFailure hook.
                line.error = v["error"].as_str().map(str::to_owned);
                if line.error.is_none() {
                    line.entries = self.parse(v);
                }
            }
            _ => line.entries = self.parse(v),
        }
        line
    }

    /// 一条回复的 `usage`：输入、写缓存、读缓存、输出加起来就是这时的上下文。子任务（sidechain）的不算；
    /// Claude Code 自己补的回复（例如出错时）用量都是 0，也不算。记录里没写窗口大小。
    fn context(&self, v: &Value) -> Option<Context> {
        if v["type"] != "assistant" || v["isSidechain"].as_bool() == Some(true) {
            return None;
        }
        let usage = &v["message"]["usage"];
        let tokens: u64 = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens"]
            .iter()
            .filter_map(|k| usage[k].as_u64())
            .sum();
        (tokens > 0).then_some(Context { tokens, window: None })
    }

    fn model(&self, v: &Value) -> Option<String> {
        v["message"]["model"].as_str().filter(|m| !m.is_empty()).map(str::to_string)
    }
}

/// Claude Code 存会话的目录名：工作目录里不是字母、数字、`-` 的字符都换成 `-`。
pub(super) fn dir_name(dir: &Path) -> String {
    dir.display().to_string().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect()
}

/// `claude -p`（后台审阅）的会话：和终端里的写在同一个目录，`entrypoint` 是 `sdk-cli`。
fn is_headless(path: &Path) -> bool {
    first_lines(path)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .find_map(|v| v["entrypoint"].as_str().map(|e| e.starts_with("sdk")))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_is_the_last_replys_usage() {
        let reply = |usage: Value, sidechain: bool| serde_json::json!({"type": "assistant", "isSidechain": sidechain, "message": {"usage": usage}});
        let usage = serde_json::json!({
            "input_tokens": 2, "cache_creation_input_tokens": 846, "cache_read_input_tokens": 106535, "output_tokens": 218
        });
        assert_eq!(Claude.context(&reply(usage.clone(), false)), Some(Context { tokens: 107_601, window: None }));
        assert_eq!(Claude.context(&reply(usage, true)), None, "子任务的不算");
        assert_eq!(Claude.context(&reply(serde_json::json!({"input_tokens": 0, "output_tokens": 0}), false)), None);
        assert_eq!(Claude.context(&serde_json::json!({"type": "user", "message": {"content": "hi"}})), None);
    }

    #[test]
    fn a_message_given_mid_turn_is_the_users() {
        let queued = |mode: &str, prompt: Value| serde_json::json!({"type": "attachment", "attachment": {"type": "queued_command", "prompt": prompt, "commandMode": mode}});
        assert_eq!(
            Claude.parse(&queued("prompt", "回复请用中文。".into())),
            vec![Entry::User("回复请用中文。".into())]
        );
        let parts = serde_json::json!([{"type": "text", "text": "look"}, {"type": "image"}]);
        assert_eq!(Claude.parse(&queued("prompt", parts)), vec![Entry::User("look".into())]);
        // A background task's notice comes the same way: not the user's.
        assert!(Claude
            .parse(&queued("task-notification", "<task-notification>done</task-notification>".into()))
            .is_empty());
        assert!(Claude
            .parse(&serde_json::json!({"type": "attachment", "attachment": {"type": "edited_text_file"}}))
            .is_empty());
    }

    #[test]
    fn dir_names() {
        assert_eq!(dir_name(Path::new("/Users/a/.duolo/wt/shop/5-hi")), "-Users-a--duolo-wt-shop-5-hi");
    }
}
