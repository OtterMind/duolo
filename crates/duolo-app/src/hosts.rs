//! Remote hosts in the desktop (docs/design/wsl-host.md, docs/design/ssh-host.md): connects the ones in `hosts.json` at startup and passes
//! their news to the UI as events of their own (`host-status`, `host-snapshot`, `host-task-events`). The local
//! host's commands, snapshot and events don't go through here, so they are as they were without remote hosts.

use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use duolo_core::UserError;
use duolo_host::hosts::{Event, HostEntry, Hosts, HostsFile, Launch, Status};
use duolo_host::{ssh, view, wsl};
use duolo_ssh::{Answer, Cancel, Mode, Question, Target};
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

/// Questions the UI shows for connections to servers (a password, whether to trust a new one), by number, each with
/// where its answer goes.
#[derive(Default)]
pub struct Questions(Mutex<(u64, HashMap<u64, mpsc::Sender<Answer>>)>);

impl Questions {
    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, HashMap<u64, mpsc::Sender<Answer>>)> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl std::fmt::Debug for Questions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Questions").field("open", &self.lock().1.len()).finish()
    }
}

/// Shows the question in the UI and waits for the answer, or for the connection to be given up.
fn ask(app: &AppHandle, entry: &HostEntry, question: Question, cancel: &Cancel) -> Answer {
    let (answer, answered) = mpsc::channel();
    let questions = &app.state::<AppState>().questions;
    let id = {
        let mut questions = questions.lock();
        questions.0 += 1;
        let id = questions.0;
        questions.1.insert(id, answer);
        id
    };
    let shown = json!({ "id": id, "host": entry.id, "name": entry.name, "question": question });
    let mut given = Answer::Cancelled;
    if app.emit("host-question", shown).is_ok() {
        given = loop {
            match answered.recv_timeout(Duration::from_millis(200)) {
                Ok(answer) => break answer,
                Err(mpsc::RecvTimeoutError::Timeout) if !cancel.is_cancelled() => {}
                Err(_) => break Answer::Cancelled,
            }
        };
    }
    questions.lock().1.remove(&id);
    let _ = app.emit("host-question-done", id);
    given
}

/// The user's answer to a question, or null when they closed it.
#[tauri::command]
pub fn host_answer(state: State<'_, AppState>, id: u64, answer: Option<String>) {
    if let Some(waiting) = state.questions.lock().1.remove(&id) {
        let _ = waiting.send(answer.map_or(Answer::Cancelled, Answer::Text));
    }
}

/// Creates the connections and connects the hosts in `hosts.json` (none for whoever never added one).
pub fn start(app: &AppHandle) {
    let state = app.state::<AppState>();
    let paths = state.paths().clone();
    let handle = app.clone();
    let hosts = Hosts::new(paths.clone(), move |event| on_event(&handle, event));
    let asking = app.clone();
    hosts.set_ask(Arc::new(move |entry, question, cancel| ask(&asking, entry, question, cancel)));
    let _ = state.hosts.set(hosts.clone());
    match HostsFile::load(&paths) {
        Ok(file) => file.hosts.into_iter().for_each(|entry| hosts.connect_quietly(entry)),
        Err(err) => {
            eprintln!("hosts: {err:#}");
            duolo_core::errors::failed("hosts.load", &err);
        }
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
                    // Its terminals are gone with it, or on a server go on without this connection; attaching again
                    // after it reconnects adds them back.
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

pub(crate) fn hosts(state: &AppState) -> Res<&Arc<Hosts>> {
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
        let marked = hosts.prepare_restart(duolo_host::remote::ASK_TIMEOUT);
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
    /// How the user wants a server reached; absent for other hosts.
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<Mode>,
}

/// The remote hosts and where each one's connection stands; empty without any.
#[tauri::command]
pub fn hosts_list(state: State<'_, AppState>) -> Res<Vec<HostView>> {
    let list = hosts(&state)?.list();
    let mode = |launch: &Launch| match launch {
        Launch::Ssh { mode, .. } => Some(*mode),
        _ => None,
    };
    let view = |(entry, status): (HostEntry, Status)| HostView {
        mode: mode(&entry.launch),
        id: entry.id,
        name: entry.name,
        status,
    };
    Ok(list.into_iter().map(view).collect())
}

/// Runs a UI command on a remote host: the same name and arguments the UI gives the local one. What is typed into a
/// terminal there doesn't come here, but goes in order (`crate::in_order`).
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
        let paths = state.paths().clone();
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

/// Runs `job` with the connections, off the main thread.
async fn with_hosts<T: Send + 'static>(
    app: AppHandle,
    job: impl FnOnce(&AppState, &Arc<Hosts>) -> Res<T> + Send + 'static,
) -> Res<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        job(&state, hosts(&state)?)
    })
    .await
    .or_internal()?
}

