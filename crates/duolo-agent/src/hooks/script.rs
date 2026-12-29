//! Hooks for an agent that has no hook commands but loads scripts of its own (OpenCode's plugins, Pi's extensions),
//! as Orca reports their events: Duolo writes one such script, which reports the events a hook would, in the same
//! way (a file in `DUOLO_HOOK_DIR` each, see `duolo_core::hook`) and shape (Claude Code's `hook_event_name`,
//! `session_id`, `tool_name`, `tool_input`, `tool_use_id`, `error`), so they are read as Claude Code's.
//!
//! The declaration's `[hooks].events` (and `matchers`) name them as Claude Code does; the script maps the agent's
//! own events onto them, and reports only those listed, for the listed tools. The agent loads the script from
//! its own directory on each start. It stays inactive outside Duolo. An existing script with the same name
//! written by someone else is left alone.

use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::claude::Claude;
use super::{Format, HookEvent, HookTarget, Placed};
use crate::transcript::tool_target;
use crate::trust::{replace, retrying};

/// What each script starts with: its first line says it is Duolo's.
const PRELUDE: &str = include_str!("script.js");
const EVENTS: &str = "__DUOLO_EVENTS__";

#[derive(Debug)]
pub(crate) struct Script {
    /// The agent's part: what it loads, calling the prelude's `duoloWanted` and `duoloReport`.
    body: &'static str,
}

/// OpenCode's plugin: V2's `setup` and V1's `server` report the same session, permission, failure and tool events.
pub(crate) const OPENCODE: Script = Script { body: include_str!("opencode.js") };

/// Pi's extension: `session_start` → SessionStart (its session id), `tool_execution_start` / `end` → PreToolUse /
/// PostToolUse.
pub(crate) const PI: Script = Script { body: include_str!("pi.js") };

impl Format for Script {
    /// The script, reporting these events.
    fn settings(&self, command: &str, events: &[HookTarget]) -> String {
        let events = Value::Object(self.hooks(command, events)).to_string();
        PRELUDE.replacen(EVENTS, &events, 1) + self.body
    }

    /// The events, each with its matcher or null (the script reports them itself, running no command).
    fn hooks(&self, _command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        events.iter().map(|(event, matcher)| (event.to_string(), json!(matcher))).collect()
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        match Claude.parse(event)? {
            // A permission's input is what it asks for: a command or path, else the patterns it would allow.
            HookEvent::Approval { tool, target } if target.is_empty() => {
                let input = &event["tool_input"];
                let target = match input["filepath"].as_str() {
                    Some(path) => tool_target(&json!({ "path": path })),
                    None => {
                        let patterns = input["patterns"].as_array().map(Vec::as_slice).unwrap_or_default();
                        let patterns: Vec<&str> = patterns.iter().filter_map(Value::as_str).collect();
                        tool_target(&json!({ "command": patterns.join(" ") }))
                    }
                };
                Some(HookEvent::Approval { tool, target })
            }
            found => Some(found),
        }
    }

