//! Where each agent's quota comes from: read the account's token (read only, never refreshed) and ask the same
//! endpoint the agent's own `/usage` asks. Part of Duolo, not a plugin: credentials never leave this code.
//! Plugins read the results through the plugin interface (`usage/accounts`, quota events) and draw them.
//!
//! An agent names its source in `agent.toml` (`[account] usage = "claude"`); [`usage_source`] finds it.

use std::path::Path;

use serde_json::Value;

use crate::usage::{
    Extra, HttpMethod, NoQuery, ResetOutcome, ResetQuery, StepAction, StepInput, UsageCommandRequest, UsageHttpRequest,
    UsageLocation, UsagePlan, UsageQuery, UsageReport, UsageSource, UsageStepper, UsageWindow,
};

mod antigravity;
mod claude;
mod codex;
mod copilot;
mod cursor;
mod deepseek;
mod gemini;
mod grok;
mod kimi;
mod minimax;
mod mistral_vibe;
mod muse;
mod opencode;
mod zcode;

/// A token that expires within this many seconds is treated as expired.
const EXPIRY_MARGIN: u64 = 60;

/// The quota source an agent's manifest names.
pub fn usage_source(name: &str) -> Option<&'static dyn UsageSource> {
    match name {
        "antigravity" => Some(&antigravity::Antigravity),
        "claude" => Some(&claude::ClaudeOauth),
        "codex" => Some(&codex::ChatGpt),
        "copilot" => Some(&copilot::Copilot),
        "cursor" => Some(&cursor::Cursor),
        "deepseek" => Some(&deepseek::DeepSeek),
        "gemini" => Some(&gemini::Gemini),
        "grok" => Some(&grok::Grok),
        "kimi" => Some(&kimi::Kimi),
        "minimax" => Some(&minimax::MiniMax),
        "mistral-vibe" => Some(&mistral_vibe::MistralVibe),
        "muse" => Some(&muse::Muse),
        "opencode" => Some(&opencode::OpenCode),
        "zcode" => Some(&zcode::Zcode),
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

/// Check whether a CLI `--help` output lists `name` under a `Commands:` / `Subcommands:` section.
fn help_lists_subcommand(help: &str, name: &str) -> bool {
    let mut in_commands = false;
    for line in help.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower == "commands:"
            || lower == "subcommands:"
            || lower == "available commands:"
            || lower == "available subcommands:"
        {
            in_commands = true;
            continue;
        }
        if in_commands {
            if trimmed.is_empty() {
                in_commands = false;
                continue;
            }
            if trimmed.split_whitespace().next() == Some(name) {
                return true;
            }
        }
    }
    false
}

/// Strip `//` line comments from JSONC while leaving strings intact.
pub(crate) fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_str = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'/') {
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// What `read` makes of the JSON file at `path`, read again only once the file changes: the account list asks for
/// each account's login whenever it is listed, and Claude's profile runs to hundreds of KB.
fn login_in(path: &Path, read: fn(&Value) -> Option<String>) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;
    type Seen = HashMap<(std::path::PathBuf, usize), (SystemTime, u64, Option<String>)>;
    static SEEN: OnceLock<Mutex<Seen>> = OnceLock::new();
    let meta = std::fs::metadata(path).ok()?;
    let stamp = (meta.modified().ok()?, meta.len());
    // Keyed by the reader too: one file could be read for two things.
    let key = (path.to_path_buf(), read as usize);
    let seen = SEEN.get_or_init(Default::default);
    if let Some((at, len, login)) = seen.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        if (*at, *len) == stamp {
            return login.clone();
        }
    }
    let login = read_json(path).as_ref().and_then(read);
    seen.lock().unwrap_or_else(|p| p.into_inner()).insert(key, (stamp.0, stamp.1, login.clone()));
    login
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
