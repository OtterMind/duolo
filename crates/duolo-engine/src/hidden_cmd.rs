//! On Windows the command that starts an agent may hand its arguments to cmd.exe without showing it (a version
//! manager's or a company's launcher in front of Codex): cmd.exe takes a `|` in Duolo's instructions for a pipe
//! ("'run' is not recognized as an internal or external command") or finds the line too long, and the agent never
//! starts. What Duolo knows by the file goes the safe way at once ([`duolo_core::process::runs_through_cmd`]). For the
//! rest, a start that failed right away with arguments cmd.exe trips over is tried once more the way that suits cmd.exe:
//! without the instructions (Duolo Bot reads them in a file), the request pasted. When that works the program is
//! remembered; when it doesn't, that wasn't it. A program that ever started well with such arguments has no cmd.exe in
//! front of it and is never tried again, nor is an agent the user typed to: they may have ended it themselves.
//!
//! What cmd.exe says is not looked at: it depends on the system's language.
//!
//! An agent that failed is also noted here, in `duolo.log` and for the error reports: its process did start, so no
//! error of Duolo's tells of it. Every start and early end is in `duolo.log`, with how it was started: what a user sends
//! is often all there is to go by.

use std::collections::{HashMap, HashSet};

use duolo_agent::Plugin;
use duolo_core::errors::Fact;
use duolo_core::{log, process, AgentKey, AgentRole, Surface, TaskId};
use duolo_pty::Exit;

use crate::early_exit::EARLY_EXIT;
use crate::engine::{refuses_option, Engine, RESUME_GRACE};
use crate::status::AgentStatus;

/// The most of what an agent said last that goes in the log.
const SAID_CHARS: usize = 1000;

#[derive(Debug)]
struct Watched {
    program: String,
    resumed: bool,
    /// Started again as if through cmd.exe.
    again: bool,
}

#[derive(Debug)]
pub(crate) struct HiddenCmd {
    /// Only Windows has a cmd.exe to hide.
    pub(crate) possible: bool,
    starts: HashMap<AgentKey, Watched>,
    /// Programs that took such arguments.
    fine: HashSet<String>,
    /// Those the user typed to since they started.
    typed: HashSet<AgentKey>,
    /// Those whose end since they started was noted. The status doesn't tell: one that is started again and fails at once
    /// has the same as before.
    ended: HashSet<AgentKey>,
    /// Those whose hooks told of work since they started.
    worked: HashSet<AgentKey>,
    /// [`plugin_facts`] as each was started.
    facts: HashMap<AgentKey, Vec<Fact>>,
    /// Exits to note once all the agent said was read.
    exits: Vec<(AgentKey, Exit)>,
}

impl HiddenCmd {
    pub(crate) fn new() -> Self {
        Self {
            possible: cfg!(windows),
            starts: HashMap::new(),
            fine: HashSet::new(),
            typed: HashSet::new(),
            ended: HashSet::new(),
            worked: HashSet::new(),
            facts: HashMap::new(),
            exits: Vec::new(),
        }
    }
}

/// The user pressed keys, rather than their terminal answering what the program asks it: that starts with an escape too.
pub(crate) fn is_typed(bytes: &[u8]) -> bool {
    match bytes {
        [] => false,
        [0x1b] | [0x1b, b'[' | b'O', b'A'..=b'D'] => true,
        // A key by its number (Kitty; its answer has a `?`), or a paste.
        [0x1b, b'[', b'0'..=b'9', .., b'u'] => true,
        [0x1b, ..] => bytes.starts_with(b"\x1b[200~"),
        _ => true,
    }
}

/// What is known about an agent, for an error record. Reads files of the program's: under the engine's lock only as it
/// is started.
pub(crate) fn plugin_facts(plugin: &Plugin, program: &str) -> Vec<Fact> {
    let mut facts = vec![("agent", plugin.reported_id().to_string())];
    // What another says its version is may be any word.
    facts.extend(plugin.package().and(plugin.version()).map(|version| ("agent_version", version)));
    facts.push(("launch", process::launch_kind(program).to_string()));
    facts.push(("node", process::comes_from(program).to_string()));
    facts
}

/// How a start went so far.
enum Went {
    Unknown,
    Well,
    Failed,
}

