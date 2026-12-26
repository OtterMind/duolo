//! Antigravity (`agy`) session transcripts and token usage:
//! - Live watch (mobile conversation & tool calls, session resume, context): locates the active
//!   top-level conversation for a worktree via `<gemini_home>/antigravity-cli/conversation_summaries.db`
//!   and tails `<brain>/<id>/.system_generated/logs/transcript_full.jsonl` (falling back to `transcript.jsonl`).
//! - Token analytics (`crate::tokens`): scans compact `transcript.jsonl` and `chunks/transcript/*.jsonl`,
//!   skipping `transcript_full.jsonl` to avoid duplicate reads.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use duolo_core::tokens::Tokens;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use super::{modified, short, tool_target, user_text, Context, Entry, Format, Usage, UsageState};

#[derive(Debug)]
pub(super) struct Antigravity;

impl Format for Antigravity {
    fn locate(&self, data: &Path, worktree: &Path, since: SystemTime) -> Vec<PathBuf> {
        let cli_dir = data.join("antigravity-cli");
        let mut ids = find_last_conversation(&cli_dir.join("cache/last_conversations.json"), worktree);
        for id in find_workspace_conversations(&cli_dir.join("conversation_summaries.db"), worktree) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids.into_iter()
            .filter_map(|id| live_transcript_path(&cli_dir.join("brain"), &id))
            .filter(|p| modified(p).is_some_and(|m| m >= since))
            .collect()
    }

    fn session_id(&self, path: &Path) -> Option<String> {
        self.usage_session_from_path(path)
    }

    fn session_path(&self, data: &Path, _worktree: &Path, id: &str) -> Option<PathBuf> {
        live_transcript_path(&data.join("antigravity-cli/brain"), id)
    }

    fn parse(&self, v: &Value) -> Vec<Entry> {
        match v.get("type").and_then(Value::as_str) {
            Some("USER_INPUT") if v.get("source").and_then(Value::as_str) == Some("USER_EXPLICIT") => {
                let raw = v.get("content").and_then(Value::as_str).unwrap_or_default();
                let extracted = extract_user_request(raw);
                user_text(extracted).into_iter().collect()
            }
            Some("PLANNER_RESPONSE") if v.get("source").and_then(Value::as_str) == Some("MODEL") => {
                let mut entries = Vec::new();
                if let Some(said) = v.get("content").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                    entries.push(Entry::Agent(said.to_string()));
                }
                for call in v.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
                    let tool = call.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let args = call.get("args").or_else(|| call.get("arguments")).unwrap_or(&Value::Null);
                    entries.push(Entry::Tool { tool: tool.to_string(), target: agy_tool_target(args) });
                }
                entries
            }
            _ => Vec::new(),
        }
    }

    fn context(&self, v: &Value) -> Option<Context> {
        if v.get("type").and_then(Value::as_str) != Some("PLANNER_RESPONSE") {
            return None;
        }
        let n = |key: &str| v.get(key).and_then(Value::as_u64).unwrap_or(0);
        let tokens = n("input_tokens") + n("cache_read_tokens") + n("cache_write_tokens") + n("output_tokens");
        (tokens > 0).then_some(Context { tokens, window: None })
    }

    fn model(&self, v: &Value) -> Option<String> {
        v.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).map(String::from)
    }

    /// Scan both CLI (`antigravity-cli/brain`) and desktop/IDE (`antigravity/brain`) brain folders.
    fn usage_roots(&self, data: &Path) -> Vec<PathBuf> {
        vec![data.join("antigravity-cli/brain"), data.join("antigravity/brain")]
    }

    /// Only scan compact `transcript.jsonl` and `chunks/transcript/*.jsonl`, skipping `transcript_full.jsonl`.
    fn usage_file(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
        if name == "transcript.jsonl" {
            return path.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "logs");
        }
        if path.extension().is_some_and(|e| e == "jsonl") {
            return path.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "transcript")
                && path.parent().and_then(Path::parent).and_then(|p| p.file_name()).is_some_and(|n| n == "chunks");
        }
        false
    }

    /// Extract `<conversation_id>` from `.../<conversation_id>/.system_generated/logs/...`.
    fn usage_session_from_path(&self, path: &Path) -> Option<String> {
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir.file_name().is_some_and(|n| n == ".system_generated") {
                return dir.parent()?.file_name().map(|n| n.to_string_lossy().into_owned());
            }
            cur = dir.parent();
        }
        None
    }

    /// The record doesn't say the folder; `conversation_summaries.db` beside `brain` does.
    fn usage_folder(&self, path: &Path) -> Option<PathBuf> {
        let id = self.usage_session_from_path(path)?;
        let brain = path.ancestors().find(|dir| dir.file_name().is_some_and(|n| n == "brain"))?;
        conversation_folder(&brain.parent()?.join("conversation_summaries.db"), id)
    }

    fn usage_markers(&self) -> &'static [&'static str] {
        &["\"PLANNER_RESPONSE\"", "\"input_tokens\""]
    }

    fn usage_timestamp(&self, line: &Value) -> Option<u64> {
        line.get("created_at")
            .and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp().max(0) as u64)
    }

    /// `PLANNER_RESPONSE` lines report uncached `input_tokens`, `cache_read_tokens`, optional
    /// `cache_write_tokens`, `output_tokens`, and optional `thinking_tokens`.
    fn usage(&self, v: &Value, file: &mut UsageState) -> Option<Usage> {
        if v["type"] != "PLANNER_RESPONSE" || v["source"] != "MODEL" {
            return None;
        }
        let n = |key: &str| v.get(key).and_then(Value::as_u64).unwrap_or(0);
        let tokens = Tokens {
            input: n("input_tokens"),
            cache_read: n("cache_read_tokens"),
            cache_write: n("cache_write_tokens"),
            output: n("output_tokens") + n("thinking_tokens"),
        };
        if tokens.is_empty() {
            return None;
        }
        let model = v.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).map(String::from);
        let key = v.get("step_index").and_then(Value::as_u64).map(|step| match &file.session {
            Some(conv) => format!("{conv}:{step}"),
            None => format!("step:{step}"),
        });
        Some(Usage { tokens, model, key })
    }
}

