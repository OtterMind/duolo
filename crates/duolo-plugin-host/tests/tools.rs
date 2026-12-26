//! Tools for agents (`agent_tools`, `tool/call`), grants of a plugin's resources (`grants/*`), its passwords
//! (`secrets/*`) and the read of Duolo's old state (`legacy/state`), with a built-in plugin.

use std::sync::{Arc, Mutex};

use duolo_core::Paths;
use duolo_plugin_api::protocol::{
    method, CommandRunParams, ErrorCode, GrantInheritParams, GrantSetParams, InitializeResult, ProjectGrants,
    ToolCallParams,
};
use duolo_plugin_api::{
    Command, CommandResult, HostApi, NativeEntry, NativePlugin, Overview, PluginError, TaskEvent, TaskId,
};
use duolo_plugin_host::secrets::MemorySecrets;
use duolo_plugin_host::{Desk, Host, HostError, HostOptions};
use serde_json::{json, Value};

#[derive(Default)]
struct FakeDesk {
    grants: Mutex<Vec<String>>,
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
    fn plugin_grants(&self, plugin: &str, project: &str) -> anyhow::Result<ProjectGrants> {
        self.grants.lock().unwrap().push(format!("get {plugin} {project}"));
        Ok(ProjectGrants::default())
    }
    fn set_plugin_grant(&self, plugin: &str, grant: GrantSetParams) -> anyhow::Result<()> {
        self.grants.lock().unwrap().push(format!("set {plugin} {} {:?}", grant.resource, grant.level));
        Ok(())
    }
    fn inherit_plugin_grant(&self, plugin: &str, grant: GrantInheritParams) -> anyhow::Result<()> {
        self.grants.lock().unwrap().push(format!("inherit {plugin} {}", grant.resource));
        Ok(())
    }
    fn legacy_state(&self) -> Value {
        json!({ "next_task_id": 4 })
    }
}

/// Its commands call the host with what they are given: `[method, params]`.
struct Keys {
    host: Option<Arc<dyn HostApi>>,
}

impl NativePlugin for Keys {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.host = Some(host);
        Ok(InitializeResult::default())
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        let params_json: Value = serde_json::from_str(&params.args[0]).unwrap();
        self.host.as_ref().unwrap().call(&params.command, params_json)
    }

    fn tool(&mut self, params: ToolCallParams) -> Result<Value, PluginError> {
        match params.grants.get("c1") {
            Some(level) => Ok(json!({ "level": level, "arguments": params.arguments, "task": params.task })),
            None => Err(PluginError::new(ErrorCode::CommandFailed, "This task may not use c1.")),
        }
    }
}

const MANIFEST: &str = r#"schema = 1
id = "test.keys"
name = "Keys"
version = "1.0.0"
execution = "program"
capabilities = ["grants:own", "secrets:own"]

[[contributes.agent_tools]]
name = "keys_get"
description = "Read a key."
input_schema = { type = "object", properties = { key = { type = "string" } } }

[[contributes.grants]]
kind = "connection"
levels = ["read", "write"]
"#;

fn host() -> (tempfile::TempDir, Arc<FakeDesk>, Host) {
    host_with(Arc::new(MemorySecrets::default()))
}

fn host_with(secrets: Arc<MemorySecrets>) -> (tempfile::TempDir, Arc<FakeDesk>, Host) {
    let root = tempfile::tempdir().unwrap();
    let entry = NativeEntry {
        id: "test.keys".into(),
        manifest: Some(MANIFEST),
        make: Arc::new(|| Box::new(Keys { host: None })),
        own_process: false,
    };
    let desk = Arc::new(FakeDesk::default());
    let options = HostOptions { schedules: false, natives: vec![entry], secrets, ..HostOptions::default() };
    let host = Host::start(Paths::at(root.path()), desk.clone(), options);
    (root, desk, host)
}

fn call(host: &Host, method: &str, params: Value) -> Result<Value, HostError> {
    let args = vec![params.to_string()];
    host.run_command("test.keys", CommandRunParams { command: method.into(), task: None, agent: None, args })
}

#[test]
fn tools_are_listed_and_called_with_the_tasks_grants() {
    let (_root, _desk, host) = host();
    assert!(host.tool_plugins().contains(&"test.keys".to_string()));
    let tools = host.agent_tools(Some("test.keys"));
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "keys_get");
    assert_eq!(tools[0].input_schema["properties"]["key"]["type"], "string");
    assert!(host.agent_tools(Some("acme.none")).is_empty());

    let params = |grants: &[(&str, &str)]| ToolCallParams {
        tool: "keys_get".into(),
        task: TaskId(3),
        grants: grants.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        arguments: json!({ "key": "a" }),
    };
    let answer = host.call_tool("test.keys", params(&[("c1", "read")])).unwrap();
    assert_eq!(answer, json!({ "level": "read", "arguments": { "key": "a" }, "task": 3 }));
    let refused = host.call_tool("test.keys", params(&[])).unwrap_err();
    assert!(
        matches!(&refused, HostError::Refused { message, .. } if message == "This task may not use c1."),
        "{refused:?}"
    );
    let unknown = ToolCallParams { tool: "keys_drop".into(), ..params(&[("c1", "write")]) };
    assert!(matches!(host.call_tool("test.keys", unknown), Err(HostError::Unavailable { .. })));
    host.shutdown();
}

