//! JSON-RPC 2.0 over a plugin's stdin and stdout, one message per line (docs/plugin-p0.md, "Protocol").
//!
//! [`parse`] reads one line from the plugin; [`Connection`] sends requests and notifications to it and hands
//! each reply to whoever is waiting. Lines that are not JSON (a stray `console.log`, a test harness banner)
//! are not errors: the caller logs them and moves on.

use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use duolo_plugin_api::protocol::{ErrorCode, MAX_MESSAGE_BYTES};
use serde_json::{json, Map, Value};

/// A message from the plugin.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Request { id: Value, method: String, params: Value },
    Notification { method: String, params: Value },
    Reply { id: u64, result: Result<Value, RpcError> },
}

/// An error answer: JSON-RPC's code and message, plus Duolo's code in `data.code`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data_code: Option<String>,
}

/// Why a line could not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// Longer than [`MAX_MESSAGE_BYTES`].
    TooLarge,
    /// Not a JSON-RPC message (or not JSON at all).
    NotMessage,
    /// Carries a `plugin` field naming another plugin.
    WrongPlugin,
}

/// Reads one line from `plugin`. In the shared runner every message carries `plugin`; a plugin with its own
/// process may leave it out, but may not name someone else.
pub fn parse(line: &str, plugin: &str) -> Result<Incoming, ParseError> {
    if line.len() > MAX_MESSAGE_BYTES {
        return Err(ParseError::TooLarge);
    }
    parse_any_size(line, plugin)
}

/// [`parse`] for a line from Duolo itself, whose size needs no limit: dropping an answer would leave the one waiting
/// for it to run out of time.
pub fn parse_any_size(line: &str, plugin: &str) -> Result<Incoming, ParseError> {
    let Ok(Value::Object(mut message)) = serde_json::from_str::<Value>(line) else {
        return Err(ParseError::NotMessage);
    };
    if let Some(named) = message.get("plugin") {
        if named.as_str() != Some(plugin) {
            return Err(ParseError::WrongPlugin);
        }
    }
    let params = message.remove("params").unwrap_or(Value::Null);
    if let Some(method) = message.get("method").and_then(Value::as_str).map(str::to_string) {
        return Ok(match message.remove("id") {
            Some(id) if !id.is_null() => Incoming::Request { id, method, params },
            _ => Incoming::Notification { method, params },
        });
    }
    let id = message.get("id").and_then(Value::as_u64).ok_or(ParseError::NotMessage)?;
    if let Some(error) = message.get("error") {
        let error = RpcError {
            code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
            message: error.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
            data_code: error.pointer("/data/code").and_then(Value::as_str).map(str::to_string),
        };
        return Ok(Incoming::Reply { id, result: Err(error) });
    }
    match message.remove("result") {
        Some(result) => Ok(Incoming::Reply { id, result: Ok(result) }),
        None => Err(ParseError::NotMessage),
    }
}

/// The JSON-RPC error code for one of Duolo's.
pub fn rpc_code(code: ErrorCode) -> i64 {
    match code {
        ErrorCode::UnknownMethod => -32601,
        ErrorCode::InvalidParams => -32602,
        _ => -32000,
    }
}

/// `data.code` for one of Duolo's codes, as it is written on the wire (`capabilityDenied`).
pub fn code_name(code: ErrorCode) -> String {
    serde_json::to_value(code).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// How a call to the plugin ended badly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// The process is gone or being stopped.
    Closed,
    TimedOut,
    Rejected(RpcError),
}

type Reply = Result<Value, RpcError>;

/// A line on its way to a plugin's stdin, and the backlog of the connection that sent it.
#[derive(Debug)]
pub struct Outgoing {
    pub text: String,
    pub backlog: Arc<Backlog>,
}

/// Lines a connection queued that the writer thread has not written yet. A plugin that stops reading its
/// stdin shows up here: the host holds back further events and, when nothing moves for a while, treats the
/// plugin as hung (docs/plugin-p0.md, "Plugin host").
#[derive(Debug, Default)]
pub struct Backlog {
    queued: AtomicUsize,
    /// Since when lines have been waiting without the writer making progress.
    stuck_since: Mutex<Option<Instant>>,
}

impl Backlog {
    fn queued(&self) {
        if self.queued.fetch_add(1, Ordering::SeqCst) == 0 {
            *lock(&self.stuck_since) = Some(Instant::now());
        }
    }

    pub(crate) fn written(&self) {
        let left = self.queued.fetch_sub(1, Ordering::SeqCst).saturating_sub(1);
        *lock(&self.stuck_since) = (left > 0).then(Instant::now);
    }

