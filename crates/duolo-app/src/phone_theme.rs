//! The theme sent to the phone with the overview (`Overview::theme`). The overview is rebuilt often, so the
//! palette is worked out only when the choice may have changed: at startup, when Appearance opens, and when
//! the user picks a theme.

use std::sync::{Mutex, OnceLock};

use duolo_core::wire::PhoneTheme;
use duolo_core::{Paths, Settings};
use duolo_plugin_host::themes::{phone_theme, themes};
use duolo_plugin_host::Registry;

fn cell() -> &'static Mutex<Option<PhoneTheme>> {
    static CURRENT: OnceLock<Mutex<Option<PhoneTheme>>> = OnceLock::new();
    CURRENT.get_or_init(|| Mutex::new(None))
}

/// The theme for the phone right now.
pub fn current() -> Option<PhoneTheme> {
    cell().lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Reads the plugins and settings again. Reads files, so never call it holding the engine lock.
pub fn refresh(paths: &Paths, registry: &Registry) {
    let settings = Settings::load(&paths.settings_file()).unwrap_or_default();
    let theme = phone_theme(&themes(registry), &settings);
    *cell().lock().unwrap_or_else(|p| p.into_inner()) = theme;
}
