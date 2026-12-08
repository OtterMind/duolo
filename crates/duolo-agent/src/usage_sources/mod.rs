//! Where each agent's quota comes from: read the account's token (read only, never refreshed) and ask the same
//! endpoint the agent's own `/usage` asks. Part of Duolo, not a plugin: credentials never leave this code.
//! Plugins read the results through the plugin interface (`usage/accounts`, quota events) and draw them.
//!
//! An agent names its source in `agent.toml` (`[account] usage = "claude"`); [`usage_source`] finds it.

use std::path::Path;

use serde_json::Value;

use crate::usage::{Extra, ResetOutcome, ResetQuery, UsageLocation, UsageQuery, UsageReport, UsageSource, UsageWindow};

mod claude;
mod codex;

/// A token that expires within this many seconds is treated as expired.
const EXPIRY_MARGIN: u64 = 60;

/// The quota source an agent's manifest names.
pub fn usage_source(name: &str) -> Option<&'static dyn UsageSource> {
    match name {
        "claude" => Some(&claude::ClaudeOauth),
        "codex" => Some(&codex::ChatGpt),
        _ => None,
    }
}

fn plan_name(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let mut chars = raw.chars();
    let first = chars.next()?;
    Some(first.to_uppercase().chain(chars).collect())
}

fn parse_time(text: &str) -> Option<u64> {
    let time = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    u64::try_from(time.timestamp()).ok()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_agent_names_a_known_source() {
        for agent in crate::Registry::builtin().iter() {
            if let Some(name) = agent.usage_source() {
                assert!(super::usage_source(name).is_some(), "{}: no usage source {name}", agent.id());
            }
        }
    }
}
