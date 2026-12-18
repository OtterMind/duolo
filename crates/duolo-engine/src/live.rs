//! 任务的事件流和远程命令（手机端的基础，见 docs/architecture.md「手机端」）。
//!
//! 事件来自三处：Agent 自己写的会话记录（对话和工具调用）、终端画面（状态、等你选的提示）、
//! 引擎自己（任务建好、改名、审阅、改动统计）。界面定期调用 [`Engine::poll_events`] 取新事件。
//! 别的设备能对这台电脑做的事（`Command`）统一由 [`crate::ops::execute`] 执行。

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use duolo_agent::{Entry, Home, HookEvent, Sessions, Watch};
use duolo_chat::{Attachment, Outgoing};
use duolo_core::{AgentKey, AgentRole, EventKind, Image, Speaker, State, TaskEvent, TaskId, UserError};
use duolo_pty::{AgentState, Reported, Session};

use crate::diffs::Need;
use crate::engine::Engine;
use crate::events::EventLog;
use crate::prompt::{is_choosing, parse_prompt, shows_choosing_words, shows_declared_choice, Prompt};
use crate::status::AgentStatus;

/// 状态要稳定这么久才记成事件。
const STATUS_SETTLE: Duration = Duration::from_millis(1500);
/// 认不出要选什么时，给手机看终端底部多少行（见 [`Engine::waiting_screen`]）。
const SCREEN_LINES: usize = 16;
/// The bottom rows where an agent's dialogs are (as `duolo_pty` looks for them).
const DIALOG_ROWS: usize = 14;

/// [`Engine::waits_for_user`] for a session whose agent declares `screen`; also for one nobody sees (a reviewer in a
/// hidden terminal), which an Enter mustn't answer for either.
pub(crate) fn session_waits_for_user(session: &mut Session, screen: &duolo_agent::Screen) -> bool {
    if session.reported() == Some(Reported::Blocked)
        || session.state() == AgentState::NeedsInput
        || session.shows_dialog()
        || session.with_screen(|s| shows_choosing_words(&s.contents(), screen, DIALOG_ROWS))
    {
        return true;
    }
    session.reported().is_none() && session.with_screen(|s| shows_declared_choice(&s.contents(), &screen.cursor))
}

/// 已经记下来、Agent 正在等的提示。
#[derive(Debug)]
pub(crate) struct OpenPrompt {
    /// 提示的内容，变了就是另一条提示。
    id: String,
    /// 记成事件时的编号；没记成（写文件失败）时为空。
    seq: Option<u64>,
    /// 选每个选项要按的键；聊天模式下按编号回答，这里是空的，只看个数。
    keys: Vec<String>,
    options: usize,
}

/// 事件流用到的状态，挂在 [`Engine`] 上。
#[derive(Debug)]
pub(crate) struct LiveState {
    pub(crate) log: EventLog,
    /// 上次 poll 之后新记的事件。
    fresh: Vec<TaskEvent>,
    pub(crate) watchers: HashMap<AgentKey, Watch>,
    /// 上次记下的状态和提示，变了才记新事件。
    status: HashMap<AgentKey, String>,
    /// 记下的状态是什么时候变成的（Unix 毫秒）。
    status_since: HashMap<AgentKey, u64>,
    /// Work given to each agent since Duolo started (messages sent or queued, starts): see [`Engine::turn`].
    turns: HashMap<AgentKey, u64>,
    /// 刚变成的状态和变的时间：稳定一会儿才记，避免界面重绘时"运行中 / 空闲"来回跳。
    settling: HashMap<AgentKey, (String, Instant)>,
    pub(crate) prompt: HashMap<AgentKey, OpenPrompt>,
    diff: HashMap<TaskId, duolo_git::DiffStat>,
    /// Agent 还没准备好时收到的消息，准备好后再发。
    pub(crate) pending: HashMap<AgentKey, Vec<Outgoing>>,
    /// Images of messages typed into an agent's terminal, with the text typed, until the agent's record of the
    /// message is read back (see `record`): the agent's record has no images, or only their paths. A chat says what
    /// it sent itself (`Update::Sent`).
    sent_images: HashMap<AgentKey, VecDeque<SentImages>>,
    /// A command to type into a shell once it is ready, without Enter (see `early_exit`).
    pub(crate) typed: HashMap<AgentKey, String>,
    /// Original text and audit details for sent prompts awaiting their transcript echo.
    rewrites: HashMap<AgentKey, std::collections::VecDeque<(String, duolo_core::PromptTransform)>>,
    /// 这次启动之后已经画出过输入框的 Agent。
    settled: HashSet<AgentKey>,
    /// Agent 的家目录：去哪里找它的会话记录、配置文件。
    pub(crate) home: Home,
    /// 每个任务的事件摘要（读过一次事件文件之后跟着新事件更新）。
    digests: HashMap<TaskId, Digest>,
    /// 调度 bot 派了活、还没做完这一轮的任务，和派活的时间（Unix 毫秒，见 `crate::dispatch`）。
    pub(crate) dispatched: HashMap<TaskId, u64>,
    /// What Duolo told Duolo Bot on its own, and when (Unix ms), until its transcript or chat brings it back: then it is
    /// recorded as a notice, not as the user's (`Engine::take_notice`).
    pub(crate) notices: HashMap<TaskId, Vec<(String, u64)>>,
    /// 派了活的任务从运行中停下来了：写代码的 Agent 和停下来时的状态码，等着告诉 bot。
    pub(crate) stopped: Vec<(AgentKey, &'static str)>,
    /// 定时任务建的、还没有结果的任务从运行中停下来了（见 `crate::automation`）。
    pub(crate) run_stops: Vec<(AgentKey, &'static str)>,
    /// Messages whose Enter Duolo still presses (see [`Submitting`]).
    pub(crate) submitting: HashMap<AgentKey, Submitting>,
    /// Agents whose input box Duolo leaves alone until the user sends what is there (see [`Held`]).
    pub(crate) held: HashMap<AgentKey, Held>,
}

/// A message pasted into an agent whose Enter Duolo still presses: a moment after the paste
/// ([`duolo_agent::Keys::submit_delay_ms`]), or again while the agent has not reported working since
/// ([`duolo_agent::Keys::submit_retry`]). Nothing is read off the screen to tell whether it went: the agent's own
/// report says so. When that cannot be confirmed, Duolo stops and leaves the input box to the user ([`Held`]).
#[derive(Debug)]
pub(crate) struct Submitting {
    pub(crate) message: Outgoing,
    pub(crate) retry: Option<duolo_agent::SubmitRetry>,
    pub(crate) sent: Instant,
    pub(crate) pressed: Instant,
    /// How long after the paste has been written the first Enter is due; None once it was pressed.
    pub(crate) delay: Option<Duration>,
    /// When the whole paste had reached the terminal (a big one takes a while when the agent reads slowly).
    pub(crate) written: Option<Instant>,
    /// The process the message was pasted into (see [`Engine::session_id`]): Enter is never pressed in another.
    pub(crate) process: Option<u64>,
    /// How many times the agent had reported working at the paste: more since means it took the message.
    pub(crate) working: u64,
}

impl Submitting {
    pub(crate) fn new(
        message: impl Into<Outgoing>,
        retry: Option<duolo_agent::SubmitRetry>,
        delay: Duration,
        process: Option<u64>,
        working: u64,
    ) -> Self {
        let now = Instant::now();
        let delay = (!delay.is_zero()).then_some(delay);
        Self { message: message.into(), retry, sent: now, pressed: now, delay, written: None, process, working }
    }
}

/// Duolo delivers nothing into an agent's input box until the user sends (Enter) or clears (Ctrl+C) what
/// is there: they typed into it, or Duolo's own message is there and its Enter could not be confirmed.
#[derive(Debug)]
pub(crate) struct Held {
    process: Option<u64>,
    /// Duolo's own message: the agent's working reports at the time; one more means it went after all.
    mine: Option<u64>,
    /// Duolo's own message, when its Enter was never pressed: not sent, it goes to the next process.
    unsent: Option<Outgoing>,
}

/// What some bytes written to an agent's terminal by the user do to its input box (see `Engine::user_typed`).
#[derive(Debug, PartialEq, Eq)]
enum Keystrokes {
    /// Text, a paste, a new line, a deletion.
    Edit,
    /// Enter.
    Send,
    /// Ctrl+C. (Ctrl+U deletes only what is before the cursor: an edit.)
    Clear,
    /// Not the input box: answers the terminal gives the agent (where the cursor is), arrows, focus.
    Other,
}

fn keystrokes(bytes: &[u8], newline: &[u8]) -> Keystrokes {
    match bytes {
        [] => Keystrokes::Other,
        [0x03] => Keystrokes::Clear,
        _ if !newline.is_empty() && bytes.ends_with(newline) => Keystrokes::Edit,
        _ if bytes.ends_with(b"\r") => Keystrokes::Send,
        _ if leaves_the_input_box(bytes) => Keystrokes::Other,
        _ => Keystrokes::Edit,
    }
}

/// Escape sequences that do not change what is in the input box: the terminal's answers to the agent (where the
/// cursor is, focus, device attributes, colors), mouse reports, moving the cursor along the line, function keys.
/// Every one of them must be: Up and Down bring earlier messages into it, the keypad types digits, Delete
/// (`ESC[3~`) and Alt+Backspace (`ESC DEL`) change it, and so does what is not known.
fn leaves_the_input_box(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    while !rest.is_empty() {
        let len = match rest {
            [0x1b] => 1,
            // SS3: Left, Right, Home, End and F1-F4 in application mode (not Up, Down or the keypad).
            [0x1b, b'O', b'C' | b'D' | b'H' | b'F' | b'P' | b'Q' | b'R' | b'S', ..] => 3,
            // OSC, DCS, APC: answers, up to BEL or ST.
            [0x1b, b']' | b'P' | b'_', body @ ..] => match body.iter().position(|&b| b == 0x07 || b == 0x1b) {
                Some(at) if body[at] == 0x07 => at + 3,
                Some(at) if body.get(at + 1) == Some(&b'\\') => at + 4,
                _ => return false,
            },
            // X10 mouse report: three bytes follow.
            [0x1b, b'[', b'M', _, _, _, ..] => 6,
            [0x1b, b'[', body @ ..] => {
                let Some(end) = body.iter().position(|b| (0x40..=0x7e).contains(b)) else { return false };
                let params = &body[..end];
                let moves = match body[end] {
                    b'C' | b'D' | b'H' | b'F' | b'P' | b'Q' | b'S' => true,
                    b'R' | b'I' | b'O' | b'c' | b'n' | b'y' | b't' => true,
                    b'M' | b'm' => params.starts_with(b"<"),
                    // Home, End, Page Up/Down, F5 and up; not Insert (2), Delete (3) or a paste (200).
                    b'~' => !matches!(params.split(|&b| b == b';').next(), Some(b"2" | b"3" | b"200" | b"201")),
                    _ => false,
                };
                if !moves {
                    return false;
                }
                end + 3
            }
            _ => return false,
        };
        rest = &rest[len.min(rest.len())..];
    }
    true
}

/// The sessions of the other agents working in the same folder as `key`'s: of its task, and of other tasks run in
/// that folder (a project that is not a Git repository, under the same path or a link to it). An agent's records
/// there may be theirs.
pub(crate) fn folder_sessions(state: &State, key: AgentKey) -> impl Iterator<Item = &str> {
    let mine = state.task(key.task).map(|t| folder(&t.worktree));
    state
        .tasks
        .iter()
        .filter(move |t| t.id == key.task || mine.as_ref().is_some_and(|m| folder(&t.worktree) == *m))
        .flat_map(move |t| t.agents.iter().chain(&t.retired).filter(move |a| t.key(a.id) != key))
        .filter_map(|a| a.session.as_deref())
}

/// Another agent of the same kind works in the same folder as `key`'s, so the latest session there may be its: one
/// in the same task (a reviewer), or any agent of another task there (see [`folder_sessions`]). One of a task
/// closed already is not known any more.
pub(crate) fn shares_folder(state: &State, key: AgentKey) -> bool {
    let Some(task) = state.task(key.task) else { return false };
    let kind = task.agent(key.agent).map(|a| &a.kind);
    let mine = folder(&task.worktree);
    task.agents.iter().any(|a| a.id != key.agent && Some(&a.kind) == kind)
        || state.tasks.iter().any(|t| t.id != key.task && folder(&t.worktree) == mine)
}

fn folder(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// 任务事件的摘要：手机的列表要用的最后一句话、最后一条的编号和时间、在等你选的提示、改动统计。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Digest {
    /// 最后一条事件的编号，没有事件时为 0。
    pub seq: u64,
    /// 最后一条事件的时间（Unix 毫秒）。
    pub at: u64,
    /// 最后一句对话。
    pub last: String,
    /// When the last message was said (Unix milliseconds), and whether you said it.
    pub last_at: u64,
    pub last_from_user: bool,
    /// 还在等回答的提示：提示的编号和内容。回答了（状态变了）就清掉。
    pub prompt: Option<(u64, String, String, Vec<String>)>,
    /// 改动统计：文件数、增加的行、删掉的行。
    pub diff: Option<(u32, u32, u32)>,
    /// 你最后一次给 Agent 发消息的时间（Unix 毫秒），没发过时为 0。
    pub user_at: u64,
    /// 每个 Agent 最后记下的状态和时间（Unix 毫秒）：重新打开 Duolo、还没恢复时照它显示。
    pub statuses: BTreeMap<u32, (String, u64)>,
    /// 最近一次换账号时开了新会话（[`EventKind::FreshSession`]），之后没再换过写代码的 Agent。
    pub fresh: Option<FreshSession>,
    /// The last time an agent's account ran out and it went on with another ([`EventKind::AccountSwitched`]), since the
    /// writer last changed.
    pub switched: Option<Switched>,
    /// The last time an agent was started without the model chosen for the task
    /// ([`EventKind::ModelUnavailable`]), since the writer last changed: the event's number, the agent, the model.
    pub model_unavailable: Option<(u64, u32, String)>,
}

/// An agent that went on with another account: the event's number, the agent, the accounts (tokens, see
/// `account_token`), whether in a new session and whether it started.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Switched {
    pub seq: u64,
    pub agent: u32,
    pub from: String,
    pub to: String,
    pub fresh: bool,
    pub resumed: bool,
    /// The user has said something to it since.
    pub spoken: bool,
}

/// 换账号时开的新会话：事件的编号和时间（Unix 毫秒），换下来的、接手的 Agent，原来会话的上下文和窗口大小。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FreshSession {
    pub seq: u64,
    pub at: u64,
    pub from: u32,
    pub to: u32,
    pub tokens: u64,
    pub window: u64,
    /// The user has said something to the new session since.
    pub spoken: bool,
}

impl Digest {
    fn apply(&mut self, event: &TaskEvent) {
        self.seq = self.seq.max(event.seq);
        self.at = self.at.max(event.at);
        match &event.kind {
            EventKind::Message { speaker, text, agent, .. } => {
                if let Some(fresh) = self.fresh.as_mut().filter(|f| *speaker == Speaker::User && f.to == *agent) {
                    fresh.spoken = true;
                }
                if let Some(switched) =
                    self.switched.as_mut().filter(|s| *speaker == Speaker::User && s.agent == *agent)
                {
                    switched.spoken = true;
                }
                self.last.clone_from(text);
                self.last_at = event.at;
                self.last_from_user = *speaker == Speaker::User;
                if *speaker == Speaker::User {
                    self.user_at = self.user_at.max(event.at);
                }
            }
            EventKind::Prompt { question, detail, options, .. } => {
                self.prompt = Some((event.seq, question.clone(), detail.clone(), options.clone()));
            }
            EventKind::Status { agent, status } => {
                if status != "needs_input" {
                    self.prompt = None;
                }
                self.statuses.insert(*agent, (status.clone(), event.at));
            }
            EventKind::Diff { files, insertions, deletions } => self.diff = Some((*files, *insertions, *deletions)),
            EventKind::FreshSession { from, to, tokens, window } => {
                self.fresh = Some(FreshSession {
                    seq: event.seq,
                    at: event.at,
                    from: *from,
                    to: *to,
                    tokens: *tokens,
                    window: *window,
                    spoken: false,
                });
            }
            EventKind::AccountSwitched { agent, from, to, fresh, resumed } => {
                self.switched = Some(Switched {
                    seq: event.seq,
                    agent: *agent,
                    from: from.clone(),
                    to: to.clone(),
                    fresh: *fresh,
                    resumed: *resumed,
                    spoken: false,
                });
            }
            EventKind::ModelUnavailable { agent, model } => {
                self.model_unavailable = Some((event.seq, *agent, model.clone()));
            }
            EventKind::WriterChanged { .. } => {
                self.fresh = None;
                self.switched = None;
                self.model_unavailable = None;
            }
            // A new conversation has nothing said in it yet (and no question of the bot's left to answer).
            EventKind::ConversationStarted => {
                self.last.clear();
                self.last_at = event.at;
                self.last_from_user = false;
            }
            _ => {}
        }
    }
}

/// 环境变量 `DUOLO_AGENT_HOME` 指定的目录，没设置时是用户的家目录。
/// 测试时默认用一个不存在的目录：启动 Agent 会替用户改它的配置文件（信任目录），不能改到真的上面。
fn agent_home() -> Home {
    match std::env::var_os("DUOLO_AGENT_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => Home::At(dir.into()),
        None if cfg!(test) => {
            Home::At(std::env::temp_dir().join(format!("duolo-test-agent-home-{}", std::process::id())))
        }
        None => Home::User,
    }
}

impl LiveState {
    pub(crate) fn new(events_dir: PathBuf) -> Self {
        Self {
            log: EventLog::new(events_dir),
            fresh: Vec::new(),
            watchers: HashMap::new(),
            status: HashMap::new(),
            status_since: HashMap::new(),
            turns: HashMap::new(),
            settling: HashMap::new(),
            prompt: HashMap::new(),
            diff: HashMap::new(),
            pending: HashMap::new(),
            sent_images: HashMap::new(),
            typed: HashMap::new(),
            rewrites: HashMap::new(),
            settled: HashSet::new(),
            home: agent_home(),
            digests: HashMap::new(),
            dispatched: HashMap::new(),
            notices: HashMap::new(),
            stopped: Vec::new(),
            run_stops: Vec::new(),
            submitting: HashMap::new(),
            held: HashMap::new(),
        }
    }
}

impl Engine {
    /// 收集新事件并记下来，返回这次新增的（界面每次刷新时调用）。
    pub fn poll_events(&mut self) -> Vec<TaskEvent> {
        self.poll_foreign_events();
        self.poll_hooks();
        self.poll_transcripts();
        self.poll_chats();
        self.poll_agent_states();
        self.poll_held();
        self.poll_submits();
        self.follow_up_dispatched();
        self.follow_up_automations();
        self.poll_diffs();
        std::mem::take(&mut self.live.fresh)
    }

    /// Work that is due by the clock rather than by a [`Engine::changes`] raise: a status settling before it is
    /// recorded, an Enter still to press, a review running, a change count waiting out the gap after the last one.
    /// Whoever calls [`Engine::poll_events`] keeps calling it often while this is true.
    pub fn busy(&self) -> bool {
        // Only an agent still there settles: one stopped without being forgotten never does.
        let live = |key: &AgentKey| self.sessions.contains_key(key) || self.chats.contains_key(key);
        self.live.settling.keys().any(live)
            || !self.live.submitting.is_empty()
            || self.reviews_running()
            || self.diffs.waiting()
    }

    /// How long since any agent's terminal last wrote; None without one. Statuses change by the clock for a while
    /// after (see `duolo_pty::detect`), with nothing to raise [`Engine::changes`].
    pub fn output_quiet_for(&self) -> Option<Duration> {
        self.sessions.values().map(duolo_pty::Session::quiet_for).min()
    }

