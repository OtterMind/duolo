//! The messages between the desktop app and a remote host (`duolo serve`): JSON-RPC 2.0, one message per
//! line, as MCP's stdio transport. Requests carry the UI's command names and arguments (see `commands::dispatch`);
//! the host also sends notifications of its own: `snapshot`, `task-events` and `terminal` output.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::Error;

/// Bumped when a message changes in a way an older side can't read. Both sides also have to be the same build.
pub const PROTOCOL: u32 = 1;

/// The build this program is (`duolo_core::build`).
pub fn build() -> &'static str {
    // Another build's, in tests of replacing one.
    #[cfg(debug_assertions)]
    {
        static STAND_IN: OnceLock<Option<String>> = OnceLock::new();
        if let Some(build) = STAND_IN.get_or_init(|| std::env::var("DUOLO_TEST_BUILD").ok()) {
            return build;
        }
    }
    duolo_core::build()
}

/// Different for every run of the program.
fn instance() -> &'static str {
    static INSTANCE: OnceLock<String> = OnceLock::new();
    INSTANCE.get_or_init(|| {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        format!("{}-{}", std::process::id(), since.as_nanos())
    })
}

/// The host's answer to `hello`, the first request on a connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    pub build: String,
    pub os: String,
    pub arch: String,
    /// This run of the host: a request asked again after reconnecting is only known to the run it was sent to.
    #[serde(default)]
    pub instance: String,
}

impl Hello {
    pub fn current() -> Self {
        Self {
            protocol: PROTOCOL,
            build: build().to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            instance: instance().to_string(),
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
    /// Names a request across connections, so asking again after a lost one doesn't run it twice.
    #[serde(default)]
    pub key: Option<String>,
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

/// A terminal's output still to be written past this many bytes is dropped: the other side reads slower than the agent
/// prints. The terminal then starts over from what it shows ([`Out::wait_behind`]).
const TERMINAL_BACKLOG: usize = 4 << 20;

/// Which terminal a line belongs to: the task and the agent.
pub type TerminalKey = (u64, u32);

/// What a queued line is, for what may happen to it while it waits.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    /// Kept, in order.
    Plain,
    /// Only the latest of a method counts (`snapshot`): a newer one takes the place of one still waiting.
    Latest(String),
    Terminal(TerminalKey),
    /// Not sent any more once nobody waits for its answer ([`Out::forget_request`]).
    Request(u64),
}

#[derive(Default)]
struct Queue {
    lines: VecDeque<(Kind, Vec<u8>, u64)>,
    /// Lines taken so far: each one's number.
    taken: u64,
    /// Bytes waiting per terminal.
    terminals: HashMap<TerminalKey, usize>,
    /// Terminals whose output was dropped: nothing more of them is queued until they start over, once the line that
    /// was the last then is written.
    behind: HashMap<TerminalKey, u64>,
    /// The line being written.
    writing: Option<u64>,
    /// Nothing more is taken; what is queued is still written.
    ended: bool,
    /// The other side is gone.
    broken: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn wait<'a>(&self, queue: MutexGuard<'a, Queue>) -> MutexGuard<'a, Queue> {
        self.changed.wait(queue).unwrap_or_else(|p| p.into_inner())
    }
}

/// Writes messages, one per line, from a queue with a thread of its own: whoever sends never waits for the other
/// side. An agent's output is sent while its terminal is locked, so a stalled connection would otherwise stop the
/// agent and, with it, everything that wants the engine.
pub struct Out(Arc<Shared>);

impl std::fmt::Debug for Out {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Out")
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        self.end();
    }
}

impl Out {
    /// The writer is closed once this is dropped and what was queued is written.
    pub fn new(writer: impl Write + Send + 'static) -> Self {
        Self::telling(writer, || {})
    }

    /// The same, and `broken` is called when the other side can't be written to any more.
    pub fn telling(writer: impl Write + Send + 'static, broken: impl FnOnce() + Send + 'static) -> Self {
        let shared = Arc::new(Shared { queue: Mutex::default(), changed: Condvar::new() });
        let mine = shared.clone();
        thread::spawn(move || {
            write_queued(&mine, writer);
            if mine.lock().broken {
                broken();
            }
        });
        Self(shared)
    }

