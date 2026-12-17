//! An agent that quits right after starting most likely could not start: not installed properly, not signed in,
//! an argument its version does not know. What it printed is usually on its screen, but on macOS the output of a
//! program that exits at once can be lost in the pseudo terminal. So Duolo says it quit early, with the exit
//! code, and offers to run the same command in a shell of the task, typed but not run: the shell stays open, so
//! whatever the agent prints there stays readable.

use std::time::Duration;

use anyhow::{Context, Result};
use duolo_agent::Start;
use duolo_core::{AgentKey, UserError};

use crate::engine::Engine;

/// Quitting within this long after starting counts as not having started.
pub const EARLY_EXIT: Duration = Duration::from_secs(10);

impl Engine {
    /// The exit code when the agent quit within [`EARLY_EXIT`] of starting, having failed or printed nothing.
    /// `None` while it runs, after a normal run, or when Duolo stopped it.
    pub fn early_exit(&self, key: AgentKey) -> Option<u32> {
        let session = self.sessions.get(&key)?;
        let (exit, ran) = session.exited_after()?;
        let blank = session.with_screen(|screen| screen.contents().trim().is_empty());
        (ran < EARLY_EXIT && (!exit.success || blank)).then_some(exit.code)
    }

    /// The command that starts the agent, as the user would type it in the task's shell: its program, arguments
    /// and environment (the account it uses included), without the request and what Duolo adds for itself.
    pub fn launch_line(&self, key: AgentKey) -> Result<String> {
        let task = self.state.task(key.task).ok_or(UserError::TaskNotFound)?;
        let agent = task.agent(key.agent).context("agent not found")?;
        let plugin = self.agents.get(&agent.kind)?;
        let prefs = self.launch_prefs(key);
        // The model it was started on: a model it doesn't know is one reason it quits at once.
        let model = self.terminal_model(key).model;
        let launch = plugin.launch(Start {
            role: agent.role,
            resume: false,
            session: None,
            hooks: None,
            prompt: None,
            instructions: None,
            permission: prefs.permission,
            args: &prefs.args,
            model: model.as_deref(),
        });
        let env: Vec<(String, String)> = self
            .live
            .home
            .vars()
            .into_iter()
            .chain(launch.env)
            .chain(prefs.env)
            .chain(self.account_vars(key))
            .collect();
        Ok(duolo_core::process::shell_line(&env, &launch.program, &launch.args))
    }

    /// Opens a shell in the task with the agent's command typed in, not run: the user presses Enter to see what
    /// it prints. Returns the shell.
    pub fn open_launch_shell(&mut self, key: AgentKey) -> Result<AgentKey> {
        let line = self.launch_line(key)?;
        let shell = self.open_shell(key.task)?;
        self.live.typed.insert(shell, line);
        Ok(shell)
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::tests::engine_with_repo;
    use crate::status::AgentStatus;

    #[test]
    fn an_agent_quitting_at_once_is_reported_with_its_command() {
        let (dir, engine, _) = engine_with_repo();
        drop(engine);
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let config =
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", \"echo 'not signed in'; exit 3\", \"agent\"]\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut engine = crate::Engine::open(duolo_core::Paths::at(&home)).unwrap();
        let project = engine.add_project(&dir.path().join("shop")).unwrap();
        let task = engine.create_task(&project, "Fix it").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !matches!(engine.agent_status(key), AgentStatus::Exited(_)) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(engine.early_exit(key), Some(3));
        let line = engine.launch_line(key).unwrap();
        assert!(line.contains("sh") && line.contains("not signed in"), "{line}");
        assert!(!line.contains("Fix it"), "the request is not part of it: {line}");

        let shell = engine.open_launch_shell(key).unwrap();
        assert!(engine.state().task(task).unwrap().agent(shell.agent).is_some());
        assert_eq!(engine.live.typed.get(&shell), Some(&line));
        // Typed once the shell is ready, and not run: the agent's own output never shows on its own line.
        let screen = |engine: &crate::Engine| {
            engine.sessions.get(&shell).map(|s| s.with_screen(|screen| screen.contents())).unwrap_or_default()
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while (engine.live.typed.contains_key(&shell) || !screen(&engine).contains("not signed in"))
            && std::time::Instant::now() < deadline
        {
            engine.poll_events();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let shown = screen(&engine);
        assert!(shown.contains("not signed in"), "typed into the shell: {shown}");
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(!screen(&engine).lines().any(|l| l.trim() == "not signed in"), "not run: {}", screen(&engine));
        engine.shutdown();
    }
}
