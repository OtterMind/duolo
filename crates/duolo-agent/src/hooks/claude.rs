//! Claude Code's hooks (also Codex's, which have the same shape).

use serde_json::{json, Value};

use super::{Format, HookEvent, HookTarget, HOOK_TIMEOUT};
use crate::transcript::tool_target;

/// Claude Code (and Codex): `{"hooks": {"<event>": [{"matcher": …, "hooks": [{"type": "command", "command": …}]}]}}`,
/// each event on standard input with `hook_event_name`, `session_id`, `tool_name`, `tool_input`, `tool_use_id`.
#[derive(Debug)]
pub(crate) struct Claude;

impl Format for Claude {
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        events
            .iter()
            .map(|(event, matcher)| {
                let mut group =
                    json!({ "hooks": [{ "type": "command", "command": command, "timeout": HOOK_TIMEOUT }] });
                if let Some(matcher) = matcher {
                    group["matcher"] = json!(matcher);
                }
                (event.to_string(), json!([group]))
            })
            .collect()
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        let tool = || event["tool_name"].as_str().unwrap_or("tool").to_string();
        let id = || event["tool_use_id"].as_str().unwrap_or_default().to_string();
        let session = || event["session_id"].as_str().unwrap_or_default().to_string();
        match event["hook_event_name"].as_str()? {
            "SessionStart" => event["session_id"].as_str().map(|id| HookEvent::Session(id.to_string())),
            "PermissionRequest" => {
                Some(HookEvent::Approval { tool: tool(), target: tool_target(&event["tool_input"]) })
            }
            "StopFailure" => {
                event["error"].as_str().map(|e| HookEvent::Failed { error: e.to_string(), session: session() })
            }
            "UsageBack" => Some(HookEvent::UsageBack { session: session() }),
            "PreToolUse" => Some(HookEvent::ToolStarted { id: id(), tool: tool(), input: event["tool_input"].clone() }),
            "PostToolUse" | "PostToolUseFailure" => Some(HookEvent::ToolEnded { id: id(), tool: tool() }),
            "UserPromptSubmit" => Some(HookEvent::TurnStarted),
            // One that failed is a StopFailure instead; one the user cut short may have had no answer.
            "Stop" if only_commands_left(&event["background_tasks"]) => Some(HookEvent::TurnOver),
            "Stop" if event["is_interrupt"] != true => Some(HookEvent::Answered),
            _ => None,
        }
    }
}

