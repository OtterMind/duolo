//! `~/.duolo/plugins.json`: which plugins are on, what each was granted, and plugin folders in development.
//!
//! Written by the desktop app and the command line, read by both; every write goes through
//! [`PluginState::update`], which reads the file again first, so two processes don't overwrite each other's
//! changes. Fields are additive-only with defaults, like every other saved model.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use duolo_core::store::{load_json, save_json};
use duolo_plugin_api::{Capability, Manifest};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginState {
    /// By plugin id.
    pub plugins: BTreeMap<String, StateEntry>,
    /// Folders registered with `duolo plugin dev`; they win over installed plugins with the same id.
    pub dev: Vec<PathBuf>,
    /// Fields written by a newer Duolo, kept as they are so this version doesn't drop them on save.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StateEntry {
    /// On or off as the user set it; `None` until they do (see [`crate::Registry::enabled`] for the default).
    pub enabled: Option<bool>,
    /// The capabilities the user agreed to, by name. Names this version doesn't know (written by a newer
    /// Duolo) are kept rather than failing the whole file; see [`StateEntry::agreed`].
    pub granted: Vec<String>,
    /// [`fingerprint`] of the manifest when the user agreed. When the plugin asks for more later, the
    /// fingerprint changes and the plugin waits for a new agreement.
    pub fingerprint: Option<String>,
    /// Where it was installed from (`duolo plugin add`, the plugins page); `None` when copied in by hand.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::install::Source>,
    /// Fields written by a newer Duolo.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl StateEntry {
    /// Whether the user agreed to `capability`.
    pub fn agreed(&self, capability: &Capability) -> bool {
        self.granted.contains(&capability.name())
    }
}

impl PluginState {
    /// A missing file is an empty state; a damaged one too (the plugins page can still turn things back on),
    /// rather than keeping Duolo from starting. [`PluginState::update`] moves a damaged file aside before
    /// writing, so what was in it is never overwritten.
    pub fn load(path: &Path) -> Self {
        load_json(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_json(path, self)
    }

    /// Reads the file again, changes it and saves it.
    pub fn update<R>(path: &Path, change: impl FnOnce(&mut Self) -> R) -> Result<R> {
        let _lock = duolo_core::store::Store::new(path).lock()?;
        let mut state = match load_json(path) {
            Ok(state) => state,
            Err(_) => {
                set_aside(path)?;
                Self::default()
            }
        };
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
        entry.granted = manifest.capabilities.iter().map(Capability::name).collect();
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

/// Keeps a file that could not be read next to it as `<name>.damaged-<seconds>` (docs/architecture.md, "Data
/// safety"), so a write never replaces what the user had.
pub(crate) fn set_aside(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let to = path.with_file_name(format!("{name}.damaged-{}", duolo_core::text::now_secs()));
    std::fs::rename(path, &to).with_context(|| format!("cannot move {} aside", path.display()))?;
    Ok(to)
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

    /// A capability added by a newer Duolo must not make this version forget every grant (it used to read the
    /// whole file as empty and write that back on the next change).
    #[test]
    fn unknown_capabilities_and_fields_survive_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.json");
        let newer = r#"{"plugins": {
            "a.b": {"enabled": true, "granted": ["task:read", "git:read"], "fingerprint": "program|git:read,task:read", "pinned": 3},
            "c.d": {"enabled": false}
        }, "dev": ["/src/x"], "fromTheFuture": {"k": 1}}"#;
        std::fs::write(&path, newer).unwrap();
        let state = PluginState::load(&path);
        assert_eq!(state.plugins.len(), 2);
        assert!(state.entry("a.b").unwrap().agreed(&Capability::TaskRead));
        set_enabled(&path, "c.d", true).unwrap();
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after["plugins"]["a.b"]["granted"], serde_json::json!(["task:read", "git:read"]));
        assert_eq!(after["plugins"]["a.b"]["pinned"], 3);
        assert_eq!(after["plugins"]["c.d"]["enabled"], true);
        assert_eq!(after["dev"], serde_json::json!(["/src/x"]));
        assert_eq!(after["fromTheFuture"]["k"], 1);
    }

    #[test]
    fn a_damaged_file_is_kept_aside_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugins.json");
        std::fs::write(&path, "{not json").unwrap();
        set_enabled(&path, "a.b", false).unwrap();
        let kept: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("plugins.json.damaged-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), "{not json");
        assert_eq!(PluginState::load(&path).entry("a.b").unwrap().enabled, Some(false));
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
        assert_eq!(entry.granted, ["task:read"], "turning off keeps the agreement");
        assert!(entry.agreed(&Capability::TaskRead) && !entry.agreed(&Capability::Notify));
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
