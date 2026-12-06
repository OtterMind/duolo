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

/// The build this program is: the release version when the release workflow sets `DUOLO_VERSION` (the tag, such as
/// `v1.2.3`).
pub fn build() -> &'static str {
    let version = option_env!("DUOLO_VERSION").filter(|v| !v.is_empty()).unwrap_or(env!("CARGO_PKG_VERSION"));
    version.strip_prefix('v').unwrap_or(version)
}

/// The host's answer to `hello`, the first request on a connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub build: String,
    pub os: String,
    pub arch: String,
}

impl Hello {
    pub fn current() -> Self {
        Self {
            protocol: PROTOCOL,
            build: build().to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
        }
    }

    /// Whether the desktop can work with a host that said this: the same protocol and the same build.
    pub fn compatible(&self) -> bool {
        self.protocol == PROTOCOL && self.build == build()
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
const SERVER_ERROR: i64 = -32000;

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
