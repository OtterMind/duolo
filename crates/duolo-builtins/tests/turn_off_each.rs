//! Turning off any one built-in plugin takes away what it offers, and only that (docs/builtin-plugins.md,
//! rule 5): its views, contributions, menu items, buttons, tools and widgets go; every other plugin stays on
//! and keeps what it offers. For the plugins with code, what they do stops too.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_core::wire::TaskState;
use duolo_core::Paths;
use duolo_plugin_api::protocol::{task_source, TaskNoticeParams, TaskStateEntry, TaskStates, TaskStatesKind};
use duolo_plugin_api::{Command, CommandResult, Overview, TaskEvent, TaskId};
use duolo_plugin_host::{Desk, Host, HostError, HostOptions};

#[derive(Default)]
struct FakeDesk {
    notices: Mutex<Vec<TaskNoticeParams>>,
    badges: Mutex<Vec<Option<u32>>>,
}

impl Desk for FakeDesk {
    fn overview(&self) -> Overview {
        Overview::default()
    }
    fn events_since(&self, _: TaskId, _: u64) -> Vec<TaskEvent> {
        Vec::new()
    }
    fn execute(&self, _: &str, _: Command) -> CommandResult {
        CommandResult { ok: false, task: None, error: None }
    }
    fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
    fn task_notice(&self, _: &str, notice: TaskNoticeParams) {
        self.notices.lock().unwrap().push(notice);
    }
    fn badge(&self, _: &str, count: Option<u32>) {
        self.badges.lock().unwrap().push(count);
    }
    fn ask_agent(&self, _: &str) -> Result<String, String> {
        Ok("feat/x".into())
    }
}

/// Everything the plugins that are on offer, each as `kind  what  plugin`.
fn offered(host: &Host) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    all.extend(host.views().into_iter().map(|v| format!("view  {}  {}", v.view, v.plugin)));
    all.extend(host.natives().into_iter().map(|n| format!("native  {}:{}  {}", n.point, n.native, n.plugin)));
    all.extend(host.project_actions().into_iter().map(|a| format!("project menu  {}  {}", a.id, a.plugin)));
    all.extend(host.app_actions().into_iter().map(|a| format!("app action  {}  {}", a.id, a.plugin)));
    all.extend(host.task_actions().into_iter().map(|a| format!("task action  {}  {}", a.id, a.plugin)));
    all.extend(host.tool_plugins().into_iter().map(|p| format!("agent tools  -  {p}")));
    all.extend(host.widgets().into_iter().map(|w| format!("widget  {}  -", w.id)));
    all
}

/// The built-in plugins that are on.
fn on(host: &Host) -> BTreeSet<String> {
    host.plugins().into_iter().filter(|p| p.origin == "builtin" && p.enabled).map(|p| p.id).collect()
}

fn states(at: u64, state: TaskState) -> TaskStates {
    let tasks = vec![TaskStateEntry { task: TaskId(1), state, automation: false, waiting: Vec::new() }];
    TaskStates { kind: TaskStatesKind::TaskStates, at, tasks }
}

/// Keeps doing `step` until `done`, for at most `limit`.
fn within(limit: Duration, mut step: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if step() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Whether a task that went from writing to waiting for the user is reminded of. A reminders plugin first has
/// to see it writing (it sets the badge then); without one, nothing ever answers.
fn reminds(host: &Host, desk: &FakeDesk) -> bool {
    let seen_writing = within(Duration::from_secs(2), || {
        host.deliver_states(&states(0, TaskState::Writing));
        !desk.badges.lock().unwrap().is_empty()
    });
    let mut at = 100;
    seen_writing
        && within(Duration::from_secs(5), || {
            host.deliver_states(&states(at, TaskState::NeedsYou));
            at += 250;
            !desk.notices.lock().unwrap().is_empty()
        })
}

#[test]
fn turning_off_one_built_in_plugin_takes_away_what_it_offers_and_only_that() {
    duolo_core::i18n::set_locale("en");
    let root = tempfile::tempdir().unwrap();
    let paths = Paths::at(root.path());
    let start = |desk: Arc<FakeDesk>| {
        let options = HostOptions {
            tick: Duration::from_millis(20),
            natives: duolo_builtins::natives(),
            builtins: duolo_plugin_host::Builtins::new(duolo_builtins::manifests()),
            ..HostOptions::default()
        };
        Host::start(paths.clone(), desk, options)
    };
    let host = start(Arc::new(FakeDesk::default()));
    let everything = offered(&host);
    let all_on = on(&host);
    host.shutdown();
    assert!(all_on.len() > 5 && everything.len() > 5, "{all_on:?} {everything:?}");

    for plugin in &all_on {
        duolo_plugin_host::state::set_enabled(&paths.plugin_state_file(), plugin, false).unwrap();
        let desk = Arc::new(FakeDesk::default());
        let host = start(desk.clone());

        let others: BTreeSet<String> = all_on.iter().filter(|p| *p != plugin).cloned().collect();
        assert_eq!(on(&host), others, "turning off {plugin} turns off nothing else");
        let expected: BTreeSet<String> =
            everything.iter().filter(|item| !item.ends_with(&format!("  {plugin}"))).cloned().collect();
        assert_eq!(offered(&host), expected, "turning off {plugin}");

        // What the plugins with code do stops with them, and only with them.
        let naming = host.suggest_branch("Export orders as CSV");
        assert_eq!(naming.is_some(), plugin != "duolo.naming", "naming with {plugin} off: {naming:?}");
        let issues = host.task_source(task_source::FETCH, vec![String::new(), "#1".into(), String::new()]);
        let source_gone = matches!(issues, Err(HostError::NoTaskSource));
        assert_eq!(source_gone, plugin == "duolo.github-issues", "task sources with {plugin} off: {issues:?}");
        if plugin == "duolo.notifications" || plugin == "duolo.naming" {
            assert_eq!(reminds(&host, &desk), plugin != "duolo.notifications", "reminders with {plugin} off");
        }
        host.shutdown();

        duolo_plugin_host::state::set_enabled(&paths.plugin_state_file(), plugin, true).unwrap();
    }
}