    /// 别的进程（命令行、调度 bot 叫的审阅）记的事件：更新摘要，和这里记的一样交给界面。
    fn poll_foreign_events(&mut self) {
        let tasks: Vec<TaskId> = self.state.tasks.iter().map(|t| t.id).collect();
        for event in self.live.log.foreign(&tasks) {
            if let Some(digest) = self.live.digests.get_mut(&event.task) {
                digest.apply(&event);
            }
            self.live.fresh.push(event);
        }
    }

    /// Agent 进入现在这个状态的时间（Unix 毫秒）；这次启动之后还没记过时为空。
    pub fn status_since(&self, key: AgentKey) -> Option<u64> {
        self.live.status_since.get(&key).copied()
    }

    /// How many times the agent was given work since Duolo started. It changes the instant a message is sent, before
    /// the agent's status does: a relay confirmed for an idle writer mustn't stop the message sent to it since.
    pub fn turn(&self, key: AgentKey) -> u64 {
        self.live.turns.get(&key).copied().unwrap_or(0)
    }

    pub(crate) fn note_turn(&mut self, key: AgentKey) {
        *self.live.turns.entry(key).or_default() += 1;
    }

    /// 这次打开 Duolo 后还没有进程、以前启动过的 Agent 该显示的状态和变成它的时间（Unix 毫秒）：照上次记下的。
    /// 停在空闲的还是写完了，异常退出的还是异常退出；其余（自己退出了、Duolo 关掉时还在干活）算已结束。
    /// 没启动过的为空（就是未启动）。
    pub fn resting_status(&mut self, key: AgentKey) -> Option<(&'static str, u64)> {
        let launched = self.state.task(key.task).and_then(|t| t.agent(key.agent)).is_some_and(|a| a.launched);
        if !launched {
            return None;
        }
        let last = self.digest(key.task).statuses.get(&key.agent).cloned();
        Some(match last {
            Some((status, at)) if status == "idle" => ("idle", at),
            Some((status, at)) if status == "failed" => ("failed", at),
            Some((_, at)) => ("exited", at),
            None => ("exited", 0),
        })
    }

    /// 你最近一次动这个任务的时间（Unix 毫秒）：最后一次给 Agent 发消息，没发过时为新建的时间。侧边栏按它排。
    /// 不看 Agent 自己的动静：两个任务同时在做时，Agent 每换一次状态就换位置，要点的那一行会跑掉。
    pub fn touched_at(&mut self, task: TaskId) -> u64 {
        let created = self.state().task(task).map_or(0, |t| t.created_at * 1000);
        self.digest(task).user_at.max(created)
    }

    /// 任务事件的摘要。第一次要时读一遍事件文件，之后跟着新事件更新。
    pub fn digest(&mut self, task: TaskId) -> Digest {
        if let Some(digest) = self.live.digests.get(&task) {
            return digest.clone();
        }
        let mut digest = Digest::default();
        for event in self.live.log.since(task, 0).unwrap_or_default() {
            digest.apply(&event);
        }
        self.live.digests.insert(task, digest.clone());
        digest
    }

    /// 任务第 `after` 条之后的事件（断线重连时补齐用）。
    pub fn events_since(&self, task: TaskId, after: u64) -> Result<Vec<TaskEvent>> {
        self.live.log.since(task, after)
    }

    pub(crate) fn remember_transform(
        &mut self,
        key: AgentKey,
        original: &str,
        transform: Option<duolo_core::PromptTransform>,
    ) {
        if let Some(transform) = transform {
            let queue = self.live.rewrites.entry(key).or_default();
            if queue.len() >= 1000 {
                queue.pop_front();
            }
            queue.push_back((original.to_string(), transform));
        }
    }

    /// Sends `original` as the prompt hooks changed it (`transform`) with `send`. The rewrite is remembered before it
    /// goes (an agent whose record isn't read has it recorded as it is typed), and taken back when it didn't go: a
    /// later message with the same text isn't taken for this one. Kept when it is a blank task's request now, to go
    /// with the agent's next start (an agent that couldn't start this time).
    pub(crate) fn send_transformed(
        &mut self,
        key: AgentKey,
        original: &str,
        transform: Option<duolo_core::PromptTransform>,
        send: impl FnOnce(&mut Self, &str) -> Result<()>,
    ) -> Result<()> {
        let sent = transform.as_ref().map_or(original, |t| &t.sent).to_string();
        let remembered = transform.is_some();
        self.remember_transform(key, original, transform);
        let result = send(self, &sent);
        let request = self.state.task(key.task).and_then(|t| t.agent(key.agent)).and_then(|a| a.prompt.as_deref());
        if result.is_err() && remembered && request != Some(sent.as_str()) {
            let queue = self.live.rewrites.entry(key).or_default();
            if queue.back().is_some_and(|(said, t)| said == original && t.sent == sent) {
                queue.pop_back();
            }
        }
        result
    }

    /// Keep the user's words in conversation history and attach the effective input for auditing.
    pub(crate) fn record(&mut self, task: TaskId, mut kind: EventKind) -> Option<u64> {
        if let EventKind::Message { speaker: Speaker::User, agent, text, transform, images } = &mut kind {
            if images.is_empty() {
                if let Some(sent) = self.take_sent_images(AgentKey { task, agent: *agent }, text) {
                    *text = sent.text;
                    *images = sent.images;
                }
            }
            // Read back from the agent's transcript, what Duolo told it (a handoff, "continue") is not the user's;
            // a request the user passed on with it is.
            if !text.is_empty() || images.is_empty() {
                *text = crate::handoff::user_words(text)?.to_string();
            }
            if let Some(queue) = self.live.rewrites.get_mut(&AgentKey { task, agent: *agent }) {
                if let Some(i) = queue.iter().position(|(_, t)| t.sent == *text) {
                    if let Some((original, audit)) = queue.remove(i) {
                        *text = original;
                        *transform = Some(audit);
                    }
                }
            }
        }
        let event = self.live.log.append(task, kind).ok()?;
        let seq = event.seq;
        if let Some(digest) = self.live.digests.get_mut(&task) {
            digest.apply(&event);
        }
        self.live.fresh.push(event);
        // Recorded outside a snapshot round (a review started by a command): shown at the next one, now.
        self.changes.raise();
        Some(seq)
    }

    /// Agent 启动后开始跟着它的会话记录。`resumed` 时接着读它原来的那次会话。
    pub(crate) fn watch_transcript(&mut self, key: AgentKey, resumed: bool) {
        let Some(task) = self.state.task(key.task) else { return };
        let own = task.agent(key.agent).and_then(|a| a.session.clone()).filter(|_| resumed);
        let pinned = task.agent(key.agent).is_some_and(|a| a.imported);
        let sessions =
            Sessions { own, pinned, others: folder_sessions(&self.state, key).map(str::to_string).collect() };
        match self
            .plugin_of(key)
            .ok()
            .and_then(|plugin| plugin.watch(&task.worktree, &self.home_of(key), sessions, self.agents.env_remove()))
        {
            Some(watch) => {
                watch.raise_on_entries(self.changes());
                self.live.watchers.insert(key, watch)
            }
            None => self.live.watchers.remove(&key),
        };
    }

    /// Agent 的家目录：读会话记录、改配置文件都在这里（测试里换成临时目录）。
    pub fn set_agent_home(&mut self, home: PathBuf) {
        self.live.home = Home::At(home);
    }

    /// Returns the active agent home resolver (`Home::User`, `Home::At`, `Home::With`, or `Home::Tenant`).
    pub fn home(&self) -> &Home {
        &self.live.home
    }

    /// Redirects all registered agents' config, transcript, session, history and trust folders under `home` via their
    /// declared environment variables (`Home::Tenant`), so spawned agent processes, child `duolo` CLI invocations, and
    /// Duolo agree on isolated per-tenant paths while preserving `$HOME` toolchains and multi-account overrides.
    pub fn set_tenant_home(&mut self, home: PathBuf) {
        let mut vars = self.agents.tenant_home_vars(&home);
        for (_, dir) in &vars {
            let path = Path::new(dir);
            if path.extension().is_none() {
                let _ = std::fs::create_dir_all(path);
            } else if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        vars.push((duolo_core::paths::TENANT_AGENT_HOME_ENV.to_string(), home.display().to_string()));
        self.live.home = Home::tenant(home, vars);
    }

    fn poll_transcripts(&mut self) {
        let mut found = Vec::new();
        let mut sessions = Vec::new();
        for (key, watch) in &self.live.watchers {
            found.extend(watch.take().into_iter().map(|entry| (*key, entry)));
            if let Some(id) = watch.session() {
                sessions.push((*key, id));
            }
        }
        self.remember_sessions(sessions);
        for (key, entry) in found {
            let kind = match entry {
                Entry::User(text) if self.take_notice(key.task, &text) => EventKind::Notice { agent: key.agent, text },
                Entry::User(text) => EventKind::Message {
                    transform: None,
                    images: Vec::new(),
                    speaker: Speaker::User,
                    agent: key.agent,
                    text,
                },
                Entry::Agent(text) => EventKind::Message {
                    transform: None,
                    images: Vec::new(),
                    speaker: Speaker::Agent,
                    agent: key.agent,
                    text,
                },
                Entry::Tool { tool, target } => EventKind::Tool { agent: key.agent, tool, target },
            };
            self.record(key.task, kind);
        }
    }

    /// Agent 的钩子写下的事件（见 `duolo_core::hook`）：会话编号以它为准，请求授权记成事件。
    fn poll_hooks(&mut self) {
        let keys: Vec<AgentKey> = self.sessions.keys().copied().collect();
        for key in keys {
            let events = duolo_core::hook::take_events(&self.hook_dir(key));
            if events.is_empty() {
                continue;
            }
            let Ok(plugin) = self.plugin_of(key) else { continue };
            let found: Vec<HookEvent> = events.iter().filter_map(|e| plugin.hook_event(e)).collect();
            for event in found {
                match event {
                    HookEvent::Session(id) => self.set_session(key, id),
                    HookEvent::Approval { tool, target } => {
                        self.record(key.task, EventKind::Approval { agent: key.agent, tool, target });
                    }
                    HookEvent::Failed(error) => self.agent_failed(key, &error),
                }
            }
        }
    }

    /// Record a session id reported explicitly by an agent hook, rebind its watcher, and notify sibling agents.
    pub(crate) fn set_session(&mut self, key: AgentKey, id: String) {
        let known = self.state.task(key.task).and_then(|t| t.agent(key.agent)).and_then(|a| a.session.clone());
        if known.as_deref() == Some(id.as_str()) {
            return;
        }
        let _ = self.update(|state| {
            if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                agent.session = Some(id.clone());
            }
            Ok(())
        });
        if let Some(watch) = self.live.watchers.get(&key) {
            watch.set_session(id);
        }
        self.share_sessions(key.task);
    }

    /// 记下 Agent 的会话编号，下次按编号恢复。同一个任务里别的 Agent 已经认领的编号不抢，
    /// 并告诉同一个任务里的其他 Agent：这个会话不是它们的。
    fn remember_sessions(&mut self, mut found: Vec<(AgentKey, String)>) {
        let claimed = |state: &State, key: AgentKey, id: &String| folder_sessions(state, key).any(|s| s == id);
        let known = |state: &State, key: AgentKey| state.task(key.task).and_then(|t| t.agent(key.agent)).cloned();
        // 已经有会话的 Agent 又认出一个新的：同一个任务里还有正在运行、还没认出自己会话的 Agent 时先不认，
        // 那多半是它的。
        let unsure = |state: &State, key: AgentKey| {
            state.task(key.task).is_some_and(|t| {
                t.agents
                    .iter()
                    .any(|a| a.id != key.agent && a.session.is_none() && self.sessions.contains_key(&t.key(a.id)))
            })
        };
        found.retain(|(key, id)| {
            let Some(agent) = known(&self.state, *key) else { return false };
            agent.session.as_ref() != Some(id)
                && !claimed(&self.state, *key, id)
                && (agent.session.is_none() || !unsure(&self.state, *key))
        });
        // 两个 Agent 同时认出同一个会话：给还没有会话的那个（另一个是看到了别人新建的文件）。
        found.sort_by_key(|(key, _)| known(&self.state, *key).is_some_and(|a| a.session.is_some()));
        let mut taken = HashSet::new();
        found.retain(|(key, id)| taken.insert((key.task, id.clone())));
        if found.is_empty() {
            return;
        }
        // 没存上只是下次恢复最近的一次会话。
        // Checked again as saved: another process (the desktop and the terminal UI) may have claimed it since.
        let _ = self.update(|state| {
            for (key, id) in &found {
                if claimed(state, *key, id) {
                    continue;
                }
                if let Some(agent) = state.task_mut(key.task).and_then(|t| t.agent_mut(key.agent)) {
                    agent.session = Some(id.clone());
                }
            }
            Ok(())
        });
        let tasks: HashSet<TaskId> = found.iter().map(|(key, _)| key.task).collect();
        for task in tasks {
            self.share_sessions(task);
        }
    }

    /// 告诉任务里每个 Agent 的会话记录：别的 Agent 的会话是哪些，不要认成自己的。
    /// Also those of other tasks in the same folder (see [`folder_sessions`]).
    pub(crate) fn share_sessions(&self, task: TaskId) {
        let Some(mine) = self.state.task(task).map(|t| folder(&t.worktree)) else { return };
        for (key, watch) in &self.live.watchers {
            let same = key.task == task || self.state.task(key.task).is_some_and(|t| folder(&t.worktree) == mine);
            if same {
                watch.set_others(folder_sessions(&self.state, *key).map(str::to_string).collect());
            }
        }
    }

    /// 状态变化、等你选的提示，以及 Agent 准备好之后补发排队的消息。
    fn poll_agent_states(&mut self) {
        let keys: Vec<AgentKey> = self.sessions.keys().chain(self.chats.keys()).copied().collect();
        for key in keys {
            let status = self.agent_status(key);
            let code = status.code();
            // At work: what it says goes into its record now, read as it comes rather than at the idle pace.
            if status == AgentStatus::Running {
                if let Some(watch) = self.live.watchers.get(&key) {
                    watch.nudge();
                }
            }
            if self.live.status.get(&key).map(String::as_str) == Some(code) {
                self.live.settling.remove(&key);
            } else {
                let since = match self.live.settling.get(&key) {
                    Some((pending, since)) if pending == code => *since,
                    _ => {
                        self.live.settling.insert(key, (code.to_string(), Instant::now()));
                        Instant::now()
                    }
                };
                // 等你确认、退出这些马上记；运行中 / 空闲要稳定一会儿。
                let urgent = matches!(status, AgentStatus::NeedsInput | AgentStatus::Exited(_));
                if urgent || since.elapsed() >= STATUS_SETTLE {
                    self.live.settling.remove(&key);
                    let was = self.live.status.insert(key, code.to_string());
                    // Its turn is over: count what it changed now rather than when the count is next due.
                    if was.as_deref() == Some("running") {
                        self.diffs.touch(key.task);
                    } else if code == "running" {
                        self.diffs.wake(key.task);
                    }
                    if was.as_deref() == Some("running") && self.live.dispatched.contains_key(&key.task) {
                        self.live.stopped.push((key, code));
                    }
                    if was.as_deref() == Some("running") && self.awaits_run_result(key.task) {
                        self.live.run_stops.push((key, code));
                    }
                    self.live.status_since.insert(key, crate::events::now_millis());
                    self.record(key.task, EventKind::Status { agent: key.agent, status: code.into() });
                }
            }
            if status == AgentStatus::NeedsInput {
                if let Some((id, prompt)) = self.open_prompt(key) {
                    if self.live.prompt.get(&key).map(|p| &p.id) != Some(&id) {
                        let (options, keys) = (prompt.options.len(), prompt.keys);
                        let kind = EventKind::Prompt {
                            agent: key.agent,
                            question: prompt.question,
                            detail: prompt.detail,
                            options: prompt.options,
                        };
                        let seq = self.record(key.task, kind);
                        self.live.prompt.insert(key, OpenPrompt { id, seq, keys, options });
                    }
                }
            } else {
                self.live.prompt.remove(&key);
            }
            if status == AgentStatus::Idle && self.can_take_message(key) {
                self.live.settled.insert(key);
            }
            // 准备好输入框、没有在等用户选什么之后，把排队的消息发过去。
            // A command typed for the user, who decides whether to run it.
            if status == AgentStatus::Idle && self.live.typed.contains_key(&key) {
                if let Some(text) = self.live.typed.remove(&key) {
                    let _ = self.paste(key, &text, false);
                }
            }
            if status == AgentStatus::Idle && self.live.pending.contains_key(&key) && self.accepts_message(key) {
                if self.watches_submits(key) {
                    // One at a time: the next once this one is known to be sent (see `accepts_message`).
                    let next = self.live.pending.get_mut(&key).and_then(|q| (!q.is_empty()).then(|| q.remove(0)));
                    if self.live.pending.get(&key).is_some_and(Vec::is_empty) {
                        self.live.pending.remove(&key);
                    }
                    if let Some(message) = next {
                        let _ = self.type_message(key, &message);
                    }
                } else if let Some(queued) = self.live.pending.remove(&key) {
                    for message in queued {
                        let _ = self.type_message(key, &message);
                    }
                }
            }
        }
    }

    /// The user typed or pasted into an agent's terminal (every way in: the desktop, the terminal UI, voice that
    /// only types). Editing the input box takes it over: an Enter Duolo was still to press is not pressed, and
    /// queued messages wait until the user sends or clears what is there ([`Held`]). Keys that answer a choice
    /// the agent waits on, and the terminal's own answers to the agent, are not editing.
    pub(crate) fn user_typed(&mut self, key: AgentKey, bytes: &[u8]) {
        let newline = self.plugin_of(key).map(|p| p.keys().newline.clone()).unwrap_or_default();
        let keys = keystrokes(bytes, newline.as_bytes());
        // Typed into its terminal: the user took it over, it no longer goes on by itself after a usage limit.
        if keys != Keystrokes::Other {
            self.user_took_over(key);
        }
        if keys == Keystrokes::Other || self.agent_status(key) == AgentStatus::NeedsInput {
            return;
        }
        self.live.submitting.remove(&key);
        if keys == Keystrokes::Edit {
            let process = self.session_id(key);
            self.live.held.insert(key, Held { process, mine: None, unsent: None });
        } else {
            self.live.held.remove(&key);
        }
    }

    /// Duolo's message is in the input box and its Enter could not be confirmed: left to the user.
    fn hold_mine(&mut self, key: AgentKey) {
        let Some(submit) = self.live.submitting.remove(&key) else { return };
        let unsent = submit.delay.is_some().then_some(submit.message);
        self.live.held.insert(key, Held { process: submit.process, mine: Some(submit.working), unsent });
    }

    /// Duolo's message known not to be sent from this process (pasted, its Enter never pressed), taken off: it goes
    /// first to the process taking over. One whose Enter was pressed may have gone, so it is not sent twice.
    pub(crate) fn take_unsent(&mut self, key: AgentKey) -> Vec<Outgoing> {
        let submitting = self.live.submitting.remove(&key).filter(|s| s.delay.is_some()).map(|s| s.message);
        let held = self.live.held.remove(&key).and_then(|h| h.unsent);
        let in_chat = self.chats.get(&key).map(duolo_chat::Chat::take_queued).unwrap_or_default();
        let pending = self.live.pending.remove(&key).unwrap_or_default();
        submitting.or(held).into_iter().chain(in_chat).chain(pending).collect()
    }

    /// Lets queued messages go again: the process changed, or Duolo's own message went after all (the agent
    /// reported working).
    fn poll_held(&mut self) {
        let keys: Vec<AgentKey> = self.live.held.keys().copied().collect();
        for key in keys {
            let process = self.session_id(key);
            let Some(held) = self.live.held.get(&key) else { continue };
            let mine = held.mine;
            let current = process.is_some() && held.process == process;
            let went = self.sessions.get(&key).is_some_and(|s| mine.is_some_and(|w| s.working_reports() > w));
            if !current || went {
                self.live.held.remove(&key);
            }
        }
    }

