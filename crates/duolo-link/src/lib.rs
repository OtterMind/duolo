//! 电脑和手机之间的连接（约定见 docs/mobile.md，服务器见 server/）。
//!
//! - 这台电脑在服务器上有一个身份（和语音识别共用 `~/.duolo/account.json`，没有就领一个匿名的）
//!   和一台登记过的设备（X25519 公钥）。
//! - 配对：生成配对码，连同电脑的公钥和一个随机密码做成二维码；手机扫码后用配对码登录同一个账号，
//!   第一条消息用这个密码加密，电脑逐个试还没用掉的密码认出它。
//! - 后台线程连着服务器的 WebSocket（断了自动重连），收手机的消息、回结果、推新的总览和事件。
//!   只推给在线的手机：离线的上线后自己会来要。
//! - 任务在等你、做完了时，请服务器给不在线的手机发推送通知（[`notify`] 决定什么时候发，内容加密）。
//!
//! 和引擎之间只通过 [`Host`]：桌面应用提供总览、事件和执行命令。

mod api;
pub mod crypto;
mod desk;
mod images;
pub mod localhost;
pub(crate) mod log;
pub mod notify;
mod outbox;
mod relay;
mod saved;
pub mod terminal;
pub mod window;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use duolo_core::wire::{feature, DesktopMessage, Notice, Overview, OverviewPatch};
use duolo_core::{Account, Command, Paths, TaskEvent};
use serde::Serialize;

pub use api::ApiError;
pub use desk::{Host, Round};

use crate::api::{api_error, Api};
use crate::crypto::{Channel, KeyPair};
use crate::outbox::{Lane, Outbox};
use crate::saved::{OpenPairing, PhoneRecord, Saved};

/// 配对码在服务器上的有效期（和 server/src/app.ts 一致）。
const PAIRING_TTL_MS: u64 = 10 * 60 * 1000;
/// A phone that said nothing for this long is taken to be gone even while the server still lists it: one in the
/// foreground asks for the overview every 15 seconds. The server may learn late that a phone went (a phone killed
/// or cut off), and pushes to it would pile up in its offline mailbox (docs/design/realtime-sync.md, A4).
const QUIET: Duration = Duration::from_secs(45);
/// How long the server keeps a command result for a phone that isn't there (older servers keep it 7 days).
const RESULT_TTL_MS: u64 = 2 * 60 * 1000;
/// Messages past this many bytes go deflated to phones that read them so ([`feature::phone::DEFLATE`]): smaller
/// ones gain little.
const DEFLATE_PAST: usize = 4 * 1024;

/// 这台电脑的信息，登记到服务器上。
#[derive(Debug, Clone)]
pub struct Options {
    pub paths: Paths,
    /// 服务器地址；空的表示不连。
    pub server: String,
    /// 设备名（例如"张三的 MacBook Pro"），手机上显示。
    pub name: String,
    /// `mac`、`windows` 或 `linux`。
    pub platform: String,
}

/// 连接现在怎么样，设置里显示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum Status {
    /// 没有配置服务器。
    Off,
    Connecting,
    Online,
    /// The user paused remote control (from the menu bar / tray menu); not connected until resumed.
    Paused,
    /// 连不上，过一会儿再试。`error` 是错误码（`error.*` 文案）。
    Offline {
        error: String,
    },
}

/// 配好对的一台手机。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub online: bool,
    /// Unix 毫秒。
    pub paired_at: u64,
    pub last_seen: Option<u64>,
    pub approval: Option<String>,
}

struct PendingPhone {
    phone: PhoneRecord,
    request: String,
    expires_at: u64,
}

/// 给手机扫的配对二维码。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    /// `duolo://pair?...`
    pub link: String,
    /// 二维码（SVG）。
    pub svg: String,
    /// Unix 毫秒。
    pub expires_at: u64,
}

/// The QR code that installs the phone app: `<server>/app`, which the server sends to the phone's app store or `.apk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallCode {
    pub url: String,
    /// The QR code (SVG).
    pub svg: String,
}

/// 和服务器、手机之间的连接。克隆的都是同一个。
#[derive(Clone)]
pub struct Link {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link").field("server", &self.inner.options.server).finish_non_exhaustive()
    }
}

struct Inner {
    options: Options,
    host: Arc<dyn Host>,
    shared: Mutex<Shared>,
    /// 手机打开电脑本机网页时，同时请求的个数。
    localhost: Arc<localhost::Gate>,
    /// 最近处理过的网页请求编号，拒绝重放。
    recent: localhost::Recent,
    /// The terminals phones mirror, made on the first `terminal_open`.
    terminals: OnceLock<Option<Arc<terminal::Streams>>>,
    /// Even while connected or connecting, odd while paused. A transition invalidates queued pushes.
    remote_generation: AtomicUsize,
    log: log::Log,
    /// Phone commands for one task, run in the order they came (see `relay::Lanes`).
    lanes: Arc<relay::Lanes>,
    /// What goes to the server next, while connected.
    outbox: Outbox,
    /// Each task's events pushed so far: how many times, and the last seq. Held while they are queued, so a fetch's
    /// answer queued after a push knows of it ([`Link::send_fetched`]).
    task_pushes: Mutex<HashMap<duolo_core::TaskId, (u64, u64)>>,
    /// What phones were last given of each task ([`window::hold`]): a lock of its own, as it goes through every task.
    held: Mutex<window::Held>,
}

struct Shared {
    pending: Option<PendingPhone>,
    revoking: HashSet<String>,
    last_seen: HashMap<String, u64>,
    saved: Saved,
    key: KeyPair,
    /// 和每台手机之间的密钥（从保存的公钥和密码算出来）。
    channels: HashMap<String, Channel>,
    token: Option<String>,
    online: HashSet<String>,
    /// When each phone last said something (or came online), to tell whether it is still there (see [`QUIET`]).
    heard: HashMap<String, Instant>,
    /// Phones found quiet and not pushed to, logged once until they speak again.
    quiet: HashSet<String>,
    status: Status,
    /// Connected to the server: frames go through [`Inner::outbox`].
    connected: bool,
    /// The overview last sent to each phone, to send only what changed next (docs/design/realtime-sync.md, B1).
    sent: HashMap<String, Shown>,
    /// Phones the last patch had no room for all the changed rows outside the window: the rest in the next.
    behind: HashSet<String>,
    /// The tasks outside the window each phone keeps: only these are patched or said to be gone.
    kept: HashMap<String, window::Kept>,
    /// The latest overview cut as phones read it, worked out once for all of them ([`Link::shown`]).
    window: Option<Arc<window::Window>>,
    fitted: Option<Arc<Overview>>,
    /// The tasks whose new events each phone wants pushed; a phone not in it (an old one) gets every task's.
    watching: HashMap<String, HashSet<duolo_core::TaskId>>,
    /// 最近一次广播的总览，内容变了才加 `rev`。
    overview: Option<Overview>,
    rev: u64,
    /// How many reviews' findings and how many tasks the last whole overview sent left out to fit
    /// ([`desk::fit_overview`]), logged when it changes.
    left_out: (usize, usize),
    /// The window a phone has and its rows' versions, as its `sync` said, while this computer doesn't know what it
    /// sent it: the next overview for it is only what differs ([`window::resume`]).
    resume: HashMap<String, (u64, Vec<duolo_core::wire::RowVersion>)>,
    /// 这个进程里正在执行的命令编号。
    busy: HashSet<String>,
    /// Each phone's recent pushes and the reminders held to be summed up (`notify::for_phone`).
    pushed: HashMap<String, notify::Burst>,
}

/// What a phone says it keeps outside its window in a `sync` ([`duolo_core::wire::PhoneMessage::Sync`]'s `older` and
/// `olderStates`).
#[derive(Debug, Default)]
pub(crate) struct Older {
    /// None when the phone didn't say this time (its heartbeat).
    pub rows: Option<Vec<duolo_core::wire::RowVersion>>,
    /// The tasks it has only the states of, and how many issues each found.
    pub states: Vec<(duolo_core::TaskId, duolo_core::wire::TaskState, u32)>,
}

/// The overview as a phone gets it ([`Link::shown`]).
#[derive(Clone)]
enum Shown {
    Window(Arc<window::Window>),
    /// All of it, cut to fit a message.
    Whole(Arc<Overview>),
}

impl Shown {
    fn overview(&self) -> &Overview {
        match self {
            Self::Window(window) => &window.view,
            Self::Whole(overview) => overview,
        }
    }
}

impl Shared {
    /// Gives the overview a newer rev though it is the same: phones that have it get it again (as a patch, or made
    /// their way).
    fn renew(&mut self) {
        if self.overview.is_none() {
            return;
        }
        self.rev = (self.rev + 1).max(now_ms());
        let rev = self.rev;
        if let Some(overview) = self.overview.as_mut() {
            overview.rev = rev;
        }
    }

    /// What this computer keeps of a phone while linked: gone with it (unpaired), or from before it paired again.
    fn forget_phone(&mut self, phone: &str) {
        if self.pending.as_ref().is_some_and(|p| p.phone.id == phone) {
            self.pending = None;
        }
        self.last_seen.remove(phone);
        self.channels.remove(phone);
        self.online.remove(phone);
        self.heard.remove(phone);
        self.quiet.remove(phone);
        self.sent.remove(phone);
        self.resume.remove(phone);
        self.kept.remove(phone);
        self.behind.remove(phone);
        self.watching.remove(phone);
        self.pushed.remove(phone);
    }

