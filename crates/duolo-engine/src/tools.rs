//! Plugin tools for the agents Duolo starts, and grants of plugin resources (docs/plugin-database.md).
//!
//! Every process of a writing agent gets a token ([`duolo_core::tools::SESSION_ENV`]) and, for each plugin
//! offering tools, an MCP server in its arguments (HTTP or stdio, per the agent declaration). Tool calls
//! come back to the desktop app with the token; [`Engine::tool_task`] says which task is asking, and the
//! plugin gets that task's grants ([`Engine::task_grants`]). The engine knows nothing of what the tools do.
//!
//! Grants follow the rule databases always had: what the project's tasks may use by default, and a task's own
//! setting over it; nothing unless granted. They are kept in `state.json` on projects and tasks, so they go
//! with the task when it is closed and are backed up with the rest.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use duolo_core::tools::{server_name, PORT_ENV, SESSION_ENV};
use duolo_core::{AgentKey, AgentRole, ProjectId, TaskId, UserError};
use uuid::Uuid;

use crate::Engine;

/// The plugins offering tools to agents now, as the plugin host knows them.
pub type ToolPlugins = Box<dyn Fn() -> Vec<String> + Send + Sync>;

#[derive(Default)]
pub(crate) struct ToolAccess {
    port: Option<u16>,
    sessions: HashMap<AgentKey, String>,
    plugins: Option<ToolPlugins>,
}

impl ToolAccess {
    pub(crate) fn forget(&mut self, task: TaskId) {
        self.sessions.retain(|k, _| k.task != task);
    }
}

/// A project's grants of one plugin's resources.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectGrants {
    /// Resource id → level the project's tasks get unless set on the task.
    pub defaults: BTreeMap<String, String>,
    /// Tasks of the project with a setting of their own (`None`: may not use).
    pub tasks: Vec<(TaskId, BTreeMap<String, Option<String>>)>,
}

impl Engine {
    /// The desktop app takes tool requests on this local port.
    pub fn enable_agent_tools(&mut self, port: u16) {
        self.tools.port = Some(port);
    }

    /// Where to find the plugins offering tools; set by the desktop app with the plugin host.
    pub fn set_tool_plugins(&mut self, plugins: impl Fn() -> Vec<String> + Send + Sync + 'static) {
        self.tools.plugins = Some(Box::new(plugins));
    }

    pub(crate) fn tool_plugins(&self) -> Vec<String> {
        self.tools.plugins.as_ref().map(|plugins| plugins()).unwrap_or_default()
    }

    fn is_writer(&self, key: AgentKey) -> bool {
        let agent = self.state.task(key.task).and_then(|t| t.agent(key.agent));
        agent.is_some_and(|a| a.role == AgentRole::Writer && !a.kind.is_shell())
    }

    /// One MCP registration per plugin, all sharing the desktop's tool port.
    pub(crate) fn tool_args(&self, key: AgentKey, plugin: &duolo_agent::Plugin) -> Vec<String> {
        let Some(exe) = self.hook_program.as_deref() else { return vec![] };
        let Some(port) = self.tools.port else { return vec![] };
        if !self.is_writer(key) {
            return vec![];
        }
        let http = std::env::var("DUOLO_MCP_STDIO").as_deref() != Ok("1");
        self.tool_plugins()
            .iter()
            .flat_map(|id| {
                let url = http.then(|| format!("http://127.0.0.1:{port}/mcp/{id}"));
                plugin.mcp_server_args(exe, &server_name(id), id, url.as_deref())
            })
            .collect()
    }

    /// The port and a fresh token for a writing agent's process; the token dies with the process.
    pub(crate) fn tool_session(&mut self, key: AgentKey) -> Vec<(String, String)> {
        let Some(port) = self.tools.port else { return vec![] };
        if !self.is_writer(key) {
            return vec![];
        }
        let token = Uuid::new_v4().to_string();
        self.tools.sessions.insert(key, token.clone());
        vec![(PORT_ENV.into(), port.to_string()), (SESSION_ENV.into(), token)]
    }

    /// The task whose running agent holds `token`.
    pub fn tool_task(&mut self, token: &str) -> Result<TaskId> {
        let key = self.tools.sessions.iter().find_map(|(k, v)| (v == token).then_some(*k));
        let key = key.ok_or(UserError::ToolAccess)?;
        self.check_open(key.task)?;
        if !self.is_running(key) || !self.is_writer(key) {
            return Err(UserError::ToolAccess.into());
        }
        Ok(key.task)
    }

    /// The project's grants of `plugin`'s resources.
    pub fn plugin_grants(&self, plugin: &str, project: &ProjectId) -> Result<ProjectGrants> {
        let found = self.state.project(project).ok_or(UserError::ProjectNotFound)?;
        Ok(ProjectGrants {
            defaults: found.plugin_grants.get(plugin).cloned().unwrap_or_default(),
            tasks: self
                .state
                .tasks
                .iter()
                .filter(|t| t.project == *project)
                .filter_map(|t| Some((t.id, t.plugin_grants.get(plugin)?.clone())))
                .filter(|(_, grants)| !grants.is_empty())
                .collect(),
        })
    }

    /// Without `task`, the project's default for `resource` (`None` removes it); with `task`, the task's own
    /// setting (`None`: it may not use the resource).
    pub fn set_plugin_grant(
        &mut self,
        plugin: &str,
        project: &ProjectId,
        task: Option<TaskId>,
        resource: &str,
        level: Option<String>,
    ) -> Result<()> {
        self.update(|state| {
            match task {
                Some(task) => {
                    let task = state.task_mut(task).filter(|t| t.project == *project).ok_or(UserError::TaskNotFound)?;
                    task.plugin_grants.entry(plugin.into()).or_default().insert(resource.into(), level);
                }
                None => {
                    let found =
                        state.projects.iter_mut().find(|p| p.id == *project).ok_or(UserError::ProjectNotFound)?;
                    let grants = found.plugin_grants.entry(plugin.into()).or_default();
                    match level {
                        Some(level) => grants.insert(resource.into(), level),
                        None => grants.remove(resource),
                    };
                    if grants.is_empty() {
                        found.plugin_grants.remove(plugin);
                    }
                }
            }
            Ok(())
        })
    }

