//! Hermes Agent's shell hooks: a `hooks:` block in its profile's `config.yaml`, by event a list of
//! `{command, matcher, timeout}`, each event on standard input as `{hook_event_name, session_id, tool_name,
//! tool_input, extra}`. Hermes runs a hook only once the user approved it (`shell-hooks-allowlist.json`, see
//! [`HermesApproval`]), and starts its command without a shell (split like a command line), so on Unix Duolo's
//! command goes through `sh -c`. Checked live on 0.23.6 in its full-screen UI (`hermes chat --tui`).

use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use super::text::{ended, indent, is_blank, lines, rewrite};
use super::{Approval, Format, HookEvent, HookTarget, Placed, HOOK_TIMEOUT};
use crate::trust::retrying;

#[derive(Debug)]
pub(crate) struct Hermes;

impl Format for Hermes {
    /// By event, its one entry.
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value> {
        let command = through_shell(command);
        events
            .iter()
            .map(|(event, matcher)| {
                let mut entry = json!({ "command": command, "timeout": HOOK_TIMEOUT });
                if let Some(matcher) = matcher {
                    entry["matcher"] = json!(matcher);
                }
                (event.to_string(), json!([entry]))
            })
            .collect()
    }

    fn parse(&self, event: &Value) -> Option<HookEvent> {
        match event["hook_event_name"].as_str()? {
            "on_session_start" => event["session_id"].as_str().map(|id| HookEvent::Session(id.to_string())),
            // Also raised for a command its own "smart" approver then allows without asking anybody.
            "pre_approval_request" if event["extra"]["surface"].as_str() != Some("smart") => {
                let command = event["extra"]["command"].as_str().unwrap_or_default();
                // A command, or what it does in angle brackets ("<write to AGENTS.md>").
                let (tool, target) = match command.strip_prefix('<').and_then(|c| c.strip_suffix('>')) {
                    Some(action) => ("hermes", action),
                    None => ("terminal", command),
                };
                Some(HookEvent::Approval { tool: tool.into(), target: target.lines().next().unwrap_or("").into() })
            }
            _ => None,
        }
    }

    /// Duolo's entries replace its earlier ones where they are and the rest go after its other hooks; the
    /// user's own hooks and the rest of the file stay as written. A `hooks:` written in a way this doesn't read
    /// (on one line, with tabs) is left alone.
    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        let command = through_shell(command);
        rewrite(file, |before| merge(before, &command, events))?;
        Ok(events
            .iter()
            .map(|(event, _)| Placed {
                event: event.to_string(),
                group: 0,
                handler: 0,
                entry: json!({ "command": command }),
            })
            .collect())
    }
}

/// Hermes splits a command into words and starts it without a shell: on Unix, Duolo's (a shell line) goes
/// through `sh -c`. On Windows it is the program and its argument already.
fn through_shell(command: &str) -> String {
    if cfg!(windows) {
        return command.to_string();
    }
    format!("sh -c '{}'", command.replace('\'', r"'\''"))
}

/// An entry of Duolo's, as written (Hermes may have written it again, its command folded over lines).
fn ours(item: &str) -> bool {
    item.contains("duolo-hook;") || item.contains(&format!(" {}", duolo_core::hook::HOOK_ARG))
}

fn render_item(at: usize, matcher: Option<&str>, command: &str) -> String {
    let pad = " ".repeat(at);
    // A JSON string is a YAML double-quoted string.
    let mut item = format!("{pad}- command: {}\n{pad}  timeout: {HOOK_TIMEOUT}\n", json!(command));
    if let Some(matcher) = matcher {
        item.push_str(&format!("{pad}  matcher: {}\n", json!(matcher)));
    }
    item
}

/// A line `key:` (and what follows it on the line, without a comment) at its indentation.
fn key(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let (name, rest) = line.split_once(':')?;
    let ok = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    let rest = rest.split(" #").next().unwrap_or("").trim();
    (ok && (rest.is_empty() || line.as_bytes()[name.len() + 1] == b' ')).then_some((name, rest))
}

