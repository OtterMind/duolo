//! Installing plugins into `~/.duolo/plugins/<id>/` from a folder or a git repository, and removing them
//! (docs/plugin-design.md, "Installing and distributing").
//!
//! Installing only copies a checked folder in and records where it came from. It never turns anything on: a
//! plugin that runs code waits for the user to agree to what it asks for (the consent dialog, `duolo plugin
//! enable`), exactly like one copied in by hand. An update that asks for nothing new keeps the earlier agreement.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use duolo_core::{Paths, UserError};
use duolo_plugin_api::{check, Capability, Execution, Problem};
use serde::{Deserialize, Serialize};

use crate::state::PluginState;

/// Where an installed plugin came from, kept in its [`crate::StateEntry`] so it can be updated and shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Source {
    /// A git URL, or the folder it was copied from.
    pub url: String,
    /// The tag, branch or commit asked for; `None` is the default branch.
    pub rev: Option<String>,
    /// The commit installed; `None` when copied from a folder that isn't a clone.
    pub commit: Option<String>,
    /// The catalog listing it, when installed from one.
    pub catalog: Option<String>,
}

/// What [`install`] put in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    /// It replaced an installed copy with the same id.
    pub replaced: bool,
    /// Runs code and the user hasn't agreed to what it asks for now: it stays off until they do.
    pub needs_consent: bool,
    pub capabilities: Vec<Capability>,
}

/// Splits `url#rev` (the form `duolo plugin add` takes).
pub fn parse_location(text: &str) -> (&str, Option<&str>) {
    match text.rsplit_once('#') {
        Some((url, rev)) if !url.is_empty() && !rev.is_empty() => (url, Some(rev)),
        _ => (text, None),
    }
}

/// Installs from a local folder or a git URL (`rev`: tag, branch or commit). Downloads, so never call it
/// while holding a lock.
pub fn install(paths: &Paths, location: &str, rev: Option<&str>, catalog: Option<&str>) -> Result<Installed> {
    let local = Path::new(location);
    if rev.is_none() && local.is_dir() {
        let url = std::fs::canonicalize(local).unwrap_or_else(|_| local.to_path_buf());
        let source = Source { url: url.display().to_string(), catalog: catalog.map(Into::into), ..Source::default() };
        return install_dir(paths, local, source);
    }
    let staging = staging_dir(paths)?;
    let clone = staging.path().join("src");
    let commit = duolo_git::clone_at(location, rev, &clone).map_err(|err| {
        // What git said is the useful part; the command line it ran is not.
        let detail = match err.downcast_ref::<UserError>() {
            Some(UserError::GitFailed { detail, .. }) => detail.clone(),
            _ => duolo_core::error::describe(&err),
        };
        UserError::PluginFetchFailed { location: location.into(), detail }
    })?;
    let source = Source {
        url: location.into(),
        rev: rev.map(Into::into),
        commit: Some(commit),
        catalog: catalog.map(Into::into),
    };
    install_dir(paths, &clone, source)
}

/// A scratch folder next to the installed plugins, so moving the result into place is a rename on one disk.
fn staging_dir(paths: &Paths) -> Result<tempfile::TempDir> {
    let root = paths.plugins();
    std::fs::create_dir_all(&root).with_context(|| format!("cannot create {}", root.display()))?;
    Ok(tempfile::Builder::new().prefix(".installing-").tempdir_in(&root)?)
}

/// Checks `dir`, copies it to `~/.duolo/plugins/<id>/` (replacing an installed copy) and records `source`.
pub fn install_dir(paths: &Paths, dir: &Path, source: Source) -> Result<Installed> {
    let checked = check(dir, false);
    let invalid = |detail: String| UserError::PluginSourceInvalid { location: source.url.clone(), detail };
    let errors: Vec<String> = checked.problems.iter().filter(|p| p.is_error()).map(Problem::message).collect();
    let manifest = match checked.manifest {
        Some(manifest) if errors.is_empty() => manifest,
        _ => return Err(invalid(errors.join("; ")).into()),
    };
    let root = paths.plugins();
    let target = root.join(&manifest.id);
    let staging = staging_dir(paths)?;
    let copy = staging.path().join(&manifest.id);
    copy_plugin(dir, &copy)?;
    // The rules for installed folders (named after the id) only hold once it has that name.
    let errors: Vec<String> =
        check(&copy, true).problems.iter().filter(|p| p.is_error()).map(Problem::message).collect();
    if !errors.is_empty() {
        return Err(invalid(errors.join("; ")).into());
    }
    let replaced = target.exists();
    if replaced {
        // Moved aside first and removed only once the new copy is in place, so a failure never leaves neither.
        let old = staging.path().join("previous");
        std::fs::rename(&target, &old).with_context(|| format!("cannot replace {}", target.display()))?;
        if let Err(err) = std::fs::rename(&copy, &target) {
            let _ = std::fs::rename(&old, &target);
            return Err(err).with_context(|| format!("cannot install into {}", target.display()));
        }
    } else {
        std::fs::rename(&copy, &target).with_context(|| format!("cannot install into {}", target.display()))?;
    }
    let state_file = paths.plugin_state_file();
    let agreed = PluginState::update(&state_file, |s| {
        let entry = s.plugins.entry(manifest.id.clone()).or_default();
        entry.source = Some(source);
        entry.fingerprint.clone()
    })?;
    let needs_consent =
        manifest.execution != Execution::Data && agreed.as_deref() != Some(crate::fingerprint(&manifest).as_str());
    Ok(Installed {
        id: manifest.id,
        name: manifest.name,
        version: manifest.version,
        replaced,
        needs_consent,
        capabilities: manifest.capabilities,
    })
}

