//! Plugins in the desktop app (docs/plugin-p0.md, step 4): the plugin host runs with this app as its
//! [`Desk`]. Plugins see the same overview as the phone and run commands through the same path
//! (`ops::execute_from`), so they get exactly the checks the UI gets. The engine lock is only taken inside
//! each call, never while the host talks to a plugin.

use duolo_plugin_host::registry::NativeAccounts;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, RwLock, Weak};

use duolo_core::wire::Overview;
use duolo_core::{Command, CommandResult, TaskEvent, TaskId};
use duolo_core::{ProjectId, UserError};
use duolo_plugin_api::protocol::{
    ActionStateParams, GrantInheritParams, GrantSetParams, ProjectGrants, TaskGrants, TaskNoticeParams,
};
use duolo_plugin_host::{Desk, Host, HostOptions};
use serde::Serialize;

use crate::{Runtime, Ui};

/// How long a plugin's one-off question to the quick agent may take (`agent/ask`).
const ASK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(25);

/// Starts the host. Call after the phone link is set up: the overview comes from it.
pub fn start(state: &Arc<Runtime>, ui: Arc<dyn Ui>, options: HostOptions) {
    let _ = state.activity_ui.set(Arc::downgrade(&ui));
    let paths = state.paths().clone();
    // Read the saved choices now, so built-ins that are on stay on (for phone links already running) while the
    // host starts; `refresh_native_plugins` keeps them current afterwards.
    let registry = duolo_plugin_host::Registry::for_mode(&paths, options.safe, &options.builtins);
    let native = registry.native_accounts();
    state.phone.set_token_usage(native.token_usage);
    let accounts = Arc::new(RwLock::new(native));
    let bundled = Arc::new(RwLock::new(enabled_builtins(&registry)));
    let tools = Arc::new(RwLock::new(Vec::new()));
    let bot_tools = Arc::new(RwLock::new(duolo_plugin_host::bot_tools::list(&registry)));
    // A plugin updated while Duolo was stopped may already be awaiting re-consent at startup.
    let active =
        registry.state().plugins.iter().filter(|(_, p)| p.enabled == Some(true)).map(|(id, _)| id.clone()).collect();
    let desk = Arc::new(AppDesk {
        state: Arc::downgrade(state),
        ui: Arc::downgrade(&ui),
        accounts: accounts.clone(),
        bundled: bundled.clone(),
        tools: tools.clone(),
        bot_tools: bot_tools.clone(),
        refresh: Mutex::new(active),
    });
    state.engine().set_agent_packages(move |id| bundled.read().unwrap_or_else(|p| p.into_inner()).contains(id));
    // A copy kept current on every reload: the engine asks with its lock held, and must not wait for the host's.
    state.engine().set_tool_plugins(move || tools.read().unwrap_or_else(|p| p.into_inner()).clone());
    // Plugins' tools for Duolo Bot: listed from the same kind of copy, run through this host off the engine lock.
    let owner = Arc::downgrade(state);
    let run: crate::bot_tools::ToolRunner = Arc::new(move |plugin: &str, tool: &str, params| {
        let state =
            owner.upgrade().ok_or_else(|| duolo_core::UserError::PluginUnavailable { plugin: plugin.into() })?;
        let host =
            state.plugins.get().ok_or_else(|| duolo_core::UserError::PluginUnavailable { plugin: plugin.into() })?;
        host.run_bot_tool(plugin, tool, params).map_err(|e| e.into_user_error().into())
    });
    let listed = move || bot_tools.read().unwrap_or_else(|p| p.into_inner()).clone();
    state.engine().add_action_source(crate::bot_tools::tools_source(listed, run));
    let host = Host::start(paths, desk.clone(), options);
    state.engine().set_prompt_hooks(Arc::new(PluginHooks(host.clone())));
    let _ = state.plugins.set(host);
    desk.refresh_native_plugins();
}

