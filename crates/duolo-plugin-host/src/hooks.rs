//! Transform hooks (docs/plugin-p0.md, "Two transform hooks"): plugins that declare a hook get its payload in
//! turn, each may change it and pass it on. Each plugin has [`HOOK_TIMEOUT_MS`] and the whole chain
//! [`HOOK_CHAIN_TIMEOUT_MS`]. A plugin that fails, is too slow or answers with something unusable is skipped:
//! the payload goes on as it was before that plugin, so a broken plugin never stops a task from being created
//! or a message from being sent.
//!
//! P0 has no blocking hooks: the only decision is `continue`.

use std::time::{Duration, Instant};

use duolo_plugin_api::protocol::{
    hook, AgentPromptBefore, HookDecision, TaskCreateBefore, HOOK_CHAIN_TIMEOUT_MS, HOOK_TIMEOUT_MS,
};
use serde_json::Value;

/// Budgets of one chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub per_plugin: Duration,
    pub total: Duration,
}

impl Default for Budget {
    fn default() -> Self {
        Self { per_plugin: Duration::from_millis(HOOK_TIMEOUT_MS), total: Duration::from_millis(HOOK_CHAIN_TIMEOUT_MS) }
    }
}

/// What came out of a chain.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub payload: Value,
    /// Plugins that changed the payload, in order.
    pub changed_by: Vec<String>,
}

/// One step of a chain went wrong; the plugin is skipped and this is written to its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skip {
    /// The chain's time was used up before this plugin's turn.
    NoTime,
    TimedOut,
    Failed(String),
    /// The answer was not `{ decision: "continue", payload }` with a payload of the hook's shape, or it changed
    /// what may not change (the project of a new task, the task an agent message is for).
    Invalid(String),
}

impl Skip {
    pub fn describe(&self) -> String {
        match self {
            Self::NoTime => "skipped: the hook chain ran out of time".into(),
            Self::TimedOut => "did not answer the hook in time; skipped".into(),
            Self::Failed(detail) => format!("hook failed: {detail}; skipped"),
            Self::Invalid(detail) => format!("hook answer ignored: {detail}"),
        }
    }
}

/// How a plugin's answer arrived: its result, or that it took too long.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Answer(Value),
    TimedOut,
    Failed(String),
}

/// Runs `payload` through `plugins` in order. `call(plugin, params, timeout)` sends `hook/run` and must return
/// within `timeout`; `skipped(plugin, why)` is told about every plugin that was skipped.
pub fn chain(
    hook_name: &str,
    plugins: &[String],
    payload: Value,
    budget: Budget,
    mut call: impl FnMut(&str, Value, Duration) -> Reply,
    mut skipped: impl FnMut(&str, Skip),
) -> Outcome {
    let started = Instant::now();
    let mut outcome = Outcome { payload, changed_by: Vec::new() };
    for plugin in plugins {
        let left = budget.total.saturating_sub(started.elapsed());
        if left.is_zero() {
            skipped(plugin, Skip::NoTime);
            continue;
        }
        let params = serde_json::json!({ "hook": hook_name, "payload": outcome.payload });
        let answer = match call(plugin, params, budget.per_plugin.min(left)) {
            Reply::Answer(value) => value,
            Reply::TimedOut => {
                skipped(plugin, Skip::TimedOut);
                continue;
            }
            Reply::Failed(detail) => {
                skipped(plugin, Skip::Failed(detail));
                continue;
            }
        };
        match accept(hook_name, &outcome.payload, answer) {
            Ok(next) => {
                if next != outcome.payload {
                    outcome.changed_by.push(plugin.clone());
                    outcome.payload = next;
                }
            }
            Err(detail) => skipped(plugin, Skip::Invalid(detail)),
        }
    }
    outcome
}

