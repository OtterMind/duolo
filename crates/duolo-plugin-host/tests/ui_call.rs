//! Calls from a plugin's own panels (`Host::ui_call`): the plugin's capabilities apply, as for its program.

use std::sync::{Arc, Mutex};

use duolo_core::Paths;
use duolo_plugin_api::{Command, CommandResult, Overview, TaskEvent, TaskId};
use duolo_plugin_host::{Desk, Host, HostOptions};
use serde_json::{json, Value};

#[derive(Default)]
struct FakeDesk {
    calls: Mutex<Vec<(String, Value)>>,
}

impl Desk for FakeDesk {
    fn overview(&self) -> Overview {
        Overview::default()
    }
    fn events_since(&self, _: TaskId, _: u64) -> Vec<TaskEvent> {
        Vec::new()
    }
    fn execute(&self, _: &str, _: Command) -> CommandResult {
        CommandResult { ok: true, task: None, error: None }
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
    fn task_call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.calls.lock().unwrap().push((method.into(), params));
        if method == "review/cancel" {
            return Err(duolo_core::UserError::NoRemote.into());
        }
        Ok(json!({ "files": [] }))
    }
}

fn host() -> (tempfile::TempDir, Arc<FakeDesk>, Host) {
    let root = tempfile::tempdir().unwrap();
    let desk = Arc::new(FakeDesk::default());
    let host =
        Host::start(Paths::at(root.path()), desk.clone(), HostOptions { schedules: false, ..HostOptions::default() });
    (root, desk, host)
}

#[test]
fn panels_call_what_their_plugin_may() {
    let (_root, desk, host) = host();
    // The changes panel's plugin has git:read.
    assert_eq!(host.ui_call("duolo.changes", "git/changes", json!({ "task": 3 })).unwrap(), json!({ "files": [] }));
    assert_eq!(desk.calls.lock().unwrap()[0], ("git/changes".to_string(), json!({ "task": 3 })));
    // The terminal panel's plugin does not.
    duolo_core::i18n::set_locale("en");
    let refused = host.ui_call("duolo.terminal", "git/changes", json!({ "task": 3 })).unwrap_err();
    let shown = refused.downcast_ref::<duolo_core::UserError>().expect("a refusal the user can read").localized();
    assert!(shown.contains("did not grant"), "{shown}");
    assert_eq!(desk.calls.lock().unwrap().len(), 1, "a refused call never reaches the app");
    assert!(host.ui_call("acme.unknown", "git/changes", json!({ "task": 3 })).is_err());
    host.shutdown();
}

#[test]
fn errors_from_the_app_keep_their_code() {
    let (_root, _desk, host) = host();
    let err = host.ui_call("duolo.review", "review/cancel", json!({ "task": 3 })).unwrap_err();
    assert_eq!(err.downcast_ref::<duolo_core::UserError>(), Some(&duolo_core::UserError::NoRemote));
    host.shutdown();
}