/// Ids of the built-in plugins that work and are on.
pub(crate) fn enabled_builtins(registry: &duolo_plugin_host::Registry) -> HashSet<String> {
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

/// What plugins get of Duolo's saved state (`legacy/state`): which projects there are. The rest (tasks, plans) is not
/// theirs, and can be megabytes. Without a list of projects (an unreadable file) there is none here either.
fn projects_only(state: &serde_json::Value) -> serde_json::Value {
    let Some(projects) = state.get("projects").and_then(|p| p.as_array()) else { return serde_json::Value::Null };
    let ids: Vec<_> = projects.iter().map(|p| serde_json::json!({ "id": p["id"] })).collect();
    serde_json::json!({ "projects": ids })
}

struct AppDesk {
    state: Weak<Runtime>,
    ui: Weak<dyn Ui>,
    accounts: Arc<RwLock<NativeAccounts>>,
    bundled: Arc<RwLock<HashSet<String>>>,
    /// Plugins offering tools to agents, as of the last reload.
    tools: Arc<RwLock<Vec<String>>>,
    /// Plugins' tools for Duolo Bot, as of the last reload.
    bot_tools: Arc<RwLock<Vec<duolo_plugin_host::bot_tools::BotTool>>>,
    refresh: Mutex<HashSet<String>>,
}

impl AppDesk {
    fn runtime(&self) -> Result<Arc<Runtime>, UserError> {
        self.state.upgrade().ok_or(UserError::Cancelled)
    }

    fn emit(&self, event: UiEvent) {
        if let Some(ui) = self.ui.upgrade() {
            ui.plugin_event(event);
        }
    }

    fn refresh_native_plugins(&self) {
        let Some(state) = self.state.upgrade() else { return };
        let Some(host) = state.plugins.get() else { return };
        // Serialize notifications, without blocking engine readers while the host reloads its files.
        let mut active = self.refresh.lock().unwrap_or_else(|p| p.into_inner());
        let plugins = host.plugins();
        for plugin in &plugins {
            if plugin.consent == "changed" && active.contains(&plugin.id) {
                state.confirmations.request(plugin.id.clone(), plugin.fingerprint.clone());
            } else if matches!(plugin.consent.as_str(), "needed" | "changed") {
                state.confirmations.refresh_pending(&plugin.id, &plugin.fingerprint);
            }
        }
        *active = plugins.iter().filter(|p| p.enabled).map(|p| p.id.clone()).collect();
        let enabled: HashSet<String> = plugins
            .into_iter()
            .filter(|plugin| plugin.origin == "builtin" && plugin.ok && plugin.enabled)
            .map(|plugin| plugin.id)
            .collect();
        *self.bundled.write().unwrap_or_else(|p| p.into_inner()) = enabled;
        *self.tools.write().unwrap_or_else(|p| p.into_inner()) = host.tool_plugins();
        *self.bot_tools.write().unwrap_or_else(|p| p.into_inner()) = host.bot_tools();
        let next = host.native_accounts();
        let mut active = self.accounts.write().unwrap_or_else(|p| p.into_inner());
        if *active != next {
            let plugins = AccountPlugins::from(&next);
            if active.token_usage != next.token_usage {
                state.phone.set_token_usage(next.token_usage);
                // Phones see the tab come or go with the next overview.
                state.changed();
            }
            *active = next;
            drop(active);
            self.emit(UiEvent::AccountsChanged(plugins));
        }
    }
}

/// What built-in plugins put in the UI about the agents' accounts and usage (`AccountPlugins` in `lib/api.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AccountPlugins {
    /// The usage meter at the bottom of the sidebar.
    pub meter: bool,
    /// The token usage button and page.
    pub tokens: bool,
}

impl From<&NativeAccounts> for AccountPlugins {
    fn from(accounts: &NativeAccounts) -> Self {
        Self { meter: accounts.usage_meter, tokens: accounts.token_usage }
    }
}

/// A plugin updated one of its toolbar buttons (`plugin-action-state`; `PluginActionState` in `lib/api.ts`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionState {
    plugin: String,
    #[serde(flatten)]
    state: ActionStateParams,
}

#[derive(Debug)]
pub enum UiEvent {
    AccountsChanged(AccountPlugins),
    /// The chosen accounts or the switches changed (`Engine::accounts_rev`).
    AccountsSwitched,
    TerminalOpened(TaskId, u32),
    ActionState(ActionState),
    TaskActivity(TaskId, String),
    UsageChanged,
    PluginsChanged,
}

