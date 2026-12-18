//! Actions the layers above the engine give the dispatch bot (docs/dispatch-bot.md). The engine doesn't know the
//! plugin host, so these are added wherever an engine is opened: `plugin.install` with [`register`], and plugins'
//! `bot_tools` as an action source ([`tools_source`]): the command line runs them through a host started for the
//! call, the desktop app through its own.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use duolo_core::{t, tf, Paths, Risk, State, UserError};
use duolo_engine::actions::{Action, Described};
use duolo_engine::Engine;
use serde::Deserialize;
use serde_json::Value;

pub use duolo_host::bot_tools::{tools_source, ToolRunner};

/// Adds the host's actions to `engine`.
pub fn register(engine: &mut Engine) {
    engine.add_action(Arc::new(InstallPlugin));
}

type CachedTools = Option<(Option<std::time::SystemTime>, Vec<duolo_plugin_host::bot_tools::BotTool>)>;

/// The command line's tools: cached per data folder until `plugins.json` changes, each run in a host started for it.
pub(crate) fn register_cli_tools(engine: &mut Engine, paths: &Paths) {
    let cached: Arc<Mutex<CachedTools>> = Arc::default();
    let registry_paths = paths.clone();
    let list = move || {
        let stamp = std::fs::metadata(registry_paths.plugin_state_file()).and_then(|m| m.modified()).ok();
        let mut guard = cached.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((prev_stamp, tools)) = guard.as_ref() {
            if *prev_stamp == stamp {
                return tools.clone();
            }
        }
        let tools =
            duolo_plugin_host::bot_tools::list(&duolo_plugin_host::Registry::load(&registry_paths, crate::builtins()));
        *guard = Some((stamp, tools.clone()));
        tools
    };
    let paths = paths.clone();
    let keychain_home = keychain_home_for(&paths);
    let run: ToolRunner = Arc::new(move |plugin: &str, tool: &str, params: Value| {
        let options = duolo_plugin_host::HostOptions {
            schedules: false,
            natives: duolo_builtins::natives(),
            builtins: crate::builtins().clone(),
            secrets: Arc::new(duolo_plugin_host::secrets::Keychain::for_home(keychain_home.clone())),
            ..Default::default()
        };
        let host = duolo_plugin_host::Host::start(paths.clone(), Arc::new(crate::plugin::CliDesk), options);
        let result = host.run_bot_tool(plugin, tool, params);
        host.shutdown();
        result.map_err(|e| e.into_user_error().into())
    });
    engine.add_action_source(tools_source(list, run));
}

fn keychain_home_for(paths: &Paths) -> Option<std::path::PathBuf> {
    let default_home = duolo_core::process::home_dir();
    if !default_home.as_os_str().is_empty() && paths.root() == default_home.join(".duolo") {
        None
    } else {
        Some(paths.root().to_path_buf())
    }
}

/// Installs a plugin from a catalog or a git repository. It leaves this computer and runs someone else's code,
/// so it is `external`; a plugin that runs code is installed off, and the user turns it on after seeing what it
/// asks for.
struct InstallPlugin;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallParams {
    /// A catalog plugin's id.
    id: Option<String>,
    /// Or a git repository.
    repo: Option<String>,
    /// The tag, branch or commit of `repo`.
    rev: Option<String>,
}

impl InstallParams {
    fn read(params: &Value) -> Result<Self> {
        let invalid = |detail: String| UserError::ActionInvalid { kind: "plugin.install".into(), detail };
        let read: Self = serde_json::from_value(params.clone()).map_err(|e| invalid(e.to_string()))?;
        match (&read.id, &read.repo) {
            (Some(id), None) if duolo_plugin_api::manifest::valid_plugin_id(id) && read.rev.is_none() => Ok(read),
            (None, Some(repo)) if !repo.trim().is_empty() && !repo.starts_with('-') => Ok(read),
            _ => {
                Err(invalid("give either a catalog \"id\" or a git \"repo\" (with an optional \"rev\")".into()).into())
            }
        }
    }
}

impl Action for InstallPlugin {
    fn kind(&self) -> &str {
        "plugin.install"
    }

    fn risk(&self) -> Risk {
        Risk::External
    }

    fn guide(&self) -> &str {
        "install a plugin. Params: {\"id\": \"<plugin id>\"} for one from the plugin catalog (find it with \
`duolo plugin search <words>`, which prints ids, descriptions and what each asks for), or {\"repo\": \"<git url>\", \
\"rev\": \"<tag or commit>\"} for one that isn't listed (not reviewed; say so in the reason). Prefer catalog plugins. A \
plugin that runs code is installed off: tell the user to turn it on in Settings → Plugins, where they see what it may do."
    }

    fn check(&self, _engine: &Engine, params: &Value) -> Result<()> {
        InstallParams::read(params).map(|_| ())
    }

    fn describe(&self, _state: &State, params: &Value) -> Described {
        let Ok(read) = InstallParams::read(params) else { return Described::default() };
        match (read.id, read.repo) {
            (Some(id), _) => Described {
                title: tf("action.pluginInstallTitle", &[("name", &id)]),
                detail: t("action.pluginInstallCatalog"),
                task: None,
            },
            (None, Some(repo)) => {
                let at = read.rev.map(|r| format!("{repo}#{r}")).unwrap_or(repo.clone());
                Described {
                    title: tf("action.pluginInstallTitle", &[("name", &repo)]),
                    detail: tf("action.pluginInstallRepo", &[("repo", &at)]),
                    task: None,
                }
            }
            (None, None) => Described::default(),
        }
    }

    fn run(&self, engine: &Mutex<Engine>, params: &Value) -> Result<String> {
        let read = InstallParams::read(params)?;
        // Downloads: only the paths are taken under the lock.
        let paths = engine.lock().unwrap_or_else(|p| p.into_inner()).paths().clone();
        let installed = match (read.id, read.repo) {
            (Some(id), _) => duolo_plugin_host::catalog::install(&paths, &crate::plugin::catalogs(&paths, false), &id)?,
            (None, Some(repo)) => duolo_plugin_host::install::install(&paths, &repo, read.rev.as_deref(), None)?,
            (None, None) => unreachable!("checked by InstallParams::read"),
        };
        let key = if installed.needs_consent { "action.pluginInstalledOff" } else { "action.pluginInstalled" };
        Ok(tf(key, &[("name", &installed.name), ("id", &installed.id), ("version", &installed.version)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn params_are_a_catalog_id_or_a_repository() {
        for ok in [json!({"id": "acme.feishu"}), json!({"repo": "https://x/y.git", "rev": "v1"})] {
            assert!(InstallParams::read(&ok).is_ok(), "{ok}");
        }
        for bad in [
            json!({}),
            json!({"id": "acme.feishu", "repo": "https://x/y.git"}),
            json!({"id": "not an id"}),
            json!({"id": "acme.feishu", "rev": "v1"}),
            json!({"repo": "--upload-pack=x"}),
            json!({"repo": "https://x/y.git", "extra": 1}),
        ] {
            let err = InstallParams::read(&bad).unwrap_err();
            assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("actionInvalid"), "{bad}");
        }
    }
}
