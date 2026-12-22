//! Themes from active plugins, resolved to the CSS variables the desktop app sets, and the user's choice.

use std::collections::BTreeMap;

use duolo_core::wire::PhoneTheme;
use duolo_core::Settings;
use duolo_plugin_api::manifest::{SoundEvent, Wallpaper};
use duolo_plugin_api::theme::{contrast, resolve, Base, Resolved, Rgb};

use crate::registry::{Origin, Registry};

/// What `Settings::theme` holds to follow the system's light or dark mode.
pub const AUTO: &str = "auto";
/// The built-in themes, used when nothing is chosen or the chosen one is gone.
pub const DEFAULT_DARK: &str = "duolo.theme-dark/dark";
pub const DEFAULT_LIGHT: &str = "duolo.theme-light/light";

/// The built-in theme a gone choice falls back to: the mode its id names (`…/light` or `…/dark`).
fn built_in_of(id: &str) -> &'static str {
    if id.ends_with("/light") {
        DEFAULT_LIGHT
    } else {
        DEFAULT_DARK
    }
}

/// One theme a plugin offers.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeInfo {
    /// `<plugin id>/<theme id>`, what settings store.
    pub id: String,
    pub plugin: String,
    /// In the current language.
    pub label: String,
    pub base: Base,
    /// Groups the variants of one look; `None` means the plugin groups them.
    pub family: Option<String>,
    pub resolved: Resolved,
    pub wallpaper: Option<WallpaperInfo>,
}

/// A theme's wallpaper with defaults filled in. The file is served as `duolo-plugin://…/<plugin>/<file>`.
#[derive(Debug, Clone, PartialEq)]
pub struct WallpaperInfo {
    pub plugin: String,
    /// Relative to the plugin folder.
    pub file: String,
    pub video: bool,
    /// Pixels, 0–64.
    pub blur: u32,
    /// 0–1: how strongly it shows over the background color.
    pub opacity: f64,
    /// Where it shows through: `sidebar`, `terminal`.
    pub behind: Vec<String>,
}

/// How strongly a wallpaper shows when the theme doesn't say: enough to see, quiet enough to read over.
pub const WALLPAPER_OPACITY: f64 = 0.3;

impl WallpaperInfo {
    /// `None` when the manifest names neither an image nor a video (or both: `check` reports that).
    fn new(plugin: &str, spec: &Wallpaper) -> Option<Self> {
        let (file, video) = match (&spec.image, &spec.video) {
            (Some(image), None) => (image.clone(), false),
            (None, Some(video)) => (video.clone(), true),
            _ => return None,
        };
        let behind = match spec.behind.is_empty() {
            true => vec!["sidebar".into(), "terminal".into()],
            false => spec.behind.clone(),
        };
        Some(Self {
            plugin: plugin.to_string(),
            file,
            video,
            blur: spec.blur.unwrap_or(0).min(64),
            opacity: spec.opacity.unwrap_or(WALLPAPER_OPACITY).clamp(0.0, 1.0),
            behind,
        })
    }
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
                family: spec.family.clone(),
                resolved: resolve(&spec.id, spec.base, &spec.colors, &spec.terminal),
                wallpaper: spec.wallpaper.as_ref().and_then(|w| WallpaperInfo::new(&manifest.id, w)),
            });
        }
    }
    out
}

/// Only validated, local resources and bounded metrics reach the desktop renderer.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Visuals {
    pub plugin: String,
    pub fonts: Vec<duolo_plugin_api::manifest::FontSpec>,
    pub icons: BTreeMap<String, String>,
    pub styles: Vec<duolo_plugin_api::manifest::StyleSpec>,
}

pub fn visuals(registry: &Registry) -> Vec<Visuals> {
    let mut result: Vec<_> = registry
        .active()
        .filter_map(|plugin| {
            let c = &plugin.manifest.as_ref()?.contributes;
            if c.fonts.is_empty() && c.icon_themes.is_empty() && c.styles.is_empty() {
                return None;
            }
            Some(Visuals {
                plugin: plugin.id(),
                fonts: c.fonts.clone(),
                icons: c.icon_themes.iter().flat_map(|t| t.icons.clone()).collect(),
                styles: c.styles.clone(),
            })
        })
        .collect();
    result.sort_by(|a, b| a.plugin.cmp(&b.plugin));
    result
}

