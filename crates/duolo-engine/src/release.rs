//! Which release of an agent runs in a task. How an agent is started depends on its version, and a version manager or
//! a launcher of the user's own runs the one a project asks for: so it is asked in the task's folder, with the
//! variables it is started with, before anything is decided ([`Ask`]). What it said stays with the task
//! ([`Engine::plugin_in`]) until it is asked again, before the next start. A start Duolo makes by itself under the lock
//! goes by what is known then: `ops::deliver_messages` asks ahead of those ([`Engine::not_asked`]).
//!
//! Asking takes a moment, never under the engine's lock: `ops` lets it go in between; whoever has the engine to itself
//! uses [`Engine::learn_release`].

use std::path::PathBuf;

use duolo_agent::Plugin;
use duolo_core::process::{self, OneShot};
use duolo_core::{AgentKey, AgentKind, TaskId};

use crate::Engine;

/// Everything to ask an agent with, away from the engine.
pub(crate) struct Ask {
    task: TaskId,
    plugin: Plugin,
    run: OneShot,
    folder: PathBuf,
}

impl Ask {
    /// Finds the program, a copy that runs, and asks it. None when the same release runs everywhere, which its plugin
    /// then knows, or when nothing depends on it; else what it says here, which may be nothing.
    pub(crate) fn answer(&self) -> Option<Option<String>> {
        let by_folder = || self.plugin.goes_by_version() && process::picks_by_folder(self.plugin.command());
        // Asked here, what it says elsewhere doesn't matter, only that this copy runs.
        if !(by_folder() && process::seen_to_run(self.plugin.command())) {
            self.plugin.learn_version();
        }
        process::find_before_start(self.plugin.command());
        self.plugin.chat().iter().for_each(|chat| process::find_before_start(&chat.program));
        by_folder().then(|| process::version_in_folder(&self.run, &self.plugin.version_args(), &self.folder))
    }
}

impl Engine {
    /// `kind` as it runs in `task`: its version is the one of the release there.
    pub fn plugin_in(&self, task: TaskId, kind: &AgentKind) -> anyhow::Result<&Plugin> {
        match self.releases.get(&(task, kind.clone())) {
            Some(Some(plugin)) => Ok(plugin),
            _ => Ok(self.agents.get(kind)?),
        }
    }

    /// None for one that can't be started: nothing of a plugin turned off runs.
    pub(crate) fn release_ask(&self, task: TaskId, kind: &AgentKind) -> Option<Ask> {
        let plugin = self.available_agent(kind).ok()?.clone();
        let account = self.chosen_account(kind);
        let run = OneShot { env: plugin.start_env(), ..vec![plugin.command().to_string()].into() };
        let run = plugin.run_as(&account, &self.user_env(kind)).command(run);
        let folder = self.state.task(task)?.folder().to_path_buf();
        Some(Ask { task, plugin, run: self.agents.clean(run), folder })
    }

    pub(crate) fn learned(&mut self, ask: Ask, answer: Option<Option<String>>) {
        // Closed meanwhile: nothing starts there any more.
        if self.state.task(ask.task).is_some() {
            let kind = ask.plugin.kind();
            self.releases.insert((ask.task, kind), answer.map(|version| ask.plugin.at_release(version)));
        }
    }

    /// Its start failed: before the next try it is asked again.
    pub(crate) fn ask_again(&mut self, key: AgentKey) {
        if let Ok(kind) = self.plugin_of(key).map(Plugin::kind) {
            self.releases.remove(&(key.task, kind));
        }
    }

    /// The agents Duolo may start again by itself, under the lock, that nobody asked which release runs there: those
    /// an earlier Duolo left running (started again when their usage runs out), and those whose start is about to be
    /// tried again.
    pub(crate) fn not_asked(&self) -> Vec<AgentKey> {
        let not_asked = |key: &AgentKey| {
            let agent = self.state.task(key.task).and_then(|t| t.agent(key.agent)).filter(|a| !a.kind.is_shell());
            agent.is_some_and(|a| {
                !self.releases.contains_key(&(key.task, a.kind.clone())) && self.available_agent(&a.kind).is_ok()
            })
        };
        let running = self.sessions.keys().chain(self.chats.keys()).copied();
        running.chain(self.accounts.limits.retried()).filter(not_asked).collect()
    }

    /// Whether `ops::deliver_messages` has something to do.
    pub fn has_deliveries(&self) -> bool {
        let answered = self.state.tasks.iter().any(|task| !task.answers.is_empty());
        answered || !self.messaged().is_empty() || !self.not_asked().is_empty()
    }

    /// Asks which release of `kind` runs in `task`, before it is started there. Runs it: only where nothing else waits
    /// for the engine (`ops::start_agent` elsewhere).
    pub fn learn_release(&mut self, task: TaskId, kind: &AgentKind) {
        if let Ok(reader) = self.account_reader(kind) {
            reader.share_named_files();
        }
        if let Some(ask) = self.release_ask(task, kind) {
            let answer = ask.answer();
            self.learned(ask, answer);
        }
    }
}
