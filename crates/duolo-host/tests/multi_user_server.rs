//! End-to-end integration tests for the persistent multi-user WebSocket server (`WsServer`) and desktop `Hosts`
//! (`Launch::Remote`).

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use duolo_core::Paths;
use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_host::server::{DefaultHostFactory, Server, StaticAuth, UserConfig, WsServer};
use serde_json::{json, Value};

fn new_hosts(dir: &std::path::Path) -> (Arc<Hosts>, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel();
    let hosts = Hosts::new(Paths::at(dir), move |event| {
        let _ = tx.send(event);
    });
    (hosts, rx)
}

fn wait_status(rx: &mpsc::Receiver<Event>, host_id: &str, matches: impl Fn(&Status) -> bool) -> Status {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let event = rx.recv_timeout(left).expect("timed out waiting for host status");
        if let Event::Status { host, status } = event {
            if host == host_id && matches(&status) {
                return status;
            }
        }
    }
}

#[test]
fn multi_user_ws_server_isolates_projects_workspaces_and_persists_across_client_disconnects() {
    let dir = tempfile::tempdir().unwrap();
    let ws_a = dir.path().join("data/userA");
    let ws_b = dir.path().join("data/userB");
    std::fs::create_dir_all(ws_a.join("discovered-a")).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();
    duolo_git::init_repo(&ws_a.join("discovered-a")).unwrap();

    // Create a local origin repository with one commit so User B can test remote `clone_project` into `/data/userB`.
    let origin_repo = dir.path().join("upstream/seed.git");
    std::fs::create_dir_all(&origin_repo).unwrap();
    duolo_git::init_repo(&origin_repo).unwrap();
    std::fs::write(origin_repo.join("README.md"), "hello\n").unwrap();
    let _ = duolo_git::commit_changes(&origin_repo, "initial commit").unwrap();

    let auth = StaticAuth::new()
        .with_user("tok-user-a", UserConfig::new("userA").with_workspace(&ws_a))
        .with_user("tok-user-b", UserConfig::new("userB").with_workspace(&ws_b));
    let server = Server::new(dir.path().join("server-data"), auth, DefaultHostFactory::new());
    let mut handle = WsServer::bind("127.0.0.1:0", server).unwrap().spawn();
    let url = handle.url();

    // Plain HTTP `/healthz` responds with 200 OK on the same port.
    let mut probe = TcpStream::connect(handle.local_addr()).unwrap();
    probe.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
    let mut health = String::new();
    probe.read_to_string(&mut health).unwrap();
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
    assert!(health.contains("{\"status\":\"ok\"}"), "{health}");

    // Desktop A connects as userA; Desktop B connects as userB.
    let (hosts_a, rx_a) = new_hosts(&dir.path().join("desktop-a"));
    let (hosts_b, rx_b) = new_hosts(&dir.path().join("desktop-b"));
    hosts_a.connect(HostEntry {
        id: "server:one".into(),
        name: "Server 1".into(),
        launch: Launch::Remote { url: url.clone(), token: Some("tok-user-a".into()) },
    });
    hosts_b.connect(HostEntry {
        id: "server:one".into(),
        name: "Server 1".into(),
        launch: Launch::Remote { url: url.clone(), token: Some("tok-user-b".into()) },
    });

    let status_a = wait_status(&rx_a, "server:one", |s| matches!(s, Status::Connected { .. }));
    let status_b = wait_status(&rx_b, "server:one", |s| matches!(s, Status::Connected { .. }));
    assert!(
        matches!(&status_a, Status::Connected { user: Some(u), workspace: Some(w), .. } if u == "userA" && w == &ws_a.display().to_string()),
        "{status_a:?}"
    );
    assert!(
        matches!(&status_b, Status::Connected { user: Some(u), workspace: Some(w), .. } if u == "userB" && w == &ws_b.display().to_string()),
        "{status_b:?}"
    );

    // User A opens multiple projects and starts a running shell session on the server.
    assert_eq!(hosts_a.call("server:one", "projects_home", Value::Null).unwrap(), json!(ws_a.display().to_string()));
    let repos_a = hosts_a.call("server:one", "discover_repos", Value::Null).unwrap();
    assert_eq!(repos_a[0]["name"], json!("discovered-a"));
    hosts_a.call("server:one", "create_project_folder", json!({ "name": "alpha-1", "parent": null })).unwrap();
    hosts_a.call("server:one", "create_project_folder", json!({ "name": "alpha-2", "parent": null })).unwrap();

    let created = hosts_a
        .call(
            "server:one",
            "execute",
            json!({ "command": { "type": "create_task", "project": "alpha-1", "prompt": "" } }),
        )
        .unwrap();
    let task_a = created["task"].as_u64().unwrap();
    let _shell = hosts_a.call("server:one", "open_shell", json!({ "task": task_a })).unwrap();

    // User B browses folders, creates a project and clones `origin_repo` into `/data/userB`.
    let listed_b = hosts_b.call("server:one", "list_folders", json!({ "path": null })).unwrap();
    assert!(listed_b["entries"].as_array().unwrap().is_empty());
    hosts_b.call("server:one", "create_project_folder", json!({ "name": "beta-1", "parent": null })).unwrap();
    hosts_b
        .call("server:one", "clone_project", json!({ "url": origin_repo.display().to_string(), "parent": null }))
        .unwrap();

    let snap_a = hosts_a.call("server:one", "snapshot", Value::Null).unwrap();
    let snap_b = hosts_b.call("server:one", "snapshot", Value::Null).unwrap();
    let projects_a: Vec<&str> =
        snap_a["projects"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    let projects_b: Vec<&str> =
        snap_b["projects"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    assert_eq!(projects_a.len(), 2);
    assert!(projects_a.contains(&"alpha-1") && projects_a.contains(&"alpha-2"));
    assert_eq!(projects_b.len(), 2);
    assert!(projects_b.contains(&"beta-1") && projects_b.contains(&"seed"));

    // Desktop A disconnects completely: User A's projects and running shell session persist on the server!
    hosts_a.disconnect_all(Duration::from_secs(5));
    let tenant_a = handle.server().active_tenant("userA").expect("userA tenant stays alive");
    assert!(tenant_a.state().engine().live_agent_count() >= 1, "shell keeps running after client quit");

    // Reconnecting User A from a fresh client sees both projects and the active task right away.
    let (hosts_a2, rx_a2) = new_hosts(&dir.path().join("desktop-a2"));
    hosts_a2.connect(HostEntry {
        id: "server:one".into(),
        name: "Server 1".into(),
        launch: Launch::Remote { url, token: Some("tok-user-a".into()) },
    });
    wait_status(&rx_a2, "server:one", |s| matches!(s, Status::Connected { .. }));
    let snap_a2 = hosts_a2.call("server:one", "snapshot", Value::Null).unwrap();
    assert_eq!(snap_a2["projects"].as_array().unwrap().len(), 2);

    hosts_a2.disconnect_all(Duration::from_secs(5));
    hosts_b.disconnect_all(Duration::from_secs(5));
    handle.shutdown();
}

#[test]
fn invalid_token_reports_host_unauthorized() {
    let dir = tempfile::tempdir().unwrap();
    let auth = StaticAuth::new().with_user("good-token", UserConfig::new("alice"));
    let server = Server::new(dir.path().join("server-data"), auth, DefaultHostFactory::new());
    let mut handle = WsServer::bind("127.0.0.1:0", server).unwrap().spawn();

    let (hosts, rx) = new_hosts(&dir.path().join("desktop"));
    hosts.connect(HostEntry {
        id: "server:bad".into(),
        name: "Prod Server".into(),
        launch: Launch::Remote { url: handle.url(), token: Some("wrong-token".into()) },
    });
    let status = wait_status(&rx, "server:bad", |s| matches!(s, Status::Failed { .. }));
    match status {
        Status::Failed { error } => assert_eq!(error.code(), "hostUnauthorized"),
        other => panic!("expected Failed(hostUnauthorized), got {other:?}"),
    }

    handle.shutdown();
}

#[test]
fn rejects_browser_origin_cswsh_and_unsafe_user_ids_and_isolates_default_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let auth = duolo_host::server::SingleUserAuth::open(UserConfig::new("default"));
    let server = Server::new(dir.path().join("server-data"), auth, DefaultHostFactory::new());
    let mut handle = WsServer::bind("127.0.0.1:0", server).unwrap().with_control("ctrl-secret", None).spawn();

    // Browser-originated WebSocket upgrades (`Origin:` header) are rejected with 403 Forbidden even on open loopback.
    let mut cswsh = TcpStream::connect(handle.local_addr()).unwrap();
    cswsh
        .write_all(
            b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
        )
        .unwrap();
    let mut resp = String::new();
    cswsh.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 403"), "expected 403 Forbidden for browser Origin, got: {resp}");

    // Browser-originated `/admin/status` requests with `Origin:` are also rejected with 403 Forbidden.
    let mut admin_origin = TcpStream::connect(handle.local_addr()).unwrap();
    admin_origin
        .write_all(
            b"GET /admin/status HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.example\r\nAuthorization: Bearer ctrl-secret\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    let mut admin_resp = String::new();
    admin_origin.read_to_string(&mut admin_resp).unwrap();
    assert!(admin_resp.starts_with("HTTP/1.1 403"), "expected 403 Forbidden for admin Origin, got: {admin_resp}");
    handle.shutdown();

    // Unsafe user IDs (leading/trailing whitespace, trailing dot, Windows reserved device names) are rejected.
    for bad in [" alice", "alice ", ".hidden", "alice.", "CON", "nul.txt", "com1", "../escape"] {
        assert!(UserConfig::new(bad).validate().is_err(), "expected {bad:?} to be rejected");
    }

    // Two multi-user tenants without explicit `workspace` receive separate isolated default workspaces.
    let auth2 = StaticAuth::new().with_user("tok-1", UserConfig::new("u1")).with_user("tok-2", UserConfig::new("u2"));
    let server2 = Server::new(dir.path().join("multi-default-ws"), auth2, DefaultHostFactory::new());
    let t1 = server2.tenant_for(&UserConfig::new("u1")).unwrap();
    let t2 = server2.tenant_for(&UserConfig::new("u2")).unwrap();
    assert_ne!(t1.state().projects_dir(), t2.state().projects_dir());
    server2.shutdown();
}
