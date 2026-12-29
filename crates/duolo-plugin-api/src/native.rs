//! Plugins compiled into Duolo (docs/builtin-plugins.md). They implement [`NativePlugin`] instead of running as
//! a program, but the interface is the protocol itself: the same methods, parameter types and error codes, only
//! without a pipe in between. What they may ask of Duolo goes through [`HostApi::call`], which the host answers
//! exactly as it answers a program's request, capability check included.
//!
//! The host calls a native plugin on a thread of its own, one call at a time, and treats a panic as a crash
//! and a call that never returns as a hang, as it does for programs. So a built-in plugin can no more take
//! Duolo down than a third-party one; one calling libraries that aren't Rust runs in a process of its own for that
//! ([`NativeEntry::own_process`]). Work that takes a while (a database query) is a [`Job`]: it runs on a
//! thread of its own, so the plugin's other calls don't wait behind it.

use std::cell::Cell;
use std::sync::Arc;
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::protocol::{
    method, CommandRunParams, ErrorCode, EventParams, HookDecision, HookRunParams, InitializeResult, LogLevel,
    LogParams, NotifyParams, ScheduleFireParams, ToolCallParams, MAX_MESSAGE_BYTES,
};
use crate::{Command, CommandResult, Overview};

/// Why a call failed: a protocol error code and a detail for the log (English, not shown to users).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub code: ErrorCode,
    pub message: String,
}

impl PluginError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for PluginError {}

/// What a native plugin may ask of Duolo: the plugin → host half of the protocol.
pub trait HostApi: Send + Sync {
    /// Any plugin → host method (`method::*`) with its parameters. The host checks the plugin's capabilities
    /// first, as for a program.
    fn call(&self, method: &str, params: Value) -> Result<Value, PluginError>;
}

/// Typed shortcuts over [`HostApi::call`].
pub trait HostApiExt: HostApi {
    fn call_as<T: DeserializeOwned>(&self, method: &str, params: impl Serialize) -> Result<T, PluginError> {
        let params =
            serde_json::to_value(params).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))?;
        let value = self.call(method, params)?;
        serde_json::from_value(value).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))
    }

    fn overview(&self) -> Result<Overview, PluginError> {
        self.call_as(method::OVERVIEW, Value::Null)
    }

    /// Runs a command; `id` makes retries safe (see the protocol's `execute`).
    fn execute(&self, id: &str, command: Command) -> Result<CommandResult, PluginError> {
        self.call_as(method::EXECUTE, crate::protocol::ExecuteParams { id: id.into(), command })
    }

    fn notify(&self, notice: NotifyParams) -> Result<(), PluginError> {
        self.call(method::NOTIFY, serde_json::to_value(notice).unwrap_or_default()).map(|_| ())
    }

    fn log(&self, level: LogLevel, message: &str) {
        let params = LogParams { level, message: message.into() };
        let _ = self.call(method::LOG, serde_json::to_value(params).unwrap_or_default());
    }
}

impl<T: HostApi + ?Sized> HostApiExt for T {}

/// Work that may take a while, done off the plugin's thread: it takes what it needs along and cannot use the
/// plugin itself. Its result is the call's answer.
pub type Job = Box<dyn FnOnce() -> Result<Value, PluginError> + Send>;

/// A plugin compiled into Duolo: the host → plugin half of the protocol. Every method but
/// [`NativePlugin::activate`] has a default, so a plugin implements only what its manifest declares.
pub trait NativePlugin: Send + 'static {
    /// `initialize`: the plugin keeps `host` for later calls and says which events it wants.
    fn activate(&mut self, host: Arc<dyn HostApi>) -> Result<InitializeResult, PluginError>;

    /// `event`: a batch of the events it asked for.
    fn event(&mut self, _batch: EventParams) {}

    /// `command/run` as a [`Job`], for a command that takes a while; `None` (the default) answers it with
    /// [`NativePlugin::command`] on the plugin's thread.
    fn command_job(&mut self, _params: &CommandRunParams) -> Option<Job> {
        None
    }

    /// `command/run`.
    fn command(&mut self, params: CommandRunParams) -> Result<Value, PluginError> {
        Err(PluginError::new(ErrorCode::UnknownMethod, format!("no command {}", params.command)))
    }

    /// `hook/run`.
    fn hook(&mut self, params: HookRunParams) -> Result<HookDecision, PluginError> {
        Ok(HookDecision::Continue { payload: params.payload })
    }

    /// `schedule/fire`.
    fn schedule(&mut self, _params: ScheduleFireParams) -> Result<(), PluginError> {
        Ok(())
    }

    /// `tool/call` as a [`Job`], like [`NativePlugin::command_job`].
    fn tool_job(&mut self, _params: &ToolCallParams) -> Option<Job> {
        None
    }

    /// `tool/call`: an agent uses one of its `agent_tools`. The error's message reaches the agent as it is, so
    /// write it for the user (the plugin knows the locale from `initialize` and `locale/changed`).
    fn tool(&mut self, params: ToolCallParams) -> Result<Value, PluginError> {
        Err(PluginError::new(ErrorCode::UnknownMethod, format!("no tool {}", params.tool)))
    }

    /// `locale/changed`.
    fn locale_changed(&mut self, _locale: &str) {}

    /// `shutdown`: the last call; release what it holds.
    fn deactivate(&mut self) {}
}

/// Makes a fresh instance: the host starts a new one after a crash, so no state survives a panic.
pub type NativeFactory = Arc<dyn Fn() -> Box<dyn NativePlugin> + Send + Sync>;

