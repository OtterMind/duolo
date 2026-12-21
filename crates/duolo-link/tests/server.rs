//! 和真的服务器走一遍：电脑连上、生成配对码；模拟手机领取配对码、连上转发，加密发 `sync` 和一条命令，收到总览和结果；
//! 再经隧道打开电脑本机的网页（本机起一个小网页服务）。
//!
//! 要一台本机的服务器（server/，`docker compose up -d` 之后 `pnpm dev`），地址放在 `DUOLO_TEST_SERVER`：
//!   DUOLO_TEST_SERVER=http://127.0.0.1:8787 cargo test -p duolo-link --test server -- --ignored
//!
//! 再起一个连同一个数据库的实例、地址放在 `DUOLO_TEST_SERVER_2` 时，手机连那一台（主备切换时的样子）。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use duolo_core::wire::{Overview, ProjectOverview};
use duolo_core::{Command, CommandResult, Paths, TaskEvent, TaskId};
use duolo_link::{crypto, Host, Link, Options, Status};
use hkdf::Hkdf;
use serde_json::{json, Value};
use sha2::Sha256;
use tungstenite::Message;
use x25519_dalek::{PublicKey, StaticSecret};

type Socket = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

#[derive(Default)]
struct FakeHost {
    commands: Mutex<Vec<Command>>,
}

impl Host for FakeHost {
    fn overview(&self) -> Overview {
        let project = ProjectOverview {
            id: "shop".into(),
            name: "shop".into(),
            branch: "main".into(),
            branches: vec![],
            host: None,
            missing: vec![],
            agents: None,
            repos: Vec::new(),
            repo_bases: Default::default(),
            quick: false,
        };
        Overview {
            projects: vec![project],
            writer: "writer".into(),
            reviewer: "reviewer".into(),
            ..Overview::default()
        }
    }
    fn events_since(&self, _task: TaskId, _after: u64) -> Vec<TaskEvent> {
        Vec::new()
    }
    fn review(&self, _task: TaskId) -> Option<(u64, String)> {
        None
    }
    fn execute(&self, _id: &str, command: Command) -> CommandResult {
        self.commands.lock().unwrap().push(command);
        // 像建任务一样要一会儿：这期间手机重发的同一条不能再执行。
        std::thread::sleep(Duration::from_secs(1));
        CommandResult { ok: true, task: Some(TaskId(7)), error: None, ..Default::default() }
    }
    fn localhost_enabled(&self) -> bool {
        true
    }
}

/// 本机的小网页服务：回一次固定的页面。返回端口。
fn serve_once(page: &'static str) -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 4096];
        let _ = stream.read(&mut request);
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
    });
    port
}

fn query<'a>(link: &'a str, name: &str) -> &'a str {
    link.split(['?', '&']).find_map(|kv| kv.strip_prefix(&format!("{name}="))).unwrap()
}

fn b64url(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text).unwrap()
}

/// 手机这边的两把密钥（和电脑算的一样：info 里先电脑公钥、后手机公钥）。
fn phone_keys(phone: &StaticSecret, desktop: &[u8; 32], secret: &[u8]) -> ([u8; 32], [u8; 32]) {
    let shared = phone.diffie_hellman(&PublicKey::from(*desktop));
    let phone_public = PublicKey::from(phone).to_bytes();
    let derive = |direction: &str| {
        let mut info = format!("duolo/v1 {direction}").into_bytes();
        info.extend_from_slice(desktop);
        info.extend_from_slice(&phone_public);
        let mut key = [0u8; 32];
        Hkdf::<Sha256>::new(Some(secret), shared.as_bytes()).expand(&info, &mut key).unwrap();
        key
    };
    (derive("phone->desktop"), derive("desktop->phone"))
}

#[test]
#[ignore = "needs a local server in DUOLO_TEST_SERVER"]
fn pairs_and_talks_through_a_real_server() {
    exercise_pairing(Decision::Approve);
}

