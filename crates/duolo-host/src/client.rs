//! The desktop's side of a connection to a remote host (`duolo serve --stdio`): sends requests, matches the answers
//! and hands notifications (`snapshot`, `task-events`, `terminal`) to a callback.

use std::collections::HashMap;
use std::io::BufRead;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::rpc::{Hello, Incoming, Out};
use crate::tunnel::{self, Tunnels};
use crate::{Error, Res};

/// How long a host may take to answer `hello`: starting a WSL distro takes a few seconds the first time.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(60);

type Pending = Mutex<HashMap<u64, mpsc::Sender<Res<Value>>>>;

pub struct Remote {
    out: Arc<Out>,
    tunnels: Tunnels,
    pending: Arc<Pending>,
    next: AtomicU64,
    closed: Arc<AtomicBool>,
    stray: Arc<Mutex<Vec<u8>>>,
}

/// How much of what a host printed besides messages is kept ([`Remote::stray_output`]).
const STRAY_KEPT: usize = 4096;

impl Remote {
    /// Starts reading `input` on a thread of its own. `on_notify` gets each notification's method and parameters,
    /// and `on_close` runs once when the host's output ends; both run on that thread, so they must not call back
    /// into this connection and wait.
    pub fn start(
        input: impl BufRead + Send + 'static,
        output: impl std::io::Write + Send + 'static,
        on_notify: impl Fn(&str, Value) + Send + 'static,
        on_close: impl FnOnce() + Send + 'static,
    ) -> Arc<Self> {
        let pending: Arc<Pending> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let stray: Arc<Mutex<Vec<u8>>> = Arc::default();
        let tunnels = Tunnels::default();
        let (p, c, kept, carried) = (pending.clone(), closed.clone(), stray.clone(), tunnels.clone());
        thread::spawn(move || {
            let mut input = input;
            let mut line = Vec::new();
            loop {
                line.clear();
                match input.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                // Past a UTF-16 line from `wsl.exe`, the next one starts with its newline's second byte.
                let start = line.iter().position(|&b| b != 0).unwrap_or(line.len());
                let Some(message) =
                    std::str::from_utf8(&line[start..]).ok().and_then(|l| serde_json::from_str::<Incoming>(l).ok())
                else {
                    // A remote program may print something of its own before it starts serving, and `wsl.exe` its
                    // errors, in UTF-16 on older Windows: kept from the start, so that decodes whole.
                    let mut kept = lock(&kept);
                    let room = STRAY_KEPT.saturating_sub(kept.len());
                    kept.extend_from_slice(&line[..line.len().min(room)]);
                    continue;
                };
                match (message.id, message.method) {
                    (None, Some(method)) if tunnel::is_message(&method) => carried.on_message(&method, message.params),
                    (None, Some(method)) => on_notify(&method, message.params),
                    (Some(id), None) => {
                        let result = match message.error {
                            Some(error) => Err(error.into()),
                            None => Ok(message.result.unwrap_or(Value::Null)),
                        };
                        if let Some(waiting) = lock(&p).remove(&id) {
                            let _ = waiting.send(result);
                        }
                    }
                    _ => {}
                }
            }
            c.store(true, Ordering::SeqCst);
            carried.close_all();
            // Whoever still waits hears that the host is gone.
            for (_, waiting) in lock(&p).drain() {
                let _ = waiting.send(Err(disconnected()));
            }
            on_close();
        });
        let (writes, unsent) = (output, pending.clone());
        // Whoever waits hears it at once, though the host's output may still be open.
        let out = Out::telling(writes, move || {
            for (_, waiting) in lock(&unsent).drain() {
                let _ = waiting.send(Err(disconnected()));
            }
        });
        Arc::new(Self { out: Arc::new(out), tunnels, pending, next: AtomicU64::new(1), closed, stray })
    }

    /// What the host printed besides messages (the start of it), as text: why it ended, when it did before
    /// answering.
    pub fn stray_output(&self) -> String {
        crate::wsl::decode(&lock(&self.stray)).trim().to_string()
    }

    /// Sends a request and waits for its answer, as long as the host takes.
    pub fn call(&self, method: &str, params: Value) -> Res<Value> {
        self.send(method, params)?.recv().unwrap_or_else(|_| Err(disconnected()))
    }

