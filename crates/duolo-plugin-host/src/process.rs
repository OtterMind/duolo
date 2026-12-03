//! One running plugin program: started with `duolo_core::process`, talked to with [`Connection`], stopped by
//! ending its whole process tree.
//!
//! Threads: a writer (lines to stdin), a reader (lines from stdout: replies go to whoever waits, requests are
//! handled on their own threads so a slow `execute` never holds up replies), and one for stderr. Nothing here
//! ever takes the engine lock; the [`Handler`] decides what a request does.

use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::proctree::ProcessTree;
use duolo_plugin_api::protocol::{method, ErrorCode, MAX_MESSAGE_BYTES, MAX_PENDING};
use serde_json::{json, Value};

use crate::rpc::{lock, parse, CallError, Connection, Incoming, ParseError};
use crate::runner::Runner;

/// How long a plugin gets to exit by itself after `shutdown` and a closed stdin.
const GRACE: Duration = Duration::from_secs(1);
/// How long to wait for the process tree to disappear once it is killed.
const KILL_WAIT: Duration = Duration::from_secs(2);

/// What to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The plugin folder; also where relative paths in `program` are resolved.
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
}

/// What the host does with what a plugin sends.
pub trait Handler: Send + Sync + 'static {
    /// A request from the plugin; the answer is sent back as is.
    fn request(&self, method: &str, params: Value) -> Result<Value, (ErrorCode, String)>;
    fn notification(&self, method: &str, params: Value);
    /// A line that is not a protocol message: stderr, or stray stdout output.
    fn output(&self, stream: &str, line: &str);
    /// The process ended. `expected` is true when the host stopped it.
    fn exited(&self, expected: bool);
    fn runner_lost(&self) {}
}

/// A running plugin: a program of its own, or a worker in the shared JS runner. Both speak the same protocol
/// and are used the same way.
#[derive(Debug)]
pub struct Process {
    conn: Arc<Connection>,
    body: Body,
    stopping: Arc<AtomicBool>,
    gone: Arc<AtomicBool>,
    last_active: Arc<Mutex<Instant>>,
}

#[derive(Debug)]
enum Body {
    Own { child: Mutex<Option<Child>>, tree: ProcessTree },
    Shared { runner: Arc<Runner>, plugin: String },
}