    fn push(&self, kind: Kind, message: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let mut queue = self.0.lock();
        if queue.ended || queue.broken {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        match &kind {
            Kind::Plain | Kind::Request(_) => {}
            Kind::Latest(_) => {
                // The newer one goes to the end: what was queued between them happened before it.
                queue.lines.retain(|(queued, ..)| *queued != kind);
            }
            Kind::Terminal(key) => {
                if queue.behind.contains_key(key) {
                    return Ok(());
                }
                let waiting = queue.terminals.entry(*key).or_default();
                if *waiting > 0 && *waiting + line.len() > TERMINAL_BACKLOG {
                    queue.drop_terminal(*key);
                    let last = queue.taken;
                    queue.behind.insert(*key, last);
                    self.0.changed.notify_all();
                    return Ok(());
                }
                *waiting += line.len();
            }
        }
        queue.taken += 1;
        let number = queue.taken;
        queue.lines.push_back((kind, line, number));
        self.0.changed.notify_all();
        Ok(())
    }

    pub fn request(&self, id: u64, method: &str, params: Value) -> io::Result<()> {
        self.push(Kind::Request(id), &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    /// Nobody waits for the answer any more: a request still waiting for its turn isn't sent.
    pub fn forget_request(&self, id: u64) {
        self.0.lock().lines.retain(|(kind, ..)| *kind != Kind::Request(id));
        self.0.changed.notify_all();
    }

    /// A request the host runs once however often it is asked: `key` names it across connections.
    pub fn request_once(&self, id: u64, key: &str, method: &str, params: Value) -> io::Result<()> {
        let message = json!({ "jsonrpc": "2.0", "id": id, "key": key, "method": method, "params": params });
        self.push(Kind::Request(id), &message)
    }

    pub fn respond(&self, id: u64, result: Result<Value, Error>) -> io::Result<()> {
        self.respond_with(id, answer(result))
    }

    /// Answers with what [`answer`] made of a result.
    pub fn respond_with(&self, id: u64, mut answer: Value) -> io::Result<()> {
        answer["jsonrpc"] = "2.0".into();
        answer["id"] = id.into();
        self.push(Kind::Plain, &answer)
    }

    pub fn notify(&self, method: &str, params: Value) -> io::Result<()> {
        self.push(Kind::Plain, &json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    /// A notification that says how things are now: one of the same method still waiting is replaced.
    pub fn notify_latest(&self, method: &str, params: Value) -> io::Result<()> {
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.push(Kind::Latest(method.to_string()), &message)
    }

    /// Output of a terminal, dropped when too much of it waits already.
    pub fn terminal(&self, key: TerminalKey, bytes: &[u8]) -> io::Result<()> {
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let params = json!({ "task": key.0, "agent": key.1, "data": data });
        self.push(Kind::Terminal(key), &json!({ "jsonrpc": "2.0", "method": "terminal", "params": params }))
    }

    /// The terminal starts over (it is attached again): what of it still waits is no longer wanted.
    pub fn restart_terminal(&self, key: TerminalKey) {
        let mut queue = self.0.lock();
        queue.drop_terminal(key);
        queue.behind.remove(&key);
    }

    /// Waits until a terminal whose output was dropped can start over, everything queued before that having been
    /// written; `None` once this is ended. What is queued later doesn't count: a download may keep the queue full for
    /// as long as it takes.
    pub fn wait_behind(&self) -> Option<TerminalKey> {
        let mut queue = self.0.lock();
        loop {
            if queue.ended || queue.broken {
                return None;
            }
            let oldest = queue.writing.or(queue.lines.front().map(|(_, _, number)| *number));
            let ready = |last: u64| oldest.is_none_or(|oldest| oldest > last);
            if let Some((key, _)) = queue.behind.iter().find(|(_, last)| ready(**last)) {
                return Some(*key);
            }
            queue = self.0.wait(queue);
        }
    }

    /// Takes nothing more; what is queued is still written, then the writer is closed.
    pub fn end(&self) {
        self.0.lock().ended = true;
        self.0.changed.notify_all();
    }

    /// Waits until everything queued is written, at most `timeout`.
    pub fn flush(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let mut queue = self.0.lock();
        while !queue.broken && (queue.writing.is_some() || !queue.lines.is_empty()) {
            let Some(left) = deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) else { return };
            queue = self.0.changed.wait_timeout(queue, left).unwrap_or_else(|p| p.into_inner()).0;
        }
    }
}

impl Queue {
    fn drop_terminal(&mut self, key: TerminalKey) {
        self.lines.retain(|(kind, ..)| *kind != Kind::Terminal(key));
        self.terminals.remove(&key);
    }
}

/// What a request is answered with, but for its id.
pub fn answer(result: Result<Value, Error>) -> Value {
    match result {
        Ok(result) => json!({ "result": result }),
        Err(error) => json!({ "error": { "code": SERVER_ERROR, "message": error.to_string(), "data": error } }),
    }
}

fn write_queued(shared: &Shared, mut writer: impl Write) {
    loop {
        let line = {
            let mut queue = shared.lock();
            queue.writing = None;
            shared.changed.notify_all();
            loop {
                if let Some((kind, line, number)) = queue.lines.pop_front() {
                    if let Kind::Terminal(key) = kind {
                        if let Some(waiting) = queue.terminals.get_mut(&key) {
                            *waiting = waiting.saturating_sub(line.len());
                        }
                    }
                    queue.writing = Some(number);
                    break line;
                }
                if queue.ended {
                    return;
                }
                queue = shared.wait(queue);
            }
        };
        if writer.write_all(&line).and_then(|()| writer.flush()).is_err() {
            let mut queue = shared.lock();
            *queue = Queue { broken: true, ..Queue::default() };
            shared.changed.notify_all();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// A writer that takes a line only when let.
    struct Gate {
        pass: mpsc::Receiver<()>,
        wrote: mpsc::Sender<Value>,
    }

    impl Write for Gate {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.pass.recv().map_err(|_| io::ErrorKind::BrokenPipe)?;
            let _ = self.wrote.send(serde_json::from_slice(bytes).unwrap());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn gated() -> (Out, mpsc::Sender<()>, mpsc::Receiver<Value>) {
        let (go, pass) = mpsc::channel();
        let (wrote, written) = mpsc::channel();
        (Out::new(Gate { pass, wrote }), go, written)
    }

    fn next(written: &mpsc::Receiver<Value>) -> Value {
        written.recv_timeout(Duration::from_secs(5)).expect("nothing written")
    }

    /// Sending never waits for the other side, only the newest snapshot is kept, and answers all arrive in order.
    #[test]
    fn a_stalled_reader_holds_nobody_up() {
        let (out, go, written) = gated();
        out.notify("first", Value::Null).unwrap();
        for n in 0..100 {
            out.notify_latest("snapshot", json!(n)).unwrap();
            out.respond(n, Ok(json!(n))).unwrap();
        }
        for _ in 0..102 {
            go.send(()).unwrap();
        }
        assert_eq!(next(&written)["method"], "first");
        let rest: Vec<Value> = (0..101).map(|_| next(&written)).collect();
        let snapshots: Vec<&Value> = rest.iter().filter(|m| m["method"] == "snapshot").map(|m| &m["params"]).collect();
        assert_eq!(snapshots, [&json!(99)]);
        let answers: Vec<u64> = rest.iter().filter_map(|m| m["id"].as_u64()).collect();
        assert_eq!(answers, (0..100).collect::<Vec<_>>());
    }

    /// A terminal that prints faster than it is read loses what waits, is told of once what was queued is written, and goes on
    /// after it started over. Other terminals keep theirs.
    #[test]
    fn a_terminal_that_falls_behind_starts_over() {
        let (out, go, written) = gated();
        let out = Arc::new(out);
        out.notify("first", Value::Null).unwrap();
        out.terminal((2, 1), b"other").unwrap();
        let chunk = vec![b'x'; 1 << 20];
        for _ in 0..8 {
            out.terminal((1, 1), &chunk).unwrap();
        }
        let waiting = out.clone();
        let behind = thread::spawn(move || waiting.wait_behind());
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(next(&written)["method"], "first");
        assert_eq!(next(&written)["params"]["task"], 2);
        assert_eq!(behind.join().unwrap(), Some((1, 1)));
        out.restart_terminal((1, 1));
        out.terminal((1, 1), b"now").unwrap();
        go.send(()).unwrap();
        assert_eq!(next(&written)["params"]["data"], "bm93");
    }

    /// Other traffic that never lets the queue run empty doesn't keep a terminal from starting over: it waits for what
    /// was queued before it, not for what came after.
    #[test]
    fn a_terminal_starts_over_while_other_traffic_goes_on() {
        let (out, go, written) = gated();
        let out = Arc::new(out);
        out.notify("tunnel_data", json!(0)).unwrap();
        let chunk = vec![b'x'; 1 << 20];
        for _ in 0..8 {
            out.terminal((1, 1), &chunk).unwrap();
        }
        let (told, behind) = mpsc::channel();
        let waiting = out.clone();
        thread::spawn(move || told.send(waiting.wait_behind()));
        // Always two more waiting than were let through.
        out.notify("tunnel_data", json!(1)).unwrap();
        out.notify("tunnel_data", json!(2)).unwrap();
        for n in 3..20 {
            out.notify("tunnel_data", json!(n)).unwrap();
            go.send(()).unwrap();
            next(&written);
        }
        assert_eq!(behind.recv_timeout(Duration::from_secs(2)), Ok(Some((1, 1))));
    }

    #[test]
    fn a_broken_connection_is_told_to_senders() {
        let (out, go, _written) = gated();
        drop(go);
        out.notify("first", Value::Null).unwrap();
        out.flush(Duration::from_secs(5));
        assert!(out.notify("second", Value::Null).is_err());
        assert_eq!(out.wait_behind(), None);
    }
}