    /// Sends a request and waits at most `timeout` for its answer; after that the answer is no longer waited for.
    pub fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Res<Value> {
        self.start_call(method, params)?.wait(timeout)
    }

    /// Queues a request and returns at once: those sent one after another reach the host in that order, without
    /// waiting for each other's answers, nor for a host that stopped reading (the wait for the answer covers that).
    pub fn start_call(&self, method: &str, params: Value) -> Res<Answer> {
        self.queue(method, None, params)
    }

    /// The same for a request the host runs once: asked again under the same `key`, on this connection or the next,
    /// it gives the answer it had.
    pub fn start_once(&self, key: &str, method: &str, params: Value) -> Res<Answer> {
        self.queue(method, Some(key), params)
    }

    fn queue(&self, method: &str, key: Option<&str>, params: Value) -> Res<Answer> {
        let (id, answer) = self.request(method, key, params)?;
        let (pending, out) = (self.pending.clone(), self.out.clone());
        Ok(Answer { id, answer, method: method.to_string(), pending, out })
    }

    fn send(&self, method: &str, params: Value) -> Res<mpsc::Receiver<Res<Value>>> {
        self.request(method, None, params).map(|(_, rx)| rx)
    }

    fn request(&self, method: &str, key: Option<&str>, params: Value) -> Res<(u64, mpsc::Receiver<Res<Value>>)> {
        if self.is_closed() {
            return Err(disconnected());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        lock(&self.pending).insert(id, tx);
        let sent = match key {
            Some(key) => self.out.request_once(id, key, method, params),
            None => self.out.request(id, method, params),
        };
        // The host may have gone between the look above and here: nobody would answer.
        if sent.is_err() || self.is_closed() {
            lock(&self.pending).remove(&id);
            return Err(disconnected());
        }
        Ok((id, rx))
    }

    /// Takes connections to `near` on this computer's loopback (0: any free port) to `port` on the host's `localhost`,
    /// as long as the returned [`Forward`] is kept and the host connected.
    pub fn forward(self: &Arc<Self>, near: u16, port: u16) -> Res<Forward> {
        let remote = self.clone();
        Forward::start(near, move |socket| remote.carry(socket, port))
    }

    /// Carries `socket` to `port` on the host's `localhost`.
    pub fn carry(&self, socket: TcpStream, port: u16) -> Res<()> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let out = self.out.clone();
        // Known here before the host sends anything for it, and read once the host takes it.
        let carried =
            self.tunnels.carry(id, socket, Arc::new(move |method, params| out.notify(method, params).is_ok()))?;
        let opened = self.call_timeout("tunnel_open", serde_json::json!({ "tunnel": id, "port": port }), CARRY_TIMEOUT);
        opened.map(|_| carried.start()).inspect_err(|_| self.tunnels.close(id))
    }

    /// Requests still waiting for an answer.
    pub fn waiting(&self) -> usize {
        lock(&self.pending).len()
    }

    /// The first request on a connection: what the host is.
    pub fn hello(&self) -> Res<Hello> {
        self.hello_within(HELLO_TIMEOUT)
    }

    /// The same, waiting at most `timeout` for the answer. It tells the host the desktop's language, which what the
    /// host says for the user follows from then on (later changes go as `set_locale`).
    pub fn hello_within(&self, timeout: Duration) -> Res<Hello> {
        let answer = self.call_timeout("hello", crate::hosts::hello_args(), timeout)?;
        serde_json::from_value(answer).map_err(|err| Error::internal(format!("hello: {err}")))
    }

    /// Asks the host to stop its agents and exit, waiting at most `timeout`.
    pub fn shutdown(&self, timeout: Duration) -> Res<()> {
        self.call_timeout("shutdown", Value::Null, timeout).map(|_| ())
    }

