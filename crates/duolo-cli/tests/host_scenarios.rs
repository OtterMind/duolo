//! Remote host scenarios that broke other tools' WSL support (docs/design/wsl-host-tests.md lists each with the issue
//! it comes from). The host is the real `duolo serve --stdio`, wrapped in a shell script where a scenario needs one
//! to misbehave: noise before the protocol, a crash, a host that ignores `shutdown`, a slow start.

#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_host::rpc::Hello;
use serde_json::{json, Value};

struct Setup {
    hosts: Arc<Hosts>,
    events: mpsc::Receiver<Event>,
    dir: tempfile::TempDir,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let (tx, events) = mpsc::channel();
    let hosts = Hosts::new(duolo_core::Paths::at(dir.path().join("desktop")), move |event| {
        let _ = tx.send(event);
    });
    Setup { hosts, events, dir }
}

impl Setup {
    /// A file the host scripts write their process ids to.
    fn pids(&self) -> PathBuf {
        self.dir.path().join("pids")
    }

    /// A host run by `script` (in `sh`), with `$DUOLO` the real program, `$PIDS` the pid file, `$HELLO` a valid
    /// answer to `hello` and its own `DUOLO_HOME`.
    fn connect(&self, id: &str, script: &str) {
        let home = self.dir.path().join(format!("remote-{id}"));
        let hello = serde_json::to_string(&Hello::current()).unwrap();
        let env = BTreeMap::from([
            ("DUOLO".to_string(), env!("CARGO_BIN_EXE_duolo").to_string()),
            ("DUOLO_HOME".to_string(), home.display().to_string()),
            ("PIDS".to_string(), self.pids().display().to_string()),
            ("HELLO".to_string(), hello),
        ]);
        let launch = Launch::Command { program: "sh".into(), args: vec!["-c".into(), script.into()], env };
        self.hosts.connect(HostEntry { id: id.into(), name: format!("Host {id}"), launch });
    }

