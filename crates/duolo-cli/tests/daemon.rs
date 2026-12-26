//! `duolo serve --attach` and its daemon, as an SSH connection runs them (docs/design/ssh-host.md): the real program,
//! with pipes standing in for `ssh`.

#![cfg(unix)]

mod support;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use duolo_host::client::Remote;
use serde_json::{json, Value};

/// A server's data folder; its daemon ends with the test.
struct Server {
    dir: tempfile::TempDir,
}

struct Desktop {
    attach: Child,
    remote: Arc<Remote>,
    notes: mpsc::Receiver<(String, Value)>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(pid) = self.daemon() {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).stderr(Stdio::null()).status();
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = self.attach.kill();
        let _ = self.attach.wait();
    }
}

impl Server {
    fn new() -> Self {
        let server = Self { dir: tempfile::tempdir().unwrap() };
        support::isolate_agents(&server.home());
        server
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn daemon(&self) -> Option<u64> {
        let info = std::fs::read(self.home().join("run/serve.json")).ok()?;
        serde_json::from_slice::<Value>(&info).ok()?["pid"].as_u64()
    }

    fn command(&self, args: &[&str], build: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_duolo"));
        cmd.args(["serve", "--attach"]).args(args).env("DUOLO_HOME", self.home()).env("HOME", self.home());
        cmd.env_remove("DUOLO_TEST_BUILD").env("SHELL", "/bin/sh");
        if !build.is_empty() {
            cmd.env("DUOLO_TEST_BUILD", build);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        cmd
    }

    /// What `--attach` says first, and the rest of its output.
    fn attach(&self, args: &[&str], build: &str) -> (Child, String, BufReader<std::process::ChildStdout>) {
        let mut child = self.command(args, build).spawn().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let said = loop {
            let mut line = String::new();
            assert_ne!(output.read_line(&mut line).unwrap(), 0, "ended without a word");
            if line.starts_with("DUOLO-") {
                break line.trim().to_string();
            }
        };
        (child, said, output)
    }

    fn connect(&self) -> Desktop {
        self.connect_as(&[], "")
    }

    fn connect_as(&self, args: &[&str], build: &str) -> Desktop {
        let (mut attach, said, output) = self.attach(args, build);
        assert_eq!(said, "DUOLO-READY");
        let (tx, notes) = mpsc::channel();
        let note = move |method: &str, params| {
            let _ = tx.send((method.to_string(), params));
        };
        let remote = Remote::start(output, attach.stdin.take().unwrap(), note, || {});
        Desktop { attach, remote, notes }
    }

    /// One task whose agent notes each start in the returned file.
    fn with_agent(&self) -> PathBuf {
        self.with_agent_saying("")
    }

    /// The same, with an agent that prints `says` (for `printf`) once it runs.
    fn with_agent_saying(&self, says: &str) -> PathBuf {
        let home = self.home();
        let shop = self.dir.path().join("shop");
        std::fs::create_dir_all(shop.join("wt1")).unwrap();
        duolo_engine::Engine::open(duolo_core::Paths::at(&home)).unwrap().add_project(&shop).unwrap();
        let starts = self.dir.path().join("starts");
        let script = format!("echo started >> '{}'; printf '{says}'; while true; do sleep 0.2; done", starts.display());
        let config = format!("[agents.plain]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\n");
        std::fs::write(home.join("config.toml"), config).unwrap();
        support::isolate_agents(&home);
        std::fs::write(home.join("settings.json"), r#"{"permission": "own"}"#).unwrap();
        let file = home.join("state.json");
        let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        state["tasks"] = json!([{
            "id": 1, "project": "shop", "title": "T", "prompt": "", "branch": "duolo/1-t", "base": "main",
            "worktree": shop.join("wt1").display().to_string(), "created_at": 1, "reviewer": "shell",
            "agents": [{ "id": 1, "kind": "plain", "role": "writer" }]
        }]);
        state["next_task_id"] = 2.into();
        std::fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
        starts
    }
}

impl Desktop {
    fn wait_for(&self, method: &str, matches: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let (m, params) = self.notes.recv_timeout(left).unwrap_or_else(|_| panic!("no such {method}"));
            if m == method && matches(&params) {
                return params;
            }
        }
    }

    fn live(&self) -> u64 {
        self.remote.call("status", Value::Null).unwrap()["live"].as_u64().unwrap()
    }
}

fn lines(file: &Path) -> usize {
    std::fs::read_to_string(file).unwrap_or_default().lines().count()
}

fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "not within 20s: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The point of it: a connection that breaks leaves the agents running, and the next one finds them.
#[test]
fn agents_go_on_without_a_connection() {
    let server = Server::new();
    let starts = server.with_agent();
    let first = server.connect();
    let hello = first.remote.hello().unwrap();
    first.remote.call("start_agent", json!({ "task": 1, "agent": 1 })).unwrap();
    until("the agent starts", || lines(&starts) == 1);
    // As a network that went away: `ssh` ends, and the program it ran with it.
    drop(first);
    std::thread::sleep(Duration::from_millis(500));

    let second = server.connect();
    let again = second.remote.hello().unwrap();
    assert_eq!(again.instance, hello.instance, "another daemon");
    assert_eq!(second.live(), 1);
    assert_eq!(lines(&starts), 1, "started again");
    // It is told how things are without anything changing.
    second.wait_for("snapshot", |s| s["projects"][0]["id"] == "shop");
    second.wait_for("task-states", |s| s["live"] == 1);
    second.remote.shutdown(Duration::from_secs(20)).unwrap();
    until("the daemon exits", || server.daemon().is_none_or(|pid| !alive(pid)));
}

fn alive(pid: u64) -> bool {
    Command::new("kill").args(["-0", &pid.to_string()]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The desktop that connects last has the host; the one before hears why it lost it.
#[test]
fn a_later_desktop_takes_over() {
    let server = Server::new();
    let first = server.connect();
    first.remote.hello().unwrap();
    first.wait_for("snapshot", |_| true);
    let second = server.connect();
    // Only looking doesn't take it.
    second.remote.call("status", Value::Null).unwrap();
    assert!(first.remote.call("projects_home", Value::Null).is_ok());
    second.remote.hello().unwrap();
    first.wait_for("replaced", |_| true);
    until("the first is let go", || first.remote.is_closed());
    second.wait_for("snapshot", |_| true);
    assert!(second.remote.call("projects_home", Value::Null).is_ok());
}

/// Several connections at once start one daemon.
#[test]
fn connecting_at_once_starts_one_daemon() {
    let server = Arc::new(Server::new());
    let all: Vec<_> = (0..4)
        .map(|_| {
            let server = server.clone();
            std::thread::spawn(move || {
                let desktop = server.connect();
                desktop.remote.call("status", Value::Null).unwrap()["pid"].as_u64().unwrap()
            })
        })
        .collect();
    let pids: Vec<u64> = all.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(pids.iter().all(|p| *p == pids[0]), "{pids:?}");
}

/// A daemon that was killed leaves its socket behind: the next connection starts another.
#[test]
fn a_killed_daemon_is_started_again() {
    let server = Server::new();
    let first = server.connect();
    let instance = first.remote.hello().unwrap().instance;
    let pid = server.daemon().unwrap();
    assert!(Command::new("kill").args(["-9", &pid.to_string()]).status().unwrap().success());
    until("the connection ends with it", || first.remote.is_closed());
    let second = server.connect();
    assert_ne!(second.remote.hello().unwrap().instance, instance);
}

/// A daemon of an older build is replaced at once when nothing runs in it. With agents running it waits for the
/// user's word, and they resume in the new one. One of a newer build is never replaced.
#[test]
fn an_older_daemon_is_replaced_without_losing_agents() {
    let server = Server::new();
    let starts = server.with_agent();
    drop(server.connect_as(&[], "1.0.0"));
    let desktop = server.connect_as(&[], "1.1.0");
    assert_eq!(desktop.remote.call("status", Value::Null).unwrap()["build"], "1.1.0");
    desktop.remote.call("start_agent", json!({ "task": 1, "agent": 1 })).unwrap();
    until("the agent starts", || lines(&starts) == 1);
    drop(desktop);

    let refused = |args: &[&str], build: &str| -> Value {
        let (mut child, said, _output) = server.attach(args, build);
        assert!(child.wait().unwrap().success());
        serde_json::from_str(said.strip_prefix("DUOLO-ERROR ").unwrap()).unwrap()
    };
    let waiting = refused(&[], "1.2.0");
    assert_eq!(waiting["code"], "hostUpdateWaiting");
    assert_eq!((&waiting["params"]["count"], &waiting["params"]["theirs"]), (&json!("1"), &json!("1.1.0")));
    assert_eq!(refused(&["--replace"], "1.0.0")["code"], "hostIsNewer");

    let updated = server.connect_as(&["--replace"], "1.2.0");
    assert_eq!(updated.remote.call("status", Value::Null).unwrap()["build"], "1.2.0");
    until("the agent resumes", || lines(&starts) == 2 && updated.live() == 1);
}

/// An agent between turns doesn't hold an update back: it resumes in the new daemon. A command in a shell does.
#[test]
fn an_idle_agent_does_not_hold_an_update_back() {
    let server = Server::new();
    let starts = server.with_agent_saying(r"\033]7501;state=idle\007");
    let desktop = server.connect_as(&[], "1.0.0");
    let working = |desktop: &Desktop| desktop.remote.call("status", Value::Null).unwrap()["working"].clone();
    desktop.remote.call("start_agent", json!({ "task": 1, "agent": 1 })).unwrap();
    until("the agent says it is idle", || lines(&starts) == 1 && working(&desktop) == 0);
    let shell = desktop.remote.call("open_shell", json!({ "task": 1 })).unwrap();
    desktop.remote.call("write", json!({ "task": 1, "agent": shell, "data": "sleep 100\r" })).unwrap();
    until("the shell runs a command", || working(&desktop) == 1);
    desktop.remote.call("write", json!({ "task": 1, "agent": shell, "data": "\u{3}" })).unwrap();
    until("the command ended", || working(&desktop) == 0);
    drop(desktop);
    let updated = server.connect_as(&[], "1.1.0");
    assert_eq!(updated.remote.call("status", Value::Null).unwrap()["build"], "1.1.0");
    until("the agent resumes", || lines(&starts) == 2);
}

/// A web server on the host's `localhost`, reached through the connection.
#[test]
fn a_port_on_the_host_is_reached_through_the_connection() {
    use std::io::{Read, Write};
    let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = web.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in web.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 4];
            stream.read_exact(&mut request).unwrap();
            stream.write_all(&[b"hello ", request.as_slice()].concat()).unwrap();
        }
    });
    let server = Server::new();
    let desktop = server.connect();
    desktop.remote.hello().unwrap();
    let near = desktop.remote.forward(0, port).unwrap();
    for word in ["ping", "pong"] {
        let mut browser = std::net::TcpStream::connect(("127.0.0.1", near.port())).unwrap();
        browser.write_all(word.as_bytes()).unwrap();
        let mut answer = String::new();
        browser.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, format!("hello {word}"));
    }
}
