//! Finding plugins: the built-in ones (compiled in, from the repository's `plugins/`), the ones the user
//! installed in `~/.duolo/plugins/<id>/`, and folders registered for development. Never from a project folder:
//! opening someone else's repository must not install anything.
//!
//! When two have the same id, development wins over installed, and installed over built-in. Plugins with
//! errors stay in the list so the plugins page and `duolo plugin ls` can say what is wrong, but are never active.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use duolo_core::Paths;
use duolo_plugin_api::manifest::text_key;
use duolo_plugin_api::{check, check_builtin, Checked, Execution, Manifest, Problem, MANIFEST_FILE};

use crate::state::PluginState;

macro_rules! builtin {
    ($($id:literal),* $(,)?) => {
        /// Built-in plugins: id and manifest.
        const BUILTIN: &[(&str, &str)] = &[$((
            $id,
            include_str!(concat!("../../../plugins/", $id, "/duolo-plugin.toml")),
        )),*];
    };
}
builtin!("duolo.theme-dark", "duolo.theme-light");

/// Where a plugin came from, in increasing priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Builtin,
    User,
    Dev,
}

/// Texts of one language: key → text.
type Catalog = BTreeMap<String, String>;

#[derive(Debug, Clone)]
pub struct Plugin {
    pub origin: Origin,
    /// The plugin folder; `None` for built-ins.
    pub dir: Option<PathBuf>,
    pub manifest: Option<Manifest>,
    pub problems: Vec<Problem>,
    /// The plugin's own `locales/<lang>.json`, by language.
    locales: BTreeMap<String, Catalog>,
}

impl Plugin {
    fn new(origin: Origin, dir: Option<PathBuf>, checked: Checked) -> Self {
        let locales = dir.as_deref().map(read_locales).unwrap_or_default();
        Self { origin, dir, manifest: checked.manifest, problems: checked.problems, locales }
    }

    /// The manifest id, or the folder name when the manifest could not be read.
    pub fn id(&self) -> String {
        match (&self.manifest, &self.dir) {
            (Some(m), _) => m.id.clone(),
            (None, Some(dir)) => dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            (None, None) => String::new(),
        }
    }

    /// Read and without errors.
    pub fn ok(&self) -> bool {
        self.manifest.is_some() && !self.problems.iter().any(Problem::is_error)
    }

    pub fn execution(&self) -> Option<Execution> {
        self.manifest.as_ref().map(|m| m.execution)
    }

    /// A manifest text in the current language: `%key%` from the plugin's locales (the current language,
    /// then English), and for built-ins from Duolo's own; anything else as written.
    pub fn text(&self, raw: &str) -> String {
        let Some(key) = text_key(raw) else { return raw.to_string() };
        let locale = duolo_core::i18n::locale();
        let own = [locale, "en"].into_iter().find_map(|l| self.locales.get(l).and_then(|c| c.get(key)));
        match own {
            Some(text) => text.clone(),
            None if self.origin == Origin::Builtin => duolo_core::t(key),
            None => key.to_string(),
        }
    }
}

/// Every plugin the host knows about, plus the saved state.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    plugins: Vec<Plugin>,
    state: PluginState,
}

impl Registry {
    /// Reads the built-ins, `~/.duolo/plugins` and the development folders in `plugins.json`.
    pub fn load(paths: &Paths) -> Self {
        Self::load_from(&paths.plugins(), PluginState::load(&paths.plugin_state_file()))
    }

    pub fn load_from(user_dir: &Path, state: PluginState) -> Self {
        let mut registry = Self { plugins: Vec::new(), state };
        for (id, text) in BUILTIN {
            let checked = check_builtin(text);
            debug_assert!(checked.ok(), "built-in plugin {id}: {:?}", checked.problems);
            registry.put(Plugin::new(Origin::Builtin, None, checked));
        }
        for dir in folders(user_dir) {
            let checked = check(&dir, true);
            registry.put(Plugin::new(Origin::User, Some(dir), checked));
        }
        for dir in registry.state.dev.clone() {
            let checked = check(&dir, false);
            registry.put(Plugin::new(Origin::Dev, Some(dir), checked));
        }
        registry
    }

