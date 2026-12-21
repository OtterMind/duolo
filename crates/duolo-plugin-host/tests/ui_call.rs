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
        CommandResult { ok: true, task: None, error: None, ..Default::default() }
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
    fn open_url(&self, url: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(("url/open".into(), json!(url)));
        Ok(())
    }
    fn task_call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.calls.lock().unwrap().push((method.into(), params));
        if method == "review/cancel" {
            return Err(duolo_core::UserError::NoRemote.into());
        }
        Ok(json!({ "files": [] }))
    }
}

/// Three plugins in development (which get what they ask for): one reads diffs and starts reviews, one only
/// opens terminals, one opens web pages.
fn host() -> (tempfile::TempDir, Arc<FakeDesk>, Host) {
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    let plugins = [
        ("acme.diff", r#"["git:read", "task:write"]"#),
        ("acme.shell", r#"["terminal:open"]"#),
        ("acme.links", r#"["url:open"]"#),
    ];
    for (id, capabilities) in plugins {
        let dir = root.path().join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nexecution = \"program\"\n\
             capabilities = {capabilities}\n[main]\ncommand = \"node\"\n"
        );
        std::fs::write(dir.join(duolo_plugin_api::MANIFEST_FILE), manifest).unwrap();
        duolo_plugin_host::state::set_dev(&paths.plugin_state_file(), &dir, true).unwrap();
    }
    let desk = Arc::new(FakeDesk::default());
    let host = Host::start(paths, desk.clone(), HostOptions { schedules: false, ..HostOptions::default() });
    (root, desk, host)
}

#[test]
fn panels_call_what_their_plugin_may() {
    let (_root, desk, host) = host();
    assert_eq!(host.ui_call("acme.diff", "git/changes", json!({ "task": 3 })).unwrap(), json!({ "files": [] }));
    assert_eq!(desk.calls.lock().unwrap()[0], ("git/changes".to_string(), json!({ "task": 3 })));
    // This one has no git:read.
    duolo_core::i18n::set_locale("en");
    let refused = host.ui_call("acme.shell", "git/changes", json!({ "task": 3 })).unwrap_err();
    let shown = refused.downcast_ref::<duolo_core::UserError>().expect("a refusal the user can read").localized();
    assert!(shown.contains("did not grant"), "{shown}");
    assert_eq!(desk.calls.lock().unwrap().len(), 1, "a refused call never reaches the app");
    assert!(host.ui_call("acme.unknown", "git/changes", json!({ "task": 3 })).is_err());
    host.shutdown();
}

#[test]
fn errors_from_the_app_keep_their_code() {
    let (_root, _desk, host) = host();
    let err = host.ui_call("acme.diff", "review/cancel", json!({ "task": 3 })).unwrap_err();
    assert_eq!(err.downcast_ref::<duolo_core::UserError>(), Some(&duolo_core::UserError::NoRemote));
    host.shutdown();
}

#[test]
fn panels_open_web_pages_with_url_open() {
    let (_root, desk, host) = host();
    let page = json!({ "url": "https://github.com/OtterMind/duolo/issues/new" });
    assert_eq!(host.ui_call("acme.links", "url/open", page.clone()).unwrap(), Value::Null);
    assert_eq!(desk.calls.lock().unwrap()[..], [("url/open".to_string(), page["url"].clone())]);
    // Without the capability, and anything but https: refused before reaching the app.
    assert!(host.ui_call("acme.shell", "url/open", page).is_err());
    for url in ["http://example.com", "file:///etc/passwd", "javascript:alert(1)"] {
        assert!(host.ui_call("acme.links", "url/open", json!({ "url": url })).is_err(), "{url}");
    }
    assert_eq!(desk.calls.lock().unwrap().len(), 1);
    host.shutdown();
}
