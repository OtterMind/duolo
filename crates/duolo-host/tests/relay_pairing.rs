//! End-to-end integration test for relay-based server pairing (`duolo://server?v=1&...`):
//! runs an in-process mock relay speaking the exact `/v1/*` HTTP + `/v1/connect` WebSocket protocol of `server/`,
//! connects a multi-user `Server` + `RelayBridge`, claims separate invite links for `userA` (`/data/userA`) and
//! `userB` (`/data/userB`), verifies end-to-end encryption (relay sees no plaintext), multi-user isolation,
//! reconnect persistence, and client revocation.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use duolo_core::Paths;
use duolo_host::hosts::{Event, HostEntry, Hosts, Launch, Status};
use duolo_host::server::{claim_relay_link, DefaultHostFactory, RelayBridge, Server, SingleUserAuth, UserConfig};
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
    seen_bodies: Vec<String>,
    seen_envelopes: Vec<(String, String)>,
    /// When set, `claim-client` substitutes this rogue public key to test client-side MITM detection.
    spoof_desktop_key: Option<String>,
}

struct MockRelay {
    addr: SocketAddr,
    state: Arc<Mutex<RelayState>>,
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
        Self { addr, state, stop }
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
            let advertised_key = st.spoof_desktop_key.clone().unwrap_or_else(|| desktop.public_key.clone());
            let desktop_view = json!({
                "id": desktop.id,
                "name": desktop.name,
                "platform": desktop.platform,
                "online": st.online.contains_key(&desktop.id),
                "publicKey": advertised_key,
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
                        assert!(body.len() <= 256 * 1024, "relay frame exceeded 256 KiB limit: {} bytes", body.len());
                        let mut st = state.lock().unwrap();
                        st.seen_bodies.push(body.to_string());
                        let delivered =
                            json!({ "type": "message", "id": id, "from": my_id, "body": body, "at": 0 }).to_string();
                        st.seen_envelopes.push((to.to_string(), delivered.clone()));
                        if let Some(peer_tx) = st.online.get(to) {
                            let _ = peer_tx.send(delivered);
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

fn wait_status(rx: &mpsc::Receiver<(String, Status)>, pred: impl Fn(&Status) -> bool) -> Status {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let rem = deadline.saturating_duration_since(Instant::now());
        let (_, status) = rx.recv_timeout(rem).expect("timed out waiting for host status");
        if pred(&status) {
            return status;
        }
    }
}

#[test]
fn pairs_multi_user_clients_over_encrypted_relay_and_supports_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let ws_a = dir.path().join("data/userA");
    let ws_b = dir.path().join("data/userB");
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();

    let relay = MockRelay::start();
    let server_data = dir.path().join("srv");
    let server =
        Server::new(server_data.clone(), SingleUserAuth::open(UserConfig::new("default")), DefaultHostFactory::new());
    let bridge = RelayBridge::start(relay.url(), server_data, "Team Box".into(), server.clone()).unwrap();

    // Wait for bridge to connect to relay.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !bridge.status().connected && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(bridge.status().connected, "relay bridge should connect");

    // Issue separate invite links bound to userA (/data/userA) and userB (/data/userB).
    let invite_a = bridge.create_invite(UserConfig::new("userA").with_workspace(&ws_a)).unwrap();
    let invite_b = bridge.create_invite(UserConfig::new("userB").with_workspace(&ws_b)).unwrap();
    assert!(invite_a.link.starts_with("duolo://server?v=1&"));
    assert!(invite_b.link.starts_with("duolo://server?v=1&"));

    let (name_a, creds_a) = claim_relay_link(&invite_a.link, "Alice Mac").unwrap();
    let (name_b, creds_b) = claim_relay_link(&invite_b.link, "Bob Mac").unwrap();
    assert_eq!(name_a, "Team Box");
    assert_eq!(name_b, "Team Box");

    let (tx_a, rx_a) = mpsc::channel();
    let (term_tx_a, term_rx_a) = mpsc::channel::<String>();
    let hosts_a = Hosts::new(Paths::at(dir.path().join("client-a")), move |ev| match ev {
        Event::Status { host, status } => {
            let _ = tx_a.send((host, status));
        }
        Event::Notify { method, params, .. } if method == "terminal" => {
            use base64::Engine as _;
            if let Some(bytes) =
                params["data"].as_str().and_then(|d| base64::engine::general_purpose::STANDARD.decode(d).ok())
            {
                let _ = term_tx_a.send(String::from_utf8_lossy(&bytes).into_owned());
            }
        }
        _ => {}
    });
    let (tx_b, rx_b) = mpsc::channel();
    let hosts_b = Hosts::new(Paths::at(dir.path().join("client-b")), move |ev| {
        if let Event::Status { host, status } = ev {
            let _ = tx_b.send((host, status));
        }
    });

    hosts_a.connect(HostEntry { id: "server:team".into(), name: name_a, launch: Launch::Relay(creds_a.clone()) });
    hosts_b.connect(HostEntry { id: "server:team".into(), name: name_b, launch: Launch::Relay(creds_b.clone()) });

    assert!(matches!(
        wait_status(&rx_a, |s| matches!(s, Status::Connected { .. })),
        Status::Connected { user: Some(ref u), workspace: Some(ref w), .. }
            if u == "userA" && w == &ws_a.display().to_string()
    ));
    assert!(matches!(
        wait_status(&rx_b, |s| matches!(s, Status::Connected { .. })),
        Status::Connected { user: Some(ref u), workspace: Some(ref w), .. }
            if u == "userB" && w == &ws_b.display().to_string()
    ));

    // Each user sees only their own workspace and isolated project list.
    assert_eq!(hosts_a.call("server:team", "projects_home", Value::Null).unwrap(), json!(ws_a.display().to_string()));
    assert_eq!(hosts_b.call("server:team", "projects_home", Value::Null).unwrap(), json!(ws_b.display().to_string()));
    hosts_a.call("server:team", "create_project_folder", json!({ "name": "secret-alpha", "parent": null })).unwrap();
    hosts_b.call("server:team", "create_project_folder", json!({ "name": "secret-beta", "parent": null })).unwrap();
    let snap_a = hosts_a.call("server:team", "snapshot", Value::Null).unwrap();
    let snap_b = hosts_b.call("server:team", "snapshot", Value::Null).unwrap();
    let ids_a: Vec<&str> = snap_a["projects"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    let ids_b: Vec<&str> = snap_b["projects"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    assert_eq!(ids_a, ["secret-alpha"]);
    assert_eq!(ids_b, ["secret-beta"]);

    // Verify large incompressible payloads (> 256 KiB) automatically chunk, transit under the 256 KiB relay frame
    // limit, and reassemble byte-for-byte on the server.
    {
        use base64::Engine as _;
        let mut raw = vec![0u8; 320 * 1024];
        let mut x: u32 = 0x1234_5678;
        for b in &mut raw {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = (x & 0xff) as u8;
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw);
        let saved_path = hosts_a
            .call("server:team", "save_paste", json!({ "name": "big.bin", "data": b64 }))
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(std::fs::read(&saved_path).unwrap(), raw, "chunked large payload must match byte-for-byte");
    }

    // Verify live PTY terminal I/O streams end-to-end encrypted over the relay.
    {
        let created = hosts_a
            .call(
                "server:team",
                "execute",
                json!({ "command": { "type": "create_task", "project": "secret-alpha", "prompt": "" } }),
            )
            .unwrap();
        let task_id = created["task"].as_u64().unwrap();
        let shell_agent =
            hosts_a.call("server:team", "open_shell", json!({ "task": task_id })).unwrap().as_u64().unwrap() as u32;
        hosts_a.call("server:team", "attach", json!({ "task": task_id, "agent": shell_agent })).unwrap();
        hosts_a
            .call(
                "server:team",
                "write",
                json!({ "task": task_id, "agent": shell_agent, "data": "echo RELAY_PTY_OK\n" }),
            )
            .unwrap();
        let pty_deadline = Instant::now() + Duration::from_secs(10);
        let mut saw_pty = false;
        while Instant::now() < pty_deadline {
            if let Ok(chunk) = term_rx_a.recv_timeout(Duration::from_millis(200)) {
                if chunk.contains("RELAY_PTY_OK") {
                    saw_pty = true;
                    break;
                }
            }
        }
        assert!(saw_pty, "expected RELAY_PTY_OK terminal output over encrypted relay");
    }

    // Verify end-to-end encryption: the relay server never sees plaintext project names, RPC methods or PTY output.
    {
        let st = relay.state.lock().unwrap();
        assert!(!st.seen_bodies.is_empty());
        for body in &st.seen_bodies {
            assert!(!body.contains("secret-alpha"), "relay must never see plaintext project names");
            assert!(!body.contains("secret-beta"), "relay must never see plaintext project names");
            assert!(!body.contains("projects_home"), "relay must never see plaintext JSON-RPC");
            assert!(!body.contains("RELAY_PTY_OK"), "relay must never see plaintext terminal output");
        }
    }

    // Verify paired clients view on the host bridge.
    let clients = bridge.clients();
    assert_eq!(clients.len(), 2);
    assert!(clients.iter().any(|c| c.user_id == "userA" && c.online));
    assert!(clients.iter().any(|c| c.user_id == "userB" && c.online));

    // Disconnect and reconnect userA with persisted credentials (no re-pairing required).
    hosts_a.disconnect("server:team", Duration::from_secs(5));
    hosts_a.connect(HostEntry { id: "server:team".into(), name: "Team Box".into(), launch: Launch::Relay(creds_a) });
    assert!(matches!(wait_status(&rx_a, |s| matches!(s, Status::Connected { .. })), Status::Connected { .. }));
    let snap_a2 = hosts_a.call("server:team", "snapshot", Value::Null).unwrap();
    assert_eq!(snap_a2["projects"].as_array().unwrap().len(), 1);

    // Revoke userB: bridge forgets userB and mock relay removes its token so reconnect fails.
    assert!(bridge.revoke_client(&creds_b.device_id).unwrap());
    assert_eq!(bridge.clients().len(), 1);
    hosts_b.disconnect("server:team", Duration::from_secs(5));
    hosts_b.connect(HostEntry { id: "server:team".into(), name: "Team Box".into(), launch: Launch::Relay(creds_b) });
    assert!(matches!(wait_status(&rx_b, |s| matches!(s, Status::Failed { .. })), Status::Failed { .. }));

    hosts_a.disconnect_all(Duration::from_secs(5));
    hosts_b.disconnect_all(Duration::from_secs(5));
    bridge.shutdown();
    server.shutdown();
}

#[test]
fn rejects_relay_mitm_public_key_swap() {
    let dir = tempfile::tempdir().unwrap();
    let relay = MockRelay::start();
    let server_data = dir.path().join("srv");
    let server =
        Server::new(server_data.clone(), SingleUserAuth::open(UserConfig::new("default")), DefaultHostFactory::new());
    let bridge = RelayBridge::start(relay.url(), server_data, "Honest Box".into(), server.clone()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while !bridge.status().connected && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(bridge.status().connected);

    let invite = bridge.create_invite(UserConfig::new("default")).unwrap();
    let rogue = duolo_link::crypto::KeyPair::generate();
    relay.state.lock().unwrap().spoof_desktop_key = Some(rogue.public_base64());

    let err = claim_relay_link(&invite.link, "Client").unwrap_err();
    assert_eq!(
        err.downcast_ref::<duolo_core::UserError>().map(duolo_core::UserError::code),
        Some("linkRefused"),
        "expected UserError::LinkRefused on MITM public key mismatch, got: {err:#}"
    );

    bridge.shutdown();
    server.shutdown();
}

#[test]
fn rejects_replayed_e2e_relay_frames_within_and_across_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let relay = MockRelay::start();
    let server_data = dir.path().join("srv");
    let server =
        Server::new(server_data.clone(), SingleUserAuth::open(UserConfig::new("default")), DefaultHostFactory::new());
    let bridge = RelayBridge::start(relay.url(), server_data, "Replay Box".into(), server.clone()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while !bridge.status().connected && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(bridge.status().connected);
    let host_device_id = bridge.status().device_id.expect("host device_id");

    let invite = bridge.create_invite(UserConfig::new("alice").with_workspace(&ws_dir)).unwrap();
    let (name, creds) = claim_relay_link(&invite.link, "Alice Mac").unwrap();

    let (tx, rx) = mpsc::channel();
    let hosts = Hosts::new(Paths::at(dir.path().join("client")), move |ev| {
        if let Event::Status { host, status } = ev {
            let _ = tx.send((host, status));
        }
    });
    hosts.connect(HostEntry { id: "server:replay".into(), name, launch: Launch::Relay(creds.clone()) });
    assert!(matches!(wait_status(&rx, |s| matches!(s, Status::Connected { .. })), Status::Connected { .. }));

    hosts.call("server:replay", "create_project_folder", json!({ "name": "replay-proj", "parent": null })).unwrap();
    hosts
        .call(
            "server:replay",
            "execute",
            json!({ "command": { "type": "create_task", "project": "replay-proj", "prompt": "" } }),
        )
        .unwrap();

    let captured_to_host: Vec<String> = relay
        .state
        .lock()
        .unwrap()
        .seen_envelopes
        .iter()
        .filter(|(to, _)| to == &host_device_id)
        .map(|(_, env)| env.clone())
        .collect();
    assert!(!captured_to_host.is_empty(), "expected captured encrypted envelopes to host");

    // 1. In-session replay: replay every captured client->host frame (including Open and create_task)
    // while the client session is still active. The session must stay alive and create_task must not re-run.
    {
        let st = relay.state.lock().unwrap();
        let host_tx = st.online.get(&host_device_id).expect("host online");
        for env in &captured_to_host {
            host_tx.send(env.clone()).unwrap();
        }
    }
    let snap = hosts.call("server:replay", "snapshot", Value::Null).unwrap();
    assert_eq!(
        snap["projects"][0]["tasks"].as_array().unwrap().len(),
        1,
        "in-session replay must not re-execute create_task"
    );

    // 2. Cross-session replay: after the client disconnects cleanly, replaying the captured Open + Msg
    // sequence must be rejected by `seen_sessions` without spawning a ghost session or creating another task.
    hosts.disconnect_all(Duration::from_secs(5));
    thread::sleep(Duration::from_millis(100));
    {
        let st = relay.state.lock().unwrap();
        let host_tx = st.online.get(&host_device_id).expect("host online");
        for env in &captured_to_host {
            host_tx.send(env.clone()).unwrap();
        }
    }
    thread::sleep(Duration::from_millis(150));

    // Reconnect legitimately with a fresh session ID and verify task count is still 1.
    hosts.connect(HostEntry { id: "server:replay".into(), name: "Replay Box".into(), launch: Launch::Relay(creds) });
    assert!(matches!(wait_status(&rx, |s| matches!(s, Status::Connected { .. })), Status::Connected { .. }));
    let snap_after = hosts.call("server:replay", "snapshot", Value::Null).unwrap();
    assert_eq!(
        snap_after["projects"][0]["tasks"].as_array().unwrap().len(),
        1,
        "cross-session replay must not re-execute create_task"
    );

    hosts.disconnect_all(Duration::from_secs(5));
    bridge.shutdown();
    server.shutdown();
}
