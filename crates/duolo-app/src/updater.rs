//! Duolo's own updates (tauri-plugin-updater). In the background it checks on the `UpdateSchedule`; a new version
//! found is downloaded, its signature checked, and saved under `Paths::updates`, and only then offered: the UI hears
//! of it (`app-update` with `ready`) once it is on disk, and offers the restart when the window is opened. Duolo
//! never restarts into it on its own while running, since agents may be at work in the background
//! (docs/design/background-service.md); restarting from the UI marks the running agents so they resume afterwards.
//! With updating automatically on, the next start installs a downloaded version before anything else runs, and
//! quitting Duolo for good installs it on the way out.
//!
//! The manifest is `latest.json` on GitHub Releases; packages are checked against the public key in
//! `tauri.conf.json` (releasing: docs/release.md). Without a package for this system in the manifest, nothing is
//! found and the settings fall back to opening the download page.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::uptime::Kind;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use duolo_core::{Settings, UserError};
use duolo_engine::{RestartMarks, UpdateSchedule};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error as UpdaterError, Update, Updater, UpdaterExt};

use crate::view::AppUpdateView;
use crate::AppState;

/// 后台线程多久看一次该不该查。
const TICK: Duration = Duration::from_secs(60);
/// Gives up on a server that does not answer, or a download that stopped coming; the next check tries again.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// A download the network failed is tried this many times, waiting this long between tries, before it is reported;
/// a 404 or a bad signature is not tried again (see [`download_failure`]).
const DOWNLOAD_TRIES: u32 = 3;
const RETRY_BACKOFF: Duration = Duration::from_secs(3);
/// With the user waiting to install, a download that brought nothing for this long is not tried again.
const PATIENCE: Duration = Duration::from_secs(60);
/// In `Paths::updates`: the manifest of the downloaded version (`Update::raw_json`) and its package.
const MANIFEST: &str = "update.json";
const PACKAGE: &str = "package";

/// The new version found and not installed yet, whether its package is on disk, and the checking schedule.
#[derive(Default)]
pub struct Pending {
    /// `Paths::updates`.
    dir: PathBuf,
    /// This build can't update itself (see [`init`]).
    off: bool,
    update: Mutex<Option<Update>>,
    /// The version whose package is saved in `dir`, its signature checked.
    downloaded: Mutex<Option<String>>,
    /// One download at a time: installing waits for the one under way instead of starting another.
    downloading: tauri::async_runtime::Mutex<()>,
    /// The user waits for the download, to install it ([`PATIENCE`]).
    awaited: AtomicBool,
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Pending {
    fn update(&self) -> Option<Update> {
        lock(&self.update).clone()
    }

    /// The version found last, and not taken back since.
    fn is_current(&self, version: &str) -> bool {
        self.update().is_some_and(|found| found.version == version)
    }

    /// The downloaded package, when it is the version found last.
    fn ready(&self, version: &str) -> Option<Vec<u8>> {
        if !self.is_ready(version) {
            return None;
        }
        fs::read(self.dir.join(PACKAGE))
            .inspect_err(|err| {
                eprintln!("update: cannot read the package: {err}");
                duolo_core::errors::failed_std("update.read", err);
            })
            .ok()
    }

    fn is_ready(&self, version: &str) -> bool {
        lock(&self.downloaded).as_deref() == Some(version)
    }

    /// Keeps a downloaded package on disk for the restart, or the next start. One that can't be saved whole leaves
    /// nothing: on a full disk, half a package would take what little is left.
    fn save(&self, version: &str, manifest: &serde_json::Value, bytes: &[u8]) -> Result<()> {
        self.forget();
        let write = || {
            fs::create_dir_all(&self.dir).with_context(|| format!("cannot create {}", self.dir.display()))?;
            write_whole(&self.dir.join(PACKAGE), bytes)?;
            // The manifest last: a package without one is never used.
            write_whole(&self.dir.join(MANIFEST), &serde_json::to_vec(manifest)?)
        };
        write().inspect_err(|_| self.forget())?;
        *lock(&self.downloaded) = Some(version.into());
        Ok(())
    }

    /// Drops the downloaded package, the manifest first, and what a write cut short left.
    fn forget(&self) {
        self.withdraw();
        let (manifest, package) = (self.dir.join(MANIFEST), self.dir.join(PACKAGE));
        self.remove(&[package.clone(), part(&manifest), part(&package)]);
    }

    /// The downloaded package is not installed any more, at the next start either: without its manifest it is never
    /// used. Touches nothing a download being saved needs, so it can be done at any time.
    fn withdraw(&self) {
        *lock(&self.downloaded) = None;
        self.remove(&[self.dir.join(MANIFEST)]);
    }

    fn remove(&self, files: &[PathBuf]) {
        for path in files {
            match fs::remove_file(path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    eprintln!("update: cannot remove the old package: {err}");
                    duolo_core::errors::failed_std("update.clear", &err);
                }
                _ => {}
            }
        }
    }

