//! ZCode's hooks: Claude Code's events, groups and payloads, kept in its settings file under `hooks.events` and run only
//! while `hooks.enabled` is true (it is off by default; Orca turns it on too, `src/main/zcode/hook-settings.ts`).
//!
//! ZCode writes the whole settings file at its first launch, so nothing is installed before that. Hooks the user wrote
//! and left off stay off: turning theirs on isn't Duolo's to do.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::{json, Value};

use super::{claude::Claude, edit, is_ours, Format, HookEvent, HookTarget, Placed};
use crate::trust::retrying;

#[derive(Debug)]
pub(crate) struct Zcode;

impl Format for Zcode {
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        Claude.hooks(command, events)
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        Claude.parse(event)
    }

    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        let mine = self.hooks(command, events);
        retrying(|| {
            let before = edit::read(file)?;
            anyhow::ensure!(!before.is_empty(), "{} is not there yet: ZCode writes it first", file.display());
            let mut settings = edit::json_object(file, &before)?;
            let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
            let hooks = hooks.as_object_mut().context("hooks is not an object")?;
            let on = hooks.get("enabled") == Some(&json!(true));
            let all = hooks.entry("events").or_insert_with(|| json!({}));
            let all = all.as_object_mut().context("hooks.events is not an object")?;
            let ours = |group: &Value| {
                let commands = group["hooks"].as_array().into_iter().flatten();
                commands.filter_map(|h| h["command"].as_str()).any(is_ours)
            };
            let theirs = all.values().filter_map(Value::as_array).flatten().any(|group| !ours(group));
            anyhow::ensure!(on || !theirs, "the user's hooks in {} are off", file.display());
            let mut placed = Vec::new();
            for (event, groups) in &mine {
                let list = all.entry(event.clone()).or_insert_with(|| json!([]));
                let list = list.as_array_mut().context("hook event is not a list")?;
                let at = list.iter().position(ours);
                let group = at.unwrap_or(list.len());
                match at {
                    Some(at) => {
                        let alone = list[at]["hooks"].as_array().is_some_and(|h| h.len() == 1);
                        anyhow::ensure!(alone, "mixed hook group");
                        list[at] = groups[0].clone();
                    }
                    None => list.push(groups[0].clone()),
                }
                placed.push(Placed { event: event.clone(), group, handler: 0, entry: groups[0].clone() });
            }
            hooks.insert("enabled".into(), json!(true));
            let text = serde_json::to_string_pretty(&settings)? + "\n";
            edit::write(file, &before, &text)?;
            Ok(placed)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::MARK;
    use super::*;

    const EVENTS: &[HookTarget] = &[("SessionStart", None), ("PermissionRequest", None)];

    fn read(file: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
    }

    #[test]
    fn hooks_go_under_events_and_are_turned_on() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("setting.json");
        assert!(Zcode.install(&file, "d", EVENTS).is_err() && !file.exists(), "ZCode writes its settings first");
        // As ZCode 4.2.1 writes them, shortened.
        let fresh = json!({"ui": {"theme": "auto"}, "hooks": {"enabled": false, "timeoutMs": 60000, "events": {"SessionStart": [], "Stop": []}}});
        std::fs::write(&file, fresh.to_string()).unwrap();
        Zcode.install(&file, &format!("{MARK} old"), EVENTS).unwrap();
        let placed = Zcode.install(&file, &format!("{MARK} new"), EVENTS).unwrap();
        assert!(placed.len() == 2 && placed.iter().all(|p| p.group == 0));
        let now = read(&file);
        assert_eq!((&now["ui"], &now["hooks"]["enabled"]), (&fresh["ui"], &json!(true)));
        let start = now["hooks"]["events"]["SessionStart"].as_array().unwrap();
        assert_eq!((start.len(), &start[0]["hooks"][0]["command"]), (1, &json!(format!("{MARK} new"))));
    }

    #[test]
    fn the_users_hooks_stay_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("setting.json");
        let user = |enabled: bool| {
            let mine = json!({"hooks": [{"type": "command", "command": "guard.sh"}]});
            json!({"hooks": {"enabled": enabled, "events": {"SessionStart": [mine]}}}).to_string()
        };
        std::fs::write(&file, user(false)).unwrap();
        assert!(Zcode.install(&file, &format!("{MARK} d"), EVENTS).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), user(false), "theirs are off: left off");
        std::fs::write(&file, user(true)).unwrap();
        let placed = Zcode.install(&file, &format!("{MARK} d"), EVENTS).unwrap();
        let at = |event: &str| placed.iter().find(|p| p.event == event).unwrap().group;
        assert_eq!((at("SessionStart"), at("PermissionRequest")), (1, 0));
        assert_eq!(read(&file)["hooks"]["events"]["SessionStart"][0]["hooks"][0]["command"], "guard.sh");
    }

    /// As ZCode 4.2.1 sent it, shortened.
    #[test]
    fn events_read_as_claudes() {
        let ask = json!({"hookEventName": "PermissionRequest", "hook_event_name": "PermissionRequest", "session_id": "sess_68b0", "tool_name": "Bash", "tool_input": {"command": "touch made.txt", "description": "make"}});
        let approval = HookEvent::Approval { tool: "Bash".into(), target: "touch made.txt".into() };
        assert_eq!(Zcode.parse(&ask), Some(approval));
        let start = json!({"hook_event_name": "SessionStart", "session_id": "sess_68b0", "source": "startup"});
        assert_eq!(Zcode.parse(&start), Some(HookEvent::Session("sess_68b0".into())));
    }
}
