//! The voice shortcut: ⌥Space (Alt+Space) unless you pick another one, a global hotkey that works with Duolo in
//! the background and needs no system permission (macOS `RegisterEventHotKey`, Windows `RegisterHotKey`, X11 key
//! grabs; Wayland has no global hotkeys).
//!
//! Press it to start talking and again to insert what you said; held down while talking, letting go inserts. While
//! a recording lasts ↵ sends and Esc discards, so those two are global hotkeys too, but only for that long.
//!
//! Events go to the UI as `voice-key`: `down` / `up` for the shortcut, `enter` / `escape` while recording.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcut, Modifiers, Shortcut, ShortcutState};

/// How often to try again while another program holds the shortcut.
const RETRY_INTERVAL: Duration = Duration::from_secs(3);

// Odd generations are enabled. A transition invalidates pending starts and transcriptions.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn set_enabled(enabled: bool) -> bool {
    let mut current = GENERATION.load(Ordering::SeqCst);
    while (current % 2 == 1) != enabled {
        match GENERATION.compare_exchange(current, current.wrapping_add(1), Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(latest) => current = latest,
        }
    }
    false
}

pub fn generation() -> Result<u64, duolo_core::UserError> {
    let n = GENERATION.load(Ordering::SeqCst);
    (n % 2 == 1).then_some(n).ok_or_else(unavailable)
}

pub fn unavailable() -> duolo_core::UserError {
    duolo_core::UserError::VoiceOff
}

pub fn check(n: u64) -> Result<(), duolo_core::UserError> {
    (generation()? == n).then_some(()).ok_or_else(unavailable)
}

/// The shortcuts you can pick from (Settings → Voice input), each with Space. Written the macOS way; the UI shows the Windows /
/// Linux form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// ⌥Space / Alt+Space.
    Alt,
    /// ⌃⌥Space / Ctrl+Alt+Space.
    CtrlAlt,
    /// ⌘⇧Space / Ctrl+Shift+Space.
    ModShift,
}

impl Preset {
    const ALL: [Preset; 3] = [Preset::Alt, Preset::CtrlAlt, Preset::ModShift];

    /// The id kept in settings.json (`voice_shortcut`); an unknown or missing one is the default.
    pub fn from_id(id: Option<&str>) -> Preset {
        Self::ALL.into_iter().find(|p| Some(p.id()) == id).unwrap_or(Preset::Alt)
    }

    pub fn id(self) -> &'static str {
        match self {
            Preset::Alt => "alt-space",
            Preset::CtrlAlt => "ctrl-alt-space",
            Preset::ModShift => "mod-shift-space",
        }
    }

    /// For the native menu (macOS only).
    #[cfg(target_os = "macos")]
    pub fn accelerator(self) -> &'static str {
        match self {
            Preset::Alt => "Alt+Space",
            Preset::CtrlAlt => "Ctrl+Alt+Space",
            Preset::ModShift => "CmdOrCtrl+Shift+Space",
        }
    }

    fn shortcut(self) -> Shortcut {
        let cmd = if cfg!(target_os = "macos") { Modifiers::SUPER } else { Modifiers::CONTROL };
        let mods = match self {
            Preset::Alt => Modifiers::ALT,
            Preset::CtrlAlt => Modifiers::CONTROL | Modifiers::ALT,
            Preset::ModShift => cmd | Modifiers::SHIFT,
        };
        Shortcut::new(Some(mods), Code::Space)
    }
}

static PRESET: AtomicU8 = AtomicU8::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Registering the shortcut failed: another program holds it.
static TAKEN: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);
static APP: OnceLock<AppHandle> = OnceLock::new();

pub fn preset() -> Preset {
    Preset::ALL[PRESET.load(Ordering::SeqCst) as usize]
}

/// Switches to another shortcut; the listening thread moves over within a moment.
pub fn set_preset(preset: Preset) {
    let index = Preset::ALL.iter().position(|p| *p == preset).unwrap_or(0);
    PRESET.store(index as u8, Ordering::SeqCst);
}

