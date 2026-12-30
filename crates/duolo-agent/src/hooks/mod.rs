//! Hooks (why, and how Orca does it, in docs/agent-compat.md): each agent's way of writing them implements
//! [`Format`], and a plugin's declaration names it.
//!
//! - Installed one of two ways: a settings file handed over at each start (Claude Code's `--settings <file>`), or,
//!   for an agent that only reads its own config, Duolo's entries merged into its hooks file ([`install`]), as Orca
//!   does. Those check Duolo's variable first, so the agent run on its own is not touched.
//! - Received: the hook command is Duolo's own program (`duolo_core::hook`), which writes each event as a file the
//!   engine reads.
//! - Versions: an older version refuses a whole settings file with an event it doesn't know, so each event names the
//!   first version that has it, and none are installed when the version can't be read.
//! - Approval: an agent that runs hooks only once the user approved them ([`Approval`]) gets Duolo's recorded as
//!   approved, as approving them in its own screen would.

use std::path::Path;

use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::trust::retrying;

mod amp;
mod antigravity;
mod claude;
mod copilot;
mod cursor;
mod edit;
mod flat;
mod gemini;
mod hermes;
mod jcode;
mod kimi;
mod kiro;
mod muse;
mod script;
mod text;
mod zcode;

/// What Duolo uses from a hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookEvent {
    /// A session started (new, resumed, or after a clear): its id, more exact than read from its record.
    Session(String),
    /// It asks for approval: the tool, and what for (a file path, a command).
    Approval { tool: String, target: String },
    /// The turn of `session` (empty when not told) stopped on an error: its kind (a spent or signed-out account,
    /// see the plugin's `[account].limit_errors` and `sign_in_errors`).
    Failed { error: String, session: String },
    /// The turn stopped on an error it doesn't give the kind of, with the model it ran on: reading the usage tells
    /// whether that ran out (see the plugin's `[account].checks_usage`).
    TurnFailed { model: String },
    /// After running out of usage ([`HookEvent::Failed`]) `session` tried again by itself, and goes on.
    UsageBack { session: String },
    /// A tool call starts: its id, the tool and its input (a form's questions, see the `ask` module).
    ToolStarted { id: String, tool: String, input: Value },
    /// A tool call ended (also failed): its id and the tool.
    ToolEnded { id: String, tool: String },
    /// A turn starts: a message from the user, or a finished background task waking the agent.
    TurnStarted,
    /// The turn ended though the agent may go on reporting working, for commands it left running in the background:
    /// it takes the next message. Claude Code says what is left: not this while an agent of its own still works.
    TurnOver,
    /// A turn got through: the model answered, so the account it runs with is signed in. Nothing else follows from it.
    Answered,
}

/// One event to install: its name, and the tools it is for (a matcher), if only some.
pub(crate) type HookTarget<'a> = (&'a str, Option<&'a str>);

pub(crate) trait Format: std::fmt::Debug + Send + Sync {
    /// The hooks running `command` on these events, as a settings file's content.
    fn settings(&self, command: &str, events: &[HookTarget]) -> String {
        json!({ "hooks": self.hooks(command, events) }).to_string()
    }
    /// The `hooks` object: by event, its groups.
    fn hooks(&self, command: &str, events: &[HookTarget]) -> serde_json::Map<String, Value>;
    /// What Duolo uses from an event; None for the rest.
    fn parse(&self, event: &Value) -> Option<HookEvent>;
    /// Merges Duolo's hooks running `command` into the agent's own hooks file (`hooks.file`): where they went. By
    /// default a JSON file with Claude Code's layout ([`install_json`]); a format whose file is laid out otherwise
    /// (TOML, YAML, another key) writes its own, keeping the user's hooks and their places as that does.
    fn install(&self, file: &Path, command: &str, events: &[HookTarget]) -> Result<Vec<Placed>> {
        install_json(file, &self.hooks(command, events))
    }
    /// Takes out what an earlier start placed in `file`, when merely having it there holds the agent up. Hooks only
    /// listed in a file don't.
    fn leave_out(&self, _file: &Path) -> Result<()> {
        Ok(())
    }
}