    /// Presses the Enter still due for a message (see [`Submitting`]). Never while the agent waits for the user
    /// ([`Engine::waits_for_user`]), where Enter would answer for them: then, or when the time to press again is
    /// up, the message is left to the user ([`Held`]).
    fn poll_submits(&mut self) {
        let keys: Vec<AgentKey> = self.live.submitting.keys().copied().collect();
        for key in keys {
            let Some(submit) = self.live.submitting.get(&key) else { continue };
            let current = submit.process.is_some() && submit.process == self.session_id(key);
            let (retry, delay, written, sent, pressed, working) =
                (submit.retry, submit.delay, submit.written, submit.sent, submit.pressed, submit.working);
            let Some(session) = self.sessions.get(&key).filter(|_| current) else {
                // Restarted, stopped or replaced: the message went with the old process.
                self.live.submitting.remove(&key);
                continue;
            };
            if session.working_reports() > working {
                self.live.submitting.remove(&key);
                continue;
            }
            let (reports, all_written) = (session.reported().is_some(), session.written());
            if let Some(delay) = delay {
                // Counted from when the paste reached the terminal: an Enter right behind a big one would arrive
                // with its end, as a new line.
                let Some(written) = written else {
                    if let Some(submit) = self.live.submitting.get_mut(&key).filter(|_| all_written) {
                        submit.written = Some(Instant::now());
                    }
                    continue;
                };
                if written.elapsed() < delay {
                    continue;
                }
                if self.waits_for_user(key) {
                    self.hold_mine(key);
                    continue;
                }
                if let Some(session) = self.sessions.get_mut(&key) {
                    let _ = session.write(b"\r");
                }
                match self.live.submitting.get_mut(&key) {
                    Some(submit) if retry.is_some() => {
                        submit.delay = None;
                        submit.pressed = Instant::now();
                    }
                    _ => {
                        self.live.submitting.remove(&key);
                    }
                }
                continue;
            }
            // Pressing again goes by the agent's reports: no working since the paste means the Enter was dropped.
            let Some(retry) = retry else {
                self.live.submitting.remove(&key);
                continue;
            };
            if sent.elapsed() >= Duration::from_millis(retry.for_ms) {
                self.hold_mine(key);
                continue;
            }
            // Not reporting yet (still starting): its first report tells.
            if !reports || pressed.elapsed() < Duration::from_millis(retry.every_ms) || self.waits_for_user(key) {
                continue;
            }
            if let Some(session) = self.sessions.get_mut(&key) {
                let _ = session.write(b"\r");
            }
            if let Some(submit) = self.live.submitting.get_mut(&key) {
                submit.pressed = Instant::now();
            }
        }
    }

    /// Duolo watches this agent's messages until they are sent ([`duolo_agent::Keys::submit_retry`],
    /// [`duolo_agent::Keys::submit_delay_ms`]).
    fn watches_submits(&self, key: AgentKey) -> bool {
        self.plugin_of(key).is_ok_and(|p| p.keys().submit_retry.is_some() || p.keys().submit_delay_ms > 0)
    }

    /// Agent 现在等着用户选的提示，和区分它的标识：聊天模式下是它问的问题，终端里看画面。
    fn open_prompt(&self, key: AgentKey) -> Option<(String, Prompt)> {
        if let Some(chat) = self.chats.get(&key) {
            let ask = chat.ask()?;
            let prompt = Prompt { question: ask.tool, detail: ask.target, options: ask.options, keys: Vec::new() };
            return Some((format!("ask:{}", ask.id), prompt));
        }
        self.prompt_on_screen(key)
    }

    /// 画面上现在等着用户选的提示，和区分它的标识。
    fn prompt_on_screen(&self, key: AgentKey) -> Option<(String, Prompt)> {
        let prompt = self.sessions.get(&key)?.with_screen(|screen| parse_prompt(&screen.contents()))?;
        let id = format!("{}\n{}\n{}", prompt.question, prompt.detail, prompt.options.join("\n"));
        Some((id, prompt))
    }

    /// Counts the changes of tasks with an agent; often only while one of them writes (see [`crate::diffs`]).
    fn poll_diffs(&mut self) {
        let mut tasks: Vec<TaskId> = self.sessions.keys().chain(self.chats.keys()).map(|k| k.task).collect();
        tasks.sort_unstable();
        tasks.dedup();
        for task in tasks {
            let writing = self.live.status.iter().any(|(key, code)| key.task == task && code == "running");
            let Some(stat) = self.counted_diff(task, if writing { Need::Live } else { Need::Idle }) else { continue };
            if self.live.diff.get(&task) != Some(&stat) {
                self.live.diff.insert(task, stat);
                let kind =
                    EventKind::Diff { files: stat.files, insertions: stat.insertions, deletions: stat.deletions };
                self.record(task, kind);
            }
        }
    }

    // ---- 发消息 ----

    /// 可以发消息了：它报告自己空闲；不报告状态的 Agent 看画面上有没有准备好的输入框、
    /// 有没有在等用户选什么（第一次启动时选主题、确认信任目录……）。
    pub(crate) fn can_take_message(&self, key: AgentKey) -> bool {
        let Ok(plugin) = self.plugin_of(key) else { return false };
        let choosing = plugin.screen();
        // 它自己报告状态的话以报告为准；否则看画面上有没有在等用户选的列表。
        self.sessions.get(&key).is_some_and(|s| {
            s.is_ready_for_input()
                && (s.reported().is_some() || !s.with_screen(|screen| is_choosing(&screen.contents(), choosing)))
        })
    }

    /// 现在可以发消息。启动时要看仔细（[`Engine::can_take_message`]）；画出过输入框之后，画面上的编号列表
    /// 可能只是用户自己说过的话，只看它是不是在等用户确认。
    fn accepts_message(&mut self, key: AgentKey) -> bool {
        // The last message is not known to be sent yet (its Enter is still due, or may need pressing again):
        // this one would join it in the input box, or take the Enter meant for it. Likewise the user's draft.
        if self.live.submitting.contains_key(&key) || self.live.held.contains_key(&key) {
            return false;
        }
        // 说在工作、画面上却停着确认框（Claude Code 的 auto 模式弹框问用户时这样）：回车会替用户选，先排着。
        if self.sessions.get(&key).is_some_and(|s| s.reported() == Some(Reported::Working) && s.shows_dialog()) {
            return false;
        }
        if self.live.settled.contains(&key) {
            return !self.waits_for_user(key);
        }
        self.can_take_message(key)
    }

    /// The agent waits for the user, where an Enter would answer for them: it says so (or an approval is on the
    /// screen), or, for one that does not report its status, a choice with the cursor it declares is on the
    /// screen (an approval in words Duolo does not know, e.g. in another language). Only that cursor: the common
    /// ones also mark the user's own past messages in some agents, which a numbered request would look like.
    /// Also a dialog in its own `choosing` words (Gemini asking how to sign in again), which it does not report.
    pub(crate) fn waits_for_user(&mut self, key: AgentKey) -> bool {
        let screen = self.plugin_of(key).map(|p| p.screen().clone()).unwrap_or_default();
        let Some(session) = self.sessions.get_mut(&key) else { return false };
        session_waits_for_user(session, &screen)
    }

    /// 替用户发一句话（粘贴并回车）。Agent 停在要选的列表上（信任目录、是否升级、是否允许）时，
    /// 回车会变成替用户选，所以先排着，等用户选完再发。
    pub fn submit(&mut self, key: AgentKey, message: impl Into<Outgoing>) -> Result<()> {
        let message = message.into();
        self.require_task_plugin(key.task)?;
        self.note_turn(key);
        // 聊天模式下没有对话框会被回车选中：正在干活时排在后面，这一轮结束再发。
        if let Some(chat) = self.chats.get_mut(&key) {
            let status = chat.status();
            if matches!(status, duolo_chat::Status::Exited { .. }) {
                return Err(UserError::AgentNotRunning.into());
            }
            // Spoken to: it no longer goes on by itself after a usage limit. Not when the message can't get there.
            self.user_took_over(key);
            match status {
                // Kept here until the chat has picked its session up, and after what was kept before (see
                // `Engine::chat_ready`).
                duolo_chat::Status::Starting => self.live.pending.entry(key).or_default().push(message),
                _ if !self.chat_ready(key) => self.live.pending.entry(key).or_default().push(message),
                _ => {
                    if let Some(chat) = self.chats.get(&key) {
                        chat.send(message);
                    }
                }
            }
            return Ok(());
        }
        if self.session_mut(key).ok_or(UserError::AgentNotRunning)?.poll_exit().is_some() {
            return Err(UserError::AgentNotRunning.into());
        }
        // Behind messages already waiting: they go first.
        let waiting = self.live.pending.get(&key).is_some_and(|q| !q.is_empty());
        if !waiting && self.accepts_message(key) {
            self.type_message(key, &message)?;
        } else {
            self.queue_message(key, message);
        }
        // Once it got there (or waits its turn): typing it failing leaves the wait as it was.
        self.user_took_over(key);
        Ok(())
    }

    /// The texts of the messages queued for `key`.
    #[cfg(test)]
    pub(crate) fn queued_texts(&self, key: AgentKey) -> Option<Vec<String>> {
        self.live.pending.get(&key).map(|queue| queue.iter().map(|m| m.text.clone()).collect())
    }

    /// What to type into an agent's terminal for `message`: images go by their paths, as the agent declares.
    pub(crate) fn terminal_text(&self, key: AgentKey, message: &Outgoing) -> String {
        match self.plugin_of(key) {
            Ok(plugin) if !message.images.is_empty() => {
                let paths: Vec<PathBuf> = message.images.iter().map(|a| a.path.clone()).collect();
                plugin.with_image_refs(&message.text, &paths)
            }
            _ => message.text.clone(),
        }
    }

    /// Types `message` into the agent's terminal and presses Enter; its images go on the event the agent's record
    /// of it becomes. An agent whose record Duolo doesn't read has the message recorded as it is typed, so the
    /// conversation keeps what the user said to it.
    fn type_message(&mut self, key: AgentKey, message: &Outgoing) -> Result<()> {
        let text = self.terminal_text(key, message);
        self.paste_into_terminal(key, &text, Some(message))?;
        if !message.references.is_empty() {
            self.context_delivery(key)(&message.references);
        }
        let images: Vec<Image> = message.images.iter().map(|a| a.image.clone()).collect();
        if self.plugin_of(key).is_ok_and(|p| p.reads_conversation()) {
            self.remember_images(key, &message.text, &images);
        } else if self.take_notice(key.task, &message.text) {
            self.record(key.task, EventKind::Notice { agent: key.agent, text: message.text.clone() });
        } else {
            let kind = EventKind::Message {
                transform: None,
                images,
                speaker: Speaker::User,
                agent: key.agent,
                text: message.text.clone(),
            };
            self.record(key.task, kind);
        }
        Ok(())
    }

    /// Whether Duolo reads what the task's writer says: in chat mode, or from its record in the terminal. When it
    /// doesn't, the conversation has only what was sent to it.
    pub fn reads_conversation(&self, task: TaskId) -> bool {
        let Ok(key) = self.writer_key(task) else { return true };
        self.runs_in_chat(key) || self.plugin_of(key).is_ok_and(|p| p.reads_conversation())
    }

    /// The images sent with a message and their files; an error when one isn't on this computer.
    pub(crate) fn image_files(&self, images: &[Image]) -> Result<Vec<Attachment>> {
        if images.len() > Image::MAX {
            return Err(UserError::TooManyImages.into());
        }
        images
            .iter()
            .map(|image| {
                let path = self.paths.image(image).filter(|path| path.is_file()).ok_or(UserError::ImageUnavailable)?;
                Ok(Attachment { image: image.clone(), path })
            })
            .collect()
    }

    /// Ids of the images tasks have: their requests', and those of messages waiting to go. Sent messages' are in
    /// the event logs (see `attachments::sweep`).
    pub(crate) fn images_in_use(&self) -> HashSet<String> {
        let requests = self.state.tasks.iter().flat_map(|t| &t.images).map(|i| i.id.clone());
        let pending = self.live.pending.values().flatten().flat_map(|m| &m.images).map(|a| a.image.id.clone());
        requests.chain(pending).collect()
    }

    /// Remembers the images of a message `key` got as `sent`, for the event the agent's record of it becomes.
    pub(crate) fn remember_images(&mut self, key: AgentKey, sent: &str, images: &[Image]) {
        if images.is_empty() {
            return;
        }
        let queue = self.live.sent_images.entry(key).or_default();
        if queue.len() >= 100 {
            queue.pop_front();
        }
        queue.push_back(SentImages { text: sent.trim().to_string(), images: images.to_vec() });
    }

    /// A new process: what the last one was sent won't be read back from this one's record.
    pub(crate) fn forget_sent_images(&mut self, key: AgentKey) {
        self.live.sent_images.remove(&key);
    }

    /// The message with images the agent records as `text`. The record may name the images its own way (paths,
    /// `[Image #1]`), so it is the one when it contains the words sent; one of only images when it has no other
    /// words. Messages go in order: those before the one found were recorded in some way not recognized.
    fn take_sent_images(&mut self, key: AgentKey, text: &str) -> Option<SentImages> {
        let queue = self.live.sent_images.get_mut(&key)?;
        let found = queue.iter().position(|sent| sent.recorded_as(text))?;
        let taken = queue.drain(..=found).next_back();
        if queue.is_empty() {
            self.live.sent_images.remove(&key);
        }
        taken
    }

    /// 给任务写代码的 Agent 发一句话并发送。Agent 没在运行时接着上次的会话启动，准备好后再发。
    /// 空白任务的第一句话同时成为它的需求和标题。
    pub fn send_message(&mut self, task: TaskId, text: &str) -> Result<()> {
        self.send_message_as(task, text, text)
    }

    /// [`Engine::send_message`] where the agent gets `sent` (the text after the prompt hooks) while the task is
    /// named after what the user wrote. A blank task's first message becomes its request as the user wrote it.
    pub(crate) fn send_message_as(&mut self, task: TaskId, text: &str, sent: &str) -> Result<()> {
        self.send_message_with(task, text, sent, &[], vec![])
    }

    /// [`Engine::send_message_as`] with images (files under `attachments/`); the text may then be empty.
    pub(crate) fn send_message_with(
        &mut self,
        task: TaskId,
        text: &str,
        sent: &str,
        images: &[Image],
        references: Vec<duolo_chat::ContextReference>,
    ) -> Result<()> {
        self.require_task_plugin(task)?;
        let text = text.trim();
        if text.is_empty() && images.is_empty() {
            return Ok(());
        }
        let files = self.image_files(images)?;

        let key = self.writer_key(task)?;
        let t = self.state.task(task).ok_or(UserError::TaskNotFound)?;
        // First message of an unlaunched blank task becomes its prompt and is passed on start instead of queued.
        // The bot and imported tasks already have an identity, so their messages are queued normally.
        let becomes_prompt = self.can_name(t) && t.images.is_empty() && t.agent(key.agent).is_some_and(|a| !a.launched);
        // Started now for the first time, it is given its request with the start: the same words sent (`duolo send`
        // repeating it to start a task made on the command line) aren't sent a second time.
        let is_request = !becomes_prompt
            && images.is_empty()
            && t.agent(key.agent).is_some_and(|a| !a.launched)
            && self.state.bot != Some(task)
            && t.prompt.trim() == text;
        let initial = (becomes_prompt && sent != text).then_some((key.agent, sent));
        if becomes_prompt && !images.is_empty() {
            self.update(|state| {
                state.task_mut(task).ok_or(UserError::TaskNotFound)?.images = images.to_vec();
                Ok(())
            })?;
        }
        self.name_task_with_prompt(task, text, None, initial)?;
        let message = Outgoing { text: sent.trim().to_string(), images: files, references };
        if self.is_running(key) {
            self.submit(key, message)
        } else {
            self.start_agent(key)?;
            if !becomes_prompt && !is_request {
                self.queue_message(key, message);
            }
            Ok(())
        }
    }

    /// 排队的消息里去掉和 `text` 一样的。
    pub(crate) fn drop_queued(&mut self, key: AgentKey, text: &str) {
        if let Some(queue) = self.live.pending.get_mut(&key) {
            queue.retain(|queued| *queued != text);
            if queue.is_empty() {
                self.live.pending.remove(&key);
            }
        }
    }

    /// Agent 新启动了：重新看它准备好没有。
    pub(crate) fn unsettle(&mut self, key: AgentKey) {
        self.live.settled.remove(&key);
    }

    /// 刚启动的 Agent 准备好之后再发这句话（并回车）。
    pub(crate) fn queue_message(&mut self, key: AgentKey, message: impl Into<Outgoing>) {
        let message = message.into();
        self.note_turn(key);
        // 聊天模式下由它自己排队：准备好、上一轮结束再发。Until it is ready, here: a chat that fails to start would
        // lose them.
        let ready = self
            .chats
            .get_mut(&key)
            .is_some_and(|c| !matches!(c.status(), duolo_chat::Status::Starting | duolo_chat::Status::Exited { .. }));
        if ready && self.chat_ready(key) {
            if let Some(chat) = self.chats.get(&key) {
                chat.send(message);
            }
            return;
        }
        self.live.pending.entry(key).or_default().push(message);
    }

    /// Like [`Engine::queue_message`], but ahead of messages already waiting (a new session's prompt or resume note).
    pub(crate) fn queue_first(&mut self, key: AgentKey, message: impl Into<Outgoing>) {
        self.note_turn(key);
        self.live.pending.entry(key).or_default().insert(0, message.into());
        let ready = self
            .chats
            .get_mut(&key)
            .is_some_and(|c| !matches!(c.status(), duolo_chat::Status::Starting | duolo_chat::Status::Exited { .. }));
        if ready {
            self.chat_ready(key);
        }
    }

    /// 回答 Agent 正在等的选择（`option` 从 0 开始），等于在终端里按这个选项的编号（画面上写的，不一定连续）。
    /// `prompt` 有值时只回答那一条提示，Agent 已经不在等它时报 `promptChanged`。
    pub fn answer(&mut self, task: TaskId, option: usize, prompt: Option<u64>) -> Result<()> {
        let key = self.writer_key(task)?;
        if let Some(chat) = self.chats.get(&key) {
            // 聊天模式下按问题的编号回答：已经不在问这个了（被打断、问了下一个）就不答。
            let open = self.live.prompt.get(&key);
            let asked = chat.ask().filter(|ask| open.is_some_and(|p| p.id == format!("ask:{}", ask.id)));
            let current = prompt.is_none_or(|seq| open.is_some_and(|p| p.seq == Some(seq)));
            return match asked {
                Some(ask) if current && chat.answer(ask.id, option) => {
                    self.note_turn(key);
                    Ok(())
                }
                _ => Err(UserError::PromptChanged.into()),
            };
        }
        if let Some(seq) = prompt {
            // 画面可能刚变，上次轮询记下的还没更新：和现在画面上的比。
            let waiting = self.agent_status(key) == AgentStatus::NeedsInput;
            let on_screen = self.prompt_on_screen(key).map(|(id, _)| id);
            let matches = self.live.prompt.get(&key).is_some_and(|p| {
                p.seq == Some(seq) && option < p.options && on_screen.as_deref() == Some(p.id.as_str())
            });
            if !waiting || !matches {
                return Err(UserError::PromptChanged.into());
            }
        }
        // 画面上认出的提示按它的编号；没认出来时（不带提示的回答）按序号。
        let pressed = self.live.prompt.get(&key).and_then(|p| p.keys.get(option).cloned());
        self.press(key, pressed.unwrap_or_else(|| (option + 1).to_string()).as_bytes())
    }