    /// Writes the script as `file` (in the agent's own folder of scripts), when it changed. A file there that is not
    /// Duolo's is left alone.
    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        let text = self.settings(command, events);
        let first = PRELUDE.lines().next().unwrap_or_default();
        retrying(|| {
            let before = match std::fs::read_to_string(file) {
                Ok(before) => before,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err).with_context(|| format!("cannot read {}", file.display())),
            };
            if before == text {
                return Ok(());
            }
            if !before.is_empty() && !before.starts_with(first) {
                bail!("{} is not Duolo's", file.display());
            }
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
            replace(file, &before, &text)
        })?;
        Ok(Vec::new())
    }

    /// Deletes the script, only when it is Duolo's.
    fn leave_out(&self, file: &Path) -> Result<()> {
        let first = PRELUDE.lines().next().unwrap_or_default();
        match std::fs::read_to_string(file) {
            Ok(text) if text.starts_with(first) => {
                std::fs::remove_file(file).with_context(|| format!("cannot delete {}", file.display()))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_reports_the_events_listed() {
        let script = PI.settings("unused", &[("SessionStart", None), ("PreToolUse", Some("^ask$"))]);
        assert!(script.starts_with(PRELUDE.lines().next().unwrap()));
        assert!(script.contains(r#"const DUOLO_EVENTS = {"SessionStart":null,"PreToolUse":"^ask$"};"#));
        assert!(!script.contains(EVENTS));
        assert!(script.ends_with(PI.body));
    }

    #[test]
    fn opencode_upgrades_its_plugin_and_reports_the_same_hooks_on_both_apis() {
        use duolo_core::{hook, process, AgentKind};

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".config/opencode/plugins/duolo-hooks.js");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let legacy = format!("{}\nexport const DuoloHooks = async () => ({{}});\n", PRELUDE.lines().next().unwrap());
        std::fs::write(&file, legacy).unwrap();
        let registry = crate::Registry::builtin();
        let plugin = registry.get(&AgentKind("opencode".into())).unwrap();
        let home = crate::Home::At(dir.path().into());
        let install =
            |version| plugin.install_hooks(Path::new("duolo"), Some(version), &home, None, dir.path()).unwrap();
        assert!(!install("1.18.28"));
        std::fs::write(dir.path().join(".config/opencode/package-lock.json"), OPENCODE_LOCK).unwrap();
        assert!(install("1.19.6"));
        let installed = std::fs::read_to_string(&file).unwrap();
        assert!(installed.contains("export default"));
        assert!(installed.contains("async setup(ctx)"));
        assert!(!installed.contains("export const DuoloHooks"));
        assert!(install("2.6.6"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), installed);

        let Some(node) = process::find("node") else { return };
        std::fs::rename(file, dir.path().join("duolo-hooks.mjs")).unwrap();
        let output = process::command(node)
            .current_dir(dir.path())
            .env(hook::HOOK_DIR_ENV, dir.path())
            .env_remove("DUOLO_HOOK_PID")
            .args(["--input-type=module", "-e", include_str!("opencode-test.mjs")])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let expected = [
            json!({"hook_event_name":"SessionStart", "session_id":"s"}),
            json!({"hook_event_name":"PermissionRequest", "session_id":"s", "tool_name":"edit",
                   "tool_input":{"filepath":"src/a.rs", "patterns":["src/*"]}}),
            json!({"hook_event_name":"StopFailure", "session_id":"s", "error":"provider.auth"}),
            json!({"hook_event_name":"PreToolUse", "session_id":"s", "tool_name":"question", "tool_use_id":"t",
                   "tool_input":{"questions":[]}}),
            json!({"hook_event_name":"PostToolUse", "session_id":"s", "tool_name":"question", "tool_use_id":"t"}),
        ];
        let events = hook::take_events(dir.path());
        // Only V1 says it waits for the usage to come back.
        let mut v1 = expected.to_vec();
        v1.insert(3, json!({"hook_event_name":"StopFailure", "session_id":"s", "error":"account_rate_limit"}));
        v1.insert(4, json!({"hook_event_name":"UsageBack", "session_id":"s"}));
        assert_eq!(events, [expected.as_slice(), v1.as_slice()].concat());
    }

    const OPENCODE_LOCK: &str = r#"{"packages": {"node_modules/@opencode-ai/plugin": {"version": "1.19.6"}}}"#;

    /// V1 shows nothing until its download is done when any plugin is there: Duolo's is never why it waits.
    #[test]
    fn opencodes_plugin_waits_for_its_download() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".config/opencode");
        let file = config.join("plugins/duolo-hooks.js");
        let registry = crate::Registry::builtin();
        let plugin = registry.get(&duolo_core::AgentKind("opencode".into())).unwrap();
        let home = crate::Home::At(dir.path().into());
        let install =
            |version| plugin.install_hooks(Path::new("duolo"), Some(version), &home, None, dir.path()).unwrap();
        let pending = |version| plugin.first_start_pending(Some(version), &home, dir.path());

        assert!(pending("1.19.6") && !install("1.19.6") && !file.exists());
        // V2 doesn't wait for it.
        assert!(!pending("2.6.6") && install("2.6.6"));
        // Placed before, and there is something to download again: every start would wait for it.
        std::fs::create_dir_all(config.join("node_modules")).unwrap();
        assert!(!install("1.19.6") && !file.exists());
        std::fs::write(&file, "// the user's own\n").unwrap();
        assert!(!install("1.19.6"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "// the user's own\n", "left alone");
        std::fs::remove_file(&file).unwrap();
        // The user's own packages, without the one it installs.
        std::fs::write(config.join("package-lock.json"), r#"{"packages":{"node_modules/left-pad":{}}}"#).unwrap();
        assert!(pending("1.19.6") && !install("1.19.6"));
        std::fs::write(config.join("package-lock.json"), OPENCODE_LOCK).unwrap();
        assert!(!pending("1.19.6") && install("1.19.6") && file.exists());
    }

    #[test]
    fn the_script_is_written_into_the_agents_folder_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plugins").join("duolo-hooks.js");
        let user = dir.path().join("plugins").join("theirs.js");
        assert_eq!(OPENCODE.install(&file, "", &[("SessionStart", None)]).unwrap(), []);
        std::fs::write(&user, "export const Theirs = async () => ({})").unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains(r#"{"SessionStart":null}"#));
        OPENCODE.install(&file, "", &[("PermissionRequest", None)]).unwrap();
        assert!(std::fs::read_to_string(&file).unwrap().contains(r#"{"PermissionRequest":null}"#), "rewritten");
        assert_eq!(std::fs::read_to_string(&user).unwrap(), "export const Theirs = async () => ({})");

        std::fs::write(&file, "// the user's own\n").unwrap();
        assert!(OPENCODE.install(&file, "", &[("SessionStart", None)]).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "// the user's own\n", "left alone");
    }

    /// As the scripts reported them, live: OpenCode 1.19.6, Pi 1.6.0.
    #[test]
    fn script_events_read_as_hooks() {
        let start = json!({"hook_event_name": "SessionStart", "session_id": "ses_d75e4667fffeie3DUZJWue6Tvt"});
        assert_eq!(OPENCODE.parse(&start), Some(HookEvent::Session("ses_d75e4667fffeie3DUZJWue6Tvt".into())));
        let bash = json!({"hook_event_name": "PermissionRequest", "session_id": "s", "tool_name": "bash", "tool_input": {"command": "echo duolo", "patterns": ["echo duolo"]}});
        assert_eq!(
            OPENCODE.parse(&bash),
            Some(HookEvent::Approval { tool: "bash".into(), target: "echo duolo".into() })
        );
        let edit = json!({"hook_event_name": "PermissionRequest", "tool_name": "edit", "tool_input": {"filepath": "/w/a.rs", "diff": "…", "patterns": ["a.rs"]}});
        assert_eq!(OPENCODE.parse(&edit), Some(HookEvent::Approval { tool: "edit".into(), target: "/w/a.rs".into() }));
        let other = json!({"hook_event_name": "PermissionRequest", "tool_name": "external_directory", "tool_input": {"patterns": ["/a/*", "/b/*"]}});
        assert_eq!(
            OPENCODE.parse(&other),
            Some(HookEvent::Approval { tool: "external_directory".into(), target: "/a/* /b/*".into() })
        );
        let failed = json!({"hook_event_name": "StopFailure", "session_id": "s", "error": "ProviderAuthError"});
        assert_eq!(
            OPENCODE.parse(&failed),
            Some(HookEvent::Failed { error: "ProviderAuthError".into(), session: "s".into() })
        );
        let back = json!({"hook_event_name": "UsageBack", "session_id": "s"});
        assert_eq!(OPENCODE.parse(&back), Some(HookEvent::UsageBack { session: "s".into() }));
        let questions = json!({"questions": [{"question": "Which color do you prefer?", "header": "Color", "options": [{"label": "Red", "description": "Red"}, {"label": "Blue", "description": "Blue"}]}]});
        let ask = json!({"hook_event_name": "PreToolUse", "session_id": "s", "tool_name": "question", "tool_use_id": "chatcmpl-tool-9e9e3fb889083bc9", "tool_input": questions});
        let started = HookEvent::ToolStarted {
            id: "chatcmpl-tool-9e9e3fb889083bc9".into(),
            tool: "question".into(),
            input: questions.clone(),
        };
        assert_eq!(OPENCODE.parse(&ask), Some(started));
        let done = json!({"hook_event_name": "PostToolUse", "session_id": "s", "tool_name": "question", "tool_use_id": "chatcmpl-tool-9e9e3fb889083bc9"});
        assert_eq!(
            OPENCODE.parse(&done),
            Some(HookEvent::ToolEnded { id: "chatcmpl-tool-9e9e3fb889083bc9".into(), tool: "question".into() })
        );
        let pi = json!({"hook_event_name": "SessionStart", "session_id": "0123abcd-feed-4bee-8000-000000000001"});
        assert_eq!(PI.parse(&pi), Some(HookEvent::Session("0123abcd-feed-4bee-8000-000000000001".into())));
    }
}