    /// The task follows the project's default for `resource` again.
    pub fn inherit_plugin_grant(&mut self, plugin: &str, task: TaskId, resource: &str) -> Result<()> {
        self.update(|state| {
            let task = state.task_mut(task).ok_or(UserError::TaskNotFound)?;
            if let Some(grants) = task.plugin_grants.get_mut(plugin) {
                grants.remove(resource);
                if grants.is_empty() {
                    task.plugin_grants.remove(plugin);
                }
            }
            Ok(())
        })
    }

    /// How many resources of each plugin `task` may use; plugins with none are left out.
    pub fn grant_counts(&self, task: TaskId) -> BTreeMap<String, usize> {
        let Some(found) = self.state.task(task) else { return BTreeMap::new() };
        let project = self.state.project(&found.project).map(|p| &p.plugin_grants);
        let plugins = found.plugin_grants.keys().chain(project.into_iter().flat_map(|g| g.keys()));
        plugins
            .map(|plugin| (plugin.clone(), self.task_grants(task, plugin).len()))
            .filter(|(_, count)| *count > 0)
            .collect()
    }

    /// What `task` may use of `plugin`'s resources: its own settings over the project's defaults.
    pub fn task_grants(&self, task: TaskId, plugin: &str) -> BTreeMap<String, String> {
        let Some(task) = self.state.task(task) else { return BTreeMap::new() };
        let mut grants =
            self.state.project(&task.project).and_then(|p| p.plugin_grants.get(plugin).cloned()).unwrap_or_default();
        for (resource, level) in task.plugin_grants.get(plugin).into_iter().flatten() {
            match level {
                Some(level) => grants.insert(resource.clone(), level.clone()),
                None => grants.remove(resource),
            };
        }
        grants
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;

    const PLUGIN: &str = "acme.redis";

    #[test]
    fn grants_follow_the_project_unless_set_on_the_task() {
        let (dir, mut engine, project) = engine_with_repo();
        let folder = dir.path().join("other");
        std::fs::create_dir(&folder).unwrap();
        let other = engine.add_project(&folder).unwrap();
        let first = engine.create_task(&project, "Inspect keys").unwrap();
        let elsewhere = engine.create_task(&other, "Unrelated").unwrap();
        assert!(engine.task_grants(first, PLUGIN).is_empty(), "nothing unless granted");
        assert!(engine.set_plugin_grant(PLUGIN, &project, Some(elsewhere), "c1", Some("read".into())).is_err());

        engine.set_plugin_grant(PLUGIN, &project, None, "c1", Some("read".into())).unwrap();
        assert_eq!(engine.task_grants(first, PLUGIN), BTreeMap::from([("c1".into(), "read".into())]));
        assert!(engine.task_grants(first, "acme.other").is_empty(), "grants are per plugin");
        assert!(engine.task_grants(elsewhere, PLUGIN).is_empty());

        engine.set_plugin_grant(PLUGIN, &project, Some(first), "c1", None).unwrap();
        engine.set_plugin_grant(PLUGIN, &project, Some(first), "c2", Some("write".into())).unwrap();
        assert_eq!(engine.task_grants(first, PLUGIN), BTreeMap::from([("c2".into(), "write".into())]));
        let grants = engine.plugin_grants(PLUGIN, &project).unwrap();
        assert_eq!(grants.defaults, BTreeMap::from([("c1".into(), "read".into())]));
        assert_eq!(grants.tasks, [(first, BTreeMap::from([("c1".into(), None), ("c2".into(), Some("write".into()))]))]);

        assert_eq!(engine.grant_counts(first), BTreeMap::from([(PLUGIN.into(), 1)]));
        engine.inherit_plugin_grant(PLUGIN, first, "c1").unwrap();
        let later = engine.create_task(&project, "Later").unwrap();
        let reopened = Engine::open(engine.paths().clone()).unwrap();
        assert_eq!(reopened.task_grants(first, PLUGIN).len(), 2, "kept in state.json");
        assert_eq!(reopened.task_grants(later, PLUGIN), BTreeMap::from([("c1".into(), "read".into())]));
        engine.set_plugin_grant(PLUGIN, &project, None, "c1", None).unwrap();
        assert!(engine.plugin_grants(PLUGIN, &project).unwrap().defaults.is_empty());
    }

    #[test]
    fn tokens_belong_to_a_running_writer() {
        let (_dir, mut engine, project) = engine_with_repo();
        let task = engine.create_task(&project, "Inspect keys").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(!engine.tools.sessions.contains_key(&key), "no port, no token");
        engine.stop_agent(key);

        engine.enable_agent_tools(12345);
        engine.start_agent(key).unwrap();
        let token = engine.tools.sessions[&key].clone();
        assert_eq!(engine.tool_task(&token).unwrap(), task);
        assert!(engine.tool_task("unknown").is_err());
        engine.stop_agent(key);
        assert!(engine.tool_task(&token).is_err(), "the token dies with the process");
        engine.start_agent(key).unwrap();
        assert!(engine.tool_task(&token).is_err());
        assert_eq!(engine.tool_task(&engine.tools.sessions[&key].clone()).unwrap(), task);
        engine.stop_agent(key);
    }
}
