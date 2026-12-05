//! Remote hosts in the desktop (docs/design/wsl-host.md): connects the ones in `hosts.json` at startup and passes
//! their news to the UI as events of their own (`host-status`, `host-snapshot`, `host-task-events`). The local
//! host's commands, snapshot and events don't go through here, so they are as they were without remote hosts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use duolo_host::hosts::{Event, Hosts, HostsFile, Status};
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
    match event {
        Event::Status { host, status } => {
            let _ = app.emit("host-status", json!({ "host": host, "status": status }));
        }
        Event::Notify { host, method, params } => match method.as_str() {
            "snapshot" => {
                let _ = app.emit("host-snapshot", json!({ "host": host, "snapshot": params }));
            }
            "task-events" => {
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
