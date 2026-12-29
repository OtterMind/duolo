//! 后台线程：连着服务器的转发 WebSocket（`/v1/connect`，协议见 server/src/relay.ts），断了自动重连。

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use duolo_core::tokens::TokenReport;
use duolo_core::wire::{AccountsOverview, AgentIconOverview, DesktopMessage, PhoneMessage};
use duolo_core::{Command, FileLock, HandoffMode, TaskId};
use serde::Deserialize;
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Message, WebSocket};

use crate::api::{api_error, ApiError};
use crate::desk::{self, Verdict};
use crate::outbox::Lane;
use crate::{now_ms, Link, Older, Status};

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
/// After the first message of a round, how long to wait for the next one already on its way: everything that came is
/// read before anything is written, so a phone's command doesn't wait behind frames going out (realtime-sync.md, A2).
const DRAIN: Duration = Duration::from_millis(1);
/// At most this many messages read in a row before writing again.
const MAX_READS: usize = 256;
/// A frame larger than this is the last one written in a round: what came meanwhile is read first.
const LARGE: usize = 16 * 1024;
/// The server answers a ping at once; no answer in this long means the way there is stuck even if bytes trickle in.
const PONG_WITHIN: Duration = Duration::from_secs(15);
/// Waits and delays past this go in the log (at most once every [`LOG_EVERY`] for each kind).
const LATE: Duration = Duration::from_secs(1);
const LOG_EVERY: Duration = Duration::from_secs(10);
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
                link.set_connected(false);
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

/// Only one Duolo per data folder (one device identity) connects phones: it holds `link.lock`, which the system lets
/// go of when the process exits. `None` when another Duolo (another version open at the same time, say) holds it;
/// connects all the same where the file system has no locks or the file can't be opened.
fn claim(link: &Link) -> Option<Option<FileLock>> {
    let path = link.inner.options.paths.link_file().with_file_name("link.lock");
    let file = match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path) {
        Ok(file) => file,
        Err(err) => {
            eprintln!("link: cannot open {}: {err}", path.display());
            duolo_core::errors::failed("link.lock", &err.into());
            return Some(None);
        }
    };
    match file.try_lock() {
        Ok(()) => Some(Some(FileLock::held(file))),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(err)) => {
            eprintln!("link: cannot lock {}: {err}", path.display());
            duolo_core::errors::failed("link.lock", &err.into());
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
    link.inner.outbox.clear();
    link.set_connected(true);
    link.set_status(Status::Online);
    let result = run(link, &device, &mut socket, &mut poll);
    link.set_connected(false);
    result
}

