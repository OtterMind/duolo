//! Remote hosts in the desktop (docs/design/wsl-host.md): connects the ones in `hosts.json` at startup and passes
//! their news to the UI as events of their own (`host-status`, `host-snapshot`, `host-task-events`). The local
//! host's commands, snapshot and events don't go through here, so they are as they were without remote hosts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use duolo_core::UserError;
use duolo_host::hosts::{Event, HostEntry, Hosts, HostsFile, Launch, Status};
use duolo_host::wsl;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{AppState, OrInternal, Res};

/// How long a host gets to stop its agents when Duolo quits.
pub const QUIT_WAIT: Duration = Duration::from_secs(5);

/// The terminals the UI watches on remote hosts: (host, task, agent) → where the output goes.
#[derive(Default)]
pub struct Terminals(Mutex<HashMap<(String, u64, u32), Channel<InvokeResponseBody>>>);

impl Terminals {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(String, u64, u32), Channel<InvokeResponseBody>>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl std::fmt::Debug for Terminals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Terminals").field("watched", &self.lock().len()).finish()
    }
}

/// Creates the connections and connects the hosts in `hosts.json` (none for whoever never added one).
pub fn start(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paths = state.engine().paths().clone();
    let handle = app.clone();
    let hosts = Hosts::new(paths.clone(), move |event| on_event(&handle, event));
    let _ = state.hosts.set(hosts.clone());
    match HostsFile::load(&paths) {
        Ok(file) => file.hosts.into_iter().for_each(|entry| hosts.connect(entry)),
        Err(err) => eprintln!("hosts: {err:#}"),
    }
}

fn on_event(app: &AppHandle, event: Event) {
    let remote = &app.state::<AppState>().remote;
    match event {
        Event::Status { host, status } => {
            let meta = app.state::<AppState>().hosts.get().and_then(|h| h.entry_with_generation(&host));
            match status {
                Status::Connected { .. } => {
                    let persistent = meta.as_ref().is_some_and(|(_, entry)| entry.launch.is_persistent());
                    remote.set_persistent(&host, persistent);
                    remote.changed(&host);
                }
                Status::Failed { .. } | Status::Stopped => {
                    remote.forget(&host);
                    // Its terminals are gone with it; attaching again after it reconnects adds them back.
                    app.state::<AppState>().terminals.lock().retain(|(h, _, _), _| *h != host);
                }
                Status::Connecting | Status::Installing => {}
            }
            let payload = match meta {
                Some((generation, entry)) => {
                    let view = HostView::from_entry(entry, generation, status);
                    json!({
                        "host": view.id,
                        "name": view.name,
                        "kind": view.kind,
                        "url": view.url,
                        "hasToken": view.has_token,
                        "generation": view.generation,
                        "status": view.status,
                    })
                }
                None => json!({ "host": host, "status": status }),
            };
            let _ = app.emit("host-status", payload);
        }
        Event::Notify { host, method, params } => match method.as_str() {
            "snapshot" => {
                remote.changed(&host);
                let _ = app.emit("host-snapshot", json!({ "host": host, "snapshot": params }));
            }
            "task-states" => {
                if let Ok(states) = serde_json::from_value(params) {
                    remote.set_states(&host, states);
                }
            }
            "task-events" => {
                if let Ok(events) = serde_json::from_value::<Vec<duolo_core::TaskEvent>>(params.clone()) {
                    remote.add_events(&host, events);
                }
                let _ = app.emit("host-task-events", json!({ "host": host, "events": params }));
            }
            "terminal" => terminal_output(app, host, params),
            _ => {}
        },
    }
}

fn terminal_output(app: &AppHandle, host: String, params: Value) {
    #[derive(Deserialize)]
    struct Output {
        task: u64,
        agent: u32,
        data: String,
    }
    let Ok(Output { task, agent, data }) = serde_json::from_value(params) else { return };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else { return };
    let state = app.state::<AppState>();
    let channel = state.terminals.lock().get(&(host, task, agent)).cloned();
    if let Some(channel) = channel {
        let _ = channel.send(InvokeResponseBody::Raw(bytes));
    }
}