impl Process {
    /// Starts the program. `plugin` is the id the program must use if it names one in its messages.
    pub fn spawn(plugin: &str, launch: &Launch, handler: Arc<dyn Handler>) -> io::Result<Arc<Self>> {
        let program = if launch.program.components().count() > 1 && launch.program.is_relative() {
            launch.dir.join(&launch.program)
        } else {
            launch.program.clone()
        };
        let mut cmd = duolo_core::process::command(&program);
        cmd.args(&launch.args)
            .current_dir(&launch.dir)
            .envs(launch.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, tree) = duolo_core::process::spawn_tree(&mut cmd)?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (tx, rx) = mpsc::channel::<String>();
        let process = Arc::new(Self {
            conn: Arc::new(Connection::new(tx, None)),
            body: Body::Own { child: Mutex::new(Some(child)), tree },
            stopping: Arc::new(AtomicBool::new(false)),
            gone: Arc::new(AtomicBool::new(false)),
            last_active: Arc::new(Mutex::new(Instant::now())),
        });
        if let Some(mut stdin) = stdin {
            thread::spawn(move || {
                for line in rx {
                    if stdin
                        .write_all(line.as_bytes())
                        .and_then(|_| stdin.write_all(b"\n"))
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
        if let Some(stderr) = stderr {
            let handler = handler.clone();
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    handler.output("stderr", &line);
                }
            });
        }
        if let Some(stdout) = stdout {
            let route = Route::new(plugin, process.conn.clone(), handler, process.last_active.clone());
            let (stopping, gone) = (process.stopping.clone(), process.gone.clone());
            thread::spawn(move || {
                let mut stdout = BufReader::new(stdout);
                while let Some(line) = read_line(&mut stdout, MAX_MESSAGE_BYTES) {
                    route.line(line);
                }
                gone.store(true, Ordering::SeqCst);
                route.conn.close();
                route.handler.exited(stopping.load(Ordering::SeqCst));
            });
        }
        Ok(process)
    }

    /// A plugin inside the shared runner: `runner` starts a worker running `main`. Messages to it go through
    /// the runner's stdin with `plugin` set; its messages come back through [`Runner`]'s reader.
    pub fn spawn_shared(
        plugin: &str,
        runner: &Arc<Runner>,
        main: &std::path::Path,
        env: &[(String, String)],
        handler: Arc<dyn Handler>,
    ) -> io::Result<Arc<Self>> {
        let gone = Arc::new(AtomicBool::new(false));
        let stopping = Arc::new(AtomicBool::new(false));
        let last_active = Arc::new(Mutex::new(Instant::now()));
        static NEXT_WORKER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut conn = Connection::new(runner.sender(), Some(plugin.to_string()));
        conn.worker = Some(NEXT_WORKER.fetch_add(1, Ordering::Relaxed));
        let conn = Arc::new(conn);
        let route = Route::new(plugin, conn.clone(), handler, last_active.clone());
        runner.load(plugin, main, env, route, gone.clone(), stopping.clone())?;
        Ok(Arc::new(Self {
            conn,
            body: Body::Shared { runner: runner.clone(), plugin: plugin.to_string() },
            stopping,
            gone,
            last_active,
        }))
    }

    pub fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, CallError> {
        self.touch();
        let result = self.conn.call(method, params, timeout);
        self.touch();
        result
    }

    pub fn notify(&self, method: &str, params: Value) -> bool {
        self.touch();
        self.conn.notify(method, params)
    }

    fn touch(&self) {
        *lock(&self.last_active) = Instant::now();
    }

    /// Time since the last message either way.
    pub fn idle_for(&self) -> Duration {
        lock(&self.last_active).elapsed()
    }

    /// Whether the program is still there (its stdout is still open).
    pub fn alive(&self) -> bool {
        !self.gone.load(Ordering::SeqCst)
            && match &self.body {
                Body::Own { .. } => true,
                Body::Shared { runner, .. } => runner.alive(),
            }
    }

    /// Runs in the shared runner.
    pub fn shared(&self) -> bool {
        matches!(self.body, Body::Shared { .. })
    }

    /// Asks the plugin to stop, closes its stdin, then ends the whole process tree. Takes up to a few seconds;
    /// never call it while holding a lock others need.
    pub fn stop(&self) {
        if self.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        if self.alive() {
            let _ = self.conn.call(method::SHUTDOWN, Value::Null, GRACE);
        }
        self.conn.close();
        let (child, tree) = match &self.body {
            Body::Own { child, tree } => (child, tree),
            Body::Shared { runner, plugin } => {
                // Ends the worker; the runner process goes when its last plugin does.
                runner.unload(plugin, &self.conn);
                runner.stop_if_empty();
                return;
            }
        };
        let Some(mut child) = lock(child).take() else { return };
        let members = tree.members();
        if !wait_exit(&mut child, GRACE) {
            tree.hang_up();
        }
        tree.kill(Some(members), KILL_WAIT);
        if !wait_exit(&mut child, Duration::ZERO) {
            let _ = child.kill();
            wait_exit(&mut child, KILL_WAIT);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let stopped = self.stopping.swap(true, Ordering::SeqCst);
        match &mut self.body {
            Body::Own { child, tree } => {
                if let Some(mut child) = lock(child).take() {
                    self.conn.close();
                    let tree = std::mem::replace(tree, ProcessTree::empty());
                    thread::spawn(move || {
                        tree.kill(None, KILL_WAIT);
                        let _ = child.kill();
                        let _ = child.wait();
                    });
                }
            }
            Body::Shared { runner, plugin } if !stopped => {
                self.conn.close();
                let (runner, id, conn) = (runner.clone(), plugin.clone(), self.conn.clone());
                thread::spawn(move || {
                    runner.unload(&id, &conn);
                    runner.stop_if_empty()
                });
            }
            Body::Shared { .. } => {}
        }
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Err(_) => return true,
            _ if Instant::now() >= deadline => return false,
            _ => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Where one plugin's messages go: replies to whoever waits, requests and notifications to the handler.
pub(crate) struct Route {
    plugin: String,
    pub(crate) conn: Arc<Connection>,
    pub(crate) handler: Arc<dyn Handler>,
    last_active: Arc<Mutex<Instant>>,
    in_flight: Arc<AtomicUsize>,
}

impl Route {
    pub(crate) fn new(
        plugin: &str,
        conn: Arc<Connection>,
        handler: Arc<dyn Handler>,
        last_active: Arc<Mutex<Instant>>,
    ) -> Self {
        Self { plugin: plugin.to_string(), conn, handler, last_active, in_flight: Arc::new(AtomicUsize::new(0)) }
    }

    /// One line from the plugin (`Err` for a line over the size limit).
    pub(crate) fn line(&self, line: Result<String, ()>) {
        *lock(&self.last_active) = Instant::now();
        let line = match line {
            Ok(line) => line,
            Err(()) => {
                self.handler.output("stdout", "(message larger than the limit, ignored)");
                return;
            }
        };
        if line.trim().is_empty() {
            return;
        }
        match parse(&line, &self.plugin) {
            Ok(Incoming::Reply { id, result }) => self.conn.deliver(id, result),
            Ok(Incoming::Notification { method, params }) => self.handler.notification(&method, params),
            Ok(Incoming::Request { id, method, params }) => self.request(id, method, params),
            Err(ParseError::NotMessage) => self.handler.output("stdout", &line),
            Err(err) => self.handler.output("stdout", &format!("(ignored: {err:?}) {line}")),
        }
    }

    /// Handles a request on its own thread, at most [`MAX_PENDING`] at a time per plugin.
    fn request(&self, id: Value, method: String, params: Value) {
        if self.in_flight.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.conn.respond_error(id, ErrorCode::Busy, "too many requests at once");
            return;
        }
        let (conn, handler, in_flight) = (self.conn.clone(), self.handler.clone(), self.in_flight.clone());
        thread::spawn(move || {
            match handler.request(&method, params) {
                Ok(result) => conn.respond(id, result),
                Err((code, message)) => conn.respond_error(id, code, &message),
            }
            in_flight.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Reads one line without keeping more than `cap` bytes of it. `None` at the end of the stream;
/// `Some(Err(()))` for a line that was longer than `cap` (the rest of it is skipped).
pub(crate) fn read_line(reader: &mut impl BufRead, cap: usize) -> Option<Result<String, ()>> {
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let buf = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        if buf.is_empty() {
            return if line.is_empty() && !too_long { None } else { Some(finish(line, too_long)) };
        }
        let (chunk, done, found_newline) = match buf.iter().position(|b| *b == b'\n') {
            Some(i) => (&buf[..i], i + 1, true),
            None => (buf, buf.len(), false),
        };
        if !too_long {
            if line.len() + chunk.len() > cap {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        reader.consume(done);
        if found_newline {
            return Some(finish(line, too_long));
        }
    }
}

fn finish(line: Vec<u8>, too_long: bool) -> Result<String, ()> {
    if too_long {
        return Err(());
    }
    let mut text = String::from_utf8_lossy(&line).into_owned();
    if text.ends_with('\r') {
        text.pop();
    }
    Ok(text)
}

/// The message of a refused call, for logs.
pub fn describe(err: &CallError) -> String {
    match err {
        CallError::Closed => "the program is not running".into(),
        CallError::TimedOut => "the program did not answer in time".into(),
        CallError::Rejected(e) => {
            format!("{} ({})", e.message, e.data_code.clone().unwrap_or_else(|| e.code.to_string()))
        }
    }
}

/// `{"code": …}` of a refused call, for the desktop app.
pub fn error_json(err: &CallError) -> Value {
    match err {
        CallError::Rejected(e) => json!({ "code": e.data_code, "message": e.message }),
        other => json!({ "code": null, "message": describe(other) }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(input: &str, cap: usize) -> Vec<Result<String, ()>> {
        let mut reader = BufReader::with_capacity(4, input.as_bytes());
        std::iter::from_fn(|| read_line(&mut reader, cap)).collect()
    }

    #[test]
    fn reads_lines_with_a_size_cap() {
        assert_eq!(lines("ab\ncd\r\nlast", 100), [Ok("ab".into()), Ok("cd".into()), Ok("last".into())]);
        assert_eq!(lines("short\n0123456789abc\nok\n", 8), [Ok("short".into()), Err(()), Ok("ok".into())]);
        assert_eq!(lines("", 8), []);
        assert_eq!(lines("\n", 8), [Ok(String::new())]);
    }
}
