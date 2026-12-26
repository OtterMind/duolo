//! One running plugin program: started with `duolo_core::process`, talked to with [`Connection`], stopped by
//! ending its whole process tree.
//!
//! Threads: a writer (lines to stdin), a reader (lines from stdout: replies go to whoever waits, requests are
//! handled on their own threads so a slow `execute` never holds up replies), and one for stderr. Nothing here
//! ever takes the engine lock; the [`Handler`] decides what a request does.

use std::io::{self, BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use duolo_core::proctree::ProcessTree;
use duolo_plugin_api::protocol::{method, ErrorCode, MAX_MESSAGE_BYTES, MAX_PENDING};
use serde_json::{json, Value};

use crate::rpc::{lock, parse, write_lines, CallError, Connection, Incoming, Outgoing, ParseError};
use crate::runner::Runner;

/// How long a plugin gets to exit by itself after `shutdown` and a closed stdin.
const GRACE: Duration = Duration::from_secs(1);
/// How long to wait for the process tree to disappear once it is killed.
const KILL_WAIT: Duration = Duration::from_secs(2);

/// How long a built-in plugin in its own process gets to show it isn't stuck.
const SIGN_OF_LIFE: Duration = Duration::from_secs(5);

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
    Own {
        child: Mutex<Option<Child>>,
        tree: ProcessTree,
        /// It runs a plugin compiled into Duolo (`native_program`).
        native: bool,
    },
    Shared {
        runner: Arc<Runner>,
        plugin: String,
    },
    /// A plugin compiled into Duolo, running on a thread of its own. `working` is when the call it is on
    /// started; its jobs run on threads of their own and don't count.
    Native {
        working: Arc<Mutex<Option<Instant>>>,
        /// Its thread, and whether that thread has finished (after telling the handler it exited), so stopping
        /// can wait for what goes with it, like its badge.
        thread: OnceLock<ThreadId>,
        ended: Arc<(Mutex<bool>, Condvar)>,
    },
}

impl Process {
    /// Starts the program. `plugin` is the id the program must use if it names one in its messages.
    pub fn spawn(plugin: &str, launch: &Launch, handler: Arc<dyn Handler>) -> io::Result<Arc<Self>> {
        Self::spawn_program(plugin, launch, handler, false)
    }

    /// A plugin compiled into Duolo, in a process of its own (`launch` starts Duolo's program for it, see
    /// `native_program`).
    pub fn spawn_native_program(plugin: &str, launch: &Launch, handler: Arc<dyn Handler>) -> io::Result<Arc<Self>> {
        std::fs::create_dir_all(&launch.dir)?;
        Self::spawn_program(plugin, launch, handler, true)
    }

