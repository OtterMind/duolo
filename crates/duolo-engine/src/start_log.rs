//! An agent that failed is noted here, in `duolo.log` and for the error reports: its process did start, so no error of
//! Duolo's tells of it. Every start and early end is in `duolo.log`, with how it was started: what a user sends is often
//! all there is to go by.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use duolo_agent::Plugin;
use duolo_core::errors::Fact;
use duolo_core::{log, process, AgentKey, AgentRole, Surface, TaskId};
use duolo_pty::Exit;

use crate::early_exit::EARLY_EXIT;
use crate::engine::Engine;
use crate::status::AgentStatus;

/// The most of what an agent said last that goes in the log.
const SAID_CHARS: usize = 2000;
/// Lines of it, and characters of each: Node says what was thrown above ten lines of stack, and below a line of the
/// source, which may be all of a minified file.
const SAID_LINES: usize = 20;
const LINE_CHARS: usize = 300;

#[derive(Debug, Default)]
pub(crate) struct StartLog {
    /// Those the user typed to since they started.
    typed: HashSet<AgentKey>,
    /// Those whose end since they started was noted. The status doesn't tell: one that is started again and fails at once
    /// has the same as before.
    ended: HashSet<AgentKey>,
    /// [`plugin_facts`] as each was started.
    facts: HashMap<AgentKey, Vec<Fact>>,
    /// Exits to note once all the agent said was read.
    exits: Vec<(AgentKey, Exit, Option<Duration>)>,
    /// When each was started.
    started: HashMap<AgentKey, Instant>,
}