/// Whether a turn ended (`Stop`) with something still running in the background, all of it commands and monitors:
/// `[{"id": …, "type": "shell", "status": "running", …}]`. An agent of its own at work (or a kind not known) is still
/// the task's work. With nothing left Claude Code reports that it is done by itself; and a user's hook may have
/// refused the stop, so the turn goes on.
fn only_commands_left(tasks: &Value) -> bool {
    let mut running = tasks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["status"] == "running")
        .map(|t| t["type"].as_str())
        .peekable();
    running.peek().is_some() && running.all(|kind| matches!(kind, Some("shell" | "monitor")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Claude Code 2.1.345 gives it.
    #[test]
    fn a_turn_over_with_commands_left() {
        let task =
            |kind: &str, status: &str| json!({"id": "b1", "type": kind, "status": status, "command": "sleep 45"});
        let stop = |tasks: Value| Claude.parse(&json!({"hook_event_name": "Stop", "background_tasks": tasks}));
        let answered = Some(HookEvent::Answered);
        assert_eq!(stop(json!([task("shell", "running")])), Some(HookEvent::TurnOver));
        assert_eq!(stop(json!([task("shell", "running"), task("monitor", "running")])), Some(HookEvent::TurnOver));
        assert_eq!(stop(json!([task("shell", "running"), task("subagent", "running")])), answered, "an agent at work");
        assert_eq!(stop(json!([task("shell", "completed")])), answered);
        assert_eq!(stop(json!([])), answered);
        assert_eq!(stop(Value::Null), answered, "an older version");
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "hi"});
        assert_eq!(Claude.parse(&prompt), Some(HookEvent::TurnStarted));
    }

    #[test]
    fn claude_settings_and_events() {
        let settings: Value =
            serde_json::from_str(&Claude.settings("\"/a b/duolo\" __hook", &[("SessionStart", None)])).unwrap();
        assert_eq!(settings["hooks"]["SessionStart"][0]["hooks"][0]["command"], "\"/a b/duolo\" __hook");
        assert_eq!(settings["hooks"].as_object().unwrap().len(), 1);
        let only: Value =
            serde_json::from_str(&Claude.settings("d", &[("PreToolUse", Some("AskUserQuestion"))])).unwrap();
        assert_eq!(only["hooks"]["PreToolUse"][0]["matcher"], "AskUserQuestion");

        let start = json!({"hook_event_name": "SessionStart", "session_id": "abc", "source": "clear"});
        assert_eq!(Claude.parse(&start), Some(HookEvent::Session("abc".into())));
        let ask = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash", "tool_input": {"command": "pnpm test\nmore", "description": "Run tests"}});
        assert_eq!(Claude.parse(&ask), Some(HookEvent::Approval { tool: "Bash".into(), target: "pnpm test".into() }));
        assert_eq!(Claude.parse(&json!({"hook_event_name": "Stop"})), Some(HookEvent::Answered));
        let limit = json!({"hook_event_name": "StopFailure", "error": "rate_limit", "error_details": "429"});
        assert_eq!(
            Claude.parse(&limit),
            Some(HookEvent::Failed { error: "rate_limit".into(), session: String::new() })
        );
        let pre = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_use_id": "t1", "tool_input": {"questions": []}});
        let started =
            HookEvent::ToolStarted { id: "t1".into(), tool: "AskUserQuestion".into(), input: json!({"questions": []}) };
        assert_eq!(Claude.parse(&pre), Some(started));
        let post = json!({"hook_event_name": "PostToolUse", "tool_name": "AskUserQuestion", "tool_use_id": "t1"});
        assert_eq!(Claude.parse(&post), Some(HookEvent::ToolEnded { id: "t1".into(), tool: "AskUserQuestion".into() }));
    }

    /// Devin's events have Claude Code's payloads (Orca reads them with Claude's fields, `devin-events.ts`).
    #[test]
    fn devin_events_read_as_claudes() {
        let devin = crate::hooks::format("devin").unwrap();
        let start = json!({"hook_event_name": "SessionStart", "session_id": "d1"});
        assert_eq!(devin.parse(&start), Some(HookEvent::Session("d1".into())));
        let ask =
            json!({"hook_event_name": "PermissionRequest", "tool_name": "exec", "tool_input": {"command": "git push"}});
        assert_eq!(devin.parse(&ask), Some(HookEvent::Approval { tool: "exec".into(), target: "git push".into() }));
        assert_eq!(devin.parse(&json!({"hook_event_name": "Stop", "is_interrupt": true})), None);
    }

    /// Agents whose hooks have Claude Code's shape, with payloads as they wrote them live.
    #[test]
    fn claude_shaped_agents_events() {
        // Qwen Code 0.29.5 / 0.30.6.
        let start = json!({"session_id": "e0d4", "transcript_path": "/q/e0d4.jsonl", "cwd": "/w", "hook_event_name": "SessionStart", "timestamp": "2026-12-18T17:05:21.007Z", "permission_mode": "default", "source": "startup", "model": "deepseek-v4-flash"});
        assert_eq!(Claude.parse(&start), Some(HookEvent::Session("e0d4".into())));
        let ask = json!({"session_id": "e0d4", "hook_event_name": "PermissionRequest", "permission_mode": "default", "tool_name": "run_shell_command", "tool_input": {"command": "touch duolo-q.txt", "description": "Create empty file duolo-q.txt"}});
        let approval = HookEvent::Approval { tool: "run_shell_command".into(), target: "touch duolo-q.txt".into() };
        assert_eq!(Claude.parse(&ask), Some(approval));
        let failed = json!({"session_id": "9404", "hook_event_name": "StopFailure", "error": "authentication_failed", "error_details": "401 Authentication Fails"});
        assert_eq!(
            Claude.parse(&failed),
            Some(HookEvent::Failed { error: "authentication_failed".into(), session: "9404".into() })
        );
        let form = json!({"hook_event_name": "PreToolUse", "tool_name": "ask_user_question", "tool_input": {"questions": []}, "tool_use_id": "toolu_1", "tool_call_id": "call_00"});
        let started = HookEvent::ToolStarted {
            id: "toolu_1".into(),
            tool: "ask_user_question".into(),
            input: json!({"questions": []}),
        };
        assert_eq!(Claude.parse(&form), Some(started));
        // CodeBuddy 2.189.0.
        let start = json!({"session_id": "01a2", "hook_event_name": "SessionStart", "source": "startup", "permission_mode": "default", "client": "CLI", "version": "2.189.0"});
        assert_eq!(Claude.parse(&start), Some(HookEvent::Session("01a2".into())));
        let ask = json!({"session_id": "01a2", "hook_event_name": "PermissionRequest", "tool_name": "Bash", "tool_input": {"command": "touch duolo-c.txt", "description": "Create empty file"}, "tool_use_id": "call_00", "permission_suggestions": []});
        assert_eq!(
            Claude.parse(&ask),
            Some(HookEvent::Approval { tool: "Bash".into(), target: "touch duolo-c.txt".into() })
        );
    }
}