    /// Keys that answer the agent or stop it, not a draft of the user's: a pending Enter is dropped, queued
    /// messages are not held back.
    fn press(&mut self, key: AgentKey, bytes: &[u8]) -> Result<()> {
        self.hold_mine(key);
        self.sessions.get_mut(&key).ok_or(UserError::AgentNotRunning)?.write(bytes)
    }

    /// 在等用户、可是认不出要选什么时，终端底部的画面（手机照着它按键，见 [`Engine::press_keys`]）。
    /// 认出了提示、聊天模式、没在等用户时为 None。
    pub fn waiting_screen(&mut self, task: TaskId) -> Option<String> {
        let key = self.writer_key(task).ok()?;
        if self.chats.contains_key(&key) || self.live.prompt.contains_key(&key) {
            return None;
        }
        if self.agent_status(key) != AgentStatus::NeedsInput {
            return None;
        }
        self.sessions.get(&key).map(|s| s.tail(SCREEN_LINES)).filter(|text| !text.trim().is_empty())
    }

    /// 照着画面按键（手机上认不出要选什么时）。只在还在等用户、画面还是 `screen` 时按：画面变了说明问的已经不是这个，
    /// 晚到的按键可能答了别的。`keys` 只能是 [`duolo_core::screen_key`] 认的。
    pub fn press_keys(&mut self, task: TaskId, keys: &[String], screen: &str) -> Result<()> {
        let bytes: String = keys
            .iter()
            .map(|k| duolo_core::screen_key(k).ok_or(UserError::PromptChanged))
            .collect::<std::result::Result<_, _>>()?;
        if bytes.is_empty() || self.waiting_screen(task).as_deref() != Some(screen) {
            return Err(UserError::PromptChanged.into());
        }
        let key = self.writer_key(task)?;
        self.press(key, bytes.as_bytes())
    }

    /// 打断 Agent 正在做的事。
    pub fn interrupt(&mut self, task: TaskId) -> Result<()> {
        let key = self.writer_key(task)?;
        if let Some(chat) = self.chats.get(&key) {
            chat.cancel();
            // Those kept while it was starting are cancelled too.
            self.live.pending.remove(&key);
            return Ok(());
        }
        let interrupt = self.plugin_of(key)?.keys().interrupt.clone();
        self.press(key, interrupt.as_bytes())
    }

    /// 在 Agent 的输入框里换行。
    pub fn newline(&mut self, key: AgentKey) -> Result<()> {
        let newline = self.plugin_of(key)?.keys().newline.clone();
        self.write(key, newline.as_bytes())
    }

    pub(crate) fn writer_key(&self, task: TaskId) -> Result<AgentKey> {
        let t = self.state.task(task).ok_or(UserError::TaskNotFound)?;
        let agent = t.agent_with_role(AgentRole::Writer).ok_or(UserError::AgentNotRunning)?;
        Ok(t.key(agent.id))
    }

    /// 换下来的 Agent：不再跟着它，没发出去的消息交给 `successor`。
    pub(crate) fn hand_over(&mut self, key: AgentKey, successor: Option<AgentKey>) {
        self.live.watchers.remove(&key);
        self.live.status.remove(&key);
        self.live.status_since.remove(&key);
        self.live.settling.remove(&key);
        self.live.prompt.remove(&key);
        self.live.settled.remove(&key);
        if let (Some(rewrites), Some(successor)) = (self.live.rewrites.remove(&key), successor) {
            self.live.rewrites.entry(successor).or_default().extend(rewrites);
        }
        self.forget_sent_images(key);
        let queued = self.take_unsent(key);
        if let Some(successor) = successor.filter(|_| !queued.is_empty()) {
            self.live.pending.entry(successor).or_default().extend(queued);
        }
    }

    /// 任务关闭后不再跟着它的 Agent。
    pub(crate) fn forget_task(&mut self, task: TaskId) {
        self.live.watchers.retain(|k, _| k.task != task);
        self.live.status.retain(|k, _| k.task != task);
        self.live.status_since.retain(|k, _| k.task != task);
        self.live.settling.retain(|k, _| k.task != task);
        self.live.prompt.retain(|k, _| k.task != task);
        self.live.pending.retain(|k, _| k.task != task);
        self.live.sent_images.retain(|k, _| k.task != task);
        self.live.submitting.retain(|k, _| k.task != task);
        self.live.held.retain(|k, _| k.task != task);
        self.live.rewrites.retain(|k, _| k.task != task);
        self.live.settled.retain(|k| k.task != task);
        self.live.diff.remove(&task);
        self.launch_env.retain(|k, _| k.task != task);
        self.forget_quota_waits(task);
    }
}

/// The images of a message typed into a terminal, until the agent's record of it is read back.
#[derive(Debug)]
pub(crate) struct SentImages {
    text: String,
    images: Vec<Image>,
}

impl SentImages {
    /// Whether the agent's record `text` is this message: what is left once the images are taken out (their paths
    /// and references, and placeholders such as `[Image #1]`) is the words sent, all of them and nothing else.
    fn recorded_as(&self, text: &str) -> bool {
        words(&self.without_images(text)) == words(&self.without_images(&self.text))
    }

    fn without_images(&self, text: &str) -> String {
        // A path or reference has the image's id in it; split on whitespace of any width, never inside a character.
        let kept: Vec<&str> =
            text.split_whitespace().filter(|word| !self.images.iter().any(|image| word.contains(&image.id))).collect();
        let mut rest = kept.join(" ");
        let mut left = String::new();
        // A bracketed placeholder has the image's number in it; other brackets (`[TODO]`) are words.
        while let Some(open) = rest.find('[') {
            let Some(close) = rest[open..].find(']').map(|i| open + i) else { break };
            let group = &rest[open..=close];
            left.push_str(&rest[..open]);
            if !group.chars().any(|c| c.is_ascii_digit()) {
                left.push_str(group);
            }
            left.push(' ');
            rest = rest[close + 1..].to_string();
        }
        left.push_str(&rest);
        left
    }
}