/// A line inside a block (indented).
fn nested(line: &str) -> bool {
    line.starts_with([' ', '\t'])
}

/// `text` as its lines.
fn split(text: &str) -> Vec<String> {
    lines(text).into_iter().map(str::to_string).collect()
}

/// `before` with Duolo's entries for `events` in its `hooks:` block.
fn merge(before: &str, command: &str, events: &[HookTarget]) -> Result<String> {
    let tops = |lines: &[String]| -> Vec<usize> {
        (0..lines.len()).filter(|&i| !nested(&lines[i]) && key(&lines[i]).is_some_and(|(k, _)| k == "hooks")).collect()
    };
    let mut lines = split(before);
    if tops(&lines).is_empty() {
        let mut text = ended(before);
        if !text.is_empty() && !text.ends_with("\n\n") {
            text.push('\n');
        }
        text.push_str("hooks:\n");
        lines = split(&text);
    }
    let start = match tops(&lines).as_slice() {
        [at] => *at,
        _ => bail!("Hermes's config has more than one hooks:"),
    };
    match key(&lines[start]).map(|(_, rest)| rest) {
        Some("") => {}
        Some("{}") => lines[start] = "hooks:\n".into(),
        _ => bail!("Hermes's hooks: is written on one line"),
    }
    // The block: up to the next line at the left edge.
    let block_end =
        |lines: &[String]| start + 1 + lines[start + 1..].iter().take_while(|l| is_blank(l, '#') || nested(l)).count();
    if lines[start + 1..block_end(&lines)].iter().any(|l| l.trim_start_matches(' ').starts_with('\t')) {
        bail!("Hermes's hooks: is indented with tabs");
    }
    let child = lines[start + 1..block_end(&lines)].iter().find(|l| !is_blank(l, '#')).map_or(2, |l| indent(l));
    for (event, matcher) in events {
        lines = split(&lines.concat());
        let end = block_end(&lines);
        // The last line with something on it, where a new child goes after.
        let last = (start..end).rev().find(|&i| !is_blank(&lines[i], '#')).unwrap_or(start);
        let at = (start + 1..end).find(|&i| {
            indent(&lines[i]) == child
                && !lines[i].trim_start().starts_with('-')
                && key(&lines[i]).is_some_and(|(k, _)| k == *event)
        });
        let Some(at) = at else {
            let block = format!("{}{event}:\n{}", " ".repeat(child), render_item(child + 2, *matcher, command));
            lines.insert(last + 1, block);
            continue;
        };
        match key(&lines[at]).map(|(_, rest)| rest) {
            Some("") => {}
            Some("[]") => lines[at] = format!("{}{event}:\n", " ".repeat(child)),
            _ => bail!("Hermes's hooks.{event} is written on one line"),
        }
        // Its list: lines below it more indented, or items (`- `) at its own indentation.
        let region_end = at
            + 1
            + lines[at + 1..end]
                .iter()
                .take_while(|l| {
                    is_blank(l, '#') || indent(l) > child || (indent(l) == child && l.trim_start().starts_with('-'))
                })
                .count();
        let item_at =
            lines[at + 1..region_end].iter().find(|l| l.trim_start().starts_with('-')).map_or(child + 2, |l| indent(l));
        // Its items, each from its `-` to its last line with something on it.
        let starts: Vec<usize> = (at + 1..region_end)
            .filter(|&i| indent(&lines[i]) == item_at && lines[i].trim_start().starts_with('-'))
            .collect();
        let items = starts.iter().enumerate().map(|(n, &s)| {
            let next = starts.get(n + 1).copied().unwrap_or(region_end);
            (s, (s + 1..next).rev().find(|&i| !is_blank(&lines[i], '#')).map_or(s + 1, |i| i + 1))
        });
        let mine: Vec<(usize, usize)> = items.filter(|&(s, e)| ours(&lines[s..e].concat())).collect();
        let entry = render_item(item_at, *matcher, command);
        match mine.split_first() {
            Some((&(s, e), rest)) => {
                for &(s, e) in rest.iter().rev() {
                    lines.drain(s..e);
                }
                lines.splice(s..e, [entry]);
            }
            None => {
                let last = (at..region_end).rev().find(|&i| !is_blank(&lines[i], '#')).unwrap_or(at);
                lines.insert(last + 1, entry);
            }
        }
    }
    Ok(lines.concat())
}

