//! The UI's commands, off the main thread. They wait for the engine's lock, and the main thread waiting for it freezes
//! the whole window: it must never do that, however long someone holds the lock. So a command runs on a thread of
//! [`duolo_host::in_order`]'s, in the order they came, unless it is listed in [`ON_MAIN`]. What is typed into terminals
//! has a thread to itself, so no other command holds it up, and each remote host has one, so one that hangs holds up
//! no other.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use duolo_host::in_order::{is_input, is_quick, Lane};
use serde::Deserialize;
use serde_json::Value;
use tauri::ipc::{Invoke, InvokeBody};
use tauri::Manager;

use crate::{AppState, Error, OrInternal, Res};

/// The quick commands of the input that are async here: run by the UI's handler they would only start in the lane.
const ASYNC: &[&str] =
    &["insert_context", "send_text", "set_surface", "set_task_permission", "set_task_model", "open_model_menu"];

/// Commands that run right where they come in, on the main thread. Only what never takes the engine's lock, and has a
/// reason not to wait behind the other commands.
const ON_MAIN: &[&str] = &[
    // Must work while the others are stuck. The second asks the engine on a thread of its own.
    "quit",
    "request_full_quit",
    // Asked many times a second while the user speaks, or ends that at once: a cancel must find the start before it.
    // The start is async, so it only begins here.
    "voice_start",
    "voice_status",
    "voice_stop_capture",
    "voice_cancel",
    // Only note something down.
    "page_visible",
    "log",
];

/// Where a command waits its turn.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Place {
    /// What goes into this computer's terminals.
    Typing,
    /// What goes into a remote host's.
    Host(String),
    Commands,
}

/// The arguments of `hosts::host_call`.
#[derive(Deserialize)]
struct HostCall {
    host: String,
    method: String,
    args: Value,
}

/// `handler`, with the commands run in lanes; the UI gets its answers as before. An async command only starts there.
pub fn off_main(
    handler: impl Fn(Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    let handler = Arc::new(handler);
    let lanes: Mutex<HashMap<Place, Lane<Invoke>>> = Mutex::default();
    move |invoke| {
        let Some(lane) = place_of(invoke.message.command(), arguments(&invoke)) else { return handler(invoke) };
        let mut lanes = lanes.lock().unwrap_or_else(|p| p.into_inner());
        if !lanes.contains_key(&lane) {
            let in_lane = handler.clone();
            match Lane::start(move |invoke| run(invoke, &in_lane)) {
                Ok(started) => drop(lanes.insert(lane.clone(), started)),
                Err(err) => {
                    eprintln!("commands: no thread for {lane:?}: {err}");
                    duolo_core::errors::failed_std("commands.thread", &err);
                    return handler(invoke);
                }
            }
        }
        lanes[&lane].send(invoke);
        true
    }
}

fn arguments(invoke: &Invoke) -> &Value {
    match invoke.message.payload() {
        InvokeBody::Json(args) => args,
        InvokeBody::Raw(_) => &Value::Null,
    }
}

/// None: it runs right here.
fn place_of(command: &str, args: &Value) -> Option<Place> {
    if command == "host_call" && args["method"].as_str().is_some_and(is_input) {
        if let Some(host) = args["host"].as_str() {
            return Some(Place::Host(host.into()));
        }
    }
    match command {
        _ if is_input(command) => Some(Place::Typing),
        _ if ON_MAIN.contains(&command) => None,
        _ => Some(Place::Commands),
    }
}

fn run<H: Fn(Invoke) -> bool + Send + Sync + 'static>(invoke: Invoke, handler: &Arc<H>) {
    let command = invoke.message.command();
    if command == "host_call" && matches!(place_of(command, arguments(&invoke)), Some(Place::Host(_))) {
        send_to_host(invoke);
    } else if ASYNC.contains(&command) && is_quick(command, arguments(&invoke)) {
        run_here(invoke);
    } else if is_input(command) && !is_quick(command, arguments(&invoke)) {
        // It only starts here: what is typed meanwhile doesn't wait for it.
        let handler = handler.clone();
        std::thread::spawn(move || handle(invoke, &*handler));
    } else {
        handle(invoke, &**handler);
    }
}

/// The command as the UI's handler runs it, answered with an error when it panics.
fn handle(invoke: Invoke, handler: &impl Fn(Invoke) -> bool) {
    let (command, resolver) = (invoke.message.command().to_string(), invoke.resolver.clone());
    if let Err(err) = answered(&command, || Ok(handler(invoke))) {
        resolver.reject(err);
    }
}