/// Prefer `transcript_full.jsonl` (untruncated replies) when present, falling back to `transcript.jsonl`.
fn live_transcript_path(brain: &Path, id: &str) -> Option<PathBuf> {
    let logs = brain.join(id).join(".system_generated/logs");
    let full = logs.join("transcript_full.jsonl");
    if full.is_file() {
        return Some(full);
    }
    let compact = logs.join("transcript.jsonl");
    compact.is_file().then_some(compact)
}

/// Check `cache/last_conversations.json` (`{ "<worktree>": "<conversation_id>" }`) first for O(1) lookup.
fn find_last_conversation(path: &Path, worktree: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else { return Vec::new() };
    let wanted = normalize_path_str(&worktree.to_string_lossy());
    map.into_iter()
        .filter(|(dir, _)| normalize_path_str(dir) == wanted)
        .filter_map(|(_, id)| id.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
        .collect()
}

/// Look up recent top-level conversations in `conversation_summaries.db` whose `workspace_uris` includes `worktree`.
fn find_workspace_conversations(db_path: &Path, worktree: &Path) -> Vec<String> {
    if !db_path.is_file() {
        return Vec::new();
    }
    let Ok(conn) =
        Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
    else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_millis(250));
    let Ok(mut stmt) = conn.prepare(
        "SELECT conversation_id, workspace_uris FROM conversation_summaries \
         WHERE COALESCE(parent_conversation_id, '') = '' \
         ORDER BY last_modified_time DESC LIMIT 100",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))) else {
        return Vec::new();
    };
    let wanted = normalize_path_str(&worktree.to_string_lossy());
    rows.flatten().filter(|(_, uris)| workspace_uris_match(uris, &wanted)).map(|(id, _)| id).collect()
}

/// The folder conversation `id` works in, or the one that started it (a subagent's has none of its own).
fn conversation_folder(db_path: &Path, mut id: String) -> Option<PathBuf> {
    /// How many conversations up it is looked for.
    const DEEPEST: usize = 5;
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(250));
    for _ in 0..DEEPEST {
        let (uris, parent): (String, String) = conn
            .query_row(
                "SELECT COALESCE(workspace_uris, ''), COALESCE(parent_conversation_id, '') \
                 FROM conversation_summaries WHERE conversation_id = ?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()?;
        let uris: Vec<String> = serde_json::from_str(&uris).unwrap_or_default();
        if let Some(uri) = uris.first() {
            return Some(PathBuf::from(uri_path(uri)));
        }
        if parent.is_empty() {
            return None;
        }
        id = parent;
    }
    None
}

/// The path a `file://` URI names, with `/` between its parts.
fn uri_path(uri: &str) -> String {
    let stripped = uri.strip_prefix("file://").unwrap_or(uri);
    normalize_path_str(percent_decode(stripped).as_deref().unwrap_or(stripped))
}

fn workspace_uris_match(raw_uris: &str, wanted_path: &str) -> bool {
    let Ok(uris) = serde_json::from_str::<Vec<String>>(raw_uris) else { return false };
    uris.iter().any(|uri| uri_path(uri) == wanted_path)
}

