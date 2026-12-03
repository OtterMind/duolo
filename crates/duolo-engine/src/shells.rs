//! 任务里另开的终端：用户自己的 shell（见 `duolo_agent::Manifest::shell`），工作目录是任务的 worktree，
//! 不用跳到系统的终端软件。它不是 AI：不写需求、不参与交接，任务关掉时一起结束。
//!
//! 写代码的也可以就是终端（新建任务时选「终端」）：任务的需求就是要运行的命令，等 shell 准备好打进去运行，
//! 运行完终端还在，可以接着用；没写命令时就是一个能打字的 shell。这种任务和别的任务一样能并排看、交给 Agent、关闭。

use anyhow::Result;
use duolo_core::{AgentKey, AgentKind, AgentRole, AgentSpec, TaskId, UserError};

use crate::engine::Engine;

impl Engine {
    /// Opens a user-owned auxiliary terminal in the task directory.
    pub fn open_shell(&mut self, id: TaskId) -> Result<AgentKey> {
        self.open_owned_shell(id, None)
    }

    pub fn open_owned_shell(&mut self, id: TaskId, owner: Option<&str>) -> Result<AgentKey> {
        self.require_bundled_plugin("duolo.terminal")?;
        self.check_open(id)?;
        let agent = self.update(|state| {
            let task = state.task_mut(id).ok_or(UserError::TaskNotFound)?;
            let agent = task.next_agent_id();
            let mut spec = AgentSpec::new(agent, AgentKind::shell(), AgentRole::Shell);
            spec.shell_owner = owner.map(str::to_owned);
            task.agents.push(spec);
            Ok(agent)
        })?;
        let key = AgentKey { task: id, agent };
        if let Err(err) = self.start_agent(key) {
            self.close_shell(key)?;
            return Err(err);
        }
        Ok(key)
    }

    /// Plugin input is confined to auxiliary shells that were explicitly created by this plugin.
    pub fn write_owned_shell(&mut self, owner: &str, key: AgentKey, text: &str) -> Result<()> {
        self.require_bundled_plugin("duolo.terminal")?;
        self.check_open(key.task)?;
        let owned = self.state().task(key.task).and_then(|t| t.agent(key.agent)).is_some_and(|a| {
            a.role == AgentRole::Shell && a.kind == AgentKind::shell() && a.shell_owner.as_deref() == Some(owner)
        });
        if !owned {
            return Err(UserError::AgentNotRunning.into());
        }
        self.write(key, text.as_bytes())
    }