    /// The downloaded package of `update`, when it still matches the signature; a damaged one is dropped.
    /// Reads and checks tens of MB: not on the async runtime.
    fn verified(&self, update: &Update) -> Option<Vec<u8>> {
        let bytes = self.ready(&update.version)?;
        match update.verify(&bytes) {
            Ok(()) => Some(bytes),
            Err(err) => {
                eprintln!("update: dropping the damaged package: {err:#}");
                duolo_core::errors::failed("update.verify", &err.into());
                self.forget();
                None
            }
        }
    }

    /// The version an earlier run downloaded, marked ready when it is still newer than this one. Only its manifest
    /// is read here; the package is checked when it is installed. Anything else saved (the version installed
    /// since) is dropped.
    fn restore(&self, updater: &Updater) -> Option<Update> {
        let manifest = fs::read(self.dir.join(MANIFEST)).ok()?;
        let restored = serde_json::from_slice(&manifest)
            .map_err(anyhow::Error::from)
            .and_then(|raw| updater.restore_update(raw).context("unusable manifest"));
        match restored {
            Ok(Some(update)) => {
                *lock(&self.downloaded) = Some(update.version.clone());
                Some(update)
            }
            Ok(None) => {
                self.forget();
                None
            }
            Err(err) => {
                eprintln!("update: dropping the saved package: {err:#}");
                duolo_core::errors::failed("update.restore", &err);
                self.forget();
                None
            }
        }
    }
}

/// The temporary file `path` is written through.
fn part(path: &Path) -> PathBuf {
    path.with_extension("part")
}

/// Writes `path` through a temporary file, so it is there whole or not at all.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = part(path);
    fs::write(&temp, bytes).with_context(|| format!("cannot write {}", temp.display()))?;
    duolo_core::store::replace_file(&temp, path).with_context(|| format!("cannot write {}", path.display()))
}

/// At start, before anything else runs. With updating automatically on, a version downloaded earlier is installed
/// and restarted into; agents marked by an update restart before resume in the new version. With it off, the version
/// is offered as ready. A package that fails to install is dropped, not tried at every start: the next check
/// downloads it again, and the restart from the UI installs it.
///
/// The plugin is added here, not to the builder, where its failing keeps Duolo from starting: a build of somebody's own
/// may have no `plugins.updater` in its configuration, or an address that isn't HTTPS. It runs without updates.
pub fn init(app: &AppHandle) {
    let dir = app.state::<AppState>().paths().updates();
    let added = app.plugin(tauri_plugin_updater::Builder::new().build());
    if let Err(err) = &added {
        eprintln!("update: turned off, as this build isn't set up for it: {err}");
        duolo_core::errors::failure("update.start", "internal", Some("plugin.updater"));
    }
    app.manage(Pending { dir, off: added.is_err(), ..Default::default() });
    if cfg!(debug_assertions) || added.is_err() {
        return;
    }
    let pending = app.state::<Pending>();
    let Some(update) = updater(app).ok().and_then(|updater| pending.restore(&updater)) else { return };
    if !auto_check(app) {
        *lock(&pending.update) = Some(update);
        return;
    }
    let bytes = pending.ready(&update.version);
    pending.forget();
    let Some(bytes) = bytes else { return };
    eprintln!("update: installing {} downloaded before", update.version);
    // Checks the signature first. Windows exits here into its installer, which starts the new version.
    match update.install(bytes) {
        Ok(()) => app.restart(),
        Err(err) => {
            eprintln!("update: cannot install {}: {err:#}", update.version);
            duolo_core::errors::failed("update.install", &err.into());
        }
    }
}

