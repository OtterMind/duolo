//! Plugins' `bot_tools` as actions the dispatch bot can take (docs/dispatch-bot.md). The engine doesn't know the
//! plugin host, so wherever an engine is opened they are added as an action source ([`tools_source`]): the command
//! line runs them through a host started for the call, the desktop app through its own.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use duolo_core::{tf, Risk, State, UserError};
use duolo_engine::actions::{Action, ActionSource, Card, Described};
use duolo_engine::Engine;
use duolo_plugin_host::bot_tools::BotTool;
use serde_json::Value;

/// Runs a plugin's bot tool and returns its note: `(plugin, tool, params)`.
pub type ToolRunner = Arc<dyn Fn(&str, &str, Value) -> Result<String> + Send + Sync>;

/// Plugins' `bot_tools` as actions: `list` gives the tools of the plugins on now (it is asked every time the
/// engine lists its actions, with the engine locked, so it must not wait on anything slow), `run` runs one.
pub fn tools_source(list: impl Fn() -> Vec<BotTool> + Send + Sync + 'static, run: ToolRunner) -> ActionSource {
    Arc::new(move || {
        list()
            .into_iter()
            .map(|tool| Arc::new(PluginTool { kind: tool.kind(), tool, run: run.clone() }) as Arc<dyn Action>)
            .collect()
    })
}

/// Params a bot tool takes: any JSON object, kept small.
const MAX_TOOL_PARAMS: usize = 16 * 1024;

/// One plugin bot tool as an action.
struct PluginTool {
    kind: String,
    tool: BotTool,
    run: ToolRunner,
}

impl Action for PluginTool {
    fn kind(&self) -> &str {
        &self.kind
    }

    fn risk(&self) -> Risk {
        self.tool.risk
    }

    fn guide(&self) -> &str {
        &self.tool.guide
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        let size = serde_json::to_string(params).map_or(usize::MAX, |s| s.len());
        if !params.is_object() || size > MAX_TOOL_PARAMS {
            let detail = format!("params must be a JSON object of at most {} KB", MAX_TOOL_PARAMS / 1024);
            return Err(UserError::ActionInvalid { kind: self.kind.clone(), detail }.into());
        }
        Ok(())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let shown = match params.as_object() {
            Some(map) if !map.is_empty() => duolo_core::text::truncate_chars(&params.to_string(), 160),
            _ => String::new(),
        };
        let detail = if shown.is_empty() {
            self.tool.plugin.clone()
        } else {
            tf("action.toolDetail", &[("plugin", &self.tool.plugin), ("params", &shown)])
        };
        Described { title: self.tool.title.clone(), detail, task: None }
    }

    fn run(&self, _engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        (self.run)(&self.tool.plugin, &self.tool.name, params.clone())
    }

    fn card(&self) -> Option<Card> {
        let body = self.tool.description.clone()?;
        let icon = self.tool.icon.clone().unwrap_or_else(|| "zap".into());
        Some(Card { icon, title: self.tool.title.clone(), body })
    }
}