/// The formats, by the name a plugin's `[hooks].format` gives. Each lives in its own file of this folder.
pub(crate) fn format(name: &str) -> Option<&'static dyn Format> {
    match name {
        // Codex's hooks.json and its events have Claude Code's shape; so have Devin's config.json, Grok's hook
        // files and Droid's `--settings`, and their events.
        "claude" | "codex" | "devin" | "grok" => Some(&claude::Claude),
        "amp" => Some(&amp::Amp),
        "antigravity" => Some(&antigravity::Antigravity),
        "copilot" => Some(&copilot::Copilot),
        "cursor" => Some(&cursor::Cursor),
        "gemini" => Some(&gemini::Gemini),
        "hermes" => Some(&hermes::Hermes),
        "jcode" => Some(&jcode::Jcode),
        "kimi" => Some(&kimi::Kimi),
        "kiro" => Some(&kiro::Kiro),
        "muse" => Some(&muse::Muse),
        "zcode" => Some(&zcode::Zcode),
        // No hook commands: a script of theirs reports the same events (see the `script` module).
        "opencode" => Some(&script::OPENCODE),
        "pi" => Some(&script::PI),
        _ => None,
    }
}

/// Seconds an agent waits for a hook command (it only writes a file).
pub(crate) const HOOK_TIMEOUT: u64 = 10;
/// In the command of each hook Duolo merges into an agent's own file: which ones are Duolo's.
const MARK: &str = ": duolo-hook;";

/// The command of a hook merged into an agent's own file. It runs for that agent outside Duolo too, so it does
/// nothing there (no `DUOLO_HOOK_DIR`), nor when this program has gone (moved, uninstalled); it reads its input
/// all the same, for the agent not to wait on it. `powershell`: see `HooksSpec::powershell`.
pub(crate) fn shared_command(program: &Path, powershell: bool) -> String {
    let program = program.display().to_string();
    if cfg!(windows) && powershell {
        return any_windows_shell(&program, std::env::var("SystemRoot").ok().as_deref());
    }
    if cfg!(windows) {
        // cmd.exe: no such check; the program itself does nothing without the variable.
        return format!("\"{program}\" {}", duolo_core::hook::HOOK_ARG);
    }
    let quoted = format!("'{}'", program.replace('\'', r"'\''"));
    format!(
        "{MARK} if [ -n \"${{{dir}-}}\" ] && [ -x {quoted} ]; then {quoted} {arg}; else cat >/dev/null; fi",
        dir = duolo_core::hook::HOOK_DIR_ENV,
        arg = duolo_core::hook::HOOK_ARG,
    )
}

/// The hook command as both PowerShell and cmd.exe run it (as Orca writes Codex's; checked on 0.180.0 with spaces,
/// `&`, brackets and Chinese in the folder's name). PowerShell takes a quoted program for a text, so the path goes bare,
/// or through cmd.exe where it can't: `--%` has PowerShell pass the rest on as it is, and `@` keeps cmd.exe from
/// dropping the quotes.
fn any_windows_shell(program: &str, windows: Option<&str>) -> String {
    let arg = duolo_core::hook::HOOK_ARG;
    let bare = |path: &str| path.chars().all(|c| c.is_alphanumeric() || r"\/:._-".contains(c));
    if bare(program) {
        return format!("{program} {arg}");
    }
    let windows = windows.filter(|dir| !dir.is_empty() && bare(dir)).unwrap_or(r"C:\Windows");
    format!("{windows}\\System32\\cmd.exe --% /d /v:off /c @\"{program}\" {arg}")
}

fn is_ours(command: &str) -> bool {
    command.starts_with(MARK) || (cfg!(windows) && command.ends_with(&format!(" {}", duolo_core::hook::HOOK_ARG)))
}

/// Where Duolo's hook went in an agent's file: the event, and the places of its group and handler there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placed {
    pub event: String,
    pub group: usize,
    pub handler: usize,
    /// The group as written (its matcher and handler), for an [`Approval`].
    pub entry: Value,
}