fn hosts(state: &AppState) -> Res<&Arc<Hosts>> {
    state.hosts.get().ok_or_else(|| duolo_host::Error::internal("hosts aren't started yet".into()))
}

/// Disconnects every remote host: stops ephemeral hosts' agents (such as WSL) while leaving persistent remote
/// servers running in the background.
pub fn disconnect_all(state: &AppState) {
    if let Some(hosts) = state.hosts.get() {
        hosts.disconnect_all(QUIT_WAIT);
    }
}

/// Before restarting to update: the agents running on the hosts resume after it too, like this computer's.
pub fn prepare_restart(state: &AppState) {
    if let Some(hosts) = state.hosts.get() {
        let marked = hosts.prepare_restart(duolo_host::remote::ASK_TIMEOUT);
        if marked > 0 {
            eprintln!("update: {marked} agents on hosts will resume after the restart");
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    id: String,
    name: String,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    has_token: bool,
    generation: u64,
    status: Status,
}

impl HostView {
    fn from_entry(entry: HostEntry, generation: u64, status: Status) -> Self {
        let (kind, url, has_token) = match entry.launch {
            Launch::Wsl { .. } => ("wsl", None, false),
            Launch::Remote { url, token } => ("remote", Some(url), token.is_some()),
            Launch::Relay(creds) => ("relay", Some(creds.relay), true),
            Launch::Command { .. } => ("command", None, false),
        };
        Self { id: entry.id, name: entry.name, kind, url, has_token, generation, status }
    }
}

/// The remote hosts and where each one's connection stands; empty without any.
#[tauri::command]
pub fn hosts_list(state: State<'_, AppState>) -> Res<Vec<HostView>> {
    let list = hosts(&state)?.list_with_generation();
    Ok(list.into_iter().map(|(generation, entry, status)| HostView::from_entry(entry, generation, status)).collect())
}

/// Runs a UI command on a remote host: the same name and arguments the UI gives the local one.
#[tauri::command]
pub async fn host_call(app: AppHandle, host: String, method: String, args: Value) -> Res<Value> {
    tauri::async_runtime::spawn_blocking(move || hosts(&app.state::<AppState>())?.call(&host, &method, args))
        .await
        .or_internal()?
}

/// Sends the images of a message or new task for a remote host there first (see `Hosts::send_images`).
#[tauri::command]
pub async fn host_put_images(app: AppHandle, host: String, images: Vec<duolo_core::Image>) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let paths = state.engine().paths().clone();
        hosts(&state)?.send_images(&host, &paths, &images)
    })
    .await
    .or_internal()?
}

/// Watches an agent's terminal on a remote host, as `attach` does on the local one.
#[tauri::command]
pub async fn host_attach(
    app: AppHandle,
    host: String,
    task: u64,
    agent: u32,
    session: Option<u64>,
    on_data: Channel<InvokeResponseBody>,
) -> Res<()> {
    {
        let state = app.state::<AppState>();
        state.terminals.lock().insert((host.clone(), task, agent), on_data);
    }
    let args = json!({ "task": task, "agent": agent, "session": session });
    tauri::async_runtime::spawn_blocking(move || hosts(&app.state::<AppState>())?.call(&host, "attach", args))
        .await
        .or_internal()?
        .map(|_| ())
}

/// Connects the host again (after it failed or was stopped), as `hosts.json` lists it.
#[tauri::command]
pub async fn host_reconnect(app: AppHandle, host: String) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let file = HostsFile::load(state.engine().paths())?;
        let entry = file.hosts.into_iter().find(|h| h.id == host);
        let entry = entry.ok_or_else(|| duolo_host::Error::internal(format!("no host {host}")))?;
        hosts(&state)?.connect(entry);
        Ok(())
    })
    .await
    .or_internal()?
}

/// `hosts.json` is changed by one command at a time.
static HOSTS_FILE: Mutex<()> = Mutex::new(());