/// Runs a command to its end on this thread, though the UI's command of that name is async.
fn run_here(invoke: Invoke) {
    let app = invoke.message.webview_ref().app_handle().clone();
    let state = app.state::<AppState>();
    let command = invoke.message.command();
    let result = answered(command, || {
        duolo_host::commands::dispatch(&state.host, command, arguments(&invoke).clone())
            .unwrap_or_else(|| Err(anyhow::anyhow!("unknown command {command}")))
    });
    state.changed();
    match result {
        Ok(value) => invoke.resolver.resolve(value),
        Err(err) => invoke.resolver.reject(err),
    }
}

/// What `work` returns, or an error when it panics: the UI would wait for its answer forever.
fn answered<T>(command: &str, work: impl FnOnce() -> anyhow::Result<T>) -> Res<T> {
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(result) => Ok(result?),
        Err(_) => Err(Error::internal(format!("{command} panicked"))),
    }
}

/// `hosts::host_call`, with the request on its way to the host when this returns; its answer is waited for elsewhere.
fn send_to_host(invoke: Invoke) {
    let app = invoke.message.webview_ref().app_handle().clone();
    let started = (|| -> Res<_> {
        let HostCall { host, method, args } =
            HostCall::deserialize(arguments(&invoke)).map_err(|err| Error::internal(err.to_string()))?;
        crate::hosts::hosts(&app.state::<AppState>())?.start_call(&host, &method, args)
    })();
    match started {
        Ok(answer) => invoke.resolver.respond_async(async move {
            let answered = tauri::async_runtime::spawn_blocking(move || answer.wait()).await.or_internal();
            Ok(answered.and_then(|result| result)?)
        }),
        Err(err) => invoke.resolver.reject(err),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Each is a command the UI has, by its name.
    #[test]
    fn the_commands_are_the_uis() {
        let registered = include_str!("main.rs");
        for command in duolo_host::in_order::COMMANDS {
            assert!(registered.contains(&format!("commands::{command},")), "{command} is not a command");
        }
        for command in ASYNC {
            assert!(is_input(command) && duolo_host::commands::METHODS.contains(command), "{command}");
        }
        // A quick one that is async and not listed would be overtaken by the keys typed after it.
        let source = include_str!("commands.rs");
        for command in duolo_host::in_order::COMMANDS {
            if source.contains(&format!("pub async fn {command}(")) && is_quick(command, &json!({ "submit": false })) {
                assert!(ASYNC.contains(command), "{command} is async");
            }
        }
    }

    #[test]
    fn a_command_that_panics_is_answered() {
        assert_eq!(answered("write", || Ok(1)).unwrap(), 1);
        assert!(answered::<()>("write", || Err(anyhow::anyhow!("no terminal"))).is_err());
        let err = answered::<()>("write", || panic!("on purpose")).unwrap_err();
        assert_eq!((err.code(), err.to_string().contains("write")), ("internal", true));
    }

    #[test]
    fn commands_wait_where_they_hold_up_nothing_else() {
        let on =
            |host: &str, method: &str| place_of("host_call", &json!({ "host": host, "method": method, "args": {} }));
        assert_eq!(place_of("write", &json!({ "task": 1 })), Some(Place::Typing));
        assert_eq!(on("wsl:Ubuntu", "write"), Some(Place::Host("wsl:Ubuntu".into())));
        assert_eq!(on("ssh:box", "send_text"), Some(Place::Host("ssh:box".into())));
        assert_eq!(on("wsl:Ubuntu", "merge_task"), Some(Place::Commands), "nothing typed waits for it");
        assert_eq!(place_of("snapshot", &json!({})), Some(Place::Commands));
        assert_eq!(place_of("a_command_added_later", &Value::Null), Some(Place::Commands), "off the main thread");
        assert_eq!(place_of("quit", &json!({})), None);
    }

    /// What stays on the main thread never takes the engine's lock, by its source: neither it nor what it calls in the
    /// files here.
    #[test]
    fn nothing_on_the_main_thread_takes_the_engine() {
        // A Windows checkout has CRLF line ends: without this a body runs on to the end of the file.
        let sources = [include_str!("commands.rs"), include_str!("main.rs")].map(|s| s.replace("\r\n", "\n"));
        let body = |name: &str| {
            let start = sources.iter().find_map(|s| Some((s.as_str(), s.find(&format!("fn {name}("))?)));
            let (source, start) = start.unwrap_or_else(|| panic!("no command {name}"));
            source[start..].split("\n}\n").next().unwrap()
        };
        let registered_async =
            |name: &str| sources.iter().any(|s| s.contains(&format!("#[tauri::command]\npub async fn {name}(")));
        for command in ON_MAIN {
            let body = body(command);
            if registered_async(command) {
                continue;
            }
            for taken in [".engine()", "state.host", "host::", "current_quit_options"] {
                let on_a_thread = body.find("thread::spawn").is_some_and(|at| !body[..at].contains(taken));
                assert!(!body.contains(taken) || on_a_thread, "{command} uses {taken} on the main thread");
            }
        }
    }
}
