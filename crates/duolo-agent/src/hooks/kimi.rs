//! Kimi Code's hooks: `[[hooks]]` tables in its `config.toml` (`event`, `matcher`, `command`, `timeout`), each event
//! on standard input with Claude Code's names and fields (`hook_event_name`, `session_id`, `tool_name`,
//! `tool_input`), its tool call's id as `tool_call_id` and a failed turn's kind as `error_type`. Checked live on 2.9.0;
//! 2.0.0 already has these events and fields.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

use super::text::{ended, lines, rewrite};
use super::{claude, is_ours, Format, HookEvent, HookTarget, Placed, HOOK_TIMEOUT};
use crate::transcript::tool_target;

#[derive(Debug)]
pub(crate) struct Kimi;

impl Format for Kimi {
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        claude::Claude.hooks(command, events)
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        let tool = || event["tool_name"].as_str().unwrap_or("tool").to_string();
        let id = || event["tool_call_id"].as_str().unwrap_or_default().to_string();
        let session = || event["session_id"].as_str().unwrap_or_default().to_string();
        match event["hook_event_name"].as_str()? {
            "SessionStart" => event["session_id"].as_str().map(|id| HookEvent::Session(id.to_string())),
            "PermissionRequest" => {
                Some(HookEvent::Approval { tool: tool(), target: tool_target(&event["tool_input"]) })
            }
            "StopFailure" => {
                event["error_type"].as_str().map(|e| HookEvent::Failed { error: e.to_string(), session: session() })
            }
            "PreToolUse" => {
                Some(HookEvent::ToolStarted { id: id(), tool: tool(), input: questions(&event["tool_input"]) })
            }
            "PostToolUse" | "PostToolUseFailure" => Some(HookEvent::ToolEnded { id: id(), tool: tool() }),
            _ => None,
        }
    }

    /// Duolo's tables replace its earlier ones where they are and the rest go last; the user's own tables, and
    /// everything else in the file, stay as they are (checked by reading the file before and after). A file that
    /// isn't TOML, or that the tables would break (an inline `hooks = [...]`), is left alone.
    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        rewrite(file, |before| merge(before, command, events))?;
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let table: toml::Table = text.parse().unwrap_or_default();
        Ok(placed(&table))
    }
}

/// Its question tool's input, with `multi_select` as `multiSelect` (the name the `ask` module reads).
fn questions(input: &Value) -> Value {
    let mut input = input.clone();
    if let Some(list) = input["questions"].as_array_mut() {
        for q in list.iter_mut().filter_map(Value::as_object_mut) {
            if let Some(multi) = q.remove("multi_select") {
                q.entry("multiSelect").or_insert(multi);
            }
        }
    }
    input
}

/// The event of a `[[hooks]]` table (as written) when it is one of Duolo's.
fn ours(block: &str) -> Option<String> {
    let table: toml::Table = block.parse().ok()?;
    let hook = table.get("hooks")?.as_array()?.first()?;
    hook.get("command").and_then(toml::Value::as_str).filter(|c| is_ours(c))?;
    hook.get("event").and_then(toml::Value::as_str).map(str::to_string)
}

fn render((event, matcher): &HookTarget, command: &str) -> String {
    let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut table = format!("[[hooks]]\nevent = {}\n", quote(event));
    if let Some(matcher) = matcher {
        table.push_str(&format!("matcher = {}\n", quote(matcher)));
    }
    table.push_str(&format!("command = {}\ntimeout = {HOOK_TIMEOUT}\n", quote(command)));
    table
}

/// `before` with Duolo's tables for `events`.
fn merge(before: &str, command: &str, events: &[HookTarget]) -> Result<String> {
    let old: toml::Table = before.parse().context("Kimi's config is not TOML")?;
    let lines = lines(before);
    let mut out = String::new();
    let mut done: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].trim() == "[[hooks]]" {
            // A table of Duolo's has only its own `key = value` lines: comments and blank lines after it stay.
            let end = i
                + 1
                + lines[i + 1..]
                    .iter()
                    .take_while(|l| !l.trim().is_empty() && !l.trim_start().starts_with(['#', '[']))
                    .count();
            if let Some(event) = ours(&lines[i..end].concat()) {
                if let Some(target) = events.iter().find(|(e, _)| *e == event).filter(|(e, _)| !done.contains(e)) {
                    out.push_str(&render(target, command));
                    done.push(target.0);
                }
                i = end;
                continue;
            }
        }
        out.push_str(lines[i]);
        i += 1;
    }
    for target in events.iter().filter(|(e, _)| !done.contains(e)) {
        out = ended(&out);
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&render(target, command));
    }
    let new: toml::Table = out.parse().context("Duolo's hooks would make Kimi's config unreadable")?;
    ensure!(users(&old) == users(&new), "Duolo's hooks would change the rest of Kimi's config");
    Ok(out)
}

/// The config without Duolo's hooks.
fn users(table: &toml::Table) -> toml::Table {
    let mut table = table.clone();
    if let Some(hooks) = table.get_mut("hooks").and_then(toml::Value::as_array_mut) {
        hooks.retain(|h| !h.get("command").and_then(toml::Value::as_str).is_some_and(is_ours));
        if hooks.is_empty() {
            table.remove("hooks");
        }
    }
    table
}