fn edit_hosts_file(state: &AppState, change: impl FnOnce(&mut HostsFile)) -> Res<()> {
    let _one = HOSTS_FILE.lock().unwrap_or_else(|p| p.into_inner());
    let paths = state.engine().paths().clone();
    let (mut file, aside) = HostsFile::load_or_set_aside(&paths)?;
    if let Some(aside) = aside {
        eprintln!("hosts: hosts.json was broken; kept as {} and started over", aside.display());
    }
    change(&mut file);
    Ok(file.save(&paths)?)
}

/// WSL on this computer and its distros, from the registry; nothing on other systems, and nothing is started.
#[tauri::command]
pub fn wsl_detect() -> wsl::Detected {
    wsl::detect()
}

/// Adds a WSL distro as a host and connects it (again, when it was there already). Its id is `wsl:<distro>`.
#[tauri::command]
pub async fn host_add_wsl(app: AppHandle, distro: String) -> Res<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let id = wsl::host_id(&distro);
        let entry = HostEntry { id: id.clone(), name: distro.clone(), launch: Launch::Wsl { distro } };
        edit_hosts_file(&state, |file| {
            file.hosts.retain(|h| h.id != entry.id);
            file.hosts.push(entry.clone());
        })?;
        hosts(&state)?.connect(entry);
        Ok(id)
    })
    .await
    .or_internal()?
}

/// Adds or updates a persistent remote Duolo server (`ws://` or `wss://`) and connects to it.
///
/// When editing an existing server (`id` is `Some`), leaving `token` empty preserves the previously saved token unless
/// `clear_token` is `Some(true)`.
#[tauri::command]
pub async fn host_add_remote(
    app: AppHandle,
    id: Option<String>,
    name: Option<String>,
    url: String,
    token: Option<String>,
    clear_token: Option<bool>,
) -> Res<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let normalized = duolo_host::server::normalize_ws_url(&url)
            .map_err(|_| UserError::InvalidServerUrl { url: url.trim().to_string() })?;
        let display_name = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| default_server_name(&normalized));
        let clean_token = token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let clear = clear_token.unwrap_or(false);
        let state = app.state::<AppState>();
        let mut chosen_id = String::new();
        let mut saved_entry: Option<HostEntry> = None;
        let mut rejected_kind = false;
        edit_hosts_file(&state, |file| {
            let host_id = match id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(existing) => existing.to_string(),
                None => unique_remote_id(file, &display_name),
            };
            if let Some(existing) = file.hosts.iter().find(|h| h.id == host_id) {
                if !matches!(existing.launch, Launch::Remote { .. }) {
                    rejected_kind = true;
                    return;
                }
            }
            let existing_token = file.hosts.iter().find(|h| h.id == host_id).and_then(|h| match &h.launch {
                Launch::Remote { token, .. } => token.clone(),
                _ => None,
            });
            let final_token = if clear { None } else { clean_token.clone().or(existing_token) };
            let entry = HostEntry {
                id: host_id.clone(),
                name: display_name.clone(),
                launch: Launch::Remote { url: normalized.clone(), token: final_token },
            };
            if let Some(slot) = file.hosts.iter_mut().find(|h| h.id == host_id) {
                *slot = entry.clone();
            } else {
                file.hosts.push(entry.clone());
            }
            chosen_id = host_id;
            saved_entry = Some(entry);
        })?;
        if rejected_kind {
            return Err(duolo_host::Error::internal(
                "cannot replace a non-direct host with a direct WebSocket URL".into(),
            ));
        }
        if let Some(entry) = saved_entry {
            hosts(&state)?.connect(entry);
        }
        Ok(chosen_id)
    })
    .await
    .or_internal()?
}

fn default_server_name(url: &str) -> String {
    let without_scheme = url.strip_prefix("wss://").or_else(|| url.strip_prefix("ws://")).unwrap_or(url);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    if authority.is_empty() {
        "Server".to_string()
    } else {
        authority.to_string()
    }
}

fn unique_remote_id(file: &HostsFile, name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = format!("server:{}", if slug.is_empty() { "remote" } else { &slug });
    if !file.hosts.iter().any(|h| h.id == base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|candidate| !file.hosts.iter().any(|h| &h.id == candidate))
        .expect("a free host suffix always exists")
}