    /// Lines not written yet.
    pub fn len(&self) -> usize {
        self.queued.load(Ordering::SeqCst)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How long lines have been waiting without any being written; zero when nothing waits.
    pub fn stuck_for(&self) -> Duration {
        lock(&self.stuck_since).map(|at| at.elapsed()).unwrap_or_default()
    }
}

/// The writer thread of a plugin (or of the shared runner): writes each line to `stdin` and counts it off its
/// connection's backlog. Ends when every sender is gone or the pipe breaks.
pub(crate) fn write_lines(rx: Receiver<Outgoing>, mut stdin: impl Write) {
    for line in rx {
        let ok = stdin
            .write_all(line.text.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .is_ok();
        line.backlog.written();
        if !ok {
            break;
        }
    }
}

/// Sends to one plugin process. Lines go through a channel to a writer thread, so a plugin that does not
/// read its stdin never blocks the caller; [`Backlog`] tells how far behind it is.
#[derive(Debug)]
pub struct Connection {
    out: Mutex<Option<Sender<Outgoing>>>,
    pub(crate) backlog: Arc<Backlog>,
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, Sender<Reply>>>,
    /// Written on every outgoing message when talking to the shared runner (step 5).
    plugin: Option<String>,
    /// The worker's token in the shared runner: random, so plugin code that writes to the runner's stdout
    /// directly cannot guess another plugin's and speak for it.
    pub(crate) worker: Option<String>,
}

impl Connection {
    pub fn new(out: Sender<Outgoing>, plugin: Option<String>) -> Self {
        Self {
            out: Mutex::new(Some(out)),
            backlog: Arc::default(),
            next: AtomicU64::new(1),
            waiting: Mutex::default(),
            plugin,
            worker: None,
        }
    }

    fn send(&self, mut message: Map<String, Value>) -> bool {
        message.insert("jsonrpc".into(), json!("2.0"));
        if let Some(plugin) = &self.plugin {
            message.insert("plugin".into(), json!(plugin));
        }
        if let Some(worker) = &self.worker {
            message.insert("worker".into(), json!(worker));
        }
        self.send_line(Value::Object(message).to_string())
    }

    /// Queues a message that is already written out.
    pub(crate) fn send_line(&self, text: String) -> bool {
        let out = lock(&self.out);
        let Some(out) = out.as_ref() else { return false };
        self.backlog.queued();
        let sent = out.send(Outgoing { text, backlog: self.backlog.clone() }).is_ok();
        if !sent {
            self.backlog.written();
        }
        sent
    }

    /// Sends a request and waits for its answer.
    pub fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, CallError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.waiting).insert(id, tx);
        let mut message = Map::new();
        message.insert("id".into(), json!(id));
        message.insert("method".into(), json!(method));
        message.insert("params".into(), params);
        if !self.send(message) {
            lock(&self.waiting).remove(&id);
            return Err(CallError::Closed);
        }
        let reply = rx.recv_timeout(timeout);
        lock(&self.waiting).remove(&id);
        match reply {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(CallError::Rejected(error)),
            Err(RecvTimeoutError::Timeout) => Err(CallError::TimedOut),
            Err(RecvTimeoutError::Disconnected) => Err(CallError::Closed),
        }
    }

    pub fn notify(&self, method: &str, params: Value) -> bool {
        let mut message = Map::new();
        message.insert("method".into(), json!(method));
        if !params.is_null() {
            message.insert("params".into(), params);
        }
        self.send(message)
    }

    pub fn respond(&self, id: Value, result: Value) {
        let mut message = Map::new();
        message.insert("id".into(), id);
        message.insert("result".into(), result);
        self.send(message);
    }

    pub fn respond_error(&self, id: Value, code: ErrorCode, message: &str) {
        let mut out = Map::new();
        out.insert("id".into(), id);
        out.insert(
            "error".into(),
            json!({ "code": rpc_code(code), "message": message, "data": { "code": code_name(code) } }),
        );
        self.send(out);
    }

    /// Calls waiting for an answer.
    pub fn waiting(&self) -> usize {
        lock(&self.waiting).len()
    }

    /// Hands an answer to whoever waits for it; answers nobody waits for (timed out) are dropped.
    pub fn deliver(&self, id: u64, result: Reply) {
        if let Some(tx) = lock(&self.waiting).remove(&id) {
            let _ = tx.send(result);
        }
    }