/// 开始在后台定期检查。
pub fn start(app: &AppHandle) {
    if cfg!(debug_assertions) || app.state::<Pending>().off {
        return;
    }
    let app = app.clone();
    let started = Instant::now();
    thread::spawn(move || loop {
        thread::sleep(TICK);
        let due = lock(&app.state::<Pending>().schedule).due(started.elapsed(), SystemTime::now());
        if due && auto_check(&app) {
            if let Err(err) = tauri::async_runtime::block_on(check(&app, false)) {
                eprintln!("update check: {err:#}");
            }
        }
    });
}

/// 设置里有没有开着"自动检查更新"（没设置过时开着）。
pub fn auto_check(app: &AppHandle) -> bool {
    let path = app.state::<AppState>().paths().settings_file();
    Settings::load(&path).unwrap_or_default().auto_check_updates()
}

pub fn set_auto_check(app: &AppHandle, on: bool) -> Result<()> {
    let path = app.state::<AppState>().paths().settings_file();
    Settings::update(&path, |s| s.auto_check_updates = Some(on))
}

/// Checks once for a version that installs itself. One found is remembered and downloaded in the background; the
/// UI hears of it (`app-update`) once it is on disk, or at once when the user asked (`manual`, in the settings).
/// None found forgets the one remembered before, and its package.
/// 开发时（debug 构建）总是没有，免得把开发中的程序换成发布版（设置里退回到下载页）。
pub async fn check(app: &AppHandle, manual: bool) -> Result<Option<AppUpdateView>> {
    if cfg!(debug_assertions) {
        return Ok(None);
    }
    let result = updater(app)?.check().await.context("cannot check for updates");
    let pending = app.state::<Pending>();
    lock(&pending.schedule).record(SystemTime::now(), result.is_ok());
    let update = result?;
    *lock(&pending.update) = update.clone();
    let Some(update) = update else {
        // A version taken back from the release is not installed at the next start: at once, as Duolo may quit before a
        // download under way ends. The files go after that, as they may be the ones it is saving; not if a version was
        // found again meanwhile.
        pending.withdraw();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let pending = app.state::<Pending>();
            let _one = pending.downloading.lock().await;
            if pending.update().is_none() {
                pending.forget();
            }
        });
        return Ok(None);
    };
    let ready = pending.is_ready(&update.version);
    let view = view(&update, ready);
    if ready || manual {
        let _ = app.emit("app-update", &view);
    }
    if !ready {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { download(app, update).await });
    }
    Ok(Some(view))
}

/// Downloads `update` in the background; the UI hears once it is on disk. A download that failed is tried again
/// sooner than the next regular check; one that could not be saved (a full disk) waits for the regular check.
async fn download(app: AppHandle, update: Update) {
    let pending = app.state::<Pending>();
    let result = fetch(&app, &update).await;
    if result.is_ok() && pending.is_ready(&update.version) {
        let _ = app.emit("app-update", view(&update, true));
        return;
    }
    if let Err(err) = result {
        eprintln!("update download: {err:#}");
        report_download(&err);
        lock(&pending.schedule).record(SystemTime::now(), false);
    }
}

/// Where a failed download went wrong.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    /// On the way to the server: it can't be reached, or the connection was cut, stalled or garbled. Tried again, and
    /// counted with no alert: being offline is ordinary.
    Network,
    /// The server is in trouble or asks to wait. Tried again.
    Server,
    /// It fails the same way however often it is tried: a missing package, a bad certificate, a wrong signature.
    Lasting,
}

