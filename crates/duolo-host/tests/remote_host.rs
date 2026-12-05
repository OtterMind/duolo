//! A remote host end to end, as the desktop runs one in WSL: install the Linux `duolo` from a release archive, start
//! `duolo serve --stdio` in it, run commands, get snapshots, disconnect, and check nothing is left running.
//!
//! Ignored by default: they need a Linux `duolo` archive and somewhere to run it. CI runs them (scripts/ci/) in
//! fresh containers, with `docker exec` in place of `wsl.exe`, and on Windows in a real WSL distro.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_host::wsl::{self, Shell};
use serde_json::{json, Value};

/// Step by step, with the time since the start, so a CI log shows where it got to and how long each part took.
struct Log(Instant);

impl Log {
    fn step(&self, what: impl std::fmt::Display) {
        eprintln!("[{:>6.2}s] {what}", self.0.elapsed().as_secs_f64());
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} isn't set (see scripts/ci/)"))
}

/// Installs this build into the target behind `shell` from `DUOLO_TEST_ARCHIVE`, then finds it installed.
fn install(log: &Log, target: &str, shell: &Shell) {
    let archive = env("DUOLO_TEST_ARCHIVE");
    let build = duolo_host::rpc::build();
    log.step(format_args!("installing duolo {build} in {target} from {archive}"));
    wsl::ensure_installed(target, build, shell, |file| {
        log.step(format_args!("the target asks for {file}"));
        Ok(std::fs::read(&archive)?)
    })
    .unwrap_or_else(|err| panic!("install failed: {err}"));
    log.step("installed; probing again");
    wsl::ensure_installed(target, build, shell, |_| panic!("installed a second time")).unwrap();
}

/// Connects the host, runs commands on it and disconnects.
fn serve(log: &Log, launch: Launch) {
    let dir = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let hosts = Hosts::new(duolo_core::Paths::at(dir.path().join("desktop")), move |event| {
        let _ = tx.send(event);
    });
    let id = "remote";
    let log_path = hosts.log_path(id);
    // Whatever happens, the host's own messages end up in the CI log.
    let _show = ShowLog(log_path);
    let connected = Instant::now();
    hosts.connect(HostEntry { id: id.into(), name: "Remote".into(), launch });
    let status = wait(log, &rx, Duration::from_secs(120), |e| match e {
        Event::Status { status: s @ (Status::Connected { .. } | Status::Failed { .. }), .. } => Some(s.clone()),
        _ => None,
    });
    log.step(format_args!("{status:?} after {:.2}s", connected.elapsed().as_secs_f64()));
    assert!(matches!(status, Status::Connected { ref os, .. } if os == "linux"), "{status:?}");

    let home = hosts.call(id, "projects_home", Value::Null).unwrap();
    log.step(format_args!("projects_home: {home}"));
    assert!(home.as_str().is_some_and(|h| h.starts_with('/')), "{home}");

    let snapshot = hosts.call(id, "snapshot", Value::Null).unwrap();
    log.step(format_args!("snapshot: {} projects", snapshot["projects"].as_array().map_or(0, Vec::len)));

    // A change on the host comes back as a pushed snapshot, as the UI gets it.
    let project = hosts.call(id, "add_project", json!({ "path": "/tmp" })).unwrap();
    log.step(format_args!("add_project /tmp: {project}"));
    wait(log, &rx, Duration::from_secs(30), |e| match e {
        Event::Notify { method, params, .. } if method == "snapshot" => {
            params["projects"].as_array().is_some_and(|p| p.iter().any(|p| p["id"] == project)).then_some(())
        }
        _ => None,
    });
    log.step("the host pushed a snapshot with it");

    // Errors come back as Duolo's own, which the UI words in the user's language.
    let err = hosts.call(id, "rename_task", json!({ "task": 4242, "title": "x" })).unwrap_err();
    log.step(format_args!("rename_task on a missing task: {} ({err})", err.code()));
    assert_ne!(err.code(), "internal");
    // Only what a host runs goes through.
    assert!(hosts.call(id, "set_language", json!({ "language": "en" })).is_err());

    let started = Instant::now();
    hosts.disconnect_all(Duration::from_secs(20));
    log.step(format_args!("disconnected in {:.2}s", started.elapsed().as_secs_f64()));
    assert_eq!(hosts.list()[0].1, Status::Stopped);
    assert!(hosts.call(id, "projects_home", Value::Null).is_err());
}