/// A built-in plugin's code, as handed to the host: its manifest (when it is not one of the plugins in the
/// repository's `plugins/`, as in tests) and how to make it.
#[derive(Clone)]
pub struct NativeEntry {
    pub id: String,
    pub manifest: Option<&'static str>,
    pub make: NativeFactory,
    /// Runs in a process of its own: for a plugin calling libraries that aren't Rust, whose crash no `catch_unwind`
    /// holds and which would end Duolo.
    pub own_process: bool,
}

impl std::fmt::Debug for NativeEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeEntry").field("id", &self.id).finish_non_exhaustive()
    }
}

/// How [`dispatch`] answered a message.
pub enum Dispatched {
    /// The reply to a request, or `None` for a notification.
    Now(Option<Value>),
    /// A request answered by a job: run it, then send [`reply`]`(id, result)`.
    Later { id: Value, job: Job },
}

impl std::fmt::Debug for Dispatched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Now(reply) => f.debug_tuple("Now").field(reply).finish(),
            Self::Later { id, .. } => f.debug_struct("Later").field("id", id).finish_non_exhaustive(),
        }
    }
}

thread_local! {
    static ASKED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Since when Duolo has been waiting for the call the plugin is answering, on the plugin's thread: calls may have waited
/// behind another one. Duolo gives up on a call after a while, and what a plugin still does then nobody hears of.
pub fn asked() -> Instant {
    ASKED.get().unwrap_or_else(Instant::now)
}

/// For whoever calls [`dispatch`]: when the message it is about to hand over arrived.
pub fn set_asked(at: Instant) {
    ASKED.set(Some(at));
}

/// Answers one host → plugin message (a JSON-RPC line) with `plugin`. Used by the host's native runner; kept
/// here so the mapping from protocol to trait sits next to the trait.
pub fn dispatch(plugin: &mut dyn NativePlugin, host: &Arc<dyn HostApi>, line: &str) -> Dispatched {
    let Ok(message) = serde_json::from_str::<Value>(line) else { return Dispatched::Now(None) };
    let id = message.get("id").cloned();
    let name = message.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    if let Some(id) = id.clone() {
        let job = match name.as_str() {
            method::COMMAND_RUN => parse(params.clone()).ok().and_then(|p| plugin.command_job(&p)),
            method::TOOL_CALL => parse(params.clone()).ok().and_then(|p| plugin.tool_job(&p)),
            _ => None,
        };
        if let Some(job) = job {
            return Dispatched::Later { id, job };
        }
    }
    let result: Result<Value, PluginError> = match name.as_str() {
        method::INITIALIZE => plugin.activate(host.clone()).and_then(to_value),
        method::EVENT => {
            if let Ok(batch) = serde_json::from_value(params) {
                plugin.event(batch);
            }
            Ok(Value::Null)
        }
        method::COMMAND_RUN => parse(params).and_then(|p| plugin.command(p)),
        method::HOOK_RUN => parse(params).and_then(|p| plugin.hook(p)).and_then(to_value),
        method::SCHEDULE_FIRE => parse(params).and_then(|p| plugin.schedule(p)).map(|()| Value::Null),
        method::TOOL_CALL => parse(params).and_then(|p| plugin.tool(p)),
        method::LOCALE_CHANGED => {
            if let Some(locale) = params.get("locale").and_then(Value::as_str) {
                plugin.locale_changed(locale);
            }
            Ok(Value::Null)
        }
        method::SHUTDOWN => {
            plugin.deactivate();
            Ok(Value::Null)
        }
        method::INITIALIZED => Ok(Value::Null),
        other => Err(PluginError::new(ErrorCode::UnknownMethod, format!("unknown method {other}"))),
    };
    Dispatched::Now(id.map(|id| reply(id, result)))
}

/// The reply to request `id`. A result Duolo would not read for its size is an error instead: the caller would wait for
/// an answer that never comes, and take the plugin for hung.
pub fn reply(id: Value, result: Result<Value, PluginError>) -> Value {
    // Room for what goes around the result.
    let fits = |value: &Value| value.to_string().len() <= MAX_MESSAGE_BYTES - 1024;
    match result {
        Ok(value) if !fits(&value) => {
            reply(id, Err(PluginError::new(ErrorCode::TooLarge, "the result is too large to hand over")))
        }
        Ok(value) => serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": value }),
        Err(err) => {
            // JSON-RPC's own codes where there is one, as the host writes them for programs.
            let rpc = match err.code {
                ErrorCode::UnknownMethod => -32601,
                ErrorCode::InvalidParams => -32602,
                _ => -32000,
            };
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": rpc, "message": err.message, "data": { "code": err.code } },
            })
        }
    }
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, PluginError> {
    serde_json::from_value(params).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))
}

fn to_value(value: impl Serialize) -> Result<Value, PluginError> {
    serde_json::to_value(value).map_err(|e| PluginError::new(ErrorCode::InvalidParams, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_too_large_to_send_is_an_error() {
        let fits = reply(1.into(), Ok("x".repeat(MAX_MESSAGE_BYTES - 2048).into()));
        assert!(fits.get("result").is_some());
        let large = reply(2.into(), Ok("\"".repeat(MAX_MESSAGE_BYTES / 2).into()));
        assert_eq!((&large["id"], &large["error"]["data"]["code"]), (&2.into(), &"tooLarge".into()));
        assert!(large.to_string().len() < 1024);
    }
}
