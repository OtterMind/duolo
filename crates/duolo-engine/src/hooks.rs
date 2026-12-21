//! Points where something outside the engine (the plugin host in the desktop app) may change what the user
//! asked for before the engine acts on it: the request of a new task, and a message to an agent.
//!
//! The engine never knows about plugins. The desktop app sets [`PromptHooks`] with
//! [`Engine::set_prompt_hooks`](crate::Engine::set_prompt_hooks); `ops` calls them **without the engine lock**,
//! since they may wait on plugins for up to a couple of seconds, and uses what comes back. Implementations
//! must return the input unchanged when anything goes wrong.

use duolo_core::{AgentKey, PromptTransform, TaskId};

/// What a new task is about to be created with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDraft {
    pub project: String,
    pub prompt: String,
    pub title: Option<String>,
    pub branch: Option<String>,
}

pub trait PromptHooks: Send + Sync {
    /// May change the request, title and branch. The project stays.
    fn task_create(&self, draft: TaskDraft) -> TaskDraft;
    /// May change the text sent to an agent.
    fn agent_prompt(&self, task: TaskId, agent: u32, text: &str) -> Option<PromptTransform>;
}

/// What the prompt hooks make of `text` for `key`, ignoring empty or ineffective rewrites. It may call plugins: run
/// it without the engine's lock.
pub fn transform(hooks: Option<&dyn PromptHooks>, key: AgentKey, text: &str) -> Option<PromptTransform> {
    if text.trim().is_empty() {
        return None;
    }
    hooks?.agent_prompt(key.task, key.agent, text).filter(|t| !t.sent.trim().is_empty() && t.sent != text)
}