    /// The status of `host` once `done` accepts it, within `timeout`. Polled, so another host's events or an
    /// earlier connection's don't get in the way.
    fn until(&self, host: &str, timeout: Duration, done: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.status(host).filter(|s| done(s)) {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "{host}: no such status within {timeout:?}; now {:?}",
                self.status(host)
            );
            while self.events.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Waits for `host` to connect or fail, and requires the first.
    fn connected(&self, host: &str) {
        let done = |s: &Status| matches!(s, Status::Connected { .. } | Status::Failed { .. });
        let status = self.until(host, Duration::from_secs(30), done);
        assert!(matches!(status, Status::Connected { .. }), "{host}: {status:?}");
    }

    fn status(&self, host: &str) -> Option<Status> {
        self.hosts.list().into_iter().find(|(e, _)| e.id == host).map(|(_, s)| s)
    }

    fn recorded_pids(&self) -> Vec<u32> {
        let text = std::fs::read_to_string(self.pids()).unwrap_or_default();
        text.lines().filter_map(|l| l.trim().parse().ok()).collect()
    }
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Waits up to `timeout` for every pid in `pids` to be gone.
fn all_gone(pids: &[u32], timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pids.iter().all(|&p| !alive(p)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

const SERVE: &str = r#"echo $$ >> "$PIDS"; exec "$DUOLO" serve --stdio"#;

/// A login message or a `.bashrc` that prints something comes before the protocol (T3 #3709: a silent hang at
/// "Connecting to WSL…"). Lines that aren't the protocol are skipped.
#[test]
fn output_before_the_protocol_is_skipped() {
    let s = setup();
    s.connect(
        "noisy",
        r#"echo 'Welcome to Ubuntu 24.04 LTS'; echo '{"jsonrpc":'; echo '{}'; echo; exec "$DUOLO" serve --stdio"#,
    );
    s.connected("noisy");
    assert!(s.hosts.call("noisy", "projects_home", Value::Null).is_ok());
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A host that writes a lot to standard error doesn't stall: it goes to the host's log, which "View log" opens.
#[test]
fn a_host_that_floods_its_log_still_connects() {
    let s = setup();
    s.connect("loud", r#"head -c 5000000 /dev/zero | tr '\0' x >&2; exec "$DUOLO" serve --stdio"#);
    s.connected("loud");
    let log = std::fs::metadata(s.hosts.log_path("loud")).unwrap().len();
    assert!(log >= 5_000_000, "log is {log} bytes");
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A host that crashes as it starts fails at once with its log, rather than "Connecting…" forever (T3 #14393).
#[test]
fn a_host_that_crashes_on_start_fails_fast_with_its_log() {
    let s = setup();
    let started = Instant::now();
    s.connect("crash", "echo 'error while loading shared libraries: libasound.so.2' >&2; exit 127");
    let status = s.until("crash", Duration::from_secs(10), |s| matches!(s, Status::Failed { .. }));
    assert!(matches!(status, Status::Failed { .. }), "{status:?}");
    assert!(started.elapsed() < Duration::from_secs(5), "took {:?}", started.elapsed());
    let log = std::fs::read_to_string(s.hosts.log_path("crash")).unwrap();
    assert!(log.contains("libasound.so.2"), "{log}");
}

/// A host of another build is refused with a reason the user can act on (T3 #19735, #48433).
#[test]
fn a_host_of_another_build_is_refused() {
    let s = setup();
    let mut hello = Hello::current();
    hello.build = "0.0.1-other".into();
    let script = format!(
        r#"read line; printf '{{"jsonrpc":"2.0","id":1,"result":%s}}\n' '{}'; sleep 30"#,
        serde_json::to_string(&hello).unwrap()
    );
    s.connect("old", &script);
    let status = s.until("old", Duration::from_secs(10), |s| matches!(s, Status::Failed { .. }));
    // It stays the reason: ending the host afterwards doesn't replace it with "disconnected".
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(s.status("old").as_ref(), Some(&status));
    match status {
        Status::Failed { error } => assert_eq!(error.code(), "hostOtherBuild", "{error}"),
        other => panic!("{other:?}"),
    }
}

/// A host that answers `hello` but then hangs, ignoring `shutdown`, is still ended with everything it started
/// (Orca #19316: only `wsl.exe` was killed and the Linux processes stayed).
#[test]
fn a_hung_host_is_ended_with_its_children() {
    let s = setup();
    let script = r#"echo $$ >> "$PIDS"; read line; printf '{"jsonrpc":"2.0","id":1,"result":%s}\n' "$HELLO"; sleep 600 & echo $! >> "$PIDS"; wait"#;
    s.connect("hung", script);
    s.connected("hung");
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.recorded_pids().len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let pids = s.recorded_pids();
    assert_eq!(pids.len(), 2, "{pids:?}");
    let started = Instant::now();
    s.hosts.disconnect_all(Duration::from_secs(2));
    assert!(started.elapsed() < Duration::from_secs(6), "disconnect took {:?}", started.elapsed());
    assert_eq!(s.status("hung"), Some(Status::Stopped));
    assert!(all_gone(&pids, Duration::from_secs(5)), "still running: {pids:?}");
}

/// Connecting again replaces the old host: it never lingers to block the new one (T3 #19735, #26200 EADDRINUSE).
#[test]
fn reconnecting_replaces_the_old_host() {
    let s = setup();
    s.connect("dev", SERVE);
    s.connected("dev");
    s.connect("dev", SERVE);
    s.connected("dev");
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.recorded_pids().len() < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let pids = s.recorded_pids();
    assert_eq!(pids.len(), 2, "{pids:?}");
    assert!(all_gone(&pids[..1], Duration::from_secs(10)), "the first host still runs");
    assert!(alive(pids[1]));
    assert!(s.hosts.call("dev", "projects_home", Value::Null).is_ok());
    s.hosts.disconnect_all(Duration::from_secs(10));
    assert!(all_gone(&pids, Duration::from_secs(10)));
}

/// Disconnecting while the host is still starting ends it, and it doesn't come back as connected afterwards.
#[test]
fn disconnecting_while_connecting_stays_stopped() {
    let s = setup();
    s.connect("slow", r#"echo $$ >> "$PIDS"; sleep 2; exec "$DUOLO" serve --stdio"#);
    std::thread::sleep(Duration::from_millis(300));
    s.hosts.disconnect("slow", Duration::from_secs(1));
    assert_eq!(s.status("slow"), Some(Status::Stopped));
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(s.status("slow"), Some(Status::Stopped));
    assert!(all_gone(&s.recorded_pids(), Duration::from_secs(5)));
}

/// Several hosts at once each keep their own projects and are disconnected together, not one after another.
#[test]
fn several_hosts_keep_to_themselves() {
    let s = setup();
    let ids = ["a", "b", "c"];
    for id in ids {
        s.connect(id, SERVE);
    }
    for id in ids {
        s.connected(id);
    }
    for id in ids {
        let folder = s.dir.path().join(format!("project-{id}"));
        std::fs::create_dir(&folder).unwrap();
        s.hosts.call(id, "add_project", json!({ "path": folder.display().to_string() })).unwrap();
    }
    for id in ids {
        let snapshot = s.hosts.call(id, "snapshot", Value::Null).unwrap();
        let names: Vec<&str> =
            snapshot["projects"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
        assert_eq!(names, [format!("project-{id}")], "{id}");
    }
    let started = Instant::now();
    s.hosts.disconnect_all(Duration::from_secs(10));
    eprintln!("3 hosts disconnected in {:?}", started.elapsed());
    assert!(started.elapsed() < Duration::from_secs(8));
    assert!(all_gone(&s.recorded_pids(), Duration::from_secs(10)));
}

/// Calls go over one connection without a process per call (Orca #53572, #20497: a `wsl.exe` per git call piled up
/// and froze the window): many in a row, and many at once from several threads.
#[test]
fn calls_are_fast_in_a_row_and_at_once() {
    let s = setup();
    s.connect("dev", SERVE);
    s.connected("dev");
    let mut times: Vec<Duration> = (0..300)
        .map(|_| {
            let started = Instant::now();
            s.hosts.call("dev", "projects_home", Value::Null).unwrap();
            started.elapsed()
        })
        .collect();
    times.sort();
    let (p50, p95, max) = (times[times.len() / 2], times[times.len() * 95 / 100], times[times.len() - 1]);
    eprintln!("300 calls in a row: p50 {p50:?}, p95 {p95:?}, max {max:?}");
    assert!(p95 < Duration::from_millis(100), "p95 {p95:?}");

    let started = Instant::now();
    let threads: Vec<_> = (0..16)
        .map(|_| {
            let hosts = s.hosts.clone();
            std::thread::spawn(move || (0..25).all(|_| hosts.call("dev", "projects_home", Value::Null).is_ok()))
        })
        .collect();
    assert!(threads.into_iter().all(|t| t.join().unwrap()));
    eprintln!("400 calls from 16 threads in {:?}", started.elapsed());
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// Names with spaces, quotes, `$` and other scripts arrive exactly, and a big snapshot arrives whole (Orca #56126:
/// long output was split and reassembled slowly).
#[test]
fn many_projects_with_any_names_arrive_whole() {
    let s = setup();
    s.connect("dev", SERVE);
    s.connected("dev");
    let names: BTreeSet<String> = (0..150)
        .map(|i| match i % 5 {
            0 => format!("项目 {i}"),
            1 => format!("with space {i}"),
            2 => format!("dollar $HOME `x` {i}"),
            3 => format!("quotes \"a\" 'b' {i}"),
            _ => format!("émoji 🚀 {i}"),
        })
        .collect();
    for name in &names {
        let folder = s.dir.path().join("projects").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        s.hosts.call("dev", "add_project", json!({ "path": folder.display().to_string() })).unwrap();
    }
    let started = Instant::now();
    let snapshot = s.hosts.call("dev", "snapshot", Value::Null).unwrap();
    let size = snapshot.to_string().len();
    eprintln!("snapshot of {} projects, {size} bytes, in {:?}", names.len(), started.elapsed());
    let got: BTreeSet<String> =
        snapshot["projects"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str().map(String::from)).collect();
    assert_eq!(got, names);
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// What the host reports are its own paths, never the desktop's (T3 #16365, Orca #26290: Windows paths and
/// Windows hooks leaked into WSL).
#[test]
fn the_host_reports_its_own_paths() {
    let s = setup();
    s.connect("dev", SERVE);
    s.connected("dev");
    let home = s.hosts.call("dev", "projects_home", Value::Null).unwrap();
    let home = home.as_str().unwrap();
    assert!(Path::new(home).is_absolute() && !home.contains('\\'), "{home}");
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// What phones see of a remote host comes from the host itself and is numbered as the desktop numbers it (Orca
/// #57733, T3 #16817: phones didn't see the WSL side at all).
#[test]
fn phones_see_a_remote_hosts_projects() {
    let s = setup();
    s.connect("wsl:Ubuntu", SERVE);
    s.connected("wsl:Ubuntu");
    let folder = s.dir.path().join("shop");
    std::fs::create_dir(&folder).unwrap();
    s.hosts.call("wsl:Ubuntu", "add_project", json!({ "path": folder.display().to_string() })).unwrap();
    let overview: duolo_core::wire::Overview =
        serde_json::from_value(s.hosts.call("wsl:Ubuntu", "phone_overview", Value::Null).unwrap()).unwrap();
    let duolo_host::phone::RemotePart { projects, tasks, .. } =
        duolo_host::phone::remote_part("wsl:Ubuntu", "Ubuntu", overview);
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].id, duolo_host::hosts::remote_project("wsl:Ubuntu", "shop"));
    assert_eq!(projects[0].host.as_deref(), Some("Ubuntu"));
    assert!(tasks.is_empty());
    // A phone's events for a task the host doesn't have: none, not an error.
    let events = s.hosts.call("wsl:Ubuntu", "phone_events", json!({ "task": 1, "after": 0 })).unwrap();
    assert_eq!(events, json!([]));
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A remote task's account and quota come from its host, whose agents use the accounts signed in there (Orca
/// #45251, #48914; T3 #7858: usage read on the wrong side, or counted on both).
#[test]
fn usage_is_asked_of_the_tasks_host() {
    let s = setup();
    s.connect("wsl:Ubuntu", SERVE);
    s.connected("wsl:Ubuntu");
    // A task the host doesn't have has no account: nothing, not an error, and nothing from this computer.
    let usage = s.hosts.call("wsl:Ubuntu", "account_usage", json!({ "task": 4242 })).unwrap();
    assert_eq!(usage, Value::Null);
    let all = s.hosts.call("wsl:Ubuntu", "agent_usage", json!({ "agent": "shell" })).unwrap();
    assert!(all.is_array(), "{all}");
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// Voice input for a remote task hears its words (title, branch, project, conversation) from its host: the desktop
/// records, but the task's words are on the host.
#[test]
fn voice_hears_a_remote_tasks_words() {
    let s = setup();
    // A task on the host before it starts.
    let home = s.dir.path().join("remote-dev");
    let shop = s.dir.path().join("shop");
    std::fs::create_dir_all(&shop).unwrap();
    duolo_engine::Engine::open(duolo_core::Paths::at(&home)).unwrap().add_project(&shop).unwrap();
    let file = home.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    state["tasks"] = json!([{
        "id": 1, "project": "shop", "title": "Fix the Stripe webhook", "prompt": "", "branch": "duolo/1-stripe-webhook",
        "base": "main", "worktree": shop.join("wt1").display().to_string(), "created_at": 1, "agents": [], "reviewer": "shell"
    }]);
    std::fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
    s.connect("dev", SERVE);
    s.connected("dev");
    let source = s.hosts.call("dev", "voice_source", json!({ "task": 1 })).unwrap();
    assert_eq!(source["title"], "Fix the Stripe webhook");
    assert_eq!(source["branch"], "duolo/1-stripe-webhook");
    assert_eq!(source["project"], "shop");
    assert_eq!(s.hosts.call("dev", "voice_source", json!({ "task": 9 })).unwrap(), Value::Null);
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A task on the host with a worktree that exists, for terminals.
fn task_on_host(s: &Setup, id: &str) -> PathBuf {
    let home = s.dir.path().join(format!("remote-{id}"));
    let shop = s.dir.path().join("shop");
    std::fs::create_dir_all(shop.join("wt1")).unwrap();
    duolo_engine::Engine::open(duolo_core::Paths::at(&home)).unwrap().add_project(&shop).unwrap();
    let file = home.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    state["tasks"] = json!([{
        "id": 1, "project": "shop", "title": "Terminal", "prompt": "", "branch": "duolo/1-t", "base": "main",
        "worktree": shop.join("wt1").display().to_string(), "created_at": 1, "agents": [], "reviewer": "shell"
    }]);
    state["next_task_id"] = 2.into();
    std::fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
    shop.join("wt1")
}

/// Everything the host's terminal `agent` of task 1 printed, as the desktop gets it, until it contains `want`.
fn terminal_until(s: &Setup, agent: u64, want: &str, timeout: Duration) -> String {
    use base64::Engine as _;
    let deadline = Instant::now() + timeout;
    let mut text = Vec::new();
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(event) = s.events.recv_timeout(left) else { break };
        if let Event::Notify { method, params, .. } = event {
            if method == "terminal" && params["agent"] == agent {
                text.extend(
                    base64::engine::general_purpose::STANDARD.decode(params["data"].as_str().unwrap()).unwrap(),
                );
                if String::from_utf8_lossy(&text).contains(want) {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

/// A terminal in a remote task, as the UI uses it: opened, watched, typed into and resized over the connection;
/// what it prints arrives whole, many megabytes too (T3 #8361: copying from a remote terminal; Orca's WSL
/// terminal e2e is the only one it keeps).
#[test]
fn a_remote_terminal_works_over_the_connection() {
    let s = setup();
    let worktree = task_on_host(&s, "dev");
    s.connect("dev", SERVE);
    s.connected("dev");
    let agent = s.hosts.call("dev", "open_shell", json!({ "task": 1 })).unwrap().as_u64().unwrap();
    s.hosts.call("dev", "resize", json!({ "task": 1, "agent": agent, "rows": 40, "cols": 120 })).unwrap();
    s.hosts.call("dev", "attach", json!({ "task": 1, "agent": agent, "session": null })).unwrap();
    s.hosts.call("dev", "write", json!({ "task": 1, "agent": agent, "data": "echo duolo-$((6*7)); pwd\r" })).unwrap();
    let out = terminal_until(&s, agent, "duolo-42", Duration::from_secs(20));
    assert!(out.contains("duolo-42"), "{out:?}");
    // It runs in the task's folder on the host.
    let out = out + &terminal_until(&s, agent, "wt1", Duration::from_secs(5));
    assert!(out.contains(&worktree.file_name().unwrap().to_string_lossy().to_string()), "{out:?}");

    // A lot of output arrives, and quickly enough (every byte is base64 in a JSON line).
    let started = Instant::now();
    let script = "i=0; while [ $i -lt 40000 ]; do echo line-$i-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; i=$((i+1)); done; echo END-$((1+1))-FLOOD\r";
    s.hosts.call("dev", "write", json!({ "task": 1, "agent": agent, "data": script })).unwrap();
    // The marker the shell works out, not the typed line the terminal echoes.
    let out = terminal_until(&s, agent, "END-2-FLOOD", Duration::from_secs(120));
    eprintln!("{} bytes of terminal output in {:?}", out.len(), started.elapsed());
    assert!(out.contains("line-39999-"), "the end of the output didn't arrive");
    s.hosts.call("dev", "close_shell", json!({ "task": 1, "agent": agent })).unwrap();
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A cold headless host has no desktop environment check to seed its version cache.
#[test]
fn first_agent_on_a_cold_host_receives_its_hook_settings() {
    use std::os::unix::fs::PermissionsExt;
    let s = setup();
    let worktree = task_on_host(&s, "dev");
    let home = s.dir.path().join("remote-dev");
    let writer = s.dir.path().join("test writer");
    std::fs::write(
        &writer,
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 99.0.0; exit; fi
printf '%s' "$DUOLO_HOOK_DIR" > hook-dir
exec cat
"#,
    )
    .unwrap();
    std::fs::set_permissions(&writer, std::fs::Permissions::from_mode(0o755)).unwrap();
    let engine = duolo_engine::Engine::open(duolo_core::Paths::at(&home)).unwrap();
    let command = format!("\"{}\" __hook", std::fs::canonicalize(env!("CARGO_BIN_EXE_duolo")).unwrap().display());
    let (kind, expected) = engine
        .agents()
        .iter()
        .find_map(|plugin| plugin.hook_settings(&command, Some("99.0.0")).map(|settings| (plugin.kind(), settings)))
        .expect("a hook-capable test adapter");
    drop(engine);
    std::fs::write(
        home.join("config.toml"),
        format!("[agents.{}]\ncommand = {:?}\n", kind.0, writer.display().to_string()),
    )
    .unwrap();
    std::fs::write(home.join("settings.json"), r#"{"permission":"own"}"#).unwrap();
    let state_file = home.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    state["tasks"][0]["agents"] = json!([{ "id": 1, "kind": kind.0, "role": "writer" }]);
    std::fs::write(state_file, serde_json::to_vec(&state).unwrap()).unwrap();

    // Isolate the agent's own trust and account files as well as Duolo's state.
    s.connect("dev", r#"export HOME="$DUOLO_HOME"; exec "$DUOLO" serve --stdio"#);
    s.connected("dev");
    s.hosts.call("dev", "start_agent", json!({"task": 1, "agent": 1})).unwrap();
    let hook_dir = home.join("hooks/1-1");
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(worktree.join("hook-dir")).unwrap_or_default() != hook_dir.display().to_string() {
        assert!(Instant::now() < deadline, "writer did not receive its hook directory");
        std::thread::sleep(Duration::from_millis(20));
    }
    let actual = std::fs::read_to_string(hook_dir.with_extension("settings.json")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&actual).unwrap(), serde_json::from_str::<Value>(&expected).unwrap());
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// Restarting the desktop to update ends the hosts' `duolo serve` too: the agents that were running there resume
/// once it serves again, as this computer's do. An agent that only stopped (a host that went away) doesn't.
#[test]
fn a_hosts_agents_resume_after_an_update_restart() {
    let s = setup();
    task_on_host(&s, "dev");
    let home = s.dir.path().join("remote-dev");
    let starts = s.dir.path().join("starts");
    let script = format!("echo started >> '{}'; while true; do sleep 0.2; done", starts.display());
    let config = format!("[agents.plain]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\n");
    std::fs::write(home.join("config.toml"), config).unwrap();
    std::fs::write(home.join("settings.json"), r#"{"permission": "own"}"#).unwrap();
    let file = home.join("state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    state["tasks"][0]["agents"] = json!([{ "id": 1, "kind": "plain", "role": "writer" }]);
    std::fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
    let started = || std::fs::read_to_string(&starts).unwrap_or_default().lines().count();
    let until_started = |n: usize| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while started() < n && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        started()
    };

    s.connect("dev", SERVE);
    s.connected("dev");
    s.hosts.call("dev", "start_agent", json!({ "task": 1, "agent": 1 })).unwrap();
    assert_eq!(until_started(1), 1);
    // It tells the desktop, which asks before quitting while a host has agents running.
    let deadline = Instant::now() + Duration::from_secs(10);
    let reported = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match s.events.recv_timeout(left) {
            Ok(Event::Notify { method, params, .. }) if method == "task-states" && params["live"] == 1 => break true,
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    assert!(reported, "the host's running agent wasn't reported");
    assert_eq!(s.hosts.prepare_restart(Duration::from_secs(10)), 1);
    // Quitting to restart, then the new desktop connecting.
    s.hosts.disconnect_all(Duration::from_secs(10));
    s.connect("dev", SERVE);
    s.connected("dev");
    assert_eq!(until_started(2), 2, "not resumed");

    // Once: a host that goes away and comes back afterwards leaves it stopped.
    s.hosts.disconnect_all(Duration::from_secs(10));
    s.connect("dev", SERVE);
    s.connected("dev");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(started(), 2, "resumed again");
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// Typing in a host's terminal comes back at once, and still does while another terminal prints as fast as it can:
/// what crosses the connection doesn't make typing lag. The numbers go into the log; docs/design/background-service.md
/// weighs running this computer's agents out of process on them.
#[test]
fn typing_stays_quick_while_another_terminal_floods() {
    use duolo_host::perf::typing::Terminal;
    let s = setup();
    task_on_host(&s, "dev");
    // A plain shell, whatever the machine's own shell does when it starts.
    s.connect("dev", r#"echo $$ >> "$PIDS"; SHELL=/bin/sh exec "$DUOLO" serve --stdio"#);
    s.connected("dev");
    let open = || {
        let agent = s.hosts.call("dev", "open_shell", json!({ "task": 1 })).unwrap().as_u64().unwrap();
        s.hosts.call("dev", "resize", json!({ "task": 1, "agent": agent, "rows": 40, "cols": 120 })).unwrap();
        s.hosts.call("dev", "attach", json!({ "task": 1, "agent": agent, "session": null })).unwrap();
        Terminal { hosts: &s.hosts, host: "dev", events: &s.events, task: 1, agent }
    };
    let typing = open();
    typing.settle(Duration::from_millis(500), Duration::from_secs(30));
    let idle = typing.echoes(60).unwrap();
    eprintln!("typing, nothing else running: {}", idle.summary());

    let flood = open();
    flood.settle(Duration::from_millis(500), Duration::from_secs(30));
    // As fast as a program can print.
    flood.write("yes flood-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r").unwrap();
    let flowing = typing.settle(Duration::from_secs(1), Duration::from_secs(1)).1;
    assert!(flowing > 10_000, "the other terminal isn't printing: {flowing} bytes");
    let started = Instant::now();
    let busy = typing.echoes(60).unwrap();
    let rate = busy.other_bytes as f64 / started.elapsed().as_secs_f64() / 1e6;
    eprintln!("typing while another terminal printed {rate:.1} MB/s: {}", busy.summary());
    flood.write("\u{3}").unwrap();
    flood.settle(Duration::from_millis(500), Duration::from_secs(30));

    assert!(idle.percentile(95) < Duration::from_millis(100), "idle: {}", idle.summary());
    assert!(busy.percentile(95) < Duration::from_millis(500), "busy: {}", busy.summary());
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A connected host that goes away (its distro restarted, `wsl --shutdown`, sleep) is connected again by itself
/// instead of staying failed (T3 #14393, #13738: stuck until the app restarted).
#[test]
fn a_host_that_goes_away_comes_back_by_itself() {
    let s = setup();
    s.hosts.set_retry_after(vec![Duration::from_millis(300); 3]);
    s.connect("dev", SERVE);
    s.connected("dev");
    let first = s.recorded_pids()[0];
    std::process::Command::new("kill").args(["-9", &first.to_string()]).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while (s.recorded_pids().len() < 2 || !matches!(s.status("dev"), Some(Status::Connected { .. })))
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(s.recorded_pids().len(), 2, "not started again");
    assert!(matches!(s.status("dev"), Some(Status::Connected { .. })), "{:?}", s.status("dev"));
    assert!(s.hosts.call("dev", "projects_home", Value::Null).is_ok());
    s.hosts.disconnect_all(Duration::from_secs(10));
}

/// A host that keeps failing is tried a few times and then left failed with its reason; one the user disconnected
/// isn't tried at all.
#[test]
fn reconnecting_gives_up_and_never_undoes_a_disconnect() {
    let s = setup();
    s.hosts.set_retry_after(vec![Duration::from_millis(200); 2]);
    // Serves the first time; crashes as it starts every time after.
    let script = r#"n=$(cat "$PIDS" 2>/dev/null | wc -l); echo $$ >> "$PIDS"; [ "$n" -eq 0 ] && exec "$DUOLO" serve --stdio; exit 1"#;
    s.connect("dev", script);
    s.connected("dev");
    let first = s.recorded_pids()[0];
    std::process::Command::new("kill").args(["-9", &first.to_string()]).status().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while s.recorded_pids().len() < 3 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    // And no more after that.
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(s.recorded_pids().len(), 3, "the first, then two attempts");
    assert!(matches!(s.status("dev"), Some(Status::Failed { .. })), "{:?}", s.status("dev"));

    s.connect("calm", SERVE);
    s.connected("calm");
    s.hosts.disconnect("calm", Duration::from_secs(10));
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(s.status("calm"), Some(Status::Stopped));
}

/// A host that is connected but hangs: calls give up with a reason instead of waiting forever, so what waits on
/// them (the phones' link, plugins, the desktop's loops) carries on.
#[test]
fn a_host_that_hangs_is_given_up_on() {
    let s = setup();
    let script = r#"read line; printf '{"jsonrpc":"2.0","id":1,"result":%s}\n' "$HELLO"; sleep 600"#;
    s.connect("stuck", script);
    s.connected("stuck");
    let started = Instant::now();
    let err = s.hosts.call_within("stuck", "projects_home", Value::Null, Duration::from_millis(500)).unwrap_err();
    assert_eq!(err.code(), "hostNotResponding", "{err}");
    assert!(started.elapsed() < Duration::from_secs(3));
    s.hosts.disconnect_all(Duration::from_secs(2));
}
