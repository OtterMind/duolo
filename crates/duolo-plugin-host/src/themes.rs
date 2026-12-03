//! Themes from active plugins, resolved to the CSS variables the desktop app sets, and the user's choice.

use duolo_core::Settings;
use duolo_plugin_api::theme::{resolve, Base, Resolved};

use crate::registry::{Origin, Registry};

/// What `Settings::theme` holds to follow the system's light or dark mode.
pub const AUTO: &str = "auto";
/// The built-in themes, used when nothing is chosen or the chosen one is gone.
pub const DEFAULT_DARK: &str = "duolo.theme-dark/dark";
pub const DEFAULT_LIGHT: &str = "duolo.theme-light/light";

/// One theme a plugin offers.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeInfo {
    /// `<plugin id>/<theme id>`, what settings store.
    pub id: String,
    pub plugin: String,
    /// In the current language.
    pub label: String,
    pub base: Base,
    pub resolved: Resolved,
}

/// Themes of the active plugins: built-ins first, then the others by plugin id.
pub fn themes(registry: &Registry) -> Vec<ThemeInfo> {
    let mut plugins: Vec<_> = registry.active().collect();
    plugins.sort_by_key(|p| (p.origin != Origin::Builtin, p.id()));
    let mut out = Vec::new();
    for plugin in plugins {
        let Some(manifest) = &plugin.manifest else { continue };
        for spec in &manifest.contributes.themes {
            out.push(ThemeInfo {
                id: format!("{}/{}", manifest.id, spec.id),
                plugin: manifest.id.clone(),
                label: plugin.text(&spec.label),
                base: spec.base,
                resolved: resolve(&spec.id, spec.base, &spec.colors, &spec.terminal),
            });
        }
    }
    out
}

/// The user's theme choice, with defaults filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// A theme id or [`AUTO`].
    pub theme: String,
    pub light: String,
    pub dark: String,
}

impl Choice {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            theme: settings.theme.clone().unwrap_or_else(|| DEFAULT_DARK.into()),
            light: settings.theme_light.clone().unwrap_or_else(|| DEFAULT_LIGHT.into()),
            dark: settings.theme_dark.clone().unwrap_or_else(|| DEFAULT_DARK.into()),
        }
    }

    /// The theme to show given the system's mode. A theme that no longer exists (its plugin was removed or
    /// turned off) falls back to the built-in one of the same mode.
    pub fn pick<'a>(&self, system_dark: bool, available: &'a [ThemeInfo]) -> Option<&'a ThemeInfo> {
        let (wanted, fallback) = match self.theme.as_str() {
            AUTO if system_dark => (self.dark.as_str(), DEFAULT_DARK),
            AUTO => (self.light.as_str(), DEFAULT_LIGHT),
            theme => (theme, DEFAULT_DARK),
        };
        let find = |id: &str| available.iter().find(|t| t.id == id);
        find(wanted).or_else(|| find(fallback))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::state::{PluginState, StateEntry};

    const THEME: &str =
        "schema = 1\nid = \"acme.sakura\"\nname = \"Sakura\"\nversion = \"1.0.0\"\nexecution = \"data\"\n\
        [[contributes.themes]]\nid = \"sakura\"\nlabel = \"Sakura\"\nbase = \"light\"\n\
        colors = { bg = \"#fff5f7\", text = \"#3b2a2f\", accent = \"#e45c8a\" }\n";

    fn registry(dir: &Path, state: PluginState) -> Registry {
        let path = dir.join("acme.sakura");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(duolo_plugin_api::MANIFEST_FILE), THEME).unwrap();
        Registry::load_from(dir, state)
    }

    #[test]
    fn lists_built_ins_first_then_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let list = themes(&registry(dir.path(), PluginState::default()));
        let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, [DEFAULT_DARK, DEFAULT_LIGHT, "acme.sakura/sakura"]);
        let sakura = &list[2];
        assert_eq!((sakura.label.as_str(), sakura.base), ("Sakura", Base::Light));
        assert_eq!(sakura.resolved.vars["bg"], "#fff5f7");
        assert_eq!(list[0].resolved.vars["bg"], "#161616", "the default dark theme is today's look");
    }

    #[test]
    fn turned_off_plugins_offer_no_themes() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = PluginState::default();
        state.plugins.insert("acme.sakura".into(), StateEntry { enabled: Some(false), ..Default::default() });
        assert_eq!(themes(&registry(dir.path(), state)).len(), 2);
    }

    #[test]
    fn picks_by_choice_and_system_mode() {
        let dir = tempfile::tempdir().unwrap();
        let list = themes(&registry(dir.path(), PluginState::default()));
        let pick =
            |settings: &Settings, dark: bool| Choice::from_settings(settings).pick(dark, &list).unwrap().id.clone();

        let unset = Settings::default();
        assert_eq!(pick(&unset, false), DEFAULT_DARK, "unset keeps the dark look, whatever the system does");

        let fixed = Settings { theme: Some("acme.sakura/sakura".into()), ..Default::default() };
        assert_eq!(
            (pick(&fixed, true), pick(&fixed, false)),
            ("acme.sakura/sakura".into(), "acme.sakura/sakura".into())
        );

        let auto =
            Settings { theme: Some(AUTO.into()), theme_light: Some("acme.sakura/sakura".into()), ..Default::default() };
        assert_eq!(pick(&auto, false), "acme.sakura/sakura");
        assert_eq!(pick(&auto, true), DEFAULT_DARK);

        let gone = Settings { theme: Some(AUTO.into()), theme_light: Some("removed/x".into()), ..Default::default() };
        assert_eq!(pick(&gone, false), DEFAULT_LIGHT, "a removed theme falls back to the built-in of that mode");
    }
}