/// Merges Duolo's hooks (`hooks`, a [`Format::hooks`] object) into the agent's own hooks file: an event that has
/// one keeps its place (so the user's own hooks keep theirs, which an agent may have approved by place), one
/// that changed is written over in place, and a missing one goes last. The user's hooks are left as they are. A
/// file that can't be read as JSON is left alone. The first time, the file as it was is kept beside it.
pub(crate) fn install_json(file: &Path, hooks: &serde_json::Map<String, Value>) -> Result<Vec<Placed>> {
    retrying(|| {
        let before = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err).with_context(|| format!("cannot read {}", file.display())),
        };
        let mut config: Value = if before.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&before).with_context(|| format!("{} is not JSON", file.display()))?
        };
        let root = config.as_object_mut().context("hooks file is not an object")?;
        let all = root.entry("hooks").or_insert_with(|| json!({}));
        let all = all.as_object_mut().context("hooks is not an object")?;
        let mut placed = Vec::new();
        for (event, groups) in hooks {
            let Some(mine) = groups.get(0) else { continue };
            let list = all.entry(event.clone()).or_insert_with(|| json!([]));
            let list = list.as_array_mut().context("hook event is not a list")?;
            let at = list.iter().position(|g| {
                g["hooks"].as_array().is_some_and(|h| h.iter().any(|h| h["command"].as_str().is_some_and(is_ours)))
            });
            let group = match at {
                Some(at) => {
                    // Never replace or approve a group containing another handler.
                    anyhow::ensure!(list[at]["hooks"].as_array().is_some_and(|h| h.len() == 1), "mixed hook group");
                    list[at] = mine.clone();
                    at
                }
                None => {
                    list.push(mine.clone());
                    list.len() - 1
                }
            };
            placed.push(Placed { event: event.clone(), group, handler: 0, entry: mine.clone() });
        }
        let text = serde_json::to_string_pretty(&config)? + "\n";
        edit::write(file, &before, &text)?;
        Ok(placed)
    })
}

/// How an agent records hooks the user approved.
pub(crate) trait Approval: std::fmt::Debug + Send + Sync {
    /// Records Duolo's hooks in `file` (placed there as `placed`) as approved, in the agent's config folder `home`:
    /// in `record` when the plugin names a file (`hooks.approve_file`), else in the format's own.
    fn approve(&self, home: &Path, file: &Path, record: Option<&Path>, placed: &[Placed]) -> Result<()>;
}

pub(crate) fn approval(name: &str) -> Option<&'static dyn Approval> {
    match name {
        "codex" => Some(&CodexApproval),
        "hermes" => Some(&hermes::HermesApproval),
        _ => None,
    }
}

/// Codex: in its `config.toml`, `[hooks.state."<hooks file>:<event>:<group>:<handler>"]` with `enabled = true` and
/// `trusted_hash`, the SHA-256 of the hook's normalized identity (as Codex's own `discovery.rs` writes it, and Orca
/// computes it). Its other content is left as it is.
#[derive(Debug)]
struct CodexApproval;

impl CodexApproval {
    /// Codex's name for an event (`PreToolUse` → `pre_tool_use`).
    fn label(event: &str) -> String {
        let mut label = String::new();
        for (i, c) in event.chars().enumerate() {
            if c.is_uppercase() && i > 0 {
                label.push('_');
            }
            label.extend(c.to_lowercase());
        }
        label
    }

    fn hash(label: &str, entry: &Value) -> String {
        let hook = &entry["hooks"][0];
        let timeout = hook["timeout"].as_u64();
        let timeout = match label {
            "interrupt" | "session_end" => timeout.unwrap_or(1).clamp(1, 3),
            _ => timeout.unwrap_or(600).max(1),
        };
        let mut handler = json!({
            "type": "command",
            "command": hook["command"],
            "timeout": timeout,
            "async": hook["async"].as_bool().unwrap_or(false),
        });
        if let Some(message) = hook.get("statusMessage") {
            handler["statusMessage"] = message.clone();
        }
        let mut identity = json!({ "event_name": label, "hooks": [handler] });
        let takes_matcher = !matches!(label, "user_prompt_submit" | "stop" | "interrupt");
        if let Some(matcher) = entry.get("matcher").filter(|_| takes_matcher) {
            identity["matcher"] = matcher.clone();
        }
        format!("sha256:{:x}", Sha256::digest(canonical(&identity).to_string().as_bytes()))
    }
}