fn words(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

#[cfg(test)]
mod tests {
    use std::thread;

    use std::sync::Mutex;

    use duolo_core::{Command, CommandResult, Paths, ProjectId};

    use super::*;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// 一个仓库，写代码的 Agent 是 `script`（sh 脚本）。
    fn engine(script: &str) -> (tempfile::TempDir, Engine, ProjectId) {
        engine_with(script, "")
    }

    /// `extra` 追加在 `[agents.claude]` 后面，例如关掉由 Duolo 定会话编号。
    fn engine_with(script: &str, extra: &str) -> (tempfile::TempDir, Engine, ProjectId) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("shop");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "init"]);
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let config = format!("[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\n{extra}");
        std::fs::write(home.join("config.toml"), config).unwrap();
        crate::engine::tests::own_permissions(&home);
        let mut engine = Engine::open(Paths::at(&home)).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        let project = engine.add_project(&repo).unwrap();
        (dir, engine, project)
    }

    fn wait_for(engine: &mut Engine, what: &str, mut done: impl FnMut(&[TaskEvent]) -> bool) -> Vec<TaskEvent> {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut all = Vec::new();
        loop {
            all.extend(engine.poll_events());
            if done(&all) {
                return all;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}: {all:#?}");
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn image(id: &str) -> Image {
        Image {
            id: id.into(),
            mime: "image/png".into(),
            width: 1,
            height: 1,
            bytes: 1,
            sha256: String::new(),
            key: None,
        }
    }

    #[test]
    fn what_shows_raises_changes_and_a_stopped_agent_settles_nothing() {
        let (_dir, mut engine, project) = engine("sleep 30");
        let task = engine.create_task(&project, "").unwrap();
        let changes = engine.changes();
        changes.wait(std::time::Duration::ZERO);
        engine.record(task, EventKind::Status { agent: 0, status: "idle".into() });
        assert!(changes.wait(std::time::Duration::ZERO), "an event recorded");
        // A status settling for an agent that is gone (stopped without being forgotten) is due never.
        let key = AgentKey { task, agent: 0 };
        engine.live.settling.insert(key, ("running".into(), Instant::now()));
        assert!(!engine.busy());
    }

    #[test]
    fn another_process_recording_events_changes_the_outside_stamp() {
        let (dir, mut engine, project) = engine("sleep 30");
        let task = engine.create_task(&project, "").unwrap();
        let before = engine.outside_stamp();
        let mut other = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        // Settled: a write within the same tick of the file system's clock would look the same.
        std::thread::sleep(std::time::Duration::from_millis(20));
        other.record(task, EventKind::Status { agent: 0, status: "idle".into() });
        assert_ne!(engine.outside_stamp(), before, "`duolo review` recorded something");
    }

    #[test]
    fn the_outside_stamp_follows_the_base_the_task_is_switched_to() {
        let (dir, mut engine, project) = engine("sleep 30");
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let repo = dir.path().join("shop");
        git(&repo, &["branch", "release"]);
        engine.outside_stamp();
        engine.set_base(task, "release").unwrap();
        let before = engine.outside_stamp();
        std::thread::sleep(std::time::Duration::from_millis(20));
        // Only the new base moves on.
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "release"])
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        let commit = String::from_utf8(out.stdout).unwrap();
        git(&repo, &["update-ref", "refs/heads/release", commit.trim()]);
        assert_ne!(engine.outside_stamp(), before, "the release branch moved on");
    }

    #[test]
    fn images_go_on_the_record_of_the_message_they_were_typed_with() {
        let (_dir, mut engine, project) = engine("sleep 30");
        let task = engine.create_task(&project, "").unwrap();
        let key = AgentKey { task, agent: 0 };
        let (a, b) = (image("aaaaaaaaaaaaaaaa"), image("bbbbbbbbbbbbbbbb"));
        engine.remember_images(key, "", std::slice::from_ref(&a));
        engine.remember_images(key, "Why is this red?", std::slice::from_ref(&b));
        // Words of the user's own, typed into the terminal: not the message of images alone.
        assert!(engine.take_sent_images(key, "fix the build").is_none());
        // Images alone are recorded by their paths or a placeholder.
        let taken = engine.take_sent_images(key, "[Image #1] /home/u/.duolo/attachments/aaaaaaaaaaaaaaaa.png");
        assert_eq!(taken.map(|s| s.images), Some(vec![a.clone()]));
        assert_eq!(
            engine.take_sent_images(key, "Why is this red? [Image #1]").map(|s| s.images),
            Some(vec![b.clone()])
        );
        assert!(engine.live.sent_images.is_empty());

        // One whose record wasn't recognized doesn't hold back the next.
        engine.remember_images(key, "first", std::slice::from_ref(&a));
        engine.remember_images(key, "second", std::slice::from_ref(&a));
        assert_eq!(engine.take_sent_images(key, "second").map(|s| s.text), Some("second".into()));
        assert!(engine.take_sent_images(key, "first").is_none(), "dropped: messages go in order");
        // Another agent's, or one of a process since replaced, is not taken.
        engine.remember_images(key, "", std::slice::from_ref(&a));
        assert!(engine.take_sent_images(AgentKey { task, agent: 1 }, "").is_none());
        engine.forget_sent_images(key);
        assert!(engine.take_sent_images(key, "").is_none());

        // Words of the user's own in brackets aren't a placeholder, and words more than were sent are another message.
        engine.remember_images(key, "", std::slice::from_ref(&a));
        assert!(engine.take_sent_images(key, "[TODO]").is_none());
        engine.remember_images(key, "ok", std::slice::from_ref(&b));
        assert!(engine.take_sent_images(key, "ok, now deploy it").is_none());
        // Whitespace of any width between references.
        let wide = "/a/aaaaaaaaaaaaaaaa.png\u{3000}/a/aaaaaaaaaaaaaaaa.png";
        assert_eq!(engine.take_sent_images(key, wide).map(|s| s.images), Some(vec![a.clone()]));
        assert_eq!(engine.take_sent_images(key, "ok\u{3000}[Image #1]").map(|s| s.text), Some("ok".into()));
    }

    #[test]
    fn a_blank_task_starts_with_images_alone() {
        let (_dir, engine, project) = engine("sleep 30");
        let engine = Mutex::new(engine);
        let task = engine.lock().unwrap().create_task(&project, "").unwrap();
        let paths = engine.lock().unwrap().paths().clone();
        let image = crate::attachments::save_image(&paths, b"GIF89a\x01\x00\x01\x00").unwrap();
        let sent = execute(&engine, Command::SendMessage { task, text: String::new(), images: vec![image.clone()] });
        assert!(sent.ok, "{sent:?}");
        let mut engine = engine.into_inner().unwrap();
        let t = engine.state().task(task).unwrap();
        assert_eq!(t.images, vec![image.clone()], "the request's images");
        assert!(t.agents[0].launched || engine.is_running(AgentKey { task, agent: 0 }));
        let key = AgentKey { task, agent: 0 };
        // Started with them: not queued to go again.
        assert!(engine.queued_texts(key).is_none());
        let (spec, _) = engine.session_spec(key, true, None).unwrap();
        let path = paths.image(&image).unwrap().display().to_string();
        assert!(spec.args.iter().any(|a| a.contains(&path)), "{:?}", spec.args);
        // Its image gone before a new session: not started with the words alone.
        std::fs::remove_file(&path).unwrap();
        let refused = engine.session_spec(key, true, None).unwrap_err();
        assert_eq!(refused.downcast_ref::<UserError>(), Some(&UserError::ImageUnavailable));
        engine.shutdown();
    }

    /// 通过 `ops` 执行命令，和桌面应用一样。
    fn execute(engine: &Mutex<Engine>, command: Command) -> CommandResult {
        crate::ops::execute(engine, command)
    }

    /// The folder as agents record it: on Windows without the `\\?\` that `canonicalize` adds.
    fn plain(path: PathBuf) -> PathBuf {
        let text = path.display().to_string();
        match text.strip_prefix(r"\\?\") {
            Some(rest) if !rest.starts_with(r"UNC\") => PathBuf::from(rest),
            _ => path,
        }
    }

    fn screen(engine: &Engine, key: AgentKey) -> String {
        engine.session(key).map(|s| s.with_screen(|s| s.contents())).unwrap_or_default()
    }

    /// 轮询到画面上出现 `text`。等得比较久：Windows 上 Git Bash 起进程慢，测试并行时假 Agent 要好几秒才开始输出。
    fn wait_screen(engine: &mut Engine, key: AgentKey, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !screen(engine, key).contains(text) {
            engine.poll_events();
            assert!(Instant::now() < deadline, "no {text:?} on screen: {}", screen(engine, key));
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn prompt_shows_up_and_can_be_answered() {
        // 假 Agent：显示一个确认框，读到 1 就打印 picked-1。只用 POSIX sh 的写法（Debian 的 sh 是 dash）。
        let script = "printf 'Bash command\\n\\n  pnpm test\\n\\nDo you want to proceed?\\n> 1. Yes\\n  2. No\\n'; \
                      stty -icanon; c=$(dd bs=1 count=1 2>/dev/null); echo; echo picked-$c; sleep 5";
        let (_dir, engine, project) = engine(script);
        let engine = Mutex::new(engine);
        let result = execute(
            &engine,
            Command::CreateTask {
                account: None,
                project: project.0.clone(),
                prompt: "Run the tests".into(),
                repo: None,
                base: None,
                branch: None,
                writer: None,
                reviewer: None,
                images: Vec::new(),
            },
        );
        assert!(result.ok, "{result:?}");
        let task = result.task.unwrap();

        let events = wait_for(&mut engine.lock().unwrap(), "prompt", |all| {
            all.iter().any(|e| matches!(e.kind, EventKind::Prompt { .. }))
        });
        assert!(matches!(events[0].kind, EventKind::TaskCreated { .. }));
        let prompt = events.iter().find_map(|e| match &e.kind {
            EventKind::Prompt { question, detail, options, .. } => {
                Some((question.clone(), detail.clone(), options.clone()))
            }
            _ => None,
        });
        assert_eq!(
            prompt,
            Some(("Do you want to proceed?".into(), "pnpm test".into(), vec!["Yes".into(), "No".into()]))
        );
        assert!(events.windows(2).all(|w| w[1].seq == w[0].seq + 1), "编号连续");

        // 回答的不是现在这条提示，或者没有这个选项：不执行。
        let seq = events.iter().rev().find(|e| matches!(e.kind, EventKind::Prompt { .. })).unwrap().seq;
        for (option, prompt) in [(0, seq + 100), (7, seq)] {
            let late = execute(&engine, Command::Answer { task, option, prompt: Some(prompt) });
            assert_eq!(late.error.as_deref(), Some("promptChanged"));
        }
        assert!(execute(&engine, Command::Answer { task, option: 0, prompt: Some(seq) }).ok);
        let mut guard = engine.lock().unwrap();
        let key = guard.writer_key(task).unwrap();
        wait_screen(&mut guard, key, "picked-1");
        // 补齐：从头要能拿到同样的事件。
        let replay = guard.events_since(task, 0).unwrap();
        assert_eq!(replay[0].seq, 1);
        assert!(replay.len() >= events.len());
        drop(guard);

        assert!(execute(&engine, Command::CloseTask { task }).ok);
        assert!(engine.lock().unwrap().state().task(task).is_none());
    }

    #[test]
    fn a_launched_agent_without_a_process_shows_its_last_status() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "Export orders as CSV").unwrap();
        let agent = engine.state().task(task).unwrap().agents[0].id;
        let key = AgentKey { task, agent };
        assert_eq!(engine.resting_status(key), None, "没启动过的还是未启动");

        engine
            .update(|state| {
                state.task_mut(task).unwrap().agents[0].launched = true;
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.resting_status(key).map(|s| s.0), Some("exited"), "启动过、没记过状态的算已结束");

        engine.record(task, EventKind::Status { agent, status: "idle".into() });
        assert_eq!(engine.resting_status(key).map(|s| s.0), Some("idle"), "上次停在空闲：还是写完了");

        engine.record(task, EventKind::Status { agent, status: "running".into() });
        assert_eq!(engine.resting_status(key).map(|s| s.0), Some("exited"), "关掉 Duolo 时还在干活：已结束");
    }

    #[test]
    fn errors_come_back_as_codes() {
        let (_dir, engine, _) = engine("cat");
        let result = execute(
            &Mutex::new(engine),
            Command::SendMessage { task: TaskId(99), text: "hi".into(), images: Vec::new() },
        );
        assert_eq!(result, CommandResult { ok: false, task: None, error: Some("taskNotFound".into()) });
    }

    /// 假 Agent：和 Claude Code 一样，先空白一阵（此时的输入会丢），画出输入框后才打开括号粘贴、开始读。
    /// 打印启动时带的需求（`arg:…`）和收到的每一行（`got:…`）。
    const SLOW_START: &str = "sleep 2.2; stty -echo; perl -e 'use POSIX; tcflush(0, TCIFLUSH)'; \
                              for prompt; do :; done; printf 'arg:%s\\n\\033[?2004h> ' \"$prompt\"; while read -r line; do echo \"got:$line\"; done";

    #[test]
    fn message_waits_until_the_agent_is_ready() {
        let (_dir, mut engine, project) = engine(SLOW_START);
        let task = engine.create_task(&project, "Export orders as CSV").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        engine.stop_agent(key);
        // 已经启动过：这句话要等它恢复、准备好之后再发。
        engine.send_message(task, "and Excel").unwrap();
        wait_screen(&mut engine, key, "and Excel");
        thread::sleep(Duration::from_millis(300));
        assert_eq!(screen(&engine, key).matches("and Excel").count(), 1, "{}", screen(&engine, key));
    }

    /// 报告状态的 Agent：报告在等用户时不发消息，报告空闲后再发；画面上写什么都不看。
    #[cfg(unix)]
    #[test]
    fn message_waits_for_a_reported_idle() {
        let script = "stty raw -echo; printf '\\033[?2004h> \\033]7501;?\\033\\\\'; head -c 9 >/dev/null; \
                      printf '\\033]7501;state=blocked:kind=permission\\033\\\\'; sleep 2; \
                      printf '\\033]7501;state=idle\\033\\\\'; exec perl -e '$|=1; while (sysread(STDIN,$c,1)) { print \"got:$c\" if $c =~ /\\w/ }'";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::NeedsInput {
            assert!(Instant::now() < deadline, "没认出它在等用户");
            engine.poll_events();
            thread::sleep(Duration::from_millis(20));
        }
        engine.submit(key, "hi").unwrap();
        thread::sleep(Duration::from_millis(500));
        engine.poll_events();
        assert!(!screen(&engine, key).contains("got:"), "在等用户时不能发：{}", screen(&engine, key));
        wait_screen(&mut engine, key, "got:hgot:i");
        engine.shutdown();
    }

    #[cfg(unix)]
    #[test]
    fn context_is_inserted_as_an_edit_and_never_submitted() {
        let script = r#"printf '\033[?2004hReady> \033]7501;state=idle\033\\'; read -r line; echo "submitted""#;
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.enable_agent_tools(12345);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "Ready>");
        let session = engine.session_id(key).unwrap();
        let value = serde_json::json!({"alias":"ref\n\r","data":{"name":"example"}});
        assert!(engine.insert_context(key, session, vec![value.clone(); 13]).is_err());
        engine.insert_context(key, session, vec![value]).unwrap();
        wait_screen(&mut engine, key, "@ref~");
        assert!(!screen(&engine, key).contains("submitted"));
        engine.write(key, b"\r").unwrap();
        wait_screen(&mut engine, key, "submitted");
    }

    #[test]
    fn first_message_of_a_blank_task_is_sent_once() {
        let (_dir, mut engine, project) = engine(SLOW_START);
        let task = engine.create_task(&project, "").unwrap();
        engine.send_message(task, "Export orders as CSV").unwrap();
        assert_eq!(engine.state().task(task).unwrap().title, "Export orders as CSV", "空白任务的第一句话成为标题");
        let key = engine.writer_key(task).unwrap();
        wait_screen(&mut engine, key, "arg:Export orders as CSV");
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            engine.poll_events();
            thread::sleep(Duration::from_millis(100));
        }
        assert!(!screen(&engine, key).contains("got:"), "随启动带过去了，不能再发一遍：{}", screen(&engine, key));
    }

    /// Windows 上 npm 装的 Claude 是批处理文件，带不了换行：需求等它准备好之后粘贴过去。
    #[cfg(windows)]
    #[test]
    fn batch_file_agent_gets_a_multi_line_prompt() {
        let (dir, mut engine, project) = engine("cat");
        let agent = dir.path().join("agent.sh");
        std::fs::write(&agent, "sleep 1; echo \"args:$*\"; while read -r line; do echo \"got:$line\"; done\n").unwrap();
        let script = dir.path().join("claude.cmd");
        std::fs::write(&script, "@sh \"%~dp0agent.sh\" %*\r\n").unwrap();
        let config = format!("[agents.claude]\ncommand = {:?}\n", script.display().to_string());
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        drop(engine);
        engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let task = engine.create_task(&project, "Export orders\nas CSV & \"Excel\" 100%").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        // 参数里只有 Duolo 定的会话编号，需求等它准备好后粘贴。
        let id = engine.state().task(task).unwrap().agents[0].session.clone().unwrap();
        wait_screen(&mut engine, key, &format!("args:--session-id {id}\n"));
        wait_screen(&mut engine, key, "got:Export orders");
        wait_screen(&mut engine, key, "got:as CSV & \"Excel\" 100%");
        engine.close_task(task).unwrap();
    }

    #[test]
    fn message_does_not_answer_a_later_dialog() {
        // 假 Agent：第一句话之后弹出确认框（默认选中的是危险的那个），选完才接着读消息。
        let script = "stty -echo; printf '\\033[?2004h> '; read -r line; \
                      printf '\\033[2J\\033[HDo you want to proceed?\\n❯ 1. Yes, delete\\n  2. No\\n'; read -r pick; \
                      printf '\\033[2J\\033[Hpicked:%s\\n> ' \"$pick\"; while read -r line; do echo \"got:$line\"; done";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders as CSV").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, ">");
        wait_for(&mut engine, "idle", |all| {
            all.iter().any(|e| matches!(&e.kind, EventKind::Status { status, .. } if status == "idle"))
        });
        // 用户自己说的话里有编号，不该被当成在选。
        engine.submit(key, "1. go").unwrap();
        wait_screen(&mut engine, key, "Yes, delete");
        engine.send_message(task, "second").unwrap();
        engine.submit(key, "third").unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            engine.poll_events();
            thread::sleep(Duration::from_millis(100));
        }
        assert!(screen(&engine, key).contains("Yes, delete"), "不能替用户选：{}", screen(&engine, key));
        engine.write(key, b"2\r").unwrap();
        wait_screen(&mut engine, key, "third");
        let shown = screen(&engine, key);
        assert!(shown.contains("picked:2") && shown.contains("second"), "{shown}");
    }

    /// 报告在工作、画面上却停着确认框（Claude Code 的 auto 模式拿不准、弹框问用户时这样）：认成在等用户，消息不替用户选。
    #[cfg(unix)]
    #[test]
    fn dialog_while_reported_working_waits_for_the_user() {
        let script = "stty raw -echo; printf '\\033]7501;?\\033\\\\'; head -c 9 >/dev/null; \
                      printf '\\033]7501;state=idle\\033\\\\\\033[?2004h> '; stty -raw; read -r first; \
                      printf '\\033]7501;state=working\\033\\\\\\033[2J\\033[HDo you want to proceed?\\n❯ 1. Yes, delete\\n  2. No\\n'; \
                      read -r pick; printf '\\033[2J\\033[Hpicked:%s\\n\\033]7501;state=idle\\033\\\\> ' \"$pick\"; \
                      while read -r line; do echo \"got:$line\"; done";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_for(&mut engine, "idle", |all| {
            all.iter().any(|e| matches!(&e.kind, EventKind::Status { status, .. } if status == "idle"))
        });
        engine.submit(key, "go").unwrap();
        wait_screen(&mut engine, key, "Yes, delete");
        engine.send_message(task, "second").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while engine.agent_status(key) != AgentStatus::NeedsInput {
            assert!(Instant::now() < deadline, "没认出它在等用户");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert!(screen(&engine, key).contains("Yes, delete"), "不能替用户选：{}", screen(&engine, key));
        // 手机上看得到要选什么。
        wait_for(&mut engine, "prompt", |all| {
            all.iter().any(|e| matches!(&e.kind, EventKind::Prompt { options, .. } if options.iter().any(|o| o.contains("Yes, delete"))))
        });
        engine.write(key, b"2\r").unwrap();
        wait_screen(&mut engine, key, "got:");
        let shown = screen(&engine, key);
        assert!(shown.contains("picked:2") && shown.contains("second"), "{shown}");
    }

    /// 认不出要选什么（没有编号的列表）：手机拿到画面，照着按键；画面变了、不认识的键都不按。
    #[cfg(unix)]
    #[test]
    fn keys_are_pressed_only_on_the_screen_that_was_seen() {
        let script = "stty raw -echo; printf '\\033]7501;?\\033\\\\'; head -c 9 >/dev/null; \
                      printf '\\033]7501;state=blocked:kind=question\\033\\\\Pick a color\\r\\n❯ Red\\r\\n  Blue\\r\\n'; \
                      exec perl -e '$|=1; while (sysread(STDIN,$c,1)) { printf(\"got:%d \", ord($c)) }'";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let screen = loop {
            engine.poll_events();
            if let Some(screen) = engine.waiting_screen(task).filter(|s| s.contains("Blue")) {
                break screen;
            }
            assert!(Instant::now() < deadline, "没拿到画面");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(screen.contains("Pick a color") && screen.contains("❯ Red"), "{screen}");
        let changed = |r: Result<()>| matches!(r.unwrap_err().downcast_ref(), Some(UserError::PromptChanged));
        assert!(changed(engine.press_keys(task, &["enter".into()], "an older screen")), "画面变了不按");
        assert!(changed(engine.press_keys(task, &["x".into()], &screen)), "只按认得的键");
        engine.press_keys(task, &["down".into(), "enter".into()], &screen).unwrap();
        // ↓ 是 ESC [ B，回车是 \r。
        wait_screen(&mut engine, key, "got:27 got:91 got:66 got:13");
        engine.shutdown();
    }

    #[test]
    fn own_words_do_not_look_like_a_dialog() {
        // 假 Agent：像 Claude Code 一样把用户说的话带着 ❯ 显示出来。
        let script = "stty -echo; printf '\\033[?2004h> '; read -r first; \
                      printf '\\n❯ 1. %s\\n  2. and tests\\n> ' \"$first\"; while read -r line; do echo \"got:$line\"; done";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders as CSV").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_for(&mut engine, "idle", |all| {
            all.iter().any(|e| matches!(&e.kind, EventKind::Status { status, .. } if status == "idle"))
        });
        engine.submit(key, "export").unwrap();
        wait_screen(&mut engine, key, "2. and tests");
        engine.submit(key, "next").unwrap();
        wait_screen(&mut engine, key, "got:");
        assert!(screen(&engine, key).contains("next"), "{}", screen(&engine, key));
    }

    /// 用户装在 `~/.duolo/agents/` 的插件：和内置的一样用，行为都按它的声明来。
    #[cfg(unix)]
    #[test]
    fn user_plugin_works_end_to_end() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let agent = dir.path().join("toy.sh");
        // 打印参数，然后把收到的字节按十六进制打印出来。`review` 时打印结论就退出。
        let script = "if [ \"$1\" = review ]; then echo \"[PASS] $# args\"; exit; fi; \
                      stty raw -echo; printf 'args:%s\\r\\n' \"$*\"; printf '\\033[?2004hPICK ONE\\r\\n'; \
                      exec perl -e '$|=1; while (sysread(STDIN,$c,1)) { printf \"%02x \", ord $c }'\n";
        std::fs::write(&agent, script).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
             [start]\nargs = [{agent:?}]\nprompt = \"flag\"\nprompt_flag = \"--say=\"\nresume_args = [\"--again\"]\n\
             [review]\nargs = [{agent:?}, \"review\"]\nseparator = \"--\"\n\
             [screen]\napproval = [\"pick one\"]\nbusy = []\nchoosing = []\n\
             [keys]\ninterrupt = \"\\u0003\"\nnewline = \"\\n\"\n",
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        std::fs::create_dir(dir.path().join("home/agents/bad")).unwrap();
        std::fs::write(dir.path().join("home/agents/bad/agent.toml"), "schema = 1\n").unwrap();

        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let notices = engine.take_notices();
        assert!(
            matches!(&notices[..], [UserError::AgentPluginInvalid { path, .. }] if path.contains("bad")),
            "{notices:?}"
        );

        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy.clone()), reviewer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "- list", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:--say=- list");
        wait_screen(&mut engine, key, "PICK ONE");
        assert_eq!(engine.agent_status(key), AgentStatus::NeedsInput, "按它自己的写法认状态");
        engine.interrupt(task).unwrap();
        wait_screen(&mut engine, key, "03");
        engine.newline(key).unwrap();
        wait_screen(&mut engine, key, "0a");

        engine.stop_agent(key);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:--again");

        engine.start_review(task).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        }
        let review = engine.state().task(task).unwrap().review.clone().unwrap();
        assert_eq!((review.ok, review.output.as_str()), (true, "[PASS] 3 args"), "review -- <提示词>");
        engine.close_task(task).unwrap();
    }

    /// An agent that drops the first Enter after a paste (DeepSeek Harness does while starting up): with
    /// `submit_retry` Duolo presses Enter again while the agent has not reported working since the paste, also
    /// when it reported nothing at all at the time; and no more once it has.
    #[cfg(unix)]
    #[test]
    fn a_dropped_enter_is_pressed_again() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let agent = dir.path().join("toy.pl");
        // Shows the input box without reporting anything yet (still starting); ignores the first Enter and only
        // then reports idle; sends on the next one and reports working for a moment, then done.
        let script = r#"$|=1; system("stty raw -echo"); print "\e[?2004h> ";
            my ($buf, $dropped) = ("", 0);
            while (sysread(STDIN, my $c, 1)) {
              if ($c eq "\r") { if (!$dropped++) { print "\e]7501;state=idle\e\\"; next }
                (my $t = $buf) =~ s/\e\[20[01]~//g;
                print "\e]7501;state=working\e\\\r\nSENT:$t\r\n"; select(undef, undef, undef, 0.5);
                print "\e]7501;state=done\e\\> "; $buf = ""; next }
              $buf .= $c; (my $t = $buf) =~ s/\e\[20[01]~//g; $t =~ s/\e\[?2?0?[01]?~?$//; print "\r\e[K> $t";
            }"#;
        std::fs::write(&agent, script).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"perl\"\n\
             [start]\nargs = [{agent:?}]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n\
             [keys]\nsubmit_retry = {{ every_ms = 300, for_ms = 5000 }}\n",
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        engine.submit(key, "and Excel").unwrap();
        wait_screen(&mut engine, key, "SENT:and Excel");
        // Once it went through (and the screen is quiet again), the empty input box gets no more Enters.
        wait_for(&mut engine, "the send to be settled", |_| true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !engine.live.submitting.is_empty() {
            assert!(Instant::now() < deadline, "still watching a sent message");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(screen(&engine, key).matches("SENT:").count(), 2, "{}", screen(&engine, key));
        engine.shutdown();
    }

    /// An agent whose record Duolo doesn't read: what the user sends it is recorded as it is typed, in the user's
    /// own words (before the prompt hooks), so the conversation keeps it. Agents whose record is read have it from
    /// there instead.
    #[test]
    fn what_is_typed_to_an_agent_whose_record_is_not_read_is_recorded() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        // Shows an input box (bracketed paste on), then takes whatever comes.
        let manifest = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"printf '\\\\033[?2004h> '; exec cat\"]\nprompt = \"paste\"\n\
                        [screen]\napproval = []\nbusy = []\nchoosing = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        assert!(!engine.reads_conversation(task));
        engine.start_agent(key).unwrap();
        engine.remember_transform(
            key,
            "and Excel",
            Some(duolo_core::PromptTransform { sent: "and Excel, please".into(), plugins: vec!["polite".into()] }),
        );
        engine.submit(key, "and Excel, please").unwrap();
        let said = |events: &[TaskEvent]| {
            events
                .iter()
                .filter_map(|e| match &e.kind {
                    EventKind::Message { speaker: Speaker::User, text, transform, .. } => {
                        Some((text.clone(), transform.as_ref().map(|t| t.sent.clone())))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        // The request, typed in as it starts, and the message.
        let events = wait_for(&mut engine, "the message", |all| said(all).len() == 2);
        assert_eq!(
            said(&events),
            vec![("Export orders".to_string(), None), ("and Excel".to_string(), Some("and Excel, please".to_string()))]
        );
        engine.shutdown();
    }

    /// A task made but not started yet, sent its own request (`duolo send` to start it), gets it once: with the start.
    #[test]
    fn a_request_sent_to_a_task_not_started_goes_once() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.send_message(task, "Export orders").unwrap();
        assert!(engine.is_running(key));
        assert!(engine.queued_texts(key).is_none_or(|q| q.is_empty()), "{:?}", engine.queued_texts(key));
        engine.shutdown();
    }

    /// A rewritten message that didn't go is forgotten: the same words sent later aren't taken for it.
    #[test]
    fn a_rewrite_that_did_not_go_is_forgotten() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "x").unwrap();
        let key = engine.writer_key(task).unwrap();
        let polite =
            || Some(duolo_core::PromptTransform { sent: "and Excel, please".into(), plugins: vec!["polite".into()] });
        let failed = engine.send_transformed(key, "and Excel", polite(), |_, _| Err(anyhow::anyhow!("gone")));
        assert!(failed.is_err());
        assert!(engine.live.rewrites.get(&key).is_none_or(|q| q.is_empty()));
        engine.send_transformed(key, "and Excel", polite(), |_, _| Ok(())).unwrap();
        assert_eq!(engine.live.rewrites.get(&key).map(|q| q.len()), Some(1));
        // A blank task's first message kept as its request, its agent not started: the rewrite goes with it later.
        let kept = engine.send_transformed(key, "and Excel", polite(), |engine, sent| {
            engine.update(|state| {
                state.task_mut(task).and_then(|t| t.agent_mut(key.agent)).unwrap().prompt = Some(sent.to_string());
                Ok(())
            })?;
            Err(anyhow::anyhow!("cannot start"))
        });
        assert!(kept.is_err());
        assert_eq!(engine.live.rewrites.get(&key).map(|q| q.len()), Some(2));
    }

    /// The request given as an argument to an agent whose record Duolo doesn't read is in the conversation, once.
    #[test]
    fn a_request_given_as_an_argument_to_an_agent_whose_record_is_not_read_is_recorded() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
                        [start]\nargs = [\"-c\", \"exec cat\", \"toy\"]\nprompt = \"argument\"\n\
                        [screen]\napproval = []\nbusy = []\nchoosing = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let said = |events: &[TaskEvent]| {
            events
                .iter()
                .filter_map(|e| match &e.kind {
                    EventKind::Message { speaker: Speaker::User, text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let events = wait_for(&mut engine, "the request", |all| !said(all).is_empty());
        thread::sleep(Duration::from_millis(300));
        let events = [events, engine.poll_events()].concat();
        assert_eq!(said(&events), vec!["Export orders".to_string()]);
        engine.shutdown();
    }

    /// Started again without an option it didn't know, an agent whose record Duolo doesn't read has its request in
    /// the conversation once.
    #[test]
    fn a_request_given_again_after_a_refused_option_is_recorded_once() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let script =
            "case \"$*\" in *--session-id*) echo \"error: unknown option '--session-id'\"; exit 1;; esac; exec cat";
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", {}, \"toy\"]\nsession_id_args = [\"--session-id\", \"{{session}}\"]\n\
             prompt = \"argument\"\n[screen]\napproval = []\nbusy = []\nchoosing = []\n",
            serde_json::to_string(script).unwrap()
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while engine.retry_failed_resumes().is_empty() {
            assert!(Instant::now() < deadline, "not started again");
            thread::sleep(Duration::from_millis(100));
        }
        assert!(engine.refuses(Some(&toy), "--session-id"));
        thread::sleep(Duration::from_millis(300));
        let said: Vec<String> = engine
            .events_since(task, 0)
            .unwrap()
            .into_iter()
            .filter_map(|e| match e.kind {
                EventKind::Message { speaker: Speaker::User, text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(said, vec!["Export orders".to_string()]);
        engine.shutdown();
    }

    /// A reviewer's read-only mode set through the environment (`review_env`) wins over the user's own variables
    /// for that agent, which are meant for the writer.
    #[test]
    fn a_reviewer_keeps_its_read_only_environment() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", \"echo MODE=$MODE; cat\", \"toy\"]\nreview_env = { MODE = \"read-only\" }\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n";
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let settings = r#"{"permission": "own", "agent_env": {"toy": {"MODE": "danger-full-access"}}}"#;
        std::fs::write(dir.path().join("home/settings.json"), settings).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy.clone()), reviewer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let writer = engine.writer_key(task).unwrap();
        engine.start_agent(writer).unwrap();
        wait_screen(&mut engine, writer, "MODE=danger-full-access");
        let reviewer = engine.start_reviewer(task).unwrap();
        wait_screen(&mut engine, reviewer, "MODE=read-only");
        engine.shutdown();
    }

    /// An engine with the agent `scribe`, run as `sh -c <script> x <prompt>` in a terminal, and a task to review.
    fn scribe(script: &str) -> (tempfile::TempDir, Engine, duolo_core::TaskId) {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/scribe");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"scribe\"\nname = \"Scribe\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", {script:?}, \"x\"]\nprompt = \"argument\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n"
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        engine.set_reviewer(task, duolo_core::AgentKind("scribe".into())).unwrap();
        (dir, engine, task)
    }

    fn reviewed(engine: &mut Engine, task: duolo_core::TaskId) -> duolo_core::Review {
        engine.start_review(task).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "the review did not finish: {:?}", engine.state().task(task));
            std::thread::sleep(Duration::from_millis(50));
        }
        engine.state().task(task).unwrap().review.clone().unwrap()
    }

    /// An agent without a review command or a chat mode reviews in a terminal of its own, in the copy, and leaves its
    /// conclusion in a file there. It is told not to change anything, can't push, and what it changed anyway is
    /// reported; a conclusion file that came with the code under review is no conclusion.
    #[test]
    fn an_agent_without_a_review_command_reviews_in_a_hidden_terminal() {
        // Says that it found the changes, the rules and where to conclude, and changes the code under review.
        let script = "test -s DUOLO_REVIEW.md || exit 1; case \"$1\" in *DUOLO_CONCLUSION.md*) ;; *) exit 2;; esac; \
                      case \"$1\" in *'must not change anything'*) ;; *) exit 3;; esac; \
                      test \"$GIT_ALLOW_PROTOCOL\" = file || exit 4; \
                      end=$(printf %s \"$1\" | grep -o '\\[END OF REVIEW [0-9a-f]*\\]'); test -n \"$end\" || exit 5; \
                      echo changed > changed.txt; \
                      printf '[ISSUES 1] 1 P0\\n1. [P0] a.rs:1 — Breaks\\n%s\\n' \"$end\" > DUOLO_CONCLUSION.md; cat";
        let (_dir, mut engine, task) = scribe(script);
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        std::fs::write(worktree.join("DUOLO_CONCLUSION.md"), "[OK] Planted\n[END OF REVIEW]\n").unwrap();
        let review = reviewed(&mut engine, task);
        assert!(review.ok, "{}", review.output);
        assert_eq!(review.output, "[ISSUES 1] 1 P0\n1. [P0] a.rs:1 — Breaks");
        assert_eq!(review.findings.len(), 1);
        assert!(!worktree.join("changed.txt").exists(), "only the copy changed");
        assert_eq!(review.overstepped.len(), 1, "{:?}", review.overstepped);
        assert!(review.overstepped[0].contains("changed.txt"), "{:?}", review.overstepped);
        engine.shutdown();
    }

    /// A `[review]` without a read-only mode (`may_write`) is told not to change anything and can't push, and what it
    /// changed is reported; a read-only one gets neither the rules nor the check.
    #[test]
    fn a_review_command_that_may_write_is_told_and_checked() {
        let script = "case \"$1\" in *'must not change anything'*) ;; *) echo '[OK] no rules'; exit 0;; esac; \
                      test \"$GIT_ALLOW_PROTOCOL\" = file || exit 4; echo changed > changed.txt; echo '[OK] Fine'";
        for may_write in [true, false] {
            let (dir, engine, project) = engine("cat");
            drop(engine);
            let plugin = dir.path().join("home/agents/loose");
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = format!(
                "schema = 1\nid = \"loose\"\nname = \"Loose\"\ncommand = \"sh\"\n\
                 [review]\nargs = [\"-c\", {script:?}, \"x\"]\nmay_write = {may_write}\n"
            );
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
            let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
            let task = engine.create_task(&project, "Export orders").unwrap();
            engine.set_reviewer(task, duolo_core::AgentKind("loose".into())).unwrap();
            let review = reviewed(&mut engine, task);
            assert!(review.ok, "{}", review.output);
            if may_write {
                assert_eq!(review.output, "[OK] Fine");
                assert!(review.overstepped.iter().any(|o| o.contains("changed.txt")), "{:?}", review.overstepped);
            } else {
                assert_eq!(review.output, "[OK] no rules");
                assert!(review.overstepped.is_empty(), "{:?}", review.overstepped);
            }
            engine.shutdown();
        }
    }

    /// One that answers on its screen instead of writing its conclusion isn't waited for until the review times out.
    #[test]
    fn a_hidden_reviewer_that_goes_quiet_without_a_conclusion_fails() {
        let (_dir, mut engine, task) = scribe("echo 'Looks fine to me'; cat");
        let review = reviewed(&mut engine, task);
        assert!(!review.ok);
        assert!(review.output.contains("Looks fine to me"), "{}", review.output);
        assert!(review.overstepped.is_empty(), "{:?}", review.overstepped);
        engine.shutdown();
    }

    /// One that starts on a choice, shown with the cursor it declares, gets neither the prompt nor an Enter, which
    /// would pick an option for it: as for a message sent for the user (`Engine::submit`).
    #[test]
    fn a_hidden_reviewer_on_a_choice_is_not_answered() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let answered = dir.path().join("answered");
        let script = format!(
            "printf '\\033[?2004hTrust this folder?\\n\\342\\227\\217 1. Yes\\n  2. No\\n'; read a; touch {}; cat",
            answered.display()
        );
        let plugin = dir.path().join("home/agents/asker");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"asker\"\nname = \"Asker\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", {script:?}, \"x\"]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\ncursor = [\"\u{25cf}\"]\n"
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        engine.set_reviewer(task, duolo_core::AgentKind("asker".into())).unwrap();
        let review = reviewed(&mut engine, task);
        assert!(!review.ok, "{}", review.output);
        assert!(review.output.ends_with(&duolo_core::t("review.askedNobody")), "{}", review.output);
        assert!(!answered.exists(), "nothing was typed into the choice");
        engine.shutdown();
    }

    /// One that wrote its conclusion but got the last line wrong, then sits at its prompt: what it wrote is taken.
    #[test]
    fn a_hidden_reviewer_that_goes_quiet_after_writing_is_taken() {
        let (_dir, mut engine, task) = scribe("printf '[PASS] Fine\\n`[END]`\\n' > DUOLO_CONCLUSION.md; cat");
        let review = reviewed(&mut engine, task);
        assert!(review.ok, "{}", review.output);
        assert_eq!(review.verdict(), duolo_core::Verdict::Pass, "{}", review.output);
        engine.shutdown();
    }

    /// One that wrote its whole conclusion, last line and all, and then exited with an error: the conclusion is taken.
    #[test]
    fn a_hidden_reviewer_that_fails_after_concluding_is_taken() {
        let script = "end=$(printf %s \"$1\" | grep -o '\\[END OF REVIEW [0-9a-f]*\\]'); \
                      printf '[PASS] Fine\\n%s\\n' \"$end\" > DUOLO_CONCLUSION.md; exit 1";
        let (_dir, mut engine, task) = scribe(script);
        let review = reviewed(&mut engine, task);
        assert!(review.ok, "{}", review.output);
        assert_eq!(review.output, "[PASS] Fine");
        engine.shutdown();
    }

    /// One that failed partway, with part of its conclusion written and no last line, failed: half a review is none.
    #[test]
    fn a_hidden_reviewer_that_fails_after_writing_part_fails() {
        let (_dir, mut engine, task) = scribe("printf '[PASS] Fine\\n' > DUOLO_CONCLUSION.md; exit 1");
        let review = reviewed(&mut engine, task);
        assert!(!review.ok, "{}", review.output);
        engine.shutdown();
    }

    /// One that reads its input slowly gets Enter once the whole prompt has reached it, not along with the end of it,
    /// where it would be part of the paste: as for `Engine::submit` (`a_delayed_enter_waits_for_a_slow_paste`), with
    /// a prompt too big for the terminal to hold.
    #[cfg(unix)]
    #[test]
    fn a_hidden_reviewer_that_reads_slowly_gets_its_enter_on_its_own() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let agent = dir.path().join("slow.pl");
        // Enter read along with text is a new line ("|"); on its own, it sends what was typed: the prompt, from which
        // it takes the conclusion's last line.
        let script = r#"$|=1; system("stty raw -echo"); print "\e[?2004h> "; my $buf = "";
            while (sysread(STDIN, my $chunk, 4096)) {
              select(undef, undef, undef, 0.01);
              my $typed = 0;
              for my $c (split //, $chunk) {
                if ($c eq "\r") { if ($typed) { $buf .= "|"; next }
                  if ($buf !~ /\|/ && $buf =~ /(\[END OF REVIEW [0-9a-f]+\])/) {
                    open(my $f, ">", "DUOLO_CONCLUSION.md"); print $f "[PASS] Fine\n$1\n"; close $f }
                  print "\r\nSENT\r\n> "; $buf = ""; next }
                $typed = 1; $buf .= $c;
              }
              print "\r\e[K> " . length($buf);
            }"#;
        std::fs::write(&agent, script).unwrap();
        let plugin = dir.path().join("home/agents/slow");
        std::fs::create_dir_all(&plugin).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"slow\"\nname = \"Slow\"\ncommand = \"perl\"\n\
             [start]\nargs = [{agent:?}]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n"
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        engine.set_reviewer(task, duolo_core::AgentKind("slow".into())).unwrap();
        engine.start_review_with(task, None, Some("x".repeat(200_000))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while engine.poll_reviews().is_empty() {
            assert!(Instant::now() < deadline, "the review did not finish");
            std::thread::sleep(Duration::from_millis(50));
        }
        let review = engine.state().task(task).unwrap().review.clone().unwrap();
        assert!(review.ok, "{}", review.output);
        assert_eq!(review.verdict(), duolo_core::Verdict::Pass, "{}", review.output);
        engine.shutdown();
    }

    /// Reviewing in the terminal needs a read-only way to start. The agent becomes the task's reviewer only when its
    /// background review is read-only too (`reader`'s `[review]`): `toy` would review in a hidden terminal there.
    #[test]
    fn terminal_reviewers_need_a_read_only_start() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let read_only = "review_env = { MODE = \"read-only\" }\n";
        let reader = format!("{read_only}[review]\nargs = [\"-c\", \"cat\", \"x\"]\n");
        for (id, start) in [("toy", read_only.to_string()), ("loose", String::new()), ("reader", reader)] {
            let plugin = dir.path().join("home/agents").join(id);
            std::fs::create_dir_all(&plugin).unwrap();
            let manifest = format!(
                "schema = 1\nid = \"{id}\"\nname = \"{id}\"\ncommand = \"sh\"\n\
                 [start]\nargs = [\"-c\", \"echo MODE=$MODE; cat\", \"x\"]\n{start}\
                 [screen]\napproval = []\nbusy = []\nchoosing = []\n"
            );
            std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        }
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        let err = engine.start_reviewer_with(task, duolo_core::AgentKind("loose".into())).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::ReviewNotConfigured));
        let before = engine.reviewer_of(task).unwrap();
        let key = engine.start_reviewer_with(task, duolo_core::AgentKind("toy".into())).unwrap();
        wait_screen(&mut engine, key, "MODE=read-only");
        assert_eq!(engine.reviewer_of(task).unwrap(), before);
        let key = engine.start_reviewer_with(task, duolo_core::AgentKind("reader".into())).unwrap();
        wait_screen(&mut engine, key, "MODE=read-only");
        assert_eq!(engine.reviewer_of(task).unwrap().0, "reader");
        engine.shutdown();
    }

    /// A Perl agent that takes an Enter arriving in the same read as typed text as a new line (`|`) and one that
    /// arrives on its own as sending (`SENT:`), like CodeBuddy Code; it pauses `read_delay` seconds before each
    /// read (a slow reader). Declared with `submit_delay_ms = 400`, started on a task. (By what arrives together, not by the time between reads: a slow reader would see
    /// everything late.)
    #[cfg(unix)]
    fn delayed_enter_agent(read_delay: f64) -> (tempfile::TempDir, Engine, AgentKey) {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let agent = dir.path().join("toy.pl");
        let script = r#"$|=1; system("stty raw -echo"); print "\e[?2004h> "; my $buf = "";
            my $pause = $ARGV[0];
            while (sysread(STDIN, my $chunk, 4096)) {
              select(undef, undef, undef, $pause) if $pause > 0;
              my $typed = 0;
              for my $c (split //, $chunk) {
                if ($c eq "\r") { if ($typed) { $buf .= "|"; next } (my $t = $buf) =~ s/\e\[20[01]~//g;
                  print "\r\nSENT:$t\r\n"; $buf = ""; next }
                $typed = 1; $buf .= $c;
              }
              (my $t = $buf) =~ s/\e\[20[01]~//g;
              $t = "[Pasted text #1: 1 lines]" if length($t) > 1024;
              print "\r\e[K> $t";
            }"#;
        std::fs::write(&agent, script).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"perl\"\n\
             [start]\nargs = [{agent:?}, \"{read_delay}\"]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n\
             [keys]\nsubmit_delay_ms = 400\n",
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        (dir, engine, key)
    }

    /// Waits until no send is being watched.
    #[cfg(unix)]
    fn settle_sends(engine: &mut Engine) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while !engine.live.submitting.is_empty() {
            assert!(Instant::now() < deadline, "a send is still watched");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// A choice that shows after the input box was ready, in another language and with the agent's own cursor
    /// (Gemini CLI's dot): a message waits instead of its Enter answering it.
    #[cfg(unix)]
    #[test]
    fn a_choice_after_the_input_box_holds_messages_back() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let script =
            "printf '> '; sleep 3; printf '\\r\\n应用这个修改吗？\\r\\n● 1. 允许\\r\\n   一次\\r\\n  2. 拒绝\\r\\n   并说明\\r\\n\
             用 ↑↓ 选择，\\r\\n回车确认，\\r\\nEsc 取消\\r\\n'; cat";
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"sh\"\n\
             [start]\nargs = [\"-c\", {script:?}, \"toy\"]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\ncursor = [\"●\"]\n"
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        wait_screen(&mut engine, key, "Esc 取消");
        engine.submit(key, "and Excel").unwrap();
        assert_eq!(engine.queued_texts(key), Some(vec!["and Excel".to_string()]));
        assert!(!screen(&engine, key).contains("and Excel"), "not typed into the choice");
        engine.shutdown();
    }

    /// The user edits the input box while Duolo waits to press Enter, by typing more or by pasting other text
    /// over it (from the terminal, the desktop or dictation), or by adding a new line: nothing is pressed for them,
    /// and the next queued message waits until they send their draft, then goes on its own.
    #[cfg(unix)]
    #[test]
    fn the_users_draft_is_theirs_and_holds_the_queue() {
        for edit in ["typed", "pasted", "a new line"] {
            let (_dir, mut engine, key) = delayed_enter_agent(0.0);
            engine.start_agent(key).unwrap();
            wait_screen(&mut engine, key, "SENT:Export orders");
            settle_sends(&mut engine);
            engine.submit(key, "and Excel").unwrap();
            engine.submit(key, "and PDF").unwrap();
            match edit {
                "typed" => engine.write(key, b" more").unwrap(),
                "pasted" => engine.paste(key, "other\ntext", false).unwrap(),
                // The new-line key ends with a carriage return too (Shift+Enter): still editing, not sending.
                _ => {
                    engine.write(key, b" more").unwrap();
                    engine.newline(key).unwrap();
                }
            }
            for _ in 0..40 {
                engine.poll_events();
                thread::sleep(Duration::from_millis(50));
            }
            let shown = screen(&engine, key);
            assert!(!shown.contains("SENT:and"), "{edit}: nothing sent for them: {shown}");
            assert_eq!(engine.queued_texts(key), Some(vec!["and PDF".to_string()]));
            engine.write(key, b"\r").unwrap();
            wait_screen(&mut engine, key, "SENT:and PDF");
            let shown = screen(&engine, key);
            let sent: Vec<&str> = shown.lines().filter(|l| l.starts_with("SENT:")).collect();
            assert_eq!(sent.len(), 3, "{edit}: their draft, then the queued one on its own: {shown}");
            assert!(sent[1].starts_with("SENT:and Excel") && sent[2] == "SENT:and PDF", "{edit}: {shown}");
            engine.shutdown();
        }
    }

    /// The terminal's own answers to the agent (where the cursor is) pass through the same way as typing: they are
    /// not the user's editing, so the pending Enter is still pressed.
    #[cfg(unix)]
    #[test]
    fn terminal_answers_are_not_editing() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        engine.submit(key, "and Excel").unwrap();
        engine.write(key, b"\x1b[5;1R").unwrap();
        wait_screen(&mut engine, key, "SENT:and Excel");
        assert!(engine.live.held.is_empty());
        engine.shutdown();
    }

    #[test]
    fn what_keystrokes_do_to_the_input_box() {
        let newline = b"\x1b\r";
        assert_eq!(keystrokes(b"\r", newline), Keystrokes::Send);
        assert_eq!(keystrokes(b"fix it\r", newline), Keystrokes::Send);
        assert_eq!(keystrokes(b"\x1b\r", newline), Keystrokes::Edit, "Shift+Enter");
        assert_eq!(keystrokes(b"a", newline), Keystrokes::Edit);
        assert_eq!(keystrokes(b"\x7f", newline), Keystrokes::Edit);
        assert_eq!(keystrokes(b"\x1b[200~text\x1b[201~", newline), Keystrokes::Edit);
        assert_eq!(keystrokes(b"\x03", newline), Keystrokes::Clear);
        assert_eq!(keystrokes(b"\x15", newline), Keystrokes::Edit, "text after the cursor stays");
        assert_eq!(keystrokes(b"\x1b[12;5R", newline), Keystrokes::Other, "where the cursor is");
        assert_eq!(keystrokes(b"\x1b[D", newline), Keystrokes::Other, "Left");
        assert_eq!(keystrokes(b"\x1b[A", newline), Keystrokes::Edit, "Up brings an earlier message");
        assert_eq!(keystrokes(b"\x1bOB", newline), Keystrokes::Edit, "Down in application mode");
        assert_eq!(keystrokes(b"\x1bOq", newline), Keystrokes::Edit, "1 on the keypad");
        assert_eq!(keystrokes(b"\x1b[I", newline), Keystrokes::Other, "focus");
        assert_eq!(keystrokes(b"\x1b[1;5C", newline), Keystrokes::Other, "Ctrl+Right");
        assert_eq!(keystrokes(b"\x1bOH", newline), Keystrokes::Other, "Home in application mode");
        assert_eq!(keystrokes(b"\x1b[5~", newline), Keystrokes::Other, "Page Up");
        assert_eq!(keystrokes(b"\x1b[<64;10;5M\x1b[<64;10;5M", newline), Keystrokes::Other, "the wheel");
        assert_eq!(keystrokes(b"\x1b]11;rgb:0000/0000/0000\x1b\\", newline), Keystrokes::Other, "a color answer");
        assert_eq!(keystrokes(b"\x1b[?1;2c", newline), Keystrokes::Other, "device attributes");
        assert_eq!(keystrokes(b"\x1b", newline), Keystrokes::Other, "Esc");
        assert_eq!(keystrokes(b"\x1b[3~", newline), Keystrokes::Edit, "Delete");
        assert_eq!(keystrokes(b"\x1b\x7f", newline), Keystrokes::Edit, "Alt+Backspace");
        assert_eq!(keystrokes(b"\x1bd", newline), Keystrokes::Edit, "Alt+D");
        assert_eq!(keystrokes(b"\x1b[Ca", newline), Keystrokes::Edit, "a key after an arrow");
        assert_eq!(keystrokes(b"\x1b[99;1u", newline), Keystrokes::Edit, "a key not known");
    }

    /// Two tasks run in one folder (here through a link to it): a session the other one has is not claimed, also
    /// when another process (the terminal UI next to the desktop) saved it a moment ago.
    #[cfg(unix)]
    #[test]
    fn a_session_of_another_task_in_the_same_folder_is_not_claimed() {
        let (dir, mut engine, project) = engine("cat");
        let a = engine.create_task(&project, "Export orders").unwrap();
        let b = engine.create_task(&project, "Import orders").unwrap();
        let (mine, theirs) = (engine.writer_key(a).unwrap(), engine.writer_key(b).unwrap());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&engine.state().task(a).unwrap().worktree, &link).unwrap();
        engine
            .update(|state| {
                state.task_mut(b).unwrap().worktree = link.clone();
                state.task_mut(b).unwrap().agent_mut(theirs.agent).unwrap().session = Some("s-1".into());
                Ok(())
            })
            .unwrap();
        engine.remember_sessions(vec![(mine, "s-1".into())]);
        let session = |e: &Engine| e.state().task(a).unwrap().agent(mine.agent).unwrap().session.clone();
        assert_eq!(session(&engine), None, "theirs");

        let mut other = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        other
            .update(|state| {
                state.task_mut(b).unwrap().agent_mut(theirs.agent).unwrap().session = Some("s-2".into());
                Ok(())
            })
            .unwrap();
        engine.remember_sessions(vec![(mine, "s-2".into())]);
        assert_eq!(session(&engine), None, "saved by the other process first");
        engine.remember_sessions(vec![(mine, "s-3".into())]);
        assert_eq!(session(&engine).as_deref(), Some("s-3"));
        other.shutdown();
        engine.shutdown();
    }

    /// The writer is switched with its message pasted and its Enter still due: that message was not sent, so it
    /// goes first to the agent taking over, before the queued ones. One whose Enter was pressed is not resent.
    #[test]
    fn a_message_not_entered_yet_goes_to_the_next_writer() {
        let (_dir, mut engine, project) = engine("cat");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        let next = AgentKey { task, agent: key.agent + 1 };
        let pasted = Submitting::new("add a header", None, Duration::from_millis(300), None, 0);
        engine.live.submitting.insert(key, pasted);
        engine.live.pending.insert(key, vec!["and a footer".into()]);
        engine.hand_over(key, Some(next));
        assert_eq!(engine.queued_texts(next), Some(vec!["add a header".to_string(), "and a footer".into()]));
        assert!(!engine.live.submitting.contains_key(&key));

        let entered = Submitting::new("sent maybe", None, Duration::ZERO, None, 0);
        engine.live.submitting.insert(key, entered);
        engine.hand_over(key, Some(next));
        assert_eq!(engine.live.pending.get(&next).map(Vec::len), Some(2), "not sent twice");

        // A dialog came up before its Enter: left to the user, then the writer is switched.
        engine.live.pending.remove(&next);
        let pasted = Submitting::new("add a header", None, Duration::from_millis(300), None, 0);
        engine.live.submitting.insert(key, pasted);
        engine.hold_mine(key);
        engine.hand_over(key, Some(next));
        assert_eq!(engine.queued_texts(next), Some(vec!["add a header".to_string()]));
        engine.shutdown();
    }

    /// A big paste that the agent reads slowly: its Enter is due a moment after the paste has been written, not
    /// after it was handed over, or it would arrive with the end of the paste as a new line.
    #[cfg(unix)]
    #[test]
    fn a_delayed_enter_waits_for_a_slow_paste() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.01);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        engine.submit(key, "x".repeat(200_000)).unwrap();
        engine.submit(key, "and PDF").unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !screen(&engine, key).contains("SENT:and PDF") {
            assert!(Instant::now() < deadline, "{}", screen(&engine, key));
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        let shown = screen(&engine, key);
        assert!(!shown.contains('|'), "no Enter became a new line: {shown}");
        assert!(shown.lines().any(|l| l == "SENT:and PDF"), "on its own: {shown}");
        engine.shutdown();
    }

    /// A message pasted whose Enter is not due yet when the agent is restarted (another permission, another
    /// mode): it was not sent, so the new process gets it.
    #[cfg(unix)]
    #[test]
    fn a_message_not_entered_yet_goes_to_the_restarted_agent() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        engine.submit(key, "and Excel").unwrap();
        engine.relaunch(key).unwrap();
        wait_screen(&mut engine, key, "SENT:and Excel");
        engine.shutdown();
    }

    /// An agent that keeps dropping Enter for a while after starting (it reports idle): once the time to press
    /// again is up, the message is left to the user and the next one waits instead of joining it; after the user
    /// sends it, the next goes on its own.
    #[cfg(unix)]
    #[test]
    fn a_message_whose_enter_is_never_taken_is_left_to_the_user() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let plugin = dir.path().join("home/agents/toy");
        std::fs::create_dir_all(&plugin).unwrap();
        let agent = dir.path().join("toy.pl");
        // Drops every Enter for the first 2.5 seconds.
        let script = r#"$|=1; system("stty raw -echo"); print "\e[?2004h\e]7501;state=idle\e\\> ";
            my ($buf, $start) = ("", time);
            while (sysread(STDIN, my $c, 1)) {
              if ($c eq "\r") { next if time - $start < 3; (my $t = $buf) =~ s/\e\[20[01]~//g;
                print "\e]7501;state=working\e\\\r\nSENT:$t\r\n"; select(undef, undef, undef, 0.3);
                print "\e]7501;state=done\e\\> "; $buf = ""; next }
              $buf .= $c; (my $t = $buf) =~ s/\e\[20[01]~//g; $t =~ s/\e\[?2?0?[01]?~?$//; print "\r\e[K> $t";
            }"#;
        std::fs::write(&agent, script).unwrap();
        let manifest = format!(
            "schema = 1\nid = \"toy\"\nname = \"Toy\"\ncommand = \"perl\"\n\
             [start]\nargs = [{agent:?}]\nprompt = \"paste\"\n\
             [screen]\napproval = []\nbusy = []\nchoosing = []\n\
             [keys]\nsubmit_retry = {{ every_ms = 200, for_ms = 800 }}\n",
        );
        std::fs::write(plugin.join("agent.toml"), manifest).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        let toy = duolo_core::AgentKind("toy".into());
        let opts = crate::TaskOptions { writer: Some(toy), ..Default::default() };
        let task = engine.create_task_with(&project, "", &opts).unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while !engine.live.settled.contains(&key) {
            assert!(Instant::now() < deadline, "never ready");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.submit(key, "Export orders").unwrap();
        engine.submit(key, "and PDF").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !engine.live.held.contains_key(&key) {
            assert!(Instant::now() < deadline, "not left to the user");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        thread::sleep(Duration::from_secs(3));
        for _ in 0..10 {
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert!(!screen(&engine, key).contains("SENT:"), "{}", screen(&engine, key));
        assert_eq!(engine.live.pending[&key], ["and PDF"]);
        engine.write(key, b"\r").unwrap();
        wait_screen(&mut engine, key, "SENT:and PDF");
        let shown = screen(&engine, key);
        let sent: Vec<&str> = shown.lines().filter(|l| l.starts_with("SENT:")).collect();
        assert_eq!(sent, ["SENT:Export orders", "SENT:and PDF"], "{shown}");
        engine.shutdown();
    }

    /// A single line of 1025 characters, shown as a paste placeholder (as CodeBuddy Code does): its Enter is
    /// pressed, and the next message goes on its own.
    #[cfg(unix)]
    #[test]
    fn a_long_line_shown_as_a_placeholder_is_sent() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        settle_sends(&mut engine);
        let long = "x".repeat(1025);
        engine.submit(key, &long).unwrap();
        engine.submit(key, "and PDF").unwrap();
        wait_screen(&mut engine, key, "SENT:and PDF");
        let shown = screen(&engine, key);
        assert!(!shown.contains("|"), "{shown}");
        assert!(shown.lines().any(|l| l == "SENT:and PDF"), "on its own: {shown}");
        engine.shutdown();
    }

    /// An agent that takes an Enter arriving with the paste as a new line (CodeBuddy Code): with `submit_delay_ms`
    /// Duolo presses it a moment later, and a message sent meanwhile waits instead of joining the first one.
    /// Unix only, like the other tests with a Perl agent in raw mode: under Windows' ConPTY its reads do not show
    /// when the input arrived.
    #[cfg(unix)]
    #[test]
    fn a_delayed_enter_sends_the_message() {
        let (_dir, mut engine, key) = delayed_enter_agent(0.0);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "SENT:Export orders");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !engine.live.submitting.is_empty() {
            assert!(Instant::now() < deadline, "the first Enter was not pressed");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        engine.submit(key, "and Excel").unwrap();
        engine.submit(key, "and PDF").unwrap();
        engine.submit(key, "and CSV").unwrap();
        wait_screen(&mut engine, key, "SENT:and CSV");
        // Between two polls: the last send is done (nothing watched) while two messages still wait. A new one
        // goes behind them instead of straight into the input box.
        engine.live.pending.insert(key, vec!["and JSON".into(), "and YAML".into()]);
        engine.submit(key, "and XML").unwrap();
        assert_eq!(engine.live.pending[&key], ["and JSON", "and YAML", "and XML"]);
        wait_screen(&mut engine, key, "SENT:and XML");
        let shown = screen(&engine, key);
        let sent: Vec<&str> = shown.lines().filter(|l| l.starts_with("SENT:")).collect();
        assert_eq!(
            sent,
            [
                "SENT:Export orders",
                "SENT:and Excel",
                "SENT:and PDF",
                "SENT:and CSV",
                "SENT:and JSON",
                "SENT:and YAML",
                "SENT:and XML"
            ],
            "{shown}"
        );
        assert!(!shown.contains('|'), "no Enter became a new line: {shown}");
        engine.shutdown();
    }

    /// The task's folder is trusted before the agent starts; once the task is closed and the folder removed, its
    /// record goes too. The user's other settings stay.
    #[test]
    fn trusts_the_task_folder_while_it_exists() {
        let (dir, mut engine, project) = engine("cat");
        let home = dir.path().join("user-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".claude.json"), r#"{"numStartups": 1}"#).unwrap();
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let worktree = plain(engine.state().task(task).unwrap().worktree.canonicalize().unwrap());
        let read = || {
            serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(home.join(".claude.json")).unwrap())
                .unwrap()
        };
        // Claude Code files Windows folders with forward slashes.
        let entry = worktree.display().to_string();
        let entry = if cfg!(windows) { entry.replace('\\', "/") } else { entry };
        assert_eq!(read()["projects"][&entry]["hasTrustDialogAccepted"], true);
        assert_eq!(read()["numStartups"], 1);
        assert!(engine.launch_env.contains_key(&key));
        engine.close_task(task).unwrap();
        assert!(read()["projects"].get(&entry).is_none(), "trust is removed when the task is closed");
        assert!(engine.launch_env.is_empty(), "its agents' environments are not kept");
    }

    /// 钩子：设置文件随启动交给它；它在钩子里说的会话编号以此为准，请求授权记成事件。
    #[cfg(unix)]
    #[test]
    fn hook_events_are_picked_up() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        // 假的钩子程序：和 Duolo 的 `__hook` 一样，把标准输入写成事件目录里的一个文件。
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n",
        )
        .unwrap();
        // 假 Agent：打印参数，然后像 Claude 一样运行两个钩子。
        let script = format!(
            "echo \"args:$*\"; \
             printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"zz-1\"}}' | sh {hook} 1; \
             printf '%s' '{{\"hook_event_name\":\"PermissionRequest\",\"tool_name\":\"Bash\",\"tool_input\":{{\"command\":\"pnpm test\"}}}}' | sh {hook} 2; \
             cat",
            hook = hook.display()
        );
        let config = format!(
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
        );
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        // 环境检查问过版本；钩子命令交给假的钩子程序（真的是 Duolo 自己）。
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");
        engine.set_hook_program(hook.clone());

        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:--settings ");
        let settings_file =
            screen(&engine, key).split("--settings ").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
        let settings: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_file).unwrap()).unwrap();
        assert!(settings["hooks"]["SessionStart"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .ends_with("hook.sh\" __hook"));
        let events = wait_for(&mut engine, "approval", |events| {
            events.iter().any(|e| matches!(&e.kind, EventKind::Approval { tool, target, .. } if tool == "Bash" && target == "pnpm test"))
        });
        assert!(!events.is_empty());
        assert_eq!(engine.state().task(task).unwrap().agents[0].session.as_deref(), Some("zz-1"));
        engine.close_task(task).unwrap();
        assert!(!std::path::Path::new(&settings_file).exists(), "关任务时清掉");
    }

    /// 额度用完（钩子报的 StopFailure）：换下一个账号，接着同一次会话启动，让它继续；之后新启动的也用这个账号。
    #[cfg(unix)]
    #[test]
    fn switches_account_when_usage_runs_out() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n",
        )
        .unwrap();
        // 在 Duolo 里添加过的另一个账号。
        let second = dir.path().join("home/accounts/claude/000000000000001");
        std::fs::create_dir_all(&second).unwrap();
        // 用默认账号时：说了会话编号就报额度用完。换到另一个账号（CLAUDE_CONFIG_DIR 指向它）就正常运行。
        let script = format!(
            "echo \"args:$* home:${{CLAUDE_CONFIG_DIR:-none}}\"; \
             if [ \"$CLAUDE_CONFIG_DIR\" != {second:?} ]; then \
               printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"zz-1\"}}' | sh {hook} 1; \
               printf '%s' '{{\"hook_event_name\":\"StopFailure\",\"error\":\"rate_limit\"}}' | sh {hook} 2; \
             fi; cat",
            hook = hook.display(),
            second = second.display().to_string()
        );
        let config = format!(
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
        );
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");
        engine.set_hook_program(hook.clone());
        let claude = duolo_core::AgentKind("claude".into());
        assert_eq!(engine.accounts_of(&claude).unwrap().len(), 2);

        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, &format!("home:{}", second.display()));
        assert!(screen(&engine, key).contains("--resume zz-1"), "接着原来的会话：{}", screen(&engine, key));
        wait_screen(&mut engine, key, "usage limit");
        assert_eq!(engine.chosen_account(&claude).dir.as_deref(), Some(second.as_path()), "之后都用新账号");
        // Said in the task, by the accounts' tokens.
        let second_id = second.display().to_string();
        let events = engine.events_since(task, 0).unwrap();
        let switched = events.iter().find_map(|e| match &e.kind {
            EventKind::AccountSwitched { from, to, fresh, resumed, .. } => {
                Some((from.clone(), to.clone(), *fresh, *resumed))
            }
            _ => None,
        });
        assert_eq!(switched, Some((String::new(), crate::accounts::account_token(&second_id), false, true)));
        assert_eq!(engine.digest(task).switched.map(|s| s.resumed), Some(true));

        // Limit observations also work when automatic switching is disabled.
        assert!(!engine.take_quota_limits().is_empty());
        engine.set_auto_switch_account(false).unwrap();
        engine.agent_failed(key, "unrelated");
        assert!(engine.take_quota_limits().is_empty());
        engine.agent_failed(key, "rate_limit");
        engine.agent_failed(key, "rate_limit");
        let limits = engine.take_quota_limits();
        assert_eq!(limits.len(), 1);
        assert_eq!(limits[0].0, claude.0);
        assert_eq!(engine.chosen_account(&claude).dir.as_deref(), Some(second.as_path()));
        engine.close_task(task).unwrap();
    }

    /// Every account ran out: the agent waits for usage to come back, the task waits for the user, and it goes on
    /// when the host says usage is back; running out again right away makes the next wait longer. Speaking to it
    /// ends the wait.
    #[cfg(unix)]
    #[test]
    fn waits_for_usage_when_every_account_ran_out() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n",
        )
        .unwrap();
        // Only the default account, and it always runs out.
        let script = format!(
            "echo \"started args:$*\"; \
             printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"zz-1\"}}' | sh {hook} 1; \
             printf '%s' '{{\"hook_event_name\":\"StopFailure\",\"error\":\"rate_limit\"}}' | sh {hook} 2; cat",
            hook = hook.display(),
        );
        let config = format!(
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
        );
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");
        engine.set_hook_program(hook.clone());

        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let events = wait_for(&mut engine, "the wait", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::NoAccountLeft { .. }))
        });
        let seq = events.iter().find(|e| matches!(e.kind, EventKind::NoAccountLeft { .. })).unwrap().seq;
        assert_eq!(engine.quota_wait(task).map(|w| (w.seq, w.until)), Some((seq, None)));
        let waits = engine.quota_waits();
        assert_eq!((waits.len(), waits[0].tries, waits[0].accounts.len()), (1, 0, 1));
        // Reported again meanwhile: still the one wait.
        engine.agent_failed(key, "rate_limit");
        assert_eq!(engine.quota_waits().len(), 1);

        // What was read for an earlier wait (it went on and ran out again meanwhile) changes nothing.
        engine.set_quota_until(key, seq - 1, Some(1));
        engine.end_quota_wait(key, seq - 1, None);
        assert_eq!(engine.quota_wait(task).map(|w| (w.seq, w.until)), Some((seq, None)));
        // The host read when it's back; then usage is back.
        engine.set_quota_until(key, seq, Some(4_000_000_000));
        assert_eq!(engine.quota_wait(task).map(|w| (w.seq, w.until)), Some((seq, Some(4_000_000_000))));
        engine.end_quota_wait(key, seq, None);
        assert!(engine.quota_wait(task).is_none());
        let events = wait_for(&mut engine, "going on and waiting again", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::AccountSwitched { .. }))
                && events.iter().any(|e| matches!(e.kind, EventKind::NoAccountLeft { .. }))
        });
        assert!(events.iter().any(|e| matches!(&e.kind, EventKind::AccountSwitched { from, to, resumed: true, .. } if from.is_empty() && to.is_empty())));
        assert_eq!(engine.quota_waits()[0].tries, 1, "ran out again right away");
        // Back on the same account: told only to go on, not that it was switched.
        wait_screen(&mut engine, key, "on the same account");

        // Spending a usage-limit reset on its account: it goes on at once.
        let seq = engine.quota_wait(task).unwrap().seq;
        engine.limit_reset(&duolo_core::AgentKind("claude".into()), "");
        assert!(engine.quota_wait(task).is_none());
        let events = wait_for(&mut engine, "going on after the reset and waiting again", |events| {
            events.iter().any(|e| e.seq > seq && matches!(e.kind, EventKind::NoAccountLeft { .. }))
        });
        assert!(events.iter().any(|e| e.seq > seq && matches!(e.kind, EventKind::AccountSwitched { .. })));
        // Woken by the user with another account meanwhile: a reset leaves it to go on with that one at the next check.
        engine.wake_quota_wait(key);
        engine.limit_reset(&duolo_core::AgentKind("claude".into()), "");
        assert!(engine.quota_wait(task).is_some_and(|w| w.now));

        // Typing into its terminal is taking it over: it no longer goes on by itself.
        engine.user_typed(key, b"x");
        assert!(engine.quota_wait(task).is_none());
        // "Try now" from before it went on (or the user took it over) doesn't stop what runs.
        let running = engine.session_id(key);
        let err = engine.restart_agent(task).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::TaskChanged));
        assert_eq!(engine.session_id(key), running);
        engine.close_task(task).unwrap();
    }

    /// An account chosen for the task: the writer starts with it whatever is chosen for its kind, and when it runs out
    /// the task waits for it rather than using up the other accounts. Going back to the one chosen for the kind goes
    /// on at once with it.
    #[cfg(unix)]
    #[test]
    fn a_task_with_its_own_account_waits_for_it() {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n",
        )
        .unwrap();
        let second = dir.path().join("home/accounts/claude/000000000000001");
        std::fs::create_dir_all(&second).unwrap();
        // The second account runs out; the default one works.
        let script = format!(
            "echo \"started home:${{CLAUDE_CONFIG_DIR:-none}}\"; \
             if [ \"$CLAUDE_CONFIG_DIR\" = {second:?} ]; then \
               printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"zz-1\"}}' | sh {hook} 1; \
               printf '%s' '{{\"hook_event_name\":\"StopFailure\",\"error\":\"rate_limit\"}}' | sh {hook} 2; \
             fi; cat",
            hook = hook.display(),
            second = second.display().to_string()
        );
        let config = format!(
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
        );
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");
        engine.set_hook_program(hook.clone());
        let claude = duolo_core::AgentKind("claude".into());
        let second_id = second.display().to_string();

        let gone = crate::TaskOptions { account: Some("/no/such/account".into()), ..Default::default() };
        let err = engine.create_task_with(&project, "Export orders", &gone).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::AccountNotFound));
        let opts = crate::TaskOptions { account: Some(second_id.clone()), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        assert_eq!(engine.chosen_task_account(task), Some(second_id.clone()));
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, &format!("home:{}", second.display()));
        wait_for(&mut engine, "the wait", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::NoAccountLeft { .. }))
        });
        let waits = engine.quota_waits();
        assert_eq!(waits[0].accounts.iter().map(|a| a.id()).collect::<Vec<_>>(), vec![second_id.clone()]);
        assert_eq!(engine.chosen_account(&claude).id(), "", "the other accounts are left alone");
        // Choosing an account for the kind doesn't wake a task with its own.
        engine.choose_account(&claude, "").unwrap();
        assert!(!engine.quota_waits()[0].now);
        // Another account for the task meanwhile wins over what the wait read: it goes on with the new choice.
        engine.set_task_account(task, Some(""), false).unwrap();
        assert!(engine.quota_waits()[0].now, "its next start is now");
        engine.set_task_account(task, Some(&second_id), false).unwrap();

        // Back to the one chosen for the kind, now.
        engine.set_task_account(task, None, true).unwrap();
        assert_eq!(engine.chosen_task_account(task), None);
        assert!(engine.quota_wait(task).is_none());
        wait_screen(&mut engine, key, "continue where you left off");
        assert!(!screen(&engine, key).contains(&second_id), "{}", screen(&engine, key));
        let events = engine.events_since(task, 0).unwrap();
        assert!(events.iter().any(|e| matches!(&e.kind, EventKind::AccountSwitched { to, .. } if to.is_empty())));

        // Switched by the user with usage left: told so, and nothing in the task says an account ran out.
        let last = events.last().map_or(0, |e| e.seq);
        engine.set_task_account(task, Some(&second_id), true).unwrap();
        wait_screen(&mut engine, key, "I switched you to another account");
        let events = engine.events_since(task, last).unwrap();
        assert!(!events.iter().any(|e| matches!(e.kind, EventKind::AccountSwitched { .. })), "{events:#?}");
        engine.close_task(task).unwrap();
    }

    /// 额度用完时上下文太大：换了账号后不接回原会话，开新会话带着交接说明接着做；之后可以改为接回原会话。
    #[cfg(unix)]
    #[test]
    fn large_context_starts_a_fresh_session_after_switching_accounts() {
        let (_dir, mut engine, task, key) = large_context_runs_out(true);
        let events = wait_for(&mut engine, "fresh session", |events| {
            events.iter().any(|e| matches!(e.kind, EventKind::FreshSession { tokens: 40_002, window: 200_000, .. }))
        });
        assert!(!events.is_empty());
        let second = engine.chosen_account(&duolo_core::AgentKind("claude".into())).dir.unwrap();
        let fresh = engine.writer_key(task).unwrap();
        assert_ne!(fresh, key, "换了一个新会话");
        wait_screen(&mut engine, fresh, &format!("home:{}", second.display()));
        let started = screen(&engine, fresh);
        assert!(started.contains("in a new session") && !started.contains("--resume"), "{started}");
        assert_eq!(engine.digest(task).fresh.map(|f| (f.from, f.to)), Some((key.agent, fresh.agent)));
        // Said to another agent of the task, it isn't said to the new session; said to it, it is.
        let said = |agent| EventKind::Message {
            transform: None,
            images: Vec::new(),
            speaker: Speaker::User,
            agent,
            text: "and the totals".into(),
        };
        engine.record(task, said(fresh.agent + 100));
        assert_eq!(engine.digest(task).fresh.map(|f| f.spoken), Some(false));
        engine.record(task, said(fresh.agent));
        assert_eq!(engine.digest(task).fresh.map(|f| f.spoken), Some(true));

        let back = engine.resume_earlier_session(task).unwrap();
        assert_eq!(back, key, "接回原来的会话");
        wait_screen(&mut engine, back, "--resume zz-1");
        assert!(screen(&engine, back).contains(&format!("home:{}", second.display())), "用新账号");
        assert_eq!(engine.digest(task).fresh, None);
        let err = engine.resume_earlier_session(task).unwrap_err();
        assert_eq!(err.downcast_ref::<UserError>(), Some(&UserError::EarlierSessionGone));
        engine.close_task(task).unwrap();
    }

    /// 关掉「对话很长时开新会话」：上下文再大也接回原会话，和以前一样。设置重新打开后还在。
    #[cfg(unix)]
    #[test]
    fn large_context_resumes_when_fresh_sessions_are_off() {
        let (dir, mut engine, task, key) = large_context_runs_out(false);
        let second = dir.path().join("home/accounts/claude/000000000000001");
        wait_screen(&mut engine, key, &format!("home:{}", second.display()));
        assert!(screen(&engine, key).contains("--resume zz-1"), "{}", screen(&engine, key));
        assert_eq!(engine.writer_key(task).unwrap(), key);
        assert_eq!(engine.digest(task).fresh, None);
        engine.close_task(task).unwrap();
        drop(engine);
        let reopened = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        assert!(!reopened.fresh_session_on_switch());
    }

    /// 有两个账号、原来的会话已经有 4 万 token 上下文（Claude 声明的窗口是 20 万，到了 15%）的任务，
    /// 启动后马上报额度用完。`fresh` 是「对话很长时开新会话」的设置。
    #[cfg(unix)]
    fn large_context_runs_out(fresh: bool) -> (tempfile::TempDir, Engine, TaskId, AgentKey) {
        let (dir, engine, project) = engine("cat");
        drop(engine);
        let hook = dir.path().join("hook.sh");
        std::fs::write(
            &hook,
            "f=\"$DUOLO_HOOK_DIR/$(date +%s)$$-$1.json\"; cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\"\n",
        )
        .unwrap();
        let second = dir.path().join("home/accounts/claude/000000000000001");
        std::fs::create_dir_all(&second).unwrap();
        let script = format!(
            "echo \"args:$* home:${{CLAUDE_CONFIG_DIR:-none}}\"; \
             if [ \"$CLAUDE_CONFIG_DIR\" != {second:?} ]; then \
               printf '%s' '{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"zz-1\"}}' | sh {hook} 1; \
               printf '%s' '{{\"hook_event_name\":\"StopFailure\",\"error\":\"rate_limit\"}}' | sh {hook} 2; \
             fi; cat",
            hook = hook.display(),
            second = second.display().to_string()
        );
        let config = format!(
            "[agents.claude]\ncommand = \"sh\"\nargs = [\"-c\", {script:?}, \"agent\"]\nsession_id_args = []\n"
        );
        std::fs::write(dir.path().join("home/config.toml"), config).unwrap();
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        duolo_core::process::remember("sh", &["--version".to_string()], "2.1.300 (Claude Code)");
        engine.set_hook_program(hook.clone());
        engine.set_fresh_session_on_switch(fresh).unwrap();

        let task = engine.create_task(&project, "Export orders").unwrap();
        let worktree = engine.state().task(task).unwrap().worktree.clone();
        let sessions = dir.path().join("user-home/.claude/projects").join(
            worktree
                .display()
                .to_string()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
                .collect::<String>(),
        );
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(
            sessions.join("zz-1.jsonl"),
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":2,\"cache_read_input_tokens\":40000}}}\n",
        )
        .unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        (dir, engine, task, key)
    }

    /// 能定会话编号的：启动时就定好、记下，下次按它恢复；重新开始时换一个新的。
    #[test]
    fn assigned_session_is_resumed() {
        let (_dir, mut engine, project) = engine("echo \"args:$*\"; cat");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let id = engine.state().task(task).unwrap().agents[0].session.clone().expect("启动时就定好了");
        assert_eq!(uuid::Uuid::parse_str(&id).unwrap().get_version_num(), 4);
        wait_screen(&mut engine, key, &format!("args:--session-id {id} -- Export orders"));
        engine.stop_agent(key);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, &format!("args:--resume {id}"));
        engine.shutdown();
    }

    /// Restarting to update: the agent that was working resumes its session afterwards, told to carry on; only once.
    #[test]
    fn a_working_agent_resumes_after_a_restart() {
        let (dir, mut engine, project) = engine("echo \"args:$*\"; while true; do echo working; sleep 0.2; done");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "working");
        assert_eq!(engine.prepare_restart().unwrap(), 1);
        let spec = engine.state().task(task).unwrap().agents[0].clone();
        assert!(spec.resume_on_start);
        assert!(spec.resume_note.is_some_and(|note| note.contains("Duolo restarted")), "it was working");
        let paths = engine.paths().clone();
        engine.shutdown();
        drop(engine);

        let mut again = Engine::open(paths).unwrap();
        again.set_agent_home(dir.path().join("user-home"));
        assert_eq!(again.resume_after_restart(), [key]);
        let id = spec.session.expect("Duolo chose the session id");
        wait_screen(&mut again, key, &format!("args:--resume {id}"));
        assert!(!again.state().task(task).unwrap().agents[0].resume_on_start);
        assert!(again.resume_after_restart().is_empty(), "only once");
        again.shutdown();
    }

    #[test]
    fn cancelling_an_install_preserves_live_sessions_and_prior_handoff_notes() {
        let (_dir, mut engine, project) = engine("while true; do echo working; sleep 0.2; done");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "working");
        for note in [None, Some("Existing handoff".to_string())] {
            engine
                .update(|state| {
                    state.task_mut(task).unwrap().agents[0].resume_note.clone_from(&note);
                    Ok(())
                })
                .unwrap();
            let marks = engine.stage_restart(Default::default()).unwrap();
            assert!(engine.state().task(task).unwrap().agents[0].resume_on_start);
            marks.cancel(&mut engine).unwrap();
            let agent = &engine.state().task(task).unwrap().agents[0];
            assert!(!agent.resume_on_start);
            assert_eq!(agent.resume_note, note);
            assert!(engine.is_running(key));
        }
        engine.shutdown();
    }

    #[test]
    fn installer_handoff_resumes_the_sessions_still_owned_at_exit() {
        let (_dir, mut engine, project) = engine("echo ready; cat");
        let first = engine.create_task(&project, "First").unwrap();
        let second = engine.create_task(&project, "Second").unwrap();
        let a = engine.writer_key(first).unwrap();
        let b = engine.writer_key(second).unwrap();
        engine.start_agent(a).unwrap();
        let marks = engine.stage_restart(Default::default()).unwrap();
        engine.stop_agent(a);
        engine.start_agent(b).unwrap();
        engine.stage_restart(marks).unwrap();
        engine.shutdown();
        assert_eq!(engine.resume_after_restart(), [b]);
        assert!(!engine.is_running(a));
        engine.shutdown();
    }

    /// An agent that is not running is not marked, and an idle one gets no note.
    #[test]
    fn only_running_agents_are_marked_for_a_restart() {
        let (_dir, mut engine, project) = engine("echo ready; cat");
        let idle = engine.create_task(&project, "Idle").unwrap();
        let stopped = engine.create_task(&project, "Stopped").unwrap();
        let idle_key = engine.writer_key(idle).unwrap();
        engine.start_agent(idle_key).unwrap();
        wait_screen(&mut engine, idle_key, "ready");
        // Quiet long enough to count as idle.
        thread::sleep(Duration::from_millis(1800));
        assert_eq!(engine.prepare_restart().unwrap(), 1);
        let state = engine.state();
        assert!(state.task(idle).unwrap().agents[0].resume_on_start);
        assert!(state.task(idle).unwrap().agents[0].resume_note.is_none(), "it was not in the middle of a turn");
        assert!(!state.task(stopped).unwrap().agents[0].resume_on_start);
        engine.shutdown();
    }

    /// 不认得"指定会话编号"选项的版本：马上出错退出，就不再给它定编号，重新开始。
    #[test]
    fn agent_without_session_ids_is_restarted_without() {
        let script = "case \"$*\" in *--session-id*) echo \"error: unknown option '--session-id'\"; exit 1;; esac; \
                      echo \"args:$*\"; cat";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut retried = Vec::new();
        while retried.is_empty() {
            assert!(Instant::now() < deadline, "没有重新开始");
            retried = engine.retry_failed_resumes();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(retried, [key]);
        wait_screen(&mut engine, key, "args:-- Export orders");
        assert!(engine.state().task(task).unwrap().agents[0].session.is_none(), "编号等从会话记录里认");
        // 同一种 Agent 的下一个任务也不再定编号。
        let other = engine.create_task(&project, "Next").unwrap();
        let next = engine.writer_key(other).unwrap();
        engine.start_agent(next).unwrap();
        wait_screen(&mut engine, next, "args:-- Next");
        engine.shutdown();
    }

    /// A version without the "append to the system prompt" option: it exits right away, and Duolo starts it again
    /// without the extra instructions (keeping the session id it assigned).
    #[test]
    fn agent_without_instructions_is_restarted_without() {
        let script = "case \"$*\" in *--append-system-prompt*) \
                      echo \"error: unexpected argument '--append-system-prompt' found\"; exit 2;; esac; \
                      echo \"args:$*\"; cat";
        let (dir, mut engine, project) = engine(script);
        // Instructions are only given when the `duolo` command is there to talk about.
        engine.set_cli_dir(dir.path().join("bin"));
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut retried = Vec::new();
        while retried.is_empty() {
            assert!(Instant::now() < deadline, "not started again");
            retried = engine.retry_failed_resumes();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(retried, [key]);
        wait_screen(&mut engine, key, "--session-id");
        assert!(engine.state().task(task).unwrap().agents[0].session.is_some(), "the session id is still assigned");
        engine.shutdown();
    }

    #[test]
    fn a_usage_text_is_not_a_refusal() {
        let usage = "Usage: toy [options]\n  --append-system-prompt <text>  Append to the system prompt";
        assert!(!crate::engine::refuses_option(usage, "--append-system-prompt"));
        assert!(crate::engine::refuses_option(
            "error: unknown option '--append-system-prompt'",
            "--append-system-prompt"
        ));
        // A short option is not found inside a word.
        assert!(!crate::engine::refuses_option("error: unknown model gpt-5-codex", "-c"));
        assert!(crate::engine::refuses_option("error: unexpected argument '-c' found", "-c"));
    }

    /// Resuming with a version that refuses the extra instructions: started again once, still resuming the same
    /// session (not a new one with the task sent again).
    #[test]
    fn a_resume_refusing_instructions_resumes_again_without_them() {
        let script = "case \"$*\" in *--append-system-prompt*) \
                      echo \"error: unknown option '--append-system-prompt'\"; exit 1;; esac; echo \"args:$*\"; cat";
        let (dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:");
        let session = engine.state().task(task).unwrap().agents[0].session.clone().unwrap();
        engine.shutdown();
        drop(engine);

        // A new run, where the instructions are given (and not yet known to be refused).
        let mut engine = Engine::open(Paths::at(dir.path().join("home"))).unwrap();
        engine.set_agent_home(dir.path().join("user-home"));
        engine.set_cli_dir(dir.path().join("bin"));
        engine.start_agent(key).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut retried = Vec::new();
        while retried.is_empty() {
            assert!(Instant::now() < deadline, "not started again");
            retried = engine.retry_failed_resumes();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(retried, [key], "once");
        wait_screen(&mut engine, key, &format!("--resume {session}"));
        for _ in 0..10 {
            assert!(engine.retry_failed_resumes().is_empty());
            thread::sleep(Duration::from_millis(50));
        }
        assert!(!screen(&engine, key).contains("Export orders"), "the task is not sent again");
        engine.shutdown();
    }

    /// 不能定编号的：读到会话编号后记下来，下次按编号恢复。
    #[test]
    fn resumes_the_session_it_read() {
        let (dir, mut engine, project) = engine_with("echo \"args:$*\"; cat", "session_id_args = []\n");
        let task = engine.create_task(&project, "Export orders").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:-- Export orders");

        let worktree = engine.state().task(task).unwrap().worktree.display().to_string();
        let folder: String =
            worktree.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let sessions = dir.path().join("user-home/.claude/projects").join(folder);
        std::fs::create_dir_all(&sessions).unwrap();
        let line = r#"{"type":"user","timestamp":"2100-01-01T00:00:00Z","message":{"content":"Export orders"}}"#;
        std::fs::write(sessions.join("5b4c8a2e-0000-4000-8000-000000000001.jsonl"), format!("{line}\n")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        while engine.state().task(task).unwrap().agents[0].session.is_none() {
            assert!(Instant::now() < deadline, "没有记下会话编号");
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }

        engine.stop_agent(key);
        engine.start_agent(key).unwrap();
        wait_screen(&mut engine, key, "args:--resume 5b4c8a2e-0000-4000-8000-000000000001");
        engine.shutdown();
    }

    /// 同一个 worktree 里两个同种的 Agent（终端里审阅的那个后启动）：各认各的会话。
    #[test]
    fn agents_in_one_folder_keep_their_own_sessions() {
        // 不能定编号、只能从会话记录里认的 Agent。
        let (dir, mut engine, project) = engine_with("cat", "session_id_args = []\n");
        let claude = duolo_core::AgentKind("claude".into());
        let opts = crate::TaskOptions { writer: Some(claude.clone()), reviewer: Some(claude), ..Default::default() };
        let task = engine.create_task_with(&project, "Export orders", &opts).unwrap();
        let writer = engine.writer_key(task).unwrap();
        engine.start_agent(writer).unwrap();
        let worktree = engine.state().task(task).unwrap().worktree.display().to_string();
        let folder: String =
            worktree.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        let sessions = dir.path().join("user-home/.claude/projects").join(folder);
        std::fs::create_dir_all(&sessions).unwrap();
        let line = r#"{"type":"user","timestamp":"2100-01-01T00:00:00Z","message":{"content":"hi"}}"#;
        let session_of = |engine: &Engine, key: AgentKey| {
            engine.state().task(key.task).unwrap().agent(key.agent).unwrap().session.clone()
        };
        let wait = |engine: &mut Engine, key: AgentKey, want: &str| {
            let deadline = Instant::now() + Duration::from_secs(8);
            while session_of(engine, key).as_deref() != Some(want) {
                assert!(Instant::now() < deadline, "{key:?}: {:?}", session_of(engine, key));
                engine.poll_events();
                thread::sleep(Duration::from_millis(50));
            }
        };
        std::fs::write(sessions.join("aaaa-1.jsonl"), format!("{line}\n")).unwrap();
        wait(&mut engine, writer, "aaaa-1");

        let reviewer = engine.start_reviewer(task).unwrap();
        thread::sleep(Duration::from_millis(50));
        std::fs::write(sessions.join("bbbb-2.jsonl"), format!("{line}\n")).unwrap();
        wait(&mut engine, reviewer, "bbbb-2");
        // 写代码的那个也会看到这个更新的文件，但它不是它的。
        for _ in 0..60 {
            engine.poll_events();
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(session_of(&engine, writer).as_deref(), Some("aaaa-1"));
        engine.shutdown();
    }

    #[test]
    fn message_does_not_answer_a_startup_dialog() {
        // 假 Agent：第一次启动先让用户选主题，选完才出现输入框。
        let script = "printf '\\033[?2004hChoose a theme\\n❯ 1. Dark\\n  2. Light\\n'; read -r pick; \
                      printf '\\033[2J\\033[Hpicked:%s\\n> ' \"$pick\"; while read -r line; do echo \"got:$line\"; done";
        let (_dir, mut engine, project) = engine(script);
        let task = engine.create_task(&project, "Export orders as CSV").unwrap();
        let key = engine.writer_key(task).unwrap();
        engine.start_agent(key).unwrap();
        engine.queue_message(key, "hello");
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            engine.poll_events();
            thread::sleep(Duration::from_millis(100));
        }
        assert!(!screen(&engine, key).contains("picked"), "不能替用户选：{}", screen(&engine, key));
        engine.write(key, b"1\r").unwrap();
        wait_screen(&mut engine, key, "got:");
        assert!(screen(&engine, key).contains("picked:1"));
    }
}
