//! `~/.duolo/plugins.json`: which plugins are on, what each was granted, and plugin folders in development.
//!
//! Written by the desktop app and the command line, read by both; every write goes through
//! [`PluginState::update`], which reads the file again first, so two processes don't overwrite each other's
//! changes. Fields are additive-only with defaults, like every other saved model.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use duolo_core::store::{load_json, save_json};
use duolo_plugin_api::{Capability, Manifest};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginState {
    /// By plugin id.
    pub plugins: BTreeMap<String, StateEntry>,
    /// Folders registered with `duolo plugin dev`; they win over installed plugins with the same id.
    pub dev: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StateEntry {
    /// On or off as the user set it; `None` until they do (see [`crate::Registry::enabled`] for the default).
    pub enabled: Option<bool>,
    /// The capabilities the user agreed to.
    pub granted: Vec<Capability>,
    /// [`fingerprint`] of the manifest when the user agreed. When the plugin asks for more later, the
    /// fingerprint changes and the plugin waits for a new agreement.
    pub fingerprint: Option<String>,
}

impl PluginState {
    /// A missing file is an empty state; a damaged one too (the plugins page can still turn things back on),
    /// rather than keeping Duolo from starting.
    pub fn load(path: &Path) -> Self {
        load_json(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }

    /// Reads the file again, changes it and saves it.
    pub fn update<R>(path: &Path, change: impl FnOnce(&mut Self) -> R) -> Result<R> {
        let _lock = duolo_core::store::Store::new(path).lock()?;
        let mut state = Self::load(path);
        let result = change(&mut state);
        state.save(path)?;
        Ok(result)
    }

    pub fn entry(&self, id: &str) -> Option<&StateEntry> {
        self.plugins.get(id)
    }
}

/// Turns a plugin on and records that the user agreed to what its manifest asks for now. The desktop app
/// shows the consent dialog first; `duolo plugin enable` asks on the terminal.
pub fn agree(path: &Path, manifest: &Manifest) -> Result<()> {
    PluginState::update(path, |s| {
        let entry = s.plugins.entry(manifest.id.clone()).or_default();
        entry.enabled = Some(true);
        entry.granted = manifest.capabilities.clone();
        entry.fingerprint = Some(fingerprint(manifest));
    })
}

/// Turns a plugin on or off without changing what was agreed to.
pub fn set_enabled(path: &Path, id: &str, on: bool) -> Result<()> {
    PluginState::update(path, |s| s.plugins.entry(id.to_string()).or_default().enabled = Some(on))
}

/// Registers a folder for development (`duolo plugin dev`), or removes it. Returns whether anything changed.
pub fn set_dev(path: &Path, dir: &Path, on: bool) -> Result<bool> {
    PluginState::update(path, |s| {
        let present = s.dev.iter().any(|d| d == dir);
        match (on, present) {
            (true, false) => s.dev.push(dir.to_path_buf()),
            (false, true) => s.dev.retain(|d| d != dir),
            _ => return false,
        }
        true
    })
}

/// What the user agrees to when enabling a plugin: how much it runs and the capabilities it asks for.
/// Anything else in the manifest may change without asking again.
pub fn fingerprint(manifest: &Manifest) -> String {
    let mut capabilities: Vec<String> = manifest.capabilities.iter().map(Capability::name).collect();
    capabilities.sort();
    capabilities.dedup();
    format!("{}|{}", manifest.execution.name(), capabilities.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(execution: &str, capabilities: &str) -> Manifest {
        toml::from_str(&format!(
            "schema = 1\nid = \"a.b\"\nname = \"B\"\nversion = \"1.0.0\"\nexecution = \"{execution}\"\ncapabilities = [{capabilities}]\n[main]\ncommand = \"x\"\n"
        ))
        .unwrap()
    }

    #[test]
    fn saves_and_updates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.json");
        assert_eq!(PluginState::load(&path), PluginState::default());
        PluginState::update(&path, |s| s.plugins.entry("a.b".into()).or_default().enabled = Some(false)).unwrap();
        PluginState::update(&path, |s| s.dev.push("/src/x".into())).unwrap();
        let state = PluginState::load(&path);
        assert_eq!(state.entry("a.b").unwrap().enabled, Some(false));
        assert_eq!(state.dev, [PathBuf::from("/src/x")]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"enabled\": false"), "camelCase JSON: {text}");
    }

    #[test]
    fn damaged_files_and_unknown_fields_do_not_stop_duolo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.json");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(PluginState::load(&path), PluginState::default());
        std::fs::write(&path, r#"{"plugins": {"a.b": {"enabled": true, "later": 1}}, "fromTheFuture": []}"#).unwrap();
        assert_eq!(PluginState::load(&path).entry("a.b").unwrap().enabled, Some(true));
    }

    #[test]
    fn agreeing_turning_off_and_development_folders() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.json");
        let m = manifest("program", "\"task:read\"");
        agree(&path, &m).unwrap();
        set_enabled(&path, "a.b", false).unwrap();
        let entry = PluginState::load(&path).entry("a.b").cloned().unwrap();
        assert_eq!(entry.enabled, Some(false));
        assert_eq!(entry.granted, [Capability::TaskRead], "turning off keeps the agreement");
        assert_eq!(entry.fingerprint.as_deref(), Some("program|task:read"));
        assert!(set_dev(&path, Path::new("/src/a"), true).unwrap());
        assert!(!set_dev(&path, Path::new("/src/a"), true).unwrap(), "added once");
        assert!(set_dev(&path, Path::new("/src/a"), false).unwrap());
        assert!(PluginState::load(&path).dev.is_empty());
    }

    #[test]
    fn fingerprints_change_only_when_the_plugin_asks_for_more() {
        let a = manifest("program", "\"task:read\", \"notify\"");
        let same = manifest("program", "\"notify\", \"task:read\", \"notify\"");
        let more = manifest("program", "\"notify\", \"task:read\", \"agent:send\"");
        assert_eq!(fingerprint(&a), "program|notify,task:read");
        assert_eq!(fingerprint(&a), fingerprint(&same));
        assert_ne!(fingerprint(&a), fingerprint(&more));
    }
}