impl Approval for CodexApproval {
    fn approve(&self, home: &Path, file: &Path, record: Option<&Path>, placed: &[Placed]) -> Result<()> {
        // Codex names the file by its folder's real path, on Windows as `C:\…`: another way of writing it and it asks
        // the user to review the hooks, with the request waiting behind that.
        let real = duolo_core::paths::real(home).unwrap_or_else(|| home.to_path_buf());
        let name = file.file_name().context("hooks file has no name")?;
        let source = real.join(name).display().to_string();
        let config = record.map_or_else(|| home.join("config.toml"), Path::to_path_buf);
        retrying(|| {
            let before = match std::fs::read_to_string(&config) {
                Ok(text) => text,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => return Err(err).with_context(|| format!("cannot read {}", config.display())),
            };
            let Ok(table) = before.parse::<toml::Table>() else { return Ok(()) };
            let state = table.get("hooks").and_then(|h| h.get("state")).and_then(toml::Value::as_table);
            let mut text = before.clone();
            for place in placed {
                let label = Self::label(&place.event);
                let key = format!("{source}:{label}:{}:{}", place.group, place.handler);
                let hash = Self::hash(&label, &place.entry);
                let known = state.and_then(|s| s.get(&key));
                if known.and_then(|k| k.get("trusted_hash")).and_then(toml::Value::as_str) == Some(hash.as_str())
                    && known.and_then(|k| k.get("enabled")).and_then(toml::Value::as_bool) == Some(true)
                {
                    continue;
                }
                let header = format!("[hooks.state.{}]", toml::Value::String(key));
                let body = format!("{header}\nenabled = true\ntrusted_hash = \"{hash}\"\n");
                text = with_section(&text, &header, &body);
            }
            if text == before {
                return Ok(());
            }
            // A differently quoted table header or an inline table may conflict with the new section.
            text.parse::<toml::Table>().context("invalid hook approval")?;
            edit::write(&config, &before, &text)
        })
    }
}

/// `value` with every object's keys sorted, as Codex's canonical form has them (this crate's maps keep the order
/// they were made in).
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), canonical(&map[k]))).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

