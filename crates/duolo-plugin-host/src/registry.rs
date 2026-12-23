//! Finding plugins: the built-in ones (compiled into Duolo; [`Builtins`], listed by the `duolo-builtins` crate,
//! plus one package per built-in agent), the ones the user installed in `~/.duolo/plugins/<id>/`, and folders
//! registered for development. Never from a project folder: opening someone else's repository must not install
//! anything.
//!
//! When two have the same id, development wins over installed, and installed over built-in. Plugins with
//! errors stay in the list so the plugins page and `duolo plugin ls` can say what is wrong, but are never active.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use duolo_core::Paths;
use duolo_plugin_api::manifest::text_key;
use duolo_plugin_api::{check, check_builtin, Capability, Checked, Execution, Manifest, Problem, MANIFEST_FILE};

use crate::state::{fingerprint, PluginState};

/// The plugins compiled into Duolo, checked once. Duolo doesn't know them itself: the `duolo-builtins` crate
/// lists their manifests and whoever loads a [`Registry`] hands them over.
#[derive(Debug, Clone, Default)]
pub struct Builtins(Vec<Plugin>);

impl Builtins {
    pub fn new<'a>(manifests: impl IntoIterator<Item = &'a str>) -> Self {
        Self(manifests.into_iter().map(builtin).collect())
    }
}

/// One with a mistake is listed with its problems and never active, like an installed one: it must not keep Duolo from
/// starting, in any build. The test `built_ins_are_valid_and_start_on` keeps one from shipping.
fn builtin(text: &str) -> Plugin {
    let checked = check_builtin(text);
    if !checked.ok() {
        eprintln!("built-in plugin turned off: {:?}", checked.problems);
    }
    Plugin::new(Origin::Builtin, None, checked)
}

/// Where a plugin came from, in increasing priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Builtin,
    User,
    Dev,
}

/// Whether the user has agreed to what a plugin may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// Runs nothing (data, built-ins), or registered by the user for development.
    NotNeeded,
    /// Agreed to what it asks for now.
    Given,
    /// Never agreed to.
    Needed,
    /// Agreed to earlier, but it asks for more now: off until agreed again.
    Changed,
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

/// Account features that built-in plugins put in the UI. Quota sources and switching accounts are part of
/// Duolo itself (`duolo_agent::usage_source`), not plugins.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NativeAccounts {
    /// The usage meter in the sidebar is on.
    pub usage_meter: bool,
    /// The token usage button and page (and the phone's tab) are on.
    pub token_usage: bool,
}

/// Every plugin the host knows about, plus the saved state.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    plugins: Vec<Plugin>,
    state: PluginState,
}

impl Registry {
    /// Reads the built-ins, `~/.duolo/plugins` and the development folders in `plugins.json`.
    pub fn load(paths: &Paths, builtins: &Builtins) -> Self {
        Self::load_from(&paths.plugins(), PluginState::load(&paths.plugin_state_file()), builtins)
    }

    /// Safe mode (`duolo --safe`): only the built-ins, so a misbehaving plugin can be turned off from inside
    /// Duolo. The saved state is kept, so leaving safe mode brings everything back as it was.
    pub fn load_safe(paths: &Paths, builtins: &Builtins) -> Self {
        let mut registry = Self { plugins: Vec::new(), state: PluginState::load(&paths.plugin_state_file()) };
        registry.add_builtins(builtins);
        registry
    }

    pub fn for_mode(paths: &Paths, safe: bool, builtins: &Builtins) -> Self {
        if safe {
            Self::load_safe(paths, builtins)
        } else {
            Self::load(paths, builtins)
        }
    }