/// Copies a plugin folder, leaving out what is never part of a plugin: version control and installed
/// dependencies (a plugin ships what it runs). Symlinks are not followed, so a plugin can't pull in files
/// from elsewhere on the computer.
fn copy_plugin(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_str(), Some(".git" | "node_modules")) {
            continue;
        }
        let kind = entry.file_type()?;
        let dest = to.join(&name);
        if kind.is_dir() {
            copy_plugin(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest).with_context(|| format!("cannot copy {}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Removes an installed plugin and what the user agreed to for it; installing it again asks again. Its data
/// (`~/.duolo/plugins-data/<id>/`) is kept, as when it is turned off. Built-in plugins and folders in
/// development can't be removed here.
pub fn remove(paths: &Paths, id: &str) -> Result<PathBuf> {
    let dir = paths.plugins().join(id);
    let installed =
        duolo_plugin_api::manifest::valid_plugin_id(id) && dir.join(duolo_plugin_api::MANIFEST_FILE).is_file();
    if !installed {
        return Err(UserError::PluginNotInstalled { plugin: id.into() }.into());
    }
    let staging = staging_dir(paths)?;
    std::fs::rename(&dir, staging.path().join(id)).with_context(|| format!("cannot remove {}", dir.display()))?;
    PluginState::update(&paths.plugin_state_file(), |s| s.plugins.remove(id))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{test_builtins, Consent, Registry};

    const PROGRAM: &str = "schema = 1\nid = \"acme.feishu\"\nname = \"Feishu\"\nversion = \"0.1.0\"\n\
        execution = \"program\"\ncapabilities = [\"notify\"]\n[main]\ncommand = \"node\"\nargs = [\"main.mjs\"]\n";

    fn plugin_folder(root: &Path, manifest: &str) -> PathBuf {
        let dir = root.join("work");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(duolo_plugin_api::MANIFEST_FILE), manifest).unwrap();
        std::fs::write(dir.join("main.mjs"), "").unwrap();
        std::fs::write(dir.join(".git/HEAD"), "ref").unwrap();
        dir
    }

    #[test]
    fn installs_a_folder_off_until_agreed_and_keeps_the_agreement_on_update() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path().join(".duolo"));
        let dir = plugin_folder(home.path(), PROGRAM);
        let installed = install(&paths, &dir.to_string_lossy(), None, None).unwrap();
        assert_eq!((installed.id.as_str(), installed.replaced, installed.needs_consent), ("acme.feishu", false, true));
        let target = paths.plugins().join("acme.feishu");
        assert!(target.join("main.mjs").exists() && !target.join(".git").exists());
        let registry = Registry::load(&paths, &test_builtins());
        let plugin = registry.get("acme.feishu").unwrap();
        assert_eq!(registry.consent(plugin), Consent::Needed);
        assert!(!registry.enabled(plugin));
        let source = registry.state().entry("acme.feishu").unwrap().source.clone().unwrap();
        assert!(source.commit.is_none() && source.url.ends_with("work"));

        crate::state::agree(&paths.plugin_state_file(), plugin.manifest.as_ref().unwrap()).unwrap();
        std::fs::write(dir.join(duolo_plugin_api::MANIFEST_FILE), PROGRAM.replace("0.1.0", "0.2.0")).unwrap();
        let again = install(&paths, &dir.to_string_lossy(), None, None).unwrap();
        assert!(again.replaced && !again.needs_consent && again.version == "0.2.0");
        assert!(Registry::load(&paths, &test_builtins()).enabled(plugin));
        let leftovers: Vec<_> = std::fs::read_dir(paths.plugins()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(leftovers, ["acme.feishu"], "no staging folders are left behind");

        remove(&paths, "acme.feishu").unwrap();
        assert!(!target.exists() && PluginState::load(&paths.plugin_state_file()).entry("acme.feishu").is_none());
        let err = remove(&paths, "acme.feishu").unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("pluginNotInstalled"));
    }

    #[test]
    fn refuses_broken_and_reserved_plugins_and_unreachable_sources() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path().join(".duolo"));
        for manifest in ["not toml", &PROGRAM.replace("acme.feishu", "duolo.fake")] {
            let dir = plugin_folder(home.path(), manifest);
            let err = install(&paths, &dir.to_string_lossy(), None, None).unwrap_err();
            assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("pluginSourceInvalid"));
        }
        let missing = home.path().join("nowhere").to_string_lossy().into_owned();
        let err = install(&paths, &missing, None, None).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("pluginFetchFailed"));
        assert!(crate::registry::folders(&paths.plugins()).is_empty());
    }

    #[test]
    fn installs_a_pinned_commit_from_git() {
        let home = tempfile::tempdir().unwrap();
        let paths = Paths::at(home.path().join(".duolo"));
        let dir = plugin_folder(home.path(), PROGRAM);
        std::fs::remove_dir_all(dir.join(".git")).unwrap();
        duolo_git::init_repo(&dir).unwrap();
        let url = dir.to_string_lossy().into_owned();
        let installed = install(&paths, &url, Some("HEAD"), Some("official")).unwrap();
        let source =
            PluginState::load(&paths.plugin_state_file()).entry(&installed.id).unwrap().source.clone().unwrap();
        assert_eq!((source.rev.as_deref(), source.catalog.as_deref()), (Some("HEAD"), Some("official")));
        assert_eq!(source.commit.map(|c| c.len()), Some(40));
    }

    #[test]
    fn splits_a_revision_off_the_location() {
        assert_eq!(parse_location("https://x/y.git#v1.2"), ("https://x/y.git", Some("v1.2")));
        assert_eq!(parse_location("https://x/y.git"), ("https://x/y.git", None));
        assert_eq!(parse_location("#v1"), ("#v1", None));
    }
}