/// Why a download failed, in a word for the error reports, and where.
fn download_failure(err: &UpdaterError) -> (Option<String>, Fault) {
    use std::io::ErrorKind::InvalidData;
    match err {
        UpdaterError::Reqwest(err) => {
            let io = duolo_core::errors::io_error(err);
            let cause = match io.map(std::io::Error::kind) {
                // Of reqwest's own, and no I/O error.
                _ if err.is_timeout() => "timed_out".into(),
                _ if err.is_dns() => "dns".into(),
                Some(kind) => format!("io.{kind:?}"),
                None if err.is_connect() => "connect".into(),
                None if err.is_body() || err.is_decode() => "cut_short".into(),
                None => "request".into(),
            };
            // All that TLS refuses is invalid data: a certificate, but also what was damaged on the way or is no TLS.
            let refused = io.is_some_and(|io| io.kind() == InvalidData && !garbled(io));
            let lasting = refused || err.is_builder() || err.is_redirect();
            (Some(cause), if lasting { Fault::Lasting } else { Fault::Network })
        }
        // The plugin keeps the status only in its message: "… failed with status: 404 Not Found".
        UpdaterError::Network(said) => {
            let status = said.split_once("status: ").and_then(|(_, rest)| rest.get(..3)?.parse::<u16>().ok());
            let cause = status.map_or("http".into(), |status| format!("http_{status}"));
            let fault = match status {
                Some(408 | 429 | 500..) => Fault::Server,
                _ => Fault::Lasting,
            };
            (Some(cause), fault)
        }
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::SignedVersionMismatch { .. }
        | UpdaterError::MissingSignedVersion => (Some("signature".into()), Fault::Lasting),
        _ => (None, Fault::Lasting),
    }
}

/// What came over TLS can't be read, rather than being refused.
fn garbled(io: &std::io::Error) -> bool {
    use rustls::Error::{DecryptError, InvalidMessage};
    let tls = io.get_ref().and_then(|err| err.downcast_ref::<rustls::Error>());
    matches!(tls, Some(DecryptError | InvalidMessage(_)))
}

/// `err` as the user's to act on when the network failed, so that an install they asked for isn't recorded as an
/// internal error.
fn network_is_the_users(err: anyhow::Error) -> anyhow::Error {
    match err.downcast_ref::<UpdaterError>() {
        Some(failed @ UpdaterError::Reqwest(http)) if download_failure(failed).1 == Fault::Network => {
            let url = http.url().and_then(|url| url.host_str()).unwrap_or("github.com").into();
            UserError::DownloadFailed { url, detail: format!("{err:#}") }.into()
        }
        _ => err,
    }
}

/// Records why a download failed, once [`fetch`] gave up on it.
fn report_download(err: &anyhow::Error) {
    let (cause, fault) = err.downcast_ref().map_or((None, Fault::Lasting), download_failure);
    let code = if fault == Fault::Network { "downloadFailed" } else { "internal" };
    let cause = cause.or_else(|| duolo_core::errors::cause(err));
    let os_error = duolo_core::errors::io_error(err.as_ref()).and_then(std::io::Error::raw_os_error);
    let facts = os_error.map(|code| ("os_error", code.to_string())).into_iter().collect();
    duolo_core::errors::failure_with("update.download", code, cause.as_deref(), facts);
}

/// Records that the package could not be saved. A full disk, or a quota used up, is the user's to clear: counted, with
/// no alert.
fn report_save(err: &anyhow::Error) {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    match duolo_core::errors::io_error(err.as_ref()).map(std::io::Error::kind) {
        Some(kind @ (StorageFull | QuotaExceeded)) => {
            duolo_core::errors::failure("update.save", "diskFull", Some(&format!("io.{kind:?}")));
        }
        _ => duolo_core::errors::failed("update.save", err),
    }
}