    pub fn load_from(user_dir: &Path, state: PluginState, builtins: &Builtins) -> Self {
        let mut registry = Self { plugins: Vec::new(), state };
        registry.add_builtins(builtins);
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

    fn add_builtins(&mut self, builtins: &Builtins) {
        // The agents' packages come from their declarations, which never change: checked once. CLI and asset
        // requests can load fresh settings without parsing every bundled adapter again.
        static PACKAGES: std::sync::LazyLock<Vec<Plugin>> = std::sync::LazyLock::new(|| {
            let description_key = "agentSettings.packageDescription";
            duolo_agent::Registry::builtin()
                .iter()
                .filter_map(|agent| {
                    let id = agent.package()?;
                    Some(builtin(&format!(
                        "schema = 1\nid = {id:?}\nname = {:?}\ndescription = \"%{description_key}%\"\nversion = {:?}\nexecution = \"data\"\n[[contributes.agents]]\nnative = {:?}\n",
                        agent.name(), env!("CARGO_PKG_VERSION"), agent.id()
                    )))
                })
                .collect()
        });
        self.plugins.extend_from_slice(&builtins.0);
        self.plugins.extend_from_slice(&PACKAGES);
    }

    /// Adds built-in plugins that are not in the repository's `plugins/` (the manifests of
    /// [`duolo_plugin_api::NativeEntry`]s handed to the host, as in tests). An id that is already there wins.
    pub fn with_builtins<'a>(mut self, manifests: impl IntoIterator<Item = &'a str>) -> Self {
        for text in manifests {
            let plugin = Plugin::new(Origin::Builtin, None, check_builtin(text));
            if !self.plugins.iter().any(|p| p.manifest.is_some() && p.id() == plugin.id()) {
                self.plugins.insert(0, plugin);
            }
        }
        self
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

    /// Only the compiled copy may activate native application features.
    pub fn bundled_enabled(&self, id: &str) -> bool {
        self.get(id).is_some_and(|plugin| plugin.origin == Origin::Builtin && self.enabled(plugin))
    }

    pub fn state(&self) -> &PluginState {
        &self.state
    }

    /// Whether the user agreed to what the plugin does now (see [`fingerprint`]).
    pub fn consent(&self, plugin: &Plugin) -> Consent {
        let Some(manifest) = &plugin.manifest else { return Consent::Needed };
        if plugin.origin != Origin::User || manifest.execution == Execution::Data {
            return Consent::NotNeeded;
        }
        match self.state.entry(&manifest.id).and_then(|e| e.fingerprint.as_deref()) {
            Some(agreed) if agreed == fingerprint(manifest) => Consent::Given,
            Some(_) => Consent::Changed,
            None => Consent::Needed,
        }
    }

    /// On or off. A plugin that needs (new) consent is off. Otherwise the user's choice wins; until they make
    /// one, everything that needs no consent is on.
    pub fn enabled(&self, plugin: &Plugin) -> bool {
        if matches!(self.consent(plugin), Consent::Needed | Consent::Changed) {
            return false;
        }
        self.state
            .entry(&plugin.id())
            .and_then(|e| e.enabled)
            .or_else(|| plugin.manifest.as_ref().and_then(|m| m.default_enabled))
            .unwrap_or(true)
    }

    /// What the plugin may use: everything it asks for when built in or in development mode, what the user
    /// agreed to for an installed plugin (only while that agreement holds), nothing otherwise.
    pub fn granted(&self, plugin: &Plugin) -> Vec<Capability> {
        let Some(manifest) = &plugin.manifest else { return Vec::new() };
        match self.consent(plugin) {
            Consent::NotNeeded if matches!(plugin.origin, Origin::Builtin | Origin::Dev) => {
                manifest.capabilities.clone()
            }
            Consent::Given => {
                let Some(entry) = self.state.entry(&manifest.id) else { return Vec::new() };
                manifest.capabilities.iter().filter(|c| entry.agreed(c)).cloned().collect()
            }
            _ => Vec::new(),
        }
    }

    /// Native account contributions are only bound from active, compiled manifests.
    pub fn native_accounts(&self) -> NativeAccounts {
        let mut accounts = NativeAccounts::default();
        for m in self.active().filter(|p| p.origin == Origin::Builtin).filter_map(|p| p.manifest.as_ref()) {
            accounts.usage_meter |= m.contributes.sidebar_items.iter().any(|item| item.native == "account_usage");
            accounts.token_usage |= m.contributes.sidebar_items.iter().any(|item| item.native == "token_usage");
        }
        accounts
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

/// The built-in plugins, for tests.
#[cfg(test)]
pub(crate) fn test_builtins() -> Builtins {
    Builtins::new(duolo_builtins::manifests())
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

    fn builtin_ids() -> Vec<String> {
        test_builtins()
            .0
            .iter()
            .map(Plugin::id)
            .chain(duolo_agent::Registry::builtin().iter().map(|p| p.package().unwrap().to_string()))
            .collect()
    }

    fn ids(registry: &Registry) -> Vec<(String, Origin)> {
        registry.iter().map(|p| (p.id(), p.origin)).collect()
    }

    #[test]
    fn built_ins_are_valid_and_start_on() {
        let dir = tempfile::tempdir().unwrap();
        let registry =
            Registry::load_from(&dir.path().join("none"), PluginState::default(), &crate::registry::test_builtins());
        assert_eq!(ids(&registry), builtin_ids().into_iter().map(|id| (id, Origin::Builtin)).collect::<Vec<_>>());
        for plugin in registry.iter() {
            assert!(plugin.ok(), "{}: {:?}", plugin.id(), plugin.problems);
        }
        assert_eq!(registry.active().map(Plugin::id).collect::<Vec<_>>(), builtin_ids());
    }

    #[test]
    fn built_in_texts_come_from_duolo() {
        duolo_core::i18n::set_locale("en");
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins());
        let dark = registry.get("duolo.theme-dark").unwrap();
        assert_eq!(dark.text("%theme.duolo%"), duolo_core::t("theme.duolo"));
        assert_ne!(dark.text("%theme.duolo%"), "theme.duolo");
        assert_eq!(dark.text("Plain"), "Plain");
    }

    #[test]
    fn user_plugins_and_their_texts() {
        let dir = tempfile::tempdir().unwrap();
        let path = install(dir.path(), "acme.sakura", &THEME.replace("label = \"Sakura\"", "label = \"%label%\""));
        std::fs::create_dir(path.join("locales")).unwrap();
        std::fs::write(path.join("locales/en.json"), r#"{"label": "Sakura"}"#).unwrap();
        std::fs::write(path.join("locales/fr.json"), r#"{"other": "x"}"#).unwrap();
        let registry = Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins());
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
        let registry = Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins());
        assert!(!registry.enabled(registry.get("acme.feishu").unwrap()));
        let mut state = PluginState::default();
        // Turned on without agreeing (an older or hand-edited file) is still off.
        state.plugins.insert("acme.feishu".into(), StateEntry { enabled: Some(true), ..Default::default() });
        let registry = Registry::load_from(dir.path(), state.clone(), &crate::registry::test_builtins());
        assert!(!registry.enabled(registry.get("acme.feishu").unwrap()));
        let feishu = registry.get("acme.feishu").unwrap().manifest.clone().unwrap();
        state.plugins.get_mut("acme.feishu").unwrap().fingerprint = Some(fingerprint(&feishu));
        state.plugins.insert("duolo.theme-light".into(), StateEntry { enabled: Some(false), ..Default::default() });
        let registry = Registry::load_from(dir.path(), state, &crate::registry::test_builtins());
        let active: Vec<String> = registry.active().map(Plugin::id).collect();
        assert!(active.iter().any(|id| id == "acme.feishu"));
        assert!(!active.iter().any(|id| id == "duolo.theme-light"));
        assert_eq!(active.len(), builtin_ids().len());
    }

    #[test]
    fn broken_plugins_are_listed_but_never_active() {
        let dir = tempfile::tempdir().unwrap();
        install(dir.path(), "broken", "schema = 1\nid = ");
        install(dir.path(), "wrong-folder", THEME);
        let registry = Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins());
        assert_eq!(registry.iter().count(), builtin_ids().len() + 2);
        assert_eq!(registry.active().map(Plugin::id).collect::<Vec<_>>(), builtin_ids());
        let broken: Vec<String> = registry.iter().filter(|p| !p.ok()).map(Plugin::id).collect();
        assert_eq!(broken, ["broken", "acme.sakura"]);
    }

    #[test]
    fn a_broken_built_in_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifests = duolo_builtins::manifests();
        manifests.insert(0, "schema = 1\nid = ");
        let registry = Registry::load_from(dir.path(), PluginState::default(), &Builtins::new(manifests));
        assert_eq!(registry.iter().filter(|p| !p.ok()).count(), 1);
        assert_eq!(registry.active().map(Plugin::id).collect::<Vec<_>>(), builtin_ids());
    }