    /// The host closed the connection (it exited, or its pipe broke).
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

/// How long the host may take to connect to its own port.
const CARRY_TIMEOUT: Duration = Duration::from_secs(20);

/// A port on this computer whose connections are handed on; dropped, it takes no more.
#[derive(Debug)]
pub struct Forward {
    port: u16,
    ended: Arc<AtomicBool>,
}

impl Forward {
    /// Listens on `near` on the loopback only (0: any free port), and gives every connection to `carry` on a thread of
    /// its own.
    pub fn start(near: u16, carry: impl Fn(TcpStream) -> Res<()> + Send + Sync + 'static) -> Res<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, near))?;
        let port = listener.local_addr()?.port();
        let ended = Arc::new(AtomicBool::new(false));
        let (stop, carry) = (ended.clone(), Arc::new(carry));
        thread::spawn(move || {
            for socket in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(socket) = socket else {
                    thread::sleep(Duration::from_millis(200));
                    continue;
                };
                let carry = carry.clone();
                thread::spawn(move || {
                    if let Err(err) = carry(socket) {
                        eprintln!("forward: {err}");
                    }
                });
            }
        });
        Ok(Self { port, ended })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        // Wakes the listener to see it.
        let _ = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), Duration::from_secs(1));
    }
}

/// The answer to come to a request ([`Remote::start_call`]); dropped, it is no longer waited for, and the request not
/// sent any more if it still waits for its turn.
#[derive(Debug)]
pub struct Answer {
    id: u64,
    answer: mpsc::Receiver<Res<Value>>,
    method: String,
    pending: Arc<Pending>,
    out: Arc<Out>,
}

impl Answer {
    pub fn wait(self, timeout: Duration) -> Res<Value> {
        self.answer.recv_timeout(timeout).unwrap_or_else(|err| match err {
            mpsc::RecvTimeoutError::Timeout => {
                Err(Error::timed_out(format!("{}: no answer in {timeout:?}", self.method)))
            }
            mpsc::RecvTimeoutError::Disconnected => Err(disconnected()),
        })
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if lock(&self.pending).remove(&self.id).is_some() {
            self.out.forget_request(self.id);
        }
    }
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote").field("closed", &self.is_closed()).finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn disconnected() -> Error {
    Error::internal("the host closed the connection".to_string())
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::sync::mpsc::Receiver;

    use serde_json::json;

    use super::*;
    use crate::HostState;

    struct Connected {
        remote: Arc<Remote>,
        notes: Receiver<(String, Value)>,
        served: thread::JoinHandle<()>,
        _dir: tempfile::TempDir,
    }

    /// A host serving on in-process pipes, as `duolo serve --stdio` does on a real one.
    fn connect() -> Connected {
        let dir = tempfile::tempdir().unwrap();
        let engine = duolo_engine::Engine::open(duolo_core::Paths::at(dir.path().join(".duolo"))).unwrap();
        serve(engine, dir)
    }

    fn serve(engine: duolo_engine::Engine, dir: tempfile::TempDir) -> Connected {
        let host = Arc::new(HostState::new(engine));
        let (to_host_read, to_host_write) = std::io::pipe().unwrap();
        let (from_host_read, from_host_write) = std::io::pipe().unwrap();
        let served = thread::spawn(move || crate::serve::serve(BufReader::new(to_host_read), from_host_write, host));
        let (tx, notes) = mpsc::channel();
        let remote = Remote::start(
            BufReader::new(from_host_read),
            to_host_write,
            move |method, params| {
                let _ = tx.send((method.to_string(), params));
            },
            || {},
        );
        Connected { remote, notes, served, _dir: dir }
    }

    fn wait_for(notes: &Receiver<(String, Value)>, method: &str, matches: impl Fn(&Value) -> bool) -> Value {
        loop {
            let (m, params) = notes.recv_timeout(Duration::from_secs(10)).expect("no such notification");
            if m == method && matches(&params) {
                return params;
            }
        }
    }

    #[test]
    fn runs_commands_and_pushes_snapshots() {
        let c = connect();
        let hello = c.remote.hello().unwrap();
        assert!(hello.compatible());
        let folder = c._dir.path().join("shop");
        std::fs::create_dir(&folder).unwrap();
        let project = c.remote.call("add_project", json!({ "path": folder.display().to_string() })).unwrap();
        assert!(project.as_str().is_some());
        let snapshot = wait_for(&c.notes, "snapshot", |s| s["projects"].as_array().is_some_and(|p| !p.is_empty()));
        assert_eq!(snapshot["projects"][0]["id"], project);
        // Errors come back as Duolo's own, which the UI words.
        let err = c.remote.call("rename_task", json!({ "task": 42, "title": "x" })).unwrap_err();
        assert_ne!(err.code(), "internal");
        assert_eq!(c.remote.call("no_such", json!({})).unwrap_err().code(), "internal");
        c.remote.shutdown(Duration::from_secs(10)).unwrap();
        c.served.join().unwrap();
    }

