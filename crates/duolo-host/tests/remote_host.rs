//! A remote host end to end, as the desktop runs one in WSL: install the Linux `duolo` from a release archive, start
//! `duolo serve --stdio` in it, drive it, and check what is left running. Each scenario guards against a failure
//! users of other tools reported (docs/design/wsl-host-tests.md).
//!
//! Ignored by default: they need a Linux `duolo` archive and somewhere to run it. CI runs them (scripts/ci/) in
//! fresh containers, with `docker exec` in place of `wsl.exe` (`container_*`), and on Windows in real WSL 1 and
//! WSL 2 distros (`wsl_*`), and checks that every one of them ran.

use std::collections::BTreeMap;
use std::io::BufReader;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use duolo_host::client::Remote;
use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_host::wsl::{self, Shell};
use serde_json::{json, Value};

/// Step by step, with the time since the start, so a CI log shows where it got to and how long each part took.
struct Log(Instant);

impl Log {
    fn new(scenario: &str) -> Self {
        eprintln!("=== {scenario}");
        Self(Instant::now())
    }

    fn step(&self, what: impl std::fmt::Display) {
        eprintln!("[{:>7.2}s] {what}", self.0.elapsed().as_secs_f64());
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't set (see scripts/ci/)"))
}

fn build() -> &'static str {
    duolo_host::rpc::build()
}

/// Where the host runs: a container or a WSL distro, and how to get a shell in it.
struct Target {
    name: String,
    shell: Shell,
    /// The distro, for WSL: the host is then started as the desktop starts it (`Launch::Wsl`).
    distro: Option<String>,
}

impl Target {
    fn container(container: &str, user: Option<&str>) -> Self {
        let mut args = vec!["exec".to_string(), "-i".to_string()];
        if let Some(user) = user {
            args.extend(["-u".to_string(), user.to_string()]);
        }
        args.extend([container, "/bin/sh", "-c"].map(String::from));
        let name = format!("{container}{}", user.map(|u| format!(" as {u}")).unwrap_or_default());
        Self { name, shell: Shell { program: "docker".into(), args, env: Vec::new() }, distro: None }
    }

    #[cfg(windows)]
    fn wsl(distro: &str) -> Self {
        let shell = Shell::wsl(duolo_host::hosts::wsl_exe().unwrap(), distro);
        Self { name: distro.to_string(), shell, distro: Some(distro.to_string()) }
    }

    /// A shell as root, for setting the target up.
    #[cfg(windows)]
    fn root(&self) -> Shell {
        let mut shell = self.shell.clone();
        shell.args.splice(2..2, ["-u".to_string(), "root".to_string()]);
        shell
    }

    /// The command line that starts `duolo serve` in the target: the same script `wsl.exe` is given.
    fn serve_command(&self) -> (String, Vec<String>) {
        let script = wsl::serve_args(&self.name, build(), "test").pop().unwrap();
        let mut args = self.shell.args.clone();
        args.push(script);
        (self.shell.program.display().to_string(), args)
    }

    fn launch(&self) -> Launch {
        match &self.distro {
            Some(distro) => Launch::Wsl { distro: distro.clone() },
            None => {
                let (program, args) = self.serve_command();
                let env = self.shell.env.iter().cloned().collect::<BTreeMap<_, _>>();
                Launch::Command { program, args, env }
            }
        }
    }

    /// Runs `script` in the target, again when WSL met an error that goes away by itself (as the desktop does):
    /// on WSL 1 runners `wsl.exe` now and then answers "Element not found." instead of running it, and that
    /// message (in UTF-16) was taken for the script's output. A script that fails stops the test there.
    fn run(&self, script: &str) -> String {
        self.run_with(&self.shell, script, &[])
    }