fn normalize_path_str(raw: &str) -> String {
    let slash = raw.replace('\\', "/");
    // Strip leading slash before Windows drive letters in file:///C:/... URIs.
    let drive = slash.strip_prefix('/').filter(|rest| rest.as_bytes().get(1) == Some(&b':')).unwrap_or(&slash);
    drive.trim_end_matches('/').to_string()
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Extract the user's own message from `<USER_REQUEST>...</USER_REQUEST>` wrappers.
fn extract_user_request(raw: &str) -> &str {
    const START: &str = "<USER_REQUEST>";
    const END: &str = "</USER_REQUEST>";
    if let Some(s) = raw.find(START) {
        let rest = &raw[s + START.len()..];
        let body = rest.find(END).map_or(rest, |e| &rest[..e]);
        return body.trim();
    }
    raw
}

fn agy_tool_target(args: &Value) -> String {
    for key in ["Path", "CommandLine", "toolSummary", "Prompt"] {
        if let Some(s) = args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return short(s);
        }
    }
    tool_target(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_planner_response_usage_and_ignores_transcript_full() {
        let dir = Path::new("/home/u/.gemini/antigravity-cli/brain/conv-1/.system_generated/logs");
        assert!(Antigravity.usage_file(&dir.join("transcript.jsonl")));
        assert!(!Antigravity.usage_file(&dir.join("transcript_full.jsonl")));
        assert!(Antigravity.usage_file(&dir.join("chunks/transcript/chunk_0.jsonl")));
        assert!(!Antigravity.usage_file(&dir.join("chunks/transcript_full/chunk_0.jsonl")));
        assert_eq!(Antigravity.usage_session_from_path(&dir.join("transcript.jsonl")).as_deref(), Some("conv-1"));

        let mut state = UsageState { session: Some("conv-1".into()), ..UsageState::default() };
        let line = json!({
            "step_index": 6,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "created_at": "2026-12-17T16:07:10Z",
            "model": "gemini-4-neon-high",
            "input_tokens": 6871,
            "cache_read_tokens": 16105,
            "output_tokens": 455
        });
        assert!(Antigravity.usage_timestamp(&line).is_some());
        let u = Antigravity.usage(&line, &mut state).unwrap();
        assert_eq!(u.tokens, Tokens { input: 6871, cache_read: 16105, cache_write: 0, output: 455 });
        assert_eq!(u.model.as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(u.key.as_deref(), Some("conv-1:6"));
    }

    #[test]
    fn locates_and_parses_live_conversation_entries_for_mobile() {
        let dir = tempfile::tempdir().unwrap();
        let cli_dir = dir.path().join("antigravity-cli");
        let logs = cli_dir.join("brain/conv-42/.system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        let transcript = logs.join("transcript_full.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();

        let conn = Connection::open(cli_dir.join("conversation_summaries.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, workspace_uris TEXT NOT NULL, \
             parent_conversation_id TEXT NOT NULL DEFAULT '', last_modified_time DATETIME NOT NULL);
             INSERT INTO conversation_summaries VALUES ('conv-42', '[\"file:///work/repo\"]', '', '2026-12-17 16:00:00+00:00');
             INSERT INTO conversation_summaries VALUES ('sub-1', '[\"file:///work/repo\"]', 'conv-42', '2026-12-17 16:01:00+00:00');",
        )
        .unwrap();
        drop(conn);

        let found = Antigravity.locate(dir.path(), Path::new("/work/repo"), SystemTime::UNIX_EPOCH);
        assert_eq!(found, vec![transcript]);

        let user = json!({
            "source": "USER_EXPLICIT",
            "type": "USER_INPUT",
            "content": "<USER_REQUEST>\nFix the tests\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>"
        });
        assert_eq!(Antigravity.parse(&user), [Entry::User("Fix the tests".into())]);

        let reply = json!({
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "content": "Checking now.",
            "model": "gemini-4-neon-high",
            "input_tokens": 1000,
            "cache_read_tokens": 500,
            "output_tokens": 50,
            "tool_calls": [
                {"name": "run_command", "args": {"CommandLine": "cargo test", "toolSummary": "Run tests"}},
                {"name": "read_file", "args": {"Path": "/work/repo/src/lib.rs"}}
            ]
        });
        assert_eq!(
            Antigravity.parse(&reply),
            [
                Entry::Agent("Checking now.".into()),
                Entry::Tool { tool: "run_command".into(), target: "cargo test".into() },
                Entry::Tool { tool: "read_file".into(), target: "/work/repo/src/lib.rs".into() },
            ]
        );
        assert_eq!(Antigravity.context(&reply), Some(Context { tokens: 1550, window: None }));
        assert_eq!(Antigravity.model(&reply).as_deref(), Some("gemini-4-neon-high"));
    }

    #[test]
    fn a_conversations_folder_is_in_the_summaries() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("conversation_summaries.db")).unwrap();
        conn.execute_batch(
            r#"CREATE TABLE conversation_summaries (conversation_id TEXT, workspace_uris TEXT, parent_conversation_id TEXT);
               INSERT INTO conversation_summaries VALUES ('a', '["file:///wt/my%20shop"]', ''), ('b', '[]', 'a'), ('c', '[]', NULL);"#,
        )
        .unwrap();
        let folder = |id: &str| {
            Antigravity.usage_folder(&dir.path().join(format!("brain/{id}/.system_generated/logs/transcript.jsonl")))
        };
        assert_eq!(folder("a"), Some(PathBuf::from("/wt/my shop")));
        assert_eq!(folder("b"), folder("a"), "a subagent's");
        assert_eq!((folder("c"), folder("gone")), (None, None));
    }
}
