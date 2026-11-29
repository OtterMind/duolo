//! Duolo 自己的自动更新（tauri-plugin-updater）：在后台按 `UpdateSchedule` 的节奏检查，查到新版本时告诉界面
//! （`app-update` 事件），用户点"更新并重启"后下载、校验签名、安装、重启。
//!
//! 更新清单是 GitHub Releases 上的 `latest.json`，安装包用 `tauri.conf.json` 里的公钥校验签名（发版见 docs/release.md）。
//! 清单里没有这个系统的包（目前只发 Mac 版）或还没发过带清单的版本时查不到，设置里退回到"打开下载页"。

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use duolo_core::Settings;
use duolo_engine::UpdateSchedule;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, Updater, UpdaterExt};

use crate::view::AppUpdateView;
use crate::AppState;

/// 后台线程多久看一次该不该查。
const TICK: Duration = Duration::from_secs(60);

/// 查到的、还没装的新版本，和检查的节奏。
#[derive(Default)]
pub struct Pending {
    update: Mutex<Option<Update>>,
    schedule: Mutex<UpdateSchedule>,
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
    settings(app).auto_check_updates.unwrap_or(true)
}

pub fn set_auto_check(app: &AppHandle, on: bool) -> Result<()> {
    let path = app.state::<AppState>().engine().paths().settings_file();
    let mut settings = Settings::load(&path)?;
    settings.auto_check_updates = Some(on);
    settings.save(&path)
}

fn settings(app: &AppHandle) -> Settings {
    let path = app.state::<AppState>().engine().paths().settings_file();
    Settings::load(&path).unwrap_or_default()
}

/// 查一次有没有能自动安装的新版本。查到时记下来并发 `app-update` 事件；没有时清掉之前记下的。
/// 开发时（debug 构建）总是没有，免得把开发中的程序换成发布版（设置里退回到下载页）。
pub async fn check(app: &AppHandle) -> Result<Option<AppUpdateView>> {
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    let result = updater(app)?.check().await.context("cannot check for updates");
    let pending = app.state::<Pending>();
    pending.schedule.lock().unwrap_or_else(|p| p.into_inner()).record(SystemTime::now(), result.is_ok());
    let update = result?;
    let view = update.as_ref().map(view);
    *pending.update.lock().unwrap_or_else(|p| p.into_inner()) = update;
    if let Some(view) = &view {
        let _ = app.emit("app-update", view);
    }
    Ok(view)
}

/// 之前查到的新版本（界面加载时取一次，事件可能在界面准备好之前就发了）。
pub fn pending(app: &AppHandle) -> Option<AppUpdateView> {
    app.state::<Pending>().update.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(view)
}

/// 下载、校验签名、安装，然后结束所有 Agent 并重启。成功时不返回。
/// 下载或安装失败时 Agent 照常运行（Windows 上安装程序接手前才结束 Agent，见 `updater`）。
pub async fn install(app: AppHandle) -> Result<()> {
    let update = app.state::<Pending>().update.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let update = match update {
        Some(update) => update,
        // 界面以为有新版本、这边没记着（例如刚被一次没查到的检查清掉）：再查一次。
        None => updater(&app)?.check().await?.context("no update available")?,
    };
    // 下载时校验签名，不对就不装。
    let bytes = update.download(|_, _| {}, || {}).await.context("cannot download the update")?;
    let handle = app.clone();
    // 安装要写文件、结束 Agent 要等进程退出，不占着异步线程。
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        update.install(bytes).context("cannot install the update")?;
        handle.state::<AppState>().engine().shutdown();
        Ok(())
    })
    .await??;
    app.restart()
}

/// 按 `tauri.conf.json` 的 `plugins.updater` 建的更新器。
fn updater(app: &AppHandle) -> Result<Updater> {
    let handle = app.clone();
    Ok(app
        .updater_builder()
        // Windows 上安装程序接手后程序直接退出，不经过 `RunEvent::Exit`：先结束 Agent。
        .on_before_exit(move || {
            handle.state::<AppState>().engine().shutdown();
            handle.cleanup_before_exit();
        })
        .build()?)
}

fn view(update: &Update) -> AppUpdateView {
    AppUpdateView { version: update.version.clone(), notes: update.body.clone() }
}
