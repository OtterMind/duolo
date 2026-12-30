//! GitHub Copilot CLI's hooks.

use std::path::Path;

use anyhow::Result;
use serde_json::{json, Value};

use super::{flat, Format, HookEvent, HookTarget, Placed, HOOK_TIMEOUT};

/// Copilot: every `*.json` in `$COPILOT_HOME/hooks/` is a hooks file, so Duolo keeps its own one there (as Orca
/// does) and the user's are not touched. `{"version": 1, "hooks": {"<event>": [{"type": "command", "bash": …,
/// "timeoutSec": …, "matcher": …}]}}`; `bash` runs on macOS and Linux, `powershell` on Windows. Under Claude
/// Code's event names an event comes with Claude Code's fields (`hook_event_name`, `session_id`, …); `Notification`
/// keeps its own camelCase ones besides `hook_event_name` and `notification_type`.
///
/// Its `PermissionRequest` runs before Copilot decides, also for a call its settings or `--allow-all` let through,
/// so the request that is shown to the user is the `permission_prompt` notification (from 1.0.26 only for a prompt
/// actually shown), whose message is `<what>: <target>` ("Run command: pnpm test", "Edit file: /a/b.rs").
#[derive(Debug)]
pub(crate) struct Copilot;

impl Format for Copilot {
    fn settings(&self, command: &str, events: &[HookTarget]) -> String {
        flat::settings(self.hooks(command, events))
    }

    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        events
            .iter()
            .map(|(event, matcher)| {
                let mut entry = json!({ "type": "command", "timeoutSec": HOOK_TIMEOUT });
                if cfg!(windows) {
                    // PowerShell runs a quoted program only after `&`.
                    entry["powershell"] = json!(format!("& {command}"));
                } else {
                    entry["bash"] = json!(command);
                }
                if let Some(matcher) = matcher {
                    entry["matcher"] = json!(matcher);
                }
                (event.to_string(), json!([entry]))
            })
            .collect()
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        match event["hook_event_name"].as_str()? {
            "SessionStart" => event["session_id"].as_str().map(|id| HookEvent::Session(id.to_string())),
            "Notification" if event["notification_type"] == "permission_prompt" => {
                let message = event["message"].as_str().unwrap_or_default().trim();
                let (tool, target) = match message.split_once(": ") {
                    Some((tool, target)) => (tool.trim(), target.trim()),
                    None => (event["title"].as_str().unwrap_or("tool"), message),
                };
                let target = target.lines().next().unwrap_or_default();
                Some(HookEvent::Approval { tool: tool.to_string(), target: target.to_string() })
            }
            "UserPromptSubmit" => Some(HookEvent::TurnStarted),
            // Its main agent's turn (a subagent's is `SubagentStop`). It doesn't say what runs on in the background,
            // and reports working until that ends.
            "Stop" => Some(HookEvent::TurnOver),
            _ => None,
        }
    }

    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        flat::install(file, &self.hooks(command, events), &["bash", "powershell", "command"])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Payloads as Copilot 1.0.121 sent them to a hook.
    #[test]
    fn copilot_events() {
        let start = json!({"hook_event_name": "SessionStart", "session_id": "80511b80-fac5-444a-a256-3be4d00c028b", "timestamp": "2026-12-18T17:00:25.838Z", "cwd": "/w", "source": "new", "initial_prompt": "Run it"});
        assert_eq!(Copilot.parse(&start), Some(HookEvent::Session("80511b80-fac5-444a-a256-3be4d00c028b".into())));
        let shell = json!({"sessionId": "80511b80", "timestamp": 1797613233893u64, "cwd": "/w", "message": "Run command: echo duolo > out.txt", "title": "Permission needed", "hook_event_name": "Notification", "notification_type": "permission_prompt"});
        assert_eq!(
            Copilot.parse(&shell),
            Some(HookEvent::Approval { tool: "Run command".into(), target: "echo duolo > out.txt".into() })
        );
        let edit = json!({"sessionId": "44b6f124", "message": "Edit file: /w/notes.txt", "title": "Permission needed", "hook_event_name": "Notification", "notification_type": "permission_prompt"});
        assert_eq!(
            Copilot.parse(&edit),
            Some(HookEvent::Approval { tool: "Edit file".into(), target: "/w/notes.txt".into() })
        );
        let other = json!({"hook_event_name": "Notification", "notification_type": "elicitation_dialog", "message": "Pick a size"});
        assert_eq!(Copilot.parse(&other), None);
        // Sent before Copilot decides, also for a call it lets through without asking.
        let request = json!({"hookName": "permissionRequest", "sessionId": "65df91d7", "toolName": "bash", "toolInput": {"command": "echo two > out2.txt"}, "permissionSuggestions": []});
        assert_eq!(Copilot.parse(&request), None);
        let stop = json!({"hook_event_name": "Stop", "session_id": "65df91d7", "stop_reason": "end_turn"});
        assert_eq!(Copilot.parse(&stop), Some(HookEvent::TurnOver));
        let woken = json!({"hook_event_name": "UserPromptSubmit", "session_id": "65df91d7", "prompt": "<system_notification>\nShell command \"Sleep\" (shellId: 0) has completed successfully.\n</system_notification>"});
        assert_eq!(Copilot.parse(&woken), Some(HookEvent::TurnStarted));
    }

    #[test]
    fn copilot_hooks_are_a_file_of_duolos_own() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hooks/duolo.json");
        let command = super::super::shared_command(&dir.path().join("Duolo Test"), false);
        let events = [("SessionStart", None), ("Notification", Some("permission_prompt"))];
        Copilot.install(&file, &command, &events).unwrap();
        let first = std::fs::read_to_string(&file).unwrap();
        Copilot.install(&file, &command, &events).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first, "once");
        let config: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(config["version"], 1);
        let key = if cfg!(windows) { "powershell" } else { "bash" };
        let start = &config["hooks"]["SessionStart"];
        assert_eq!(start.as_array().unwrap().len(), 1);
        assert_eq!(start[0]["type"], "command");
        assert!(start[0][key].as_str().unwrap().ends_with(&command));
        assert_eq!(config["hooks"]["Notification"][0]["matcher"], "permission_prompt");
    }
}
