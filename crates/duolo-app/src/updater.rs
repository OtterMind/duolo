//! Duolo's own updates (tauri-plugin-updater). In the background it checks on the `UpdateSchedule`, and a new
//! version found is downloaded (its signature checked) but neither installed nor restarted into: Duolo may be
//! running in the background with agents at work (docs/design/background-service.md). The UI offers the restart
//! when the window is opened (`app-update` with `ready`); restarting marks the running agents so they resume
//! afterwards. Quitting Duolo for good installs a downloaded version on the way out, so the next start is the new one.
//!
//! 更新清单是 GitHub Releases 上的 `latest.json`，安装包用 `tauri.conf.json` 里的公钥校验签名（发版见 docs/release.md）。
//! 清单里没有这个系统的包（目前只发 Mac 版）或还没发过带清单的版本时查不到，设置里退回到"打开下载页"。

use std::sync::Mutex;

use crate::uptime::Kind;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use duolo_core::Settings;
use duolo_engine::{RestartMarks, UpdateSchedule};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, Updater, UpdaterExt};

use crate::view::AppUpdateView;
use crate::AppState;

/// 后台线程多久看一次该不该查。
const TICK: Duration = Duration::from_secs(60);

/// The new version found and not installed yet, what of it is downloaded, and the checking schedule.
#[derive(Default)]
pub struct Pending {
    update: Mutex<Option<Update>>,
    /// The downloaded package (its signature checked) and the version it is.
    downloaded: Mutex<Option<(String, Vec<u8>)>>,
    /// A download is under way.
    downloading: std::sync::atomic::AtomicBool,
    schedule: Mutex<UpdateSchedule>,
    /// Serializes installers. Once a full quit starts, later restart requests must stay out.
    quitting: Mutex<bool>,
    /// Consumed by the Windows updater after extraction, just before launching the installer.
    handoff: Mutex<Option<InstallExit>>,
}

enum InstallExit {
    Quit,
    Update(RestartMarks),
}

impl Pending {
    fn update(&self) -> Option<Update> {
        self.update.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The downloaded package, when it is the version found last.
    fn ready(&self, version: &str) -> Option<Vec<u8>> {
        let downloaded = self.downloaded.lock().unwrap_or_else(|p| p.into_inner());
        downloaded.as_ref().filter(|(v, _)| v == version).map(|(_, bytes)| bytes.clone())
    }

    fn is_ready(&self, version: &str) -> bool {
        self.downloaded.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|(v, _)| v == version)
    }
}

/// 注册状态并开始在后台定期检查。
pub fn start(app: &AppHandle) {
    app.manage(Pending::default());
    if cfg!(debug_assertions) {
        return;
    }
    let app = app.clone();
    let started = Instant::now();
    thread::spawn(move || loop {
        thread::sleep(TICK);
        let due = app
            .state::<Pending>()
            .schedule
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .due(started.elapsed(), SystemTime::now());
        if due && auto_check(&app) {
            if let Err(err) = tauri::async_runtime::block_on(check(&app)) {
                eprintln!("update check: {err:#}");
            }
        }
    });
}

/// 设置里有没有开着"自动检查更新"（没设置过时开着）。
pub fn auto_check(app: &AppHandle) -> bool {
    let path = app.state::<AppState>().engine().paths().settings_file();
    Settings::load(&path).unwrap_or_default().auto_check_updates()
}

pub fn set_auto_check(app: &AppHandle, on: bool) -> Result<()> {
    let path = app.state::<AppState>().engine().paths().settings_file();
    Settings::update(&path, |s| s.auto_check_updates = Some(on))
}

