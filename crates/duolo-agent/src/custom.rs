//! Agents the user adds in Settings → Agents: any command-line agent Duolo has no adapter for, and any ACP agent
//! (typed in, or from the ACP Registry). Written as an ordinary user plugin (`~/.duolo/agents/<id>/agent.toml`,
//! docs/agents.md), so it works like one: a basic adapter that starts the command, hands it the first message
//! and, when given, the arguments that stop it asking; with an ACP command it also runs in chat mode, and with
//! only that, only in chat mode.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use duolo_core::settings::split_args;
use duolo_core::UserError;
use serde::Deserialize;

use crate::manifest::{Manifest, PromptVia};

/// Where removed agents are kept (a folder without `agent.toml`, so it is not read as a plugin).
const REMOVED: &str = ".removed";

/// What the user fills in.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomAgent {
    pub name: String,
    /// The command line that opens its terminal interface, e.g. `zcode --tui`: the program, then arguments
    /// (quotes group words). Empty for an agent that only speaks ACP.
    #[serde(default)]
    pub command: String,
    pub prompt: PromptVia,
    /// For [`PromptVia::Flag`]: the option the first message follows, e.g. `--prompt=`.
    #[serde(default)]
    pub prompt_flag: String,
    /// The arguments that make it ask for nothing (`--yolo`); empty when it has none.
    #[serde(default)]
    pub full_access: String,
    /// The command line of its ACP server (`zcode acp`), for chat mode; empty when it has none.
    #[serde(default)]
    pub acp: String,
}

impl CustomAgent {
    /// What to write, or [`UserError::CustomAgentIncomplete`] when it can't start: no name, no command at all, a
    /// quote left open, or no option for the first message to follow.
    pub fn to_new(&self) -> Result<NewAgent, UserError> {
        let words = |line: &str| split_args(line).filter(|w| w.first().is_none_or(|p| !p.trim().is_empty()));
        let (Some(terminal), Some(acp)) = (words(&self.command), words(&self.acp)) else {
            return Err(UserError::CustomAgentIncomplete);
        };
        let flag = self.prompt_flag.trim();
        let flagless = !terminal.is_empty() && self.prompt == PromptVia::Flag && flag.is_empty();
        if self.name.trim().is_empty() || (terminal.is_empty() && acp.is_empty()) || flagless {
            return Err(UserError::CustomAgentIncomplete);
        }
        let full = split_args(&self.full_access).ok_or(UserError::CustomAgentIncomplete)?;
        Ok(NewAgent {
            name: self.name.trim().into(),
            terminal: (!terminal.is_empty()).then_some(terminal),
            prompt: self.prompt,
            // A long option takes its value after `=`: `--prompt` alone would run into the message.
            prompt_flag: if flag.starts_with("--") && !flag.ends_with('=') { format!("{flag}=") } else { flag.into() },
            full,
            acp: (!acp.is_empty()).then_some(acp),
            ..NewAgent::default()
        })
    }
}

/// An agent to write as a plugin.
#[derive(Debug, Clone, Default)]
pub struct NewAgent {
    pub name: String,
    /// The program and arguments of its terminal interface; None when it only speaks ACP.
    pub terminal: Option<Vec<String>>,
    pub prompt: PromptVia,
    pub prompt_flag: String,
    /// The arguments that make it ask for nothing in the terminal.
    pub full: Vec<String>,
    /// The program and arguments of its ACP server, for chat mode.
    pub acp: Option<Vec<String>>,
    /// Variables its ACP server needs.
    pub acp_env: BTreeMap<String, String>,
    /// Its id in the ACP Registry.
    pub registry: Option<String>,
    /// How to install it again when its program is missing.
    pub install: Option<String>,
    /// A monochrome SVG.
    pub icon: Option<String>,
}