/// Whether the shortcut works, for Settings → Voice input.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceKeyStatus {
    /// The shortcut is registered.
    pub active: bool,
    /// Another program holds it.
    pub taken: bool,
    /// The preset in use.
    pub shortcut: &'static str,
}

pub fn status() -> VoiceKeyStatus {
    VoiceKeyStatus {
        active: ACTIVE.load(Ordering::SeqCst),
        taken: TAKEN.load(Ordering::SeqCst),
        shortcut: preset().id(),
    }
}

fn enter() -> Shortcut {
    Shortcut::new(None, Code::Enter)
}

fn escape() -> Shortcut {
    Shortcut::new(None, Code::Escape)
}

/// Called when a recording starts and ends: ↵ and Esc are taken only while it lasts.
pub fn set_recording(recording: bool) {
    if RECORDING.swap(recording, Ordering::SeqCst) == recording {
        return;
    }
    let Some(shortcuts) = APP.get().and_then(|app| app.try_state::<GlobalShortcut<tauri::Wry>>()) else {
        return;
    };
    for key in [enter(), escape()] {
        let result = if recording { shortcuts.register(key) } else { shortcuts.unregister(key) };
        // Without them ↵ and Esc still work inside Duolo's window.
        if let Err(err) = result {
            eprintln!("voice: {key} while recording: {err}");
        }
    }
}

/// Adds the shortcut plugin and starts the thread that keeps the shortcut registered (only once).
///
/// Called on the main thread, from the app's setup: on Windows the plugin's hidden window receives the hotkeys and
/// has to belong to the thread that registers them (otherwise registering fails with "window of another thread").
pub fn start(app: AppHandle) {
    if APP.set(app.clone()).is_err() {
        return;
    }
    let plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(move |app, pressed, event| {
            let down = event.state() == ShortcutState::Pressed;
            if *pressed == preset().shortcut() {
                emit(app, if down { "down" } else { "up" });
            } else if down && RECORDING.load(Ordering::SeqCst) {
                if *pressed == enter() {
                    emit(app, "enter");
                } else if *pressed == escape() {
                    emit(app, "escape");
                }
            }
        })
        .build();
    if let Err(err) = app.plugin(plugin) {
        eprintln!("voice: cannot set up the shortcut: {err}");
        duolo_core::errors::failed_std("voice.shortcut", &err);
        return;
    }
    thread::spawn(move || loop {
        let registered = generation().is_ok() && run(&app);
        thread::sleep(if registered { Duration::from_millis(200) } else { RETRY_INTERVAL });
    });
}

/// Registers the chosen shortcut and holds it while voice is on and the choice stays. False when it couldn't.
fn run(app: &AppHandle) -> bool {
    let Some(shortcuts) = app.try_state::<GlobalShortcut<tauri::Wry>>() else {
        return false;
    };
    let preset = preset();
    let shortcut = preset.shortcut();
    if let Err(err) = shortcuts.register(shortcut) {
        // Say why once (another program may hold the keys), not every few seconds.
        if !TAKEN.swap(true, Ordering::SeqCst) {
            eprintln!("voice: cannot register {shortcut}: {err}");
        }
        return false;
    }
    TAKEN.store(false, Ordering::SeqCst);
    ACTIVE.store(true, Ordering::SeqCst);
    while generation().is_ok() && self::preset() == preset {
        thread::sleep(Duration::from_millis(200));
    }
    let _ = shortcuts.unregister(shortcut);
    ACTIVE.store(false, Ordering::SeqCst);
    true
}

fn emit(app: &AppHandle, what: &str) {
    if generation().is_ok() {
        let _ = app.emit("voice-key", what);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_and_default_to_alt_space() {
        for p in Preset::ALL {
            assert_eq!(Preset::from_id(Some(p.id())), p);
        }
        assert_eq!(Preset::from_id(None), Preset::Alt);
        assert_eq!(Preset::from_id(Some("fn")), Preset::Alt);
    }
}