/// The end of what a program said, on one line, for `duolo.log` alone.
pub(crate) fn last_lines(said: &str) -> String {
    let short = |line: &str| line.trim().chars().take(LINE_CHARS).collect::<String>();
    let lines: Vec<String> = duolo_core::text::strip_ansi(said).lines().map(short).filter(|l| !l.is_empty()).collect();
    let last = lines[lines.len().saturating_sub(SAID_LINES)..].join(" / ");
    last.chars().skip(last.chars().count().saturating_sub(SAID_CHARS)).collect()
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

impl Engine {
    /// The user typed to `key`: if it ends now, that may be their doing.
    pub(crate) fn typed_to(&mut self, key: AgentKey) {
        self.start_log.typed.insert(key);
    }

    /// `task` is closed.
    pub(crate) fn forget_starts(&mut self, task: TaskId) {
        let known = &mut self.start_log;
        known.facts.retain(|key, _| key.task != task);
        known.typed.retain(|key| key.task != task);
        known.ended.retain(|key| key.task != task);
        known.exits.retain(|(key, ..)| key.task != task);
        known.started.retain(|key, _| key.task != task);
    }

    /// `key` exited, as `duolo.log` says. Where it failed, or the user is told that it did ([`Engine::early_exit`]), it
    /// is recorded once what it said last was read ([`Engine::tell_failed_exits`]).
    pub(crate) fn note_exit(&mut self, key: AgentKey, exit: Exit) {
        if !self.start_log.ended.insert(key) {
            return;
        }
        let ran = match self.sessions.get(&key) {
            Some(session) => session.exited_after().map(|(_, ran)| ran),
            None => self.start_log.started.get(&key).map(Instant::elapsed),
        };
        if let Some(ran) = ran {
            let seconds = ran.as_secs_f32();
            log::note(&format!(
                "task {} agent {}: ended, exit {} after {seconds:.1} s",
                key.task, key.agent, exit.code
            ));
        }
        if !exit.success || self.early_exit(key).is_some() {
            self.start_log.exits.push((key, exit, ran));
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
        if let Some(started) = self.start_log.facts.get(&key) {
            facts.extend(started.iter().cloned());
        } else if let Ok(plugin) = self.plugin_of(key) {
            // A terminal taken over from another process has no launch record here.
            facts.push(("agent", plugin.reported_id().to_string()));
        }
        facts
    }

    /// Notes in `duolo.log` how `key` is started: the program, where it was found and how much it is given, not what.
    pub(crate) fn log_start(&mut self, key: AgentKey, program: &str, args: &[String], resumed: bool) {
        self.start_log.exits.retain(|(other, ..)| *other != key);
        self.start_log.started.insert(key, Instant::now());
        self.start_log.typed.remove(&key);
        self.start_log.ended.remove(&key);
        if let Ok(mut facts) = self.plugin_of(key).map(|plugin| plugin_facts(plugin, program)) {
            facts.push(("resumed", resumed.to_string()));
            self.start_log.facts.insert(key, facts);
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
        for (key, exit, ran) in std::mem::take(&mut self.start_log.exits) {
            match self.chats.get(&key).is_some_and(|chat| !chat.has_said_all()) {
                true => self.start_log.exits.push((key, exit, ran)),
                false => self.tell_failed_exit(key, exit, ran),
            }
        }
    }

    /// Preserve a pending exit before the next launch replaces the terminal and its launch facts: also one that no poll
    /// has seen yet.
    pub(crate) fn finish_previous_exit(&mut self, key: AgentKey) {
        if let AgentStatus::Exited(exit) = self.agent_status(key) {
            self.note_exit(key, exit);
        }
        if let Some(i) = self.start_log.exits.iter().position(|(other, ..)| *other == key) {
            let (_, exit, ran) = self.start_log.exits.swap_remove(i);
            self.tell_failed_exit(key, exit, ran);
        }
    }

    /// A terminal the user worked in may end with any code. Count unexpected exits without alerting or reading it.
    fn tell_failed_exit(&mut self, key: AgentKey, exit: Exit, ran: Option<Duration>) {
        let role = self.state().task(key.task).and_then(|t| t.agent(key.agent)).map(|a| a.role);
        if role.is_none_or(|role| role == AgentRole::Shell) {
            return;
        }
        let (what, error, said) = if let Some(chat) = self.chats.get_mut(&key) {
            // Said to the user, who can start a new one, or sign in.
            if chat.session_lost() || !chat.logins().is_empty() {
                return;
            }
            let (error, stderr) = (chat.error().unwrap_or_default(), chat.stderr());
            // The error may be the end of stderr.
            let said = if stderr.ends_with(&error) { stderr } else { format!("{stderr}\n{error}") };
            (if chat.was_ready() { "agent.exit" } else { "agent.start" }, error, said)
        } else if let Some(session) = self.sessions.get(&key) {
            let Some((_, elapsed)) = session.exited_after() else { return };
            let typed = self.start_log.typed.contains(&key);
            if typed || elapsed >= EARLY_EXIT {
                if !exit.success && !matches!(exit.code, 129 | 130 | 143 | 0xc000013a) {
                    let mut facts = self.agent_facts(key);
                    let Some((_, id)) = facts.iter().find(|(name, _)| *name == "agent") else { return };
                    let name = format!("agent.exit.{id}");
                    facts.push(("stage", "running".into()));
                    facts.push(("typed", typed.to_string()));
                    facts.push(("ran_ms", elapsed.as_millis().to_string()));
                    let cause = format!("exit_{}", exit.code);
                    duolo_core::errors::failure_with(&name, "agentExited", Some(&cause), facts);
                }
                return;
            }
            ("agent.start", String::new(), session.with_screen(|screen| screen.contents()))
        } else {
            return;
        };
        let mut facts = self.agent_facts(key);
        let of = |name: &str| facts.iter().find(|(n, _)| *n == name).map(|(_, value)| value.clone());
        let Some(id) = of("agent") else { return };
        let started = of("launch").unwrap_or_else(|| "unknown".into());
        let stage = match (what, of("resumed").as_deref()) {
            ("agent.exit", _) => "running",
            (_, Some("true")) => "resume",
            _ => "start",
        };
        facts.push(("stage", stage.into()));
        facts.extend(ran.map(|ran| ("ran_ms", ran.as_millis().to_string())));
        facts.push(("said", if said.trim().is_empty() { "nothing" } else { "something" }.to_string()));
        // The error first: stderr may also hold a warning from long before.
        let told = duolo_core::errors::said_facts(&error);
        let more = duolo_core::errors::said_facts(&said);
        facts.extend(more.into_iter().filter(|(name, _)| told.iter().all(|(known, _)| known != name)));
        facts.extend(told);
        let last = last_lines(&said);
        let (task, agent, code) = (key.task, key.agent, exit.code);
        log::note(&format!("task {task} agent {agent}: {what} {id} failed, exit {code} ({started}): {last}"));
        // The words stay in the log on this computer: they may hold a path or what the user wrote.
        let cause = format!("exit_{}.{started}", exit.code);
        // Nothing of Duolo's to fix: counted, with no alert.
        let plugin = self.plugin_of(key).ok();
        let reason = plugin.and_then(|plugin| plugin.exit_reason(&said));
        // One the user set up by hand: Duolo has no adapter for it that could be wrong, and made no command for it.
        let by_hand = id == "custom" && plugin.is_some_and(|plugin| !plugin.in_acp_registry());
        let (code, cause) = match reason {
            Some(reason) => ("agentCantStart", format!("{cause}.{reason}")),
            None if by_hand => ("agentCantStart", cause),
            None => ("internal", cause),
        };
        duolo_core::errors::failure_with(&format!("{what}.{id}"), code, Some(&cause), facts);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::early_exit::script_tests::engine_running;

    #[test]
    fn a_long_line_of_source_does_not_hide_what_was_thrown() {
        let stack = "    at f (/x.js:1:2)\n".repeat(10);
        let said =
            format!("/x/all.js:12\n{}\n\nSyntaxError: Unexpected token\n{stack}\nNode.js v18.19.1\n", "x".repeat(9000));
        let last = last_lines(&said);
        assert!(last.contains("SyntaxError: Unexpected token") && last.ends_with("Node.js v18.19.1"), "{last}");
        assert!(last.chars().count() <= SAID_CHARS);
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

    /// Long after the start, where its program is may have been forgotten.
    #[test]
    fn telling_what_an_agent_is_looks_for_nothing() {
        let (_dir, mut engine, task, program) = engine_running("cat", "");
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let known = engine.agent_facts(key);
        assert!(
            known.iter().any(|(name, id)| *name == "agent" && id != "custom")
                && known.contains(&("launch", "program".to_string()))
        );
        engine.start_log.facts.remove(&key);
        process::forget(&program);
        let engine = std::sync::Mutex::new(engine);
        let before = crate::held::slow_calls();
        let attached = crate::held::lock(&engine).agent_facts(key);
        assert!(attached.contains(known.iter().find(|(name, _)| *name == "agent").unwrap()));
        assert_eq!(crate::held::slow_calls(), before);
        engine.into_inner().unwrap().shutdown();
    }
}
