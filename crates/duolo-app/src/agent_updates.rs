//! Newer releases of the installed agents, checked in the background at most twice a day
//! (`duolo_engine::UpdateSchedule::agents`) and kept on disk (`AgentUpdates`), so restarting Duolo neither asks npm
//! again nor loses the hint. The UI hears of each result (`agent-updates`) and shows the count on the update button
//! at the foot of the sidebar; nothing is installed without the user.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use duolo_core::{AgentKind, Settings};
use duolo_engine::{AgentUpdates, UpdateSchedule};
use tauri::{AppHandle, Emitter, Manager};

use crate::view::AgentUpdatesView;
use crate::AppState;

/// How often the background thread looks whether a check is due.
const TICK: Duration = Duration::from_secs(60);

pub struct State {
    path: PathBuf,
    updates: Mutex<AgentUpdates>,
    schedule: Mutex<UpdateSchedule>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn init(app: &AppHandle) {
    let path = app.state::<AppState>().paths().agent_updates_file();
    let updates = AgentUpdates::load(&path);
    let schedule = UpdateSchedule::agents(updates.checked());
    app.manage(State { path, updates: Mutex::new(updates), schedule: Mutex::new(schedule) });
}

/// Starts checking in the background. Development builds check too: it changes nothing on the computer.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    let started = Instant::now();
    thread::spawn(move || loop {
        thread::sleep(TICK);
        let due = lock(&app.state::<State>().schedule).due(started.elapsed(), SystemTime::now());
        if due && enabled(&app) {
            // The registry is copied out, so the lookups run without the engine lock.
            let agents = app.state::<AppState>().engine().available_agents();
            let result = duolo_engine::agent_versions(&agents);
            if let Err(err) = &result {
                eprintln!("agent update check: {err:#}");
            }
            record(&app, &result);
        }
    });
}

/// Keeps the result of a check, the background's or the one the settings ran, and tells the UI.
pub fn record(app: &AppHandle, result: &Result<Vec<(AgentKind, Option<String>)>>) {
    let state = app.state::<State>();
    let now = SystemTime::now();
    lock(&state.schedule).record(now, result.is_ok());
    change(app, |updates| updates.record(now, result));
}

/// No hint for `version` of `agent` until a newer one comes out; `unreachable` when an update ended without reaching it.
pub fn dismiss(app: &AppHandle, agent: &str, version: &str, unreachable: bool) {
    change(app, |updates| match unreachable {
        true => updates.unreachable(agent, version),
        false => updates.dismiss(agent, version),
    });
}

fn change(app: &AppHandle, edit: impl FnOnce(&mut AgentUpdates)) {
    let state = app.state::<State>();
    let saved = {
        let mut updates = lock(&state.updates);
        edit(&mut updates);
        updates.save(&state.path)
    };
    if let Err(err) = saved {
        eprintln!("agent updates: cannot save: {err:#}");
        duolo_core::errors::failed("agent_updates.save", &err);
    }
    let _ = app.emit("agent-updates", view(app));
}

pub fn view(app: &AppHandle) -> AgentUpdatesView {
    let updates = lock(&app.state::<State>().updates).clone();
    AgentUpdatesView {
        enabled: enabled(app),
        latest: updates.latest,
        dismissed: updates.dismissed,
        unreachable: updates.unreachable,
    }
}

/// "Check for agent updates in the background" (on when never set).
pub fn enabled(app: &AppHandle) -> bool {
    let path = app.state::<AppState>().paths().settings_file();
    Settings::load(&path).unwrap_or_default().check_agent_updates()
}

pub fn set_enabled(app: &AppHandle, on: bool) -> Result<()> {
    let path = app.state::<AppState>().paths().settings_file();
    Settings::update(&path, |s| s.check_agent_updates = Some(on))?;
    let _ = app.emit("agent-updates", view(app));
    Ok(())
}
