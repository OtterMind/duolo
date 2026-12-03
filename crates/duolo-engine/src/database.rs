//! 数据库连接归项目所有，权限记在连接（项目里的任务默认）和任务（单独设的）上，每个写代码的进程有独立的本地访问令牌。
use std::collections::HashMap;

use anyhow::Result;
use duolo_core::database::{Access, Connection, PLUGIN_ID};
use duolo_core::{AgentKey, AgentRole, ProjectId, TaskId, UserError};
use uuid::Uuid;

use crate::Engine;

#[derive(Default)]
pub(crate) struct DatabaseAccess {
    port: Option<u16>,
    sessions: HashMap<AgentKey, String>,
}

impl DatabaseAccess {
    pub(crate) fn forget(&mut self, task: TaskId) {
        self.sessions.retain(|k, _| k.task != task);
    }
}

impl Engine {
    pub fn enable_database_agent(&mut self, port: u16) {
        self.databases.port = Some(port);
    }

    pub(crate) fn database_args(&self, key: AgentKey, plugin: &duolo_agent::Plugin) -> Vec<String> {
        if self.databases.port.is_none()
            || !self.bundled_enabled(PLUGIN_ID)
            || !self.state.task(key.task).and_then(|t| t.agent(key.agent)).is_some_and(|a| a.role == AgentRole::Writer)
        {
            return vec![];
        }
        self.hook_program.as_deref().map(|exe| plugin.database_args(exe)).unwrap_or_default()
    }

    pub(crate) fn database_session(&mut self, key: AgentKey) -> Vec<(String, String)> {
        let Some(port) = self.databases.port else { return vec![] };
        if !self.bundled_enabled(PLUGIN_ID) {
            return vec![];
        }
        let agent = self.state.task(key.task).and_then(|t| t.agent(key.agent));
        if !agent.is_some_and(|a| a.role == AgentRole::Writer && !a.kind.is_shell()) {
            return vec![];
        }
        let token = Uuid::new_v4().to_string();
        self.databases.sessions.insert(key, token.clone());
        vec![("DUOLO_DB_PORT".into(), port.to_string()), ("DUOLO_DB_SESSION".into(), token)]
    }

