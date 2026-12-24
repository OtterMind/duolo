//! 聊天模式：Agent 不在终端里运行，Duolo 通过它的结构化协议对话，界面自己画。
//!
//! 支持的协议见 [`Protocol`]：都是一行一条 JSON，走标准输入输出，对外都是同一个 [`Chat`]。
//! 每种协议只管把收到的消息换成对话的变化（见 `conversation`），握手、开会话、发一句话。
//!
//! 线程：写线程（往标准输入写，Agent 不读也不会卡住调用方）、读线程（回复交给等着的人，别的交给协议）、
//! 读错误输出的线程（留最后几行，启动失败时给用户看），以及按顺序走流程的线程（握手、开会话、一句句发）。
//! 调用方只取结果，不等 Agent。

mod acp;
mod claude;
mod codex;
mod conversation;
mod pi;
mod rpc;
pub mod testing;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine as _;
use duolo_core::models::ModelInfo;
use duolo_core::process;
use duolo_core::proctree::ProcessTree;
use duolo_core::{FormAnswer, Image, Permission, Question};
use serde_json::Value;

use conversation::Conversation;
use rpc::{lock, Failure, Framing, Incoming, Rpc};

/// 握手、开会话最长等多久（第一次启动可能要装插件、连模型服务）。
const SETUP_TIMEOUT: Duration = Duration::from_secs(120);
/// 结束时先关掉标准输入，等它自己退出多久。
const GRACE: Duration = Duration::from_secs(1);
/// How long after stdout EOF to wait for the process to exit on its own before treating it as failed.
const CLOSED_GRACE: Duration = Duration::from_millis(200);
/// 强制结束后最多等进程消失多久。
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
/// 错误输出留最后几行。
const STDERR_LINES: usize = 20;
/// 设了这个环境变量（一个文件路径）时，把和 Agent 的收发都记到这个文件里，用来录测试数据。
pub const RECORD_ENV: &str = "DUOLO_CHAT_RECORD";

/// 和 Agent 说话用的协议。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Protocol {
    /// ACP（Agent Client Protocol，<https://agentclientprotocol.com>）。
    #[default]
    Acp,
    /// Claude Code 的 stream-json（`-p --input-format stream-json --output-format stream-json`）。
    Claude,
    /// Codex 的 app-server。
    Codex,
    /// Pi native RPC over JSON lines.
    Pi,
}

impl Protocol {
    /// 插件声明里的名字。
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "acp" => Some(Self::Acp),
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "pi" => Some(Self::Pi),
            _ => None,
        }
    }

    /// 能设的权限：Claude 和 Codex 都能设；ACP 各家的模式叫法不一样，只能"都不问"（直接回答允许）。
    pub fn permissions(self) -> &'static [Permission] {
        match self {
            Self::Claude | Self::Codex => &Permission::ALL,
            Self::Acp => &[Permission::Own, Permission::Full],
            Self::Pi => &[Permission::Own],
        }
    }

    /// The protocol can change model and reasoning effort without replacing the session.
    pub fn can_set_model(self) -> bool {
        self == Self::Codex
    }

    fn driver(self) -> Arc<dyn Driver> {
        match self {
            Self::Acp => Arc::new(acp::Acp::default()),
            Self::Claude => Arc::<claude::Claude>::default(),
            Self::Codex => Arc::<codex::Codex>::default(),
            Self::Pi => Arc::<pi::Pi>::default(),
        }
    }

    fn framing(self) -> Framing {
        match self {
            Self::Claude => Framing::Control,
            Self::Pi => Framing::Pi,
            Self::Acp | Self::Codex => Framing::JsonRpc,
        }
    }
}

/// 怎么启动。
#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub protocol: Protocol,
    pub program: String,
    pub args: Vec<String>,
    /// 接回会话靠启动参数的协议（Claude）：接回 `session` 时加上的参数，`{session}` 换成会话编号。
    pub resume_session_args: Vec<String>,
    /// 同上，接回这个目录里最近的一次时加上的参数。
    pub resume_args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    /// The desktop's own stdio bridge and the plugin IDs offered to this writer via ACP.
    pub tool_bridge: Option<(PathBuf, Vec<String>)>,
    pub cwd: PathBuf,
    /// 接着这次会话；接不回来时新开。
    pub session: Option<String>,
    /// 不知道会话编号时，接回这个目录里最近的一次（之前在终端里开的会话）。
    pub resume_latest: bool,
    /// Only the earlier session (`session`, or the latest with `resume_latest`): when it cannot be picked up the
    /// chat stops with that reason instead of opening a new one and sending the first prompt again (the
    /// conversation stays where it is, for the terminal to resume).
    pub require_session: bool,
    /// ACP: the `_meta` sent when opening, loading or resuming the session (Duolo's instructions, for an agent
    /// that takes them there).
    pub session_meta: Option<serde_json::Value>,
    /// 新开会话时第一句话（需求或交接说明）。接回原来的会话时不发。
    pub prompt: Option<String>,
    /// Images that go with `prompt`.
    pub images: Vec<Attachment>,
    /// The sender's number for `prompt` ([`Outgoing::delivery`]), handed back with its [`Update::Sent`].
    pub prompt_delivery: Option<u64>,
    /// 不问你能做多少事，之后可以用 [`Chat::set_permission`] 换。
    pub permission: Permission,
    /// Raised on every line the program writes, for whoever shows what the chat says (see `duolo_core::wake`).
    pub changes: Option<Arc<duolo_core::wake::Signal>>,
    /// Signs in with this method of the agent's ([`Login::id`]) before the session opens (ACP's `authenticate`): the
    /// agent does it itself, often in the browser.
    pub authenticate: Option<String>,
    /// The model to work on, set through the protocol once it is open; None: the agent's own default. One the agent
    /// refuses or doesn't offer leaves it on its default, with [`Update::ModelRefused`].
    pub model: Option<String>,
    /// Reasoning effort requested for this model, where supported.
    pub effort: Option<String>,
    /// Optional ACP extension for session-free model discovery.
    pub acp_model_list: Option<String>,
    /// The selected provider may accept models outside its advertised catalog.
    pub allow_unlisted_model: bool,
    /// How the text begins that ends a turn cut short by a lost connection, for an agent that reports such a turn as
    /// finished (`[chat].connection_errors` of its plugin). It is then told to go on.
    pub connection_errors: Vec<String>,
    /// How long to wait before each time in a row it is told to go on without getting any work done in between
    /// ([`CONTINUE_AFTER`]); after the last one the turn failed.
    pub continue_after: Vec<Duration>,
}

