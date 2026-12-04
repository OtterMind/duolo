//! Plugins in the desktop app (docs/plugin-p0.md, step 4): the plugin host runs with this app as its
//! [`Desk`]. Plugins see the same overview as the phone and run commands through the same path
//! (`ops::execute_from`), so they get exactly the checks the UI gets. The engine lock is only taken inside
//! each call, never while the host talks to a plugin.

use duolo_plugin_host::registry::NativeAccounts;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, RwLock};

use duolo_core::wire::Overview;
use duolo_core::{Command, CommandResult, TaskEvent, TaskId};
use duolo_plugin_api::protocol::{ActionStateParams, TaskNoticeParams};
use duolo_plugin_host::{Desk, Host, HostOptions};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;

/// How long a plugin's one-off question to the quick agent may take (`agent/ask`).
const ASK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);

/// Set by the app's environment to start in safe mode, like `duolo --safe`.
const SAFE_ENV: &str = "DUOLO_SAFE_MODE";

/// Safe mode: only built-in plugins, so a misbehaving one can be turned off from inside Duolo.
pub fn safe_mode(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|a| a == duolo_cli::SAFE_ARG) || std::env::var(SAFE_ENV).is_ok_and(|v| v == "1")
}

/// Starts the host. Call after the phone link is set up: the overview comes from it.
pub fn start(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paths = state.engine().paths().clone();
    let options =
        HostOptions { safe: safe_mode(std::env::args()), natives: duolo_builtins::natives(), ..HostOptions::default() };
    // Read the saved choices now, so built-ins that are on stay on (for phone links already running) while the
    // host starts; `refresh_native_plugins` keeps them current afterwards.
    let registry = duolo_plugin_host::Registry::for_mode(&paths, options.safe);
    let accounts = Arc::new(RwLock::new(registry.native_accounts()));
    let bundled = Arc::new(RwLock::new(enabled_builtins(&registry)));
    let desk = Arc::new(AppDesk {
        app: app.clone(),
        accounts: accounts.clone(),
        bundled: bundled.clone(),
        refresh: Mutex::new(()),
    });
    state.engine().set_bundled_plugins(move |id| bundled.read().unwrap_or_else(|p| p.into_inner()).contains(id));
    let host = Host::start(paths, desk.clone(), options);
    state.engine().set_account_extensions(move || {
        duolo_account_plugins::resolve(accounts.read().unwrap_or_else(|p| p.into_inner()).clone())
    });
    state.engine().set_prompt_hooks(Arc::new(PluginHooks(host.clone())));
    let _ = state.plugins.set(host);
    desk.refresh_native_plugins();
}

/// Ids of the built-in plugins that work and are on.
fn enabled_builtins(registry: &duolo_plugin_host::Registry) -> HashSet<String> {
    registry.active().filter(|plugin| plugin.origin == duolo_plugin_host::Origin::Builtin).map(|p| p.id()).collect()
}

struct PluginHooks(Host);

impl duolo_engine::hooks::PromptHooks for PluginHooks {
    fn task_create(&self, draft: duolo_engine::hooks::TaskDraft) -> duolo_engine::hooks::TaskDraft {
        let duolo_engine::hooks::TaskDraft { project, prompt, title, branch } = draft;
        let changed =
            self.0.task_create_before(duolo_plugin_api::protocol::TaskCreateBefore { project, prompt, title, branch });
        duolo_engine::hooks::TaskDraft {
            project: changed.project,
            prompt: changed.prompt,
            title: changed.title,
            branch: changed.branch,
        }
    }

    fn agent_prompt(&self, task: TaskId, agent: u32, text: &str) -> Option<duolo_core::PromptTransform> {
        let (message, plugins) = self.0.agent_prompt_before(duolo_plugin_api::protocol::AgentPromptBefore {
            task,
            agent,
            text: text.into(),
        });
        (!plugins.is_empty()).then_some(duolo_core::PromptTransform { sent: message.text, plugins })
    }
}

struct AppDesk {
    app: AppHandle,
    accounts: Arc<RwLock<NativeAccounts>>,
    bundled: Arc<RwLock<HashSet<String>>>,
    refresh: Mutex<()>,
}

impl AppDesk {
    fn refresh_native_plugins(&self) {
        let state = self.app.state::<AppState>();
        let Some(host) = state.plugins.get() else { return };
        // Serialize notifications, without blocking engine readers while the host reloads its files.
        let _updating = self.refresh.lock().unwrap_or_else(|p| p.into_inner());
        let enabled: HashSet<String> = host
            .plugins()
            .into_iter()
            .filter(|plugin| plugin.origin == "builtin" && plugin.ok && plugin.enabled)
            .map(|plugin| plugin.id)
            .collect();
        #[cfg(target_os = "macos")]
        {
            crate::update_native_menu_item(
                &self.app,
                "duolo-task-menu",
                "duolo:review",
                enabled.contains(duolo_engine::REVIEW_PLUGIN),
            );
            crate::update_native_menu_item(
                &self.app,
                "duolo-edit-menu",
                "duolo:voice",
                enabled.contains(duolo_voice::PLUGIN_ID),
            );
        }
        let voice = enabled.contains(duolo_voice::PLUGIN_ID);
        if crate::fnkey::set_enabled(voice) && !voice {
            crate::commands::cancel_recording(&state);
        }
        *self.bundled.write().unwrap_or_else(|p| p.into_inner()) = enabled;
        duolo_engine::dispatch::suspend_if_disabled(&state.engine);
        let next = host.native_accounts();
        let mut active = self.accounts.write().unwrap_or_else(|p| p.into_inner());
        if *active != next {
            let meter = next.usage_meter;
            *active = next;
            drop(active);
            let _ = self.app.emit("account-plugins-changed", meter);
        }
    }
}

