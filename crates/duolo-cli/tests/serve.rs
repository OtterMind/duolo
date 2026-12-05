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
    let remote = Remote::start(output, child.stdin.take().unwrap(), move |method, params| {
        let _ = tx.send((method.to_string(), params));
    });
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