/// Hermes: approved hooks are `{"approvals": [{"event", "command", "approved_at"}]}` in
/// `shell-hooks-allowlist.json` beside its config, by the exact command. Duolo's earlier entries for an event
/// (another program) go; the rest of the file stays.
#[derive(Debug)]
pub(crate) struct HermesApproval;

impl Approval for HermesApproval {
    fn approve(&self, home: &Path, _file: &Path, _record: Option<&Path>, placed: &[Placed]) -> Result<()> {
        let file = home.join("shell-hooks-allowlist.json");
        retrying(|| {
            let before = match std::fs::read_to_string(&file) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err).with_context(|| format!("cannot read {}", file.display())),
            };
            let mut list: Value =
                if before.trim().is_empty() { json!({}) } else { serde_json::from_str(&before).context("not JSON")? };
            let root = list.as_object_mut().context("the allowlist is not an object")?;
            let approvals = root.entry("approvals").or_insert_with(|| json!([]));
            let approvals = approvals.as_array_mut().context("approvals is not a list")?;
            let mut changed = false;
            for place in placed {
                let Some(command) = place.entry["command"].as_str() else { continue };
                let same = |a: &Value| a["event"] == place.event.as_str() && a["command"] == command;
                if approvals.iter().any(same) {
                    continue;
                }
                approvals.retain(|a| !(a["event"] == place.event.as_str() && a["command"].as_str().is_some_and(ours)));
                let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
                approvals.push(json!({ "event": place.event, "command": command, "approved_at": now }));
                changed = true;
            }
            if !changed {
                return Ok(());
            }
            super::edit::write(&file, &before, &(serde_json::to_string_pretty(&list)? + "\n"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::MARK;

    /// Events as Hermes 0.23.6 wrote them to a hook's standard input.
    #[test]
    fn events_read_as_hermes_writes_them() {
        let start = json!({"hook_event_name": "on_session_start", "tool_name": null, "tool_input": null, "session_id": "local-ad80712a", "cwd": "/h", "profile": "default", "extra": {"model": "deepseek-v4-flash", "platform": "cli"}});
        assert_eq!(Hermes.parse(&start), Some(HookEvent::Session("local-ad80712a".into())));
        let asked = json!({"hook_event_name": "pre_approval_request", "tool_name": null, "session_id": "local-a", "extra": {"command": "<write to AGENTS.md>", "description": "Write to protected agent-instruction file(s): AGENTS.md.", "pattern_key": "protected_instruction_file", "surface": "cli", "tool_call_id": "call_1"}});
        assert_eq!(
            Hermes.parse(&asked),
            Some(HookEvent::Approval { tool: "hermes".into(), target: "write to AGENTS.md".into() })
        );
        let mut command = asked.clone();
        command["extra"]["command"] = json!("rm -rf ./junk");
        assert_eq!(
            Hermes.parse(&command),
            Some(HookEvent::Approval { tool: "terminal".into(), target: "rm -rf ./junk".into() })
        );
        command["extra"]["surface"] = json!("smart");
        assert_eq!(Hermes.parse(&command), None, "allowed by its own approver, nobody was asked");
        assert_eq!(Hermes.parse(&json!({"hook_event_name": "on_session_open", "session_id": "x"})), None);
    }

    #[cfg(unix)]
    #[test]
    fn its_command_line_is_the_shell_line() {
        assert_eq!(through_shell("a 'b' c"), r"sh -c 'a '\''b'\'' c'");
    }

    const EVENTS: [HookTarget; 2] = [("on_session_start", None), ("pre_approval_request", None)];

    fn merged(before: &str, command: &str) -> String {
        merge(before, command, &EVENTS).unwrap()
    }

    #[test]
    fn a_hooks_block_is_added_to_a_config_without_one() {
        let command = format!("{MARK} \"x\"");
        let text = merged("model:\n  default: m\n# end\n", &command);
        let quoted = json!(command).to_string();
        assert_eq!(
            text,
            format!(
                "model:\n  default: m\n# end\n\nhooks:\n  on_session_start:\n    - command: {quoted}\n      timeout: 10\n  \
                 pre_approval_request:\n    - command: {quoted}\n      timeout: 10\n"
            )
        );
        assert_eq!(merged(&text, &command), text, "unchanged");
        assert_eq!(merged("hooks: {}\n", "duolo-hook; a").matches("- command").count(), 2);
    }

    #[test]
    fn entries_join_the_users_hooks_and_are_written_over_in_place() {
        let user = "hooks:\n  # mine\n  pre_tool_call:\n  - matcher: terminal\n    command: ~/guard.sh\n  on_session_start:\n  - command: ~/hello.sh # hi\n\n  # later\nhooks_auto_accept: false\n";
        let first = merged(user, &format!("{MARK} old"));
        assert!(first.contains("  on_session_start:\n  - command: ~/hello.sh # hi\n  - command: \": duolo-hook; old\"\n    timeout: 10\n"), "{first}");
        assert!(first.contains("  pre_approval_request:\n    - command: \": duolo-hook; old\"\n      timeout: 10\n\n  # later\nhooks_auto_accept: false\n"), "{first}");
        assert!(
            first.starts_with("hooks:\n  # mine\n  pre_tool_call:\n  - matcher: terminal\n    command: ~/guard.sh\n")
        );
        let second = merged(&first, &format!("{MARK} new"));
        assert_eq!(second, first.replace("duolo-hook; old", "duolo-hook; new"));
        // As Hermes might write it again: folded over two lines.
        let folded = second.replace("- command: \": duolo-hook; new\"\n", "- command: ': duolo-hook;\n      new'\n");
        assert_eq!(merged(&folded, &format!("{MARK} new")), second);
    }

    #[test]
    fn a_hooks_block_it_cant_read_is_left_alone() {
        for text in
            ["hooks: {on_session_start: []}\n", "hooks:\n\ton_session_start: []\n", "hooks:\n  a: 1\nhooks:\n  b: 2\n"]
        {
            assert!(merge(text, "duolo-hook; x", &EVENTS).is_err(), "{text}");
        }
    }

    #[test]
    fn approvals_are_recorded_by_the_exact_command() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("shell-hooks-allowlist.json");
        std::fs::write(&file, r#"{"approvals": [{"event": "post_tool_call", "command": "~/fmt.sh"}]}"#).unwrap();
        let place = |command: &str| Placed {
            event: "on_session_start".into(),
            group: 0,
            handler: 0,
            entry: json!({ "command": command }),
        };
        HermesApproval
            .approve(home.path(), &home.path().join("config.yaml"), None, &[place("sh -c ': duolo-hook; a'")])
            .unwrap();
        let first = std::fs::read_to_string(&file).unwrap();
        HermesApproval
            .approve(home.path(), &home.path().join("config.yaml"), None, &[place("sh -c ': duolo-hook; a'")])
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first, "once");
        HermesApproval
            .approve(home.path(), &home.path().join("config.yaml"), None, &[place("sh -c ': duolo-hook; b'")])
            .unwrap();
        let list: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let approvals = list["approvals"].as_array().unwrap();
        assert_eq!(approvals.len(), 2);
        assert_eq!(approvals[0]["command"], "~/fmt.sh");
        assert_eq!(approvals[1]["command"], "sh -c ': duolo-hook; b'");
        assert_eq!(approvals[1]["event"], "on_session_start");
    }
}