impl Desk for AppDesk {
    fn overview(&self) -> Overview {
        let Some(state) = self.state.upgrade() else { return Overview::default() };
        match state.link.get() {
            Some((_, host)) => duolo_link::Host::overview(host.as_ref()),
            None => Overview::default(),
        }
    }

    fn events_since(&self, task: TaskId, after: u64) -> Vec<TaskEvent> {
        let Some(state) = self.state.upgrade() else { return Vec::new() };
        if let Some(events) = crate::phone::remote_events(&state, task, after) {
            return events;
        }
        let events = state.engine().events_since(task, after).unwrap_or_default();
        events
    }

    fn execute(&self, id: &str, command: Command) -> CommandResult {
        match self.runtime() {
            Ok(state) => crate::phone::remote_execute(&state, id, &command)
                .unwrap_or_else(|| duolo_engine::ops::execute_from(&state.engine, Some(id), command)),
            Err(err) => CommandResult { error: Some(err.code().into()), ..Default::default() },
        }
    }

    fn open_terminal(&self, plugin: &str, task: TaskId) -> Result<u32, String> {
        if crate::phone::is_remote(Some(task.0), None) {
            return Err(duolo_core::error::describe(&UserError::PluginOnHost.into()));
        }
        let state = self.runtime().map_err(|e| e.localized())?;
        // In the task's terminal panel, where the user watches what the plugin's commands do.
        let key =
            state.engine().open_owned_shell(task, Some(plugin)).map_err(|err| duolo_core::error::describe(&err))?;
        self.emit(UiEvent::TerminalOpened(task, key.agent));
        Ok(key.agent)
    }

    fn write_terminal(&self, plugin: &str, task: TaskId, terminal: u32, text: &str) -> Result<(), String> {
        if crate::phone::is_remote(Some(task.0), None) {
            return Err(duolo_core::error::describe(&UserError::PluginOnHost.into()));
        }
        let key = duolo_core::AgentKey { task, agent: terminal };
        self.runtime()
            .map_err(|e| e.localized())?
            .engine()
            .write_owned_shell(plugin, key, text)
            .map_err(|err| duolo_core::error::describe(&err))
    }

    fn notify(&self, title: &str, body: &str, task: Option<TaskId>) {
        if let Some(ui) = self.ui.upgrade() {
            ui.notify(title, body, task);
        }
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.ui.upgrade().ok_or_else(|| duolo_core::t("error.cantOpenUrl"))?.open_url(url)
    }

    fn task_notice(&self, _plugin: &str, notice: TaskNoticeParams) {
        let notice =
            crate::reminders::Notice { task: notice.task.0, state: notice.state, kind: notice.kind, keys: notice.keys };
        if let Some(state) = self.state.upgrade() {
            state.pending.lock().unwrap_or_else(|p| p.into_inner()).push(notice);
            state.changed();
        }
    }

    fn badge(&self, plugin: &str, count: Option<u32>) {
        if let Some(ui) = self.ui.upgrade() {
            ui.badge(plugin, count);
        }
    }

    fn plugin_grants(&self, plugin: &str, project: &str) -> anyhow::Result<ProjectGrants> {
        if crate::phone::is_remote(None, Some(project)) {
            return Err(UserError::PluginOnHost.into());
        }
        let grants = self.runtime()?.engine().plugin_grants(plugin, &ProjectId(project.into()))?;
        Ok(ProjectGrants {
            defaults: grants.defaults,
            tasks: grants.tasks.into_iter().map(|(task, grants)| TaskGrants { task, grants }).collect(),
        })
    }

    fn set_plugin_grant(&self, plugin: &str, grant: GrantSetParams) -> anyhow::Result<()> {
        if crate::phone::is_remote(grant.task.map(|t| t.0), Some(&grant.project)) {
            return Err(UserError::PluginOnHost.into());
        }
        let project = ProjectId(grant.project);
        self.runtime()?.engine().set_plugin_grant(plugin, &project, grant.task, &grant.resource, grant.level)
    }

