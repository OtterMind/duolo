//! Kimi Code local token usage from `${KIMI_CODE_HOME:-~/.kimi-code}/sessions/<ws>/<session>/agents/*/wire.jsonl`.
//! Skips `usageScope: "session"` cumulative summaries so per-turn `usage.record` lines are counted once.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use duolo_core::tokens::Tokens;
use serde_json::Value;

use super::{Entry, Format, Usage, UsageState};

#[derive(Debug)]
pub(super) struct Kimi;

impl Format for Kimi {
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

    fn usage_roots(&self, data: &Path) -> Vec<PathBuf> {
        vec![data.join("sessions")]
    }

    fn usage_file(&self, path: &Path) -> bool {
        path.file_name().is_some_and(|n| n == "wire.jsonl")
    }

    /// `session_index.jsonl` beside `sessions` lists each session's folder (`workDir`); the session's own folder is
    /// `sessions/<workspace>/<session>`.
    fn usage_folder(&self, path: &Path) -> Option<PathBuf> {
        let session = path.ancestors().nth(3)?;
        let index = std::fs::read_to_string(session.ancestors().nth(3)?.join("session_index.jsonl")).ok()?;
        let id = session.file_name()?.to_str()?;
        index.lines().filter(|line| line.contains(id)).filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(
            |v| (v["sessionId"] == id).then(|| v["workDir"].as_str().filter(|d| !d.is_empty()).map(PathBuf::from))?,
        )
    }

    fn usage_markers(&self) -> &'static [&'static str] {
        &["\"usage.record\"", "\"config.update\""]
    }

    /// Kimi `usage.record` carries `time` in Unix milliseconds.
    fn usage_timestamp(&self, line: &Value) -> Option<u64> {
        line.get("time").and_then(Value::as_u64).filter(|&t| t > 0).map(|ms| {
            if ms > 100_000_000_000 {
                ms / 1000
            } else {
                ms
            }
        })
    }

    fn usage(&self, v: &Value, file: &mut UsageState) -> Option<Usage> {
        match v.get("type").and_then(Value::as_str) {
            Some("config.update") => {
                if let Some(m) = v.get("modelAlias").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    file.model = Some(m.to_string());
                }
                None
            }
            Some("usage.record") => {
                // Skip cumulative session-scope records to avoid double-counting per-turn usage.
                if v.get("usageScope").and_then(Value::as_str) == Some("session") {
                    return None;
                }
                let u = v.get("usage").filter(|u| u.is_object())?;
                let n = |key: &str| u.get(key).and_then(Value::as_u64).unwrap_or(0);
                // All four Kimi buckets are separate and additive.
                let tokens = Tokens {
                    input: n("inputOther"),
                    cache_read: n("inputCacheRead"),
                    cache_write: n("inputCacheCreation"),
                    output: n("output"),
                };
                if tokens.is_empty() {
                    return None;
                }
                let model = v
                    .get("model")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .or_else(|| file.model.clone());
                let key = v.get("time").and_then(Value::as_u64).map(|t| {
                    let agent = v.get("agentId").and_then(Value::as_str).unwrap_or("main");
                    format!("{agent}:{t}:{}:{}", tokens.input, tokens.output)
                });
                Some(Usage { tokens, model, key })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_turn_usage_and_skips_session_scope() {
        let mut state = UsageState::default();
        let turn = json!({
            "type": "usage.record",
            "agentId": "main",
            "model": "kimi-k2.5",
            "usage": {"inputOther": 403, "output": 106, "inputCacheRead": 3200, "inputCacheCreation": 50},
            "usageScope": "turn",
            "time": 1_797_504_784_718u64
        });
        assert_eq!(Kimi.usage_timestamp(&turn), Some(1_797_504_784));
        let u = Kimi.usage(&turn, &mut state).unwrap();
        assert_eq!(u.tokens, Tokens { input: 403, cache_read: 3200, cache_write: 50, output: 106 });
        assert_eq!(u.model.as_deref(), Some("kimi-k2.5"));

        let session_summary = json!({
            "type": "usage.record",
            "usage": {"inputOther": 403, "output": 106},
            "usageScope": "session",
            "time": 1_797_504_790_000u64
        });
        assert!(Kimi.usage(&session_summary, &mut state).is_none());
    }
}
