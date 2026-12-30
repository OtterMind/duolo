//! Running in the background (docs/design/background-service.md): no window and, on macOS, no Dock icon, but an
//! icon in the menu bar / system tray. Agents, the phone link, automations and the bot carry on as usual; the
//! window comes back from the tray, by opening Duolo again, from `duolo` in a terminal or from a notification.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Manager};

use crate::AppState;

const TRAY_ID: &str = "duolo-background";

#[derive(Debug, Default)]
pub struct Background {
    on: AtomicBool,
    /// What the tray shows now, so it is rebuilt only when something changed.
    shown: Mutex<Option<TrayStatus>>,
}

/// Everything the tray menu shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TrayStatus {
    working: usize,
    waiting: usize,
    link: duolo_link::Status,
    locale: String,
}

impl Background {
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }
}

/// Hide only after the tray and its Open menu are ready. Without a tray, keep a normal
/// minimized window so the task switcher can restore it, including on a background login.
pub fn enter(app: &AppHandle) {
    let state = app.state::<AppState>();
    let snapshot = state.snapshot(&mut state.engine());
    let status = tray_status(&state, snapshot.running, snapshot.needs_input);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = handle.get_webview_window("main") else { return };
        let tray_ready = crate::platform::tray_available()
            && match show_tray(&handle, &status) {
                Ok(()) => true,
                Err(err) => {
                    eprintln!("tray: {err:#}");
                    duolo_core::errors::failed_std("tray.show", &err);
                    false
                }
            };
        if tray_ready && window.hide().is_ok() {
            let state = handle.state::<AppState>();
            *state.background.shown.lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
            state.background.on.store(true, Ordering::Relaxed);
            #[cfg(target_os = "macos")]
            let _ = handle.set_dock_visibility(false);
        } else {
            // Building a menu can fail after creating the icon; remove that partial tray too.
            if handle.state::<AppState>().background.is_on() {
                leave(&handle);
            } else if let Some(tray) = handle.tray_by_id(TRAY_ID) {
                let _ = tray.set_visible(false);
            }
            let _ = window.show();
            let _ = window.minimize();
        }
    });
}

fn show_tray(app: &AppHandle, status: &TrayStatus) -> tauri::Result<()> {
    let tray = match app.tray_by_id(TRAY_ID) {
        Some(tray) => tray,
        None => build_tray(app)?,
    };
    update_tray(app, &tray, status)?;
    tray.set_visible(true)
}

/// Back from the background: the Dock icon returns and the tray icon goes away. The caller shows the window.
pub fn leave(app: &AppHandle) {
    if !app.state::<AppState>().background.on.swap(false, Ordering::Relaxed) {
        return;
    }
    #[cfg(target_os = "macos")]
    let _ = app.set_dock_visibility(true);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(false);
    }
}

/// Brings the tray up to date; called with each snapshot while in the background.
pub fn refresh(app: &AppHandle, working: usize, waiting: usize) {
    let state = app.state::<AppState>();
    if !state.background.is_on() {
        return;
    }
    let status = tray_status(&state, working, waiting);
    {
        let mut shown = state.background.shown.lock().unwrap_or_else(|p| p.into_inner());
        if shown.as_ref() == Some(&status) {
            return;
        }
        *shown = Some(status.clone());
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(tray) = handle.tray_by_id(TRAY_ID) else { return };
        if let Err(err) = update_tray(&handle, &tray, &status) {
            eprintln!("tray: {err:#}");
            duolo_core::errors::failed_std("tray.show", &err);
        }
    });
}

fn tray_status(state: &AppState, working: usize, waiting: usize) -> TrayStatus {
    let link = state.link.get().map_or(duolo_link::Status::Off, |(link, _)| link.status());
    TrayStatus { working, waiting, link, locale: duolo_core::i18n::locale().to_string() }
}

fn build_tray(app: &AppHandle) -> tauri::Result<TrayIcon> {
    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Duolo")
        .menu(&Menu::new(app)?)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()));
    #[cfg(target_os = "macos")]
    let builder = builder.icon(template_icon()).icon_as_template(true);
    #[cfg(not(target_os = "macos"))]
    let builder = match app.default_window_icon() {
        Some(icon) => builder.icon(icon.clone()),
        None => builder,
    };
    // Windows: a left click opens Duolo, the menu is on the right button (as other tray apps do).
    #[cfg(windows)]
    let builder = builder.show_menu_on_left_click(false).on_tray_icon_event(|tray, event| {
        use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            crate::show_main_window(tray.app_handle());
        }
    });
    builder.build(app)
}

fn link_label(status: &duolo_link::Status) -> Option<&'static str> {
    use duolo_link::Status;
    match status {
        Status::Off => None,
        Status::Connecting => Some("phone.connecting"),
        Status::Online => Some("phone.online"),
        Status::Paused => Some("tray.remotePaused"),
        Status::Offline { .. } => Some("tray.remoteOffline"),
    }
}

