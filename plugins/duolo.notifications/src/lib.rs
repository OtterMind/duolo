//! Reminders: a built-in plugin (docs/builtin-plugins.md). Duolo sends every task's state (`task_states`)
//! each time it looks; the rules in [`policy`] decide when a change is worth telling the user, and the plugin
//! asks Duolo to do so (`notify/task`) and keeps the number on its icon up to date (`badge/set`). Which
//! channels a reminder goes to (a system notification, the phone, a sound) and the user's settings are
//! Duolo's business.

pub mod policy;

use std::sync::Arc;

use duolo_core::wire::TaskState;
use duolo_plugin_api::protocol::{
    method, BadgeParams, EventParams, InitializeResult, NoticeKind, PluginEvent, TaskNoticeParams, TaskStates,
};
use duolo_plugin_api::{HostApi, NativeEntry, NativePlugin, PluginError, TaskId};

use policy::{Seen, Watcher};

pub const PLUGIN_ID: &str = "duolo.notifications";

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry {
        id: PLUGIN_ID.into(),
        manifest: None,
        make: Arc::new(|| Box::new(Reminders::default())),
        own_process: false,
    }
}

#[derive(Default)]
struct Reminders {
    host: Option<Arc<dyn HostApi>>,
    watcher: Watcher,
    badge: Option<u32>,
}

impl NativePlugin for Reminders {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.host = Some(host);
        Ok(InitializeResult { commands: vec![], hooks: vec![], events: vec!["task_states".into()] })
    }

    fn event(&mut self, batch: EventParams) {
        // Only the latest states matter; older ones are already part of the watcher's history.
        let Some(states) = batch.events.into_iter().rev().find_map(|e| match e {
            PluginEvent::States(states) => Some(states),
            _ => None,
        }) else {
            return;
        };
        self.observe(&states);
    }
}

impl Reminders {
    fn observe(&mut self, states: &TaskStates) {
        let Some(host) = self.host.clone() else { return };
        let tasks: Vec<(u64, TaskState)> = states.tasks.iter().map(|t| (t.task.0, t.state)).collect();
        let seen: Vec<Seen> =
            states.tasks.iter().map(|t| Seen { id: t.task.0, state: t.state, waiting: &t.waiting }).collect();
        for notice in self.watcher.observe_waiting(states.at, &seen) {
            // An automation's finished tasks go to the dispatch bot's digest, not to the user.
            let automation = states.tasks.iter().any(|t| t.task.0 == notice.task && t.automation);
            if notice.kind == NoticeKind::Done && automation {
                continue;
            }
            let params = TaskNoticeParams {
                task: TaskId(notice.task),
                kind: notice.kind,
                state: notice.state,
                keys: notice.keys,
            };
            let _ = host.call(method::TASK_NOTICE, serde_json::to_value(params).unwrap_or_default());
        }
        let count = policy::badge_count(&tasks) as u32;
        if self.badge != Some(count) {
            self.badge = Some(count);
            let _ = host.call(method::BADGE, serde_json::to_value(BadgeParams { count }).unwrap_or_default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_plugin_api::protocol::{TaskStateEntry, TaskStatesKind};
    use serde_json::Value;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<(String, Value)>>);

    impl HostApi for Recorder {
        fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
            self.0.lock().unwrap().push((method.to_string(), params));
            Ok(Value::Null)
        }
    }

    fn states(at: u64, tasks: &[(u64, TaskState, bool)]) -> EventParams {
        let tasks = tasks
            .iter()
            .map(|&(task, state, automation)| TaskStateEntry { task: TaskId(task), state, automation, waiting: vec![] })
            .collect();
        EventParams {
            events: vec![PluginEvent::States(TaskStates { kind: TaskStatesKind::TaskStates, at, tasks })],
            dropped: 0,
        }
    }

    #[test]
    fn reminds_through_duolo_and_keeps_the_badge() {
        let host = Arc::new(Recorder::default());
        let mut plugin = Reminders::default();
        plugin.activate(host.clone()).unwrap();
        use TaskState::*;
        plugin.event(states(0, &[(1, Writing, false), (2, Writing, true)]));
        plugin.event(states(100, &[(1, NeedsYou, false), (2, Written, true)]));
        plugin.event(states(10_000, &[(1, NeedsYou, false), (2, Written, true)]));
        let calls = host.0.lock().unwrap().clone();
        let notices: Vec<&Value> = calls.iter().filter(|(m, _)| m == method::TASK_NOTICE).map(|(_, p)| p).collect();
        assert_eq!(notices.len(), 1, "the automation's finished task is not a reminder: {calls:?}");
        assert_eq!(notices[0]["task"], 1);
        assert_eq!(notices[0]["kind"], "needsYou");
        let badges: Vec<&Value> = calls.iter().filter(|(m, _)| m == method::BADGE).map(|(_, p)| &p["count"]).collect();
        assert_eq!(badges, [&Value::from(0), &Value::from(1)], "sent when it changes");
    }

    #[test]
    fn only_the_latest_states_in_a_batch_count() {
        let host = Arc::new(Recorder::default());
        let mut plugin = Reminders::default();
        plugin.activate(host.clone()).unwrap();
        let mut batch = states(0, &[(1, TaskState::Writing, false)]);
        batch.events.extend(states(1, &[(1, TaskState::NeedsYou, false)]).events);
        plugin.event(batch);
        let calls = host.0.lock().unwrap().clone();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].1["count"], 1, "the badge follows the latest states");
    }
}