    /// Online by the server's word and heard from within [`QUIET`].
    fn live(&self, phone: &str) -> bool {
        self.online.contains(phone) && self.heard.get(phone).is_some_and(|at| at.elapsed() < QUIET)
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Link {
    /// 读保存的身份，后台连服务器。没有配置服务器时什么也不做。
    pub fn start(options: Options, host: Arc<dyn Host>) -> Self {
        let file = options.paths.link_file();
        let mut saved = Saved::load(&file);
        let server = options.server.trim_end_matches('/').to_string();
        // 换了服务器：之前的设备和手机都在旧服务器上。
        if saved.server != server {
            saved = Saved {
                server: server.clone(),
                hide_push_details: saved.hide_push_details,
                key: saved.key,
                ever_paired: saved.ever_paired,
                ..Saved::default()
            };
        }
        let key = KeyPair::from_base64(&saved.key).unwrap_or_else(|_| KeyPair::generate());
        saved.key = key.secret_base64();
        saved.prune(now_ms());
        let channels = channels_of(&key, &saved.phones);
        let status = if server.is_empty() { Status::Off } else { Status::Connecting };
        let shared = Shared {
            pending: None,
            revoking: HashSet::new(),
            last_seen: HashMap::new(),
            saved,
            key,
            channels,
            token: None,
            online: HashSet::new(),
            heard: HashMap::new(),
            quiet: HashSet::new(),
            status,
            connected: false,
            sent: HashMap::new(),
            behind: HashSet::new(),
            kept: HashMap::new(),
            window: None,
            fitted: None,
            watching: HashMap::new(),
            overview: None,
            rev: now_ms(),
            left_out: (0, 0),
            resume: HashMap::new(),
            busy: HashSet::new(),
            pushed: HashMap::new(),
        };
        let log = log::open(&options.paths.logs());
        let link = Self {
            inner: Arc::new(Inner {
                log,
                options: Options { server, ..options },
                host,
                shared: Mutex::new(shared),
                localhost: Arc::default(),
                recent: localhost::Recent::default(),
                terminals: OnceLock::new(),
                remote_generation: AtomicUsize::new(0),
                lanes: Arc::default(),
                outbox: Outbox::default(),
                task_pushes: Mutex::default(),
                held: Mutex::default(),
            }),
        };
        if let Err(err) = link.save() {
            eprintln!("link: cannot save: {err:#}");
        }
        if !link.inner.options.server.is_empty() {
            relay::spawn(link.clone());
        }
        link
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.inner.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self) -> Result<()> {
        self.shared().saved.save(&self.inner.options.paths.link_file())
    }

    fn api(&self) -> Api {
        Api::new(&self.inner.options.server)
    }

    pub fn status(&self) -> Status {
        // Paused shows at once, before the link thread gets round to closing the connection.
        if self.paused() && !self.inner.options.server.is_empty() {
            return Status::Paused;
        }
        self.shared().status.clone()
    }

    /// Pauses or resumes remote control. While paused the link stays off the server: phones see this computer
    /// offline, and no commands or pushes go either way.
    pub fn set_paused(&self, paused: bool) {
        let generation = &self.inner.remote_generation;
        let mut current = generation.load(Ordering::SeqCst);
        while paused != (current % 2 == 1) {
            match generation.compare_exchange(current, current.wrapping_add(1), Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
    }

    pub fn paused(&self) -> bool {
        self.inner.remote_generation.load(Ordering::SeqCst) % 2 == 1
    }

    fn set_status(&self, status: Status) {
        self.shared().status = status;
    }

    /// 有在线的手机：值得算总览推过去。
    pub fn wants_updates(&self) -> bool {
        let shared = self.shared();
        shared.connected && shared.saved.phones.iter().any(|p| shared.live(&p.id))
    }

    #[cfg(test)]
    pub(crate) fn is_online(&self, phone: &str) -> bool {
        self.shared().online.contains(phone)
    }

    /// The phone said something: it is there. Returns whether it was taken to be there before.
    pub(crate) fn heard_from(&self, phone: &str) -> bool {
        let mut shared = self.shared();
        let was = shared.live(phone);
        shared.last_seen.insert(phone.to_owned(), now_ms());
        shared.heard.insert(phone.to_string(), Instant::now());
        if shared.quiet.remove(phone) {
            drop(shared);
            self.log(&format!("phone {} spoke again", log::short(phone)));
        }
        was
    }

    /// The server says a phone came or went.
    pub(crate) fn set_online(&self, phone: &str, online: bool) {
        let mut shared = self.shared();
        if online {
            shared.online.insert(phone.to_string());
            shared.heard.insert(phone.to_string(), Instant::now());
            shared.quiet.remove(phone);
        } else {
            shared.online.remove(phone);
            drop(shared);
            self.inner.outbox.forget_pushes(phone);
            self.forget_terminals(Some(phone));
        }
    }

    /// The connection to the server is up or gone.
    pub(crate) fn set_connected(&self, connected: bool) {
        let mut shared = self.shared();
        shared.connected = connected;
        if !connected {
            shared.online.clear();
            drop(shared);
            self.forget_terminals(None);
            self.inner.outbox.clear();
        }
    }

    /// 现算一份总览，变了时推给在线的手机（存下来，下一次同步请求拿到的就是它）。
    pub(crate) fn refresh_overview(&self) {
        let overview = self.inner.host.overview();
        self.publish(overview, &[]);
    }

    /// Something changed on this computer: pushes the new overview and events to phones that are there. Events go only
    /// to phones watching their task; the overview is made for each phone when it goes ([`Link::overview_frame`]).
    pub fn publish(&self, overview: Overview, events: &[TaskEvent]) {
        self.publish_at(overview, events, now_ms());
    }

    /// [`Link::publish`] at `now` (Unix ms). What moves with every bit of an agent's work changes for phones once a
    /// while ([`window::hold`]), but in the tasks a phone here has open.
    fn publish_at(&self, mut overview: Overview, events: &[TaskEvent], now: u64) {
        let open: HashSet<duolo_core::TaskId> = {
            let shared = self.shared();
            shared
                .watching
                .iter()
                .filter(|(phone, _)| shared.live(phone))
                .flat_map(|(_, tasks)| tasks.iter().copied())
                .collect()
        };
        let mut held = self.inner.held.lock().unwrap_or_else(|e| e.into_inner());
        window::hold(&mut held, &mut overview.tasks, now, &open);
        drop(held);
        let changed = self.stamp(overview).is_some();
        let mut by_task: Vec<(duolo_core::TaskId, Vec<TaskEvent>)> = Vec::new();
        for event in events {
            match by_task.iter_mut().find(|(task, _)| *task == event.task) {
                Some((_, list)) => list.push(event.clone()),
                None => by_task.push((event.task, vec![event.clone()])),
            }
        }
        let mut pushes = self.inner.task_pushes.lock().unwrap_or_else(|e| e.into_inner());
        for (task, list) in &by_task {
            let pushed = pushes.entry(*task).or_default();
            *pushed = (pushed.0 + 1, list.last().map_or(0, |e| e.seq));
        }
        for phone in self.live_phones() {
            let watching = self.shared().watching.get(&phone).cloned();
            for (task, list) in &by_task {
                if watching.as_ref().is_some_and(|w| !w.contains(task)) {
                    continue;
                }
                let latest = list.last().map_or(0, |e| e.seq);
                self.send_to(&phone, desk::events_page(*task, list.clone(), latest));
            }
            if changed {
                self.inner.outbox.push_overview(&phone);
            }
        }
    }

    /// How many times a task's events were pushed so far ([`Link::send_fetched`]).
    pub(crate) fn pushes(&self, task: duolo_core::TaskId) -> u64 {
        self.inner.task_pushes.lock().unwrap_or_else(|e| e.into_inner()).get(&task).map_or(0, |p| p.0)
    }

    /// A fetch's answer, read when the task had been pushed `pushes_before` times. Events pushed while it was read may
    /// reach the phone on either side of it: its `latest` is then theirs, so the phone doesn't take the older snapshot
    /// for a log that started over, and asks for what the snapshot lacks.
    pub(crate) fn send_fetched(&self, phone: &str, message: DesktopMessage, pushes_before: u64) {
        let pushes = self.inner.task_pushes.lock().unwrap_or_else(|e| e.into_inner());
        let message = match message {
            DesktopMessage::Events { task, events, latest, request } => {
                let latest = match pushes.get(&task) {
                    Some(&(count, seq)) if count != pushes_before => latest.max(seq),
                    _ => latest,
                };
                // An answer the phone waits for, not a push: it goes as a reply, not dropped after the few seconds a
                // push may wait (a task the phone has nothing of yet has no gap to find a lost one by).
                let frame = desk::encode(DesktopMessage::Events { task, events, latest, request });
                return self.seal_and_send(phone, &frame, true, Lane::Reply);
            }
            other => other,
        };
        self.send_to(phone, message);
    }

    /// A phone's `sync`: what it reads, the tasks it watches, the overview it has (`rev`) and what it keeps outside its
    /// window. It gets the current overview when it has another: only what changed when that is the one last sent to
    /// it; and the rows outside the window that differ from what it keeps.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sync(
        &self,
        phone: &str,
        rev: Option<u64>,
        features: Vec<String>,
        watching: Option<Vec<duolo_core::TaskId>>,
        rows: Vec<duolo_core::wire::RowVersion>,
        older: Older,
        was_live: bool,
    ) {
        let reads_otherwise = self.set_phone_features(phone, features);
        let reports = self.reads(phone, feature::phone::OLDER_VERSIONS);
        // A heartbeat's, with only the rev: when it isn't the one last sent, the phone is told to sync again with its
        // rows, unless one is on its way still (docs/design/push-pacing.md, P6).
        let beat =
            rev.is_some() && rows.is_empty() && older.rows.is_none() && self.reads(phone, feature::phone::SYNC_AGAIN);
        if beat && !reads_otherwise && self.shared().sent.get(phone).map(|o| o.overview().rev) != rev {
            let mut shared = self.shared();
            match watching {
                Some(tasks) => shared.watching.insert(phone.to_string(), tasks.into_iter().collect()),
                None => shared.watching.remove(phone),
            };
            drop(shared);
            if !self.inner.outbox.in_flight(phone, Instant::now()) {
                self.log(&format!(
                    "phone {} doesn't have the overview last sent: asked to sync again",
                    log::short(phone)
                ));
                self.send_to(phone, DesktopMessage::SyncAgain);
            }
            return;
        }
        let mut missed = false;
        // It asks for the current state: what it has of the last overview doesn't matter any more.
        self.inner.outbox.acked(phone);
        {
            let mut shared = self.shared();
            // An updated app reads the overview otherwise (a window, say) than the one it has was made for: it gets one
            // made its way, under a newer rev, as one with the rev it has would be taken for what it has.
            if reads_otherwise && shared.overview.is_some() {
                shared.renew();
                shared.sent.remove(phone);
            }
            match watching {
                Some(tasks) => shared.watching.insert(phone.to_string(), tasks.into_iter().collect()),
                None => shared.watching.remove(phone),
            };
            // What it keeps outside the window, as it says: what this computer took it to have given it may have been
            // lost on the way (docs/design/push-pacing.md, P5), or be on its way still.
            if let Some(rows) = older.rows.as_ref().filter(|_| reports) {
                let before = rev.and(shared.kept.get(phone));
                let kept = window::Kept::reported(rows, &older.states, rev.unwrap_or(0), before);
                shared.kept.insert(phone.to_string(), kept);
            }
            // It doesn't have what was last sent to it (it missed some, or this computer restarted): all of it next,
            // or only the rows that differ from what it says it has.
            if shared.sent.get(phone).map(|o| o.overview().rev) != rev {
                missed = shared.sent.remove(phone).is_some();
            }
            match rev {
                Some(rev) if !rows.is_empty() => shared.resume.insert(phone.to_string(), (rev, rows)),
                _ => shared.resume.remove(phone),
            };
        }
        // Not pushed to while taken to be away (a missed "online" notice, or quiet too long): the stored overview may
        // be stale, so work out a fresh one. A live phone needn't: the snapshot loop pushes every 250 ms.
        if !was_live {
            self.refresh_overview();
        }
        match self.current_overview(rev) {
            Some(_) => self.inner.outbox.push_overview(phone),
            None => {
                let shared = self.shared();
                // One that doesn't say what it keeps and missed one made for it alone (rows outside the window): those
                // it keeps may be older than this computer takes them for, so it gets the window again under a rev of
                // its own, and reads the pages again.
                if missed && !reports && shared.kept.contains_key(phone) && shared.resume.contains_key(phone) {
                    drop(shared);
                    self.log(&format!("phone {} missed a patch of its own: its window again", log::short(phone)));
                    self.inner.outbox.push_overview(phone);
                    return;
                }
                // Rows outside the window that the last patch had no room for (the pushes queued were dropped while it
                // was away), or that differ from what it says it keeps.
                let behind = shared.behind.contains(phone);
                let kept = shared.kept.get(phone).cloned().filter(|_| reports);
                drop(shared);
                let whole = self.shared().overview.clone().filter(|o| Some(o.rev) == rev);
                let Some(whole) = whole else { return };
                let shown = self.shown(phone, &whole);
                let differs = match (&kept, &shown) {
                    (Some(kept), Shown::Window(window)) => kept.behind(window, &whole),
                    _ => false,
                };
                if behind || differs {
                    self.shared().behind.insert(phone.to_string());
                    self.log(&format!(
                        "phone {} is behind on rows outside its window: patching them",
                        log::short(phone)
                    ));
                    self.inner.outbox.push_overview(phone);
                    return;
                }
                // It has the current one: what changes next goes as a patch. Recorded only while that is still the one
                // it said it has: one published since goes to it as usual.
                let mut shared = self.shared();
                shared.resume.remove(phone);
                if shared.overview.as_ref().is_some_and(|o| Some(o.rev) == rev) {
                    shared.sent.insert(phone.to_string(), shown);
                }
            }
        }
    }

    /// What a phone reads of its features.
    fn reads(&self, phone: &str, feature: &str) -> bool {
        self.shared().saved.phones.iter().any(|p| p.id == phone && p.features.iter().any(|f| f == feature))
    }

    /// The overview as `phone` gets it: a window of it when it reads them, else all of it cut to fit a message.
    fn shown(&self, phone: &str, whole: &Overview) -> Shown {
        if self.reads(phone, feature::phone::OVERVIEW_WINDOW) {
            Shown::Window(self.window(whole))
        } else {
            Shown::Whole(self.fitted(whole))
        }
    }

    /// The window of `whole`, worked out once for every phone.
    fn window(&self, whole: &Overview) -> Arc<window::Window> {
        if let Some(window) = self.shared().window.clone().filter(|w| w.view.rev == whole.rev) {
            return window;
        }
        // Off the lock: a long list takes a while.
        let window = Arc::new(window::Window::of(whole));
        let mut shared = self.shared();
        if shared.window.as_ref().is_none_or(|w| w.view.rev < whole.rev) {
            shared.window = Some(Arc::clone(&window));
        }
        window
    }

    /// All of `whole` cut to fit a message, worked out once for every phone that doesn't read windows.
    fn fitted(&self, whole: &Overview) -> Arc<Overview> {
        if let Some(fitted) = self.shared().fitted.clone().filter(|o| o.rev == whole.rev) {
            return fitted;
        }
        let mut fitted = whole.clone();
        let left_out = desk::fit_overview(&mut fitted);
        let fitted = Arc::new(fitted);
        let mut shared = self.shared();
        if shared.fitted.as_ref().is_none_or(|o| o.rev < whole.rev) {
            shared.fitted = Some(Arc::clone(&fitted));
        }
        let told = std::mem::replace(&mut shared.left_out, left_out);
        drop(shared);
        if left_out != told {
            let (reviews, tasks) = left_out;
            self.log(&format!("overview too large: left out the findings of {reviews} reviews and {tasks} tasks"));
        }
        fitted
    }

    /// The overview for a phone as it goes out, sealed: only what changed since the one last sent to it when it reads
    /// patches (or, when this computer doesn't know that, since the window the phone said it has), all of it
    /// otherwise; None when it has the current one.
    pub(crate) fn overview_frame(&self, phone: &str) -> Option<String> {
        let whole = self.current_overview(None)?;
        // Taken out while the patch is worked out off the lock (a long list takes a while).
        let (sent, resume, kept, was_behind) = {
            let mut shared = self.shared();
            // A rev past the overview's: a patch made for this phone only (rows it was behind on), nothing new since.
            let has = shared.sent.get(phone).is_some_and(|sent| sent.overview().rev >= whole.rev);
            if has && !shared.behind.contains(phone) {
                return None;
            }
            let kept = shared.kept.get(phone).cloned().unwrap_or_default();
            (shared.sent.remove(phone), shared.resume.remove(phone), kept, shared.behind.remove(phone))
        };
        let mut current = self.shown(phone, &whole);
        let patches = self.reads(phone, feature::phone::OVERVIEW_PATCH);
        let mut given = Vec::new();
        let mut behind = false;
        // What this goes from, when it is a patch.
        let base = sent.as_ref().map(|s| s.overview().rev).or(resume.as_ref().map(|(base, _)| *base));
        let mut message = match (&sent, resume, &current) {
            (Some(Shown::Window(sent)), _, Shown::Window(now)) if patches => {
                let (mut patch, older, more) = window::patch(sent, now, &whole, &kept);
                // Nothing this phone shows changed: none sent, and the next goes from what it has.
                let empty = patch.tasks.is_empty()
                    && patch.removed.is_empty()
                    && patch.order.is_none()
                    && patch.set.is_empty()
                    && patch.deleted.is_empty()
                    && patch.older_tasks.is_empty()
                    && !more;
                if empty {
                    let mut shared = self.shared();
                    if !shared.sent.contains_key(phone) {
                        shared.sent.insert(phone.to_string(), Shown::Window(Arc::clone(sent)));
                    }
                    return None;
                }
                (given, behind) = (older, more);
                // Only rows it was behind on: under a rev of its own, past any so far, which the overview's next goes
                // beyond. The window and the other phones stay as they are.
                if patch.base >= patch.rev {
                    let rev = {
                        let mut shared = self.shared();
                        shared.rev += 1;
                        shared.rev
                    };
                    patch.rev = rev;
                    current = Shown::Window(Arc::new(now.with_rev(rev)));
                }
                DesktopMessage::OverviewPatch(Box::new(patch))
            }
            (Some(Shown::Whole(sent)), _, Shown::Whole(now)) if patches => {
                DesktopMessage::OverviewPatch(Box::new(OverviewPatch::between(sent, now)))
            }
            (None, Some((base, rows)), Shown::Window(now)) => {
                // One that says what it keeps: the rows outside the window that differ too, and it keeps the rest.
                let mut patch = if self.reads(phone, feature::phone::OLDER_VERSIONS) {
                    let (patch, older, more) = window::resume_kept(now, &whole, base, &rows, &kept);
                    (given, behind) = (older, more);
                    patch
                } else {
                    window::resume(&now.view, &whole, base, &rows)
                };
                // It has this window but missed one made for it alone: under a rev of its own, as such patches have.
                if base >= patch.rev {
                    let rev = {
                        let mut shared = self.shared();
                        shared.rev += 1;
                        shared.rev
                    };
                    patch.rev = rev;
                    current = Shown::Window(Arc::new(now.with_rev(rev)));
                }
                DesktopMessage::OverviewPatch(Box::new(patch))
            }
            _ => DesktopMessage::Overview(Box::new(current.overview().clone())),
        };
        {
            let mut shared = self.shared();
            // A sync meanwhile recorded what the phone has. This one: nothing to send, and what it keeps stays. Another
            // than this goes from: all of this, sure to fit, under which it reads the pages again.
            if let Some(has) = shared.sent.get(phone).map(|s| s.overview().rev) {
                let patched = matches!(message, DesktopMessage::OverviewPatch(_)) && base == Some(has);
                if has == current.overview().rev {
                    // Rows outside the window this would have given it: worked out again.
                    if was_behind || behind || !given.is_empty() {
                        shared.behind.insert(phone.to_string());
                        drop(shared);
                        self.inner.outbox.push_overview(phone);
                    }
                    return None;
                }
                if !patched {
                    message = DesktopMessage::Overview(Box::new(current.overview().clone()));
                    (given, behind) = (Vec::new(), false);
                }
            }
            match &message {
                // What it has of the tasks outside the window now: the rows sent, and those that left the window.
                DesktopMessage::OverviewPatch(patch) if !patch.whole || patch.keep_older => {
                    let kept = shared.kept.entry(phone.to_string()).or_default();
                    kept.remove(&patch.deleted);
                    for (task, v) in given.drain(..) {
                        kept.patched(task, v, whole.rev);
                    }
                }
                // Whole: it reads the pages again.
                _ => {
                    shared.kept.remove(phone);
                }
            }
            shared.sent.insert(phone.to_string(), current);
            // What had no room goes in a patch right after this one.
            if behind {
                shared.behind.insert(phone.to_string());
            }
        }
        let sealed = self.seal(phone, &desk::encode(message), true);
        // Only when the overview says this computer waits: a phone says it has one only then.
        let waits = whole.features.iter().any(|f| f == feature::OVERVIEW_ACK);
        if sealed.is_some() && waits && self.reads(phone, feature::phone::OVERVIEW_ACK) {
            self.inner.outbox.await_ack(phone);
        }
        if behind {
            self.inner.outbox.push_overview(phone);
        }
        sealed
    }

    /// A phone has the overview at `rev` ([`duolo_core::wire::PhoneMessage::OverviewAck`]): its next may go. One for an
    /// overview before the last it was sent is for one that was given up on, and changes nothing.
    pub(crate) fn overview_acked(&self, phone: &str, rev: u64) {
        if self.shared().sent.get(phone).is_some_and(|sent| sent.overview().rev == rev) {
            self.inner.outbox.acked(phone);
        }
    }

    /// Tasks left out of the window, for a phone's [`duolo_core::wire::PhoneMessage::TaskPage`].
    pub(crate) fn task_page(
        &self,
        phone: &str,
        project: Option<String>,
        before: Option<duolo_core::wire::TaskCursor>,
        limit: u32,
        request: Option<String>,
    ) -> DesktopMessage {
        let whole = self.current_overview(None).unwrap_or_default();
        let window = self.window(&whole);
        let (tasks, more) = window::task_page(&whole, &window.view, project.as_deref(), before, limit);
        self.keeps(phone, tasks.iter().map(|t| t.id), &whole, false);
        DesktopMessage::TaskPage { project, tasks, more, rev: whole.rev, request }
    }

    /// Plans left out of the window ([`duolo_core::wire::PhoneMessage::PlanHistory`]), before a time and maybe an id.
    pub(crate) fn plan_history(
        &self,
        phone: &str,
        before: Option<(u64, Option<u64>)>,
        limit: u32,
        request: Option<String>,
    ) -> DesktopMessage {
        let whole = self.current_overview(None).unwrap_or_default();
        let window = self.window(&whole);
        let window::PlanPage { plans, tasks, states, issues, more } =
            window::plan_page(&whole, &window.view, before, limit);
        self.keeps(phone, tasks.iter().map(|t| t.id), &whole, false);
        self.keeps(phone, states.keys().copied(), &whole, true);
        fn by_id<V>(map: BTreeMap<duolo_core::TaskId, V>) -> BTreeMap<String, V> {
            map.into_iter().map(|(task, v)| (task.0.to_string(), v)).collect()
        }
        DesktopMessage::PlanHistory {
            plans,
            tasks,
            states: by_id(states),
            issues: by_id(issues),
            more,
            rev: whole.rev,
            request,
        }
    }

    /// A phone keeps `tasks` from outside the window, read in a page of `whole` (only their states when `states`): it
    /// is told when they change from what the page had, or go.
    fn keeps(&self, phone: &str, tasks: impl Iterator<Item = duolo_core::TaskId>, whole: &Overview, states: bool) {
        let by_id: HashMap<_, _> = whole.tasks.iter().map(|t| (t.id, t)).collect();
        let given: Vec<_> = tasks
            .filter_map(|id| {
                let t = by_id.get(&id)?;
                Some((id, t.state, window::plan_issues(t), (!states).then(|| window::row_version(t))))
            })
            .collect();
        let mut shared = self.shared();
        let kept = shared.kept.entry(phone.to_string()).or_default();
        for (task, state, issues, v) in given {
            match v {
                Some(v) => kept.read(task, v, whole.rev),
                None => kept.read_state(task, state, issues, whole.rev),
            }
        }
    }

    /// A project's branches ([`duolo_core::wire::PhoneMessage::Branches`]).
    pub(crate) fn branches(&self, project: String) -> DesktopMessage {
        let whole = self.current_overview(None).unwrap_or_default();
        let (branch, branches) = window::branches(&whole, &project);
        DesktopMessage::Branches { project, repo: None, branch, branches, request: None }
    }

    /// Gives the overview its `rev`, a higher one only when it differs from the last (after a restart it goes on from
    /// the current time); returns it when it changed. It is kept whole: each phone gets it cut as it reads it
    /// ([`Link::overview_frame`]).
    fn stamp(&self, mut overview: Overview) -> Option<Overview> {
        let mut shared = self.shared();
        // Compared as the one kept, under its rev (a patch for one phone may have taken a rev past it since).
        overview.rev = shared.overview.as_ref().map_or(shared.rev, |o| o.rev);
        if shared.overview.as_ref() == Some(&overview) {
            return None;
        }
        shared.rev = (shared.rev + 1).max(now_ms());
        overview.rev = shared.rev;
        shared.overview = Some(overview.clone());
        Some(overview)
    }

    /// 同步请求只读广播快照，不能提前消耗其他手机还没收到的变化。
    fn current_overview(&self, known: Option<u64>) -> Option<Overview> {
        let initial_rev = {
            let shared = self.shared();
            if let Some(overview) = &shared.overview {
                return (known != Some(overview.rev)).then(|| overview.clone());
            }
            shared.rev
        };
        // 首次广播之前也能回应配对。读取引擎期间若已有广播，优先用那份；
        // 否则使用初始版本，下一次广播必定带上更高的版本。
        let initial = Overview { rev: initial_rev, ..self.inner.host.overview() };
        let shared = self.shared();
        let latest = shared.overview.as_ref().unwrap_or(&initial);
        (known != Some(latest.rev)).then(|| latest.clone())
    }

    /// The phones to push to: online by the server's word and heard from lately. Logs the ones that went quiet.
    fn live_phones(&self) -> Vec<String> {
        let mut shared = self.shared();
        let quiet: Vec<String> = shared
            .saved
            .phones
            .iter()
            .filter(|p| shared.online.contains(&p.id) && !shared.live(&p.id) && !shared.quiet.contains(&p.id))
            .map(|p| p.id.clone())
            .collect();
        shared.quiet.extend(quiet.iter().cloned());
        let live = shared.saved.phones.iter().filter(|p| shared.live(&p.id)).map(|p| p.id.clone()).collect();
        drop(shared);
        for phone in quiet {
            self.inner.outbox.forget_pushes(&phone);
            self.log(&format!("phone {} quiet for {}s: not pushing to it", log::short(&phone), QUIET.as_secs()));
        }
        live
    }

    /// Seals a message and queues it; dropped while not connected, as the phone asks again once back. Only command
    /// results go to the offline mailbox; the rest a phone asks for again (docs/design/realtime-sync.md, A3).
    pub(crate) fn send_to(&self, phone: &str, message: DesktopMessage) {
        let lane = match &message {
            DesktopMessage::Result { .. } => Lane::Urgent,
            DesktopMessage::Overview(_) => Lane::Overview,
            DesktopMessage::Events { .. } => Lane::Events,
            _ => Lane::Reply,
        };
        self.seal_and_send(phone, &desk::encode(message), lane != Lane::Urgent, lane);
    }

    /// The phones' terminal streams, made on first use; None when the host has no terminals.
    pub(crate) fn terminals(&self) -> Option<Arc<terminal::Streams>> {
        self.inner
            .terminals
            .get_or_init(|| {
                let host = self.inner.host.terminals()?;
                let inner = Arc::downgrade(&self.inner);
                let send: terminal::Sender = Arc::new(move |phone: &str, plaintext: Vec<u8>| {
                    if let Some(inner) = inner.upgrade() {
                        Link { inner }.send_transient(phone, plaintext);
                    }
                });
                Some(terminal::Streams::new(host, send))
            })
            .clone()
    }

    /// A message about a terminal from `phone`.
    pub(crate) fn on_terminal(&self, phone: &str, message: terminal::PhoneTerminal) {
        match self.terminals() {
            Some(streams) => streams.post(phone, message, now_ms()),
            None => {
                if let terminal::PhoneTerminal::TerminalOpen { id, .. } = message {
                    let end = terminal::DesktopTerminal::TerminalEnd {
                        id,
                        error: Some(duolo_core::UserError::ComputerTooOld.code().into()),
                    };
                    self.send_transient(phone, terminal::encode(end));
                }
            }
        }
    }

    /// Ends the terminal streams of `phone` (None: of every phone), if any were made.
    fn forget_terminals(&self, phone: Option<&str>) {
        if let Some(Some(streams)) = self.inner.terminals.get() {
            streams.forget(phone);
        }
    }

    /// Whether a phone mirrors `task`'s terminal now.
    pub fn phone_watches_terminal(&self, task: duolo_core::TaskId) -> bool {
        matches!(self.inner.terminals.get(), Some(Some(streams)) if streams.watching(task))
    }

    /// 只给在线的手机、服务器不存进离线信箱的（网页隧道的响应：晚到了也没用）。
    pub(crate) fn send_transient(&self, phone: &str, plaintext: Vec<u8>) {
        self.seal_and_send(phone, &plaintext, true, Lane::Urgent);
    }

    fn seal_and_send(&self, phone: &str, plaintext: &[u8], transient: bool, lane: Lane) {
        if let Some(frame) = self.seal(phone, plaintext, transient) {
            self.inner.outbox.push(lane, phone, frame);
        }
    }

    /// The `send` frame for the server, or None while not connected.
    fn seal(&self, phone: &str, plaintext: &[u8], transient: bool) -> Option<String> {
        let shared = self.shared();
        let channel = shared.channels.get(phone).filter(|_| shared.connected)?;
        let id = uuid::Uuid::new_v4().to_string();
        let aad = crypto::header(&id, &shared.saved.device, phone);
        let deflates = plaintext.len() > DEFLATE_PAST
            && shared
                .saved
                .phones
                .iter()
                .any(|p| p.id == phone && p.features.iter().any(|f| f == feature::phone::DEFLATE));
        let body = if deflates {
            crypto::seal_deflated(&channel.to_phone, plaintext, &aad)
        } else {
            crypto::seal(&channel.to_phone, plaintext, &aad)
        };
        let mut frame = serde_json::json!({ "type": "send", "to": phone, "id": id, "body": body });
        if transient {
            frame["transient"] = true.into();
        } else {
            // Only results go to the mailbox, and only for a little while: past it the phone sends its command again
            // and gets the result this computer kept (docs/design/realtime-sync.md, "every message has an expiry").
            frame["ttl"] = RESULT_TTL_MS.into();
        }
        Some(frame.to_string())
    }

    /// 收到一条命令：看该怎么处理。要执行的（[`desk::Verdict::Run`]、[`desk::Verdict::Recover`]）
    /// 在同一把锁里记为执行中并保存，重发的同一条不会再执行；直接回结果的也在这里记下。
    pub(crate) fn begin(&self, id: &str, at: u64, command: &duolo_core::Command) -> desk::Verdict {
        let now = now_ms();
        let mut shared = self.shared();
        let verdict = desk::check(&shared.saved, &shared.busy, id, at, command, now);
        let mut saved = shared.saved.clone();
        match &verdict {
            desk::Verdict::Run | desk::Verdict::Recover => desk::start(&mut saved, id, at, now),
            desk::Verdict::Refuse(result) if saved.is_running(id) => desk::remember(&mut saved, id, at, now, result),
            _ => return verdict,
        }
        if let Err(err) = saved.save(&self.inner.options.paths.link_file()) {
            eprintln!("link: cannot persist command: {err:#}");
            return desk::Verdict::StorageFailure;
        }
        shared.saved = saved;
        if matches!(verdict, desk::Verdict::Run | desk::Verdict::Recover) {
            shared.busy.insert(id.to_string());
        }
        verdict
    }

    /// 命令执行完：记下结果（要保存），不再算执行中。
    pub(crate) fn finish(&self, id: &str, at: u64, result: &duolo_core::CommandResult) {
        {
            let mut shared = self.shared();
            shared.busy.remove(id);
            desk::remember(&mut shared.saved, id, at, now_ms(), result);
        }
        if let Err(err) = self.save() {
            eprintln!("link: cannot save the command result: {err:#}");
        }
    }

    /// A line in `logs/link.log` (see [`log`]).
    pub(crate) fn log(&self, line: &str) {
        self.inner.log.write(line);
    }

    /// Receives the images a phone sealed onto the server for `command` (see `images`).
    pub(crate) fn receive_images(&self, command: Command) -> Result<Command, duolo_core::UserError> {
        struct Server<'a>(&'a Link);
        impl images::Blobs for Server<'_> {
            fn fetch(&self, id: &str) -> Result<Vec<u8>> {
                self.0.api().blob(&self.0.token()?, id)
            }
            fn delete(&self, id: &str) {
                if let Ok(token) = self.0.token() {
                    let _ = self.0.api().delete_blob(&token, id);
                }
            }
        }
        images::receive(&self.inner.options.paths, &Server(self), command, &|line| self.log(line))
    }

    /// Reminders held back in a burst wait for a phone's window to have room (see [`Link::notify`]): whoever calls it
    /// keeps calling while this is true, with no notices too. Not while paused, when nothing is pushed.
    pub fn holds_pushes(&self) -> bool {
        !self.paused() && self.shared().pushed.values().any(notify::Burst::holds)
    }

    /// 有没有配好对的手机（没有时不用写推送的内容）。
    pub fn has_phones(&self) -> bool {
        !self.inner.options.server.is_empty() && !self.shared().saved.phones.is_empty()
    }

    /// 给不在线的手机发推送通知（在后台线程里请求服务器，不挡住调用方）。在线的手机开着应用，已经看到了。
    /// Called on every snapshot, with no notices too: reminders held back in a burst go once a phone's window has room.
    pub fn notify(&self, notices: Vec<Notice>) {
        let generation = self.inner.remote_generation.load(Ordering::SeqCst);
        if generation % 2 == 1 {
            return;
        }
        // Avoid starting a worker on every snapshot while a phone is still within its push window.
        if notices.is_empty() && !self.shared().pushed.values().any(|burst| burst.ready(now_ms())) {
            return;
        }
        let link = self.clone();
        let spawned = std::thread::Builder::new().name("duolo-push".into()).spawn(move || {
            if let Err(err) = link.push(notices, generation) {
                eprintln!("link: cannot push: {err:#}");
            }
        });
        if let Err(err) = spawned {
            eprintln!("link: cannot start the push thread: {err}");
        }
    }

    /// Pushes `notices` to every phone that isn't online, each phone's share worked out on its own: a burst is summed
    /// up for phones that can read summaries (`notify::for_phone`), and each push carries its task's collapse id.
    fn push(&self, notices: Vec<Notice>, generation: usize) -> Result<()> {
        let current = || self.inner.remote_generation.load(Ordering::SeqCst) == generation;
        if !current() {
            return Ok(());
        }
        let now = now_ms();
        let sealed: Vec<(String, String, String, Option<String>)> = {
            let mut guard = self.shared();
            let shared = &mut *guard;
            let mut out = Vec::new();
            // Held only for phones that can still get them: one online sees it all in the app, and one unpaired or
            // without its keys never will (left in, it would keep `notify` asking on every snapshot).
            let live: HashSet<String> =
                shared.saved.phones.iter().filter(|p| shared.live(&p.id)).map(|p| p.id.clone()).collect();
            let (phones, channels) = (&shared.saved.phones, &shared.channels);
            shared
                .pushed
                .retain(|id, _| !live.contains(id) && channels.contains_key(id) && phones.iter().any(|p| &p.id == id));
            for phone in shared.saved.phones.iter().filter(|p| !live.contains(&p.id)) {
                let Some(channel) = shared.channels.get(&phone.id) else { continue };
                let dedicated = phone.features.iter().any(|f| f == feature::phone::PUSH_KEY);
                let push_key = if dedicated { &channel.push } else { &channel.to_phone };
                let summary = phone.features.iter().any(|f| f == feature::phone::SUMMARY);
                let recent = shared.pushed.entry(phone.id.clone()).or_default();
                for notice in notify::for_phone(recent, now, &notices, summary) {
                    let collapse = (notice.task.0 != 0).then(|| crypto::collapse_id(&channel.to_phone, notice.task.0));
                    let notice = if shared.saved.hide_push_details {
                        notify::private_notice(notice)
                    } else {
                        notify::shorten(notice)
                    };
                    let plain = desk::encode(DesktopMessage::Notify(notice));
                    let id = uuid::Uuid::new_v4().to_string();
                    let aad = crypto::header(&id, &shared.saved.device, &phone.id);
                    out.push((phone.id.clone(), id, crypto::seal(push_key, &plain, &aad), collapse));
                }
            }
            out
        };
        if sealed.is_empty() {
            return Ok(());
        }
        let (token, _) = self.ready()?;
        let mut gone = false;
        for (phone, id, body, collapse) in sealed {
            // Recheck for every recipient and auth retry. An HTTP request already in flight can finish.
            let pushed = self.with_token_retry(&token, |api, token| {
                if current() {
                    api.push(token, &phone, &id, &body, collapse.as_deref()).map(drop)
                } else {
                    Ok(())
                }
            });
            // One phone gone or one request failing doesn't keep the others' pushes back.
            match pushed {
                Err(err) if api_error(&err) == Some(&ApiError::Status(404)) => gone = true,
                Err(err) => eprintln!("link: cannot push to {phone}: {err:#}"),
                Ok(()) => {}
            }
        }
        if gone {
            self.forget_gone(&token)?;
        }
        Ok(())
    }

    /// What a phone said it can read, from its sync; saved when it changed.
    /// Records what a phone reads; true when that changed (an updated app).
    pub(crate) fn set_phone_features(&self, phone: &str, features: Vec<String>) -> bool {
        let changed = {
            let mut shared = self.shared();
            match shared.saved.phones.iter_mut().find(|p| p.id == phone) {
                Some(record) if record.features != features => {
                    record.features = features;
                    true
                }
                _ => false,
            }
        };
        if changed {
            if let Err(err) = self.save() {
                eprintln!("link: cannot save the phone's features: {err:#}");
            }
        }
        changed
    }

    /// 配好对的手机。
    pub fn phones(&self) -> Vec<PhoneView> {
        let shared = self.shared();
        shared
            .saved
            .phones
            .iter()
            .map(|p| PhoneView {
                id: p.id.clone(),
                name: p.name.clone(),
                platform: p.platform.clone(),
                online: shared.online.contains(&p.id),
                paired_at: p.paired_at,
                last_seen: shared.last_seen.get(&p.id).copied(),
                approval: None,
            })
            .collect()
    }

    pub fn hide_push_details(&self) -> bool {
        self.shared().saved.hide_push_details
    }

    pub fn set_hide_push_details(&self, hide: bool) -> Result<()> {
        let mut shared = self.shared();
        let mut next = shared.saved.clone();
        next.hide_push_details = hide;
        next.save(&self.inner.options.paths.link_file())?;
        shared.saved = next;
        Ok(())
    }

    pub fn pending_phone(&self) -> Option<PhoneView> {
        let mut shared = self.shared();
        let p = shared.pending.as_ref()?;
        if p.expires_at <= now_ms() {
            shared.pending = None;
            drop(shared);
            self.retry_revocations();
            return None;
        }
        Some(PhoneView {
            id: p.phone.id.clone(),
            name: p.phone.name.clone(),
            platform: p.phone.platform.clone(),
            online: false,
            paired_at: 0,
            last_seen: None,
            approval: Some(p.request.clone()),
        })
    }

    /// Bind the decision to the exact offer, even if a new pairing arrived while the dialog was open.
    pub fn decide_pairing(&self, request: &str, allow: bool) -> Result<()> {
        let mut shared = self.shared();
        let Some(p) = shared.pending.as_ref().filter(|p| p.request == request) else { return Ok(()) };
        let id = p.phone.id.clone();
        if !allow || p.expires_at <= now_ms() {
            shared.pending = None;
            shared.revoking.insert(id.clone());
            drop(shared);
            return self.revoke_session(&id);
        }
        let mut phone = p.phone.clone();
        phone.paired_at = now_ms();
        let features = phone.features.clone();
        let channel = shared
            .key
            .channel(&crypto::key32(&phone.key)?, &crypto::from_base64(&phone.secret)?)
            .context("invalid pairing key")?;
        let mut next = shared.saved.clone();
        let first = !std::mem::replace(&mut next.ever_paired, true);
        next.unapproved.retain(|other| other != &id);
        next.phones.retain(|record| record.id != id);
        next.phones.push(phone);
        next.save(&self.inner.options.paths.link_file())?;
        shared.saved = next;
        shared.forget_phone(&id);
        shared.channels.insert(id.clone(), channel);
        shared.last_seen.insert(id.clone(), now_ms());
        shared.heard.insert(id.clone(), Instant::now());
        shared.online.insert(id.clone());
        drop(shared);
        if first {
            self.inner.host.first_phone_paired();
        }
        self.sync(&id, None, features, None, Vec::new(), Older::default(), false);
        Ok(())
    }

    /// The QR code for installing the phone app from this computer's server; None without a server. Needs no network.
    pub fn install_code(&self) -> Result<Option<InstallCode>> {
        install_code(&self.inner.options.server)
    }

    /// 生成一个配对二维码（要连服务器，请在后台线程调用）。
    pub fn pair(&self) -> Result<Pairing> {
        let (token, _) = self.ready()?;
        let code = self.with_token_retry(&token, |api, token| api.create_pairing(token))?;
        let secret = crypto::random_secret();
        let expires_at = now_ms() + PAIRING_TTL_MS;
        let public = {
            let mut shared = self.shared();
            shared.saved.prune(now_ms());
            shared.pending = None;
            shared.saved.pairings.clear();
            shared.saved.pairings.push(OpenPairing { secret: crypto::base64(&secret), expires_at });
            shared.key.public_bytes()
        };
        self.retry_revocations();
        self.save()?;
        let link = pairing_link(&self.inner.options.server, &code, &public, &secret);
        Ok(Pairing { svg: qr_svg(&link)?, link, expires_at })
    }

    /// Only revoke sessions proven to belong to our own pairing attempts. Other peers
    /// in the server's hello may be phones paired with another computer.
    fn retry_revocations(&self) {
        let mut shared = self.shared();
        if shared.pending.as_ref().is_some_and(|p| p.expires_at <= now_ms()) {
            shared.pending = None;
        }
        let Shared { saved, pending, revoking, .. } = &mut *shared;
        let mut ids = Vec::new();
        for id in &saved.unapproved {
            if pending.as_ref().is_some_and(|p| &p.phone.id == id) {
                continue;
            }
            if revoking.insert(id.clone()) {
                ids.push(id.clone());
            }
        }
        drop(shared);
        if ids.is_empty() {
            return;
        }
        let link = self.clone();
        std::thread::spawn(move || {
            for id in ids {
                if let Err(err) = link.revoke_session(&id) {
                    link.log(&format!("cannot revoke unapproved phone: {err:#}"));
                }
            }
        });
    }

    fn revoke_session(&self, id: &str) -> Result<()> {
        let result = self.unpair(id);
        self.shared().revoking.remove(id);
        result
    }

    /// 解除一台手机：服务器上删掉它（它的登录随之失效），本机也忘掉。
    pub fn unpair(&self, id: &str) -> Result<()> {
        let (token, _) = self.ready()?;
        self.with_token_retry(&token, |api, token| api.remove_device(token, id))?;
        self.forget(&[id.to_string()])
    }

    /// Forgets phones gone from the server (removed here, unlinked or signed out on the phone).
    pub(crate) fn forget(&self, ids: &[String]) -> Result<()> {
        {
            let mut shared = self.shared();
            shared.saved.phones.retain(|p| !ids.contains(&p.id));
            shared.saved.unapproved.retain(|id| !ids.contains(id));
            for id in ids {
                shared.forget_phone(id);
            }
        }
        for id in ids {
            self.inner.outbox.forget_pushes(id);
            self.forget_terminals(Some(id));
        }
        self.save()
    }

    /// A push to a phone the server didn't know: asks which phones it still has and forgets the others. Asked rather
    /// than taken from the 404 alone, which a gateway in the way could answer too.
    fn forget_gone(&self, token: &str) -> Result<()> {
        let (_, devices) = self.with_token_retry(token, |api, token| api.devices(token))?;
        let gone: Vec<String> = {
            let shared = self.shared();
            shared.saved.phones.iter().filter(|p| !devices.iter().any(|d| d.id == p.id)).map(|p| p.id.clone()).collect()
        };
        if gone.is_empty() {
            return Ok(());
        }
        self.log(&format!("forgot {} phone(s) gone from the server", gone.len()));
        self.forget(&gone)
    }

    /// 确保有令牌、这台电脑登记过，返回令牌和设备编号。
    fn ready(&self) -> Result<(String, String)> {
        let token = self.token()?;
        let device = self.shared().saved.device.clone();
        if !device.is_empty() {
            return Ok((token, device));
        }
        let device = self.register(&token)?;
        Ok((token, device))
    }

    /// 在服务器上的令牌：和语音识别共用，没有就领一个匿名的。
    fn token(&self) -> Result<String> {
        if let Some(token) = self.shared().token.clone() {
            return Ok(token);
        }
        let file = self.inner.options.paths.account_file();
        let server = &self.inner.options.server;
        let token = match Account::load(&file).token_for(server) {
            Some(token) => token.to_string(),
            None => self.sign_in_again()?,
        };
        self.shared().token = Some(token.clone());
        Ok(token)
    }

    /// 领一个新的匿名身份。是新的账号了：之前的设备和手机都不算数。
    fn sign_in_again(&self) -> Result<String> {
        let file = self.inner.options.paths.account_file();
        let server = self.inner.options.server.clone();
        let saved = Account::load(&file);
        if saved.token_for(&server).is_some() && !saved.anonymous {
            // 用邮箱登录的账号不悄悄换掉，让用户重新登录。
            anyhow::bail!(ApiError::Unauthorized);
        }
        let token = self.api().sign_in_anonymous().context("cannot sign in to the Duolo server")?;
        Account { server, token: token.clone(), anonymous: true }.save(&file)?;
        {
            let mut shared = self.shared();
            shared.token = Some(token.clone());
            shared.saved.device.clear();
            shared.saved.phones.clear();
            shared.saved.unapproved.clear();
            shared.saved.pairings.clear();
            shared.pending = None;
            shared.last_seen.clear();
            shared.channels.clear();
        }
        self.save()?;
        Ok(token)
    }

    /// 登记这台电脑，记下设备编号。
    fn register(&self, token: &str) -> Result<String> {
        let public = self.shared().key.public_base64();
        let o = &self.inner.options;
        let device = self.api().register(token, &o.name, &o.platform, &public)?;
        self.shared().saved.device = device.clone();
        self.save()?;
        Ok(device)
    }

    /// 调一个要登录的接口；令牌失效时重新领一次、没登记时登记一次，再试。
    fn with_token_retry<T>(&self, token: &str, call: impl Fn(&Api, &str) -> Result<T>) -> Result<T> {
        let api = self.api();
        match call(&api, token) {
            Err(err) if api_error(&err) == Some(&ApiError::Unauthorized) => {
                self.shared().token = None;
                let token = self.sign_in_again()?;
                self.register(&token)?;
                call(&api, &token)
            }
            Err(err) if api_error(&err) == Some(&ApiError::NotRegistered) => {
                self.register(token)?;
                call(&api, token)
            }
            result => result,
        }
    }

    /// Unknown phones only prove possession of the QR secret. Nothing is dispatched until local approval.
    fn open_from(&self, from: &str, id: &str, body: &str) -> Option<Vec<u8>> {
        let (aad, known) = {
            let shared = self.shared();
            (crypto::header(id, from, &shared.saved.device), shared.channels.get(from).cloned())
        };
        if let Some(channel) = known {
            return crypto::open(&channel.from_phone, body, &aad).ok();
        }
        if self.shared().saved.pairings.is_empty() {
            return None;
        }
        // 新手机：从服务器拿它的公钥。
        let token = self.token().ok()?;
        let (_, devices) = self.with_token_retry(&token, |api, token| api.devices(token)).ok()?;
        let device = devices.into_iter().find(|d| d.id == from)?;
        let phone_key = crypto::key32(&device.public_key).ok()?;
        let mut shared = self.shared();
        let now = now_ms();
        let found = shared.saved.pairings.iter().filter(|p| p.expires_at > now).find_map(|pairing| {
            let secret = crypto::from_base64(&pairing.secret).ok()?;
            let channel = shared.key.channel(&phone_key, &secret)?;
            let plaintext = crypto::open(&channel.from_phone, body, &aad).ok()?;
            Some((pairing.secret.clone(), pairing.expires_at, plaintext))
        });
        let (secret, expires_at, plaintext) = found?;
        let features = match desk::decode(&plaintext) {
            Some(duolo_core::wire::PhoneMessage::Sync { features, .. }) => features,
            _ => return None,
        };
        if shared.saved.unapproved.contains(&device.id) || shared.saved.phones.iter().any(|p| p.id == device.id) {
            return None;
        }
        // Persist the cleanup obligation with consumption of the secret, before exposing the offer.
        shared.saved.pairings.clear();
        shared.saved.unapproved.push(device.id.clone());
        shared.saved.save(&self.inner.options.paths.link_file()).ok()?;
        shared.pending = Some(PendingPhone {
            phone: PhoneRecord {
                id: device.id,
                name: device.name,
                platform: device.platform,
                key: device.public_key,
                secret,
                paired_at: 0,
                features,
            },
            expires_at,
            request: uuid::Uuid::new_v4().to_string(),
        });
        None
    }
}

fn channels_of(key: &KeyPair, phones: &[PhoneRecord]) -> HashMap<String, Channel> {
    phones
        .iter()
        .filter_map(|p| {
            let phone = crypto::key32(&p.key).ok()?;
            let secret = crypto::from_base64(&p.secret).ok()?;
            Some((p.id.clone(), key.channel(&phone, &secret)?))
        })
        .collect()
}

/// 配对链接，格式见 mobile/contract/behavior.json 的 `pairing`。
fn pairing_link(server: &str, code: &str, public: &[u8; 32], secret: &[u8]) -> String {
    format!(
        "duolo://pair?v=1&server={}&code={}&key={}&secret={}",
        percent_encode(server),
        percent_encode(code),
        crypto::base64url(public),
        crypto::base64url(secret)
    )
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn install_code(server: &str) -> Result<Option<InstallCode>> {
    let server = server.trim_end_matches('/');
    if server.is_empty() {
        return Ok(None);
    }
    let url = format!("{server}/app");
    Ok(Some(InstallCode { svg: qr_svg(&url)?, url }))
}

fn qr_svg(text: &str) -> Result<String> {
    use qrcode::render::svg;
    let code = qrcode::QrCode::new(text.as_bytes()).context("cannot make the QR code")?;
    Ok(code.render::<svg::Color<'_>>().min_dimensions(220, 220).quiet_zone(true).build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_does_not_consume_the_next_broadcast() {
        struct TestHost;
        impl Host for TestHost {
            fn overview(&self) -> Overview {
                Overview::default()
            }
            fn events_since(&self, _: duolo_core::TaskId, _: u64) -> Vec<TaskEvent> {
                unreachable!()
            }
            fn review(&self, _: duolo_core::TaskId) -> Option<(u64, String)> {
                unreachable!()
            }
            fn execute(&self, _: &str, _: duolo_core::Command) -> duolo_core::CommandResult {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let options = Options {
            paths: Paths::at(dir.path()),
            server: String::new(),
            name: "Desktop".into(),
            platform: "mac".into(),
        };
        let link = Link::start(options, Arc::new(TestHost));
        let initial = link.current_overview(None).unwrap();
        let first = link.stamp(initial.clone()).expect("other phones still need the first broadcast");
        assert!(first.rev > initial.rev);
        let next = link.stamp(Overview { writer: "another".into(), ..initial }).unwrap();
        assert_eq!(link.current_overview(Some(first.rev)).unwrap(), next);
        assert!(link.current_overview(Some(next.rev)).is_none());
        assert!(next.rev > first.rev);
        assert!(link.stamp(next).is_none());
    }

    #[test]
    fn a_refresh_replaces_an_overview_that_went_stale_while_nobody_was_listening() {
        // 写代码的 Agent 换过一次：第二次现算的总览和第一次不一样。
        struct ChangingHost(std::sync::atomic::AtomicBool);
        impl Host for ChangingHost {
            fn overview(&self) -> Overview {
                let changed = self.0.swap(true, std::sync::atomic::Ordering::SeqCst);
                Overview { writer: if changed { "codex" } else { "claude" }.into(), ..Overview::default() }
            }
            fn events_since(&self, _: duolo_core::TaskId, _: u64) -> Vec<TaskEvent> {
                unreachable!()
            }
            fn review(&self, _: duolo_core::TaskId) -> Option<(u64, String)> {
                unreachable!()
            }
            fn execute(&self, _: &str, _: duolo_core::Command) -> duolo_core::CommandResult {
                unreachable!()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let options = Options {
            paths: Paths::at(dir.path()),
            server: String::new(),
            name: "Desktop".into(),
            platform: "mac".into(),
        };
        let link = Link::start(options, Arc::new(ChangingHost(Default::default())));
        let stale = link.stamp(link.inner.host.overview()).unwrap();
        // 手机已经有这一份，没人推送时同步请求什么也拿不到。
        assert!(link.current_overview(Some(stale.rev)).is_none());
        assert!(!link.is_online("phone"));
        link.refresh_overview();
        let fresh = link.current_overview(Some(stale.rev)).expect("the phone gets the current state");
        assert_eq!(fresh.writer, "codex");
        assert!(fresh.rev > stale.rev);
    }

    struct NoHost;
    impl Host for NoHost {
        fn overview(&self) -> Overview {
            Overview::default()
        }
        fn events_since(&self, _: duolo_core::TaskId, _: u64) -> Vec<TaskEvent> {
            Vec::new()
        }
        fn review(&self, _: duolo_core::TaskId) -> Option<(u64, String)> {
            None
        }
        fn execute(&self, _: &str, _: duolo_core::Command) -> duolo_core::CommandResult {
            unreachable!()
        }
    }

    /// Pushes held back for an offline phone keep the caller's rounds coming, but not while paused: nothing goes then.
    #[test]
    fn held_pushes_count_only_while_not_paused() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        assert!(!link.holds_pushes());
        {
            let mut shared = link.shared();
            let burst = shared.pushed.entry("phone".into()).or_default();
            // A full window, then one more: held for the next.
            notify::for_phone(burst, 0, &vec![Notice::default(); 3], true);
            notify::for_phone(burst, 1, &[Notice::default()], true);
        }
        assert!(link.holds_pushes());
        link.set_paused(true);
        assert!(!link.holds_pushes(), "paused");
        link.set_paused(false);
        assert!(link.holds_pushes());
    }

    #[test]
    fn private_previews_survive_restart_and_expired_offers_cannot_activate() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        link.set_hide_push_details(true).unwrap();
        assert!(offline_link(dir.path()).hide_push_details());
        link.shared().pending = Some(PendingPhone {
            phone: PhoneRecord { id: "phone".into(), ..Default::default() },
            expires_at: now_ms().saturating_sub(1),
            request: "expired".into(),
        });
        assert!(link.pending_phone().is_none());
        link.decide_pairing("expired", true).unwrap();
        assert!(link.phones().is_empty());
        assert!(link.shared().channels.is_empty());
    }

    #[test]
    fn failed_revocation_survives_restart_and_retries_only_the_unapproved_phone() {
        use std::io::{BufRead, BufReader, Write};
        let dir = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let open = || {
            let mut link = offline_link(dir.path());
            Arc::get_mut(&mut link.inner).unwrap().options.server = server.clone();
            link.shared().token = Some("test-token".into());
            link
        };
        let offer = |link: &Link, expires_at| {
            let mut shared = link.shared();
            shared.saved.unapproved.push("pending".into());
            shared.pending = Some(PendingPhone {
                phone: PhoneRecord { id: "pending".into(), ..Default::default() },
                request: "offer".into(),
                expires_at,
            });
            drop(shared);
            link.save().unwrap();
        };
        let link = open();
        link.shared().saved.device = "desktop".into();
        link.shared().saved.phones.push(PhoneRecord { id: "kept".into(), ..Default::default() });
        offer(&link, now_ms() + PAIRING_TTL_MS);
        link.retry_revocations();
        assert!(link.shared().revoking.is_empty());
        let responder = std::thread::spawn(move || {
            for status in ["503 Unavailable", "200 OK", "200 OK"] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(&socket).lines();
                assert_eq!(lines.next().unwrap().unwrap(), "DELETE /v1/devices/pending HTTP/1.1");
                while !lines.next().unwrap().unwrap().is_empty() {}
                write!(socket, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            }
        });
        assert!(link.decide_pairing("offer", false).is_err());
        assert!(link.pending_phone().is_none());
        drop(link);
        let link = open();
        assert_eq!(link.shared().saved.unapproved, ["pending"]);
        link.retry_revocations();
        let check_revoked = || {
            let until = Instant::now() + Duration::from_secs(3);
            while !link.shared().revoking.is_empty() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(10));
            }
            let saved = Saved::load(&link.inner.options.paths.link_file());
            assert!(saved.unapproved.is_empty());
            assert_eq!(saved.phones[0].id, "kept");
        };
        check_revoked();
        offer(&link, now_ms().saturating_sub(1));
        assert!(link.pending_phone().is_none());
        check_revoked();
        responder.join().unwrap();
    }

    #[test]
    fn the_install_code_opens_the_servers_app_page() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(offline_link(dir.path()).install_code().unwrap(), None);
        let code = install_code("https://relay.example.org/").unwrap().unwrap();
        assert_eq!(code.url, "https://relay.example.org/app");
        assert!(code.svg.contains("<svg"));
    }

    fn offline_link(dir: &std::path::Path) -> Link {
        let options =
            Options { paths: Paths::at(dir), server: String::new(), name: "Desktop".into(), platform: "mac".into() };
        Link::start(options, Arc::new(NoHost))
    }

    /// What the link would write next at `at`, opened as the phone opens it: overviews made as they go, the rest as
    /// queued.
    fn written(link: &Link, phone: &str, at: Instant) -> Vec<DesktopMessage> {
        written_sized(link, phone, at).into_iter().map(|(message, _)| message).collect()
    }

    /// [`written`], with each frame's size as it goes to the server.
    fn written_sized(link: &Link, phone: &str, at: Instant) -> Vec<(DesktopMessage, usize)> {
        written_all(link, at)
            .into_iter()
            .filter(|(to, ..)| to == phone)
            .map(|(_, message, size)| (message, size))
            .collect()
    }

    /// What the link would write next at `at`, to every phone, with each frame's size.
    fn written_all(link: &Link, at: Instant) -> Vec<(String, DesktopMessage, usize)> {
        let mut out = Vec::new();
        while let Some(queued) = link.inner.outbox.next(at) {
            let frame = match queued.lane {
                Lane::Overview => match link.overview_frame(&queued.phone) {
                    Some(frame) => frame,
                    None => continue,
                },
                _ => queued.frame,
            };
            let size = frame.len();
            let frame: serde_json::Value = serde_json::from_str(&frame).unwrap();
            let phone = frame["to"].as_str().unwrap().to_string();
            let channel = link.shared().channels[&phone].clone();
            let aad = crypto::header(frame["id"].as_str().unwrap(), &link.shared().saved.device, &phone);
            let plain = crypto::open(&channel.to_phone, frame["body"].as_str().unwrap(), &aad).unwrap();
            let message = serde_json::from_slice::<duolo_core::wire::Packet<DesktopMessage>>(&plain).unwrap().message;
            out.push((phone, message, size));
        }
        out
    }

    /// A phone reading windows gets 60 of 300 tasks, deflated, then patches saying which tasks went from the computer;
    /// back after this computer forgot what it sent, only the rows that differ. A phone that doesn't still gets all.
    #[test]
    fn phones_reading_windows_get_a_window() {
        use duolo_core::wire::{RowVersion, TaskOverview};
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            for (id, key) in [("new", 1), ("old", 3)] {
                shared.saved.phones.push(PhoneRecord { id: id.into(), ..PhoneRecord::default() });
                shared
                    .channels
                    .insert(id.into(), Channel { push: [3; 32], to_phone: [key; 32], from_phone: [key + 1; 32] });
                shared.online.insert(id.into());
                shared.heard.insert(id.into(), Instant::now());
            }
        }
        let task = |id: u64| -> TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": format!("Task {id}"), "status": "idle", "state": "written",
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"},
                "updatedAt": id, "last": "Done. ".repeat(200)
            }))
            .unwrap()
        };
        let start = Instant::now();
        let at = |n: u32| start + Duration::from_millis(1500) * n;
        let reads = vec![
            feature::phone::OVERVIEW_PATCH.to_string(),
            feature::phone::OVERVIEW_WINDOW.to_string(),
            feature::phone::DEFLATE.to_string(),
        ];
        let tasks: Vec<TaskOverview> = (1..=300).map(task).collect();
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        link.sync("new", None, reads.clone(), None, vec![], Older::default(), true);
        let got = written(&link, "new", at(0));
        let [DesktopMessage::Overview(window)] = got.as_slice() else { panic!("{got:?}") };
        assert_eq!(window.tasks.len(), window::WINDOW_ROWS);
        assert_eq!(window.older.as_ref().unwrap()["shop"], 240);
        assert!(window.tasks.iter().all(|t| !t.v.is_empty() && t.last == "Done."));
        link.sync("old", None, vec![feature::phone::OVERVIEW_PATCH.into()], None, vec![], Older::default(), true);
        let got = written(&link, "old", at(1));
        // All of it, as much as fits a message: the newest kept.
        let [DesktopMessage::Overview(whole)] = got.as_slice() else { panic!("{got:?}") };
        assert!(whole.older.is_none() && whole.tasks.len() < 300 && whole.tasks.iter().any(|t| t.id.0 == 300));

        // Task 300 deleted, 299 changed: 300 is gone from the computer, 240 only older now.
        let mut next = tasks.clone();
        next.pop();
        next[298].title = "renamed".into();
        link.publish(Overview { tasks: next.clone(), ..Overview::default() }, &[]);
        let got = written(&link, "new", at(2));
        let [DesktopMessage::OverviewPatch(patch)] = got.as_slice() else { panic!("{got:?}") };
        assert_eq!(patch.removed, [duolo_core::TaskId(300)]);
        assert_eq!(patch.deleted, [duolo_core::TaskId(300)]);
        let changed: Vec<u64> = patch.tasks.iter().map(|t| t["id"].as_u64().unwrap()).collect();
        assert_eq!(changed, [240, 299]);

        // This computer forgot what it sent (it restarted): the phone says what it has, and gets what differs.
        let rows: Vec<RowVersion> = window.tasks.iter().map(|t| RowVersion { id: t.id, v: t.v.clone() }).collect();
        link.shared().sent.clear();
        link.sync("new", Some(window.rev), reads, None, rows, Older::default(), true);
        let got = written(&link, "new", at(3));
        let [DesktopMessage::OverviewPatch(patch)] = got.as_slice() else { panic!("{got:?}") };
        assert!(patch.whole && patch.base == window.rev);
        assert_eq!(patch.tasks.len(), 2, "240 and 299 only");

        // Older ones in pages, after the window.
        let DesktopMessage::TaskPage { tasks: page, more: true, .. } = link.task_page("new", None, None, 10, None)
        else {
            panic!()
        };
        assert_eq!(page.iter().map(|t| t.id.0).collect::<Vec<_>>(), (230..=239).rev().collect::<Vec<_>>());
    }

    /// What a phone on windows is sent while agents work (docs/design/push-pacing.md): 300 tasks, 5 of them working and
    /// each saying something every 2.5 s, for 5 minutes, the snapshot loop publishing every 250 ms. Returns the overview
    /// frames and their bytes after the first window.
    fn busy_agents(watching: Option<Vec<duolo_core::TaskId>>) -> (usize, usize) {
        use duolo_core::wire::TaskOverview;
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            shared.saved.phones.push(PhoneRecord { id: "p".into(), ..PhoneRecord::default() });
            shared.channels.insert("p".into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
            shared.online.insert("p".into());
        }
        let task = |id: u64, state: &str, at: u64| -> TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": format!("Task {id}"), "status": "idle", "state": state,
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"},
                "updatedAt": at, "last": format!("Did step {at} of task {id}."), "seq": at
            }))
            .unwrap()
        };
        let start = Instant::now();
        let t0 = 1_800_000_000_000;
        let mut tasks: Vec<TaskOverview> = (1..=300).map(|id| task(id, "written", id)).collect();
        let reads = [feature::phone::OVERVIEW_PATCH, feature::phone::OVERVIEW_WINDOW, feature::phone::DEFLATE];
        link.publish_at(Overview { tasks: tasks.clone(), ..Overview::default() }, &[], t0);
        link.shared().heard.insert("p".into(), start);
        link.sync("p", None, reads.iter().map(|f| f.to_string()).collect(), watching, vec![], Older::default(), true);
        assert!(matches!(written(&link, "p", start).as_slice(), [DesktopMessage::Overview(_)]));
        let (mut frames, mut bytes) = (0, 0);
        for tick in 1..=1200u64 {
            let ms = tick * 250;
            // One of the five working says something every half second: each every 2.5 s.
            if tick % 2 == 0 {
                let id = 296 + (tick / 2) % 5;
                tasks[id as usize - 1] = task(id, "writing", t0 + ms);
            }
            link.shared().heard.insert("p".into(), Instant::now());
            link.publish_at(Overview { tasks: tasks.clone(), ..Overview::default() }, &[], t0 + ms);
            for (message, size) in written_sized(&link, "p", start + Duration::from_millis(ms)) {
                assert!(matches!(message, DesktopMessage::OverviewPatch(_)), "{message:?}");
                frames += 1;
                bytes += size;
            }
        }
        (frames, bytes)
    }

    /// Before docs/design/push-pacing.md: 300 frames (one a second), 334 KB. The working rows go together once every
    /// 30 s, after their states changed at once; the one a phone has open goes as it changes.
    #[test]
    fn busy_agents_push_little() {
        let (frames, bytes) = busy_agents(None);
        assert!(frames <= 16 && bytes <= 40_000, "{frames} frames, {bytes} bytes");
        let (frames, _) = busy_agents(Some(vec![duolo_core::TaskId(296)]));
        assert!(frames >= 100, "the open task's row each time it changes: {frames}");
    }

    /// Tasks outside the window go to the phone that read them in pages, not to one that didn't; what a patch has no room
    /// for follows in patches of that phone's own, the overview's rev and the other phone left as they are.
    #[test]
    fn older_rows_go_to_the_phone_that_keeps_them() {
        use duolo_core::wire::TaskOverview;
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            for (id, key) in [("paged", 1), ("not", 3)] {
                shared.saved.phones.push(PhoneRecord { id: id.into(), ..PhoneRecord::default() });
                shared
                    .channels
                    .insert(id.into(), Channel { push: [3; 32], to_phone: [key; 32], from_phone: [key + 1; 32] });
                shared.online.insert(id.into());
                shared.heard.insert(id.into(), Instant::now());
            }
        }
        let task = |id: u64, title: String| -> TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": title, "status": "idle", "state": "written",
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"},
                "updatedAt": id
            }))
            .unwrap()
        };
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let reads = [feature::phone::OVERVIEW_PATCH, feature::phone::OVERVIEW_WINDOW].map(String::from).to_vec();
        let mut tasks: Vec<TaskOverview> = (1..=300).map(|id| task(id, format!("Task {id}"))).collect();
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        // Every phone's, as the link writes them.
        let to = |at: Instant| {
            let mut by: HashMap<String, Vec<DesktopMessage>> =
                ["paged", "not"].into_iter().map(|p| (p.to_string(), Vec::new())).collect();
            for (phone, message, _) in written_all(&link, at) {
                by.get_mut(&phone).unwrap().push(message);
            }
            by
        };
        for phone in ["paged", "not"] {
            link.sync(phone, None, reads.clone(), None, vec![], Older::default(), true);
        }
        assert!(to(at(0)).values().all(|got| got.len() == 1));
        let DesktopMessage::TaskPage { tasks: page, .. } = link.task_page("paged", None, None, 100, None) else {
            panic!()
        };
        assert_eq!(page.iter().map(|t| t.id.0).min(), Some(141), "older ones, 240 down to 141");
        // The 100 it read renamed at once, past what one patch holds.
        for t in &mut tasks[140..240] {
            t.title = "t".repeat(1_000);
        }
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        let rev = link.shared().overview.as_ref().unwrap().rev;
        let mut renamed = HashSet::new();
        let mut last = 0;
        for s in 2..20 {
            let mut got = to(at(s));
            assert!(got["not"].is_empty(), "keeps none of them: {:?}", got["not"]);
            for message in got.remove("paged").unwrap() {
                let DesktopMessage::OverviewPatch(patch) = message else { panic!() };
                assert!(patch.rev > last && patch.base == last.max(patch.base));
                last = patch.rev;
                renamed.extend(patch.older_tasks.iter().map(|t| t.id.0));
            }
        }
        assert_eq!(renamed, (141..=240).collect());
        assert_eq!(link.shared().overview.as_ref().unwrap().rev, rev, "the overview's rev stays");
        // The same again isn't taken for a new one, for the revs the patches took.
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        assert_eq!(link.shared().overview.as_ref().unwrap().rev, rev);
        // Gone from the computer: told only to the one that keeps it.
        tasks.retain(|t| t.id.0 != 150);
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        let got = to(at(22));
        let [DesktopMessage::OverviewPatch(patch)] = got["paged"].as_slice() else { panic!("{got:?}") };
        assert_eq!(patch.deleted, [duolo_core::TaskId(150)]);
        let [DesktopMessage::OverviewPatch(patch)] = got["not"].as_slice() else { panic!("{got:?}") };
        assert!(patch.deleted.is_empty());

        // Away after the first of them: the rest once it is back, though it has the overview's rev.
        for t in &mut tasks[140..239] {
            t.title = "u".repeat(1_000);
        }
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        let rev = link.shared().overview.as_ref().unwrap().rev;
        let got = to(at(24));
        let [DesktopMessage::OverviewPatch(first)] = got["paged"].as_slice() else { panic!("{got:?}") };
        assert_eq!(first.rev, rev);
        let mut renamed: HashSet<u64> = first.older_tasks.iter().map(|t| t.id.0).collect();
        link.inner.outbox.forget_pushes("paged");
        link.sync("paged", Some(rev), reads.clone(), None, vec![], Older::default(), true);
        for s in 25..45 {
            for message in to(at(s)).remove("paged").unwrap() {
                let DesktopMessage::OverviewPatch(patch) = message else { panic!() };
                renamed.extend(patch.older_tasks.iter().map(|t| t.id.0));
            }
        }
        assert_eq!(renamed, (141..=240).filter(|id| *id != 150).collect());

        // One made for it alone went missing: it has the overview's rev, and older rows than this computer takes it
        // to have. It gets its window again under a rev past that one's, and reads the pages again.
        for t in &mut tasks[140..190] {
            t.title = "v".repeat(1_000);
        }
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        let rev = link.shared().overview.as_ref().unwrap().rev;
        assert_eq!(to(at(46))["paged"].len(), 1);
        let got = to(at(47));
        let [DesktopMessage::OverviewPatch(lost)] = got["paged"].as_slice() else { panic!("{got:?}") };
        assert!(lost.rev > rev && !lost.older_tasks.is_empty());
        assert!(!link.shared().behind.contains("paged"), "the last of them");
        let window = link.shared().window.clone().unwrap();
        let rows =
            window.view.tasks.iter().map(|t| duolo_core::wire::RowVersion { id: t.id, v: t.v.clone() }).collect();
        link.sync("paged", Some(rev), reads.clone(), None, rows, Older::default(), true);
        let got = to(at(48));
        let [DesktopMessage::OverviewPatch(again)] = got["paged"].as_slice() else { panic!("{got:?}") };
        assert!(again.whole && again.base == rev && again.rev > lost.rev, "{again:?}");
        assert!(!link.shared().kept.contains_key("paged"));
        assert!(to(at(50))["paged"].is_empty());
    }

    /// A phone that says in each `sync` what it keeps outside the window is patched by that: after a patch of its own
    /// went missing (though it syncs twice), after a page's answer went missing, and after this computer forgot what it
    /// sent, it gets the rows that differ and keeps the rest (docs/design/push-pacing.md, P5).
    #[test]
    fn phones_that_say_what_they_keep_get_what_differs() {
        use duolo_core::wire::{RowVersion, TaskOverview};
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            shared.saved.phones.push(PhoneRecord { id: "p".into(), ..PhoneRecord::default() });
            shared.channels.insert("p".into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
            shared.online.insert("p".into());
            shared.heard.insert("p".into(), Instant::now());
        }
        let task = |id: u64, title: String| -> TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": title, "status": "idle", "state": "written",
                "writer": {"kind": "agent", "name": "Agent"}, "reviewer": {"kind": "agent", "name": "Agent"},
                "updatedAt": id
            }))
            .unwrap()
        };
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let reads = [feature::phone::OVERVIEW_PATCH, feature::phone::OVERVIEW_WINDOW, feature::phone::OLDER_VERSIONS]
            .map(String::from)
            .to_vec();
        let mut tasks: Vec<TaskOverview> = (1..=300).map(|id| task(id, format!("Task {id}"))).collect();
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        // The phone: the rev it has, its window's rows and the rows it keeps outside it, as it applies what it gets.
        #[derive(Default)]
        struct Phone {
            rev: u64,
            window: Vec<RowVersion>,
            older: HashMap<duolo_core::TaskId, String>,
        }
        impl Phone {
            fn take(&mut self, message: DesktopMessage) {
                match message {
                    DesktopMessage::Overview(o) => {
                        self.rev = o.rev;
                        self.window = o.tasks.iter().map(|t| RowVersion { id: t.id, v: t.v.clone() }).collect();
                        self.older.clear();
                    }
                    DesktopMessage::OverviewPatch(p) => {
                        assert!(!p.whole || p.keep_older, "it keeps its pages");
                        assert_eq!(p.base, self.rev, "from what it has");
                        self.rev = p.rev;
                        for t in &p.older_tasks {
                            if let Some(v) = self.older.get_mut(&t.id) {
                                *v = t.v.clone();
                            }
                        }
                        for id in &p.deleted {
                            self.older.remove(id);
                        }
                    }
                    other => panic!("{other:?}"),
                }
            }
            fn said(&self) -> Older {
                Older {
                    rows: Some(self.older.iter().map(|(id, v)| RowVersion { id: *id, v: v.clone() }).collect()),
                    states: Vec::new(),
                }
            }
            fn current(&self, tasks: &[TaskOverview]) -> usize {
                let by_id: HashMap<_, _> = tasks.iter().map(|t| (t.id, window::row_version(t))).collect();
                self.older.iter().filter(|(id, v)| by_id.get(id) == Some(v)).count()
            }
        }
        let mut phone = Phone::default();
        let sync = |phone: &Phone| {
            link.sync("p", Some(phone.rev), reads.clone(), None, phone.window.clone(), phone.said(), true);
        };
        let get = |phone: &mut Phone, at: Instant| {
            for (_, message, _) in written_all(&link, at) {
                phone.take(message);
            }
        };
        link.sync("p", None, reads.clone(), None, vec![], Older::default(), true);
        get(&mut phone, at(0));
        let DesktopMessage::TaskPage { tasks: page, .. } = link.task_page("p", None, None, 100, None) else { panic!() };
        phone.older.extend(page.iter().map(|t| (t.id, t.v.clone())));
        assert_eq!(phone.current(&tasks), 100);

        // Renamed past what one patch holds; the first it gets, the next one of its own goes missing.
        for t in &mut tasks[140..240] {
            t.title = "t".repeat(1_000);
        }
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        get(&mut phone, at(2));
        assert_eq!(written_all(&link, at(3)).len(), 1, "one of its own, lost");
        // Back, it syncs twice (it opened a task): the rest, without reading its pages again.
        sync(&phone);
        sync(&phone);
        for s in 4..20 {
            get(&mut phone, at(s));
        }
        assert_eq!(phone.current(&tasks), 100, "all of them as they are");

        // A page's answer went missing after the rename it would have brought: the next sync has it patched.
        tasks[239].title = "Important rename".into();
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        let DesktopMessage::TaskPage { tasks: lost, .. } = link.task_page("p", Some("shop".into()), None, 100, None)
        else {
            panic!()
        };
        assert_eq!(lost[0].title, "Important rename");
        for s in 20..24 {
            get(&mut phone, at(s));
        }
        assert_eq!(phone.current(&tasks), 99, "taken to have it");
        // The heartbeat's sync doesn't say: nothing changes.
        link.sync("p", Some(phone.rev), reads.clone(), None, phone.window.clone(), Older::default(), true);
        for s in 24..26 {
            get(&mut phone, at(s));
        }
        assert_eq!(phone.current(&tasks), 99, "a heartbeat");
        sync(&phone);
        for s in 26..28 {
            get(&mut phone, at(s));
        }
        assert_eq!(phone.current(&tasks), 100);

        // This computer forgot what it sent (the phone says a rev it doesn't know): the rows that differ, not whole.
        link.shared().sent.remove("p");
        tasks[150].title = "Renamed while it was away".into();
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        sync(&phone);
        let got = written_all(&link, at(30));
        let [(_, DesktopMessage::OverviewPatch(patch), _)] = got.as_slice() else { panic!("{got:?}") };
        assert_eq!(patch.older_tasks.iter().map(|t| t.id.0).collect::<Vec<_>>(), [151]);
        for (_, message, _) in got {
            phone.take(message);
        }
        assert_eq!(phone.current(&tasks), 100);

        // A page's answer on its way when it syncs (it opened a task): what it brings is patched once it has it.
        let last = page.last().unwrap();
        let cursor = duolo_core::wire::TaskCursor { at: last.updated_at, id: last.id };
        let DesktopMessage::TaskPage { tasks: next, .. } = link.task_page("p", None, Some(cursor), 20, None) else {
            panic!()
        };
        assert_eq!(next.len(), 20);
        sync(&phone);
        get(&mut phone, at(32));
        phone.older.extend(next.iter().map(|t| (t.id, t.v.clone())));
        tasks[next[0].id.0 as usize - 1].title = "Renamed after its page".into();
        link.publish(Overview { tasks: tasks.clone(), ..Overview::default() }, &[]);
        get(&mut phone, at(34));
        assert_eq!(phone.current(&tasks), 120);
    }

    /// A phone that says when it has an overview gets the next once it has the last (an older one it says it has
    /// doesn't count), or once it asks for the current state.
    #[test]
    fn the_next_overview_waits_for_the_phone_to_have_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            shared.saved.phones.push(PhoneRecord { id: "p".into(), ..PhoneRecord::default() });
            shared.channels.insert("p".into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
            shared.online.insert("p".into());
            shared.heard.insert("p".into(), Instant::now());
        }
        let features: Vec<String> = feature::ALL.iter().map(|f| f.to_string()).collect();
        let titled = |title: &str| Overview { writer: title.into(), features: features.clone(), ..Overview::default() };
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let reads = [feature::phone::OVERVIEW_PATCH, feature::phone::OVERVIEW_ACK].map(String::from).to_vec();
        link.publish(titled("a"), &[]);
        link.sync("p", None, reads.clone(), None, vec![], Older::default(), true);
        let got = written(&link, "p", at(0));
        let [DesktopMessage::Overview(first)] = got.as_slice() else { panic!("{got:?}") };
        link.publish(titled("b"), &[]);
        assert!(written(&link, "p", at(2)).is_empty(), "waits for the first to come");
        link.overview_acked("p", first.rev - 1);
        assert!(written(&link, "p", at(2)).is_empty(), "an older one");
        link.overview_acked("p", first.rev);
        let got = written(&link, "p", at(2));
        let [DesktopMessage::OverviewPatch(second)] = got.as_slice() else { panic!("{got:?}") };
        link.publish(titled("c"), &[]);
        assert!(written(&link, "p", at(4)).is_empty());
        link.sync("p", Some(second.rev), reads, None, vec![], Older::default(), true);
        let got = written(&link, "p", at(4));
        let [DesktopMessage::OverviewPatch(third)] = got.as_slice() else {
            panic!("it asked for the current state: {got:?}")
        };
        link.overview_acked("p", third.rev);
        // An overview that doesn't say this computer waits: the phone won't say it has it, and the next goes anyway.
        link.publish(Overview { writer: "d".into(), ..Overview::default() }, &[]);
        assert_eq!(written(&link, "p", at(6)).len(), 1);
        link.publish(Overview { writer: "e".into(), ..Overview::default() }, &[]);
        assert_eq!(written(&link, "p", at(8)).len(), 1, "not held for an answer that won't come");
    }

    /// A heartbeat's sync says only the rev: nothing when it is the one last sent; told to sync again in full when it
    /// isn't, unless one is on its way still. Synced again, it gets what it missed from what it has.
    #[test]
    fn heartbeats_say_only_the_rev() {
        use duolo_core::wire::{RowVersion, TaskOverview};
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            for phone in ["p", "q"] {
                shared.saved.phones.push(PhoneRecord { id: phone.into(), ..PhoneRecord::default() });
                shared.channels.insert(phone.into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
                shared.online.insert(phone.into());
                shared.heard.insert(phone.into(), Instant::now());
            }
        }
        let task = |id: u64, title: &str| -> TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": title, "status": "idle", "state": "written",
                "writer": {"kind": "agent", "name": "Agent"}, "reviewer": {"kind": "agent", "name": "Agent"},
                "updatedAt": id
            }))
            .unwrap()
        };
        let features: Vec<String> = feature::ALL.iter().map(|f| f.to_string()).collect();
        let mut tasks: Vec<TaskOverview> = (1..=100).map(|id| task(id, "Task")).collect();
        let publish = |tasks: &[TaskOverview]| {
            link.publish(Overview { tasks: tasks.to_vec(), features: features.clone(), ..Overview::default() }, &[]);
        };
        publish(&tasks);
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let reads = [
            feature::phone::OVERVIEW_PATCH,
            feature::phone::OVERVIEW_WINDOW,
            feature::phone::OLDER_VERSIONS,
            feature::phone::SYNC_AGAIN,
        ]
        .map(String::from)
        .to_vec();
        let older = || Older { rows: Some(Vec::new()), states: Vec::new() };
        link.sync("p", None, reads.clone(), None, vec![], older(), true);
        let got = written(&link, "p", at(0));
        let [DesktopMessage::Overview(first)] = got.as_slice() else { panic!("{got:?}") };
        let rows: Vec<RowVersion> = first.tasks.iter().map(|t| RowVersion { id: t.id, v: t.v.clone() }).collect();
        let beat = |phone: &str, rev: u64, reads: &[String]| {
            link.sync(phone, Some(rev), reads.to_vec(), None, vec![], Older::default(), true);
        };
        beat("p", first.rev, &reads);
        assert!(written(&link, "p", at(2)).is_empty(), "it has the one last sent");
        // The next is lost on its way.
        tasks[99] = task(100, "Renamed");
        publish(&tasks);
        let got = written(&link, "p", at(4));
        let [DesktopMessage::OverviewPatch(lost)] = got.as_slice() else { panic!("{got:?}") };
        beat("p", first.rev, &reads);
        assert_eq!(written(&link, "p", at(6)), vec![DesktopMessage::SyncAgain]);
        link.sync("p", Some(first.rev), reads.clone(), None, rows.clone(), older(), true);
        let got = written(&link, "p", at(8));
        let [DesktopMessage::OverviewPatch(again)] = got.as_slice() else { panic!("{got:?}") };
        assert!(again.base == first.rev && again.keep_older && again.tasks.len() == 1, "{again:?}");
        assert!(again.rev >= lost.rev);
        beat("p", again.rev, &reads);
        assert!(written(&link, "p", at(10)).is_empty());

        // One that says when it has an overview, and hasn't yet: it may be on its way.
        let reads: Vec<String> = reads.into_iter().chain([feature::phone::OVERVIEW_ACK.to_string()]).collect();
        link.sync("q", None, reads.clone(), None, vec![], older(), true);
        let got = written(&link, "q", at(12));
        let [DesktopMessage::Overview(first)] = got.as_slice() else { panic!("{got:?}") };
        link.overview_acked("q", first.rev);
        tasks[98] = task(99, "Renamed");
        publish(&tasks);
        assert_eq!(written(&link, "q", at(14)).len(), 1);
        beat("q", first.rev, &reads);
        assert!(written(&link, "q", at(16)).is_empty(), "on its way still");
        // One without the feature sends its rows: as before.
        let old: Vec<String> = reads[..3].to_vec();
        link.sync("q", Some(first.rev), old, None, vec![], Older::default(), true);
        let got = written(&link, "q", at(30));
        assert!(matches!(got.as_slice(), [DesktopMessage::Overview(_)]), "{got:?}");
    }

    /// An app updated to read windows says so with the rev of the whole overview it has: it gets a window, whole, under
    /// a newer rev (one with the rev it has would be taken for what it has).
    #[test]
    fn an_updated_app_gets_the_overview_made_its_way() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            shared.saved.phones.push(PhoneRecord { id: "phone".into(), ..PhoneRecord::default() });
            shared.channels.insert("phone".into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
            shared.online.insert("phone".into());
            shared.heard.insert("phone".into(), Instant::now());
        }
        let task = |id: u64| -> duolo_core::wire::TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": "t", "status": "idle", "state": "written",
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"}, "updatedAt": id
            }))
            .unwrap()
        };
        let start = Instant::now();
        let at = |n: u32| start + Duration::from_millis(1500) * n;
        link.publish(Overview { tasks: (1..=100).map(task).collect(), ..Overview::default() }, &[]);
        let old = vec![feature::phone::OVERVIEW_PATCH.to_string()];
        link.sync("phone", None, old, None, vec![], Older::default(), true);
        let got = written(&link, "phone", at(0));
        let [DesktopMessage::Overview(whole)] = got.as_slice() else { panic!("{got:?}") };
        assert!(whole.older.is_none() && whole.tasks.len() == 100);

        let new = vec![
            feature::phone::OVERVIEW_PATCH.to_string(),
            feature::phone::OVERVIEW_WINDOW.to_string(),
            feature::phone::DEFLATE.to_string(),
        ];
        link.sync("phone", Some(whole.rev), new, None, vec![], Older::default(), true);
        let got = written(&link, "phone", at(1));
        let [DesktopMessage::Overview(window)] = got.as_slice() else { panic!("{got:?}") };
        assert!(window.rev > whole.rev && window.older.is_some() && window.tasks.len() == window::WINDOW_ROWS);
    }

    #[test]
    fn phones_get_only_what_changed_and_only_the_tasks_they_watch() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            for (id, key) in [("new", 1), ("old", 3)] {
                shared.saved.phones.push(PhoneRecord { id: id.into(), ..PhoneRecord::default() });
                shared
                    .channels
                    .insert(id.into(), Channel { push: [3; 32], to_phone: [key; 32], from_phone: [key + 1; 32] });
                shared.online.insert(id.into());
                shared.heard.insert(id.into(), Instant::now());
            }
        }
        let task = |id: u64, title: &str| -> duolo_core::wire::TaskOverview {
            serde_json::from_value(serde_json::json!({
                "id": id, "project": "shop", "title": title, "status": "idle", "state": "written",
                "writer": {"kind": "claude", "name": "Claude"}, "reviewer": {"kind": "codex", "name": "Codex"}, "updatedAt": 1
            }))
            .unwrap()
        };
        // Each look a while after the one before: past the one overview a second, within the 5 s events wait.
        let start = Instant::now();
        let at = |n: u32| start + Duration::from_millis(1500) * n;
        let first = Overview { tasks: vec![task(1, "a"), task(2, "b")], ..Overview::default() };
        link.publish(first.clone(), &[]);
        link.sync(
            "new",
            None,
            vec![feature::phone::OVERVIEW_PATCH.into()],
            Some(vec![duolo_core::TaskId(2)]),
            vec![],
            Older::default(),
            true,
        );
        let got = written(&link, "new", at(0));
        assert!(matches!(got.as_slice(), [DesktopMessage::Overview(o)] if o.tasks.len() == 2), "all of it first");

        let event = |task: u64| TaskEvent {
            task: duolo_core::TaskId(task),
            seq: 1,
            at: 1,
            kind: duolo_core::EventKind::TaskClosed,
        };
        let second = Overview { tasks: vec![task(1, "a"), task(2, "B")], ..first };
        link.publish(second.clone(), &[event(1), event(2)]);
        let got = written(&link, "new", at(1));
        let [DesktopMessage::Events { task: watched, .. }, DesktopMessage::OverviewPatch(patch)] = got.as_slice()
        else {
            panic!("the watched task's events and a patch: {got:?}")
        };
        assert_eq!(*watched, duolo_core::TaskId(2));
        assert_eq!(patch.tasks.len(), 1, "only the task that changed");
        assert!(patch.set.is_empty());

        // A phone that reads no patches and watches nothing it said: all of it, every task's events.
        link.sync("old", None, vec![], None, vec![], Older::default(), true);
        link.publish(Overview { tasks: vec![task(1, "A"), task(2, "B")], ..second }, &[event(1)]);
        let got = written(&link, "old", at(2));
        // (Its overview has waited seconds by then, so it may go first: OVERVIEW_MAX_WAIT.)
        assert!(
            got.len() == 2
                && got.iter().any(|m| matches!(m, DesktopMessage::Events { .. }))
                && got.iter().any(|m| matches!(m, DesktopMessage::Overview(_))),
            "{got:?}"
        );
        // The new phone missed one: its sync with what it has gets all of it again.
        link.sync(
            "new",
            Some(1),
            vec![feature::phone::OVERVIEW_PATCH.into()],
            Some(vec![]),
            vec![],
            Older::default(),
            true,
        );
        assert!(matches!(written(&link, "new", at(3)).as_slice(), [DesktopMessage::Overview(_)]));
    }

    #[test]
    fn a_fetch_read_before_a_push_says_as_much_as_the_push() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        {
            let mut shared = link.shared();
            shared.connected = true;
            shared.saved.device = "desktop".into();
            shared.saved.phones.push(PhoneRecord { id: "phone".into(), ..PhoneRecord::default() });
            shared.channels.insert("phone".into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
            shared.online.insert("phone".into());
            shared.heard.insert("phone".into(), Instant::now());
        }
        let task = duolo_core::TaskId(3);
        let event = |seq: u64| TaskEvent { task, seq, at: 1, kind: duolo_core::EventKind::TaskClosed };
        let page = |events: Vec<TaskEvent>, latest: u64| DesktopMessage::Events { task, events, latest, request: None };
        // The fetched page's `latest` (the one starting at the first event).
        let latest = |got: Vec<DesktopMessage>| {
            got.iter()
                .find_map(|m| match m {
                    DesktopMessage::Events { latest, events, .. } if events.first().is_some_and(|e| e.seq == 1) => {
                        Some(*latest)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let now = Instant::now();
        // Read with events up to 2; the third is pushed meanwhile.
        let before = link.pushes(task);
        link.publish(Overview::default(), &[event(3)]);
        link.send_fetched("phone", page(vec![event(1), event(2)], 2), before);
        assert_eq!(latest(written(&link, "phone", now)), 3, "not taken for a log that started over");
        // Nothing pushed while read: as read (a log that started over shows).
        let before = link.pushes(task);
        link.send_fetched("phone", page(vec![event(1)], 1), before);
        assert_eq!(latest(written(&link, "phone", now)), 1);
        // A page asked for waits longer than a push may to go out: the phone has nothing else of the task to show.
        link.publish(Overview::default(), &[event(4)]);
        link.send_fetched("phone", page(vec![event(1)], 1), link.pushes(task));
        let got = written(&link, "phone", now + Duration::from_secs(10));
        assert!(got.iter().any(|m| matches!(m, DesktopMessage::Events { events, .. } if events[0].seq == 1)));
        assert!(
            !got.iter().any(|m| matches!(m, DesktopMessage::Events { events, .. } if events[0].seq == 4)),
            "a push that late goes no more"
        );
    }

    #[test]
    fn journal_failure_does_not_authorize_execution_or_leave_a_busy_entry() {
        let dir = tempfile::tempdir().unwrap();
        let link = offline_link(dir.path());
        let file = link.inner.options.paths.link_file();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let command =
            duolo_core::Command::SendMessage { task: duolo_core::TaskId(1), text: "Once".into(), images: Vec::new() };
        assert_eq!(link.begin("cmd", now_ms(), &command), desk::Verdict::StorageFailure);
        assert!(!link.shared().busy.contains("cmd"));
        std::fs::remove_dir(file).unwrap();
        assert_eq!(link.begin("cmd", now_ms(), &command), desk::Verdict::Run);
    }

    #[test]
    fn a_pause_drops_queued_pushes_even_after_resuming() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let mut link = offline_link(dir.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        Arc::get_mut(&mut link.inner).unwrap().options.server = format!("http://{}", listener.local_addr().unwrap());
        {
            let mut shared = link.shared();
            shared.token = Some("test-token".into());
            shared.saved.device = "desktop".into();
            shared.saved.phones.push(PhoneRecord { id: "phone".into(), ..PhoneRecord::default() });
            shared.channels.insert("phone".into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
        }
        let notice = Notice {
            task: duolo_core::TaskId(1),
            project: "test".into(),
            title: "Test task".into(),
            state: duolo_core::wire::TaskState::NeedsYou,
            text: "Ready".into(),
            ..Notice::default()
        };
        let generation = link.inner.remote_generation.load(Ordering::SeqCst);
        link.set_paused(true);
        link.notify(vec![notice.clone()]);
        link.push(vec![notice.clone()], generation).unwrap();
        link.set_paused(false);
        link.push(vec![notice.clone()], generation).unwrap();

        // Only a fresh notice may reach the HTTP endpoint.
        listener.set_nonblocking(true).unwrap();
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        let generation = link.inner.remote_generation.load(Ordering::SeqCst);
        let sender = std::thread::spawn(move || link.push(vec![notice], generation));
        let start = std::time::Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock && start.elapsed() < Duration::from_secs(3) =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(err) => panic!("expected a push after resuming: {err}"),
            }
        };
        // On macOS an accepted connection takes the listener's non-blocking mode: read before the request is there (a
        // busy machine), it would fail instead of waiting.
        socket.set_nonblocking(false).unwrap();
        let mut request = String::new();
        BufReader::new(&socket).read_line(&mut request).unwrap();
        assert!(request.starts_with("POST /v1/push "));
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nConnection: close\r\n\r\n{\"sent\":true}").unwrap();
        sender.join().unwrap().unwrap();
    }

    /// A push the server answers 404 (the phone signed out while this computer was connected): the server is asked
    /// which phones it still has, and the others are forgotten.
    #[test]
    fn a_phone_gone_from_the_server_is_forgotten() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let dir = tempfile::tempdir().unwrap();
        let mut link = offline_link(dir.path());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        Arc::get_mut(&mut link.inner).unwrap().options.server = format!("http://{}", listener.local_addr().unwrap());
        {
            let mut shared = link.shared();
            shared.token = Some("test-token".into());
            shared.saved.device = "desktop".into();
            for id in ["gone", "kept"] {
                shared.saved.phones.push(PhoneRecord { id: id.into(), ..PhoneRecord::default() });
                shared.channels.insert(id.into(), Channel { push: [3; 32], to_phone: [1; 32], from_phone: [2; 32] });
            }
        }
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..3 {
                let (socket, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let (status, reply) = if request.starts_with("GET /v1/devices ") {
                    (
                        "200 OK",
                        r#"{"me":"desktop","devices":[{"id":"desktop","name":"Mac","platform":"mac","publicKey":"","online":true},{"id":"kept","name":"iPhone","platform":"ios","publicKey":"","online":false}]}"#,
                    )
                } else if serde_json::from_str::<serde_json::Value>(&body).unwrap()["to"] == "gone" {
                    ("404 Not Found", r#"{"error":"notFound"}"#)
                } else {
                    ("200 OK", r#"{"sent":true}"#)
                };
                write!(
                    &socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .unwrap();
                asked.push(request.split(' ').take(2).collect::<Vec<_>>().join(" "));
            }
            asked
        });
        let notice = Notice {
            task: duolo_core::TaskId(1),
            project: "test".into(),
            title: "Test task".into(),
            state: duolo_core::wire::TaskState::NeedsYou,
            text: "Ready".into(),
            ..Notice::default()
        };
        let generation = link.inner.remote_generation.load(Ordering::SeqCst);
        link.push(vec![notice], generation).unwrap();
        assert_eq!(server.join().unwrap(), ["POST /v1/push", "POST /v1/push", "GET /v1/devices"]);
        assert_eq!(link.phones().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["kept"]);
        assert!(!link.shared().channels.contains_key("gone"));
    }

    /// 执行中重发的不再执行；执行中的记录存进 `link.json`，电脑重启后重发的建任务去找回，别的回"不确定"。
    #[test]
    fn running_commands_survive_a_restart() {
        use desk::Verdict;
        use duolo_core::{Command, CommandResult, TaskId};
        let dir = tempfile::tempdir().unwrap();
        let now = now_ms();
        let create = Command::CreateTask {
            account: None,
            project: "p".into(),
            prompt: "x".into(),
            repo: None,
            base: None,
            branch: None,
            writer: None,
            reviewer: None,
            images: Vec::new(),
            repos: Vec::new(),
            model: None,
            bases: Default::default(),
        };
        let send = Command::SendMessage { task: TaskId(1), text: "go".into(), images: Vec::new() };
        let ok = CommandResult { ok: true, task: Some(TaskId(1)), error: None, ..Default::default() };

        let link = offline_link(dir.path());
        assert_eq!(link.begin("create", now, &create), Verdict::Run);
        assert_eq!(link.begin("create", now, &create), Verdict::Busy, "执行中重发");
        assert_eq!(link.begin("send", now, &send), Verdict::Run);
        assert_eq!(link.begin("done", now, &send), Verdict::Run);
        link.finish("done", now, &ok);
        assert_eq!(link.begin("done", now, &send), Verdict::Done(ok.clone()));
        drop(link);

        // 电脑在 create、send 执行到一半时退出了。
        let link = offline_link(dir.path());
        assert_eq!(link.begin("create", now, &create), Verdict::Recover);
        assert_eq!(link.begin("create", now, &create), Verdict::Busy, "找回期间重发");
        let Verdict::Refuse(unsure) = link.begin("send", now, &send) else { panic!() };
        assert_eq!(unsure.error.as_deref(), Some("commandUnconfirmed"));
        assert_eq!(link.begin("send", now, &send), Verdict::Done(unsure), "以后再来回一样的");
        assert_eq!(link.begin("done", now, &send), Verdict::Done(ok));
        link.finish(
            "create",
            now,
            &CommandResult { ok: true, task: Some(TaskId(9)), error: None, ..Default::default() },
        );
        drop(link);
        let saved = Saved::load(&dir.path().join("link.json"));
        assert!(saved.running.is_empty(), "都有了结果");
        assert_eq!(saved.result_of("create").and_then(|r| r.task), Some(TaskId(9)));
    }

    #[test]
    fn builds_the_pairing_link_like_the_contract() {
        let c: serde_json::Value =
            serde_json::from_str(include_str!("../../../mobile/contract/behavior.json")).unwrap();
        let sample = &c["pairing"]["valid"][0];
        let text = |key: &str| sample[key].as_str().unwrap().to_string();
        let public = crypto::key32(&text("key")).unwrap();
        let secret = crypto::from_base64(&text("secret")).unwrap();
        assert_eq!(pairing_link(&text("server"), &text("code"), &public, &secret), text("link"));
    }

    #[test]
    fn renders_a_qr_code() {
        let svg = qr_svg("duolo://pair?v=1").unwrap();
        assert!(svg.starts_with("<?xml") && svg.contains("<svg"));
    }
}
