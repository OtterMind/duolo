//! The link's own log, `~/.duolo/logs/link.log` (see `duolo_core::log`): connecting and dropping (and why), commands
//! from phones by name with their results and how long they took, and anything slow on the receiving thread. Never
//! what was said.

pub(crate) use duolo_core::log::Log;

/// The link's log in `dir`.
pub(crate) fn open(dir: &std::path::Path) -> Log {
    Log::new(dir, "link.log")
}

/// A command's name on the wire (`answer`, `send_message`…): what it was without what it said.
pub(crate) fn command_name(command: &duolo_core::Command) -> String {
    serde_json::to_value(command)
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_else(|| "?".into())
}

/// The start of an id, enough to match a phone's log against this one.
pub(crate) fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_command_by_its_type() {
        let answer = duolo_core::Command::Answer { task: duolo_core::TaskId(1), option: 0, prompt: Some(4) };
        assert_eq!(command_name(&answer), "answer");
    }
}