impl Engine {
    /// `key` is about to be started as `program args`.
    pub(crate) fn watch_for_cmd(&mut self, key: AgentKey, program: &str, args: &[String], resumed: bool) {
        self.hidden_cmd.exits.retain(|(other, _)| *other != key);
        self.hidden_cmd.typed.remove(&key);
        self.hidden_cmd.ended.remove(&key);
        self.hidden_cmd.worked.remove(&key);
        let again = self.hidden_cmd.starts.remove(&key).is_some_and(|w| w.again && w.program == program);
        let prone = self.hidden_cmd.possible
            && !self.hidden_cmd.fine.contains(program)
            && process::trips_cmd(args)
            && !process::runs_through_cmd(program);
        if again || prone {
            self.hidden_cmd.starts.insert(key, Watched { program: program.into(), resumed, again });
        }
    }

    /// The user typed to `key`: if it ends now, that may be their doing.
    pub(crate) fn typed_to(&mut self, key: AgentKey) {
        self.hidden_cmd.typed.insert(key);
        if self.hidden_cmd.starts.get(&key).is_some_and(|w| !w.again) {
            self.hidden_cmd.starts.remove(&key);
        }
    }

    /// `task` is closed.
    pub(crate) fn forget_starts(&mut self, task: TaskId) {
        let known = &mut self.hidden_cmd;
        known.starts.retain(|key, _| key.task != task);
        known.facts.retain(|key, _| key.task != task);
        for keys in [&mut known.typed, &mut known.ended, &mut known.worked] {
            keys.retain(|key| key.task != task);
        }
        known.exits.retain(|(key, _)| key.task != task);
    }

    pub(crate) fn hook_told_of_work(&mut self, key: AgentKey) {
        self.hidden_cmd.worked.insert(key);
    }

    /// `key` said, since it was started, that it worked: a start that failed never got there.
    pub(crate) fn has_worked(&self, key: AgentKey) -> bool {
        self.hidden_cmd.worked.contains(&key) || self.sessions.get(&key).is_some_and(|session| session.has_worked())
    }

    /// The agents to start again for a cmd.exe that may be hidden in front of them, and whether in a new session.
    pub(crate) fn retry_without_cmd(&mut self) -> Vec<(AgentKey, bool)> {
        if !self.hidden_cmd.starts.is_empty() {
            // What an agent that ended just now told last.
            self.poll_hooks();
        }
        let keys: Vec<AgentKey> = self.hidden_cmd.starts.keys().copied().collect();
        let mut retry = Vec::new();
        for key in keys {
            match self.how_it_went(key) {
                Went::Unknown => {}
                Went::Well => {
                    if let Some(watched) = self.hidden_cmd.starts.remove(&key).filter(|w| !w.again) {
                        if self.is_running(key) {
                            self.hidden_cmd.fine.insert(watched.program);
                        }
                    }
                }
                Went::Failed => {
                    let Some(watched) = self.hidden_cmd.starts.get_mut(&key) else { continue };
                    if watched.again {
                        process::set_through_cmd(&watched.program, false);
                        self.hidden_cmd.starts.remove(&key);
                        continue;
                    }
                    watched.again = true;
                    log::note(&format!(
                        "task {} agent {}: failed to start, trying again as if through cmd.exe",
                        key.task, key.agent
                    ));
                    let (program, resumed) = (watched.program.clone(), watched.resumed);
                    if let AgentStatus::Exited(exit) = self.agent_status(key) {
                        self.tell_failed_exit(key, exit);
                    }
                    process::set_through_cmd(program, true);
                    retry.push((key, !resumed));
                }
            }
        }
        retry
    }