/// [`Spec::continue_after`] as the app uses it: a connection that dropped is often back at once; one still gone after
/// these is left to the user, as each time is a turn that uses up their quota.
pub const CONTINUE_AFTER: [Duration; 3] = [Duration::from_secs(2), Duration::from_secs(10), Duration::from_secs(30)];

/// The most times an agent is told to go on for one message, even when it got some work done each time: one that reads
/// a few files and then loses its connection at the same step would go on for good.
const GO_ON_AT_MOST: u32 = 10;

#[derive(Debug, Clone, Default)]
struct ModelSelection {
    model: Option<String>,
    effort: Option<String>,
}

/// Effort ids are protocol values. Keep the agent's order and ignore empty and duplicate entries.
fn efforts(list: &Value, id: impl Fn(&Value) -> Option<&str>) -> Vec<String> {
    let mut levels = Vec::new();
    for entry in list.as_array().into_iter().flatten() {
        if let Some(level) = id(entry).filter(|s| !s.trim().is_empty()) {
            if !levels.iter().any(|seen| seen == level) {
                levels.push(level.to_string());
            }
        }
    }
    levels
}

/// A way the agent offers to sign in, when it refused to work until the user does (ACP's `authMethods`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Run in a terminal, where the user signs in; None: the agent does it when asked ([`Spec::authenticate`]).
    pub terminal: Option<LoginCommand>,
}

/// The command a [`Login`] runs in a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// An image sent with a message: what it is, and its file (see `duolo_core::Paths::image`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub image: Image,
    pub path: PathBuf,
}

/// An opaque handle in the prompt and its in-memory snapshot. The value never goes on the wire.
#[derive(Clone, PartialEq, Eq)]
pub struct ContextReference {
    pub token: String,
    pub value: Arc<Value>,
}

impl std::fmt::Debug for ContextReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ContextReference(..)")
    }
}

/// A queued message retains its attachments until the receiving process is known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outgoing {
    pub references: Vec<ContextReference>,
    pub text: String,
    pub images: Vec<Attachment>,
    /// The sender's own number for this message, handed back with [`Update::Sent`] once it goes: what rides on it
    /// (review findings) is confirmed by number, not by words another message may share.
    pub delivery: Option<u64>,
}

impl Outgoing {
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.images.is_empty()
    }

    /// The text with the images' paths after it, for agents that only take words: they can open the files.
    pub fn text_with_paths(&self) -> String {
        let paths = self.images.iter().map(|a| a.path.display().to_string());
        std::iter::once(self.text.trim().to_string())
            .chain(paths)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Each image's type and its bytes in base64, for protocols that take images inline; an error (for the user)
    /// when one can't be read: the message doesn't go without it.
    fn inline_images(&self) -> Result<Vec<(&'static str, String)>, String> {
        self.images
            .iter()
            .map(|a| Image::mime_of(&a.path).zip(base64_file(&a.path)).ok_or_else(image_unavailable))
            .collect()
    }

    /// The first image whose file is gone.
    fn missing_image(&self) -> Option<&Attachment> {
        self.images.iter().find(|a| !a.path.is_file())
    }
}

fn image_unavailable() -> String {
    duolo_core::t("error.imageUnavailable")
}

impl From<&str> for Outgoing {
    fn from(text: &str) -> Self {
        Self { text: text.to_string(), ..Self::default() }
    }
}

impl From<&String> for Outgoing {
    fn from(text: &String) -> Self {
        Self::from(text.as_str())
    }
}

impl From<String> for Outgoing {
    fn from(text: String) -> Self {
        Self { text, ..Self::default() }
    }
}

impl PartialEq<&str> for Outgoing {
    fn eq(&self, other: &&str) -> bool {
        self.images.is_empty() && self.references.is_empty() && self.text == *other
    }
}

/// A message with one small PNG, for the protocols' tests.
#[cfg(test)]
pub(crate) fn with_png(text: &str) -> Outgoing {
    // One file per message: tests run at once, and a file being written reads as empty.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("duolo-chat-{}-{n}.png", std::process::id()));
    std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
    let image = Image {
        id: format!("test{n:012}"),
        mime: "image/png".into(),
        width: 1,
        height: 1,
        bytes: 8,
        sha256: String::new(),
        key: None,
    };
    Outgoing { text: text.into(), images: vec![Attachment { image, path }], ..Outgoing::default() }
}

fn base64_file(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|data| base64::engine::general_purpose::STANDARD.encode(data))
}

/// 对话里的一条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    User(String),
    Agent(String),
    Tool { tool: String, target: String },
}

/// 从上次取过之后发生的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// 这次用的会话编号：新开的，或者接回的。
    Session(String),
    /// A message of the user's that went to the agent just now, with its images.
    Sent {
        text: String,
        images: Vec<Image>,
        /// The sender's number for it ([`Outgoing::delivery`]).
        delivery: Option<u64>,
    },
    /// 接回会话时它重放的以前的对话（之前可能已经记过，由调用方去重）。
    History(Vec<Entry>),
    Entry(Entry),
    /// 这一轮因为出错停了：协议里的错误类型（例如额度用完了）。
    Failed(String),
    /// The user's turn failed, in the agent's own words (a missing API key, a refused request): what [`Chat::error`]
    /// says now, reported once, for clients that only see the task's events (phones).
    TurnFailed(String),
    /// The user's turn was cut short by a lost connection, with this error, and isn't gone on with. Apart from
    /// [`Update::TurnFailed`]: said also by a chat being dropped, as the error is nowhere else in the conversation.
    CutShort(String),
    /// The models it offers, as it listed them when the session opened.
    Models(Vec<ModelInfo>),
    /// It didn't take the model asked for ([`Spec::model`]): it works on its own default.
    ModelRefused(String),
}