    /// Adds a plugin, replacing one with the same id from a lower-priority origin. A plugin whose manifest
    /// could not be read has no id to replace anything with, so it is only listed.
    fn put(&mut self, plugin: Plugin) {
        let id = plugin.id();
        let same = self.plugins.iter().position(|p| p.manifest.is_some() && plugin.manifest.is_some() && p.id() == id);
        match same {
            Some(i) if plugin.ok() && self.plugins[i].origin <= plugin.origin => self.plugins[i] = plugin,
            // A broken plugin does not hide a working one with the same id; list it on its own.
            _ => self.plugins.push(plugin),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Plugin> {
        self.plugins.iter()
    }

    /// The working plugin with this id.
    pub fn get(&self, id: &str) -> Option<&Plugin> {
        self.plugins.iter().find(|p| p.ok() && p.id() == id)
    }

    pub fn state(&self) -> &PluginState {
        &self.state
    }

    /// On or off. The user's choice wins; until they make one, built-ins and data plugins are on (they run
    /// nothing), while plugins that run code stay off until the user agrees to their capabilities (step 4).
    pub fn enabled(&self, plugin: &Plugin) -> bool {
        if let Some(on) = self.state.entry(&plugin.id()).and_then(|e| e.enabled) {
            return on;
        }
        plugin.origin == Origin::Builtin || plugin.execution() == Some(Execution::Data)
    }

    /// Plugins that are working and on.
    pub fn active(&self) -> impl Iterator<Item = &Plugin> {
        self.plugins.iter().filter(|p| p.ok() && self.enabled(p))
    }
}

/// Folders under `dir` that contain a manifest, sorted by name.
pub fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(MANIFEST_FILE).is_file())
        .collect();
    found.sort();
    found
}