/// Renames a saved remote or relay server in `hosts.json` without interrupting its active connection.
#[tauri::command]
pub async fn host_rename(app: AppHandle, host: String, name: String) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let trimmed = name.trim();
        let state = app.state::<AppState>();
        let mut found = false;
        let mut final_name = String::new();
        edit_hosts_file(&state, |file| {
            if let Some(entry) = file.hosts.iter_mut().find(|h| h.id == host) {
                found = true;
                let fallback = match &entry.launch {
                    Launch::Remote { url, .. } => default_server_name(url),
                    Launch::Relay(_) => "Relay Server".to_string(),
                    Launch::Wsl { distro } => distro.clone(),
                    Launch::Command { .. } => entry.name.clone(),
                };
                final_name = if trimmed.is_empty() { fallback } else { trimmed.to_string() };
                entry.name = final_name.clone();
            }
        })?;
        if !found {
            return Err(UserError::HostNotConnected { host }.into());
        }
        if let Some((generation, entry, status)) = hosts(&state)?.rename(&host, final_name) {
            let view = HostView::from_entry(entry, generation, status);
            let _ = app.emit(
                "host-status",
                json!({
                    "host": view.id,
                    "name": view.name,
                    "kind": view.kind,
                    "url": view.url,
                    "hasToken": view.has_token,
                    "generation": view.generation,
                    "status": view.status,
                }),
            );
        }
        Ok(())
    })
    .await
    .or_internal()?
}

/// Disconnects a host and takes it off the list. Its projects and tasks stay on it, for when it is added again.
/// If the host was paired over relay, best-effort unregisters its client device session from the relay server in the
/// background so the host's paired-client list cleans up immediately.
#[tauri::command]
pub async fn host_remove(app: AppHandle, host: String) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut removed_relay = None;
        edit_hosts_file(&state, |file| {
            if let Some(existing) = file.hosts.iter().find(|h| h.id == host) {
                if let Launch::Relay(creds) = &existing.launch {
                    removed_relay = Some(creds.clone());
                }
            }
            file.hosts.retain(|h| h.id != host);
        })?;
        hosts(&state)?.remove(&host);
        if let Some(creds) = removed_relay {
            std::thread::spawn(move || duolo_host::server::unpair_relay_client(&creds));
        }
        Ok(())
    })
    .await
    .or_internal()?
}

/// How much of a host's log "View log" shows: its end, where the reason a host failed is.
const LOG_TAIL: u64 = 64 * 1024;

/// The end of what the host printed on its standard error since it last started.
#[tauri::command]
pub fn host_log(state: State<'_, AppState>, host: String) -> Res<String> {
    use std::io::{Read, Seek, SeekFrom};
    let path = hosts(&state)?.log_path(&host);
    let Ok(mut file) = std::fs::File::open(path) else { return Ok(String::new()) };
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The distro a host runs in, for what the desktop does with its paths.
pub(crate) fn distro(state: &AppState, host: &str) -> Res<String> {
    match hosts(state)?.entry(host).map(|e| e.launch) {
        Some(Launch::Wsl { distro }) => Ok(distro),
        Some(_) => Err(duolo_host::Error::internal(format!("{host} isn't a WSL distro"))),
        None => Err(UserError::HostNotConnected { host: host.to_string() }.into()),
    }
}

/// Shows a folder or file of a host in File Explorer (`\\wsl.localhost\<distro>\…`).
#[tauri::command]
pub fn host_reveal(state: State<'_, AppState>, host: String, path: String) -> Res<()> {
    let distro = distro(&state, &host)?;
    Ok(crate::platform::reveal(&std::path::PathBuf::from(wsl::to_unc(&distro, &path)))?)
}

/// Opens a terminal in a host's folder: a shell in its distro, not on Windows.
#[tauri::command]
pub fn host_open_terminal(state: State<'_, AppState>, host: String, path: String) -> Res<()> {
    let distro = distro(&state, &host)?;
    let wsl_exe = duolo_host::hosts::wsl_exe()?;
    Ok(crate::platform::open_wsl_terminal(&wsl_exe, &wsl::terminal_args(&distro, &path))?)
}

/// The clipboard's files and images as paths an agent on `host` can read: its own paths for what is already in its
/// distro, the mounted drive for a Windows folder, and everything else uploaded to it.
#[tauri::command]
pub async fn host_clipboard_paths(app: AppHandle, host: String) -> Res<Vec<String>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let local = crate::platform::clipboard_paths()?;
        let distro = distro(&state, &host).ok();
        let mut paths = Vec::with_capacity(local.len());
        for path in local {
            let is_dir = std::path::Path::new(&path).is_dir();
            let pasted = match &distro {
                Some(distro) => wsl::pasted(distro, &path, is_dir),
                // A folder copied on the client desktop does not exist on a remote server and cannot be uploaded as a
                // single file paste.
                None if is_dir => continue,
                None => wsl::Pasted::Upload,
            };
            paths.push(match pasted {
                wsl::Pasted::Inside(p) => p,
                wsl::Pasted::WindowsFolder => {
                    let folder = hosts(&state)?.call(&host, "wsl_mounted_folder", json!({ "path": path }))?;
                    serde_json::from_value(folder).map_err(anyhow::Error::from)?
                }
                wsl::Pasted::Upload => upload(&state, &host, &path)?,
            });
        }
        Ok(paths)
    })
    .await
    .or_internal()?
}

