//! Tools that plugins give the agents Duolo starts (docs/plugin-database.md). Direct HTTP MCP,
//! the stdio bridge and `duolo tool` share a local port and a per-process token. The latter
//! two send a [`ToolRequest`] and receive a [`ToolReply`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The desktop app's local port for tool requests, set for every process of a writing agent.
pub const PORT_ENV: &str = "DUOLO_TOOLS_PORT";
/// The token of the agent's process: it tells the app which task is asking.
pub const SESSION_ENV: &str = "DUOLO_TOOLS_SESSION";

/// The MCP server name of a plugin's tools: its id with anything but letters and digits as `_`
/// (`duolo.database` → `duolo_database`), which every agent accepts as a name.
pub fn server_name(plugin: &str) -> String {
    plugin.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

/// Without `tool`, lists the tools (of `plugin`, or of every plugin); with it, calls the tool. A tool without
/// `plugin` is looked up by name.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolRequest {
    pub session: String,
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default)]
    pub arguments: Value,
}

/// One tool as listed for the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub plugin: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolReply {
    Data(Value),
    /// Already in the user's language.
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_are_plain() {
        assert_eq!(server_name("duolo.database"), "duolo_database");
        assert_eq!(server_name("acme.redis-cache"), "acme_redis_cache");
    }
}