    /// What a host printed besides messages is kept, as `wsl.exe`'s UTF-16 errors on older Windows too: before,
    /// those ended the reading at their first byte that isn't UTF-8, and a host that ended so said nothing.
    #[test]
    fn keeps_what_the_host_printed_besides_messages() {
        let said = "Element not found.\r\nError code: Wsl/Service/CreateInstance/0xd0000225\r\n";
        let mut printed: Vec<u8> = vec![0xff, 0xfe];
        printed.extend(said.encode_utf16().flat_map(u16::to_le_bytes));
        let (read, mut write) = std::io::pipe().unwrap();
        let (closed_tx, closed) = mpsc::channel();
        let remote = Remote::start(
            BufReader::new(read),
            std::io::sink(),
            |_, _| {},
            move || {
                let _ = closed_tx.send(());
            },
        );
        use std::io::Write as _;
        write.write_all(&printed).unwrap();
        // Messages after it still come through.
        write.write_all(b"{\"id\":7,\"result\":1}\n").unwrap();
        drop(write);
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(remote.stray_output(), said.trim());
        // And a UTF-8 line of its own, as a login profile may print.
        let (read, mut write) = std::io::pipe().unwrap();
        let remote = Remote::start(BufReader::new(read), std::io::sink(), |_, _| {}, || {});
        write.write_all("bienvenue, 世界\n".as_bytes()).unwrap();
        drop(write);
        while !remote.is_closed() {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(remote.stray_output(), "bienvenue, 世界");
    }

    /// The performance baseline of a remote host (`scripts/perf-baseline.sh`): calls over the protocol, small and
    /// a snapshot, through in-process pipes so only the protocol's own cost is measured.
    #[test]
    #[ignore = "measures; run by scripts/perf-baseline.sh in release mode"]
    fn perf_baseline_remote() {
        let c = connect();
        c.remote.hello().unwrap();
        let time = |method: &str, rounds: usize| {
            let mut us: Vec<f64> = (0..rounds)
                .map(|_| {
                    let started = std::time::Instant::now();
                    c.remote.call(method, Value::Null).unwrap();
                    started.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            us.sort_by(f64::total_cmp);
            (us[us.len() / 2], us[us.len() * 95 / 100])
        };
        let (call_p50, call_p95) = time("projects_home", 2000);
        let (snapshot_p50, _) = time("snapshot", 200);
        crate::perf::report(
            "remote host over the protocol",
            &[
                ("remote_call_p50_us", call_p50),
                ("remote_call_p95_us", call_p95),
                ("remote_snapshot_p50_us", snapshot_p50),
            ],
        );
        c.remote.shutdown(Duration::from_secs(10)).unwrap();
        c.served.join().unwrap();
    }

    /// The host tells the desktop its tasks' states for reminders when it starts and when they change.
    #[test]
    fn the_host_reports_its_tasks_states() {
        let c = connect();
        c.remote.hello().unwrap();
        let states = wait_for(&c.notes, "task-states", |_| true);
        let report: crate::live::StatesReport = serde_json::from_value(states).unwrap();
        assert_eq!((report.running, report.needs_input), (0, 0));
        c.remote.shutdown(Duration::from_secs(10)).unwrap();
        c.served.join().unwrap();
    }

    /// Keys typed quickly, with files mentioned in between, reach a remote agent's terminal in the order they were
    /// sent, though none waits for the one before to be answered.
    #[cfg(unix)]
    #[test]
    fn typing_on_a_host_keeps_its_order() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (home, typed) = (dir.path().join("home"), dir.path().join("typed"));
        // An agent that writes down every byte it gets.
        let program = dir.path().join("recorder");
        let script = format!("#!/bin/sh\nstty raw -echo\n: > '{0}'\nexec cat >> '{0}'\n", typed.display());
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let agent = home.join("agents/recorder");
        std::fs::create_dir_all(&agent).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"recorder\"\nname = \"Recorder\"\ncommand = {:?}\n",
            program.display().to_string()
        );
        std::fs::write(agent.join("agent.toml"), manifest).unwrap();
        let mut engine = duolo_engine::Engine::open(duolo_core::Paths::at(home)).unwrap();
        let folder = dir.path().join("project");
        std::fs::create_dir(&folder).unwrap();
        let project = engine.add_project(&folder).unwrap();
        let opts = duolo_engine::TaskOptions {
            writer: Some(duolo_core::AgentKind("recorder".into())),
            surface: Some(duolo_core::Surface::Terminal),
            ..Default::default()
        };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let agent = engine.state().task(task).unwrap().agents[0].id;
        let c = serve(engine, dir);
        let read = || std::fs::read_to_string(&typed);
        let until = |done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !done() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
        };
        c.remote.call("start_agent", json!({ "task": task.0, "agent": agent })).unwrap();
        until(&|| read().is_ok());

        let mut expected = String::new();
        let answers: Vec<Answer> = (0..400)
            .map(|n| {
                let (method, text, params) = if n % 10 == 9 {
                    let text = format!("@{n}.rs ");
                    (
                        "send_text",
                        text.clone(),
                        json!({ "task": task.0, "agent": agent, "text": text, "submit": false }),
                    )
                } else {
                    let text = format!("{n} ");
                    ("write", text.clone(), json!({ "task": task.0, "agent": agent, "data": text }))
                };
                expected.push_str(&text);
                c.remote.start_call(method, params).unwrap()
            })
            .collect();
        for answer in answers {
            answer.wait(Duration::from_secs(20)).unwrap();
        }
        until(&|| read().is_ok_and(|text| text.len() >= expected.len()));
        assert_eq!(read().unwrap(), expected);
        assert_eq!(c.remote.waiting(), 0);
        c.remote.shutdown(Duration::from_secs(10)).unwrap();
        c.served.join().unwrap();
    }