/// The package of `update`: the one on disk, or downloaded (its signature checked) and saved. A second caller
/// waits for the download under way and takes what it saved.
async fn fetch(app: &AppHandle, update: &Update) -> Result<Vec<u8>> {
    let pending = app.state::<Pending>();
    let _one = pending.downloading.lock().await;
    if pending.is_ready(&update.version) {
        let (handle, saved) = (app.clone(), update.clone());
        let bytes = tauri::async_runtime::spawn_blocking(move || handle.state::<Pending>().verified(&saved)).await?;
        if let Some(bytes) = bytes {
            return Ok(bytes);
        }
    }
    // A single network hiccup neither fails the update nor gets reported.
    let mut tries = 0;
    let mut heard = Instant::now();
    let bytes = loop {
        match update.download(|_, _| heard = Instant::now(), || {}).await {
            Ok(bytes) => break bytes,
            Err(err) => {
                tries += 1;
                let patient = !pending.awaited.load(Ordering::Relaxed) || heard.elapsed() < PATIENCE;
                let again = tries < DOWNLOAD_TRIES && patient && download_failure(&err).1 != Fault::Lasting;
                let err = anyhow::Error::new(err).context("cannot download the update");
                if !again {
                    return Err(err);
                }
                eprintln!("update: download attempt {tries} failed, retrying: {err:#}");
                tokio::time::sleep(RETRY_BACKOFF).await;
            }
        }
    };
    // Taken back from the release meanwhile, or a newer one was found: not kept for the next start.
    if !pending.is_current(&update.version) {
        return Ok(bytes);
    }
    if let Err(err) = pending.save(&update.version, &update.raw_json, &bytes) {
        eprintln!("update: cannot save the package: {err:#}");
        report_save(&err);
    }
    Ok(bytes)
}

/// The new version on disk, ready to restart into. The UI asks when it loads: the event may come before it listens.
pub fn pending(app: &AppHandle) -> Option<AppUpdateView> {
    let pending = app.state::<Pending>();
    pending.update().filter(|u| pending.is_ready(&u.version)).map(|u| view(&u, true))
}

/// The version there is now, remembered as one a check found: [`fetch`] saves no other.
async fn look_again(pending: &Pending, updater: &Updater) -> Result<Update> {
    let found = updater.check().await.map_err(|err| network_is_the_users(err.into()))?;
    let found = found.context("no update available")?;
    *lock(&pending.update) = Some(found.clone());
    Ok(found)
}