/// A sound a plugin plays for an event, served as `duolo-plugin://…/<plugin>/<file>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundInfo {
    pub event: SoundEvent,
    pub plugin: String,
    pub file: String,
}

/// Sounds of the active plugins, in the same order as [`themes`]. The UI prefers the shown theme's plugin
/// when several offer a sound for the same event.
pub fn sounds(registry: &Registry) -> Vec<SoundInfo> {
    let mut plugins: Vec<_> = registry.active().collect();
    plugins.sort_by_key(|p| (p.origin != Origin::Builtin, p.id()));
    let mut out = Vec::new();
    for plugin in plugins {
        let Some(manifest) = &plugin.manifest else { continue };
        for spec in &manifest.contributes.sounds {
            out.push(SoundInfo { event: spec.event, plugin: manifest.id.clone(), file: spec.file.clone() });
        }
    }
    out
}

/// The phone's palette (names as in the phone apps) from a resolved theme's CSS variables.
/// Phone-only colors are derived: `greenSoft` tints the background with the brand color, and `greenText` is
/// the brand color when it reads on the background, else halfway to the text color.
pub fn phone_palette(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    const FROM_DESKTOP: &[(&str, &str)] = &[
        ("bg", "bg"),
        ("raised", "sunken"),
        ("bubble", "control"),
        ("button", "control-hover"),
        ("text", "text"),
        ("muted", "muted"),
        ("dim", "dim"),
        ("line", "line"),
        ("green", "brand"),
        ("onGreen", "on-brand"),
        ("wait", "need"),
        ("bad", "danger"),
        ("write", "write"),
        ("review", "review"),
        ("gray", "idle"),
    ];
    let color = |name: &str| vars.get(name).and_then(|v| Rgb::parse(v));
    let mut out: BTreeMap<String, String> = FROM_DESKTOP
        .iter()
        .filter_map(|(phone, desktop)| color(desktop).map(|c| (phone.to_string(), c.hex())))
        .collect();
    if let (Some(bg), Some(text), Some(brand)) = (color("bg"), color("text"), color("brand")) {
        let readable = if contrast(brand, bg) >= 3.0 { brand } else { mix(brand, text, 0.5) };
        out.insert("greenText".into(), readable.hex());
        out.insert("greenSoft".into(), mix(bg, brand, 0.12).hex());
    }
    out
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let channel = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * t).round() as u8;
    Rgb(channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
}