fn update_tray(app: &AppHandle, tray: &TrayIcon, status: &TrayStatus) -> tauri::Result<()> {
    let summary = match (status.working, status.waiting) {
        (0, 0) => duolo_core::t("tray.idle"),
        (working, 0) => duolo_core::tf("tray.working", &[("count", &working)]),
        (0, waiting) => duolo_core::tf("tray.waiting", &[("count", &waiting)]),
        (working, waiting) => duolo_core::tf("tray.workingWaiting", &[("working", &working), ("waiting", &waiting)]),
    };
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(app, "open", duolo_core::t("tray.open"), true, None::<&str>)?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    // Clicking the summary opens Duolo too: the tasks it counts are there.
    menu.append(&MenuItem::with_id(app, "summary", summary, true, None::<&str>)?)?;
    if let Some(label) = link_label(&status.link) {
        menu.append(&MenuItem::with_id(app, "phone-status", duolo_core::t(label), false, None::<&str>)?)?;
        let paused = status.link == duolo_link::Status::Paused;
        let label = duolo_core::t("tray.pauseRemote");
        menu.append(&CheckMenuItem::with_id(app, "pause", label, true, paused, None::<&str>)?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, "quit", duolo_core::t("menu.quit"), true, None::<&str>)?)?;
    tray.set_menu(Some(menu))?;
    // The macOS menu bar shows how many tasks wait for you next to the icon.
    #[cfg(target_os = "macos")]
    tray.set_title((status.waiting > 0).then(|| status.waiting.to_string()))?;
    tray.set_tooltip(Some(match status.waiting {
        0 => "Duolo".to_string(),
        n => format!("Duolo · {}", duolo_core::tf("tray.waiting", &[("count", &n)])),
    }))?;
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "open" | "summary" => crate::show_main_window(app),
        "pause" => {
            let state = app.state::<AppState>();
            if let Some((link, _)) = state.link.get() {
                link.set_paused(!link.paused());
            }
            // Not here: menus are handled on the main thread, which mustn't wait for the engine.
            let app = app.clone();
            std::thread::spawn(move || {
                let state = app.state::<AppState>();
                let snapshot = state.snapshot(&mut state.engine());
                refresh(&app, snapshot.running, snapshot.needs_input);
            });
        }
        "quit" => crate::request_full_quit(app.clone()),
        _ => {}
    }
}

/// The menu bar icon: Duolo's mark (a ring with a disc over its left side) as a template image, so macOS draws
/// it in the menu bar's own color.
#[cfg(any(target_os = "macos", test))]
fn template_icon() -> tauri::image::Image<'static> {
    const SIZE: u32 = 36;
    const SAMPLES: u32 = 4;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let at = |pixel: u32, sample: u32| {
                        20.0 + (f64::from(pixel) + (f64::from(sample) + 0.5) / f64::from(SAMPLES)) * 60.0
                            / f64::from(SIZE)
                    };
                    if inside_mark(at(x, sx), at(y, sy)) {
                        hits += 1;
                    }
                }
            }
            rgba.extend_from_slice(&[0, 0, 0, (hits * 255 / (SAMPLES * SAMPLES)) as u8]);
        }
    }
    tauri::image::Image::new_owned(rgba, SIZE, SIZE)
}

/// Whether a point of the 100×100 mark (as drawn in `app/src/components/DuoloMark.tsx`) is filled.
#[cfg(any(target_os = "macos", test))]
fn inside_mark(x: f64, y: f64) -> bool {
    let distance = |cx: f64| ((x - cx).powi(2) + (y - 50.0).powi(2)).sqrt();
    distance(43.4) <= 20.8 || (16.0..=20.8).contains(&distance(56.6))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_distinguishes_an_unconfigured_link_from_a_disconnected_or_paused_one() {
        use duolo_link::Status;
        assert_eq!(super::link_label(&Status::Off), None);
        assert_eq!(super::link_label(&Status::Connecting), Some("phone.connecting"));
        assert_eq!(super::link_label(&Status::Online), Some("phone.online"));
        assert_eq!(super::link_label(&Status::Paused), Some("tray.remotePaused"));
        assert_eq!(super::link_label(&Status::Offline { error: "network".into() }), Some("tray.remoteOffline"));
    }

    #[test]
    fn the_mark_is_a_disc_over_a_ring() {
        assert!(inside_mark(43.4, 50.0), "the disc is filled");
        assert!(inside_mark(56.6 + 18.0, 50.0), "the ring is filled");
        assert!(!inside_mark(56.6 + 10.0, 50.0), "the ring's hole is empty");
        assert!(!inside_mark(10.0, 10.0), "the corners are empty");
    }

    #[test]
    fn the_template_icon_is_square_and_has_both_ink_and_space() {
        let icon = template_icon();
        assert_eq!((icon.width(), icon.height()), (36, 36));
        let alphas: Vec<u8> = icon.rgba().chunks(4).map(|px| px[3]).collect();
        assert!(alphas.contains(&255) && alphas.contains(&0));
    }
}