/// Checks once for a version that installs itself. One found is remembered, sent to the UI (`app-update`) and
/// downloaded in the background; none found forgets the one remembered before.
/// 开发时（debug 构建）总是没有，免得把开发中的程序换成发布版（设置里退回到下载页）。
pub async fn check(app: &AppHandle) -> Result<Option<AppUpdateView>> {
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    let result = updater(app)?.check().await.context("cannot check for updates");
    let pending = app.state::<Pending>();
    pending.schedule.lock().unwrap_or_else(|p| p.into_inner()).record(SystemTime::now(), result.is_ok());
    let update = result?;
    let view = update.as_ref().map(|u| view(u, pending.is_ready(&u.version)));
    *pending.update.lock().unwrap_or_else(|p| p.into_inner()) = update.clone();
    if let Some(view) = &view {
        let _ = app.emit("app-update", view);
    }
    if let Some(update) = update.filter(|u| !pending.is_ready(&u.version)) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { download(app, update).await });
    }
    Ok(view)
}

/// Downloads `update` (checking its signature) and keeps it for the restart; the UI hears it is ready.
async fn download(app: AppHandle, update: Update) {
    let pending = app.state::<Pending>();
    if pending.downloading.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let result = update.download(|_, _| {}, || {}).await;
    pending.downloading.store(false, std::sync::atomic::Ordering::Relaxed);
    match result {
        Ok(bytes) => {
            *pending.downloaded.lock().unwrap_or_else(|p| p.into_inner()) = Some((update.version.clone(), bytes));
            let _ = app.emit("app-update", view(&update, true));
        }
        // Tried again with the next check; installing downloads it as well.
        Err(err) => eprintln!("update download: {err:#}"),
    }
}

/// 之前查到的新版本（界面加载时取一次，事件可能在界面准备好之前就发了）。
pub fn pending(app: &AppHandle) -> Option<AppUpdateView> {
    let pending = app.state::<Pending>();
    pending.update().map(|u| view(&u, pending.is_ready(&u.version)))
}

/// Installs the new version and restarts into it; the agents running now resume their sessions afterwards
/// (`Engine::prepare_restart`). On Windows a failed installation resumes the sessions in the current version.
pub async fn install(app: AppHandle) -> Result<()> {
    let update = match app.state::<Pending>().update() {
        Some(update) => update,
        // 界面以为有新版本、这边没记着（例如刚被一次没查到的检查清掉）：再查一次。
        None => updater(&app)?.check().await?.context("no update available")?,
    };
    let bytes = match app.state::<Pending>().ready(&update.version) {
        Some(bytes) => bytes,
        // 下载时校验签名，不对就不装。
        None => update.download(|_, _| {}, || {}).await.context("cannot download the update")?,
    };
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let pending = handle.state::<Pending>();
        let quitting = pending.quitting.lock().unwrap_or_else(|p| p.into_inner());
        anyhow::ensure!(!*quitting, "application is quitting");
        let env = handle.env();
        install_for_restart(
            cfg!(windows),
            || handle.state::<AppState>().engine().stage_restart(RestartMarks::default()),
            |marks| {
                *pending.handoff.lock().unwrap_or_else(|p| p.into_inner()) = marks.cloned().map(InstallExit::Update);
                let result = update.install(bytes).context("cannot install the update");
                let handed_off = pending.handoff.lock().unwrap_or_else(|p| p.into_inner()).take().is_none();
                if marks.is_some() && handed_off {
                    // Windows failed to launch the installer after Tauri tore down the UI.
                    // Restart the current binary; its normal startup consumes the saved sessions.
                    eprintln!("Windows installer returned after handoff: {result:?}");
                    tauri::process::restart(&env);
                }
                result
            },
            |marks| marks.cancel(&mut handle.state::<AppState>().engine()),
        )?;
        stop_for_exit(&handle, Kind::Update, None);
        handle.restart()
    })
    .await?
}

/// Windows exits inside install on success. Other platforms can leave agents alone until install succeeds.
fn install_for_restart<T>(
    installer_exits: bool,
    prepare: impl FnOnce() -> Result<T>,
    install: impl FnOnce(Option<&T>) -> Result<()>,
    cancel: impl FnOnce(T) -> Result<()>,
) -> Result<()> {
    if installer_exits {
        let marks = prepare()?;
        if let Err(err) = install(Some(&marks)) {
            cancel(marks)?;
            return Err(err);
        }
        Ok(())
    } else {
        install(None)?;
        prepare().map(drop)
    }
}