fn wait<T>(log: &Log, rx: &mpsc::Receiver<Event>, timeout: Duration, found: impl Fn(&Event) -> Option<T>) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = rx.recv_timeout(left).unwrap_or_else(|_| panic!("nothing after {timeout:?}"));
        if let Event::Status { status, .. } = &event {
            log.step(format_args!("status: {status:?}"));
        }
        if let Some(value) = found(&event) {
            return value;
        }
    }
}

/// The processes running in the target, one command line each, through `shell`.
fn processes(shell: &Shell) -> String {
    let script = r#"for p in /proc/[0-9]*; do tr '\0' ' ' < "$p/cmdline" 2>/dev/null; echo; done"#;
    String::from_utf8_lossy(&shell.run(script, &[]).unwrap().stdout).into_owned()
}

/// `duolo serve` is gone a few seconds after the disconnect, its agents with it.
fn nothing_left(log: &Log, shell: &Shell) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let running = processes(shell);
        let left: Vec<&str> = running.lines().filter(|l| l.contains("serve --stdio")).collect();
        if left.is_empty() {
            log.step("nothing left running");
            return;
        }
        assert!(Instant::now() < deadline, "still running after the disconnect: {left:?}");
        std::thread::sleep(Duration::from_millis(500));
    }
}

struct ShowLog(std::path::PathBuf);

impl Drop for ShowLog {
    fn drop(&mut self) {
        let text = std::fs::read_to_string(&self.0).unwrap_or_default();
        eprintln!("--- host log ({}) ---\n{}--- end of host log ---", self.0.display(), text);
    }
}

/// In a running container (`DUOLO_TEST_CONTAINER`), through `docker exec` as the desktop goes through `wsl.exe`.
#[test]
#[ignore = "needs a container and a Linux duolo archive; run by scripts/ci/remote-host-containers.sh"]
fn installs_and_serves_in_a_container() {
    let log = Log(Instant::now());
    let container = env("DUOLO_TEST_CONTAINER");
    let docker = |script: Option<String>| {
        let mut args: Vec<String> = ["exec", "-i", &container, "/bin/sh", "-c"].map(String::from).to_vec();
        args.extend(script);
        args
    };
    let shell = Shell { program: "docker".into(), args: docker(None), env: Vec::new() };
    install(&log, &container, &shell);
    // The same script `wsl.exe` is given.
    let script = wsl::serve_args(&container, duolo_host::rpc::build()).pop().unwrap();
    log.step(format_args!("serve: {script}"));
    let launch = Launch::Command { program: "docker".into(), args: docker(Some(script)), env: Default::default() };
    serve(&log, launch);
    nothing_left(&log, &shell);
}

/// In a WSL distro (`DUOLO_TEST_WSL_DISTRO`), exactly as the desktop does; `DUOLO_WSL_ARCHIVE` is the archive and
/// `DUOLO_TEST_WSL_VERSION`, when set, the WSL version the distro must be detected as.
#[cfg(windows)]
#[test]
#[ignore = "needs WSL and a Linux duolo archive; run by scripts/ci/remote-host-wsl.ps1"]
fn installs_and_serves_in_wsl() {
    let log = Log(Instant::now());
    let distro = env("DUOLO_TEST_WSL_DISTRO");
    let detected = wsl::detect();
    log.step(format_args!("detected: {detected:?}"));
    assert!(detected.installed, "WSL isn't detected as installed");
    let found = detected.distros.iter().find(|d| d.name == distro);
    let found = found.unwrap_or_else(|| panic!("{distro} isn't listed"));
    if let Ok(version) = std::env::var("DUOLO_TEST_WSL_VERSION") {
        if !version.is_empty() {
            assert_eq!(found.version.to_string(), version, "the registry's version of {distro}");
        }
    }
    let shell = Shell::wsl(duolo_host::hosts::wsl_exe().unwrap(), &distro);
    let uname = shell.run("uname -a; cat /etc/os-release | head -2", &[]).unwrap();
    log.step(format_args!("in {distro}: {}", String::from_utf8_lossy(&uname.stdout).trim()));
    install(&log, &distro, &shell);
    // Launch::Wsl installs (finds it installed now) and starts serve through wsl.exe itself.
    serve(&log, Launch::Wsl { distro: distro.clone() });
    nothing_left(&log, &shell);
}