    fn how_it_went(&mut self, key: AgentKey) -> Went {
        if let Some(chat) = self.chats.get_mut(&key) {
            return match chat.status() {
                _ if chat.was_ready() || chat.has_answered() => Went::Well,
                // cmd.exe ends at once: one that took its time, or never answered, has another reason.
                _ if chat.started().elapsed() >= EARLY_EXIT => Went::Well,
                duolo_chat::Status::Exited { success: false, .. } if chat.has_said_all() => {
                    let said = chat.error().unwrap_or_default();
                    match self.tried_options(key).iter().any(|option| refuses_option(&said, option)) {
                        true => Went::Well,
                        false => Went::Failed,
                    }
                }
                duolo_chat::Status::Exited { success: true, .. } => Went::Well,
                _ => Went::Unknown,
            };
        }
        let worked = self.has_worked(key);
        let Some(session) = self.sessions.get_mut(&key) else { return Went::Well };
        match session.poll_exit() {
            // Seen late, it counts as having run until then: rather no second try than doing the work twice.
            Some(_) if worked || session.exited_after().is_none_or(|(_, ran)| ran >= RESUME_GRACE) => Went::Well,
            Some(exit) if !exit.success => {
                // It took the option and refused it: `retry_failed_resumes` starts it without.
                let said = session.with_screen(|screen| screen.contents());
                match self.tried_options(key).iter().any(|option| refuses_option(&said, option)) {
                    true => Went::Well,
                    false => Went::Failed,
                }
            }
            Some(_) => Went::Well,
            None if session.started().elapsed() >= RESUME_GRACE => Went::Well,
            None => Went::Unknown,
        }
    }

    /// `key` exited, as `duolo.log` says. Where it failed, or the user is told that it did ([`Engine::early_exit`]), it
    /// is recorded once what it said last was read ([`Engine::tell_failed_exits`]).
    pub(crate) fn note_exit(&mut self, key: AgentKey, exit: Exit) {
        if !self.hidden_cmd.ended.insert(key) {
            return;
        }
        if let Some((_, ran)) = self.sessions.get(&key).and_then(|session| session.exited_after()) {
            let seconds = ran.as_secs_f32();
            log::note(&format!(
                "task {} agent {}: ended, exit {} after {seconds:.1} s",
                key.task, key.agent, exit.code
            ));
        }
        if !exit.success || self.early_exit(key).is_some() {
            self.hidden_cmd.exits.push((key, exit));
        }
    }

    /// The agent that writes in `task`, for [`Engine::agent_facts`].
    pub fn writer_of(&self, task: TaskId) -> Option<AgentKey> {
        self.writer_key(task).ok()
    }

    /// What is known about `key`'s agent, for an error record: no name or path of the user's.
    pub fn agent_facts(&self, key: AgentKey) -> Vec<Fact> {
        let Some(agent) = self.state().task(key.task).and_then(|t| t.agent(key.agent)) else { return Vec::new() };
        let chat = self.surface_of(key) == Surface::Chat;
        let process = match (self.chats.contains_key(&key), self.sessions.get(&key)) {
            (true, _) => "chat",
            (_, Some(session)) if session.exited_after().is_some() => "ended",
            (_, Some(_)) => "running",
            (_, None) => "none",
        };
        let mut facts = vec![
            ("surface", if chat { "chat" } else { "terminal" }.to_string()),
            ("process", process.to_string()),
            ("launched", agent.launched.to_string()),
            ("session", agent.session.is_some().to_string()),
        ];
        // As it was started: finding it out again may take a while, and everything waits for the engine meanwhile.
        facts.extend(self.hidden_cmd.facts.get(&key).into_iter().flatten().cloned());
        facts
    }

    /// Notes in `duolo.log` how `key` is started: the program, where it was found and how much it is given, not what.
    pub(crate) fn log_start(&mut self, key: AgentKey, program: &str, args: &[String], resumed: bool) {
        if let Ok(facts) = self.plugin_of(key).map(|plugin| plugin_facts(plugin, program)) {
            self.hidden_cmd.facts.insert(key, facts);
        }
        let facts = self.agent_facts(key);
        let of = |name: &str| facts.iter().find(|(n, _)| *n == name).map_or("?", |(_, value)| value);
        let chars: usize = args.iter().map(|arg| arg.chars().count()).sum();
        log::note(&format!(
            "task {} agent {}: starting {} {} in {} ({}), {} from {}, {} arguments of {chars} characters: {}",
            key.task,
            key.agent,
            of("agent"),
            of("agent_version"),
            of("surface"),
            if resumed { "resumed" } else { "new session" },
            of("launch"),
            of("node"),
            args.len(),
            process::resolve(program).display()
        ));
    }