/// 现在在做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// 在握手、开会话。
    Starting,
    Working,
    /// 在等用户回答（是否允许）。
    Asking,
    Idle,
    Exited {
        code: u32,
        success: bool,
    },
}

/// Agent 在等用户回答的问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// 这个 [`Chat`] 里递增，回答时带上，免得答到后来的问题上。
    pub id: u64,
    /// 用什么工具、对什么（命令、文件），和 `Entry::Tool` 一样。
    pub tool: String,
    pub target: String,
    /// 选项（Agent 给的名字）。
    pub options: Vec<String>,
    /// A form instead of options: answered with [`Chat::answer_form`].
    pub questions: Vec<Question>,
}

/// 正在写的话、在想、在用的工具。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub thinking: bool,
    pub tool: Option<(String, String)>,
}

/// 一个在聊天模式下运行的 Agent。丢掉就结束它（在后台）。
pub struct Chat {
    link: Arc<Link>,
    protocol: Protocol,
    driver: Arc<dyn Driver>,
    child: Option<Child>,
    tree: ProcessTree,
    exit: Option<(u32, bool)>,
    started: Instant,
}

impl std::fmt::Debug for Chat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chat").field("exit", &self.exit).finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Raised when what [`Chat::status`] and [`Chat::take_updates`] tell changes (see [`Spec::changes`]).
    changes: Option<Arc<duolo_core::wake::Signal>>,
}

#[derive(Debug, Default)]
struct Inner {
    conversation: Conversation,
    updates: Vec<Update>,
    /// 接回会话时重放的对话，重放完一起交出去。
    history: Option<Vec<Entry>>,
    queue: VecDeque<Outgoing>,
    asks: VecDeque<PendingAsk>,
    next_ask: u64,
    session: Option<String>,
    ready: bool,
    working: bool,
    /// The user stopped this turn: it isn't told to go on.
    cancelled: bool,
    /// This turn used a tool: it got some work done.
    worked: bool,
    /// The connection was lost, with this error, and the agent waits to be told to go on ([`Link::goes_on`]): it does
    /// nothing meanwhile. Whoever takes it says it, and the agent isn't told to go on any more.
    cut: Option<String>,
    /// 协议自己的这一轮的编号（打断时用）。
    turn: Option<String>,
    /// 这一轮结束了（协议用通知告诉结束时）：成功，或者 Agent 说的原因。
    turn_end: Option<Result<(), String>>,
    /// When stdout reached EOF (process exited or closed stdout).
    closed: Option<Instant>,
    /// 握手、开会话失败：Agent 说的原因。
    failed: Option<String>,
    /// 现在的权限：[`Permission::Full`] 时 Agent 问能不能做，直接回答允许。
    permission: Permission,
    /// Applied by the driver between turns. A later choice supersedes one still waiting.
    pending_model: Option<ModelSelection>,
    /// The session may use different defaults from the account's model catalog.
    model_defaults: ModelSelection,
    /// 最近一次出错（一轮对话失败）时 Agent 说的原因。
    error: Option<String>,
    /// It refused to work until the user signs in: the ways it offers.
    logins: Vec<Login>,
    /// It stopped because the earlier session could not be picked up (`Spec::require_session`).
    session_lost: bool,
    /// Signing in on this process ([`Chat::sign_in`]): messages wait until it is done.
    signing_in: bool,
    /// What [`Chat::list_models`] waits for: the models, or why there are none.
    listed: Option<Result<Vec<ModelInfo>, String>>,
    stderr: VecDeque<String>,
}

impl Inner {
    fn start_turn(&mut self) {
        self.working = true;
        self.cancelled = false;
        self.worked = false;
        self.cut = None;
        self.error = None;
        self.logins.clear();
        self.turn_end = None;
    }
}

#[derive(Debug)]
struct PendingAsk {
    /// A timed dialog expires on the agent even if no response was sent.
    expires: Option<Instant>,
    ask: Ask,
    /// 要回复的请求。
    request: Value,
    /// 每个选项回给 Agent 的内容。
    answers: Vec<Value>,
    /// 打断时回给 Agent 的内容。
    cancel: Value,
    /// 哪个选项是"允许（这一次）"：都不问时直接选它；没有这样的选项时为 None。
    allow: Option<usize>,
    /// For a form: what to reply to the agent for the answers (they fit the questions).
    form: Option<FormReply>,
}

/// Turns the answers to a form's questions into the agent's reply.
struct FormReply(Box<dyn ReplyFn>);

trait ReplyFn: Fn(&[FormAnswer]) -> Value + Send {}
impl<F: Fn(&[FormAnswer]) -> Value + Send> ReplyFn for F {}

impl std::fmt::Debug for FormReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FormReply")
    }
}

impl Chat {
    /// 启动。马上返回，握手、开会话在后台做。
    pub fn spawn(spec: Spec) -> Result<Self> {
        Self::spawn_with_context(spec, |_| {})
    }

    /// Bind references just before the protocol writes a prepared prompt. This runs on the
    /// driver thread and must not wait for the caller to poll updates or acquire the engine lock.
    pub fn spawn_with_context(
        spec: Spec,
        deliver: impl Fn(&[ContextReference]) + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::start(spec, Box::new(deliver), false)
    }