/// Stop for a full quit. A downloaded update can install, but must not relaunch the app or resume agents.
pub fn install_on_quit(app: &AppHandle) {
    let pending = app.state::<Pending>();
    let mut quitting = pending.quitting.lock().unwrap_or_else(|p| p.into_inner());
    if *quitting {
        return;
    }
    *quitting = true;
    let stop = app.state::<AppState>().engine().take_shutdown();
    stop();
    let Some(update) = pending.update() else { return };
    let Some(bytes) = pending.ready(&update.version) else { return };
    *pending.handoff.lock().unwrap_or_else(|p| p.into_inner()) = Some(InstallExit::Quit);
    if let Err(err) = update.restart_after_install(false).install(bytes) {
        eprintln!("update on quit: {err:#}");
    }
    if pending.handoff.lock().unwrap_or_else(|p| p.into_inner()).take().is_none() {
        // A failed Windows installer launch after Tauri cleanup still completes an explicit full quit.
        std::process::exit(0);
    }
}

fn stop_for_exit(app: &AppHandle, reason: Kind, staged: Option<RestartMarks>) {
    let state = app.state::<AppState>();
    let (root, stop) = {
        let mut engine = state.engine();
        if let Some(staged) = staged {
            // Tasks can start or stop while Windows extracts the package. Refresh the snapshot in one
            // transaction immediately before detaching the processes; the preflight marks survive an I/O error.
            if let Err(err) = engine.stage_restart(staged) {
                eprintln!("update: cannot refresh restart marks: {err:#}");
            }
        }
        (engine.paths().root().to_owned(), engine.take_shutdown())
    };
    if reason == Kind::Update {
        // Before quitting ends the hosts' `duolo serve`.
        crate::hosts::prepare_restart(&state);
    }
    stop();
    crate::uptime::stopped(&root, reason);
}

fn updater(app: &AppHandle) -> Result<Updater> {
    let handle = app.clone();
    Ok(app
        .updater_builder()
        .on_before_exit(move || {
            let pending = handle.state::<Pending>();
            let exit = pending.handoff.lock().unwrap_or_else(|p| p.into_inner()).take();
            match exit {
                Some(InstallExit::Update(marks)) => stop_for_exit(&handle, Kind::Update, Some(marks)),
                Some(InstallExit::Quit) => stop_for_exit(&handle, Kind::Quit, None),
                None => {}
            }
            handle.cleanup_before_exit();
        })
        .build()?)
}

fn view(update: &Update, ready: bool) -> AppUpdateView {
    AppUpdateView { version: update.version.clone(), notes: update.body.clone(), ready }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn restart_marks_follow_the_installers_exit_behavior() {
        for (exits, succeeds, expected) in [
            (true, true, vec!["prepare", "install"]),
            (true, false, vec!["prepare", "install", "cancel"]),
            (false, true, vec!["install", "prepare"]),
            (false, false, vec!["install"]),
        ] {
            let steps = RefCell::new(Vec::new());
            let result = install_for_restart(
                exits,
                || {
                    steps.borrow_mut().push("prepare");
                    Ok(7)
                },
                |marks| {
                    assert_eq!(marks.is_some(), exits);
                    steps.borrow_mut().push("install");
                    anyhow::ensure!(succeeds, "installation failed");
                    Ok(())
                },
                |mark| {
                    assert_eq!(mark, 7);
                    steps.borrow_mut().push("cancel");
                    Ok(())
                },
            );
            assert_eq!(result.is_ok(), succeeds);
            assert_eq!(steps.into_inner(), expected);
        }
        let result = install_for_restart(
            true,
            || anyhow::bail!("state unavailable"),
            |_| panic!("installer ran"),
            |(): ()| panic!("nothing was marked"),
        );
        assert!(result.is_err());
    }
}
