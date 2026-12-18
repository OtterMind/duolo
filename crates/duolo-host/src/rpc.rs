//! The messages between the desktop app and a remote host (`duolo serve --stdio`): JSON-RPC 2.0, one message per
//! line, as MCP's stdio transport. Requests carry the UI's command names and arguments (see `commands::dispatch`);
//! the host also sends notifications of its own: `snapshot`, `task-events` and `terminal` output.

use std::io::{self, Write};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::Error;

/// Bumped when a message changes in a way an older side can't read. Both sides also have to be the same build.
pub const PROTOCOL: u32 = 1;

/// The build this program is (`duolo_core::build`).
pub fn build() -> &'static str {
    duolo_core::build()
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// The host's answer to `hello`, the first request on a connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub build: String,
    pub os: String,
    pub arch: String,
    /// True when the host is a persistent server daemon whose agents keep running after a client disconnects.
    #[serde(default, skip_serializing_if = "is_false")]
    pub persistent: bool,
    /// Authenticated user id on a multi-user server, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Default workspace folder on the server for this user, if configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

impl Hello {
    pub fn current() -> Self {
        Self {
            protocol: PROTOCOL,
            build: build().to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            persistent: false,
            user: None,
            workspace: None,
        }
    }

    /// Whether a desktop managing a tightly coupled host (such as WSL) can work with it: same protocol and build.
    pub fn compatible(&self) -> bool {
        self.protocol == PROTOCOL && self.build == build()
    }

    /// Whether a client connecting to a standalone persistent server can work with it: same protocol version.
    pub fn protocol_compatible(&self) -> bool {
        self.protocol == PROTOCOL
    }
}

/// One line read from the other side: a request (`id` and `method`), a response (`id` and `result` or `error`)
/// or a notification (`method` only).
#[derive(Debug, Deserialize)]
pub struct Incoming {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<RpcError>,
}

/// JSON-RPC's error object; `data` holds Duolo's own error, which the UI words.
#[derive(Debug, Deserialize)]
pub struct RpcError {
    pub message: String,
    #[serde(default)]
    pub data: Option<Error>,
}

impl From<RpcError> for Error {
    fn from(err: RpcError) -> Self {
        err.data.unwrap_or_else(|| Error::internal(err.message))
    }
}

/// JSON-RPC's code for an error the server defines; Duolo's code is in `data`.
pub(crate) const SERVER_ERROR: i64 = -32000;

/// Writes messages, one per line; shared by every thread that answers or notifies.
pub struct Out(Mutex<Box<dyn Write + Send>>);

impl std::fmt::Debug for Out {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Out")
    }
}

impl Out {
    pub fn new(writer: impl Write + Send + 'static) -> Self {
        Self(Mutex::new(Box::new(writer)))
    }

    fn send(&self, message: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let mut writer = self.0.lock().unwrap_or_else(|p| p.into_inner());
        writer.write_all(&line)?;
        writer.flush()
    }

    pub fn request(&self, id: u64, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    pub fn respond(&self, id: u64, result: Result<Value, Error>) -> io::Result<()> {
        match result {
            Ok(result) => self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result })),
            Err(error) => {
                let error = json!({ "code": SERVER_ERROR, "message": error.to_string(), "data": error });
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "error": error }))
            }
        }
    }

    pub fn notify(&self, method: &str, params: Value) -> io::Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }
}
