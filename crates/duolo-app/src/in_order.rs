//! What the user types into a terminal, off the main thread. These commands wait for the engine's lock, and the main
//! thread waiting for it freezes the whole window. They run on a thread of their own in the order they came
//! ([`duolo_host::in_order`]): one for this computer, and one for each remote host, so one that hangs holds up no other.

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
const ASYNC: &[&str] = &["insert_context", "send_text", "set_surface", "set_task_permission", "set_task_model"];

/// The arguments of `hosts::host_call`.
#[derive(Deserialize)]
struct HostCall {
    host: String,
    method: String,
    args: Value,
}

/// `handler`, with the terminals' input run in lanes; the UI gets its answers as before.
pub fn terminal_input(
    handler: impl Fn(Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    let handler = Arc::new(handler);
    let lanes: Mutex<HashMap<String, Lane<Invoke>>> = Mutex::default();
    move |invoke| {
        let Some(lane) = lane_of(invoke.message.command(), arguments(&invoke)) else { return handler(invoke) };
        let mut lanes = lanes.lock().unwrap_or_else(|p| p.into_inner());
        if !lanes.contains_key(&lane) {
            let in_lane = handler.clone();
            match Lane::start(move |invoke| run(invoke, &*in_lane)) {
                Ok(started) => drop(lanes.insert(lane.clone(), started)),
                Err(err) => {
                    eprintln!("terminal input: no thread for it: {err}");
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

/// The lane a command waits in: a remote host's id, or an empty one for this computer. None: it isn't input.
fn lane_of(command: &str, args: &Value) -> Option<String> {
    if command == "host_call" {
        return args["method"].as_str().filter(|m| is_input(m)).and_then(|_| args["host"].as_str()).map(Into::into);
    }
    is_input(command).then(String::new)
}

fn run(invoke: Invoke, handler: &impl Fn(Invoke) -> bool) {
    let command = invoke.message.command();
    if command == "host_call" {
        send_to_host(invoke);
    } else if ASYNC.contains(&command) && is_quick(command, arguments(&invoke)) {
        run_here(invoke);
    } else {
        handler(invoke);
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
    fn each_host_has_a_lane_of_its_own() {
        let on =
            |host: &str, method: &str| lane_of("host_call", &json!({ "host": host, "method": method, "args": {} }));
        assert_eq!(lane_of("write", &json!({ "task": 1 })), Some(String::new()));
        assert_eq!(on("wsl:Ubuntu", "write"), Some("wsl:Ubuntu".into()));
        assert_eq!(on("ssh:box", "send_text"), Some("ssh:box".into()));
        assert_eq!(on("wsl:Ubuntu", "merge_task"), None, "takes long, and nothing typed waits for it");
        assert_eq!(lane_of("host_call", &Value::Null), None);
        assert_eq!(lane_of("snapshot", &json!({})), None);
    }
}
