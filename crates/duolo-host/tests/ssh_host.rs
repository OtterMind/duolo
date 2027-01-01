//! A server over SSH end to end, as the desktop uses one (docs/design/ssh-host.md): signing in, installing the Linux
//! `duolo` over the same connection, its agents going on while nobody is connected, and connections that drop.
//!
//! Ignored by default: they need a container with an `sshd` (scripts/ci/ssh-host-containers.sh sets it up). They change
//! what runs in it, so they run one at a time.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_ssh::{Answer, Kind, Mode};
use serde_json::{json, Value};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't set (see scripts/ci/ssh-host-containers.sh)"))
}

/// Runs `script` as root in the container; as `root` of the SSH config when no container is named, for computers
/// without docker (Windows).
fn root(script: &str) -> String {
    let mut command = match std::env::var("DUOLO_TEST_SSH_CONTAINER") {
        Ok(container) => {
            let mut docker = Command::new("docker");
            docker.args(["exec", &container, "sh", "-c"]);
            docker
        }
        Err(_) => {
            let mut ssh = Command::new("ssh");
            ssh.args(["-F", &env("DUOLO_SSH_CONFIG"), "root"]);
            ssh
        }
    };
    let output = command.arg(script).output().unwrap();
    assert!(output.status.success(), "{script}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The commands running in the container.
fn running(what: &str) -> usize {
    let script = r#"for p in /proc/[0-9]*; do tr '\0' ' ' < "$p/cmdline" 2>/dev/null; echo; done"#;
    root(script).lines().filter(|l| l.contains(what) && !l.contains("/proc/")).count()
}

/// Ends every connection to the container's `sshd`, as a network that goes away does.
fn drop_connections() {
    root(
        r#"for p in /proc/[0-9]*; do case "$(tr '\0' ' ' < $p/cmdline 2>/dev/null)" in "sshd: root"*|"sshd-session: root"*) ;; "sshd: "*@*|"sshd-session: "*@*) kill -9 "${p#/proc/}";; esac; done; true"#,
    );
}

/// A server nothing was installed on yet, without a daemon of the scenario before.
fn fresh() {
    root(
        r#"for p in /proc/[0-9]*; do case "$(tr '\0' ' ' < $p/cmdline 2>/dev/null)" in /home/*"duolo serve"*) kill -9 "${p#/proc/}";; esac; done
           rm -rf /home/*/.duolo /home/*/work; true"#,
    );
}

struct Desktop {
    hosts: Arc<Hosts>,
    events: mpsc::Receiver<Event>,
    asked: Arc<Mutex<Vec<Kind>>>,
    id: String,
    _dir: tempfile::TempDir,
}

impl Desktop {
    /// Connects as `target` of the config the script wrote, answering what is asked with `password`.
    fn connect(target: &str, mode: Mode, password: &'static str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (tx, events) = mpsc::channel();
        let hosts = Hosts::new(duolo_core::Paths::at(dir.path().join("desktop")), move |event| {
            let _ = tx.send(event);
        });
        let asked: Arc<Mutex<Vec<Kind>>> = Arc::default();
        let kinds = asked.clone();
        hosts.set_ask(Arc::new(move |_, question, _| {
            kinds.lock().unwrap().push(question.kind);
            match password {
                "" => Answer::Cancelled,
                password => Answer::Text(password.to_string()),
            }
        }));
        let desktop = Self { hosts, events, asked, id: format!("ssh:{target}"), _dir: dir };
        desktop.hosts.connect(desktop.entry(mode));
        desktop
    }

    fn entry(&self, mode: Mode) -> HostEntry {
        let target = self.id.trim_start_matches("ssh:").to_string();
        HostEntry { id: self.id.clone(), name: target.clone(), launch: Launch::Ssh { target, mode } }
    }

    fn status(&self) -> Status {
        self.hosts.list().into_iter().find(|(e, _)| e.id == self.id).map(|(_, s)| s).unwrap()
    }

    fn until(&self, what: &str, done: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let status = self.status();
            if done(&status) {
                return status;
            }
            assert!(Instant::now() < deadline, "not {what}: {status:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn connected(&self) {
        let status = self.until("connected", |s| matches!(s, Status::Connected { .. } | Status::Failed { .. }));
        assert!(matches!(&status, Status::Connected { os, .. } if os == "linux"), "{status:?}");
    }

    fn error(&self) -> String {
        match self.until("failed", |s| matches!(s, Status::Failed { .. })) {
            Status::Failed { error } => error.code().to_string(),
            _ => unreachable!(),
        }
    }

    fn call(&self, method: &str, params: Value) -> Value {
        self.hosts.call(&self.id, method, params).unwrap_or_else(|err| panic!("{method}: {err:?}"))
    }

    fn disconnect(&self) {
        self.hosts.disconnect_all(Duration::from_secs(10));
    }

    /// What the terminal prints until `want` shows.
    fn printed(&self, agent: u64, want: &str) -> String {
        use base64::Engine as _;
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut bytes = Vec::new();
        while !String::from_utf8_lossy(&bytes).contains(want) {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = self.events.recv_timeout(left) else { break };
            if let Event::Notify { method, params, .. } = event {
                if method == "terminal" && params["agent"] == agent {
                    let data = params["data"].as_str().unwrap_or_default();
                    bytes.extend(base64::engine::general_purpose::STANDARD.decode(data).unwrap_or_default());
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn attach(&self, agent: u64) {
        self.call("resize", json!({ "task": 1, "agent": agent, "rows": 40, "cols": 120 }));
        self.call("attach", json!({ "task": 1, "agent": agent, "session": null }));
    }

    fn write(&self, agent: u64, text: &str) {
        self.call("write", json!({ "task": 1, "agent": agent, "data": text }));
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let text = std::fs::read_to_string(self.hosts.log_path(&self.id)).unwrap_or_default();
        eprintln!("--- log of {} ---\n{text}---", self.id);
    }
}

/// A task with a folder, for terminals; before the server's daemon starts.
fn with_task() {
    let state = json!({
        "projects": [{ "id": "work", "name": "work", "root": "/home/dev/work" }],
        "tasks": [{
            "id": 1, "project": "work", "title": "T", "prompt": "", "branch": "duolo/1-t", "base": "main",
            "worktree": "/home/dev/work/wt1", "created_at": 1, "agents": [], "reviewer": "shell"
        }],
        "next_task_id": 2
    });
    root(&format!(
        "mkdir -p /home/dev/.duolo /home/dev/work/wt1 && echo '{state}' > /home/dev/.duolo/state.json && \
         chown -R dev: /home/dev/.duolo /home/dev/work"
    ));
}

const PASSWORD: &str = "hunter2";

/// With a password typed once: installs, serves, and keeps its terminals while nobody is connected.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_keeps_agents_while_nobody_is_connected() {
    fresh();
    with_task();
    let desktop = Desktop::connect("pass", Mode::Auto, PASSWORD);
    desktop.connected();
    let asked = desktop.asked.lock().unwrap().clone();
    assert_eq!(
        asked.iter().filter(|k| **k != Kind::HostKey).count(),
        1,
        "one password for installing and all: {asked:?}"
    );
    let document = desktop.call("fetch_document", json!({ "folder": "/home/dev/work", "path": "../.profile" }));
    assert_eq!(document[0], ".profile");
    assert!(document[1].as_str().is_some_and(|data| !data.is_empty()));
    // The side panel's view of a file there, and its version while it is open.
    root("echo '# Hello' > /home/dev/work/wt1/notes.md");
    let file = json!({ "path": "notes.md", "worktree": "/home/dev/work/wt1" });
    let seen = desktop.call("view_document", file.clone());
    assert_eq!((&seen["path"], &seen["preview"]), (&json!("notes.md"), &json!("markdown")));
    // Its lines, joined: without the end of the last one.
    assert_eq!(seen["text"]["content"], "# Hello");
    assert_eq!(desktop.call("document_version", file), seen["version"]);
    let agent = desktop.call("open_shell", json!({ "task": 1 })).as_u64().unwrap();
    desktop.attach(agent);
    desktop.write(agent, "n=0; while sleep 0.2; do n=$((n+1)); echo count-$n-; done\r");
    assert!(desktop.printed(agent, "count-3-").contains("count-3-"));
    desktop.disconnect();
    assert_eq!(desktop.status(), Status::Stopped);
    drop(desktop);
    assert!(running("duolo serve --daemon") >= 1);
    std::thread::sleep(Duration::from_secs(2));

    let desktop = Desktop::connect("key", Mode::System, "");
    desktop.connected();
    desktop.attach(agent);
    let screen = desktop.printed(agent, "count-12-");
    assert!(screen.contains("count-12-"), "it went on counting: {screen:?}");
    // All of them are ended when asked to.
    desktop.hosts.shut_down(&desktop.id, Duration::from_secs(20)).unwrap();
    assert_eq!(desktop.status(), Status::Stopped);
    let deadline = Instant::now() + Duration::from_secs(10);
    while running("duolo serve") > 0 {
        assert!(Instant::now() < deadline, "still serving");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The connection goes away under a command: it is connected again by itself, the command ran once and its answer
/// arrives, and the terminal goes on.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_recovers_from_a_dropped_connection() {
    for mode in [Mode::Builtin, Mode::System] {
        fresh();
        with_task();
        let desktop = Desktop::connect("key", mode, "");
        desktop.connected();
        let agent = desktop.call("open_shell", json!({ "task": 1 })).as_u64().unwrap();
        desktop.attach(agent);
        let before = desktop.call("snapshot", Value::Null);
        let shells = |snapshot: &Value| {
            let agents = snapshot["projects"][0]["tasks"][0]["agents"].as_array().cloned().unwrap_or_default();
            agents.iter().filter(|a| a["role"] == "shell").count()
        };
        let (hosts, id) = (desktop.hosts.clone(), desktop.id.clone());
        let caller = std::thread::spawn(move || {
            let mut opened = 0;
            let deadline = Instant::now() + Duration::from_secs(6);
            while Instant::now() < deadline {
                match hosts.call(&id, "open_shell", json!({ "task": 1 })) {
                    Ok(_) => opened += 1,
                    // Not sent: there was no connection.
                    Err(err) => assert_eq!(err.code(), "hostNotConnected", "{mode:?}: {err:?}"),
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            opened
        });
        std::thread::sleep(Duration::from_secs(1));
        drop_connections();
        desktop.until("dropped", |s| !matches!(s, Status::Connected { .. }));
        desktop.until("connected again", |s| matches!(s, Status::Connected { .. }));
        let opened = caller.join().unwrap();
        let after = desktop.call("snapshot", Value::Null);
        assert_eq!(shells(&before), 1);
        assert_eq!(shells(&after), 1 + opened, "{mode:?}: each command ran once");
        desktop.attach(agent);
        desktop.write(agent, "echo still-$((40+2))\r");
        assert!(desktop.printed(agent, "still-42").contains("still-42"), "{mode:?}");
        desktop.disconnect();
    }
}

/// Stops or goes on with the server's side of every connection: a network that carries nothing for a while.
fn signal_connections(signal: &str) {
    root(&format!(
        r#"for p in /proc/[0-9]*; do case "$(tr '\0' ' ' < $p/cmdline 2>/dev/null)" in "sshd: "*@*|"sshd-session: "*@*) kill -{signal} "${{p#/proc/}}";; esac; done; true"#
    ));
}

/// What is typed while the network hangs, and then while the connection is gone, arrives once, whole and in order.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_keeps_what_is_typed_in_order() {
    fresh();
    with_task();
    let desktop = Desktop::connect("key", Mode::Builtin, "");
    desktop.connected();
    let agent = desktop.call("open_shell", json!({ "task": 1 })).as_u64().unwrap();
    desktop.attach(agent);
    desktop.write(agent, "stty -echo; echo rea''dy; cat > typed\r");
    assert!(desktop.printed(agent, "ready").contains("ready"));
    let text: String = (0..60).map(|n| char::from(b'A' + (n % 58) as u8)).collect();
    signal_connections("STOP");
    // One call at a time with whatever was typed meanwhile, as the UI sends it (`hosts.ts`).
    let (keys, typed) = mpsc::channel::<char>();
    let (hosts, id) = (desktop.hosts.clone(), desktop.id.clone());
    let lane = std::thread::spawn(move || {
        while let Ok(first) = typed.recv() {
            let data: String = std::iter::once(first).chain(typed.try_iter()).collect();
            hosts.call(&id, "write", json!({ "task": 1, "agent": agent, "data": data })).unwrap();
        }
    });
    for (n, key) in text.chars().enumerate() {
        keys.send(key).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        if n == 20 {
            drop_connections();
        }
    }
    drop(keys);
    lane.join().unwrap();
    desktop.write(agent, "\r\u{4}");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(root("cat /home/dev/work/wt1/typed").trim(), text);
}

/// `duolo` on this computer shows the server's tasks and drives them, over connections of its own.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_command_line_drives_tasks() {
    fresh();
    with_task();
    let home = tempfile::tempdir().unwrap();
    let hosts = json!({ "hosts": [{ "id": "ssh:key", "name": "key", "launch": { "kind": "ssh", "target": "key" } }] });
    std::fs::write(home.path().join("hosts.json"), hosts.to_string()).unwrap();
    std::fs::write(home.path().join("settings.json"), r#"{"language": "en"}"#).unwrap();
    let duolo = |args: &[&str]| {
        let output = Command::new(env("DUOLO_TEST_CLI")).args(args).env("DUOLO_HOME", home.path()).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        (output.status.success(), text)
    };
    let (ok, text) = duolo(&["rename", "ssh:key/1", "x"]);
    assert!(!ok && text.contains("ssh:key") && text.contains("Remote hosts"), "nothing installed yet: {text}");
    let desktop = Desktop::connect("key", Mode::Auto, "");
    desktop.connected();
    let (ok, text) = duolo(&["rename", "ssh:key/1", "It's", "$HOME", "\"now\""]);
    assert!(ok, "{text}");
    let (ok, text) = duolo(&["status", "--json"]);
    let status: Value = serde_json::from_str(&text).unwrap_or_else(|err| panic!("{err}: {text}"));
    assert!(ok && status["unreachable_hosts"].is_null(), "{text}");
    let task = &status["projects"][0]["tasks"][0];
    assert_eq!((&task["id"], &task["title"]), (&json!("ssh:key/1"), &json!("It's $HOME \"now\"")));
    desktop.disconnect();
    // A connection that goes away in the middle of an answer says so: half of it must not pass for all.
    root(
        r#"cd /home/dev/.duolo/bin/*/ && mv duolo whole && printf '#!/bin/sh\necho half; sleep 60\n' > duolo && chmod 755 duolo"#,
    );
    for mode in ["builtin", "system"] {
        let launch = json!({ "kind": "ssh", "target": "key", "mode": mode });
        let hosts = json!({ "hosts": [{ "id": "ssh:key", "name": "key", "launch": launch }] });
        std::fs::write(home.path().join("hosts.json"), hosts.to_string()).unwrap();
        let dropping = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(3));
            drop_connections();
        });
        let output = Command::new(env("DUOLO_TEST_CLI"))
            .args(["rename", "ssh:key/1", "y"])
            .env("DUOLO_HOME", home.path())
            .output()
            .unwrap();
        dropping.join().unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && output.stdout.starts_with(b"half"), "{mode}: {output:?}");
        assert!(said.lines().any(|l| !l.is_empty() && l != "to dev"), "{mode}: nothing said: {said:?}");
    }
}

/// Two computers don't take a server from each other forever: the first is told, and stays disconnected.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_second_desktop_takes_over() {
    fresh();
    let first = Desktop::connect("key", Mode::Auto, "");
    first.connected();
    let second = Desktop::connect("key", Mode::Auto, "");
    second.connected();
    assert_eq!(first.error(), "hostReplaced");
    std::thread::sleep(Duration::from_secs(4));
    assert!(matches!(second.status(), Status::Connected { .. }));
    assert_eq!(first.error(), "hostReplaced");
    second.disconnect();
}

/// A port on the server's `localhost` opens here, also after the connection dropped and came back.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_forwards_ports() {
    fresh();
    let desktop = Desktop::connect("key", Mode::Auto, "");
    desktop.connected();
    let near = desktop.hosts.forward(&desktop.id, 22).unwrap();
    assert_eq!(desktop.hosts.forwards(&desktop.id), [(22, near)]);
    let banner = || {
        let mut socket = TcpStream::connect(("127.0.0.1", near)).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut said = [0; 8];
        socket.read_exact(&mut said).unwrap();
        socket.write_all(b"SSH-2.0-test\r\n").unwrap();
        String::from_utf8_lossy(&said).into_owned()
    };
    assert_eq!(banner(), "SSH-2.0-");
    drop_connections();
    desktop.until("dropped", |s| !matches!(s, Status::Connected { .. }));
    desktop.until("connected again", |s| matches!(s, Status::Connected { .. }));
    assert_eq!(banner(), "SSH-2.0-");
    desktop.hosts.end_forward(&desktop.id, 22);
    std::thread::sleep(Duration::from_millis(300));
    assert!(TcpStream::connect(("127.0.0.1", near)).is_err());
    desktop.disconnect();
}

/// Through another server first, and as users whose shell isn't `sh` or whose login prints a greeting.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_reaches_unusual_servers() {
    for target in ["jump", "csh", "fish"] {
        fresh();
        let desktop = Desktop::connect(target, Mode::Auto, "");
        desktop.connected();
        let home = desktop.call("projects_home", Value::Null);
        assert!(home.as_str().is_some_and(|h| h.starts_with('/')), "{target}: {home}");
        desktop.disconnect();
    }
}

/// A password, and then what the server asks on top of it.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_signs_in_in_two_steps() {
    fresh();
    let desktop = Desktop::connect("both", Mode::Builtin, PASSWORD);
    desktop.connected();
    let asked = desktop.asked.lock().unwrap().clone();
    assert_eq!(asked, [Kind::Password, Kind::Code]);
    desktop.disconnect();
}

/// What can't work says why, and isn't tried over and over: a wrong password least of all, which locks accounts.
#[test]
#[ignore = "needs a container; run by scripts/ci/ssh-host-containers.sh"]
fn ssh_says_why_it_failed() {
    fresh();
    for (password, code) in [("wrong", "sshRefused"), ("", "cancelled")] {
        let desktop = Desktop::connect("pass", Mode::Builtin, password);
        assert_eq!(desktop.error(), code);
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(desktop.error(), code, "not tried again");
        assert_eq!(running("duolo"), 0);
    }
}

/// A server Duolo can't run on (musl-based Alpine) is refused before anything is sent.
#[test]
#[ignore = "needs an Alpine container; run by scripts/ci/ssh-host-containers.sh"]
fn unsupported_server_is_refused_with_a_reason() {
    let desktop = Desktop::connect("alpine", Mode::Auto, "");
    assert_eq!(desktop.error(), "wslNoGlibc");
}