/// The host as `hosts.json` lists it.
fn listed(state: &AppState, host: &str) -> Res<HostEntry> {
    let file = HostsFile::load(state.engine().paths())?;
    let entry = file.hosts.into_iter().find(|h| h.id == host);
    entry.ok_or_else(|| duolo_host::Error::internal(format!("no host {host}")))
}

/// Connects the host again (after it failed or was stopped), as `hosts.json` lists it.
#[tauri::command]
pub async fn host_reconnect(app: AppHandle, host: String) -> Res<()> {
    with_hosts(app, move |state, hosts| {
        hosts.connect(listed(state, &host)?);
        Ok(())
    })
    .await
}

/// Connects a server that runs an older Duolo and replaces that: its agents are interrupted, and resume.
#[tauri::command]
pub async fn host_update(app: AppHandle, host: String) -> Res<()> {
    with_hosts(app, move |state, hosts| {
        hosts.update(listed(state, &host)?);
        Ok(())
    })
    .await
}

/// How long a server gets to stop its agents when the user stops them.
const STOP_WAIT: Duration = Duration::from_secs(20);

/// Stops every agent on a server and disconnects from it.
#[tauri::command]
pub async fn host_stop_agents(app: AppHandle, host: String) -> Res<()> {
    with_hosts(app, move |_, hosts| hosts.shut_down(&host, STOP_WAIT)).await
}

/// The network may be back, or the user is: servers waiting to be tried again are tried now.
#[tauri::command]
pub fn hosts_try_now(state: State<'_, AppState>) -> Res<()> {
    hosts(&state)?.try_now();
    Ok(())
}

/// The hosts named in the user's `~/.ssh/config`, to choose from.
#[tauri::command]
pub async fn ssh_names() -> Res<Vec<String>> {
    tauri::async_runtime::spawn_blocking(duolo_ssh::config::names).await.or_internal()
}

/// Adds a server as a host and connects it, or connects it another way when it was there already. Its id is
/// `ssh:<user@host>`.
#[tauri::command]
pub async fn host_add_ssh(app: AppHandle, target: String, mode: Option<Mode>) -> Res<String> {
    with_hosts(app, move |state, hosts| {
        let target = Target::parse(&target)?;
        let entry = edit_hosts_file(state, |file| file.add_ssh(&target, mode))?;
        let id = entry.id.clone();
        hosts.connect(entry);
        Ok(id)
    })
    .await
}

/// Opens `port` of the server's `localhost` on this computer; returns the port here.
#[tauri::command]
pub async fn host_forward(app: AppHandle, host: String, port: u16) -> Res<u16> {
    with_hosts(app, move |_, hosts| hosts.forward(&host, port)).await
}

/// A server's forwarded ports: each on it, and the one here.
#[tauri::command]
pub fn host_forwards(state: State<'_, AppState>, host: String) -> Res<Vec<(u16, u16)>> {
    Ok(hosts(&state)?.forwards(&host))
}

#[tauri::command]
pub async fn host_end_forward(app: AppHandle, host: String, port: u16) -> Res<()> {
    with_hosts(app, move |_, hosts| {
        hosts.end_forward(&host, port);
        Ok(())
    })
    .await
}

/// How `ssh` names a server.
fn ssh_target(state: &AppState, host: &str) -> Res<Target> {
    match hosts(state)?.entry(host).map(|e| e.launch) {
        Some(Launch::Ssh { target, .. }) => Ok(Target::parse(&target)?),
        Some(_) => Err(duolo_host::Error::internal(format!("{host} isn't an SSH host"))),
        None => Err(UserError::HostNotConnected { host: host.to_string() }.into()),
    }
}

/// Opens a server's folder in VS Code (its Remote - SSH extension).
#[tauri::command]
pub async fn host_open_vscode(app: AppHandle, host: String, path: String) -> Res<()> {
    with_hosts(app, move |state, _| {
        let target = ssh_target(state, &host)?;
        let opened = crate::platform::open_in_vscode(&target.to_string(), &path);
        opened.map_err(|_| UserError::VscodeMissing.into())
    })
    .await
}

/// Opens a copy of a server's document, as one on this computer opens: viewed when it is of a kind to view, else shown
/// in the file manager.
pub(crate) async fn open_remote_document(app: AppHandle, host: String, folder: String, path: String) -> Res<()> {
    with_hosts(app, move |_, hosts| {
        let (name, data) = fetch_document(hosts, &host, &folder, &path)?;
        let dir = tempfile::Builder::new().prefix("duolo-").tempdir()?.keep();
        std::fs::write(dir.join(&name), data)?;
        crate::platform::open_document(&name, &dir.to_string_lossy(), None)
            .map_err(|_| UserError::CannotOpenFile { path }.into())
    })
    .await
}

/// Pictures of servers shown lately: which (server, folder, path and version), and the copy on this computer.
type Pictures = std::collections::VecDeque<([String; 4], tempfile::TempDir, view::DocumentView)>;
static PICTURES: Mutex<Pictures> = Mutex::new(Pictures::new());
const PICTURES_KEPT: usize = 8;

