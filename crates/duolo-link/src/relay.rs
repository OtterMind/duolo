//! 后台线程：连着服务器的转发 WebSocket（`/v1/connect`，协议见 server/src/relay.ts），断了自动重连。

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use duolo_core::wire::{DesktopMessage, PhoneMessage};
use duolo_core::{Command, HandoffMode};
use serde::Deserialize;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Message, WebSocket};

use crate::api::{api_error, ApiError};
use crate::desk::{self, Verdict};
use crate::{now_ms, Link, Status};

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// 读一次最多等多久，之后看看有没有要发的。刚收发过消息时（手机在用，网页隧道的响应、回答要尽快发出去）等得短，
/// 闲着时等得长一些，不白白每秒醒来几十次。
const POLL_BUSY: Duration = Duration::from_millis(50);
const POLL_IDLE: Duration = Duration::from_millis(200);
/// 收发过消息后多久内算"在用"。
const BUSY_FOR: Duration = Duration::from_secs(5);
/// 每隔这么久 ping 一下：免得中间的代理断开空闲连接，服务器的回应也说明连接还活着。
const PING_EVERY: Duration = Duration::from_secs(25);
/// 这么久什么都没收到（连 ping 的回应都没有），说明连接已经断了但系统还没发现：断开重连。
/// 不然网络、代理悄悄断掉时会一直往断了的连接里发，手机上的状态停在旧的。
const SILENCE: Duration = Duration::from_secs(60);
/// 重连的等待：从 2 秒开始，每次翻倍，最多 1 分钟。
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// 服务器关连接的原因：没登录或设备没登记（server/src/app.ts）。
const CLOSE_UNLINKED: u16 = 4401;
/// 另一个 Duolo 占着连接时，隔多久再看一次它退出了没有。
const CLAIM_RETRY: Duration = Duration::from_secs(5);
/// Handling one message from the server longer than this goes in the log: nothing else is read meanwhile.
const SLOW: Duration = Duration::from_secs(2);
/// How often to look whether a pause has ended.
const PAUSE_CHECK: Duration = Duration::from_millis(500);

pub(crate) fn spawn(link: Link) {
    thread::Builder::new()
        .name("duolo-link".into())
        .spawn(move || {
            // 拿到之前不连：两个 Duolo 用同一个设备身份会在服务器上互相顶掉，各自报给手机的状态也不一样。
            let _claim = loop {
                match claim(&link) {
                    Some(claim) => break claim,
                    None => {
                        link.set_status(Status::Offline { error: "linkElsewhere".into() });
                        thread::sleep(CLAIM_RETRY);
                    }
                }
            };
            let mut backoff = BACKOFF_MIN;
            loop {
                // The user paused remote control: stay off the server, so phones see this computer offline.
                while link.paused() {
                    link.set_status(Status::Paused);
                    thread::sleep(PAUSE_CHECK);
                }
                link.set_status(Status::Connecting);
                link.log("connecting");
                let started = Instant::now();
                let err = match session(&link) {
                    Ok(()) => anyhow!("the server closed the connection"),
                    Err(err) => err,
                };
                link.shared().out = None;
                link.shared().online.clear();
                if link.paused() {
                    backoff = BACKOFF_MIN;
                    continue;
                }
                eprintln!("link: {err:#}");
                link.set_status(Status::Offline { error: error_code(&err).into() });
                // 连上过一阵子再断的，从头开始等。
                if started.elapsed() > BACKOFF_MAX {
                    backoff = BACKOFF_MIN;
                }
                link.log(&format!(
                    "disconnected after {}s: {err:#}; again in {}s",
                    started.elapsed().as_secs(),
                    backoff.as_secs()
                ));
                thread::sleep(backoff);
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        })
        .expect("can start the link thread");
}

/// 同一个数据目录（同一个设备身份）只让一个 Duolo 连手机：独占 `link.lock`，进程退出时系统自动放开。
/// 别的 Duolo（例如同时开着的另一个版本）占着时返回 `None`；文件系统不支持文件锁、打不开时照常连。
fn claim(link: &Link) -> Option<Option<std::fs::File>> {
    let path = link.inner.options.paths.link_file().with_file_name("link.lock");
    let file = match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("link: cannot open {}: {err}", path.display());
            return Some(None);
        }
    };
    match file.try_lock() {
        Ok(()) => Some(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(err)) => {
            eprintln!("link: cannot lock {}: {err}", path.display());
            Some(None)
        }
    }
}