    /// The models the agent offers, from its handshake alone (no session opened: nothing left in its history), then
    /// it is stopped. An empty list when its protocol lists none that way.
    /// Waits for it, up to `timeout`: not with a lock held.
    pub fn list_models(spec: Spec, timeout: Duration) -> Result<Vec<ModelInfo>> {
        let mut chat = Self::start(spec, Box::new(|_| {}), true)?;
        let deadline = Instant::now() + timeout;
        let listed = {
            let mut inner = chat.link.inner();
            loop {
                if let Some(listed) = inner.listed.take() {
                    break listed;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                if inner.closed.is_some() || left.is_zero() {
                    break Err(inner.failed.clone().unwrap_or_else(|| "no models listed".into()));
                }
                inner = chat.link.shared.wake.wait_timeout(inner, left).unwrap_or_else(|p| p.into_inner()).0;
            }
        };
        chat.stop();
        listed.map_err(anyhow::Error::msg)
    }

    fn start(spec: Spec, deliver: Box<ContextDelivery>, list_only: bool) -> Result<Self> {
        let mut args = spec.args.clone();
        match &spec.session {
            Some(id) => args.extend(spec.resume_session_args.iter().map(|a| a.replace("{session}", id))),
            None if spec.resume_latest => args.extend(spec.resume_args.iter().cloned()),
            None => {}
        }
        let mut cmd = process::command(&spec.program);
        cmd.args(&args)
            .current_dir(&spec.cwd)
            // 有的程序（例如 OpenCode）按 PWD 找项目，见 `Prompted::in_dir`。
            .env("PWD", &spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in &spec.env_remove {
            cmd.env_remove(name);
        }
        let (mut child, tree) = process::spawn_tree(&mut cmd).map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => {
                anyhow::Error::new(duolo_core::UserError::CommandNotFound { program: spec.program.clone() })
            }
            _ => anyhow::Error::new(err).context(format!("cannot start {}", spec.program)),
        })?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let stderr = child.stderr.take().context("no stderr")?;

        let (out, lines) = mpsc::channel::<String>();
        let rpc = Rpc::new(out, spec.protocol.framing());
        let shared = Arc::new(Shared { changes: spec.changes.clone(), ..Shared::default() });
        {
            let mut inner = lock(&shared.inner);
            inner.conversation = Conversation::new(&spec.cwd);
            inner.permission = spec.permission;
        }
        let link = Arc::new(Link { shared: shared.clone(), rpc, deliver });
        let protocol = spec.protocol;
        let driver = protocol.driver();
        let record = Recorder::open(&spec);

        let writer_record = record.clone();
        thread::Builder::new().name("duolo-chat-writer".into()).spawn(move || {
            let mut stdin = stdin;
            for line in lines {
                if let Some(record) = &writer_record {
                    record.line(">> ", &line);
                }
                if stdin
                    .write_all(line.as_bytes())
                    .and_then(|()| stdin.write_all(b"\n"))
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        })?;
        let (reader_link, reader_driver) = (link.clone(), driver.clone());
        thread::Builder::new()
            .name("duolo-chat-reader".into())
            .spawn(move || read(stdout, &reader_link, reader_driver.as_ref(), record.as_deref()))?;
        let stderr_shared = shared.clone();
        thread::Builder::new().name("duolo-chat-stderr".into()).spawn(move || {
            for_each_line(stderr, |line| {
                let mut inner = lock(&stderr_shared.inner);
                inner.stderr.push_back(line);
                if inner.stderr.len() > STDERR_LINES {
                    inner.stderr.pop_front();
                }
            });
        })?;
        let (driver_link, driver_driver) = (link.clone(), driver.clone());
        thread::Builder::new().name("duolo-chat-driver".into()).spawn(move || match list_only {
            true => list(&driver_link, driver_driver.as_ref(), &spec),
            false => drive(&driver_link, driver_driver.as_ref(), &spec),
        })?;

        Ok(Self { link, protocol, driver, child: Some(child), tree, exit: None, started: Instant::now() })
    }

    /// 发一句话。正在干活时排在后面，这一轮结束再发。
    pub fn send(&self, message: impl Into<Outgoing>) {
        self.link.inner().queue.push_back(message.into());
        self.link.shared.wake.notify_all();
    }

    /// The messages waiting for this turn to end, taken back (for another process to send instead).
    pub fn take_queued(&self) -> Vec<Outgoing> {
        self.link.inner().queue.drain(..).collect()
    }

    /// A turn cut short by a lost connection waits to be told to go on.
    pub fn is_cut_short(&self) -> bool {
        self.link.inner().cut.is_some()
    }

    /// A turn was cut short by a lost connection and nobody was told yet: it waits to be told to go on, or its
    /// [`Update::CutShort`] was not read.
    pub fn has_unsaid_cut(&self) -> bool {
        let inner = self.link.inner();
        inner.cut.is_some() || inner.updates.iter().any(|u| matches!(u, Update::CutShort(_)))
    }

    /// The error of a turn that waits to be told to go on, which it then isn't: for a chat about to be replaced or
    /// ended, so that whoever does can say what happened. After [`Chat::take_queued`]: its turn is over then, and what
    /// is still queued goes to this agent.
    pub fn take_cut(&self) -> Option<String> {
        let cut = self.link.inner().cut.take();
        self.link.shared.wake.notify_all();
        cut
    }

    /// 打断：停下这一轮，排着的话也不发了，在问的问题当作取消。
    pub fn cancel(&self) {
        let mut inner = self.link.inner();
        inner.queue.clear();
        for pending in inner.asks.drain(..) {
            self.link.rpc.respond(pending.request, pending.cancel);
        }
        let working = inner.working;
        let waiting = inner.cut.is_some();
        inner.cancelled = working;
        drop(inner);
        if waiting {
            self.link.shared.wake.notify_all();
        } else if working {
            self.driver.interrupt(&self.link);
        }
    }

    /// Answers the form `ask`, one answer for each of its questions. False when it no longer asks that, or the
    /// answers don't fit its questions ([`FormAnswer::fits`]).
    pub fn answer_form(&self, ask: u64, answers: &[FormAnswer]) -> bool {
        let mut inner = self.link.inner();
        let fits = inner.asks.front().is_some_and(|p| {
            p.ask.id == ask
                && p.form.is_some()
                && answers.len() == p.ask.questions.len()
                && answers.iter().zip(&p.ask.questions).all(|(a, q)| a.fits(q))
        });
        if !fits {
            return false;
        }
        let pending = inner.asks.pop_front().expect("checked above");
        let reply = (pending.form.expect("checked above").0)(answers);
        self.link.rpc.respond(pending.request, reply);
        true
    }

    /// 回答问题 `ask`（选第 `option` 个，从 0 开始）。已经不在问这个了返回 false。
    pub fn answer(&self, ask: u64, option: usize) -> bool {
        let mut inner = self.link.inner();
        let fits = inner.asks.front().is_some_and(|p| p.ask.id == ask && option < p.answers.len());
        if !fits {
            return false;
        }
        let mut pending = inner.asks.pop_front().expect("checked above");
        self.link.rpc.respond(pending.request, pending.answers.swap_remove(option));
        true
    }

    /// 换权限：协议能改的告诉 Agent（之后的操作照新的来），换成都不问时正在问的直接允许。
    pub fn set_permission(&self, permission: Permission) {
        let mut inner = self.link.inner();
        inner.permission = permission;
        if let Some(allow) = inner.asks.front().and_then(|p| p.allow).filter(|_| permission == Permission::Full) {
            let pending = inner.asks.pop_front().expect("checked above");
            self.link.rpc.respond(pending.request, pending.answers[allow].clone());
        }
        drop(inner);
        self.driver.set_permission(&self.link, permission);
    }

    /// Whether [`Chat::set_model`] can apply a choice to the next turn in this session.
    pub fn can_set_model(&self) -> bool {
        self.protocol.can_set_model()
    }

    /// Defaults reported when opening this conversation without a model override.
    pub fn model_defaults(&self) -> (Option<String>, Option<String>) {
        let defaults = &self.link.inner().model_defaults;
        (defaults.model.clone(), defaults.effort.clone())
    }

    /// Schedule a model change without interrupting a turn or waiting for protocol requests.
    pub fn set_model(&self, model: Option<String>, effort: Option<String>) {
        if self.can_set_model() {
            self.link.inner().pending_model = Some(ModelSelection { model, effort });
            self.link.shared.wake.notify_all();
        }
    }

    /// 在等用户回答的问题。
    pub fn ask(&self) -> Option<Ask> {
        self.link.inner().asks.front().map(|p| p.ask.clone())
    }

    /// 上次取过之后发生的事，取一次就清空。
    pub fn take_updates(&self) -> Vec<Update> {
        std::mem::take(&mut self.link.inner().updates)
    }

    pub fn draft(&self) -> Draft {
        self.link.inner().conversation.draft()
    }

    /// 出错的原因（Agent 自己说的，不翻译）：启动失败、一轮对话失败，或者退出前最后的错误输出。
    pub fn error(&mut self) -> Option<String> {
        let failed = matches!(self.status(), Status::Exited { success: false, .. });
        let inner = self.link.inner();
        let tail = || {
            let tail: Vec<&str> = inner.stderr.iter().map(String::as_str).filter(|l| !l.trim().is_empty()).collect();
            (!tail.is_empty()).then(|| tail[tail.len().saturating_sub(5)..].join("\n"))
        };
        inner.failed.clone().or_else(|| inner.error.clone()).or_else(|| failed.then(tail).flatten())
    }

    /// It refused to work until the user signs in: the ways it offers; empty otherwise.
    pub fn logins(&self) -> Vec<Login> {
        self.link.inner().logins.clone()
    }

    /// Signs in on this process after a turn was refused for that, keeping its session: with the agent's method
    /// `method` (ACP's `authenticate`, in the background), or, once signed in a terminal (`None`), by going on.
    /// False when a new process should sign in instead: this one was refused before it had a session, or the user
    /// signed in a terminal and a new process picks the session up again (and reads the new credentials for sure).
    pub fn sign_in(&mut self, method: Option<&str>) -> bool {
        if self.status() != Status::Idle || (method.is_none() && self.driver.picks_up()) {
            return false;
        }
        let offered = {
            let mut inner = self.link.inner();
            inner.error = None;
            inner.signing_in = method.is_some();
            std::mem::take(&mut inner.logins)
        };
        // Messages waiting for the sign-in go on.
        self.link.shared.wake.notify_all();
        self.link.changed();
        if let Some(method) = method {
            let (link, driver, method) = (self.link.clone(), self.driver.clone(), method.to_string());
            thread::spawn(move || {
                let result = driver.authenticate(&link, &method);
                let mut inner = link.inner();
                // Not signed in: the ways to are offered again, and messages keep waiting for one that works.
                let failed = match result {
                    Ok(()) => false,
                    // Shown with the ways to sign in again, so never empty.
                    Err(Failure::Rejected(err)) => {
                        let said = (!err.message.trim().is_empty()).then_some(err.message);
                        inner.error = Some(said.unwrap_or_else(|| duolo_core::t("error.signInFailed")));
                        true
                    }
                    Err(Failure::TimedOut) => {
                        inner.error = Some(duolo_core::t("error.signInExpired"));
                        true
                    }
                    // Gone: it says so as it exits.
                    Err(Failure::Closed | Failure::SessionLost) => false,
                };
                if failed && inner.logins.is_empty() {
                    inner.logins = offered;
                }
                inner.signing_in = failed && !inner.logins.is_empty();
                drop(inner);
                link.shared.wake.notify_all();
                link.changed();
            });
        }
        true
    }

    /// It stopped because the earlier session could not be picked up, without starting a new one.
    pub fn session_lost(&self) -> bool {
        self.link.inner().session_lost
    }

    pub fn status(&mut self) -> Status {
        if let Some((code, success)) = self.poll_exit() {
            return Status::Exited { code, success };
        }
        let inner = self.link.inner();
        if inner.failed.is_some() || inner.closed.is_some_and(|at| at.elapsed() >= CLOSED_GRACE) {
            drop(inner);
            // Handshake/open failed, or stdout closed without the process exiting: this process can no longer run.
            self.stop_in_background();
            return Status::Exited { code: 1, success: false };
        }
        if !inner.asks.is_empty() {
            Status::Asking
        } else if !inner.ready {
            Status::Starting
        } else if inner.working || (!inner.queue.is_empty() && !inner.signing_in) {
            // Messages waiting for a sign-in are not being worked on.
            Status::Working
        } else {
            Status::Idle
        }
    }

    /// Whether stdout has reached EOF so the driver thread has stopped accepting messages.
    pub fn is_closed(&self) -> bool {
        self.link.inner().closed.is_some()
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    /// 进程退出了没有（退出码、是否正常）。
    pub fn poll_exit(&mut self) -> Option<(u32, bool)> {
        if self.exit.is_none() {
            if let Some(Ok(Some(status))) = self.child.as_mut().map(Child::try_wait) {
                let code = status.code().map_or(1, |c| u32::try_from(c).unwrap_or(1));
                self.exit = Some((code, status.success()));
            }
        }
        self.exit
    }

    /// 结束它和它启动的所有进程，等它们真的消失。会等一会儿，不要拿着锁调用。
    pub fn stop(&mut self) {
        self.link.rpc.close();
        let Some(mut child) = self.child.take() else { return };
        stop_process(&mut child, &self.tree, self.exit.is_some());
        if let Ok(Some(status)) = child.try_wait() {
            let code = status.code().map_or(1, |c| u32::try_from(c).unwrap_or(1));
            self.exit.get_or_insert((code, status.success()));
        }
    }

    fn stop_in_background(&mut self) {
        self.link.rpc.close();
        let Some(mut child) = self.child.take() else { return };
        let tree = std::mem::replace(&mut self.tree, ProcessTree::empty());
        let exited = self.exit.is_some();
        self.exit.get_or_insert((1, false));
        thread::spawn(move || stop_process(&mut child, &tree, exited));
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop_in_background();
    }
}

fn stop_process(child: &mut Child, tree: &ProcessTree, exited: bool) {
    let members = tree.members();
    if !exited {
        // 标准输入已经关了，大多数 Agent 会自己退出。
        wait_exit(child, GRACE);
        tree.hang_up();
    }
    tree.kill(Some(members), STOP_TIMEOUT);
    if !wait_exit(child, Duration::ZERO) {
        let _ = child.kill();
        wait_exit(child, STOP_TIMEOUT);
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            _ if Instant::now() >= deadline => return false,
            _ => thread::sleep(Duration::from_millis(10)),
        }
    }
}

/// Reader thread: dispatches replies to waiters and passes everything else to the protocol driver.
fn read(stdout: impl std::io::Read, link: &Link, driver: &dyn Driver, record: Option<&Recorder>) {
    for_each_line(stdout, |line| {
        if let Some(record) = record {
            record.line("<< ", &line);
        }
        if let Some(message) = link.rpc.dispatch(&line) {
            driver.incoming(link, message);
        }
        link.changed();
    });
    let closed_at = Instant::now();
    let mut inner = link.inner();
    inner.closed = Some(closed_at);
    inner.asks.clear();
    drop(inner);
    link.rpc.close();
    link.shared.wake.notify_all();
    link.changed();
    // Wake callers once more after CLOSED_GRACE so a process that closed stdout without exiting is reaped even if
    // nothing else polls status.
    if let Some(changes) = &link.shared.changes {
        while let Some(left) = CLOSED_GRACE.checked_sub(closed_at.elapsed()) {
            thread::sleep(left);
        }
        changes.raise();
    }
}

/// Reads `\n`-delimited lines, replacing invalid UTF-8 bytes instead of stopping the reader on them.
fn for_each_line(reader: impl std::io::Read, mut on_line: impl FnMut(String)) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                }
                on_line(String::from_utf8_lossy(&buf).into_owned());
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// 写完的对话交出去；在重放以前的对话时先攒着。
fn collect(inner: &mut Inner) {
    let done = inner.conversation.take();
    inner.worked |= done.iter().any(|entry| matches!(entry, Entry::Tool { .. }));
    match &mut inner.history {
        Some(history) => history.extend(done),
        None => inner.updates.extend(done.into_iter().map(Update::Entry)),
    }
}

