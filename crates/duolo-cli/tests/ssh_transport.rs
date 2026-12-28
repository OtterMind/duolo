//! Both ways to reach an SSH host (docs/design/ssh-host.md) against a real `sshd` of this computer, run as the user on
//! a port of its own with its own keys, config and `known_hosts`: nothing of the user's `~/.ssh` is read or written.
//! Passwords, one-time codes and whole Duolo hosts are tried in containers (crates/duolo-host/tests/remote_host.rs).

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use duolo_ssh::{Answer, Ask, Cancel, Connection, Kind, Mode, Nobody, Question, Request, Target, Transport};

const SSHD: &str = "/usr/sbin/sshd";

struct Server {
    dir: tempfile::TempDir,
    port: u16,
    sshd: Mutex<Child>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let mut sshd = self.sshd.lock().unwrap();
        let _ = sshd.kill();
        let _ = sshd.wait();
    }
}

fn keygen(path: &Path, kind: &str, passphrase: &str) {
    let made = Command::new("ssh-keygen").args(["-q", "-t", kind, "-N", passphrase, "-f"]).arg(path).status().unwrap();
    assert!(made.success());
}

impl Server {
    /// `None` where there is no `sshd` to run.
    fn start() -> Option<Self> {
        if !Path::new(SSHD).exists() {
            eprintln!("skipped: no {SSHD}");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        keygen(&at("host_ed25519"), "ed25519", "");
        keygen(&at("host_ecdsa"), "ecdsa", "");
        keygen(&at("key"), "ed25519", "");
        keygen(&at("key_rsa"), "rsa", "");
        keygen(&at("key_locked"), "ed25519", "open sesame");
        keygen(&at("key_stranger"), "ed25519", "");
        let allowed: String = ["key.pub", "key_rsa.pub", "key_locked.pub"]
            .iter()
            .map(|k| std::fs::read_to_string(at(k)).unwrap())
            .collect();
        std::fs::write(at("authorized_keys"), allowed).unwrap();
        std::fs::set_permissions(at("authorized_keys"), std::fs::Permissions::from_mode(0o600)).unwrap();
        // The port is free when it is chosen; another test's `sshd` may have it by the time this one starts. That one
        // would answer too, so it goes by what this one says.
        for _ in 0..10 {
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let config = format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {0}/host_ed25519\nHostKey {0}/host_ecdsa\n\
                 AuthorizedKeysFile {0}/authorized_keys\nPidFile none\nStrictModes no\nUsePAM no\n\
                 PasswordAuthentication no\nKbdInteractiveAuthentication no\n",
                dir.path().display()
            );
            std::fs::write(at("sshd_config"), config).unwrap();
            let log = std::fs::File::create(at("sshd.log")).unwrap();
            let mut sshd =
                Command::new(SSHD).args(["-D", "-e", "-f"]).arg(at("sshd_config")).stderr(log).spawn().unwrap();
            let said = || std::fs::read_to_string(at("sshd.log")).unwrap_or_default();
            let deadline = Instant::now() + Duration::from_secs(10);
            while !said().contains("Server listening on") && sshd.try_wait().unwrap().is_none() {
                assert!(Instant::now() < deadline, "sshd didn't start: {}", said());
                std::thread::sleep(Duration::from_millis(20));
            }
            if sshd.try_wait().unwrap().is_none() {
                return Some(Self { dir, port, sshd: Mutex::new(sshd) });
            }
            assert!(said().contains("in use"), "sshd didn't start: {}", said());
        }
        panic!("no free port for sshd");
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.at(name)).unwrap_or_default()
    }

    /// A connection to `box`, signing in with `key`; `more` is added to its config.
    fn request(&self, mode: Mode, key: &str, more: &str, ask: Arc<dyn Ask>) -> Request {
        let config = self.at(&format!("config-{}", COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        let text = format!(
            "Host box\n  HostName 127.0.0.1\n  Port {}\n  IdentityFile {}\n  IdentityAgent none\n  {more}\n\
             Host *\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile none\n",
            self.port,
            self.at(key).display(),
            self.at("known_hosts").display(),
        );
        std::fs::write(&config, text).unwrap();
        Request {
            target: Target::parse("box").unwrap(),
            name: "Box".into(),
            mode,
            config: Some(config),
            command: "printf 'hello '; cat; echo oops >&2; exit 7".into(),
            ask,
            cancel: Cancel::default(),
            log: Some(self.at("ssh.log")),
            askpass: Some(env!("CARGO_BIN_EXE_duolo").into()),
        }
    }
}

static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Answers what it was given, in order, and notes the questions.
#[derive(Default)]
struct User {
    answers: Mutex<Vec<&'static str>>,
    asked: Mutex<Vec<Question>>,
}

impl User {
    fn with(answers: &[&'static str]) -> Arc<Self> {
        Arc::new(Self { answers: Mutex::new(answers.iter().rev().copied().collect()), asked: Mutex::default() })
    }

    fn kinds(&self) -> Vec<Kind> {
        self.asked.lock().unwrap().iter().map(|q| q.kind).collect()
    }
}

impl Ask for User {
    fn ask(&self, question: Question, _: &Cancel) -> Answer {
        self.asked.lock().unwrap().push(question);
        self.answers.lock().unwrap().pop().map_or(Answer::Cancelled, |text| Answer::Text(text.to_string()))
    }
}

/// Sends `input` through the command and returns what came back, with the connection's handle.
fn talk(connection: Connection, input: &[u8]) -> (Vec<u8>, duolo_ssh::Handle) {
    let Connection { input: mut to, mut output, handle } = connection;
    let sent = input.to_vec();
    let writer = std::thread::spawn(move || to.write_all(&sent).unwrap());
    let mut heard = Vec::new();
    output.read_to_end(&mut heard).unwrap();
    writer.join().unwrap();
    (heard, handle)
}

/// The error a connection ends with, whenever it shows.
fn failure(request: &Request) -> duolo_core::UserError {
    match duolo_ssh::connect(request) {
        Err(error) => error,
        Ok(connection) => {
            let (heard, handle) = talk(connection, b"");
            assert_eq!(heard, b"", "it connected");
            handle.failure()
        }
    }
}

const BOTH: [(Mode, Transport); 2] = [(Mode::Builtin, Transport::Builtin), (Mode::System, Transport::System)];

/// Several megabytes go there and back whole; the exit code and standard error arrive too.
#[test]
fn carries_a_command_both_ways() {
    let Some(server) = Server::start() else { return };
    let input: Vec<u8> = (0..6_000_000u32).map(|n| (n * 31 % 251) as u8).collect();
    for (mode, transport) in BOTH {
        for key in ["key", "key_rsa"] {
            let user = User::with(&["yes"]);
            let connection = duolo_ssh::connect(&server.request(mode, key, "", user.clone())).unwrap();
            assert_eq!(connection.handle.transport, transport);
            let (heard, handle) = talk(connection, &input);
            assert!(heard.strip_prefix(b"hello ") == Some(&input[..]), "{mode:?} {key}: {} bytes", heard.len());
            assert_eq!(handle.exit_code(), Some(7), "{mode:?}");
            assert!(matches!(handle.failure(), duolo_core::UserError::SshFailed { detail, .. } if detail == "oops"));
        }
    }
    assert!(server.read("ssh.log").contains("oops"));
}

/// A new host is asked about once and remembered for both; one whose key changed is refused by both, with the way out.
#[test]
fn asks_about_new_hosts_and_refuses_changed_ones() {
    let Some(server) = Server::start() else { return };
    for (first, second) in [(Mode::Builtin, Mode::System), (Mode::System, Mode::Builtin)] {
        let _ = std::fs::remove_file(server.at("known_hosts"));
        assert_eq!(failure(&server.request(first, "key", "", Arc::new(Nobody))).code(), "sshSignInNeeded");
        assert_eq!(failure(&server.request(first, "key", "", User::with(&[]))).code(), "cancelled");
        assert_eq!(server.read("known_hosts"), "");
        let user = User::with(&["yes"]);
        talk(duolo_ssh::connect(&server.request(first, "key", "", user.clone())).unwrap(), b"");
        assert_eq!(user.kinds(), [Kind::HostKey], "{first:?}");
        assert!(user.asked.lock().unwrap()[0].detail.contains("SHA256:"));
        let user = User::with(&[]);
        talk(duolo_ssh::connect(&server.request(second, "key", "", user.clone())).unwrap(), b"");
        assert_eq!(user.kinds(), []);
    }
    let known = format!("[127.0.0.1]:{} {}", server.port, server.read("key_stranger.pub"));
    std::fs::write(server.at("known_hosts"), known).unwrap();
    for (mode, _) in BOTH {
        let error = failure(&server.request(mode, "key", "", User::with(&["yes"])));
        let duolo_core::UserError::SshHostKeyChanged { command, .. } = &error else { panic!("{mode:?}: {error:?}") };
        assert!(command.starts_with("ssh-keygen -R"), "{command}");
    }
}

/// The passphrase of a locked key is asked, again after a wrong one; not when the server doesn't take the key.
#[test]
fn asks_for_a_passphrase() {
    let Some(server) = Server::start() else { return };
    for (mode, _) in BOTH {
        let user = User::with(&["wrong", "open sesame"]);
        let request = server.request(mode, "key_locked", "StrictHostKeyChecking no", user.clone());
        let (heard, _) = talk(duolo_ssh::connect(&request).unwrap(), b"there");
        assert_eq!(heard, b"hello there", "{mode:?}");
        assert_eq!(user.kinds(), [Kind::Passphrase, Kind::Passphrase], "{mode:?}");
        assert!(user.asked.lock().unwrap()[0].detail.ends_with("key_locked"));
        let error = failure(&server.request(mode, "key_locked", "StrictHostKeyChecking no", Arc::new(Nobody)));
        assert_eq!(error.code(), "sshSignInNeeded", "{mode:?}");
        let error = failure(&server.request(mode, "key_stranger", "StrictHostKeyChecking no", User::with(&[])));
        assert_eq!(error.code(), "sshRefused", "{mode:?}");
    }
}

/// `duolo ls` shows this computer's tasks also while a server doesn't answer, and says of that one that it doesn't.
#[test]
fn a_silent_server_doesnt_hold_up_the_list() {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("config"), "Host *\n  StrictHostKeyChecking no\n").unwrap();
    let hosts = ["builtin", "system"].map(|mode| {
        let launch = serde_json::json!({ "kind": "ssh", "target": format!("me@127.0.0.1:{port}"), "mode": mode });
        serde_json::json!({ "id": format!("ssh:{mode}"), "name": mode, "launch": launch })
    });
    std::fs::write(home.path().join("hosts.json"), serde_json::json!({ "hosts": hosts }).to_string()).unwrap();
    // Whatever this computer's language is: what it says is checked.
    std::fs::write(home.path().join("settings.json"), r#"{"language":"en"}"#).unwrap();
    let since = std::time::Instant::now();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_duolo"))
        .arg("ls")
        .env("DUOLO_HOME", home.path())
        .env("DUOLO_SSH_CONFIG", home.path().join("config"))
        .output()
        .unwrap();
    let said = [output.stdout, output.stderr].concat();
    let said = String::from_utf8_lossy(&said);
    assert!(since.elapsed() < std::time::Duration::from_secs(25), "took {:?}: {said}", since.elapsed());
    assert_eq!(said.matches("timed out").count(), 2, "{said}");
}

/// `ssh` can lose its connection in the middle of an answer without a word: half of it must not pass for all.
#[test]
fn says_that_the_connection_ended_when_ssh_doesnt() {
    let home = tempfile::tempdir().unwrap();
    let at = |name: &str| home.path().join(name);
    // Runs what it is given, then ends as `ssh` does when it fails.
    std::fs::write(at("ssh"), "#!/bin/sh\nfor command; do :; done\nsh -c \"$command\"\nexit 255\n").unwrap();
    std::fs::set_permissions(at("ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let launch = serde_json::json!({ "kind": "ssh", "target": "box", "mode": "system" });
    let hosts = serde_json::json!({ "hosts": [{ "id": "ssh:box", "name": "box", "launch": launch }] });
    std::fs::write(at("hosts.json"), hosts.to_string()).unwrap();
    let path = std::env::join_paths(
        std::iter::once(home.path().to_path_buf()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["rename", "ssh:box/1", "x"])
        .env("PATH", path.unwrap())
        .env("HOME", home.path())
        .env("DUOLO_HOME", home.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && said.contains("ssh:box"), "{output:?}");
}

/// `duolo diff ssh:box/1 | head -1` ends with `head`, not once the whole diff came over.
#[test]
fn a_diff_nobody_reads_on_ends() {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".duolo/bin").join(duolo_host::rpc::build());
    std::fs::create_dir_all(&bin).unwrap();
    let script = |path: PathBuf, text: &str| {
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    script(home.path().join("ssh"), "#!/bin/sh\nfor command; do :; done\nexec sh -c \"$command\"\n");
    script(bin.join("duolo"), "#!/bin/sh\nexec yes\n");
    let launch = serde_json::json!({ "kind": "ssh", "target": "box", "mode": "system" });
    let hosts = serde_json::json!({ "hosts": [{ "id": "ssh:box", "name": "box", "launch": launch }] });
    std::fs::write(home.path().join("hosts.json"), hosts.to_string()).unwrap();
    let path = std::env::join_paths(
        std::iter::once(home.path().to_path_buf()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    );
    let mut duolo = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["diff", "ssh:box/1"])
        .env("PATH", path.unwrap())
        .env("HOME", home.path())
        .env("DUOLO_HOME", home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = [0; 2];
    let read = duolo.stdout.take().unwrap().read_exact(&mut line);
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        match duolo.try_wait().unwrap() {
            Some(status) => break Some(status),
            None if Instant::now() > deadline => break None,
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if status.is_none() {
        let _ = duolo.kill();
        let _ = duolo.wait();
    }
    read.unwrap();
    assert_eq!(&line, b"y\n");
    assert!(status.expect("still copying").success());
}

/// A config that runs a command of its own at each login doesn't get in the way of Duolo's.
#[test]
fn runs_its_own_command_whatever_the_config_runs() {
    let Some(server) = Server::start() else { return };
    for (mode, _) in BOTH {
        let more = "StrictHostKeyChecking no\n  RemoteCommand tmux new -A";
        let request = server.request(mode, "key", more, User::with(&[]));
        let (heard, handle) = talk(duolo_ssh::connect(&request).unwrap(), b"there");
        assert_eq!(heard, b"hello there", "{mode:?}: {:?}", handle.failure());
    }
}

/// Which client a host takes by itself, and that a jump host works through the system's.
#[test]
fn chooses_by_the_config() {
    let Some(server) = Server::start() else { return };
    let transport = |more: &str| {
        let request =
            server.request(Mode::Auto, "key", &format!("StrictHostKeyChecking no\n  {more}"), User::with(&[]));
        let connection = duolo_ssh::connect(&request).unwrap();
        let transport = connection.handle.transport;
        let (heard, handle) = talk(connection, b"there");
        assert_eq!(heard, b"hello there", "{more}: {:?}", handle.failure());
        transport
    };
    assert_eq!(transport(""), Transport::Builtin);
    let jump = format!("ProxyCommand nc 127.0.0.1 {}", server.port);
    assert_eq!(transport(&jump), Transport::System);
    assert_eq!(transport("ForwardAgent yes"), Transport::System);
    // Nothing in common with the built-in client: the system's is tried too.
    assert_eq!(transport("PreferredAuthentications publickey"), Transport::System);
}

#[test]
fn tells_an_unreachable_host_and_ends_when_told() {
    let Some(server) = Server::start() else { return };
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    for (mode, _) in BOTH {
        let mut request = server.request(mode, "key", "StrictHostKeyChecking no", Arc::new(Nobody));
        request.target.port = Some(closed);
        assert_eq!(failure(&request).code(), "sshUnreachable", "{mode:?}");

        // Ending a connection ends a read that waits.
        let mut request = server.request(mode, "key", "StrictHostKeyChecking no", Arc::new(Nobody));
        request.command = "echo up; exec sleep 60".into();
        let Connection { input: _input, mut output, handle } = duolo_ssh::connect(&request).unwrap();
        let mut up = [0; 3];
        output.read_exact(&mut up).unwrap();
        let ending = handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            ending.end();
        });
        let began = Instant::now();
        assert_eq!(output.read_to_end(&mut Vec::new()).unwrap(), 0);
        assert!(began.elapsed() < Duration::from_secs(5), "{mode:?}");
    }
    // A server that takes the connection and says nothing, given up by the user.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    for (mode, _) in BOTH {
        let mut request = server.request(mode, "key", "", User::with(&[]));
        request.target.port = Some(silent.local_addr().unwrap().port());
        let cancel = request.cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            cancel.cancel();
        });
        let began = Instant::now();
        failure(&request);
        assert!(began.elapsed() < Duration::from_secs(5), "{mode:?}");
    }
}

/// An `ssh-agent` ended with the test, also when that fails.
struct Agent(Child);

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Keys only the agent holds, among them more than the config names.
#[test]
fn signs_in_with_the_agents_keys() {
    let Some(server) = Server::start() else { return };
    let socket = server.at("agent");
    let agent = Command::new("ssh-agent").arg("-D").arg("-a").arg(&socket).stdout(Stdio::null()).spawn().unwrap();
    let _agent = Agent(agent);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !socket.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    for key in ["key_stranger", "key_rsa"] {
        let added = Command::new("ssh-add").arg("-q").arg(server.at(key)).env("SSH_AUTH_SOCK", &socket).status();
        assert!(added.unwrap().success());
    }
    // Private halves the agent alone has, as with a password manager: the config names the key by its public half.
    std::fs::remove_file(server.at("key_rsa")).unwrap();
    let only = "StrictHostKeyChecking no\n  IdentitiesOnly yes";
    let named = [("no_such_key", "StrictHostKeyChecking no"), ("key_rsa", only), ("key_rsa.pub", only)];
    for ((mode, _), (key, more)) in BOTH.into_iter().flat_map(|both| named.map(|named| (both, named))) {
        let mut request = server.request(mode, key, more, Arc::new(Nobody));
        let config = request.config.take().unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, text.replace("IdentityAgent none", &format!("IdentityAgent {}", socket.display())))
            .unwrap();
        request.config = Some(config);
        let (heard, handle) = talk(duolo_ssh::connect(&request).unwrap(), b"there");
        assert_eq!(heard, b"hello there", "{mode:?} {key}: {:?}", handle.failure());
    }
}
