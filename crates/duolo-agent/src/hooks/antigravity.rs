//! Antigravity's hooks (`agy`), installed as Orca does (`src/main/antigravity/hook*.ts`) and checked live on 1.6.0.
//!
//! Its `~/.gemini/config/hooks.json` maps hook names to their events; Duolo's are all under its own name, written
//! whole, and the user's named hooks are left as they are. `SessionStart`, `PreInvocation`, `PostInvocation` and
//! `Stop` take a flat list of handlers; `PreToolUse` and `PostToolUse` take groups with a `matcher` (a regex on the
//! tool name). Each event comes on standard input in camelCase: `hookEventName`, `conversationId`,
//! `rootConversationId` (a subagent's differs from its own), and for a tool `toolCall` with `id`, `name`, `args`.
//! It reads the hook's standard output as its reply: empty for `PreToolUse` leaves the decision to it (any JSON,
//! even `{}`, overrides its reviewer), `{}` for the rest.

use std::path::Path;

use anyhow::Result;
use serde_json::{json, Value};

use super::{edit, Format, HookEvent, HookTarget, Placed, HOOK_TIMEOUT};
use crate::transcript::tool_target;
use crate::trust::retrying;

/// The hook name Duolo's events go under.
const NAME: &str = "duolo";

#[derive(Debug)]
pub(crate) struct Antigravity;