    /// Stops sending: the writer thread ends and closes the plugin's stdin. Everyone waiting gets `Closed`.
    pub fn close(&self) {
        lock(&self.out).take();
        lock(&self.waiting).clear();
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn reads_requests_notifications_and_replies() {
        let request = parse(r#"{"jsonrpc":"2.0","id":7,"method":"overview"}"#, "a.b").unwrap();
        assert_eq!(request, Incoming::Request { id: json!(7), method: "overview".into(), params: Value::Null });
        let note = parse(r#"{"jsonrpc":"2.0","method":"log","params":{"level":"info","message":"x"}}"#, "a.b").unwrap();
        assert!(matches!(note, Incoming::Notification { method, .. } if method == "log"));
        let reply = parse(r#"{"jsonrpc":"2.0","id":3,"result":{"ok":1}}"#, "a.b").unwrap();
        assert_eq!(reply, Incoming::Reply { id: 3, result: Ok(json!({"ok": 1})) });
        let error = parse(r#"{"id":4,"error":{"code":-32000,"message":"no","data":{"code":"busy"}}}"#, "a.b").unwrap();
        let Incoming::Reply { result: Err(e), .. } = error else { panic!() };
        assert_eq!((e.code, e.data_code.as_deref()), (-32000, Some("busy")));
    }

    #[test]
    fn rejects_bad_lines() {
        assert_eq!(parse("running 1 test", "a.b"), Err(ParseError::NotMessage));
        assert_eq!(parse("[1,2]", "a.b"), Err(ParseError::NotMessage));
        assert_eq!(parse(r#"{"id":"x","result":1}"#, "a.b"), Err(ParseError::NotMessage));
        let huge = format!(r#"{{"method":"log","params":"{}"}}"#, "x".repeat(MAX_MESSAGE_BYTES));
        assert_eq!(parse(&huge, "a.b"), Err(ParseError::TooLarge));
        assert_eq!(parse(r#"{"plugin":"c.d","method":"log"}"#, "a.b"), Err(ParseError::WrongPlugin));
        assert!(parse(r#"{"plugin":"a.b","method":"log"}"#, "a.b").is_ok());
    }

    #[test]
    fn calls_wait_for_their_reply() {
        let (tx, rx) = mpsc::channel();
        let conn = std::sync::Arc::new(Connection::new(tx, Some("a.b".into())));
        let peer = conn.clone();
        let answer = thread::spawn(move || {
            let line: Value = serde_json::from_str(&rx.recv().unwrap().text).unwrap();
            assert_eq!(line["plugin"], "a.b", "the runner field is written when set");
            assert_eq!(line["method"], "command/run");
            peer.deliver(line["id"].as_u64().unwrap(), Ok(json!("pong")));
            rx
        });
        assert_eq!(conn.call("command/run", json!({}), Duration::from_secs(5)), Ok(json!("pong")));
        let rx = answer.join().unwrap();
        // Nobody answers this one.
        assert_eq!(conn.call("command/run", json!({}), Duration::from_millis(50)), Err(CallError::TimedOut));
        drop(rx);
        assert_eq!(conn.call("command/run", json!({}), Duration::from_secs(1)), Err(CallError::Closed));
    }

    #[test]
    fn errors_carry_duolo_codes() {
        let (tx, rx) = mpsc::channel();
        let conn = Connection::new(tx, None);
        conn.respond_error(json!(9), ErrorCode::CapabilityDenied, "needs task:read");
        let line: Value = serde_json::from_str(&rx.recv().unwrap().text).unwrap();
        assert_eq!(line["error"]["data"]["code"], "capabilityDenied");
        assert_eq!(line["error"]["code"], -32000);
        assert!(line.get("plugin").is_none());
        conn.close();
        assert!(!conn.notify("event", json!({})));
    }

    #[test]
    fn the_backlog_counts_lines_until_they_are_written() {
        let (tx, rx) = mpsc::channel();
        let conn = Connection::new(tx, None);
        assert!(conn.backlog.is_empty());
        assert_eq!(conn.backlog.stuck_for(), Duration::ZERO);
        conn.notify("event", json!({}));
        conn.notify("event", json!({}));
        assert_eq!(conn.backlog.len(), 2);
        thread::sleep(Duration::from_millis(20));
        assert!(conn.backlog.stuck_for() >= Duration::from_millis(20), "nothing was written yet");
        drop(conn);
        let mut written = Vec::new();
        let first = rx.recv().unwrap();
        let backlog = first.backlog.clone();
        let (tx2, rx2) = mpsc::channel();
        tx2.send(first).unwrap();
        tx2.send(rx.recv().unwrap()).unwrap();
        drop(tx2);
        write_lines(rx2, &mut written);
        assert!(backlog.is_empty());
        assert_eq!(backlog.stuck_for(), Duration::ZERO);
        assert_eq!(String::from_utf8(written).unwrap().lines().count(), 2);
    }
}