/// Sends a local file to the host, which saves it and says where.
fn upload(state: &AppState, host: &str, path: &str) -> Res<String> {
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let limit = duolo_host::commands::PASTE_LIMIT;
    if std::fs::metadata(path)?.len() > limit as u64 {
        let limit = format!("{} MB", limit / 1024 / 1024);
        return Err(UserError::FileTooLarge { file: name, limit }.into());
    }
    let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(path)?);
    let saved = hosts(state)?.call(host, "save_paste", json!({ "name": name, "data": data }))?;
    saved.as_str().map(String::from).ok_or_else(|| duolo_host::Error::internal("save_paste: no path".into()))
}

/// Resolves the active local background server's data directory: prefers `<root>/active-server.json` while its OS lock
/// is held (whether started from the desktop UI or CLI `duolo serve -d --data-dir ...`), falling back to
/// [`duolo_host::server::resolve_data_dir`].
fn active_or_resolved_server_dir(root: &std::path::Path) -> Res<std::path::PathBuf> {
    Ok(duolo_host::server::daemon::active_or_resolved_data_dir(root, None, None)?)
}

/// Returns the live status of this machine's independent background `duolo serve` daemon, or `None` if stopped.
#[tauri::command]
pub async fn local_server_status(app: AppHandle) -> Res<Option<duolo_host::server::DaemonStatus>> {
    tauri::async_runtime::spawn_blocking(move || {
        let data_dir = {
            let state = app.state::<AppState>();
            let root = state.engine().paths().root().to_path_buf();
            active_or_resolved_server_dir(&root)?
        };
        Ok(duolo_host::server::daemon::query_status(&data_dir)?)
    })
    .await
    .or_internal()?
}

/// Claims a one-time `duolo://server?v=1&...` relay invite link, saves the E2E-paired server in `hosts.json`, and
/// connects to it over the relay without needing its IP address or open ports.
#[tauri::command]
pub async fn host_add_relay_link(app: AppHandle, link: String, name: Option<String>) -> Res<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client_name = crate::platform::device_name();
        let (default_name, creds) = duolo_host::server::claim_relay_link(&link, &client_name)?;
        let display_name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or(default_name);
        let state = app.state::<AppState>();
        let mut chosen_id = String::new();
        let mut saved_entry: Option<HostEntry> = None;
        edit_hosts_file(&state, |file| {
            let host_id = unique_remote_id(file, &display_name);
            let entry =
                HostEntry { id: host_id.clone(), name: display_name.clone(), launch: Launch::Relay(creds.clone()) };
            file.hosts.push(entry.clone());
            chosen_id = host_id;
            saved_entry = Some(entry);
        })?;
        if let Some(entry) = saved_entry {
            hosts(&state)?.connect(entry);
        }
        Ok(chosen_id)
    })
    .await
    .or_internal()?
}