    fn inherit_plugin_grant(&self, plugin: &str, grant: GrantInheritParams) -> anyhow::Result<()> {
        if crate::phone::is_remote(Some(grant.task.0), None) {
            return Err(UserError::PluginOnHost.into());
        }
        self.runtime()?.engine().inherit_plugin_grant(plugin, grant.task, &grant.resource)
    }

    fn legacy_state(&self) -> serde_json::Value {
        let Some(state) = self.state.upgrade() else { return serde_json::Value::Null };
        let file = state.paths().state_file();
        projects_only(&duolo_core::store::load_json(&file).unwrap_or_default())
    }

    fn task_call(&self, method: &str, params: serde_json::Value) -> anyhow::Result<serde_json::Value> {
        use duolo_plugin_api::protocol::{self as p, method as m};
        // Every task method works in the task's folder or terminal on this computer: not for a WSL host's task yet.
        if crate::phone::is_remote(params.get("task").and_then(serde_json::Value::as_u64), None) {
            return Err(UserError::PluginOnHost.into());
        }
        let state = self.runtime()?;
        let engine = &state.engine;
        fn parse<T: serde::de::DeserializeOwned>(params: serde_json::Value) -> anyhow::Result<T> {
            Ok(serde_json::from_value(params)?)
        }
        match method {
            m::GIT_CHANGES => {
                let p: p::TaskParams = parse(params)?;
                let changes: crate::view::ChangesView = duolo_engine::ops::task_changes(engine, p.task)?.into();
                Ok(serde_json::to_value(changes)?)
            }
            m::GIT_FILE_DIFF => {
                let p: p::FileDiffParams = parse(params)?;
                let diff =
                    duolo_engine::ops::task_file_diff(engine, p.task, &p.from, &p.to, &p.path, p.old_path.as_deref())?;
                Ok(serde_json::to_value(crate::view::FileDiffView::from(diff))?)
            }
            m::COMMENTS_SEND => {
                let p: p::CommentsParams = parse(params)?;
                let comments: Vec<duolo_engine::LineComment> = p
                    .comments
                    .into_iter()
                    .map(|c| duolo_engine::LineComment {
                        path: c.path,
                        start: c.start,
                        end: c.end,
                        old: c.old,
                        code: c.code,
                        body: c.body,
                    })
                    .collect();
                duolo_engine::ops::send_comments(engine, p.task, &comments)?;
                Ok(serde_json::Value::Null)
            }
            m::REVIEW_START => {
                let p: p::ReviewStartParams = parse(params)?;
                let kind = p.reviewer.map(duolo_core::AgentKind);
                duolo_engine::ops::find_reviewer(engine, p.task, kind.as_ref());
                let mut engine = state.engine();
                match kind {
                    Some(kind) => engine.review_with(p.task, kind)?,
                    None => engine.start_review(p.task)?,
                }
                Ok(serde_json::Value::Null)
            }
            m::REVIEW_CANCEL => {
                let p: p::TaskParams = parse(params)?;
                state.engine().cancel_review(p.task);
                Ok(serde_json::Value::Null)
            }
            m::REVIEW_DECIDE => {
                let p: p::ReviewDecideParams = parse(params)?;
                let decision = match p.decision {
                    p::FindingDecision::Accepted => duolo_core::Decision::Accepted,
                    p::FindingDecision::MustFix => duolo_core::Decision::MustFix,
                };
                state.engine().decide_finding(p.task, p.item, decision)?;
                Ok(serde_json::Value::Null)
            }
            m::SHELL_OPEN => {
                let p: p::TaskParams = parse(params)?;
                Ok(serde_json::Value::from(state.engine().open_shell(p.task)?.agent))
            }
            m::SHELL_CLOSE => {
                let p: p::ShellCloseParams = parse(params)?;
                state.engine().close_shell(duolo_core::AgentKey { task: p.task, agent: p.agent })?;
                Ok(serde_json::Value::Null)
            }
            m::MESSAGE_SEND => {
                let p: p::MessageParams = parse(params)?;
                let key = duolo_core::AgentKey { task: p.task, agent: p.agent };
                duolo_engine::ops::submit_for_plugin(engine, key, &p.text)?;
                Ok(serde_json::Value::Null)
            }
            other => anyhow::bail!("{other} is not a task method"),
        }
    }