/// The theme to send to the phone: `None` until the user picks a theme on the computer, so phones keep their
/// own light and dark look by default. Following the system sends the light and the dark theme; a fixed
/// theme is used for both.
pub fn phone_theme(themes: &[ThemeInfo], settings: &Settings) -> Option<PhoneTheme> {
    settings.theme.as_ref()?;
    let choice = Choice::from_settings(settings);
    let light = choice.pick(false, themes)?;
    let dark = choice.pick(true, themes)?;
    Some(PhoneTheme { light: phone_palette(&light.resolved.vars), dark: phone_palette(&dark.resolved.vars) })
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
    /// turned off) falls back to the built-in one of the mode its id names.
    pub fn pick<'a>(&self, system_dark: bool, available: &'a [ThemeInfo]) -> Option<&'a ThemeInfo> {
        let (wanted, fallback) = match self.theme.as_str() {
            AUTO if system_dark => (self.dark.as_str(), DEFAULT_DARK),
            AUTO => (self.light.as_str(), DEFAULT_LIGHT),
            theme => (theme, built_in_of(theme)),
        };
        let find = |id: &str| available.iter().find(|t| t.id == id);
        let base = if fallback == DEFAULT_LIGHT { Base::Light } else { Base::Dark };
        find(wanted)
            .or_else(|| find(fallback))
            .or_else(|| available.iter().find(|t| t.base == base))
            .or_else(|| available.first())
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
        Registry::load_from(dir, state, &crate::registry::test_builtins())
    }

    #[test]
    fn lists_built_ins_first_then_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let list = themes(&registry(dir.path(), PluginState::default()));
        let ids: Vec<&str> = list.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids[0], DEFAULT_DARK, "the default dark theme comes first");
        assert_eq!(ids.last().copied(), Some("acme.sakura/sakura"), "plugins come after the built-ins");
        assert!(ids.contains(&DEFAULT_LIGHT));
        // Every built-in theme names its family, so Appearance shows one card per look.
        assert!(list.iter().filter(|t| t.plugin.starts_with("duolo.")).all(|t| t.family.is_some()));
        let sakura = list.iter().find(|t| t.id == "acme.sakura/sakura").unwrap();
        assert_eq!((sakura.label.as_str(), sakura.base, sakura.family.as_deref()), ("Sakura", Base::Light, None));
        assert_eq!(sakura.resolved.vars["bg"], "#fff5f7");
        assert_eq!(list[0].resolved.vars["bg"], "#0a0a0c", "the default dark theme is the near-black canvas");
    }

    #[test]
    fn built_in_themes_resolve_without_warnings() {
        let dir = tempfile::tempdir().unwrap();
        for theme in themes(&registry(dir.path(), PluginState::default())) {
            assert_eq!(theme.resolved.problems, [], "{} has colors that are hard to read", theme.id);
        }
    }

    #[test]
    fn wallpapers_get_defaults() {
        let spec = |text: &str| -> Wallpaper { toml::from_str(text).unwrap() };
        let image = WallpaperInfo::new("acme.sakura", &spec("image = \"a.webp\"")).unwrap();
        assert_eq!(
            (image.file.as_str(), image.video, image.blur, image.opacity),
            ("a.webp", false, 0, WALLPAPER_OPACITY)
        );
        assert_eq!(image.behind, ["sidebar", "terminal"], "both when the theme doesn't say");
        let video =
            WallpaperInfo::new("p.x", &spec("video = \"v.mp4\"\nblur = 99\nopacity = 2.0\nbehind = [\"terminal\"]"))
                .unwrap();
        assert_eq!((video.video, video.blur, video.opacity, video.behind.len()), (true, 64, 1.0, 1));
        assert_eq!(WallpaperInfo::new("p.x", &spec("blur = 3")), None);
        assert_eq!(WallpaperInfo::new("p.x", &spec("image = \"a.webp\"\nvideo = \"v.mp4\"")), None);
    }

    #[test]
    fn themes_carry_their_wallpaper() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("acme.sakura");
        std::fs::create_dir_all(path.join("assets")).unwrap();
        std::fs::write(path.join("assets/sky.webp"), b"img").unwrap();
        let manifest = format!("{THEME}wallpaper = {{ image = \"assets/sky.webp\", behind = [\"sidebar\"] }}\n");
        std::fs::write(path.join(duolo_plugin_api::MANIFEST_FILE), manifest).unwrap();
        let list = themes(&Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins()));
        let wallpaper =
            list.iter().find(|t| t.id == "acme.sakura/sakura").unwrap().wallpaper.as_ref().expect("wallpaper");
        assert_eq!((wallpaper.plugin.as_str(), wallpaper.file.as_str()), ("acme.sakura", "assets/sky.webp"));
        assert!(list[0].wallpaper.is_none());
    }

    #[test]
    fn lists_sounds_of_active_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("acme.sakura");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("ding.ogg"), b"snd").unwrap();
        let manifest = format!("{THEME}[[contributes.sounds]]\nevent = \"needs_you\"\nfile = \"ding.ogg\"\n");
        std::fs::write(path.join(duolo_plugin_api::MANIFEST_FILE), manifest).unwrap();
        let found = sounds(&Registry::load_from(dir.path(), PluginState::default(), &crate::registry::test_builtins()));
        assert_eq!(
            found,
            [SoundInfo { event: SoundEvent::NeedsYou, plugin: "acme.sakura".into(), file: "ding.ogg".into() }]
        );
        let mut state = PluginState::default();
        state.plugins.insert("acme.sakura".into(), StateEntry { enabled: Some(false), ..Default::default() });
        assert_eq!(sounds(&Registry::load_from(dir.path(), state, &crate::registry::test_builtins())), []);
    }

    #[test]
    fn phone_palettes() {
        let dir = tempfile::tempdir().unwrap();
        let list = themes(&registry(dir.path(), PluginState::default()));
        let theme = |id: &str| list.iter().find(|t| t.id == id).unwrap();
        let dark = phone_palette(&theme(DEFAULT_DARK).resolved.vars);
        assert_eq!((dark["bg"].as_str(), dark["text"].as_str()), ("#0a0a0c", "#e9eaee"));
        assert_eq!((dark["green"].as_str(), dark["greenText"].as_str()), ("#07c160", "#07c160"));
        assert_eq!(dark["wait"], "#d29922");
        assert_eq!(dark.len(), 17, "every phone color: {dark:?}");
        let light = phone_palette(&theme(DEFAULT_LIGHT).resolved.vars);
        assert_eq!((light["bg"].as_str(), light["button"].as_str()), ("#ffffff", "#e1e5ea"));
        assert_ne!(light["greenText"], "#07c160", "the brand green is too faint for text on white");
    }

    #[test]
    fn phones_follow_only_a_theme_the_user_picked() {
        let dir = tempfile::tempdir().unwrap();
        let list = themes(&registry(dir.path(), PluginState::default()));
        assert_eq!(phone_theme(&list, &Settings::default()), None, "untouched: phones keep their own look");
        let fixed = Settings { theme: Some("acme.sakura/sakura".into()), ..Default::default() };
        let theme = phone_theme(&list, &fixed).unwrap();
        assert_eq!(theme.light["bg"], "#fff5f7");
        assert_eq!(theme.light, theme.dark, "one theme for both modes");
        let auto = Settings { theme: Some(AUTO.into()), ..Default::default() };
        let theme = phone_theme(&list, &auto).unwrap();
        assert_eq!((theme.light["bg"].as_str(), theme.dark["bg"].as_str()), ("#ffffff", "#0a0a0c"));
    }

    #[test]
    fn turned_off_plugins_offer_no_themes() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = PluginState::default();
        state.plugins.insert("acme.sakura".into(), StateEntry { enabled: Some(false), ..Default::default() });
        let ids: Vec<String> = themes(&registry(dir.path(), state)).iter().map(|t| t.id.clone()).collect();
        assert!(!ids.iter().any(|id| id == "acme.sakura/sakura"), "a turned-off plugin offers no theme: {ids:?}");
    }

    #[test]
    fn disabled_builtins_stay_listed_but_offer_no_theme() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = duolo_core::Paths::at(tmp.path());
        // Every built-in plugin that offers themes, whatever it is called.
        let offering: Vec<String> = Registry::load(&paths, &crate::registry::test_builtins())
            .iter()
            .filter(|p| p.manifest.as_ref().is_some_and(|m| !m.contributes.themes.is_empty()))
            .map(|p| p.id().to_string())
            .collect();
        assert!(offering.len() > 2, "the built-in themes: {offering:?}");
        for id in &offering {
            crate::state::set_enabled(&paths.plugin_state_file(), id, false).unwrap();
        }
        let registry = Registry::load(&paths, &crate::registry::test_builtins());
        assert!(offering.iter().all(|id| registry.get(id).is_some()), "still listed");
        assert!(themes(&registry).is_empty());
        crate::state::set_enabled(&paths.plugin_state_file(), "duolo.theme-light", true).unwrap();
        let available = themes(&Registry::load(&paths, &crate::registry::test_builtins()));
        assert_eq!(Choice::from_settings(&Settings::default()).pick(true, &available).unwrap().id, DEFAULT_LIGHT);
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

        let gone_fixed = Settings { theme: Some("removed/light".into()), ..Default::default() };
        assert_eq!(pick(&gone_fixed, false), DEFAULT_LIGHT, "a removed fixed light theme stays light");
    }
}
