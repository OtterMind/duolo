//! Muse Code's hooks: Claude Code's events and payloads, installed as Orca does (`src/main/muse/`).
//!
//! Its `settings.json` points at one hooks file of Claude Code's layout (`managed_hooks_path`), and Muse passes a
//! hook only the environment variables `managed_hooks_env_vars` allows, so Duolo's variable is added there. The
//! hooks file beside it is Duolo's alone and written whole. A `managed_hooks_path` the user set to another file is
//! left as it is, and then Duolo installs none.

use std::path::Path;

use anyhow::Result;
use serde_json::{json, Value};

use super::{claude::Claude, edit, Format, HookEvent, HookTarget, Placed};
use crate::trust::retrying;

/// Duolo's hooks file, beside `settings.json`.
const HOOKS_FILE: &str = "duolo-hooks.json";

#[derive(Debug)]
pub(crate) struct Muse;

impl Format for Muse {
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        Claude.hooks(command, events)
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        // A subagent runs as its own session whose turn id is its session id (Muse 1.3, as Orca reads it): its
        // events are not the task's.
        let session = event["session_id"].as_str();
        if session.is_some() && event["turn_id"].as_str() == session {
            return None;
        }
        // It says that the turn failed, not why: the account's usage tells (`[account].checks_usage`).
        if event["hook_event_name"] == "StopFailure" {
            return Some(HookEvent::TurnFailed { model: event["model"].as_str().unwrap_or_default().to_string() });
        }
        Claude.parse(event)
    }

    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        let ours = file.with_file_name(HOOKS_FILE);
        let pointer = ours.display().to_string();
        let hooks = self.hooks(command, events);
        retrying(|| {
            let before = edit::read(file)?;
            let mut settings = edit::json_object(file, &before)?;
            match settings.get("managed_hooks_path") {
                None | Some(Value::Null) => {}
                Some(Value::String(path)) if *path == pointer => {}
                Some(other) => anyhow::bail!("managed_hooks_path in {} is the user's: {other}", file.display()),
            }
            // Written before settings.json points at it.
            let text = serde_json::to_string_pretty(&json!({ "hooks": hooks }))? + "\n";
            let was = edit::read(&ours)?;
            edit::write_own(&ours, &was, &text)?;
            // Muse refuses a settings file without its schema version.
            settings.entry("schema_version").or_insert(json!(1));
            settings.insert("managed_hooks_path".into(), json!(pointer));
            let allowed = settings.entry("managed_hooks_env_vars").or_insert_with(|| json!([]));
            if let Some(list) = allowed.as_array_mut() {
                let name = json!(duolo_core::hook::HOOK_DIR_ENV);
                if !list.contains(&name) {
                    list.push(name);
                }
            }
            let text = serde_json::to_string_pretty(&settings)? + "\n";
            edit::write(file, &before, &text)?;
            Ok(())
        })?;
        Ok(hooks
            .iter()
            .map(|(event, groups)| Placed { event: event.clone(), group: 0, handler: 0, entry: groups[0].clone() })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muse_points_its_settings_at_duolos_hooks_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, "\u{feff}{\"model\": \"m\", \"managed_hooks_env_vars\": [\"MINE\"]}").unwrap();
        Muse.install(&file, "d", &[("SessionStart", None), ("PermissionRequest", None)]).unwrap();
        let settings: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let ours = dir.path().join(HOOKS_FILE);
        assert_eq!(settings["managed_hooks_path"], ours.display().to_string());
        assert_eq!(settings["managed_hooks_env_vars"], json!(["MINE", "DUOLO_HOOK_DIR"]));
        assert_eq!((settings["model"].as_str(), settings["schema_version"].as_u64()), (Some("m"), Some(1)));
        let hooks: Value = serde_json::from_str(&std::fs::read_to_string(&ours).unwrap()).unwrap();
        assert_eq!(hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"], "d");
        assert_eq!(hooks["hooks"]["PermissionRequest"][0]["hooks"][0]["command"], "d");
        assert!(dir.path().join("settings.json.duolo-backup").exists());

        // Again: nothing more added.
        Muse.install(&file, "d", &[("SessionStart", None)]).unwrap();
        let again: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(again["managed_hooks_env_vars"], json!(["MINE", "DUOLO_HOOK_DIR"]));
        let hooks: Value = serde_json::from_str(&std::fs::read_to_string(&ours).unwrap()).unwrap();
        assert!(hooks["hooks"].get("PermissionRequest").is_none(), "written whole");
    }

    #[test]
    fn a_hooks_file_the_user_set_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let user = "{\"schema_version\": 1, \"managed_hooks_path\": \"/etc/muse-hooks.json\"}";
        std::fs::write(&file, user).unwrap();
        assert!(Muse.install(&file, "d", &[("SessionStart", None)]).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), user);
        assert!(!dir.path().join(HOOKS_FILE).exists());
        // Comments (it reads JSONC) are not JSON: left alone too.
        std::fs::write(&file, "{ // mine\n}").unwrap();
        assert!(Muse.install(&file, "d", &[("SessionStart", None)]).is_err());
    }

    #[test]
    fn muse_events_without_its_subagents() {
        let start = json!({"hook_event_name": "SessionStart", "session_id": "s1", "source": "startup"});
        assert_eq!(Muse.parse(&start), Some(HookEvent::Session("s1".into())));
        let child = json!({"hook_event_name": "SessionStart", "session_id": "c1", "turn_id": "c1"});
        assert_eq!(Muse.parse(&child), None);
        let ask = json!({"hook_event_name": "PermissionRequest", "session_id": "s1", "turn_id": "t1",
            "tool_name": "Bash", "tool_input": {"command": "rm -rf build"}});
        assert_eq!(Muse.parse(&ask), Some(HookEvent::Approval { tool: "Bash".into(), target: "rm -rf build".into() }));
        let failed = json!({"hook_event_name": "StopFailure", "session_id": "s1", "turn_id": "t1", "model": "spark"});
        assert_eq!(Muse.parse(&failed), Some(HookEvent::TurnFailed { model: "spark".into() }));
        let child = json!({"hook_event_name": "StopFailure", "session_id": "c1", "turn_id": "c1"});
        assert_eq!(Muse.parse(&child), None);
    }
}