/// Installs the new version and restarts into it; the agents running now resume their sessions afterwards
/// (`Engine::prepare_restart`). On Windows a failed installation resumes the sessions in the current version.
pub async fn install(app: AppHandle) -> Result<()> {
    let pending = app.state::<Pending>();
    let update = match pending.update() {
        Some(update) => update,
        // The UI knows of a version that is not remembered here (a check that found none just cleared it): look again.
        None => look_again(&pending, &updater(&app)?).await?,
    };
    pending.awaited.store(true, Ordering::Relaxed);
    let fetched = fetch(&app, &update).await;
    pending.awaited.store(false, Ordering::Relaxed);
    let bytes = fetched.map_err(network_is_the_users)?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<()> {
        let pending = handle.state::<Pending>();
        let quitting = lock(&pending.quitting);
        anyhow::ensure!(!*quitting, "application is quitting");
        let env = handle.env();
        install_for_restart(
            cfg!(windows),
            || handle.state::<AppState>().engine().stage_restart(RestartMarks::default()),
            |marks| {
                *lock(&pending.handoff) = marks.cloned().map(InstallExit::Update);
                let result = update.install(bytes).context("cannot install the update");
                let handed_off = lock(&pending.handoff).take().is_none();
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

/// Ends the agents for a quit the user asked for: all of them (`stop`), or those that can't go on without Duolo, which
/// then resume when it is opened again.
pub fn end_agents(state: &AppState, stop: bool) {
    let end: Box<dyn FnOnce() + Send> = {
        let mut engine = state.engine();
        if stop {
            Box::new(engine.take_shutdown())
        } else {
            if let Err(err) = engine.prepare_restart() {
                eprintln!("quit: agents won't resume by themselves: {err:#}");
                duolo_core::errors::failed("agent.resume", &err);
            }
            Box::new(engine.take_leave())
        }
    };
    if !stop {
        // Before quitting ends the hosts' `duolo serve`.
        crate::hosts::prepare_restart(state);
    }
    end();
}

/// End the agents ([`end_agents`]) for a full quit. With updating automatically on, a downloaded update installs, but must not relaunch the
/// app or resume agents.
pub fn install_on_quit(app: &AppHandle, stop: bool) {
    let pending = app.state::<Pending>();
    let mut quitting = lock(&pending.quitting);
    if *quitting {
        return;
    }
    *quitting = true;
    end_agents(&app.state::<AppState>(), stop);
    if !auto_check(app) {
        return;
    }
    let Some(update) = pending.update() else { return };
    let Some(bytes) = pending.ready(&update.version) else { return };
    *lock(&pending.handoff) = Some(InstallExit::Quit);
    if let Err(err) = update.restart_after_install(false).install(bytes) {
        eprintln!("update on quit: {err:#}");
        duolo_core::errors::failed("update.install", &err.into());
    }
    if lock(&pending.handoff).take().is_none() {
        // A failed Windows installer launch after Tauri cleanup still completes an explicit full quit.
        duolo_core::errors::settle();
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
                duolo_core::errors::failed("agent.resume", &err);
            }
        }
        // The new version picks up those that go on.
        (engine.paths().root().to_owned(), engine.take_leave())
    };
    if reason == Kind::Update {
        // Before quitting ends the hosts' `duolo serve`.
        crate::hosts::prepare_restart(&state);
    }
    stop();
    crate::uptime::stopped(&root, reason);
}

fn updater(app: &AppHandle) -> Result<Updater> {
    // Asking the plugin for one panics when it wasn't added.
    anyhow::ensure!(!app.state::<Pending>().off, "this build cannot update itself");
    let handle = app.clone();
    Ok(app
        .updater_builder()
        .configure_client(|client| client.connect_timeout(CONNECT_TIMEOUT).read_timeout(STALL_TIMEOUT))
        .on_before_exit(move || {
            let pending = handle.state::<Pending>();
            let exit = lock(&pending.handoff).take();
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
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    /// What a download from a server that answers each connection with `answer` fails with, given up on after
    /// `stall` without a byte.
    fn failure(scheme: &str, stall: Duration, answer: fn(TcpStream)) -> UpdaterError {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("{scheme}://{}/package", server.local_addr().unwrap());
        thread::spawn(move || server.incoming().for_each(|stream| answer(stream.unwrap())));
        let err = tauri::async_runtime::block_on(async {
            let client = reqwest::Client::builder().no_proxy().read_timeout(stall).build()?;
            client.get(url).send().await?.bytes().await
        })
        .unwrap_err();
        UpdaterError::Reqwest(err)
    }

    fn status(said: &str) -> UpdaterError {
        UpdaterError::Network(format!("Download request failed with status: {said}"))
    }

    /// Longer than a busy machine takes to answer.
    const LONG: Duration = Duration::from_secs(20);

    /// Reads the request, so closing the connection ends it in order.
    fn say(mut stream: TcpStream, answer: &str) {
        let _ = stream.read(&mut [0; 4096]);
        let _ = stream.write_all(answer.as_bytes());
    }

    #[test]
    fn a_download_the_network_failed_is_tried_again_and_not_ours() {
        let stalled = |stream: TcpStream| {
            thread::sleep(Duration::from_secs(5));
            drop(stream);
        };
        let stalled = failure("http", Duration::from_millis(300), stalled);
        assert_eq!(download_failure(&stalled), (Some("timed_out".into()), Fault::Network));
        // Cut during the TLS handshake, which comes as an `Other` around what happened.
        let cut = failure("https", LONG, |stream| say(stream, ""));
        let (cause, fault) = download_failure(&cut);
        let cause = cause.unwrap();
        assert!(fault == Fault::Network && cause.starts_with("io.") && cause != "io.Other", "{cause}");
        let half = failure("http", LONG, |stream| say(stream, "HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\nhalf"));
        assert_eq!(download_failure(&half).1, Fault::Network);
        // Something on the way answers in the server's place, and not in TLS.
        let garbled = failure("https", LONG, |stream| say(stream, "HTTP/1.1 400 Bad Request\r\n\r\n"));
        assert_eq!(download_failure(&garbled), (Some("io.InvalidData".into()), Fault::Network));

        for err in [stalled, cut, half, garbled] {
            let err = network_is_the_users(anyhow::Error::new(err).context("cannot download the update"));
            assert_eq!(err.downcast_ref::<UserError>().map(UserError::code), Some("downloadFailed"), "{err:#}");
        }
    }

    #[test]
    fn a_server_in_trouble_is_tried_again_and_a_lasting_failure_is_not() {
        for (said, cause, fault) in [
            ("503 Service Unavailable", "http_503", Fault::Server),
            ("429 Too Many Requests", "http_429", Fault::Server),
            ("408 Request Timeout", "http_408", Fault::Server),
            ("404 Not Found", "http_404", Fault::Lasting),
        ] {
            assert_eq!(download_failure(&status(said)), (Some(cause.into()), fault));
            let err = network_is_the_users(status(said).into());
            assert!(err.downcast_ref::<UserError>().is_none(), "{said} is for us to hear of");
        }
        assert_eq!(download_failure(&UpdaterError::MissingSignedVersion), (Some("signature".into()), Fault::Lasting));
    }

    #[test]
    fn a_refused_certificate_is_not_taken_for_a_garbled_connection() {
        let tls = |err: rustls::Error| std::io::Error::new(std::io::ErrorKind::InvalidData, err);
        assert!(garbled(&tls(rustls::Error::DecryptError)));
        assert!(!garbled(&tls(rustls::CertificateError::Expired.into())));
    }

    #[test]
    fn a_package_that_cannot_be_saved_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let pending = Pending { dir: dir.path().to_path_buf(), ..Default::default() };
        // Left by a version that did not clear it.
        fs::write(dir.path().join("package.part"), b"half").unwrap();
        // The package can be written, the manifest can't.
        let blocked = part(&dir.path().join(MANIFEST));
        fs::create_dir(&blocked).unwrap();
        assert!(pending.save("1.2.3", &serde_json::json!({}), b"package").is_err());
        assert!(!pending.is_ready("1.2.3"));
        fs::remove_dir(&blocked).unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        pending.save("1.2.3", &serde_json::json!({}), b"package").unwrap();
        assert_eq!(pending.ready("1.2.3").as_deref(), Some(&b"package"[..]));
    }

    #[test]
    fn a_forgotten_package_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let pending = Pending { dir: dir.path().to_path_buf(), ..Default::default() };
        write_whole(&dir.path().join(PACKAGE), b"package").unwrap();
        write_whole(&dir.path().join(MANIFEST), b"{}").unwrap();
        *lock(&pending.downloaded) = Some("1.2.3".into());
        assert!(pending.is_ready("1.2.3") && !pending.is_ready("1.2.4"));
        assert_eq!(pending.ready("1.2.3").as_deref(), Some(&b"package"[..]));

        pending.forget();
        assert!(!pending.is_ready("1.2.3"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "no temporary files either");
        // Forgetting twice, or with nothing saved, is fine.
        pending.forget();
    }

    #[test]
    fn a_version_taken_back_is_not_installed_at_the_next_start_though_another_is_downloading() {
        let dir = tempfile::tempdir().unwrap();
        let pending = Pending { dir: dir.path().to_path_buf(), ..Default::default() };
        pending.save("1.2.3", &serde_json::json!({}), b"package").unwrap();
        // The one being saved meanwhile.
        fs::write(dir.path().join("package.part"), b"half").unwrap();
        pending.withdraw();
        assert!(!pending.is_ready("1.2.3") && !dir.path().join(MANIFEST).exists());
        assert!(dir.path().join("package.part").exists());
    }

    /// Or its package, downloaded for an installation that then fails, would have to be downloaded again.
    #[test]
    fn a_version_looked_up_again_is_one_to_keep() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest.json", server.local_addr().unwrap());
        thread::spawn(move || {
            let release = r#"{"version":"99.0.0","url":"https://example.com/package","signature":"none"}"#;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", release.len());
            server.incoming().for_each(|stream| say(stream.unwrap(), &format!("{head}{release}")));
        });
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context
            .config_mut()
            .plugins
            .0
            .insert("updater".into(), serde_json::json!({ "pubkey": "", "endpoints": [url] }));
        let app =
            tauri::test::mock_builder().plugin(tauri_plugin_updater::Builder::new().build()).build(context).unwrap();
        let updater = app.updater_builder().no_proxy().build().unwrap();

        let pending = Pending::default();
        assert!(!pending.is_current("99.0.0"));
        let found = tauri::async_runtime::block_on(look_again(&pending, &updater)).unwrap();
        assert_eq!(found.version, "99.0.0");
        assert!(pending.is_current("99.0.0") && !pending.is_current("98.0.0"));
    }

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