/// Effective and configured data directory for this computer's independent background `duolo serve` daemon.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServerConfig {
    data_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    configured_data_dir: Option<String>,
    default_data_dir: String,
}

fn read_local_server_config(root: &std::path::Path) -> Res<LocalServerConfig> {
    let default_dir = root.join("server");
    let configured = duolo_host::server::configured_data_dir(root);
    let effective = duolo_host::server::resolve_data_dir(root, None)?;
    Ok(LocalServerConfig {
        data_dir: effective.display().to_string(),
        configured_data_dir: configured.map(|p| p.display().to_string()),
        default_data_dir: default_dir.display().to_string(),
    })
}

/// Returns the configured and effective data directory for this computer's local background server.
#[tauri::command]
pub fn local_server_config(state: State<'_, AppState>) -> Res<LocalServerConfig> {
    let root = state.engine().paths().root().to_path_buf();
    read_local_server_config(&root)
}

/// Updates (or resets when `None`/empty) the custom data directory for this computer's local background server in
/// `settings.json`. Refuses to switch directories while a local background daemon is currently running so the running
/// daemon cannot be orphaned.
#[tauri::command]
pub fn set_local_server_data_dir(state: State<'_, AppState>, data_dir: Option<String>) -> Res<LocalServerConfig> {
    let paths = state.engine().paths().clone();
    let current = active_or_resolved_server_dir(paths.root())?;
    if duolo_host::server::DaemonLock::is_locked(&current) {
        return Err(UserError::ServerAlreadyRunning { dir: current.display().to_string() }.into());
    }
    let clean = data_dir.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    duolo_core::Settings::update(&paths.settings_file(), |s| s.server_data_dir = clean)?;
    read_local_server_config(paths.root())
}

/// Starts this machine's `duolo serve` daemon as a detached background process independent of the desktop window.
#[tauri::command]
pub async fn local_server_start(
    app: AppHandle,
    listen: Option<String>,
    token: Option<String>,
    workspace: Option<String>,
    data_dir: Option<String>,
    relay: Option<String>,
) -> Res<duolo_host::server::DaemonStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let listen = listen.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let token = token.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let workspace = workspace.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(std::path::PathBuf::from);
        let custom_data_dir = data_dir.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let (paths, config_server) = {
            let state = app.state::<AppState>();
            let engine = state.engine();
            let paths = engine.paths().clone();
            let server = engine.config().server.clone();
            (paths, server)
        };
        let active_dir = active_or_resolved_server_dir(paths.root())?;
        if duolo_host::server::DaemonLock::is_locked(&active_dir) {
            return Err(UserError::ServerAlreadyRunning { dir: active_dir.display().to_string() }.into());
        }
        let data_dir_path = custom_data_dir.as_deref().map(std::path::Path::new);
        let relay = relay.map(|raw| {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                trimmed.to_string()
            } else if !config_server.trim().is_empty() {
                config_server.trim().to_string()
            } else {
                duolo_core::config::DEFAULT_SERVER.to_string()
            }
        });
        let resolved = duolo_host::server::resolve_server_with_options(
            paths.root(),
            None,
            listen.clone(),
            token.clone(),
            workspace.clone(),
            relay.clone(),
            data_dir_path,
        )?;
        if duolo_host::server::DaemonLock::is_locked(&resolved.data_dir) {
            return Err(UserError::ServerAlreadyRunning { dir: resolved.data_dir.display().to_string() }.into());
        }
        // Only write `settings.json` after validation and lock checks succeed, and only when the caller explicitly
        // chose a directory different from the current effective directory so starting with an untouched `config.toml`
        // directory never copies it into `settings.json`.
        let baseline_dir = duolo_host::server::resolve_data_dir(paths.root(), None)?;
        if let Some(dir) = &custom_data_dir {
            let chosen =
                duolo_host::server::resolve_data_dir_with(paths.root(), None, Some(std::path::Path::new(dir)))?;
            if chosen != baseline_dir {
                let default_dir = paths.root().join("server");
                let same_as_default = chosen == default_dir;
                let _ = duolo_core::Settings::update(&paths.settings_file(), |s| {
                    s.server_data_dir = (!same_as_default).then(|| dir.clone());
                });
            }
        }
        let exe = crate::platform::cli_program(std::env::current_exe()?);
        let mut args: Vec<std::ffi::OsString> = vec![duolo_cli::CLI_ARG.into(), "serve".into()];
        if let Some(addr) = listen {
            args.push("--listen".into());
            args.push(addr.into());
        }
        let startup_token_path = match token {
            Some(tok) => {
                let file = duolo_cli::write_startup_token_file(&resolved.data_dir, &tok)?;
                args.push("--token-file".into());
                args.push(file.clone().into_os_string());
                Some(file)
            }
            None => None,
        };
        if let Some(ws) = workspace {
            args.push("--workspace".into());
            args.push(ws.into_os_string());
        }
        args.push("--data-dir".into());
        args.push(resolved.data_dir.clone().into_os_string());
        if let Some(relay_url) = resolved.relay {
            args.push(format!("--relay={relay_url}").into());
        }
        let res =
            duolo_host::server::daemon::spawn_background(&exe, &args, &resolved.data_dir, Duration::from_secs(10));
        if let Some(file) = startup_token_path {
            let _ = std::fs::remove_file(file);
        }
        let status = res?;
        duolo_host::server::daemon::save_active_server_dir(paths.root(), &resolved.data_dir);
        Ok(status)
    })
    .await
    .or_internal()?
}