    fn spawn_program(plugin: &str, launch: &Launch, handler: Arc<dyn Handler>, native: bool) -> io::Result<Arc<Self>> {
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
        let (tx, rx) = mpsc::channel::<Outgoing>();
        let process = Arc::new(Self {
            conn: Arc::new(Connection::new(tx, None)),
            body: Body::Own { child: Mutex::new(Some(child)), tree, native },
            stopping: Arc::new(AtomicBool::new(false)),
            gone: Arc::new(AtomicBool::new(false)),
            last_active: Arc::new(Mutex::new(Instant::now())),
        });
        if let Some(stdin) = stdin {
            thread::spawn(move || write_lines(rx, stdin));
        }
        if let Some(stderr) = stderr {
            let handler = handler.clone();
            thread::spawn(move || drain_lines(stderr, |line| handler.output("stderr", line)));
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

    /// A plugin compiled into Duolo ([`duolo_plugin_api::NativePlugin`]). It gets the same connection as a
    /// program: lines go to a thread of its own instead of a pipe, where [`duolo_plugin_api::native::dispatch`]
    /// calls the plugin and its answers come back through the same route. So it is checked, timed out,
    /// counted as busy and restarted exactly like a program. A panic ends the thread and counts as a crash;
    /// a call that never returns is a hang (the thread can't be killed, so it is abandoned and a new instance
    /// started). Jobs (calls that take a while) run on threads of their own, at most [`MAX_PENDING`] at a time;
    /// a job's panic is that call's error, not a crash.
    pub fn spawn_native(
        plugin: &str,
        make: &duolo_plugin_api::NativeFactory,
        handler: Arc<dyn Handler>,
    ) -> io::Result<Arc<Self>> {
        use duolo_plugin_api::native::{dispatch, reply, Dispatched};
        let (tx, rx) = mpsc::channel::<Outgoing>();
        let working = Arc::new(Mutex::new(None));
        let ended = Arc::new((Mutex::new(false), Condvar::new()));
        let process = Arc::new(Self {
            conn: Arc::new(Connection::new(tx, None)),
            body: Body::Native { working: working.clone(), thread: OnceLock::new(), ended: ended.clone() },
            stopping: Arc::new(AtomicBool::new(false)),
            gone: Arc::new(AtomicBool::new(false)),
            last_active: Arc::new(Mutex::new(Instant::now())),
        });
        let route = Arc::new(Route::new(plugin, process.conn.clone(), handler.clone(), process.last_active.clone()));
        let host: Arc<dyn duolo_plugin_api::HostApi> = Arc::new(NativeHost(handler));
        let (stopping, gone) = (process.stopping.clone(), process.gone.clone());
        let make = make.clone();
        let name = plugin.to_string();
        let spawned = thread::Builder::new().name(format!("plugin {plugin}")).spawn(move || {
            let mut instance = None;
            let jobs = Arc::new(AtomicUsize::new(0));
            for line in rx {
                *lock(&working) = Some(Instant::now());
                let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let plugin = instance.get_or_insert_with(|| make());
                    dispatch(plugin.as_mut(), &host, &line.text)
                }));
                *lock(&working) = None;
                line.backlog.written();
                match answer {
                    Ok(Dispatched::Now(Some(reply))) => route.line(Ok(reply.to_string())),
                    Ok(Dispatched::Now(None)) => {}
                    Ok(Dispatched::Later { id, job }) => {
                        if jobs.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
                            jobs.fetch_sub(1, Ordering::SeqCst);
                            route.conn.respond_error(id, ErrorCode::Busy, "too many calls at once");
                            continue;
                        }
                        let (job_route, slot, job_id) = (route.clone(), InFlight(jobs.clone()), id.clone());
                        let spawned = thread::Builder::new().name(format!("plugin {name} job")).spawn(move || {
                            let _slot = slot;
                            let route = job_route;
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or_else(|panic| {
                                    let what = panic_text(&panic);
                                    route.handler.output("stderr", &format!("a job panicked: {what}"));
                                    Err(duolo_plugin_api::PluginError::new(ErrorCode::CommandFailed, what))
                                });
                            route.line(Ok(reply(job_id, result).to_string()));
                        });
                        if let Err(err) = spawned {
                            route.conn.respond_error(id, ErrorCode::Busy, &format!("cannot start a thread: {err}"));
                        }
                    }
                    Err(panic) => {
                        route.handler.output("stderr", &format!("panicked: {}", panic_text(&panic)));
                        break;
                    }
                }
            }
            gone.store(true, Ordering::SeqCst);
            route.conn.close();
            route.handler.exited(stopping.load(Ordering::SeqCst));
            *lock(&ended.0) = true;
            ended.1.notify_all();
        })?;
        if let Body::Native { thread, .. } = &process.body {
            let _ = thread.set(spawned.thread().id());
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
        let mut conn = Connection::new(runner.sender(), Some(plugin.to_string()));
        conn.worker = Some(uuid::Uuid::new_v4().simple().to_string());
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

    pub(crate) fn touch(&self) {
        *lock(&self.last_active) = Instant::now();
    }

    /// Messages queued for the plugin that it has not read yet.
    pub fn backlog(&self) -> usize {
        self.conn.backlog.len()
    }

    /// How long messages have waited without the plugin reading any of them: a plugin that stopped reading
    /// its stdin is hung.
    pub fn stuck_for(&self) -> Duration {
        self.conn.backlog.stuck_for()
    }

    /// Whether a call that ran out of `time` means the plugin is hung. A plugin compiled into Duolo answers
    /// one call at a time, so a call may run out of time waiting behind others: it is hung only when the call
    /// it is on has taken that long. In a process of its own that can't be seen from here: it is asked for a sign of
    /// life, which it gives between calls. A program answers calls side by side, so any call that runs out is.
    pub fn hung(&self, time: Duration) -> bool {
        match &self.body {
            // A native call counts down its backlog only after dispatch returns. Include the time between
            // enqueue and dispatch, while progress on an earlier call resets the backlog clock.
            Body::Native { working, .. } => {
                lock(working).is_some_and(|since| since.elapsed() >= time || self.stuck_for() >= time)
            }
            Body::Own { native: true, .. } => {
                self.conn.call(method::INITIALIZED, Value::Null, SIGN_OF_LIFE) == Err(CallError::TimedOut)
            }
            Body::Own { .. } | Body::Shared { .. } => true,
        }
    }

    /// Time since the last message either way.
    pub fn idle_for(&self) -> Duration {
        lock(&self.last_active).elapsed()
    }

    /// Whether the program is still there (its stdout is still open).
    pub fn alive(&self) -> bool {
        !self.gone.load(Ordering::SeqCst)
            && match &self.body {
                Body::Own { .. } | Body::Native { .. } => true,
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
            Body::Own { child, tree, .. } => (child, tree),
            Body::Shared { runner, plugin } => {
                // Ends the worker; the runner process goes when its last plugin does.
                runner.unload(plugin, &self.conn);
                runner.stop_if_empty();
                return;
            }
            // Closing the connection ends its thread once the current call returns. Waited for (unless the
            // plugin stops itself), so it is gone when this returns; a call that hangs is abandoned after GRACE.
            Body::Native { thread, ended, .. } => {
                if thread.get() != Some(&thread::current().id()) {
                    let done = lock(&ended.0);
                    let _ = ended.1.wait_timeout_while(done, GRACE, |done| !*done);
                }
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
            Body::Own { child, tree, .. } => {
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
            Body::Native { .. } => self.conn.close(),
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

    /// Whether the plugin was doing something: answering the host, or waiting on its own requests.
    pub(crate) fn busy(&self) -> bool {
        self.in_flight.load(Ordering::SeqCst) > 0 || self.conn.waiting() > 0
    }

    /// Handles a request on its own thread, at most [`MAX_PENDING`] at a time per plugin.
    fn request(&self, id: Value, method: String, params: Value) {
        if self.in_flight.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.conn.respond_error(id, ErrorCode::Busy, "too many requests at once");
            return;
        }
        let (conn, handler) = (self.conn.clone(), self.handler.clone());
        let slot = InFlight(self.in_flight.clone());
        thread::spawn(move || {
            // Released even if the handler panics, so a panic never uses up the plugin's slots.
            let _slot = slot;
            match handler.request(&method, params) {
                Ok(result) => conn.respond(id, result),
                Err((code, message)) => conn.respond_error(id, code, &message),
            }
        });
    }
}

/// What a native plugin calls Duolo through: its requests go to the same handler (capability check and all) as
/// a program's.
struct NativeHost(Arc<dyn Handler>);

impl duolo_plugin_api::HostApi for NativeHost {
    fn call(&self, method: &str, params: Value) -> Result<Value, duolo_plugin_api::PluginError> {
        self.0.request(method, params).map_err(|(code, message)| duolo_plugin_api::PluginError::new(code, message))
    }
}

/// The message of a panic.
pub(crate) fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

/// One request being handled; gives its slot back when dropped.
pub(crate) struct InFlight(pub(crate) Arc<AtomicUsize>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Longest stderr line kept; the rest of a longer line is dropped.
const MAX_OUTPUT_LINE: usize = 8 * 1024;

/// Reads a plugin's stderr (or the runner's) to the end, line by line. Bytes that aren't UTF-8 are replaced
/// and long lines are cut short rather than ending the reader: a reader that stops would close the pipe, and
/// the plugin would die of SIGPIPE on its next write.
pub(crate) fn drain_lines(stream: impl Read, mut each: impl FnMut(&str)) {
    let mut reader = BufReader::new(stream);
    while let Some(line) = read_line(&mut reader, MAX_OUTPUT_LINE) {
        match line {
            Ok(line) => each(&line),
            Err(()) => each("(line longer than the limit, cut)"),
        }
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
    fn stderr_survives_bad_bytes_and_long_lines() {
        let mut input = b"before\n\xff\xfe broken\n".to_vec();
        input.extend(vec![b'x'; MAX_OUTPUT_LINE + 10]);
        input.extend(b"\nafter\n");
        let mut seen = Vec::new();
        drain_lines(&input[..], |line| seen.push(line.to_string()));
        assert_eq!(seen.len(), 4, "{seen:?}");
        assert_eq!(seen[0], "before");
        assert!(seen[1].ends_with(" broken"));
        assert!(seen[2].contains("limit"));
        assert_eq!(seen[3], "after", "reading goes on after the bad lines");
    }

    struct Panics;
    impl Handler for Panics {
        fn request(&self, _: &str, _: Value) -> Result<Value, (ErrorCode, String)> {
            panic!("bug in the handler")
        }
        fn notification(&self, _: &str, _: Value) {}
        fn output(&self, _: &str, _: &str) {}
        fn exited(&self, _: bool) {}
    }

    #[test]
    fn a_panicking_handler_gives_its_slot_back() {
        let (tx, _rx) = mpsc::channel();
        let route = Route::new(
            "a.b",
            Arc::new(Connection::new(tx, None)),
            Arc::new(Panics),
            Arc::new(Mutex::new(Instant::now())),
        );
        for i in 0..MAX_PENDING + 2 {
            route.request(json!(i), "log".into(), Value::Null);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while route.in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(route.in_flight.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn reads_lines_with_a_size_cap() {
        assert_eq!(lines("ab\ncd\r\nlast", 100), [Ok("ab".into()), Ok("cd".into()), Ok("last".into())]);
        assert_eq!(lines("short\n0123456789abc\nok\n", 8), [Ok("short".into()), Err(()), Ok("ok".into())]);
        assert_eq!(lines("", 8), []);
        assert_eq!(lines("\n", 8), [Ok(String::new())]);
    }
}
