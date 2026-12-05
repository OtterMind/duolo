//! Restarting Duolo without losing the agents' place (an update, docs/design/background-service.md): before the
//! restart the agents running in this process are marked, and after it they resume their sessions. One that was in
//! the middle of a turn gets a note to carry on, since the restart cut that turn short.

use anyhow::Result;
use duolo_core::{AgentKey, AgentRole};

use crate::{AgentStatus, Engine};

/// Told to an agent that was working when Duolo restarted. Agents are told things in English, like the hand-over
/// notes in `switch.rs`.
const CONTINUE_NOTE: &str = "Duolo restarted while you were working, which cut your last step short. \
Check how far you got (a file may be half-written or a command may not have finished), then continue the task.";

/// Changes made by a single installer attempt, so an extraction failure can undo just those marks.
#[derive(Clone, Debug, Default)]
pub struct RestartMarks {
    agents: Vec<RestartMark>,
}

#[derive(Clone, Debug)]
struct RestartMark {
    key: AgentKey,
    was_marked: bool,
    added_note: bool,
}

impl RestartMarks {
    fn undo(self, state: &mut duolo_core::State) {
        for mark in self.agents {
            if let Some(agent) = state.task_mut(mark.key.task).and_then(|t| t.agent_mut(mark.key.agent)) {
                agent.resume_on_start = mark.was_marked;
                if mark.added_note && agent.resume_note.as_deref() == Some(CONTINUE_NOTE) {
                    agent.resume_note = None;
                }
            }
        }
    }

    pub fn cancel(self, engine: &mut Engine) -> Result<()> {
        if self.agents.is_empty() {
            return Ok(());
        }
        engine.update(|state| {
            self.undo(state);
            Ok(())
        })
    }
}

impl Engine {
    /// Marks the agents running in this process to be resumed when Duolo starts again; returns how many.
    /// Call it right before restarting, once nothing can fail any more: the marks are kept until that next start.
    pub fn prepare_restart(&mut self) -> Result<usize> {
        Ok(self.stage_restart(RestartMarks::default())?.agents.len())
    }

    /// Persist resume intent before handing control to an installer that can exit the process.
    pub fn stage_restart(&mut self, previous: RestartMarks) -> Result<RestartMarks> {
        let running: Vec<AgentKey> = self.sessions.keys().chain(self.chats.keys()).copied().collect();
        let mut marked = Vec::new();
        for key in running {
            if !self.is_running(key) {
                continue;
            }
            // An extra shell comes back empty anyway: nothing to resume.
            let role = self.state.task(key.task).and_then(|t| t.agent(key.agent)).map(|a| a.role);
            if role.is_none_or(|role| role == AgentRole::Shell) {
                continue;
            }
            marked.push((key, matches!(self.agent_status(key), AgentStatus::Running)));
        }
        if marked.is_empty() && previous.agents.is_empty() {
            return Ok(RestartMarks::default());
        }
        self.update(|state| {
            previous.undo(state);
            let mut changes = RestartMarks::default();
            for (key, working) in marked {
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    let add_note = working && agent.resume_note.is_none();
                    changes.agents.push(RestartMark { key, was_marked: agent.resume_on_start, added_note: add_note });
                    agent.resume_on_start = true;
                    if add_note {
                        agent.resume_note = Some(CONTINUE_NOTE.into());
                    }
                }
            }
            Ok(changes)
        })
    }

    /// When Duolo starts: resumes the agents [`Engine::prepare_restart`] marked, once. Returns the ones started.
    pub fn resume_after_restart(&mut self) -> Vec<AgentKey> {
        let marked: Vec<AgentKey> = self
            .state
            .tasks
            .iter()
            .flat_map(|task| task.agents.iter().filter(|a| a.resume_on_start).map(|a| task.key(a.id)))
            .collect();
        if marked.is_empty() {
            return Vec::new();
        }
        // Cleared first: an agent that crashes Duolo on start must not be started again on every start.
        let cleared = self.update(|state| {
            for agent in state.tasks.iter_mut().flat_map(|t| t.agents.iter_mut()) {
                agent.resume_on_start = false;
            }
            Ok(())
        });
        if let Err(err) = cleared {
            eprintln!("resume after restart: {err:#}");
            return Vec::new();
        }
        marked
            .into_iter()
            .filter(|&key| match self.start_agent(key) {
                Ok(()) => true,
                Err(err) => {
                    eprintln!("resume after restart: task {} agent {}: {err:#}", key.task, key.agent);
                    false
                }
            })
            .collect()
    }
}