impl Antigravity {
    /// The handler for `event`: the command answers with the reply that changes nothing.
    fn handler(command: &str, event: &str) -> Value {
        let command = match event {
            "PreToolUse" => command.to_string(),
            "Stop" => Self::reply(command, r#"{"decision":""}"#),
            _ => Self::reply(command, "{}"),
        };
        let command = if cfg!(windows) { command } else { edit::sh_c(&command) };
        json!({ "type": "command", "command": command, "timeout": HOOK_TIMEOUT })
    }

    fn reply(command: &str, reply: &str) -> String {
        if cfg!(windows) {
            // cmd.exe: `echo` prints the rest of the line as it is.
            format!("{command} & echo {reply}")
        } else {
            format!("{command}; printf '%s\\n' '{reply}'")
        }
    }
}

impl Format for Antigravity {
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        events
            .iter()
            .map(|(event, matcher)| {
                let handler = Self::handler(command, event);
                let entry = if matches!(*event, "PreToolUse" | "PostToolUse") {
                    json!({ "matcher": matcher.unwrap_or("*"), "hooks": [handler] })
                } else {
                    handler
                };
                (event.to_string(), json!([entry]))
            })
            .collect()
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        let conversation = event["conversationId"].as_str()?;
        // A subagent's conversation: not the task's.
        for key in ["rootConversationId", "parentConversationId"] {
            if event[key].as_str().is_some_and(|other| other != conversation) {
                return None;
            }
        }
        let call = &event["toolCall"];
        match event["hookEventName"].as_str()? {
            "SessionStart" => Some(HookEvent::Session(conversation.to_string())),
            // Its tool for asking the user's leave (`ask_permission`, its arguments `Action` and the like).
            "PreToolUse" if call["name"].as_str() == Some("ask_permission") => {
                let args = &call["args"];
                let target = Some(tool_target(args)).filter(|t| !t.is_empty()).unwrap_or_else(|| {
                    args.as_object()
                        .and_then(|a| a.values().find_map(Value::as_str))
                        .map(|s| s.lines().next().unwrap_or_default().chars().take(160).collect())
                        .unwrap_or_default()
                });
                Some(HookEvent::Approval { tool: "ask_permission".into(), target })
            }
            // Its `error` is only words for the user.
            "Stop" if event["terminationReason"].as_str() == Some("ERROR") => {
                Some(HookEvent::TurnFailed { model: event["modelName"].as_str().unwrap_or_default().to_string() })
            }
            _ => None,
        }
    }

    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        let hooks = self.hooks(command, events);
        retrying(|| {
            let before = edit::read(file)?;
            let mut config = edit::json_object(file, &before)?;
            config.insert(NAME.into(), Value::Object(hooks.clone()));
            let text = serde_json::to_string_pretty(&config)? + "\n";
            edit::write(file, &before, &text)
        })?;
        Ok(hooks
            .iter()
            .map(|(event, entries)| Placed { event: event.clone(), group: 0, handler: 0, entry: entries[0].clone() })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duolos_hooks_go_under_its_own_name() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hooks.json");
        let user = json!({"orca-status": {"Stop": [{"type": "command", "command": "orca"}]}, "duolo": {"Stop": []}});
        std::fs::write(&file, user.to_string()).unwrap();
        let events = [("SessionStart", None), ("PreToolUse", Some("^ask_permission$"))];
        Antigravity.install(&file, ": duolo-hook; run", &events).unwrap();
        let config: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["orca-status"], user["orca-status"], "the user's are left as they are");
        let ours = config["duolo"].as_object().unwrap();
        assert_eq!(ours.keys().collect::<Vec<_>>(), ["SessionStart", "PreToolUse"], "written whole");
        let start = &ours["SessionStart"][0];
        assert_eq!((start["type"].as_str(), start["timeout"].as_u64()), (Some("command"), Some(HOOK_TIMEOUT)));
        let tool = &ours["PreToolUse"][0];
        assert_eq!(tool["matcher"], "^ask_permission$");
        if cfg!(unix) {
            assert_eq!(start["command"], r#"sh -c ': duolo-hook; run; printf '\''%s\n'\'' '\''{}'\'''"#);
            assert_eq!(tool["hooks"][0]["command"], "sh -c ': duolo-hook; run'", "no reply");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_command_replies_as_agy_expects() {
        let run = |event: &str| {
            let command = Antigravity::handler("cat >/dev/null", event)["command"].as_str().unwrap().to_string();
            let script = command.strip_prefix("sh -c ").unwrap();
            // Unquote as agy's own `sh -c` would, by running it through a shell.
            let out = duolo_core::process::command("sh")
                .args(["-c", &format!("eval {script}")])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run("SessionStart"), "{}\n");
        assert_eq!(run("Stop"), "{\"decision\":\"\"}\n");
        assert_eq!(run("PreToolUse"), "");
    }

    /// Payloads as agy 1.6.0 sent them (a live run), and Orca's fixture for `ask_permission`.
    #[test]
    fn antigravity_events() {
        let start = json!({"artifactDirectoryPath": "/h/.gemini/antigravity-cli/brain/76dbd53c-2897-4537-ba2a-1afc19459de7",
            "conversationId": "76dbd53c-2897-4537-ba2a-1afc19459de7", "cwd": "/w", "hookEventName": "SessionStart",
            "lastUserInput": "Reply with just the word ok.", "modelName": "gemini-4-neon-high",
            "rootConversationId": "76dbd53c-2897-4537-ba2a-1afc19459de7", "workspacePaths": ["/w"]});
        assert_eq!(Antigravity.parse(&start), Some(HookEvent::Session("76dbd53c-2897-4537-ba2a-1afc19459de7".into())));
        let child = json!({"hookEventName": "SessionStart", "conversationId": "c", "rootConversationId": "r"});
        assert_eq!(Antigravity.parse(&child), None);
        let ask = json!({"hookEventName": "PreToolUse", "conversationId": "r", "stepIdx": 4,
            "toolCall": {"id": "call-perm", "name": "ask_permission", "args": {"Action": "Run"}}});
        assert_eq!(
            Antigravity.parse(&ask),
            Some(HookEvent::Approval { tool: "ask_permission".into(), target: "Run".into() })
        );
        let other = json!({"hookEventName": "PreToolUse", "conversationId": "r", "toolCall": {"name": "run_command", "args": {"CommandLine": "ls"}}});
        assert_eq!(Antigravity.parse(&other), None);
        let stop = json!({"hookEventName": "Stop", "conversationId": "r", "terminationReason": "NO_TOOL_CALL"});
        assert_eq!(Antigravity.parse(&stop), None);
        // As agy 1.6.3 sent it, in the terminal and over ACP alike, for a turn the provider refused.
        let failed = json!({"hookEventName": "Stop", "conversationId": "r", "rootConversationId": "r",
            "terminationReason": "ERROR", "error": "API key not valid.", "fullyIdle": true, "modelName": "gemini-4-neon-high"});
        assert_eq!(Antigravity.parse(&failed), Some(HookEvent::TurnFailed { model: "gemini-4-neon-high".into() }));
    }
}