/// `locales/*.json` of a plugin folder; files that cannot be read are skipped (`check` reports them).
fn read_locales(dir: &Path) -> BTreeMap<String, Catalog> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(dir.join("locales")).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "json") {
            let parsed = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Catalog>(&t).ok());
            if let (Some(catalog), Some(stem)) = (parsed, path.file_stem()) {
                out.insert(stem.to_string_lossy().into_owned(), catalog);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::StateEntry;

    const THEME: &str =
        "schema = 1\nid = \"acme.sakura\"\nname = \"Sakura\"\nversion = \"1.0.0\"\nexecution = \"data\"\n\
        [[contributes.themes]]\nid = \"sakura\"\nlabel = \"Sakura\"\n\
        colors = { bg = \"#fff5f7\", text = \"#3b2a2f\", accent = \"#e45c8a\" }\n";
    const PROGRAM: &str =
        "schema = 1\nid = \"acme.feishu\"\nname = \"Feishu\"\nversion = \"0.1.0\"\nexecution = \"program\"\n\
        [main]\ncommand = \"node\"\n";

    fn install(dir: &Path, folder: &str, manifest: &str) -> PathBuf {
        let path = dir.join(folder);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(MANIFEST_FILE), manifest).unwrap();
        path
    }

    fn ids(registry: &Registry) -> Vec<(String, Origin)> {
        registry.iter().map(|p| (p.id(), p.origin)).collect()
    }

    #[test]
    fn built_ins_are_valid_and_on() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::load_from(&dir.path().join("none"), PluginState::default());
        assert_eq!(
            ids(&registry),
            [("duolo.theme-dark".into(), Origin::Builtin), ("duolo.theme-light".into(), Origin::Builtin)]
        );
        for plugin in registry.iter() {
            assert!(plugin.ok(), "{}: {:?}", plugin.id(), plugin.problems);
        }
        assert_eq!(registry.active().count(), 2);
    }

    #[test]
    fn built_in_texts_come_from_duolo() {
        duolo_core::i18n::set_locale("en");
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::load_from(dir.path(), PluginState::default());
        let dark = registry.get("duolo.theme-dark").unwrap();
        assert_eq!(dark.text("%theme.dark%"), duolo_core::t("theme.dark"));
        assert_ne!(dark.text("%theme.dark%"), "theme.dark");
        assert_eq!(dark.text("Plain"), "Plain");
    }

    #[test]
    fn user_plugins_and_their_texts() {
        let dir = tempfile::tempdir().unwrap();
        let path = install(dir.path(), "acme.sakura", &THEME.replace("label = \"Sakura\"", "label = \"%label%\""));
        std::fs::create_dir(path.join("locales")).unwrap();
        std::fs::write(path.join("locales/en.json"), r#"{"label": "Sakura"}"#).unwrap();
        std::fs::write(path.join("locales/fr.json"), r#"{"other": "x"}"#).unwrap();
        let registry = Registry::load_from(dir.path(), PluginState::default());
        let sakura = registry.get("acme.sakura").unwrap();
        assert!(registry.enabled(sakura), "data plugins are on by default");
        // Whatever the current language is, fr.json lacks the key and other languages have no file: English.
        assert_eq!(sakura.text("%label%"), "Sakura");
        assert_eq!(sakura.text("%missing%"), "missing", "a missing key shows as the key, never as %…%");
    }

    #[test]
    fn programs_stay_off_until_the_user_agrees() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "acme.feishu", PROGRAM);
        let registry = Registry::load_from(dir.path(), PluginState::default());
        assert!(!registry.enabled(registry.get("acme.feishu").unwrap()));
        let mut state = PluginState::default();
        state.plugins.insert("acme.feishu".into(), StateEntry { enabled: Some(true), ..Default::default() });
        state.plugins.insert("duolo.theme-light".into(), StateEntry { enabled: Some(false), ..Default::default() });
        let registry = Registry::load_from(dir.path(), state);
        let active: Vec<String> = registry.active().map(Plugin::id).collect();
        assert_eq!(active, ["duolo.theme-dark", "acme.feishu"]);
    }

    #[test]
    fn broken_plugins_are_listed_but_never_active() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "broken", "schema = 1\nid = ");
        install(dir.path(), "wrong-folder", THEME);
        let registry = Registry::load_from(dir.path(), PluginState::default());
        assert_eq!(registry.iter().count(), 4);
        assert_eq!(registry.active().count(), 2, "only the built-ins");
        let broken: Vec<String> = registry.iter().filter(|p| !p.ok()).map(Plugin::id).collect();
        assert_eq!(broken, ["broken", "acme.sakura"]);
    }

    #[test]
    fn development_folders_win_over_installed_ones() {
        let dir = tempfile::tempdir().unwrap();
        install(&dir.path().join("installed"), "acme.sakura", THEME);
        let dev = install(dir.path(), "sakura-src", &THEME.replace("1.0.0", "1.1.0"));
        let state = PluginState { dev: vec![dev], ..Default::default() };
        let registry = Registry::load_from(&dir.path().join("installed"), state);
        let sakura = registry.get("acme.sakura").unwrap();
        assert_eq!((sakura.origin, sakura.manifest.as_ref().unwrap().version.as_str()), (Origin::Dev, "1.1.0"));
        assert_eq!(registry.iter().count(), 3, "replaced, not added");
    }

    #[test]
    fn a_broken_copy_does_not_hide_a_working_one() {
        let dir = tempfile::tempdir().unwrap();
        install(&dir.path().join("installed"), "acme.sakura", THEME);
        let dev = install(dir.path(), "sakura-src", &THEME.replace("#fff5f7", "pink"));
        let state = PluginState { dev: vec![dev], ..Default::default() };
        let registry = Registry::load_from(&dir.path().join("installed"), state);
        assert_eq!(registry.get("acme.sakura").unwrap().origin, Origin::User);
        assert_eq!(registry.iter().filter(|p| p.id() == "acme.sakura").count(), 2);
    }
}