/// 给界面看的错误码。
fn error_code(err: &anyhow::Error) -> &'static str {
    match api_error(err) {
        Some(ApiError::Unauthorized) => "linkSignedOut",
        Some(_) => "linkRefused",
        None => "linkOffline",
    }
}

/// 连上一次，直到断开。
fn session(link: &Link) -> Result<()> {
    let (token, device) = link.ready()?;
    let connecting = Instant::now();
    let mut socket = connect(&link.inner.options.server, &token)?;
    link.log(&format!("connected in {}ms", connecting.elapsed().as_millis()));
    let mut poll = POLL_IDLE;
    set_read_timeout(&socket, Some(poll))?;
    let (tx, rx) = mpsc::channel::<String>();
    link.shared().out = Some(tx);
    link.set_status(Status::Online);
    let mut last_ping = Instant::now();
    let mut last_heard = Instant::now();
    let mut last_active = Instant::now() - BUSY_FOR;
    loop {
        let wanted = if last_active.elapsed() < BUSY_FOR { POLL_BUSY } else { POLL_IDLE };
        if wanted != poll {
            poll = wanted;
            set_read_timeout(&socket, Some(poll))?;
        }
        let read = socket.read();
        if read.is_ok() {
            last_heard = Instant::now();
        }
        match read {
            Ok(Message::Text(text)) => {
                last_active = Instant::now();
                if let Ok(frame) = serde_json::from_str::<Frame>(&text) {
                    // Nothing is read or answered meanwhile: the server takes a long pause for a dead connection.
                    let kind = frame.kind();
                    handle(link, &device, frame, &mut socket)?;
                    if last_active.elapsed() > SLOW {
                        link.log(&format!("slow: handling {kind} took {}ms", last_active.elapsed().as_millis()));
                    }
                }
            }
            Ok(Message::Close(frame)) => {
                if frame.as_ref().is_some_and(|f| f.code == CloseCode::from(CLOSE_UNLINKED)) {
                    // 令牌失效或设备没登记：下次连之前重新领、重新登记。
                    let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                    let mut shared = link.shared();
                    if reason == "unauthorized" {
                        shared.token = None;
                        drop(shared);
                        link.sign_in_again()?;
                    } else {
                        shared.saved.device.clear();
                    }
                    bail!("the server unlinked this computer ({reason})");
                }
                bail!("the server closed the connection");
            }
            Ok(_) => {}
            // 只在确实没有可读的时候算沉默：处理上一条消息花了很久时，期间到的消息还在缓冲区里，不能误判为断了。
            Err(err) if timed_out(&err) => {
                if last_heard.elapsed() > SILENCE {
                    bail!("no reply from the server for {}s", SILENCE.as_secs());
                }
            }
            Err(err) => return Err(err).context("connection lost"),
        }
        if link.paused() {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Ok(());
        }
        while let Ok(frame) = rx.try_recv() {
            socket.send(Message::text(frame))?;
            last_active = Instant::now();
        }
        if last_ping.elapsed() > PING_EVERY {
            socket.send(Message::text(r#"{"type":"ping"}"#))?;
            last_ping = Instant::now();
        }
    }
}

/// 服务器发来的（只认用得到的字段）。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Frame {
    Hello {
        peers: Vec<Peer>,
    },
    Presence {
        device: String,
        online: bool,
    },
    Message {
        id: String,
        from: String,
        body: String,
    },
    Error {
        code: String,
    },
    #[serde(other)]
    Other,
}

impl Frame {
    /// What it is, for the log.
    fn kind(&self) -> &'static str {
        match self {
            Frame::Hello { .. } => "hello",
            Frame::Presence { .. } => "presence",
            Frame::Message { .. } => "message",
            Frame::Error { .. } => "error",
            Frame::Other => "other",
        }
    }
}

