//! A built-in plugin in a process of its own (`NativeEntry::own_process`): Duolo starts itself again as
//! `<program> __plugin <id>`, and that process speaks the protocol of a plugin's program on stdin and stdout for the
//! plugin's code. For plugins calling libraries that aren't Rust: `catch_unwind` holds a panic, but a library that
//! crashes takes its whole process along, and this way that isn't Duolo.

use std::ffi::OsString;
use std::io::BufReader;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use duolo_core::errors::{self, Program};
use duolo_core::Paths;
use duolo_plugin_api::native::{dispatch, reply, set_asked, Dispatched};
use duolo_plugin_api::protocol::{method, ErrorCode, MAX_PENDING};
use duolo_plugin_api::{HostApi, NativeEntry, NativePlugin, PluginError};
use serde_json::Value;

use crate::process::{panic_text, read_line, InFlight};
use crate::rpc::{parse_any_size, write_lines, CallError, Connection, Incoming};

/// The first argument of such a process; the plugin's id follows.
pub const PLUGIN_ARG: &str = "__plugin";
/// After the plugin's id when `duolo serve` starts it: the same program is the `duolo` command or the desktop app too.
const SERVE_ARG: &str = "serve";

/// What the program is started with to run the plugin `id`.
pub(crate) fn args(id: &str) -> Vec<String> {
    let serve = (errors::program() == Some(Program::Serve)).then(|| SERVE_ARG.into());
    [PLUGIN_ARG.into(), id.into()].into_iter().chain(serve).collect()
}
/// The longest Duolo takes to answer the plugin: more than anything it may be asked for.
const HOST_ANSWERS_WITHIN: Duration = Duration::from_secs(120);

/// When `args` (the program's name first) ask for a plugin's process, runs the plugin until Duolo closes its stdin.
/// Call it first thing in `main`. What goes wrong in it is recorded as `program`'s, or as that of `duolo serve`.
pub fn run_if_asked(
    args: &[OsString],
    program: Program,
    natives: impl FnOnce() -> Vec<NativeEntry>,
) -> Option<ExitCode> {
    if args.get(1).is_none_or(|arg| arg != PLUGIN_ARG) {
        return None;
    }
    let id = args.get(2).and_then(|id| id.to_str()).unwrap_or_default();
    let Some(entry) = natives().into_iter().find(|n| n.id == id) else {
        eprintln!("no built-in plugin {id:?}");
        return Some(ExitCode::FAILURE);
    };
    // Duolo catches a panic here and answers with it, so without a record nobody but the user would hear of it.
    if let Ok(paths) = Paths::discover() {
        let serve = args.get(3).is_some_and(|arg| arg == SERVE_ARG);
        errors::install(&paths, if serve { Program::Serve } else { program });
    }
    serve(id, (entry.make)());
    Some(ExitCode::SUCCESS)
}

/// Runs `plugin` for the Duolo at the other end of stdin and stdout; returns when it closes them. A panic of the plugin
/// ends the process, which Duolo counts as a crash.
fn serve(id: &str, mut plugin: Box<dyn NativePlugin>) {
    let (out, lines) = mpsc::channel();
    std::thread::spawn(move || write_lines(lines, std::io::stdout()));
    let conn = Arc::new(Connection::new(out, None));
    let (todo, messages) = mpsc::channel();
    // Answers to the plugin's own requests are handed over while it waits for them in the middle of a call.
    let (id, answers) = (id.to_string(), conn.clone());
    std::thread::spawn(move || {
        let mut stdin = BufReader::new(std::io::stdin());
        while let Some(line) = read_line(&mut stdin, usize::MAX) {
            let Ok(line) = line else { continue };
            match parse_any_size(&line, &id) {
                Ok(Incoming::Reply { id, result }) => answers.deliver(id, result),
                Ok(Incoming::Request { method, params, .. } | Incoming::Notification { method, params }) => {
                    if todo.send((method, params, line, Instant::now())).is_err() {
                        break;
                    }
                }
                Err(_) => {}
            }
        }
        answers.close();
    });
    let host: Arc<dyn HostApi> = Arc::new(Remote(conn.clone()));
    let jobs = Arc::new(AtomicUsize::new(0));
    for (name, params, line, arrived) in messages {
        // Its texts are in the language of the Duolo that asks, which this process can't see change.
        if matches!(name.as_str(), method::INITIALIZE | method::LOCALE_CHANGED) {
            if let Some(locale) = params.get("locale").and_then(Value::as_str) {
                duolo_core::i18n::set_locale(locale);
            }
        }
        set_asked(arrived);
        match dispatch(plugin.as_mut(), &host, &line) {
            Dispatched::Now(Some(answer)) => {
                conn.send_line(answer.to_string());
            }
            Dispatched::Now(None) => {}
            Dispatched::Later { id, job } => {
                if jobs.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
                    jobs.fetch_sub(1, Ordering::SeqCst);
                    conn.send_line(reply(id, Err(busy("too many calls at once"))).to_string());
                    continue;
                }
                let (conn, slot) = (conn.clone(), InFlight(jobs.clone()));
                std::thread::spawn(move || {
                    let _slot = slot;
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))
                        .unwrap_or_else(|p| Err(PluginError::new(ErrorCode::CommandFailed, panic_text(&p))));
                    conn.send_line(reply(id, result).to_string());
                });
            }
        }
    }
}

fn busy(message: &str) -> PluginError {
    PluginError::new(ErrorCode::Busy, message)
}

/// Duolo, from the plugin's process.
struct Remote(Arc<Connection>);

impl HostApi for Remote {
    fn call(&self, method: &str, params: Value) -> Result<Value, PluginError> {
        self.0.call(method, params, HOST_ANSWERS_WITHIN).map_err(|err| match err {
            CallError::Rejected(err) => {
                let code = err.data_code.and_then(|code| serde_json::from_value(Value::String(code)).ok());
                PluginError::new(code.unwrap_or(ErrorCode::CommandFailed), err.message)
            }
            CallError::TimedOut => busy("Duolo did not answer in time"),
            CallError::Closed => PluginError::new(ErrorCode::CommandFailed, "Duolo is gone"),
        })
    }
}
