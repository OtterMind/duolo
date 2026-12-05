//! `duolo serve --stdio` as the desktop drives it: the real program on its standard input and output.

use std::io::BufReader;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use duolo_host::client::Remote;
use serde_json::{json, Value};

fn serve(home: &std::path::Path) -> (Child, std::sync::Arc<Remote>, mpsc::Receiver<(String, Value)>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "--stdio"])
        .env("DUOLO_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, notes) = mpsc::channel();
    let output = BufReader::new(child.stdout.take().unwrap());
    let remote = Remote::start(
        output,
        child.stdin.take().unwrap(),
        move |method, params| {
            let _ = tx.send((method.to_string(), params));
        },
        || {},
    );
    (child, remote, notes)
}

fn exits(child: &mut Child) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    false
}

#[test]
fn serves_the_desktop_and_exits_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (mut child, remote, notes) = serve(&dir.path().join(".duolo"));
    assert!(remote.hello().unwrap().compatible());
    let folder = dir.path().join("shop");
    std::fs::create_dir(&folder).unwrap();
    let project = remote.call("add_project", json!({ "path": folder.display().to_string() })).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (method, params) = notes.recv_timeout(deadline - Instant::now()).expect("no snapshot with the project");
        if method == "snapshot" && params["projects"][0]["id"] == project {
            break;
        }
    }
    remote.shutdown(Duration::from_secs(20)).unwrap();
    assert!(exits(&mut child));
}

#[test]
fn exits_when_the_desktop_goes_away() {
    let dir = tempfile::tempdir().unwrap();
    let (mut child, remote, _notes) = serve(&dir.path().join(".duolo"));
    remote.hello().unwrap();
    drop(remote);
    assert!(exits(&mut child));
}

mod hosts {
    use std::collections::BTreeMap;

    use std::sync::Arc;

    use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};

    use super::*;

    fn entry(id: &str, program: &str, home: &std::path::Path) -> HostEntry {
        let env = BTreeMap::from([("DUOLO_HOME".to_string(), home.display().to_string())]);
        let args = vec!["serve".to_string(), "--stdio".to_string()];
        HostEntry { id: id.into(), name: id.into(), launch: Launch::Command { program: program.into(), args, env } }
    }

    fn statuses() -> (Arc<Hosts>, mpsc::Receiver<(String, Status)>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let hosts = Hosts::new(duolo_core::Paths::at(dir.path().join("desktop")), move |event| {
            if let Event::Status { host, status } = event {
                let _ = tx.send((host, status));
            }
        });
        (hosts, rx, dir)
    }

    fn until(rx: &mpsc::Receiver<(String, Status)>, done: impl Fn(&Status) -> bool) -> Status {
        loop {
            let (_, status) = rx.recv_timeout(Duration::from_secs(30)).expect("no such status");
            if done(&status) {
                return status;
            }
        }
    }

    #[test]
    fn connects_passes_commands_on_and_disconnects() {
        let (hosts, rx, dir) = statuses();
        hosts.connect(entry("dev", env!("CARGO_BIN_EXE_duolo"), &dir.path().join("remote")));
        until(&rx, |s| matches!(s, Status::Connected { .. }));
        let home = hosts.call("dev", "projects_home", Value::Null).unwrap();
        assert!(home.as_str().is_some());
        // Only what a host runs goes through.
        assert!(hosts.call("dev", "set_language", json!({ "language": "en" })).is_err());
        hosts.disconnect_all(Duration::from_secs(20));
        assert_eq!(hosts.list()[0].1, Status::Stopped);
        assert!(hosts.call("dev", "projects_home", Value::Null).is_err());
    }

    #[test]
    fn a_host_that_cannot_start_fails_with_a_reason() {
        let (hosts, rx, dir) = statuses();
        hosts.connect(entry("missing", "/no/such/duolo", &dir.path().join("remote")));
        assert!(matches!(until(&rx, |s| matches!(s, Status::Failed { .. })), Status::Failed { .. }));
    }

    /// A host that answers `hello` and exits, as if its distro were shut down.
    #[cfg(unix)]
    #[test]
    fn a_host_that_goes_away_fails() {
        let (hosts, rx, _dir) = statuses();
        let hello = serde_json::to_string(&duolo_host::rpc::Hello::current()).unwrap();
        let script = r#"read line; printf '{"jsonrpc":"2.0","id":1,"result":%s}\n' "$HELLO"; sleep 1"#;
        let env = BTreeMap::from([("HELLO".to_string(), hello)]);
        let launch = Launch::Command { program: "sh".into(), args: vec!["-c".into(), script.into()], env };
        hosts.connect(HostEntry { id: "brief".into(), name: "brief".into(), launch });
        until(&rx, |s| matches!(s, Status::Connected { .. }));
        until(&rx, |s| matches!(s, Status::Failed { .. }));
    }
}