    fn run_with(&self, shell: &Shell, script: &str, input: &[u8]) -> String {
        let output = wsl::run_patiently(shell, script, input).unwrap_or_else(|err| panic!("{script}: {err}"));
        assert!(
            output.status.success(),
            "{script}: {}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The `duolo serve` processes running in the target.
    fn serving(&self) -> Vec<String> {
        let script = r#"for p in /proc/[0-9]*; do tr '\0' ' ' < "$p/cmdline" 2>/dev/null; echo; done"#;
        self.run(script).lines().filter(|l| l.contains("duolo serve --stdio")).map(String::from).collect()
    }

    /// No `duolo serve` is left a few seconds after it was told to go, its agents with it (Orca #19316).
    fn nothing_left(&self, log: &Log, within: Duration) {
        let deadline = Instant::now() + within;
        loop {
            let left = self.serving();
            if left.is_empty() {
                log.step("nothing left running");
                return;
            }
            assert!(Instant::now() < deadline, "still running after {within:?}: {left:?}");
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Installs this build from `DUOLO_TEST_ARCHIVE`, or finds it installed.
    fn install(&self, log: &Log) {
        let archive = env("DUOLO_TEST_ARCHIVE");
        let started = Instant::now();
        wsl::ensure_installed(&self.name, build(), &self.shell, |file| {
            log.step(format_args!("{} asks for {file}", self.name));
            Ok(std::fs::read(&archive)?)
        })
        .unwrap_or_else(|err| panic!("install in {} failed: {err}", self.name));
        log.step(format_args!(
            "duolo {} installed in {} ({:.2}s)",
            build(),
            self.name,
            started.elapsed().as_secs_f64()
        ));
    }
}

/// The desktop's connections, and their events.
struct Desktop {
    hosts: Arc<Hosts>,
    events: mpsc::Receiver<Event>,
    _dir: tempfile::TempDir,
}

const ID: &str = "remote";

impl Desktop {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (tx, events) = mpsc::channel();
        let hosts = Hosts::new(duolo_core::Paths::at(dir.path().join("desktop")), move |event| {
            let _ = tx.send(event);
        });
        Self { hosts, events, _dir: dir }
    }

    fn connect(&self, target: &Target) {
        self.hosts.connect(HostEntry { id: ID.into(), name: target.name.clone(), launch: target.launch() });
    }

    fn status(&self) -> Option<Status> {
        self.hosts.list().into_iter().find(|(e, _)| e.id == ID).map(|(_, s)| s)
    }

    /// The host's status once `done` accepts it.
    fn until(&self, log: &Log, timeout: Duration, done: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + timeout;
        let mut last = None;
        loop {
            let status = self.status();
            if status != last {
                log.step(format_args!("status: {status:?}"));
                last = status.clone();
            }
            if let Some(status) = status.filter(|s| done(s)) {
                return status;
            }
            assert!(Instant::now() < deadline, "no such status within {timeout:?}; now {last:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn connected(&self, log: &Log) {
        let started = Instant::now();
        let status = self
            .until(log, Duration::from_secs(120), |s| matches!(s, Status::Connected { .. } | Status::Failed { .. }));
        assert!(matches!(&status, Status::Connected { os, .. } if os == "linux"), "{status:?}");
        log.step(format_args!("connected in {:.2}s", started.elapsed().as_secs_f64()));
    }

    fn call(&self, method: &str, params: Value) -> Value {
        self.hosts.call(ID, method, params).unwrap_or_else(|err| panic!("{method}: {err}"))
    }

    fn disconnect(&self, log: &Log) {
        let started = Instant::now();
        self.hosts.disconnect_all(Duration::from_secs(20));
        log.step(format_args!("disconnected in {:.2}s", started.elapsed().as_secs_f64()));
        assert_eq!(self.status(), Some(Status::Stopped));
    }
}

/// Whatever happens, the host's own messages end up in the CI log.
struct ShowLog(std::path::PathBuf);

impl Drop for ShowLog {
    fn drop(&mut self) {
        let text = std::fs::read_to_string(&self.0).unwrap_or_default();
        eprintln!("--- host log ---\n{text}--- end of host log ---");
    }
}

/// Install, connect, run commands, get pushed snapshots, then disconnect with nothing left.
fn installs_and_serves(target: &Target) {
    let log = Log::new(&format!("installs and serves in {}", target.name));
    target.install(&log);
    // A second time it is found installed and not downloaded again.
    wsl::ensure_installed(&target.name, build(), &target.shell, |_| panic!("installed twice")).unwrap();
    let desktop = Desktop::new();
    let _show = ShowLog(desktop.hosts.log_path(ID));
    desktop.connect(target);
    desktop.connected(&log);

    let home = desktop.call("projects_home", Value::Null);
    log.step(format_args!("projects_home: {home}"));
    assert!(home.as_str().is_some_and(|h| h.starts_with('/') && !h.contains('\\')), "{home}");

    // A folder whose name has spaces and other scripts, as people name them.
    let folder = target.run(r#"d="$HOME/duolo e2e/项目 with space"; mkdir -p "$d"; printf %s "$d""#);
    let project = desktop.call("add_project", json!({ "path": folder }));
    log.step(format_args!("add_project {folder}: {project}"));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let pushed = desktop.events.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        if let Event::Notify { method, params, .. } = pushed.expect("no snapshot with the project was pushed") {
            let projects = params["projects"].as_array().cloned().unwrap_or_default();
            if method == "snapshot" {
                if let Some(p) = projects.iter().find(|p| p["id"] == project) {
                    assert_eq!(p["name"], "项目 with space");
                    break;
                }
            }
        }
    }
    log.step("the host pushed a snapshot with it");

    // A file pasted from the desktop's clipboard arrives in the target, where the agent can read it.
    let bytes: Vec<u8> = (0..=255u8).cycle().take(300_000).collect();
    let data = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    };
    let saved = desktop.call("save_paste", json!({ "name": "截图 1.png", "data": data }));
    let saved = saved.as_str().unwrap().to_string();
    log.step(format_args!("pasted file saved as {saved}"));
    assert!(saved.starts_with('/') && saved.ends_with("截图 1.png"), "{saved}");
    let size = target.run(&format!("wc -c < '{}'", saved.replace('\'', r"'\''")));
    assert_eq!(size.trim(), bytes.len().to_string());

    // Errors come back as Duolo's own, which the UI words in the user's language.
    let err = desktop.hosts.call(ID, "rename_task", json!({ "task": 4242, "title": "x" })).unwrap_err();
    assert_ne!(err.code(), "internal", "{err}");

    // One connection carries every call: no process per call (Orca #53572, #20497).
    let mut times: Vec<Duration> = (0..200)
        .map(|_| {
            let started = Instant::now();
            desktop.call("projects_home", Value::Null);
            started.elapsed()
        })
        .collect();
    times.sort();
    let (p50, p95) = (times[100], times[190]);
    log.step(format_args!("200 calls in a row: p50 {p50:?}, p95 {p95:?}, max {:?}", times[199]));
    assert!(p95 < Duration::from_millis(250), "p95 {p95:?}");
    let started = Instant::now();
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let hosts = desktop.hosts.clone();
            std::thread::spawn(move || (0..25).all(|_| hosts.call(ID, "projects_home", Value::Null).is_ok()))
        })
        .collect();
    assert!(threads.into_iter().all(|t| t.join().unwrap()));
    log.step(format_args!("200 calls from 8 threads in {:?}", started.elapsed()));

    desktop.disconnect(&log);
    target.nothing_left(&log, Duration::from_secs(15));
}

/// Connecting again replaces the old host: only one `duolo serve` runs (T3 #19735: an old server survived and
/// blocked the reconnect; T3 #26200: its port was still taken).
fn reconnect_keeps_one_host(target: &Target) {
    let log = Log::new(&format!("reconnect keeps one host in {}", target.name));
    target.install(&log);
    let desktop = Desktop::new();
    let _show = ShowLog(desktop.hosts.log_path(ID));
    desktop.connect(target);
    desktop.connected(&log);
    desktop.connect(target);
    desktop.connected(&log);
    let deadline = Instant::now() + Duration::from_secs(15);
    while target.serving().len() > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
    }
    let serving = target.serving();
    log.step(format_args!("serving after the reconnect: {serving:?}"));
    assert_eq!(serving.len(), 1, "{serving:?}");
    desktop.call("projects_home", Value::Null);
    desktop.disconnect(&log);
    target.nothing_left(&log, Duration::from_secs(15));
}

/// The desktop crashes: its end of the pipe goes away without a word, and `duolo serve` ends by itself (Orca
/// #19316: only `wsl.exe` was ended and the Linux side kept running).
fn desktop_crash_ends_the_host(target: &Target) {
    let log = Log::new(&format!("a desktop crash ends the host in {}", target.name));
    target.install(&log);
    let (program, args) = target.serve_command();
    let mut child = duolo_core::process::command(&program)
        .args(&args)
        .envs(target.shell.env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .unwrap();
    let remote =
        Remote::start(BufReader::new(child.stdout.take().unwrap()), child.stdin.take().unwrap(), |_, _| {}, || {});
    let hello = remote.hello().unwrap();
    log.step(format_args!("hello: {hello:?}"));
    assert_eq!(target.serving().len(), 1);
    // Only the launcher (`wsl.exe`, `docker exec`) is ended, as when the desktop process dies.
    child.kill().unwrap();
    let _ = child.wait();
    drop(remote);
    log.step("the launcher is gone");
    target.nothing_left(&log, Duration::from_secs(20));
}

/// A project and a task with a folder in the target's own state, before its host starts: a place for terminals.
fn terminal_task(target: &Target) {
    let home = target.run("printf %s \"$HOME\"");
    let folder = format!("{home}/duolo-term-e2e");
    target.run(&format!("mkdir -p '{folder}/wt1'"));
    let state = json!({
        "projects": [{ "id": "term", "name": "term", "root": folder }],
        "tasks": [{
            "id": 1, "project": "term", "title": "Terminal", "prompt": "", "branch": "duolo/1-t", "base": "main",
            "worktree": format!("{folder}/wt1"), "created_at": 1, "agents": [], "reviewer": "shell"
        }],
        "next_task_id": 2
    });
    target.run_with(
        &target.shell,
        r#"mkdir -p "$HOME/.duolo" && cat > "$HOME/.duolo/state.json""#,
        state.to_string().as_bytes(),
    );
}

/// Typing in a terminal on the host comes back quickly, and still does while another terminal prints as fast as it
/// can (`yes`): everything a terminal prints crosses the same connection. The numbers go into the CI log.
fn typing_stays_quick(target: &Target) {
    use duolo_host::perf::typing::Terminal;
    let log = Log::new(&format!("typing in {}", target.name));
    target.install(&log);
    terminal_task(target);
    let desktop = Desktop::new();
    let _show = ShowLog(desktop.hosts.log_path(ID));
    desktop.connect(target);
    desktop.connected(&log);
    let open = || {
        let agent = desktop.call("open_shell", json!({ "task": 1 })).as_u64().unwrap();
        desktop.call("resize", json!({ "task": 1, "agent": agent, "rows": 40, "cols": 120 }));
        desktop.call("attach", json!({ "task": 1, "agent": agent, "session": null }));
        Terminal { hosts: &desktop.hosts, host: ID, events: &desktop.events, task: 1, agent }
    };
    let typing = open();
    typing.settle(Duration::from_millis(500), Duration::from_secs(60));
    let idle = typing.echoes(60).unwrap();
    log.step(format_args!("typing, nothing else running: {}", idle.summary()));

    let flood = open();
    flood.settle(Duration::from_millis(500), Duration::from_secs(60));
    flood.write("yes flood-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r").unwrap();
    let flowing = typing.settle(Duration::from_secs(1), Duration::from_secs(1)).1;
    assert!(flowing > 10_000, "the other terminal isn't printing: {flowing} bytes");
    let started = Instant::now();
    let busy = typing.echoes(60).unwrap();
    let rate = busy.other_bytes as f64 / started.elapsed().as_secs_f64() / 1e6;
    log.step(format_args!("typing while another terminal printed {rate:.1} MB/s: {}", busy.summary()));
    flood.write("\u{3}").unwrap();
    flood.settle(Duration::from_millis(500), Duration::from_secs(60));

    assert!(idle.percentile(95) < Duration::from_millis(250), "idle: {}", idle.summary());
    assert!(busy.percentile(95) < Duration::from_secs(1), "busy: {}", busy.summary());
    desktop.disconnect(&log);
    target.nothing_left(&log, Duration::from_secs(15));
}

/// An agent on the host gets what the user's login profile sets (PATH, `SSH_AUTH_SOCK`, other variables), though the
/// host itself was started without a profile (`wsl.exe --exec`); and what Duolo hands it is the host's own: `duolo`
/// is the Linux program installed there, never one on the Windows side (T3 #35168, #5740, #11872: no PATH or ssh
/// agent; Orca #26290, #48483: WSL agents ran Windows hooks).
fn agents_get_the_login_environment(target: &Target) {
    let log = Log::new(&format!("an agent's environment in {}", target.name));
    target.install(&log);
    let home = target.run("printf %s \"$HOME\"");
    let folder = format!("{home}/duolo-env-e2e");
    let report = format!("{home}/duolo-env-e2e.txt");
    // What a user's profile sets, marked so it can be taken out again.
    let profile = "export DUOLO_E2E_PROFILE=from-profile # duolo-e2e\n\
                   export SSH_AUTH_SOCK=/tmp/duolo-e2e-agent.sock # duolo-e2e\n\
                   export PATH=\"$HOME/duolo-e2e-bin:$PATH\" # duolo-e2e\n";
    target.run(&format!("mkdir -p '{folder}/wt1' \"$HOME/duolo-e2e-bin\" && printf '{profile}' >> \"$HOME/.profile\""));
    // A stand-in agent that writes down its environment and where `duolo` is.
    let script = format!("env > '{report}'; echo \"duolo=$(command -v duolo)\" >> '{report}'; sleep 60");
    let config =
        format!("writer = \"plain\"\n[agents.plain]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\n");
    let state = json!({
        "projects": [{ "id": "env", "name": "env", "root": folder }],
        "tasks": [{
            "id": 1, "project": "env", "title": "Environment", "prompt": "", "branch": "duolo/1-e", "base": "main",
            "worktree": format!("{folder}/wt1"), "created_at": 1,
            "agents": [{ "id": 1, "kind": "plain", "role": "writer" }], "reviewer": "shell"
        }],
        "next_task_id": 2
    });
    let write = |path: &str, text: &str| {
        let script = format!("mkdir -p \"$HOME/.duolo\" && cat > \"$HOME/.duolo/{path}\"");
        target.run_with(&target.shell, &script, text.as_bytes());
    };
    write("config.toml", &config);
    write("settings.json", r#"{"permission": "own"}"#);
    write("state.json", &state.to_string());
    let undo = || {
        target.run(&format!(
            "sed -i '/# duolo-e2e$/d' \"$HOME/.profile\"; rm -rf '{folder}' '{report}' \"$HOME/duolo-e2e-bin\" \"$HOME/.duolo/config.toml\" \"$HOME/.duolo/settings.json\""
        ));
    };
    let desktop = Desktop::new();
    let _show = ShowLog(desktop.hosts.log_path(ID));
    desktop.connect(target);
    desktop.connected(&log);
    desktop.call("start_agent", json!({ "task": 1, "agent": 1 }));
    let deadline = Instant::now() + Duration::from_secs(60);
    let env = loop {
        // Not written yet at first.
        let text = target.run(&format!("cat '{report}' 2>/dev/null || true"));
        if text.contains("duolo=") {
            break text;
        }
        if Instant::now() > deadline {
            undo();
            panic!("the agent didn't start");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    desktop.disconnect(&log);
    undo();
    let var = |name: &str| env.lines().find_map(|l| l.strip_prefix(&format!("{name}="))).unwrap_or("").to_string();
    log.step(format_args!("agent's PATH: {}", var("PATH")));
    log.step(format_args!("agent's duolo: {}", var("duolo")));
    assert_eq!(var("DUOLO_E2E_PROFILE"), "from-profile", "the profile's variables");
    assert_eq!(var("SSH_AUTH_SOCK"), "/tmp/duolo-e2e-agent.sock", "the ssh agent");
    assert!(var("PATH").split(':').any(|d| d == format!("{home}/duolo-e2e-bin")), "the profile's PATH");
    assert_eq!(var("DUOLO_TASK_ID"), "1");
    assert!(var("duolo").starts_with(&format!("{home}/.duolo/bin/")), "duolo is the host's own: {}", var("duolo"));
    for line in env.lines().filter(|l| l.starts_with("DUOLO_")) {
        assert!(!line.contains(".exe") && !line.contains('\\') && !line.contains("/mnt/"), "a Windows path: {line}");
    }
    target.nothing_left(&log, Duration::from_secs(15));
}

/// A terminal in a task on the host, over the connection as the UI uses it: opened, resized, watched and typed
/// into; it runs in the task's folder, and a lot of output arrives whole. WSL 1's terminals are their own
/// implementation, which is why Orca's only WSL end-to-end test is a terminal.
fn terminal_works(target: &Target) {
    use base64::Engine as _;
    let log = Log::new(&format!("a terminal in {}", target.name));
    target.install(&log);
    terminal_task(target);
    let desktop = Desktop::new();
    let _show = ShowLog(desktop.hosts.log_path(ID));
    desktop.connect(target);
    desktop.connected(&log);
    let agent = desktop.call("open_shell", json!({ "task": 1 })).as_u64().unwrap();
    desktop.call("resize", json!({ "task": 1, "agent": agent, "rows": 40, "cols": 120 }));
    desktop.call("attach", json!({ "task": 1, "agent": agent, "session": null }));
    let output = |want: &str, timeout: Duration| {
        let deadline = Instant::now() + timeout;
        let mut bytes = Vec::new();
        while !String::from_utf8_lossy(&bytes).contains(want) {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok(event) = desktop.events.recv_timeout(left) else { break };
            if let Event::Notify { method, params, .. } = event {
                if method == "terminal" && params["agent"] == agent {
                    let data = params["data"].as_str().unwrap_or_default();
                    bytes.extend(base64::engine::general_purpose::STANDARD.decode(data).unwrap_or_default());
                }
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    };
    desktop.call("write", json!({ "task": 1, "agent": agent, "data": "echo duolo-$((6*7)) in $(pwd)\r" }));
    let out = output("duolo-42 in", Duration::from_secs(30));
    log.step(format_args!("terminal said: {:?}", out.lines().rev().find(|l| l.contains("duolo-42"))));
    assert!(out.contains("duolo-42 in") && out.contains("wt1"), "{out:?}");
    let started = Instant::now();
    let flood = "i=0; while [ $i -lt 20000 ]; do echo line-$i-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; i=$((i+1)); done; echo END-$((1+1))-FLOOD\r";
    desktop.call("write", json!({ "task": 1, "agent": agent, "data": flood }));
    let out = output("END-2-FLOOD", Duration::from_secs(180));
    log.step(format_args!("{} bytes of terminal output in {:?}", out.len(), started.elapsed()));
    assert!(out.contains("line-19999-"), "the end of the output didn't arrive");
    desktop.call("close_shell", json!({ "task": 1, "agent": agent }));
    desktop.disconnect(&log);
    target.nothing_left(&log, Duration::from_secs(15));
}

fn container() -> Target {
    Target::container(&env("DUOLO_TEST_CONTAINER"), None)
}

#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_installs_and_serves() {
    installs_and_serves(&container());
}

#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_terminal_works() {
    terminal_works(&container());
}

#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_typing_stays_quick() {
    typing_stays_quick(&container());
}

#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_agents_get_the_login_environment() {
    agents_get_the_login_environment(&container());
}

#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_reconnect_keeps_one_host() {
    reconnect_keeps_one_host(&container());
}

#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_desktop_crash_ends_the_host() {
    desktop_crash_ends_the_host(&container());
}

/// Not root, and a home folder with a space in it: every path in the scripts is quoted.
#[test]
#[ignore = "needs a container; run by scripts/ci/remote-host-containers.sh"]
fn container_user_with_a_space_in_home() {
    let root = container();
    root.run(r#"id dev >/dev/null 2>&1 || useradd -m -d "/home/dev user" -s /bin/sh dev"#);
    let target = Target::container(&env("DUOLO_TEST_CONTAINER"), Some("dev"));
    assert_eq!(target.run("printf %s \"$HOME\""), "/home/dev user");
    installs_and_serves(&target);
}

/// A distro Duolo can't run on (here musl-based Alpine) is refused with what went wrong, before anything is
/// downloaded, not left "connecting" (Orca #33085: NixOS and old releases got an error that didn't help).
#[test]
#[ignore = "needs an Alpine container; run by scripts/ci/remote-host-containers.sh"]
fn unsupported_distro_is_refused_with_a_reason() {
    let log = Log::new("an unsupported distro is refused");
    let target = Target::container(&env("DUOLO_TEST_UNSUPPORTED_CONTAINER"), None);
    let archive = env("DUOLO_TEST_ARCHIVE");
    let started = Instant::now();
    let err = wsl::ensure_installed(&target.name, build(), &target.shell, |_| -> duolo_host::Res<Vec<u8>> {
        panic!("downloaded for a distro it can't run on ({archive})")
    })
    .expect_err("installed on a distro it can't run on");
    log.step(format_args!("{} in {:.2}s: {err}", err.code(), started.elapsed().as_secs_f64()));
    assert_eq!(err.code(), "wslNoGlibc");
    assert!(err.to_string().len() > 20, "{err}");
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[cfg(windows)]
mod in_wsl {
    use super::*;

    fn distro() -> Target {
        Target::wsl(&env("DUOLO_TEST_WSL_DISTRO"))
    }

    /// `wsl.exe` with `args`, tried again once if it doesn't return in time: on a CI runner it once hung on
    /// `--terminate`, and the job sat out its whole hour instead of failing.
    fn wsl_exe(args: &[&str]) -> std::process::Output {
        const WAIT: Duration = Duration::from_secs(90);
        for _ in 0..2 {
            let mut cmd = duolo_core::process::command(duolo_host::hosts::wsl_exe().unwrap());
            cmd.args(args).env("WSL_UTF8", "1").stdin(std::process::Stdio::null());
            match duolo_core::process::output_tree_within(&mut cmd, WAIT) {
                Ok(out) => return out,
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                    eprintln!("wsl.exe {args:?} didn't return in {WAIT:?}; trying again");
                }
                Err(err) => panic!("wsl.exe {args:?}: {err}"),
            }
        }
        panic!("wsl.exe {args:?} didn't return in {WAIT:?}, twice: wsl.exe itself hangs on this machine");
    }

    /// Detected from the registry as the WSL version it runs on, then installed and served through `wsl.exe`
    /// exactly as the desktop does.
    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_installs_and_serves() {
        let target = distro();
        let log = Log::new("detect");
        let detected = wsl::detect();
        log.step(format_args!("detected: {detected:?}"));
        assert!(detected.installed, "WSL isn't detected as installed");
        let found = detected.distros.iter().find(|d| d.name == target.name);
        let found = found.unwrap_or_else(|| panic!("{} isn't listed", target.name));
        if let Ok(version) = std::env::var("DUOLO_TEST_WSL_VERSION") {
            if !version.is_empty() {
                assert_eq!(found.version.to_string(), version, "the WSL version of {}", target.name);
            }
        }
        log.step(format_args!("in {}: {}", target.name, target.run("uname -a; head -2 /etc/os-release").trim()));
        installs_and_serves(&target);
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_terminal_works() {
        terminal_works(&distro());
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_typing_stays_quick() {
        typing_stays_quick(&distro());
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_agents_get_the_login_environment() {
        agents_get_the_login_environment(&distro());
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_reconnect_keeps_one_host() {
        reconnect_keeps_one_host(&distro());
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_desktop_crash_ends_the_host() {
        desktop_crash_ends_the_host(&distro());
    }

    /// The distro stops under a connected host (`wsl --terminate`, `wsl --shutdown`, a Windows update): the host
    /// fails with a reason rather than "Connecting…" forever (T3 #14393), then connects again by itself, the
    /// distro's cold start included.
    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_distro_stopping_is_reported_and_recovers() {
        let target = distro();
        let log = Log::new("the distro stops under a connected host");
        target.install(&log);
        let desktop = Desktop::new();
        let _show = ShowLog(desktop.hosts.log_path(ID));
        desktop.connect(&target);
        desktop.connected(&log);
        let out = wsl_exe(&["--terminate", &target.name]);
        log.step(format_args!("wsl --terminate: {}", out.status));
        let status = desktop.until(&log, Duration::from_secs(30), |s| matches!(s, Status::Failed { .. }));
        match status {
            Status::Failed { error } => assert_eq!(error.code(), "hostDisconnected", "{error}"),
            other => panic!("{other:?}"),
        }
        // Failed now; connected again by itself, waiting through the distro's cold start.
        let started = Instant::now();
        desktop.until(&log, Duration::from_secs(120), |s| matches!(s, Status::Connected { .. }));
        log.step(format_args!("connected again by itself in {:.2}s", started.elapsed().as_secs_f64()));
        desktop.call("projects_home", Value::Null);
        desktop.disconnect(&log);
        target.nothing_left(&log, Duration::from_secs(15));
    }

    /// A distro that isn't installed (any more) fails quickly with a reason that reads as text (Orca #51600:
    /// wsl.exe speaks UTF-16 and messages came out garbled; Orca #33085: an unhelpful error).
    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_unknown_distro_fails_with_a_readable_reason() {
        let log = Log::new("an unknown distro");
        let target = Target::wsl("duolo-no-such-distro");
        let desktop = Desktop::new();
        let started = Instant::now();
        desktop.connect(&target);
        let status = desktop.until(&log, Duration::from_secs(60), |s| matches!(s, Status::Failed { .. }));
        let Status::Failed { error } = status else { unreachable!() };
        log.step(format_args!("failed in {:.2}s: {} {error}", started.elapsed().as_secs_f64(), error.code()));
        let text = error.to_string();
        assert!(!text.contains('\0') && !text.contains('\u{fffd}'), "garbled: {text:?}");
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// Change automount only in the disposable test distro. Preserve its config across assertion failures.
    fn with_automount(target: &Target, config: &[u8], check: impl FnOnce() + std::panic::UnwindSafe) {
        let root = target.root();
        let setup = r#"set -e
if [ -e /etc/wsl.conf ]; then cp -p /etc/wsl.conf /etc/wsl.conf.duolo-e2e; fi
cat > /etc/wsl.conf"#;
        target.run_with(&root, setup, config);
        let result = std::panic::catch_unwind(|| {
            assert!(wsl_exe(&["--terminate", &target.name]).status.success());
            check();
        });
        let restore = r#"if [ -e /etc/wsl.conf.duolo-e2e ]; then mv /etc/wsl.conf.duolo-e2e /etc/wsl.conf; else rm /etc/wsl.conf; fi"#;
        target.run_with(&root, restore, &[]);
        assert!(wsl_exe(&["--terminate", &target.name]).status.success());
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_works_without_windows_drives() {
        let target = distro();
        with_automount(&target, b"[automount]\nenabled=false\n", || installs_and_serves(&target));
    }

    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_adds_a_windows_project_under_a_custom_mount_root() {
        let target = distro();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Project with spaces");
        std::fs::create_dir(&folder).unwrap();
        with_automount(&target, b"[automount]\nroot=/duolo-drives/\n", || {
            let log = Log::new("custom automount root");
            target.install(&log);
            let desktop = Desktop::new();
            desktop.connect(&target);
            desktop.connected(&log);
            let linux = desktop.call("wsl_mounted_folder", json!({ "path": folder }));
            let linux = linux.as_str().unwrap();
            assert!(linux.starts_with("/duolo-drives/"), "{linux}");
            let mounts = desktop.call("wsl_drive_mounts", Value::Null);
            assert!(
                mounts
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|p| std::path::Path::new(linux).starts_with(p)),
                "{mounts}"
            );
            desktop.call("add_project", json!({ "path": linux }));
            let snapshot = desktop.call("snapshot", Value::Null);
            assert!(snapshot["projects"].as_array().unwrap().iter().any(|p| p["root"] == linux), "{snapshot}");
            desktop.disconnect(&log);
        });
    }

    /// A host that never answers (here a stand-in `duolo` that hangs, with a child) is given up on, and nothing of
    /// it is left in the distro: ending `wsl.exe` alone leaves it running there (Orca #19316; seen on a fresh Ubuntu
    /// 24.04 under WSL 1, where the first `duolo serve` once never answered).
    #[test]
    #[ignore = "needs WSL; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_a_hung_host_is_ended_in_the_distro() {
        let target = distro();
        let log = Log::new(&format!("a hung host in {}", target.name));
        let dir = format!("$HOME/.duolo/bin/{}", build());
        let fake = "#!/bin/sh\nsleep 600 &\nwait\n";
        let write = format!("mkdir -p \"{dir}\" && cat > \"{dir}/duolo\" && chmod +x \"{dir}/duolo\"");
        // The real one is installed again by the next scenario: the stand-in must be gone however this one ends, or
        // every scenario after it would start the stand-in and wait in vain for an answer.
        let _stand_in = RemoveStandIn { target: &target, dir: &dir };
        target.run_with(&target.shell, &write, fake.as_bytes());
        let desktop = Desktop::new();
        desktop.hosts.set_hello_timeout(Duration::from_secs(3));
        desktop.hosts.set_retry_after(Vec::new());
        desktop.connect(&target);
        let status = desktop.until(&log, Duration::from_secs(60), |s| matches!(s, Status::Failed { .. }));
        log.step(format_args!("given up: {status:?}"));
        // While the host is being ended there, wsl.exe itself may fail (0xd000020c, "Element not found."): a look
        // that failed counts as not knowing yet.
        let left = || {
            let script = r#"for p in /proc/[0-9]*; do tr '\0' ' ' < "$p/cmdline" 2>/dev/null; echo; done"#;
            let output = wsl::run_patiently(&target.shell, script, &[]).ok().filter(|o| o.status.success())?;
            let lines = String::from_utf8_lossy(&output.stdout).into_owned();
            Some(lines.lines().filter(|l| l.contains("sleep 600") || l.contains("duolo serve")).count())
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut remaining = left();
        while remaining != Some(0) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(300));
            remaining = left();
        }
        assert_eq!(remaining, Some(0), "the hung host is still running in the distro");
        log.step("nothing left running");
    }

    /// Removes the hung-host scenario's stand-in `duolo`, also when the scenario failed.
    struct RemoveStandIn<'a> {
        target: &'a Target,
        dir: &'a str,
    }

    impl Drop for RemoveStandIn<'_> {
        fn drop(&mut self) {
            let script = format!("rm -rf \"{0}\"; [ -e \"{0}\" ] && echo left || echo gone", self.dir);
            for _ in 0..5 {
                let gone = wsl::run_patiently(&self.target.shell, &script, &[])
                    .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "gone");
                if gone {
                    return;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            // Panicking while unwinding would abort the whole run: say it and let the next scenario fail on it.
            eprintln!("the stand-in duolo in {} could not be removed", self.dir);
        }
    }

    /// A distro with an unusual name: non-ASCII where WSL accepts it, else dots, dashes and underscores (Orca
    /// #51540: a non-ASCII name was listed garbled and unusable).
    #[test]
    #[ignore = "needs WSL and a second distro; run by scripts/ci/remote-host-wsl.ps1"]
    fn wsl_unusual_distro_name() {
        let name = env("DUOLO_TEST_WSL_ODD_DISTRO");
        let log = Log::new(&format!("a distro named {name}"));
        let detected = wsl::detect();
        log.step(format_args!("detected: {detected:?}"));
        assert!(detected.distros.iter().any(|d| d.name == name), "{name} isn't listed as it is");
        installs_and_serves(&Target::wsl(&name));
    }
}