    #[test]
    fn development_folders_win_over_installed_ones() {
        let dir = tempfile::tempdir().unwrap();
        install(&dir.path().join("installed"), "acme.sakura", THEME);
        let dev = install(dir.path(), "sakura-src", &THEME.replace("1.0.0", "1.1.0"));
        let state = PluginState { dev: vec![dev], ..Default::default() };
        let registry = Registry::load_from(&dir.path().join("installed"), state, &crate::registry::test_builtins());
        let sakura = registry.get("acme.sakura").unwrap();
        assert_eq!((sakura.origin, sakura.manifest.as_ref().unwrap().version.as_str()), (Origin::Dev, "1.1.0"));
        assert_eq!(registry.iter().count(), builtin_ids().len() + 1, "replaced, not added");
    }

    #[test]
    fn a_broken_copy_does_not_hide_a_working_one() {
        let dir = tempfile::tempdir().unwrap();
        install(&dir.path().join("installed"), "acme.sakura", THEME);
        let dev = install(dir.path(), "sakura-src", &THEME.replace("#fff5f7", "pink"));
        let state = PluginState { dev: vec![dev], ..Default::default() };
        let registry = Registry::load_from(&dir.path().join("installed"), state, &crate::registry::test_builtins());
        assert_eq!(registry.get("acme.sakura").unwrap().origin, Origin::User);
        assert_eq!(registry.iter().filter(|p| p.id() == "acme.sakura").count(), 2);
    }