#[test]
fn grants_take_only_the_plugins_own_levels() {
    let (_root, desk, host) = host();
    call(&host, method::GRANTS_GET, json!({ "project": "shop" })).unwrap();
    call(&host, method::GRANTS_SET, json!({ "project": "shop", "task": 3, "resource": "c1", "level": "write" }))
        .unwrap();
    call(&host, method::GRANTS_SET, json!({ "project": "shop", "resource": "c1", "level": null })).unwrap();
    call(&host, method::GRANTS_INHERIT, json!({ "task": 3, "resource": "c1" })).unwrap();
    assert!(call(&host, method::GRANTS_SET, json!({ "project": "shop", "resource": "c1", "level": "admin" })).is_err());
    assert!(call(&host, method::GRANTS_SET, json!({ "project": "shop", "resource": "", "level": "read" })).is_err());
    assert_eq!(
        *desk.grants.lock().unwrap(),
        ["get test.keys shop", "set test.keys c1 Some(\"write\")", "set test.keys c1 None", "inherit test.keys c1",]
    );
    host.shutdown();
}

#[test]
fn secrets_round_trip_and_the_legacy_state_is_readable() {
    let (_root, _desk, host) = host();
    assert_eq!(call(&host, method::SECRETS_GET, json!({ "key": "c1" })).unwrap(), json!({ "value": null }));
    call(&host, method::SECRETS_SET, json!({ "key": "c1", "value": "s3cret" })).unwrap();
    assert_eq!(call(&host, method::SECRETS_GET, json!({ "key": "c1" })).unwrap(), json!({ "value": "s3cret" }));
    call(&host, method::SECRETS_DELETE, json!({ "key": "c1" })).unwrap();
    assert_eq!(call(&host, method::SECRETS_GET, json!({ "key": "c1" })).unwrap(), json!({ "value": null }));
    let big = "x".repeat(duolo_plugin_host::secrets::MAX_VALUE + 1);
    assert!(call(&host, method::SECRETS_SET, json!({ "key": "c1", "value": big })).is_err());
    assert_eq!(call(&host, method::LEGACY_STATE, Value::Null).unwrap(), json!({ "next_task_id": 4 }));
    host.shutdown();
}

/// A built-in plugin moving a password Duolo kept before it took over: Duolo's own old services only.
#[test]
fn old_passwords_are_read_and_deleted_from_duolos_own_services() {
    use duolo_plugin_host::secrets::Secrets;
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set("io.duolo.database", "c1", "s3cret").unwrap();
    secrets.set("com.other.app", "c1", "theirs").unwrap();
    let (_root, _desk, host) = host_with(secrets.clone());
    let old = |service: &str, delete: bool| {
        call(&host, method::LEGACY_SECRET, json!({ "service": service, "key": "c1", "delete": delete }))
    };
    assert_eq!(old("io.duolo.database", false).unwrap(), json!({ "value": "s3cret" }));
    assert!(old("com.other.app", false).is_err(), "not another app's");
    assert!(old("io.duolo.plugin.acme.x", false).is_err(), "not another plugin's");
    old("io.duolo.database", true).unwrap();
    assert_eq!(old("io.duolo.database", false).unwrap(), json!({ "value": null }));
    assert_eq!(secrets.get("com.other.app", "c1").unwrap().as_deref(), Some("theirs"));
    host.shutdown();
}

/// Its panel calls its own commands through `ui_call`, needing no capability; a refusal keeps its words.
#[test]
fn a_panel_runs_its_own_commands() {
    let (_root, _desk, host) = host();
    let args = json!([json!({ "key": "c1", "value": "x" }).to_string()]);
    let set = host.ui_call("test.keys", "command/run", json!({ "command": method::SECRETS_SET, "args": args }));
    assert_eq!(set.unwrap(), Value::Null);
    let args = json!([json!({ "project": "shop", "resource": "c1", "level": "admin" }).to_string()]);
    let refused = host.ui_call("test.keys", "command/run", json!({ "command": method::GRANTS_SET, "args": args }));
    assert!(refused.is_err());
    host.shutdown();
}