fn placed(table: &toml::Table) -> Vec<Placed> {
    let hooks = table.get("hooks").and_then(toml::Value::as_array).map(Vec::as_slice).unwrap_or_default();
    hooks
        .iter()
        .enumerate()
        .filter(|(_, h)| h.get("command").and_then(toml::Value::as_str).is_some_and(is_ours))
        .filter_map(|(group, h)| {
            let event = h.get("event")?.as_str()?.to_string();
            let entry = serde_json::to_value(h).unwrap_or(json!({}));
            Some(Placed { event, group, handler: 0, entry })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::MARK;

    /// Events as Kimi Code 2.9.0 wrote them to a hook's standard input.
    #[test]
    fn events_read_as_kimi_writes_them() {
        let start = json!({"hook_event_name":"SessionStart","session_id":"session_63fa80d0-38ba-4b4b-ade2-fd8a88e8d03b","cwd":"/w","client_type":"kimi_code_cli","source":"startup","model":"deepseek/deepseek-flash","profile":"agent"});
        assert_eq!(Kimi.parse(&start), Some(HookEvent::Session("session_63fa80d0-38ba-4b4b-ade2-fd8a88e8d03b".into())));
        let approval = json!({"hook_event_name":"PermissionRequest","session_id":"s","id":"approval_9","tool_call_id":"call_00_a0","tool_name":"Bash","action":"Running: touch hello.txt","display":{"kind":"command","command":"touch hello.txt"},"tool_input":{"command":"touch hello.txt","description":"Create empty hello.txt file"}});
        assert_eq!(
            Kimi.parse(&approval),
            Some(HookEvent::Approval { tool: "Bash".into(), target: "touch hello.txt".into() })
        );
        let failed = json!({"hook_event_name":"StopFailure","session_id":"s","error_type":"APIStatusError","error_message":"429"});
        assert_eq!(
            Kimi.parse(&failed),
            Some(HookEvent::Failed { error: "APIStatusError".into(), session: "s".into() })
        );
        let asked = json!({"hook_event_name":"PreToolUse","session_id":"s","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Pick colors","header":"Colors","options":[{"label":"Red"},{"label":"Green"}],"multi_select":true}]},"tool_call_id":"call_00_T6"});
        let Some(HookEvent::ToolStarted { id, tool, input }) = Kimi.parse(&asked) else { panic!() };
        assert_eq!((id.as_str(), tool.as_str()), ("call_00_T6", "AskUserQuestion"));
        assert_eq!(input["questions"][0]["multiSelect"], true);
        let answered = json!({"hook_event_name":"PostToolUse","session_id":"s","tool_name":"AskUserQuestion","tool_call_id":"call_00_T6","tool_output":"{\"answers\":{}}"});
        assert_eq!(
            Kimi.parse(&answered),
            Some(HookEvent::ToolEnded { id: "call_00_T6".into(), tool: "AskUserQuestion".into() })
        );
        assert_eq!(Kimi.parse(&json!({"hook_event_name":"Stop","session_id":"s"})), None);
    }

    #[test]
    fn tables_merge_into_its_config_keeping_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        let user = "default_model = \"m\"\n\n# my guard\n[[hooks]]\nevent = \"PreToolUse\"\ncommand = \"guard.sh\"\n\n[providers.p]\ntype = \"openai\"\n";
        std::fs::write(&file, user).unwrap();
        let events = [("SessionStart", None), ("PreToolUse", Some("^AskUserQuestion$"))];
        let placed = Kimi.install(&file, &format!("{MARK} old"), &events).unwrap();
        assert_eq!(
            placed.iter().map(|p| (p.event.as_str(), p.group)).collect::<Vec<_>>(),
            [("SessionStart", 1), ("PreToolUse", 2)]
        );
        let first = std::fs::read_to_string(&file).unwrap();
        assert!(first.starts_with(user), "the user's text stays as it was: {first}");
        assert!(first.contains("matcher = \"^AskUserQuestion$\""));

        // Again with another program: written over in place, nothing added; the same again changes nothing.
        Kimi.install(&file, &format!("{MARK} new"), &events).unwrap();
        let second = std::fs::read_to_string(&file).unwrap();
        assert_eq!(second, first.replace(&format!("{MARK} old"), &format!("{MARK} new")));
        Kimi.install(&file, &format!("{MARK} new"), &events).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), second);

        // An event no longer wanted goes; the user's hook stays.
        Kimi.install(&file, &format!("{MARK} new"), &events[..1]).unwrap();
        let table: toml::Table = std::fs::read_to_string(&file).unwrap().parse().unwrap();
        let hooks = table["hooks"].as_array().unwrap();
        assert_eq!(hooks.len(), 2);
        assert_eq!(hooks[0]["command"].as_str(), Some("guard.sh"));
        assert_eq!(hooks[1]["event"].as_str(), Some("SessionStart"));
        assert_eq!(table["providers"]["p"]["type"].as_str(), Some("openai"));
        assert_eq!(std::fs::read_to_string(dir.path().join("config.toml.duolo-backup")).unwrap(), user);
    }

    #[test]
    fn a_config_the_tables_would_break_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        for text in ["hooks = [{ event = \"Stop\", command = \"x\" }]\n", "not = [toml\n"] {
            std::fs::write(&file, text).unwrap();
            assert!(Kimi.install(&file, &format!("{MARK} x"), &[("SessionStart", None)]).is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
        let missing = dir.path().join("new/config.toml");
        Kimi.install(&missing, &format!("{MARK} x"), &[("SessionStart", None)]).unwrap();
        assert!(std::fs::read_to_string(&missing).unwrap().starts_with("[[hooks]]\nevent = \"SessionStart\"\n"));
    }
}
