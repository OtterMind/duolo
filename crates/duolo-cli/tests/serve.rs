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

    #[test]
    fn serves_multi_user_toml_over_websocket_and_refuses_unauthenticated_public_bind() {
        use std::io::BufRead as _;

        // Public bind without a token or config is refused immediately.
        let dir = tempfile::tempdir().unwrap();
        let unauth = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "--listen", "0.0.0.0:0"])
            .env("DUOLO_HOME", dir.path().join("unauth"))
            .output()
            .unwrap();
        assert!(!unauth.status.success(), "public bind without token must fail");

        let ws_a = dir.path().join("data/userA");
        let ws_b = dir.path().join("data/userB");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();
        let cfg_path = dir.path().join("server.toml");
        let toml = format!(
            "listen = \"127.0.0.1:0\"\ndata_dir = {:?}\n\n[[users]]\nid = \"userA\"\ntoken = \"tok-a\"\nworkspace = {:?}\n\n[[users]]\nid = \"userB\"\ntoken = \"tok-b\"\nworkspace = {:?}\n",
            dir.path().join("srv-data").display().to_string(),
            ws_a.display().to_string(),
            ws_b.display().to_string(),
        );
        std::fs::write(&cfg_path, toml).unwrap();

        let mut daemon = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "--config", &cfg_path.display().to_string()])
            .env("DUOLO_HOME", dir.path().join("daemon-home"))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        let mut line = String::new();
        let mut reader = BufReader::new(daemon.stdout.take().unwrap());
        reader.read_line(&mut line).unwrap();
        let url_start = line.find("ws://").expect("expected ws:// URL in startup output");
        let url = line[url_start..].split_whitespace().next().unwrap().to_string();

        let (hosts_a, rx_a, _da) = statuses();
        let (hosts_b, rx_b, _db) = statuses();
        hosts_a.connect(HostEntry {
            id: "server:s1".into(),
            name: "S1".into(),
            launch: Launch::Remote { url: url.clone(), token: Some("tok-a".into()) },
        });
        hosts_b.connect(HostEntry {
            id: "server:s1".into(),
            name: "S1".into(),
            launch: Launch::Remote { url, token: Some("tok-b".into()) },
        });
        until(&rx_a, |s| matches!(s, Status::Connected { .. }));
        until(&rx_b, |s| matches!(s, Status::Connected { .. }));

        assert_eq!(hosts_a.call("server:s1", "projects_home", Value::Null).unwrap(), json!(ws_a.display().to_string()));
        assert_eq!(hosts_b.call("server:s1", "projects_home", Value::Null).unwrap(), json!(ws_b.display().to_string()));

        hosts_a.disconnect_all(Duration::from_secs(5));
        hosts_b.disconnect_all(Duration::from_secs(5));
        let _ = daemon.kill();
        let _ = daemon.wait();
    }

    #[test]
    fn starts_detached_background_daemon_reports_status_serves_clients_and_stops_cleanly() {
        struct StopOnDrop {
            home: std::path::PathBuf,
            cfg: std::path::PathBuf,
        }
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                let _ = Command::new(env!("CARGO_BIN_EXE_duolo"))
                    .args(["serve", "stop", "--config", &self.cfg.display().to_string()])
                    .env("DUOLO_HOME", &self.home)
                    .output();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("daemon-home");
        let data_dir = dir.path().join("srv-data");
        let ws_a = dir.path().join("data/userA");
        std::fs::create_dir_all(&ws_a).unwrap();
        let cfg_path = dir.path().join("server.toml");
        let toml = format!(
            "listen = \"127.0.0.1:0\"\ndata_dir = {:?}\n\n[[users]]\nid = \"userA\"\ntoken = \"tok-a\"\nworkspace = {:?}\n",
            data_dir.display().to_string(),
            ws_a.display().to_string(),
        );
        std::fs::write(&cfg_path, toml).unwrap();
        let _cleanup = StopOnDrop { home: home.clone(), cfg: cfg_path.clone() };

        // Start detached in background: parent CLI must exit 0 while the daemon stays alive.
        let started = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "--daemon", "--config", &cfg_path.display().to_string()])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(
            started.status.success(),
            "daemon start failed: stdout={} stderr={}",
            String::from_utf8_lossy(&started.stdout),
            String::from_utf8_lossy(&started.stderr)
        );

        // Starting a second instance for the same data_dir is refused by the single-instance lock.
        let duplicate = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "--daemon", "--config", &cfg_path.display().to_string()])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(!duplicate.status.success(), "duplicate daemon instance must be rejected");

        // `duolo serve status --json` reports the running daemon and its listening URL.
        let status_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "status", "--config", &cfg_path.display().to_string(), "--json"])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(status_out.status.success());
        let status: Value = serde_json::from_slice(&status_out.stdout).unwrap();
        assert_eq!(status["running"], json!(true));
        let url = status["server"]["url"].as_str().expect("daemon URL").to_string();
        assert!(url.starts_with("ws://127.0.0.1:"));

        // Connect as userA over WebSocket, verify workspace, then disconnect client.
        let (hosts, rx, _dh) = statuses();
        hosts.connect(HostEntry {
            id: "server:bg".into(),
            name: "BG".into(),
            launch: Launch::Remote { url, token: Some("tok-a".into()) },
        });
        until(&rx, |s| matches!(s, Status::Connected { .. }));
        assert_eq!(hosts.call("server:bg", "projects_home", Value::Null).unwrap(), json!(ws_a.display().to_string()));
        hosts.disconnect_all(Duration::from_secs(5));

        // After the client disconnects, the background daemon keeps userA's tenant active.
        let after_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "status", "--config", &cfg_path.display().to_string(), "--json"])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(after_out.status.success());
        let after: Value = serde_json::from_slice(&after_out.stdout).unwrap();
        assert_eq!(after["running"], json!(true));
        assert_eq!(after["server"]["activeUsers"], json!(["userA"]));

        // `duolo serve stop` gracefully shuts down the daemon and removes `server.json`.
        let stopped = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "stop", "--config", &cfg_path.display().to_string()])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(stopped.status.success(), "daemon stop failed: stderr={}", String::from_utf8_lossy(&stopped.stderr));
        assert!(!data_dir.join("server.json").exists(), "server.json should be removed on graceful shutdown");

        let final_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "status", "--config", &cfg_path.display().to_string(), "--json"])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(final_out.status.success());
        let final_status: Value = serde_json::from_slice(&final_out.stdout).unwrap();
        assert_eq!(final_status["running"], json!(false));
    }
}