/// A server's file for the side panel, read by the server (its `view_document`, `asked` being the arguments). A picture
/// is shown from a copy; pictures in a Markdown file aren't.
pub(crate) async fn view_remote_document(
    app: AppHandle,
    host: String,
    worktree: String,
    asked: serde_json::Value,
) -> Res<view::DocumentView> {
    with_hosts(app, move |state, hosts| {
        let answer = hosts.call(&host, "view_document", asked)?;
        let mut seen: view::DocumentView = serde_json::from_value(answer).map_err(anyhow::Error::from)?;
        // Addresses of the server's own, for browsers.
        (seen.token, seen.file, seen.page) = (None, None, None);
        if seen.preview != Some(view::Preview::Image) {
            return Ok(seen);
        }
        let pictures = || PICTURES.lock().unwrap_or_else(|p| p.into_inner());
        let which = [host.clone(), worktree.clone(), seen.path.clone(), seen.version.clone()];
        let known = pictures().iter().find(|(of, ..)| *of == which).map(|(.., copy)| copy.clone());
        let copy = match known {
            Some(copy) => copy,
            None => {
                let (name, data) = fetch_document(hosts, &host, &worktree, &seen.path)?;
                let dir = tempfile::Builder::new().prefix("duolo-").tempdir()?;
                std::fs::write(dir.path().join(&name), data)?;
                let folder = dir.path().to_string_lossy().into_owned();
                let copy = state.previews.view(&name, &folder, &folder, None, None, true)?;
                let mut pictures = pictures();
                pictures.push_back((which, dir, copy.clone()));
                if pictures.len() > PICTURES_KEPT {
                    pictures.pop_front();
                }
                copy
            }
        };
        (seen.token, seen.file) = (copy.token, copy.file);
        Ok(seen)
    })
    .await
}

/// See `commands::document_version`.
pub(crate) async fn remote_document_version(
    app: AppHandle,
    host: String,
    worktree: String,
    path: String,
) -> Res<Option<String>> {
    with_hosts(app, move |_, hosts| {
        let version = hosts.call(&host, "document_version", json!({ "path": path, "worktree": worktree }))?;
        Ok(serde_json::from_value(version).map_err(anyhow::Error::from)?)
    })
    .await
}

/// A server's file: its name, as one for this computer, and what is in it.
fn fetch_document(hosts: &Hosts, host: &str, folder: &str, path: &str) -> Res<(String, Vec<u8>)> {
    let fetched = hosts.call(host, "fetch_document", json!({ "folder": folder, "path": path }))?;
    let (name, data): (String, String) = serde_json::from_value(fetched).map_err(anyhow::Error::from)?;
    let data = base64::engine::general_purpose::STANDARD.decode(data).map_err(anyhow::Error::from)?;
    Ok((name_here(&name), data))
}

/// A server's file name as one any computer takes: only its last part, and nothing Windows refuses in it.
fn name_here(name: &str) -> String {
    let last = std::path::Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned());
    let refused = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    last.unwrap_or_else(|| "document".into()).replace(refused, "_")
}

/// `hosts.json` is changed by one command at a time.
static HOSTS_FILE: Mutex<()> = Mutex::new(());

fn edit_hosts_file<T>(state: &AppState, change: impl FnOnce(&mut HostsFile) -> T) -> Res<T> {
    let _one = HOSTS_FILE.lock().unwrap_or_else(|p| p.into_inner());
    let paths = state.paths().clone();
    let (mut file, aside) = HostsFile::load_or_set_aside(&paths);
    if let Some(aside) = aside {
        eprintln!("hosts: hosts.json was broken; kept as {} and started over", aside.display());
        duolo_core::errors::failure("hosts.load", "internal", Some("json.broken"));
    }
    let changed = change(&mut file);
    file.save(&paths)?;
    Ok(changed)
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

/// Opens a terminal in a host's folder: a shell in its distro, not on Windows, or on the server.
#[tauri::command]
pub fn host_open_terminal(state: State<'_, AppState>, host: String, path: String) -> Res<()> {
    if ssh::is_ssh(&host) {
        let config = std::env::var_os(duolo_host::hosts::SSH_CONFIG).map(std::path::PathBuf::from);
        let target = ssh_target(&state, &host)?;
        let (ssh, args) = duolo_ssh::in_terminal(&target, config.as_deref(), &ssh::shell_command(&path))?;
        return Ok(crate::platform::open_terminal_with(&ssh, &args)?);
    }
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

#[cfg(test)]
mod tests {
    #[test]
    fn a_servers_file_name_is_taken_anywhere() {
        let name = super::name_here("/srv/../notes/what? \"a|b\" <1:2>*.md");
        assert_eq!(name, "what_ _a_b_ _1_2__.md");
        assert_eq!(super::name_here("/"), "document");
    }
}