/// Only the handshake, for the models it lists ([`Chat::list_models`]).
fn list(link: &Link, driver: &dyn Driver, spec: &Spec) {
    let listed = driver.list_models(link, spec).map_err(|failure| match failure {
        Failure::Rejected(err) => err.message,
        Failure::TimedOut => "timed out".into(),
        Failure::Closed | Failure::SessionLost => String::new(),
    });
    link.inner().listed = Some(listed);
    link.shared.wake.notify_all();
}

/// 按顺序走流程：握手、接回或新开会话，然后一句句发。
fn drive(link: &Link, driver: &dyn Driver, spec: &Spec) {
    if let Err(failure) = driver.open(link, spec) {
        link.fail(failure);
        return;
    }
    link.inner().ready = true;
    link.changed();
    // What it is told after a lost connection; how many times it was since it last got some work done, and in all.
    let mut go_on: Option<Outgoing> = None;
    let (mut lost, mut told) = (0, 0);
    loop {
        let message = if let Some(message) = go_on.take() {
            message
        } else {
            (lost, told) = (0, 0);
            let mut inner = link.inner();
            loop {
                if inner.closed.is_some() {
                    return;
                }
                if !inner.signing_in {
                    if let Some(choice) = inner.pending_model.take() {
                        // Leave queued prompts cancellable while the driver checks the choice.
                        drop(inner);
                        driver.set_model(link, choice);
                        link.changed();
                        inner = link.inner();
                        continue;
                    }
                    if let Some(message) = inner.queue.pop_front() {
                        break message;
                    }
                }
                inner = link.shared.wake.wait(inner).unwrap_or_else(|p| p.into_inner());
            }
        };
        {
            let mut inner = link.inner();
            // An image gone since it was queued: the message isn't sent without it, nor shown as sent.
            if message.missing_image().is_some() {
                inner.error = Some(image_unavailable());
                drop(inner);
                link.changed();
                continue;
            }
            // One told to go on started its turn as it stopped waiting: a stop since then counts.
            if told == 0 {
                inner.start_turn();
            }
        }
        link.changed();
        let result = driver.prompt(link, &message);
        let mut inner = link.inner();
        let error = result.is_ok().then(|| inner.conversation.cut_error(&spec.connection_errors)).flatten();
        inner.conversation.finish_turn();
        collect(&mut inner);
        if let Some(error) = error {
            if inner.worked {
                lost = 0;
            }
            let wait = spec.continue_after.get(lost).copied().filter(|_| told < GO_ON_AT_MOST);
            // Still working meanwhile: the turn isn't over for whoever waits for it.
            inner.cut = Some(error);
            drop(inner);
            link.changed();
            if link.goes_on(wait) {
                (lost, told) = (lost + 1, told + 1);
                go_on = Some(duolo_core::t("chat.connectionLost").into());
                continue;
            }
            inner = link.inner();
            // Taken meanwhile: said by whoever took it.
            if let Some(error) = inner.cut.take() {
                inner.updates.push(Update::CutShort(error.clone()));
                inner.error = Some(error);
            }
        }
        inner.working = false;
        inner.turn = None;
        if let Err(reason) = result {
            if !reason.trim().is_empty() {
                inner.updates.push(Update::TurnFailed(reason.clone()));
            }
            inner.error = Some(reason);
        }
        drop(inner);
        link.changed();
    }
}

