//! Gemini CLI local token usage from `~/.gemini/tmp/<project>/chats/session-*.{jsonl,json}`
//! (handling both Gemini 0.7x+ incremental `.jsonl` with rewritten message IDs and legacy whole-file `.json`).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use duolo_core::tokens::Tokens;
use serde_json::Value;

use super::{Entry, Format, Usage, UsageState, WholeFileUsage};

#[derive(Debug)]
pub(super) struct Gemini;

impl Format for Gemini {
    fn watches(&self) -> bool {
        false
    }

    fn has_entries(&self) -> bool {
        false
    }

    fn locate(&self, _data: &Path, _worktree: &Path, _since: SystemTime) -> Vec<PathBuf> {
        Vec::new()
    }

    fn session_id(&self, _path: &Path) -> Option<String> {
        None
    }

    fn parse(&self, _line: &Value) -> Vec<Entry> {
        Vec::new()
    }

    /// Works with both default `~/.gemini` and `GEMINI_CLI_HOME` pointing to a home folder containing `.gemini`.
    fn usage_roots(&self, data: &Path) -> Vec<PathBuf> {
        vec![data.join("tmp"), data.join(".gemini/tmp")]
    }

    fn usage_file(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
        let in_chats = path.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "chats");
        in_chats && name.starts_with("session-") && (name.ends_with(".jsonl") || name.ends_with(".json"))
    }

    /// `tmp/<project>/.project_root` names the folder of the sessions in `tmp/<project>/chats`.
    fn usage_folder(&self, path: &Path) -> Option<PathBuf> {
        let project = path.parent()?.parent()?;
        let root = std::fs::read_to_string(project.join(".project_root")).ok()?;
        Some(root.trim()).filter(|root| !root.is_empty()).map(PathBuf::from)
    }

    fn has_whole_file_usage(&self) -> bool {
        true
    }

    fn usage_markers(&self) -> &'static [&'static str] {
        &["\"sessionId\"", "\"tokens\""]
    }

    fn usage(&self, v: &Value, file: &mut UsageState) -> Option<Usage> {
        if let Some(id) = v.get("sessionId").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            file.session = Some(id.to_string());
            return None;
        }
        parse_gemini_message(v, file.session.as_deref())
    }

    /// Legacy whole-file `.json` sessions (`{ sessionId, messages: [...] }`).
    /// Returns `None` for `.jsonl` so the ledger uses incremental line-by-line scanning.
    fn read_usage_file(
        &self,
        path: &Path,
        modified_secs: u64,
        _cutoff_secs: u64,
        _now_secs: u64,
        _state: &mut UsageState,
    ) -> Option<WholeFileUsage> {
        if path.extension().is_none_or(|e| e != "json") {
            return None;
        }
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Some(WholeFileUsage::default());
        };
        let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
            return Some(WholeFileUsage::default());
        };
        let session_id = doc.get("sessionId").and_then(Value::as_str);
        let default_at = doc
            .get("lastUpdated")
            .or_else(|| doc.get("startTime"))
            .and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| t.timestamp().max(0) as u64)
            .unwrap_or(modified_secs);
        let mut out = Vec::new();
        for msg in doc.get("messages").and_then(Value::as_array).into_iter().flatten() {
            if let Some(usage) = parse_gemini_message(msg, session_id) {
                let at = msg
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .map(|t| t.timestamp().max(0) as u64)
                    .unwrap_or(default_at);
                out.push((at, usage));
            }
        }
        Some(WholeFileUsage { records: out, incremental: false })
    }
}

fn parse_gemini_message(v: &Value, session_id: Option<&str>) -> Option<Usage> {
    if v.get("type").and_then(Value::as_str) != Some("gemini") {
        return None;
    }
    let t = v.get("tokens").filter(|t| t.is_object())?;
    let n = |keys: &[&str]| keys.iter().find_map(|k| t.get(*k).and_then(Value::as_u64)).unwrap_or(0);
    let raw_input = n(&["input", "inputTokens", "input_tokens"]);
    let cached = n(&["cached", "cachedInputTokens", "cached_input_tokens", "cacheRead"]);
    let cache_write = n(&["cacheWrite", "cache_write"]);
    let output = n(&["output", "outputTokens", "output_tokens"]) + n(&["thoughts", "reasoning", "tool"]);

    // In Gemini CLI, `input` includes `cached` when `input + output == total`; otherwise `input` is uncached.
    let total = n(&["total", "totalTokens", "total_tokens"]);
    let input = if raw_input > 0 {
        let includes_cache = total > 0
            && cached <= raw_input
            && (raw_input + output == total || (cached > 0 && raw_input + cached + output > total));
        if includes_cache {
            raw_input - cached
        } else {
            raw_input
        }
    } else if total > output + cached + cache_write {
        total - output - cached - cache_write
    } else {
        0
    };
    let tokens = Tokens { input, cache_read: cached, cache_write, output };
    if tokens.is_empty() {
        return None;
    }
    let model = v.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
    // Gemini 0.7x rewrites the same message id as tool calls progress; keying on session:id keeps the largest copy.
    let key = v.get("id").and_then(Value::as_str).map(|id| match session_id {
        Some(s) => format!("{s}:{id}"),
        None => id.to_string(),
    });
    Some(Usage { tokens, model, key })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_gemini_jsonl_and_deduplicates_rewritten_message_ids() {
        let mut state = UsageState::default();
        assert!(Gemini.usage(&json!({"sessionId": "s1", "kind": "main"}), &mut state).is_none());
        let msg = json!({
            "id": "m1",
            "type": "gemini",
            "model": "gemini-2.5-pro",
            "tokens": {"input": 1000, "cached": 400, "output": 200, "thoughts": 50, "total": 1250}
        });
        let u = Gemini.usage(&msg, &mut state).unwrap();
        assert_eq!(u.tokens, Tokens { input: 600, cache_read: 400, cache_write: 0, output: 250 });
        assert_eq!(u.key.as_deref(), Some("s1:m1"));
    }

    #[test]
    fn reads_legacy_whole_file_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chats/session-1.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            json!({
                "sessionId": "s-legacy",
                "startTime": "2026-12-17T10:00:00Z",
                "messages": [
                    {"id": "u1", "type": "user"},
                    {"id": "g1", "type": "gemini", "timestamp": "2026-12-17T10:01:00Z", "model": "gemini-2.5-flash", "tokens": {"total": 500, "output": 100}}
                ]
            })
            .to_string(),
        )
        .unwrap();
        assert!(Gemini.usage_file(&path));
        let items = Gemini.read_usage_file(&path, 0, 0, 0, &mut UsageState::default()).unwrap().records;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1.tokens, Tokens { input: 400, cache_read: 0, cache_write: 0, output: 100 });
    }
}
