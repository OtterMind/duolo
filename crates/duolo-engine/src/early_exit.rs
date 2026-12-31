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
        let plugin = self.plugin_of(key)?;
        let mut prefs = self.launch_prefs(key);
        // The model it was started on: a model it doesn't know is one reason it quits at once.
        let model = self.terminal_model(key).model;
        prefs.args.extend(self.terminal_effort_args(key, model.as_deref(), &prefs.args));
        let mut launch = plugin.launch(Start {
            role: agent.role,
            resume: false,
            session: None,
            hooks: None,
            prompt: None,
            instructions: None,
            instructions_by_file: None,
            permission: prefs.permission,
            args: &prefs.args,
            model: model.as_deref(),
        });
        plugin.run_as(&self.used_account(key), &prefs.env).launch(&mut launch.args, &mut launch.env);
        Ok(duolo_core::process::shell_line(&launch.env, &launch.program, &launch.args))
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

    /// The command typed is the one that failed: that of the release in the task, not of the one elsewhere.
    #[test]
    fn the_command_offered_is_the_one_of_its_release() {
        use duolo_core::{AgentKind, Permission};
        let (dir, engine, _) = engine_with_repo();
        drop(engine);
        let home = dir.path().join("home");
        let plugin = home.join("agents/old");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"old\"\nname = \"Old\"\ncommand = \"duolo-test-launch-line\"\n\
                        [permissions]\nauto = [\"--auto\"]\nsince = { auto = \"2.0.0\" }\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = crate::Engine::open(duolo_core::Paths::at(&home)).unwrap();
        let project = engine.add_project(&dir.path().join("shop")).unwrap();
        let kind = AgentKind("old".into());
        let opts =
            crate::TaskOptions { writer: Some(kind.clone()), permission: Some(Permission::Auto), ..Default::default() };
        let task = engine.create_task_with(&project, "Fix it", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        for (version, passed) in [("1.0.0", false), ("2.0.0", true)] {
            let plugin = engine.agents().get(&kind).unwrap().at_release(Some(version.into()));
            engine.releases.insert((task, kind.clone()), Some(plugin));
            let line = engine.launch_line(key).unwrap();
            assert_eq!(line.contains("--auto"), passed, "{version}: {line}");
        }
    }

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
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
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

    #[cfg(unix)]
    #[test]
    fn a_quiet_shell_waits_for_its_prompt_before_pasting_the_launch_command() {
        let (dir, engine, _) = engine_with_repo();
        drop(engine);
        let home = dir.path().join("home");
        let config = r#"[agents.claude]
command = "sh"
args = ["-c", "echo launch-test"]
[agents.shell]
command = "sh"
args = ["-c", "while [ ! -f ready ]; do sleep 0.1; done; printf 'ready> '; read line"]
"#;
        std::fs::write(home.join("config.toml"), config).unwrap();
        let mut engine = crate::Engine::open(duolo_core::Paths::at(&home)).unwrap();
        let project = engine.add_project(&dir.path().join("shop")).unwrap();
        let task = engine.create_task(&project, "Fix it").unwrap();
        let key = engine.writer_key(task).unwrap();
        let shell = engine.open_launch_shell(key).unwrap();
        let manual = engine.open_launch_shell(key).unwrap();
        engine.write(manual, b"\x1b[12;4R").unwrap();
        assert!(engine.live.typed.contains_key(&manual), "terminal reply");
        engine.write(manual, b"x").unwrap();
        assert!(!engine.live.typed.contains_key(&manual), "user took over");
        engine.close_shell(manual).unwrap();

        let submitted = engine.open_launch_shell(key).unwrap();
        engine.submit(submitted, "manual").unwrap();
        assert!(!engine.live.typed.contains_key(&submitted), "user submitted a message");
        engine.close_shell(submitted).unwrap();

        let pasted = engine.open_launch_shell(key).unwrap();
        engine.paste(pasted, "manual", true).unwrap();
        assert!(!engine.live.typed.contains_key(&pasted), "a paste with its own Enter");
        engine.close_shell(pasted).unwrap();

        let newline = engine.open_launch_shell(key).unwrap();
        engine.paste(newline, "", false).unwrap();
        assert!(engine.live.typed.contains_key(&newline), "empty paste");
        engine.paste(newline, "\n", false).unwrap();
        assert!(!engine.live.typed.contains_key(&newline), "a pasted newline still reaches the shell");
        engine.close_shell(newline).unwrap();

        let dictated = engine.open_launch_shell(key).unwrap();
        engine.dictate(dictated, "manual", None).unwrap();
        assert!(!engine.live.typed.contains_key(&dictated), "user dictated a message");
        engine.close_shell(dictated).unwrap();

        let ended = engine.open_launch_shell(key).unwrap();
        engine.session_mut(ended).unwrap().stop();
        assert!(engine.write(ended, b"x").is_err());
        assert!(engine.paste(ended, "manual", false).is_err());
        assert!(engine.live.typed.contains_key(&ended), "rejected input did not take over");
        engine.poll_events();
        assert!(!engine.live.typed.contains_key(&ended), "no prefill after exit");
        engine.close_shell(ended).unwrap();

        let closed = engine.open_launch_shell(key).unwrap();
        engine.close_shell(closed).unwrap();
        assert!(!engine.live.typed.contains_key(&closed));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while engine.agent_status(shell) != AgentStatus::Idle {
            assert!(std::time::Instant::now() < deadline, "waiting for the idle timeout");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        engine.poll_events();
        assert!(engine.live.typed.contains_key(&shell), "the blank shell is still starting");
        let path = engine.state().task(task).unwrap().worktree.join("ready");
        std::fs::write(path, "").unwrap();
        loop {
            engine.poll_events();
            let shown = engine.session(shell).unwrap().with_screen(|s| s.contents());
            if shown.contains("launch-test") {
                assert!(shown.starts_with("ready> "), "{shown}");
                break;
            }
            assert!(std::time::Instant::now() < deadline, "not pasted: {shown}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        engine.shutdown();
    }
}

/// Starts whose agent is a script.
#[cfg(all(test, unix))]
pub(crate) mod script_tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use duolo_core::{Paths, Surface, TaskId};

    use super::*;
    use crate::engine::tests::engine_with_repo;

    /// An engine whose Claude is `script`, a file of its own.
    pub(crate) fn engine_running(script: &str, extra: &str) -> (tempfile::TempDir, Engine, TaskId, String) {
        let (dir, engine, _) = engine_with_repo();
        drop(engine);
        let program = dir.path().join("launcher");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let program = program.display().to_string();
        std::fs::write(home.join("config.toml"), format!("[agents.claude]\ncommand = {program:?}\n{extra}")).unwrap();
        crate::engine::tests::own_permissions(&home);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        engine.set_cli_dir(dir.path().join("bin"));
        let project = engine.add_project(&dir.path().join("shop")).unwrap();
        let task = engine.create_task(&project, "Export orders | all").unwrap();
        (dir, engine, task, program)
    }

    fn starts(dir: &Path) -> Vec<String> {
        let log = std::fs::read_to_string(dir.join("starts")).unwrap_or_default();
        log.split("--end--\n").filter(|s| !s.is_empty()).map(str::to_string).collect()
    }

    /// Runs the engine as the app does, for `time` or until `done`.
    fn run(engine: &mut Engine, time: Duration, mut done: impl FnMut(&mut Engine) -> bool) -> bool {
        let deadline = Instant::now() + time;
        while Instant::now() < deadline {
            engine.retry_failed_resumes();
            engine.poll_events();
            if done(engine) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        false
    }

    /// A Claude that reads its instructions from a file is given the path alone, so there is nothing to trip over; an
    /// older one, or one the user gave instructions of their own, still gets the text.
    #[test]
    fn instructions_go_in_a_file_where_the_version_reads_one() {
        let version = |v: &str| format!("[ \"$1\" = --version ] && echo '{v} (Claude Code)' && exit 0\n");
        let start = |version_line: String, extra: &str| {
            let script = format!("{version_line}echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\ncat");
            let (dir, mut engine, task, _) = engine_running(&script, extra);
            let key = engine.writer_key(task).unwrap();
            engine.plugin_of(key).unwrap().learn_version();
            engine.start_agent(key).unwrap();
            // One that doesn't know `--version` notes that it was asked.
            let started = || starts(dir.path()).into_iter().find(|args| args != "--version");
            assert!(run(&mut engine, Duration::from_secs(20), |_| started().is_some()));
            let args = started().unwrap();
            (dir, engine, task, key, args)
        };
        let (_dir, mut engine, task, key, args) = start(version("2.1.345"), "");
        let file = engine.instructions_path(key);
        assert!(args.contains(&format!("--append-system-prompt-file {}", file.display())), "{args}");
        assert!(!args.contains("duolo automation"), "{args}");
        assert!(std::fs::read_to_string(&file).unwrap().contains("duolo automation ls|run"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        engine.close_task(task).unwrap();
        assert!(!file.exists(), "gone with its task");
        engine.shutdown();

        let own = "args = [\"--append-system-prompt\", \"mine\"]\n";
        for (version, extra) in [(version("2.0.0"), ""), (String::new(), ""), (version("2.1.345"), own)] {
            let (_dir, mut engine, _, _, args) = start(version, extra);
            assert!(args.contains("duolo automation ls|run") && !args.contains("prompt-file"), "{args}");
            engine.shutdown();
        }
    }

    /// Codex behind nvm-desktop: it ended before it had a session, so chat mode has nothing to lose.
    #[test]
    fn a_first_start_that_failed_can_go_on_in_chat() {
        let script = "case \"$*\" in *stream-json*) cat > /dev/null;; *) exit 255;; esac";
        let (_dir, mut engine, task, _) = engine_running(script, "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |engine| engine.early_exit(key).is_some()));
        assert!(engine.never_got_going(key));
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// A launcher that says it is a new version and refuses the option: chat mode goes on with the text.
    #[test]
    fn a_chat_that_refuses_the_file_gets_the_text() {
        let script = "[ \"$1\" = --version ] && echo '2.1.345 (Claude Code)' && exit 0\n\
                      echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\n\
                      case \"$*\" in *prompt-file*) echo \"error: unknown option '--append-system-prompt-file'\" >&2; exit 1;; esac\n\
                      cat > /dev/null";
        let (dir, mut engine, task, _) = engine_running(script, "");
        let key = engine.writer_key(task).unwrap();
        engine.plugin_of(key).unwrap().learn_version();
        engine.set_surface(task, Surface::Chat).unwrap();
        engine.start_agent(key).unwrap();
        assert!(
            run(&mut engine, Duration::from_secs(20), |_| starts(dir.path()).len() > 1),
            "{:?}",
            starts(dir.path())
        );
        run(&mut engine, Duration::from_millis(600), |_| false);
        let started = starts(dir.path());
        assert_eq!(started.len(), 2, "{started:?}");
        assert!(started[0].contains("prompt-file") && !started[1].contains("prompt-file"), "{started:?}");
        assert!(started[1].contains("duolo automation"), "{started:?}");
        assert!(engine.is_running(key));
        engine.shutdown();
    }

    /// One that says it worked may have carried out the request: starting over in chat would ask for it again.
    #[test]
    fn one_that_worked_does_not_start_over_in_chat() {
        let report = |state: &str| format!("printf '\\033]7501;state={state}:app=t\\033\\\\'; sleep 0.3");
        let (_dir, mut engine, task, _) =
            engine_running(&format!("{}; {}; exit 3", report("working"), report("done")), "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |engine| engine.early_exit(key).is_some()));
        assert!(!engine.never_got_going(key));
        engine.shutdown();
    }
}