/// Checks a plugin's answer against the payload it was given; the new payload when it may be used.
pub fn accept(hook_name: &str, before: &Value, answer: Value) -> Result<Value, String> {
    let HookDecision::Continue { payload } =
        serde_json::from_value(answer).map_err(|e| format!("not a decision: {e}"))?;
    match hook_name {
        hook::TASK_CREATE_BEFORE => {
            let old: TaskCreateBefore = serde_json::from_value(before.clone()).map_err(|e| e.to_string())?;
            let new: TaskCreateBefore = serde_json::from_value(payload).map_err(|e| format!("bad payload: {e}"))?;
            if new.project != old.project {
                return Err("the project of a new task cannot change".into());
            }
            if new.prompt.trim().is_empty() && !old.prompt.trim().is_empty() {
                return Err("the request cannot become empty".into());
            }
            Ok(serde_json::to_value(new).unwrap_or_default())
        }
        hook::AGENT_PROMPT_BEFORE => {
            let old: AgentPromptBefore = serde_json::from_value(before.clone()).map_err(|e| e.to_string())?;
            let new: AgentPromptBefore = serde_json::from_value(payload).map_err(|e| format!("bad payload: {e}"))?;
            if (new.task, new.agent) != (old.task, old.agent) {
                return Err("the task and agent of a message cannot change".into());
            }
            if new.text.trim().is_empty() {
                return Err("the message cannot become empty".into());
            }
            Ok(serde_json::to_value(new).unwrap_or_default())
        }
        other => Err(format!("unknown hook {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use duolo_plugin_api::TaskId;
    use serde_json::json;

    fn create(prompt: &str) -> Value {
        json!({ "project": "web", "prompt": prompt })
    }

    fn continue_with(payload: Value) -> Reply {
        Reply::Answer(json!({ "decision": "continue", "payload": payload }))
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn plugins_change_the_payload_in_turn() {
        let mut seen = Vec::new();
        let outcome = chain(
            hook::TASK_CREATE_BEFORE,
            &names(&["a.one", "a.two", "a.same"]),
            create("Fix login"),
            Budget::default(),
            |plugin, params, _| {
                seen.push(params["payload"]["prompt"].as_str().unwrap().to_string());
                let prompt = params["payload"]["prompt"].as_str().unwrap();
                match plugin {
                    "a.one" => continue_with(create(&format!("{prompt}\n\nFollow CONTRIBUTING.md"))),
                    "a.two" => continue_with(json!({ "project": "web", "prompt": prompt, "branch": "fix/login" })),
                    _ => continue_with(params["payload"].clone()),
                }
            },
            |plugin, why| panic!("{plugin} skipped: {why:?}"),
        );
        assert_eq!(seen[1], "Fix login\n\nFollow CONTRIBUTING.md", "the second plugin sees the first one's change");
        assert_eq!(outcome.payload["branch"], "fix/login");
        assert_eq!(outcome.changed_by, names(&["a.one", "a.two"]), "an unchanged answer is not a change");
    }

    #[test]
    fn failures_and_bad_answers_leave_the_payload_as_it_was() {
        let mut skips = Vec::new();
        let outcome = chain(
            hook::TASK_CREATE_BEFORE,
            &names(&["a.slow", "a.broken", "a.project", "a.empty", "a.junk", "a.good"]),
            create("Fix login"),
            Budget::default(),
            |plugin, _, _| match plugin {
                "a.slow" => Reply::TimedOut,
                "a.broken" => Reply::Failed("the program is not running".into()),
                "a.project" => continue_with(json!({ "project": "other", "prompt": "x" })),
                "a.empty" => continue_with(create("  ")),
                "a.junk" => Reply::Answer(json!({ "decision": "block" })),
                _ => continue_with(create("Fix login, carefully")),
            },
            |plugin, why| skips.push((plugin.to_string(), why)),
        );
        assert_eq!(outcome.payload, create("Fix login, carefully"));
        assert_eq!(outcome.changed_by, names(&["a.good"]));
        let skipped: Vec<&str> = skips.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(skipped, ["a.slow", "a.broken", "a.project", "a.empty", "a.junk"]);
        assert_eq!(skips[0].1, Skip::TimedOut);
    }

    #[test]
    fn the_chain_has_a_total_budget() {
        let budget = Budget { per_plugin: Duration::from_millis(80), total: Duration::from_millis(100) };
        let mut timeouts = Vec::new();
        let mut skips = Vec::new();
        let outcome = chain(
            hook::AGENT_PROMPT_BEFORE,
            &names(&["a.one", "a.two", "a.three"]),
            json!({ "task": 1, "agent": 0, "text": "hi" }),
            budget,
            |_, _, timeout| {
                timeouts.push(timeout);
                std::thread::sleep(timeout);
                Reply::TimedOut
            },
            |plugin, why| skips.push((plugin.to_string(), why)),
        );
        assert_eq!(outcome.payload["text"], "hi");
        assert_eq!(timeouts[0], Duration::from_millis(80));
        assert!(timeouts.len() == 2 && timeouts[1] <= Duration::from_millis(20), "{timeouts:?}");
        assert_eq!(skips.last().unwrap(), &("a.three".to_string(), Skip::NoTime));
    }

    #[test]
    fn agent_messages_keep_their_task() {
        let before = serde_json::to_value(AgentPromptBefore { task: TaskId(3), agent: 0, text: "hi".into() }).unwrap();
        let moved = json!({ "decision": "continue", "payload": { "task": 4, "agent": 0, "text": "hi" } });
        assert!(accept(hook::AGENT_PROMPT_BEFORE, &before, moved).is_err());
        let changed = json!({ "decision": "continue", "payload": { "task": 3, "agent": 0, "text": "hi!" } });
        assert_eq!(accept(hook::AGENT_PROMPT_BEFORE, &before, changed).unwrap()["text"], "hi!");
        assert!(accept("task.close.before", &before, json!({ "decision": "continue", "payload": {} })).is_err());
    }
}