    fn usage_accounts(&self) -> Vec<duolo_plugin_api::protocol::UsageAccount> {
        self.state.upgrade().map(|state| crate::quota_events::usage_accounts(&state)).unwrap_or_default()
    }

    fn ask_agent(&self, prompt: &str) -> Result<String, String> {
        use duolo_core::process::{output_within, Prompted};
        // Taken out under the lock, run without it: an answer takes seconds.
        let runtime = self.runtime().map_err(|e| e.localized())?;
        let agent = duolo_engine::ops::quick_agent(&runtime.engine).ok_or("no agent for small jobs")?;
        let asked = Prompted::new(&agent, Some(prompt)).ok_or("the agent takes no prompt")?;
        let (status, out) = output_within(asked, ASK_TIMEOUT).map_err(|e| e.to_string())?;
        if status.success() {
            Ok(out)
        } else {
            Err(format!("the agent exited with {status}"))
        }
    }

    fn action_state(&self, plugin: &str, state: ActionStateParams) {
        self.emit(UiEvent::ActionState(ActionState { plugin: plugin.into(), state }));
    }

    fn usage_changed(&self) {
        self.emit(UiEvent::UsageChanged);
    }

    fn plugins_changed(&self) {
        self.refresh_native_plugins();
        self.emit(UiEvent::PluginsChanged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_get_only_the_projects_of_the_saved_state() {
        use serde_json::{json, Value};
        let state = json!({ "projects": [{ "id": "shop", "path": "/x" }], "tasks": [1], "plans": ["long"] });
        assert_eq!(projects_only(&state), json!({ "projects": [{ "id": "shop" }] }));
        assert_eq!(projects_only(&Value::Null), Value::Null);
    }

    #[test]
    fn the_plugin_desk_does_not_keep_its_runtime_or_ui_alive() {
        struct TestUi {
            _owner: Arc<Runtime>,
        }
        impl Ui for TestUi {
            fn snapshot(&self, _: &crate::view::Snapshot) {}
            fn events(&self, _: &[TaskEvent]) {}
            fn background_status(
                &self,
                _: &crate::view::Snapshot,
                _: &[(String, crate::live::StatesReport)],
                _: &[crate::reminders::Notice],
            ) {
            }
            fn notify(&self, _: &str, _: &str, _: Option<TaskId>) {}
            fn badge(&self, _: &str, _: Option<u32>) {}
            fn plugin_event(&self, _: UiEvent) {}
        }
        let temp = tempfile::tempdir().unwrap();
        let engine = duolo_engine::Engine::open(duolo_core::Paths::at(temp.path())).unwrap();
        let state = Arc::new(Runtime::new(engine, &Default::default()));
        let owner = Arc::downgrade(&state);
        let ui = Arc::new(TestUi { _owner: state.clone() });
        start(&state, ui.clone(), HostOptions::default());
        let host = state.plugins.get().unwrap().clone();
        drop(ui);
        drop(state);
        assert!(owner.upgrade().is_none());
        host.shutdown();
    }

    /// The built-ins that are on are known before the host starts, and a built-in the user turned off is not
    /// among them.
    #[test]
    fn enabled_builtins_follow_the_saved_choice() {
        let dir = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(dir.path());
        let all = enabled_builtins(&duolo_plugin_host::Registry::load(
            &paths,
            &duolo_plugin_host::Builtins::new(duolo_builtins::manifests()),
        ));
        let naming = "duolo.naming";
        assert!(all.contains(naming), "{all:?}");
        assert!(all.contains("duolo.database"), "{all:?}");
        duolo_plugin_host::state::set_enabled(&paths.plugin_state_file(), naming, false).unwrap();
        let some = enabled_builtins(&duolo_plugin_host::Registry::load(
            &paths,
            &duolo_plugin_host::Builtins::new(duolo_builtins::manifests()),
        ));
        assert!(!some.contains(naming) && some.contains("duolo.database"));
    }
}

#[cfg(test)]
mod workflow;