/// 一种协议：怎么握手开会话、怎么发一句话、收到的消息怎么处理。
trait Driver: Send + Sync {
    /// 读线程收到的请求、通知（回复已经交给等着的人了）。
    fn incoming(&self, link: &Link, message: Incoming);
    /// 握手，接回原来的会话（用 [`Link::set_session`] 报会话编号，[`Link::history`] 交以前的对话），
    /// 或者新开（用 [`Link::first_prompt`] 排上第一句话）。
    fn open(&self, link: &Link, spec: &Spec) -> Result<(), Failure>;
    /// 发一句话，等这一轮结束：写出去之前报 [`Link::sent`]。出错时返回 Agent 说的原因。
    fn prompt(&self, link: &Link, message: &Outgoing) -> Result<(), String>;
    /// 打断正在干的这一轮。
    fn interrupt(&self, link: &Link);
    /// 权限换了（[`Link::permission`] 已经是新的）：协议能改的告诉 Agent。改不了的只靠直接回答允许。
    fn set_permission(&self, _link: &Link, _permission: Permission) {}
    /// Applies a change before the next message on protocols that support it.
    fn set_model(&self, _link: &Link, _choice: ModelSelection) {}
    /// Signs in with the agent's method `method` on this connection, waiting for it (ACP's `authenticate`).
    fn authenticate(&self, _link: &Link, _method: &str) -> Result<(), Failure> {
        Ok(())
    }
    /// A new process of the agent can pick its session up again.
    fn picks_up(&self) -> bool {
        true
    }
    /// Handshakes and lists the models it offers, opening no session; empty when it can't that way.
    fn list_models(&self, link: &Link, spec: &Spec) -> Result<Vec<ModelInfo>, Failure>;
}