/// A plugin updated one of its toolbar buttons (`plugin-action-state`; `PluginActionState` in `lib/api.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionState {
    plugin: String,
    #[serde(flatten)]
    state: ActionStateParams,
}

impl Desk for AppDesk {
    fn overview(&self) -> Overview {
        let state = self.app.state::<AppState>();
        match state.link.get() {
            Some((_, host)) => duolo_link::Host::overview(host.as_ref()),
            None => Overview::default(),
        }
    }

    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        self.app.state::<AppState>().engine().events_since(task, after).unwrap_or_default()
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        duolo_engine::ops::execute_from(&self.app.state::<AppState>().engine, Some(id), command)
    }

    fn open_terminal(&self, plugin: &str, task: TaskId) -> Result<u32, String> {
        let state = self.app.state::<AppState>();
        let key =
            state.engine().open_owned_shell(task, Some(plugin)).map_err(|err| duolo_core::error::describe(&err))?;
        let _ = self.app.emit("plugin-terminal-opened", (task, key.agent));
        Ok(key.agent)
    }

    fn write_terminal(&self, plugin: &str, task: TaskId, terminal: u32, text: &str) -> Result<(), String> {
        let key = duolo_core::AgentKey { task, agent: terminal };
        self.app
            .state::<AppState>()
            .engine()
            .write_owned_shell(plugin, key, text)
            .map_err(|err| duolo_core::error::describe(&err))
    }

    fn notify(&self, title: &str, body: &str, task: Option<TaskId>) {
        let app_id = self.app.config().identifier.clone();
        crate::platform::notify(&app_id, task.map_or(0, |t| t.0), title, body);
    }

    fn task_notice(&self, _plugin: &str, notice: TaskNoticeParams) {
        let notice = crate::alerts::Notice { task: notice.task.0, state: notice.state, kind: notice.kind };
        self.app.state::<AppState>().alerts.push(notice);
    }

    fn badge(&self, plugin: &str, count: Option<u32>) {
        self.app.state::<AppState>().alerts.set_badge(&self.app, plugin, count);
    }

    fn ask_agent(&self, prompt: &str) -> Result<String, String> {
        use duolo_core::process::{output_within, Prompted};
        // Taken out under the lock, run without it: an answer takes seconds.
        let agent = self.app.state::<AppState>().engine().quick_agent().ok_or("no agent for small jobs")?;
        let asked = Prompted::new(&agent, Some(prompt)).ok_or("the agent takes no prompt")?;
        let (status, out) = output_within(asked, ASK_TIMEOUT).map_err(|e| e.to_string())?;
        if status.success() {
            Ok(out)
        } else {
            Err(format!("the agent exited with {status}"))
        }
    }

    fn action_state(&self, plugin: &str, state: ActionStateParams) {
        let _ = self.app.emit("plugin-action-state", ActionState { plugin: plugin.into(), state });
    }

    fn usage_changed(&self) {
        let _ = self.app.emit("reported-usage-changed", ());
    }

    fn plugins_changed(&self) {
        self.refresh_native_plugins();
        let _ = self.app.emit("plugins-changed", ());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_mode_from_the_command_line() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter();
        assert!(safe_mode(args(&["Duolo", "--safe", "/repo"])));
        if std::env::var(SAFE_ENV).is_err() {
            assert!(!safe_mode(args(&["Duolo", "/repo"])));
        }
    }

    /// The built-ins that are on are known before the host starts, and a built-in the user turned off is not
    /// among them.
    #[test]
    fn enabled_builtins_follow_the_saved_choice() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path());
        let all = enabled_builtins(&duolo_plugin_host::Registry::load(&paths));
        assert!(all.contains(duolo_voice::PLUGIN_ID), "{all:?}");
        assert!(all.contains(duolo_engine::REVIEW_PLUGIN), "{all:?}");
        duolo_plugin_host::state::set_enabled(&paths.plugin_state_file(), duolo_voice::PLUGIN_ID, false).unwrap();
        let some = enabled_builtins(&duolo_plugin_host::Registry::load(&paths));
        assert!(!some.contains(duolo_voice::PLUGIN_ID) && some.contains(duolo_engine::REVIEW_PLUGIN));
    }
}

#[cfg(test)]
mod workflow;
