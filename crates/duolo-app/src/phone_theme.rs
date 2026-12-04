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

/// The background color of the chosen theme for the system's mode, as RGB, for the native window at startup.
/// `None` when the user never picked a theme: the window keeps its configured dark background.
pub fn window_background(dark: bool) -> Option<[u8; 3]> {
    background_of(&current()?, dark)
}

fn background_of(theme: &PhoneTheme, dark: bool) -> Option<[u8; 3]> {
    let palette = if dark { &theme.dark } else { &theme.light };
    let hex = palette.get("bg")?.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_background_follows_the_mode() {
        let palette = |bg: &str| [("bg".to_string(), bg.to_string())].into_iter().collect();
        let theme = PhoneTheme { light: palette("#fff5f7"), dark: palette("#161616") };
        assert_eq!(background_of(&theme, false), Some([0xff, 0xf5, 0xf7]));
        assert_eq!(background_of(&theme, true), Some([0x16, 0x16, 0x16]));
        let broken = PhoneTheme { light: palette("white"), dark: palette("#12345") };
        assert_eq!((background_of(&broken, false), background_of(&broken, true)), (None, None));
        assert_eq!(background_of(&PhoneTheme::default(), true), None);
    }
}