    #[test]
    fn asking_for_more_needs_new_consent() {
        let dir = tempfile::tempdir().unwrap();
        let with = |caps: &str| PROGRAM.replace("[main]", &format!("capabilities = [{caps}]\n[main]"));
        install(dir.path(), "acme.feishu", &with("\"task:read\""));
        let agreed = {
            let registry = Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins());
            let plugin = registry.get("acme.feishu").unwrap();
            assert_eq!(registry.consent(plugin), Consent::Needed);
            assert!(registry.granted(plugin).is_empty());
            fingerprint(plugin.manifest.as_ref().unwrap())
        };
        let mut state = PluginState::default();
        state.plugins.insert(
            "acme.feishu".into(),
            StateEntry {
                enabled: Some(true),
                granted: vec![Capability::TaskRead.name()],
                fingerprint: Some(agreed),
                ..Default::default()
            },
        );
        let registry = Registry::load_from(dir.path(), state.clone(), &crate::registry::test_builtins());
        let plugin = registry.get("acme.feishu").unwrap();
        assert_eq!((registry.consent(plugin), registry.enabled(plugin)), (Consent::Given, true));
        assert_eq!(registry.granted(plugin), [Capability::TaskRead]);

        // An update asks for notify too: off until the user agrees again, and nothing granted meanwhile.
        install(dir.path(), "acme.feishu", &with("\"task:read\", \"notify\""));
        let registry = Registry::load_from(dir.path(), state, &crate::registry::test_builtins());
        let plugin = registry.get("acme.feishu").unwrap();
        assert_eq!((registry.consent(plugin), registry.enabled(plugin)), (Consent::Changed, false));
        assert!(registry.granted(plugin).is_empty());
    }

    #[test]
    fn development_plugins_get_what_they_ask_for() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = PROGRAM.replace("[main]", "capabilities = [\"agent:send\"]\n[main]");
        let dev = install(dir.path(), "feishu-src", &manifest);
        let registry = Registry::load_from(
            &dir.path().join("none"),
            PluginState { dev: vec![dev], ..Default::default() },
            &crate::registry::test_builtins(),
        );
        let plugin = registry.get("acme.feishu").unwrap();
        assert_eq!((registry.consent(plugin), registry.enabled(plugin)), (Consent::NotNeeded, true));
        assert_eq!(registry.granted(plugin), [Capability::AgentSend]);
    }

    #[test]
    fn safe_mode_loads_only_built_ins() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::at(root.path());
        install(&paths.plugins(), "acme.sakura", THEME);
        assert_eq!(Registry::load(&paths, &crate::registry::test_builtins()).iter().count(), builtin_ids().len() + 1);
        let safe = Registry::load_safe(&paths, &crate::registry::test_builtins());
        assert!(safe.iter().all(|p| p.origin == Origin::Builtin));
        assert_eq!(safe.iter().count(), builtin_ids().len());
    }
}