/// 协议和共享的状态之间：读线程、流程线程、调用方都通过它改状态。
struct Link {
    deliver: Box<ContextDelivery>,
    shared: Arc<Shared>,
    rpc: Rpc,
}

type ContextDelivery = dyn Fn(&[ContextReference]) + Send + Sync;

impl Link {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        let mut inner = lock(&self.shared.inner);
        while inner.asks.front().is_some_and(|p| p.expires.is_some_and(|until| Instant::now() >= until)) {
            inner.asks.pop_front();
        }
        inner
    }

    /// The reader or the driver changed what the chat tells: whoever shows it looks again.
    fn changed(&self) {
        if let Some(changes) = &self.shared.changes {
            changes.raise();
        }
    }

    /// 改对话；写完的交出去。
    fn conversation<R>(&self, change: impl FnOnce(&mut Conversation) -> R) -> R {
        let mut inner = self.inner();
        let result = change(&mut inner.conversation);
        collect(&mut inner);
        result
    }

    fn session(&self) -> Option<String> {
        self.inner().session.clone()
    }

    /// Waits `wait` before an agent whose turn was cut short ([`Inner::cut`]) is told to go on, and starts that turn;
    /// whether it did. Not when it was told often enough (None), when the user stops it, when the chat is replaced
    /// ([`Chat::take_cut`]) or gone. What is sent meanwhile (by the user, or a note of Duolo's own) waits as it does
    /// while the agent works: this turn isn't over.
    fn goes_on(&self, wait: Option<Duration>) -> bool {
        let Some(wait) = wait else { return false };
        let until = Instant::now() + wait;
        let mut inner = self.inner();
        loop {
            if inner.cancelled || inner.closed.is_some() || inner.cut.is_none() {
                return false;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                inner.start_turn();
                return true;
            }
            inner = self.shared.wake.wait_timeout(inner, left).unwrap_or_else(|p| p.into_inner()).0;
        }
    }

    /// The agent wants the user to sign in first, in one of these ways.
    fn needs_login(&self, logins: &[Login]) {
        self.inner().logins = logins.to_vec();
        self.changed();
    }

    /// The models it offers; an empty list says nothing.
    fn models(&self, models: Vec<ModelInfo>) {
        if !models.is_empty() {
            self.inner().updates.push(Update::Models(models));
        }
    }

    /// It didn't take the model asked for.
    fn model_refused(&self, model: &str) {
        self.inner().updates.push(Update::ModelRefused(model.to_string()));
    }

    /// The user stopped this turn. A stop just before the agent was given its prompt found no turn to stop.
    fn is_cancelled(&self) -> bool {
        self.inner().cancelled
    }

    /// 协议报的错误类型。
    fn failed(&self, error: &str) {
        self.inner().updates.push(Update::Failed(error.to_string()));
    }

    /// The message is going to the agent now, whole: the driver says so once it has made it up, just before it writes
    /// it out (one it can't make up, an image that can't be read, isn't shown as sent).
    fn sent(&self, message: &Outgoing) {
        if !message.references.is_empty() {
            (self.deliver)(&message.references);
        }
        let images = message.images.iter().map(|a| a.image.clone()).collect();
        self.inner().updates.push(Update::Sent { text: message.text.clone(), images, delivery: message.delivery });
    }

    /// 这次用的会话编号；变了才报。
    fn set_session(&self, id: &str) {
        let mut inner = self.inner();
        if !id.is_empty() && inner.session.as_deref() != Some(id) {
            inner.session = Some(id.to_string());
            inner.updates.push(Update::Session(id.to_string()));
        }
    }

    /// 新开的会话：第一句话排在最前面。
    fn first_prompt(&self, spec: &Spec) {
        let first = Outgoing {
            text: spec.prompt.as_deref().unwrap_or_default().trim().to_string(),
            images: spec.images.clone(),
            references: Vec::new(),
            delivery: spec.prompt_delivery,
        };
        if !first.is_empty() {
            self.inner().queue.push_front(first);
        }
    }

    /// 开始重放以前的对话：这期间写完的对话先攒着，你说的话也记下。
    fn begin_history(&self) {
        let mut inner = self.inner();
        inner.history = Some(Vec::new());
        inner.conversation.replaying = true;
    }

    /// 重放完了；`keep` 为假时（没接回来）丢掉。
    fn end_history(&self, keep: bool) {
        let mut inner = self.inner();
        inner.conversation.finish_turn();
        collect(&mut inner);
        inner.conversation.replaying = false;
        let history = inner.history.take().unwrap_or_default();
        if keep {
            inner.updates.push(Update::History(history));
        }
    }

    /// 以前的对话（协议直接给出全部时用）。
    fn history(&self, entries: Vec<Entry>) {
        self.inner().updates.push(Update::History(entries));
    }

    fn permission(&self) -> Permission {
        self.inner().permission
    }

    /// Agent 问用户：每个选项的名字和选它时回给 Agent 的内容；`cancel` 是打断时回的，`allow` 是哪个选项
    /// 表示"允许"。都不问时直接选 `allow`，不问用户。
    fn ask(
        &self,
        request: Value,
        (tool, target): (String, String),
        options: Vec<(String, Value)>,
        cancel: Value,
        allow: Option<usize>,
    ) {
        let mut inner = self.inner();
        let (names, mut answers): (Vec<String>, Vec<Value>) = options.into_iter().unzip();
        if let Some(allow) = allow.filter(|&i| inner.permission == Permission::Full && i < answers.len()) {
            self.rpc.respond(request, answers.swap_remove(allow));
            return;
        }
        inner.next_ask += 1;
        let ask = Ask { id: inner.next_ask, tool, target, options: names, questions: Vec::new() };
        for old in inner.asks.drain(..) {
            self.rpc.respond(old.request, old.cancel);
        }
        inner.asks.push_back(PendingAsk { ask, request, answers, cancel, allow, form: None, expires: None });
    }

    /// The agent asks the user a form (`questions`, not empty); `reply` makes its reply from the answers. Asked
    /// whatever the permission: it is a question for the user, not for leave to do something.
    fn ask_form(
        &self,
        request: Value,
        (tool, target): (String, String),
        questions: Vec<Question>,
        reply: impl Fn(&[FormAnswer]) -> Value + Send + 'static,
        cancel: Value,
    ) {
        let mut inner = self.inner();
        inner.next_ask += 1;
        let ask = Ask { id: inner.next_ask, tool, target, options: Vec::new(), questions };
        let pending = PendingAsk {
            expires: None,
            ask,
            request,
            answers: Vec::new(),
            cancel,
            allow: None,
            form: Some(FormReply(Box::new(reply))),
        };
        for old in inner.asks.drain(..) {
            self.rpc.respond(old.request, old.cancel);
        }
        inner.asks.push_back(pending);
    }

    /// 协议自己的这一轮的编号（打断时用）。
    fn set_turn(&self, id: Option<String>) {
        self.inner().turn = id;
    }

    fn turn(&self) -> Option<String> {
        self.inner().turn.clone()
    }

    /// 这一轮结束了（协议用通知告诉的时候）。
    fn end_turn(&self, result: Result<(), String>) {
        self.inner().turn_end = Some(result);
        self.shared.wake.notify_all();
    }

    /// 等 [`Link::end_turn`]；进程没了也算结束。
    fn wait_turn(&self) -> Result<(), String> {
        let mut inner = self.inner();
        loop {
            if let Some(result) = inner.turn_end.take() {
                return result;
            }
            if inner.closed.is_some() {
                return Ok(());
            }
            inner = self.shared.wake.wait(inner).unwrap_or_else(|p| p.into_inner());
        }
    }

    /// 握手、开会话失败。
    fn fail(&self, failure: Failure) {
        let mut inner = self.inner();
        if inner.closed.is_none() {
            inner.failed = Some(match failure {
                Failure::Rejected(err) => err.message,
                Failure::TimedOut => "timed out".into(),
                Failure::Closed => String::new(),
                Failure::SessionLost => {
                    inner.session_lost = true;
                    duolo_core::t("chat.sessionNotPickedUp")
                }
            });
        }
        drop(inner);
        self.changed();
    }
}