    /// Retire the auxiliary shell before stopping its PTY. A stale tab can never stop the writer.
    pub fn close_shell(&mut self, key: AgentKey) -> Result<()> {
        self.update(|state| {
            let task = state.task_mut(key.task).ok_or(UserError::TaskNotFound)?;
            let at = task
                .agents
                .iter()
                .position(|a| a.id == key.agent && a.role == AgentRole::Shell)
                .ok_or(UserError::AgentNotRunning)?;
            let closed = task.agents.remove(at);
            task.retired.push(closed);
            Ok(())
        })?;
        self.stop_agent(key);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use duolo_core::Paths;

    use super::*;
    use crate::engine::TaskOptions;
    use crate::status::AgentStatus;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// 用 /bin/sh 当用户的 shell，不读测试机器上用户自己的配置。
    fn engine() -> (tempfile::TempDir, Engine, duolo_core::ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[agents.shell]\ncommand = \"/bin/sh\"\n").unwrap();
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        let project = engine.add_project(&repo).unwrap();
        (dir, engine, project)
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn plugin_input_only_reaches_its_own_auxiliary_shell() {
        let (_dir, mut engine, project) = engine();
        let opts = TaskOptions { writer: Some(AgentKind::shell()), ..Default::default() };
        let id = engine.create_task_with(&project, "", &opts).unwrap();
        let writer = engine.writer_key(id).unwrap();
        let owned = engine.open_owned_shell(id, Some("acme.one")).unwrap();
        let other = engine.open_shell(id).unwrap();
        assert!(engine.write_owned_shell("acme.two", owned, "x").is_err());
        assert!(engine.write_owned_shell("acme.one", other, "x").is_err());
        assert!(engine.write_owned_shell("acme.one", writer, "x").is_err());
        engine.write_owned_shell("acme.one", owned, "echo ready > plugin.txt\r").unwrap();
        let folder = engine.state().task(id).unwrap().worktree.clone();
        wait("plugin shell input", || folder.join("plugin.txt").exists());
        engine.set_bundled_plugins(|plugin| plugin != "duolo.terminal");
        assert!(engine.write_owned_shell("acme.one", owned, "x").is_err());
        assert!(engine.open_owned_shell(id, Some("acme.one")).is_err());
        engine.shutdown();
    }

    /// 终端任务：需求就是命令，在任务的 worktree 里的 shell 里运行；运行完 shell 还在，可以接着打字。
    #[test]
    fn a_shell_task_runs_its_command_and_stays_open() {
        let (_dir, mut engine, project) = engine();
        let opts = TaskOptions { writer: Some(AgentKind::shell()), ..Default::default() };
        let id = engine.create_task_with(&project, "pwd > where.txt", &opts).unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        let key = engine.writer_key(id).unwrap();
        engine.start_agent(key).unwrap();
        wait("the command", || {
            engine.poll_events();
            worktree.join("where.txt").exists()
        });
        let written = std::fs::read_to_string(worktree.join("where.txt")).unwrap();
        assert_eq!(Path::new(written.trim()).canonicalize().unwrap(), worktree.canonicalize().unwrap());
        assert!(engine.agent_status(key).is_live(), "运行完终端还在");
        engine.write(key, b"echo more > more.txt\r").unwrap();
        wait("typing after the command", || worktree.join("more.txt").exists());

        // 退出后再启动：重新打开 shell，并再运行一遍这条命令。
        engine.write(key, b"exit\r").unwrap();
        wait("the shell to exit", || matches!(engine.agent_status(key), AgentStatus::Exited(_)));
        std::fs::remove_file(worktree.join("where.txt")).unwrap();
        engine.start_agent(key).unwrap();
        wait("the command to run again", || {
            engine.poll_events();
            worktree.join("where.txt").exists()
        });
        engine.shutdown();
    }

    /// 新任务的准备：被忽略的 `.env` 复制进 worktree；项目的初始化命令在任务里另开的终端里运行一次，
    /// 写代码的不等它。重新打开这个终端时不再运行。
    #[test]
    fn a_new_task_gets_ignored_files_and_runs_the_setup_command() {
        let (_dir, mut engine, project) = engine();
        let root = engine.state().project(&project).unwrap().root.clone();
        std::fs::write(root.join(".gitignore"), ".env\n").unwrap();
        git(&root, &["add", ".gitignore"]);
        git(&root, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "ignore"]);
        std::fs::write(root.join(".env"), "KEY=1\n").unwrap();

        // 没设初始化命令：只有写代码的。
        let opts = TaskOptions { writer: Some(AgentKind::shell()), ..Default::default() };
        let plain = engine.create_task_with(&project, "", &opts).unwrap();
        assert_eq!(engine.state().task(plain).unwrap().agents.len(), 1);

        engine.set_project_setup(&project, Some("  echo ready > setup.txt  ")).unwrap();
        assert_eq!(engine.state().project(&project).unwrap().setup.as_deref(), Some("echo ready > setup.txt"));
        let id = engine.create_task_with(&project, "", &opts).unwrap();
        let task = engine.state().task(id).unwrap().clone();
        assert_eq!(std::fs::read_to_string(task.worktree.join(".env")).unwrap(), "KEY=1\n");
        let setup = task.agents.iter().find(|a| a.setup).expect("初始化终端");
        assert_eq!(setup.role, AgentRole::Shell);
        assert_eq!(setup.prompt.as_deref(), Some("echo ready > setup.txt"));
        let key = task.key(setup.id);

        engine.start_setup(id).unwrap();
        wait("the setup command", || {
            engine.poll_events();
            task.worktree.join("setup.txt").exists()
        });
        assert_eq!(engine.agent_status(engine.writer_key(id).unwrap()), AgentStatus::NotStarted, "写代码的不受影响");
        let after = engine.state().task(id).unwrap().agent(key.agent).unwrap().clone();
        assert!(after.launched && after.prompt.is_none(), "只运行一次");

        // 重新打开：空的 shell，不再运行。
        engine.write(key, b"exit\r").unwrap();
        wait("the shell to exit", || matches!(engine.agent_status(key), AgentStatus::Exited(_)));
        std::fs::remove_file(task.worktree.join("setup.txt")).unwrap();
        engine.start_setup(id).unwrap();
        assert!(!engine.agent_status(key).is_live(), "启动过的不再自动启动");
        engine.start_agent(key).unwrap();
        engine.write(key, b"echo again > again.txt\r").unwrap();
        wait("typing in the reopened shell", || task.worktree.join("again.txt").exists());
        assert!(!task.worktree.join("setup.txt").exists());

        engine.set_project_setup(&project, Some(" ")).unwrap();
        assert_eq!(engine.state().project(&project).unwrap().setup, None);
        engine.shutdown();
    }

    /// 任务里另开的终端：在 worktree 里能打字，关掉后从任务里去掉，写代码的 Agent 不受影响。
    #[test]
    fn a_task_can_open_and_close_its_own_terminals() {
        let (_dir, mut engine, project) = engine();
        let opts = TaskOptions { writer: Some(AgentKind::shell()), ..Default::default() };
        let id = engine.create_task_with(&project, "", &opts).unwrap();
        let worktree = engine.state().task(id).unwrap().worktree.clone();
        let writer = engine.writer_key(id).unwrap();

        let shell = engine.open_shell(id).unwrap();
        assert_ne!(shell, writer);
        assert!(engine.agent_status(shell).is_live());
        engine.write(shell, b"echo hello > typed.txt\r").unwrap();
        wait("the typed command", || worktree.join("typed.txt").exists());

        engine.close_shell(shell).unwrap();
        let task = engine.state().task(id).unwrap();
        assert_eq!(task.agents.iter().map(|a| a.id).collect::<Vec<_>>(), [writer.agent]);
        assert!(task.retired.iter().any(|a| a.id == shell.agent));
        assert_eq!(engine.agent_status(shell), AgentStatus::NotStarted);
        assert_ne!(engine.open_shell(id).unwrap(), shell, "编号不再用");
        engine.shutdown();
    }
}