/// Writes the agent into `dir` (`~/.duolo/agents`) under an id made from `id_hint` (or its name) that `taken`
/// says is free and no removed agent had, and returns that id.
pub fn add(dir: &Path, agent: &NewAgent, id_hint: Option<&str>, taken: impl Fn(&str) -> bool) -> Result<String> {
    let base = slug(id_hint.unwrap_or(&agent.name));
    let id = (1..)
        .map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") })
        .find(|id| !taken(id) && !dir.join(id).exists() && !was_removed(dir, id))
        .expect("some id is free");
    let text = toml::to_string(&manifest(&id, agent))?;
    // What is written must read back as a plugin, or it would only show up as a mistake at the next start.
    Manifest::parse(&text)?;
    let folder = dir.join(&id);
    std::fs::create_dir_all(&folder).with_context(|| format!("cannot create {}", folder.display()))?;
    if let Some(icon) = &agent.icon {
        std::fs::write(folder.join("icon.svg"), icon)?;
    }
    let temp = folder.join("agent.toml.tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, folder.join("agent.toml"))?;
    Ok(id)
}

fn manifest(id: &str, agent: &NewAgent) -> toml::Table {
    let mut table = toml::Table::new();
    table.insert("schema".into(), crate::manifest::SCHEMA.into());
    table.insert("id".into(), id.into());
    table.insert("name".into(), agent.name.clone().into());
    let program = agent.terminal.as_ref().or(agent.acp.as_ref()).and_then(|w| w.first()).cloned().unwrap_or_default();
    table.insert("command".into(), program.clone().into());
    // Only those written here are offered for removal in Settings.
    table.insert("added_in_settings".into(), true.into());
    if let Some(install) = &agent.install {
        let mut section = toml::Table::new();
        section.insert("default".into(), install.clone().into());
        table.insert("install".into(), section.into());
    }
    if let Some(words) = &agent.terminal {
        let mut start = toml::Table::new();
        if words.len() > 1 {
            start.insert("args".into(), words[1..].to_vec().into());
        }
        let prompt = match agent.prompt {
            PromptVia::Argument => "argument",
            PromptVia::Flag => "flag",
            PromptVia::Paste => "paste",
        };
        start.insert("prompt".into(), prompt.into());
        if agent.prompt == PromptVia::Flag {
            start.insert("prompt_flag".into(), agent.prompt_flag.clone().into());
        }
        table.insert("start".into(), start.into());
        if !agent.full.is_empty() {
            let mut permissions = toml::Table::new();
            permissions.insert("full".into(), agent.full.clone().into());
            table.insert("permissions".into(), permissions.into());
        }
    }
    if let Some(words) = &agent.acp {
        let mut chat = toml::Table::new();
        chat.insert("protocol".into(), "acp".into());
        if words[0] != program {
            chat.insert("command".into(), words[0].clone().into());
        }
        if agent.terminal.is_none() {
            chat.insert("only".into(), true.into());
        } else {
            // Duolo knows nothing of its terminal's sessions: a conversation begun there stays there, instead of
            // the terminal stopping for a chat that can't pick it up.
            chat.insert("continues_terminal".into(), false.into());
        }
        if words.len() > 1 {
            chat.insert("args".into(), words[1..].to_vec().into());
        }
        if !agent.acp_env.is_empty() {
            let env: toml::Table = agent.acp_env.iter().map(|(k, v)| (k.clone(), v.clone().into())).collect();
            chat.insert("env".into(), env.into());
        }
        if let Some(registry) = &agent.registry {
            chat.insert("registry".into(), registry.clone().into());
        }
        table.insert("chat".into(), chat.into());
    }
    table
}

/// Removes an agent added in Settings: its folder moves to `dir/.removed/`, not deleted, so nothing the user
/// wrote into it is lost. Tasks that used it keep their record and show its id, which is not given out again.
pub fn remove(dir: &Path, id: &str) -> Result<PathBuf> {
    // Ids written here are made by `slug`: a folder right in `dir`, never one a path leads to.
    let folder = slug(id) == id;
    let read = || Manifest::parse(&std::fs::read_to_string(dir.join(id).join("agent.toml"))?);
    let written = folder && read().is_ok_and(|manifest| manifest.added_in_settings);
    if !written {
        return Err(UserError::AgentNotRemovable { kind: id.into() }.into());
    }
    let kept = dir.join(REMOVED);
    std::fs::create_dir_all(&kept)?;
    let to = (1..).map(|n| kept.join(format!("{id}-{n}"))).find(|p| !p.exists()).expect("some name is free");
    std::fs::rename(dir.join(id), &to)?;
    Ok(to)
}

/// An agent with this id was removed: its tasks and settings would pass to a new one of the same id.
fn was_removed(dir: &Path, id: &str) -> bool {
    std::fs::read_dir(dir.join(REMOVED)).into_iter().flatten().flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        name.strip_prefix(id).and_then(|rest| rest.strip_prefix('-')).is_some_and(|n| n.parse::<u32>().is_ok())
    })
}