/// Gracefully stops this machine's independent background `duolo serve` daemon.
#[tauri::command]
pub async fn local_server_stop(app: AppHandle) -> Res<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = {
            let state = app.state::<AppState>();
            let root = state.engine().paths().root().to_path_buf();
            root
        };
        let data_dir = active_or_resolved_server_dir(&root)?;
        let stopped = duolo_host::server::daemon::stop_daemon(&data_dir, Duration::from_secs(10))?;
        duolo_host::server::daemon::clear_active_server_dir_for(&root, &data_dir);
        Ok(stopped)
    })
    .await
    .or_internal()?
}

/// Generates a one-time 10-minute relay invite link and QR SVG for this machine's background server.
#[tauri::command]
pub async fn local_server_relay_link(
    app: AppHandle,
    user_id: Option<String>,
    workspace: Option<String>,
) -> Res<duolo_host::server::RelayInvite> {
    tauri::async_runtime::spawn_blocking(move || {
        let data_dir = {
            let state = app.state::<AppState>();
            let root = state.engine().paths().root().to_path_buf();
            active_or_resolved_server_dir(&root)?
        };
        let uid = user_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let ws = workspace.as_deref().map(str::trim).filter(|s| !s.is_empty());
        Ok(duolo_host::server::daemon::create_relay_invite(&data_dir, uid, ws)?)
    })
    .await
    .or_internal()?
}

/// Lists all remote desktop clients paired to this machine's background server over relay.
#[tauri::command]
pub async fn local_server_relay_clients(app: AppHandle) -> Res<Vec<duolo_host::server::RelayClientView>> {
    tauri::async_runtime::spawn_blocking(move || {
        let data_dir = {
            let state = app.state::<AppState>();
            let root = state.engine().paths().root().to_path_buf();
            active_or_resolved_server_dir(&root)?
        };
        Ok(duolo_host::server::daemon::list_relay_clients(&data_dir)?)
    })
    .await
    .or_internal()?
}

/// Revokes a paired remote desktop client on this machine's background server.
#[tauri::command]
pub async fn local_server_relay_revoke(app: AppHandle, device_id: String) -> Res<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let data_dir = {
            let state = app.state::<AppState>();
            let root = state.engine().paths().root().to_path_buf();
            active_or_resolved_server_dir(&root)?
        };
        Ok(duolo_host::server::daemon::revoke_relay_client(&data_dir, &device_id)?)
    })
    .await
    .or_internal()?
}