#[derive(Debug, Deserialize)]
struct Peer {
    id: String,
    name: String,
    online: bool,
}

fn handle(link: &Link, device: &str, frame: Frame, socket: &mut Socket) -> Result<()> {
    match frame {
        Frame::Hello { peers } => {
            let mut shared = link.shared();
            // 服务器上已经没有的手机（在手机上退出了、在别处解除了）忘掉。
            let before = shared.saved.phones.len();
            shared.saved.phones.retain(|p| peers.iter().any(|peer| peer.id == p.id));
            let removed = before != shared.saved.phones.len();
            for phone in &mut shared.saved.phones {
                if let Some(peer) = peers.iter().find(|peer| peer.id == phone.id) {
                    phone.name = peer.name.clone();
                }
            }
            let phones: Vec<String> = shared.saved.phones.iter().map(|p| p.id.clone()).collect();
            shared.pushed.retain(|id, _| phones.contains(id));
            shared.channels.retain(|id, _| phones.contains(id));
            shared.online = peers.iter().filter(|p| p.online).map(|p| p.id.clone()).collect();
            drop(shared);
            if removed {
                link.save()?;
            }
        }
        Frame::Presence { device, online } => {
            link.log(&format!("phone {} {}", crate::log::short(&device), if online { "online" } else { "offline" }));
            let mut shared = link.shared();
            if online {
                shared.online.insert(device);
            } else {
                shared.online.remove(&device);
            }
        }
        Frame::Message { id, from, body } => {
            // 解不开的（不认识的设备、坏了的消息）也确认掉，不然服务器一直补发。
            if let Some(plaintext) = link.open_from(&from, &id, &body) {
                if let Some(message) = desk::decode(&plaintext) {
                    on_phone_message(link, &from, message)?;
                } else if let Some(request) = crate::localhost::decode(&plaintext) {
                    crate::localhost::serve(link, &from, request);
                } else if let Some(id) = desk::unreadable_command(&plaintext) {
                    // A newer phone's command: say this computer is too old for it rather than leave the phone waiting.
                    let result = desk::refused(duolo_core::UserError::ComputerTooOld.code());
                    link.send_to(&from, DesktopMessage::Result { id, result });
                }
            } else {
                eprintln!("link: ignored a message from {from} that cannot be decrypted");
            }
            socket.send(Message::text(serde_json::json!({ "type": "ack", "ids": [id] }).to_string()))?;
        }
        Frame::Error { code } => {
            eprintln!("link: server error {code} (device {device})");
            link.log(&format!("server error {code}"));
        }
        Frame::Other => {}
    }
    Ok(())
}