/// An id from a name: lowercase letters, digits and dashes (`My Agent` → `my-agent`).
fn slug(name: &str) -> String {
    let mut id = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c);
        } else if !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_matches('-');
    if id.is_empty() {
        "agent".into()
    } else {
        id.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str, command: &str, prompt: PromptVia) -> CustomAgent {
        CustomAgent {
            name: name.into(),
            command: command.into(),
            prompt,
            prompt_flag: String::new(),
            full_access: String::new(),
            acp: String::new(),
        }
    }

    fn add_custom(dir: &Path, agent: &CustomAgent, taken: impl Fn(&str) -> bool) -> String {
        add(dir, &agent.to_new().unwrap(), None, taken).unwrap()
    }

    fn load(dir: &Path, id: &str) -> crate::Plugin {
        let (registry, problems) = crate::Registry::load(&duolo_core::Config::default(), dir);
        assert!(problems.is_empty(), "{problems:?}");
        registry.get(&duolo_core::AgentKind(id.into())).unwrap().clone()
    }

    fn launch(plugin: &crate::Plugin, prompt: &str) -> crate::Launch {
        plugin.launch(crate::Start {
            role: duolo_core::AgentRole::Writer,
            resume: false,
            session: None,
            hooks: None,
            prompt: Some(prompt),
            instructions: None,
            instructions_by_file: None,
            permission: duolo_core::Permission::Full,
            args: &[],
            model: None,
        })
    }

    #[test]
    fn written_as_a_plugin_the_registry_reads() {
        let dir = tempfile::tempdir().unwrap();
        let mut zcode = agent("ZCode", "zcode --tui", PromptVia::Paste);
        zcode.full_access = "--mode yolo".into();
        let id = add_custom(dir.path(), &zcode, |_| false);
        assert_eq!(id, "zcode");
        let plugin = load(dir.path(), &id);
        assert_eq!((plugin.name(), plugin.command()), ("ZCode", "zcode"));
        assert!(plugin.is_custom() && plugin.chat().is_none());
        let launch = launch(&plugin, "fix it");
        assert_eq!(launch.args, ["--tui", "--mode", "yolo"]);
        assert_eq!(launch.paste.as_deref(), Some("fix it"));
    }

    #[test]
    fn an_acp_command_adds_chat_mode_and_alone_makes_it_chat_only() {
        let dir = tempfile::tempdir().unwrap();
        let mut both = agent("Vibe", "vibe", PromptVia::Paste);
        both.acp = "vibe-acp".into();
        let plugin = load(dir.path(), &add_custom(dir.path(), &both, |_| false));
        let chat = plugin.chat().unwrap();
        assert_eq!((chat.protocol.as_str(), chat.program.as_str()), ("acp", "vibe-acp"));
        assert!(!plugin.chat_only());
        assert!(plugin.reviews(), "in a terminal");
        assert!(!plugin.chat_continues_terminal(), "its terminal's sessions are unknown");

        let mut only = agent("Junie", "", PromptVia::Paste);
        only.acp = "\"/Apps/Junie/junie\" --acp=true".into();
        let plugin = load(dir.path(), &add_custom(dir.path(), &only, |_| false));
        assert!(plugin.chat_only());
        assert!(!plugin.reviews(), "no terminal to review in");
        assert_eq!(plugin.command(), "/Apps/Junie/junie");
        let chat = plugin.chat().unwrap();
        assert_eq!(
            (chat.program.as_str(), chat.args.as_slice()),
            ("/Apps/Junie/junie", ["--acp=true".to_string()].as_slice())
        );
    }

    #[test]
    fn ids_do_not_replace_another_agent() {
        let dir = tempfile::tempdir().unwrap();
        let taken = |id: &str| id == "claude";
        assert_eq!(add_custom(dir.path(), &agent("Claude", "my-claude", PromptVia::Argument), taken), "claude-2");
        assert_eq!(add_custom(dir.path(), &agent("Claude", "my-claude", PromptVia::Argument), taken), "claude-3");
        assert_eq!(add_custom(dir.path(), &agent("我的 Agent", "x", PromptVia::Argument), taken), "agent");
    }

    #[test]
    fn what_cannot_start_is_refused() {
        let incomplete = |a: CustomAgent| matches!(a.to_new(), Err(UserError::CustomAgentIncomplete));
        assert!(incomplete(agent(" ", "x", PromptVia::Argument)));
        assert!(incomplete(agent("X", "  ", PromptVia::Argument)), "no command at all");
        assert!(incomplete(agent("X", "\"\"", PromptVia::Argument)), "an empty program");
        assert!(incomplete(agent("X", "\"my agent", PromptVia::Argument)), "a quote left open");
        assert!(incomplete(agent("X", "x", PromptVia::Flag)), "no option for the message");
        let mut acp_only = agent("X", "", PromptVia::Flag);
        acp_only.acp = "x acp".into();
        assert!(acp_only.to_new().is_ok(), "chat only needs no option for a first message in the terminal");
    }

    #[test]
    fn a_long_option_takes_the_message_after_an_equals_sign() {
        let dir = tempfile::tempdir().unwrap();
        let mut mine = agent("Mine", "\"/Apps/My Agent/bin/agent\" --tui", PromptVia::Flag);
        mine.prompt_flag = "--prompt".into();
        mine.full_access = "--allow '*'".into();
        let plugin = load(dir.path(), &add_custom(dir.path(), &mine, |_| false));
        assert_eq!(plugin.command(), "/Apps/My Agent/bin/agent");
        assert_eq!(launch(&plugin, "fix it").args, ["--tui", "--allow", "*", "--prompt=fix it"]);
    }

    #[test]
    fn removing_keeps_the_folder_aside_and_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let id = add_custom(dir.path(), &agent("Mine", "mine", PromptVia::Paste), |_| false);
        let kept = remove(dir.path(), &id).unwrap();
        assert!(kept.join("agent.toml").is_file() && !dir.path().join(&id).exists());
        let (registry, problems) = crate::Registry::load(&duolo_core::Config::default(), dir.path());
        assert!(problems.is_empty() && registry.get(&duolo_core::AgentKind(id.clone())).is_err());
        // Its tasks and settings stay its own: another agent of that name gets another id.
        assert_eq!(add_custom(dir.path(), &agent("Mine", "mine2", PromptVia::Paste), |_| false), "mine-2");
        // Only what was added in Settings goes: a plugin the user wrote stays.
        std::fs::create_dir(dir.path().join("own")).unwrap();
        std::fs::write(
            dir.path().join("own/agent.toml"),
            "schema = 1\nid = \"own\"\nname = \"Own\"\ncommand = \"own\"\n",
        )
        .unwrap();
        let err = remove(dir.path(), "own").unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::AgentNotRemovable { kind: "own".into() }));
        // Nor one a path leads to, though written here.
        let inner = dir.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        let id = add_custom(&inner, &agent("Elsewhere", "elsewhere", PromptVia::Paste), |_| false);
        for path in
            [format!("inner/{id}"), format!("../{}/inner/{id}", dir.path().file_name().unwrap().to_string_lossy())]
        {
            assert!(remove(dir.path(), &path).is_err(), "{path}");
        }
        assert!(inner.join(&id).join("agent.toml").is_file());
    }
}
