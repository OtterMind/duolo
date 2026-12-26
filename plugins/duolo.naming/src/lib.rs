//! Model-generated Git branch names: a built-in plugin (docs/builtin-plugins.md). Duolo asks the plugin that
//! offers naming (`naming_providers`) for a name with the command `suggest-branch`; this one asks the user's
//! quick AI agent through `agent/ask` and cleans up the answer. When anything fails the task keeps its own
//! name.

use std::sync::Arc;

use duolo_core::text::clean_branch_name;
use duolo_plugin_api::protocol::{
    method, AgentAskParams, AgentAskResult, CommandRunParams, ErrorCode, InitializeResult,
};
use duolo_plugin_api::{HostApi, HostApiExt, NativeEntry, NativePlugin, PluginError};
use serde_json::Value;

pub const PLUGIN_ID: &str = "duolo.naming";
const SUGGEST_BRANCH: &str = "suggest-branch";

const NAMING_PROMPT: &str = "Suggest a git branch name for the task below. \
Use the form <type>/<short-kebab-case-description> where <type> is one of feat, fix, refactor, docs, test, chore. \
Use English words only, at most 5 words after the slash. Reply with the branch name only, nothing else.\n\nTask:\n";

/// The plugin's code, for the host.
pub fn entry() -> NativeEntry {
    NativeEntry {
        id: PLUGIN_ID.into(),
        manifest: None,
        make: Arc::new(|| Box::new(Naming::default())),
        own_process: false,
    }
}

#[derive(Default)]
struct Naming {
    host: Option<Arc<dyn HostApi>>,
}

impl NativePlugin for Naming {
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError> {
        self.host = Some(host);
        Ok(InitializeResult { commands: vec![SUGGEST_BRANCH.into()], hooks: vec![], events: vec![] })
    }

    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        if params.command != SUGGEST_BRANCH {
            return Err(PluginError::new(ErrorCode::UnknownMethod, params.command));
        }
        let host = self.host.clone().ok_or_else(|| PluginError::new(ErrorCode::CommandFailed, "not started"))?;
        let request = params.args.first().map(|a| a.trim()).unwrap_or_default();
        Ok(suggest(host.as_ref(), request).map(Value::String).unwrap_or(Value::Null))
    }
}

/// A branch name for `request`, or `None`.
fn suggest(host: &dyn HostApi, request: &str) -> Option<String> {
    if request.is_empty() {
        return None;
    }
    let ask = AgentAskParams { prompt: format!("{NAMING_PROMPT}{request}") };
    let answer: AgentAskResult = host.call_as(method::AGENT_ASK, ask).ok()?;
    clean_branch_name(&answer.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Answers `agent/ask` with a fixed text, or fails.
    struct Agent(Option<&'static str>);

    impl HostApi for Agent {
        fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
            assert_eq!(method, method::AGENT_ASK);
            assert!(params["prompt"].as_str().unwrap().ends_with("Export orders"));
            match self.0 {
                Some(text) => Ok(json!({ "text": text })),
                None => Err(PluginError::new(ErrorCode::CommandFailed, "no agent")),
            }
        }
    }

    fn run(agent: Agent, args: &[&str]) -> Result<Value, PluginError> {
        let mut plugin = Naming::default();
        plugin.activate(Arc::new(agent)).unwrap();
        let args = args.iter().map(|a| a.to_string()).collect();
        plugin.command(CommandRunParams { command: SUGGEST_BRANCH.into(), task: None, agent: None, args })
    }

    #[test]
    fn uses_the_agents_answer() {
        assert_eq!(run(Agent(Some("`feat/Order CSV export`")), &["Export orders"]), Ok(json!("feat/order-csv-export")));
    }

    #[test]
    fn gives_nothing_when_it_cannot() {
        assert_eq!(run(Agent(None), &["Export orders"]), Ok(Value::Null));
        assert_eq!(run(Agent(Some("feat/x")), &["  "]), Ok(Value::Null));
        assert_eq!(run(Agent(Some("feat/x")), &[]), Ok(Value::Null));
        let mut plugin = Naming::default();
        plugin.activate(Arc::new(Agent(None))).unwrap();
        let other = CommandRunParams { command: "other".into(), task: None, agent: None, args: vec![] };
        assert!(plugin.command(other).is_err());
    }
}