fn on_phone_message(link: &Link, phone: &str, message: PhoneMessage) -> Result<()> {
    match message {
        PhoneMessage::Sync { rev, features } => {
            link.set_phone_features(phone, features);
            // 以为它不在线（漏了"上线"通知）时没在推送，存着的总览可能是旧的：现算一份。
            // 在线的不用：后台每 250 毫秒都在更新、推送。
            if !link.is_online(phone) {
                link.refresh_overview();
            }
            if let Some(overview) = link.current_overview(rev) {
                link.send_to(phone, DesktopMessage::Overview(Box::new(overview)));
            }
        }
        PhoneMessage::Fetch { task, after } => {
            for reply in desk::fetch(link.inner.host.as_ref(), task, after) {
                link.send_to(phone, reply);
            }
        }
        PhoneMessage::ReviewRound { task, round } => {
            // A remote host's task asks the host: off the receiving thread.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                link.send_to(&phone, desk::review_round(task, round, host.review_round(task, round)));
            });
        }
        PhoneMessage::Accounts { force } => {
            // Reading sign-ins and usage takes seconds: answer from what is known now, then again once checked.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                for checked in [false, true] {
                    if let Some(accounts) = host.accounts(force, checked) {
                        link.send_to(&phone, DesktopMessage::Accounts(Box::new(accounts)));
                    }
                }
            });
        }
        PhoneMessage::Changes { task } => {
            // git takes seconds on a big repository, and a remote host's task asks the host: off the receiving thread.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || link.send_to(&phone, desk::changes(task, host.changes(task))));
        }
        PhoneMessage::FileDiff { task, from, to, path, old_path } => {
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let found = host.file_diff(task, &from, &to, &path, old_path.as_deref());
                link.send_to(&phone, desk::file_diff(task, path, to, found));
            });
        }
        PhoneMessage::Command { id, at, command } => match link.begin(&id, at, &command) {
            Verdict::Done(result) | Verdict::Refuse(result) => {
                link.log(&format!(
                    "command {} {} from {} answered without running: {}",
                    crate::log::short(&id),
                    crate::log::command_name(&command),
                    crate::log::short(phone),
                    result.error.as_deref().unwrap_or("ok")
                ));
                link.send_to(phone, DesktopMessage::Result { id, result });
            }
            // 正在执行：执行完会回结果。
            Verdict::StorageFailure => anyhow::bail!("cannot journal incoming command"),
            Verdict::Busy => {}
            verdict @ (Verdict::Run | Verdict::Recover) => {
                let name = crate::log::command_name(&command);
                link.log(&format!(
                    "command {} {name} from {}, sent {}ms ago",
                    crate::log::short(&id),
                    crate::log::short(phone),
                    now_ms().saturating_sub(at)
                ));
                // 命令可能要几秒（建任务、启动 Agent），不挡住收发。
                let link = link.clone();
                let phone = phone.to_string();
                let host = Arc::clone(&link.inner.host);
                let started = now_ms();
                let lane = lane(&command);
                Arc::clone(&link.inner.lanes).run(lane, move || {
                    let creates = matches!(
                        command,
                        Command::CreateTask { .. } | Command::Handoff { mode: HandoffMode::Fork, .. }
                    );
                    let found = match verdict {
                        Verdict::Recover => host.created_by(&id, &command),
                        _ => None,
                    };
                    let result = match found {
                        Some(result) => result,
                        None if command.is_expired(at, now_ms()) => {
                            desk::refused(duolo_core::UserError::CommandExpired.code())
                        }
                        None => match link.receive_images(command) {
                            Ok(command) => host.execute(&id, command),
                            Err(err) => desk::refused(err.code()),
                        },
                    };
                    link.log(&format!(
                        "command {} {name} {} in {}ms",
                        crate::log::short(&id),
                        result.error.as_deref().unwrap_or("ok"),
                        now_ms().saturating_sub(started)
                    ));
                    finish_attempt(&link, &id, at, &result, creates);
                    link.send_to(&phone, DesktopMessage::Result { id, result });
                });
            }
        },
    }
    Ok(())
}

/// The task whose messages a command must keep its place among: a message with images takes a while to receive, and
/// one sent after it mustn't overtake it. Decisions (answers, interrupts) go at once.
fn lane(command: &Command) -> Option<u64> {
    if command.is_live() {
        return None;
    }
    serde_json::to_value(command).ok()?.get("task")?.as_u64()
}

type Job = Box<dyn FnOnce() + Send>;

/// Commands run on threads of their own (one may take seconds), except those of one task, which run one after
/// another in the order they came.
#[derive(Default)]
pub(crate) struct Lanes(std::sync::Mutex<std::collections::HashMap<u64, std::collections::VecDeque<Job>>>);

impl Lanes {
    pub(crate) fn run(self: Arc<Self>, lane: Option<u64>, job: impl FnOnce() + Send + 'static) {
        let Some(lane) = lane else {
            thread::spawn(job);
            return;
        };
        let mut lanes = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(queue) = lanes.get_mut(&lane) {
            // Its thread takes it after those before it.
            queue.push_back(Box::new(job));
            return;
        }
        lanes.insert(lane, Default::default());
        drop(lanes);
        thread::spawn(move || {
            job();
            self.drain(lane);
        });
    }

    fn drain(&self, lane: u64) {
        loop {
            let next = {
                let mut lanes = self.0.lock().unwrap_or_else(|p| p.into_inner());
                match lanes.get_mut(&lane).and_then(|q| q.pop_front()) {
                    Some(job) => job,
                    None => {
                        lanes.remove(&lane);
                        return;
                    }
                }
            };
            next();
        }
    }
}

