//! Real-binary CLI end-to-end test for `duolo serve -d --relay`, `status`, `link`, `clients`, `revoke`, and `stop`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_host::server::claim_relay_link;
use serde_json::{json, Value};
use tungstenite::Message;
use uuid::Uuid;

struct MockDevice {
    id: String,
    token: String,
    name: String,
    platform: String,
    public_key: String,
}

#[derive(Default)]
struct RelayState {
    tokens: HashMap<String, String>,
    devices: HashMap<String, MockDevice>,
    pairings: HashMap<String, String>,
    online: HashMap<String, mpsc::Sender<String>>,
}

struct MockRelay {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl MockRelay {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(RelayState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let st = state.clone();
        let sp = stop.clone();
        thread::spawn(move || {
            for incoming in listener.incoming() {
                if sp.load(Ordering::Acquire) {
                    break;
                }
                let Ok(stream) = incoming else { continue };
                if sp.load(Ordering::Acquire) {
                    break;
                }
                let st = st.clone();
                let sp = sp.clone();
                thread::spawn(move || handle_conn(stream, st, sp));
            }
        });
        Self { addr, stop }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for MockRelay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
    }
}

fn handle_conn(mut stream: TcpStream, state: Arc<Mutex<RelayState>>, stop: Arc<AtomicBool>) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut peek = [0u8; 64];
    let Ok(n) = stream.peek(&mut peek) else { return };
    if peek[..n].starts_with(b"GET /v1/connect") {
        handle_ws(stream, state, stop);
        return;
    }
    let (head, body) = read_http(&mut stream);
    let first = head.lines().next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let path = parts.next().unwrap_or_default();
    let bearer = head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        if !k.trim().eq_ignore_ascii_case("authorization") {
            return None;
        }
        v.trim().strip_prefix("Bearer ").map(str::trim)
    });

    match (method, path) {
        ("POST", "/v1/auth/sign-in/anonymous") => {
            let tok = format!("tok-{}", Uuid::new_v4().simple());
            state.lock().unwrap().tokens.insert(tok.clone(), String::new());
            write_json(&mut stream, "200 OK", &json!({ "token": tok }));
        }
        ("POST", "/v1/devices") => {
            let Some(tok) = bearer else {
                write_json(&mut stream, "401 Unauthorized", &json!({ "error": "unauthorized" }));
                return;
            };
            let v: Value = serde_json::from_str(&body).unwrap_or_default();
            let id = format!("dev-{}", Uuid::new_v4().simple());
            let dev = MockDevice {
                id: id.clone(),
                token: tok.to_string(),
                name: v["name"].as_str().unwrap_or("Host").to_string(),
                platform: v["platform"].as_str().unwrap_or("mac").to_string(),
                public_key: v["publicKey"].as_str().unwrap_or_default().to_string(),
            };
            let mut st = state.lock().unwrap();
            st.tokens.insert(tok.to_string(), id.clone());
            st.devices.insert(id.clone(), dev);
            write_json(
                &mut stream,
                "200 OK",
                &json!({ "device": { "id": id, "name": v["name"], "platform": v["platform"], "online": false } }),
            );
        }
        ("GET", "/v1/devices") => {
            let Some(tok) = bearer else {
                write_json(&mut stream, "401 Unauthorized", &json!({ "error": "unauthorized" }));
                return;
            };
            let st = state.lock().unwrap();
            let Some(me) = st.tokens.get(tok).cloned().filter(|s| !s.is_empty()) else {
                write_json(&mut stream, "401 Unauthorized", &json!({ "error": "unauthorized" }));
                return;
            };
            let list: Vec<Value> = st
                .devices
                .values()
                .map(|d| {
                    json!({
                        "id": d.id,
                        "name": d.name,
                        "platform": d.platform,
                        "online": st.online.contains_key(&d.id),
                        "publicKey": d.public_key,
                    })
                })
                .collect();
            write_json(&mut stream, "200 OK", &json!({ "me": me, "devices": list }));
        }
        ("POST", "/v1/pairings") | ("POST", "/v1/pairings/client") => {
            let Some(tok) = bearer else {
                write_json(&mut stream, "401 Unauthorized", &json!({ "error": "unauthorized" }));
                return;
            };
            let mut st = state.lock().unwrap();
            let Some(me) = st.tokens.get(tok).cloned().filter(|s| !s.is_empty()) else {
                write_json(&mut stream, "401 Unauthorized", &json!({ "error": "unauthorized" }));
                return;
            };
            let code = Uuid::new_v4().simple().to_string()[..8].to_uppercase();
            st.pairings.insert(code.clone(), me);
            write_json(&mut stream, "200 OK", &json!({ "code": code }));
        }
        ("POST", "/v1/pairings/claim-client") => {
            let v: Value = serde_json::from_str(&body).unwrap_or_default();
            let code = v["code"].as_str().unwrap_or_default();
            let mut st = state.lock().unwrap();
            let Some(desktop_id) = st.pairings.remove(code) else {
                write_json(&mut stream, "404 Not Found", &json!({ "error": "invalidPairingCode" }));
                return;
            };
            let Some(desktop) = st.devices.get(&desktop_id) else {
                write_json(&mut stream, "404 Not Found", &json!({ "error": "invalidPairingCode" }));
                return;
            };
            let desktop_view = json!({
                "id": desktop.id,
                "name": desktop.name,
                "platform": desktop.platform,
                "online": st.online.contains_key(&desktop.id),
                "publicKey": desktop.public_key,
            });
            let cid = format!("cli-{}", Uuid::new_v4().simple());
            let ctok = format!("ctok-{}", Uuid::new_v4().simple());
            let cname = v["device"]["name"].as_str().unwrap_or("Client").to_string();
            let cpub = v["device"]["publicKey"].as_str().unwrap_or_default().to_string();
            st.tokens.insert(ctok.clone(), cid.clone());
            st.devices.insert(
                cid.clone(),
                MockDevice {
                    id: cid.clone(),
                    token: ctok.clone(),
                    name: cname.clone(),
                    platform: "client".to_string(),
                    public_key: cpub,
                },
            );
            write_json(
                &mut stream,
                "200 OK",
                &json!({
                    "token": ctok,
                    "device": { "id": cid, "name": cname, "platform": "client", "online": false },
                    "desktop": desktop_view,
                }),
            );
        }
        ("DELETE", p) if p.starts_with("/v1/devices/") => {
            let target = p.trim_start_matches("/v1/devices/");
            let mut st = state.lock().unwrap();
            if let Some(dev) = st.devices.remove(target) {
                st.tokens.remove(&dev.token);
            }
            st.online.remove(target);
            for tx in st.online.values() {
                let _ = tx.send(json!({ "type": "removed", "device": target }).to_string());
            }
            write_json(&mut stream, "200 OK", &json!({ "ok": true }));
        }
        _ => write_json(&mut stream, "404 Not Found", &json!({ "error": "notFound" })),
    }
}

