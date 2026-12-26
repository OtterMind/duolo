//! Muse Code local token usage from `${XDG_DATA_HOME:-~/.local/share}/muse/sessions/YYYY/MM/DD/<sessionId>/session.jsonl`
//! (and nested `subagent/<childId>/session.jsonl`), matching Orca's `muse-usage` parser.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use duolo_core::tokens::Tokens;
use serde_json::Value;

use super::{Entry, Format, Usage, UsageState};

#[derive(Debug)]
pub(super) struct Muse;

impl Format for Muse {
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
        vec![data.join("muse/sessions")]
    }

    fn usage_file(&self, path: &Path) -> bool {
        path.file_name().is_some_and(|n| n == "session.jsonl")
    }

    /// The session's metadata, among its first records, names it.
    fn usage_folder(&self, path: &Path) -> Option<PathBuf> {
        const LOOK_IN: usize = 50;
        let lines = super::first_lines(path).take(LOOK_IN);
        lines.filter_map(|line| serde_json::from_str::<Value>(&line).ok()).flat_map(|v| unwrap_records(&v)).find_map(
            |entry| {
                let root = entry.pointer("/payload/record/workspace_root")?.as_str()?;
                (!root.is_empty()).then(|| PathBuf::from(root))
            },
        )
    }

    fn usage_markers(&self) -> &'static [&'static str] {
        &["model_completed", "runtime.session.metadata", "run.model.configured", "runtime.model_reconfigure.completed"]
    }

    /// `recorded_at` is Unix microseconds.
    fn usage_timestamp(&self, line: &Value) -> Option<u64> {
        unwrap_records(line).into_iter().find_map(|entry| {
            entry.get("recorded_at").and_then(Value::as_u64).filter(|&v| v > 0).map(|us| us / 1_000_000)
        })
    }

    fn usage_many(&self, line: &Value, file: &mut UsageState) -> Vec<Usage> {
        let mut out = Vec::new();
        for entry in unwrap_records(line) {
            apply_context(&entry, file);
            if let Some(u) = parse_model_completed(&entry, file) {
                out.push(u);
            }
        }
        out
    }
}

/// Unwrap either a direct Muse log record or a `retained_frame` batch containing `children[].record_json`.
fn unwrap_records(v: &Value) -> Vec<Value> {
    if let Some(children) = v.get("children").and_then(Value::as_array) {
        let mut out = Vec::with_capacity(children.len());
        for child in children {
            match child.get("record_json") {
                Some(Value::String(s)) => {
                    if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                        out.push(parsed);
                    }
                }
                Some(obj @ Value::Object(_)) => out.push(obj.clone()),
                _ => {}
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    vec![v.clone()]
}

fn apply_context(entry: &Value, file: &mut UsageState) {
    let Some(inner) = entry.pointer("/payload/record") else { return };
    match entry.get("payload_type").and_then(Value::as_str) {
        Some("runtime.session.metadata") => {
            if file.model.is_none() {
                file.model = inner.get("model_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
            }
        }
        Some("run.model.configured") => {
            if let Some(m) = inner.get("model_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                file.model = Some(m.to_string());
            }
        }
        Some("runtime.model_reconfigure.completed") => {
            if let Some(m) = inner.pointer("/effective/model_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                file.model = Some(m.to_string());
            }
        }
        _ => {}
    }
}

fn parse_model_completed(entry: &Value, file: &UsageState) -> Option<Usage> {
    if entry.get("payload_type").and_then(Value::as_str) != Some("runtime.session") {
        return None;
    }
    let event = entry.pointer("/payload/event")?;
    if event.get("kind").and_then(Value::as_str) != Some("model_completed") {
        return None;
    }
    let usage = event.get("usage").filter(|v| v.is_object())?;
    let n = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    let raw_input = n("input_tokens");
    let raw_output = n("output_tokens");
    // In Muse logs, cached tokens are a subset of input_tokens and reasoning tokens are a subset of output_tokens.
    let cached = n("cached_tokens").max(n("cache_read_tokens")).min(raw_input);
    let reasoning = n("reasoning_tokens").min(raw_output);
    let tokens = Tokens { input: raw_input - cached, cache_read: cached, cache_write: 0, output: raw_output };
    if tokens.is_empty() {
        return None;
    }
    let model = event
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| file.model.clone());
    let recorded_at = entry.get("recorded_at").and_then(Value::as_u64).unwrap_or(0);
    // Content key deduplicates forked session copies across files (matching Orca).
    let key = (recorded_at > 0).then(|| format!("{recorded_at}:{raw_input}:{cached}:{raw_output}:{reasoning}"));
    Some(Usage { tokens, model, key })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unwraps_retained_frame_and_splits_cached_input() {
        let mut state = UsageState::default();
        let meta = json!({
            "payload_type": "runtime.session.metadata",
            "payload": {"record": {"model_id": "llama-4-code"}}
        });
        assert!(Muse.usage_many(&meta, &mut state).is_empty());
        assert_eq!(state.model.as_deref(), Some("llama-4-code"));

        let inner = json!({
            "payload_type": "runtime.session",
            "recorded_at": 1_795_000_000_000_000u64,
            "payload": {"event": {"kind": "model_completed", "usage": {
                "input_tokens": 1000, "cached_tokens": 600, "output_tokens": 250, "reasoning_tokens": 50
            }}}
        });
        let frame = json!({"children": [{"record_json": inner.to_string()}]});
        assert_eq!(Muse.usage_timestamp(&frame), Some(1_795_000_000));
        let usages = Muse.usage_many(&frame, &mut state);
        assert_eq!(usages.len(), 1);
        assert_eq!(usages[0].model.as_deref(), Some("llama-4-code"));
        assert_eq!(usages[0].tokens, Tokens { input: 400, cache_read: 600, cache_write: 0, output: 250 });
        assert!(usages[0].key.is_some());
    }

    #[test]
    fn the_folder_is_in_the_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("session.jsonl");
        let meta = json!({
            "payload_type": "runtime.session.metadata",
            "payload": {"kind": "metadata", "record": {"workspace_root": "/wt/shop"}}
        });
        let frame = json!({"children": [{"record_json": meta.to_string()}]});
        for line in [meta, frame] {
            std::fs::write(&file, format!("{}\n{line}\n", json!({"payload_type": "other"}))).unwrap();
            assert_eq!(Muse.usage_folder(&file), Some(PathBuf::from("/wt/shop")));
        }
    }
}