    pub fn database_task(&mut self, token: &str) -> Result<TaskId> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        let key = self.databases.sessions.iter().find_map(|(k, v)| (v == token).then_some(*k));
        let key = key.ok_or(UserError::DatabaseAccess)?;
        self.check_open(key.task)?;
        if !self.is_running(key) || self.state.task(key.task).and_then(|t| t.agent(key.agent)).is_none() {
            return Err(UserError::DatabaseAccess.into());
        }
        Ok(key.task)
    }

    pub fn database_list(&self, project: &ProjectId) -> Result<&[Connection]> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        Ok(&self.state.project(project).ok_or(UserError::ProjectNotFound)?.databases)
    }

    pub fn save_database(&mut self, project: &ProjectId, connection: Connection) -> Result<()> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        self.update(|s| {
            let p = s.projects.iter_mut().find(|p| p.id == *project).ok_or(UserError::ProjectNotFound)?;
            p.databases.push(connection);
            Ok(())
        })
    }

    pub fn remove_database(&mut self, project: &ProjectId, id: &str) -> Result<()> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        self.update(|s| {
            let p = s.projects.iter_mut().find(|p| p.id == *project).ok_or(UserError::ProjectNotFound)?;
            p.databases.retain(|c| c.id != id);
            for task in s.tasks.iter_mut().filter(|t| t.project == *project) {
                task.databases.remove(id);
            }
            Ok(())
        })
    }

    pub fn database_grant(
        &mut self,
        project: &ProjectId,
        task: TaskId,
        id: String,
        access: Option<Access>,
    ) -> Result<()> {
        if self.databases.port.is_none()
            || self.state.task(task).is_none_or(|t| &t.project != project)
            || !self.database_list(project)?.iter().any(|c| c.id == id)
        {
            return Err(UserError::DatabaseAccess.into());
        }
        self.update(|s| {
            s.task_mut(task).ok_or(UserError::TaskNotFound)?.databases.insert(id, access);
            Ok(())
        })
    }

    /// 任务不再单独设，跟着连接的默认权限走。
    pub fn database_inherit(&mut self, task: TaskId, id: &str) -> Result<()> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        self.update(|s| {
            s.task_mut(task).ok_or(UserError::TaskNotFound)?.databases.remove(id);
            Ok(())
        })
    }

    /// 项目里的任务默认能怎么用这个连接（单独设过的任务不受影响）。
    pub fn database_default(&mut self, project: &ProjectId, id: &str, access: Option<Access>) -> Result<()> {
        self.require_bundled_plugin(PLUGIN_ID)?;
        self.update(|s| {
            let p = s.projects.iter_mut().find(|p| p.id == *project).ok_or(UserError::ProjectNotFound)?;
            p.databases.iter_mut().find(|c| c.id == id).ok_or(UserError::DatabaseAccess)?.default_access = access;
            Ok(())
        })
    }

    /// 任务现在能怎么用这个连接：单独设过的按任务的，没设过的按连接的默认权限。
    pub fn database_access(&self, task: TaskId, id: &str) -> Option<Access> {
        let task = self.state.task(task)?;
        match task.databases.get(id) {
            Some(access) => *access,
            None => self.state.project(&task.project)?.databases.iter().find(|c| c.id == id)?.default_access,
        }
    }

    /// 任务是不是单独设过这个连接的权限。
    pub fn database_overridden(&self, task: TaskId, id: &str) -> bool {
        self.state.task(task).is_some_and(|t| t.databases.contains_key(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;
    use duolo_core::database::Target;

    #[test]
    fn permissions_belong_to_the_project_task_and_live_agent() {
        let (dir, mut engine, project) = engine_with_repo();
        let folder = dir.path().join("other");
        std::fs::create_dir(&folder).unwrap();
        let other = engine.add_project(&folder).unwrap();
        let first = engine.create_task(&project, "Inspect tables").unwrap();
        let second = engine.create_task(&other, "Unrelated task").unwrap();
        engine.enable_database_agent(12345);
        let id = String::from("test-db");
        engine
            .save_database(
                &project,
                Connection {
                    default_access: None,
                    id: id.clone(),
                    name: "Test".into(),
                    target: Target::Sqlite { path: dir.path().join("db") },
                },
            )
            .unwrap();
        assert!(engine.database_access(first, &id).is_none());
        assert!(engine.database_grant(&project, second, id.clone(), Some(Access::Read)).is_err());
        assert!(engine.database_grant(&other, second, id.clone(), Some(Access::Read)).is_err());
        let key = engine.writer_key(first).unwrap();
        engine.start_agent(key).unwrap();
        let token = engine.databases.sessions[&key].clone();
        assert_eq!(engine.database_task(&token).unwrap(), first);
        assert!(engine.database_task("unknown").is_err());
        engine.database_grant(&project, first, id.clone(), Some(Access::Read)).unwrap();
        assert_eq!(engine.database_access(first, &id), Some(Access::Read));
        engine.database_grant(&project, first, id.clone(), None).unwrap();
        assert_eq!(engine.database_access(first, &id), None);
        // 项目里的任务默认只读；单独设成不让用的任务不受影响，恢复默认后跟着默认走。
        engine.database_default(&project, &id, Some(Access::Read)).unwrap();
        assert_eq!(engine.database_access(first, &id), None);
        assert!(engine.database_overridden(first, &id));
        engine.database_inherit(first, &id).unwrap();
        assert_eq!(engine.database_access(first, &id), Some(Access::Read));
        assert!(!engine.database_overridden(first, &id));
        let third = engine.create_task(&project, "New task").unwrap();
        assert_eq!(engine.database_access(third, &id), Some(Access::Read));
        assert_eq!(engine.database_access(second, &id), None);
        // 权限记在 state.json 里，重新打开还在。
        let reopened = Engine::open(engine.paths().clone()).unwrap();
        assert_eq!(reopened.database_access(third, &id), Some(Access::Read));
        engine.stop_agent(key);
        assert!(engine.database_task(&token).is_err());
        engine.start_agent(key).unwrap();
        assert!(engine.database_task(&token).is_err());
        let new_token = engine.databases.sessions[&key].clone();
        assert_eq!(engine.database_task(&new_token).unwrap(), first);
        engine.database_grant(&project, first, id.clone(), Some(Access::Write)).unwrap();
        engine.stop_agent(key);
        engine.set_bundled_plugins(|id| id != PLUGIN_ID);
        engine.start_agent(key).unwrap();
        assert!(engine.database_task(&new_token).is_err());
        assert!(engine.database_session(key).is_empty());
        engine.stop_agent(key);
        engine.set_bundled_plugins(|_| true);
        assert_eq!(engine.database_access(first, &id), Some(Access::Write));
        engine.remove_database(&project, &id).unwrap();
        assert!(engine.database_list(&project).unwrap().is_empty());
        assert_eq!(engine.database_access(first, &id), None);
        engine.stop_agent(key);
    }
}