fn finish_attempt(link: &Link, id: &str, at: u64, result: &duolo_core::CommandResult, creates: bool) {
    if creates
        && result.task.is_none()
        && matches!(
            result.error.as_deref(),
            Some("hostNotConnected" | "hostDisconnected" | "hostNotResponding" | "commandUnconfirmed")
        )
    {
        // The owning host may still have executed the command. Keep its journal entry for a later lookup.
        link.shared().busy.remove(id);
    } else {
        link.finish(id, at, result);
    }
}

/// `https://host` → `wss://host/v1/connect`。
fn connect_url(server: &str) -> Result<String> {
    let server = server.trim_end_matches('/');
    if let Some(rest) = server.strip_prefix("https://") {
        Ok(format!("wss://{rest}/v1/connect"))
    } else if let Some(rest) = server.strip_prefix("http://") {
        Ok(format!("ws://{rest}/v1/connect"))
    } else {
        bail!("invalid server address: {server}")
    }
}

fn connect(server: &str, token: &str) -> Result<Socket> {
    let mut req = connect_url(server)?.into_client_request()?;
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    let uri = req.uri().clone();
    let host = uri.host().context("server address has no host")?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    // 逐个地址试：`localhost` 常常先解析成 IPv6，而服务器可能只听 IPv4。
    let mut last = None;
    let mut connected = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(err) => last = Some(err),
        }
    }
    let stream = match (connected, last) {
        (Some(stream), _) => stream,
        (None, Some(err)) => return Err(err.into()),
        (None, None) => bail!("cannot resolve the server address"),
    };
    stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    stream.set_nodelay(true)?;
    let (socket, _) = tungstenite::client_tls_with_config(req, stream, None, Some(Connector::Rustls(tls_config())))
        .map_err(|e| anyhow!("cannot connect to the server: {e}"))?;
    Ok(socket)
}

/// 用 ring 和内置的根证书，不依赖进程里装了哪个加密实现。
fn tls_config() -> Arc<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Arc::new(config)
}

fn set_read_timeout(socket: &Socket, timeout: Option<Duration>) -> Result<()> {
    let tcp = match socket.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => &s.sock,
        _ => bail!("unexpected stream"),
    };
    tcp.set_read_timeout(timeout)?;
    Ok(())
}

/// 读超时：Unix 上是 WouldBlock，Windows 上是 TimedOut。
fn timed_out(err: &tungstenite::Error) -> bool {
    matches!(err, tungstenite::Error::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_connect_url() {
        assert_eq!(connect_url("https://relay.example.org/").unwrap(), "wss://relay.example.org/v1/connect");
        assert_eq!(connect_url("http://localhost:8787").unwrap(), "ws://localhost:8787/v1/connect");
        assert!(connect_url("relay.example.org").is_err());
    }

    #[test]
    fn a_tasks_commands_run_in_the_order_they_came() {
        let lanes = Arc::new(Lanes::default());
        let (done, order) = mpsc::channel();
        for (lane, n, wait) in [(Some(3), 1, 200), (Some(3), 2, 0), (None, 9, 0), (Some(4), 5, 0), (Some(3), 3, 0)] {
            let done = done.clone();
            Arc::clone(&lanes).run(lane, move || {
                thread::sleep(Duration::from_millis(wait));
                done.send(n).unwrap();
            });
        }
        drop(done);
        let order: Vec<i32> = order.iter().collect();
        let task3: Vec<i32> = order.iter().copied().filter(|n| (1..=3).contains(n)).collect();
        assert_eq!(task3, [1, 2, 3], "{order:?}");
        // The others don't wait behind the slow one.
        assert!(order.iter().position(|n| *n == 9) < order.iter().position(|n| *n == 1), "{order:?}");
        assert!(order.iter().position(|n| *n == 5) < order.iter().position(|n| *n == 1), "{order:?}");
        assert_eq!(lane(&Command::Interrupt { task: duolo_core::TaskId(3) }), None, "decisions go at once");
    }
}
