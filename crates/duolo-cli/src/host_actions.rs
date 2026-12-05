//! Actions the layers above the engine give the dispatch bot (docs/dispatch-bot.md). The engine doesn't know the
//! plugin host, so these are added with `Engine::add_action` wherever an engine is opened: the command line here,
//! the desktop app through [`register`].

use std::sync::{Arc, Mutex};

use anyhow::Result;
use duolo_core::{t, tf, Risk, State, UserError};
use duolo_engine::actions::{Action, Described};
use duolo_engine::Engine;
use serde::Deserialize;
use serde_json::Value;

/// Adds the host's actions to `engine`.
pub fn register(engine: &mut Engine) {
    engine.add_action(Arc::new(InstallPlugin));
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