    pub(crate) fn tell_failed_exits(&mut self) {
        for (key, exit) in std::mem::take(&mut self.hidden_cmd.exits) {
            match self.chats.get(&key).is_some_and(|chat| !chat.has_said_all()) {
                true => self.hidden_cmd.exits.push((key, exit)),
                false => self.tell_failed_exit(key, exit),
            }
        }
    }

    /// Only a start that failed, or a chat that broke off: a terminal the user worked in may end with any code.
    fn tell_failed_exit(&mut self, key: AgentKey, exit: Exit) {
        let role = self.state().task(key.task).and_then(|t| t.agent(key.agent)).map(|a| a.role);
        if role.is_none_or(|role| role == AgentRole::Shell) {
            return;
        }
        let (what, said) = if let Some(chat) = self.chats.get_mut(&key) {
            // Said to the user, who can start a new one, or sign in.
            if chat.session_lost() || !chat.logins().is_empty() {
                return;
            }
            (if chat.was_ready() { "agent.exit" } else { "agent.start" }, chat.error().unwrap_or_default())
        } else if let Some(session) = self.sessions.get(&key) {
            if session.exited_after().is_none_or(|(_, ran)| ran >= EARLY_EXIT) {
                return;
            }
            ("agent.start", session.with_screen(|screen| screen.contents()))
        } else {
            return;
        };
        let mut facts = self.agent_facts(key);
        let of = |name: &str| facts.iter().find(|(n, _)| *n == name).map(|(_, value)| value.clone());
        let (Some(id), Some(started)) = (of("agent"), of("launch")) else { return };
        if let Some((_, ran)) = self.sessions.get(&key).and_then(|session| session.exited_after()) {
            facts.push(("ran_ms", ran.as_millis().to_string()));
        }
        facts.push(("said", if said.trim().is_empty() { "nothing" } else { "something" }.to_string()));
        let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let last = lines[lines.len().saturating_sub(10)..].join(" / ");
        let last: String = last.chars().take(SAID_CHARS).collect();
        let (task, agent, code) = (key.task, key.agent, exit.code);
        log::note(&format!("task {task} agent {agent}: {what} {id} failed, exit {code} ({started}): {last}"));
        if !self.chats.contains_key(&key) && self.hidden_cmd.typed.contains(&key) {
            // They may have ended it themselves.
            return;
        }
        // The words stay in the log on this computer: they may hold a path or what the user wrote.
        let cause = format!("exit_{}.{started}", exit.code);
        duolo_core::errors::failure_with(&format!("{what}.{id}"), "internal", Some(&cause), facts);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::*;
    use duolo_core::{Paths, TaskId};

    /// An engine whose Claude is `script`, a file of its own: what is remembered of a program is for the whole process.
    /// As on Windows, a cmd.exe may be hidden in it.
    fn engine(script: &str, extra: &str) -> (tempfile::TempDir, Engine, TaskId, String) {
        let (dir, engine, _) = crate::engine::tests::engine_with_repo();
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
        engine.hidden_cmd.possible = true;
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

    /// Fails as cmd.exe makes it fail, when an argument has a `|`.
    const PIPES: &str = "echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\n\
                         case \"$*\" in *'|'*) echo \"'run' is not recognized\"; exit 255;; esac";

    #[test]
    fn a_start_a_hidden_cmd_broke_is_tried_again_without_what_it_trips_over() {
        let (dir, mut engine, task, program) = engine(&format!("{PIPES}\necho ready; cat"), "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let ready = |engine: &mut Engine| {
            engine.session(key).is_some_and(|s| s.with_screen(|screen| screen.contents()).contains("ready"))
        };
        assert!(run(&mut engine, Duration::from_secs(20), ready), "{:?}", starts(dir.path()));
        let started = starts(dir.path());
        assert_eq!(started.len(), 2, "{started:?}");
        assert!(started[0].contains("ls|run|pause") && started[0].contains("Export orders"), "{started:?}");
        assert!(!started[1].contains("duolo automation") && !started[1].contains("Export orders"), "{started:?}");
        // The request is not lost: it is pasted.
        assert!(engine.has_pending(key) || engine.live.submitting.contains_key(&key));
        assert!(process::runs_through_cmd(&program), "the next start goes that way at once");
        engine.shutdown();
        process::set_through_cmd(&program, false);
    }

    #[test]
    fn an_agent_that_fails_either_way_is_not_blamed_on_cmd() {
        let script = "echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\necho broken; exit 3";
        let (dir, mut engine, task, program) = engine(script, "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let settled = |engine: &mut Engine| {
            starts(dir.path()).len() == 2 && engine.hidden_cmd.starts.is_empty() && !engine.is_running(key)
        };
        assert!(run(&mut engine, Duration::from_secs(20), settled), "{:?}", starts(dir.path()));
        assert!(!run(&mut engine, Duration::from_secs(1), |_| starts(dir.path()).len() > 2), "tried again only once");
        assert!(!process::runs_through_cmd(&program));
        engine.shutdown();
    }

    /// What worked before goes on as it was: no second start, and the instructions still given.
    #[test]
    fn one_that_starts_well_or_that_the_user_ends_is_left_alone() {
        let script = "echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\necho ready; read line; exit 130";
        let (dir, mut engine, task, program) = engine(script, "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let ready = |engine: &mut Engine| {
            engine.session(key).is_some_and(|s| s.with_screen(|screen| screen.contents()).contains("ready"))
        };
        assert!(run(&mut engine, Duration::from_secs(20), ready));
        engine.write(key, b"q\r").unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |engine| !engine.is_running(key)));
        assert!(!run(&mut engine, Duration::from_secs(1), |_| starts(dir.path()).len() > 1), "ended by the user");

        engine.start_agent(key).unwrap();
        // Resumed for good too: an exit before that starts it over.
        let settled =
            |engine: &mut Engine| engine.hidden_cmd.fine.contains(&program) && !engine.resuming.contains(&key);
        assert!(run(&mut engine, Duration::from_secs(20), settled));
        engine.sessions.get_mut(&key).unwrap().write(b"q\r").unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |engine| !engine.is_running(key)));
        engine.start_agent(key).unwrap();
        assert!(engine.hidden_cmd.starts.is_empty(), "known to have no cmd.exe in front");
        assert!(!process::runs_through_cmd(&program));
        let started = starts(dir.path());
        assert!(started.iter().all(|args| args.contains("duolo automation")), "{started:?}");
        engine.shutdown();
    }

    /// A Claude that reads its instructions from a file is given the path alone, so there is nothing to trip over; an
    /// older one, or one the user gave instructions of their own, still gets the text.
    #[test]
    fn instructions_go_in_a_file_where_the_version_reads_one() {
        let version = |v: &str| format!("[ \"$1\" = --version ] && echo '{v} (Claude Code)' && exit 0\n");
        let start = |version_line: String, extra: &str| {
            let script = format!("{version_line}echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\ncat");
            let (dir, mut engine, task, _) = engine(&script, extra);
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
        let (_dir, mut engine, task, _) = engine(script, "");
        engine.hidden_cmd.possible = false;
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |engine| engine.early_exit(key).is_some()));
        assert!(engine.never_got_going(key));
        engine.set_surface(task, Surface::Chat).unwrap();
        assert_eq!(engine.surface_of(key), Surface::Chat);
        engine.shutdown();
    }

    /// `run` for long enough that a second start would have come.
    fn starts_once(script: &str, during: impl Fn(&mut Engine, TaskId, AgentKey)) {
        let (dir, mut engine, task, _) =
            engine(&format!("echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\n{script}"), "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |_| !starts(dir.path()).is_empty()));
        during(&mut engine, task, key);
        assert!(run(&mut engine, Duration::from_secs(20), |engine| !engine.is_running(key)));
        run(&mut engine, Duration::from_millis(600), |_| false);
        assert_eq!(starts(dir.path()).len(), 1, "{:?}", starts(dir.path()));
        engine.shutdown();
    }

    #[test]
    fn one_the_user_interrupts_is_not_started_again() {
        starts_once("stty raw -echo; dd bs=1 count=1 2> /dev/null; exit 130", |engine, task, _| {
            std::thread::sleep(Duration::from_millis(500));
            engine.interrupt(task).unwrap();
        });
    }

    /// The request may have been carried out: asking again is the user's to decide, also by going to chat.
    #[test]
    fn one_that_worked_is_not_started_again() {
        let work =
            "printf '\\033]7501;state=working:app=t\\033\\\\'; sleep 0.3; printf '\\033]7501;state=done:app=t\\033\\\\'; sleep 0.3; exit 3";
        starts_once(work, |engine, _, key| {
            assert!(run(engine, Duration::from_secs(20), |engine| !engine.is_running(key)));
            assert!(engine.has_worked(key) && !engine.never_got_going(key));
        });
    }

    #[test]
    fn keys_are_typed_and_a_terminals_answers_are_not() {
        for keys in ["q", "\r", "\x03", "\x1b", "\x1b[A", "\x1bOB", "\x1b[27u", "\x1b[200~text\x1b[201~"] {
            assert!(is_typed(keys.as_bytes()), "{keys:?}");
        }
        for answer in ["", "\x1b[1;1R", "\x1b[?62;4c", "\x1b[?1u", "\x1b[I", "\x1b]11;rgb:0/0/0\x07", "\x1b[<0;5;5M"] {
            assert!(!is_typed(answer.as_bytes()), "{answer:?}");
        }
    }

    /// It speaks its protocol, so nothing in front of it broke its arguments: a refused sign-in, say.
    #[test]
    fn a_chat_that_answered_is_not_started_again() {
        let script = "echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\necho '{\"type\":\"x\"}'; sleep 0.3; exit 1";
        let (dir, mut engine, task, _) = engine(script, "");
        let key = engine.writer_key(task).unwrap();
        engine.set_surface(task, Surface::Chat).unwrap();
        engine.start_agent(key).unwrap();
        assert!(run(&mut engine, Duration::from_secs(20), |engine| !engine.is_running(key)));
        run(&mut engine, Duration::from_millis(600), |_| false);
        assert_eq!(starts(dir.path()).len(), 1, "{:?}", starts(dir.path()));
        engine.shutdown();
    }

    #[test]
    fn one_that_ran_for_a_while_is_not_started_again_however_late_that_is_seen() {
        starts_once("sleep 1; exit 3", |_, _, _| std::thread::sleep(RESUME_GRACE + Duration::from_millis(500)));
    }

    /// A launcher that says it is a new version and refuses the option: chat mode goes on with the text.
    #[test]
    fn a_chat_that_refuses_the_file_gets_the_text() {
        let script = "[ \"$1\" = --version ] && echo '2.1.345 (Claude Code)' && exit 0\n\
                      echo \"$*--end--\" >> \"$(dirname \"$0\")/starts\"\n\
                      case \"$*\" in *prompt-file*) echo \"error: unknown option '--append-system-prompt-file'\" >&2; exit 1;; esac\n\
                      cat > /dev/null";
        let (dir, mut engine, task, _) = engine(script, "");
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

    /// Long after the start, where its program is may have been forgotten.
    #[test]
    fn telling_what_an_agent_is_looks_for_nothing() {
        let (_dir, mut engine, task, program) = engine("cat", "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let known = engine.agent_facts(key);
        assert!(
            known.iter().any(|(name, id)| *name == "agent" && id != "custom")
                && known.contains(&("launch", "program".to_string()))
        );
        process::forget(&program);
        let engine = std::sync::Mutex::new(engine);
        let before = crate::held::slow_calls();
        assert_eq!(crate::held::lock(&engine).agent_facts(key), known);
        assert_eq!(crate::held::slow_calls(), before);
        engine.into_inner().unwrap().shutdown();
    }

    /// In chat mode too, where a first start that fails has no terminal to show it.
    #[test]
    fn a_chat_a_hidden_cmd_broke_is_tried_again() {
        let (dir, mut engine, task, program) = engine(&format!("{PIPES}\ncat > /dev/null"), "");
        let key = engine.writer_key(task).unwrap();
        engine.set_surface(task, duolo_core::Surface::Chat).unwrap();
        engine.start_agent(key).unwrap();
        let again = |engine: &mut Engine| starts(dir.path()).len() == 2 && engine.is_running(key);
        assert!(run(&mut engine, Duration::from_secs(20), again), "{:?}", starts(dir.path()));
        assert!(!starts(dir.path())[1].contains("duolo automation"));
        engine.shutdown();
        process::set_through_cmd(&program, false);
    }
}
