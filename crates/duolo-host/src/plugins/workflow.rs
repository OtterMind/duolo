//! Exercise desktop hook wiring, real workers and the SDK against an engine with a recorded chat agent.
use super::*;
use duolo_core::{AgentKind, Paths, Surface};
use duolo_engine::{ops, Engine, TaskOptions};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

struct HeadlessDesk(Weak<Mutex<Engine>>);

impl Desk for HeadlessDesk {
    fn overview(&self) -> Overview {
        let engine = self.0.upgrade().unwrap();
        let engine = engine.lock().unwrap();
        let agent = json!({ "kind": "fake", "name": "Fake" });
        let tasks: Vec<_> = engine
            .state()
            .tasks
            .iter()
            .map(|t| {
                json!({
                    "id": t.id, "title": t.title, "project": t.project, "status": "idle", "writer": agent,
                    "reviewer": agent, "updatedAt": 0, "seq": 0,
                })
            })
            .collect();
        serde_json::from_value(json!({ "rev": 1, "tasks": tasks })).unwrap()
    }

    fn events_since(&self, _: TaskId, _: u64) -> Vec<TaskEvent> {
        Vec::new()
    }
    fn execute(&self, _: &str, _: Command) -> CommandResult {
        unreachable!()
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {
        unreachable!()
    }
}

#[test]
fn recorded_agent() {
    duolo_chat::testing::serve_if_asked();
}

fn install_sdk(dir: &Path, sdk: &Path) {
    let package = dir.join("node_modules/@duolo/plugin");
    fs::create_dir_all(&package).unwrap();
    for name in ["package.json", "index.mjs", "errors.mjs"] {
        fs::copy(sdk.join("typescript").join(name), package.join(name)).unwrap();
    }
}

#[test]
fn transformed_first_message_reaches_an_agent_and_the_feishu_worker_observes_completion() {
    // The runtime's contract and scheduler tests also run on Rust-only builders.
    if duolo_plugin_host::node::system().is_none() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::at(temp.path().join("home"));
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk");
    let fake = paths.root().join("agents/fake");
    fs::create_dir_all(&fake).unwrap();
    let fixture = fake.join("chat.txt");
    fs::write(&fixture, concat!(
        ">> {\"id\":1,\"method\":\"initialize\"}\n<< {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":1}}\n",
        ">> {\"id\":2,\"method\":\"session/new\"}\n<< {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"sessionId\":\"s\"}}\n",
        ">> {\"id\":3,\"method\":\"session/prompt\"}\n<< {\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{\"stopReason\":\"end_turn\"}}\n",
    )).unwrap();
    fs::write(fake.join("agent.toml"), format!(
        "schema = 1\nid = \"fake\"\nname = \"Fake\"\ncommand = {:?}\n[chat]\nprotocol = \"acp\"\nargs = [\"plugins::workflow::recorded_agent\", \"--exact\", \"--nocapture\", \"--test-threads=1\"]\nenv = {{ {} = {:?} }}",
        std::env::current_exe().unwrap().display().to_string(), duolo_chat::testing::FIXTURE_ENV, fixture.display().to_string()
    )).unwrap();
    // Rewriting messages (`hooks:prompt`) is high risk, so only a plugin in development gets to do it.
    let rules = temp.path().join("acme.rules-src");
    install_sdk(&rules, &sdk);
    fs::write(
        rules.join("duolo-plugin.toml"),
        r#"schema = 1
id = "acme.rules"
name = "Rules"
version = "1.0.0"
execution = "program"
capabilities = ["hooks:transform", "hooks:prompt", "task:read"]
[main]
command = "node"
args = ["main.mjs"]
[[contributes.hooks]]
hook = "task.create.before"
[[contributes.hooks]]
hook = "agent.prompt.before"
"#,
    )
    .unwrap();
    fs::write(
        rules.join("main.mjs"),
        r#"import { definePlugin } from "@duolo/plugin";
definePlugin({activate(api) {
  api.hooks.on("task.create.before", async draft => {
    await api.overview();
    return {...draft, title: "Hooked"};
  });
  api.hooks.on("agent.prompt.before", msg => ({...msg, text: msg.text + " with tests"}));
}});"#,
    )
    .unwrap();

    let feishu = paths.plugins().join("acme.feishu");
    install_sdk(&feishu, &sdk);
    for file in ["main.mjs", "duolo-plugin.toml", "locales/en.json"] {
        let dest = feishu.join(file);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(sdk.join("examples/acme.feishu").join(file), dest).unwrap();
    }
    // This test ends before any HTTP request, even if the developer has a real webhook configured.
    let storage = duolo_plugin_host::storage::Storage::new(paths.plugin_data().join("acme.feishu"));
    storage.set("webhook", json!("")).unwrap();
    let mut engine = Engine::open(paths.clone()).unwrap();
    let project_dir = temp.path().join("project");
    fs::create_dir(&project_dir).unwrap();
    let project = engine.add_project(&project_dir).unwrap();
    let engine = Arc::new(Mutex::new(engine));
    // A hook's budget includes cold-starting Node and the plugin, which took over 5 s on a busy Windows builder. This
    // checks the wiring, not the speed: a fast start doesn't wait for the budget.
    let options = HostOptions {
        hooks: duolo_plugin_host::hooks::Budget { per_plugin: Duration::from_secs(30), total: Duration::from_secs(40) },
        ..HostOptions::default()
    };
    duolo_plugin_host::state::set_dev(&paths.plugin_state_file(), &rules.canonicalize().unwrap(), true).unwrap();
    let host = Host::start(paths, Arc::new(HeadlessDesk(Arc::downgrade(&engine))), options);
    host.enable("acme.rules").unwrap();
    host.enable("acme.feishu").unwrap();
    engine.lock().unwrap().set_prompt_hooks(Arc::new(PluginHooks(host.clone())));
    let opts =
        TaskOptions { writer: Some(AgentKind("fake".into())), surface: Some(Surface::Chat), ..Default::default() };
    let task = ops::create_task(&engine, &project, "", &opts).unwrap();
    assert_eq!(
        engine.lock().unwrap().state().task(task).unwrap().title,
        "Hooked",
        "{:?}",
        host.log_tail("acme.rules", 20)
    );
    ops::send_message(&engine, task, "Implement search").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let events = engine.lock().unwrap().poll_events();
        host.deliver(&events);
        let log = host.log_tail("acme.feishu", 20);
        if log.iter().any(|line| line.contains("webhookMissing")) {
            break;
        }
        assert!(Instant::now() < deadline, "{log:?}, {events:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(host.runner_plugins(), ["acme.feishu"], "a plugin in development runs on its own");
    let events = engine.lock().unwrap().events_since(task, 0).unwrap();
    assert!(events.iter().any(|e| matches!(&e.kind,
        duolo_core::EventKind::Message { text, transform: Some(audit), .. }
        if text == "Implement search" && audit.sent == "Implement search with tests" && audit.plugins == ["acme.rules"]
    )), "{events:?}");
    host.shutdown();
}