/// 设了 [`RECORD_ENV`] 时把收发记下来（`>> ` 是发的、`<< ` 是收的），用来做测试数据。
struct Recorder {
    file: Mutex<std::fs::File>,
    token: Option<String>,
}

impl Recorder {
    fn open(spec: &Spec) -> Option<Arc<Self>> {
        let path = std::env::var_os(RECORD_ENV)?;
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok()?;
        let token = spec
            .env
            .iter()
            .rev()
            .find(|(k, v)| k == duolo_core::tools::SESSION_ENV && !v.is_empty())
            .map(|(_, v)| v.clone());
        Some(Arc::new(Self { file: Mutex::new(file), token }))
    }

    fn line(&self, prefix: &str, line: &str) {
        let scrubbed = self.token.as_ref().map(|secret| line.replace(secret, "[redacted]"));
        let line = scrubbed.as_deref().unwrap_or(line);
        let _ = writeln!(lock(&self.file), "{prefix}{line}");
    }
}

/// Why a chat that had to continue an earlier session stopped (see [`Spec::require_session`]).
pub(crate) fn not_picked_up() -> rpc::Failure {
    rpc::Failure::SessionLost
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn for_each_line_survives_invalid_utf8_and_crlf() {
        let input: &[u8] = b"first\r\nbad\xff\xfebytes\nlast";
        let mut lines = Vec::new();
        for_each_line(input, |line| lines.push(line));
        assert_eq!(lines, vec!["first", "bad\u{fffd}\u{fffd}bytes", "last"]);
    }

    #[cfg(unix)]
    #[test]
    fn closed_stdout_without_exit_transitions_to_exited() {
        let changes = Arc::new(duolo_core::wake::Signal::new());
        let mut chat = Chat::spawn(Spec {
            program: "sh".into(),
            args: vec!["-c".into(), "exec 1>&-; sleep 30".into()],
            cwd: std::env::temp_dir(),
            changes: Some(changes.clone()),
            ..Spec::default()
        })
        .unwrap();
        // Wait for the reader's EOF wakeup and then the post-CLOSED_GRACE wakeup, just like the snapshot loop.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(chat.status(), Status::Exited { success: false, .. }) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "chat stayed wedged after stdout EOF: {:?}", chat.status());
            assert!(changes.wait(left), "closed reader should wake callers after CLOSED_GRACE");
        }
        chat.stop();
    }
}
