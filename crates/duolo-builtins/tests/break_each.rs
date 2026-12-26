//! Whichever built-in plugin breaks, Duolo and every other plugin keep working: each one in turn gets a manifest that
//! can't be read, and each one with code gets code that panics when it is made, when it starts, or never answers.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_plugin_api::protocol::{task_source, CommandRunParams, InitializeResult};
use duolo_plugin_api::{
    Command, CommandResult, HostApi, NativeEntry, NativeFactory, NativePlugin, Overview, PluginError, TaskEvent, TaskId,
};
use duolo_plugin_host::{Builtins, Desk, Host, HostError, HostOptions};

struct FakeDesk;

impl Desk for FakeDesk {
    fn overview(&self) -> Overview {
        Overview::default()
    }
    fn events_since(&self, _: TaskId, _: u64) -> Vec<TaskEvent> {
        Vec::new()
    }
    fn execute(&self, _: &str, _: Command) -> CommandResult {
        CommandResult { ok: false, task: None, error: None, ..Default::default() }
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
    fn ask_agent(&self, _: &str) -> Result<String, String> {
        Ok("feat/x".into())
    }
}

/// A host of its own for `manifests` and `natives`.
fn start(manifests: Vec<&'static str>, natives: Vec<NativeEntry>) -> (tempfile::TempDir, Host) {
    let root = tempfile::tempdir().unwrap();
    let options = HostOptions {
        tick: Duration::from_millis(20),
        init_timeout: Duration::from_millis(300),
        natives,
        builtins: Builtins::new(manifests),
        ..HostOptions::default()
    };
    let host = Host::start(Paths::at(root.path()), Arc::new(FakeDesk), options);
    (root, host)
}

fn on(host: &Host) -> BTreeSet<String> {
    host.plugins().into_iter().filter(|p| p.enabled).map(|p| p.id).collect()
}

fn id_of(manifest: &str) -> String {
    toml::from_str::<toml::Table>(manifest).unwrap()["id"].as_str().unwrap().to_string()
}

#[test]
fn a_manifest_that_cannot_be_read_costs_only_its_plugin() {
    let manifests = duolo_builtins::manifests();
    let (_root, host) = start(manifests.clone(), duolo_builtins::natives());
    let all = on(&host);
    host.shutdown();
    for broken in 0..manifests.len() {
        let id = id_of(manifests[broken]);
        let mut manifests = manifests.clone();
        manifests[broken] = "schema = 1\nid = ";
        let (_root, host) = start(manifests, duolo_builtins::natives());
        let others: BTreeSet<String> = all.iter().filter(|p| **p != id).cloned().collect();
        assert_eq!(on(&host), others, "with {id}'s manifest broken");
        host.shutdown();
    }
}

struct Broken {
    hangs: bool,
}

impl NativePlugin for Broken {
    fn activate(&mut self, _: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        if self.hangs {
            std::thread::sleep(Duration::from_secs(20));
        }
        panic!("broken on purpose")
    }
}

#[test]
fn code_that_breaks_costs_only_its_plugin() {
    let ways: [(&str, NativeFactory); 3] = [
        ("panics when made", Arc::new(|| panic!("broken on purpose"))),
        ("panics when started", Arc::new(|| Box::new(Broken { hangs: false }))),
        ("never answers", Arc::new(|| Box::new(Broken { hangs: true }))),
    ];
    let ids: Vec<String> = duolo_builtins::natives().into_iter().map(|n| n.id).collect();
    for id in &ids {
        for (way, make) in &ways {
            let mut natives = duolo_builtins::natives();
            natives.iter_mut().find(|n| n.id == *id).unwrap().make = make.clone();
            let (_root, host) = start(duolo_builtins::manifests(), natives);
            let what = format!("{id} {way}");

            let ask = CommandRunParams { command: "any".into(), task: None, agent: None, args: vec![] };
            let begun = Instant::now();
            assert!(host.run_command(id, ask).is_err(), "{what}");
            assert!(begun.elapsed() < Duration::from_secs(5), "{what}: the caller isn't kept waiting");

            // The others do their work.
            assert_eq!(host.suggest_branch("Export orders").is_some(), id != "duolo.naming", "{what}");
            let source = host.task_source(task_source::FETCH, vec![String::new(), "#1".into(), String::new()]);
            assert!(!matches!(source, Err(HostError::NoTaskSource)), "{what}: {source:?}");
            for other in ids.iter().filter(|other| *other != id) {
                let ask = CommandRunParams { command: "no-such".into(), task: None, agent: None, args: vec![] };
                let answer = host.run_command(other, ask);
                assert!(matches!(answer, Err(HostError::Failed { .. })), "{what}: {other} answers: {answer:?}");
            }
            let begun = Instant::now();
            host.shutdown();
            assert!(begun.elapsed() < Duration::from_secs(5), "{what}: quitting isn't held up");
        }
    }
}
