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
            match status {
                Status::Connected { .. } => remote.changed(&host),
                Status::Failed { .. } | Status::Stopped => {
                    remote.forget(&host);
                    // Its terminals are gone with it; attaching again after it reconnects adds them back.
                    app.state::<AppState>().terminals.lock().retain(|(h, _, _), _| *h != host);
                }
                Status::Connecting | Status::Installing => {}
            }
            let _ = app.emit("host-status", json!({ "host": host, "status": status }));
        }
        Event::Notify { host, method, params } => match method.as_str() {
            "snapshot" => {
                remote.changed(&host);
                let _ = app.emit("host-snapshot", json!({ "host": host, "snapshot": params }));
            }
            "task-states" => {
                if let Ok(states) = serde_json::from_value(params) {
                    remote.lock().hosts.entry(host).or_default().states = states;
                }
            }
            "task-events" => {
                if let Ok(events) = serde_json::from_value::<Vec<duolo_core::TaskEvent>>(params.clone()) {
                    let events = events.into_iter().map(|e| duolo_host::phone::remote_event(&host, e));
                    remote.lock().events.extend(events);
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

/// Stops every remote host's agents and its `duolo serve`, as quitting stops the local ones.
pub fn disconnect_all(state: &AppState) {
    if let Some(hosts) = state.hosts.get() {
        hosts.disconnect_all(QUIT_WAIT);
    }
}

/// Before restarting to update: the agents running on the hosts resume after it too, like this computer's.
pub fn prepare_restart(state: &AppState) {
    if let Some(hosts) = state.hosts.get() {
        let marked = hosts.prepare_restart(ASK_TIMEOUT);
        if marked > 0 {
            eprintln!("update: {marked} agents on hosts will resume after the restart");
        }
    }
}

#[derive(Debug, Serialize)]
pub struct HostView {
    id: String,
    name: String,
    status: Status,
}

/// The remote hosts and where each one's connection stands; empty without any.
#[tauri::command]
pub fn hosts_list(state: State<'_, AppState>) -> Res<Vec<HostView>> {
    let list = hosts(&state)?.list();
    Ok(list.into_iter().map(|(entry, status)| HostView { id: entry.id, name: entry.name, status }).collect())
}

/// Runs a UI command on a remote host: the same name and arguments the UI gives the local one.
#[tauri::command]
pub async fn host_call(app: AppHandle, host: String, method: String, args: Value) -> Res<Value> {
    tauri::async_runtime::spawn_blocking(move || hosts(&app.state::<AppState>())?.call(&host, &method, args))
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
    let (mut file, aside) = HostsFile::load_or_set_aside(&paths);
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

/// Disconnects a host and takes it off the list. Its projects and tasks stay on it, for when it is added again.
#[tauri::command]
pub async fn host_remove(app: AppHandle, host: String) -> Res<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        edit_hosts_file(&state, |file| file.hosts.retain(|h| h.id != host))?;
        hosts(&state)?.remove(&host);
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
fn distro(state: &AppState, host: &str) -> Res<String> {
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
                None if is_dir => wsl::Pasted::Inside(path.clone()),
                None => wsl::Pasted::Upload,
            };
            paths.push(match pasted {
                wsl::Pasted::Inside(p) | wsl::Pasted::Mounted(p) => p,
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

/// What the desktop keeps of each connected host for its own loops (reminders, phones, plugins): the tasks' states
/// it last reported, its share of the phones' overview (fetched again once the host's snapshot changed), and task
/// events not yet passed on. A host that goes away is forgotten, so its tasks stop counting.
#[derive(Default)]
pub struct Remote(Mutex<RemoteInner>);

#[derive(Default)]
struct RemoteInner {
    hosts: std::collections::BTreeMap<String, HostCache>,
    events: Vec<duolo_core::TaskEvent>,
}

/// A host's share of the phones' overview.
type PhonePart = duolo_host::phone::RemotePart;

#[derive(Default)]
struct HostCache {
    states: duolo_host::live::StatesReport,
    /// Its share of the phones' overview, and whether its snapshot changed since.
    phone: Option<PhonePart>,
    stale: bool,
    fetching: bool,
}

/// How long the desktop's own loops wait for a host: one that hangs mustn't hold them up.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(10);

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").field("hosts", &self.lock().hosts.len()).finish()
    }
}

impl Remote {
    fn lock(&self) -> std::sync::MutexGuard<'_, RemoteInner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Each host's tasks' states, for reminders.
    pub fn states(&self) -> Vec<(String, duolo_host::live::StatesReport)> {
        self.lock().hosts.iter().map(|(host, c)| (host.clone(), c.states.clone())).collect()
    }

    /// The hosts' task events since the last call, in the desktop's numbering.
    pub fn take_events(&self) -> Vec<duolo_core::TaskEvent> {
        std::mem::take(&mut self.lock().events)
    }

    fn changed(&self, host: &str) {
        self.lock().hosts.entry(host.to_string()).or_default().stale = true;
    }

    fn forget(&self, host: &str) {
        self.lock().hosts.remove(host);
    }

    /// The connected hosts' projects, tasks and agents for phones. A host whose snapshot changed is asked again in the
    /// background, and what was there meanwhile is used, so a host that hangs never holds up the snapshot loop.
    /// With `wait`, a host nothing is known of yet is asked here (at most [`ASK_TIMEOUT`]): a phone's sync waits
    /// for its answer anyway.
    pub fn phone_parts(&self, app: &AppHandle, hosts: &Arc<Hosts>, wait: bool) -> PhonePart {
        let mut all = PhonePart::default();
        for entry in hosts.connected() {
            let (cached, refresh) = {
                let mut inner = self.lock();
                let cache = inner.hosts.entry(entry.id.clone()).or_default();
                let refresh = (cache.stale || cache.phone.is_none()) && !cache.fetching;
                if refresh {
                    cache.fetching = true;
                    cache.stale = false;
                }
                (cache.phone.clone(), refresh)
            };
            let part = match (cached, refresh) {
                (None, true) if wait => fetch_phone_part(app, hosts, &entry),
                (cached, true) => {
                    let (app, hosts, entry) = (app.clone(), hosts.clone(), entry.clone());
                    std::thread::spawn(move || {
                        fetch_phone_part(&app, &hosts, &entry);
                    });
                    cached
                }
                (cached, false) => cached,
            };
            if let Some(part) = part {
                all.merge(part);
            }
        }
        all
    }
}

/// Asks a host for its share of the phones' overview and keeps it; `None` when it didn't answer in time.
fn fetch_phone_part(app: &AppHandle, hosts: &Hosts, entry: &duolo_host::hosts::HostEntry) -> Option<PhonePart> {
    let answer = hosts.call_within(&entry.id, "phone_overview", Value::Null, ASK_TIMEOUT);
    let part = answer
        .ok()
        .and_then(|v| serde_json::from_value::<duolo_core::wire::Overview>(v).ok())
        .map(|overview| duolo_host::phone::remote_part(&entry.id, &entry.name, overview));
    let state = app.state::<AppState>();
    let mut inner = state.remote.lock();
    let cache = inner.hosts.entry(entry.id.clone()).or_default();
    cache.fetching = false;
    match &part {
        Some(part) => cache.phone = Some(part.clone()),
        // Asked again next time.
        None => cache.stale = true,
    }
    part
}