/// `text` with the TOML table under `header` replaced by `body` (up to the next table), or `body` added at the end.
fn with_section(text: &str, header: &str, body: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // Codex may quote the name another way.
    let table = header.parse::<toml::Table>().ok();
    let same = |line: &str| {
        line.trim_end() == header
            || line.trim_start().starts_with('[') && table.is_some() && line.parse::<toml::Table>().ok() == table
    };
    let Some(start) = lines.iter().position(|l| same(l)) else {
        let mut out = text.trim_end_matches('\n').to_string();
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(body);
        return out;
    };
    let end =
        lines[start + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| start + 1 + i);
    let mut out: String = lines[..start].concat();
    out.push_str(body);
    if end < lines.len() {
        out.push('\n');
        out.push_str(&lines[end..].concat());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_shared_command_does_nothing_outside_duolo() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("it's duolo");
        std::fs::write(&program, "#!/bin/sh\necho \"ran $1\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let command = shared_command(&program, false);
        assert!(is_ours(&command));
        let run = |env: Option<&str>, program_there: bool| {
            if !program_there {
                let _ = std::fs::remove_file(&program);
            }
            let mut sh = duolo_core::process::command("sh");
            sh.args(["-c", &command]).env_remove(duolo_core::hook::HOOK_DIR_ENV);
            if let Some(dir) = env {
                sh.env(duolo_core::hook::HOOK_DIR_ENV, dir);
            }
            let out = sh.stdin(std::process::Stdio::null()).output().unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
        };
        assert_eq!(run(Some("/x"), true), (true, "ran __hook".to_string()));
        assert_eq!(run(None, true), (true, String::new()));
        assert_eq!(run(Some("/x"), false), (true, String::new()), "the program has gone");
    }

    #[test]
    fn hooks_merge_into_the_agents_file_keeping_the_users() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hooks.json");
        let user =
            json!({"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "guard.sh"}]}]}, "other": 1});
        std::fs::write(&file, user.to_string()).unwrap();
        let mine = claude::Claude.hooks(&format!("{MARK} old"), &[("PreToolUse", Some("ask")), ("Stop", None)]);
        let placed = install_json(&file, &mine).unwrap();
        assert_eq!(
            placed.iter().map(|p| (p.event.as_str(), p.group)).collect::<Vec<_>>(),
            [("PreToolUse", 1), ("Stop", 0)]
        );
        let newer = claude::Claude.hooks(&format!("{MARK} new"), &[("PreToolUse", Some("ask"))]);
        assert_eq!(install_json(&file, &newer).unwrap()[0].group, 1, "written over in place");
        let config: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let pre = config["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!((pre.len(), pre[0]["hooks"][0]["command"].as_str()), (2, Some("guard.sh")));
        assert_eq!(pre[1]["hooks"][0]["command"], format!("{MARK} new"));
        assert_eq!(config["other"], 1);
        let kept: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("hooks.json.duolo-backup")).unwrap())
                .unwrap();
        assert_eq!(kept, user, "the file as it was is kept");

        let mixed =
            json!({"hooks":{"PreToolUse":[{"hooks":[{"command": format!("{MARK} old")}, {"command":"mine"}]}]}})
                .to_string();
        std::fs::write(&file, &mixed).unwrap();
        assert!(install_json(&file, &newer).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), mixed);
        std::fs::write(&file, "{ not json").unwrap();
        assert!(install_json(&file, &newer).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json", "left alone");
    }

    /// The hash Codex 0.177 itself recorded for a hook the user approved (Orca's, in a real `config.toml`).
    #[test]
    fn codex_approvals_hash_as_codex_does() {
        let command = ": orca-agent-hook-form=2; if [ -n \"${ORCA_PANE_KEY-}\" ] && [ -n \"${ORCA_AGENT_HOOK_ROOT-}\" ] && [ -f \"${ORCA_AGENT_HOOK_ROOT-}/agent-hooks/codex-hook.sh\" ]; then /bin/sh \"${ORCA_AGENT_HOOK_ROOT-}/agent-hooks/codex-hook.sh\" || :; elif [ -z \"${ORCA_AGENT_HOOK_ROOT-}\" ] && [ -n \"${ORCA_PANE_KEY-}\" ] && [ -n \"${ORCA_AGENT_HOOK_PORT-}\" ] && [ -f \"${HOME-}/.orca/agent-hooks/codex-hook.sh\" ]; then /bin/sh \"${HOME-}/.orca/agent-hooks/codex-hook.sh\" || :; else { command -p cat 2>/dev/null || cat; } >/dev/null 2>&1 || :; fi";
        let entry = json!({"hooks": [{"type": "command", "command": command, "timeout": 10, "statusMessage": "Reporting status to Orca"}]});
        assert_eq!(CodexApproval::label("SessionStart"), "session_start");
        assert_eq!(
            CodexApproval::hash("session_start", &entry),
            "sha256:94b4d1a902ec6b5098ba63efae732f362d7348f600f2a83a4a710ea7db4a5545"
        );
    }

    #[test]
    fn codex_approvals_are_recorded_once_and_rewritten_in_place() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.toml");
        std::fs::write(&config, "model = \"m\"\n\n[projects.\"/a\"]\ntrust_level = \"trusted\"\n").unwrap();
        let file = home.path().join("hooks.json");
        let place = |command: &str| Placed {
            event: "PreToolUse".into(),
            group: 1,
            handler: 0,
            entry: json!({"matcher": "ask", "hooks": [{"type": "command", "command": command, "timeout": 10}]}),
        };
        let original = std::fs::read_to_string(&config).unwrap();
        CodexApproval.approve(home.path(), &file, None, &[place("a")]).unwrap();
        let first = std::fs::read_to_string(&config).unwrap();
        CodexApproval.approve(home.path(), &file, None, &[place("a")]).unwrap();
        assert_eq!(std::fs::read_to_string(&config).unwrap(), first, "once");
        CodexApproval.approve(home.path(), &file, None, &[place("b")]).unwrap();
        assert_eq!(std::fs::read_to_string(home.path().join("config.toml.duolo-backup")).unwrap(), original);
        let text = std::fs::read_to_string(&config).unwrap();
        let table: toml::Table = text.parse().unwrap();
        let real = duolo_core::paths::real(home.path()).unwrap().join("hooks.json").display().to_string();
        let state = &table["hooks"]["state"][&format!("{real}:pre_tool_use:1:0")];
        assert_eq!(
            state["trusted_hash"].as_str(),
            Some(CodexApproval::hash("pre_tool_use", &place("b").entry).as_str())
        );
        assert_eq!(text.matches("[hooks.state.").count(), 1, "rewritten in place");
        assert_eq!(table["projects"]["/a"]["trust_level"].as_str(), Some("trusted"));
    }

    /// TRAE CLI keeps hooks.json in a folder below its config; it ran hooks approved this way (0.225.0).
    #[test]
    fn approvals_go_in_the_file_the_plugin_names() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("cli");
        std::fs::create_dir(&folder).unwrap();
        let entry = json!({"hooks": [{"type": "command", "command": "a", "timeout": 10}]});
        let placed = [Placed { event: "SessionStart".into(), group: 0, handler: 0, entry }];
        let record = folder.join("../agent.toml");
        CodexApproval.approve(&folder, &folder.join("hooks.json"), Some(&record), &placed).unwrap();
        let table: toml::Table = std::fs::read_to_string(home.path().join("agent.toml")).unwrap().parse().unwrap();
        let file = duolo_core::paths::real(&folder).unwrap().join("hooks.json").display().to_string();
        assert_eq!(table["hooks"]["state"][&format!("{file}:session_start:0:0")]["enabled"].as_bool(), Some(true));
        assert!(!folder.join("config.toml").exists());
    }

    #[test]
    fn a_hook_command_for_any_windows_shell_starts_with_no_quote() {
        let command = |program: &str| any_windows_shell(program, Some(r"D:\Windows"));
        assert_eq!(command(r"C:\Users\用户\Duolo\Duolo.exe"), r"C:\Users\用户\Duolo\Duolo.exe __hook");
        for folder in ["Jo Smith", "R&D", "a(1)", "it's"] {
            let program = format!(r"C:\Users\{folder}\Duolo.exe");
            let through = format!(r#"D:\Windows\System32\cmd.exe --% /d /v:off /c @"{program}" __hook"#);
            assert_eq!(command(&program), through);
        }
        assert!(any_windows_shell(r"C:\a b", None).starts_with(r"C:\Windows\System32\cmd.exe "));
    }

    #[test]
    fn a_toml_section_is_replaced_up_to_the_next() {
        let text = "a = 1\n\n[x]\nk = 1\n\n[y]\nz = 2\n";
        assert_eq!(with_section(text, "[x]", "[x]\nk = 2\n"), "a = 1\n\n[x]\nk = 2\n\n[y]\nz = 2\n");
        assert_eq!(with_section(text, "[w]", "[w]\n"), "a = 1\n\n[x]\nk = 1\n\n[y]\nz = 2\n\n[w]\n");
        assert_eq!(with_section("", "[w]", "[w]\n"), "[w]\n");
        // As Codex may have written it when the user approved the hooks there.
        let theirs = "[s.\"C:\\\\a\"]\nk = 1\n";
        assert_eq!(with_section(theirs, r"[s.'C:\a']", "[s.'C:\\a']\nk = 2\n"), "[s.'C:\\a']\nk = 2\n");
    }
}