fn run(link: &Link, device: &str, socket: &mut Socket, poll: &mut Duration) -> Result<()> {
    let mut last_ping = Instant::now();
    let mut ping_out: Option<Instant> = None;
    // This computer's clock when the ping went, to see how far it is from the server's.
    let mut ping_wall = 0;
    let mut last_heard = Instant::now();
    let mut last_active = Instant::now() - BUSY_FOR;
    let mut late = Late::default();
    loop {
        let wanted =
            if last_active.elapsed() < BUSY_FOR || link.inner.outbox.pending() { POLL_BUSY } else { POLL_IDLE };
        if wanted != *poll {
            *poll = wanted;
            set_read_timeout(socket, Some(*poll))?;
        }
        // Read everything that came before writing anything.
        let mut reads = 0;
        while reads < MAX_READS {
            let read = socket.read();
            if read.is_ok() {
                last_heard = Instant::now();
                if reads == 0 {
                    set_read_timeout(socket, Some(DRAIN))?;
                }
                reads += 1;
            }
            match read {
                Ok(Message::Text(text)) => {
                    last_active = Instant::now();
                    match serde_json::from_str::<Frame>(&text) {
                        Ok(Frame::Pong { at }) => {
                            if let Some(sent) = ping_out.take() {
                                if let Some(at) = at.filter(|_| sent.elapsed() < LATE) {
                                    late.skew_ms = (ping_wall + now_ms()) as i64 / 2 - at as i64;
                                }
                                if sent.elapsed() > LATE * 2 {
                                    link.log(&format!(
                                        "slow: the server answered a ping in {}ms",
                                        sent.elapsed().as_millis()
                                    ));
                                }
                            }
                        }
                        Ok(frame) => {
                            // Nothing is read or answered meanwhile: the server takes a long pause for a dead connection.
                            let kind = frame.kind();
                            handle(link, device, frame, socket, &mut late)?;
                            if last_active.elapsed() > SLOW {
                                link.log(&format!(
                                    "slow: handling {kind} took {}ms",
                                    last_active.elapsed().as_millis()
                                ));
                            }
                        }
                        Err(_) => {}
                    }
                }
                Ok(Message::Close(frame)) => {
                    if frame.as_ref().is_some_and(|f| f.code == CloseCode::from(CLOSE_UNLINKED)) {
                        // The token expired or the device isn't registered: get a new one and register again before reconnecting.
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
                // Silence counts only when nothing is left to read: after a slow message, what came meanwhile is still buffered.
                Err(err) if timed_out(&err) => {
                    if last_heard.elapsed() > SILENCE {
                        bail!("no reply from the server for {}s", SILENCE.as_secs());
                    }
                    break;
                }
                Err(err) => return Err(err).context("connection lost"),
            }
        }
        if reads > 0 {
            set_read_timeout(socket, Some(*poll))?;
        }
        if link.paused() {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Ok(());
        }
        // The most urgent first; after a large frame, read what came meanwhile before the next one.
        while let Some(queued) = link.inner.outbox.next(Instant::now()) {
            let waited = queued.at.elapsed();
            let frame = match queued.lane {
                Lane::Overview => match link.overview_frame(&queued.phone) {
                    Some(frame) => frame,
                    None => continue,
                },
                _ => queued.frame,
            };
            let (bytes, lane) = (frame.len(), queued.lane);
            let writing = Instant::now();
            socket.send(Message::text(frame))?;
            last_active = Instant::now();
            // Overviews wait for one another by design (one a second to each phone, the one before to come, the changes
            // merged): waiting counts from when one might go, and is late only past the longest that is meant to take.
            let meant = if matches!(lane, Lane::Overview) { crate::outbox::OVERVIEW_MAX_WAIT } else { Duration::ZERO };
            if waited > LATE + meant && late.due(Late::QUEUE) {
                let (frames, queued_bytes) = link.inner.outbox.backlog();
                link.log(&format!(
                    "slow: a {lane:?} frame waited {}ms to go out ({frames} more frames, {} KB queued)",
                    waited.as_millis(),
                    queued_bytes / 1024
                ));
            }
            if writing.elapsed() > LATE && late.due(Late::WRITE) {
                link.log(&format!("slow: writing {} KB took {}ms", bytes / 1024, writing.elapsed().as_millis()));
            }
            if bytes > LARGE {
                break;
            }
        }
        if let Some(sent) = ping_out {
            if sent.elapsed() > PONG_WITHIN {
                bail!("the server didn't answer a ping for {}s", PONG_WITHIN.as_secs());
            }
        } else if last_ping.elapsed() > PING_EVERY {
            socket.send(Message::text(r#"{"type":"ping"}"#))?;
            last_ping = Instant::now();
            ping_wall = now_ms();
            ping_out = Some(last_ping);
            link.retry_revocations();
        }
    }
}

/// When each kind of delay was last logged, so a stuck connection writes a line every [`LOG_EVERY`], not thousands.
#[derive(Default)]
pub(crate) struct Late {
    logged: [Option<Instant>; 3],
    /// How far this computer's clock is ahead of the server's, as the last quick pong said (servers that send their
    /// time with it): a message's `at` is the server's time, and a clock a second off would make every one look late.
    skew_ms: i64,
}

impl Late {
    const QUEUE: usize = 0;
    const WRITE: usize = 1;
    const RELAYED: usize = 2;

    fn due(&mut self, kind: usize) -> bool {
        let due = self.logged[kind].is_none_or(|at| at.elapsed() >= LOG_EVERY);
        if due {
            self.logged[kind] = Some(Instant::now());
        }
        due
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
    /// A device of the account was removed (unlinked, signed out); older servers don't say, and it goes at the next
    /// hello.
    Removed {
        device: String,
    },
    Message {
        id: String,
        from: String,
        body: String,
        /// When the server took it (RFC 3339).
        #[serde(default)]
        at: Option<String>,
    },
    Error {
        code: String,
    },
    Pong {
        /// The server's time (Unix ms); older servers don't send it.
        #[serde(default)]
        at: Option<u64>,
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
            Frame::Removed { .. } => "removed",
            Frame::Message { .. } => "message",
            Frame::Error { .. } => "error",
            Frame::Pong { .. } => "pong",
            Frame::Other => "other",
        }
    }
}

#[derive(Debug, Deserialize)]
struct Peer {
    #[serde(default, rename = "lastSeen")]
    last_seen: Option<String>,
    id: String,
    name: String,
    online: bool,
}

fn handle(link: &Link, device: &str, frame: Frame, socket: &mut Socket, late: &mut Late) -> Result<()> {
    match frame {
        Frame::Hello { peers } => {
            let mut shared = link.shared();
            // 服务器上已经没有的手机（在手机上退出了、在别处解除了）忘掉。
            for peer in &peers {
                if let Some(at) = peer.last_seen.as_deref().and_then(rfc3339_ms) {
                    let last = shared.last_seen.entry(peer.id.clone()).or_default();
                    *last = (*last).max(at);
                }
            }
            let before = shared.saved.phones.len();
            shared.saved.phones.retain(|p| peers.iter().any(|peer| peer.id == p.id));
            let removed = before != shared.saved.phones.len();
            for phone in &mut shared.saved.phones {
                if let Some(peer) = peers.iter().find(|peer| peer.id == phone.id) {
                    phone.name = peer.name.clone();
                }
            }
            let phones: Vec<String> = shared.saved.phones.iter().map(|p| p.id.clone()).collect();
            let gone: Vec<String> = shared.channels.keys().filter(|id| !phones.contains(id)).cloned().collect();
            for phone in &gone {
                shared.forget_phone(phone);
            }
            shared.pushed.retain(|id, _| phones.contains(id));
            drop(shared);
            for phone in &gone {
                link.inner.outbox.forget_pushes(phone);
            }
            for peer in &peers {
                link.set_online(&peer.id, peer.online);
            }
            if removed {
                link.save()?;
            }
            link.retry_revocations();
        }
        Frame::Presence { device, online } => {
            link.log(&format!("phone {} {}", crate::log::short(&device), if online { "online" } else { "offline" }));
            link.set_online(&device, online);
        }
        Frame::Removed { device } => {
            let known = link.shared().saved.phones.iter().any(|p| p.id == device);
            if known {
                link.log(&format!("phone {} removed", crate::log::short(&device)));
                link.forget(&[device])?;
            }
        }
        Frame::Message { id, from, body, at } => {
            // How long after the server took it this computer got it: past a second, the way here is backed up.
            let relayed =
                at.as_deref().and_then(rfc3339_ms).map(|at| (now_ms() as i64 - late.skew_ms - at as i64).max(0) as u64);
            if let Some(ms) = relayed.filter(|ms| *ms > LATE.as_millis() as u64) {
                if late.due(Late::RELAYED) {
                    link.log(&format!(
                        "late: a message from {} came {ms}ms after the server took it",
                        crate::log::short(&from)
                    ));
                }
            }
            // 解不开的（不认识的设备、坏了的消息）也确认掉，不然服务器一直补发。
            if let Some(plaintext) = link.open_from(&from, &id, &body) {
                let was_live = link.heard_from(&from);
                if let Some(message) = desk::decode(&plaintext) {
                    on_phone_message(link, &from, message, was_live, relayed)?;
                } else if let Some(request) = crate::localhost::decode(&plaintext) {
                    crate::localhost::serve(link, &from, request);
                } else if let Some(message) = crate::terminal::decode(&plaintext) {
                    link.on_terminal(&from, message);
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
        // A push the server didn't keep for a phone that just went: it asks for the current state when it is back.
        Frame::Error { code } if code == "offline" => {}
        Frame::Error { code } => {
            eprintln!("link: server error {code} (device {device})");
            link.log(&format!("server error {code}"));
        }
        Frame::Pong { .. } | Frame::Other => {}
    }
    Ok(())
}

fn on_phone_message(
    link: &Link,
    phone: &str,
    message: PhoneMessage,
    was_live: bool,
    relayed: Option<u64>,
) -> Result<()> {
    match message {
        PhoneMessage::Sync { rev, features, watching, rows, older, older_states, older_issues } => {
            let states = older_states.into_iter().filter_map(|(id, state)| {
                let issues = older_issues.get(&id).copied().unwrap_or(0);
                Some((TaskId(id.parse().ok()?), state, issues))
            });
            link.sync(phone, rev, features, watching, rows, Older { rows: older, states: states.collect() }, was_live)
        }
        // Worked out from the overview this computer has: quick, answered here.
        PhoneMessage::TaskPage { project, before, limit, request } => {
            link.send_to(phone, link.task_page(phone, project, before, limit, request))
        }
        PhoneMessage::PlanHistory { before, before_id, limit, request } => {
            link.send_to(phone, link.plan_history(phone, before.map(|at| (at, before_id)), limit, request))
        }
        PhoneMessage::Branches { project, repo: None, request } => {
            link.send_to(phone, desk::named(link.branches(project), request))
        }
        // A repository's own: git runs, on a thread of its own.
        PhoneMessage::Branches { project, repo: Some(repo), request } => {
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let (branch, branches) = host.repo_branches(&project, &repo).unwrap_or_default();
                link.send_to(&phone, DesktopMessage::Branches { project, repo: Some(repo), branch, branches, request });
            });
        }
        // Reading a folder may take a moment (a network drive): on a thread of its own.
        PhoneMessage::Folders { path, request } => {
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let message = match host.folders(path.as_deref()) {
                    Ok((path, parent, folders)) => {
                        DesktopMessage::Folders { path, parent, folders, error: None, request }
                    }
                    Err(error) => DesktopMessage::Folders {
                        path: path.unwrap_or_default(),
                        parent: None,
                        folders: Vec::new(),
                        error: Some(error),
                        request,
                    },
                };
                link.send_to(&phone, message);
            });
        }
        PhoneMessage::Models { agent, request } => {
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let models = host.models(&agent);
                link.send_to(&phone, DesktopMessage::Models { agent, models, request });
            });
        }
        PhoneMessage::AgentIcon { kind, icon, request } => {
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                if let Some(icon) = host.agent_icon(&kind, icon.as_deref()) {
                    link.send_to(&phone, DesktopMessage::AgentIcon(AgentIconOverview { request, ..icon }));
                }
            });
        }
        PhoneMessage::OverviewAck { rev } => link.overview_acked(phone, rev),
        PhoneMessage::Fetch { task, after, request } => {
            // Reading a long task's events takes a while: off the receiving thread (docs/design/realtime-sync.md, A6).
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let pushes = link.pushes(task);
                for reply in desk::fetch(host.as_ref(), task, after, request) {
                    link.send_fetched(&phone, reply, pushes);
                }
            });
        }
        PhoneMessage::ReviewRound { task, round, request } => {
            // A remote host's task asks the host: off the receiving thread.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let round = desk::review_round(task, round, host.review_round(task, round));
                link.send_to(&phone, desk::named(round, request));
            });
        }
        PhoneMessage::Accounts { force, request } => {
            // Reading sign-ins and usage takes seconds: answer from what is known now, then again once checked.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                for checked in [false, true] {
                    if let Some(accounts) = host.accounts(force, checked) {
                        let accounts = AccountsOverview { request: request.clone(), ..accounts };
                        link.send_to(&phone, DesktopMessage::Accounts(Box::new(accounts)));
                    }
                }
            });
        }
        PhoneMessage::TokenUsage { days, offset, request } => {
            // The first read of the session records takes a while: off the receiving thread.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                if let Some(report) = host.token_usage(days, offset) {
                    link.send_to(&phone, DesktopMessage::TokenUsage(Box::new(TokenReport { request, ..report })));
                }
            });
        }
        PhoneMessage::Changes { task, request } => {
            // git takes seconds on a big repository, and a remote host's task asks the host: off the receiving thread.
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || link.send_to(&phone, desk::named(desk::changes(task, host.changes(task)), request)));
        }
        PhoneMessage::FileDiff { task, from, to, path, old_path, request } => {
            let (link, phone, host) = (link.clone(), phone.to_string(), Arc::clone(&link.inner.host));
            thread::spawn(move || {
                let found = host.file_diff(task, &from, &to, &path, old_path.as_deref());
                link.send_to(&phone, desk::named(desk::file_diff(task, path, to, found), request));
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
                    "command {} {name} from {}, sent {}ms ago{}",
                    crate::log::short(&id),
                    crate::log::short(phone),
                    now_ms().saturating_sub(at),
                    relayed.map(|ms| format!(", relayed {ms}ms ago")).unwrap_or_default()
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

/// Unix milliseconds of an RFC 3339 time in UTC as the server writes it (`2026-12-08T14:02:57.093Z`).
fn rfc3339_ms(text: &str) -> Option<u64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let mut date = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (date.next()??, date.next()??, date.next()??);
    let (hms, fraction) = time.split_once('.').unwrap_or((time, ""));
    let mut hms = hms.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (h, min, sec) = (hms.next()??, hms.next()??, hms.next()??);
    let ms = format!("{fraction:0<3}").get(..3)?.parse::<i64>().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(((days * 24 + h) * 60 + min) * 60_000 + sec * 1000 + ms).ok()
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
    // macOS refuses it (EINVAL) on a connection the other end has already closed: say that, not "invalid argument".
    tcp.set_read_timeout(timeout).map_err(|err| match err.kind() {
        ErrorKind::InvalidInput if cfg!(unix) => anyhow::anyhow!("the server closed the connection"),
        _ => err.into(),
    })
}

/// 读超时：Unix 上是 WouldBlock，Windows 上是 TimedOut。
fn timed_out(err: &tungstenite::Error) -> bool {
    matches!(err, tungstenite::Error::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_servers_times() {
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(rfc3339_ms("2026-12-08T14:02:57.093Z"), Some(1_796_738_577_093));
        assert_eq!(rfc3339_ms("2024-02-29T23:59:59.5Z"), Some(1_709_251_199_500));
        assert_eq!(rfc3339_ms("2026-12-08T14:02:57Z"), Some(1_796_738_577_000));
        assert_eq!(rfc3339_ms("2026-12-08 14:02:57"), None);
        // A pong says the server's time; an older server's doesn't.
        assert!(matches!(serde_json::from_str(r#"{"type":"pong","at":5}"#), Ok(Frame::Pong { at: Some(5) })));
        assert!(matches!(serde_json::from_str(r#"{"type":"pong"}"#), Ok(Frame::Pong { at: None })));
        // A removed device is named; servers may add types this computer doesn't know.
        assert!(
            matches!(serde_json::from_str(r#"{"type":"removed","device":"p"}"#), Ok(Frame::Removed { device }) if device == "p")
        );
        assert!(matches!(serde_json::from_str(r#"{"type":"later","x":1}"#), Ok(Frame::Other)));
    }

    #[test]
    fn builds_the_connect_url() {
        assert_eq!(connect_url("https://relay.example.org/").unwrap(), "wss://relay.example.org/v1/connect");
        assert_eq!(connect_url("http://localhost:8787").unwrap(), "ws://localhost:8787/v1/connect");
        assert!(connect_url("relay.example.org").is_err());
    }

    #[test]
    fn a_tasks_commands_run_in_the_order_they_came() {
        let lanes = Arc::new(Lanes::default());
        let (done, order) = std::sync::mpsc::channel();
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
        assert_eq!(
            lane(&Command::Interrupt { task: duolo_core::TaskId(3), keep: false }),
            None,
            "decisions go at once"
        );
    }
}