#[allow(clippy::result_large_err)]
fn handle_ws(stream: TcpStream, state: Arc<Mutex<RelayState>>, stop: Arc<AtomicBool>) {
    let mut authed: Option<String> = None;
    let st_hdr = state.clone();
    let accepted = tungstenite::accept_hdr(
        stream,
        |req: &tungstenite::handshake::server::Request,
         resp: tungstenite::handshake::server::Response|
         -> Result<tungstenite::handshake::server::Response, tungstenite::handshake::server::ErrorResponse> {
            let token = req
                .headers()
                .get("authorization")
                .and_then(|h| h.to_str().ok())
                .and_then(|h| h.strip_prefix("Bearer "))
                .map(str::trim);
            let dev_id = token.and_then(|t| st_hdr.lock().unwrap().tokens.get(t).cloned()).filter(|s| !s.is_empty());
            match dev_id {
                Some(id) => {
                    authed = Some(id);
                    Ok(resp)
                }
                None => {
                    let mut denied = tungstenite::http::Response::new(Some("unauthorized".to_string()));
                    *denied.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
                    Err(denied)
                }
            }
        },
    );
    let Ok(mut ws) = accepted else { return };
    let Some(my_id) = authed else { return };
    let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(15)));

    let (tx, rx) = mpsc::channel::<String>();
    let peers: Vec<Value> = {
        let mut st = state.lock().unwrap();
        st.online.insert(my_id.clone(), tx);
        for (peer_id, peer_tx) in &st.online {
            if peer_id != &my_id {
                let _ = peer_tx.send(json!({ "type": "presence", "device": my_id, "online": true }).to_string());
            }
        }
        st.devices
            .values()
            .filter(|d| d.id != my_id)
            .map(|d| json!({ "id": d.id, "name": d.name, "platform": d.platform, "online": st.online.contains_key(&d.id) }))
            .collect()
    };
    let _ = ws.send(Message::Text(json!({ "type": "hello", "device": my_id, "peers": peers }).to_string().into()));

    while !stop.load(Ordering::Acquire) {
        let mut removed = false;
        while let Ok(out) = rx.try_recv() {
            if out.contains(r#""type":"removed""#) && out.contains(&my_id) {
                removed = true;
            }
            if ws.send(Message::Text(out.into())).is_err() {
                removed = true;
                break;
            }
        }
        if removed {
            break;
        }
        match ws.read() {
            Ok(Message::Text(text)) => {
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                match v["type"].as_str() {
                    Some("ping") => {
                        let _ = ws.send(Message::Text(json!({ "type": "pong", "at": 0 }).to_string().into()));
                    }
                    Some("send") => {
                        let to = v["to"].as_str().unwrap_or_default();
                        let id = v["id"].as_str().unwrap_or_default();
                        let body = v["body"].as_str().unwrap_or_default();
                        let st = state.lock().unwrap();
                        if let Some(peer_tx) = st.online.get(to) {
                            let _ = peer_tx.send(
                                json!({ "type": "message", "id": id, "from": my_id, "body": body, "at": 0 })
                                    .to_string(),
                            );
                        } else {
                            let _ = ws.send(Message::Text(
                                json!({ "type": "error", "code": "offline", "id": id }).to_string().into(),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
    }

    let mut st = state.lock().unwrap();
    st.online.remove(&my_id);
    for peer_tx in st.online.values() {
        let _ = peer_tx.send(json!({ "type": "presence", "device": my_id, "online": false }).to_string());
    }
}

fn read_http(stream: &mut TcpStream) -> (String, String) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    let mut header_end = None;
    while buf.len() < 16384 {
        let Ok(n) = stream.read(&mut chunk) else { break };
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos);
            break;
        }
    }
    let Some(end) = header_end else {
        return (String::from_utf8_lossy(&buf).into_owned(), String::new());
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let len = head
        .lines()
        .skip(1)
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
        })
        .unwrap_or(0);
    let mut body = buf[end + 4..].to_vec();
    while body.len() < len {
        let Ok(n) = stream.read(&mut chunk) else { break };
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    (head, String::from_utf8_lossy(&body[..body.len().min(len)]).into_owned())
}

fn write_json(stream: &mut TcpStream, status: &str, value: &Value) {
    let body = value.to_string();
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

#[test]
fn serves_daemon_with_relay_link_clients_and_revoke() {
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

    let relay = MockRelay::start();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data_dir = dir.path().join("srv-data");
    let ws_a = dir.path().join("data/userA");
    std::fs::create_dir_all(&ws_a).unwrap();
    let cfg_path = dir.path().join("server.toml");
    let toml = format!(
        "listen = \"127.0.0.1:0\"\ndata_dir = {:?}\nrelay = {:?}\n\n[[users]]\nid = \"userA\"\ntoken = \"tok-a\"\nworkspace = {:?}\n",
        data_dir.display().to_string(),
        relay.url(),
        ws_a.display().to_string(),
    );
    std::fs::write(&cfg_path, toml).unwrap();
    let _cleanup = StopOnDrop { home: home.clone(), cfg: cfg_path.clone() };

    let start = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "-d", "--config", &cfg_path.display().to_string()])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(
        start.status.success(),
        "daemon start failed: stdout={} stderr={}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );

    // Wait until `duolo serve status --json` reports `relay.connected == true`.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let out = Command::new(env!("CARGO_BIN_EXE_duolo"))
            .args(["serve", "status", "--config", &cfg_path.display().to_string(), "--json"])
            .env("DUOLO_HOME", &home)
            .output()
            .unwrap();
        assert!(out.status.success());
        let val: Value = serde_json::from_slice(&out.stdout).unwrap();
        if val["server"]["relay"]["connected"] == json!(true) {
            break;
        }
        assert!(Instant::now() < deadline, "relay did not connect: {val}");
        thread::sleep(Duration::from_millis(50));
    }

    // `duolo serve status --json` WITHOUT `--config` or `--data-dir` discovers the custom daemon via
    // `<DUOLO_HOME>/active-server.json`.
    let auto_status = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "status", "--json"])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(auto_status.status.success());
    let auto_val: Value = serde_json::from_slice(&auto_status.stdout).unwrap();
    assert_eq!(auto_val["running"], json!(true));

    // Requesting a conflicting workspace for `userA` (configured with `ws_a` in `server.toml`) is rejected (409).
    let conflict_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args([
            "serve",
            "link",
            "--user",
            "userA",
            "--workspace",
            &dir.path().join("other-ws").display().to_string(),
            "--config",
            &cfg_path.display().to_string(),
        ])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(!conflict_out.status.success(), "conflicting workspace override for configured user must fail");

    // Generate invite link for userA via CLI.
    let link_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "link", "--user", "userA", "--config", &cfg_path.display().to_string(), "--json"])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(link_out.status.success(), "serve link failed: {}", String::from_utf8_lossy(&link_out.stderr));
    let invite: Value = serde_json::from_slice(&link_out.stdout).unwrap();
    let link = invite["link"].as_str().expect("invite link");
    assert!(link.starts_with("duolo://server?v=1&"));
    assert_eq!(invite["userId"], json!("userA"));
    assert_eq!(invite["workspace"], json!(ws_a.display().to_string()));

    // Claim invite link and connect a real `Hosts` client over relay.
    let (name, creds) = claim_relay_link(link, "CLI Test Mac").unwrap();
    let (tx, rx) = mpsc::channel();
    let hosts = Hosts::new(Paths::at(dir.path().join("client")), move |ev| {
        if let Event::Status { host, status } = ev {
            let _ = tx.send((host, status));
        }
    });
    hosts.connect(HostEntry { id: "server:cli".into(), name, launch: Launch::Relay(creds.clone()) });
    let wait_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let rem = wait_deadline.saturating_duration_since(Instant::now());
        let (_, status) = rx.recv_timeout(rem).expect("client never connected");
        if matches!(status, Status::Connected { .. }) {
            break;
        }
    }
    assert_eq!(hosts.call("server:cli", "projects_home", Value::Null).unwrap(), json!(ws_a.display().to_string()));

    // `duolo serve clients --json` lists the newly paired client.
    let clients_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "clients", "--config", &cfg_path.display().to_string(), "--json"])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(clients_out.status.success());
    let clients: Value = serde_json::from_slice(&clients_out.stdout).unwrap();
    assert_eq!(clients.as_array().unwrap().len(), 1);
    assert_eq!(clients[0]["deviceId"], json!(creds.device_id));
    assert_eq!(clients[0]["userId"], json!("userA"));
    assert_eq!(clients[0]["online"], json!(true));

    // `duolo serve revoke <device>` removes the client cleanly.
    let revoke_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "revoke", &creds.device_id, "--config", &cfg_path.display().to_string()])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(revoke_out.status.success());
    let clients_after = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "clients", "--config", &cfg_path.display().to_string(), "--json"])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    let after: Value = serde_json::from_slice(&clients_after.stdout).unwrap();
    assert!(after.as_array().unwrap().is_empty());

    hosts.disconnect_all(Duration::from_secs(5));
    let stop_out = Command::new(env!("CARGO_BIN_EXE_duolo"))
        .args(["serve", "stop", "--config", &cfg_path.display().to_string()])
        .env("DUOLO_HOME", &home)
        .output()
        .unwrap();
    assert!(stop_out.status.success());
}