#[test]
#[ignore = "needs a local server in DUOLO_TEST_SERVER"]
fn rejected_phone_cannot_reuse_the_request_or_session() {
    exercise_pairing(Decision::Reject);
}

#[test]
#[ignore = "needs a local server in DUOLO_TEST_SERVER"]
fn a_replacement_code_revokes_the_previous_unapproved_session() {
    exercise_pairing(Decision::Replace);
}

enum Decision {
    Approve,
    Reject,
    Replace,
}

fn exercise_pairing(decision: Decision) {
    let server = std::env::var("DUOLO_TEST_SERVER").expect("set DUOLO_TEST_SERVER");
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(FakeHost::default());
    let options = Options {
        paths: Paths::at(dir.path()),
        server: server.clone(),
        name: "Test Mac".into(),
        platform: "mac".into(),
    };
    let link = Link::start(options, host.clone());
    let deadline = Instant::now() + Duration::from_secs(60);
    while link.status() != Status::Online {
        assert!(Instant::now() < deadline, "desktop did not connect: {:?}", link.status());
        std::thread::sleep(Duration::from_millis(100));
    }

    // 手机扫码：领取配对码，登记成同一个账号下的设备。
    let pairing = link.pair().unwrap();
    assert!(pairing.svg.contains("<svg"));
    let code = query(&pairing.link, "code");
    let desktop_key: [u8; 32] = b64url(query(&pairing.link, "key")).try_into().unwrap();
    let secret = b64url(query(&pairing.link, "secret"));
    let phone = StaticSecret::random_from_rng(rand_core::OsRng);
    let phone_public = crypto::base64(&PublicKey::from(&phone).to_bytes());
    let claim: Value = ureq::post(format!("{server}/v1/pairings/claim"))
        .send_json(
            json!({ "code": code, "device": { "name": "Test iPhone", "platform": "ios", "publicKey": phone_public } }),
        )
        .unwrap()
        .body_mut()
        .read_json()
        .unwrap();
    let token = claim["token"].as_str().unwrap();
    let me = claim["device"]["id"].as_str().unwrap().to_string();
    let desktop = claim["desktop"]["id"].as_str().unwrap().to_string();
    assert_eq!(claim["desktop"]["publicKey"].as_str().unwrap(), crypto::base64(&desktop_key));
    let (to_desktop, from_desktop) = phone_keys(&phone, &desktop_key, &secret);

    // 手机连的实例：给了第二台就连第二台，电脑在第一台上。
    let phone_server = std::env::var("DUOLO_TEST_SERVER_2").unwrap_or_else(|_| server.clone());
    let ws_url = phone_server.replacen("http", "ws", 1) + "/v1/connect?token=" + token;
    let (mut socket, _) = tungstenite::connect(ws_url).unwrap();
    if let tungstenite::stream::MaybeTlsStream::Plain(tcp) = socket.get_ref() {
        tcp.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    }
    if let tungstenite::stream::MaybeTlsStream::Rustls(tls) = socket.get_ref() {
        tls.sock.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    }
    // 服务器验证完登录才开始收消息，先等它的 hello（手机也是这样）。
    loop {
        let Message::Text(text) = socket.read().unwrap() else { continue };
        if serde_json::from_str::<Value>(&text).unwrap()["type"] == "hello" {
            break;
        }
    }
    let send = |socket: &mut Socket, n: u32, plaintext: Value| {
        let id = format!("phone-{n}");
        let body = crypto::seal(&to_desktop, plaintext.to_string().as_bytes(), &crypto::header(&id, &me, &desktop));
        socket
            .send(Message::text(json!({ "type": "send", "to": desktop, "id": id, "body": body }).to_string()))
            .unwrap();
    };
    // 收电脑发来的消息（解开、确认），直到 `done` 满意；`wait` 内没有新消息就返回。
    let mut inbox: Vec<Value> = Vec::new();
    let mut read_until = |socket: &mut Socket, wait: Duration, done: &dyn Fn(&[Value]) -> bool| {
        let deadline = Instant::now() + wait;
        while !done(&inbox) && Instant::now() < deadline {
            let text = match socket.read() {
                Ok(Message::Text(text)) => text,
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) =>
                {
                    continue
                }
                Err(e) => panic!("{e}"),
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] != "message" {
                continue;
            }
            let id = frame["id"].as_str().unwrap();
            let plaintext =
                crypto::open(&from_desktop, frame["body"].as_str().unwrap(), &crypto::header(id, &desktop, &me))
                    .unwrap();
            socket.send(Message::text(json!({ "type": "ack", "ids": [id] }).to_string())).unwrap();
            inbox.push(serde_json::from_slice(&plaintext).unwrap());
        }
        inbox.clone()
    };
    let set_timeout = |socket: &Socket, t: Duration| {
        if let tungstenite::stream::MaybeTlsStream::Plain(tcp) = socket.get_ref() {
            tcp.set_read_timeout(Some(t)).unwrap();
        }
    };
    set_timeout(&socket, Duration::from_millis(300));
    let count = |all: &[Value], kind: &str| all.iter().filter(|m| m["type"] == kind).count();

    send(&mut socket, 1, json!({ "v": 1, "type": "sync" }));
    while link.pending_phone().is_none() {
        assert!(Instant::now() < deadline, "pairing approval missing");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(link.phones().is_empty());
    let request = link.pending_phone().unwrap().approval.unwrap();
    link.decide_pairing("stale", true).unwrap();
    assert!(link.phones().is_empty());
    let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    send(
        &mut socket,
        99,
        json!({ "v": 1, "type": "command", "id": "not-approved", "at": before,
        "command": { "type": "send_message", "task": 3, "text": "before approval" } }),
    );
    assert!(read_until(&mut socket, Duration::from_millis(400), &|all| !all.is_empty()).is_empty());
    assert!(host.commands.lock().unwrap().is_empty());
    match decision {
        Decision::Replace => {
            link.pair().unwrap();
        }
        Decision::Approve => link.decide_pairing(&request, true).unwrap(),
        Decision::Reject => link.decide_pairing(&request, false).unwrap(),
    }
    assert!(link.pending_phone().is_none());
    if !matches!(decision, Decision::Approve) {
        link.decide_pairing(&request, true).unwrap();
        assert!(link.phones().is_empty());
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let response =
                ureq::get(format!("{server}/v1/devices")).header("Authorization", &format!("Bearer {token}")).call();
            if matches!(response, Err(ureq::Error::StatusCode(401))) {
                break;
            }
            assert!(matches!(decision, Decision::Replace) && response.is_ok() && Instant::now() < until);
            std::thread::sleep(Duration::from_millis(50));
        }
        return;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let command = json!({ "type": "send_message", "task": 3, "text": "hello from the phone" });
    let c1 = json!({ "v": 1, "type": "command", "id": "c-1", "at": now, "command": command });
    send(&mut socket, 2, c1.clone());
    // 执行要 1 秒：这期间重发的同一条不执行、也不另回。
    send(&mut socket, 3, c1.clone());
    let got =
        read_until(&mut socket, Duration::from_secs(60), &|all| count(all, "overview") > 0 && count(all, "result") > 0);
    let overview: Overview =
        serde_json::from_value(got.iter().find(|m| m["type"] == "overview").unwrap().clone()).unwrap();
    assert_eq!(overview.projects[0].id, "shop");
    assert!(overview.rev > 0);
    // 执行完以后再重发：回上次的结果，不再执行。
    send(&mut socket, 4, c1.clone());
    read_until(&mut socket, Duration::from_secs(60), &|all| count(all, "result") >= 2);
    // 电脑按顺序发：再要一次总览，它回来之前该到的结果都到了。
    send(&mut socket, 5, json!({ "v": 1, "type": "sync" }));
    let got = read_until(&mut socket, Duration::from_secs(60), &|all| count(all, "overview") >= 2);
    let results: Vec<&Value> = got.iter().filter(|m| m["type"] == "result").collect();
    assert_eq!(results.len(), 2, "执行中重发的不另回：{results:?}");
    for result in &results {
        assert_eq!(result["id"], "c-1");
        assert_eq!(result["result"]["task"], 7);
    }
    assert_eq!(host.commands.lock().unwrap().len(), 1, "the command ran once");
    assert_eq!(link.phones().len(), 1);
    assert_eq!(link.phones()[0].name, "Test iPhone");

    // 打开电脑本机的网页：一个有人听的端口、一个没人听的端口，各回一个响应（一段就够）。
    // 服务器把 h-1 原样再转一遍（重放）：不再请求、不再回；`at` 太旧的不请求，回 localhostTimeout。
    let port = serve_once("<h1>hello from the desktop</h1>");
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let request = |id: &str, port: u16, at: u64| json!({ "v": 1, "type": "http_request", "id": id, "at": at, "port": port, "method": "GET", "path": "/?a=1", "headers": [], "body": "" });
    send(&mut socket, 10, request("h-1", port, now));
    send(&mut socket, 11, request("h-2", closed, now));
    send(&mut socket, 12, request("h-1", port, now));
    send(&mut socket, 13, request("h-3", closed, now - 11 * 60 * 1000));
    let responses = |all: &[Value], id: &str| -> Vec<Value> {
        all.iter().filter(|m| m["type"] == "http_response" && m["id"] == id).cloned().collect()
    };
    read_until(&mut socket, Duration::from_secs(60), &|all| {
        ["h-1", "h-2", "h-3"].iter().all(|id| !responses(all, id).is_empty())
    });
    // 再等一会儿，看重放的有没有另外回。
    let got = read_until(&mut socket, Duration::from_secs(3), &|_| false);
    let page = responses(&got, "h-1");
    assert_eq!(page.len(), 1, "重放的请求不再回：{page:?}");
    assert_eq!(page[0]["status"], 200, "{}", page[0]);
    let body = base64::engine::general_purpose::STANDARD.decode(page[0]["body"].as_str().unwrap()).unwrap();
    assert_eq!(String::from_utf8(body).unwrap(), "<h1>hello from the desktop</h1>");
    assert!(responses(&got, "h-2")[0]["error"].as_str().unwrap().starts_with("localhost"));
    assert_eq!(responses(&got, "h-3")[0]["error"], "localhostTimeout", "太旧的请求");
    set_timeout(&socket, Duration::from_secs(30));

    // 推送：手机登记一个（假的）APNs 令牌后离线，电脑请服务器提醒它。服务器会去问苹果（假令牌被拒、令牌删掉）；
    // 配置或密钥有问题时服务器日志里有 `[push] apns answered …`，跑完去看一眼。
    let registered = ureq::put(format!("{server}/v1/devices/me/push"))
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(json!({ "kind": "apns", "token": "0".repeat(64), "sandbox": true, "locale": "en" }))
        .unwrap();
    assert_eq!(registered.status(), 200);
    socket.close(None).ok();
    drop(socket);
    let deadline = Instant::now() + Duration::from_secs(30);
    while link.phones().iter().any(|p| p.id == me && p.online) {
        assert!(Instant::now() < deadline, "the phone still looks online");
        std::thread::sleep(Duration::from_millis(200));
    }
    let notice = duolo_core::wire::Notice {
        task: TaskId(7),
        project: "shop".into(),
        title: "Export orders as CSV".into(),
        state: duolo_core::wire::TaskState::NeedsYou,
        text: "Run the migration?".into(),
        ..Default::default()
    };
    link.notify(vec![notice]);
    std::thread::sleep(Duration::from_secs(5));

    // 解除：服务器上删掉，手机的登录随之失效。
    link.unpair(&me).unwrap();
    assert!(link.phones().is_empty());
}
