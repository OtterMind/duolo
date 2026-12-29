//! Agent 不问你能做多少事（见 `duolo_core::Permission`），和设置里给每种 Agent 多带的参数、环境变量。
//!
//! 写代码的 Agent 按任务自己选的，没选过时按设置（单独设了的 Agent 用它自己的，否则用所有 Agent 的，默认都不问）。
//! 审阅者总是只读，不看这些。终端里启动时换成插件声明的参数，换了要下次启动才生效；
//! 聊天模式下由协议设置，中途换了马上生效。

use anyhow::Result;
use duolo_agent::Plugin;
use duolo_chat::Protocol;
use duolo_core::{AgentKey, AgentRole, Permission, Settings, TaskId, UserEnv, UserError};

use crate::engine::Engine;

/// 这种 Agent 在聊天模式下能选的权限（协议能设的）；不能在聊天模式下运行时为空。
pub fn chat_permissions(plugin: &Plugin) -> Vec<Permission> {
    let protocol = plugin.chat().and_then(|c| Protocol::from_name(&c.protocol));
    protocol.map(|p| p.permissions().to_vec()).unwrap_or_default()
}

/// 启动一个 Agent 时从设置里读到的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LaunchPrefs {
    pub permission: Permission,
    /// 多带的参数（只在终端里启动时带，见 `Plugin::launch`）。
    pub args: Vec<String>,
    pub env: UserEnv,
}

impl Engine {
    /// 启动 `key` 这个 Agent 时用的权限、参数、环境变量。设置每次启动时读，改了不用通知引擎。
    pub(crate) fn launch_prefs(&self, key: AgentKey) -> LaunchPrefs {
        let Some((task, agent)) = self.state.task(key.task).and_then(|t| Some((t, t.agent(key.agent)?))) else {
            return LaunchPrefs::default();
        };
        if agent.kind.is_shell() {
            return LaunchPrefs::default();
        }
        let settings = Settings::load(&self.paths.settings_file()).unwrap_or_default();
        let kind = agent.kind.0.as_str();
        let permission = match agent.role {
            AgentRole::Writer => task.permission.unwrap_or_else(|| settings.permission_for(kind)),
            AgentRole::Reviewer | AgentRole::Shell => Permission::Own,
        };
        LaunchPrefs { permission, args: settings.args_for(kind), env: settings.env_for(kind) }
    }

    /// 任务里写代码的 Agent 现在用的权限。
    pub fn permission_of(&self, task: TaskId) -> Result<Permission> {
        Ok(self.launch_prefs(self.writer_key(task)?).permission)
    }

    /// 换这个任务的权限（`None` 回到按设置）。聊天模式下马上告诉 Agent；在终端里运行的下次启动生效，
    /// `restart` 时马上接着同一次会话重新启动（正在干的这一轮会被打断）。
    pub fn set_task_permission(&mut self, task: TaskId, permission: Option<Permission>, restart: bool) -> Result<()> {
        self.state.task(task).ok_or(UserError::TaskNotFound)?;
        let key = self.writer_key(task)?;
        if restart && self.sessions.contains_key(&key) {
            self.available_agent(&self.plugin_of(key)?.kind())?;
            self.ready_folder(key)?;
        }
        self.update(|state| {
            if let Some(task) = state.task_mut(task) {
                task.permission = permission;
            }
            Ok(())
        })?;
        let now = self.launch_prefs(key).permission;
        if let Some(chat) = self.chats.get(&key) {
            chat.set_permission(now);
        } else if restart && self.sessions.contains_key(&key) {
            self.relaunch(key)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tests::engine_with_repo;

    #[test]
    fn writer_follows_task_then_agent_then_all() {
        let (_dir, mut engine, project) = engine_with_repo();
        let task = engine.create_task(&project, "Add a page").unwrap();
        let key = engine.writer_key(task).unwrap();
        let path = engine.paths.settings_file();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(engine.launch_prefs(key).permission, Permission::Full, "没设置过时都不问");
        Settings::update(&path, |s| {
            s.permission = Some(Permission::Ask);
            s.agent_args.insert("claude".into(), "--model opus".into());
        })
        .unwrap();
        let prefs = engine.launch_prefs(key);
        assert_eq!((prefs.permission, prefs.args), (Permission::Ask, vec!["--model".into(), "opus".into()]));
        Settings::update(&path, |s| {
            s.agent_permissions.insert("claude".into(), Permission::Edits);
        })
        .unwrap();
        assert_eq!(engine.launch_prefs(key).permission, Permission::Edits);
        engine.set_task_permission(task, Some(Permission::Auto), false).unwrap();
        assert_eq!(engine.permission_of(task).unwrap(), Permission::Auto);
        engine.set_task_permission(task, None, false).unwrap();
        assert_eq!(engine.permission_of(task).unwrap(), Permission::Edits);
        let reviewer = engine.start_reviewer(task).unwrap();
        assert_eq!(engine.launch_prefs(reviewer).permission, Permission::Own, "审阅者只读");
    }
}