    /// A host that stopped reading (a suspended distro) holds up nobody: requests are taken at once, and waiting for an
    /// answer ends in time. When it reads again it gets the requests still waited for, in order.
    #[test]
    fn a_host_that_stops_reading_times_out() {
        let (to_host_read, to_host_write) = std::io::pipe().unwrap();
        let (from_host_read, _from_host_write) = std::io::pipe().unwrap();
        let remote = Remote::start(BufReader::new(from_host_read), to_host_write, |_, _| {}, || {});
        let started = std::time::Instant::now();
        // More than a pipe holds: writing it blocks.
        let big = remote.start_call("write", json!({ "data": "x".repeat(4 << 20) })).unwrap();
        let given_up = remote.call_timeout("restart_agent", Value::Null, Duration::from_millis(200)).unwrap_err();
        assert_eq!(given_up.code(), crate::error::TIMED_OUT);
        let keys: Vec<Answer> = (0..50).map(|n| remote.start_call("write", json!({ "data": n })).unwrap()).collect();
        assert!(started.elapsed() < Duration::from_secs(5), "nothing waits for the host to read");

        let mut lines = BufReader::new(to_host_read).lines();
        let mut next = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(next()["params"]["data"].as_str().unwrap().len(), 4 << 20);
        for n in 0..50 {
            let request = next();
            assert_eq!((&request["method"], &request["params"]["data"]), (&json!("write"), &json!(n)));
        }
        drop((big, keys));
        assert_eq!(remote.waiting(), 0);
    }

    /// Whoever waits hears at once that the host's input is closed, though its output is still open.
    #[test]
    fn callers_hear_when_nothing_can_be_sent() {
        let (to_host_read, to_host_write) = std::io::pipe().unwrap();
        let (from_host_read, _from_host_write) = std::io::pipe().unwrap();
        let remote = Remote::start(BufReader::new(from_host_read), to_host_write, |_, _| {}, || {});
        drop(to_host_read);
        for _ in 0..2 {
            let err = remote.call_timeout("projects_home", Value::Null, Duration::from_secs(10)).unwrap_err();
            assert_ne!(err.code(), crate::error::TIMED_OUT);
        }
    }

    #[test]
    fn the_host_stops_when_its_input_ends() {
        let c = connect();
        c.remote.hello().unwrap();
        drop(c.remote);
        c.served.join().unwrap();
    }

    #[test]
    fn callers_hear_when_the_host_is_gone() {
        let c = connect();
        c.remote.shutdown(Duration::from_secs(10)).unwrap();
        c.served.join().unwrap();
        // The host's end of the pipe is closed now: the reader sees the end.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !c.remote.is_closed() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(c.remote.call("projects_home", Value::Null).is_err());
    }
}
